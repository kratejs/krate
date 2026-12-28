//! Component discovery and tier classification.
//!
//! A component is a function or arrow that returns JSX and is named like a
//! component (capitalized) or is the module's default export. Wrappers
//! (`memo`, `forwardRef`, `React.memo(forwardRef(...))`) and nesting are
//! seen through. Each component gets a tier from, in order of precedence:
//! `async` (always runtime), its tier decorator, a `"@tier"` string at the
//! top of its body, the module's `"use client"` directive, a `// @tier`
//! comment, the file name convention, the config lists, and finally the
//! default (client).

use krate_frontend::graph::directives::{
    body_directive_tier, file_tier_sources, has_use_client_directive,
};
use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use oxc_semantic::{AstNodes, Scoping, Semantic};
use oxc_span::{GetSpan, Span};
use oxc_syntax::node::NodeId;
use oxc_syntax::scope::ScopeFlags;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::FxHashMap;

use super::api::{Api, Imports};

/// A component's index in its module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ComponentId(pub u32);

/// The function node of a component.
#[derive(Clone, Copy, Debug)]
pub enum FunctionRef<'a> {
    Function(&'a Function<'a>),
    Arrow(&'a ArrowFunctionExpression<'a>),
}

impl<'a> FunctionRef<'a> {
    pub fn span(self) -> Span {
        match self {
            FunctionRef::Function(f) => f.span,
            FunctionRef::Arrow(a) => a.span,
        }
    }

    /// Whether the function takes its children as its only parameter
    /// (`function Layout(children)`), the layout form Krate accepts next
    /// to `({ children })`.
    pub fn takes_children(self) -> bool {
        let p = self.params();
        p.rest.is_none()
            && p.items.len() == 1
            && matches!(&p.items[0].pattern, BindingPattern::BindingIdentifier(id) if id.name == "children")
    }

    pub fn params(self) -> &'a FormalParameters<'a> {
        match self {
            FunctionRef::Function(f) => &f.params,
            FunctionRef::Arrow(a) => &a.params,
        }
    }

    pub fn body(self) -> Option<&'a FunctionBody<'a>> {
        match self {
            FunctionRef::Function(f) => f.body.as_deref(),
            FunctionRef::Arrow(a) => match &a.body {
                ArrowFunctionBody::FunctionBody(b) => Some(b),
                _ => None,
            },
        }
    }

    pub fn is_async(self) -> bool {
        match self {
            FunctionRef::Function(f) => f.r#async,
            FunctionRef::Arrow(a) => a.r#async,
        }
    }

    /// The expression an arrow with an expression body returns.
    pub fn expression_body(self) -> Option<&'a Expression<'a>> {
        match self {
            FunctionRef::Arrow(a) => a.body.as_expression(),
            _ => None,
        }
    }
}

/// A component tier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tier {
    /// Evaluated at build time; no JavaScript.
    Static,
    /// Rendered at build time and hydrated when interactive (the default).
    Client,
    /// Evaluated at build time; HTML only.
    Server,
    /// Rendered per request.
    Runtime,
}

impl Tier {
    pub fn from_name(s: &str) -> Option<Tier> {
        Some(match s {
            "static" => Tier::Static,
            "client" => Tier::Client,
            "server" => Tier::Server,
            "runtime" => Tier::Runtime,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Static => "static",
            Tier::Client => "client",
            Tier::Server => "server",
            Tier::Runtime => "runtime",
        }
    }
}

/// Where a component's tier came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TierSource {
    Async,
    Decorator,
    BodyDirective,
    UseClient,
    /// A `// @tier` comment, the file name or the config.
    File,
    Default,
}

impl TierSource {
    pub fn as_str(self) -> &'static str {
        match self {
            TierSource::Async => "async",
            TierSource::Decorator => "decorator",
            TierSource::BodyDirective => "body directive",
            TierSource::UseClient => "use client",
            TierSource::File => "file",
            TierSource::Default => "default",
        }
    }
}

/// Wrappers around the component function.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wrappers {
    pub memo: bool,
    pub forward_ref: bool,
}

/// How a component is exported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Export {
    None,
    Named,
    Default,
}

/// What makes a component need JavaScript in the browser.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Interactivity {
    /// State, reducers, signals and stores.
    pub state: bool,
    pub effects: bool,
    pub refs: bool,
    /// Event handler props on JSX.
    pub events: bool,
    /// Calls of hooks the compiler does not know (`useRouter`, a local
    /// `useCounter`).
    pub custom_hooks: bool,
    /// `useContext` (not interactive by itself).
    pub context: bool,
}

