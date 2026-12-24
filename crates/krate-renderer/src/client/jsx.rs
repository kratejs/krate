//! Markup lowering: JSX into `h()` calls and regions.
//!
//! An element is `h(tag, props, ...children)`. A prop that can change is
//! a function (the runtime binds it); a component prop that can change is
//! a getter, so the component reads it live. A child that can change is a
//! region: conditionals select a branch (`cond`, `and`, ...) and rebuild
//! only when the selected branch changes, `.map()` children are keyed
//! lists, anything else is a `dyn` region.

use oxc_allocator::TakeIn;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, VisitMut};
use oxc_span::SPAN;
use oxc_str::Ident;

use krate_ir::jsx_text::{clean_jsx_text, decode_entities};

use oxc_allocator::CloneIn;

use super::LAZY_HTML_PREFIX;
use super::api::{Api, is_component_name};
use super::lower::{Bind, Liveness, Lower, PathSeg};

/// The tag of an element.
enum Tag<'a> {
    Intrinsic(String),
    Component(Expression<'a>),
    Fragment,
    Suspense,
    Provider(Expression<'a>),
    Consumer(Expression<'a>),
    /// `<X.Provider>` or `<X.Consumer>` of an X that may be a context: X
    /// and the helper that finds out when it renders.
    Part(&'static str, Expression<'a>),
    /// The global `<Show when fallback>` (krate-ir lowers it as a
    /// conditional).
    Show,
    /// The global `<For each>{(item, i) => ...}</For>` (a list).
    For,
}

impl<'a> Lower<'a, '_> {
    /// Lowers a JSX element or fragment value.
    pub fn jsx(&mut self, e: Expression<'a>) -> Expression<'a> {
        match e {
            Expression::JSXElement(el) => self.element(el.unbox()),
            Expression::JSXFragment(mut f) => {
                let kids = self.children(f.children.take_in(&self.g));
                self.g.array(kids)
            }
            other => other,
        }
    }

    fn tag(&mut self, name: &JSXElementName<'a>) -> Tag<'a> {
        match name {
            JSXElementName::Identifier(id) => {
                let n = id.name.as_str();
                if is_component_name(n) {
                    Tag::Component(self.g.id(n))
                } else {
                    Tag::Intrinsic(n.to_owned())
                }
            }
            JSXElementName::IdentifierReference(r) => {
                let e = Expression::Identifier(
                    self.g
                        .boxed(r.as_ref().clone_in_with_semantic_ids(self.alloc())),
                );
                match self.imports.api_of(self.scoping, &e) {
                    Some(Api::Fragment | Api::StrictMode | Api::Profiler) => return Tag::Fragment,
                    Some(Api::Suspense) => return Tag::Suspense,
                    _ => {}
                }
                if self.symbol_of(r).is_none() {
                    match r.name.as_str() {
                        "Show" => return Tag::Show,
                        "For" => return Tag::For,
                        _ => {}
                    }
                }
                if let Some(sym) = self.symbol_of(r)
                    && self.contexts.contains(&sym)
                {
                    return Tag::Provider(self.g.id(r.name.as_str()));
                }
                let e = self.lowered(e);
                Tag::Component(e)
            }
            JSXElementName::NamespacedName(n) => {
                Tag::Intrinsic(format!("{}:{}", n.namespace.name, n.name.name))
            }
            JSXElementName::MemberExpression(m) => {
                let e = self.jsx_member(m);
                match self.imports.api_of(self.scoping, &e) {
                    Some(Api::Fragment | Api::StrictMode | Api::Profiler) => return Tag::Fragment,
                    Some(Api::Suspense) => return Tag::Suspense,
                    _ => {}
                }
                let prop = m.property.name.as_str();
                let known = match &m.object {
                    JSXMemberExpressionObject::IdentifierReference(r) => {
                        self.context_of(self.symbol_of(r))
                    }
                    _ => None,
                };
                if (prop == "Provider" || prop == "Consumer") && known != Some(false) {
                    let obj = match &m.object {
                        JSXMemberExpressionObject::IdentifierReference(r) => {
                            Expression::Identifier(
                                self.g
                                    .boxed(r.as_ref().clone_in_with_semantic_ids(self.alloc())),
                            )
                        }
                        JSXMemberExpressionObject::MemberExpression(inner) => {
                            self.jsx_member(inner)
                        }
                        JSXMemberExpressionObject::ThisExpression(_) => {
                            Expression::new_this_expression(SPAN, &self.g)
                        }
                    };
                    let obj = self.lowered(obj);
                    return match (known, prop) {
                        (None, "Provider") => Tag::Part("provider", obj),
                        (None, _) => Tag::Part("consumerPart", obj),
                        (_, "Provider") => Tag::Provider(obj),
                        _ => Tag::Consumer(obj),
                    };
                }
                let e = self.lowered(e);
                Tag::Component(e)
            }
            JSXElementName::ThisExpression(_) => {
                Tag::Component(Expression::new_this_expression(SPAN, &self.g))
            }
        }
    }

    fn jsx_member(&mut self, m: &JSXMemberExpression<'a>) -> Expression<'a> {
        let obj = match &m.object {
            JSXMemberExpressionObject::IdentifierReference(r) => Expression::Identifier(
                self.g
                    .boxed(r.as_ref().clone_in_with_semantic_ids(self.alloc())),
            ),
            JSXMemberExpressionObject::MemberExpression(inner) => self.jsx_member(inner),
            JSXMemberExpressionObject::ThisExpression(_) => {
                Expression::new_this_expression(SPAN, &self.g)
            }
        };
        self.g.member(obj, m.property.name.as_str())
    }

    fn element(&mut self, mut el: JSXElement<'a>) -> Expression<'a> {
        // A list row's root: its key is the row's key (the list's), not a
        // remount trigger. Only this element sees the flag.
        let row_root = std::mem::take(&mut self.list_row_root);
        let mut attrs = el.opening_element.attributes.take_in(&self.g);
        let tag = if self.is_icon(&el.opening_element.name) {
            let written = self.mark_icon_attrs(&mut attrs);
            Tag::Component(self.icon_helper(written))
        } else {
            self.tag(&el.opening_element.name)
        };
        let children = el.children.take_in(&self.g);
        let mut key = None;
        let out = match tag {
            Tag::Intrinsic(name) => {
                let control = matches!(name.as_str(), "input" | "select" | "textarea")
                    && attrs.iter().any(|a| match a {
                        JSXAttributeItem::SpreadAttribute(_) => true,
                        JSXAttributeItem::Attribute(a) => {
                            matches!(Self::attr_name(&a.name).as_str(), "value" | "checked")
                                || name == "select" && Self::attr_name(&a.name) == "defaultValue"
                        }
                    });
                let use_spread_el =
                    self.renderer_depth == 0 && !self.fns.module_elements.contains(&el.span.start);
                let (props, spread_parts, k, text) =
                    self.intrinsic_props(&name, attrs, use_spread_el);
                key = k;
                let hoisted = self.in_render()
                    && !self.fns.foreign_metadata.contains(&el.span.start)
                    && matches!(name.as_str(), "title" | "meta" | "link");
                let mut args = vec![self.g.str(&name), props];
                args.extend(self.children(children));
                args.extend(text);
                let el = if let Some(parts) = spread_parts {
                    let mut sargs = vec![self.g.array(parts)];
                    sargs.extend(args);
                    let f = self.cl("spreadEl");
                    self.g.call(f, sargs)
                } else {
                    let h = if self.renderer_depth > 0 {
                        // A scene element: the renderer's `h` while it
                        // evaluates the children.
                        self.cl("sceneH")
                    } else if self.fns.module_elements.contains(&el.span.start) {
                        self.cl("moduleElement")
                    } else if control {
                        self.cl("field")
                    } else {
                        self.rt("h")
                    };
                    self.g.call(h, args)
                };
                if hoisted {
                    let f = self.cl("hoist");
                    self.g.call(f, vec![self.thunk(el)])
                } else {
                    el
                }
            }
            Tag::Component(c) => {
                let api = match &el.opening_element.name {
                    JSXElementName::IdentifierReference(id) => {
                        self.symbol_of(id).and_then(|sym| self.imports.kind(sym))
                    }
                    _ => None,
                };
                let code = matches!(api, Some(super::api::ImportKind::Api(Api::SyntaxHighlight)));
                let renderer = match &el.opening_element.name {
                    JSXElementName::IdentifierReference(id) => {
                        self.renderers.contains(id.name.as_str())
                    }
                    JSXElementName::Identifier(id) => self.renderers.contains(id.name.as_str()),
                    _ => false,
                };
                let (props, k) = self.component_props(attrs, children, code, renderer);
                key = k;
                let f = self.cl("el");
                let made = self.g.call(f, vec![c, props]);
                let name_end = oxc_span::GetSpan::span(&el.opening_element.name).end;
                match krate_frontend::jsxsrc::call_site(self.source, name_end) {
                    // A dev build with source locations.
                    Some(site) if self.renderer_depth == 0 => {
                        let f = self.cl("located");
                        let site = self.g.str(site);
                        self.g.call(f, vec![made, site])
                    }
                    _ => made,
                }
            }
            Tag::Fragment => {
                for a in attrs.iter() {
                    if let JSXAttributeItem::Attribute(at) = a
                        && at.name.as_identifier().is_some_and(|n| n.name == "key")
                    {
                        key = self.attr_expr(at.value.as_ref());
                    }
                }
                let kids = self.children(children);
                self.g.array(kids)
            }
            Tag::Suspense => {
                let mut fallback = self.g.null();
                for a in attrs {
                    if let JSXAttributeItem::Attribute(mut at) = a
                        && at
                            .name
                            .as_identifier()
                            .is_some_and(|n| n.name == "fallback")
                        && let Some(v) = at.value.take()
                    {
                        fallback = self.attr_value_child(v);
                    }
                }
                let kids = self.children(children);
                let content = self.g.array(kids);
                let f = self.cl("suspense");
                let fb = self.thunk(fallback);
                let ct = self.thunk(content);
                self.g.call(f, vec![fb, ct])
            }
            Tag::Provider(ctx) => {
                let mut value = self.g.undefined();
                for a in attrs {
                    if let JSXAttributeItem::Attribute(mut at) = a
                        && at.name.as_identifier().is_some_and(|n| n.name == "value")
                        && let Some(v) = at.value.take()
                    {
                        value = match v {
                            JSXAttributeValue::ExpressionContainer(mut c) => {
                                match c.expression.as_expression_mut() {
                                    Some(x) => {
                                        let x = x.take_in(&self.g);
                                        self.lowered(x)
                                    }
                                    None => self.g.undefined(),
                                }
                            }
                            JSXAttributeValue::StringLiteral(s) => {
                                self.g.str(&decode_entities(s.value.as_str().unwrap_or("")))
                            }
                            other => self.attr_value_child(other),
                        };
                    }
                }
                let kids = self.children(children);
                let content = self.g.array(kids);
                let f = self.cl("provide");
                let (get, body) = (self.thunk(value), self.thunk(content));
                self.g.call(f, vec![ctx, get, body])
            }
            Tag::Consumer(ctx) => {
                let kids = self.children(children);
                let render = kids.into_iter().next().unwrap_or_else(|| self.g.null());
                let f = self.cl("consumer");
                self.g.call(f, vec![ctx, render])
            }
            Tag::Part(helper, x) => {
                let (props, k) = self.component_props(attrs, children, false, false);
                key = k;
                let f = self.cl(helper);
                self.g.call(f, vec![x, props])
            }
            Tag::Show => self.show(attrs, children),
            Tag::For => self.for_each(attrs, children),
        };
        match key {
            Some(k) if self.is_dynamic(&k) && !row_root => {
                let k = self.lowered(k);
                let f = self.cl("keyed");
                let kt = self.thunk(k);
                let bt = self.thunk(out);
                self.g.call(f, vec![kt, bt])
            }
            _ => out,
        }
    }

    fn attr_name(name: &JSXAttributeName<'a>) -> String {
        match name {
            JSXAttributeName::Identifier(i) => i.name.as_str().to_owned(),
            JSXAttributeName::NamespacedName(n) => format!("{}:{}", n.namespace.name, n.name.name),
        }
    }

    fn attr_expr(&mut self, v: Option<&JSXAttributeValue<'a>>) -> Option<Expression<'a>> {
        match v? {
            JSXAttributeValue::ExpressionContainer(c) => {
                c.expression.as_expression().map(|e| self.clone_expr(e))
            }
            JSXAttributeValue::StringLiteral(s) => {
                Some(self.g.str(&decode_entities(s.value.as_str().unwrap_or(""))))
            }
            _ => None,
        }
    }

    /// A JSX attribute value used as markup (an element or fragment).
    fn attr_value_child(&mut self, v: JSXAttributeValue<'a>) -> Expression<'a> {
        match v {
            JSXAttributeValue::StringLiteral(s) => {
                self.g.str(&decode_entities(s.value.as_str().unwrap_or("")))
            }
            JSXAttributeValue::ExpressionContainer(mut c) => match c.expression.as_expression_mut()
            {
                Some(x) => {
                    let x = x.take_in(&self.g);
                    self.child(x)
                }
                None => self.g.null(),
            },
            JSXAttributeValue::Element(e) => self.element(e.unbox()),
            JSXAttributeValue::Fragment(mut f) => {
                let kids = self.children(f.children.take_in(&self.g));
                self.g.array(kids)
            }
        }
    }

    /// Props of an intrinsic element; returns them, the `key` and extra
    /// trailing children.
    fn intrinsic_props(
        &mut self,
        tag: &str,
        attrs: oxc_allocator::ArenaVec<'a, JSXAttributeItem<'a>>,
        use_spread_el: bool,
    ) -> (
        Expression<'a>,
        Option<Vec<Expression<'a>>>,
        Option<Expression<'a>>,
        Option<Expression<'a>>,
    ) {
        let mut parts: Vec<Expression<'a>> = Vec::new();
        let mut props: Vec<ObjectPropertyKind<'a>> = Vec::new();
        let mut key = None;
        let mut live_spread = false;
        let mut refs: Vec<Expression<'a>> = Vec::new();
        // A textarea's value is also its text, so adoption keeps it.
        let mut text_child = None;
        let form_control = matches!(tag, "input" | "textarea" | "select");
        for item in attrs {
            let mut a = match item {
                JSXAttributeItem::SpreadAttribute(mut s) => {
                    if !props.is_empty() {
                        parts.push(self.g.object(std::mem::take(&mut props)));
                    }
                    let arg = s.argument.take_in(&self.g);
                    if self.is_dynamic(&arg) || self.holds_live(&arg) {
                        live_spread = true;
                        let get = self.spread_source(arg);
                        let f = self.cl("liveProps");
                        parts.push(self.g.call(f, vec![get]));
                    } else {
                        let arg = self.lowered(arg);
                        parts.push(arg);
                    }
                    continue;
                }
                JSXAttributeItem::Attribute(a) => a,
            };
            let name = Self::attr_name(&a.name);
            let value = a.value.take();
            if name == "key" {
                key = self.attr_expr(value.as_ref());
                continue;
            }
            // The value expression (string literals included) and whether
            // it can change.
            let (x, literal) = match value {
                None => (self.g.bool(true), true),
                Some(JSXAttributeValue::StringLiteral(sl)) => (
                    self.g
                        .str(&decode_entities(sl.value.as_str().unwrap_or(""))),
                    true,
                ),
                Some(JSXAttributeValue::ExpressionContainer(mut c)) => {
                    match c.expression.as_expression_mut() {
                        None => continue,
                        Some(x) => (x.take_in(&self.g), false),
                    }
                }
                Some(other) => (self.attr_value_child(other), true),
            };
            let is_fn = matches!(
                x.without_parentheses(),
                Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
            );
            let dynamic = !literal
                && !is_fn
                && (self.is_dynamic(&x) || name == "style" && self.holds_live(&x));
            if name == "ref" && literal && is_string(&x) {
                self.error(
                    "KR5003",
                    a.span,
                    "string refs were removed in React 19: use useRef, createRef or a callback ref",
                );
                continue;
            }
            match name.as_str() {
                "ref" => {
                    if is_fn && self.in_render() && self.function_follows_state(&x) {
                        // An inline callback is a new ref on every render,
                        // closing over that render's values.
                        let body = self.capture_render_values(x);
                        let triggers = self.render_triggers();
                        let derived = self.rt("krateDerived");
                        let get = self.g.call(derived, vec![body, triggers]);
                        let f = self.cl("bindRef");
                        refs.push(self.g.call(f, vec![get]));
                    } else if let Expression::Identifier(id) = x.without_parentheses()
                        && self
                            .symbol_of(id)
                            .is_some_and(|s| self.fns.mutable_locals.contains(&s))
                    {
                        // `let el; <div ref={el}>`: the element is assigned
                        // to the binding (a function in it is called).
                        let name = id.name.as_str().to_owned();
                        refs.push(self.assign_ref(&name));
                    } else if match x.get_inner_expression() {
                        Expression::ConditionalExpression(c) => self.is_dynamic(&c.test),
                        Expression::LogicalExpression(l) => self.is_dynamic(&l.left),
                        _ => false,
                    } {
                        // Another ref when the test changes.
                        let x = self.lowered(x);
                        let get = self.thunk(x);
                        let f = self.cl("bindRef");
                        refs.push(self.g.call(f, vec![get]));
                    } else {
                        let x = self.lowered(x);
                        refs.push(x);
                    }
                    continue;
                }
                "action" | "formAction" if !literal && !is_string(&x) => {
                    let x = self.lowered(x);
                    let f = self.cl("formAction");
                    refs.push(self.g.call(f, vec![self.thunk(x)]));
                    continue;
                }
                "dangerouslySetInnerHTML"
                    if !dynamic && constant_html(&x).is_some_and(|h| h.len() >= LAZY_HTML_MIN) =>
                {
                    // Hydration adopts the server's markup, so the page
                    // module needs the HTML only for an element it
                    // creates itself; that one loads it.
                    let html = constant_html(&x).unwrap_or_default().to_owned();
                    let id = format!("{LAZY_HTML_PREFIX}{:016x}.js", fnv1a(html.as_bytes()));
                    self.lazy_html.insert(id.clone(), html);
                    let load = Expression::new_import_expression(
                        SPAN,
                        self.g.str(&id),
                        None,
                        None,
                        &self.g,
                    );
                    let f = self.cl("lazyHTML");
                    refs.push(self.g.call(f, vec![self.g.arrow(&[], load)]));
                    props.push(
                        self.g
                            .prop("dangerouslySetInnerHTML", self.g.object(vec![])),
                    );
                    continue;
                }
                "dangerouslySetInnerHTML" if dynamic => {
                    let x = self.lowered(x);
                    let f = self.cl("innerHTML");
                    refs.push(self.g.call(f, vec![self.thunk(x)]));
                    // Marks the content as not the element's children, so
                    // adoption keeps the server's inner HTML.
                    props.push(
                        self.g
                            .prop("dangerouslySetInnerHTML", self.g.object(vec![])),
                    );
                    continue;
                }
                "autoFocus" => {
                    let on = literal
                        || self.is_dynamic(&x)
                        || !matches!(x.without_parentheses(), Expression::BooleanLiteral(b) if !b.value);
                    if on {
                        let x = self.lowered(x);
                        let f = self.cl("autoFocus");
                        refs.push(self.g.call(f, vec![self.thunk(x)]));
                    }
                    continue;
                }
                "value" if tag == "option" => {
                    let x = self.lowered(x);
                    let f = self.cl("attr");
                    refs.push(self.g.call(f, vec![self.g.str("value"), self.thunk(x)]));
                    continue;
                }
                "value" | "checked"
                    if form_control
                        && !literal
                        && !self.controls_field(&x)
                        && !matches!(
                            x.without_parentheses(),
                            Expression::StringLiteral(_)
                                | Expression::NumericLiteral(_)
                                | Expression::BooleanLiteral(_)
                        ) =>
                {
                    // A value that reads nothing that can change (computed
                    // once, as in a loop over the initial digits) is the
                    // field's initial value: the field owns its edits.
                    let mut x = self.lowered(x);
                    if dynamic {
                        let untrack = self.rt("untrack");
                        x = self.g.call(untrack, vec![self.thunk(x)]);
                    }
                    if tag == "textarea" {
                        text_child = Some(self.clone_expr(&x));
                    }
                    if tag == "select" {
                        let f = self.cl("selectValue");
                        refs.push(self.g.call(f, vec![self.thunk(self.clone_expr(&x))]));
                    }
                    props.push(self.g.prop(&name, x));
                    continue;
                }
                "value" | "checked" if form_control => {
                    // Controlled: the runtime restores the DOM after each
                    // change, also for a constant value.
                    let x = self.lowered(x);
                    if tag == "textarea" {
                        let untrack = self.rt("untrack");
                        text_child =
                            Some(self.g.call(untrack, vec![self.thunk(self.clone_expr(&x))]));
                    }
                    if tag == "select" {
                        let f = self.cl("selectValue");
                        refs.push(self.g.call(f, vec![self.thunk(self.clone_expr(&x))]));
                    }
                    props.push(self.g.prop(&name, self.thunk(x)));
                    continue;
                }
                "defaultValue" if tag == "textarea" && dynamic => {
                    // As on an input, a new default reaches the element: a
                    // form action resets the field to it.
                    let x = self.lowered(x);
                    let untrack = self.rt("untrack");
                    text_child = Some(self.g.call(untrack, vec![self.thunk(self.clone_expr(&x))]));
                    props.push(self.g.prop(&name, self.thunk(x)));
                    continue;
                }
                "defaultValue" if tag == "textarea" || tag == "select" => {
                    let x = self.lowered(x);
                    if tag == "textarea" {
                        text_child = Some(self.clone_expr(&x));
                    } else {
                        let f = self.cl("selectValue");
                        refs.push(self.g.call(f, vec![self.thunk(self.clone_expr(&x))]));
                    }
                    props.push(self.g.prop(&name, x));
                    continue;
                }
                _ => {}
            }
            if matches!(name.as_str(), "showIf" | "visibleIf") {
                let value = self.lowered(x);
                let hidden = Expression::new_unary_expression(
                    SPAN,
                    oxc_syntax::operator::UnaryOperator::LogicalNot,
                    value,
                    &self.g,
                );
                props.push(self.g.prop("hidden", self.thunk(hidden)));
                continue;
            }
            let event = krate_ir::dom::is_event_prop(&name);
            let attr = if event
                || matches!(
                    name.as_str(),
                    "style" | "defaultValue" | "defaultChecked" | "dangerouslySetInnerHTML"
                ) {
                name.clone()
            } else {
                match krate_ir::dom::attr_spec(tag, &name) {
                    Some((n, _)) => n.into_owned(),
                    None => name.clone(),
                }
            };
            let value = if is_fn && !event && self.renderer_depth > 0 {
                // In a scene every function prop is a thunk, so a renderer
                // tells a reactive value from a function value.
                let x = self.lowered(x);
                self.thunk(x)
            } else if event && is_fn {
                let build = self.capture_render_values(x);
                let dispatch = self.cl("dispatch");
                self.g.call(dispatch, vec![build])
            } else if dynamic && event {
                let x = self.lowered(x);
                let dispatch = self.cl("dispatch");
                self.g.call(dispatch, vec![self.thunk(x)])
            } else if dynamic {
                let x = self.lowered(x);
                self.thunk(x)
            } else if !literal
                && !event
                && let locals = self.captured_locals(&x)
                && !locals.is_empty()
            {
                let x = self.lowered(x);
                self.thunk_with(&locals, x)
            } else {
                self.lowered(x)
            };
            props.push(self.g.prop(&attr, value));
        }
        let mut spread_parts = None;
        if live_spread {
            if !props.is_empty() {
                parts.push(self.g.object(std::mem::take(&mut props)));
            }
            if use_spread_el {
                spread_parts = Some(std::mem::take(&mut parts));
            } else {
                let f = self.cl("spreadRef");
                refs.insert(0, self.g.call(f, std::mem::take(&mut parts)));
            }
        }
        let r = match refs.len() {
            0 => None,
            1 => refs.pop(),
            _ => {
                let f = self.cl("refs");
                Some(self.g.call(f, refs))
            }
        };
        if let Some(r) = r {
            let f = self.cl("ref");
            props.push(self.g.prop("ref", self.g.call(f, vec![r])));
        }
        if parts.is_empty() {
            if props.is_empty() {
                return (self.g.null(), spread_parts, key, text_child);
            }
            return (self.g.object(props), spread_parts, key, text_child);
        }
        if !props.is_empty() {
            parts.push(self.g.object(props));
        }
        let f = self.cl("spread");
        (self.g.call(f, parts), spread_parts, key, text_child)
    }

    /// The value of a named attribute, taken out of `attrs`.
    fn take_attr(
        &mut self,
        attrs: &mut oxc_allocator::ArenaVec<'a, JSXAttributeItem<'a>>,
        name: &str,
    ) -> Option<JSXAttributeValue<'a>> {
        attrs.iter_mut().find_map(|a| match a {
            JSXAttributeItem::Attribute(at) if Self::attr_name(&at.name) == name => {
                Some(at.value.take().unwrap_or_else(|| {
                    JSXAttributeValue::ExpressionContainer(oxc_allocator::Box::new_in(
                        JSXExpressionContainer::new(
                            SPAN,
                            JSXExpression::from(self.g.bool(true)),
                            &self.g,
                        ),
                        &self.g,
                    ))
                }))
            }
            _ => None,
        })
    }

    /// The only function child (`{(x) => ...}`), taken out.
    fn function_child(
        &self,
        children: &mut oxc_allocator::ArenaVec<'a, JSXChild<'a>>,
    ) -> Option<Expression<'a>> {
        let real: Vec<usize> = children
            .iter()
            .enumerate()
            .filter(|(_, c)| match c {
                JSXChild::Text(t) => clean_jsx_text(t.value.as_str()).is_some(),
                JSXChild::ExpressionContainer(ec) => ec.expression.as_expression().is_some(),
                _ => true,
            })
            .map(|(i, _)| i)
            .collect();
        let [i] = real[..] else { return None };
        let JSXChild::ExpressionContainer(ec) = &mut children[i] else {
            return None;
        };
        let x = ec.expression.as_expression_mut()?;
        matches!(
            x.without_parentheses(),
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
        )
        .then(|| x.take_in(&self.g))
    }

    /// `<Show when fallback>{children or (value) => ...}</Show>`: the
    /// conditional krate-ir renders (the children when `when` is truthy,
    /// else the fallback).
    fn show(
        &mut self,
        mut attrs: oxc_allocator::ArenaVec<'a, JSXAttributeItem<'a>>,
        mut children: oxc_allocator::ArenaVec<'a, JSXChild<'a>>,
    ) -> Expression<'a> {
        let when = match self.take_attr(&mut attrs, "when") {
            Some(JSXAttributeValue::ExpressionContainer(mut c)) => c
                .expression
                .as_expression_mut()
                .map(|x| x.take_in(&self.g))
                .unwrap_or_else(|| self.g.undefined()),
            Some(JSXAttributeValue::StringLiteral(sl)) => self
                .g
                .str(&decode_entities(sl.value.as_str().unwrap_or(""))),
            Some(other) => self.attr_value_child(other),
            None => self.g.undefined(),
        };
        let fallback = match self.take_attr(&mut attrs, "fallback") {
            Some(v) => self.attr_value_child(v),
            None => self.g.null(),
        };
        let content = match self.function_child(&mut children) {
            Some(f) => {
                let f = self.lowered(f);
                let w = self.clone_expr(&when);
                let w = self.lowered(w);
                self.g.call(f, vec![w])
            }
            None => {
                let kids = self.children(children);
                self.g.array(kids)
            }
        };
        let test = self.lowered(when);
        let f = self.cl("cond");
        let (t, a, b) = (self.thunk(test), self.thunk(content), self.thunk(fallback));
        self.g.call(f, vec![t, a, b])
    }

    /// `<For each>{(item, i) => ...}</For>`: `(each ?? []).map(fn)`, lowered
    /// as a `.map` child is (a list when `each` can change).
    fn for_each(
        &mut self,
        mut attrs: oxc_allocator::ArenaVec<'a, JSXAttributeItem<'a>>,
        mut children: oxc_allocator::ArenaVec<'a, JSXChild<'a>>,
    ) -> Expression<'a> {
        let each = match self.take_attr(&mut attrs, "each") {
            Some(JSXAttributeValue::ExpressionContainer(mut c)) => {
                c.expression.as_expression_mut().map(|x| x.take_in(&self.g))
            }
            _ => None,
        };
        let (Some(each), Some(render)) = (each, self.function_child(&mut children)) else {
            return self.g.null();
        };
        let dynamic = self.is_dynamic(&each);
        let items = Expression::new_logical_expression(
            SPAN,
            each,
            LogicalOperator::Coalesce,
            self.g.array(vec![]),
            &self.g,
        );
        let call = self.g.call(self.g.member(items, "map"), vec![render]);
        let Expression::CallExpression(c) = call else {
            unreachable!()
        };
        if dynamic {
            self.list(c.unbox())
        } else {
            // krate-ir renders constant rows in place, without list markers.
            self.lowered(Expression::CallExpression(c))
        }
    }

    /// `($node) => typeof x === "function" ? x($node) : x = $node`: a ref
    /// callback for a ref written as a plain `let` binding.
    fn assign_ref(&mut self, name: &str) -> Expression<'a> {
        let n = self.fresh("node");
        let target =
            AssignmentTarget::new_assignment_target_identifier(SPAN, self.g.ident(name), &self.g);
        let assign = Expression::new_assignment_expression(
            SPAN,
            AssignmentOperator::Assign,
            target,
            self.g.id(n.as_str()),
            &self.g,
        );
        let kind =
            Expression::new_unary_expression(SPAN, UnaryOperator::Typeof, self.g.id(name), &self.g);
        let is_fn = Expression::new_binary_expression(
            SPAN,
            kind,
            BinaryOperator::StrictEquality,
            self.g.str("function"),
            &self.g,
        );
        let call = self.g.call(self.g.id(name), vec![self.g.id(n.as_str())]);
        let body = Expression::new_conditional_expression(SPAN, is_fn, call, assign, &self.g);
        self.g.arrow(&[n.as_str()], body)
    }

    /// `() => { const $c = state(); return (x) => ...$c... }`: a function
    /// that sees the values of the render that created it, as a React
    /// closure does.
    pub(super) fn capture_render_values(&mut self, f: Expression<'a>) -> Expression<'a> {
        struct Reads<'l, 'a, 's> {
            lw: &'l Lower<'a, 's>,
            syms: Vec<oxc_syntax::symbol::SymbolId>,
        }
        impl<'a> oxc_ast_visit::Visit<'a> for Reads<'_, 'a, '_> {
            fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
                if let Some(sym) = self.lw.symbol_of(id)
                    && matches!(
                        self.lw.binds.get(&sym),
                        Some(
                            Bind::Getter
                                | Bind::Prop { .. }
                                | Bind::Member { .. }
                                | Bind::GetterDefault { .. }
                        )
                    )
                    && !self.syms.contains(&sym)
                {
                    self.syms.push(sym);
                }
            }
        }
        let mut r = Reads {
            lw: self,
            syms: Vec::new(),
        };
        oxc_ast_visit::Visit::visit_expression(&mut r, &f);
        let syms = r.syms;
        let mut stmts = Vec::new();
        let mut saved = Vec::new();
        for sym in syms {
            let name = self.scoping.symbol_name(sym).to_owned();
            let local = self.fresh("c");
            let Expression::Identifier(id) = self.g.id(&name) else {
                unreachable!()
            };
            let value = self.read_bind(sym, &id).expect("capturable binding");
            stmts.push(self.g.const_decl(local.as_str(), value));
            saved.push((sym, self.binds.insert(sym, Bind::Captured(local))));
        }
        let f = self.lowered(f);
        for (sym, prev) in saved {
            match prev {
                Some(b) => self.binds.insert(sym, b),
                None => self.binds.remove(&sym),
            };
        }
        stmts.push(self.g.ret(f));
        self.g.arrow_block(&[], stmts)
    }

    /// Whether a function's body reads state (see [`Self::follows_state`]).
    pub fn function_follows_state(&self, f: &Expression<'a>) -> bool {
        match f.without_parentheses() {
            Expression::ArrowFunctionExpression(a) => self.body_follows_state(&a.body),
            Expression::FunctionExpression(func) => func
                .body
                .as_ref()
                .is_some_and(|b| self.function_body_follows_state(b)),
            _ => false,
        }
    }

    /// Whether a tag is `Icon` from @krate/runtime.
    fn is_icon(&self, name: &JSXElementName<'a>) -> bool {
        matches!(name, JSXElementName::IdentifierReference(id) if matches!(
            self.symbol_of(id).and_then(|sym| self.imports.kind(sym)),
            Some(super::api::ImportKind::Api(Api::Icon))
        ))
    }

    /// The helper of an `<Icon>`: the one with the table of names, unless
    /// every name it can have is written on it.
    fn icon_helper(&mut self, written: bool) -> Expression<'a> {
        self.cl(if written { "icon" } else { "iconNamed" })
    }

    /// Marks the icon names in an expression for the bundler, which puts
    /// the pictures there ([`super::icon_marker`]). Returns whether the
    /// expression has no other name.
    fn mark_icons(&mut self, expr: &mut Expression<'a>) -> bool {
        let expr = expr.get_inner_expression_mut();
        if let Expression::StringLiteral(s) = expr {
            let name = s.value.as_str().filter(|n| super::is_icon_name(n));
            if let Some(name) = name.map(str::to_owned) {
                *expr = self.g.str(&super::icon_marker(&name));
                self.icon_names.insert(name);
            }
            return true;
        }
        match expr {
            Expression::ConditionalExpression(c) => {
                let a = self.mark_icons(&mut c.consequent);
                self.mark_icons(&mut c.alternate) && a
            }
            Expression::LogicalExpression(l) => {
                // What `a && b` gives for a falsy `a` names no icon.
                let a = self.mark_icons(&mut l.left) || l.operator.is_and();
                self.mark_icons(&mut l.right) && a
            }
            Expression::NullLiteral(_) | Expression::BooleanLiteral(_) => true,
            Expression::Identifier(id) => id.name == "undefined",
            _ => false,
        }
    }

    /// [`Self::mark_icons`] for the attributes of an `<Icon>`.
    fn mark_icon_attrs(&mut self, attrs: &mut [JSXAttributeItem<'a>]) -> bool {
        let mut written = true;
        for item in attrs {
            match item {
                JSXAttributeItem::SpreadAttribute(_) => written = false,
                JSXAttributeItem::Attribute(a) if Self::attr_name(&a.name) == "name" => {
                    let Some(mut name) = self.attr_expr(a.value.as_ref()) else {
                        continue;
                    };
                    written &= self.mark_icons(&mut name);
                    a.value = Some(JSXAttributeValue::ExpressionContainer(
                        self.g
                            .boxed(JSXExpressionContainer::new(SPAN, name.into(), &self.g)),
                    ));
                }
                JSXAttributeItem::Attribute(_) => {}
            }
        }
        written
    }

    /// Props of a component element; returns them and the `key`.
    fn component_props(
        &mut self,
        attrs: oxc_allocator::ArenaVec<'a, JSXAttributeItem<'a>>,
        children: oxc_allocator::ArenaVec<'a, JSXChild<'a>>,
        code: bool,
        renderer: bool,
    ) -> (Expression<'a>, Option<Expression<'a>>) {
        let mut parts: Vec<Expression<'a>> = Vec::new();
        let mut props: Vec<ObjectPropertyKind<'a>> = Vec::new();
        let mut key = None;
        for item in attrs {
            match item {
                JSXAttributeItem::SpreadAttribute(mut s) => {
                    if !props.is_empty() {
                        parts.push(self.g.object(std::mem::take(&mut props)));
                    }
                    let arg = s.argument.take_in(&self.g);
                    if self.is_dynamic(&arg) && !self.is_live_object(&arg) {
                        let get = self.spread_source(arg);
                        let f = self.cl("liveProps");
                        parts.push(self.g.call(f, vec![get]));
                    } else {
                        let arg = self.lowered(arg);
                        parts.push(arg);
                    }
                }
                JSXAttributeItem::Attribute(mut a) => {
                    let name = Self::attr_name(&a.name);
                    let value = a.value.take();
                    if name == "key" {
                        key = self.attr_expr(value.as_ref());
                        continue;
                    }
                    // A renderer only knows callback and {current} refs: a
                    // plain variable is assigned through a callback, as on
                    // a DOM element (Go's adaptiveRef).
                    if name == "ref"
                        && (renderer || self.renderer_depth > 0)
                        && let Some(JSXAttributeValue::ExpressionContainer(c)) = &value
                        && let Some(Expression::Identifier(id)) = c
                            .expression
                            .as_expression()
                            .map(Expression::without_parentheses)
                        && self
                            .symbol_of(id)
                            .is_some_and(|s| self.fns.mutable_locals.contains(&s))
                    {
                        let cb = self.assign_ref(id.name.as_str());
                        props.push(self.g.prop("ref", cb));
                        continue;
                    }
                    match value {
                        None => props.push(self.g.prop(&name, self.g.bool(true))),
                        Some(JSXAttributeValue::StringLiteral(s)) => {
                            let v = self.g.str(&decode_entities(s.value.as_str().unwrap_or("")));
                            props.push(self.g.prop(&name, v));
                        }
                        Some(JSXAttributeValue::ExpressionContainer(mut c)) => {
                            let Some(x) = c.expression.as_expression_mut() else {
                                continue;
                            };
                            let x = x.take_in(&self.g);
                            let inner = x.without_parentheses();
                            let is_fn = matches!(
                                inner,
                                Expression::ArrowFunctionExpression(_)
                                    | Expression::FunctionExpression(_)
                            );
                            let is_markup = matches!(
                                inner,
                                Expression::JSXElement(_) | Expression::JSXFragment(_)
                            );
                            if is_markup {
                                // Markup props are built where the component
                                // first reads them, under its instance.
                                let v = self.child(x);
                                let v = self.once(&name, v);
                                props.push(self.g.getter(&name, v));
                            } else if !is_fn && self.is_dynamic(&x) {
                                let made = self.may_make(&x);
                                let mut v = self.lowered(x);
                                if made {
                                    let this = Expression::new_this_expression(SPAN, &self.g);
                                    let f = self.cl("nowProp");
                                    let args = vec![this, self.g.str(&name), self.thunk(v)];
                                    v = self.g.call(f, args);
                                }
                                props.push(self.g.getter(&name, v));
                            } else {
                                let v = self.lowered(x);
                                props.push(self.g.prop(&name, v));
                            }
                        }
                        Some(other) => {
                            let v = self.attr_value_child(other);
                            props.push(self.g.getter(&name, v));
                        }
                    }
                }
            }
        }
        // children
        let has_children = children.iter().any(|c| match c {
            JSXChild::Text(t) => clean_jsx_text(t.value.as_str()).is_some(),
            JSXChild::ExpressionContainer(ec) => ec.expression.as_expression().is_some(),
            _ => true,
        });
        if code
            && let [JSXChild::ExpressionContainer(child)] = children.as_slice()
            && let Some(expr) = child.expression.as_expression()
        {
            let text = self.lowered(self.clone_expr(expr));
            props.push(if self.is_dynamic(expr) {
                self.g.getter("children", text)
            } else {
                self.g.prop("children", text)
            });
        } else if renderer && has_children {
            // The scene the renderer evaluates itself: never DOM children.
            self.renderer_depth += 1;
            let kids = self.children(children);
            self.renderer_depth -= 1;
            let build = self.thunk(self.g.array(kids));
            let f = self.cl("sceneChildren");
            props.push(self.g.prop("children", self.g.call(f, vec![build])));
        } else if has_children {
            let single_fn = {
                let real: Vec<&JSXChild<'a>> = children
                    .iter()
                    .filter(|c| match c {
                        JSXChild::Text(t) => clean_jsx_text(t.value.as_str()).is_some(),
                        JSXChild::ExpressionContainer(ec) => {
                            ec.expression.as_expression().is_some()
                        }
                        _ => true,
                    })
                    .collect();
                real.len() == 1
                    && matches!(real[0], JSXChild::ExpressionContainer(ec) if matches!(
                        ec.expression.as_expression().map(|e| e.without_parentheses()),
                        Some(Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_))
                    ))
            };
            let mut kids = self.children(children);
            if single_fn {
                let f = kids.pop().expect("child");
                props.push(self.g.prop("children", f));
            } else {
                let v = if kids.len() == 1 {
                    kids.pop().expect("child")
                } else {
                    self.g.array(kids)
                };
                let v = self.once("children", v);
                props.push(self.g.getter("children", v));
            }
        }
        if parts.is_empty() {
            return (self.g.object(props), key);
        }
        if !props.is_empty() {
            parts.push(self.g.object(props));
        }
        let f = self.cl("spread");
        (self.g.call(f, parts), key)
    }

    /// Whether a live expression calls something the compiler cannot see
    /// through, which may make a new object on every call.
    fn may_make(&self, e: &Expression<'a>) -> bool {
        self.liveness(|d| d.visit_expression(e)) == Liveness::Unknown
            && !matches!(
                e.get_inner_expression(),
                Expression::StaticMemberExpression(_) | Expression::ComputedMemberExpression(_)
            )
    }

    /// The getter of a live spread's object, called for every property.
    fn spread_source(&mut self, e: Expression<'a>) -> Expression<'a> {
        let made = self.may_make(&e);
        let e = self.lowered(e);
        let get = self.thunk(e);
        if !made {
            return get;
        }
        let f = self.cl("now");
        self.g.call(f, vec![get])
    }

    /// `once(this, key, () => v)`: a prop value computed on first read.
    fn once(&mut self, key: &str, v: Expression<'a>) -> Expression<'a> {
        let f = self.cl("once");
        let this = Expression::new_this_expression(SPAN, &self.g);
        self.g.call(f, vec![this, self.g.str(key), self.thunk(v)])
    }

    /// Whether an expression is a props-like object whose reads are live.
    fn is_live_object(&self, e: &Expression<'a>) -> bool {
        match e.without_parentheses() {
            Expression::Identifier(id) => self
                .symbol_of(id)
                .is_some_and(|s| matches!(self.binds.get(&s), Some(Bind::Source))),
            _ => false,
        }
    }

    /// Lowers JSX children into `h()` arguments.
    pub fn children(
        &mut self,
        children: oxc_allocator::ArenaVec<'a, JSXChild<'a>>,
    ) -> Vec<Expression<'a>> {
        let mut out = Vec::new();
        for c in children {
            match c {
                JSXChild::Text(t) => {
                    if let Some(s) = clean_jsx_text(t.value.as_str()) {
                        out.push(self.g.str(&s));
                    }
                }
                JSXChild::Element(e) => out.push(self.element(e.unbox())),
                JSXChild::Fragment(mut f) => {
                    let kids = self.children(f.children.take_in(&self.g));
                    out.push(self.g.array(kids));
                }
                JSXChild::ExpressionContainer(mut ec) => {
                    if let Some(x) = ec.expression.as_expression_mut() {
                        let x = x.take_in(&self.g);
                        out.push(self.child(x));
                    }
                }
                JSXChild::Spread(mut s) => {
                    let x = s.expression.take_in(&self.g);
                    out.push(self.child(x));
                }
            }
        }
        out
    }

    /// Lowers an expression in a render position (a child or a returned
    /// value).
    pub fn child(&mut self, e: Expression<'a>) -> Expression<'a> {
        if self.in_render() {
            self.check_ref_reads(&e);
        }
        let e = match e {
            Expression::ParenthesizedExpression(mut p) => p.expression.take_in(&self.g),
            Expression::TSAsExpression(mut x) => x.expression.take_in(&self.g),
            Expression::TSNonNullExpression(mut x) => x.expression.take_in(&self.g),
            Expression::TSSatisfiesExpression(mut x) => x.expression.take_in(&self.g),
            other => other,
        };
        match e {
            Expression::JSXElement(_) | Expression::JSXFragment(_) => self.jsx(e),
            Expression::LogicalExpression(mut l) => {
                if !self.is_dynamic(&l.left) {
                    l.left = {
                        let x = l.left.take_in(&self.g);
                        self.lowered(x)
                    };
                    let r = l.right.take_in(&self.g);
                    l.right = self.child(r);
                    return Expression::LogicalExpression(l);
                }
                let left = {
                    let x = l.left.take_in(&self.g);
                    self.test(x)
                };
                let right = {
                    let x = l.right.take_in(&self.g);
                    self.child(x)
                };
                let name = match l.operator {
                    LogicalOperator::And => "and",
                    LogicalOperator::Or => "or",
                    LogicalOperator::Coalesce => "nullish",
                };
                let f = self.cl(name);
                let lt = self.thunk(left);
                let rt = self.thunk(right);
                self.g.call(f, vec![lt, rt])
            }
            Expression::ConditionalExpression(mut c) => {
                if let Some(merged) = self.merge_same_type(&mut c) {
                    return merged;
                }
                if !self.is_dynamic(&c.test) {
                    c.test = {
                        let x = c.test.take_in(&self.g);
                        self.lowered(x)
                    };
                    c.consequent = {
                        let x = c.consequent.take_in(&self.g);
                        self.child(x)
                    };
                    c.alternate = {
                        let x = c.alternate.take_in(&self.g);
                        self.child(x)
                    };
                    return Expression::ConditionalExpression(c);
                }
                let test = {
                    let x = c.test.take_in(&self.g);
                    self.test(x)
                };
                let a = {
                    let x = c.consequent.take_in(&self.g);
                    self.child(x)
                };
                let b = {
                    let x = c.alternate.take_in(&self.g);
                    self.child(x)
                };
                let f = self.cl("cond");
                let (t, a, b) = (self.thunk(test), self.thunk(a), self.thunk(b));
                self.g.call(f, vec![t, a, b])
            }
            Expression::CallExpression(c) if self.is_map_call(&c) => {
                let source = c.callee.as_member_expression().expect("map").object();
                if matches!(
                    source,
                    Expression::Identifier(_) | Expression::ArrayExpression(_)
                ) && !self.is_dynamic(source)
                    && !self.imported_rows(source)
                    && let Some(Expression::ArrowFunctionExpression(row)) =
                        c.arguments[0].as_expression()
                    && let Some(Expression::JSXElement(_)) = row
                        .body
                        .as_expression()
                        .map(Expression::without_parentheses)
                    && self.list_key(&row.body).is_none()
                {
                    self.lowered(Expression::CallExpression(c))
                } else {
                    self.list(c.unbox())
                }
            }
            Expression::CallExpression(c)
                if self.imports.api_of(self.scoping, &c.callee) == Some(Api::CreatePortal) =>
            {
                let mut c = c.unbox();
                let mut args = c.arguments.take_in(&self.g).into_iter();
                let content = args
                    .next()
                    .and_then(|a| Expression::try_from(a).ok())
                    .unwrap_or_else(|| self.g.null());
                let target = args
                    .next()
                    .and_then(|a| Expression::try_from(a).ok())
                    .unwrap_or_else(|| self.g.null());
                let content = self.child(content);
                let target = self.lowered(target);
                let f = self.cl("portal");
                let (ct, tt) = (self.thunk(content), self.thunk(target));
                self.g.call(f, vec![ct, tt])
            }
            Expression::ArrayExpression(mut a) => {
                let mut items = Vec::new();
                for el in a.elements.take_in(&self.g) {
                    match el {
                        ArrayExpressionElement::SpreadElement(mut s) => {
                            let x = s.argument.take_in(&self.g);
                            let x = self.child(x);
                            items.push(x);
                        }
                        ArrayExpressionElement::Elision(_) => {}
                        other => {
                            let x = other.into_expression();
                            items.push(self.child(x));
                        }
                    }
                }
                self.g.array(items)
            }
            other => {
                let mut locals = self.captured_locals(&other);
                if !locals.is_empty() || self.is_dynamic(&other) {
                    if locals.is_empty() {
                        locals = self.method_child_locals(&other);
                    }
                    let x = self.lowered(other);
                    let f = self.cl("dyn");
                    let t = self.thunk_with(&locals, x);
                    self.g.call(f, vec![t])
                } else {
                    self.lowered(other)
                }
            }
        }
    }

    // A helper can accumulate JSX in a loop before the children mount.
    // Keep the method call reactive, but capture reassigned local arguments
    // at the point of construction: (i, item) => () => text.slice(i, item.at).
    fn method_child_locals(&self, e: &Expression<'a>) -> Vec<&'a str> {
        let mut names = Vec::new();
        let Expression::CallExpression(call) = e else {
            return names;
        };
        let Expression::StaticMemberExpression(method) = &call.callee else {
            return names;
        };
        if self.in_render() || !matches!(method.object, Expression::Identifier(_)) {
            return names;
        }
        for arg in &call.arguments {
            let id = match arg.as_expression().map(Expression::without_parentheses) {
                Some(Expression::Identifier(id)) => id,
                Some(Expression::StaticMemberExpression(m)) => {
                    let Expression::Identifier(id) = &m.object else {
                        return Vec::new();
                    };
                    id
                }
                _ => return Vec::new(),
            };
            let Some(sym) = self.symbol_of(id) else {
                continue;
            };
            if !self.fns.mutable_locals.contains(&sym)
                || self.binds.contains_key(&sym)
                || !self.scoping.symbol_is_mutated(sym)
                || names.contains(&id.name.as_str())
            {
                continue;
            }
            let Some(reference) = id.reference_id.get() else {
                continue;
            };
            let scope = self.scoping.get_reference(reference).scope_id();
            let function = |s| {
                self.scoping
                    .scope_ancestors(s)
                    .find(|&scope| self.scoping.scope_flags(scope).is_function())
            };
            if let Some(owner) = function(self.scoping.symbol_scope_id(sym))
                && function(scope) == Some(owner)
            {
                names.push(id.name.as_str());
            }
        }
        names
    }

    fn is_map_call(&self, c: &CallExpression<'a>) -> bool {
        let Some(m) = c.callee.as_member_expression() else {
            return false;
        };
        if m.static_property_name().and_then(|n| n.as_str()) != Some("map") {
            return false;
        }
        c.arguments.len() == 1 && c.arguments[0].as_expression().is_some()
    }

    fn can_inline_row(&self, callback: &Expression<'a>, id: &IdentifierReference<'a>) -> bool {
        use oxc_span::GetSpan;
        struct Captures<'s> {
            scope: &'s oxc_semantic::Scoping,
            target: oxc_syntax::scope::ScopeId,
            span: oxc_span::Span,
            safe: bool,
        }
        impl<'a> oxc_ast_visit::Visit<'a> for Captures<'_> {
            fn visit_this_expression(&mut self, _: &ThisExpression) {
                self.safe = false;
            }
            fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
                let sym = id
                    .reference_id
                    .get()
                    .and_then(|r| self.scope.get_reference(r).symbol_id());
                if !sym.is_some_and(|s| self.span.contains_inclusive(self.scope.symbol_span(s))) {
                    self.safe &= id.name != "arguments"
                        && self.scope.find_binding(self.target, id.name) == sym;
                }
            }
        }
        let Some(reference) = id.reference_id.get() else {
            return false;
        };
        let mut check = Captures {
            scope: self.scoping,
            target: self.scoping.get_reference(reference).scope_id(),
            span: callback.span(),
            safe: true,
        };
        oxc_ast_visit::Visit::visit_expression(&mut check, callback);
        check.safe
    }

    fn imported_rows(&self, source: &Expression<'a>) -> bool {
        matches!(source.without_parentheses(),Expression::Identifier(id)
            if self.symbol_of(id).is_some_and(|s|self.scoping.symbol_flags(s).contains(oxc_syntax::symbol::SymbolFlags::Import)))
    }

    /// `items.map(fn)`: a keyed list. An expression-bodied callback gets
    /// its item and index as getters (rows update in place); any other
    /// callback gets plain values and a changed row is rendered again.
    fn list(&mut self, mut c: CallExpression<'a>) -> Expression<'a> {
        let items = match c.callee.take_in(&self.g) {
            Expression::StaticMemberExpression(mut m) => m.object.take_in(&self.g),
            Expression::ComputedMemberExpression(mut m) => m.object.take_in(&self.g),
            other => other,
        };
        // Imported arrays may change in place without a signal write.
        let refresh = self.in_render() && self.imported_rows(&items);
        let items = self.lowered(items);
        let mut items = self.thunk(items);
        if refresh {
            let triggers = self.render_triggers();
            let derived = self.rt("krateDerived");
            items = self.g.call(derived, vec![items, triggers]);
        }
        let cb = c.arguments[0]
            .as_expression_mut()
            .map(|x| x.take_in(&self.g))
            .expect("callback");
        let cb = match cb {
            Expression::Identifier(ref id) => {
                let candidate = self
                    .symbol_of(id)
                    .and_then(|sym| self.row_functions.get(&sym))
                    .filter(|e| self.can_inline_row(e, id))
                    .map(|e| self.clone_expr(e));
                match candidate {
                    Some(Expression::ArrowFunctionExpression(a))
                        if self.list_key(&a.body).is_some() =>
                    {
                        Expression::ArrowFunctionExpression(a)
                    }
                    _ => cb,
                }
            }
            Expression::FunctionExpression(mut f)
                if !f.r#async && !f.generator && f.body.is_some() =>
            {
                let body = ArrowFunctionBody::FunctionBody(f.body.take().expect("body"));
                Expression::new_arrow_function_expression(
                    f.span,
                    false,
                    None,
                    f.unbox().params,
                    None,
                    body,
                    &self.g,
                )
            }
            other => other,
        };
        let f = self.cl("list");
        match cb {
            Expression::ArrowFunctionExpression(mut a) => {
                let key_expr = self.list_key(&a.body);
                let key_fn = match key_expr {
                    Some(k) => {
                        let params = oxc_allocator::CloneIn::clone_in_with_semantic_ids(
                            &a.params,
                            self.alloc(),
                        );
                        let k = self.lowered(k);
                        let body = ArrowFunctionBody::from(k);
                        Expression::new_arrow_function_expression(
                            SPAN, false, None, params, None, body, &self.g,
                        )
                    }
                    None => self.g.null(),
                };
                // Rows get their item and index as getters (accessor mode):
                // a row updates in place when its item changes.
                let mut params: Vec<Ident<'a>> = Vec::new();
                for (i, p) in a.params.items.iter_mut().enumerate() {
                    match &p.pattern {
                        BindingPattern::BindingIdentifier(id) => {
                            if let Some(sym) = id.symbol_id.get() {
                                self.binds.insert(sym, Bind::Getter);
                            }
                            params.push(id.name);
                        }
                        _ => {
                            let base = self.fresh(if i == 0 { "item" } else { "index" });
                            let pat = p.pattern.take_in(&self.g);
                            p.pattern = self.g.binding(base.as_str());
                            self.bind_pattern_from(&pat, base, Vec::<PathSeg<'a>>::new());
                            params.push(base);
                        }
                    }
                }
                let saved_returns = std::mem::take(&mut self.render_returns);
                let saved_depth = std::mem::take(&mut self.fn_depth_in_render);
                match a.body.take_in(&self.g) {
                    ArrowFunctionBody::FunctionBody(mut b) => {
                        // A block body is a row's render: its values are
                        // derived like a component's.
                        let render = self.fresh("render");
                        self.frames.push(super::lower::Frame {
                            props: None,
                            getters: params.clone(),
                            render,
                            first_trigger: None,
                            form_status: None,
                        });
                        let stmts: Vec<Statement<'a>> =
                            b.statements.take_in(&self.g).into_iter().collect();
                        let mut out = Vec::new();
                        self.row_key_pending = true;
                        self.render_body(super::scan::RenderKind::Component, stmts, &mut out);
                        self.row_key_pending = false;
                        let frame = self.frames.pop().expect("frame");
                        if frame.first_trigger.is_some() {
                            let reads: Vec<Expression<'a>> = params
                                .iter()
                                .map(|n| self.g.call(self.g.id(n.as_str()), vec![]))
                                .collect();
                            let arr = self.g.array(reads);
                            out.insert(
                                0,
                                self.g.const_decl(render.as_str(), self.g.arrow(&[], arr)),
                            );
                        }
                        b.statements = self.g.vec_from(out);
                        a.body = ArrowFunctionBody::FunctionBody(b);
                    }
                    other => {
                        let body = other.into_expression();
                        self.list_row_root = true;
                        // The component's setup cannot keep state per row.
                        let body = self.runs_once(|lw| lw.child(body));
                        self.list_row_root = false;
                        a.body = ArrowFunctionBody::from(body);
                    }
                }
                self.render_returns = saved_returns;
                self.fn_depth_in_render = saved_depth;
                let render = Expression::ArrowFunctionExpression(a);
                self.g.call(f, vec![items, key_fn, render, self.g.num(1.0)])
            }
            Expression::FunctionExpression(mut func) => {
                let saved_returns = std::mem::replace(&mut self.render_returns, 1);
                let saved_depth = std::mem::take(&mut self.fn_depth_in_render);
                if let Some(b) = func.body.as_mut() {
                    for s in b.statements.iter_mut() {
                        self.visit_statement(s);
                    }
                }
                self.render_returns = saved_returns;
                self.fn_depth_in_render = saved_depth;
                let render = Expression::FunctionExpression(func);
                self.g
                    .call(f, vec![items, self.g.null(), render, self.g.num(0.0)])
            }
            other => {
                let render = self.lowered(other);
                self.g
                    .call(f, vec![items, self.g.null(), render, self.g.num(0.0)])
            }
        }
    }

    /// The `key` of the element a list callback returns, cloned.
    fn list_key(&mut self, body: &ArrowFunctionBody<'a>) -> Option<Expression<'a>> {
        let ret = match body {
            ArrowFunctionBody::FunctionBody(b) => match b.statements.last()? {
                Statement::ReturnStatement(r) => r.argument.as_ref()?,
                _ => return None,
            },
            other => other.as_expression()?,
        };
        let el = match ret.without_parentheses() {
            Expression::JSXElement(el) => el,
            _ => return None,
        };
        for a in &el.opening_element.attributes {
            if let JSXAttributeItem::Attribute(at) = a
                && at.name.as_identifier().is_some_and(|n| n.name == "key")
            {
                let mut key = self.attr_expr(at.value.as_ref())?;
                if let ArrowFunctionBody::FunctionBody(block) = body {
                    if let Expression::Identifier(id) = &key
                        && let Some(sym) = self.symbol_of(id)
                        && block.span.contains_inclusive(self.scoping.symbol_span(sym))
                    {
                        let init = block.statements.iter().find_map(|s| {
                            let Statement::VariableDeclaration(d) = s else {
                                return None;
                            };
                            if d.kind != VariableDeclarationKind::Const {
                                return None;
                            }
                            d.declarations.iter().find_map(|v| match &v.id {
                                BindingPattern::BindingIdentifier(i)
                                    if i.symbol_id.get() == Some(sym) =>
                                {
                                    v.init.as_ref()
                                }
                                _ => None,
                            })
                        })?;
                        if !matches!(
                            init,
                            Expression::Identifier(_) | Expression::StaticMemberExpression(_)
                        ) {
                            return None;
                        }
                        key = self.clone_expr(init);
                    }
                    struct Locals<'s> {
                        scope: &'s oxc_semantic::Scoping,
                        span: oxc_span::Span,
                        found: bool,
                    }
                    impl<'a> oxc_ast_visit::Visit<'a> for Locals<'_> {
                        fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
                            if let Some(sym) = id
                                .reference_id
                                .get()
                                .and_then(|r| self.scope.get_reference(r).symbol_id())
                            {
                                self.found |=
                                    self.span.contains_inclusive(self.scope.symbol_span(sym));
                            }
                        }
                    }
                    let mut locals = Locals {
                        scope: self.scoping,
                        span: block.span,
                        found: false,
                    };
                    oxc_ast_visit::Visit::visit_expression(&mut locals, &key);
                    if locals.found {
                        return None;
                    }
                }
                return Some(key);
            }
        }
        None
    }

    /// `cond ? <C a={1} /> : <C a={2} />`: one instance with conditional
    /// props, as React keeps the instance when the condition flips.
    fn merge_same_type(&mut self, c: &mut ConditionalExpression<'a>) -> Option<Expression<'a>> {
        // The chain `t0 ? b0 : t1 ? b1 : b2`.
        let mut tests: Vec<&Expression<'a>> = vec![&c.test];
        let mut branches: Vec<&Expression<'a>> = vec![&c.consequent];
        let mut rest = &c.alternate;
        while let Expression::ConditionalExpression(inner) = rest.without_parentheses() {
            tests.push(&inner.test);
            branches.push(&inner.consequent);
            rest = &inner.alternate;
        }
        branches.push(rest);
        if !tests.iter().any(|t| self.is_dynamic(t)) {
            return None;
        }
        let els: Option<Vec<&JSXElement<'a>>> = branches
            .iter()
            .map(|b| match b.without_parentheses() {
                Expression::JSXElement(el) => Some(el.as_ref()),
                _ => None,
            })
            .collect();
        let els = els?;
        // Same intrinsic wrapper around components: React keeps the
        // instances, a region rebuilds them.
        let tag_of = |el: &JSXElement<'a>| -> Option<(bool, String)> {
            match &el.opening_element.name {
                JSXElementName::IdentifierReference(r) => Some((true, r.name.to_string())),
                JSXElementName::Identifier(i) => Some((false, i.name.to_string())),
                _ => None,
            }
        };
        let first = tag_of(els[0])?;
        if els.iter().any(|e| tag_of(e).as_ref() != Some(&first)) {
            return None;
        }
        if !first.0 {
            if els.iter().all(|e| contains_component(e)) {
                self.warn_kr8360(c.span, &first.1);
            }
            return None;
        }
        // Keys: different keys mount different instances.
        let keys: Vec<Option<String>> = els.iter().map(|e| static_key(e)).collect();
        if keys.iter().any(|k| *k != keys[0]) {
            return None;
        }
        let unmergeable = els.iter().any(|e| {
            e.opening_element
                .attributes
                .iter()
                .any(|a| matches!(a, JSXAttributeItem::SpreadAttribute(_)))
                || e.children.iter().any(|ch| {
                    matches!(ch, JSXChild::ExpressionContainer(ec) if matches!(
                        ec.expression.as_expression().map(|x| x.without_parentheses()),
                        Some(Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_))
                    ))
                })
        });
        if unmergeable {
            self.warn_kr8360(c.span, &first.1);
            return None;
        }

        // Merge: one element whose props pick the branch's value.
        let mut names: Vec<String> = Vec::new();
        for e in &els {
            for a in &e.opening_element.attributes {
                if let JSXAttributeItem::Attribute(at) = a {
                    let n = Self::attr_name(&at.name);
                    if n != "key" && !names.contains(&n) {
                        names.push(n);
                    }
                }
            }
        }
        let is_icon = self.is_icon(&els[0].opening_element.name);
        let mut written = true;
        let tests: Vec<Expression<'a>> = tests.iter().map(|t| self.clone_expr(t)).collect();
        let mut props: Vec<ObjectPropertyKind<'a>> = Vec::new();
        for name in &names {
            let mut values: Vec<Expression<'a>> = els
                .iter()
                .map(|e| {
                    for a in &e.opening_element.attributes {
                        if let JSXAttributeItem::Attribute(at) = a
                            && Self::attr_name(&at.name) == *name
                        {
                            return match &at.value {
                                None => self.g.bool(true),
                                Some(JSXAttributeValue::StringLiteral(sl)) => self
                                    .g
                                    .str(&decode_entities(sl.value.as_str().unwrap_or(""))),
                                Some(JSXAttributeValue::ExpressionContainer(ec)) => {
                                    match ec.expression.as_expression() {
                                        Some(x) => {
                                            let x = self.clone_expr(x);
                                            if matches!(
                                                x.without_parentheses(),
                                                Expression::JSXElement(_)
                                                    | Expression::JSXFragment(_)
                                            ) {
                                                self.child(x)
                                            } else {
                                                self.lowered(x)
                                            }
                                        }
                                        None => self.g.undefined(),
                                    }
                                }
                                Some(other) => {
                                    let v = oxc_allocator::CloneIn::clone_in_with_semantic_ids(
                                        other,
                                        self.alloc(),
                                    );
                                    self.attr_value_child(v)
                                }
                            };
                        }
                    }
                    self.g.undefined()
                })
                .collect();
            if is_icon && name == "name" {
                for v in &mut values {
                    written &= self.mark_icons(v);
                }
            }
            let v = self.pick(&tests, values);
            props.push(self.g.getter(name, v));
        }
        let has_children = els.iter().any(|e| {
            e.children.iter().any(|ch| match ch {
                JSXChild::Text(t) => clean_jsx_text(t.value.as_str()).is_some(),
                JSXChild::ExpressionContainer(ec) => ec.expression.as_expression().is_some(),
                _ => true,
            })
        });
        if has_children {
            let lists: Vec<Expression<'a>> = els
                .iter()
                .map(|e| {
                    let kids = oxc_allocator::CloneIn::clone_in_with_semantic_ids(
                        &e.children,
                        self.alloc(),
                    );
                    let v = self.children(kids);
                    self.g.array(v)
                })
                .collect();
            // The children are markup: a region selects the branch's.
            let mut v = lists.into_iter().rev().collect::<Vec<_>>();
            let mut acc = v.remove(0);
            for (i, branch) in v.into_iter().enumerate() {
                let t = self.lowered(self.clone_expr(&tests[tests.len() - 1 - i]));
                let f = self.cl("cond");
                acc = self
                    .g
                    .call(f, vec![self.thunk(t), self.thunk(branch), self.thunk(acc)]);
            }
            let acc = self.once("children", acc);
            props.push(self.g.getter("children", acc));
        }
        let callee = match &els[0].opening_element.name {
            _ if is_icon => self.icon_helper(written),
            JSXElementName::IdentifierReference(r) => {
                let e = Expression::Identifier(
                    self.g
                        .boxed(r.as_ref().clone_in_with_semantic_ids(self.alloc())),
                );
                self.lowered(e)
            }
            _ => return None,
        };
        let f = self.cl("el");
        Some(self.g.call(f, vec![callee, self.g.object(props)]))
    }

    /// KR5008: `ref.current` shown in the render is read once and never
    /// refreshed.
    fn check_ref_reads(&mut self, e: &Expression<'a>) {
        struct Finder<'l, 'a, 's> {
            lw: &'l Lower<'a, 's>,
            found: Option<oxc_span::Span>,
        }
        impl<'a> oxc_ast_visit::Visit<'a> for Finder<'_, 'a, '_> {
            fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
                if m.property.name == "current"
                    && let Expression::Identifier(id) = m.object.without_parentheses()
                    && self
                        .lw
                        .symbol_of(id)
                        .is_some_and(|s| self.lw.ref_symbols.contains(&s))
                {
                    self.found.get_or_insert(m.span);
                }
                oxc_ast_visit::walk::walk_static_member_expression(self, m);
            }
            fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
            fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
            fn visit_jsx_attribute(&mut self, a: &JSXAttribute<'a>) {
                // A `ref={r}` prop passes the ref, it does not read it.
                if a.name.as_identifier().is_some_and(|n| n.name == "ref") {
                    return;
                }
                oxc_ast_visit::walk::walk_jsx_attribute(self, a);
            }
        }
        let mut f = Finder {
            lw: self,
            found: None,
        };
        oxc_ast_visit::Visit::visit_expression(&mut f, e);
        if let Some(span) = f.found {
            self.warning(
                "KR5008",
                span,
                "ref.current is read during render: Krate shows the value once and does not refresh it when the ref changes",
            );
        }
    }

    /// `t0 ? v0 : t1 ? v1 : v2` over lowered values.
    fn pick(
        &mut self,
        tests: &[Expression<'a>],
        mut values: Vec<Expression<'a>>,
    ) -> Expression<'a> {
        let mut acc = values.pop().expect("a value");
        for (t, v) in tests.iter().zip(values).rev() {
            let t = self.lowered(self.clone_expr(t));
            acc = Expression::new_conditional_expression(SPAN, t, v, acc, &self.g);
        }
        acc
    }

    fn warn_kr8360(&mut self, span: oxc_span::Span, name: &str) {
        self.warning(
            "KR8360",
            span,
            format!("both branches render <{name}> at the same position, but they cannot be merged into one element: the instance restarts when the condition flips, where React keeps it"),
        );
    }
}

