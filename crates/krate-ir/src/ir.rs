//! The per-page IR.
//!
//! Nodes live in the page's [`oxc_allocator::Allocator`], next to the AST
//! they point into, and are freed with it. Strings are arena strings; child
//! lists are arena slices. Nothing in a node needs dropping.
//!
//! The tree is the page's initial render with its reactive structure kept:
//! every region whose content can change after the build (it reads state,
//! a signal or context fed by state) or that the build cannot compute
//! carries a [`SlotId`] and the [`Deps`] it reads. Everything else is
//! folded to static elements and text.

use std::fmt;

use oxc_ast::ast::Expression;
use oxc_span::Span;

use crate::analysis::{ComponentId, Tier};

/// Child nodes.
pub type Nodes<'a> = &'a [Node<'a>];

/// The id of one dynamic region of a page: a reactive text, attribute,
/// spread, conditional, list, slot, binding target or boundary. Ids are
/// assigned in document order while lowering, so they depend only on the
/// page's source, never on threads or scheduling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SlotId(pub u32);

impl fmt::Display for SlotId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "s{}", self.0)
    }
}

/// A reactive source: one state hook, reducer or signal of one component
/// instance (or of the module, for a module-level signal).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CellId(pub u32);

impl fmt::Display for CellId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "c{}", self.0)
    }
}

/// One rendered component instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InstanceId(pub u32);

impl fmt::Display for InstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// The reactive cells a region reads, sorted and unique.
pub type Deps<'a> = &'a [CellId];

/// What kind of reactive source a cell is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellKind {
    /// `useState`.
    State,
    /// `useReducer`.
    Reducer,
    /// `createSignal`.
    Signal,
    /// `useSyncExternalStore` and other stores read through a hook.
    Store,
}

impl CellKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CellKind::State => "state",
            CellKind::Reducer => "reducer",
            CellKind::Signal => "signal",
            CellKind::Store => "store",
        }
    }
}

/// A reactive cell.
#[derive(Clone, Copy, Debug)]
pub struct Cell<'a> {
    pub id: CellId,
    pub kind: CellKind,
    /// The binding the value is read through (`count` in
    /// `const [count, setCount] = useState(0)`), or "".
    pub name: &'a str,
    /// The instance that owns it; None for module-level signals.
    pub instance: Option<InstanceId>,
    /// The module of the hook call (0 is the outermost layout, or the page
    /// when there are none).
    pub module: u32,
    /// The hook call.
    pub span: Span,
    /// The initial value as JavaScript source, when it can be serialized.
    pub initial: Option<&'a str>,
}

/// A region of the tree whose content is not fixed at build time.
#[derive(Clone, Copy, Debug)]
pub struct Region<'a> {
    pub slot: SlotId,
    /// The reactive cells it reads. Empty for a region the build could not
    /// compute but that reads no state (it is evaluated where it runs).
    pub deps: Deps<'a>,
    /// The expression, when the region comes from one.
    pub expr: Option<&'a Expression<'a>>,
    pub span: Span,
}

/// An IR node.
#[derive(Clone, Copy, Debug)]
pub enum Node<'a> {
    /// An intrinsic element (`<div>`, `<svg>`, `<my-widget>`).
    Element(&'a Element<'a>),
    /// Static text, not escaped.
    Text(&'a str),
    /// Text computed from an expression.
    DynText(&'a DynText<'a>),
    /// An expression child whose value is markup (or unknown).
    DynChild(&'a DynChild<'a>),
    /// A conditional whose test is not fixed at build time.
    Cond(&'a Cond<'a>),
    /// A list whose items are not fixed at build time.
    List(&'a List<'a>),
    /// A user component instance; `body` is what it rendered.
    Component(&'a Instance<'a>),
    /// Markup a component received from its caller (`children` or a JSX
    /// prop), lowered in the caller's scope.
    Slot(&'a Slot<'a>),
    /// A built-in tag.
    Builtin(&'a Builtin<'a>),
    /// A component imported from another module. Lowering across modules
    /// is the bundler's job (Stage 6); the call site is kept.
    External(&'a External<'a>),
    /// `createPortal(children, container)`: the content renders in an inert
    /// anchor in its place and the client moves it into the container.
    Portal(&'a Portal<'a>),
}

