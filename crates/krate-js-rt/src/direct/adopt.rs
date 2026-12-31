//! `packages/runtime/src/dom.ts`: descriptions of elements, and binding them
//! to nodes that are there. A region that renders again goes through here
//! with every element it has.

use super::region;
use super::signals::Cleanup;
use super::{Core, Direct, Fun, Var, elements, nodes, own_slot, render, spread};
use crate::dom::direct::{
    fragment, host_of, marked, marks, node_id, put_in, put_text, take_out, write_attribute,
};
use crate::dom::node;
use crate::object::{DEFAULT, Kind, Obj};
use crate::rt::{Cx, Module, arg};
use crate::value::{Atom, R, V};
use krate_logic_abi::Node;
use std::cell::Cell;

/// A place among the children of a node: what is before `next` is taken.
pub struct Cursor<'g> {
    pub m: &'g Module<'g>,
    parent: Node,
    next: Cell<Option<Node>>,
    end: Cell<Option<Node>>,
}

/// A cursor of direct code or of compiled code.
#[derive(Clone, Copy)]
pub struct At<'g>(pub V<'g>);

fn cursor_of<'g>(v: V<'g>) -> Option<&'g Cursor<'g>> {
    match v {
        V::Obj(Obj {
            kind: Kind::Direct(d),
            ..
        }) => match &**d {
            Direct::Cursor(c) => Some(c),
            _ => None,
        },
        _ => None,
    }
}

impl<'g> At<'g> {
    pub fn new(c: Core<'g>, parent: Node, next: Option<Node>, end: Option<Node>) -> Self {
        let cursor = Cursor {
            m: c.m,
            parent,
            next: Cell::new(next),
            end: Cell::new(end),
        };
        At(V::Obj(c.cx.alloc_direct(Direct::Cursor(cursor))))
    }

