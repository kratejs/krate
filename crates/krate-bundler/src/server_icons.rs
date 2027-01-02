//! `<Icon>` in server bundles: pages rendered per request, and async pages
//! rendered at build time.
//!
//! The static render inlines an icon when it meets the tag. A server bundle
//! renders later, without the icon caches or the network, so it carries the
//! icons its modules can name: [`MODULE`] has the tag and a table, filled
//! ([`fill`]) once the bundle is made and its modules are known.
//!
//! A name written on the tag (also as the branches of a condition) must
//! exist. For a computed one (`<Icon name={item.icon} />`) the table gets
//! the strings the modules write under that name: `icon: "lucide:home"`,
//! `<Row icon="lucide:home" />`, `const icon = ..`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use krate_diag::Diagnostic;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;

use crate::app::{AppConfig, CompiledPage, Page};
use crate::bundler::BundleOutput;
use crate::client::ClientCompiler;

/// The module server bundles take the `Icon` tag from.
pub(crate) const MODULE: &str = "krate:server-icons";

const TABLE: &str = "\"__KRATE_SERVER_ICONS__\"";

/// The markup is the static render's (krate-build's icons): the source's own
/// attributes, then the tag's.
pub(crate) const SOURCE: &str = r#"import { jsx } from "@krate/runtime/server";
const icons = ["__KRATE_SERVER_ICONS__"];
const missing = new Set();
export function Icon(props) {
  const table = Object(icons[0]);
  if (!Object.hasOwn(table, props.name)) {
    if (props.name && !missing.has(props.name)) {
      missing.add(props.name);
      console.warn("[krate] <Icon name=" + JSON.stringify(props.name) + ">: the build did not find this name in the code of the page, so the icon is empty");
    }
    return jsx("span", {});
  }
  const [base, html] = table[props.name];
  const attrs = Object.fromEntries(base);
  for (const key of Object.keys(props)) {
    if (key === "name" || key === "children" || props[key] === undefined) continue;
    for (const name of key === "size" ? ["width", "height"] : [key]) {
      delete attrs[name];
      attrs[name] = props[key];
    }
  }
  attrs.dangerouslySetInnerHTML = { __html: html };
  return jsx("svg", attrs);
}
"#;

/// An icon for the table.
#[derive(Clone, Debug)]
pub struct ServerIcon {
    /// Attributes of its `<svg>`, in order.
    pub attrs: Vec<(String, String)>,
    /// The sanitized markup inside.
    pub inner: String,
    /// The project file it comes from.
    pub file: Option<PathBuf>,
}

