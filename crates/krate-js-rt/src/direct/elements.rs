//! `packages/runtime/src/dom.ts`: elements and their properties. The ports
//! take plain attributes, handlers and bindings of them; forms, links,
//! refs, custom elements and SVG are left to the compiled functions.

use super::signals::{Body, Cleanup, start_effect};
use super::{Core, Direct, Fun, Var, adopt, nodes};
use crate::dom::direct::{create_html, host_of, node_id, put_in, write_attribute, write_style};
use crate::dom::node;
use crate::heap::Tracer;
use crate::object::{Kind, Obj};
use crate::rt::{Cx, Module, P, arg};
use crate::value::{Atom, HashKey, R, V};
use krate_logic_abi::Node;

/// What a property is to an element.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Is {
    Nothing,
    Class,
    Style,
    Handler,
    Attribute,
    /// Left to the compiled function.
    Other,
}

fn kind_of(key: &str) -> Is {
    let b = key.as_bytes();
    match key {
        "key" | "children" => Is::Nothing,
        "class" | "className" => Is::Class,
        "style" => Is::Style,
        "value"
        | "checked"
        | "selected"
        | "defaultValue"
        | "defaultChecked"
        | "ref"
        | "href"
        | "src"
        | "action"
        | "formaction"
        | "xlink:href"
        | "dangerouslySetInnerHTML" => Is::Other,
        _ if b.len() > 2 && b[..2].eq_ignore_ascii_case(b"on") && b[2].is_ascii_alphabetic() => {
            Is::Handler
        }
        // Names are kept as the document keeps them.
        _ if b.iter().any(u8::is_ascii_uppercase) && key != "htmlFor" => Is::Other,
        _ => Is::Attribute,
    }
}

const UNITLESS: &[&str] = &[
    "animation-iteration-count",
    "aspect-ratio",
    "border-image-outset",
    "border-image-slice",
    "border-image-width",
    "box-flex",
    "box-flex-group",
    "box-ordinal-group",
    "column-count",
    "columns",
    "flex",
    "flex-grow",
    "flex-positive",
    "flex-shrink",
    "flex-negative",
    "flex-order",
    "grid-area",
    "grid-row",
    "grid-row-end",
    "grid-row-span",
    "grid-row-start",
    "grid-column",
    "grid-column-end",
    "grid-column-span",
    "grid-column-start",
    "font-weight",
    "line-clamp",
    "line-height",
    "opacity",
    "order",
    "orphans",
    "scale",
    "tab-size",
    "widows",
    "z-index",
    "zoom",
    "fill-opacity",
    "flood-opacity",
    "stop-opacity",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-miterlimit",
    "stroke-opacity",
    "stroke-width",
];

/// `cssName`.
fn css_name(key: &str) -> String {
    if key.starts_with("--") {
        return key.to_string();
    }
    let mut out = String::with_capacity(key.len() + 4);
    for ch in key.chars() {
        if ch.is_ascii_uppercase() {
            out.push('-');
        }
        out.push(ch.to_ascii_lowercase());
    }
    if out.starts_with("ms-") {
        out.insert(0, '-');
    }
    out
}

/// `krateApplyStyle`: a style object.
fn style<'g>(c: Core<'g>, id: Node, all: &'g Obj<'g>) -> R<'g, ()> {
    let cx = c.cx;
    let mut now = Vec::new();
    for a in cx.enum_keys(all)? {
        let v = cx.get_atom(V::Obj(all), a)?;
        if matches!(v, V::Undef | V::Null | V::Bool(_)) || matches!(v, V::Str(s) if s.is_empty()) {
            continue;
        }
        let name = css_name(&cx.atom_name(a));
        let bare = ["-webkit-", "-moz-", "-ms-", "-o-"]
            .iter()
            .find_map(|p| name.strip_prefix(p))
            .unwrap_or(&name);
        let mut text = cx.to_string(v)?;
        let number = matches!(v, V::Num(n) if n != 0.0);
        if number && !name.starts_with("--") && !UNITLESS.contains(&bare) {
            text.push_str("px");
        }
        write_style(cx, id, &name, &text);
        now.push(name);
    }
    let V::Obj(Obj {
        kind: Kind::Weak(kept),
        ..
    }) = c.v(Var::AppliedStyles)
    else {
        return cx.type_error("the names of a style are in a WeakMap");
    };
    let key = HashKey(node(cx, id));
    let before = kept.borrow().get(&key).copied();
    if let Some(l) = before.and_then(V::obj).and_then(|o| o.array()) {
        for name in l.borrow().iter() {
            let name = cx.to_string(*name)?;
            if !now.contains(&name) {
                write_style(cx, id, &name, "");
            }
        }
    }
    let now = now.iter().map(|n| cx.str(n)).collect();
    kept.borrow_mut().insert(key, cx.array(now));
    Ok(())
}

