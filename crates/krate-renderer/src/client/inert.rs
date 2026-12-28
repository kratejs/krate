//! Which values of a module cannot change what a page shows.
//!
//! An expression in markup is read again when a signal behind it changes,
//! unless the compiler can show that there is none. A value is inert when
//! nothing done with it (a call, a read of a property, at any depth) can
//! read a signal, given arguments that are inert too: literals, data made of
//! them, and functions whose bodies mention nothing else. Everything else is
//! open: what a call of an unknown function gave, a parameter, a signal and
//! what mentions one, a class instance, a package that cannot be followed.
//!
//! The analysis only collects what a value mentions; a value is inert when
//! all of it is, followed through the module and its imports. There is no
//! list of ways to make a signal here.

use std::collections::{BTreeMap, BTreeSet};

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{NodeId, Scoping, Semantic, SemanticBuilder};
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};

use super::api::{ApiImports, is_runtime_api_source};
use super::scan::{RenderFns, RenderKind, scan};

/// The keys of an object literal; None when others are possible.
pub type Keys = Option<BTreeSet<String>>;

/// What a module exports under a name, before its imports are followed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Export {
    /// Mentions something in the module that is not inert.
    pub open: bool,
    /// The imports it mentions: the specifier and the exported name. It is
    /// inert when they all are.
    pub needs: BTreeSet<(String, String)>,
    pub keys: Keys,
    /// The one import in `needs`, exported again.
    pub alias: bool,
}

/// The values a module exports, and the specifiers of its `export * from`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exports {
    pub names: BTreeMap<String, Export>,
    pub stars: Vec<String>,
}

/// Something a value mentions.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Need {
    Symbol(SymbolId),
    /// A property of a binding.
    Member(SymbolId, String),
}

/// Globals that hold data, or functions that only work on what they are
/// given and on the state of the browser, which no signal follows.
fn inert_global(name: &str) -> bool {
    const NAMES: &[&str] = &[
        "undefined",
        "NaN",
        "Infinity",
        "arguments",
        "Object",
        "Array",
        "String",
        "Number",
        "Boolean",
        "BigInt",
        "Symbol",
        "Math",
        "JSON",
        "Date",
        "RegExp",
        "Intl",
        "Map",
        "Set",
        "WeakMap",
        "WeakSet",
        "WeakRef",
        "Promise",
        "Proxy",
        "Reflect",
        "Function",
        "Error",
        "TypeError",
        "RangeError",
        "SyntaxError",
        "ReferenceError",
        "URIError",
        "EvalError",
        "AggregateError",
        "ArrayBuffer",
        "SharedArrayBuffer",
        "DataView",
        "Atomics",
        "Int8Array",
        "Uint8Array",
        "Uint8ClampedArray",
        "Int16Array",
        "Uint16Array",
        "Int32Array",
        "Uint32Array",
        "Float32Array",
        "Float64Array",
        "BigInt64Array",
        "BigUint64Array",
        "parseInt",
        "parseFloat",
        "isNaN",
        "isFinite",
        "encodeURIComponent",
        "decodeURIComponent",
        "encodeURI",
        "decodeURI",
        "escape",
        "unescape",
        "btoa",
        "atob",
        "structuredClone",
        "queueMicrotask",
        "setTimeout",
        "clearTimeout",
        "setInterval",
        "clearInterval",
        "requestAnimationFrame",
        "cancelAnimationFrame",
        "requestIdleCallback",
        "cancelIdleCallback",
        "fetch",
        "console",
        "process",
        "performance",
        "crypto",
        "URL",
        "URLSearchParams",
        "Headers",
        "Request",
        "Response",
        "FormData",
        "Blob",
        "File",
        "FileReader",
        "AbortController",
        "AbortSignal",
        "TextEncoder",
        "TextDecoder",
        "Event",
        "CustomEvent",
        "EventTarget",
        "document",
        "navigator",
        "location",
        "history",
        "screen",
        "localStorage",
        "sessionStorage",
        "matchMedia",
        "getComputedStyle",
        "innerWidth",
        "innerHeight",
        "outerWidth",
        "outerHeight",
        "scrollX",
        "scrollY",
        "devicePixelRatio",
        "Element",
        "HTMLElement",
        "SVGElement",
        "Node",
        "CSS",
        "Image",
        "Audio",
        "IntersectionObserver",
        "ResizeObserver",
        "MutationObserver",
        "alert",
        "confirm",
        "prompt",
    ];
    NAMES.contains(&name)
}

/// The global object: what others put on it is not known.
fn is_global_object(name: &str) -> bool {
    matches!(name, "window" | "globalThis" | "self" | "global")
}

/// Exports of React and the runtime that follow nothing by themselves:
/// components, element and class name helpers.
fn inert_api(name: &str) -> bool {
    matches!(
        name,
        "clsx"
            | "cn"
            | "cva"
            | "twMerge"
            | "sameValue"
            | "isServerAction"
            | "memo"
            | "forwardRef"
            | "lazy"
            | "createRef"
            | "createElement"
            | "cloneElement"
            | "isValidElement"
            | "Children"
            | "jsx"
            | "jsxs"
            | "Fragment"
            | "StrictMode"
            | "Profiler"
            | "Suspense"
            | "Link"
            | "Head"
            | "Icon"
            | "Image"
            | "Script"
            | "Style"
            | "SyntaxHighlight"
            | "Slot"
    )
}

