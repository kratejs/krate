//! `packages/runtime/src/dom.ts`: what is tied to a node, and ends with it.

use super::Core;
use super::signals::{Cleanup, run_cleanup};
use crate::dom::direct::{host_of, marks, node_id, put_in, take_out, ties};
use crate::dom::node;
use crate::rt::{Cx, Module, arg};
use crate::value::{R, V};
use krate_logic_abi::Node;

/// Ends `what` when a node ends.
pub fn tie<'g>(c: Core<'g>, to: Node, what: Cleanup<'g>) {
    ties(c.cx).borrow_mut().entry(to).or_default().push(what);
}

/// `krateTrackNode`, `trackEffect`.
pub fn track<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if let Some(id) = node_id(arg(args, 0)) {
        tie(Core::new(cx, m), id, Cleanup::Call(arg(args, 1)));
    }
    Ok(V::Undef)
}

/// `retrack`: what is tied to one node is tied to another.
pub fn retrack<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if let (Some(from), Some(to)) = (node_id(arg(args, 0)), node_id(arg(args, 1))) {
        let all = ties(cx).borrow_mut().remove(&from);
        for what in all.into_iter().flatten() {
            tie(Core::new(cx, m), to, what);
        }
    }
    Ok(V::Undef)
}

/// Whether anything is tied to a node.
pub fn has_ties(c: Core<'_>, id: Node) -> bool {
    ties(c.cx).borrow().contains_key(&id)
}

/// Ends what is tied to a node and to those in it.
pub fn end_node<'g>(c: Core<'g>, id: Node) -> R<'g, ()> {
    let mut i = 0;
    // One that runs may tie another.
    while let Some(what) = {
        let all = ties(c.cx).borrow();
        all.get(&id).and_then(|l| l.get(i).copied())
    } {
        i += 1;
        run_cleanup(c, what)?;
    }
    if i > 0 {
        ties(c.cx).borrow_mut().remove(&id);
    }
    let host = host_of(c.cx);
    if !matches!(host.node_type(id), 1 | 9 | 11) {
        return Ok(());
    }
    let mut i = 0;
    while let Some(child) = host.child_at(id, i, false) {
        end_node(c, child)?;
        i += 1;
    }
    Ok(())
}

/// `disposeNode`.
pub fn dispose<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if let Some(id) = node_id(arg(args, 0)) {
        end_node(Core::new(cx, m), id)?;
    }
    Ok(V::Undef)
}

/// The nodes between two markers, without making objects for them.
pub fn end_between<'g>(c: Core<'g>, start: Node, stop: Node) -> R<'g, ()> {
    let host = host_of(c.cx);
    let mut at = host.next_sibling(start, false);
    while let Some(id) = at.filter(|id| *id != stop) {
        end_node(c, id)?;
        at = host.next_sibling(id, false);
    }
    Ok(())
}

/// `dropStale`: markers of regions that a render around them left behind.
fn drop_stale<'g>(c: Core<'g>, cursor: V<'g>) -> R<'g, ()> {
    let cx = c.cx;
    let mark = V::Sym(cx.symbol_for("krate.client.marker".to_string()));
    let end = cx.get_named(cursor, "end")?;
    loop {
        let next = cx.get_named(cursor, "next")?;
        let Some(id) = node_id(next).filter(|_| !next.strict_eq(end)) else {
            return Ok(());
        };
        let host = host_of(cx);
        if host.node_type(id) != 8
            || !(marks(cx).borrow().contains(&id) || cx.index(next, mark)?.truthy())
        {
            return Ok(());
        }
        let after = host.next_sibling(id, false);
        cx.set_named(cursor, "next", object(cx, after))?;
        end_node(c, id)?;
        take_out(cx, id);
    }
}

pub fn stale<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    drop_stale(Core::new(cx, m), arg(args, 0)).map(|()| V::Undef)
}

/// The object of a node, for compiled code.
pub fn object(cx: Cx<'_>, id: Option<Node>) -> V<'_> {
    id.map_or(V::Null, |id| node(cx, id))
}
