//! Island extraction: the JSX a Krate module renders from Preact or React
//! tier components becomes an island module of its own.
//!
//! An island is an outermost JSX element whose tag (or a tag inside it)
//! is a component of an island tier. Its subtree is moved, as written,
//! into a module of the island's tier:
//!
//! ```text
//! import * as Popover from "@radix-ui/react-popover";   // the imports it uses
//! export default function KrateIsland(__cap) {
//!   const { open, setOpen } = __cap;                    // the caller's bindings
//!   return (<Popover.Root open={open}>...</Popover.Root>);
//! }
//! ```
//!
//! and in the Krate module the element becomes
//! `__krateIsland(id, tier, () => ({ open, setOpen }))`: the client
//! compiler turns the reads of reactive bindings in that getter into
//! signal reads, so the island re-renders when they change (signal props
//! bridge in), and functions pass by reference. The island's tier is the
//! highest tier of the tags in it: a React-tier tag makes the whole
//! subtree a React island, since the two cannot share a tree.
//!
//! `client:fallback="text"` is taken off the element and shown in the host
//! of a React island until it mounts.

use krate_diag::Diagnostic;
use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::symbol::{SymbolFlags, SymbolId};
use sha2::{Digest, Sha256};

use crate::tiers::{Tier, TierAnalyzer};

/// One extracted island.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Island {
    /// Stable id: a hash of the module path and the element's offset.
    pub id: String,
    pub tier: Tier,
    /// The module the element is in, and its offset there.
    pub module: String,
    pub start: u32,
    /// The island module (TSX).
    pub source: String,
    /// The root's attributes the page evaluates (`...` for a spread), in
    /// order; the island receives them as `__props`.
    pub props: Vec<String>,
    /// The caller's bindings the rest of it reads, in order.
    pub captures: Vec<String>,
    /// The captures read only inside event handler and change callback
    /// attributes: a server render never runs them.
    #[serde(default)]
    pub handler_captures: Vec<String>,
    /// `client:fallback` text.
    pub fallback: Option<String>,
    pub deferred: bool,
    /// A Krate island of a server component with children: they stay
    /// server code, rendered into a `<krate-children>` slot the island
    /// module receives as `__slot` (see `js/islands.js` slot).
    #[serde(default)]
    pub slot: bool,
    /// The server parts of a Preact or React island of a server
    /// component (`__s0`, ...): JSX the page renders, which reaches the
    /// island as a slot (see `js/islands-server.js`).
    #[serde(default)]
    pub parts: usize,
}

/// A module after extraction.
#[derive(Clone, Debug, Default)]
pub struct Extracted {
    /// The module's source with its islands replaced, or None when it has
    /// none.
    pub code: Option<String>,
    pub islands: Vec<Island>,
    pub diagnostics: Vec<Diagnostic>,
}

// Match the frontend and client renderer for .js, .cjs and .mjs.
// Preserve TSX as the fallback for virtual modules with no file extension.
pub(crate) fn source_type(path: &str) -> SourceType {
    let st = SourceType::from_path(path).unwrap_or_else(|_| SourceType::tsx());
    st.with_jsx(st.is_jsx() || st.is_javascript())
}

/// Whether an expression contains JSX.
fn has_jsx(e: &Expression<'_>) -> bool {
    struct Find(bool);
    impl<'a> Visit<'a> for Find {
        fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {
            self.0 = true;
        }
        fn visit_jsx_fragment(&mut self, _: &JSXFragment<'a>) {
            self.0 = true;
        }
    }
    let mut f = Find(false);
    f.visit_expression(e);
    f.0
}

/// The import the rewritten module adds.
pub const ISLAND_IMPORT: &str = "import { island as __krateIsland } from \"krate:islands\";\n";

/// The id of the island at `start` in `module`.
pub fn island_id(module: &str, start: u32) -> String {
    let mut h = Sha256::new();
    h.update(module.as_bytes());
    h.update(b":");
    h.update(start.to_string().as_bytes());
    let d = h.finalize();
    d.iter().take(5).map(|b| format!("{b:02x}")).collect()
}

/// An import binding of the module.
struct ImportBinding<'a> {
    symbol: SymbolId,
    local: &'a str,
    source: &'a str,
    /// "default", "*" or the imported name.
    imported: &'a str,
    tier: Tier,
    /// A hydrating Krate component of another module, rendered by a
    /// server component: its instances are Krate islands.
    client: bool,
    /// Where such a component is declared (module, exported name) when the
    /// import reaches it through a re-export. Its island imports it from
    /// there: the re-exporting module may be the server's.
    declared: Option<(String, String)>,
}

impl ImportBinding<'_> {
    /// The tier of the islands its tags start, if any.
    fn island_tier(&self) -> Option<Tier> {
        (self.tier != Tier::Krate || self.client).then_some(self.tier)
    }
}

/// A React client boundary owns its lazy imports and reexports as well
/// as the hooks it calls. Keep these in the same renderer as the client.
fn boundary_tier(tiers: &TierAnalyzer, path: &str) -> Tier {
    let tier = tiers.tier_of_target(path);
    if tier != Tier::Krate
        || krate_frontend::resolve::in_node_modules(path)
        || !crate::tiers::is_script(path)
    {
        return tier;
    }
    // Lazy package imports stay in their own boundary. Only local
    // dependencies can leak through the Krate client compiler.
    let dependency = tiers
        .import_targets(path)
        .iter()
        .filter(|target| {
            !krate_frontend::resolve::in_node_modules(target) && crate::tiers::is_script(target)
        })
        .map(|target| tiers.tier_of_target(target))
        .max()
        .unwrap_or(Tier::Krate);
    let Ok(source) = tiers.read_module(path) else {
        return tier;
    };
    if !source.contains("use client") {
        return tier;
    }
    krate_frontend::with_allocator(|alloc| {
        let st = source_type(path);
        let program = Parser::new(alloc, &source, st).parse().program;
        if !program
            .directives
            .iter()
            .any(|d| d.directive == "use client")
        {
            return tier;
        }
        if dependency != Tier::Krate {
            return dependency;
        }
        // A client component can import a package component through a
        // local re-export. Follow the selected binding, not its siblings.
        let mut required = tier;
        use krate_frontend::graph::{ImportKind, module_info};
        for edge in module_info(&program, &source, path).imports {
            if edge.kind != ImportKind::Static || edge.type_only || edge.elided {
                continue;
            }
            let Some(target) = tiers.resolve(path, &edge.specifier) else {
                continue;
            };
            if krate_frontend::resolve::in_node_modules(&target)
                || !crate::tiers::is_script(&target)
            {
                continue;
            }
            for binding in edge.value_bindings() {
                let (resolved, _) = resolve_reexport(tiers, &target, &binding.imported);
                if resolved != target {
                    required = required.max(tiers.tier_of_target(&resolved));
                }
            }
        }
        required
    })
}

/// One export statement of a module, as far as following names needs it.
#[derive(Debug)]
enum Export {
    /// `export { local as exported } from 'source'`, without type exports.
    From {
        source: String,
        names: Vec<(String, String)>,
    },
    /// A name defined or exported in the module itself.
    Local(String),
    /// `export * from 'source'`.
    Star(String),
}

/// The value exports of a module, in source order. Empty when it does not
/// parse.
#[derive(Debug, Default)]
pub(crate) struct ModuleExports(Vec<Export>);

impl ModuleExports {
    pub(crate) fn parse(path: &str, source: &str) -> Self {
        if !source.contains("export") {
            return Self::default();
        }
        krate_frontend::with_allocator(|alloc| {
            let st = source_type(path);
            let ret = Parser::new(alloc, source, st).parse();
            if ret.diagnostics.has_errors() {
                return Self::default();
            }
            let mut out = Vec::new();
            for stmt in &ret.program.body {
                Self::statement(stmt, &mut out);
            }
            Self(out)
        })
    }