/// Methods that put their arguments into the object they are called on.
fn stores_arguments(method: &str) -> bool {
    matches!(
        method,
        "push" | "unshift" | "splice" | "fill" | "set" | "add"
    )
}

/// Collects what a piece of code mentions.
struct Mentions<'s> {
    scoping: &'s Scoping,
    fns: &'s RenderFns,
    /// Bindings of the runtime's and React's exports: the name, or None for
    /// the module as a whole.
    api: &'s FxHashMap<SymbolId, Option<String>>,
    open: bool,
    needs: FxHashSet<Need>,
    /// Bindings the code declares: what they hold is part of it.
    own: FxHashSet<SymbolId>,
}

impl<'s> Mentions<'s> {
    fn new(cx: &'s Cx<'_>, scoping: &'s Scoping) -> Self {
        Mentions {
            scoping,
            fns: cx.fns,
            api: &cx.api,
            open: false,
            needs: FxHashSet::default(),
            own: FxHashSet::default(),
        }
    }

    fn symbol(&self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        let reference = id.reference_id.get()?;
        self.scoping.get_reference(reference).symbol_id()
    }

    fn is_global(&self, id: &IdentifierReference<'_>) -> bool {
        id.reference_id
            .get()
            .is_some_and(|r| self.scoping.get_reference(r).symbol_id().is_none())
    }

    /// A property read of a binding or a global. False for another object.
    fn member(&mut self, object: &Expression<'_>, name: &str) -> bool {
        let Expression::Identifier(id) = object.get_inner_expression() else {
            return false;
        };
        if self.is_global(id) {
            if !is_global_object(&id.name) {
                return false;
            }
            self.open |= !inert_global(name);
            return true;
        }
        let Some(sym) = self.symbol(id) else {
            return false;
        };
        match self.api.get(&sym) {
            Some(None) => self.open |= !inert_api(name),
            Some(Some(_)) => return false,
            None => {
                self.needs.insert(Need::Member(sym, name.to_owned()));
            }
        }
        true
    }

    fn needs(self) -> impl Iterator<Item = Need> {
        let own = self.own;
        self.needs.into_iter().filter(move |n| {
            let (Need::Symbol(s) | Need::Member(s, _)) = n;
            !own.contains(s)
        })
    }
}

