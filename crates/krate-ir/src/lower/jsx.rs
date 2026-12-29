//! JSX elements, children, expression children and component calls.

use krate_eval::{Env, JsxNode, JsxValue, Value};
use oxc_ast::ast::*;
use oxc_span::{GetSpan, Span};

use super::tree::TreeContext;
use super::{CallSite, Lowerer, Special};
use crate::analysis::{Api, Library};
use crate::ir::*;
use crate::jsx_text::{clean_jsx_text, decode_entities};

/// What a JSX tag names.
pub(crate) enum Tag<'a> {
    Intrinsic(&'a str),
    Component {
        value: Value<'a>,
        component: Option<crate::analysis::ComponentId>,
        name: &'a str,
    },
    /// A class component (`class X extends Component`).
    Class {
        value: Value<'a>,
        name: &'a str,
    },
    /// A `lazy(load)` component.
    Lazy {
        id: usize,
        name: &'a str,
    },
    Fragment,
    Show,
    For,
    Builtin(BuiltinKind),
    /// `<Slot>` (asChild): its single child with its props merged in.
    Slot,
    Provider(usize),
    Consumer(usize),
    External {
        source: &'a str,
        imported: &'a str,
        name: &'a str,
    },
    Unknown(String),
}

/// What a component element calls.
#[derive(Clone, Copy)]
pub(crate) enum CallKind {
    /// A function component (discovered in its module, or not).
    Function(Option<crate::analysis::ComponentId>),
    /// A class component.
    Class,
}

/// One flattened child value. Markup carries its position in React's
/// tree (arrays fork it, see [`super::tree`]).
pub(crate) enum ChildValue<'a> {
    Text(String),
    Jsx(JsxValue<'a>, TreeContext, Value<'a>),
    PageSlot(TreeContext, Value<'a>),
}

/// [`External::captures`], [`External::slotted`] and [`External::slots`].
type Captures<'a> = (
    &'a [(&'a str, Option<&'a str>)],
    &'a [(&'a str, &'a str)],
    &'a [(&'a str, Nodes<'a>)],
);

/// A prop at a call site, evaluated.
pub(crate) struct PropEntry<'a> {
    pub name: &'a str,
    /// None when the value is unknown.
    pub value: Option<Value<'a>>,
    pub deps: Vec<CellId>,
    pub expr: Option<&'a Expression<'a>>,
    pub span: Span,
    /// The value is JSX written in the attribute.
    pub jsx: bool,
}

/// The props of a JSX element.
pub(crate) struct Props<'a> {
    pub entries: Vec<PropEntry<'a>>,
    /// Spreads whose value is unknown.
    pub unknown_spreads: Vec<(&'a Expression<'a>, Vec<CellId>, Span)>,
    pub key: Option<Value<'a>>,
}

impl<'a> Props<'a> {
    pub fn get(&self, name: &str) -> Option<&PropEntry<'a>> {
        self.entries.iter().rev().find(|e| e.name == name)
    }

    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }
}

/// Unwraps parentheses and TypeScript-only wrappers.
pub(crate) fn inner<'b, 'a>(e: &'b Expression<'a>) -> &'b Expression<'a> {
    let mut e = e;
    loop {
        e = match e {
            Expression::ParenthesizedExpression(p) => &p.expression,
            Expression::TSAsExpression(x) => &x.expression,
            Expression::TSSatisfiesExpression(x) => &x.expression,
            Expression::TSNonNullExpression(x) => &x.expression,
            Expression::TSTypeAssertion(x) => &x.expression,
            Expression::TSInstantiationExpression(x) => &x.expression,
            _ => return e,
        }
    }
}

