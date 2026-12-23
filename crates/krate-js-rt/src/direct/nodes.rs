//! `packages/runtime/src/dom.ts`: what is tied to a node, and ends with it.

use super::{Core, Var};
use crate::dom::direct::{host_of, node_id, wrapper};
use crate::dom::node;
use crate::object::{Kind, Obj};
use crate::rt::{Cx, Module, arg};
use crate::value::{HashKey, R, V};
use krate_logic_abi::Node;

fn tied<'g>(c: Core<'g>, of: &'g Obj<'g>) -> Option<&'g std::cell::RefCell<Vec<V<'g>>>> {
    let V::Obj(Obj {
        kind: Kind::Weak(t), ..
    }) = c.v(Var::Disposers)
    else {
        return None;
    };
    match t.borrow().get(&HashKey(V::Obj(of)))? {
        V::Obj(Obj {
            kind: Kind::Array(a),
            ..
        }) => Some(a),
        _ => None,
    }
}

/// Calls `dispose` when a node ends.
pub fn tie<'g>(c: Core<'g>, to: V<'g>, dispose: V<'g>) {
    let V::Obj(o) = to else { return };
    if let Some(a) = tied(c, o) {
        a.borrow_mut().push(dispose);
        return;
    }
    if let V::Obj(Obj {
        kind: Kind::Weak(t), ..
    }) = c.v(Var::Disposers)
    {
        let list = c.cx.array(vec![dispose]);
        t.borrow_mut().insert(HashKey(to), list);
    }
}

/// `krateTrackNode`, `trackEffect`.
pub fn track<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    tie(Core::new(cx, m), arg(args, 0), arg(args, 1));
    Ok(V::Undef)
}

/// Whether anything is tied to a node.
pub fn has_ties(c: Core<'_>, id: Node) -> bool {
    let o = wrapper(c.cx, id);
    o.and_then(|o| tied(c, o)).is_some_and(|a| !a.borrow().is_empty())
}

/// Ends what is tied to a node and to those in it. Only nodes a script has
/// met have an object, and only those can have something.
pub fn end<'g>(c: Core<'g>, id: Node) -> R<'g, ()> {
    if let Some(a) = wrapper(c.cx, id).and_then(|o| tied(c, o)) {
        let mut i = 0;
        while let Some(f) = {
            let f = a.borrow().get(i).copied();
            f
        } {
            i += 1;
            c.cx.call(f, V::Undef, &[])?;
        }
        a.borrow_mut().clear();
    }
    let host = host_of(c.cx);
    if !matches!(host.node_type(id), 1 | 9 | 11) {
        return Ok(());
    }
    let mut i = 0;
    while let Some(child) = host.child_at(id, i, false) {
        end(c, child)?;
        i += 1;
    }
    Ok(())
}

/// `disposeNode`.
pub fn dispose<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if let Some(id) = node_id(arg(args, 0)) {
        end(Core::new(cx, m), id)?;
    }
    Ok(V::Undef)
}

/// The nodes between two markers, without making objects for them.
pub fn end_between<'g>(c: Core<'g>, start: Node, stop: Node) -> R<'g, ()> {
    let host = host_of(c.cx);
    let mut at = host.next_sibling(start, false);
    while let Some(id) = at.filter(|id| *id != stop) {
        end(c, id)?;
        at = host.next_sibling(id, false);
    }
    Ok(())
}

/// The object of a node, for compiled code.
pub fn object(cx: Cx<'_>, id: Option<Node>) -> V<'_> {
    id.map_or(V::Null, |id| node(cx, id))
}
