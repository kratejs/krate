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

use std::collections::BTreeSet;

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

use crate::prop_events::Needs;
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
    /// Its component is behind `lazy(() => import(..))`.
    #[serde(default)]
    pub lazy: bool,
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
    /// When it, or a part of it, needs the browser, by part.
    needs: Vec<(String, Needs)>,
    /// Bound by `lazy(() => import(..))`, not by an import.
    lazy: bool,
    /// The parts of it that are one (`Trigger` for `<Panel.Trigger>`, also
    /// of a namespace import).
    client_parts: Vec<String>,
    /// Where such a component is declared (module, exported name) when the
    /// import reaches it through a re-export. Its island imports it from
    /// there: the re-exporting module may be the server's.
    declared: Option<(String, String)>,
}

impl ImportBinding<'_> {
    /// Whether any of its tags starts an island.
    fn has_islands(&self) -> bool {
        self.tier != Tier::Krate || self.client || !self.client_parts.is_empty()
    }

    /// The tier of the islands a tag of it starts, if any: `part` is what
    /// follows the import's name in the tag, "" for the import itself.
    fn island_tier(&self, part: &str) -> Option<Tier> {
        let client = if part.is_empty() {
            self.client
        } else {
            self.client_parts.iter().any(|p| p == part)
        };
        (self.tier != Tier::Krate || client).then_some(self.tier)
    }

    /// Whether `part` of it has something to run in the browser with these
    /// props.
    fn runs(&self, part: &str, passed: &[&str]) -> bool {
        let needs = self.needs.iter().find(|(p, _)| p == part);
        needs.is_none_or(|(_, n)| n.browser(passed))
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
        let dependency = tiers.client_dependency_tier(path);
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
    /// A name declared in the module, or imported and exported again.
    Local { exported: String, local: String },
    /// `export * from 'source'`.
    Star(String),
    /// `export * as name from 'source'`.
    Namespace { exported: String, source: String },
}

/// What a part of a compound component is: `Panel.Trigger = PanelTrigger`,
/// `Object.assign(Panel, { Trigger: PanelTrigger })` or a property of
/// `const Panel = { Trigger: PanelTrigger }`.
#[derive(Debug)]
struct Part {
    owner: String,
    name: String,
    /// The binding it is; None for any other expression.
    value: Option<String>,
}