impl<'a> Visit<'a> for Mentions<'_> {
    fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
        self.own.extend(id.symbol_id.get());
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        // A name the compiler made has no reference: the value of a hook.
        if id.reference_id.get().is_none() {
            self.open = true;
        } else if let Some(sym) = self.symbol(id) {
            match self.api.get(&sym) {
                Some(name) => self.open |= !name.as_deref().is_some_and(inert_api),
                None => {
                    self.needs.insert(Need::Symbol(sym));
                }
            }
        } else {
            self.open |= !inert_global(&id.name);
        }
    }

    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        if !self.member(&m.object, &m.property.name) {
            walk::walk_static_member_expression(self, m);
        }
    }

    fn visit_computed_member_expression(&mut self, m: &ComputedMemberExpression<'a>) {
        let name = m.static_property_name();
        match name.as_ref().and_then(|n| n.as_str()) {
            Some(name) if self.member(&m.object, name) => {}
            _ => walk::walk_computed_member_expression(self, m),
        }
    }

    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        // A ref is written without anyone being told, and an id stays.
        let name = match c.callee.get_inner_expression() {
            Expression::Identifier(id) => self
                .symbol(id)
                .and_then(|s| self.api.get(&s))
                .and_then(|n| n.as_deref()),
            Expression::StaticMemberExpression(m) => match m.object.get_inner_expression() {
                Expression::Identifier(id)
                    if self.symbol(id).and_then(|s| self.api.get(&s)) == Some(&None) =>
                {
                    Some(m.property.name.as_str())
                }
                _ => None,
            },
            _ => None,
        };
        if !matches!(name, Some("useRef" | "createRef" | "useId")) {
            walk::walk_call_expression(self, c);
        }
    }

    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.open = true;
    }

    fn visit_new_expression(&mut self, n: &NewExpression<'a>) {
        // An instance of a class of the project or a package holds anything.
        let mut class = n.callee.get_inner_expression();
        while let Expression::StaticMemberExpression(m) = class {
            class = m.object.get_inner_expression();
        }
        self.open |= !matches!(class, Expression::Identifier(id) if self.is_global(id));
        walk::walk_new_expression(self, n);
    }

    fn visit_class(&mut self, c: &Class<'a>) {
        if let Some(id) = &c.id {
            self.visit_binding_identifier(id);
        }
        self.open |= !self.fns.classes.contains_key(&c.span.start);
    }

    fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
        match self.fns.by_start.get(&f.span.start) {
            // A component follows what it reads itself, wherever it is
            // rendered.
            Some(RenderKind::Component | RenderKind::ForwardRef) => {
                if let Some(id) = &f.id {
                    self.visit_binding_identifier(id);
                }
            }
            Some(RenderKind::Hook) => self.open = true,
            None => walk::walk_function(self, f, flags),
        }
    }

    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        match self.fns.by_start.get(&f.span.start) {
            Some(RenderKind::Component | RenderKind::ForwardRef) => {}
            Some(RenderKind::Hook) => self.open = true,
            None => walk::walk_arrow_function_expression(self, f),
        }
    }

    // Markup is compiled to parts that follow what they read.
    fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {}
    fn visit_jsx_fragment(&mut self, _: &JSXFragment<'a>) {}

    // Types are not there when the code runs.
    fn visit_ts_type(&mut self, _: &TSType<'a>) {}
    fn visit_ts_type_annotation(&mut self, _: &TSTypeAnnotation<'a>) {}
    fn visit_ts_type_parameter_declaration(&mut self, _: &TSTypeParameterDeclaration<'a>) {}
    fn visit_ts_type_parameter_instantiation(&mut self, _: &TSTypeParameterInstantiation<'a>) {}
    fn visit_ts_type_alias_declaration(&mut self, _: &TSTypeAliasDeclaration<'a>) {}
    fn visit_ts_interface_declaration(&mut self, _: &TSInterfaceDeclaration<'a>) {}
}

/// What the analysis of a module reads.
struct Cx<'s> {
    fns: &'s RenderFns,
    api: FxHashMap<SymbolId, Option<String>>,
    /// Bindings of other modules' exports: the specifier and the name, or
    /// None for a namespace.
    imports: FxHashMap<SymbolId, (String, Option<String>)>,
    /// Bindings the module exports.
    exported: FxHashSet<SymbolId>,
}

impl<'s> Cx<'s> {
    fn new(program: &Program<'_>, scoping: &Scoping, fns: &'s RenderFns) -> Self {
        let mut cx = Cx {
            fns,
            api: FxHashMap::default(),
            imports: FxHashMap::default(),
            exported: FxHashSet::default(),
        };
        let root = |name: &str| scoping.get_root_binding(name.into());
        for stmt in &program.body {
            match stmt {
                Statement::ImportDeclaration(d) => {
                    let source = d.source.value.as_str().unwrap_or("");
                    for spec in d.specifiers.iter().flatten() {
                        let name = match spec {
                            ImportDeclarationSpecifier::ImportSpecifier(s) => {
                                Some(s.imported.name().to_string())
                            }
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                                Some("default".to_owned())
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => None,
                        };
                        let Some(sym) = spec.local().symbol_id.get() else {
                            continue;
                        };
                        if is_runtime_api_source(source) {
                            cx.api.insert(sym, name.filter(|n| n != "default"));
                        } else {
                            cx.imports.insert(sym, (source.to_owned(), name));
                        }
                    }
                }
                Statement::ExportDeclaration(e) => match &e.declaration {
                    Declaration::VariableDeclaration(v) => {
                        let ids = v
                            .declarations
                            .iter()
                            .flat_map(|d| d.id.get_binding_identifiers());
                        cx.exported.extend(ids.filter_map(|id| id.symbol_id.get()));
                    }
                    d => {
                        let id = d.id().and_then(|id| id.symbol_id.get());
                        cx.exported.extend(id);
                    }
                },
                Statement::ExportNamedDeclaration(e) => cx
                    .exported
                    .extend(e.specifiers.iter().filter_map(|s| root(&s.local.name()))),
                Statement::ExportDefaultDeclaration(e) => {
                    if let Some(Expression::Identifier(id)) = e.declaration.as_expression() {
                        cx.exported.extend(root(&id.name));
                    }
                }
                _ => {}
            }
        }
        cx
    }

    /// What a binding of the module holds.
    fn binding(&self, semantic: &Semantic<'_>, sym: SymbolId) -> Binding {
        let scoping = semantic.scoping();
        let nodes = semantic.nodes();
        let decl = scoping.symbol_declaration(sym);
        let mut m = Mentions::new(self, scoping);
        let mut keys = None;
        let mut empty = false;
        match nodes.kind(decl) {
            AstKind::VariableDeclarator(d) => {
                m.visit_binding_pattern(&d.id);
                match (&d.init, nodes.parent_kind(nodes.parent_id(decl))) {
                    (Some(init), _) => m.visit_expression(init),
                    (None, AstKind::ForOfStatement(f)) => m.visit_expression(&f.right),
                    // Its writes say what it holds.
                    (None, _) => {}
                }
                let Some(init) = &d.init else {
                    return self.with_writes(semantic, sym, m, None);
                };
                if d.id.is_binding_identifier() {
                    keys = object_keys(init);
                    empty = is_empty_container(init);
                }
            }
            AstKind::Function(f) => m.visit_function(f, ScopeFlags::Function),
            AstKind::Class(c) => m.visit_class(c),
            AstKind::TSEnumDeclaration(_) => {}
            AstKind::FormalParameter(p) => self.parameter(semantic, decl, p, &mut m),
            _ => return Binding::open(),
        }
        m.own.insert(sym);
        let mut handed_on = self.exported.contains(&sym);
        for r in scoping.get_resolved_references(sym) {
            handed_on |= self.stored_into(semantic, r.node_id(), &mut m);
        }
        // Whoever gets an empty container may put anything into it.
        m.open |= empty && handed_on;
        self.with_writes(semantic, sym, m, keys)
    }

    /// Adds the values assigned to a binding.
    fn with_writes(
        &self,
        semantic: &Semantic<'_>,
        sym: SymbolId,
        mut m: Mentions<'_>,
        keys: Keys,
    ) -> Binding {
        let nodes = semantic.nodes();
        let mut written = false;
        for r in semantic.scoping().get_resolved_references(sym) {
            if !r.is_write() {
                continue;
            }
            written = true;
            match nodes.parent_kind(r.node_id()) {
                AstKind::AssignmentExpression(a) => m.visit_expression(&a.right),
                AstKind::UpdateExpression(_) => {}
                _ => m.open = true,
            }
        }
        m.own.insert(sym);
        Binding {
            open: m.open,
            needs: m.needs().collect(),
            keys: keys.filter(|_| !written),
        }
    }

    /// Adds what a parameter can be: what the calls of its function pass, or
    /// what the function it is a callback of has. Open when a call is not
    /// seen.
    fn parameter<'a>(
        &self,
        semantic: &Semantic<'a>,
        decl: NodeId,
        param: &FormalParameter<'a>,
        m: &mut Mentions<'_>,
    ) {
        let nodes = semantic.nodes();
        m.visit_binding_pattern(&param.pattern);
        if let Some(d) = &param.initializer {
            m.visit_expression(d);
        }
        let list = nodes.parent_id(decl);
        let function = nodes.parent_id(list);
        let (AstKind::FormalParameters(params), start) =
            (nodes.kind(list), nodes.kind(function).span().start)
        else {
            return;
        };
        let place = params.items.iter().position(|p| p.span == param.span);
        let Some(place) = place.filter(|_| !self.fns.by_start.contains_key(&start)) else {
            m.open = true;
            return;
        };
        let name = match nodes.kind(function) {
            AstKind::Function(f) if f.is_declaration() => f.id.as_ref(),
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => {
                match nodes.parent_kind(function) {
                    AstKind::VariableDeclarator(d) => match &d.id {
                        BindingPattern::BindingIdentifier(id) => Some(&**id),
                        _ => None,
                    },
                    _ => return self.handed_function(semantic, function, m),
                }
            }
            _ => None,
        };
        let Some(sym) = name.and_then(|id| id.symbol_id.get()) else {
            m.open = true;
            return;
        };
        if self.exported.contains(&sym) || semantic.scoping().symbol_is_mutated(sym) {
            m.open = true;
            return;
        }
        for r in semantic.scoping().get_resolved_references(sym) {
            let at = r.node_id();
            match nodes.parent_kind(at) {
                AstKind::CallExpression(c) if c.callee.span() == nodes.kind(at).span() => {
                    m.open |= c.arguments.iter().any(Argument::is_spread);
                    if let Some(a) = c.arguments.get(place) {
                        m.visit_argument(a);
                    }
                }
                _ => self.handed_function(semantic, at, m),
            }
        }
    }

    /// Adds what a function gets when it is passed on at `at`:
    /// `list.map(f)`, `Array.from(list, f)`, `<For each={list}>{f}</For>`.
    fn handed_function(&self, semantic: &Semantic<'_>, at: NodeId, m: &mut Mentions<'_>) {
        let nodes = semantic.nodes();
        let mut at = at;
        while let AstKind::ParenthesizedExpression(_) = nodes.parent_kind(at) {
            at = nodes.parent_id(at);
        }
        let function = nodes.kind(at).span();
        let up = nodes.parent_id(at);
        match nodes.kind(up) {
            AstKind::CallExpression(c) if c.callee.span() != function => {
                let folds = matches!(&c.callee, Expression::StaticMemberExpression(e)
                    if e.property.name.starts_with("reduce"));
                m.visit_expression(&c.callee);
                for a in &c.arguments {
                    if a.span() != function || folds {
                        m.visit_argument(a);
                    }
                }
            }
            AstKind::JSXExpressionContainer(_)
                if let AstKind::JSXElement(el) = nodes.parent_kind(up)
                    && matches!(&el.opening_element.name, JSXElementName::IdentifierReference(id)
                        if m.is_global(id) && matches!(id.name.as_str(), "For" | "Show")) =>
            {
                for a in &el.opening_element.attributes {
                    let JSXAttributeItem::Attribute(a) = a else {
                        m.open = true;
                        continue;
                    };
                    if let Some(JSXAttributeValue::ExpressionContainer(c)) = &a.value
                        && let Some(e) = c.expression.as_expression()
                        && a.name.as_identifier().is_some_and(|n| n.name != "fallback")
                    {
                        m.visit_expression(e);
                    }
                }
            }
            _ => m.open = true,
        }
    }

    /// Adds what the code around a reference puts into the object it names:
    /// `x.a = value`, `x.push(value)`, `Object.assign(x, value)`. True when
    /// the object is handed to a function.
    fn stored_into<'a>(&self, semantic: &Semantic<'a>, at: NodeId, m: &mut impl Visit<'a>) -> bool {
        let nodes = semantic.nodes();
        let mut at = at;
        let mut method = None;
        loop {
            let from = nodes.kind(at).span();
            let up = nodes.parent_id(at);
            match nodes.kind(up) {
                AstKind::StaticMemberExpression(e) if e.object.span() == from => {
                    method = Some(e.property.name.as_str());
                }
                AstKind::ComputedMemberExpression(e) if e.object.span() == from => {
                    method = Some("");
                }
                AstKind::ParenthesizedExpression(_)
                | AstKind::TSAsExpression(_)
                | AstKind::TSNonNullExpression(_)
                | AstKind::ChainExpression(_) => {}
                AstKind::AssignmentExpression(e) => {
                    if method.is_some() && e.left.span() == from {
                        m.visit_expression(&e.right);
                    }
                    return false;
                }
                AstKind::CallExpression(c) if c.callee.span() == from => {
                    if method.is_some_and(stores_arguments) {
                        m.visit_arguments(&c.arguments);
                    }
                    return false;
                }
                AstKind::CallExpression(c) => {
                    if method.is_some() {
                        return false;
                    }
                    if matches!(&c.callee, Expression::StaticMemberExpression(e)
                        if matches!(&e.object, Expression::Identifier(o) if o.name == "Object"))
                    {
                        m.visit_arguments(&c.arguments);
                        return false;
                    }
                    return true;
                }
                _ => return false,
            }
            at = up;
        }
    }

    /// Finds [`Inert::hidden`]: `items.push(reader)`, where `items` is an inert
    /// import and `reader` reads one of `signals` when it is used.
    fn hidden_readers(
        &self,
        semantic: &Semantic<'_>,
        inert: &Inert,
        signals: &FxHashSet<SymbolId>,
    ) -> Vec<(Span, String)> {
        let mut out = Vec::new();
        let scoping = semantic.scoping();
        let nodes = semantic.nodes();
        for &sym in self.imports.keys().filter(|s| inert.inert.contains(s)) {
            for r in scoping.get_resolved_references(sym) {
                let mut m = Readers::new(scoping);
                self.stored_into(semantic, r.node_id(), &mut m);
                let mut seen = FxHashSet::default();
                while let Some(s) = m.found.pop() {
                    if signals.contains(&s) {
                        let at = nodes.kind(r.node_id()).span();
                        out.push((at, scoping.symbol_name(sym).to_owned()));
                        break;
                    }
                    if !seen.insert(s) {
                        continue;
                    }
                    match nodes.kind(scoping.symbol_declaration(s)) {
                        AstKind::VariableDeclarator(d) => m.visit_variable_declarator(d),
                        AstKind::Function(f) => m.visit_function(f, ScopeFlags::Function),
                        _ => {}
                    }
                }
            }
        }
        out.sort_by_key(|(at, _)| at.start);
        out
    }
}

/// Collects the bindings a value may read later: `() => count()` and `count`
/// itself, but not `count()`, which gives what the signal has now.
struct Readers<'s> {
    scoping: &'s Scoping,
    functions: u32,
    found: Vec<SymbolId>,
}

impl<'s> Readers<'s> {
    fn new(scoping: &'s Scoping) -> Self {
        Readers {
            scoping,
            functions: 0,
            found: Vec::new(),
        }
    }
}

impl<'a> Visit<'a> for Readers<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        let sym = id.reference_id.get();
        let sym = sym.and_then(|r| self.scoping.get_reference(r).symbol_id());
        self.found.extend(sym);
    }
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if self.functions == 0 && matches!(c.callee, Expression::Identifier(_)) {
            self.visit_arguments(&c.arguments);
        } else {
            walk::walk_call_expression(self, c);
        }
    }
    fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
        self.functions += 1;
        walk::walk_function(self, f, flags);
        self.functions -= 1;
    }
    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        self.functions += 1;
        walk::walk_arrow_function_expression(self, f);
        self.functions -= 1;
    }
}