    fn statement(stmt: &Statement<'_>, out: &mut Vec<Export>) {
        match stmt {
            Statement::ExportFromDeclaration(e) if !e.export_kind.is_type() => {
                if let Some(spec) = e.source.value.as_str() {
                    out.push(Export::From {
                        source: spec.to_owned(),
                        names: e
                            .specifiers
                            .iter()
                            .filter(|s| !s.export_kind.is_type())
                            .map(|s| {
                                (
                                    s.exported.name().as_str().to_owned(),
                                    s.local.name().as_str().to_owned(),
                                )
                            })
                            .collect(),
                    });
                }
            }
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::FunctionDeclaration(f) => {
                    out.extend(f.id.iter().map(|id| Export::Local(id.name.to_string())));
                }
                Declaration::ClassDeclaration(c) => {
                    out.extend(c.id.iter().map(|id| Export::Local(id.name.to_string())));
                }
                Declaration::VariableDeclaration(v) => {
                    out.extend(
                        v.declarations
                            .iter()
                            .filter_map(|d| d.id.get_binding_identifier())
                            .map(|id| Export::Local(id.name.to_string())),
                    );
                }
                _ => {}
            },
            Statement::ExportNamedDeclaration(e) if !e.export_kind.is_type() => {
                out.extend(
                    e.specifiers
                        .iter()
                        .filter(|s| !s.export_kind.is_type())
                        .map(|s| Export::Local(s.exported.name().as_str().to_owned())),
                );
            }
            Statement::ExportDefaultDeclaration(_) => {
                out.push(Export::Local("default".to_owned()));
            }
            Statement::ExportAllDeclaration(e) if !e.export_kind.is_type() => {
                if let Some(name) = &e.exported {
                    out.push(Export::Local(name.name().as_str().to_owned()));
                } else if let Some(spec) = e.source.value.as_str() {
                    out.push(Export::Star(spec.to_owned()));
                }
            }
            _ => {}
        }
    }
}

/// Follow named re-exports and star barrels, including a named alias of
/// a default export. A cycle or an unrelated star contributes no binding.
fn resolve_reexport(tiers: &TierAnalyzer, start: &str, imported: &str) -> (String, String) {
    fn find(
        tiers: &TierAnalyzer,
        path: &str,
        name: &str,
        seen: &mut std::collections::BTreeSet<(String, String)>,
        depth: usize,
    ) -> Option<(String, String)> {
        if depth >= 16
            || !seen.insert((path.into(), name.into()))
            || krate_frontend::resolve::in_node_modules(path)
            || !crate::tiers::is_script(path)
        {
            return None;
        }
        let exports = tiers.exports_of(path);
        for export in &exports.0 {
            match export {
                Export::Local(local) if local == name => return Some((path.into(), name.into())),
                Export::From { source, names } => {
                    if let Some((_, imported)) = names.iter().find(|(n, _)| n == name) {
                        let target = tiers.resolve(path, source)?;
                        return find(tiers, &target, imported, seen, depth + 1)
                            .or_else(|| Some((target, imported.clone())));
                    }
                }
                _ => {}
            }
        }
        if name != "default" {
            for export in &exports.0 {
                if let Export::Star(source) = export
                    && let Some(target) = tiers.resolve(path, source)
                    && let Some(found) = find(tiers, &target, name, seen, depth + 1)
                {
                    return Some(found);
                }
            }
        }
        None
    }
    if imported != "*"
        && let Some(found) = find(tiers, start, imported, &mut Default::default(), 0)
    {
        return found;
    }
    (start.to_owned(), imported.to_owned())
}

/// Reports whether a local module without `'use client'` should stay on the
/// server when imported by a server component: either it reaches server-only
/// dependencies, or it is a pure presentation module with no `'use client'`
/// directive and no direct React/client-package imports (other than
/// `lucide-react`, which server components render directly).
pub(crate) fn is_server_only_module(tiers: &TierAnalyzer, path: &str, source: &str) -> bool {
    if source.contains("use client") {
        let has_use_client = krate_frontend::with_allocator(|alloc| {
            let st = source_type(path);
            let ret = Parser::new(alloc, source, st).parse();
            ret.program
                .directives
                .iter()
                .any(|d| d.directive == "use client")
        });
        if has_use_client {
            return false;
        }
    }
    tiers.reaches_server_only(path) || !tiers.has_direct_client_package_import(path)
}

fn is_server_only_component(tiers: &TierAnalyzer, path: &str, source: &str, name: &str) -> bool {
    async_export(path, source, name) || is_server_only_module(tiers, path, source)
}

// An async server component may import package components for its view.
// Those imports do not make the component itself safe to ship.
pub(crate) fn async_export(path: &str, source: &str, name: &str) -> bool {
    if !source.contains("async") {
        return false;
    }
    krate_frontend::with_allocator(|alloc| {
        let st = source_type(path);
        let program = Parser::new(alloc, source, st).parse().program;
        if program
            .directives
            .iter()
            .any(|d| d.directive == "use client")
        {
            return false;
        }
        program.body.iter().any(|stmt| match stmt {
            Statement::ExportDefaultDeclaration(e) if name == "default" => match &e.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => f.r#async,
                ExportDefaultDeclarationKind::ArrowFunctionExpression(a) => a.r#async,
                _ => false,
            },
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::FunctionDeclaration(f) => {
                    f.r#async && f.id.as_ref().is_some_and(|id| id.name == name)
                }
                Declaration::VariableDeclaration(v) => v.declarations.iter().any(|d| {
                    d.id.get_binding_identifier()
                        .is_some_and(|id| id.name == name)
                        && matches!(&d.init, Some(Expression::ArrowFunctionExpression(a)) if a.r#async)
                }),
                _ => false,
            },
            _ => false,
        })
    })
}

#[test]
fn w5a_async_server_exports() {
    let source = "export default async function Cards() {} export function Card() {}";
    assert!(async_export("cards.tsx", source, "default"));
    assert!(!async_export("cards.tsx", source, "Card"));
    assert!(!async_export(
        "cards.tsx",
        "'use client'; export default async () => null",
        "default"
    ));
}

/// Extracts the islands of a module (see the module docs).
pub fn extract(path: &str, source: &str, tiers: &TierAnalyzer) -> Extracted {
    extract_in(path, source, tiers, &|_, _| false, false)
}

/// [`extract`] for a server component module (see
/// [`crate::server_islands`]): an element whose tag is an import for which
/// `client(resolved module, imported name)` holds is a Krate island too.
/// It stays a Krate island whatever tags it contains; the client compiler
/// extracts their islands from the island module.
pub fn extract_with(
    path: &str,
    source: &str,
    tiers: &TierAnalyzer,
    client: &dyn Fn(&str, &str) -> bool,
) -> Extracted {
    extract_in(path, source, tiers, client, true)
}