impl<'a> Lowerer<'a, '_> {
    /// Evaluates an expression in a scope; None when the evaluator declines
    /// or throws. The value may contain unknown parts.
    pub(crate) fn eval(
        &mut self,
        m: usize,
        scope: &Env<'a>,
        e: &'a Expression<'a>,
    ) -> Option<Value<'a>> {
        // An expression of the JSX tree being lowered ran when the element
        // was created; its result is reused, never evaluated again.
        if let Some(values) = self.jsx_values.last() {
            let span = e.span();
            if let Some(v) = krate_eval::lookup_jsx_value(values, (span.start, span.end)) {
                return v;
            }
        }
        self.ev(m).eval_in_scope(scope, e).value()
    }

    /// Flattens a value into children with React's rules. None when React
    /// would reject it or it is not fully known.
    pub(crate) fn child_values(&self, v: &Value<'a>) -> Option<Vec<ChildValue<'a>>> {
        let mut out = Vec::new();
        let tree = self.host.borrow().tree.clone();
        self.push_child_values(v, &mut out, 0, &tree)?;
        Some(out)
    }

    fn push_child_values(
        &self,
        v: &Value<'a>,
        out: &mut Vec<ChildValue<'a>>,
        depth: u32,
        tree: &TreeContext,
    ) -> Option<()> {
        if depth > 64 || !self.charge(1) {
            return None;
        }
        match v {
            Value::Undefined | Value::Null | Value::Bool(_) => {}
            Value::String(s) => {
                let t = s.to_string();
                if !self.charge(t.len() as u64) {
                    return None;
                }
                out.push(ChildValue::Text(t));
            }
            Value::Number(n) => out.push(ChildValue::Text(krate_eval::number_to_string(*n))),
            Value::BigInt(b) => out.push(ChildValue::Text(b.to_string())),
            Value::Object(o) => {
                if let Some(j) = o.jsx() {
                    out.push(ChildValue::Jsx(j, tree.clone(), v.clone()));
                } else if let Some(items) = o.array_elements() {
                    let n = items.len();
                    for (i, x) in items.iter().enumerate() {
                        if let Some(x) = x {
                            self.push_child_values(x, out, depth + 1, &tree.push(n, i))?;
                        }
                    }
                } else if self.host.borrow().special(v) == Some(Special::PageSlot) {
                    out.push(ChildValue::PageSlot(tree.clone(), v.clone()));
                } else {
                    return None;
                }
            }
            Value::Native(_) | Value::Intrinsic(_) | Value::Unknown => return None,
        }
        Some(())
    }

    /// Reports a plain object rendered as a child, which React rejects
    /// ("Objects are not valid as a React child"), as Go's SSREval does.
    /// Functions, promises and iterables are left to the client.
    fn object_child_error(&mut self, m: usize, e: &'a Expression<'a>, v: &Value<'a>) {
        // The plain objects among the value (arrays are searched).
        fn objects<'a>(lw: &Lowerer<'a, '_>, v: &Value<'a>, depth: u32, out: &mut Vec<Value<'a>>) {
            let Value::Object(o) = v else { return };
            if depth > 16 || lw.host.borrow().special(v).is_some() || o.jsx().is_some() {
                return;
            }
            if let Some(items) = o.array_elements() {
                for x in items.iter().flatten() {
                    objects(lw, x, depth + 1, out);
                }
            } else if matches!(
                o.class(),
                krate_eval::ObjectClass::Object
                    | krate_eval::ObjectClass::Date
                    | krate_eval::ObjectClass::RegExp
                    | krate_eval::ObjectClass::Error
            ) {
                out.push(v.clone());
            }
        }
        let mut found = Vec::new();
        objects(self, v, 0, &mut found);
        // A thenable is a promise the client awaits, not an error.
        let plain = found.iter().any(|o| {
            matches!(
                self.ev(m).get_property(o, "then"),
                krate_eval::Outcome::Value(Value::Undefined)
            )
        });
        if !plain {
            return;
        }
        let span = e.span();
        let source = self.module(m).source;
        let src = source
            .get(span.start as usize..span.end as usize)
            .unwrap_or("")
            .to_owned();
        self.error_at(
            m,
            span,
            format!("objects are not valid as a JSX child (found `{src}`)"),
            "render a property of the object, or map it to elements",
        );
    }

    /// Charges `n` units of flattening work (visited children and text
    /// bytes) against the page's budget. False once it is spent: the value
    /// is then not rendered at build time.
    pub(crate) fn charge(&self, n: u64) -> bool {
        let left = self.work_left.get();
        if left < n {
            self.work_left.set(0);
            return false;
        }
        self.work_left.set(left - n);
        true
    }

    /// Whether a value renders markup (JSX or a page slot) somewhere.
    pub(crate) fn has_markup(&self, v: &Value<'a>) -> bool {
        self.child_values(v).is_some_and(|c| {
            c.iter()
                .any(|c| matches!(c, ChildValue::Jsx(..) | ChildValue::PageSlot(..)))
        })
    }

    /// Lowers a known value as children. False when it cannot be rendered.
    pub(crate) fn lower_value(&mut self, m: usize, v: &Value<'a>, out: &mut Vec<Node<'a>>) -> bool {
        let Some(children) = self.child_values(v) else {
            return false;
        };
        let base = self.host.borrow().tree.clone();
        for c in children {
            let start = out.len();
            let markup = match c {
                ChildValue::Text(t) => {
                    out.push(Node::Text(self.str(&t)));
                    continue;
                }
                ChildValue::Jsx(j, tree, v) => {
                    self.host.borrow_mut().tree = tree;
                    self.lower_jsx(m, &j, out);
                    v
                }
                // The page below a layout; the layout's `{children}` is
                // already a slot.
                ChildValue::PageSlot(tree, v) => {
                    self.host.borrow_mut().tree = tree;
                    let nodes = self.next_page().unwrap_or(&[]);
                    out.extend_from_slice(nodes);
                    v
                }
            };
            if self.external_depth > 0 {
                let nodes = self.nodes(out[start..].to_vec());
                self.markup.push((markup, nodes));
            }
        }
        self.host.borrow_mut().tree = base;
        true
    }

    pub(crate) fn lower_jsx(&mut self, _m: usize, j: &JsxValue<'a>, out: &mut Vec<Node<'a>>) {
        // JSX is lowered in the module that wrote it.
        let m = j.module().index();
        self.jsx_values.push(j.values.clone());
        self.jsx_modules.push(m);
        match j.node {
            JsxNode::Element(el) => self.lower_element(m, el, &j.scope, out),
            JsxNode::Fragment(f) => self.lower_children(m, &f.children, &j.scope, out),
        }
        self.jsx_modules.pop();
        self.jsx_values.pop();
    }

    /// The creation-time values of the JSX tree being lowered.
    fn current_jsx_values(&self) -> std::rc::Rc<krate_eval::JsxValues<'a>> {
        self.jsx_values.last().cloned().unwrap_or_default()
    }

    /// The text of a JSX string attribute.
    fn attr_string(&self, s: &StringLiteral<'a>) -> String {
        decode_entities(s.value.as_str().unwrap_or(""))
    }

    fn attr_name(&self, name: &'a JSXAttributeName<'a>) -> &'a str {
        match name {
            JSXAttributeName::Identifier(id) => id.name.as_str(),
            JSXAttributeName::NamespacedName(n) => {
                self.str(&format!("{}:{}", n.namespace.name, n.name.name))
            }
        }
    }

    /// Evaluates the props of an element: attributes, spreads and
    /// children, in order.
    pub(crate) fn props(&mut self, m: usize, el: &'a JSXElement<'a>, scope: &Env<'a>) -> Props<'a> {
        let mut props = Props {
            entries: Vec::new(),
            unknown_spreads: Vec::new(),
            key: None,
        };
        for item in &el.opening_element.attributes {
            match item {
                JSXAttributeItem::Attribute(a) => {
                    let name = self.attr_name(&a.name);
                    let (value, deps, expr, jsx) = match &a.value {
                        None => (Some(Value::Bool(true)), Vec::new(), None, false),
                        Some(JSXAttributeValue::StringLiteral(s)) => {
                            let t = self.attr_string(s);
                            (Some(Value::str(t)), Vec::new(), None, false)
                        }
                        Some(JSXAttributeValue::ExpressionContainer(c)) => {
                            match c.expression.as_expression() {
                                Some(e) => {
                                    let v =
                                        self.eval(m, scope, e).filter(|v| !v.contains_unknown());
                                    let deps = self.expr_deps(m, e);
                                    (v, deps, Some(e), false)
                                }
                                None => (Some(Value::Undefined), Vec::new(), None, false),
                            }
                        }
                        Some(JSXAttributeValue::Element(e)) => {
                            let values = self.current_jsx_values();
                            let v = self.ev(m).jsx_value(JsxNode::Element(e), scope, values);
                            (Some(v), Vec::new(), None, true)
                        }
                        Some(JSXAttributeValue::Fragment(f)) => {
                            let values = self.current_jsx_values();
                            let v = self.ev(m).jsx_value(JsxNode::Fragment(f), scope, values);
                            (Some(v), Vec::new(), None, true)
                        }
                    };
                    if name == "key" {
                        props.key = value;
                        continue;
                    }
                    props.entries.push(PropEntry {
                        name,
                        value,
                        deps,
                        expr,
                        span: a.span,
                        jsx,
                    });
                }
                JSXAttributeItem::SpreadAttribute(s) => {
                    let deps = self.expr_deps(m, &s.argument);
                    let v = self.eval(m, scope, &s.argument);
                    let entries = v.as_ref().and_then(|v| match v {
                        Value::Undefined | Value::Null => Some(Vec::new()),
                        Value::Object(o) if o.jsx().is_none() => o.own_entries(),
                        _ => None,
                    });
                    match entries {
                        Some(entries) => {
                            for (k, v) in entries {
                                let known = (!v.contains_unknown()).then_some(v);
                                if k == "key" {
                                    props.key = known;
                                    continue;
                                }
                                props.entries.push(PropEntry {
                                    name: self.str(&k),
                                    value: known,
                                    deps: deps.clone(),
                                    expr: Some(&s.argument),
                                    span: s.span,
                                    jsx: false,
                                });
                            }
                        }
                        None => props.unknown_spreads.push((&s.argument, deps, s.span)),
                    }
                }
            }
        }
        props
    }

    /// The `children` prop JSX children make: absent, one value or an
    /// array.
    pub(crate) fn children_prop(
        &mut self,
        m: usize,
        children: &'a [JSXChild<'a>],
        scope: &Env<'a>,
    ) -> Option<PropEntry<'a>> {
        let mut values = Vec::new();
        let mut deps = Vec::new();
        let mut known = true;
        let mut span: Option<Span> = None;
        for c in children {
            let v = match c {
                JSXChild::Text(t) => match clean_jsx_text(&t.value) {
                    Some(s) => Value::str(s),
                    None => continue,
                },
                JSXChild::Element(e) => {
                    let values = self.current_jsx_values();
                    self.ev(m).jsx_value(JsxNode::Element(e), scope, values)
                }
                JSXChild::Fragment(f) => {
                    let values = self.current_jsx_values();
                    self.ev(m).jsx_value(JsxNode::Fragment(f), scope, values)
                }
                JSXChild::ExpressionContainer(ec) => {
                    let Some(e) = ec.expression.as_expression() else {
                        continue;
                    };
                    deps.extend(self.expr_deps(m, e));
                    match self.eval(m, scope, e) {
                        Some(v) if !v.contains_unknown() => v,
                        _ => {
                            known = false;
                            Value::Unknown
                        }
                    }
                }
                JSXChild::Spread(s) => {
                    deps.extend(self.expr_deps(m, &s.expression));
                    match self.eval(m, scope, &s.expression) {
                        Some(v) if !v.contains_unknown() => v,
                        _ => {
                            known = false;
                            Value::Unknown
                        }
                    }
                }
            };
            let sp = c.span();
            span = Some(span.map_or(sp, |s: Span| Span::new(s.start, sp.end)));
            values.push(v);
        }
        let span = span?;
        deps.sort();
        deps.dedup();
        let value = if !known {
            None
        } else if values.len() == 1 {
            values.pop()
        } else {
            Some(self.ev(m).array(values))
        };
        Some(PropEntry {
            name: "children",
            value,
            deps,
            expr: None,
            span,
            jsx: false,
        })
    }

    /// Resolves what a JSX tag names.
    fn tag(&mut self, m: usize, el: &'a JSXElement<'a>, scope: &Env<'a>) -> Tag<'a> {
        let name = &el.opening_element.name;
        let external = self
            .externals
            .is_some_and(|x| x.contains(&(m, el.span.start)));
        let module = self.module(m);
        let scoping = module.semantic.scoping();
        match name {
            JSXElementName::Identifier(id) => Tag::Intrinsic(id.name.as_str()),
            JSXElementName::NamespacedName(n) => {
                Tag::Intrinsic(self.str(&format!("{}:{}", n.namespace.name, n.name.name)))
            }
            JSXElementName::IdentifierReference(id) => {
                let sym = id
                    .reference_id
                    .get()
                    .and_then(|r| scoping.get_reference(r).symbol_id());
                let Some(sym) = sym else {
                    // Globals: the built-in tags.
                    return match id.name.as_str() {
                        "Show" => Tag::Show,
                        "For" => Tag::For,
                        "Fragment" => Tag::Fragment,
                        n => match BuiltinKind::from_name(n) {
                            Some(k) => Tag::Builtin(k),
                            None => Tag::Unknown(format!("<{n}> is not defined")),
                        },
                    };
                };
                if let Some(imp) = module.imports.get(sym) {
                    // A component imported from a module of the page is
                    // lowered like the page's own.
                    if imp.api().is_none()
                        && !imp.is_api_namespace()
                        && !external
                        && self.is_linked(m, imp.source)
                        && let Some(v) = self.ev(m).read_reference(scope, id).value()
                    {
                        return self.tag_of_value(m, v, id.name.as_str());
                    }
                    return match imp.api() {
                        Some(Api::Fragment | Api::StrictMode) => Tag::Fragment,
                        Some(Api::Show) => Tag::Show,
                        Some(Api::For) => Tag::For,
                        Some(Api::Builtin(k)) => Tag::Builtin(k),
                        Some(Api::Slot) => Tag::Slot,
                        Some(_) => Tag::Unknown(format!("<{}> is not a component", id.name)),
                        None => Tag::External {
                            source: imp.source,
                            imported: match imp.imported {
                                crate::analysis::Imported::Named(n) => n,
                                crate::analysis::Imported::Default => "default",
                                crate::analysis::Imported::Namespace => "*",
                            },
                            name: id.name.as_str(),
                        },
                    };
                }
                match self.ev(m).read_reference(scope, id).value() {
                    Some(v) => self.tag_of_value(m, v, id.name.as_str()),
                    None => Tag::Unknown(format!("<{}> could not be resolved", id.name)),
                }
            }
            JSXElementName::MemberExpression(mem) => {
                let full = self.str(&jsx_member_name(mem));
                let mut path = Vec::new();
                let mut obj = &mem.object;
                path.push(mem.property.name.as_str());
                let root = loop {
                    match obj {
                        JSXMemberExpressionObject::IdentifierReference(r) => break Some(&**r),
                        JSXMemberExpressionObject::MemberExpression(inner) => {
                            path.push(inner.property.name.as_str());
                            obj = &inner.object;
                        }
                        JSXMemberExpressionObject::ThisExpression(_) => break None,
                    }
                };
                path.reverse();
                let Some(root) = root else {
                    return Tag::Unknown(format!("<{full}> is not supported"));
                };
                let sym = root
                    .reference_id
                    .get()
                    .and_then(|r| scoping.get_reference(r).symbol_id());
                if path == ["Root"]
                    && sym.and_then(|s| module.imports.get(s)).is_some_and(|imp| {
                        imp.api() == Some(Api::Slot)
                            && matches!(imp.source, "@krate/primitives" | "@krate/primitives/slot")
                    })
                {
                    return Tag::Slot;
                }
                let linked = !external
                    && sym.and_then(|s| module.imports.get(s)).is_some_and(|imp| {
                        !imp.is_api_namespace() && self.is_linked(m, imp.source)
                    });
                if let Some(imp) = sym.and_then(|s| module.imports.get(s))
                    && !linked
                {
                    if !imp.is_api_namespace() {
                        return Tag::External {
                            source: imp.source,
                            imported: self.str(&path.join(".")),
                            name: full,
                        };
                    }
                    if imp.is_api_namespace() && path.len() == 1 {
                        return match Api::by_name(path[0], imp.library == Library::Krate) {
                            Some(Api::Fragment | Api::StrictMode) => Tag::Fragment,
                            Some(Api::Builtin(k)) => Tag::Builtin(k),
                            Some(Api::Show) => Tag::Show,
                            Some(Api::For) => Tag::For,
                            Some(Api::Slot) => Tag::Slot,
                            _ => Tag::Unknown(format!("<{full}> is not supported")),
                        };
                    }
                }
                let Some(mut v) = self.ev(m).read_reference(scope, root).value() else {
                    return Tag::Unknown(format!("<{full}> could not be resolved"));
                };
                for p in path {
                    match self.ev(m).get_property(&v, p).value() {
                        Some(x) => v = x,
                        None => return Tag::Unknown(format!("<{full}> could not be resolved")),
                    }
                }
                self.tag_of_value(m, v, full)
            }
            JSXElementName::ThisExpression(_) => Tag::Unknown("<this> is not supported".into()),
        }
    }

    fn tag_of_value(&mut self, m: usize, v: Value<'a>, name: &'a str) -> Tag<'a> {
        if let Some(s) = self.host.borrow().special(&v) {
            return match s {
                Special::Provider(c) => Tag::Provider(c),
                Special::Consumer(c) => Tag::Consumer(c),
                Special::Fragment => Tag::Fragment,
                Special::Show => Tag::Show,
                Special::Slot => Tag::Slot,
                Special::For => Tag::For,
                Special::Builtin(k) => Tag::Builtin(k),
                Special::PageSlot => Tag::Unknown("the page slot is not a component".into()),
                Special::Lazy(id) => Tag::Lazy { id, name },
            };
        }
        match &v {
            Value::String(s) => Tag::Intrinsic(self.str(s.as_str())),
            Value::Object(o) if o.function_node().is_some() => {
                let span = match o.function_node() {
                    Some(krate_eval::FuncNode::Function(f)) => f.span,
                    Some(krate_eval::FuncNode::Arrow(a)) => a.span,
                    Some(krate_eval::FuncNode::Class(_)) => {
                        return Tag::Class { value: v, name };
                    }
                    None => Span::default(),
                };
                // Components are looked up in the module that defines them.
                let home = o.function_module().map_or(m, |id| id.index());
                let component = self.module(home).components.by_function(span);
                Tag::Component {
                    value: v,
                    component,
                    name,
                }
            }
            Value::Unknown => Tag::Unknown(format!("<{name}> is not known at build time")),
            _ => Tag::Unknown(format!("<{name}> is not a component")),
        }
    }

    /// Lowers one JSX element.
    pub(crate) fn lower_element(
        &mut self,
        m: usize,
        el: &'a JSXElement<'a>,
        scope: &Env<'a>,
        out: &mut Vec<Node<'a>>,
    ) {
        let tag = self.tag(m, el, scope);
        match tag {
            Tag::Intrinsic(t) => self.lower_intrinsic(m, t, el, scope, out),
            Tag::Fragment => self.lower_children(m, &el.children, scope, out),
            Tag::Component {
                value,
                component,
                name,
            } => {
                let node = self.lower_component_call(
                    m,
                    el,
                    scope,
                    value,
                    CallKind::Function(component),
                    name,
                );
                out.push(node);
            }
            Tag::Class { value, name } => {
                let node = self.lower_component_call(m, el, scope, value, CallKind::Class, name);
                out.push(node);
            }
            Tag::Lazy { id, name } => match self.lazy_render(id, el.span) {
                super::lazy::LazyRender::Component(v) => match self.tag_of_value(m, v, name) {
                    Tag::Component {
                        value, component, ..
                    } => {
                        let node = self.lower_component_call(
                            m,
                            el,
                            scope,
                            value,
                            CallKind::Function(component),
                            name,
                        );
                        out.push(node);
                    }
                    Tag::Class { value, .. } => {
                        let node =
                            self.lower_component_call(m, el, scope, value, CallKind::Class, name);
                        out.push(node);
                    }
                    _ => self.lazy_opaque(
                        Some("lazy module default is not a component"),
                        el.span,
                        out,
                    ),
                },
                super::lazy::LazyRender::Opaque(reason) => self.lazy_opaque(reason, el.span, out),
                super::lazy::LazyRender::Suspended => {}
            },
            Tag::Builtin(k) => self.lower_builtin(m, k, el, scope, out),
            Tag::Slot => self.lower_slot(m, el, scope, out),
            Tag::Show => self.lower_show(m, el, scope, out),
            Tag::For => self.lower_for(m, el, scope, out),
            Tag::Provider(ctx) => {
                let props = self.props(m, el, scope);
                let (value, deps) = match props.get("value") {
                    Some(e) => (e.value.clone().unwrap_or(Value::Unknown), e.deps.clone()),
                    None => (Value::Undefined, Vec::new()),
                };
                self.host
                    .borrow_mut()
                    .providers
                    .push(super::host::Provided {
                        context: ctx,
                        value,
                        deps,
                    });
                self.lower_children(m, &el.children, scope, out);
                self.host.borrow_mut().providers.pop();
            }
            Tag::Consumer(ctx) => {
                let (value, deps) = {
                    let host = self.host.borrow();
                    match host.providers.iter().rev().find(|p| p.context == ctx) {
                        Some(p) => (p.value.clone(), p.deps.clone()),
                        None => (host.contexts[ctx].default.clone(), Vec::new()),
                    }
                };
                let child = self.children_prop(m, &el.children, scope);
                let f = child.and_then(|c| c.value);
                match f {
                    Some(f) => match self
                        .ev(m)
                        .call_value(&f, Value::Undefined, &[value])
                        .value()
                    {
                        Some(v) if deps.is_empty() && self.lower_value(m, &v, out) => {}
                        Some(v) => {
                            let mut nodes = Vec::new();
                            let ok = self.lower_value(m, &v, &mut nodes);
                            let region = self.region(&deps, None, el.span);
                            if !ok {
                                self.leave_out(m, el.span);
                            }
                            let initial = if ok {
                                Initial::Known(self.nodes(nodes))
                            } else {
                                Initial::Unknown
                            };
                            out.push(Node::DynChild(
                                self.alloc.alloc(DynChild { region, initial }),
                            ));
                        }
                        None => self.opaque_child(None, el.span, out),
                    },
                    None => self.opaque_child(None, el.span, out),
                }
            }
            Tag::External {
                source,
                imported,
                name,
            } => {
                let props = self.props(m, el, scope);
                let props_ir = self.props_ir(&props);
                let mut children = Vec::new();
                self.external_depth += 1;
                self.lower_children(m, &el.children, scope, &mut children);
                self.external_depth -= 1;
                let slot = self.slot();
                let (captures, slotted, slots) = self.captures(m, el, scope);
                let wraps_page = self
                    .markup
                    .iter()
                    .any(|(v, _)| self.host.borrow().special(v) == Some(Special::PageSlot));
                if self.external_depth == 0 {
                    self.markup.clear();
                }
                let key = props
                    .key
                    .as_ref()
                    .and_then(|v| self.ev(m).to_js_string(v).ok())
                    .map(|s| self.str(&s));
                out.push(Node::External(self.alloc.alloc(External {
                    key,
                    slot,
                    module: self.module(m).path,
                    captures,
                    slotted,
                    slots,
                    wraps_page,
                    call: self.call_site(m, el),
                    source,
                    imported,
                    name,
                    props: props_ir,
                    children: self.nodes(children),
                    span: el.span,
                })));
            }
            Tag::Unknown(reason) => {
                self.unsupported(el.opening_element.name.span(), reason);
                self.opaque_child(None, el.span, out);
            }
        }
    }

    /// The caller's bindings an element reads (see [`External::captures`],
    /// [`External::slotted`] and [`External::slots`]).
    fn captures(&mut self, m: usize, el: &'a JSXElement<'a>, scope: &Env<'a>) -> Captures<'a> {
        use oxc_ast_visit::Visit;
        struct Refs<'a, 's> {
            scoping: &'s oxc_semantic::Scoping,
            span: Span,
            out: Vec<(&'a str, oxc_syntax::symbol::SymbolId)>,
        }
        impl<'a> Visit<'a> for Refs<'a, '_> {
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
                    .contains(oxc_syntax::symbol::SymbolFlags::Import)
                {
                    return;
                }
                let decl = self.scoping.symbol_span(sym);
                if decl.start >= self.span.start && decl.end <= self.span.end {
                    return;
                }
                if !self.out.iter().any(|(_, s)| *s == sym) {
                    self.out.push((id.name.as_str(), sym));
                }
            }
        }
        let module = self.module(m);
        let mut refs = Refs {
            scoping: module.semantic.scoping(),
            span: el.span,
            out: Vec::new(),
        };
        refs.visit_jsx_element(el);
        let mut out = Vec::new();
        let mut slotted = Vec::new();
        let mut slots = Vec::new();
        for (name, sym) in refs.out {
            let value = self.ev(m).read_binding(scope, sym).value();
            let js = value.as_ref().and_then(krate_eval::to_js_source);
            if js.is_none()
                && let Some(v) = &value
            {
                let known = slots.len();
                match self.slotted_js(v, &format!("${name}"), 0, &mut slots) {
                    Some(js) if slots.len() > known => slotted.push((name, self.str(&js))),
                    _ => slots.truncate(known),
                }
            }
            out.push((name, js.map(|s| self.str(&s))));
        }
        (
            self.alloc.alloc_slice_copy(&out),
            self.alloc.alloc_slice_copy(&slotted),
            self.alloc.alloc_slice_copy(&slots),
        )
    }

    /// The JavaScript of a captured value that holds markup lowered inside
    /// the element, with a reference for it. None when another part of it
    /// is not known, or its markup was not lowered (it is not rendered where
    /// the build sees it). `path` names the markup in the browser too (see
    /// `elements` in `js/island-preact.js`).
    fn slotted_js(
        &self,
        v: &Value<'a>,
        path: &str,
        depth: u32,
        slots: &mut Vec<(&'a str, Nodes<'a>)>,
    ) -> Option<String> {
        if let Some(js) = krate_eval::to_js_source(v) {
            return Some(js);
        }
        let Value::Object(o) = v else { return None };
        let page = self.host.borrow().special(v) == Some(Special::PageSlot);
        if page || o.jsx().is_some() {
            let (_, nodes) = self
                .markup
                .iter()
                .find(|(w, _)| matches!(w, Value::Object(w) if w.ptr_eq(o)))?;
            slots.push((self.str(path), nodes));
            return Some(format!("{{\"__krateSlotRef\":{path:?}}}"));
        }
        // Deep or cyclic data is no props object.
        if depth > 4 {
            return None;
        }
        let mut parts = Vec::new();
        if let Some(items) = o.array_elements() {
            for (i, item) in items.iter().enumerate() {
                let item = item.as_ref()?;
                parts.push(self.slotted_js(item, &format!("{path}.{i}"), depth + 1, slots)?);
            }
            return Some(format!("[{}]", parts.join(",")));
        }
        if o.class() != krate_eval::ObjectClass::Object {
            return None;
        }
        for (key, value) in o.own_entries()? {
            let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
            if key == "__proto__" || !key.chars().all(plain) {
                return None;
            }
            let js = self.slotted_js(&value, &format!("{path}.{key}"), depth + 1, slots)?;
            parts.push(format!("{key:?}:{js}"));
        }
        Some(format!("{{{}}}", parts.join(",")))
    }

    /// `<Slot {...props}>{child}</Slot>`: the child element with the Slot's
    /// props, as Radix merges them: the child's own props win, classes are
    /// joined (the Slot's first). Without an element child nothing renders.
    fn lower_slot(
        &mut self,
        m: usize,
        el: &'a JSXElement<'a>,
        scope: &Env<'a>,
        out: &mut Vec<Node<'a>>,
    ) {
        use oxc_allocator::CloneIn;
        use oxc_ast::builder::AstBuilder;
        // A Slottable marker moves its siblings inside the marked child.
        // Match the import binding so a local component of the same name is safe.
        let module = self.module(m);
        let scoping = module.semantic.scoping();
        let marker = el.children.iter().enumerate().find_map(|(i, node)| {
            let JSXChild::Element(wrapper) = node else {
                return None;
            };
            let (id, name) = match &wrapper.opening_element.name {
                JSXElementName::IdentifierReference(id) => (&**id, "Slottable"),
                JSXElementName::MemberExpression(member) if member.property.name == "Slottable" => {
                    let JSXMemberExpressionObject::IdentifierReference(id) = &member.object else {
                        return None;
                    };
                    (&**id, "Slot")
                }
                _ => return None,
            };
            let import = module.imports.of_reference(scoping, id)?;
            if import.imported.as_str() != name
                || !matches!(
                    import.source,
                    "@krate/primitives" | "@krate/primitives/slot"
                )
            {
                return None;
            }
            let mut children = wrapper
                .children
                .iter()
                .filter(|c| !matches!(c, JSXChild::Text(t) if t.value.trim().is_empty()));
            match (children.next(), children.next()) {
                (Some(JSXChild::Element(target)), None) => Some((i, target)),
                _ => None,
            }
        });
        let children = if let Some((index, target)) = marker {
            let mut target = target.clone_in_with_semantic_ids(self.alloc);
            let mut content = oxc_allocator::Vec::new_in(&self.alloc);
            for (i, sibling) in el.children.iter().enumerate() {
                if i == index {
                    content.append(&mut target.children);
                } else {
                    content.push(sibling.clone_in_with_semantic_ids(self.alloc));
                }
            }
            target.children = content;
            std::slice::from_ref(self.alloc.alloc(JSXChild::Element(target)))
        } else {
            &el.children[..]
        };
        let props = self.props(m, el, scope);
        let Some(child) = self.children_prop(m, children, scope).and_then(|c| c.value) else {
            return;
        };
        let Some(j) = self.child_values(&child).and_then(|c| {
            c.into_iter().find_map(|c| match c {
                ChildValue::Jsx(j, ..) => Some(j),
                _ => None,
            })
        }) else {
            return;
        };
        let krate_eval::JsxNode::Element(child_el) = j.node else {
            self.lower_value(m, &child, out);
            return;
        };
        // The child's own attributes (name, string value when known).
        let mut own: Vec<(String, Option<String>)> = Vec::new();
        for a in &child_el.opening_element.attributes {
            let JSXAttributeItem::Attribute(a) = a else {
                continue;
            };
            let JSXAttributeName::Identifier(n) = &a.name else {
                continue;
            };
            let value = match &a.value {
                Some(JSXAttributeValue::StringLiteral(s)) => s.value.as_str().map(str::to_owned),
                Some(JSXAttributeValue::ExpressionContainer(c)) => {
                    c.expression.as_expression().and_then(|e| {
                        let sp = e.span();
                        j.values
                            .iter()
                            .find(|(k, _)| *k == (sp.start, sp.end))
                            .and_then(|(_, v)| v.as_ref())
                            .and_then(|v| v.as_str().map(str::to_owned))
                    })
                }
                _ => None,
            };
            own.push((n.name.to_string(), value));
        }
        let is_class = |n: &str| n == "class" || n == "className";
        let child_class = own.iter().find(|(n, _)| is_class(n));
        let mut entries: Vec<(String, Value<'a>)> = Vec::new();
        for e in &props.entries {
            if e.name == "children" || e.name == "ref" {
                continue;
            }
            let Some(v) = e.value.clone() else { continue };
            if is_class(e.name) {
                let slot_class = v.as_str().unwrap_or("").to_owned();
                match child_class {
                    Some((n, Some(c))) => {
                        let joined = [slot_class.as_str(), c.as_str()]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ");
                        entries.push((n.clone(), Value::str(joined)));
                    }
                    Some((_, None)) => {}
                    None => entries.push((e.name.to_owned(), v)),
                }
                continue;
            }
            if own.iter().any(|(n, _)| n == e.name) {
                continue;
            }
            entries.push((e.name.to_owned(), v));
        }
        let obj = self.ev(m).object(entries);
        let builder = AstBuilder::new(self.alloc);
        let mut clone = child_el.clone_in_with_semantic_ids(self.alloc);
        // A nested Slot inherits its ancestor's captured values. Give each
        // synthetic spread a distinct key so it reads its own attributes.
        let mut values = (*j.values).clone();
        let mut pos = child_el.opening_element.span.start;
        while values.iter().any(|(key, _)| *key == (pos, pos)) {
            pos += 1;
        }
        let span = oxc_span::Span::new(pos, pos);
        clone
            .opening_element
            .attributes
            .push(JSXAttributeItem::new_spread_attribute(
                span,
                Expression::new_null_literal(span, &builder),
                &builder,
            ));
        values.push(((pos, pos), Some(obj)));
        let node = krate_eval::JsxNode::Element(self.alloc.alloc(clone));
        let v = self
            .ev(m)
            .jsx_value(node, &j.scope, std::rc::Rc::new(values));
        self.lower_value(m, &v, out);
    }

    /// The call site a source with locations gives the component tag `el`.
    fn call_site(&self, m: usize, el: &JSXElement<'a>) -> &'a str {
        let end = el.opening_element.name.span().end;
        krate_frontend::jsxsrc::call_site(self.module(m).source, end).unwrap_or("")
    }

    /// Lowers a call of a user component.
    fn lower_component_call(
        &mut self,
        m: usize,
        el: &'a JSXElement<'a>,
        scope: &Env<'a>,
        value: Value<'a>,
        kind: CallKind,
        name: &'a str,
    ) -> Node<'a> {
        let (component, class) = match kind {
            CallKind::Function(c) => (c, false),
            CallKind::Class => (None, true),
        };
        let mut props = self.props(m, el, scope);
        if let Some(children) = self.children_prop(m, &el.children, scope) {
            props.entries.retain(|e| e.name != "children");
            props.entries.push(children);
        }
        let props_value = if props.unknown_spreads.is_empty() {
            let mut entries: Vec<(String, Value<'a>)> = Vec::new();
            for e in &props.entries {
                let v = e.value.clone().unwrap_or(Value::Unknown);
                match entries.iter_mut().find(|(k, _)| k == e.name) {
                    Some(slot) => slot.1 = v,
                    None => entries.push((e.name.to_owned(), v)),
                }
            }
            self.ev(m).object(entries)
        } else {
            Value::Unknown
        };
        let mut prop_deps: Vec<(&'a str, Vec<CellId>)> = Vec::new();
        for e in &props.entries {
            match prop_deps.iter_mut().find(|(k, _)| *k == e.name) {
                Some(slot) => slot.1 = e.deps.clone(),
                None => prop_deps.push((e.name, e.deps.clone())),
            }
        }
        let mut spread_deps: Vec<CellId> = props
            .unknown_spreads
            .iter()
            .flat_map(|(_, d, _)| d.iter().copied())
            .collect();
        spread_deps.sort();
        spread_deps.dedup();
        let props_ir = self.props_ir(&props);
        // The component runs in the module that defines it.
        let home = value
            .as_object()
            .and_then(|o| o.function_module())
            .map_or(m, |id| id.index());
        self.lower_instance(CallSite {
            module: home,
            value,
            component,
            name,
            props: props_value,
            prop_deps,
            spread_deps,
            props_ir,
            span: el.span,
            site: self.call_site(m, el),
            layout: false,
            class,
        })
    }

    /// The props as the IR records them.
    pub(crate) fn props_ir(&mut self, props: &Props<'a>) -> &'a [Prop<'a>] {
        let mut out = Vec::new();
        for e in &props.entries {
            let value = match &e.value {
                None => PropValue::Opaque,
                Some(v) if e.jsx || self.has_markup(v) => PropValue::Jsx,
                Some(Value::Object(o))
                    if o.function_node().is_some() || o.host_function().is_some() =>
                {
                    PropValue::Function
                }
                Some(v) => match krate_eval::to_js_source(v) {
                    Some(s) => PropValue::Static(self.str(&s)),
                    None => PropValue::Opaque,
                },
            };
            let deps = self.deps_slice(&e.deps);
            out.push(Prop {
                name: e.name,
                value,
                deps,
            });
        }
        for (_, deps, _) in &props.unknown_spreads {
            let deps = self.deps_slice(deps);
            out.push(Prop {
                name: "...",
                value: PropValue::Opaque,
                deps,
            });
        }
        self.alloc.alloc_slice_copy(&out)
    }

    /// Lowers JSX children in order.
    pub(crate) fn lower_children(
        &mut self,
        m: usize,
        children: &'a [JSXChild<'a>],
        scope: &Env<'a>,
        out: &mut Vec<Node<'a>>,
    ) {
        // React's children: JSX text that is not only layout whitespace and
        // non-empty expressions. Two or more are an array, which forks the
        // tree per child.
        let counted = |c: &JSXChild<'a>| match c {
            JSXChild::Text(t) => clean_jsx_text(&t.value).is_some(),
            JSXChild::ExpressionContainer(ec) => ec.expression.as_expression().is_some(),
            _ => true,
        };
        let total = children.iter().filter(|c| counted(c)).count();
        let base = (total > 1).then(|| self.host.borrow().tree.clone());
        let mut index = 0;
        for c in children {
            if let Some(base) = &base
                && counted(c)
            {
                self.host.borrow_mut().tree = base.push(total, index);
                index += 1;
            }
            match c {
                JSXChild::Text(t) => {
                    if let Some(s) = clean_jsx_text(&t.value) {
                        out.push(Node::Text(self.str(&s)));
                    }
                }
                JSXChild::Element(e) => self.lower_element(m, e, scope, out),
                JSXChild::Fragment(f) => self.lower_children(m, &f.children, scope, out),
                JSXChild::ExpressionContainer(ec) => {
                    if let Some(e) = ec.expression.as_expression() {
                        self.lower_expr_child(m, e, scope, out);
                    }
                }
                JSXChild::Spread(s) => self.lower_expr_child(m, &s.expression, scope, out),
            }
        }
        if let Some(base) = base {
            self.host.borrow_mut().tree = base;
        }
    }

    /// The prop a child expression reads directly, when it is one
    /// (`children`, `props.header`): its markup is a slot.
    fn slot_name(&self, m: usize, e: &Expression<'a>) -> Option<&'a str> {
        let module = self.module(m);
        let scoping = module.semantic.scoping();
        let cx = module.cx();
        let sym_of = |id: &IdentifierReference<'a>| {
            id.reference_id
                .get()
                .and_then(|r| scoping.get_reference(r).symbol_id())
        };
        match inner(e) {
            Expression::Identifier(id) => {
                let p = cx.prop_binding(sym_of(id)?)?;
                p.name
            }
            Expression::StaticMemberExpression(mem) => {
                let Expression::Identifier(obj) = inner(&mem.object) else {
                    return None;
                };
                let p = cx.prop_binding(sym_of(obj)?)?;
                if p.name.is_some() {
                    return None;
                }
                Some(mem.property.name.as_str())
            }
            _ => None,
        }
    }

    /// Lowers an expression child.
    pub(crate) fn lower_expr_child(
        &mut self,
        m: usize,
        e: &'a Expression<'a>,
        scope: &Env<'a>,
        out: &mut Vec<Node<'a>>,
    ) {
        if self.lower_portal(m, e, scope, out) {
            return;
        }
        let deps = self.expr_deps(m, e);
        if let Some(name) = self.slot_name(m, e)
            && let Some(v) = self.eval(m, scope, e)
            && !v.contains_unknown()
            && self.has_markup(&v)
        {
            let region = (!deps.is_empty()).then(|| self.region(&deps, Some(e), e.span()));
            let mut nodes = Vec::new();
            self.lower_value(m, &v, &mut nodes);
            let nodes = self.nodes(nodes);
            out.push(Node::Slot(self.alloc.alloc(Slot {
                name,
                region,
                nodes,
            })));
            return;
        }
        let ie = inner(e);
        match ie {
            Expression::LogicalExpression(l) => {
                let kind = match l.operator {
                    LogicalOperator::And => CondKind::And,
                    LogicalOperator::Or => CondKind::Or,
                    LogicalOperator::Coalesce => CondKind::Nullish,
                };
                self.lower_cond(m, scope, e, &l.left, &l.right, None, kind, out);
                return;
            }
            Expression::ConditionalExpression(c) => {
                self.lower_cond(
                    m,
                    scope,
                    e,
                    &c.test,
                    &c.consequent,
                    Some(&c.alternate),
                    CondKind::Ternary,
                    out,
                );
                return;
            }
            _ => {}
        }
        // A `.map` child is always a list, also over constant items: the
        // client renders every `.map` child as a keyed list, and its rows
        // must be marked in the server markup to be adopted.
        if let Expression::CallExpression(call) = ie
            && let Some(mem) = call.callee.as_member_expression()
            && matches!(
                mem.static_property_name().and_then(|n| n.as_str()),
                Some("map" | "flatMap")
            )
            && self
                .eval(m, scope, e)
                .is_some_and(|v| matches!(&v, Value::Object(o) if o.array_elements().is_some()))
        {
            self.lower_list(m, scope, e, &deps, ListKind::Map, out);
            return;
        }
        if deps.is_empty() {
            match self.eval(m, scope, e) {
                Some(v) if !v.contains_unknown() => {
                    if !self.lower_value(m, &v, out) {
                        self.object_child_error(m, e, &v);
                        self.unsupported(e.span(), "value cannot be rendered as a child");
                        self.opaque_child(Some(e), e.span(), out);
                    }
                }
                _ => self.opaque_child(Some(e), e.span(), out),
            }
            return;
        }
        if let Expression::CallExpression(call) = ie
            && let Some(mem) = call.callee.as_member_expression()
            && matches!(
                mem.static_property_name().and_then(|n| n.as_str()),
                Some("map" | "flatMap")
            )
        {
            self.lower_list(m, scope, e, &deps, ListKind::Map, out);
            return;
        }
        self.lower_dynamic(m, scope, e, &deps, out);
    }

    /// `createPortal(children, container)` in a child position: the content
    /// is lowered in place inside a portal anchor (Go irtree/portal.go).
    /// The container is not evaluated: it is a browser node.
    fn lower_portal(
        &mut self,
        m: usize,
        e: &'a Expression<'a>,
        scope: &Env<'a>,
        out: &mut Vec<Node<'a>>,
    ) -> bool {
        let Expression::CallExpression(call) = inner(e) else {
            return false;
        };
        let module = self.module(m);
        if module
            .imports
            .api_of(module.semantic.scoping(), &call.callee)
            != Some(Api::CreatePortal)
        {
            return false;
        }
        let Some(content) = call.arguments.first().and_then(|a| a.as_expression()) else {
            return false;
        };
        let container = call.arguments.get(1).and_then(|a| a.as_expression());
        let target = match container {
            None => Some("body".to_owned()),
            Some(c) => portal_selector(c),
        };
        let slot = self.slot();
        let mut children = Vec::new();
        self.lower_expr_child(m, content, scope, &mut children);
        out.push(Node::Portal(self.alloc.alloc(Portal {
            slot,
            target: target.map(|t| self.str(&t)),
            children: self.nodes(children),
        })));
        true
    }

    /// A dynamic expression child: text, or markup.
    fn lower_dynamic(
        &mut self,
        m: usize,
        scope: &Env<'a>,
        e: &'a Expression<'a>,
        deps: &[CellId],
        out: &mut Vec<Node<'a>>,
    ) {
        let v = self.eval(m, scope, e).filter(|v| !v.contains_unknown());
        let region = self.region(deps, Some(e), e.span());
        let Some(v) = v else {
            self.leave_out(m, e.span());
            out.push(Node::DynText(self.alloc.alloc(DynText {
                region,
                initial: Initial::Unknown,
            })));
            return;
        };
        if self.has_markup(&v) {
            let mut nodes = Vec::new();
            self.lower_value(m, &v, &mut nodes);
            let initial = Initial::Known(self.nodes(nodes));
            out.push(Node::DynChild(
                self.alloc.alloc(DynChild { region, initial }),
            ));
            return;
        }
        let initial = match self.child_values(&v) {
            Some(parts) => {
                let mut s = String::new();
                for p in parts {
                    if let ChildValue::Text(t) = p {
                        s.push_str(&t);
                    }
                }
                Initial::Known(self.str(&s))
            }
            None => {
                self.object_child_error(m, e, &v);
                self.unsupported(e.span(), "value cannot be rendered as a child");
                self.leave_out(m, e.span());
                Initial::Unknown
            }
        };
        out.push(Node::DynText(self.alloc.alloc(DynText { region, initial })));
    }

    /// `a && b`, `a || b`, `a ?? b`, `a ? b : c`. A test that reads no
    /// state is folded; otherwise the branch taken initially is lowered
    /// under a conditional region.
    #[allow(clippy::too_many_arguments)]
    fn lower_cond(
        &mut self,
        m: usize,
        scope: &Env<'a>,
        whole: &'a Expression<'a>,
        test: &'a Expression<'a>,
        then: &'a Expression<'a>,
        alt: Option<&'a Expression<'a>>,
        kind: CondKind,
        out: &mut Vec<Node<'a>>,
    ) {
        let test_deps = self.expr_deps(m, test);
        let tv = self.eval(m, scope, test).filter(|v| !v.contains_unknown());
        // Which branch: 0 is `then`, 1 is `alt` (or the test's own value).
        let branch = tv.as_ref().map(|v| match kind {
            CondKind::And => u8::from(!truthy(v)),
            CondKind::Or => u8::from(truthy(v)),
            CondKind::Nullish => u8::from(!v.is_nullish()),
            CondKind::Ternary | CondKind::Show => u8::from(!truthy(v)),
        });
        let emit = |lw: &mut Self, b: u8, out: &mut Vec<Node<'a>>| match (b, alt) {
            (0, _) => lw.lower_expr_child(m, then, scope, out),
            (_, Some(a)) => lw.lower_expr_child(m, a, scope, out),
            (_, None) => {
                // The left operand's value renders.
                if let Some(v) = tv.clone()
                    && !lw.lower_value(m, &v, out)
                {
                    lw.opaque_child(Some(test), test.span(), out);
                }
            }
        };
        if test_deps.is_empty()
            && let Some(b) = branch
        {
            emit(self, b, out);
            return;
        }
        let region = self.region(&test_deps, Some(whole), whole.span());
        let mut nodes = Vec::new();
        let taken = match branch {
            Some(b) => {
                emit(self, b, &mut nodes);
                Initial::Known(b)
            }
            None => {
                self.leave_out(m, whole.span());
                Initial::Unknown
            }
        };
        out.push(Node::Cond(self.alloc.alloc(Cond {
            region,
            kind,
            taken,
            initial: self.nodes(nodes),
        })));
    }

    /// A list expression whose items read state.
    fn lower_list(
        &mut self,
        m: usize,
        scope: &Env<'a>,
        e: &'a Expression<'a>,
        deps: &[CellId],
        kind: ListKind,
        out: &mut Vec<Node<'a>>,
    ) {
        let region = self.region(deps, Some(e), e.span());
        let v = self.eval(m, scope, e).filter(|v| !v.contains_unknown());
        let (items, keyed) = match v.as_ref().and_then(|v| self.list_items(m, v)) {
            Some((items, keyed)) => (Initial::Known(items), keyed),
            None => {
                self.leave_out(m, e.span());
                (Initial::Unknown, false)
            }
        };
        out.push(Node::List(self.alloc.alloc(List {
            region,
            kind,
            keyed,
            items,
        })));
    }

    /// The items of a rendered array, with their keys.
    pub(crate) fn list_items(
        &mut self,
        m: usize,
        v: &Value<'a>,
    ) -> Option<(&'a [ListItem<'a>], bool)> {
        let elems = match v {
            Value::Object(o) => o.array_elements()?,
            _ => return None,
        };
        let mut items = Vec::new();
        let mut keyed = false;
        let base = self.host.borrow().tree.clone();
        let n = elems.len();
        for (i, x) in elems.into_iter().enumerate() {
            let Some(x) = x else { continue };
            let key = self.key_of(m, &x);
            keyed |= key.is_some();
            let mut nodes = Vec::new();
            self.host.borrow_mut().tree = base.push(n, i);
            let ok = self.lower_value(m, &x, &mut nodes);
            self.host.borrow_mut().tree = base.clone();
            if !ok {
                return None;
            }
            items.push(ListItem {
                key,
                nodes: self.nodes(nodes),
            });
        }
        Some((self.alloc.alloc_slice_copy(&items), keyed))
    }

    /// The `key` of a JSX element value.
    fn key_of(&mut self, m: usize, v: &Value<'a>) -> Option<&'a str> {
        let j = v.as_object()?.jsx()?;
        let JsxNode::Element(el) = j.node else {
            return None;
        };
        for item in &el.opening_element.attributes {
            let JSXAttributeItem::Attribute(a) = item else {
                continue;
            };
            if !matches!(&a.name, JSXAttributeName::Identifier(n) if n.name == "key") {
                continue;
            }
            let v = match &a.value {
                Some(JSXAttributeValue::StringLiteral(s)) => Value::str(self.attr_string(s)),
                Some(JSXAttributeValue::ExpressionContainer(c)) => {
                    self.eval(m, &j.scope, c.expression.as_expression()?)?
                }
                _ => return None,
            };
            let s = self.ev(m).to_js_string(&v).ok()?;
            return Some(self.str(&s));
        }
        None
    }
}

fn truthy(v: &Value<'_>) -> bool {
    match v {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => !(n.is_nan() || *n == 0.0),
        Value::String(s) => !s.as_str().is_empty(),
        Value::BigInt(b) => b.to_string() != "0",
        Value::Object(_) | Value::Native(_) | Value::Intrinsic(_) => true,
        Value::Unknown => false,
    }
}

pub(crate) fn is_truthy(v: &Value<'_>) -> bool {
    truthy(v)
}

fn jsx_member_name(m: &JSXMemberExpression<'_>) -> String {
    let obj = match &m.object {
        JSXMemberExpressionObject::IdentifierReference(r) => r.name.to_string(),
        JSXMemberExpressionObject::MemberExpression(inner) => jsx_member_name(inner),
        JSXMemberExpressionObject::ThisExpression(_) => "this".into(),
    };
    format!("{obj}.{}", m.property.name)
}

/// The CSS selector of a literal portal container (Go portalSelector):
/// `document.body` is "body", `document.getElementById("x")` is "#x",
/// `document.querySelector("sel")` is "sel". None for anything else.
fn portal_selector(container: &Expression<'_>) -> Option<String> {
    match inner(container) {
        Expression::StaticMemberExpression(m) => {
            matches!(inner(&m.object), Expression::Identifier(o) if o.name == "document")
                .then_some(())
                .filter(|_| m.property.name == "body")
                .map(|_| "body".to_owned())
        }
        Expression::CallExpression(c) => {
            let Expression::StaticMemberExpression(m) = inner(&c.callee) else {
                return None;
            };
            if !matches!(inner(&m.object), Expression::Identifier(o) if o.name == "document") {
                return None;
            }
            let [arg] = c.arguments.as_slice() else {
                return None;
            };
            let s = match arg.as_expression().map(inner) {
                Some(Expression::StringLiteral(s)) => s.value.as_str()?.to_owned(),
                Some(Expression::TemplateLiteral(t)) if t.expressions.is_empty() => t
                    .quasis
                    .first()?
                    .value
                    .cooked
                    .as_ref()?
                    .as_str()?
                    .to_owned(),
                _ => return None,
            };
            if s.is_empty() {
                return None;
            }
            match m.property.name.as_str() {
                "getElementById" => Some(format!("#{}", css_ident(&s))),
                "querySelector" => Some(s),
                _ => None,
            }
        }
        _ => None,
    }
}

/// An element id escaped for an `#id` selector (Go cssIdent).
fn css_ident(s: &str) -> String {
    let mut out = String::new();
    for (i, c) in s.bytes().enumerate() {
        let plain = c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c >= 0x80;
        if plain && !(i == 0 && c.is_ascii_digit()) {
            out.push(c as char);
        } else {
            out.push_str(&format!("\\{c:x} "));
        }
    }
    out
}

#[cfg(test)]
mod slot_tests {
    use crate::html::{RenderOptions, render_page};
    use crate::{IrContext, Module, compile_page};

    #[test]
    fn slottable_preserves_siblings_in_initial_html() {
        let alloc = oxc_allocator::Allocator::default();
        let ctx = IrContext::default();
        let src = r#"import { Slot as Frame, Slottable as Target } from '@krate/primitives';
export default function Page() {
  return <Frame.Root class="merged"><span>Save </span><Target><button>draft</button></Target>!</Frame.Root>;
}"#;
        let module = Module::parse(&alloc, "page.tsx", src, &ctx.tiers).unwrap();
        let page = compile_page(&ctx, &alloc, &module, &[]).unwrap();
        assert_eq!(
            render_page(&page, RenderOptions { markers: false }),
            r#"<button class="merged"><span>Save </span>draft!</button>"#
        );
    }
}