impl Interactivity {
    pub fn is_interactive(self) -> bool {
        self.state || self.effects || self.refs || self.events || self.custom_hooks
    }
}

/// Tier inputs from the build configuration.
#[derive(Clone, Debug, Default)]
pub struct TierConfig {
    pub server_components: Vec<String>,
    pub runtime_components: Vec<String>,
    pub server_dirs: Vec<String>,
    pub runtime_dirs: Vec<String>,
}

/// A discovered component.
#[derive(Clone, Copy, Debug)]
pub struct Component<'a> {
    pub id: ComponentId,
    /// The declared name ("" for an anonymous default export).
    pub name: &'a str,
    /// The binding that names it.
    pub symbol: Option<SymbolId>,
    pub function: FunctionRef<'a>,
    pub wrappers: Wrappers,
    pub export: Export,
    /// The component it is declared in.
    pub parent: Option<ComponentId>,
    pub tier: Tier,
    pub tier_source: TierSource,
    pub interactivity: Interactivity,
}

impl Component<'_> {
    /// Whether instances hydrate in the browser: client tier, and either
    /// interactive or explicitly client.
    pub fn hydrates(&self) -> bool {
        self.tier == Tier::Client
            && (self.interactivity.is_interactive()
                || matches!(
                    self.tier_source,
                    TierSource::UseClient | TierSource::Decorator | TierSource::BodyDirective
                ))
    }
}

/// The components of a module.
#[derive(Debug, Default)]
pub struct Components<'a> {
    list: Vec<Component<'a>>,
    by_start: FxHashMap<u32, ComponentId>,
    /// Class declarations extending Component/PureComponent.
    pub classes: Vec<ClassComponent<'a>>,
}

/// A class that extends `Component` or `PureComponent`.
#[derive(Clone, Copy, Debug)]
pub struct ClassComponent<'a> {
    pub name: &'a str,
    pub class: &'a Class<'a>,
    pub symbol: Option<SymbolId>,
    pub default_export: bool,
}

impl<'a> Components<'a> {
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &Component<'a>> + '_ {
        self.list.iter()
    }

    pub fn get(&self, id: ComponentId) -> &Component<'a> {
        &self.list[id.0 as usize]
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The component whose function starts at `span.start`.
    pub fn by_function(&self, span: Span) -> Option<ComponentId> {
        self.by_start.get(&span.start).copied()
    }

    /// The default-exported class component.
    pub fn class_entry(&self) -> Option<&ClassComponent<'a>> {
        self.classes.iter().find(|c| c.default_export)
    }

    /// The default export, or else the only exported component.
    pub fn entry(&self) -> Option<ComponentId> {
        self.list
            .iter()
            .find(|c| c.export == Export::Default)
            .or_else(|| {
                let mut exported = self.list.iter().filter(|c| c.export == Export::Named);
                match (exported.next(), exported.next()) {
                    (Some(c), None) => Some(c),
                    _ => None,
                }
            })
            .map(|c| c.id)
    }
}

/// Inputs for discovery.
pub struct DiscoverInput<'s, 'a> {
    pub semantic: &'s Semantic<'a>,
    pub imports: &'s Imports<'a>,
    pub path: &'s str,
    /// The source as written (directives and comments are read from it).
    pub source: &'s str,
    pub tier_marks: &'s [krate_jseval::tiers::TierMark],
    pub config: &'s TierConfig,
}

