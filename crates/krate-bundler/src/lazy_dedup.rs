//! Client bundle deduplication and lazy HTML pruning.
//!
//! 1. Static docs/markdown pages already have their prose in the server HTML;
//!    hydrating them with `dangerouslySetInnerHTML: {}` adopts the existing
//!    DOM without emitting hundreds of `krate:html-*.js` lazy chunks or
//!    repeating inline HTML strings in every page entry.
//! 2. Docs pages share the same sidebar tree (differing only in which item has
//!    `active: true`) and theme configuration objects (`socialLinks`,
//!    `colorMode`, `options`, `search`). Hoisting these into shared virtual
//!    modules lets Rolldown emit them once instead of once per docs entry.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use krate_diag::Diagnostic;
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Expression, ObjectPropertyKind, PropertyKey, Statement, VariableDeclarationKind,
};
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::app::{CompiledPage, content_hash};
use crate::bundler::SourceTransform;
use crate::client::{CompiledModule, KrateTransform};
use crate::scope_names::ScopeNames;

/// Minimum serialized byte length for a repeated literal config property to be
/// hoisted into a shared virtual module.
const SHARED_LITERAL_MIN_BYTES: usize = 96;

/// Result of optimizing compiled client modules prior to bundling.
pub(crate) struct DedupPlan {
    /// Rewritten client JS overrides keyed by module path.
    pub(crate) overrides: FxHashMap<String, String>,
    /// Shared virtual modules to register in `BundleRequest::virtual_modules`.
    pub(crate) shared_modules: BTreeMap<String, String>,
    /// `krate:html-*.js` virtual module IDs still referenced by at least one
    /// compiled module after pruning.
    pub(crate) used_lazy_html: FxHashSet<String>,
}

/// Wraps [`KrateTransform`] to serve deduplicated/pruned client JS overrides.
pub(crate) struct DedupTransform {
    pub(crate) inner: KrateTransform,
    pub(crate) overrides: FxHashMap<String, String>,
}

impl SourceTransform for DedupTransform {
    fn transform(&self, path: &str, source: &str) -> Option<Result<String, Vec<Diagnostic>>> {
        if let Some(code) = self.overrides.get(path) {
            return Some(Ok(code.clone()));
        }
        self.inner.transform(path, source)
    }
}