/// A portal (Go irtree/portal.go): written as
/// `<template data-krate-portal=ID data-krate-portal-target=SEL>content</template>`.
#[derive(Clone, Copy, Debug)]
pub struct Portal<'a> {
    pub slot: SlotId,
    /// The container as a CSS selector when it is a literal one
    /// (`document.body` is "body", `getElementById("x")` is "#x"); None when
    /// the client resolves the expression.
    pub target: Option<&'a str>,
    pub children: Nodes<'a>,
}

/// The XML namespace of an element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Namespace {
    Html,
    Svg,
    MathMl,
}

/// An intrinsic element.
#[derive(Clone, Copy, Debug)]
pub struct Element<'a> {
    pub tag: &'a str,
    pub ns: Namespace,
    pub hoistable: bool,
    /// Present when the element has dynamic attributes, a spread or
    /// bindings (the hydration target).
    pub slot: Option<SlotId>,
    pub attrs: &'a [Attr<'a>],
    pub spreads: &'a [Spread<'a>],
    pub bindings: &'a [Binding<'a>],
    pub content: Content<'a>,
}

/// What is inside an element.
#[derive(Clone, Copy, Debug)]
pub enum Content<'a> {
    /// Void elements (`<br>`, `<img>`, ...).
    Void,
    Children(Nodes<'a>),
    /// `dangerouslySetInnerHTML`.
    InnerHtml(InnerHtml<'a>),
}

/// The value of `dangerouslySetInnerHTML.__html`.
#[derive(Clone, Copy, Debug)]
pub enum InnerHtml<'a> {
    Static(&'a str),
    Dynamic {
        region: Region<'a>,
        initial: Option<&'a str>,
    },
}

/// An attribute as React writes it: the HTML attribute name and its
/// string value. Attributes React omits are not in the list.
#[derive(Clone, Copy, Debug)]
pub struct Attr<'a> {
    pub name: &'a str,
    pub value: AttrValue<'a>,
}

/// An attribute value.
#[derive(Clone, Copy, Debug)]
pub enum AttrValue<'a> {
    Static(&'a str),
    Dynamic(&'a DynAttr<'a>),
}

/// An attribute whose value is not fixed at build time.
#[derive(Clone, Copy, Debug)]
pub struct DynAttr<'a> {
    pub region: Region<'a>,
    /// The React prop name (`className`, `checked`, `style`).
    pub prop: &'a str,
    /// How a value of this prop is written; codegen applies the same rule
    /// at run time.
    pub rule: crate::dom::AttrRule,
    /// The initial value; None when the attribute is initially absent.
    pub initial: Initial<Option<&'a str>>,
}

/// An initial value the build either computed or could not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Initial<T> {
    Known(T),
    Unknown,
}

impl<T> Initial<T> {
    pub fn known(self) -> Option<T> {
        match self {
            Initial::Known(v) => Some(v),
            Initial::Unknown => None,
        }
    }
}

/// A spread (`{...props}`) the build could not expand.
#[derive(Clone, Copy, Debug)]
pub struct Spread<'a> {
    pub region: Region<'a>,
}

/// A run-time binding on an element.
#[derive(Clone, Copy, Debug)]
pub struct Binding<'a> {
    pub kind: BindingKind,
    /// The React prop (`onClick`, `ref`).
    pub prop: &'a str,
    pub expr: Option<&'a Expression<'a>>,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingKind {
    Event,
    Ref,
}

/// Dynamic text.
#[derive(Clone, Copy, Debug)]
pub struct DynText<'a> {
    pub region: Region<'a>,
    /// The initial text, not escaped.
    pub initial: Initial<&'a str>,
}

/// A dynamic expression child whose value is markup.
#[derive(Clone, Copy, Debug)]
pub struct DynChild<'a> {
    pub region: Region<'a>,
    pub initial: Initial<Nodes<'a>>,
}

/// The form of a conditional.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CondKind {
    /// `a && b`
    And,
    /// `a || b`
    Or,
    /// `a ?? b`
    Nullish,
    /// `a ? b : c`
    Ternary,
    /// `<Show when fallback>`
    Show,
}

impl CondKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CondKind::And => "&&",
            CondKind::Or => "||",
            CondKind::Nullish => "??",
            CondKind::Ternary => "?:",
            CondKind::Show => "Show",
        }
    }
}