/// The extraction; `server` for a server component module, whose getters
/// run in the server stub: it writes the root's key on the host.
fn extract_in(
    path: &str,
    source: &str,
    tiers: &TierAnalyzer,
    client: &dyn Fn(&str, &str) -> bool,
    server: bool,
) -> Extracted {
    krate_frontend::with_allocator(|alloc| {
    let st = source_type(path);
    let ret = Parser::new(alloc, source, st).parse();
    if ret.diagnostics.has_errors() {
        // The client compiler reports syntax errors.
        return Extracted::default();
    }
    let program = ret.program;
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&program)
        .semantic;
    let scoping = semantic.scoping();

    let mut imports: Vec<ImportBinding<'_>> = Vec::new();
    for stmt in &program.body {
        let Statement::ImportDeclaration(d) = stmt else {
            continue;
        };
        if d.import_kind.is_type() {
            continue;
        }
        let Some(src) = d.source.value.as_str() else {
            continue;
        };
        let target = tiers.resolve(path, src);
        for spec in d.specifiers.iter().flatten() {
            let (imported, kind_type) = match spec {
                ImportDeclarationSpecifier::ImportSpecifier(s) => {
                    (s.imported.name().as_str(), s.import_kind.is_type())
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => ("default", false),
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => ("*", false),
            };
            if kind_type {
                continue;
            }
            let resolved = target
                .as_deref()
                .map(|t| resolve_reexport(tiers, t, imported));
            let def_path = resolved.as_ref().map(|(p, _)| p.as_str());
            let def_name = resolved.as_ref().map_or(imported, |(_, n)| n.as_str());
            let mut tier = def_path.map_or(Tier::Krate, |t| boundary_tier(tiers, t));
            if server
                && tier == Tier::Preact
                && def_path.is_some_and(|p| {
                    !krate_frontend::resolve::in_node_modules(p)
                        && crate::tiers::is_script(p)
                        && tiers
                            .read_module(p)
                            .is_ok_and(|src| is_server_only_component(tiers, p, &src, def_name))
                })
            {
                tier = Tier::Krate;
            } else if server
                && tier != Tier::Krate
                && def_path.is_some_and(|p| {
                    !krate_frontend::resolve::in_node_modules(p)
                        && crate::tiers::is_script(p)
                        && tiers
                            .read_module(p)
                            .is_ok_and(|src| async_export(p, &src, def_name))
                })
            {
                tier = Tier::Krate;
            }
            let local = spec.local();
            if let Some(symbol) = local.symbol_id.get() {
                let is_client = tier == Tier::Krate
                    && def_name != "*"
                    && def_path.is_some_and(|t| client(t, def_name));
                imports.push(ImportBinding {
                    symbol,
                    local: local.name.as_str(),
                    source: src,
                    imported,
                    tier,
                    client: is_client,
                    declared: resolved.clone().filter(|(p, _)| {
                        is_client
                            && target.as_deref() != Some(p.as_str())
                            && !krate_frontend::resolve::in_node_modules(p)
                    }),
                });
            }
        }
    }
    if !imports.iter().any(|i| i.island_tier().is_some()) {
        return Extracted::default();
    }

    // Candidate elements: those whose tag is an island import.
    let mut finder = Finder {
        scoping,
        imports: &imports,
        found: Vec::new(),
    };
    finder.visit_program(&program);
    let mut found = finder.found;
    found.sort_by_key(|(s, _)| (s.start, std::cmp::Reverse(s.end)));
    // Outermost elements, and those in the server children of a Krate
    // island; an inner tag raises the outer island's tier.
    let mut outer: Vec<(Span, Tier)> = Vec::new();
    let mut parts: Vec<Vec<Span>> = Vec::new();
    // A Krate island's server children (one slot) come first; the other
    // server parts are JSX elements a server component renders in it.
    let server_parts = |span: Span, tier: Tier| -> Vec<Span> {
        let children = (tier == Tier::Krate)
            .then(|| server_children(&semantic, span))
            .flatten();
        let mut out: Vec<Span> = children.into_iter().collect();
        if server {
            out.extend(
                client_server_parts(&semantic, scoping, &imports, span)
                    .into_iter()
                    .filter(|p| children.is_none_or(|c| !(c.start <= p.start && p.end <= c.end))),
            );
        }
        out
    };
    for (span, tier) in found {
        let within = outer
            .iter()
            .enumerate()
            .filter(|(_, (o, _))| o.start <= span.start && span.end <= o.end)
            .max_by_key(|(_, (o, _))| o.start)
            .map(|(i, _)| i);
        match within {
            // In the server children of an island: an island of its own.
            Some(i)
                if parts[i]
                    .iter()
                    .any(|s| s.start <= span.start && span.end <= s.end) =>
            {
                outer.push((span, tier));
                parts.push(server_parts(span, tier));
            }
            // A Krate island keeps its tier: its island module is Krate
            // code, whose own islands the client compiler extracts.
            Some(i) if outer[i].1 == Tier::Krate => {}
            Some(i) => {
                // A tag of a higher tier raises the island's: its server
                // parts are found again for that tier.
                if tier > outer[i].1 {
                    outer[i].1 = tier;
                }
            }
            None => {
                outer.push((span, tier));
                parts.push(server_parts(span, tier));
            }
        }
    }
    let mut out = Extracted::default();
    for node in semantic.nodes().iter() {
        let AstKind::CallExpression(call) = node.kind() else {
            continue;
        };
        if outer
            .iter()
            .any(|(span, _)| span.contains_inclusive(call.span))
        {
            continue;
        }
        let (id, method) = match call.callee.without_parentheses() {
            Expression::Identifier(id) => (id.as_ref(), None),
            Expression::StaticMemberExpression(m) => {
                let Expression::Identifier(id) = m.object.without_parentheses() else {
                    continue;
                };
                (id.as_ref(), Some(m.property.name.as_str()))
            }
            _ => continue,
        };
        let Some(symbol) = id
            .reference_id
            .get()
            .and_then(|r| scoping.get_reference(r).symbol_id())
        else {
            continue;
        };
        let Some(import) = imports
            .iter()
            .find(|i| i.symbol == symbol && i.tier != Tier::Krate)
        else {
            continue;
        };
        let name = method.unwrap_or(if import.imported == "default" {
            import.local
        } else {
            import.imported
        });
        if crate::tiers::is_hook_name(name) {
            let (line, col) = line_col(source, call.span.start);
            out.diagnostics.push(Diagnostic::error(format!("{name} from {} requires a {} component",import.source,import.tier.as_str()))
                .with_code("KR8011").with_span(path,line,col)
                .with_hint("Move the hook call into a component in a separate module and render that component as an island."));
        }
    }
    if outer.is_empty() {
        return out;
    }

    let mut edits: Vec<(Span, String)> = Vec::new();
    // Inner islands first: the server children an outer island keeps
    // carry their getters.
    let mut order: Vec<(Span, Tier, Vec<Span>)> = outer
        .into_iter()
        .zip(parts)
        .map(|((span, tier), parts)| (span, tier, parts))
        .collect();
    order.sort_by_key(|(s, _, _)| std::cmp::Reverse(s.start));
    for (span, tier, parts) in order {
        let Some(el) = element_at(&semantic, span) else {
            continue;
        };
        // A Krate island's server children are one slot (`__slot`); the
        // server parts of a Preact or React island are captures of their
        // own (`__s0`, ...), JSX the page renders and the island places.
        let slot = (tier == Tier::Krate)
            .then(|| server_children(&semantic, span))
            .flatten();
        let pieces: Vec<Span> = parts.iter().copied().filter(|p| Some(*p) != slot).collect();
        // The root's attributes without JSX in them are evaluated by the
        // page, in a getter: the island gets their live values (signal
        // reads re-render it) and functions by reference. The rest of the
        // subtree moves into the island as written, with the caller's
        // bindings it reads passed along.
        let mut props: Vec<String> = Vec::new();
        let mut prop_names: Vec<String> = Vec::new();
        let mut moved: Vec<Span> = Vec::new();
        let mut fallback = None;
        let mut schedule = "";
        // The root's key: hosts of a server component carry it, so a
        // router swap pairs them by it.
        let mut key_expr: Option<String> = None;
        let mut text_edits: Vec<(Span, String)> = Vec::new();
        // Keep the entire sequence together when any expression needs
        // the island runtime. Splitting it reorders spreads and calls.
        let keep_attributes = el.opening_element.attributes.iter().any(|attr| match attr {
            JSXAttributeItem::Attribute(a) => {
                matches!(&a.name,JSXAttributeName::Identifier(n) if n.name=="key")
                    || match &a.value {
                        Some(JSXAttributeValue::ExpressionContainer(c)) => {
                            c.expression.as_expression().is_some_and(has_jsx)
                        }
                        Some(JSXAttributeValue::Element(_) | JSXAttributeValue::Fragment(_)) => {
                            true
                        }
                        _ => false,
                    }
            }
            JSXAttributeItem::SpreadAttribute(sp) => has_jsx(&sp.argument),
        });
        for attr in &el.opening_element.attributes {
            match attr {
                JSXAttributeItem::Attribute(a) => {
                    if let JSXAttributeName::NamespacedName(n) = &a.name
                        && n.namespace.name == "client"
                    {
                        match n.name.name.as_str() {
                            "idle" => schedule = ", \"idle\"",
                            "visible" => schedule = ", \"visible\"",
                            _ => {}
                        }
                        if n.name.name == "fallback"
                            && let Some(JSXAttributeValue::StringLiteral(s)) = &a.value
                        {
                            fallback = s.value.as_str().map(str::to_owned);
                        }
                        text_edits.push((a.span, String::new()));
                        continue;
                    }
                    let name = match &a.name {
                        JSXAttributeName::Identifier(i) => i.name.to_string(),
                        JSXAttributeName::NamespacedName(n) => {
                            format!("{}:{}", n.namespace.name, n.name.name)
                        }
                    };
                    if name == "key" {
                        key_expr = match &a.value {
                            Some(JSXAttributeValue::StringLiteral(l)) => Some(
                                serde_json::to_string(l.value.as_str().unwrap_or(""))
                                    .unwrap_or_default(),
                            ),
                            Some(JSXAttributeValue::ExpressionContainer(c)) => c
                                .expression
                                .as_expression()
                                .filter(|e| !has_jsx(e))
                                .map(|e| {
                                    format!(
                                        "({})",
                                        &source[e.span().start as usize..e.span().end as usize]
                                    )
                                }),
                            _ => None,
                        };
                    }
                    if keep_attributes {
                        continue;
                    }
                    let value = match &a.value {
                        None => Some("true".to_owned()),
                        Some(JSXAttributeValue::StringLiteral(l)) => Some(
                            serde_json::to_string(l.value.as_str().unwrap_or(""))
                                .unwrap_or_default(),
                        ),
                        Some(JSXAttributeValue::ExpressionContainer(c)) => {
                            match c.expression.as_expression() {
                                Some(e) => Some(format!(
                                    "({})",
                                    &source[e.span().start as usize..e.span().end as usize]
                                )),
                                None => Some("undefined".to_owned()),
                            }
                        }
                        Some(_) => None,
                    };
                    if let Some(v) = value {
                        props.push(format!(
                            "{}: {v}",
                            serde_json::to_string(&name).unwrap_or_default()
                        ));
                        prop_names.push(name);
                        moved.push(a.span);
                        text_edits.push((a.span, String::new()));
                    }
                }
                JSXAttributeItem::SpreadAttribute(sp) if !keep_attributes => {
                    props.push(format!(
                        "...({})",
                        &source[sp.argument.span().start as usize..sp.argument.span().end as usize]
                    ));
                    prop_names.push("...".to_owned());
                    moved.push(sp.span);
                    text_edits.push((sp.span, String::new()));
                }
                JSXAttributeItem::SpreadAttribute(_) => {}
            }
        }
        // The bindings the rest of the subtree reads from outside it.
        let mut skip = moved.clone();
        skip.extend(pieces.iter().copied());
        let server_exprs = if server {
            hoistable_server_exprs(el, scoping, &imports, span, &skip, slot)
        } else {
            Vec::new()
        };
        // A shared layout may have both a client wrapper and a server
        // wrapper taking extracted slots (`__s*`) or hoisted server
        // expressions (`__e*`). They have different bindings, so give the
        // server variant a distinct island ID.
        let id = if server && (!pieces.is_empty() || !server_exprs.is_empty()) {
            island_id(&format!("{path}#server-slots"), span.start)
        } else {
            island_id(path, span.start)
        };
        skip.extend(server_exprs.iter().map(|(s, _)| *s));
        let mut refs = FreeRefs {
            scoping,
            span,
            skip,
            slot,
            refs: Vec::new(),
            tags: Vec::new(),
            in_handler: 0,
            read_elsewhere: Vec::new(),
        };
        refs.visit_jsx_element(el);
        let mut island_imports: Vec<String> = Vec::new();
        let mut captures: Vec<String> = Vec::new();
        for (name, sym) in &refs.refs {
            if let Some(imp) = imports.iter().find(|i| i.symbol == *sym) {
                let (spec, imported) = match &imp.declared {
                    Some((module, name)) => (module.clone(), name.as_str()),
                    None => (import_specifier(path, imp.source, tiers), imp.imported),
                };
                let line = match imported {
                    "*" => format!("import * as {} from {spec:?};", imp.local),
                    "default" => format!("import {} from {spec:?};", imp.local),
                    n => format!("import {{ {n} as {} }} from {spec:?};", imp.local),
                };
                if !island_imports.contains(&line) {
                    island_imports.push(line);
                }
            } else if !captures.contains(name) {
                captures.push(name.clone());
            }
        }
        for (name, sym) in &refs.tags {
            if !imports.iter().any(|i| i.symbol == *sym) {
                let (line, col) = line_col(source, span.start);
                out.diagnostics.push(
                    Diagnostic::error(format!(
                        "<{name}> is a component of this module rendered inside an island; it cannot cross into the island's runtime"
                    ))
                    .with_code("KR8007")
                    // As in Go: the page builds and the island renders in
                    // the browser only.
                    .with_severity(krate_diag::Severity::Warning)
                    .with_span(path, line, col)
                    .with_hint(format!("move {name} into its own module, or render it outside the island")),
                );
            }
        }
        if !keep_attributes {
            let name_end = el.opening_element.name.span().end;
            text_edits.push((Span::new(name_end, name_end), " {...__props}".to_owned()));
        }
        // Server children: rendered where the getter is, with the islands
        // in them already replaced.
        let children = slot.map(|s| {
            text_edits.push((s, "{__slot}".to_owned()));
            let inner: Vec<(Span, String)> = edits
                .iter()
                .filter(|(e, _)| s.start <= e.start && e.end <= s.end)
                .cloned()
                .collect();
            format!(", () => (<>{}</>)", apply_edits(source, s, &inner))
        });
        // Server parts: evaluated by the page with the islands in them
        // already replaced, placed in the island where they were.
        let mut piece_props: Vec<String> = Vec::new();
        for (n, p) in pieces.iter().enumerate() {
            let name = format!("__s{n}");
            let in_jsx = semantic
                .nodes()
                .iter()
                .find(|node| matches!(node.kind(), AstKind::JSXElement(e) if e.span == *p))
                .is_some_and(|node| {
                    matches!(
                        semantic.nodes().parent_kind(node.id()),
                        AstKind::JSXElement(_) | AstKind::JSXFragment(_)
                    )
                });
            text_edits.push((
                *p,
                if in_jsx {
                    format!("{{{name}}}")
                } else {
                    name.clone()
                },
            ));
            let inner: Vec<(Span, String)> = edits
                .iter()
                .filter(|(e, _)| p.start <= e.start && e.end <= p.end)
                .cloned()
                .collect();
            piece_props.push(format!("{name}: ({})", apply_edits(source, *p, &inner)));
        }
        let mut expr_props: Vec<String> = Vec::new();
        for (n, (e, guards)) in server_exprs.iter().enumerate() {
            let name = format!("__e{n}");
            text_edits.push((*e, name.clone()));
            let expr = &source[e.start as usize..e.end as usize];
            if guards.is_empty() {
                expr_props.push(format!("{name}: ({expr})"));
            } else {
                let cond = guards
                    .iter()
                    .map(|(g, truthy)| {
                        let s = &source[g.start as usize..g.end as usize];
                        if *truthy {
                            format!("({s})")
                        } else {
                            format!("!({s})")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" && ");
                expr_props.push(format!("{name}: (({cond}) ? ({expr}) : undefined)"));
            }
        }
        let subtree = apply_edits(source, span, &text_edits);
        let mut names = vec!["__props".to_owned()];
        if slot.is_some() {
            names.push("__slot".to_owned());
        }
        names.extend((0..pieces.len()).map(|n| format!("__s{n}")));
        names.extend((0..expr_props.len()).map(|n| format!("__e{n}")));
        names.extend(captures.iter().cloned());
        let module_source = format!(
            "{}\nexport default function KrateIsland(__cap: any) {{\n  const {{ {} }} = __cap;\n  return (\n{subtree}\n  );\n}}\n",
            island_imports.join("\n"),
            names.join(", ")
        );
        // The extracted module bypasses the file transform. Its own JSX
        // needs the island runtime's built-in tags, just like a source file.
        let module_source = if tier == Tier::Preact {
            crate::client::with_builtin_imports("island.tsx", &module_source)
                .unwrap_or(module_source)
        } else {
            module_source
        };
        let schedule = match (&children, schedule) {
            (Some(_), "") => ", undefined",
            _ => schedule,
        };
        let key_part = key_expr
            .as_deref()
            .filter(|_| server)
            .map(|k| format!(", __key: {k}"))
            .unwrap_or_default();
        // A Krate island's parts are server code it places (as its
        // children); a Preact or React island's are props the server stub
        // makes slots of.
        let mut bindings = Vec::new();
        let mut krate_parts = String::new();
        if tier == Tier::Krate {
            if !piece_props.is_empty() {
                krate_parts = format!(
                    "{}, () => ({{ {} }})",
                    if children.is_some() {
                        ""
                    } else {
                        ", undefined"
                    },
                    piece_props.join(", ")
                );
            }
        } else {
            bindings = piece_props;
        }
        bindings.extend(expr_props);
        bindings.extend(captures.iter().cloned());
        let schedule = if !krate_parts.is_empty() && schedule.is_empty() {
            ", undefined"
        } else {
            schedule
        };
        // Server props are read once. Evaluate them in the surrounding
        // async function so an awaited attribute stays in its scope.
        let read = if server { "" } else { "() => " };
        let getter = format!(
            "__krateIsland({id:?}, {:?}, {read}({{ __props: {{ {} }}{}{}{key_part} }}){schedule}{}{krate_parts})",
            tier.as_str(),
            props.join(", "),
            if bindings.is_empty() { "" } else { ", " },
            bindings.join(", "),
            children.as_deref().unwrap_or("")
        );
        let in_jsx = matches!(
            semantic.nodes().parent_kind(el_node_id(&semantic, span)),
            AstKind::JSXElement(_) | AstKind::JSXFragment(_)
        );
        edits.push((
            span,
            if in_jsx {
                format!("{{{getter}}}")
            } else {
                getter
            },
        ));
        out.islands.push(Island {
            id,
            tier,
            module: path.to_owned(),
            start: span.start,
            source: module_source,
            props: prop_names,
            handler_captures: refs
                .refs
                .iter()
                .filter(|(n, s)| captures.contains(n) && !refs.read_elsewhere.contains(s))
                .map(|(n, _)| n.clone())
                .collect(),
            captures,
            fallback,
            deferred: !schedule.is_empty() && schedule != ", undefined",
            slot: slot.is_some(),
            parts: pieces.len(),
        });
    }
    out.islands.sort_by_key(|i| i.start);
    let body = apply_edits(source, Span::new(0, source.len() as u32), &edits);
    let body = prune_imports(&body, st, &imports);
    // Extracted virtual modules bypass the file transform that supplies
    // the server runtime's built-in tags.
    let mut prelude = String::new();
    if server {
        let tags = krate_jseval::implicit_jsx_tags(&semantic)
            .into_iter()
            .collect::<Vec<_>>();
        if !tags.is_empty() {
            prelude = format!(
                "import {{ {} }} from \"@krate/runtime/server\";\n",
                tags.join(", ")
            );
        }
    }
    out.code = Some(format!("{prelude}{ISLAND_IMPORT}{body}"));
    out
    })
}

fn prune_imports(source: &str, st: SourceType, imports: &[ImportBinding<'_>]) -> String {
    use oxc_codegen::{Codegen, Context, Gen};
    let alloc = Allocator::default();
    let parsed = Parser::new(&alloc, source, st).parse();
    if parsed.diagnostics.has_errors() {
        return source.to_owned();
    }
    let mut program = parsed.program;
    let semantic = SemanticBuilder::new().build(&program).semantic;
    let scopes = semantic.scoping();
    let dead: rustc_hash::FxHashSet<_> = imports
        .iter()
        .filter(|i| i.island_tier().is_some())
        .filter_map(|i| scopes.get_root_binding(i.local.into()))
        .filter(|&sym| scopes.get_resolved_references(sym).next().is_none())
        .collect();
    drop(semantic);
    let mut edits = vec![];
    for stmt in &mut program.body {
        let Statement::ImportDeclaration(d) = stmt else {
            continue;
        };
        let Some(specs) = &mut d.specifiers else {
            continue;
        };
        let before = specs.len();
        specs.retain(|spec| {
            !spec
                .local()
                .symbol_id
                .get()
                .is_some_and(|s| dead.contains(&s))
        });
        if specs.len() == before {
            continue;
        }
        let mut code = Codegen::new();
        if !specs.is_empty() {
            stmt.print(&mut code, Context::default());
        }
        edits.push((stmt.span(), code.into_source_text()));
    }
    apply_edits(source, Span::new(0, source.len() as u32), &edits)
}

/// The specifier an island module imports `source` with: files by absolute
/// path (the island module is virtual), also between the files of an
/// installed package, and packages as written.
fn import_specifier(importer: &str, source: &str, tiers: &TierAnalyzer) -> String {
    use krate_frontend::resolve::{in_node_modules, is_bare_specifier};
    match tiers.resolve(importer, source) {
        Some(p) if !is_bare_specifier(source) || !in_node_modules(&p) => p,
        _ => source.to_owned(),
    }
}

pub(crate) fn apply_edits(source: &str, within: Span, edits: &[(Span, String)]) -> String {
    let mut edits: Vec<&(Span, String)> = edits.iter().collect();
    edits.sort_by_key(|(s, _)| s.start);
    let mut out = String::new();
    let mut pos = within.start as usize;
    for (s, text) in edits {
        if (s.start as usize) < pos {
            continue;
        }
        out.push_str(&source[pos..s.start as usize]);
        out.push_str(text);
        pos = s.end as usize;
    }
    out.push_str(&source[pos..within.end as usize]);
    out
}

/// `new` with the line breaks `old` had and `new` lacks, placed at the
/// end of its first opening tag (where JSX ignores whitespace, after the
/// attributes, so they stay on the element's first line) or at the end,
/// so a rewrite keeps the lines below it where they were.
pub(crate) fn keep_lines(old: &str, mut new: String) -> String {
    let missing = old
        .matches('\n')
        .count()
        .saturating_sub(new.matches('\n').count());
    if missing == 0 {
        return new;
    }
    let pad = "\n".repeat(missing);
    match first_tag_end(&new) {
        Some(j) => new.insert_str(j, &pad),
        None => new.push_str(&pad),
    }
    new
}

/// The offset of the `>` or `/>` that closes the first opening tag.
fn first_tag_end(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let start = (0..b.len())
        .find(|&i| b[i] == b'<' && b.get(i + 1).is_some_and(u8::is_ascii_alphabetic))?;
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = start + 1;
    while i < b.len() {
        let c = b[i];
        if let Some(q) = quote {
            if c == b'\\' && depth > 0 {
                i += 1;
            } else if c == q {
                quote = None;
            }
        } else {
            match c {
                b'"' | b'\'' => quote = Some(c),
                b'`' if depth > 0 => quote = Some(c),
                b'{' => depth += 1,
                b'}' => depth = depth.saturating_sub(1),
                b'>' if depth == 0 => {
                    return Some(if b[i - 1] == b'/' { i - 1 } else { i });
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn line_col(source: &str, offset: u32) -> (i64, i64) {
    let before = &source[..(offset as usize).min(source.len())];
    let line = before.matches('\n').count() as i64 + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) as i64 + 1;
    (line, col)
}

fn el_node_id(semantic: &oxc_semantic::Semantic<'_>, span: Span) -> oxc_syntax::node::NodeId {
    semantic
        .nodes()
        .iter()
        .find(|n| matches!(n.kind(), AstKind::JSXElement(e) if e.span == span))
        .map(|n| n.id())
        .expect("element node")
}

fn element_at<'a>(semantic: &oxc_semantic::Semantic<'a>, span: Span) -> Option<&'a JSXElement<'a>> {
    semantic.nodes().iter().find_map(|n| match n.kind() {
        AstKind::JSXElement(e) if e.span == span => Some(e),
        _ => None,
    })
}

/// The symbol a JSX tag's root identifier refers to.
fn tag_symbol(scoping: &Scoping, name: &JSXElementName<'_>) -> Option<SymbolId> {
    let r = match name {
        JSXElementName::IdentifierReference(id) => id,
        JSXElementName::MemberExpression(m) => {
            let mut obj = &m.object;
            loop {
                match obj {
                    JSXMemberExpressionObject::IdentifierReference(r) => break r,
                    JSXMemberExpressionObject::MemberExpression(inner) => obj = &inner.object,
                    JSXMemberExpressionObject::ThisExpression(_) => return None,
                }
            }
        }
        _ => return None,
    };
    r.reference_id
        .get()
        .and_then(|id| scoping.get_reference(id).symbol_id())
}

struct Finder<'s, 'a> {
    scoping: &'s Scoping,
    imports: &'s [ImportBinding<'a>],
    found: Vec<(Span, Tier)>,
}

impl<'a> Visit<'a> for Finder<'_, 'a> {
    fn visit_jsx_element(&mut self, el: &JSXElement<'a>) {
        if let Some(sym) = tag_symbol(self.scoping, &el.opening_element.name)
            && let Some(imp) = self.imports.iter().find(|i| i.symbol == sym)
            && let Some(tier) = imp.island_tier()
        {
            self.found.push((el.span, tier));
        }
        walk::walk_jsx_element(self, el);
    }
}

/// The children of a Krate island element that stay server code (see
/// [`Island::slot`]): from the first child to the last, when one is more
/// than whitespace.
fn server_children(semantic: &oxc_semantic::Semantic<'_>, span: Span) -> Option<Span> {
    let el = element_at(semantic, span)?;
    let blank = |c: &JSXChild<'_>| matches!(c, JSXChild::Text(t) if t.value.trim().is_empty());
    if el.children.iter().all(blank) {
        return None;
    }
    let first = el.children.first()?.span();
    let last = el.children.last()?.span();
    Some(Span::new(first.start, last.end))
}

/// The server parts of a Preact or React island of a server component:
/// the outermost elements in it (below its root) whose tag is a component
/// that is neither an island tag nor a hydrating Krate component, such as
/// a server component of the module or of another one. They stay server
/// code, as children a server component hands a client component do.
fn client_server_parts(
    semantic: &oxc_semantic::Semantic<'_>,
    scoping: &Scoping,
    imports: &[ImportBinding<'_>],
    span: Span,
) -> Vec<Span> {
    struct Parts<'s, 'a> {
        scoping: &'s Scoping,
        imports: &'s [ImportBinding<'a>],
        root: Span,
        out: Vec<Span>,
    }
    impl<'a> Visit<'a> for Parts<'_, 'a> {
        fn visit_jsx_element(&mut self, el: &JSXElement<'a>) {
            if el.span != self.root
                && is_server_tag(self.scoping, self.imports, &el.opening_element.name)
            {
                self.out.push(el.span);
                return;
            }
            walk::walk_jsx_element(self, el);
        }

        fn visit_conditional_expression(&mut self, e: &ConditionalExpression<'a>) {
            let before = self.out.len();
            walk::walk_conditional_expression(self, e);
            if self.out.len() > before {
                // Keep the guard with the server element so a falsy condition
                // (e.g. `user ? <AccountMenu user={user} /> : null`) does not
                // eagerly evaluate the guarded branch on the server.
                self.out.truncate(before);
                self.out.push(e.span);
            }
        }

        fn visit_logical_expression(&mut self, e: &LogicalExpression<'a>) {
            let before = self.out.len();
            walk::walk_logical_expression(self, e);
            if self.out.len() > before {
                self.out.truncate(before);
                self.out.push(e.span);
            }
        }
    }
    let Some(el) = element_at(semantic, span) else {
        return Vec::new();
    };
    let mut p = Parts {
        scoping,
        imports,
        root: span,
        out: Vec::new(),
    };
    p.visit_jsx_element(el);
    p.out
}

/// Whether a tag names a component that renders on the server only: a
/// function of the module, or a Krate component of another module that
/// does not hydrate.
fn is_server_tag(
    scoping: &Scoping,
    imports: &[ImportBinding<'_>],
    name: &JSXElementName<'_>,
) -> bool {
    let JSXElementName::IdentifierReference(r) = name else {
        return false;
    };
    let Some(sym) = tag_symbol(scoping, name) else {
        return false;
    };
    if !r.name.starts_with(|c: char| c.is_ascii_uppercase()) {
        return false;
    }
    match imports.iter().find(|i| i.symbol == sym) {
        Some(imp) => imp.tier == Tier::Krate && !imp.client,
        None => {
            let flags = scoping.symbol_flags(sym);
            flags.contains(SymbolFlags::Function)
                || (flags.intersects(
                    SymbolFlags::BlockScopedVariable | SymbolFlags::FunctionScopedVariable,
                ) && scoping.symbol_scope_id(sym) == scoping.root_scope_id())
        }
    }
}

/// The identifiers a subtree reads that are declared outside it.
struct FreeRefs<'s> {
    scoping: &'s Scoping,
    span: Span,
    /// Parts evaluated by the page (moved attributes).
    skip: Vec<Span>,
    /// Server children (they stay with the page).
    slot: Option<Span>,
    refs: Vec<(String, SymbolId)>,
    /// Tags among them (components).
    tags: Vec<(String, SymbolId)>,
    /// Depth of event handler and change callback attributes.
    in_handler: usize,
    /// Bindings read outside them.
    read_elsewhere: Vec<SymbolId>,
}

impl FreeRefs<'_> {
    fn outside(&self, sym: SymbolId) -> bool {
        let d = self.scoping.symbol_span(sym);
        !(d.start >= self.span.start && d.end <= self.span.end)
    }

    fn note(&mut self, name: &str, sym: SymbolId) {
        if !self.refs.iter().any(|(_, s)| *s == sym) {
            self.refs.push((name.to_owned(), sym));
        }
    }
}

impl<'a> Visit<'a> for FreeRefs<'_> {
    fn visit_jsx_child(&mut self, child: &JSXChild<'a>) {
        if self
            .slot
            .is_some_and(|s| s.contains_inclusive(child.span()))
        {
            return;
        }
        walk::walk_jsx_child(self, child);
    }

    fn visit_jsx_element(&mut self, el: &JSXElement<'a>) {
        if self.skip.contains(&el.span) {
            return;
        }
        walk::walk_jsx_element(self, el);
    }

    fn visit_jsx_attribute_item(&mut self, item: &JSXAttributeItem<'a>) {
        let span = match item {
            JSXAttributeItem::Attribute(a) => a.span,
            JSXAttributeItem::SpreadAttribute(s) => s.span,
        };
        if self.skip.contains(&span) {
            return;
        }
        let handler = matches!(item, JSXAttributeItem::Attribute(a)
            if matches!(&a.name, JSXAttributeName::Identifier(n)
                if crate::app::is_server_noop(n.name.as_str())));
        self.in_handler += usize::from(handler);
        walk::walk_jsx_attribute_item(self, item);
        self.in_handler -= usize::from(handler);
    }

    fn visit_jsx_expression_container(&mut self, c: &JSXExpressionContainer<'a>) {
        if self.skip.contains(&c.span)
            || c.expression
                .as_expression()
                .is_some_and(|e| self.skip.contains(&e.span()))
        {
            return;
        }
        walk::walk_jsx_expression_container(self, c);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if let Some(sym) = id
            .reference_id
            .get()
            .and_then(|r| self.scoping.get_reference(r).symbol_id())
            && self.outside(sym)
            && !self
                .scoping
                .symbol_flags(sym)
                .contains(SymbolFlags::TypeImport)
        {
            self.note(id.name.as_str(), sym);
            if self.in_handler == 0 && !self.read_elsewhere.contains(&sym) {
                self.read_elsewhere.push(sym);
            }
        }
    }

    fn visit_jsx_element_name(&mut self, name: &JSXElementName<'a>) {
        if let JSXElementName::IdentifierReference(id) = name
            && let Some(sym) = id
                .reference_id
                .get()
                .and_then(|r| self.scoping.get_reference(r).symbol_id())
            && self.outside(sym)
            && !self.tags.iter().any(|(_, s)| *s == sym)
        {
            self.tags.push((id.name.to_string(), sym));
        }
        walk::walk_jsx_element_name(self, name);
    }

    fn visit_ts_type_annotation(&mut self, _: &TSTypeAnnotation<'a>) {}
    fn visit_ts_type_reference(&mut self, _: &TSTypeReference<'a>) {}
}

/// Unconditionally evaluated JSX expressions inside a server component's
/// island that only depend on server-side bindings (e.g. `{initials(d.name)}`).
/// Evaluating them on the server passes their plain result (`__e0`) instead of
/// capturing local helper functions into `data-krate-cap` (KR8018).
fn hoistable_server_exprs<'a>(
    el: &JSXElement<'a>,
    scoping: &Scoping,
    imports: &[ImportBinding<'a>],
    span: Span,
    skip: &[Span],
    slot: Option<Span>,
) -> Vec<(Span, Vec<(Span, bool)>)> {
    struct ExprCheck<'s, 'a> {
        scoping: &'s Scoping,
        imports: &'s [ImportBinding<'a>],
        span: Span,
        has_outer: bool,
        disallowed: bool,
    }
    impl<'a> Visit<'a> for ExprCheck<'_, 'a> {
        fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
            let Some(sym) = id
                .reference_id
                .get()
                .and_then(|r| self.scoping.get_reference(r).symbol_id())
            else {
                return;
            };
            if self
                .scoping
                .symbol_flags(sym)
                .contains(SymbolFlags::TypeImport)
            {
                return;
            }
            let d = self.scoping.symbol_span(sym);
            let outside = !(d.start >= self.span.start && d.end <= self.span.end);
            if !outside {
                self.disallowed = true;
                return;
            }
            if self
                .imports
                .iter()
                .any(|i| i.symbol == sym && i.island_tier().is_some())
            {
                self.disallowed = true;
                return;
            }
            self.has_outer = true;
        }
        fn visit_ts_type_annotation(&mut self, _: &TSTypeAnnotation<'a>) {}
        fn visit_ts_type_reference(&mut self, _: &TSTypeReference<'a>) {}
    }

    let is_outer_only = |e: &Expression<'a>| -> (bool, bool) {
        let mut check = ExprCheck {
            scoping,
            imports,
            span,
            has_outer: false,
            disallowed: false,
        };
        check.visit_expression(e);
        (check.has_outer, check.disallowed)
    };

    struct Collector<'s, F> {
        skip: &'s [Span],
        slot: Option<Span>,
        guards: Vec<(Span, bool)>,
        is_outer_only: F,
        out: Vec<(Span, Vec<(Span, bool)>)>,
    }
    impl<'a, F: Fn(&Expression<'a>) -> (bool, bool)> Visit<'a> for Collector<'_, F> {
        fn visit_jsx_child(&mut self, child: &JSXChild<'a>) {
            if self
                .slot
                .is_some_and(|s| s.contains_inclusive(child.span()))
            {
                return;
            }
            walk::walk_jsx_child(self, child);
        }

        fn visit_jsx_element(&mut self, el: &JSXElement<'a>) {
            if self.skip.contains(&el.span) {
                return;
            }
            walk::walk_jsx_element(self, el);
        }

        fn visit_jsx_attribute_item(&mut self, item: &JSXAttributeItem<'a>) {
            let s = match item {
                JSXAttributeItem::Attribute(a) => a.span,
                JSXAttributeItem::SpreadAttribute(sp) => sp.span,
            };
            if self.skip.contains(&s) {
                return;
            }
            if matches!(item, JSXAttributeItem::Attribute(a)
                if matches!(&a.name, JSXAttributeName::Identifier(n)
                    if crate::app::is_server_noop(n.name.as_str())))
            {
                return;
            }
            walk::walk_jsx_attribute_item(self, item);
        }

        fn visit_conditional_expression(&mut self, e: &ConditionalExpression<'a>) {
            if !has_jsx(&e.test) && !(self.is_outer_only)(&e.test).1 {
                self.guards.push((e.test.span(), true));
                self.visit_expression(&e.consequent);
                self.guards.pop();
                self.guards.push((e.test.span(), false));
                self.visit_expression(&e.alternate);
                self.guards.pop();
            }
        }

        fn visit_logical_expression(&mut self, e: &LogicalExpression<'a>) {
            if !has_jsx(&e.left) && !(self.is_outer_only)(&e.left).1 {
                match e.operator {
                    oxc_ast::ast::LogicalOperator::And => {
                        self.guards.push((e.left.span(), true));
                        self.visit_expression(&e.right);
                        self.guards.pop();
                    }
                    oxc_ast::ast::LogicalOperator::Or => {
                        self.guards.push((e.left.span(), false));
                        self.visit_expression(&e.right);
                        self.guards.pop();
                    }
                    oxc_ast::ast::LogicalOperator::Coalesce => {}
                }
            }
        }

        fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}

        fn visit_jsx_expression_container(&mut self, c: &JSXExpressionContainer<'a>) {
            let Some(e) = c.expression.as_expression() else {
                return;
            };
            if has_jsx(e)
                || matches!(
                    e.without_parentheses(),
                    Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_)
                )
            {
                walk::walk_jsx_expression_container(self, c);
                return;
            }
            let (has_outer, disallowed) = (self.is_outer_only)(e);
            if has_outer && !disallowed {
                self.out.push((e.span(), self.guards.clone()));
            }
        }
    }

    let mut c = Collector {
        skip,
        slot,
        guards: Vec::new(),
        is_outer_only,
        out: Vec::new(),
    };
    c.visit_jsx_element(el);
    c.out
}