/// Finds the components of a module and classifies them.
///
/// Nodes come from the semantic node store in source order, so a
/// component's parent is always found before it.
pub fn discover<'a>(input: &DiscoverInput<'_, 'a>) -> Components<'a> {
    let nodes = input.semantic.nodes();
    let scoping = input.semantic.scoping();
    let mut out = Components::default();
    let mut default_symbols = Vec::new();
    let mut named_symbols = Vec::new();
    for node in nodes.iter() {
        let f = match node.kind() {
            AstKind::Function(f) => FunctionRef::Function(f),
            AstKind::ArrowFunctionExpression(a) => FunctionRef::Arrow(a),
            AstKind::ExportDefaultDeclaration(d) => {
                if let ExportDefaultDeclarationKind::Identifier(id) = &d.declaration
                    && let Some(sym) = id
                        .reference_id
                        .get()
                        .and_then(|r| scoping.get_reference(r).symbol_id())
                {
                    default_symbols.push(sym);
                }
                continue;
            }
            // `export { Card, Page as default }`
            AstKind::ExportNamedDeclaration(d) => {
                if d.export_kind.is_type() {
                    continue;
                }
                for s in &d.specifiers {
                    let ModuleExportName::IdentifierReference(local) = &s.local else {
                        continue;
                    };
                    let Some(sym) = local
                        .reference_id
                        .get()
                        .and_then(|r| scoping.get_reference(r).symbol_id())
                    else {
                        continue;
                    };
                    if s.exported.name() == "default" {
                        default_symbols.push(sym);
                    } else {
                        named_symbols.push(sym);
                    }
                }
                continue;
            }
            AstKind::Class(c) => {
                if let Some(sup) = c.heritage.as_ref().map(|h| &h.expression) {
                    let name = match sup.without_parentheses() {
                        Expression::Identifier(i) => i.name.as_str(),
                        Expression::StaticMemberExpression(m) => m.property.name.as_str(),
                        _ => "",
                    };
                    let inherited = matches!(sup.without_parentheses(), Expression::Identifier(id)
                        if id.reference_id.get().and_then(|r| scoping.get_reference(r).symbol_id())
                            .is_some_and(|sym| out.classes.iter().any(|base| base.symbol == Some(sym))));
                    if matches!(name, "Component" | "PureComponent") || inherited {
                        out.classes.push(ClassComponent {
                            name: c.id.as_ref().map_or("", |i| i.name.as_str()),
                            class: c,
                            symbol: c.id.as_ref().and_then(|i| i.symbol_id.get()),
                            default_export: matches!(
                                nodes.parent_kind(node.id()),
                                AstKind::ExportDefaultDeclaration(_)
                            ),
                        });
                    }
                }
                continue;
            }
            _ => continue,
        };
        let Some(naming) = naming(input, node.id(), f) else {
            continue;
        };
        let capitalized = naming.name.starts_with(|c: char| c.is_ascii_uppercase());
        if !(capitalized || naming.export == Export::Default) || !returns_jsx(f, input.semantic) {
            continue;
        }
        let parent = enclosing_component(&out, nodes, node.id());
        let id = ComponentId(out.list.len() as u32);
        out.list.push(Component {
            id,
            name: naming.name,
            symbol: naming.symbol,
            function: f,
            wrappers: naming.wrappers,
            export: naming.export,
            parent,
            tier: Tier::Client,
            tier_source: TierSource::Default,
            interactivity: Interactivity::default(),
        });
        out.by_start.insert(f.span().start, id);
    }
    for c in &mut out.classes {
        if c.symbol.is_some_and(|s| default_symbols.contains(&s)) {
            c.default_export = true;
        }
    }
    for c in &mut out.list {
        if c.symbol.is_some_and(|s| default_symbols.contains(&s)) {
            c.export = Export::Default;
        } else if c.export == Export::None && c.symbol.is_some_and(|s| named_symbols.contains(&s)) {
            c.export = Export::Named;
        }
    }
    interactivity(&mut out, input);
    classify(&mut out, input);
    out
}

struct Naming<'a> {
    name: &'a str,
    symbol: Option<SymbolId>,
    wrappers: Wrappers,
    export: Export,
}