/// A conditional whose test reads state (or is unknown).
#[derive(Clone, Copy, Debug)]
pub struct Cond<'a> {
    /// The region; `deps` are those of the test.
    pub region: Region<'a>,
    pub kind: CondKind,
    /// The branch taken initially: 0 for the consequent (`b` in `a && b`,
    /// `a ? b : c`, Show's children), 1 for the alternative (the left
    /// operand's own value for `&&`, `||` and `??`; `c`; Show's fallback).
    pub taken: Initial<u8>,
    pub initial: Nodes<'a>,
}

/// The form of a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    /// `items.map(...)` (also `flatMap`).
    Map,
    /// `<For each>`
    For,
}

/// A list whose items are not fixed at build time.
#[derive(Clone, Copy, Debug)]
pub struct List<'a> {
    /// The region; `deps` are those of the list expression.
    pub region: Region<'a>,
    pub kind: ListKind,
    /// Whether the items carry keys.
    pub keyed: bool,
    /// The initial items; None when the list is unknown.
    pub items: Initial<&'a [ListItem<'a>]>,
}

/// One item of a list.
#[derive(Clone, Copy, Debug)]
pub struct ListItem<'a> {
    pub key: Option<&'a str>,
    pub nodes: Nodes<'a>,
}

/// State needed to adopt a class error boundary.
#[derive(Clone, Copy, Debug)]
pub enum BoundaryState {
    Healthy,
    Recovered,
}

/// A rendered component.
#[derive(Clone, Copy, Debug)]
pub struct Instance<'a> {
    /// Whether a class boundary rendered its fallback on the server.
    pub recovery: Option<BoundaryState>,
    pub id: InstanceId,
    /// The component definition, when it was discovered in the module.
    pub component: Option<ComponentId>,
    pub name: &'a str,
    pub tier: Tier,
    pub props: &'a [Prop<'a>],
    /// Set when this instance starts a hydration or request-time region.
    pub boundary: Option<Boundary<'a>>,
    /// What it rendered (also for an island: its server markup).
    pub body: Nodes<'a>,
    /// The component could not be run at build time; `body` comes from
    /// its return expression alone, or is empty.
    pub partial: bool,
    /// A layout wrapping the page (the page arrives as its `children`).
    pub layout: bool,
    /// The module that defines the component and the 1-based line of its
    /// function ("" and 0 when unknown), for the dev component inspector.
    pub source: (&'a str, u32),
    /// The call site (`Name@path:line:col`) in a source with locations
    /// ([`krate_frontend::jsxsrc`]), or "".
    pub call: &'a str,
}

/// One prop at a component call site, as the snapshot and the island
/// serializer see it.
#[derive(Clone, Copy, Debug)]
pub struct Prop<'a> {
    pub name: &'a str,
    pub value: PropValue<'a>,
    pub deps: Deps<'a>,
}

#[derive(Clone, Copy, Debug)]
pub enum PropValue<'a> {
    /// JavaScript source of the value.
    Static(&'a str),
    Function,
    /// Markup (children or a JSX prop).
    Jsx,
    /// A value the build cannot serialize or compute.
    Opaque,
}

/// Where hydration or request-time rendering starts.
#[derive(Clone, Copy, Debug)]
pub struct Boundary<'a> {
    pub slot: SlotId,
    pub kind: BoundaryKind,
    /// The props as JavaScript source, when they can be serialized (an
    /// island's hydration props; `children` excluded).
    pub props_js: Option<&'a str>,
    /// The module that defines the component (a runtime component is
    /// rendered per request from it).
    pub module: &'a str,
    /// The export that names the component there ("default" or its name).
    pub export: Option<&'a str>,
    /// The call passes children (markup a per-request render cannot take
    /// from the build).
    pub has_children: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundaryKind {
    /// A client island: the component hydrates in the browser.
    Island,
    /// A runtime component: rendered per request and spliced in.
    Runtime,
}

/// Markup passed into a component, placed where it renders it.
#[derive(Clone, Copy, Debug)]
pub struct Slot<'a> {
    /// The prop it came through ("children" or a named slot prop).
    pub name: &'a str,
    /// Set when the slot's content can change (the prop reads state).
    pub region: Option<Region<'a>>,
    pub nodes: Nodes<'a>,
}