/// Puts the icons into the files of a server bundle. Returns the project
/// files they come from.
pub(crate) fn fill(
    cfg: &AppConfig,
    pages: &[&CompiledPage],
    out: &mut BundleOutput,
    compiler: &Arc<ClientCompiler>,
) -> Result<Vec<String>, Vec<Diagnostic>> {
    let Some(hooks) = &cfg.hooks else {
        return Ok(Vec::new());
    };
    let holds = |contents: &[u8]| contents.windows(TABLE.len()).any(|w| w == TABLE.as_bytes());
    if !out.files.iter().any(|f| holds(&f.contents)) {
        return Ok(Vec::new());
    }
    // The bundle has the server form of the modules with islands, under
    // their own path: it does not list them as files.
    let modules: BTreeSet<&String> = out
        .watch_files
        .iter()
        .chain(pages.iter().flat_map(|p| {
            let forms = p.server_islands.iter().flat_map(|a| a.sources.keys());
            p.modules.iter().chain(forms)
        }))
        .collect();
    let sources: Vec<(String, String)> = modules
        .into_iter()
        .filter(|p| is_scanned(p, compiler))
        .filter_map(|p| Some((p.clone(), compiler.read(p).ok()?)))
        .collect();
    let names = names_in(&sources);
    // The names the build could compute.
    let mut possible: BTreeSet<&String> = names.possible.values().flatten().collect();
    let rendered = pages.iter().flat_map(|p| &p.rendered_icons);
    possible.extend(rendered.map(|(_, n)| n));
    let pages: Vec<&Page> = pages.iter().map(|p| &p.page).collect();
    let mut table: BTreeMap<String, (Vec<(String, String)>, String)> = BTreeMap::new();
    let mut files = Vec::new();
    let mut errors = Vec::new();
    let mut add = |name: &str, icon: ServerIcon| {
        files.extend(icon.file.map(|f| f.to_string_lossy().into_owned()));
        table.insert(name.to_owned(), (icon.attrs, icon.inner));
    };
    for (name, uses) in &names.written {
        match hooks.server_icon(&pages, name) {
            Ok(Some(icon)) => add(name, icon),
            Ok(None) => {}
            Err(msg) => errors.extend(
                uses.iter()
                    // A package's own icons are not the project's to fix.
                    .filter(|(p, _, _)| !krate_frontend::resolve::in_node_modules(p))
                    .map(|(path, line, col)| {
                        Diagnostic::error(format!(
                            "<Icon name={name:?}> could not be resolved: {msg}"
                        ))
                        .with_code("KR8840")
                        .with_span(path.as_str(), *line, *col)
                        .with_hint("add icons/<name>.svg for a local icon, or check the set:name (such as lucide:home) and access to api.iconify.design; fetched icons are cached under .krate/cache/icons")
                    }),
            ),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    for name in possible {
        if !names.written.contains_key(name)
            && let Ok(Some(icon)) = hooks.server_icon(&pages, name)
        {
            add(name, icon);
        }
    }
    let json = serde_json::to_string(&table).unwrap_or_else(|_| "{}".into());
    for f in &mut out.files {
        if holds(&f.contents) {
            let text = String::from_utf8_lossy(&f.contents).replace(TABLE, &json);
            f.contents = text.into_bytes();
        }
    }
    Ok(files)
}

/// The project's modules and data, and the source an installed Krate
/// package ships.
pub(crate) fn is_scanned(path: &str, compiler: &ClientCompiler) -> bool {
    std::path::Path::new(path).is_absolute()
        && (path.ends_with(".json") || krate_ir::modules::is_source_path(path))
        && (!krate_frontend::resolve::in_node_modules(path)
            || crate::client::is_krate_package_source(compiler.tiers(), path))
}

#[derive(Debug, Default)]
struct Names {
    /// Written on a tag, with where (file, line, column).
    written: BTreeMap<String, Vec<(String, i64, i64)>>,
    /// What a computed name can be, by the module that has it.
    possible: BTreeMap<String, BTreeSet<String>>,
}

/// What the computed names in `sources` can be, by the module that has them.
pub(crate) fn possible_names(sources: &[(String, String)]) -> BTreeMap<String, BTreeSet<String>> {
    names_in(sources).possible
}

fn names_in(sources: &[(String, String)]) -> Names {
    let mut names = Names::default();
    // The names computed ones are read from, until no new one turns up:
    // `({ icon: name }) => <Icon name={name} />` reads `icon`.
    let mut keys: BTreeSet<String> = BTreeSet::new();
    for (path, source) in sources {
        if source.contains("Icon") && !path.ends_with(".json") {
            scan(path, source, |scan| {
                for (name, at) in scan.written {
                    let (line, col) = crate::islands::line_col(source, at);
                    names
                        .written
                        .entry(name)
                        .or_default()
                        .push((path.clone(), line, col));
                }
                keys.extend(scan.keys);
            });
        }
    }
    let mut done = 0;
    while keys.len() > done {
        done = keys.len();
        names.possible.clear();
        for (path, source) in sources {
            let possible = names.possible.entry(path.clone()).or_default();
            if !keys.iter().any(|k| source.contains(k.as_str())) {
                continue;
            }
            if path.ends_with(".json") {
                if let Ok(v) = serde_json::from_str(source) {
                    json_values(&v, &keys, false, possible);
                }
                continue;
            }
            let mut found = Values {
                keys: &keys,
                more: BTreeSet::new(),
                values: BTreeSet::new(),
            };
            parse(path, source, |program, _| found.visit_program(program));
            possible.extend(found.values);
            let more = found.more;
            keys.extend(more);
        }
    }
    names
}

fn parse(path: &str, source: &str, f: impl FnOnce(&Program<'_>, &Scoping)) {
    let alloc = oxc_allocator::Allocator::default();
    let st = crate::islands::source_type(path);
    let ret = oxc_parser::Parser::new(&alloc, source, st).parse();
    if ret.diagnostics.has_errors() {
        return;
    }
    let semantic = oxc_semantic::SemanticBuilder::new()
        .build(&ret.program)
        .semantic;
    f(&ret.program, semantic.scoping());
}

fn scan(path: &str, source: &str, f: impl FnOnce(Tags<'_>)) {
    parse(path, source, |program, scoping| {
        let mut tags = Tags {
            scoping,
            imported: BTreeSet::new(),
            written: Vec::new(),
            keys: BTreeSet::new(),
        };
        for stmt in &program.body {
            if let Statement::ImportDeclaration(d) = stmt
                && d.source.value == "@krate/runtime"
            {
                for s in d.specifiers.iter().flatten() {
                    if let ImportDeclarationSpecifier::ImportSpecifier(s) = s
                        && s.imported.name() == "Icon"
                    {
                        tags.imported.insert(s.local.symbol_id());
                    }
                }
            }
        }
        tags.visit_program(program);
        f(tags);
    });
}

/// Finds the `<Icon>` tags and their names.
struct Tags<'s> {
    scoping: &'s Scoping,
    /// `Icon` imported from @krate/runtime; it is a global otherwise.
    imported: BTreeSet<oxc_syntax::symbol::SymbolId>,
    written: Vec<(String, u32)>,
    keys: BTreeSet<String>,
}

impl Tags<'_> {
    fn is_icon(&self, id: &IdentifierReference<'_>) -> bool {
        let symbol = id
            .reference_id
            .get()
            .and_then(|r| self.scoping.get_reference(r).symbol_id());
        match symbol {
            Some(s) => self.imported.contains(&s),
            None => id.name == "Icon",
        }
    }
}

impl<'a> Visit<'a> for Tags<'_> {
    fn visit_jsx_opening_element(&mut self, el: &JSXOpeningElement<'a>) {
        if let JSXElementName::IdentifierReference(id) = &el.name
            && self.is_icon(id)
        {
            for item in &el.attributes {
                match item {
                    // `<Icon {...props} />` takes its name from them.
                    JSXAttributeItem::SpreadAttribute(_) => {
                        self.keys.insert("name".into());
                    }
                    JSXAttributeItem::Attribute(a) if attribute_is(a, "name") => {
                        let at = a.span.start;
                        let mut written = BTreeSet::new();
                        if let Some(JSXAttributeValue::ExpressionContainer(c)) = &a.value {
                            if let Some(e) = c.expression.as_expression() {
                                strings(e, &mut written, &mut self.keys);
                            }
                        } else if let Some(JSXAttributeValue::StringLiteral(s)) = &a.value {
                            written.extend(s.value.as_str().map(str::to_owned));
                        }
                        self.written.extend(written.into_iter().map(|n| (n, at)));
                    }
                    JSXAttributeItem::Attribute(_) => {}
                }
            }
        }
        walk::walk_jsx_opening_element(self, el);
    }
}

fn attribute_is(a: &JSXAttribute<'_>, name: &str) -> bool {
    matches!(&a.name, JSXAttributeName::Identifier(i) if i.name == name)
}

/// The strings an expression can be, and the names it reads others from:
/// `icon` for `icon`, `item.icon` and `icon[kind]`.
fn strings(e: &Expression<'_>, out: &mut BTreeSet<String>, keys: &mut BTreeSet<String>) {
    match e {
        Expression::StringLiteral(s) => out.extend(s.value.as_str().map(str::to_owned)),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
            out.extend(t.quasis.iter().filter_map(|q| {
                let cooked = q.value.cooked.as_ref()?;
                Some(cooked.as_str()?.to_owned())
            }));
        }
        Expression::ConditionalExpression(c) => {
            strings(&c.consequent, out, keys);
            strings(&c.alternate, out, keys);
        }
        Expression::LogicalExpression(l) => {
            strings(&l.left, out, keys);
            strings(&l.right, out, keys);
        }
        Expression::ParenthesizedExpression(p) => strings(&p.expression, out, keys),
        Expression::TSAsExpression(t) => strings(&t.expression, out, keys),
        Expression::TSSatisfiesExpression(t) => strings(&t.expression, out, keys),
        Expression::TSNonNullExpression(t) => strings(&t.expression, out, keys),
        Expression::Identifier(id) if id.name != "undefined" => {
            keys.insert(id.name.to_string());
        }
        Expression::StaticMemberExpression(m) => {
            keys.insert(m.property.name.to_string());
        }
        Expression::ComputedMemberExpression(m) => match &m.expression {
            Expression::StringLiteral(s) => keys.extend(s.value.as_str().map(str::to_owned)),
            _ => strings(&m.object, &mut BTreeSet::new(), keys),
        },
        Expression::ChainExpression(c) => match &c.expression {
            ChainElement::StaticMemberExpression(m) => {
                keys.insert(m.property.name.to_string());
            }
            ChainElement::ComputedMemberExpression(m) => {
                strings(&m.object, &mut BTreeSet::new(), keys);
            }
            _ => {}
        },
        _ => {}
    }
}