/// The value exports of a module, in source order, its imports and the
/// parts of its compound components. Empty when it does not parse.
#[derive(Debug, Default)]
pub(crate) struct ModuleExports {
    exports: Vec<Export>,
    /// local name, source, imported name ("default", "*" or a name).
    imports: Vec<(String, String, String)>,
    parts: Vec<Part>,
    /// Bindings that are the result of a call (`const Card = withTheme(Box)`),
    /// with the names it reads: the function and its arguments.
    made: Vec<(String, Vec<String>)>,
}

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
            let mut out = Self::default();
            for stmt in &ret.program.body {
                out.statement(stmt);
            }
            out
        })
    }

    fn local(&mut self, exported: &str, local: &str) {
        self.exports.push(Export::Local {
            exported: exported.to_owned(),
            local: local.to_owned(),
        });
    }

    fn declaration(&mut self, d: &Declaration<'_>, exported: bool) {
        match d {
            Declaration::FunctionDeclaration(f) if exported => {
                if let Some(id) = &f.id {
                    self.local(&id.name, &id.name);
                }
            }
            Declaration::ClassDeclaration(c) if exported => {
                if let Some(id) = &c.id {
                    self.local(&id.name, &id.name);
                }
            }
            Declaration::VariableDeclaration(v) => self.variables(v, exported),
            _ => {}
        }
    }

    fn variables(&mut self, v: &VariableDeclaration<'_>, exported: bool) {
        for d in &v.declarations {
            let Some(id) = d.id.get_binding_identifier() else {
                continue;
            };
            if exported {
                self.local(&id.name, &id.name);
            }
            if let Some(init) = &d.init {
                self.value_parts(&id.name, init);
            }
        }
    }

    /// The parts `owner` gets from the expression it is initialized with.
    fn value_parts(&mut self, owner: &str, e: &Expression<'_>) {
        match plain(e) {
            Expression::ObjectExpression(o) => self.object_parts(owner, o),
            Expression::CallExpression(c) if is_object_assign(c) => {
                for a in c.arguments.iter().skip(1).filter_map(|a| a.as_expression()) {
                    if let Expression::ObjectExpression(o) = plain(a) {
                        self.object_parts(owner, o);
                    }
                }
            }
            Expression::CallExpression(c) => {
                let mut names = Vec::new();
                let mut call = c;
                loop {
                    let values = call.arguments.iter().filter_map(|a| a.as_expression());
                    names.extend(values.filter_map(|a| match plain(a) {
                        Expression::Identifier(id) => Some(id.name.to_string()),
                        _ => None,
                    }));
                    match plain(&call.callee) {
                        Expression::Identifier(id) => names.push(id.name.to_string()),
                        // `connect(map)(Box)`
                        Expression::CallExpression(inner) => {
                            call = inner;
                            continue;
                        }
                        _ => {}
                    }
                    break;
                }
                self.made.push((owner.to_owned(), names));
            }
            _ => {}
        }
    }

    fn object_parts(&mut self, owner: &str, o: &ObjectExpression<'_>) {
        for p in &o.properties {
            if let ObjectPropertyKind::ObjectProperty(p) = p
                && let Some(name) = p.key.static_name()
                && let Some(name) = name.as_str()
            {
                self.part(owner, name, &p.value);
            }
        }
    }

    fn part(&mut self, owner: &str, name: &str, value: &Expression<'_>) {
        let value = match plain(value) {
            Expression::Identifier(id) => Some(id.name.to_string()),
            _ => None,
        };
        self.parts.push(Part {
            owner: owner.to_owned(),
            name: name.to_owned(),
            value,
        });
    }

    fn statement(&mut self, stmt: &Statement<'_>) {
        match stmt {
            Statement::ImportDeclaration(d) if !d.import_kind.is_type() => {
                let Some(source) = d.source.value.as_str() else {
                    return;
                };
                for spec in d.specifiers.iter().flatten() {
                    let imported = match spec {
                        ImportDeclarationSpecifier::ImportSpecifier(s) => {
                            if s.import_kind.is_type() {
                                continue;
                            }
                            s.imported.name().as_str().to_owned()
                        }
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => "default".into(),
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => "*".into(),
                    };
                    self.imports
                        .push((spec.local().name.to_string(), source.to_owned(), imported));
                }
            }
            Statement::ExportFromDeclaration(e) if !e.export_kind.is_type() => {
                if let Some(spec) = e.source.value.as_str() {
                    self.exports.push(Export::From {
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
            Statement::ExportDeclaration(e) => self.declaration(&e.declaration, true),
            Statement::VariableDeclaration(v) => self.variables(v, false),
            Statement::ExportNamedDeclaration(e) if !e.export_kind.is_type() => {
                for s in e.specifiers.iter().filter(|s| !s.export_kind.is_type()) {
                    self.local(s.exported.name().as_str(), s.local.name().as_str());
                }
            }
            Statement::ExportDefaultDeclaration(e) => {
                // The name of the value, for its parts and its component.
                let local = match &e.declaration {
                    ExportDefaultDeclarationKind::Identifier(id) => id.name.to_string(),
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        f.id.as_ref()
                            .map_or_else(|| "default".to_owned(), |id| id.name.to_string())
                    }
                    _ => "default".to_owned(),
                };
                if let Some(value) = e.declaration.as_expression() {
                    self.value_parts("default", value);
                }
                self.local("default", &local);
            }
            Statement::ExportAllDeclaration(e) if !e.export_kind.is_type() => {
                let Some(spec) = e.source.value.as_str() else {
                    return;
                };
                self.exports.push(match &e.exported {
                    Some(name) => Export::Namespace {
                        exported: name.name().as_str().to_owned(),
                        source: spec.to_owned(),
                    },
                    None => Export::Star(spec.to_owned()),
                });
            }
            Statement::ExpressionStatement(e) => match &e.expression {
                Expression::AssignmentExpression(a) => {
                    if let AssignmentTarget::StaticMemberExpression(m) = &a.left
                        && let Expression::Identifier(owner) = plain(&m.object)
                    {
                        self.part(&owner.name, &m.property.name, &a.right);
                    }
                }
                Expression::CallExpression(c) if is_object_assign(c) => {
                    if let Some(Expression::Identifier(owner)) = c
                        .arguments
                        .first()
                        .and_then(|a| a.as_expression())
                        .map(plain)
                    {
                        self.value_parts(&owner.name, &e.expression);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}

/// An expression without parentheses and TypeScript wrappers.
fn plain<'e, 'a>(e: &'e Expression<'a>) -> &'e Expression<'a> {
    match e {
        Expression::ParenthesizedExpression(p) => plain(&p.expression),
        Expression::TSAsExpression(t) => plain(&t.expression),
        Expression::TSSatisfiesExpression(t) => plain(&t.expression),
        Expression::TSNonNullExpression(t) => plain(&t.expression),
        _ => e,
    }
}

fn is_object_assign(c: &CallExpression<'_>) -> bool {
    matches!(c.callee.without_parentheses(), Expression::StaticMemberExpression(m)
        if m.property.name == "assign"
            && matches!(&m.object, Expression::Identifier(o) if o.name == "Object"))
}

/// What a name stands for once re-exports are followed.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Meaning {
    /// A binding of a module: the name it is exported by and its own.
    Value {
        module: String,
        exported: String,
        local: String,
    },
    /// A whole module (`import * as x`, `export * as x`).
    Module(String),
}

/// Whether names are followed into a module: the project's, and the source
/// an installed Krate package ships, whose barrel exports its components.
pub(crate) fn follows(tiers: &TierAnalyzer, path: &str) -> bool {
    crate::tiers::is_script(path)
        && (!krate_frontend::resolve::in_node_modules(path)
            || crate::client::is_krate_package_source(tiers, path))
}

/// The meaning of the export `name` of `path`: named re-exports, star
/// barrels, and imports that are exported again. A cycle or an unrelated
/// star contributes no binding.
fn meaning_of_export(
    tiers: &TierAnalyzer,
    path: &str,
    name: &str,
    seen: &mut BTreeSet<(String, String)>,
) -> Option<Meaning> {
    if seen.len() >= 64 || !seen.insert((path.into(), name.into())) || !follows(tiers, path) {
        return None;
    }
    // Past the last module names are followed into: the name it has there.
    let beyond = |target: String, name: &str| match name {
        "*" => Meaning::Module(target),
        _ => Meaning::Value {
            module: target,
            exported: name.to_owned(),
            local: name.to_owned(),
        },
    };
    let module = tiers.exports_of(path);
    for export in &module.exports {
        match export {
            Export::Local { exported, local } if exported == name => {
                let imported = module.imports.iter().find(|(l, _, _)| l == local);
                if let Some((_, source, imported)) = imported
                    && let Some(target) = tiers.resolve(path, source)
                {
                    return meaning_of_export(tiers, &target, imported, seen)
                        .or_else(|| Some(beyond(target, imported)));
                }
                return Some(Meaning::Value {
                    module: path.into(),
                    exported: name.into(),
                    local: local.clone(),
                });
            }
            Export::Namespace { exported, source } if exported == name => {
                return tiers.resolve(path, source).map(Meaning::Module);
            }
            Export::From { source, names } => {
                if let Some((_, imported)) = names.iter().find(|(n, _)| n == name) {
                    let target = tiers.resolve(path, source)?;
                    return meaning_of_export(tiers, &target, imported, seen)
                        .or_else(|| Some(beyond(target, imported)));
                }
            }
            _ => {}
        }
    }
    if name != "default" && name != "*" {
        for export in &module.exports {
            if let Export::Star(source) = export
                && let Some(target) = tiers.resolve(path, source)
                && let Some(found) = meaning_of_export(tiers, &target, name, seen)
            {
                return Some(found);
            }
        }
    }
    None
}

/// The meaning of an import of `imported` from the module `start`.
fn meaning_of_import(tiers: &TierAnalyzer, start: &str, imported: &str) -> Meaning {
    if imported == "*" {
        return Meaning::Module(start.to_owned());
    }
    meaning_of_export(tiers, start, imported, &mut Default::default()).unwrap_or_else(|| {
        Meaning::Value {
            module: start.to_owned(),
            exported: imported.to_owned(),
            local: imported.to_owned(),
        }
    })
}

/// The meaning of `part` of a value: an export of a module, or a part of a
/// compound component. None when the source does not say.
fn meaning_of_part(tiers: &TierAnalyzer, of: &Meaning, part: &str) -> Option<Meaning> {
    match of {
        Meaning::Module(path) if follows(tiers, path) => {
            meaning_of_export(tiers, path, part, &mut Default::default())
        }
        Meaning::Module(path) => Some(Meaning::Value {
            module: path.clone(),
            exported: part.to_owned(),
            local: part.to_owned(),
        }),
        Meaning::Value { module, local, .. } => {
            if !follows(tiers, module) {
                return None;
            }
            let exports = tiers.exports_of(module);
            let value = exports
                .parts
                .iter()
                .rev()
                .find(|p| p.owner == *local && p.name == part)?
                .value
                .as_ref()?;
            match exports.imports.iter().find(|(l, _, _)| l == value) {
                Some((_, source, imported)) => {
                    let target = tiers.resolve(module, source)?;
                    Some(meaning_of_import(tiers, &target, imported))
                }
                None => Some(Meaning::Value {
                    module: module.clone(),
                    exported: value.clone(),
                    local: value.clone(),
                }),
            }
        }
    }
}

/// When what a name stands for needs the browser, if that depends on its use.
fn needs_of(needs: &dyn Fn(&str, &str) -> Option<Needs>, of: &Meaning) -> Option<Needs> {
    let Meaning::Value {
        module,
        exported,
        local,
    } = of
    else {
        return None;
    };
    needs(
        module,
        if exported == "default" {
            exported
        } else {
            local
        },
    )
}

/// The modules a server module renders from, or runs code of, on the server:
/// not the ones it only takes client components from. What those render is
/// their own, in the browser too.
pub(crate) fn server_targets(
    tiers: &TierAnalyzer,
    client: &dyn Fn(&str, &str) -> bool,
    needs: &dyn Fn(&str, &str) -> Option<Needs>,
    path: &str,
) -> Vec<String> {
    let mut out = Vec::new();
    let imports = tiers.static_imports(path);
    for (target, names) in &imports {
        if names.is_empty() {
            out.push(target.clone());
        }
        for name in names {
            match meaning_of_import(tiers, target, name) {
                Meaning::Module(module) => out.extend(namespace_modules(tiers, client, module)),
                // One without handlers of its own can be the server's.
                of if is_client(tiers, client, &of, 4)
                    && needs_of(needs, &of).is_none_or(|n| n.browser(&[])) => {}
                Meaning::Value { module, .. } => out.push(module),
            }
        }
    }
    // Loaded with import() or require().
    out.extend(tiers.import_targets(path).into_iter().filter(|t| {
        !imports.iter().any(|(target, _)| target == t) && !has_client_component(tiers, client, t)
    }));
    out.retain(|t| follows(tiers, t) && !tiers.is_client_module(t));
    out.sort();
    out.dedup();
    out
}

/// The modules behind `import * as ui`: a barrel and what it exports again.
/// The ones with client components count only for what they export besides.
fn namespace_modules(
    tiers: &TierAnalyzer,
    client: &dyn Fn(&str, &str) -> bool,
    module: String,
) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut pending = vec![module];
    while let Some(path) = pending.pop() {
        if !follows(tiers, &path) || !seen.insert(path.clone()) {
            continue;
        }
        for export in &tiers.exports_of(&path).exports {
            if let Export::From { source, .. }
            | Export::Star(source)
            | Export::Namespace { source, .. } = export
            {
                pending.extend(tiers.resolve(&path, source));
            }
        }
    }
    let server = |path: &String| {
        !client(path, "*")
            || tiers.exports_of(path).exports.iter().any(|e| {
                matches!(e, Export::Local { local, .. }
                    if local.starts_with(|c: char| c.is_ascii_uppercase()) && !client(path, local))
            })
    };
    seen.into_iter().filter(server).collect()
}

/// Where the client components a module declares are in it.
fn client_components_of(
    path: &str,
    client: &dyn Fn(&str, &str) -> bool,
    needs: &dyn Fn(&str, &str) -> Option<Needs>,
    program: &Program<'_>,
) -> Vec<Span> {
    fn declared<'e>(d: &'e Declaration<'_>) -> Vec<(&'e str, Span)> {
        match d {
            Declaration::FunctionDeclaration(f) => {
                f.id.iter().map(|id| (id.name.as_str(), f.span)).collect()
            }
            Declaration::ClassDeclaration(c) => {
                c.id.iter().map(|id| (id.name.as_str(), c.span)).collect()
            }
            Declaration::VariableDeclaration(v) => variables(v),
            _ => Vec::new(),
        }
    }
    fn variables<'e>(v: &'e VariableDeclaration<'_>) -> Vec<(&'e str, Span)> {
        v.declarations
            .iter()
            .filter_map(|d| Some((d.id.get_binding_identifier()?.name.as_str(), d.span)))
            .collect()
    }
    let mut out = Vec::new();
    for stmt in &program.body {
        let names = match stmt {
            Statement::FunctionDeclaration(f) => {
                f.id.iter().map(|id| (id.name.as_str(), f.span)).collect()
            }
            Statement::ClassDeclaration(c) => {
                c.id.iter().map(|id| (id.name.as_str(), c.span)).collect()
            }
            Statement::VariableDeclaration(v) => variables(v),
            Statement::ExportDeclaration(e) => declared(&e.declaration),
            Statement::ExportDefaultDeclaration(e) => vec![("default", e.span)],
            _ => Vec::new(),
        };
        out.extend(
            names
                .into_iter()
                .filter(|(name, _)| {
                    client(path, name) && needs(path, name).is_none_or(|n| n.browser(&[]))
                })
                .map(|(_, span)| span),
        );
    }
    out
}

/// Whether a module declares a client component or exports one again.
fn has_client_component(
    tiers: &TierAnalyzer,
    client: &dyn Fn(&str, &str) -> bool,
    path: &str,
) -> bool {
    let mut seen = BTreeSet::new();
    let mut pending = vec![path.to_owned()];
    while let Some(module) = pending.pop() {
        if !follows(tiers, &module) || !seen.insert(module.clone()) {
            continue;
        }
        if client(&module, "*") {
            return true;
        }
        for export in &tiers.exports_of(&module).exports {
            if let Export::From { source, .. }
            | Export::Star(source)
            | Export::Namespace { source, .. } = export
            {
                pending.extend(tiers.resolve(&module, source));
            }
        }
    }
    false
}

/// Where an import is declared, as (module, exported name).
pub(crate) fn resolve_reexport(
    tiers: &TierAnalyzer,
    start: &str,
    imported: &str,
) -> (String, String) {
    match meaning_of_import(tiers, start, imported) {
        Meaning::Value {
            module, exported, ..
        } => (module, exported),
        Meaning::Module(path) => (path, "*".to_owned()),
    }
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
    tiers.reaches_server_only(path)
        || (!tiers.has_direct_client_package_import(path) && !tiers.selects_component(path))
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
        let declares = |d: &Declaration<'_>, name: &str| match d {
            Declaration::FunctionDeclaration(f) => {
                f.r#async && f.id.as_ref().is_some_and(|id| id.name == name)
            }
            Declaration::VariableDeclaration(v) => v.declarations.iter().any(|d| {
                d.id.get_binding_identifier()
                    .is_some_and(|id| id.name == name)
                    && matches!(&d.init, Some(Expression::ArrowFunctionExpression(a)) if a.r#async)
            }),
            _ => false,
        };
        // A function declared apart from its export.
        let local = |name: &str| {
            program.body.iter().any(|s| {
                s.as_declaration().is_some_and(|d| declares(d, name))
                    || matches!(s, Statement::ExportDeclaration(e) if declares(&e.declaration, name))
            })
        };
        program.body.iter().any(|stmt| match stmt {
            Statement::ExportDefaultDeclaration(e) if name == "default" => match &e.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => f.r#async,
                ExportDefaultDeclarationKind::ArrowFunctionExpression(a) => a.r#async,
                ExportDefaultDeclarationKind::Identifier(id) => local(id.name.as_str()),
                _ => false,
            },
            Statement::ExportDeclaration(e) => declares(&e.declaration, name),
            Statement::ExportNamedDeclaration(d) => d
                .specifiers
                .iter()
                .any(|s| s.exported.name() == name && local(s.local.name().as_str())),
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
    extract_in(path, source, tiers, &|_, _| false, &|_, _| None, false)
}

/// [`extract`] for a server component module (see
/// [`crate::server_islands`]): an element whose tag is an import for which
/// `client(resolved module, imported name)` holds is a Krate island too.
/// It stays a Krate island whatever tags it contains; the client compiler
/// extracts their islands from the island module.
pub(crate) fn extract_with(
    path: &str,
    source: &str,
    tiers: &TierAnalyzer,
    client: &dyn Fn(&str, &str) -> bool,
    needs: &dyn Fn(&str, &str) -> Option<Needs>,
) -> Extracted {
    extract_in(path, source, tiers, client, needs, true)
}

/// The extraction; `server` for a server component module, whose getters
/// run in the server stub: it writes the root's key on the host.
fn extract_in(
    path: &str,
    source: &str,
    tiers: &TierAnalyzer,
    client: &dyn Fn(&str, &str) -> bool,
    needs: &dyn Fn(&str, &str) -> Option<Needs>,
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
        // What each of them stands for; None for a package's component.
        let mut meanings: Vec<Option<Meaning>> = Vec::new();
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
                let meaning = target
                    .as_deref()
                    .map(|t| meaning_of_import(tiers, t, imported));
                let resolved = meaning.as_ref().map(|m| match m {
                    Meaning::Value {
                        module, exported, ..
                    } => (module.clone(), exported.clone()),
                    Meaning::Module(path) => (path.clone(), "*".to_owned()),
                });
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
                        && meaning
                            .as_ref()
                            .is_some_and(|m| is_client(tiers, client, m, 4));
                    meanings.push(meaning.filter(|_| tier == Tier::Krate));
                    imports.push(ImportBinding {
                        symbol,
                        local: local.name.as_str(),
                        source: src,
                        imported,
                        tier,
                        client: is_client,
                        needs: Vec::new(),
                        lazy: false,
                        client_parts: Vec::new(),
                        declared: resolved.clone().filter(|(p, _)| {
                            is_client
                                && target.as_deref() != Some(p.as_str())
                                && !krate_frontend::resolve::in_node_modules(p)
                        }),
                    });
                }
            }
        }
        let mut out = Extracted::default();
        if server {
            lazy_imports(
                path,
                source,
                tiers,
                client,
                &semantic,
                &mut imports,
                &mut meanings,
                &mut out.diagnostics,
            );
            parts_of_imports(
                path,
                source,
                tiers,
                client,
                &semantic,
                &mut imports,
                &meanings,
                &mut out.diagnostics,
            );
            for (import, meaning) in imports.iter_mut().zip(&meanings) {
                let Some(root) = meaning else { continue };
                let parts = import.client_parts.iter().map(String::as_str);
                for part in import.client.then_some("").into_iter().chain(parts) {
                    let of = part
                        .split('.')
                        .filter(|p| !p.is_empty())
                        .try_fold(root.clone(), |of, name| meaning_of_part(tiers, &of, name));
                    if let Some(n) = of.and_then(|of| needs_of(needs, &of)) {
                        import.needs.push((part.to_owned(), n));
                    }
                }
            }
        }
        if !imports.iter().any(ImportBinding::has_islands) {
            if server {
                handlers_of_server_components(path, source, &semantic, &[], &mut out.diagnostics);
            }
            return out;
        }

        // Candidate elements: those whose tag is an island import.
        let mut finder = Finder {
            scoping,
            imports: &imports,
            found: Vec::new(),
        };
        finder.visit_program(&program);
        let mut found = finder.found;
        if server {
            // What a client component beside the server's renders is its own.
            let own = client_components_of(path, client, needs, &program);
            found.retain(|(span, tier)| {
                *tier != Tier::Krate || !own.iter().any(|c| c.contains_inclusive(*span))
            });
        }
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
                        .filter(|p| {
                            children.is_none_or(|c| !(c.start <= p.start && p.end <= c.end))
                        }),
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
        if server {
            let islands: Vec<(Span, &[Span])> = outer
                .iter()
                .zip(&parts)
                .map(|((span, _), parts)| (*span, parts.as_slice()))
                .collect();
            values_of_client_components(
                path,
                source,
                client,
                &semantic,
                &imports,
                &islands,
                &mut out.diagnostics,
            );
            handlers_of_server_components(path, source, &semantic, &islands, &mut out.diagnostics);
        }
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
                                c.expression.as_expression().is_some_and(|e| {
                                    if has_jsx(e) {
                                        return true;
                                    }
                                    // A component map cannot cross a serialized prop boundary.
                                    let Expression::Identifier(id) = plain(e) else { return false };
                                    matches!(&a.name, JSXAttributeName::Identifier(n) if n.name == "components")
                                        && id.reference_id.get()
                                            .and_then(|r| scoping.get_reference(r).symbol_id())
                                            .is_some_and(|sym| imports.iter().any(|i| i.symbol == sym && i.tier != Tier::Krate && i.tier <= tier))
                                })
                            }
                            Some(
                                JSXAttributeValue::Element(_) | JSXAttributeValue::Fragment(_),
                            ) => true,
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
                            &source[sp.argument.span().start as usize
                                ..sp.argument.span().end as usize]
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
                island_id(
                    &format!("{}#server-slots", tiers.stable_path(path)),
                    span.start,
                )
            } else {
                island_id(&tiers.stable_path(path), span.start)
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
                lazy: refs
                    .refs
                    .iter()
                    .any(|(_, sym)| imports.iter().any(|i| i.symbol == *sym && i.lazy)),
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
            // Server bundles give @krate/runtime the `Icon` that has the icons.
            let (icon, tags): (Vec<_>, Vec<_>) = krate_jseval::implicit_jsx_tags(&semantic)
                .into_iter()
                .partition(|t| *t == "Icon");
            for (tags, from) in [(tags, "@krate/runtime/server"), (icon, "@krate/runtime")] {
                if !tags.is_empty() {
                    prelude.push_str(&format!(
                        "import {{ {} }} from \"{from}\";\n",
                        tags.join(", ")
                    ));
                }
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
        .filter(|i| i.has_islands())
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

pub(crate) fn line_col(source: &str, offset: u32) -> (i64, i64) {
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

/// What follows the first name of a tag: "Trigger" for `<Panel.Trigger>`,
/// "" for `<Panel>`.
fn tag_part(name: &JSXElementName<'_>) -> String {
    let JSXElementName::MemberExpression(m) = name else {
        return String::new();
    };
    let mut names = vec![m.property.name.as_str()];
    let mut object = &m.object;
    while let JSXMemberExpressionObject::MemberExpression(inner) = object {
        names.push(inner.property.name.as_str());
        object = &inner.object;
    }
    names.reverse();
    names.join(".")
}

/// Whether a name stands for a client component: `client` holds for it, or
/// a function made it (`withTheme(Box)`) from one or in a module with one,
/// whose code then runs in the browser too.
fn is_client(
    tiers: &TierAnalyzer,
    client: &dyn Fn(&str, &str) -> bool,
    of: &Meaning,
    depth: usize,
) -> bool {
    let Meaning::Value {
        module,
        exported,
        local,
    } = of
    else {
        return false;
    };
    if client(
        module,
        if exported == "default" {
            exported
        } else {
            local
        },
    ) {
        return true;
    }
    if depth == 0 || !follows(tiers, module) {
        return false;
    }
    let exports = tiers.exports_of(module);
    let Some((_, names)) = exports.made.iter().find(|(l, _)| l == local) else {
        return false;
    };
    names.iter().any(|name| {
        match exports.imports.iter().find(|(l, _, _)| l == name) {
            Some((_, source, imported)) => tiers.resolve(module, source).is_some_and(|target| {
                let of = meaning_of_import(tiers, &target, imported);
                let declared = match &of {
                    Meaning::Value { module, .. } | Meaning::Module(module) => module,
                };
                is_client(tiers, client, &of, depth - 1)
                    // The function: the component it returns is in its module.
                    || (!name.starts_with(|c: char| c.is_ascii_uppercase())
                        && follows(tiers, declared)
                        && client(declared, "*"))
            }),
            None => client(module, name) || client(module, "*"),
        }
    })
}

/// The warning for client code a server component renders without an island.
pub(crate) fn not_an_island(
    path: &str,
    source: &str,
    at: u32,
    name: &str,
    why: &str,
) -> Diagnostic {
    let (line, col) = line_col(source, at);
    Diagnostic::error(format!(
        "{name} needs the browser, but {why}: it is rendered as HTML without its code, so it does not react"
    ))
    .with_severity(krate_diag::Severity::Warning)
    .with_code("KR7110")
    .with_span(path, line, col)
    .with_hint(
        "Move the code that needs the browser into a component in a file of its own that starts with \"use client\", import it and render it as a tag (`<Toggle />`, `<Panel.Trigger />`).",
    )
}

/// Finds the parts of the imports that are client components
/// (`<Panel.Trigger>`, `<ui.Toggle>`), and reports the ones the source
/// does not tell.
#[allow(clippy::too_many_arguments)]
fn parts_of_imports(
    path: &str,
    source: &str,
    tiers: &TierAnalyzer,
    client: &dyn Fn(&str, &str) -> bool,
    semantic: &oxc_semantic::Semantic<'_>,
    imports: &mut [ImportBinding<'_>],
    meanings: &[Option<Meaning>],
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut seen: BTreeSet<(usize, String, bool)> = BTreeSet::new();
    for node in semantic.nodes().iter() {
        let scoping = semantic.scoping();
        // A part used as a value counts too, but only a tag renders it.
        let (part, symbol, tag) = match node.kind() {
            AstKind::JSXOpeningElement(el) => {
                (tag_part(&el.name), tag_symbol(scoping, &el.name), true)
            }
            AstKind::StaticMemberExpression(m) => {
                let Expression::Identifier(id) = &m.object else {
                    continue;
                };
                let symbol = id
                    .reference_id
                    .get()
                    .and_then(|r| scoping.get_reference(r).symbol_id());
                (m.property.name.to_string(), symbol, false)
            }
            _ => continue,
        };
        let Some(symbol) = symbol.filter(|_| !part.is_empty()) else {
            continue;
        };
        let Some(i) = imports.iter().position(|i| i.symbol == symbol) else {
            continue;
        };
        let Some(root) = &meanings[i] else {
            continue;
        };
        if !seen.insert((i, part.clone(), tag)) {
            continue;
        }
        let mut of = Some(root.clone());
        for name in part.split('.') {
            of = of.and_then(|m| meaning_of_part(tiers, &m, name));
        }
        match of {
            Some(m) if is_client(tiers, client, &m, 4) => imports[i].client_parts.push(part),
            Some(_) => {}
            None if !tag => {}
            // A context's parts are the runtime's.
            None if matches!(part.as_str(), "Provider" | "Consumer") => {}
            None => {
                let module = match root {
                    Meaning::Value { module, .. } | Meaning::Module(module) => module,
                };
                if has_client_component(tiers, client, module) {
                    let name = format!("<{}.{part}>", imports[i].local);
                    diagnostics.push(not_an_island(
                        path,
                        source,
                        node.kind().span().start,
                        &name,
                        "its module does not show which component it is",
                    ));
                }
            }
        }
    }
}

/// `lazy(() => import("./Toggle"))` binds a client component as an import of
/// it does; the island loads it. Another `import()` of one is reported.
#[allow(clippy::too_many_arguments)]
fn lazy_imports<'a>(
    path: &str,
    source: &str,
    tiers: &TierAnalyzer,
    client: &dyn Fn(&str, &str) -> bool,
    semantic: &oxc_semantic::Semantic<'a>,
    imports: &mut Vec<ImportBinding<'a>>,
    meanings: &mut Vec<Option<Meaning>>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let nodes = semantic.nodes();
    for node in nodes.iter() {
        let AstKind::ImportExpression(e) = node.kind() else {
            continue;
        };
        let Expression::StringLiteral(spec) = &e.source else {
            continue;
        };
        let Some(spec) = spec.value.as_str() else {
            continue;
        };
        let Some(target) = tiers.resolve(path, spec) else {
            continue;
        };
        if boundary_tier(tiers, &target) != Tier::Krate {
            continue;
        }
        // Up through `.then((m) => ({ default: m.Toggle }))` to the call.
        let mut imported = Some("default");
        let mut binding = None;
        let mut loader = false;
        for kind in nodes.ancestor_kinds(node.id()) {
            match kind {
                AstKind::StaticMemberExpression(m) if m.property.name == "then" => {}
                AstKind::CallExpression(c) => {
                    let name = match c.callee.without_parentheses() {
                        Expression::Identifier(id) => id.name.as_str(),
                        Expression::StaticMemberExpression(m) => m.property.name.as_str(),
                        _ => break,
                    };
                    match name {
                        "then" => {
                            imported = c.arguments.first().and_then(picked_export);
                        }
                        "lazy" => loader = true,
                        _ => break,
                    }
                }
                AstKind::ArrowFunctionExpression(_)
                | AstKind::ExpressionStatement(_)
                | AstKind::FunctionBody(_)
                | AstKind::ParenthesizedExpression(_) => {}
                AstKind::VariableDeclarator(d) if loader => {
                    binding = d.id.get_binding_identifier();
                    break;
                }
                _ => break,
            }
        }
        let meaning = imported.map(|name| meaning_of_import(tiers, &target, name));
        match (binding, imported, meaning) {
            (Some(id), Some(name), Some(meaning)) if is_client(tiers, client, &meaning, 4) => {
                imports.push(ImportBinding {
                    symbol: id.symbol_id(),
                    local: id.name.as_str(),
                    source: spec,
                    imported: name,
                    tier: Tier::Krate,
                    client: true,
                    needs: Vec::new(),
                    lazy: true,
                    client_parts: Vec::new(),
                    declared: None,
                });
                meanings.push(Some(meaning));
            }
            (Some(_), Some(_), Some(_)) => {}
            _ if has_client_component(tiers, client, &target)
                && !in_client_component(path, client, semantic, node.id()) =>
            {
                diagnostics.push(not_an_island(
                    path,
                    source,
                    e.span.start,
                    &format!("\"{spec}\""),
                    "a server component loads it with import()",
                ))
            }
            _ => {}
        }
    }
}

/// The export `(m) => ({ default: m.Toggle })` or `(m) => m.Toggle` takes.
fn picked_export<'a>(arg: &Argument<'a>) -> Option<&'a str> {
    let Some(Expression::ArrowFunctionExpression(f)) = arg.as_expression() else {
        return None;
    };
    let value = match plain(f.body.as_expression()?) {
        Expression::ObjectExpression(o) => o.properties.iter().find_map(|p| match p {
            ObjectPropertyKind::ObjectProperty(p)
                if p.key.static_name()?.as_str() == Some("default") =>
            {
                Some(plain(&p.value))
            }
            _ => None,
        })?,
        e => e,
    };
    match value {
        Expression::StaticMemberExpression(m) if matches!(m.object, Expression::Identifier(_)) => {
            Some(m.property.name.as_str())
        }
        _ => None,
    }
}

/// Whether a node is code of a client component of its module, or of a helper
/// beside one: a module of client components is read like a server
/// component's, and what they do with other components is their own matter.
fn in_client_component(
    path: &str,
    client: &dyn Fn(&str, &str) -> bool,
    semantic: &oxc_semantic::Semantic<'_>,
    node: oxc_syntax::node::NodeId,
) -> bool {
    let mut name = "";
    let mut default = false;
    for kind in semantic.nodes().ancestor_kinds(node) {
        match kind {
            AstKind::Function(f) => {
                if let Some(id) = &f.id {
                    name = id.name.as_str();
                }
            }
            AstKind::VariableDeclarator(d) => {
                if let Some(id) = d.id.get_binding_identifier() {
                    name = id.name.as_str();
                }
            }
            AstKind::Class(c) => {
                if let Some(id) = &c.id {
                    name = id.name.as_str();
                }
            }
            AstKind::ExportDefaultDeclaration(_) => default = true,
            _ => {}
        }
    }
    if default && client(path, "default") || client(path, name) {
        return true;
    }
    !default && !name.starts_with(|c: char| c.is_ascii_uppercase()) && client(path, "*")
}

/// Whether the code at `span` runs in the browser: in an island, but not in
/// the parts of it the server renders. `islands` are their elements, each
/// with those parts.
fn in_client_code(islands: &[(Span, &[Span])], span: Span) -> bool {
    islands
        .iter()
        .filter(|(i, _)| i.contains_inclusive(span))
        .max_by_key(|(i, _)| i.start)
        .is_some_and(|(_, parts)| !parts.iter().any(|p| p.contains_inclusive(span)))
}

/// Reports event handlers an async component puts on its own elements.
fn handlers_of_server_components(
    path: &str,
    source: &str,
    semantic: &oxc_semantic::Semantic<'_>,
    islands: &[(Span, &[Span])],
    diagnostics: &mut Vec<Diagnostic>,
) {
    let nodes = semantic.nodes();
    for node in nodes.iter() {
        let AstKind::JSXAttribute(a) = node.kind() else {
            continue;
        };
        let JSXAttributeName::Identifier(name) = &a.name else {
            continue;
        };
        let has_value = matches!(&a.value, Some(JSXAttributeValue::ExpressionContainer(c))
            if c.expression.as_expression().is_some_and(|e| !e.is_null_or_undefined()));
        let AstKind::JSXOpeningElement(el) = nodes.parent_kind(node.id()) else {
            continue;
        };
        let JSXElementName::Identifier(tag) = &el.name else {
            continue;
        };
        if !has_value
            || !krate_ir::dom::is_event_prop(&name.name)
            || in_client_code(islands, a.span)
            || !nodes.ancestor_kinds(node.id()).any(|k| match k {
                AstKind::Function(f) => f.r#async,
                AstKind::ArrowFunctionExpression(f) => f.r#async,
                _ => false,
            })
        {
            continue;
        }
        diagnostics.push(not_an_island(
            path,
            source,
            a.span.start,
            &format!("{} on <{}>", name.name, tag.name),
            "a server component renders the element",
        ));
    }
}

/// Reports client components a server component uses as a value
/// (`const Tag = wide ? Toggle : Button`, `<Row action={Toggle} />`): the
/// tag that renders one is not known to be an island. `islands` are left
/// out, whose code runs in the browser.
fn values_of_client_components(
    path: &str,
    source: &str,
    client: &dyn Fn(&str, &str) -> bool,
    semantic: &oxc_semantic::Semantic<'_>,
    imports: &[ImportBinding<'_>],
    islands: &[(Span, &[Span])],
    diagnostics: &mut Vec<Diagnostic>,
) {
    let nodes = semantic.nodes();
    let scoping = semantic.scoping();
    // References to a symbol that are not a tag, a type or an export, with
    // whether they are in a function.
    let values = |symbol: SymbolId| -> Vec<(oxc_syntax::node::NodeId, bool)> {
        scoping
            .get_resolved_references(symbol)
            .filter(|r| !r.is_type())
            .filter_map(|r| {
                let id = r.node_id();
                let mut in_function = false;
                for kind in nodes.ancestor_kinds(id) {
                    match kind {
                        AstKind::JSXOpeningElement(_) | AstKind::JSXClosingElement(_)
                            if !in_function
                                && matches!(
                                    nodes.parent_kind(id),
                                    AstKind::JSXOpeningElement(_)
                                        | AstKind::JSXClosingElement(_)
                                        | AstKind::JSXMemberExpression(_)
                                ) =>
                        {
                            return None;
                        }
                        AstKind::ExportNamedDeclaration(_)
                        | AstKind::ExportDefaultDeclaration(_)
                            if !in_function =>
                        {
                            return None;
                        }
                        AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => {
                            in_function = true;
                        }
                        _ => {}
                    }
                }
                Some((id, in_function))
            })
            .collect()
    };
    let report = |id, name: &str, diagnostics: &mut Vec<Diagnostic>| {
        let span = nodes.kind(id).span();
        if !in_client_code(islands, span) && !in_client_component(path, client, semantic, id) {
            diagnostics.push(not_an_island(
                path,
                source,
                span.start,
                name,
                "a server component uses it as a value here",
            ));
        }
    };
    for import in imports.iter().filter(|i| i.tier == Tier::Krate) {
        for (id, in_function) in values(import.symbol) {
            // `ui.Toggle`: the part decides.
            let part = match nodes.parent_kind(id) {
                AstKind::StaticMemberExpression(m) => m.property.name.as_str(),
                _ => "",
            };
            if import.island_tier(part).is_none() || !import.runs(part, &[]) {
                continue;
            }
            let name = if part.is_empty() {
                import.local.to_owned()
            } else {
                format!("{}.{part}", import.local)
            };
            if in_function {
                report(id, &name, diagnostics);
                continue;
            }
            // `const icons = { toggle: Toggle }` at the top of the module
            // matters where a component reads it.
            let holder = nodes.ancestor_kinds(id).find_map(|k| match k {
                AstKind::VariableDeclarator(d) => d.id.get_binding_identifier(),
                _ => None,
            });
            let Some(holder) = holder else {
                continue;
            };
            let read = scoping
                .get_resolved_references(holder.symbol_id())
                .filter(|r| !r.is_type())
                .map(|r| r.node_id())
                .find(|id| {
                    nodes.ancestor_kinds(*id).any(|k| {
                        matches!(
                            k,
                            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
                        )
                    })
                });
            if let Some(read) = read {
                report(read, &name, diagnostics);
            }
        }
    }
}

/// Whether a tag of a client component has something to run in the browser: a
/// spread or a schedule (`client:idle`) says so.
fn runs(import: &ImportBinding<'_>, part: &str, el: &JSXOpeningElement<'_>) -> bool {
    let mut passed = Vec::new();
    for item in &el.attributes {
        match item {
            JSXAttributeItem::Attribute(a) => match &a.name {
                JSXAttributeName::Identifier(name) => passed.push(name.name.as_str()),
                JSXAttributeName::NamespacedName(_) => return true,
            },
            JSXAttributeItem::SpreadAttribute(_) => return true,
        }
    }
    import.runs(part, &passed)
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
            && let part = tag_part(&el.opening_element.name)
            && let Some(tier) = imp.island_tier(&part)
            && (tier != Tier::Krate || runs(imp, &part, &el.opening_element))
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
                .any(|i| i.symbol == sym && i.has_islands())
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
    let server = extract_with(&path, source, &tiers, &|_, _| false, &|_, _| None);
    let link = source.replace("<Frame>{children}</Frame>", "<Link href='/' />");
    let linked = extract_with(&path, &link, &tiers, &|_, _| false, &|_, _| None);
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
    let out = extract_with(&path, source, &tiers, &|_, _| false, &|_, _| None);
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
    std::fs::write(
        pkg.join("index.js"),
        "export function Button(p) {return p.children}",
    )
    .unwrap();
    let path = dir.path().join("pager.tsx");
    let path = path.to_string_lossy();
    let source = "import { Button } from 'btn-ui';\nfunction href(p: number) { return '?page=' + p; }\nexport function Pager({ data }: { data: { page: number } }) {\n  return <Button>{data.page > 1 ? <a href={href(data.page - 1)}>Prev</a> : <span>Prev</span>}</Button>;\n}\n";
    let tiers = TierAnalyzer::new(Default::default(), vec![]);
    let out = extract_with(&path, source, &tiers, &|_, _| false, &|_, _| None);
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
        &|_, _| None,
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

#[test]
fn extracted_server_layout_binds_only_implicit_head() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("button.tsx"),
        "export default function Button(){return <button/>}",
    )
    .unwrap();
    let layout = root.join("_layout.tsx");
    let tiers = TierAnalyzer::new(krate_frontend::Resolver::new(), vec![]);
    for (binding, implicit) in [("", true), ("function Head(){return null}", false)] {
        let source = format!(
            "import Button from './button'; {binding} export default function Layout() {{ return <><Head/><Button/></>; }}"
        );
        let extracted = extract_with(
            &layout.to_string_lossy(),
            &source,
            &tiers,
            &|module, _| module.ends_with("button.tsx"),
            &|_, _| None,
        );
        assert_eq!(extracted.islands.len(), 1);
        assert_eq!(
            extracted
                .code
                .unwrap()
                .contains("import { Head } from \"@krate/runtime/server\""),
            implicit
        );
    }
}

// Resolve the provenance of a tag such as const Icon = Icons[key] or
// const Layout = layouts[key]. Follow const aliases by symbol, never by name.
pub(crate) fn indirect_imports(program: &Program<'_>) -> BTreeSet<String> {
    use std::collections::BTreeMap;
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(program)
        .semantic;
    let scope = semantic.scoping();
    let mut imports = BTreeMap::new();
    let mut aliases = BTreeMap::<SymbolId, Vec<SymbolId>>::new();
    let mut tags = Vec::new();
    let symbol = |id: &IdentifierReference<'_>| {
        id.reference_id
            .get()
            .and_then(|r| scope.get_reference(r).symbol_id())
    };
    let base = |e: &Expression<'_>| match plain(e) {
        Expression::Identifier(id) => symbol(id),
        Expression::StaticMemberExpression(m) => match plain(&m.object) {
            Expression::Identifier(id) => symbol(id),
            _ => None,
        },
        Expression::ComputedMemberExpression(m) => match plain(&m.object) {
            Expression::Identifier(id) => symbol(id),
            _ => None,
        },
        _ => None,
    };
    for node in semantic.nodes().iter() {
        match node.kind() {
            AstKind::ImportDeclaration(d) if d.import_kind.is_value() => {
                if let Some(source) = d.source.value.as_str() {
                    for spec in d.specifiers.iter().flatten() {
                        if let Some(sym) = spec.local().symbol_id.get() {
                            imports.insert(sym, source);
                        }
                    }
                }
            }
            AstKind::VariableDeclaration(v) if v.kind == VariableDeclarationKind::Const => {
                for decl in &v.declarations {
                    let Some(init) = &decl.init else { continue };
                    if let BindingPattern::ObjectPattern(o) = &decl.id
                        && let Some(src) = base(init)
                    {
                        for prop in &o.properties {
                            if let Some(sym) = prop
                                .value
                                .get_binding_identifier()
                                .and_then(|id| id.symbol_id.get())
                            {
                                aliases.insert(sym, vec![src]);
                            }
                        }
                    }
                    let Some(sym) = decl
                        .id
                        .get_binding_identifier()
                        .and_then(|id| id.symbol_id.get())
                    else {
                        continue;
                    };
                    let sources = match plain(init) {
                        Expression::ObjectExpression(o) => o
                            .properties
                            .iter()
                            .filter_map(|p| match p {
                                ObjectPropertyKind::ObjectProperty(p) => base(&p.value),
                                _ => None,
                            })
                            .collect(),
                        _ => base(init).into_iter().collect(),
                    };
                    aliases.insert(sym, sources);
                }
            }
            AstKind::JSXOpeningElement(el) => tags.extend(tag_symbol(scope, &el.name)),
            _ => {}
        }
    }
    let mut result = BTreeSet::new();
    let mut pending: Vec<_> = tags
        .into_iter()
        .filter(|s| aliases.contains_key(s))
        .collect();
    let mut seen = BTreeSet::new();
    while let Some(sym) = pending.pop() {
        if !seen.insert(sym) {
            continue;
        }
        if let Some(spec) = imports.get(&sym) {
            result.insert((*spec).to_owned());
        }
        if let Some(deps) = aliases.get(&sym) {
            pending.extend(deps)
        }
    }
    result
}

#[test]
fn migrate_indirect_jsx_provenance() {
    let src = "import {Icons} from './icons'; import A from './a'; import B from './b'; import C from './c'; const map={A,B}; function Page(k){const X=map[k]; const Y=Icons[k]; return <><X/><Y/></>} function Other(C){const Z=C.icon;return <Z/>}";
    let alloc = Allocator::default();
    let program = Parser::new(&alloc, src, SourceType::tsx()).parse().program;
    assert_eq!(
        indirect_imports(&program),
        BTreeSet::from(["./a".into(), "./b".into(), "./icons".into()])
    );
}