/// The `key` of an element when it is a string literal (or absent).
fn static_key(el: &JSXElement<'_>) -> Option<String> {
    for a in &el.opening_element.attributes {
        if let JSXAttributeItem::Attribute(at) = a
            && at.name.as_identifier().is_some_and(|n| n.name == "key")
        {
            return Some(match &at.value {
                Some(JSXAttributeValue::StringLiteral(s)) => {
                    s.value.as_str().unwrap_or("").to_owned()
                }
                Some(JSXAttributeValue::ExpressionContainer(ec)) => match ec
                    .expression
                    .as_expression()
                {
                    Some(Expression::StringLiteral(s)) => s.value.as_str().unwrap_or("").to_owned(),
                    Some(Expression::NumericLiteral(n)) => n.value.to_string(),
                    _ => "\u{0}dynamic".to_owned(),
                },
                _ => String::new(),
            });
        }
    }
    None
}

/// Whether markup contains a component element.
fn contains_component(el: &JSXElement<'_>) -> bool {
    el.children.iter().any(|c| match c {
        JSXChild::Element(e) => {
            matches!(
                &e.opening_element.name,
                JSXElementName::IdentifierReference(_)
            ) || contains_component(e)
        }
        _ => false,
    })
}

fn is_string(e: &Expression<'_>) -> bool {
    matches!(
        e.without_parentheses(),
        Expression::StringLiteral(_) | Expression::TemplateLiteral(_)
    )
}

/// Static inner HTML at least this long (UTF-8 bytes) is left out of the
/// page module (see `lazyHTML` in prelude.js).
const LAZY_HTML_MIN: usize = 1024;

/// The HTML of a constant `{ __html: "..." }`: a string, or a template
/// literal without expressions.
fn constant_html<'x>(x: &'x Expression<'_>) -> Option<&'x str> {
    let Expression::ObjectExpression(o) = x.without_parentheses() else {
        return None;
    };
    let [ObjectPropertyKind::ObjectProperty(p)] = o.properties.as_slice() else {
        return None;
    };
    if p.key.static_name()?.as_str()? != "__html" {
        return None;
    }
    match p.value.without_parentheses() {
        Expression::StringLiteral(s) => s.value.as_str(),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
            t.quasis.first()?.value.cooked.as_ref()?.as_str()
        }
        _ => None,
    }
}

/// 64-bit FNV-1a: a content id that is the same on every platform.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}
