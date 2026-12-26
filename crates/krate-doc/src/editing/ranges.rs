//! What a `Range` of a script does to the document, and `Selection.deleteFromDocument`.

use super::rich::Rich;
use super::{index_of, length, sel, Editor};
use blitz_dom::live::Place;
use blitz_dom::{BaseDocument, NodeId};
use std::cmp::Ordering::{Greater, Less};

fn is_data(doc: &BaseDocument, node: NodeId) -> bool {
    doc.get_node(node).is_some_and(|n| !n.is_element() && n.text_data().is_some()) || crate::dom::comment(doc, node).is_some()
}

/// The nearest node both places are in.
pub fn common(doc: &BaseDocument, a: Place, b: Place) -> NodeId {
    let mut at = a.node;
    while !doc.is_inside(b.node, at) {
        match doc.get_node(at).and_then(|n| n.parent) {
            Some(up) => at = up,
            None => break,
        }
    }
    at
}

/// `Range.toString`: the texts as they are in the source.
pub fn text(doc: &BaseDocument, a: Place, b: Place) -> String {
    fn walk(doc: &BaseDocument, node: NodeId, a: Place, b: Place, out: &mut String) {
        let Some(n) = doc.get_node(node) else { return };
        if let Some(t) = n.text_data() {
            let from = if a.node == node { a.offset } else { 0 };
            let to = if b.node == node { b.offset } else { usize::MAX };
            let text = &t.content;
            out.push_str(&text[super::words::byte_of(text, from)..super::words::byte_of(text, to.max(from))]);
            return;
        }
        for (i, kid) in n.children.iter().enumerate() {
            let front = Place { node, offset: i };
            let after = Place { node, offset: i + 1 };
            if sel::compare(doc, front, b) == Less && sel::compare(doc, after, a) == Greater {
                walk(doc, *kid, a, b, out);
            }
        }
    }
    let mut out = String::new();
    walk(doc, common(doc, a, b), a, b, &mut out);
    out
}

/// What to do with the parts of a range.
#[derive(Clone, Copy, PartialEq)]
enum Do {
    Delete,
    Move,
    Copy,
}

impl Rich<'_, '_> {
    /// Goes through the children of `node` that are in a range. What is moved or copied
    /// goes to `into`.
    fn part(&mut self, node: NodeId, a: Place, b: Place, into: Option<NodeId>, what: Do) {
        for (i, kid) in self.kids(node).into_iter().enumerate().collect::<Vec<_>>() {
            let front = Place { node, offset: i };
            let after = Place { node, offset: i + 1 };
            if sel::compare(self.doc(), front, b) != Less || sel::compare(self.doc(), after, a) != Greater {
                continue;
            }
            let whole = sel::compare(self.doc(), front, a) != Less && sel::compare(self.doc(), after, b) != Greater;
            self.todo.push((kid, whole));
        }
        let todo = std::mem::take(&mut self.todo);
        for (kid, whole) in todo {
            match (whole, what) {
                (true, Do::Delete) => self.remove(kid),
                (true, Do::Move) => {
                    if let Some(into) = into {
                        self.insert(kid, into, None);
                    }
                }
                (true, Do::Copy) => {
                    if let Some(into) = into {
                        let copy = self.ed.doc.mutate().deep_clone_node(kid);
                        self.insert(copy, into, None);
                    }
                }
                (false, _) if is_data(self.doc(), kid) => self.piece(kid, a, b, into, what),
                (false, _) => {
                    let shell = into.map(|into| {
                        let shell = self.ed.doc.mutate().deep_clone_node(kid);
                        for inner in self.kids(shell) {
                            self.ed.doc.mutate().remove_and_drop_node(inner);
                        }
                        self.insert(shell, into, None);
                        shell
                    });
                    self.part(kid, a, b, shell, what);
                }
            }
        }
    }

    /// A part of one text.
    fn piece(&mut self, node: NodeId, a: Place, b: Place, into: Option<NodeId>, what: Do) {
        let from = if a.node == node { a.offset } else { 0 };
        let to = if b.node == node { b.offset } else { length(self.doc(), node) };
        if let Some(into) = into {
            let copy = self.ed.doc.mutate().deep_clone_node(node);
            let len = length(self.doc(), copy);
            self.insert(copy, into, None);
            self.text(copy, to, len - to, "");
            self.text(copy, 0, from, "");
        }
        if what != Do::Copy {
            self.text(node, from, to - from, "");
        }
    }

    fn range(&mut self, a: Place, b: Place, into: Option<NodeId>, what: Do) -> Place {
        if a == b {
            return a;
        }
        if a.node == b.node && is_data(self.doc(), a.node) {
            self.piece(a.node, a, b, into, what);
            return a;
        }
        // Where the range is when its parts are gone.
        let after = if self.doc().is_inside(b.node, a.node) {
            a
        } else {
            let mut top = a.node;
            while let Some(up) = self.parent_of(top) {
                if self.doc().is_inside(b.node, up) {
                    break;
                }
                top = up;
            }
            Place {
                node: self.parent_of(top).unwrap_or(top),
                offset: index_of(self.doc(), top) + 1,
            }
        };
        let common = common(self.doc(), a, b);
        self.part(common, a, b, into, what);
        after
    }
}