/// The tags the compiler provides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BuiltinKind {
    Head,
    Image,
    Icon,
    Link,
    Script,
    Style,
    Suspense,
    SyntaxHighlight,
}

impl BuiltinKind {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "Head" => BuiltinKind::Head,
            "Image" => BuiltinKind::Image,
            "Icon" => BuiltinKind::Icon,
            "Link" => BuiltinKind::Link,
            "Script" => BuiltinKind::Script,
            "Style" => BuiltinKind::Style,
            "Suspense" => BuiltinKind::Suspense,
            "SyntaxHighlight" => BuiltinKind::SyntaxHighlight,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            BuiltinKind::Head => "Head",
            BuiltinKind::Image => "Image",
            BuiltinKind::Icon => "Icon",
            BuiltinKind::Link => "Link",
            BuiltinKind::Script => "Script",
            BuiltinKind::Style => "Style",
            BuiltinKind::Suspense => "Suspense",
            BuiltinKind::SyntaxHighlight => "SyntaxHighlight",
        }
    }
}

/// A built-in tag.
///
/// `render` is the markup the tag produces in place with what the build
/// knows now: `<Link>` an anchor, `<Script>`/`<Style>` the raw element,
/// `<Image>` an `<img>`, `<Icon>` an empty `<span>`, `<SyntaxHighlight>` an
/// unhighlighted `<pre><code>`, `<Suspense>` its children and `<Head>`
/// nothing (its children are hoisted; see [`PageIr::head`]).
///
/// Image and icon processing are later stages: they replace `render` using
/// `props` (an [`Image`] gets a `<picture>`, an [`Icon`] its SVG).
#[derive(Clone, Copy, Debug)]
pub struct Builtin<'a> {
    pub kind: BuiltinKind,
    pub slot: SlotId,
    /// Evaluated props (children excluded).
    pub props: &'a [Prop<'a>],
    /// Lowered children: `<Head>` content, `<Suspense>` content,
    /// `<Link>` content.
    pub children: Nodes<'a>,
    /// `<Suspense fallback>` (lowered when it shows, or when the content
    /// holds a runtime component, which streams in after it).
    pub fallback: Nodes<'a>,
    pub render: Nodes<'a>,
    /// `<Suspense>`: the content suspended or threw, `render` is the
    /// fallback.
    pub suspended: bool,
    /// `<Suspense>`: the content holds a runtime component.
    pub runtime: bool,
    /// Static prop values later stages need without re-evaluating
    /// (`src`, `name`, `lang`, the code of `<SyntaxHighlight>`).
    pub data: BuiltinData<'a>,
    pub span: Span,
    /// The module the tag is written in, and its 1-based line and column
    /// there (for diagnostics).
    pub module: &'a str,
    pub line: u32,
    pub col: u32,
}

/// Inputs a later stage needs to finish a built-in tag.
#[derive(Clone, Copy, Debug)]
pub enum BuiltinData<'a> {
    None,
    /// `<Image>`: the source when known and its intrinsic size props.
    Image {
        src: Option<&'a str>,
        width: Option<&'a str>,
        height: Option<&'a str>,
        priority: bool,
    },
    /// `<Icon name>`.
    Icon {
        name: Option<&'a str>,
    },
    /// `<SyntaxHighlight lang highlight>{code}`.
    Code {
        lang: Option<&'a str>,
        code: Option<&'a str>,
        highlight: Option<&'a str>,
    },
}

/// A component from another module.
#[derive(Clone, Copy, Debug)]
pub struct External<'a> {
    pub key: Option<&'a str>,
    pub slot: SlotId,
    /// The path of the module whose JSX this is.
    pub module: &'a str,
    /// The import specifier and the imported name ("default" for a default
    /// import, "*" when the tag is a namespace member).
    pub source: &'a str,
    pub imported: &'a str,
    /// The tag as written.
    pub name: &'a str,
    pub props: &'a [Prop<'a>],
    /// Children lowered in the caller's scope.
    pub children: Nodes<'a>,
    /// The bindings of the caller the element (attributes and children)
    /// reads, other than imports, in order of first use, with their value
    /// as JavaScript when it is known at build time.
    pub captures: &'a [(&'a str, Option<&'a str>)],
    /// The captures without a value of their own that hold markup of this
    /// page (a layout's `children`), with their value as JavaScript in
    /// which `{"__krateSlotRef": ID}` stands for the markup of
    /// [`Self::slots`] with that id.
    pub slotted: &'a [(&'a str, &'a str)],
    /// The markup the captures hold, by id: `$` and the path from the
    /// capture to it (`$children`, `$props.children`, `$children.0`).
    pub slots: &'a [(&'a str, Nodes<'a>)],
    /// It renders the page a layout got as its children.
    pub wraps_page: bool,
    /// See [`Instance::call`].
    pub call: &'a str,
    pub span: Span,
}