/// Whether a string can name an icon: `set:name`, or one of the project's.
fn is_name(s: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && p.len() <= 64
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    };
    match s.split_once(':') {
        Some((set, name)) => part(set) && part(name),
        None => part(s),
    }
}

/// Finds the strings written under the names computed icons read.
struct Values<'k> {
    keys: &'k BTreeSet<String>,
    more: BTreeSet<String>,
    values: BTreeSet<String>,
}

impl Values<'_> {
    /// A value with one of the names: a string, or the object or list a
    /// computed name picks from.
    fn take(&mut self, e: &Expression<'_>) {
        match e {
            Expression::ObjectExpression(o) => {
                for p in &o.properties {
                    if let ObjectPropertyKind::ObjectProperty(p) = p {
                        self.take(&p.value);
                    }
                }
            }
            Expression::ArrayExpression(a) => {
                for e in a.elements.iter().filter_map(|e| e.as_expression()) {
                    self.take(e);
                }
            }
            Expression::ParenthesizedExpression(p) => self.take(&p.expression),
            Expression::TSAsExpression(t) => self.take(&t.expression),
            Expression::TSSatisfiesExpression(t) => self.take(&t.expression),
            _ => {
                let mut found = BTreeSet::new();
                strings(e, &mut found, &mut self.more);
                self.values.extend(found.into_iter().filter(|s| is_name(s)));
            }
        }
    }

    fn has(&self, key: &str) -> bool {
        self.keys.contains(key)
    }
}