/// The keys of an object literal without spreads and computed keys.
fn object_keys(init: &Expression<'_>) -> Keys {
    let Expression::ObjectExpression(o) = init.get_inner_expression() else {
        return None;
    };
    o.properties
        .iter()
        .map(|p| match p {
            ObjectPropertyKind::ObjectProperty(p) => {
                Some(p.key.static_name()?.as_str()?.to_owned())
            }
            _ => None,
        })
        .collect()
}

/// `[]`, `{}`, `new Map()`.
fn is_empty_container(init: &Expression<'_>) -> bool {
    match init.get_inner_expression() {
        Expression::ArrayExpression(a) => a.elements.is_empty(),
        Expression::ObjectExpression(o) => o.properties.is_empty(),
        Expression::NewExpression(n) => n.arguments.is_empty(),
        _ => false,
    }
}

/// What a binding holds, before what it mentions is followed.
#[derive(Debug, Default)]
struct Binding {
    open: bool,
    needs: Vec<Need>,
    keys: Keys,
}

impl Binding {
    fn open() -> Self {
        Binding {
            open: true,
            ..Default::default()
        }
    }

    /// Whether reading `key` of the object literal is known to give what the
    /// literal has.
    fn has(&self, key: &str) -> bool {
        self.keys.as_ref().is_none_or(|k| k.contains(key))
    }
}