/// Something the lowering could not represent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsupported {
    /// The path of the module the span is in.
    pub module: String,
    pub span: Span,
    pub reason: String,
    /// Whether the browser or the server renders the region again (see
    /// [`Declined::client`]).
    pub client: bool,
}

/// The IR of one page.
#[derive(Debug)]
pub struct PageIr<'a> {
    /// The page's initial render.
    pub root: Nodes<'a>,
    pub cells: &'a [Cell<'a>],
    /// Instances in creation (document) order.
    pub instances: Vec<InstanceSummary<'a>>,
    /// Number of slot ids handed out.
    pub slot_count: u32,
    /// Constructs lowering could not represent.
    pub unsupported: Vec<Unsupported>,
    /// Regions whose value the build could not compute.
    pub unresolved: u32,
    /// The page is a dynamic route's fallback template and depends on what
    /// a param says (it looks it up, compares or transforms it): only a
    /// render with the request's params is right.
    pub examines_params: bool,
    /// Rendering the page read a signal, wherever it comes from: the
    /// browser follows it. The regions only name the ones found in the
    /// module that reads them.
    pub reads_signals: bool,
    /// The regions the page's HTML is without, by module path: no value at
    /// build time, and neither the server nor a Suspense fallback fills
    /// them in.
    pub left_out: Vec<(String, Span)>,
    /// The attributes the page's HTML is without, for the same reason: module
    /// path, the value's span and the attribute ("..." for a spread).
    pub left_out_attrs: Vec<(String, Span, String)>,
    /// Where the render read `process` or `import.meta`: module path and
    /// offset in it.
    pub env_reads: Vec<(String, u32)>,
    /// Components the evaluator could not run, with its reason.
    pub declined: Vec<Declined>,
    /// Each useId call site and its server id, in render order.
    pub server_ids: Vec<String>,
    /// `lazy(() => import(..))` components whose module the build did not
    /// load (rendered as React's static renderer does, see
    /// [`LazyImport`]).
    pub lazy_imports: Vec<LazyImport<'a>>,
    /// The instance of the page component below its layouts (the entry
    /// itself without layouts), so later stages can tell what the page
    /// renders from what its layouts render.
    pub page: Option<InstanceId>,
    /// CSS scopes whose parts are in other components, with the options
    /// the render used (for the page's stylesheet).
    pub css_scopes: Vec<crate::lower::CssScopeUse>,
    /// Error boundaries that render their fallback because a component
    /// inside threw while the page was built.
    pub boundary_fallbacks: Vec<BoundaryFallback>,
    /// Diagnostics the render reported (with module paths and 1-based
    /// positions), including invalid markup errors that React would reject
    /// (invalid element or attribute name, children of a void element, an
    /// object rendered as a child), for the build to show.
    pub diagnostics: Vec<krate_diag::Diagnostic>,
}

/// A component that threw at build time inside an error boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundaryFallback {
    /// The module of the throwing call, its 1-based line and column.
    pub module: String,
    pub line: u32,
    pub col: u32,
    /// The error's message.
    pub message: String,
}

/// A lazy component whose loader imports a module. React's static
/// renderers cannot wait for it: inside `<Suspense>` the fallback renders,
/// outside the render fails (the region is left to the client). Streaming
/// renderers wait; loading the module needs the bundler (Stage 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LazyImport<'a> {
    /// The specifier of `import()`, when it is a string literal.
    pub source: Option<&'a str>,
    /// Where the lazy component is rendered.
    pub span: Span,
    /// Whether a `<Suspense>` showed its fallback for it.
    pub in_suspense: bool,
}

