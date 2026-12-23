//! The places Krate's compiler marks in the HTML it emits, found once per
//! page: elements with `data-k="k:ID"`, comment pairs `<!--k:ID-->` ...
//! `<!--/k:ID-->`, and `template[data-kc=ID]`.

use blitz_dom::{local_name, BaseDocument, NodeData, NodeId};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerKind {
    /// An element with `data-k`.
    Element = 0,
    /// A comment pair; the node is the opening comment.
    Range = 1,
    /// A `template` with `data-kc`.
    Template = 2,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    pub kind: MarkerKind,
    pub id: String,
    pub node: NodeId,
}

#[derive(Default)]
pub struct Markers {
    elements: HashMap<String, NodeId>,
    /// Opening and closing comment.
    ranges: HashMap<String, (NodeId, NodeId)>,
    templates: HashMap<String, NodeId>,
    /// In document order.
    list: Vec<Marker>,
}

impl Markers {
    pub fn build(doc: &BaseDocument) -> Self {
        let mut this = Self::default();
        let mut open: HashMap<String, NodeId> = HashMap::new();
        this.walk(doc, doc.root_node().id, &mut open);
        this
    }

    /// Indexes the markers of a subtree that was inserted after the page
    /// was loaded.
    pub fn add_subtree(&mut self, doc: &BaseDocument, root: NodeId) {
        let mut open: HashMap<String, NodeId> = HashMap::new();
        self.walk(doc, root, &mut open);
    }

    fn walk(&mut self, doc: &BaseDocument, id: NodeId, open: &mut HashMap<String, NodeId>) {
        let Some(node) = doc.get_node(id) else {
            return;
        };
        match &node.data {
            NodeData::Comment { contents } => {
                if let Some(key) = contents.strip_prefix("/k:") {
                    if let Some(start) = open.remove(key) {
                        self.ranges.insert(key.to_string(), (start, id));
                        self.list.push(Marker {
                            kind: MarkerKind::Range,
                            id: key.to_string(),
                            node: start,
                        });
                    }
                } else if let Some(key) = contents.strip_prefix("k:") {
                    open.insert(key.to_string(), id);
                }
            }
            NodeData::Element(el) => {
                if let Some(value) = el.attrs().iter().find(|a| &*a.name.local == "data-k") {
                    for token in value.value.split_ascii_whitespace() {
                        let key = token.strip_prefix("k:").unwrap_or(token);
                        self.elements.insert(key.to_string(), id);
                        self.list.push(Marker {
                            kind: MarkerKind::Element,
                            id: key.to_string(),
                            node: id,
                        });
                    }
                }
                if el.name.local == local_name!("template") {
                    if let Some(key) = el.attrs().iter().find(|a| &*a.name.local == "data-kc") {
                        self.templates.insert(key.value.to_string(), id);
                        self.list.push(Marker {
                            kind: MarkerKind::Template,
                            id: key.value.to_string(),
                            node: id,
                        });
                    }
                }
            }
            _ => {}
        }
        for &child in &node.children {
            self.walk(doc, child, open);
        }
    }

    pub fn find(&self, kind: MarkerKind, id: &str) -> Option<NodeId> {
        let id = id.strip_prefix("k:").unwrap_or(id);
        match kind {
            MarkerKind::Element => self.elements.get(id).copied(),
            MarkerKind::Range => self.ranges.get(id).map(|r| r.0),
            MarkerKind::Template => self.templates.get(id).copied(),
        }
    }

    /// The closing comment of the range that `start` opens.
    pub fn range_end(&self, start: NodeId) -> Option<NodeId> {
        self.ranges.values().find(|r| r.0 == start).map(|r| r.1)
    }

    pub fn list(&self) -> &[Marker] {
        &self.list
    }

    /// Forgets markers whose node is gone.
    pub fn prune(&mut self, doc: &BaseDocument) {
        let alive = |id: &NodeId| doc.get_node(*id).is_some_and(|n| n.flags.is_in_document());
        self.elements.retain(|_, n| alive(n));
        self.templates.retain(|_, n| alive(n));
        self.ranges.retain(|_, (a, b)| alive(a) && alive(b));
        let (elements, ranges, templates) = (&self.elements, &self.ranges, &self.templates);
        self.list.retain(|m| match m.kind {
            MarkerKind::Element => elements.get(&m.id) == Some(&m.node),
            MarkerKind::Range => ranges.get(&m.id).is_some_and(|r| r.0 == m.node),
            MarkerKind::Template => templates.get(&m.id) == Some(&m.node),
        });
    }
}