impl Editor<'_> {
    fn on_range(&mut self, a: Place, b: Place, into: Option<NodeId>, what: Do) -> Place {
        let host = common(self.doc, a, b);
        let mut rich = Rich::new(self, host);
        let at = rich.range(a, b, into, what);
        rich.told();
        at
    }

    /// `deleteContents`. The result is where the range is afterwards.
    pub fn range_delete(&mut self, a: Place, b: Place) -> Place {
        self.on_range(a, b, None, Do::Delete)
    }

    /// `extractContents` into a fragment.
    pub fn range_extract(&mut self, a: Place, b: Place, into: NodeId) -> Place {
        self.on_range(a, b, Some(into), Do::Move)
    }

    /// `cloneContents` into a fragment.
    pub fn range_clone(&mut self, a: Place, b: Place, into: NodeId) {
        self.on_range(a, b, Some(into), Do::Copy);
    }

    /// Where a node that is inserted at a place goes: its parent and the child after it.
    /// It cuts the text there.
    pub fn range_cut(&mut self, at: Place) -> (NodeId, Option<NodeId>) {
        if !is_data(self.doc, at.node) {
            let kids = crate::dom::children(self.doc, at.node);
            return (at.node, kids.get(at.offset).copied());
        }
        let parent = self.doc.get_node(at.node).and_then(|n| n.parent).unwrap_or(at.node);
        // As `splitText` does: the new node is the second part.
        let whole = crate::dom::children(self.doc, parent);
        let next = whole.iter().position(|k| *k == at.node).and_then(|i| whole.get(i + 1)).copied();
        let mut rich = Rich::new(self, parent);
        let node = rich.split_after(at, next);
        rich.told();
        (parent, Some(node))
    }

    pub fn delete_selection_of_page(&mut self) -> bool {
        let Some((a, b)) = sel::ordered(self.doc) else {
            return false;
        };
        if a == b {
            return false;
        }
        let at = self.range_delete(a, b);
        sel::set(self.doc, at, at);
        true
    }
}

/// The rectangles of a range in the viewport: each text on each of its lines, as high as
/// its font, and the elements that are whole in it.
pub fn rects(doc: &mut BaseDocument, a: Place, b: Place, out: &mut Vec<[f64; 4]>) {
    let mut parts = Vec::new();
    walk_rects(doc, common(doc, a, b), a, b, &mut parts);
    for part in parts {
        match part {
            Piece::Box(r) => out.push(r),
            Piece::Text(node, from, to) => {
                let Some(scope) = sel::scope_of(doc, node) else { continue };
                let flow = sel::flow(doc, scope);
                let place = |offset| flow.position(doc, Place { node, offset });
                if let (Some(from), Some(to)) = (place(from), place(to)) {
                    text_rects(doc, &flow, from, to, out);
                }
            }
        }
    }
}

enum Piece {
    Box([f64; 4]),
    Text(NodeId, usize, usize),
}

fn walk_rects(doc: &BaseDocument, node: NodeId, a: Place, b: Place, out: &mut Vec<Piece>) {
    let Some(n) = doc.get_node(node) else { return };
    if n.text_data().is_some() {
        let from = if a.node == node { a.offset } else { 0 };
        let to = if b.node == node { b.offset } else { length(doc, node) };
        out.push(Piece::Text(node, from, to));
        return;
    }
    for (i, kid) in n.children.iter().enumerate() {
        let front = Place { node, offset: i };
        let after = Place { node, offset: i + 1 };
        if sel::compare(doc, front, b) != Less || sel::compare(doc, after, a) != Greater {
            continue;
        }
        let whole = sel::compare(doc, front, a) != Less && sel::compare(doc, after, b) != Greater;
        if whole && doc.get_node(*kid).is_some_and(|k| k.is_element()) && !super::flow::hidden(doc, *kid) {
            if let Some(r) = doc.get_client_bounding_rect(*kid) {
                out.push(Piece::Box([r.x, r.y, r.width, r.height]));
            }
        }
        walk_rects(doc, *kid, a, b, out);
    }
}

/// The parts of a text on its lines, as high as the font.
fn text_rects(doc: &BaseDocument, flow: &super::flow::Flow, from: usize, to: usize, out: &mut Vec<[f64; 4]>) {
    if from == to {
        let laid = flow.laid(from, from > 0);
        let Some((root, byte, up)) = laid else { return };
        let Some(rect) = super::flow::caret_rect(doc, (root, byte, up), 0.0) else {
            return;
        };
        out.push(font_box(
            doc,
            flow,
            root,
            from.saturating_sub(usize::from(up)),
            rect,
        ));
        return;
    }
    for (root, a, b) in flow.laid_parts(from, to) {
        for rect in super::flow::boxes(doc, root, a, b) {
            out.push(font_box(doc, flow, root, from, rect));
        }
    }
}

/// Centre the font on the physical block axis of the line.
fn font_box(
    doc: &BaseDocument,
    flow: &super::flow::Flow,
    root: NodeId,
    at: usize,
    mut rect: [f64; 4],
) -> [f64; 4] {
    let Some(node) = doc.get_node(root) else {
        return rect;
    };
    let mode = node.writing_mode();
    let axis = usize::from(!mode.is_vertical());
    let extent = rect[axis + 2];
    let tall = flow.font_height(doc, at).unwrap_or(extent);
    let gap = (extent - tall) / 2.0;
    let reverse = mode.is_vertical()
        && !mode.contains(style::logical_geometry::WritingMode::WRITING_MODE_SIDEWAYS_LR);
    rect[axis] += if reverse { gap.ceil() } else { gap.floor() };
    rect[axis + 2] = tall;
    rect
}