#[test]
fn javascript_jsx_imports_are_extracted_before_client_compilation() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("node_modules/fake-icon");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"fake-icon","main":"index.js","peerDependencies":{"react":"*"}}"#,
    )
    .unwrap();
    std::fs::write(pkg.join("index.js"), "export function Icon(){return null}").unwrap();
    let navigation = dir.path().join("Nav.js");
    let component = "import { Icon } from 'fake-icon'; export default function Nav(){return <Link href='/'><Icon /></Link>}";
    std::fs::write(&navigation, component).unwrap();
    let tiers = TierAnalyzer::new(Default::default(), vec![]);
    assert_eq!(
        tiers.module_tier(navigation.to_str().unwrap()),
        Tier::Preact
    );
    assert!(
        crate::client::with_builtin_imports("Nav.js", component)
            .unwrap()
            .contains("import { Link }")
    );
    let path = dir.path().join("index.js");
    let page = r#""use client"; import Nav from './Nav'; export default function Page(){return <main><Nav /></main>}"#;
    let result = extract(path.to_str().unwrap(), page, &tiers);
    assert!(result.diagnostics.is_empty());
    assert_eq!(result.islands.len(), 1);
    assert_eq!(result.islands[0].tier, Tier::Preact);
    assert!(!result.code.unwrap().contains("from './Nav'"));
    assert!(!source_type("model.ts").is_jsx());
}