/// The inert bindings of a module.
#[derive(Debug, Default)]
pub struct Inert {
    inert: FxHashSet<SymbolId>,
    keys: FxHashMap<SymbolId, BTreeSet<String>>,
    /// `...rest` of an object pattern: a copy, whose properties are values.
    copies: FxHashSet<SymbolId>,
    /// Inert members of namespace imports.
    members: FxHashSet<(SymbolId, String)>,
    api: FxHashMap<SymbolId, Option<String>>,
    /// Where the module puts something that reads a signal into an inert
    /// import, and the import's local name. The modules that show the import
    /// do not see it.
    pub hidden: Vec<(Span, String)>,
}

impl Inert {
    /// Analyses a module. `imported` holds the inert imports: by local name,
    /// or `ns.member` for a namespace, with the keys of an object literal.
    pub fn of_module(
        program: &Program<'_>,
        semantic: &Semantic<'_>,
        fns: &RenderFns,
        imported: &BTreeMap<String, Keys>,
        signals: &FxHashSet<SymbolId>,
    ) -> Inert {
        let scoping = semantic.scoping();
        let cx = Cx::new(program, scoping, fns);
        let mut out = Inert::default();
        for node in semantic.nodes().iter() {
            if let AstKind::ObjectPattern(p) = node.kind()
                && let Some(rest) = &p.rest
                && let BindingPattern::BindingIdentifier(id) = &rest.argument
            {
                out.copies.extend(id.symbol_id.get());
            }
        }
        for (&sym, (_, name)) in &cx.imports {
            let local = scoping.symbol_name(sym);
            if name.is_none() {
                let prefix = format!("{local}.");
                let members = imported.keys().filter_map(|k| k.strip_prefix(&prefix));
                out.members.extend(members.map(|m| (sym, m.to_owned())));
            } else if let Some(keys) = imported.get(local) {
                out.inert.insert(sym);
                if let Some(keys) = keys {
                    out.keys.insert(sym, keys.clone());
                }
            }
        }
        let bindings: FxHashMap<SymbolId, Binding> = scoping
            .symbol_ids()
            .filter(|s| !cx.imports.contains_key(s) && !cx.api.contains_key(s))
            .map(|s| (s, cx.binding(semantic, s)))
            .collect();
        // A binding is inert until something it needs is not, so functions
        // that call each other do not make each other open.
        let mut users: FxHashMap<SymbolId, Vec<SymbolId>> = FxHashMap::default();
        let mut open: Vec<SymbolId> = Vec::new();
        for (&sym, b) in &bindings {
            let missing = |n: &Need| match n {
                Need::Symbol(s) => !bindings.contains_key(s) && !out.inert.contains(s),
                Need::Member(s, name) => match bindings.get(s) {
                    Some(b) => !b.has(name),
                    None => !out.reads(*s, name),
                },
            };
            if b.open || b.needs.iter().any(missing) {
                open.push(sym);
                continue;
            }
            for n in &b.needs {
                let (Need::Symbol(s) | Need::Member(s, _)) = n;
                users.entry(*s).or_default().push(sym);
            }
        }
        let mut closed: FxHashSet<SymbolId> = bindings.keys().copied().collect();
        while let Some(sym) = open.pop() {
            if closed.remove(&sym) {
                open.extend(users.remove(&sym).into_iter().flatten());
            }
        }
        for (sym, b) in bindings {
            if closed.contains(&sym) {
                out.inert.insert(sym);
                if let Some(keys) = b.keys {
                    out.keys.insert(sym, keys);
                }
            }
        }
        out.hidden = cx.hidden_readers(semantic, &out, signals);
        out.api = cx.api;
        out
    }