/// A component the evaluator could not run at build time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declined {
    /// The path of the module the span is in.
    pub module: String,
    pub span: Span,
    pub component: String,
    pub reason: &'static str,
    /// Whether the browser or the server renders it again (it hydrates,
    /// or is inside an island or a runtime component); otherwise the page
    /// has only the HTML the build gave it.
    pub client: bool,
}

/// Per-instance facts for consumers that do not walk the tree.
#[derive(Clone, Copy, Debug)]
pub struct InstanceSummary<'a> {
    pub id: InstanceId,
    /// The path of the component's module.
    pub module: &'a str,
    pub component: Option<ComponentId>,
    pub name: &'a str,
    pub partial: bool,
}

/// Island extraction changes byte offsets. Identify hook sites by their
/// enclosing bindings and ordinal within that scope instead.
pub fn id_sites(
    root: &std::path::Path,
    path: &str,
    semantic: &oxc_semantic::Semantic<'_>,
    is_id: impl Fn(&Expression<'_>) -> bool,
) -> rustc_hash::FxHashMap<u32, String> {
    use oxc_ast::AstKind;
    use std::hash::{Hash, Hasher};

    let path = std::path::Path::new(path);
    let relative = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    let nodes = semantic.nodes();
    let mut ordinals = rustc_hash::FxHashMap::default();
    let mut sites = rustc_hash::FxHashMap::default();
    for node in nodes.iter() {
        let AstKind::CallExpression(call) = node.kind() else {
            continue;
        };
        if !is_id(&call.callee) {
            continue;
        }
        let mut hash = rustc_hash::FxHasher::default();
        Some(std::ffi::OsStr::new(&relative)).hash(&mut hash);
        for ancestor in nodes.ancestor_kinds(node.id()) {
            match ancestor {
                AstKind::Function(f) => f.id.as_ref().map(|id| id.name.as_str()).hash(&mut hash),
                AstKind::VariableDeclarator(d) => {
                    d.id.get_binding_identifier()
                        .map(|id| id.name.as_str())
                        .hash(&mut hash)
                }
                _ => {}
            }
        }
        let key = hash.finish();
        let ordinal = ordinals.entry(key).or_insert(0u32);
        sites.insert(call.span.start, format!("{key:x}.{ordinal}"));
        *ordinal += 1;
    }
    sites
}

impl<'a> PageIr<'a> {
    /// Server ids grouped by call site, including on partially rendered pages.
    pub fn ids(&self) -> Option<&[String]> {
        (!self.server_ids.is_empty()).then_some(&self.server_ids[..])
    }

    /// The hoisted `<Head>` content, in document order.
    pub fn head(&self) -> Vec<Nodes<'a>> {
        let mut out = Vec::new();
        walk(self.root, &mut |n| {
            if let Node::Builtin(b) = n
                && b.kind == BuiltinKind::Head
            {
                out.push(b.children);
            }
        });
        out
    }

    /// Whether the browser has anything to do on the page: an event or
    /// ref binding, content or an attribute the build could not fix (or
    /// that reads state), a component it could not run, a boundary, a
    /// pending lazy import or Suspense. A page without any ships no
    /// hydration code. (Effects are in the compiled modules, not here.)
    pub fn needs_client(&self) -> bool {
        if self.unresolved > 0
            || self.reads_signals
            || !self.declined.is_empty()
            || !self.lazy_imports.is_empty()
            || !self.unsupported.is_empty()
        {
            return true;
        }
        needs_client(self.root)
    }

    /// The `<Head>` tags whose content the build could not compute (the
    /// browser fills it in, crawlers do not see it).
    pub fn deferred_heads(&self) -> Vec<&'a Builtin<'a>> {
        let mut out = Vec::new();
        walk(self.root, &mut |n| {
            if let Node::Builtin(b) = n
                && b.kind == BuiltinKind::Head
            {
                let mut unknown = false;
                walk(b.children, &mut |c| {
                    unknown |= match c {
                        Node::DynText(t) => t.initial == Initial::Unknown,
                        Node::DynChild(d) => matches!(d.initial, Initial::Unknown),
                        Node::Element(e) => e.attrs.iter().any(|a| {
                            matches!(a.value, AttrValue::Dynamic(d) if d.initial == Initial::Unknown)
                        }),
                        _ => false,
                    };
                });
                if unknown {
                    out.push(*b);
                }
            }
        });
        out
    }

    /// The island boundaries, in document order.
    pub fn islands(&self) -> Vec<&'a Instance<'a>> {
        let mut out = Vec::new();
        walk(self.root, &mut |n| {
            if let Node::Component(i) = n
                && i.boundary.is_some_and(|b| b.kind == BoundaryKind::Island)
            {
                out.push(*i);
            }
        });
        out
    }
}

