//! `packages/runtime/src/dom.ts`: elements and their properties. The ports
//! take plain attributes, handlers and bindings of them; forms, links,
//! refs, custom elements and SVG are left to the compiled functions.

use super::signals::{Body, Cleanup, start_effect};
use super::{Core, Direct, Fun, Var, nodes};
use crate::dom::direct::{create_html, host_of, node_id, put_in, write_attribute};
use crate::dom::node;
use crate::heap::Tracer;
use crate::object::{Kind, Obj};
use crate::rt::{Cx, Module, P, arg};
use crate::value::{R, V};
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

/// `setAttr` for the kinds above that write an attribute.
fn write<'g>(cx: Cx<'g>, id: Node, key: &str, is: Is, v: V<'g>) -> R<'g, bool> {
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
            let V::Str(s) = v else { return Ok(false) };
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
pub fn set_attribute<'g>(cx: Cx<'g>, _: &'g Module<'g>, args: &[V<'g>]) -> Option<R<'g>> {
    let id = node_id(arg(args, 0))?;
    let V::Str(key) = arg(args, 1) else {
        return None;
    };
    let is = kind_of(key.ascii()?);
    if matches!(is, Is::Handler | Is::Other) || !html_element(cx, id) {
        return None;
    }
    match write(cx, id, key.ascii()?, is, arg(args, 2)) {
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
    if !write(c.cx, b.element, &key.utf8(), b.is, v)? {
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
            Is::Style => function || is_text(v),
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
                c.call(Fun::On, &[arg(args, 0), key, v])?;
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
                write(cx, id, &k.utf8(), is, v)?;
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

/// The usual cases of `appendChild`; the others are left to it.
pub fn append<'g>(cx: Cx<'g>, m: &'g Module<'g>, args: &[V<'g>]) -> Option<R<'g>> {
    let to = node_id(arg(args, 0))?;
    let v = arg(args, 1);
    let r = match v {
        V::Str(_) | V::Num(_) => cx.to_js(v).and_then(|s| {
            let text = host_of(cx).create_text(&s.utf8());
            put_in(cx, to, text, None)
        }),
        V::Undef | V::Null | V::Bool(_) => Ok(()),
        V::Obj(o) => match node_id(v) {
            // An element of SVG may have to be made again.
            Some(_) if host_of(cx).namespace(to) == "http://www.w3.org/2000/svg" => return None,
            Some(id) => put_in(cx, to, id, None),
            None => super::region::mount(Core::new(cx, m), super::region::plain(o)?, to),
        },
        _ => return None,
    };
    Some(r.map(|()| V::Undef))
}

/// `appendChild`.
pub fn add<'g>(c: Core<'g>, to: V<'g>, v: V<'g>) -> R<'g, ()> {
    match append(c.cx, c.m, &[to, v]) {
        Some(r) => r.map(drop),
        None => c.call(Fun::AppendChild, &[to, v]).map(drop),
    }
}