    fn reads(&self, object: SymbolId, name: &str) -> bool {
        self.members.contains(&(object, name.to_owned()))
            || self.inert.contains(&object)
                && self.keys.get(&object).is_none_or(|k| k.contains(name))
    }

    /// Whether a part of an expression is shown to read nothing that can
    /// change, and to give a value that does not either.
    /// `given` are bindings whose changes do not count.
    pub fn shows(
        &self,
        scoping: &Scoping,
        fns: &RenderFns,
        piece: Piece<'_, '_>,
        given: &FxHashSet<SymbolId>,
    ) -> bool {
        let mut m = Mentions {
            scoping,
            fns,
            api: &self.api,
            open: false,
            needs: FxHashSet::default(),
            own: FxHashSet::default(),
        };
        match piece {
            Piece::Call(c) => m.visit_call_expression(c),
            Piece::Member(e) => m.visit_static_member_expression(e),
            Piece::Computed(e) => m.visit_computed_member_expression(e),
            Piece::Template(t) => m.visit_tagged_template_expression(t),
            Piece::Value(e) => {
                if let Expression::Identifier(id) = e.get_inner_expression()
                    && m.symbol(id).is_some_and(|s| self.copies.contains(&s))
                {
                    return true;
                }
                m.visit_expression(e)
            }
        }
        !m.open
            && m.needs().all(|n| match n {
                Need::Symbol(s) => self.inert.contains(&s) || given.contains(&s),
                Need::Member(s, name) => self.reads(s, &name) || given.contains(&s),
            })
    }
}