/// The name a function is known by: its own id, the binding it is
/// assigned to (through parentheses, TypeScript wrappers and
/// memo/forwardRef calls), or the default export.
fn naming<'a>(input: &DiscoverInput<'_, 'a>, id: NodeId, f: FunctionRef<'a>) -> Option<Naming<'a>> {
    let nodes = input.semantic.nodes();
    let scoping = input.semantic.scoping();
    let mut wrappers = Wrappers::default();
    let mut child_span = f.span();
    let mut cur = id;
    loop {
        let parent = nodes.parent_id(cur);
        if parent == cur {
            break;
        }
        match nodes.kind(parent) {
            AstKind::ParenthesizedExpression(_)
            | AstKind::TSAsExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::TSNonNullExpression(_)
            | AstKind::TSTypeAssertion(_) => {}
            AstKind::CallExpression(c) => {
                let first = c.arguments.first().map(GetSpan::span);
                if first != Some(child_span) {
                    break;
                }
                match wrapper_api(input.imports, scoping, &c.callee) {
                    Some(Api::Memo) => wrappers.memo = true,
                    Some(Api::ForwardRef) => wrappers.forward_ref = true,
                    _ => break,
                }
            }
            AstKind::VariableDeclarator(d) => {
                let BindingPattern::BindingIdentifier(b) = &d.id else {
                    break;
                };
                if d.init.as_ref().map(GetSpan::span) != Some(child_span) {
                    break;
                }
                let decl = nodes.parent_id(parent);
                let export = if matches!(nodes.parent_kind(decl), AstKind::ExportDeclaration(_)) {
                    Export::Named
                } else {
                    Export::None
                };
                return Some(Naming {
                    name: b.name.as_str(),
                    symbol: Some(b.symbol_id()),
                    wrappers,
                    export,
                });
            }
            AstKind::ExportDefaultDeclaration(_) => {
                let own = match f {
                    FunctionRef::Function(func) => func.id.as_ref(),
                    FunctionRef::Arrow(_) => None,
                };
                return Some(Naming {
                    name: own.map_or("", |i| i.name.as_str()),
                    symbol: own.map(|i| i.symbol_id()),
                    wrappers,
                    export: Export::Default,
                });
            }
            AstKind::ExportDeclaration(_) if wrappers == Wrappers::default() => {
                let FunctionRef::Function(func) = f else {
                    break;
                };
                let own = func.id.as_ref()?;
                return Some(Naming {
                    name: own.name.as_str(),
                    symbol: Some(own.symbol_id()),
                    wrappers,
                    export: Export::Named,
                });
            }
            _ => break,
        }
        child_span = nodes.kind(parent).span();
        cur = parent;
    }
    match f {
        FunctionRef::Function(func) if child_span == func.span => {
            let own = func.id.as_ref()?;
            Some(Naming {
                name: own.name.as_str(),
                symbol: Some(own.symbol_id()),
                wrappers,
                export: Export::None,
            })
        }
        _ => None,
    }
}

fn wrapper_api(imports: &Imports<'_>, scoping: &Scoping, callee: &Expression<'_>) -> Option<Api> {
    if let Some(api) = imports.api_of(scoping, callee) {
        return Some(api);
    }
    // `memo` and `forwardRef` re-exported by another module still wrap.
    let name = match callee.without_parentheses() {
        Expression::Identifier(id) => id.name.as_str(),
        Expression::StaticMemberExpression(m) => m.property.name.as_str(),
        _ => return None,
    };
    match name {
        "memo" => Some(Api::Memo),
        "forwardRef" => Some(Api::ForwardRef),
        _ => None,
    }
}

/// The nearest component whose function encloses a node.
fn enclosing_component(
    out: &Components<'_>,
    nodes: &AstNodes<'_>,
    id: NodeId,
) -> Option<ComponentId> {
    nodes.ancestors(id).skip(1).find_map(|n| match n.kind() {
        AstKind::Function(f) => out.by_function(f.span),
        AstKind::ArrowFunctionExpression(a) => out.by_function(a.span),
        _ => None,
    })
}

/// Records hook calls, event props and refs on the component they are
/// written in.
fn interactivity(out: &mut Components<'_>, input: &DiscoverInput<'_, '_>) {
    let nodes = input.semantic.nodes();
    let scoping = input.semantic.scoping();
    for node in nodes.iter() {
        let mark: fn(&mut Interactivity) = match node.kind() {
            AstKind::CallExpression(c) => match input.imports.api_of(scoping, &c.callee) {
                Some(a) if a.is_state() => |i| i.state = true,
                Some(Api::UseTransition) => |i| i.state = true,
                Some(Api::UseEffect | Api::CreateEffect) => |i| i.effects = true,
                Some(Api::UseRef | Api::UseImperativeHandle) => |i| i.refs = true,
                Some(Api::UseContext) => |i| i.context = true,
                Some(_) => continue,
                None => {
                    let custom = match c.callee.without_parentheses() {
                        Expression::Identifier(id) => is_hook_name(&id.name),
                        Expression::StaticMemberExpression(m) => is_hook_name(&m.property.name),
                        _ => false,
                    };
                    if !custom {
                        continue;
                    }
                    |i| i.custom_hooks = true
                }
            },
            AstKind::JSXAttribute(a) => {
                let (
                    JSXAttributeName::Identifier(name),
                    Some(JSXAttributeValue::ExpressionContainer(_)),
                ) = (&a.name, &a.value)
                else {
                    continue;
                };
                let n = name.name.as_str();
                if n == "ref" {
                    |i| i.refs = true
                } else if n.len() > 2
                    && n.starts_with("on")
                    && n[2..].starts_with(|c: char| c.is_ascii_uppercase())
                {
                    |i| i.events = true
                } else {
                    continue;
                }
            }
            _ => continue,
        };
        if let Some(c) = enclosing_component(out, nodes, node.id()) {
            mark(&mut out.list[c.0 as usize].interactivity);
        }
    }
}