#[test]
fn w5a_shared_layout_distinguishes_server_slots() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("node_modules/provider");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"provider","main":"index.js","peerDependencies":{"react":"*"}}"#,
    )
    .unwrap();
    std::fs::write(
        pkg.join("index.js"),
        "export default function Provider(p) {return p.children}",
    )
    .unwrap();
    let path = dir.path().join("_layout.tsx");
    let path = path.to_string_lossy();
    let source = "import Provider from 'provider'; function Frame(p) {return <main>{p.children}</main>} export default function Layout({children}) {return <Provider><Frame>{children}</Frame></Provider>}";
    let tiers = TierAnalyzer::new(Default::default(), vec![]);
    let client = extract(&path, source, &tiers);
    let server = extract_with(&path, source, &tiers, &|_, _| false);
    let link = source.replace("<Frame>{children}</Frame>", "<Link href='/' />");
    let linked = extract_with(&path, &link, &tiers, &|_, _| false);
    assert!(linked.islands[0].source.contains("import { Link }"));
    assert_ne!(client.islands[0].id, server.islands[0].id);
    assert!(server.islands[0].source.contains("__s0"));
}

#[test]
fn server_island_hoists_helper_call_expressions() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("node_modules/avatar-ui");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"avatar-ui","main":"index.js","peerDependencies":{"react":"*"}}"#,
    )
    .unwrap();
    std::fs::write(
        pkg.join("index.js"),
        "export function Avatar(p) {return p.children}\nexport function AvatarFallback(p) {return p.children}",
    )
    .unwrap();
    let path = dir.path().join("featured.tsx");
    let path = path.to_string_lossy();
    let source = "import { Avatar, AvatarFallback } from 'avatar-ui';\nconst initials = (name: string) => name.slice(0, 2);\nexport function Featured({ d }: { d: { name: string } }) {\n  return <Avatar><AvatarFallback>{initials(d.name)}</AvatarFallback></Avatar>;\n}\n";
    let tiers = TierAnalyzer::new(Default::default(), vec![]);
    let out = extract_with(&path, source, &tiers, &|_, _| false);
    assert_eq!(out.islands.len(), 1);
    let rewritten = out.code.expect("rewritten");
    assert!(
        rewritten.contains("__e0: (initials(d.name))"),
        "expected hoisted helper call in rewritten server code, got:\n{rewritten}"
    );
    assert!(
        !out.islands[0].captures.iter().any(|c| c == "initials"),
        "local helper function should not be captured: {:?}",
        out.islands[0].captures
    );
    assert!(
        out.islands[0].source.contains("{__e0}"),
        "island should read __e0, got:\n{}",
        out.islands[0].source
    );
}

