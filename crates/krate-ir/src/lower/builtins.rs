//! Built-in tags (`<Head>`, `<Link>`, `<Image>`, ...) and the structural
//! `<Show>` and `<For>`.

use krate_eval::{Env, Value};
use oxc_ast::ast::JSXElement;
use oxc_span::{GetSpan, Span};

use super::Lowerer;
use super::jsx::{PropEntry, Props, is_truthy};
use crate::ir::*;

/// Props of `<Image>` that configure optimization, not the `<img>`.
const IMAGE_ONLY_PROPS: &[&str] = &[
    "priority",
    "quality",
    "placeholder",
    "blurDataURL",
    "loader",
    "unoptimized",
    "fill",
    "layout",
    "objectFit",
    "objectPosition",
    "lazyBoundary",
    "lazyRoot",
    "onLoadingComplete",
    "children",
];

impl<'a> Lowerer<'a, '_> {
    fn synthetic(&self, name: &'a str, v: &str, span: Span) -> PropEntry<'a> {
        PropEntry {
            name,
            value: Some(Value::str(v.to_owned())),
            deps: Vec::new(),
            expr: None,
            span,
            jsx: false,
        }
    }

    fn static_str(&mut self, m: usize, props: &Props<'a>, name: &str) -> Option<&'a str> {
        let e = props.get(name)?;
        if !e.deps.is_empty() {
            return None;
        }
        let v = e.value.as_ref()?;
        if v.is_nullish() {
            return None;
        }
        let s = self.ev(m).to_js_string(v).ok()?;
        Some(self.str(&s))
    }

    pub(crate) fn lower_builtin(
        &mut self,
        m: usize,
        kind: BuiltinKind,
        el: &'a JSXElement<'a>,
        scope: &Env<'a>,
        out: &mut Vec<Node<'a>>,
    ) {
        let slot = self.slot();
        let mut props = self.props(m, el, scope);
        let props_ir = self.props_ir(&props);
        let mut children: Nodes<'a> = &[];
        let mut fallback: Nodes<'a> = &[];
        let mut render = Vec::new();
        let mut suspense_shown = false;
        let mut runtime = false;
        let mut data = BuiltinData::None;
        match kind {
            BuiltinKind::Head => {
                let mut c = Vec::new();
                self.lower_children(m, &el.children, scope, &mut c);
                children = self.nodes(c);
            }
            BuiltinKind::Suspense => {
                // The content first, as React renders it. When something in
                // it suspends (a lazy component) or throws, React's static
                // renderer writes the fallback instead.
                self.suspense.push(false);
                self.suspense_runtime.push(false);
                // The expressions written in the content ran already, those
                // of its components run now. A boundary inside takes its own.
                let content = Span::new(el.opening_element.span.end, el.span.end);
                let reads = std::mem::take(&mut self.host.borrow_mut().loading_reads);
                let (inside, outside) = reads
                    .into_iter()
                    .partition(|(at, read)| *at == m && content.contains_inclusive(*read));
                self.host.borrow_mut().loading_reads = inside;
                let mut c = Vec::new();
                self.lower_children(m, &el.children, scope, &mut c);
                let loading = std::mem::replace(&mut self.host.borrow_mut().loading_reads, outside);
                let suspended = self.suspense.pop().unwrap_or(false) || !loading.is_empty();
                runtime = self.suspense_runtime.pop().unwrap_or(false);
                suspense_shown = suspended;
                children = self.nodes(c);
                // A fallback that does not show calls no useId.
                if (suspended || runtime)
                    && let Some(f) = props.get("fallback")
                    && let Some(v) = f.value.clone()
                {
                    let mut c = Vec::new();
                    self.lower_value(m, &v, &mut c);
                    fallback = self.nodes(c);
                }
                if suspended {
                    render.extend_from_slice(fallback);
                } else {
                    render.extend_from_slice(children);
                }
            }
            BuiltinKind::Link => {
                // The router's attributes, as the runtime's server Link
                // writes them: external links are marked, internal ones get
                // prefetch, replace and scroll as data attributes.
                let value = |name: &str| props.get(name).and_then(|e| e.value.clone());
                let href = value("href");
                let href = href.as_ref().and_then(|v| v.as_str()).unwrap_or("");
                let no_base = matches!(value("basePath"), Some(Value::Bool(false)));
                let external = no_base
                    || [
                        "http:",
                        "https:",
                        "mailto:",
                        "tel:",
                        "#",
                        "javascript:",
                        "//",
                    ]
                    .iter()
                    .any(|p| href.starts_with(p))
                    || value("target").as_ref().and_then(|v| v.as_str()) == Some("_blank")
                    || props.get("download").is_some();
                let mut extra = Vec::new();
                if external {
                    extra.push(("data-krate-external", ""));
                    if no_base {
                        extra.push(("data-krate-no-base", ""));
                    }
                } else {
                    extra.push(("data-krate-link", ""));
                    if !matches!(value("prefetch"), Some(Value::Bool(false))) {
                        extra.push(("data-prefetch", ""));
                    }
                    if value("replace").as_ref().is_some_and(is_truthy) {
                        extra.push(("data-krate-replace", ""));
                    }
                    if matches!(value("scroll"), Some(Value::Bool(false))) {
                        extra.push(("data-krate-scroll", "false"));
                    }
                }
                let span = el.span;
                props.entries.retain(|e| {
                    !matches!(
                        e.name,
                        "prefetch" | "replace" | "scroll" | "basePath" | "passHref"
                    )
                });
                let at = props
                    .entries
                    .iter()
                    .position(|e| e.name == "href")
                    .map_or(0, |i| i + 1);
                for (i, (name, v)) in extra.into_iter().enumerate() {
                    let entry = self.synthetic(name, v, span);
                    props.entries.insert(at + i, entry);
                }
                self.intrinsic_with_props(m, "a", el, scope, props, &mut render);
                if let Some(Node::Element(a)) = render.first()
                    && let Content::Children(c) = a.content
                {
                    children = c;
                }
            }
            BuiltinKind::Script => {
                props.entries.retain(|e| e.name != "strategy");
                self.intrinsic_with_props(m, "script", el, scope, props, &mut render);
            }
            BuiltinKind::Style => {
                self.intrinsic_with_props(m, "style", el, scope, props, &mut render);
            }
            BuiltinKind::Image => {
                let src = props.get("src").and_then(|e| {
                    let v = e.value.clone()?;
                    // A static import `{ src, width, height }` gives its src.
                    match v
                        .as_object()
                        .filter(|o| o.class() == krate_eval::ObjectClass::Object)
                    {
                        Some(_) => self.ev(m).get_property(&v, "src").value(),
                        None => Some(v),
                    }
                });
                let priority = props
                    .get("priority")
                    .and_then(|e| e.value.as_ref())
                    .is_some_and(is_truthy);
                data = BuiltinData::Image {
                    src: src.as_ref().and_then(|v| v.as_str().map(|s| self.str(s))),
                    width: self.static_str(m, &props, "width"),
                    height: self.static_str(m, &props, "height"),
                    priority,
                };
                if let Some(src_entry) = props.entries.iter_mut().rev().find(|e| e.name == "src")
                    && let Some(v) = src
                {
                    src_entry.value = Some(v);
                }
                props
                    .entries
                    .retain(|e| !IMAGE_ONLY_PROPS.contains(&e.name));
                let span = el.span;
                if priority {
                    if !props.has("fetchPriority") && !props.has("fetchpriority") {
                        props
                            .entries
                            .push(self.synthetic("fetchpriority", "high", span));
                    }
                } else {
                    if !props.has("loading") {
                        props.entries.push(self.synthetic("loading", "lazy", span));
                    }
                    if !props.has("decoding") {
                        props
                            .entries
                            .push(self.synthetic("decoding", "async", span));
                    }
                }
                self.intrinsic_with_props(m, "img", el, scope, props, &mut render);
            }
            BuiltinKind::Icon => {
                data = BuiltinData::Icon {
                    name: self.static_str(m, &props, "name"),
                };
                render.push(Node::Element(self.alloc.alloc(Element {
                    tag: "span",
                    ns: Namespace::Html,
                    hoistable: false,
                    slot: None,
                    attrs: &[],
                    spreads: &[],
                    bindings: &[],
                    content: Content::Children(&[]),
                })));
            }
            BuiltinKind::SyntaxHighlight => {
                let lang = self.static_str(m, &props, "lang").filter(|s| !s.is_empty());
                let highlight = self.static_str(m, &props, "highlight");
                let code = self.children_prop(m, &el.children, scope);
                let code_text = code.as_ref().and_then(|c| {
                    if !c.deps.is_empty() {
                        return None;
                    }
                    let v = c.value.as_ref()?;
                    if v.is_nullish() {
                        return Some(String::new());
                    }
                    self.ev(m).to_js_string(v).ok()
                });
                let code_str = code_text.as_deref().map(|s| self.str(s));
                data = BuiltinData::Code {
                    lang,
                    code: code_str,
                    highlight,
                };
                let text = match (code_str, &code) {
                    (Some(s), _) => Node::Text(s.trim()),
                    (None, Some(c)) => {
                        let region = self.region(&c.deps, c.expr, c.span);
                        self.unresolved += u32::from(c.value.is_none());
                        let initial = match &c.value {
                            Some(v) => match self.ev(m).to_js_string(v) {
                                Ok(s) => Initial::Known(self.str(&s)),
                                Err(_) => Initial::Unknown,
                            },
                            None => Initial::Unknown,
                        };
                        Node::DynText(self.alloc.alloc(DynText { region, initial }))
                    }
                    (None, None) => Node::Text(""),
                };
                let class = |name| -> &'a [Attr<'a>] {
                    if lang.is_none() {
                        return &[];
                    }
                    self.alloc.alloc_slice_copy(&[Attr {
                        name: "class",
                        value: AttrValue::Static(name),
                    }])
                };
                let code_el = Element {
                    tag: "code",
                    ns: Namespace::Html,
                    hoistable: false,
                    slot: None,
                    attrs: class(self.str(&format!("language-{}", lang.unwrap_or_default()))),
                    spreads: &[],
                    bindings: &[],
                    content: Content::Children(self.nodes(vec![text])),
                };
                let code_node = Node::Element(self.alloc.alloc(code_el));
                let pre = Element {
                    tag: "pre",
                    ns: Namespace::Html,
                    hoistable: false,
                    slot: None,
                    attrs: class("chroma"),
                    spreads: &[],
                    bindings: &[],
                    content: Content::Children(self.nodes(vec![code_node])),
                };
                render.push(Node::Element(self.alloc.alloc(pre)));
            }
        }
        let render = self.nodes(render);
        out.push(Node::Builtin(self.alloc.alloc(Builtin {
            kind,
            slot,
            props: props_ir,
            children,
            fallback,
            render,
            suspended: suspense_shown,
            runtime,
            data,
            span: el.span,
            module: self.mods[m].path,
            line: self.mods[m].line_of(el.span.start) as u32,
            col: self.mods[m].col_of(el.span.start) as u32,
        })));
    }

    /// The function child of `<Show>` / `<For>`, or None for plain
    /// children.
    fn function_child(
        &mut self,
        m: usize,
        el: &'a JSXElement<'a>,
        scope: &Env<'a>,
    ) -> Option<Value<'a>> {
        let c = self.children_prop(m, &el.children, scope)?;
        let v = c.value?;
        (v.as_object()?.class() == krate_eval::ObjectClass::Function).then_some(v)
    }

    /// `<Show when fallback>`: a conditional.
    pub(crate) fn lower_show(
        &mut self,
        m: usize,
        el: &'a JSXElement<'a>,
        scope: &Env<'a>,
        out: &mut Vec<Node<'a>>,
    ) {
        let props = self.props(m, el, scope);
        let (when, deps, expr) = match props.get("when") {
            Some(e) => (e.value.clone(), e.deps.clone(), e.expr),
            None => (Some(Value::Undefined), Vec::new(), None),
        };
        let fallback = props.get("fallback").and_then(|e| e.value.clone());
        let render_fn = self.function_child(m, el, scope);
        let mut nodes = Vec::new();
        let taken = when.as_ref().map(|w| u8::from(!is_truthy(w)));
        match (taken, &when) {
            (Some(0), Some(w)) => match &render_fn {
                Some(f) => match self
                    .ev(m)
                    .call_value(f, Value::Undefined, std::slice::from_ref(w))
                    .value()
                {
                    Some(v) if self.lower_value(m, &v, &mut nodes) => {}
                    _ => self.opaque_child(None, el.span, &mut nodes),
                },
                None => self.lower_children(m, &el.children, scope, &mut nodes),
            },
            (Some(_), _) => {
                if let Some(f) = &fallback
                    && !self.lower_value(m, f, &mut nodes)
                {
                    self.opaque_child(None, el.span, &mut nodes);
                }
            }
            (None, _) => {}
        }
        if deps.is_empty() && taken.is_some() {
            out.extend(nodes);
            return;
        }
        if taken.is_none() {
            self.leave_out(m, el.span);
        }
        let region = self.region(&deps, expr, expr.map_or(el.span, GetSpan::span));
        out.push(Node::Cond(self.alloc.alloc(Cond {
            region,
            kind: CondKind::Show,
            taken: taken.map_or(Initial::Unknown, Initial::Known),
            initial: self.nodes(nodes),
        })));
    }

    /// `<For each>{(item, index) => ...}</For>`: a list.
    pub(crate) fn lower_for(
        &mut self,
        m: usize,
        el: &'a JSXElement<'a>,
        scope: &Env<'a>,
        out: &mut Vec<Node<'a>>,
    ) {
        let props = self.props(m, el, scope);
        let (each, deps, expr) = match props.get("each") {
            Some(e) => (e.value.clone(), e.deps.clone(), e.expr),
            None => (Some(Value::Undefined), Vec::new(), None),
        };
        let render_fn = self.function_child(m, el, scope);
        // Map each item through the render function.
        let mapped = match (&each, &render_fn) {
            (Some(Value::Undefined | Value::Null), _) => Some(self.ev(m).array(Vec::new())),
            (Some(list), Some(f)) => {
                let items = list.as_object().and_then(|o| o.array_elements());
                items.and_then(|items| {
                    let mut out = Vec::new();
                    for (i, x) in items.into_iter().enumerate() {
                        let x = x.unwrap_or(Value::Undefined);
                        let r = self
                            .ev(m)
                            .call_value(f, Value::Undefined, &[x, Value::Number(i as f64)])
                            .value()?;
                        out.push(r);
                    }
                    Some(self.ev(m).array(out))
                })
            }
            _ => None,
        };
        // Rows the browser may render as a list need its markers.
        let fixed = deps.is_empty()
            && expr.is_none_or(|e| {
                use oxc_ast::ast::Expression;
                matches!(
                    e.get_inner_expression(),
                    Expression::Identifier(_) | Expression::ArrayExpression(_)
                )
            });
        if fixed && let Some(v) = &mapped {
            if !self.lower_value(m, v, out) {
                self.opaque_child(expr, el.span, out);
            }
            return;
        }
        let region = self.region(&deps, expr, expr.map_or(el.span, GetSpan::span));
        let (items, keyed) = match mapped.as_ref().and_then(|v| self.list_items(m, v)) {
            Some((items, keyed)) => (Initial::Known(items), keyed),
            None => {
                self.leave_out(m, el.span);
                (Initial::Unknown, false)
            }
        };
        out.push(Node::List(self.alloc.alloc(List {
            region,
            kind: ListKind::For,
            keyed,
            items,
        })));
    }
}