/// Whether nodes need the browser (see [`PageIr::needs_client`]). A
/// runtime component's markup is the server's per request: the client
/// keeps it, so what it rendered at build time does not count.
pub(crate) fn needs_client(nodes: Nodes<'_>) -> bool {
    let fixed = |r: &Region<'_>| r.deps.is_empty();
    nodes.iter().any(|n| match n {
        Node::Element(e) => {
            !e.bindings.is_empty()
                || !e.spreads.is_empty()
                || e.attrs.iter().any(|a| {
                    a.name == "data-krate-action"
                        || match a.value {
                            AttrValue::Static(_) => false,
                            AttrValue::Dynamic(d) => {
                                !fixed(&d.region) || d.initial == Initial::Unknown
                            }
                        }
                })
                || match e.content {
                    Content::Void => false,
                    Content::Children(c) => needs_client(c),
                    Content::InnerHtml(InnerHtml::Static(_)) => false,
                    Content::InnerHtml(InnerHtml::Dynamic { region, initial }) => {
                        !fixed(&region) || initial.is_none()
                    }
                }
        }
        Node::Text(_) => false,
        Node::DynText(t) => !fixed(&t.region) || t.initial == Initial::Unknown,
        Node::DynChild(d) => match d.initial {
            Initial::Known(c) => !fixed(&d.region) || needs_client(c),
            Initial::Unknown => true,
        },
        Node::Cond(c) => {
            !fixed(&c.region) || c.taken == Initial::Unknown || needs_client(c.initial)
        }
        Node::List(l) => match l.items {
            Initial::Known(items) => {
                !fixed(&l.region) || items.iter().any(|it| needs_client(it.nodes))
            }
            Initial::Unknown => true,
        },
        Node::Component(i) => match i.boundary {
            Some(b) if b.kind == BoundaryKind::Runtime => false,
            Some(_) => true,
            None => i.partial || i.recovery.is_some() || needs_client(i.body),
        },
        Node::Slot(s) => s.region.is_some_and(|r| !fixed(&r)) || needs_client(s.nodes),
        Node::Builtin(b) => {
            b.kind == BuiltinKind::Suspense
                || needs_client(b.children)
                || needs_client(b.fallback)
                || (!matches!(b.kind, BuiltinKind::Head | BuiltinKind::Link)
                    && needs_client(b.render))
        }
        Node::External(_) | Node::Portal(_) => true,
    })
}

/// Visits every node, depth first, in document order. Head children,
/// Suspense fallbacks and built-in renders are visited too.
pub fn walk<'a>(nodes: Nodes<'a>, f: &mut dyn FnMut(&Node<'a>)) {
    for n in nodes {
        f(n);
        match n {
            Node::Element(e) => {
                if let Content::Children(c) = e.content {
                    walk(c, f);
                }
            }
            Node::Text(_) | Node::DynText(_) => {}
            Node::DynChild(d) => {
                if let Initial::Known(c) = d.initial {
                    walk(c, f);
                }
            }
            Node::Cond(c) => walk(c.initial, f),
            Node::List(l) => {
                if let Initial::Known(items) = l.items {
                    for it in items {
                        walk(it.nodes, f);
                    }
                }
            }
            Node::Component(i) => walk(i.body, f),
            Node::Slot(s) => walk(s.nodes, f),
            Node::Builtin(b) => {
                walk(b.children, f);
                walk(b.fallback, f);
                if !matches!(
                    b.kind,
                    BuiltinKind::Head | BuiltinKind::Suspense | BuiltinKind::Link
                ) {
                    walk(b.render, f);
                }
            }
            Node::External(x) => walk(x.children, f),
            Node::Portal(p) => walk(p.children, f),
        }
    }
}