    pub fn parent(self, c: Core<'g>) -> R<'g, Node> {
        if let Some(x) = cursor_of(self.0) {
            return Ok(x.parent);
        }
        match node_id(c.cx.get_atom(self.0, c.known().parent)?) {
            Some(id) => Ok(id),
            None => c.cx.type_error("a cursor has a parent"),
        }
    }

    pub fn next(self, c: Core<'g>) -> R<'g, Option<Node>> {
        match cursor_of(self.0) {
            Some(x) => Ok(x.next.get()),
            None => Ok(node_id(c.cx.get_atom(self.0, c.known().next)?)),
        }
    }

    pub fn end(self, c: Core<'g>) -> R<'g, Option<Node>> {
        match cursor_of(self.0) {
            Some(x) => Ok(x.end.get()),
            None => Ok(node_id(c.cx.get_atom(self.0, c.known().end)?)),
        }
    }

    pub fn go(self, c: Core<'g>, to: Option<Node>) -> R<'g, ()> {
        match cursor_of(self.0) {
            Some(x) => x.next.set(to),
            None => {
                let to = nodes::object(c.cx, to);
                c.cx.set_atom(self.0, c.known().next, to)?;
            }
        }
        Ok(())
    }

    /// The next node, unless it is the end.
    fn free(self, c: Core<'g>) -> R<'g, Option<Node>> {
        let end = self.end(c)?;
        Ok(self.next(c)?.filter(|n| Some(*n) != end))
    }
}

/// What compiled code reads of a cursor.
pub(super) fn member<'g>(cx: Cx<'g>, x: &Cursor<'g>, a: Atom) -> Option<V<'g>> {
    let known = Core::new(cx, x.m).known();
    let id = match a {
        _ if a == known.parent => Some(x.parent),
        _ if a == known.next => x.next.get(),
        _ if a == known.end => x.end.get(),
        _ => return None,
    };
    Some(nodes::object(cx, id))
}

/// What compiled code writes of a cursor.
pub(super) fn put<'g>(cx: Cx<'g>, x: &Cursor<'g>, a: Atom, v: V<'g>) -> bool {
    let known = Core::new(cx, x.m).known();
    match a {
        _ if a == known.next => x.next.set(node_id(v)),
        _ if a == known.end => x.end.set(node_id(v)),
        _ => return false,
    }
    true
}

const START: &str = "krate:plugin";
const END: &str = "/krate:plugin";

fn is_comment(cx: Cx<'_>, id: Node, text: &str) -> bool {
    let host = host_of(cx);
    host.node_type(id) == 8 && host.data(id).as_deref() == Some(text)
}

/// `afterPluginRange`.
fn after_plugin(cx: Cx<'_>, start: Node, end: Option<Node>) -> Option<Node> {
    let host = host_of(cx);
    let mut at = host.next_sibling(start, false);
    while let Some(id) = at.filter(|id| Some(*id) != end) {
        at = host.next_sibling(id, false);
        if is_comment(cx, id, END) {
            return at;
        }
    }
    at
}

/// `skipComments`.
fn skip<'g>(c: Core<'g>, at: At<'g>) -> R<'g, ()> {
    let host = host_of(c.cx);
    let end = at.end(c)?;
    let first = at.next(c)?;
    let mut next = first;
    while let Some(id) = next.filter(|id| Some(*id) != end && host.node_type(*id) == 8) {
        next = match host.data(id).as_deref() {
            Some(START) => after_plugin(c.cx, id, end),
            _ => host.next_sibling(id, false),
        };
    }
    if next != first {
        at.go(c, next)?;
    }
    Ok(())
}

/// `nextElement`: the next node that is no comment, without taking any.
pub fn next_element<'g>(c: Core<'g>, at: At<'g>) -> R<'g, Option<Node>> {
    let host = host_of(c.cx);
    let end = at.end(c)?;
    let mut next = at.next(c)?;
    while let Some(id) = next.filter(|id| Some(*id) != end && host.node_type(*id) == 8) {
        next = match host.data(id).as_deref() {
            Some(START) => after_plugin(c.cx, id, end),
            _ => host.next_sibling(id, false),
        };
    }
    Ok(next.filter(|id| Some(*id) != end))
}

/// `insertAt`.
pub fn insert<'g>(c: Core<'g>, at: At<'g>, id: Node) -> R<'g, ()> {
    let parent = at.parent(c)?;
    let next = at.next(c)?;
    let before = next.filter(|n| host_of(c.cx).parent(*n) == Some(parent));
    if before != next {
        at.go(c, None)?;
    }
    put_in(c.cx, parent, id, before)
}

pub fn insert_at<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    match node_id(arg(args, 1)) {
        Some(id) => insert(Core::new(cx, m), At(arg(args, 0)), id)?,
        None => {
            return cx.type_error(
                "Failed to execute 'insertBefore' on 'Node': parameter 1 is not of type 'Node'.",
            );
        }
    }
    Ok(V::Undef)
}

/// `claimText`.
fn claim<'g>(c: Core<'g>, at: At<'g>, v: V<'g>) -> R<'g, ()> {
    let (cx, host) = (c.cx, host_of(c.cx));
    let s = cx.to_js(v)?;
    let new = s.utf8();
    skip(c, at)?;
    if let Some(id) = at
        .free(c)?
        .filter(|id| !new.is_empty() && host.node_type(*id) == 3)
    {
        let old = host.data(id).unwrap_or_default();
        if old.len() > new.len() && old.starts_with(&*new) {
            cx.call_named(node(cx, id), "splitText", &[V::Num(s.len() as f64)])?;
        } else if old != new {
            put_text(cx, id, &new);
        }
        return at.go(c, host.next_sibling(id, false));
    }
    insert(c, at, host.create_text(&new))
}

/// `removeRest`.
pub fn rest<'g>(c: Core<'g>, at: At<'g>, end: Option<Node>) -> R<'g, ()> {
    let (cx, host) = (c.cx, host_of(c.cx));
    let mut next = at.next(c)?;
    if next == end {
        return Ok(());
    }
    let parent = at.parent(c)?;
    while let Some(id) = next.filter(|id| Some(*id) != end) {
        if is_comment(cx, id, START) {
            next = after_plugin(cx, id, end);
            continue;
        }
        next = host.next_sibling(id, false);
        nodes::end_node(c, id)?;
        if host.parent(id) == Some(parent) {
            take_out(cx, id);
        } else {
            cx.call_named(node(cx, parent), "removeChild", &[node(cx, id)])?;
        }
    }
    at.go(c, end)
}

pub fn remove_rest<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    rest(Core::new(cx, m), At(arg(args, 0)), node_id(arg(args, 1)))?;
    Ok(V::Undef)
}

/// `dropStale`: markers of regions that a render around them left behind.
pub fn drop_stale<'g>(c: Core<'g>, at: At<'g>) -> R<'g, ()> {
    let (cx, host) = (c.cx, host_of(c.cx));
    while let Some(id) = at
        .free(c)?
        .filter(|id| matches!(host.node_type(*id), 3 | 8))
    {
        let known = marks(cx).borrow().contains(&id)
            || marked(cx, id).is_some_and(|o| {
                let mark = cx.symbol_for("krate.client.marker".to_string());
                own_slot(o, mark).is_some_and(V::truthy)
            });
        if !known {
            break;
        }
        at.go(c, host.next_sibling(id, false))?;
        nodes::end_node(c, id)?;
        take_out(cx, id);
    }
    Ok(())
}