/// A part of an expression that reads something ([`Inert::shows`]).
pub enum Piece<'e, 'a> {
    Call(&'e CallExpression<'a>),
    Member(&'e StaticMemberExpression<'a>),
    Computed(&'e ComputedMemberExpression<'a>),
    Template(&'e TaggedTemplateExpression<'a>),
    /// A value whose properties are read.
    Value(&'e Expression<'a>),
}

/// What a module exports, for [`Inert::of_module`] of the modules that
/// import it. Empty when it does not parse.
pub fn inert_exports(path: &str, source: &str) -> Exports {
    let mut out = Exports::default();
    if !source.contains("export") {
        return out;
    }
    krate_frontend::with_allocator(|alloc| {
        let st = super::client_source_type(path);
        let ret = oxc_parser::Parser::new(alloc, source, st).parse();
        if ret.diagnostics.has_errors() {
            return;
        }
        let program = &ret.program;
        let semantic = SemanticBuilder::new()
            .with_build_nodes(true)
            .build(program)
            .semantic;
        let scoping = semantic.scoping();
        let fns = scan(program, &semantic, &ApiImports::collect(program));
        let cx = Cx::new(program, scoping, &fns);
        let mut x = Exporter {
            cx: &cx,
            semantic: &semantic,
            bindings: FxHashMap::default(),
        };
        let mut add = |name: String, export: Export| {
            out.names.insert(name, export);
        };
        let from = |spec: &str, name: &str| Export {
            needs: BTreeSet::from([(spec.to_owned(), name.to_owned())]),
            alias: true,
            ..Default::default()
        };
        for stmt in &program.body {
            match stmt {
                Statement::ExportDeclaration(e) => {
                    let ids: Vec<&BindingIdentifier<'_>> = match &e.declaration {
                        Declaration::VariableDeclaration(v) => v
                            .declarations
                            .iter()
                            .flat_map(|d| d.id.get_binding_identifiers())
                            .collect(),
                        d => d.id().into_iter().collect(),
                    };
                    for id in ids {
                        if let Some(sym) = id.symbol_id.get() {
                            add(id.name.to_string(), x.export(sym));
                        }
                    }
                }
                Statement::ExportNamedDeclaration(e) => {
                    for s in &e.specifiers {
                        if let Some(sym) = scoping.get_root_binding(s.local.name().as_str().into())
                        {
                            add(s.exported.name().to_string(), x.export(sym));
                        }
                    }
                }
                Statement::ExportFromDeclaration(e) => {
                    let source = e.source.value.as_str().unwrap_or("");
                    for s in &e.specifiers {
                        let name = s.local.name();
                        let mut export = from(source, &name);
                        if is_runtime_api_source(source) {
                            export = Export {
                                open: !inert_api(&name),
                                ..Default::default()
                            };
                        }
                        add(s.exported.name().to_string(), export);
                    }
                }
                Statement::ExportAllDeclaration(e) if e.exported.is_none() => {
                    out.stars
                        .push(e.source.value.as_str().unwrap_or("").to_owned());
                }
                Statement::ExportDefaultDeclaration(e) => {
                    let mut m = Mentions::new(&cx, scoping);
                    let mut keys = None;
                    match &e.declaration {
                        ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                            m.visit_function(f, ScopeFlags::Function)
                        }
                        ExportDefaultDeclarationKind::ClassDeclaration(c) => m.visit_class(c),
                        d => match d.as_expression() {
                            Some(Expression::Identifier(id)) if m.symbol(id).is_some() => {
                                let sym = m.symbol(id).expect("a binding");
                                add("default".to_owned(), x.export(sym));
                                continue;
                            }
                            Some(e) => {
                                m.open = is_empty_container(e);
                                keys = object_keys(e);
                                m.visit_expression(e);
                            }
                            None => continue,
                        },
                    }
                    let export = x.follow(m.open, m.needs().collect(), keys);
                    add("default".to_owned(), export);
                }
                _ => {}
            }
        }
    });
    out
}

/// Follows what the exports of a module mention to its imports.
struct Exporter<'s, 'a> {
    cx: &'s Cx<'s>,
    semantic: &'s Semantic<'a>,
    bindings: FxHashMap<SymbolId, Binding>,
}