/// `krateApplyStyle(el, style)`.
pub fn apply_style<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if let (Some(id), V::Obj(all)) = (node_id(arg(args, 0)), arg(args, 1)) {
        style(Core::new(cx, m), id, all)?;
    }
    Ok(V::Undef)
}

/// `setAttr` of an element of HTML or SVG.
pub fn set<'g>(c: Core<'g>, id: Node, key: Atom, v: V<'g>) -> R<'g, ()> {
    let cx = c.cx;
    let name = cx.atom_name(key);
    let is = kind_of(&name);
    if name.is_ascii() && html_element(cx, id) && write(c, id, &name, is, v)? {
        return Ok(());
    }
    c.call(Fun::SetAttr, &[node(cx, id), cx.atom_value(key), v])
        .map(drop)
}

/// `setAttr` for the kinds above that write an attribute.
fn write<'g>(c: Core<'g>, id: Node, key: &str, is: Is, v: V<'g>) -> R<'g, bool> {
    let cx = c.cx;
    let host = host_of(cx);
    match is {
        Is::Nothing => {}
        Is::Class => {
            let s = match v {
                V::Undef | V::Null | V::Bool(false) => String::new(),
                v => cx.to_string(v)?,
            };
            let now = host.attribute(id, "class");
            if now.as_deref() == Some(&*s) || (s.is_empty() && now.is_none() && !is_text(v)) {
                return Ok(true);
            }
            write_attribute(cx, id, "class", Some(&s));
        }
        Is::Style => {
            let s = match v {
                V::Str(s) => s,
                V::Obj(o) if o.func().is_none() => return style(c, id, o).map(|()| true),
                _ => return Ok(false),
            };
            let s = s.utf8();
            if host.attribute(id, "style").as_deref() != Some(&*s) {
                write_attribute(cx, id, "style", Some(&s));
            }
        }
        Is::Attribute => {
            let name = if key == "htmlFor" { "for" } else { key };
            let kept = name.starts_with("aria-") || name.starts_with("data-");
            let s = match v {
                V::Undef | V::Null | V::Sym(_) => None,
                V::Bool(false) if !kept => None,
                V::Obj(o) if o.func().is_some() => None,
                V::Bool(true) if !kept => Some(String::new()),
                v => Some(cx.to_string(v)?),
            };
            if host.attribute(id, name) != s {
                write_attribute(cx, id, name, s.as_deref());
            }
        }
        Is::Handler | Is::Other => return Ok(false),
    }
    Ok(true)
}

fn is_text(v: V<'_>) -> bool {
    matches!(v, V::Str(_))
}

fn html_element(cx: Cx<'_>, id: Node) -> bool {
    !host_of(cx).local_name(id).contains('-')
}

/// `setAttr(el, key, value)`.
pub fn set_attribute<'g>(cx: Cx<'g>, m: &'g Module<'g>, args: &[V<'g>]) -> Option<R<'g>> {
    let id = node_id(arg(args, 0))?;
    let V::Str(key) = arg(args, 1) else {
        return None;
    };
    let is = kind_of(key.ascii()?);
    if matches!(is, Is::Handler | Is::Other) || !html_element(cx, id) {
        return None;
    }
    match write(Core::new(cx, m), id, key.ascii()?, is, arg(args, 2)) {
        Ok(true) => Some(Ok(V::Undef)),
        Ok(false) => None,
        Err(t) => Some(Err(t)),
    }
}

/// An attribute that a function gives.
pub struct Binding<'g> {
    element: Node,
    key: V<'g>,
    is: Is,
    get: V<'g>,
}