/// The members of a description of an element, in their order.
const VNODE: [&str; 5] = ["__kv", "tag", "props", "children", "o"];
const RECORD: usize = 1;

#[derive(Clone, Copy)]
struct Vnode<'g> {
    tag: V<'g>,
    props: V<'g>,
    children: V<'g>,
    owner: V<'g>,
    /// Components it is the root of.
    roots: V<'g>,
}

/// `h` while nodes are described.
pub fn describe<'g>(c: Core<'g>, tag: V<'g>, props: V<'g>, children: Vec<V<'g>>) -> V<'g> {
    let owner = c.v(Var::CurrentOwner);
    let children = c.cx.array(children);
    V::Obj(c.record(RECORD, &VNODE, &[V::Num(1.0), tag, props, children, owner]))
}

fn vnode_of<'g>(c: Core<'g>, o: &'g Obj<'g>) -> R<'g, Option<Vnode<'g>>> {
    if c.is_record(RECORD, o) {
        let at = |i| o.slots.get(i);
        return Ok(Some(Vnode {
            tag: at(1),
            props: at(2),
            children: at(3),
            owner: at(4),
            roots: V::Undef,
        }));
    }
    let known = c.known();
    let get = |a| c.cx.get_atom(V::Obj(o), a);
    if !matches!(get(known.vnode)?, V::Num(1.0)) {
        return Ok(None);
    }
    Ok(Some(Vnode {
        tag: get(known.tag)?,
        props: get(known.props)?,
        children: get(known.children)?,
        owner: get(known.owner)?,
        roots: get(known.unmounts)?,
    }))
}

/// Whether `o` mounts and adopts by itself.
fn is_adoptable<'g>(c: Core<'g>, o: &'g Obj<'g>) -> R<'g, bool> {
    match &o.kind {
        Kind::Direct(d) => Ok(matches!(
            &**d,
            Direct::Ranged(_) | Direct::Element(_) | Direct::Spreading(_)
        )),
        _ => {
            let v = c.cx.get_atom(V::Obj(o), c.known().adoptable)?;
            Ok(matches!(v, V::Num(1.0)))
        }
    }
}

/// The components that end with a value, innermost first.
fn roots<'g>(v: V<'g>) -> Vec<V<'g>> {
    match v {
        V::Obj(o) => o.array().map(|a| a.list()).unwrap_or_default(),
        _ => Vec::new(),
    }
}

pub(super) fn roots_of<'g>(c: Core<'g>, o: &'g Obj<'g>) -> R<'g, Vec<V<'g>>> {
    let a = c.known().unmounts;
    Ok(match &o.kind {
        Kind::Direct(_) => own_slot(o, a).map(roots).unwrap_or_default(),
        _ => roots(c.cx.get_atom(V::Obj(o), a)?),
    })
}

/// `trackOwner`: component `owner` ends with what `value` renders.
pub fn track_owner<'g>(c: Core<'g>, value: V<'g>, owner: V<'g>) -> R<'g, ()> {
    let V::Obj(o) = value else { return Ok(()) };
    let end = Cleanup::Unmount(owner);
    if let Some(id) = node_id(value) {
        let host = host_of(c.cx);
        if host.node_type(id) == 11 {
            // The children of a fragment leave it when they are put in.
            for child in host.children(id) {
                nodes::tie(c, child, end);
            }
        } else {
            nodes::tie(c, id, end);
        }
        return Ok(());
    }
    if let Some(a) = o.array() {
        let mut i = 0;
        while let Some(v) = super::at(a, i) {
            track_owner(c, v, owner)?;
            i += 1;
        }
        return Ok(());
    }
    if o.func().is_some() || !renders(c, o)? {
        return Ok(());
    }
    let a = c.known().unmounts;
    match own_slot(o, a) {
        Some(V::Obj(Obj {
            kind: Kind::Array(l),
            ..
        })) => l.push(owner),
        Some(_) => c.cx.set_atom(value, a, c.cx.array(vec![owner]))?,
        None => c.cx.add(o, a, c.cx.array(vec![owner]), DEFAULT),
    }
    Ok(())
}

pub fn own<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    track_owner(Core::new(cx, m), arg(args, 0), arg(args, 1))?;
    Ok(arg(args, 0))
}