impl Exporter<'_, '_> {
    fn export(&mut self, sym: SymbolId) -> Export {
        if let Some(name) = self.cx.api.get(&sym) {
            return Export {
                open: !name.as_deref().is_some_and(inert_api),
                ..Default::default()
            };
        }
        let alias = self.cx.imports.contains_key(&sym);
        let keys = if alias {
            None
        } else {
            self.binding(sym).keys.clone()
        };
        // `export let count`: its readers cannot tell when it changes.
        let written = self.semantic.scoping().symbol_is_mutated(sym);
        let mut export = self.follow(written, vec![Need::Symbol(sym)], keys);
        export.alias = alias && !export.open;
        export
    }

    fn binding(&mut self, sym: SymbolId) -> &Binding {
        self.bindings
            .entry(sym)
            .or_insert_with(|| self.cx.binding(self.semantic, sym))
    }

    fn follow(&mut self, open: bool, mut queue: Vec<Need>, keys: Keys) -> Export {
        let mut out = Export {
            open,
            keys,
            ..Default::default()
        };
        let mut seen = FxHashSet::default();
        while let Some(need) = queue.pop() {
            if out.open {
                break;
            }
            let (sym, member) = match need {
                Need::Symbol(s) => (s, None),
                Need::Member(s, name) => (s, Some(name)),
            };
            if let Some((spec, name)) = self.cx.imports.get(&sym) {
                match name.clone().or(member) {
                    Some(name) => {
                        out.needs.insert((spec.clone(), name));
                    }
                    // The module as a value.
                    None => out.open = true,
                }
                continue;
            }
            let b = self.binding(sym);
            out.open |= b.open || member.is_some_and(|m| !b.has(&m));
            if seen.insert(sym) {
                queue.extend(b.needs.iter().cloned());
            }
        }
        if out.open {
            out.needs.clear();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names that are inert on their own, and `name: spec#import` for
    /// those that depend on imports.
    fn exports(src: &str) -> Vec<String> {
        let e = inert_exports("a.tsx", src);
        assert!(!e.names.is_empty(), "does not parse: {src}");
        e.names
            .into_iter()
            .filter(|(_, x)| !x.open)
            .map(|(n, x)| {
                let needs: Vec<String> = x.needs.iter().map(|(s, i)| format!("{s}#{i}")).collect();
                if needs.is_empty() {
                    n
                } else {
                    format!("{n}: {}", needs.join(" "))
                }
            })
            .collect()
    }

    #[test]
    fn data_and_functions_of_it_are_inert() {
        let src = r#"
            export const list = [{ label: 'a', at: new Date(0) }, { label: 'b' }];
            export const find = (n: number): string => list.filter((x) => x.label.length > n).map((x) => x.label).join(', ');
            export function even(n: number): boolean { return n === 0 || odd(n - 1); }
            function odd(n: number): boolean { return n !== 0 && even(n - 1); }
            export enum Color { Red, Blue = 'b' }
            export const nav = [{ icon: Home, make: () => <Home /> }];
            function Home() { return <i />; }
            export const load = () => import('./other');
            const seen: string[] = []; seen.push('x');
            export const count = () => seen.length;
        "#;
        let all = ["Color", "count", "even", "find", "list", "load", "nav"];
        assert_eq!(exports(src), all);
    }

    #[test]
    fn what_cannot_be_seen_through_is_open() {
        let src = r#"
            import { createSignal } from '@krate/runtime';
            import pkg, { format } from 'pkg';
            import * as ns from './ns';
            function shared<T>(key: string, make: () => T): T { const g = globalThis as any; return (g.s ||= {})[key] ??= make(); }
            export const [a, setA] = shared('a', () => createSignal(0));
            const pair = createSignal(0);
            export const d = pair[0];
            export const read = () => a() + 1;
            export function deep() { return { get: read }; }
            export class Store { v = 1 }
            export const store = new Store();
            export const later: any = {};
            export const registry = { x: 1 }; registry.y = pair;
            export let changed = 1; changed = 2;
            export function register(k: string, v: unknown) { kept[k] = v; }
            const kept: any = { first: 1 };
            export const kinds = () => kept.first;
            const passed: any[] = []; pkg(passed);
            export const got = () => passed[0];
            export const useThing = () => 1;
            export const price = (n: number) => format(n);
            export const member = () => ns.one(1);
            export const whole = () => ns;
            export const viaWindow = () => window.store.v();
            export const width = () => window.innerWidth;
        "#;
        let all = ["member: ./ns#one", "price: pkg#format", "width"];
        assert_eq!(exports(src), all);
    }

    #[test]
    fn reexports_are_followed_by_the_caller() {
        let src = "import { x } from './x'; import d from './d'; export { x as y, d }; export { z } from './z'; export { cn, createSignal } from '@krate/runtime'; export * from './all'; export default { k: x };";
        assert_eq!(
            exports(src),
            [
                "cn",
                "d: ./d#default",
                "default: ./x#x",
                "y: ./x#x",
                "z: ./z#z"
            ]
        );
        let e = inert_exports("a.ts", src);
        assert_eq!(e.stars, ["./all"]);
        assert!(e.names["y"].alias && e.names["z"].alias && !e.names["default"].alias);
        assert_eq!(
            e.names["default"].keys,
            Some(BTreeSet::from(["k".to_owned()]))
        );
    }
}