impl<'a> Visit<'a> for Values<'_> {
    fn visit_object_property(&mut self, p: &ObjectProperty<'a>) {
        if p.key
            .static_name()
            .is_some_and(|k| k.as_str().is_some_and(|k| self.has(k)))
        {
            self.take(&p.value);
        }
        walk::walk_object_property(self, p);
    }

    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let Some(id) = d.id.get_binding_identifier()
            && self.has(&id.name)
            && let Some(init) = &d.init
        {
            self.take(init);
        }
        walk::walk_variable_declarator(self, d);
    }

    fn visit_jsx_opening_element(&mut self, el: &JSXOpeningElement<'a>) {
        // An element's own attributes (`<input name="email">`) name nothing.
        if !matches!(el.name, JSXElementName::Identifier(_)) {
            for item in &el.attributes {
                if let JSXAttributeItem::Attribute(a) = item
                    && let JSXAttributeName::Identifier(name) = &a.name
                    && self.has(&name.name)
                {
                    match &a.value {
                        Some(JSXAttributeValue::StringLiteral(s)) => {
                            self.values
                                .extend(s.value.as_str().filter(|s| is_name(s)).map(str::to_owned));
                        }
                        Some(JSXAttributeValue::ExpressionContainer(c)) => {
                            if let Some(e) = c.expression.as_expression() {
                                self.take(e);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        walk::walk_jsx_opening_element(self, el);
    }

    /// `({ icon: name = "lucide:dot" })`: `name` is `icon`, or the default.
    fn visit_binding_property(&mut self, p: &BindingProperty<'a>) {
        let (id, default) = match &p.value {
            BindingPattern::AssignmentPattern(a) => {
                (a.left.get_binding_identifier(), Some(&a.right))
            }
            other => (other.get_binding_identifier(), None),
        };
        if id.is_some_and(|id| self.has(&id.name)) {
            if let Some(key) = p.key.static_name()
                && let Some(key) = key.as_str()
            {
                self.more.insert(key.to_owned());
            }
            if let Some(default) = default {
                self.take(default);
            }
        }
        walk::walk_binding_property(self, p);
    }
}

fn json_values(
    v: &serde_json::Value,
    keys: &BTreeSet<String>,
    under: bool,
    out: &mut BTreeSet<String>,
) {
    match v {
        serde_json::Value::String(s) if under && is_name(s) => {
            out.insert(s.clone());
        }
        serde_json::Value::Array(a) => {
            for v in a {
                json_values(v, keys, under, out);
            }
        }
        serde_json::Value::Object(o) => {
            for (k, v) in o {
                json_values(v, keys, keys.contains(k), out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(files: &[(&str, &str)]) -> (Vec<String>, Vec<String>) {
        let sources: Vec<_> = files
            .iter()
            .map(|(p, s)| ((*p).to_owned(), (*s).to_owned()))
            .collect();
        let n = names_in(&sources);
        (
            n.written.into_keys().collect(),
            n.possible
                .into_values()
                .flatten()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        )
    }

    #[test]
    fn names_written_on_the_tag() {
        let (written, possible) = names(&[(
            "/p/a.tsx",
            r#"import { Icon as I } from "@krate/runtime";
export const A = (p: any) => <p><Icon name="lucide:a" /><I name={p.on ? "b" : `lucide:c`} /></p>;"#,
        )]);
        assert_eq!(written, ["b", "lucide:a", "lucide:c"]);
        assert!(possible.is_empty(), "{possible:?}");
    }

    #[test]
    fn a_component_named_icon_is_not_the_tag() {
        let (written, _) = names(&[(
            "/p/a.tsx",
            r#"import { Icon } from "./own"; export const A = () => <Icon name="lucide:a" />;"#,
        )]);
        assert!(written.is_empty(), "{written:?}");
    }

    #[test]
    fn computed_names_come_from_what_has_that_name() {
        let (written, possible) = names(&[
            (
                "/p/row.tsx",
                r#"export function Row({ icon: glyph = "lucide:dot", name }: any) { return <li><Icon name={glyph} /><input name="email" />{name}</li>; }
export const Kind = ({ kind }: any) => <Icon name={KINDS[kind]!} />;
const KINDS = { ok: "lucide:check", bad: "lucide:x" } as const;"#,
            ),
            (
                "/p/nav.ts",
                r#"export const nav = [{ href: "/a", icon: "lucide:home", title: "x:y" }, { icon: open ? "star" : "lucide:moon" }];"#,
            ),
            ("/p/more.json", r#"[{"icon": "lucide:json", "id": "a:b"}]"#),
            (
                "/p/page.tsx",
                r#"export default () => <Row icon="lucide:user" name="lucide:no" />;"#,
            ),
        ]);
        assert!(written.is_empty(), "{written:?}");
        assert_eq!(
            possible,
            [
                "lucide:check",
                "lucide:dot",
                "lucide:home",
                "lucide:json",
                "lucide:moon",
                "lucide:user",
                "lucide:x",
                "star"
            ]
        );
    }

    #[test]
    fn spread_props_name_the_icon() {
        let (_, possible) = names(&[(
            "/p/a.tsx",
            r#"const Glyph = (p: any) => <Icon {...p} />; export default () => <Glyph name="lucide:a" />;"#,
        )]);
        assert_eq!(possible, ["lucide:a"]);
    }
}