fn track_first<'g>(c: Core<'g>, first: Option<Node>, roots: &[V<'g>]) {
    let Some(id) = first else { return };
    for owner in roots {
        nodes::tie(c, id, Cleanup::Unmount(*owner));
    }
}

/// Runs `f` as code of a component; none leaves the one that is.
fn within<'g, T>(c: Core<'g>, owner: V<'g>, f: impl FnOnce() -> R<'g, T>) -> R<'g, T> {
    if matches!(owner, V::Undef) {
        return f();
    }
    let was = c.swap(Var::CurrentOwner, owner);
    let r = f();
    c.s(Var::CurrentOwner, was);
    r
}

/// `materialize`: the element of a description.
fn build<'g>(c: Core<'g>, v: Vnode<'g>) -> R<'g, V<'g>> {
    let depth = c.swap(Var::VnodeDepth, V::Num(0.0));
    let args = [v.tag, v.props, v.children];
    let el = within(c, v.owner, || match elements::build(c.cx, c.m, &args) {
        Some(r) => r,
        None => c.call(Fun::BuildElement, &args),
    });
    c.s(Var::VnodeDepth, depth);
    let el = el?;
    if let Some(id) = node_id(el) {
        track_first(c, Some(id), &roots(v.roots));
    }
    Ok(el)
}

fn on_name(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() > 2 && b[..2].eq_ignore_ascii_case(b"on") && b[2].is_ascii_alphabetic()
}

/// `adoptElement`.
fn adopt_element<'g>(c: Core<'g>, v: Vnode<'g>, at: At<'g>) -> R<'g, ()> {
    let (cx, host) = (c.cx, host_of(c.cx));
    skip(c, at)?;
    let tag = cx.to_string(v.tag)?;
    let same =
        |id: &Node| host.node_type(*id) == 1 && host.local_name(*id).eq_ignore_ascii_case(&tag);
    let Some(id) = at.free(c)?.filter(same) else {
        let el = build(c, v)?;
        return match node_id(el) {
            Some(id) => insert(c, at, id),
            None => Ok(()),
        };
    };
    at.go(c, host.next_sibling(id, false))?;
    // Handlers the server wrote as attributes.
    for pair in host.attributes(id).chunks(2).rev() {
        if on_name(&pair[0]) {
            write_attribute(cx, id, &pair[0], None);
        }
    }
    track_first(c, Some(id), &roots(v.roots));
    within(c, v.owner, || {
        let some = v.props.truthy();
        let mut late = false;
        let el = node(cx, id);
        if some
            && elements::apply(cx, c.m, &[el, v.props, V::Bool(false)])
                .transpose()?
                .is_none()
        {
            c.call(
                Fun::ApplyProps,
                &[el, v.props, V::Bool(false), V::Bool(true)],
            )?;
            late = true;
        }
        let children = match v.children {
            V::Obj(o) => o.array(),
            _ => None,
        };
        let Some(children) = children else {
            return cx.type_error("an element has an array of children");
        };
        // The content of these is text, or what the properties set.
        let text = tag == "noscript" || (tag == "textarea" && children.borrow().is_empty());
        let raw = late && cx.get_named(v.props, "dangerouslySetInnerHTML")?.truthy();
        if !text && !raw {
            let inner = At::new(c, id, host.first_child(id, false), None);
            let mut i = 0;
            while let Some(child) = super::at(children, i) {
                value(c, child, inner)?;
                i += 1;
            }
            rest(c, inner, None)?;
        }
        if late {
            c.call(Fun::ApplyProps, &[el, v.props, V::Bool(true)])?;
        }
        Ok(())
    })
}

/// `adoptAdoptable`.
fn adopt_adoptable<'g>(c: Core<'g>, o: &'g Obj<'g>, at: At<'g>) -> R<'g, ()> {
    let run = || match &o.kind {
        Kind::Direct(d) => match &**d {
            Direct::Ranged(r) => region::adopt(c, r, at),
            Direct::Element(e) => render::adopt(c, o, e, at),
            Direct::Spreading(s) => spread::adopt(c, s, at),
            _ => Ok(()),
        },
        _ => c.cx.call_named(V::Obj(o), "adopt", &[at.0]).map(drop),
    };
    let roots = roots_of(c, o)?;
    let Some(owner) = roots.first() else {
        return run();
    };
    let host = host_of(c.cx);
    let parent = at.parent(c)?;
    let before = match at.next(c)? {
        Some(next) => host.previous_sibling(next, false),
        None => host.last_child(parent, false),
    };
    within(c, *owner, run)?;
    let first = match before {
        Some(before) => host.next_sibling(before, false),
        None => host.first_child(at.parent(c)?, false),
    };
    let next = at.next(c)?;
    track_first(c, first.filter(|f| Some(*f) != next), &roots);
    Ok(())
}

