//! What a host does to a page after it was loaded: the operations of the
//! renderer, by node. A node is an element, a text node, or the
//! opening comment of a marker range (`<!--k:ID-->`), which stands for the
//! nodes up to its closing comment.

use crate::events::{Event, ListenerId, Listeners};
use crate::markers::{MarkerKind, Markers};
use crate::Doc;
use blitz_dom::{
    local_name, ns, BaseDocument, NodeData, NodeId, QualName, ScrollBehavior, ScrollLogicalPosition,
};
use stylo_dom::ElementState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClassMode {
    Remove = 0,
    Add = 1,
    Toggle = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeMode {
    /// The new nodes replace what the range holds.
    Replace = 0,
    /// The new nodes go after what the range holds.
    Append = 1,
    /// The new nodes go before what the range holds.
    Prepend = 2,
}

impl Doc {
    /// The node of the document itself: the last stop of a bubbling event.
    pub fn document_node(&self) -> NodeId {
        self.doc.root_node().id
    }

    pub fn listeners(&self) -> &Listeners {
        &self.listeners
    }

    /// Registers a listener (see `Listeners::add`).
    pub fn add_listener(
        &mut self,
        node: NodeId,
        name: &str,
        capture: bool,
        callback: impl FnMut(&mut Event<'_>, &mut BaseDocument) + 'static,
    ) -> ListenerId {
        self.listeners.add(node, name, capture, callback)
    }

    pub fn remove_listener(&mut self, id: ListenerId) -> bool {
        self.listeners.remove(id)
    }

    /// The marker index, built when the page was loaded and kept up to date
    /// by the operations here.
    pub fn markers(&self) -> &Markers {
        &self.markers
    }

    /// Builds the marker index anew, after the document was changed
    /// without the operations here (by compiled page logic).
    pub fn reindex_markers(&mut self) {
        self.markers = Markers::build(&self.doc);
    }

    /// Dispatches the events the document queued (focus changes).
    pub fn flush_pending(&mut self) {
        self.flush_events();
    }

    pub fn find_marker(&self, kind: MarkerKind, id: &str) -> Option<NodeId> {
        self.markers.find(kind, id)
    }

    /// Whether a node exists and is part of the page.
    pub fn contains(&self, node: NodeId) -> bool {
        self.doc
            .get_node(node)
            .is_some_and(|n| n.flags.is_in_document() || n.id == self.doc.root_node().id)
    }

    /// The nodes a marker range holds: the siblings between its comments.
    fn range_nodes(&self, start: NodeId) -> Option<(NodeId, Vec<NodeId>, NodeId)> {
        let end = self.markers.range_end(start)?;
        let parent = self.doc.get_node(start)?.parent?;
        let children = &self.doc.get_node(parent)?.children;
        let a = children.iter().position(|c| *c == start)?;
        let b = children.iter().position(|c| *c == end)?;
        (a < b).then(|| (parent, children[a + 1..b].to_vec(), end))
    }

    /// The text inside an element or a marker range, or of a text node.
    pub fn text_content(&self, node: NodeId) -> String {
        if let Some((_, inside, _)) = self.range_nodes(node) {
            return inside
                .iter()
                .filter_map(|id| self.doc.get_node(*id))
                .map(|n| n.text_content())
                .collect();
        }
        self.doc
            .get_node(node)
            .map(|n| n.text_content())
            .unwrap_or_default()
    }

    /// Replaces what an element or a marker range holds with one text node,
    /// or sets the text of a text node.
    pub fn set_text_content(&mut self, node: NodeId, text: &str) {
        let Some(data) = self.doc.get_node(node).map(|n| &n.data) else {
            return;
        };
        match data {
            NodeData::Text(_) => self.doc.mutate().set_node_text(node, text),
            NodeData::Comment { .. } => {
                let Some((_, inside, end)) = self.range_nodes(node) else {
                    return;
                };
                // One text node in the range is the common case: no new node.
                if let [only] = inside[..] {
                    if self.doc.get_node(only).is_some_and(|n| n.is_text_node()) {
                        self.doc.mutate().set_node_text(only, text);
                        return;
                    }
                }
                self.drop_nodes(&inside);
                if !text.is_empty() {
                    let mut m = self.doc.mutate();
                    let new = m.create_text_node(text);
                    m.insert_nodes_before(end, &[new]);
                }
            }
            _ => {
                let children = self.doc.get_node(node).map(|n| n.children.to_vec());
                if let Some([only]) = children.as_deref() {
                    if self.doc.get_node(*only).is_some_and(|n| n.is_text_node()) {
                        self.doc.mutate().set_node_text(*only, text);
                        return;
                    }
                }
                self.drop_nodes(&children.unwrap_or_default());
                if !text.is_empty() {
                    let mut m = self.doc.mutate();
                    let new = m.create_text_node(text);
                    m.append_children(node, &[new]);
                }
            }
        }
    }

    pub fn attribute(&self, node: NodeId, name: &str) -> Option<String> {
        self.doc
            .get_node(node)?
            .element_data()?
            .attrs()
            .iter()
            .find(|a| &*a.name.local == name)
            .map(|a| a.value.to_string())
    }

    /// Adds, removes or toggles one class. Returns whether the element has
    /// the class afterwards.
    pub fn toggle_class(&mut self, node: NodeId, class: &str, mode: ClassMode) -> bool {
        let current = self.attribute(node, "class").unwrap_or_default();
        let has = current.split_ascii_whitespace().any(|c| c == class);
        let want = match mode {
            ClassMode::Remove => false,
            ClassMode::Add => true,
            ClassMode::Toggle => !has,
        };
        if want == has || self.doc.get_node(node).is_none_or(|n| !n.is_element()) {
            return has;
        }
        let next: Vec<&str> = if want {
            current
                .split_ascii_whitespace()
                .chain(std::iter::once(class))
                .collect()
        } else {
            current
                .split_ascii_whitespace()
                .filter(|c| *c != class)
                .collect()
        };
        self.set_attribute(node, "class", &next.join(" "));
        want
    }

    /// Sets one property of the element's inline style; an empty value
    /// removes it.
    pub fn set_style_property(&mut self, node: NodeId, name: &str, value: &str) {
        if self.doc.get_node(node).is_none_or(|n| !n.is_element()) {
            return;
        }
        if value.is_empty() {
            self.doc.mutate().remove_style_property(node, name);
        } else {
            self.doc.mutate().set_style_property(node, name, value);
        }
    }

    /// Parses `html` as the content of `parent` would be parsed and returns
    /// the nodes, not yet in the page.
    fn parse_fragment(&mut self, parent: NodeId, html: &str) -> (NodeId, Vec<NodeId>) {
        let name = self
            .doc
            .get_node(parent)
            .and_then(|n| n.element_data())
            .map(|el| el.name.clone())
            .unwrap_or_else(|| QualName::new(None, ns!(html), local_name!("div")));
        let mut m = self.doc.mutate();
        let holder = m.create_element(name, vec![]);
        m.set_inner_html(holder, html);
        let nodes = m.child_ids(holder).to_vec();
        (holder, nodes)
    }

    fn adopt(&mut self, holder: NodeId, nodes: &[NodeId]) {
        self.doc.mutate().remove_node_if_unparented(holder);
        for &id in nodes {
            self.markers.add_subtree(&self.doc, id);
        }
    }

    /// Inserts parsed HTML before a node. Returns the new nodes.
    pub fn insert_html_before(&mut self, anchor: NodeId, html: &str) -> Vec<NodeId> {
        let Some(parent) = self.doc.get_node(anchor).and_then(|n| n.parent) else {
            return Vec::new();
        };
        let (holder, nodes) = self.parse_fragment(parent, html);
        self.doc.mutate().insert_nodes_before(anchor, &nodes);
        self.adopt(holder, &nodes);
        nodes
    }

    /// Parses `html` and appends the nodes to `parent`. Returns the new
    /// children.
    pub fn append_html(&mut self, parent: NodeId, html: &str) -> Vec<NodeId> {
        if self.doc.get_node(parent).is_none() {
            return Vec::new();
        }
        let (holder, nodes) = self.parse_fragment(parent, html);
        self.doc.mutate().append_children(parent, &nodes);
        self.adopt(holder, &nodes);
        nodes
    }

    /// Inserts parsed HTML into the marker range that `start` opens.
    pub fn range_html(&mut self, start: NodeId, html: &str, mode: RangeMode) -> Vec<NodeId> {
        let Some((parent, inside, end)) = self.range_nodes(start) else {
            return Vec::new();
        };
        if mode == RangeMode::Replace {
            self.drop_nodes(&inside);
        }
        let anchor = match mode {
            RangeMode::Prepend => inside.first().copied().unwrap_or(end),
            _ => end,
        };
        let (holder, nodes) = self.parse_fragment(parent, html);
        self.doc.mutate().insert_nodes_before(anchor, &nodes);
        self.adopt(holder, &nodes);
        nodes
    }

    /// Removes a node, or empties the marker range that the node opens (the
    /// comments stay, so the range can be filled again).
    pub fn remove(&mut self, node: NodeId) {
        match self.range_nodes(node) {
            Some((_, inside, _)) => self.drop_nodes(&inside),
            None => self.drop_nodes(&[node]),
        }
    }

    fn drop_nodes(&mut self, nodes: &[NodeId]) {
        for &id in nodes {
            let mut stack = vec![id];
            while let Some(n) = stack.pop() {
                self.listeners.remove_node(n);
                if let Some(node) = self.doc.get_node(n) {
                    stack.extend(node.children.iter().copied());
                }
            }
            if self.doc.get_node(id).is_some() {
                self.doc.mutate().remove_and_drop_node(id);
            }
        }
        self.markers.prune(&self.doc);
    }

    /// The text of a text field, or the value of a select.
    pub fn value(&self, node: NodeId) -> Option<String> {
        let el = self.doc.get_node(node)?.element_data()?;
        if &*el.name.local == "select" {
            return Some(crate::select::value(&self.doc, node));
        }
        el.text_input_data()
            .map(|input| input.editor.raw_text().to_string())
    }

    /// Sets the text of a text field, as assigning `value` does.
    pub fn set_value(&mut self, node: NodeId, text: &str) {
        crate::dom::set_value(&mut self.doc, node, text);
    }

    pub fn checked(&self, node: NodeId) -> Option<bool> {
        self.doc
            .get_node(node)?
            .element_data()?
            .checkbox_input_checked()
    }

    /// Sets the checked state of a checkbox or radio input. Checking a
    /// radio button unchecks the others of its group.
    pub fn set_checked(&mut self, input: NodeId, checked: bool) {
        let Some(el) = self.doc.get_node(input).and_then(|n| n.element_data()) else {
            return;
        };
        let group = (checked && el.attr(local_name!("type")) == Some("radio"))
            .then(|| el.attr(local_name!("name")).map(str::to_string))
            .flatten();
        if let Some(name) = group {
            self.doc.toggle_radio(name, input);
            return;
        }
        self.doc
            .snapshot_node_and(input, ElementState::CHECKED, |node| {
                if let Some(el) = node.element_data_mut() {
                    el.set_checkbox_input_checked(checked);
                }
                node.mark_ancestors_dirty();
            });
    }

    /// Focuses an element as a script would: with a focus ring only where a
    /// pointer focus shows one too.
    pub fn focus(&mut self, node: NodeId) -> bool {
        let changed = self.doc.set_focus_to(node);
        if changed {
            self.flush_events();
        }
        if crate::editing::edit_attribute(&self.doc, node) == Some(true) {
            self.edit(|ed| ed.caret_into(node));
        }
        changed
    }

    pub fn blur(&mut self) {
        self.doc.clear_focus();
        self.flush_events();
    }

    /// Shows an element the way browsers do for a focus change: nothing
    /// when it is in view, else scroll containers as little as needed and
    /// the element centred in the viewport.
    pub fn scroll_into_view(&mut self, node: NodeId) {
        let (w, h) = (self.size.0 as f64, self.size.1 as f64);
        let inside = |r: &blitz_dom::BoundingRect| {
            r.x >= 0.0 && r.y >= 0.0 && r.x + r.width <= w && r.y + r.height <= h
        };
        if self
            .doc
            .get_client_bounding_rect(node)
            .is_some_and(|r| inside(&r))
        {
            return;
        }
        self.doc.scroll_into_view(
            node,
            ScrollBehavior::Instant,
            ScrollLogicalPosition::Nearest,
            ScrollLogicalPosition::Nearest,
        );
        let Some(r) = self.doc.get_client_bounding_rect(node) else {
            return;
        };
        let (sx, sy) = self.viewport_scroll();
        let x = if r.x >= 0.0 && r.x + r.width <= w {
            sx
        } else {
            sx + r.x + r.width / 2.0 - w / 2.0
        };
        let y = sy + r.y + r.height / 2.0 - h / 2.0;
        self.scroll_viewport_to(x, y);
    }

    /// The scroll offset of the viewport in CSS pixels.
    pub fn viewport_scroll(&self) -> (f64, f64) {
        let s = self.doc.viewport_scroll();
        (s.x, s.y)
    }

    /// Scrolls the viewport to an offset in CSS pixels, clamped to the page.
    pub fn scroll_viewport_to(&mut self, x: f64, y: f64) {
        let root = self.doc.root_element().id;
        self.doc.scroll_to(root, x, y, ScrollBehavior::Instant);
    }
}