/// Computes lazy-HTML pruning and shared sidebar/config hoisting across all
/// compiled client modules.
pub(crate) fn optimize_client_modules(
    compiled: &[CompiledPage],
    compiled_modules: &BTreeMap<String, Arc<CompiledModule>>,
    names: &ScopeNames,
) -> DedupPlan {
    // Pages whose server HTML already renders their static markdown prose.
    let mut static_html_pages: FxHashSet<String> = FxHashSet::default();
    for c in compiled {
        if !c.body.is_empty()
            && !c.request_time
            && !c.server_only
            && (c.page.slug.starts_with("krate-docs-")
                || crate::sources::is_markdown(&c.page.source.to_string_lossy()))
        {
            static_html_pages.insert(c.page.source.to_string_lossy().into_owned());
        }
    }

    struct PendingEdit {
        span: Span,
        replacement: String,
    }

    struct SidebarUse {
        path: String,
        span: Span,
        active_urls: Vec<String>,
        expanded_titles: Vec<String>,
    }

    struct LiteralUse {
        path: String,
        span: Span,
    }

    let mut base_code: FxHashMap<String, String> = FxHashMap::default();
    let mut edits_by_path: FxHashMap<String, Vec<PendingEdit>> = FxHashMap::default();
    let mut imports_by_path: FxHashMap<String, Vec<String>> = FxHashMap::default();

    // Normalized sidebar JSON -> list of uses.
    let mut sidebars: BTreeMap<String, Vec<SidebarUse>> = BTreeMap::new();
    // Serialized literal JSON -> list of uses.
    let mut literals: BTreeMap<String, Vec<LiteralUse>> = BTreeMap::new();

    for (path, m) in compiled_modules {
        let code = names.apply(&m.client.code).into_owned();
        let is_static_html = static_html_pages.contains(path);
        let has_sidebar = code.contains("sidebarItems");
        let has_lazy_html = is_static_html
            && (code.contains("krate:html-") || code.contains("dangerouslySetInnerHTML"));

        if !has_sidebar && !has_lazy_html {
            continue;
        }

        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, &code, SourceType::mjs()).parse();
        if ret.diagnostics.has_errors() {
            continue;
        }

        let mut mod_edits: Vec<PendingEdit> = Vec::new();
        if has_lazy_html {
            let lazy_fn_name = find_lazy_html_import(&ret.program);
            let mut collector = StaticHtmlPruner {
                lazy_fn: lazy_fn_name.as_deref(),
                edits: Vec::new(),
            };
            collector.visit_program(&ret.program);
            for (span, repl) in collector.edits {
                mod_edits.push(PendingEdit {
                    span,
                    replacement: repl,
                });
            }
        }

        if has_sidebar {
            let mut finder = DocsPropsFinder::default();
            finder.visit_program(&ret.program);
            for (span, mut val) in finder.sidebars {
                let mut active_urls = Vec::new();
                let mut expanded_titles = Vec::new();
                normalize_sidebar(&mut val, &mut active_urls, &mut expanded_titles);
                if let Ok(json) = serde_json::to_string(&val)
                    && json.len() >= SHARED_LITERAL_MIN_BYTES
                {
                    sidebars.entry(json).or_default().push(SidebarUse {
                        path: path.clone(),
                        span,
                        active_urls,
                        expanded_titles,
                    });
                }
            }
            for (span, val) in finder.literals {
                if let Ok(json) = serde_json::to_string(&val)
                    && json.len() >= SHARED_LITERAL_MIN_BYTES
                {
                    literals.entry(json).or_default().push(LiteralUse {
                        path: path.clone(),
                        span,
                    });
                }
            }
        }

        if !mod_edits.is_empty() {
            edits_by_path
                .entry(path.clone())
                .or_default()
                .extend(mod_edits);
        }
        base_code.insert(path.clone(), code);
    }

    let mut shared_modules: BTreeMap<String, String> = BTreeMap::new();

    // Hoist shared sidebars used by >= 2 modules.
    for (idx, (json, uses)) in sidebars.into_iter().enumerate() {
        let distinct_paths: BTreeSet<&str> = uses.iter().map(|u| u.path.as_str()).collect();
        if distinct_paths.len() < 2 {
            continue;
        }
        let hash = content_hash(json.as_bytes());
        let mod_id = format!("krate:shared-sidebar-{hash}.js");
        let mod_src = format!(
            "export const sidebar = {json};\n\
export function withActive(items, urls, expanded) {{\n\
  if ((!urls || !urls.length) && (!expanded || !expanded.length)) return items;\n\
  const uSet = new Set(urls || []);\n\
  const eSet = new Set(expanded || []);\n\
  const walk = (list) => list.map((it) => {{\n\
    const ch = it.children ? walk(it.children) : undefined;\n\
    const its = it.items ? walk(it.items) : undefined;\n\
    const act = typeof it.url === \"string\" && uSet.has(it.url);\n\
    const exp = typeof it.title === \"string\" && eSet.has(it.title);\n\
    if (!act && !exp && (!ch || ch === it.children) && (!its || its === it.items)) return it;\n\
    const out = Object.assign({{}}, it);\n\
    if (act) out.active = true;\n\
    if (exp) out.expanded = true;\n\
    if (ch) out.children = ch;\n\
    if (its) out.items = its;\n\
    return out;\n\
  }});\n\
  return walk(items);\n\
}}\n"
        );
        shared_modules.insert(mod_id.clone(), mod_src);
        let sb_ident = format!("__krate_sb_{idx}");
        let fn_ident = format!("__krate_sba_{idx}");
        let mut imported_in: FxHashSet<String> = FxHashSet::default();
        for u in uses {
            if imported_in.insert(u.path.clone()) {
                imports_by_path.entry(u.path.clone()).or_default().push(format!(
                    "import {{ sidebar as {sb_ident}, withActive as {fn_ident} }} from \"{mod_id}\";\n"
                ));
            }
            let replacement = if u.active_urls.is_empty() && u.expanded_titles.is_empty() {
                sb_ident.clone()
            } else {
                let urls_json =
                    serde_json::to_string(&u.active_urls).unwrap_or_else(|_| "[]".into());
                let exp_json =
                    serde_json::to_string(&u.expanded_titles).unwrap_or_else(|_| "[]".into());
                format!("{fn_ident}({sb_ident}, {urls_json}, {exp_json})")
            };
            edits_by_path.entry(u.path).or_default().push(PendingEdit {
                span: u.span,
                replacement,
            });
        }
    }

    // Hoist shared config literals used by >= 2 modules.
    for (idx, (json, uses)) in literals.into_iter().enumerate() {
        let distinct_paths: BTreeSet<&str> = uses.iter().map(|u| u.path.as_str()).collect();
        if distinct_paths.len() < 2 {
            continue;
        }
        let hash = content_hash(json.as_bytes());
        let mod_id = format!("krate:shared-cfg-{hash}.js");
        shared_modules.insert(mod_id.clone(), format!("export default {json};\n"));
        let ident = format!("__krate_cfg_{idx}");
        let mut imported_in: FxHashSet<String> = FxHashSet::default();
        for u in uses {
            if imported_in.insert(u.path.clone()) {
                imports_by_path
                    .entry(u.path.clone())
                    .or_default()
                    .push(format!("import {ident} from \"{mod_id}\";\n"));
            }
            edits_by_path.entry(u.path).or_default().push(PendingEdit {
                span: u.span,
                replacement: ident.clone(),
            });
        }
    }

    // Apply span replacements per modified module.
    let mut overrides: FxHashMap<String, String> = FxHashMap::default();
    for (path, mut edits) in edits_by_path {
        let Some(src) = base_code.get(&path) else {
            continue;
        };
        edits.sort_by_key(|e| e.span.start);
        // Drop any overlapping spans (outermost wins).
        let mut non_overlapping: Vec<PendingEdit> = Vec::with_capacity(edits.len());
        let mut last_end = 0u32;
        for e in edits {
            if e.span.start >= last_end && (e.span.end as usize) <= src.len() {
                last_end = e.span.end;
                non_overlapping.push(e);
            }
        }
        let mut out = String::with_capacity(src.len());
        if let Some(imps) = imports_by_path.get(&path) {
            for imp in imps {
                out.push_str(imp);
            }
        }
        let mut cursor = 0usize;
        for e in non_overlapping {
            out.push_str(&src[cursor..e.span.start as usize]);
            out.push_str(&e.replacement);
            cursor = e.span.end as usize;
        }
        out.push_str(&src[cursor..]);
        overrides.insert(path, out);
    }

    // Determine which `krate:html-*.js` virtual modules are still referenced.
    let mut used_lazy_html: FxHashSet<String> = FxHashSet::default();
    for (path, m) in compiled_modules {
        if m.client.lazy_html.is_empty() {
            continue;
        }
        let code = overrides
            .get(path)
            .map(String::as_str)
            .unwrap_or(m.client.code.as_str());
        for id in m.client.lazy_html.keys() {
            if code.contains(id.as_str()) {
                used_lazy_html.insert(id.clone());
            }
        }
    }

    DedupPlan {
        overrides,
        shared_modules,
        used_lazy_html,
    }
}