/// `adoptValue`.
pub fn value<'g>(c: Core<'g>, v: V<'g>, at: At<'g>) -> R<'g, ()> {
    let o = match v {
        V::Undef | V::Null | V::Bool(_) => return Ok(()),
        V::Obj(o) => o,
        v => return claim(c, at, v),
    };
    if let Some(a) = o.array() {
        let mut i = 0;
        while let Some(x) = super::at(a, i) {
            value(c, x, at)?;
            i += 1;
        }
        return Ok(());
    }
    if o.func().is_some() {
        return c.call(Fun::AdoptRegion, &[v, at.0]).map(drop);
    }
    if let Some(id) = node_id(v) {
        return insert(c, at, id);
    }
    if !matches!(o.kind, Kind::Direct(_))
        && let Some(v) = vnode_of(c, o)?
    {
        return adopt_element(c, v, at);
    }
    if is_adoptable(c, o)? {
        return adopt_adoptable(c, o, at);
    }
    claim(c, at, v)
}

pub fn adopt_value<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    value(Core::new(cx, m), arg(args, 0), At(arg(args, 1)))?;
    Ok(V::Undef)
}

/// `adoptRange`: binds a value to the nodes between two markers.
pub fn range<'g>(c: Core<'g>, v: V<'g>, start: Node, end: Node) -> R<'g, ()> {
    let host = host_of(c.cx);
    let Some(parent) = host.parent(end) else {
        return c
            .cx
            .type_error("Cannot read properties of null (reading 'insertBefore')");
    };
    let at = At::new(c, parent, host.next_sibling(start, false), Some(end));
    value(c, v, at)?;
    rest(c, at, Some(end))
}

pub fn adopt_range<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if let (Some(start), Some(end)) = (node_id(arg(args, 1)), node_id(arg(args, 2))) {
        range(Core::new(cx, m), arg(args, 0), start, end)?;
    }
    Ok(V::Undef)
}

/// Mounts what mounts by itself at the end of `to`, as `appendChild` does it.
/// `around` is where all of it goes in the end.
pub fn mount<'g>(c: Core<'g>, o: &'g Obj<'g>, to: Node, around: V<'g>) -> R<'g, ()> {
    let cx = c.cx;
    let native = |into: Node| match &o.kind {
        Kind::Direct(d) => match &**d {
            Direct::Ranged(r) => region::mount(c, r, into),
            Direct::Element(e) => render::mount(c, o, e, into, around),
            Direct::Spreading(s) => spread::mount(c, s, into),
            _ => Ok(()),
        },
        _ => Ok(()),
    };
    let roots = roots_of(c, o)?;
    let is_native = matches!(o.kind, Kind::Direct(_));
    let Some(owner) = roots.first() else {
        if is_native {
            return native(to);
        }
        let v = cx.call_named(V::Obj(o), "mount", &[around])?;
        return put_value(c, to, v);
    };
    if !is_native {
        let v = within(c, *owner, || cx.call_named(V::Obj(o), "mount", &[around]))?;
        if let Some(id) = node_id(v) {
            let host = host_of(cx);
            let first = match host.node_type(id) {
                11 => host.first_child(id, false),
                _ => Some(id),
            };
            track_first(c, first, &roots);
        }
        return put_value(c, to, v);
    }
    let (f, _) = fragment(cx);
    within(c, *owner, || native(f))?;
    track_first(c, host_of(cx).first_child(f, false), &roots);
    put_in(cx, to, f, None)
}

fn put_value<'g>(c: Core<'g>, to: Node, v: V<'g>) -> R<'g, ()> {
    match node_id(v) {
        Some(id) => put_in(c.cx, to, id, None),
        None => {
            c.cx.call_named(node(c.cx, to), "appendChild", &[v])
                .map(drop)
        }
    }
}

/// The element of a description at the end of `to`.
pub fn append_vnode<'g>(c: Core<'g>, o: &'g Obj<'g>, to: Node) -> Option<R<'g, ()>> {
    let v = match vnode_of(c, o) {
        Ok(v) => v?,
        Err(t) => return Some(Err(t)),
    };
    Some(build(c, v).and_then(|el| put_value(c, to, el)))
}

/// Whether an object stands for nodes of its own.
pub fn renders<'g>(c: Core<'g>, o: &'g Obj<'g>) -> R<'g, bool> {
    Ok(is_adoptable(c, o)? || (o.func().is_none() && vnode_of(c, o)?.is_some()))
}
