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

/// The object of a node, when a script has met it and gave it properties.
pub(crate) fn marked<'g>(cx: Cx<'g>, id: NodeId) -> Option<&'g Obj<'g>> {
    let o = dom(cx).wrappers.borrow().get(&id).copied()?;
    (!o.is_bare()).then_some(o)
}

/// Writes the data of a text node.
pub(crate) fn put_text(cx: Cx<'_>, id: NodeId, text: &str) {
    put_data(cx, id, text);
}

/// Puts a node, or what a fragment holds, into the tree.
pub(crate) fn put_in<'g>(
    cx: Cx<'g>,
    parent: NodeId,
    id: NodeId,
    before: Option<NodeId>,
) -> R<'g, ()> {
    before_insert(cx, parent, id, before)?;
    if observed(cx) || host(cx).insert(parent, id, before) != inserted::DONE {
        // With an observer to tell, or for its error.
        return insert_validated(cx, parent, id, node(cx, id), before).map(drop);
    }
    loads::look(cx);
    Ok(())
}

/// Takes a node out of its tree.
pub(crate) fn take_out(cx: Cx<'_>, id: NodeId) {
    detach(cx, id);
}

pub(crate) fn fragment<'g>(cx: Cx<'g>) -> (NodeId, V<'g>) {
    let id = host(cx).create_fragment();
    (id, new_node(cx, id))
}

/// What ends with a node.
pub(crate) fn ties<'g>(cx: Cx<'g>) -> &'g RefCell<FastMap<NodeId, Vec<Cleanup<'g>>>> {
    &dom(cx).ties
}

/// The comments around the regions of direct code.
pub(crate) fn marks<'g>(cx: Cx<'g>) -> &'g RefCell<Nodes> {
    &dom(cx).marks
}

pub(crate) fn create_html<'g>(cx: Cx<'g>, name: &str) -> V<'g> {
    create(cx, HTML, name)
}

/// Writes one property of an inline style.
pub(crate) fn write_style(cx: Cx<'_>, id: NodeId, name: &str, value: &str) {
    put_style(cx, id, name, value);
}

/// Every write of an attribute, so that observers hear it.
pub(crate) fn write_attribute(cx: Cx<'_>, id: NodeId, name: &str, value: Option<&str>) {
    put_attribute(cx, id, name, value);
}