/// Finds the local identifier imported for `lazyHTML` from `krate:client`.
fn find_lazy_html_import(program: &oxc_ast::ast::Program<'_>) -> Option<String> {
    for stmt in &program.body {
        if let Statement::ImportDeclaration(imp) = stmt
            && imp.source.value.as_str() == Some(krate_renderer::client::CLIENT_SPECIFIER)
            && let Some(specs) = &imp.specifiers
        {
            for spec in specs {
                if let oxc_ast::ast::ImportDeclarationSpecifier::ImportSpecifier(s) = spec
                    && s.imported.name() == "lazyHTML"
                {
                    return Some(s.local.name.to_string());
                }
            }
        }
    }
    None
}

/// Prunes `lazyHTML(() => import("krate:html-..."))` and inline static
/// `dangerouslySetInnerHTML: { __html: "..." }` in server-rendered docs pages.
struct StaticHtmlPruner<'a> {
    lazy_fn: Option<&'a str>,
    edits: Vec<(Span, String)>,
}

impl<'a> Visit<'a> for StaticHtmlPruner<'_> {
    fn visit_object_property(&mut self, prop: &oxc_ast::ast::ObjectProperty<'a>) {
        let key_name = match &prop.key {
            PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
            PropertyKey::StringLiteral(s) => s.value.as_str(),
            _ => None,
        };
        if key_name == Some("dangerouslySetInnerHTML")
            && let Expression::ObjectExpression(obj) = &prop.value
            && obj.properties.len() == 1
            && let ObjectPropertyKind::ObjectProperty(inner) = &obj.properties[0]
            && matches!(&inner.key, PropertyKey::StaticIdentifier(id) if id.name == "__html")
            && (matches!(&inner.value, Expression::StringLiteral(_))
                || matches!(&inner.value, Expression::TemplateLiteral(t) if t.expressions.is_empty()))
        {
            self.edits.push((obj.span, "{}".to_owned()));
            return;
        }
        oxc_ast_visit::walk::walk_object_property(self, prop);
    }

    fn visit_call_expression(&mut self, call: &oxc_ast::ast::CallExpression<'a>) {
        if let Some(lazy_fn) = self.lazy_fn
            && let Expression::Identifier(id) = &call.callee
            && id.name == lazy_fn
            && call.arguments.len() == 1
            && let Some(Expression::ArrowFunctionExpression(arrow)) =
                call.arguments[0].as_expression()
            && let Some(Expression::ImportExpression(imp)) = arrow.body.as_expression()
            && let Expression::StringLiteral(s) = &imp.source
            && s.value
                .as_str()
                .is_some_and(|v| v.starts_with("krate:html-"))
        {
            self.edits.push((call.span, "void 0".to_owned()));
            return;
        }
        oxc_ast_visit::walk::walk_call_expression(self, call);
    }
}