#[test]
fn server_island_hoists_guarded_helper_call_expressions() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("node_modules/btn-ui");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"btn-ui","main":"index.js","peerDependencies":{"react":"*"}}"#,
    )
    .unwrap();
    std::fs::write(pkg.join("index.js"), "export function Button(p) {return p.children}").unwrap();
    let path = dir.path().join("pager.tsx");
    let path = path.to_string_lossy();
    let source = "import { Button } from 'btn-ui';\nfunction href(p: number) { return '?page=' + p; }\nexport function Pager({ data }: { data: { page: number } }) {\n  return <Button>{data.page > 1 ? <a href={href(data.page - 1)}>Prev</a> : <span>Prev</span>}</Button>;\n}\n";
    let tiers = TierAnalyzer::new(Default::default(), vec![]);
    let out = extract_with(&path, source, &tiers, &|_, _| false);
    assert_eq!(out.islands.len(), 1);
    let rewritten = out.code.expect("rewritten");
    assert!(
        rewritten.contains("__e0: (((data.page > 1)) ? (href(data.page - 1)) : undefined)"),
        "expected guarded hoisted helper call in rewritten server code, got:\n{rewritten}"
    );
    assert!(
        !out.islands[0].captures.iter().any(|c| c == "href"),
        "local helper function should not be captured: {:?}",
        out.islands[0].captures
    );
}