/// `useX` with an uppercase letter or digit after `use`.
pub fn is_hook_name(name: &str) -> bool {
    name.strip_prefix("use")
        .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_uppercase() || c.is_ascii_digit()))
}

/// Whether a function returns JSX: a return argument, or the expression
/// body, contains a JSX element or fragment, or is a local binding whose
/// value does (`const el = <p/>; return el;`), followed through further
/// bindings with cycle protection.
pub fn returns_jsx(f: FunctionRef<'_>, semantic: &Semantic<'_>) -> bool {
    if let Some(e) = f.expression_body() {
        return yields_jsx(e, semantic);
    }
    let Some(body) = f.body() else {
        return false;
    };
    struct Returns<'s, 'b> {
        semantic: &'s Semantic<'b>,
        found: bool,
    }
    impl<'a> Visit<'a> for Returns<'_, '_> {
        fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
            if let Some(e) = &it.argument
                && yields_jsx(e, self.semantic)
            {
                self.found = true;
            }
        }
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
    }
    let mut v = Returns {
        semantic,
        found: false,
    };
    v.visit_function_body(body);
    v.found
}

/// Whether a returned expression is JSX, directly or through local
/// `const`/`let` bindings.
fn yields_jsx(e: &Expression<'_>, semantic: &Semantic<'_>) -> bool {
    let scoping = semantic.scoping();
    let mut seen = Vec::new();
    let mut cur = e;
    loop {
        if contains_jsx(cur) {
            return true;
        }
        let Expression::Identifier(id) = cur.without_parentheses() else {
            return false;
        };
        let Some(sym) = id
            .reference_id
            .get()
            .and_then(|r| scoping.get_reference(r).symbol_id())
        else {
            return false;
        };
        if seen.contains(&sym) || seen.len() > 16 {
            return false;
        }
        seen.push(sym);
        let decl = scoping.symbol_declaration(sym);
        let oxc_ast::AstKind::VariableDeclarator(d) = semantic.nodes().kind(decl) else {
            return false;
        };
        let Some(init) = &d.init else { return false };
        cur = init;
    }
}

/// Whether an expression contains JSX anywhere.
pub fn contains_jsx(e: &Expression<'_>) -> bool {
    struct Jsx {
        found: bool,
    }
    impl<'a> Visit<'a> for Jsx {
        fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {
            self.found = true;
        }
        fn visit_jsx_fragment(&mut self, _: &JSXFragment<'a>) {
            self.found = true;
        }
    }
    let mut v = Jsx { found: false };
    v.visit_expression(e);
    v.found
}

fn classify(out: &mut Components<'_>, input: &DiscoverInput<'_, '_>) {
    let use_client = has_use_client_directive(input.source);
    let file_tier = file_tier_sources(
        input.source,
        input.path,
        &input.config.server_components,
        &input.config.runtime_components,
        &input.config.server_dirs,
        &input.config.runtime_dirs,
    )
    .first()
    .map(|t| match t.class.as_str() {
        "static" => Tier::Static,
        "server" => Tier::Server,
        "runtime" => Tier::Runtime,
        _ => Tier::Client,
    });
    for c in &mut out.list {
        let decorator = input.tier_marks.iter().find(|m| {
            Tier::from_name(&m.tier).is_some()
                && ((!c.name.is_empty() && m.name == c.name)
                    || (m.is_default && c.export == Export::Default))
        });
        let body = c.function.body().map(body_directive_tier).unwrap_or("");
        let (tier, source) = if c.function.is_async() {
            (Tier::Runtime, TierSource::Async)
        } else if let Some(t) = decorator.and_then(|m| Tier::from_name(&m.tier)) {
            (t, TierSource::Decorator)
        } else if let Some(t) = Tier::from_name(body) {
            (t, TierSource::BodyDirective)
        } else if use_client {
            (Tier::Client, TierSource::UseClient)
        } else if let Some(t) = file_tier {
            (t, TierSource::File)
        } else {
            (Tier::Client, TierSource::Default)
        };
        c.tier = tier;
        c.tier_source = source;
    }
}

impl GetSpan for FunctionRef<'_> {
    fn span(&self) -> Span {
        FunctionRef::span(*self)
    }
}