/// Locates `sidebarItems` and large shared config properties inside docs page
/// modules.
#[derive(Default)]
struct DocsPropsFinder {
    sidebars: Vec<(Span, serde_json::Value)>,
    literals: Vec<(Span, serde_json::Value)>,
}

impl<'a> Visit<'a> for DocsPropsFinder {
    fn visit_variable_declaration(&mut self, decl: &oxc_ast::ast::VariableDeclaration<'a>) {
        if decl.kind == VariableDeclarationKind::Const {
            for d in &decl.declarations {
                if let oxc_ast::ast::BindingPattern::BindingIdentifier(id) = &d.id
                    && id.name == "docsProps"
                    && let Some(Expression::ObjectExpression(obj)) = &d.init
                {
                    self.scan_docs_props(obj);
                    return;
                }
            }
        }
        oxc_ast_visit::walk::walk_variable_declaration(self, decl);
    }

    fn visit_object_expression(&mut self, obj: &oxc_ast::ast::ObjectExpression<'a>) {
        let has_sidebar = obj.properties.iter().any(|p| {
            matches!(
                p,
                ObjectPropertyKind::ObjectProperty(prop)
                    if matches!(&prop.key, PropertyKey::StaticIdentifier(id) if id.name == "sidebarItems")
            )
        });
        if has_sidebar {
            self.scan_docs_props(obj);
            return;
        }
        oxc_ast_visit::walk::walk_object_expression(self, obj);
    }
}

impl DocsPropsFinder {
    fn scan_docs_props(&mut self, obj: &oxc_ast::ast::ObjectExpression<'_>) {
        const SHARED_KEYS: &[&str] = &["socialLinks", "colorMode", "options", "search"];
        for p in &obj.properties {
            let ObjectPropertyKind::ObjectProperty(prop) = p else {
                continue;
            };
            let key = match &prop.key {
                PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
                PropertyKey::StringLiteral(s) => s.value.as_str(),
                _ => None,
            };
            let Some(key) = key else { continue };
            if key == "sidebarItems" {
                if let Some(val) = expr_to_json(&prop.value) {
                    self.sidebars.push((prop.value.span(), val));
                }
            } else if SHARED_KEYS.contains(&key)
                && let Some(val) = expr_to_json(&prop.value)
            {
                self.literals.push((prop.value.span(), val));
            }
        }
    }
}

