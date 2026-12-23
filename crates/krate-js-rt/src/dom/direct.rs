//! What direct code (`crate::direct`) uses of the DOM.

use super::*;

/// The type of the event whose listeners run.
pub(crate) fn current_event(cx: Cx<'_>) -> Option<Atom> {
    match cx.dom.get()?.event.get() {
        V::Obj(Obj {
            kind: Kind::Host(HostKind::Event(e)),
            ..
        }) => Some(e.kind.get()),
        _ => None,
    }
}

pub(crate) fn event_data<'g>(v: V<'g>) -> Option<&'g EventData<'g>> {
    match v {
        V::Obj(Obj {
            kind: Kind::Host(HostKind::Event(e)),
            ..
        }) => Some(e),
        _ => None,
    }
}

impl<'g> EventData<'g> {
    pub(crate) fn target(&self) -> V<'g> {
        self.target.get()
    }
}

pub(crate) fn host_of<'g>(cx: Cx<'g>) -> &'g dyn Host {
    host(cx)
}

pub(crate) fn node_id(v: V<'_>) -> Option<NodeId> {
    match v {
        V::Obj(Obj {
            kind: Kind::Host(HostKind::Node(id)),
            ..
        }) => Some(*id),
        _ => None,
    }
}

/// The object of a node, when a script has met it.
pub(crate) fn wrapper<'g>(cx: Cx<'g>, id: NodeId) -> Option<&'g Obj<'g>> {
    dom(cx).wrappers.borrow().get(&id).copied()
}

/// The same, when it has properties of its own.
pub(crate) fn marked<'g>(cx: Cx<'g>, id: NodeId) -> Option<&'g Obj<'g>> {
    let o = dom(cx).wrappers.borrow().get(&id).copied()?;
    (!o.slots.is_empty()).then_some(o)
}

/// Writes the data of a text node.
pub(crate) fn put_text(cx: Cx<'_>, id: NodeId, text: &str) {
    put_data(cx, id, text);
}
