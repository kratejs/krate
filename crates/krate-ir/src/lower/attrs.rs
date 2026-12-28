//! Intrinsic elements: attributes with React DOM's rules, bindings,
//! form-control values and content.

use krate_eval::{Env, Value};
use oxc_ast::ast::{Expression, JSXElement};
use oxc_span::{GetSpan, Span};

use super::jsx::{PropEntry, Props};
use super::{Lowerer, SelectCtx};
use crate::dom::{self, AttrRule, PropInput, StyleValue};
use crate::ir::*;

impl<'a> Lowerer<'a, '_> {
    /// A primitive view of a value for the attribute rules; None when it is
    /// unknown or its ToString cannot be computed.
    pub(crate) fn prop_input(&mut self, m: usize, v: &Value<'a>) -> Option<PropInput> {
        Some(match v {
            Value::Undefined | Value::Null => PropInput::Nullish,
            Value::Bool(b) => PropInput::Bool(*b),
            Value::Number(n) => PropInput::Number(*n),
            Value::String(s) => PropInput::Str(s.to_string()),
            Value::BigInt(b) => PropInput::Str(b.to_string()),
            Value::Native(_) => PropInput::Function,
            Value::Object(o) => {
                if o.class() == krate_eval::ObjectClass::Function {
                    PropInput::Function
                } else if o.jsx().is_some() {
                    PropInput::Object {
                        string: "[object Object]".into(),
                    }
                } else {
                    let s = self.ev(m).to_js_string(v).ok()?;
                    PropInput::Object { string: s }
                }
            }
            Value::Intrinsic(_) => {
                let s = self.ev(m).to_js_string(v).ok()?;
                PropInput::Object { string: s }
            }
            Value::Unknown => return None,
        })
    }

    /// The `style` attribute for a value; Err(()) when it cannot be
    /// computed.
    fn style_attr(&mut self, m: usize, v: &Value<'a>) -> Result<Option<String>, ()> {
        match v {
            Value::Undefined | Value::Null => Ok(None),
            // React requires an object; a string is written as is.
            Value::String(s) => Ok(Some(s.to_string())),
            Value::Object(o) if o.class() == krate_eval::ObjectClass::Object => {
                let entries = o.own_entries().ok_or(())?;
                let mut out = Vec::new();
                for (k, v) in entries {
                    let sv = match &v {
                        Value::Undefined | Value::Null | Value::Bool(_) => StyleValue::Skip,
                        Value::Number(n) => StyleValue::Number(*n),
                        Value::String(s) if s.as_str().is_empty() => StyleValue::Skip,
                        Value::String(s) => StyleValue::Str(s.to_string()),
                        Value::Unknown => return Err(()),
                        other => StyleValue::Str(self.ev(m).to_js_string(other).map_err(|_| ())?),
                    };
                    out.push((k, sv));
                }
                Ok(dom::style_string(&out))
            }
            Value::Unknown => Err(()),
            _ => Ok(None),
        }
    }

    /// The attribute a rule writes for a value, or Err(()) when unknown.
    fn attr_text(
        &mut self,
        m: usize,
        name: &str,
        rule: AttrRule,
        v: &Value<'a>,
    ) -> Result<Option<String>, ()> {
        if rule == AttrRule::Style {
            return self.style_attr(m, v);
        }
        let input = self.prop_input(m, v).ok_or(())?;
        Ok(dom::attr_value(name, rule, &input))
    }

    /// Lowers an intrinsic element.
    pub(crate) fn lower_intrinsic(
        &mut self,
        m: usize,
        tag: &'a str,
        el: &'a JSXElement<'a>,
        scope: &Env<'a>,
        out: &mut Vec<Node<'a>>,
    ) {
        if !self.check_markup(m, tag, el) {
            return;
        }
        let props = self.props(m, el, scope);
        self.intrinsic_with_props(m, tag, el, scope, props, out);
    }

    /// Go's CheckElementMarkup: an invalid element or attribute name, or
    /// children of a void element, is a build error (React rejects them).
    /// False when the element cannot be lowered at all.
    fn check_markup(&mut self, m: usize, tag: &str, el: &'a JSXElement<'a>) -> bool {
        let valid_tag = dom::is_valid_tag(tag);
        if !valid_tag {
            // Server action imports fold to URLs for form submission. When one
            // is used as a JSX tag, point to the binding instead of the URL.
            if tag.contains("/__krate/action/") {
                let name = el
                    .opening_element
                    .name
                    .span()
                    .source_text(self.module(m).source);
                self.error_at(
                    m,
                    el.span,
                    format!("<{name}> resolves to a server action. Render a server component instead"),
                    "a module-level \"use server\" marks exports as actions. Move the JSX component to a separate .server.tsx module and render it from a server page or layout. Keep action functions in the original module.",
                );
                return false;
            }
            self.error_at(
                m,
                el.span,
                format!("invalid element name {tag:?}"),
                "element names must start with a letter and contain only letters, digits, '-', '_', '.' or ':'",
            );
        }
        for item in &el.opening_element.attributes {
            let oxc_ast::ast::JSXAttributeItem::Attribute(a) = item else {
                continue;
            };
            let name = match &a.name {
                oxc_ast::ast::JSXAttributeName::Identifier(id) => id.name.to_string(),
                oxc_ast::ast::JSXAttributeName::NamespacedName(n) => {
                    format!("{}:{}", n.namespace.name, n.name.name)
                }
            };
            let b = name.as_bytes();
            let event = b.len() > 2 && b[0] == b'o' && b[1] == b'n' && b[2].is_ascii_uppercase();
            if event || dom::is_reserved_prop(&name) {
                continue;
            }
            if !dom::is_attribute_name_safe(dom::aliased_attr_name(&name)) {
                self.error_at(
                    m,
                    a.span,
                    format!("invalid attribute name {name:?} on <{tag}>"),
                    "attribute names may contain letters, digits, '-', '_', '.' and ':' and must not start with a digit, '-' or '.'",
                );
            }
        }
        if dom::is_void(tag) && has_meaningful_children(&el.children) {
            self.error_at(
                m,
                el.span,
                format!("<{tag}> is a void element and cannot have children"),
                &format!("write it self-closing as <{tag} />; move the content next to it"),
            );
        }
        valid_tag
    }

    /// Lowers an intrinsic element with props already evaluated (built-in
    /// tags adjust them first). Children come from `el`.
    pub(crate) fn intrinsic_with_props(
        &mut self,
        m: usize,
        tag: &'a str,
        el: &'a JSXElement<'a>,
        scope: &Env<'a>,
        props: Props<'a>,
        out: &mut Vec<Node<'a>>,
    ) {
        if !dom::is_valid_tag(tag) {
            self.error_at(
                m,
                el.span,
                format!("invalid element name {tag:?}"),
                "element names must start with a letter and contain only letters, digits, '-', '_', '.' or ':'",
            );
            return;
        }
        let parent_ns = *self.ns.last().unwrap_or(&Namespace::Html);
        let ns = match tag {
            "svg" => Namespace::Svg,
            "math" => Namespace::MathMl,
            _ => parent_ns,
        };
        let mut attrs: Vec<Attr<'a>> = Vec::new();
        let mut bindings: Vec<Binding<'a>> = Vec::new();
        let mut needs_slot = false;

        // Spreads the build could not expand.
        let mut spreads = Vec::new();
        for (e, deps, span) in &props.unknown_spreads {
            let region = self.region(deps, Some(e), *span);
            self.leave_out_attr(*span, "...");
            spreads.push(Spread { region });
            needs_slot = true;
        }

        // Later props override earlier ones with the same name.
        let mut seen: Vec<&str> = Vec::new();
        let entries: Vec<&PropEntry<'a>> = props
            .entries
            .iter()
            .rev()
            .filter(|e| {
                if seen.contains(&e.name) {
                    false
                } else {
                    seen.push(e.name);
                    true
                }
            })
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();

        for e in &entries {
            let name = e.name;
            if name == "ref" {
                if e.value.as_ref().is_some_and(|v| !v.is_nullish()) || e.value.is_none() {
                    bindings.push(Binding {
                        kind: BindingKind::Ref,
                        prop: name,
                        expr: e.expr,
                        span: e.span,
                    });
                    needs_slot = true;
                }
                continue;
            }
            if dom::is_event_prop(name) {
                if e.value.as_ref().is_none_or(|v| {
                    v.as_object()
                        .is_some_and(|o| o.class() == krate_eval::ObjectClass::Function)
                }) {
                    bindings.push(Binding {
                        kind: BindingKind::Event,
                        prop: name,
                        expr: e.expr,
                        span: e.span,
                    });
                    needs_slot = true;
                }
                continue;
            }
            if matches!(name, "showIf" | "visibleIf") {
                let hidden = PropEntry {
                    value: e
                        .value
                        .as_ref()
                        .map(|v| Value::Bool(!super::jsx::is_truthy(v))),
                    deps: e.deps.clone(),
                    ..**e
                };
                needs_slot |=
                    self.push_attr(m, &mut attrs, "hidden", name, AttrRule::Boolean, &hidden);
                continue;
            }
            if self.element_owned_prop(tag, name) {
                continue;
            }
            let Some((html_name, rule)) = dom::attr_spec(tag, name) else {
                continue;
            };
            // `<a href="">` keeps the empty href.
            let rule = if tag == "a"
                && name == "href"
                && matches!(&e.value, Some(Value::String(s)) if s.as_str().is_empty())
            {
                AttrRule::String
            } else {
                rule
            };
            needs_slot |= self.push_attr(m, &mut attrs, &html_name, name, rule, e);
        }

        // A form posting to a server action works without JavaScript and
        // is marked for the runtime's submit handling (Go's RenderActionAttr).
        let (action_attr, method_attr) = if tag == "form" {
            ("action", "method")
        } else {
            ("formaction", "formmethod")
        };
        if matches!(tag, "form" | "button" | "input")
            && attrs.iter().any(|a| {
                a.name.eq_ignore_ascii_case(action_attr)
                    && matches!(a.value, AttrValue::Static(v) if v.contains("/__krate/action/"))
            })
        {
            let name = self.str("data-krate-action");
            attrs.push(Attr {
                name,
                value: AttrValue::Static(self.str("")),
            });
            if !attrs
                .iter()
                .any(|a| a.name.eq_ignore_ascii_case(method_attr))
            {
                let name = self.str(method_attr);
                attrs.push(Attr {
                    name,
                    value: AttrValue::Static(self.str("post")),
                });
            }
        }

        // Form controls.
        match tag {
            "input" => {
                for (prop, default, rule, html) in [
                    ("checked", "defaultChecked", AttrRule::Boolean, "checked"),
                    ("value", "defaultValue", AttrRule::Enumerated, "value"),
                ] {
                    let chosen = props
                        .get(prop)
                        .filter(|e| e.value.as_ref().is_none_or(|v| !v.is_nullish()))
                        .or_else(|| props.get(default));
                    if let Some(e) = chosen {
                        needs_slot |= self.push_attr(m, &mut attrs, html, prop, rule, e);
                    }
                }
            }
            "option" => {
                needs_slot |= self.option_selected(m, el, scope, &props, &mut attrs);
            }
            _ => {}
        }

        // Content.
        let mut select_pushed = false;
        if tag == "select" {
            let chosen = props
                .get("value")
                .filter(|e| e.value.as_ref().is_none_or(|v| !v.is_nullish()))
                .or_else(|| props.get("defaultValue"));
            if let Some(e) = chosen {
                let ctx = SelectCtx {
                    values: e.value.as_ref().and_then(|v| self.select_values(m, v)),
                    deps: e.deps.clone(),
                };
                if ctx.values.is_none() {
                    self.leave_out_attr(e.expr.map_or(e.span, GetSpan::span), e.name);
                }
                self.select.push(ctx);
                select_pushed = true;
            }
        }
        self.ns.push(if tag == "foreignObject" {
            Namespace::Html
        } else {
            ns
        });
        let content = self.element_content(m, tag, el, scope, &props, &mut needs_slot);
        self.ns.pop();
        // Text-only elements cannot hold comment markers: the element itself
        // is the hydration target of dynamic content.
        if dom::is_text_only(tag)
            && let Content::Children(c) = content
            && c.iter().any(|n| !matches!(n, Node::Text(_)))
        {
            needs_slot = true;
        }
        if select_pushed {
            self.select.pop();
        }

        let slot = needs_slot.then(|| self.slot());
        let element = Element {
            hoistable: hoistable_metadata(tag, &props),
            tag,
            ns,
            slot,
            attrs: self.alloc.alloc_slice_copy(&attrs),
            spreads: self.alloc.alloc_slice_copy(&spreads),
            bindings: self.alloc.alloc_slice_copy(&bindings),
            content,
        };
        out.push(Node::Element(self.alloc.alloc(element)));
    }

    /// Props an element handles itself instead of as plain attributes.
    fn element_owned_prop(&self, tag: &str, name: &str) -> bool {
        match tag {
            "input" => matches!(
                name,
                "checked" | "defaultChecked" | "value" | "defaultValue"
            ),
            "textarea" => matches!(name, "value" | "defaultValue"),
            "select" => matches!(name, "value" | "defaultValue"),
            "option" => name == "selected",
            _ => false,
        }
    }

    /// Adds one attribute, static or dynamic. Returns true when it is
    /// dynamic.
    fn push_attr(
        &mut self,
        m: usize,
        attrs: &mut Vec<Attr<'a>>,
        html_name: &str,
        prop: &'a str,
        rule: AttrRule,
        e: &PropEntry<'a>,
    ) -> bool {
        let text = match &e.value {
            Some(v) => self.attr_text(m, html_name, rule, v),
            None => Err(()),
        };
        let name = self.str(html_name);
        if e.deps.is_empty() {
            match text {
                Ok(Some(t)) => {
                    attrs.push(Attr {
                        name,
                        value: AttrValue::Static(self.str(&t)),
                    });
                    return false;
                }
                Ok(None) => return false,
                Err(()) => {}
            }
        }
        let span = e.expr.map_or(e.span, GetSpan::span);
        let initial = match text {
            Ok(t) => Initial::Known(t.map(|t| self.str(&t))),
            Err(()) => {
                self.leave_out_attr(span, prop);
                Initial::Unknown
            }
        };
        let region = self.region(&e.deps, e.expr, span);
        attrs.push(Attr {
            name,
            value: AttrValue::Dynamic(self.alloc.alloc(DynAttr {
                region,
                prop,
                rule,
                initial,
            })),
        });
        true
    }

    /// The strings a select's value selects.
    fn select_values(&mut self, m: usize, v: &Value<'a>) -> Option<Vec<String>> {
        if let Some(items) = v.as_object().and_then(|o| o.array_elements()) {
            let mut out = Vec::new();
            for x in items {
                let x = x.unwrap_or(Value::Undefined);
                out.push(self.ev(m).to_js_string(&x).ok()?);
            }
            return Some(out);
        }
        Some(vec![self.ev(m).to_js_string(v).ok()?])
    }

    /// `selected` on an option: from the enclosing select's value when it
    /// has one, else from the option's own `selected` prop.
    fn option_selected(
        &mut self,
        m: usize,
        el: &'a JSXElement<'a>,
        scope: &Env<'a>,
        props: &Props<'a>,
        attrs: &mut Vec<Attr<'a>>,
    ) -> bool {
        let Some(ctx) = self.select.last().cloned() else {
            return match props.get("selected") {
                Some(e) => self.push_attr(m, attrs, "selected", "selected", AttrRule::Boolean, e),
                None => false,
            };
        };
        let value_entry = props.get("value");
        let (own, own_deps) = match value_entry {
            Some(e) => (
                e.value
                    .as_ref()
                    .and_then(|v| self.ev(m).to_js_string(v).ok()),
                e.deps.clone(),
            ),
            None => {
                // The option's text content.
                let children = self.children_prop(m, &el.children, scope);
                match children {
                    None => (Some(String::new()), Vec::new()),
                    Some(c) => {
                        let text = c.value.as_ref().and_then(|v| self.option_text(v));
                        (text, c.deps)
                    }
                }
            }
        };
        let mut deps = ctx.deps.clone();
        deps.extend(own_deps);
        deps.sort();
        deps.dedup();
        let selected = match (&ctx.values, own) {
            (Some(vals), Some(own)) => Some(vals.contains(&own)),
            _ => None,
        };
        let name = "selected";
        if deps.is_empty() {
            match selected {
                Some(true) => attrs.push(Attr {
                    name,
                    value: AttrValue::Static(""),
                }),
                Some(false) => {}
                None => {
                    self.unresolved += 1;
                    let region = self.region(&[], None, el.span);
                    attrs.push(Attr {
                        name,
                        value: AttrValue::Dynamic(self.alloc.alloc(DynAttr {
                            region,
                            prop: name,
                            rule: AttrRule::Boolean,
                            initial: Initial::Unknown,
                        })),
                    });
                    return true;
                }
            }
            return false;
        }
        let region = self.region(&deps, None, el.span);
        let initial = match selected {
            Some(s) => Initial::Known(s.then_some("")),
            None => {
                self.unresolved += 1;
                Initial::Unknown
            }
        };
        attrs.push(Attr {
            name,
            value: AttrValue::Dynamic(self.alloc.alloc(DynAttr {
                region,
                prop: name,
                rule: AttrRule::Boolean,
                initial,
            })),
        });
        true
    }

    /// React's flattenOptionChildren: the concatenated text of the
    /// children (nullish and boolean children skipped).
    fn option_text(&self, v: &Value<'a>) -> Option<String> {
        let mut s = String::new();
        for c in self.child_values(v)? {
            match c {
                super::jsx::ChildValue::Text(t) => s.push_str(&t),
                _ => s.push_str("[object Object]"),
            }
        }
        Some(s)
    }

    /// The element's content.
    fn element_content(
        &mut self,
        m: usize,
        tag: &'a str,
        el: &'a JSXElement<'a>,
        scope: &Env<'a>,
        props: &Props<'a>,
        needs_slot: &mut bool,
    ) -> Content<'a> {
        if tag == "textarea" {
            let chosen = props
                .get("value")
                .filter(|e| e.value.as_ref().is_none_or(|v| !v.is_nullish()))
                .or_else(|| {
                    props
                        .get("defaultValue")
                        .filter(|e| e.value.as_ref().is_none_or(|v| !v.is_nullish()))
                })
                .map(|e| (e.value.clone(), e.deps.clone(), e.expr, e.span))
                .or_else(|| {
                    let c = self.children_prop(m, &el.children, scope).or_else(|| {
                        props.get("children").map(|e| PropEntry {
                            name: "children",
                            value: e.value.clone(),
                            deps: e.deps.clone(),
                            expr: e.expr,
                            span: e.span,
                            jsx: false,
                        })
                    })?;
                    Some((c.value, c.deps, c.expr, c.span))
                });
            let Some((value, deps, expr, span)) = chosen else {
                return Content::Children(&[]);
            };
            let node = self.text_node(m, value.as_ref(), &deps, expr, span);
            return Content::Children(self.nodes(node.into_iter().collect()));
        }
        if dom::is_void(tag) {
            return Content::Void;
        }
        if let Some(e) = props.get("dangerouslySetInnerHTML")
            && e.value.as_ref().is_none_or(|v| !v.is_nullish())
        {
            let html = e.value.as_ref().and_then(|v| {
                let inner = self.ev(m).get_property(v, "__html").value()?;
                if inner.is_nullish() {
                    return Some(String::new());
                }
                self.ev(m).to_js_string(&inner).ok()
            });
            if e.deps.is_empty()
                && let Some(h) = &html
            {
                return Content::InnerHtml(InnerHtml::Static(self.str(h)));
            }
            *needs_slot = true;
            if html.is_none() {
                self.leave_out(m, e.expr.map_or(e.span, GetSpan::span));
            }
            let region = self.region(&e.deps, e.expr, e.span);
            return Content::InnerHtml(InnerHtml::Dynamic {
                region,
                initial: html.map(|h| self.str(&h)),
            });
        }
        if matches!(tag, "script" | "style") {
            // Raw text: only a string child is written.
            let c = self.children_prop(m, &el.children, scope);
            let Some(c) = c else {
                return Content::Children(&[]);
            };
            let value = c.value.as_ref().map(|v| match v {
                Value::Object(o) if tag == "style" => o
                    .array_elements()
                    .filter(|a| a.len() < 2)
                    .map(|a| a.into_iter().flatten().next().unwrap_or(Value::Undefined))
                    .unwrap_or(Value::Null),
                v => v.clone(),
            });
            let value = value.map(|v| match v {
                Value::String(_) => v,
                Value::Number(_) | Value::BigInt(_) | Value::Bool(_) if tag == "style" => v,
                _ => Value::Null,
            });
            let node = self.text_node(m, value.as_ref(), &c.deps, c.expr, c.span);
            return Content::Children(self.nodes(node.into_iter().collect()));
        }
        let mut children = Vec::new();
        if el.children.is_empty() {
            if let Some(e) = props.get("children") {
                match (&e.value, e.deps.is_empty()) {
                    (Some(v), true) => {
                        if !self.lower_value(m, v, &mut children) {
                            self.opaque_child(e.expr, e.span, &mut children);
                        }
                    }
                    _ => {
                        let region = self.region(&e.deps, e.expr, e.span);
                        let mut nodes = Vec::new();
                        let initial = match &e.value {
                            Some(v) if self.lower_value(m, v, &mut nodes) => {
                                Initial::Known(self.nodes(nodes))
                            }
                            _ => {
                                self.leave_out(m, e.expr.map_or(e.span, GetSpan::span));
                                Initial::Unknown
                            }
                        };
                        children.push(Node::DynChild(
                            self.alloc.alloc(DynChild { region, initial }),
                        ));
                    }
                }
            }
        } else {
            self.lower_children(m, &el.children, scope, &mut children);
        }
        Content::Children(self.nodes(children))
    }

    /// A text node for a value: static when it reads no state and is
    /// known, else dynamic.
    fn text_node(
        &mut self,
        m: usize,
        value: Option<&Value<'a>>,
        deps: &[crate::ir::CellId],
        expr: Option<&'a Expression<'a>>,
        span: Span,
    ) -> Option<Node<'a>> {
        let text = match value {
            Some(v) if v.is_nullish() => Some(None),
            Some(v) => self.ev(m).to_js_string(v).ok().map(Some),
            None => None,
        };
        if deps.is_empty()
            && let Some(t) = &text
        {
            return t.as_ref().map(|t| Node::Text(self.str(t)));
        }
        let region = self.region(deps, expr, span);
        let initial = match text {
            Some(t) => Initial::Known(self.str(t.as_deref().unwrap_or(""))),
            None => {
                self.leave_out(m, expr.map_or(span, GetSpan::span));
                Initial::Unknown
            }
        };
        Some(Node::DynText(self.alloc.alloc(DynText { region, initial })))
    }
}

fn hoistable_metadata(tag: &str, props: &Props<'_>) -> bool {
    if !matches!(tag, "title" | "meta" | "link") || !props.unknown_spreads.is_empty() {
        return false;
    }
    let absent = |key| {
        props
            .get(key)
            .is_none_or(|p| p.value.as_ref().is_some_and(Value::is_nullish))
    };
    let string = |key| match props.get(key)?.value.as_ref()? {
        Value::String(s) => Some(s.as_str()),
        _ => None,
    };
    absent("itemProp")
        && (tag != "link"
            || (string("rel").is_some_and(|s| !s.is_empty())
                && string("href").is_some_and(|s| !s.is_empty())
                && absent("onLoad")
                && absent("onError")
                && (string("rel") != Some("stylesheet") || string("precedence").is_some())))
}

/// Whether JSX children hold anything but insignificant whitespace (Go's
/// HasMeaningfulChildren).
fn has_meaningful_children(children: &[oxc_ast::ast::JSXChild<'_>]) -> bool {
    children.iter().any(|c| match c {
        oxc_ast::ast::JSXChild::Text(t) => {
            let v = t.value.as_str();
            !(v.trim().is_empty() && (v.is_empty() || v.contains(['\n', '\r'])))
        }
        _ => true,
    })
}