#[test]
fn client_boundary_through_star_and_default_reexports() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("node_modules/ui");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"ui","main":"index.js","peerDependencies":{"react":"*"}}"#,
    )
    .unwrap();
    std::fs::write(pkg.join("index.js"), "export function Box() {return null}").unwrap();
    for (file, source) in [
        (
            "index.ts",
            "export * from './loop'; export * from './view';",
        ),
        ("loop.ts", "export * from './index';"),
        ("view.ts", "export {default as Screen} from './screen';"),
        (
            "screen.tsx",
            "'use client'; import { Button } from './ui'; export default function Screen() { return <Button/>; }",
        ),
        ("ui.ts", "export {Button} from './button';"),
        (
            "button.tsx",
            "'use client'; import {Box} from 'ui'; export function Button(){return <Box/>}",
        ),
    ] {
        std::fs::write(dir.path().join(file), source).unwrap();
    }
    let path = dir.path().join("page.tsx");
    let tiers = TierAnalyzer::new(Default::default(), vec![]);
    let out = extract_with(
        &path.to_string_lossy(),
        "import {Screen} from './index'; export default function Page(){return <Screen/>}",
        &tiers,
        &|_, _| false,
    );
    assert_eq!(out.islands.len(), 1, "{out:?}");
    assert_eq!(out.islands[0].tier, Tier::Preact);

    // A default import can reach the same button through a default
    // re-export. A type-only reference must not promote the boundary.
    std::fs::write(
        dir.path().join("default.ts"),
        "export {Button as default} from './button';",
    )
    .unwrap();
    for (name, import, body, expected) in [
        ("default", "import Button", "<Button/>", Tier::Preact),
        ("type", "import type Button", "<span/>", Tier::Krate),
    ] {
        let path = dir.path().join(format!("{name}-client.tsx"));
        std::fs::write(
            &path,
            format!("'use client'; {import} from './default'; export default function Screen() {{return {body};}}"),
        )
        .unwrap();
        assert_eq!(boundary_tier(&tiers, path.to_str().unwrap()), expected);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_followed_through_barrels() {
        let dir = tempfile::tempdir().unwrap();
        let root = krate_diag::paths::canonicalize(dir.path()).unwrap();
        let file = |name: &str, text: &str| {
            let p = root.join(name);
            std::fs::write(&p, text).unwrap();
            p.to_string_lossy().into_owned()
        };
        let card = file(
            "card.tsx",
            "export function Card() { return null }\nexport const a = 1, b = 2;\nexport default class X {}",
        );
        let types = file(
            "types.ts",
            "export type Card = string;\nexport const T = 1;",
        );
        let barrel = file(
            "index.ts",
            "export type { Card } from './types';\nexport { Card as Box, default as X } from './card';\nexport { Gone } from './missing';\nexport * from './types';\nexport * from './card';\nconst own = 1;\nexport { own };",
        );
        let tiers = TierAnalyzer::new(krate_frontend::Resolver::new(), vec![]);
        let at = |name: &str| resolve_reexport(&tiers, &barrel, name);
        assert_eq!(at("Box"), (card.clone(), "Card".into()));
        assert_eq!(at("X"), (card.clone(), "default".into()));
        assert_eq!(at("Card"), (card.clone(), "Card".into()));
        assert_eq!(at("T"), (types, "T".into()));
        for name in ["own", "Gone", "nothing", "*"] {
            assert_eq!(at(name), (barrel.clone(), name.into()));
        }
        // An edit is seen once the module is invalidated.
        std::fs::write(&barrel, "export const Box = 1;").unwrap();
        tiers.invalidate(&[barrel.clone().into()]);
        assert_eq!(at("Box"), (barrel.clone(), "Box".into()));
    }
}