impl<'g> Binding<'g> {
    pub fn trace(&self, t: &mut Tracer<'g>) {
        t.value(self.key);
        t.value(self.get);
    }
}

/// The body of the effect of a binding.
pub fn bind<'g>(c: Core<'g>, o: &'g Obj<'g>) -> R<'g, ()> {
    let Kind::Direct(d) = &o.kind else {
        return Ok(());
    };
    let Direct::Binding(b) = &**d else {
        return Ok(());
    };
    let v = super::region::value(c.cx, b.get)?;
    let V::Str(key) = b.key else { return Ok(()) };
    if !write(c, b.element, &key.utf8(), b.is, v)? {
        c.call(Fun::SetAttr, &[node(c.cx, b.element), b.key, v])?;
    }
    Ok(())
}

/// `applyProps(el, props, late, adopting)`, when all of them are of a kind
/// that is here. That is looked at before anything is done.
pub fn apply<'g>(cx: Cx<'g>, m: &'g Module<'g>, args: &[V<'g>]) -> Option<R<'g>> {
    let id = node_id(arg(args, 0))?;
    let V::Obj(props) = arg(args, 1) else {
        return None;
    };
    let c = Core::new(cx, m);
    let known = matches!(props.kind, Kind::Plain)
        && props
            .proto()
            .is_some_and(|p| std::ptr::eq(p, cx.proto(P::Object)));
    if !known || !html_element(cx, id) {
        return None;
    }
    let keys = cx.own_keys(props).ok()?;
    let mut all: smallvec::SmallVec<[(V<'g>, Is, V<'g>); 6]> = smallvec::SmallVec::new();
    for a in keys {
        let (slot, flags) = props.shape.get().find(a)?;
        let V::Str(key) = cx.atom_value(a) else {
            continue;
        };
        let (is, v) = (kind_of(key.ascii()?), props.slots.get(slot));
        let function = matches!(v, V::Obj(o) if o.func().is_some());
        let here = match is {
            Is::Other => false,
            Is::Style => function || matches!(v, V::Str(_) | V::Obj(_)),
            _ => true,
        };
        if !here || flags & crate::object::ACC != 0 || flags & crate::object::E == 0 {
            return None;
        }
        all.push((V::Str(key), is, v));
    }
    // None of these is applied after the children.
    if matches!(arg(args, 2), V::Bool(true)) {
        return Some(Ok(V::Undef));
    }
    let run = || {
        for (key, is, v) in all {
            let function = matches!(v, V::Obj(o) if o.func().is_some());
            if is == Is::Handler {
                super::events::set_handler(c, arg(args, 0), key, v)?;
            } else if function {
                let b = Direct::Binding(Binding {
                    element: id,
                    key,
                    is,
                    get: v,
                });
                let b = cx.alloc_direct(b);
                let e = start_effect(c, Body::Binding(b))?;
                nodes::tie(c, id, Cleanup::Effect(e));
            } else if let V::Str(k) = key {
                write(c, id, &k.utf8(), is, v)?;
            }
        }
        Ok(V::Undef)
    };
    Some(run())
}

/// `buildElement(tag, props, children)` of HTML.
pub fn build<'g>(cx: Cx<'g>, m: &'g Module<'g>, args: &[V<'g>]) -> Option<R<'g>> {
    let V::Str(tag) = arg(args, 0) else {
        return None;
    };
    let V::Obj(Obj {
        kind: Kind::Array(children),
        ..
    }) = arg(args, 2)
    else {
        return None;
    };
    element(
        Core::new(cx, m),
        tag.ascii()?,
        arg(args, 1),
        &children.borrow().clone(),
    )
}

fn element<'g>(c: Core<'g>, tag: &str, props: V<'g>, children: &[V<'g>]) -> Option<R<'g>> {
    let cx = c.cx;
    let V::Obj(Obj {
        kind: Kind::Set(svg),
        ..
    }) = c.v(Var::SvgTags)
    else {
        return None;
    };
    if svg.borrow().has(cx.str(tag)) || tag.contains('-') {
        return None;
    }
    let build = || {
        let el = create_html(cx, &tag.to_ascii_lowercase());
        let some = props.truthy();
        // With `late`, the compiled function looks at the properties twice.
        let mut late = false;
        if some
            && apply(cx, c.m, &[el, props, V::Bool(false)])
                .transpose()?
                .is_none()
        {
            c.call(Fun::ApplyProps, &[el, props, V::Bool(false)])?;
            late = true;
        }
        let raw = late && cx.get_named(props, "dangerouslySetInnerHTML")?.truthy();
        for child in children.iter().filter(|_| !raw) {
            add(c, el, *child)?;
        }
        if late {
            c.call(Fun::ApplyProps, &[el, props, V::Bool(true)])?;
        }
        Ok(el)
    };
    Some(build())
}