fn expr_to_json(expr: &Expression<'_>) -> Option<serde_json::Value> {
    match expr {
        Expression::StringLiteral(s) => {
            Some(serde_json::Value::String(s.value.as_str()?.to_owned()))
        }
        Expression::NumericLiteral(n) => {
            serde_json::Number::from_f64(n.value).map(serde_json::Value::Number)
        }
        Expression::BooleanLiteral(b) => Some(serde_json::Value::Bool(b.value)),
        Expression::NullLiteral(_) => Some(serde_json::Value::Null),
        Expression::UnaryExpression(u) => match (u.operator, &u.argument) {
            (oxc_syntax::operator::UnaryOperator::LogicalNot, Expression::NumericLiteral(n)) => {
                Some(serde_json::Value::Bool(n.value == 0.0))
            }
            (oxc_syntax::operator::UnaryOperator::UnaryNegation, Expression::NumericLiteral(n)) => {
                serde_json::Number::from_f64(-n.value).map(serde_json::Value::Number)
            }
            _ => None,
        },
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
            let s = t
                .quasis
                .first()
                .and_then(|q| q.value.cooked.as_ref())
                .and_then(|c| c.as_str())
                .map(str::to_owned)
                .unwrap_or_default();
            Some(serde_json::Value::String(s))
        }
        Expression::ArrayExpression(a) => {
            let mut out = Vec::with_capacity(a.elements.len());
            for el in &a.elements {
                out.push(expr_to_json(el.as_expression()?)?);
            }
            Some(serde_json::Value::Array(out))
        }
        Expression::ObjectExpression(o) => {
            let mut map = serde_json::Map::with_capacity(o.properties.len());
            for p in &o.properties {
                let ObjectPropertyKind::ObjectProperty(prop) = p else {
                    return None;
                };
                let k = match &prop.key {
                    PropertyKey::StaticIdentifier(id) => id.name.to_string(),
                    PropertyKey::StringLiteral(s) => s.value.as_str()?.to_owned(),
                    _ => return None,
                };
                map.insert(k, expr_to_json(&prop.value)?);
            }
            Some(serde_json::Value::Object(map))
        }
        _ => None,
    }
}

fn normalize_sidebar(
    val: &mut serde_json::Value,
    active_urls: &mut Vec<String>,
    expanded_titles: &mut Vec<String>,
) {
    match val {
        serde_json::Value::Array(items) => {
            for item in items {
                normalize_sidebar(item, active_urls, expanded_titles);
            }
        }
        serde_json::Value::Object(map) => {
            if map.get("active").and_then(|v| v.as_bool()) == Some(true) {
                if let Some(url) = map.get("url").and_then(|v| v.as_str()) {
                    active_urls.push(url.to_owned());
                }
                map.insert("active".to_owned(), serde_json::Value::Bool(false));
            }
            if map.get("expanded").and_then(|v| v.as_bool()) == Some(true) {
                if let Some(title) = map.get("title").and_then(|v| v.as_str()) {
                    expanded_titles.push(title.to_owned());
                }
            }
            map.remove("expanded");
            if let Some(ch) = map.get_mut("children") {
                normalize_sidebar(ch, active_urls, expanded_titles);
            }
            if let Some(its) = map.get_mut("items") {
                normalize_sidebar(its, active_urls, expanded_titles);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod w4c_tests {
    use super::*;

    #[test]
    fn w4c_sidebar_normalization_extracts_active_urls() {
        let mut v = serde_json::json!([
            {
                "title": "Guide",
                "expanded": true,
                "items": [
                    { "title": "Intro", "url": "/docs/", "active": false },
                    { "title": "CLI", "url": "/docs/cli/", "active": true }
                ]
            }
        ]);
        let mut active = Vec::new();
        let mut expanded = Vec::new();
        normalize_sidebar(&mut v, &mut active, &mut expanded);
        assert_eq!(active, vec!["/docs/cli/"]);
        assert_eq!(expanded, vec!["Guide"]);
        assert!(v[0].get("expanded").is_none());
        assert_eq!(v[0]["items"][1]["active"], serde_json::json!(false));
    }

    #[test]
    fn w4c_pruner_strips_lazy_html_and_inline_html() {
        let code = r#"
import { lazyHTML as _l } from "krate:client";
export default function DocPage() {
  return [
    h("div", { dangerouslySetInnerHTML: {}, ref: _l(() => import("krate:html-1234567890abcdef.js")) }),
    h("div", { dangerouslySetInnerHTML: { __html: "<p>hello</p>" } }),
  ];
}
"#;
        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
        assert!(!ret.diagnostics.has_errors());
        let lazy_fn = find_lazy_html_import(&ret.program);
        assert_eq!(lazy_fn.as_deref(), Some("_l"));
        let mut pruner = StaticHtmlPruner {
            lazy_fn: lazy_fn.as_deref(),
            edits: Vec::new(),
        };
        pruner.visit_program(&ret.program);
        assert_eq!(pruner.edits.len(), 2);
        assert!(pruner.edits.iter().any(|(_, r)| r == "void 0"));
        assert!(pruner.edits.iter().any(|(_, r)| r == "{}"));
    }
}