/// `h(tag, props, ...children)` of an HTML element, outside of adoption.
pub fn h<'g>(cx: Cx<'g>, m: &'g Module<'g>, args: &[V<'g>]) -> Option<R<'g>> {
    let c = Core::new(cx, m);
    let V::Str(tag) = arg(args, 0) else {
        return None;
    };
    if c.num(Var::VnodeDepth) > 0.0 {
        return None;
    }
    element(c, tag.ascii()?, arg(args, 1), args.get(2..).unwrap_or(&[]))
}

const SVG: &str = "http://www.w3.org/2000/svg";

/// The usual cases of `appendChild`; the others are left to it.
pub fn append<'g>(cx: Cx<'g>, m: &'g Module<'g>, args: &[V<'g>]) -> Option<R<'g>> {
    let to = node_id(arg(args, 0))?;
    // What is put into a fragment on its way to another node.
    let around = match arg(args, 2) {
        V::Undef => arg(args, 0),
        v => v,
    };
    let r = put(Core::new(cx, m), to, arg(args, 1), around)?;
    Some(r.map(|()| V::Undef))
}

fn put<'g>(c: Core<'g>, to: Node, v: V<'g>, around: V<'g>) -> Option<R<'g, ()>> {
    let cx = c.cx;
    let o = match v {
        V::Str(_) | V::Num(_) => {
            return Some(cx.to_js(v).and_then(|s| {
                let text = host_of(cx).create_text(&s.utf8());
                put_in(cx, to, text, None)
            }));
        }
        V::Undef | V::Null | V::Bool(_) => return Some(Ok(())),
        V::Obj(o) => o,
        _ => return None,
    };
    // An element of SVG may have to be made again.
    let svg = |v| node_id(v).is_none_or(|id| host_of(cx).namespace(id) == SVG);
    if let Some(id) = node_id(v) {
        return (!svg(node(cx, to))).then(|| put_in(cx, to, id, None));
    }
    if let Some(a) = o.array() {
        let mut i = 0;
        while let Some(x) = super::at(a, i) {
            if let Err(t) = add_in(c, to, x, around) {
                return Some(Err(t));
            }
            i += 1;
        }
        return Some(Ok(()));
    }
    if o.func().is_some() || svg(around) {
        return None;
    }
    if !matches!(o.kind, Kind::Direct(_))
        && let Some(r) = adopt::append_vnode(c, o, to)
    {
        return Some(r);
    }
    match adopt::renders(c, o) {
        Ok(true) => Some(adopt::mount(c, o, to, around)),
        Ok(false) => None,
        Err(t) => Some(Err(t)),
    }
}

/// `appendChild(to, v, around)`.
pub fn add_in<'g>(c: Core<'g>, to: Node, v: V<'g>, around: V<'g>) -> R<'g, ()> {
    match put(c, to, v, around) {
        Some(r) => r,
        None => c
            .call(Fun::AppendChild, &[node(c.cx, to), v, around])
            .map(drop),
    }
}

/// `appendChild(to, v)`.
pub fn add<'g>(c: Core<'g>, to: V<'g>, v: V<'g>) -> R<'g, ()> {
    match node_id(to) {
        Some(id) => add_in(c, id, v, to),
        None => c.call(Fun::AppendChild, &[to, v]).map(drop),
    }
}
