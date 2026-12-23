//! Editing of the document itself, in an element with `contenteditable`. Every change
//! goes through a few steps that can be taken back and that scripts are told of.

use super::flow::{self, Flow, Kind};
use super::undo::{snap, Join, Snap, What};
use super::{index_of, length, sel, Edit, Editor};
use crate::events::{Change, UserEvent, UserKind};
use blitz_dom::live::Place;
use blitz_dom::{ns, Attribute, BaseDocument, CopyStyleGetters, LocalName, NodeId, QualName};

/// One step, which can be taken back.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Fix {
    Insert {
        node: NodeId,
        parent: NodeId,
        next: Option<NodeId>,
    },
    Remove {
        node: NodeId,
        parent: NodeId,
        next: Option<NodeId>,
    },
    /// Units of a text.
    Text {
        node: NodeId,
        offset: usize,
        old: String,
        new: String,
    },
    Attribute {
        node: NodeId,
        name: String,
        old: Option<String>,
        new: Option<String>,
    },
}

impl Fix {
    pub fn node(&self) -> Option<NodeId> {
        match self {
            Self::Insert { node, .. } | Self::Remove { node, .. } => Some(*node),
            _ => None,
        }
    }
}

/// An edit that is going on in an editor.
pub(crate) struct Rich<'r, 'e> {
    pub ed: &'r mut Editor<'e>,
    pub host: NodeId,
    fixes: Vec<Fix>,
    changes: Vec<Change>,
    /// What is typed goes exactly where the caret is: into an element made for it.
    pub exact: bool,
    /// See `ranges`.
    pub(super) todo: Vec<(NodeId, bool)>,
}

fn html_name(tag: &str) -> QualName {
    QualName::new(None, ns!(html), LocalName::from(tag))
}

pub(crate) fn tag(doc: &BaseDocument, node: NodeId) -> &str {
    doc.get_node(node).and_then(|n| n.element_data()).map_or("", |e| &*e.name.local)
}

fn is_text(doc: &BaseDocument, node: NodeId) -> bool {
    crate::dom::is_text(doc, node)
}

fn data(doc: &BaseDocument, node: NodeId) -> String {
    doc.get_node(node).and_then(|n| n.text_data()).map(|t| t.content.clone()).unwrap_or_default()
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

fn cut(text: &str, from: usize, to: usize) -> &str {
    &text[super::words::byte_of(text, from)..super::words::byte_of(text, to)]
}

/// Elements whose tag alone says that they hold lines, also before they are laid out.
fn block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "address" | "article" | "aside" | "blockquote" | "body" | "center" | "dd" | "details" | "dialog" | "dir" | "div" | "dl"
            | "dt" | "fieldset" | "figcaption" | "figure" | "footer" | "form" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
            | "header" | "hgroup" | "hr" | "li" | "main" | "menu" | "nav" | "ol" | "p" | "pre" | "section" | "summary"
            | "table" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr" | "ul"
    )
}

pub(crate) fn is_block(doc: &BaseDocument, node: NodeId) -> bool {
    let styled = doc.get_node(node).is_some_and(|n| n.primary_styles().is_some());
    if styled {
        flow::is_block(doc, node) || matches!(tag(doc, node), "td" | "th" | "caption")
    } else {
        block_tag(tag(doc, node))
    }
}

/// The nearest element around a node that holds lines, up to the editor.
pub(crate) fn block_of(doc: &BaseDocument, node: NodeId, host: NodeId) -> NodeId {
    let mut at = node;
    loop {
        if at == host || is_block(doc, at) {
            return at;
        }
        match doc.get_node(at).and_then(|n| n.parent) {
            Some(parent) => at = parent,
            None => return host,
        }
    }
}

fn child_at(doc: &BaseDocument, place: Place) -> Option<NodeId> {
    let n = doc.get_node(place.node)?;
    n.is_element().then(|| n.children.get(place.offset).copied()).flatten()
}

/// Whether nothing of an element can be seen: no text, image or the like.
pub(crate) fn is_empty(doc: &BaseDocument, node: NodeId) -> bool {
    let Some(n) = doc.get_node(node) else { return true };
    if let Some(t) = n.text_data() {
        return t.content.is_empty();
    }
    if !n.is_element() {
        return true;
    }
    if tag(doc, node) == "br" || flow::is_object(doc, node) {
        return false;
    }
    n.children.iter().all(|c| is_empty(doc, *c))
}

/// A block that has only white space and nothing to keep it open.
fn collapsed(doc: &BaseDocument, node: NodeId) -> bool {
    let Some(n) = doc.get_node(node) else { return true };
    if let Some(t) = n.text_data() {
        return t.content.chars().all(|c| matches!(c, ' ' | '\n' | '\t' | '\r'));
    }
    if !n.is_element() {
        return true;
    }
    if tag(doc, node) == "br" || flow::is_object(doc, node) {
        return false;
    }
    n.children.iter().all(|c| collapsed(doc, *c))
}

impl<'r, 'e> Rich<'r, 'e> {
    pub fn new(ed: &'r mut Editor<'e>, host: NodeId) -> Self {
        Self {
            ed,
            host,
            fixes: Vec::new(),
            changes: Vec::new(),
            exact: false,
            todo: Vec::new(),
        }
    }

    pub fn doc(&self) -> &BaseDocument {
        self.ed.doc
    }

    // The steps.

    pub fn element(&mut self, tag: &str) -> NodeId {
        self.ed.doc.mutate().create_element(html_name(tag), Vec::new())
    }

    pub fn text_node(&mut self, text: &str) -> NodeId {
        self.ed.doc.mutate().create_text_node(text)
    }

    /// The same element without its children. A block keeps its id, as in Chromium.
    pub fn shell(&mut self, node: NodeId) -> NodeId {
        let block = is_block(self.doc(), node);
        let el = self.doc().get_node(node).and_then(|n| n.element_data());
        let (name, attrs) = match el {
            Some(el) => {
                let keep = el.attrs().iter().filter(|a| block || &*a.name.local != "id");
                let attrs: Vec<Attribute> = keep.cloned().collect();
                (el.name.clone(), attrs)
            }
            None => (html_name("div"), Vec::new()),
        };
        self.ed.doc.mutate().create_element(name, attrs)
    }

    fn change(&mut self, node: NodeId, parent: NodeId, come: bool) {
        let kids = self.doc().get_node(parent).map(|p| p.children.to_vec()).unwrap_or_default();
        let at = kids.iter().position(|c| *c == node);
        let previous = at.and_then(|i| i.checked_sub(1)).and_then(|i| kids.get(i)).copied();
        let next = at.and_then(|i| kids.get(i + 1)).copied();
        self.changes.push(if come {
            Change::Insert { node, parent, previous, next }
        } else {
            Change::Remove { node, parent, previous, next }
        });
    }

    fn put(&mut self, node: NodeId, parent: NodeId, next: Option<NodeId>) {
        let next = next.filter(|n| self.doc().get_node(*n).is_some_and(|n| n.parent == Some(parent)));
        {
            let mut m = self.ed.doc.mutate();
            match next {
                Some(next) => m.insert_nodes_before(next, &[node]),
                None => m.append_children(parent, &[node]),
            }
        }
        self.change(node, parent, true);
    }

    fn take(&mut self, node: NodeId, parent: NodeId) {
        self.change(node, parent, false);
        self.ed.doc.mutate().remove_node(node);
    }

    /// Puts a node into another, before one of its children or at the end. It leaves
    /// where it is.
    pub fn insert(&mut self, node: NodeId, parent: NodeId, next: Option<NodeId>) {
        // Places in a node that moves go with it.
        let mut with = Vec::new();
        if self.doc().get_node(node).is_some_and(|n| n.parent.is_some()) {
            if let Some(living) = self.doc().living() {
                with = living.places.all().filter(|(_, p)| self.doc().is_inside(p.node, node)).collect();
            }
            self.remove(node);
        }
        self.put(node, parent, next);
        for (at, place) in with {
            self.ed.doc.living_mut().places.set(at, place);
        }
        self.fixes.push(Fix::Insert { node, parent, next });
    }

    pub fn remove(&mut self, node: NodeId) {
        let Some(parent) = self.doc().get_node(node).and_then(|n| n.parent) else {
            return;
        };
        let next = self.next_of(node);
        self.take(node, parent);
        self.fixes.push(Fix::Remove { node, parent, next });
    }

    fn write(&mut self, node: NodeId, offset: usize, old: &str, new: &str) {
        let whole = data(self.doc(), node);
        self.ed.doc.mutate().replace_text(node, offset, units(old), new);
        self.changes.push(Change::Text {
            node,
            offset,
            old: old.to_owned(),
            new: new.to_owned(),
            whole,
        });
    }

    /// Replaces units of a text.
    pub fn text(&mut self, node: NodeId, offset: usize, count: usize, new: &str) {
        let old = cut(&data(self.doc(), node), offset, offset + count).to_owned();
        if old == new {
            return;
        }
        self.write(node, offset, &old, new);
        self.fixes.push(Fix::Text {
            node,
            offset,
            old,
            new: new.to_owned(),
        });
    }

    fn write_attribute(&mut self, node: NodeId, name: &str, value: Option<&str>) {
        let old = crate::dom::attribute(self.doc(), node, name);
        match value {
            Some(v) => crate::dom::set_attribute(self.ed.doc, node, name, v),
            None => crate::dom::remove_attribute(self.ed.doc, node, name),
        }
        self.changes.push(Change::Attribute {
            node,
            name: name.to_owned(),
            old,
            new: value.map(str::to_owned),
        });
    }

    pub fn attribute(&mut self, node: NodeId, name: &str, value: Option<&str>) {
        let old = crate::dom::attribute(self.doc(), node, name);
        if old.as_deref() == value {
            return;
        }
        self.write_attribute(node, name, value);
        self.fixes.push(Fix::Attribute {
            node,
            name: name.to_owned(),
            old,
            new: value.map(str::to_owned),
        });
    }

    /// Does a step again. What a script did meanwhile may be in the way: then the step is
    /// left out.
    pub fn redo(&mut self, fix: &Fix) {
        self.repeat(fix, true);
    }

    pub fn undo(&mut self, fix: &Fix) {
        self.repeat(fix, false);
    }

    fn repeat(&mut self, fix: &Fix, forward: bool) {
        let has = |doc: &BaseDocument, node: NodeId| doc.get_node(node).is_some();
        match fix {
            Fix::Insert { node, parent, next } | Fix::Remove { node, parent, next } => {
                if !has(self.doc(), *node) || !has(self.doc(), *parent) {
                    return;
                }
                let inside = self.doc().get_node(*node).is_some_and(|n| n.parent == Some(*parent));
                let comes = matches!(fix, Fix::Insert { .. }) == forward;
                if comes && !inside && !self.doc().is_inside(*parent, *node) {
                    if self.doc().get_node(*node).is_some_and(|n| n.parent.is_some()) {
                        return;
                    }
                    self.put(*node, *parent, *next);
                } else if !comes && inside {
                    self.take(*node, *parent);
                }
            }
            Fix::Text { node, offset, old, new } => {
                let (from, to) = if forward { (old, new) } else { (new, old) };
                if has(self.doc(), *node) {
                    let now = data(self.doc(), *node);
                    if cut(&now, *offset, *offset + units(from)) == from {
                        self.write(*node, *offset, from, to);
                    }
                }
            }
            Fix::Attribute { node, name, old, new } => {
                if has(self.doc(), *node) {
                    let to = if forward { new } else { old };
                    self.write_attribute(*node, name, to.as_deref());
                }
            }
        }
    }

    /// What was done so far, for a history that somebody else keeps.
    pub fn take_fixes(mut self) -> Vec<Fix> {
        self.told();
        std::mem::take(&mut self.fixes)
    }

    /// Tells the scripts what changed so far.
    pub fn told(&mut self) {
        let changes = std::mem::take(&mut self.changes);
        if !changes.is_empty() {
            self.ed.tell(&UserEvent {
                target: self.host,
                name: "",
                bubbles: false,
                cancelable: false,
                kind: UserKind::Changes(&changes),
            });
        }
    }

    /// Ends the edit: it can be undone, and `input` tells of it.
    pub fn done(mut self, caret: Option<Place>, before: Snap, edit: Option<&Edit<'_>>, join: Join) -> bool {
        let changed = !self.fixes.is_empty();
        if let Some(caret) = caret.filter(|p| self.doc().get_node(p.node).is_some()) {
            let caret = Place {
                offset: caret.offset.min(length(self.doc(), caret.node)),
                ..caret
            };
            sel::set(self.ed.doc, caret, caret);
        }
        let (host, fixes) = (self.host, std::mem::take(&mut self.fixes));
        // The history keeps the nodes that went, so it comes first.
        if changed {
            self.ed.note(What::Rich(host, fixes), before, join);
        }
        self.told();
        self.ed.flush();
        if let Some((flow, _, f)) = sel::positions(self.ed.doc) {
            self.ed.scroll_to_caret(&flow, f);
        }
        if let Some(edit) = edit {
            self.ed.input(host, edit);
        }
        self.ed.redraw();
        changed
    }

    /// Does a change after which what was selected is selected again.
    pub fn keep_places<R>(&mut self, change: impl FnOnce(&mut Self) -> R) -> R {
        let kept = sel::selection(self.doc());
        let out = change(self);
        if let Some((a, f)) = kept {
            let there = |p: Place| crate::dom::connected(self.doc(), p.node) && p.offset <= length(self.doc(), p.node);
            if there(a) && there(f) {
                sel::set(self.ed.doc, a, f);
            }
        }
        out
    }

    /// Puts a text next to another one into that.
    pub fn merge_texts(&mut self, gone: NodeId, into: NodeId, after: bool) {
        let text = data(self.doc(), gone);
        let len = length(self.doc(), into);
        let mark = sel::selection(self.doc());
        self.text(into, if after { len } else { 0 }, 0, &text);
        let by = if after { len } else { 0 };
        let own = if after { 0 } else { units(&text) };
        let moved = |p: Place| match p.node {
            n if n == gone => Place { node: into, offset: p.offset + by },
            n if n == into => Place { node: into, offset: p.offset + own },
            _ => p,
        };
        self.remove(gone);
        if let Some((a, f)) = mark {
            let there = |p: Place| self.doc().get_node(p.node).is_some();
            let (a, f) = (moved(a), moved(f));
            if there(a) && there(f) && (a.node == into || f.node == into) {
                let now = sel::selection(self.doc()).unwrap_or((a, f));
                let a = if a.node == into { a } else { now.0 };
                let f = if f.node == into { f } else { now.1 };
                sel::set(self.ed.doc, a, f);
            }
        }
    }

    // Looking around.

    pub fn next_of(&self, node: NodeId) -> Option<NodeId> {
        let parent = self.doc().get_node(node)?.parent?;
        let kids = &self.doc().get_node(parent)?.children;
        kids.get(kids.iter().position(|c| *c == node)? + 1).copied()
    }

    pub fn previous_of(&self, node: NodeId) -> Option<NodeId> {
        let parent = self.doc().get_node(node)?.parent?;
        let kids = &self.doc().get_node(parent)?.children;
        kids.get(kids.iter().position(|c| *c == node)?.checked_sub(1)?).copied()
    }

    pub fn parent_of(&self, node: NodeId) -> Option<NodeId> {
        self.doc().get_node(node)?.parent
    }

    pub fn kids(&self, node: NodeId) -> Vec<NodeId> {
        crate::dom::children(self.doc(), node)
    }

    /// The place before a node.
    pub fn front(&self, node: NodeId) -> Place {
        Place {
            node: self.parent_of(node).unwrap_or(self.host),
            offset: index_of(self.doc(), node),
        }
    }

    // Larger steps.

    /// Makes a place one between two children, by cutting the text it is in. The result is
    /// its parent and the child after it.
    pub fn split_text(&mut self, place: Place) -> (NodeId, Option<NodeId>) {
        if !is_text(self.doc(), place.node) {
            return (place.node, child_at(self.doc(), place));
        }
        let parent = self.parent_of(place.node).unwrap_or(self.host);
        let whole = data(self.doc(), place.node);
        let len = units(&whole);
        if place.offset == 0 {
            return (parent, Some(place.node));
        }
        if place.offset >= len {
            return (parent, self.next_of(place.node));
        }
        // The new node is the first part, so that the old one stays with what follows.
        let front = cut(&whole, 0, place.offset).to_owned();
        let node = self.text_node(&front);
        self.insert(node, parent, Some(place.node));
        self.text(place.node, 0, place.offset, "");
        (parent, Some(place.node))
    }

    /// `splitText`: the first part stays in the node. The result is the other one.
    pub fn split_after(&mut self, at: Place, next: Option<NodeId>) -> NodeId {
        let whole = data(self.doc(), at.node);
        let len = units(&whole);
        let node = self.text_node(cut(&whole, at.offset, len));
        let parent = self.parent_of(at.node).unwrap_or(self.host);
        self.insert(node, parent, next);
        self.split_places(at, node, parent);
        self.text(at.node, at.offset, len - at.offset, "");
        node
    }

    /// Places in the part of a text that became another node go with it.
    fn split_places(&mut self, at: Place, node: NodeId, parent: NodeId) {
        let index = index_of(self.doc(), at.node);
        self.ed.doc.living_mut().places.split((at.node, at.offset), node, (parent, index + 1));
    }

    /// Cuts every element between a place and `top` in two. The result is the child of
    /// `top` after the cut.
    pub fn split_to(&mut self, place: Place, top: NodeId) -> Option<NodeId> {
        let (mut parent, mut next) = self.split_text(place);
        while parent != top {
            let up = self.parent_of(parent)?;
            let after = self.next_of(parent);
            let first = self.kids(parent).first().copied();
            if next.is_none() {
                next = after;
            } else if next == first {
                next = Some(parent);
            } else {
                let rest = self.shell(parent);
                let kids = self.kids(parent);
                let from = kids.iter().position(|c| Some(*c) == next).unwrap_or(kids.len());
                self.insert(rest, up, after);
                for kid in &kids[from..] {
                    self.insert(*kid, rest, None);
                }
                next = Some(rest);
            }
            parent = up;
        }
        next
    }

    /// Removes elements that nothing is left in, up to a block.
    fn prune(&mut self, mut node: NodeId) {
        while node != self.host && !is_block(self.doc(), node) && is_empty(self.doc(), node) {
            let Some(parent) = self.parent_of(node) else { return };
            self.remove(node);
            node = parent;
        }
    }

    /// Keeps a block without text open.
    pub fn keep_open(&mut self, block: NodeId) {
        if collapsed(self.doc(), block) && self.doc().get_node(block).is_some() {
            for kid in self.kids(block) {
                if is_text(self.doc(), kid) || is_empty(self.doc(), kid) {
                    self.remove(kid);
                }
            }
            let br = self.element("br");
            self.insert(br, block, None);
        }
    }

    /// Removes what is between two places, and joins the blocks they are in. The result is
    /// where the caret is then.
    pub fn delete(&mut self, from: Place, to: Place) -> Place {
        let first = block_of(self.doc(), from.node, self.host);
        let last = block_of(self.doc(), to.node, self.host);
        // The element that starts lines may be the child after the place.
        if from.node == to.node && is_text(self.doc(), from.node) {
            self.text(from.node, from.offset, to.offset - from.offset, "");
            let parent = self.parent_of(from.node).unwrap_or(self.host);
            let caret = if data(self.doc(), from.node).is_empty() {
                let place = self.front(from.node);
                self.remove(from.node);
                let (up, at) = (place.node, place);
                let place = self.leave_empty(up, at);
                let _ = parent;
                place
            } else {
                self.settle_spaces(from)
            };
            let caret = self.caret_in(first, caret);
            return self.into_text(caret);
        }
        let (start, _) = (from, to);
        // Marks that stay where they are while nodes go.
        let mark = self.mark(start);
        let mut gone = Vec::new();
        self.collect(self.host, from, to, &mut gone);
        if is_text(self.doc(), to.node) && to.node != from.node {
            self.text(to.node, 0, to.offset, "");
        }
        if is_text(self.doc(), from.node) {
            let len = length(self.doc(), from.node);
            self.text(from.node, from.offset, len - from.offset, "");
        }
        for node in gone {
            self.remove(node);
        }
        // What is left of the ends without text.
        let mut ends = Vec::new();
        for end in [from.node, to.node] {
            if self.doc().get_node(end).is_some() && crate::dom::connected(self.doc(), end) && is_text(self.doc(), end) && data(self.doc(), end).is_empty() {
                let up = self.parent_of(end);
                self.remove(end);
                ends.extend(up);
            } else {
                ends.push(end);
            }
        }
        for end in ends {
            if crate::dom::connected(self.doc(), end) {
                self.prune(end);
            }
        }
        let mut caret = self.unmark(mark);
        if first != last && crate::dom::connected(self.doc(), last) && crate::dom::connected(self.doc(), first) && !self.doc().is_inside(first, last) {
            self.join(first, last);
            caret = self.clamp(caret);
        }
        let caret = self.settle_spaces(caret);
        let caret = self.caret_in(first, caret);
        self.into_text(caret)
    }

    fn clamp(&self, place: Place) -> Place {
        Place {
            offset: place.offset.min(length(self.doc(), place.node)),
            ..place
        }
    }

    pub fn mark(&mut self, place: Place) -> usize {
        self.ed.doc.living_mut().places.add(place)
    }

    pub fn unmark(&mut self, mark: usize) -> Place {
        let places = &mut self.ed.doc.living_mut().places;
        let place = places.get(mark);
        places.remove(mark);
        place.unwrap_or(Place { node: self.host, offset: 0 })
    }

    /// After a node went: takes the elements away that are empty now.
    fn leave_empty(&mut self, parent: NodeId, at: Place) -> Place {
        let mark = self.mark(at);
        self.prune(parent);
        self.unmark(mark)
    }

    /// Whole nodes between two places, not those the ends are in.
    fn collect(&self, node: NodeId, from: Place, to: Place, out: &mut Vec<NodeId>) {
        use std::cmp::Ordering::{Greater, Less};
        for (i, kid) in self.kids(node).into_iter().enumerate() {
            let front = Place { node, offset: i };
            let after = Place { node, offset: i + 1 };
            if sel::compare(self.doc(), front, to) != Less || sel::compare(self.doc(), after, from) != Greater {
                continue;
            }
            let whole = sel::compare(self.doc(), front, from) != Less && sel::compare(self.doc(), after, to) != Greater;
            if whole {
                out.push(kid);
            } else {
                self.collect(kid, from, to, out);
            }
        }
    }

    /// Moves the lines of a block to the end of another and removes what is left of it.
    fn join(&mut self, first: NodeId, last: NodeId) {
        if matches!(tag(self.doc(), last), "td" | "th" | "caption") {
            return;
        }
        // A line without anything only goes.
        if collapsed_line(self.doc(), last) {
            self.take_away(last, first);
            return;
        }
        // The break that kept the first block open.
        let kids = self.kids(first);
        if let Some(end) = kids.last().filter(|k| tag(self.doc(), **k) == "br") {
            self.remove(*end);
        }
        // Blocks in the last one stay where they are.
        let moved: Vec<NodeId> = self.kids(last).into_iter().take_while(|k| !is_block(self.doc(), *k)).collect();
        // In the first block it goes before the first block in it.
        let after = if self.doc().is_inside(last, first) { self.top_in(last, first) } else { None };
        for node in moved {
            self.insert(node, first, after);
        }
        self.take_away(last, first);
    }

    /// Removes a block and what it leaves empty around it, but not `keep`.
    fn take_away(&mut self, block: NodeId, keep: NodeId) {
        for br in self.kids(block) {
            if tag(self.doc(), br) == "br" {
                self.remove(br);
            }
        }
        let first = keep;
        let mut node = block;
        while node != self.host && node != first && self.kids(node).iter().all(|k| collapsed(self.doc(), *k)) {
            let Some(parent) = self.parent_of(node) else { break };
            self.remove(node);
            if !is_block(self.doc(), parent) && !is_empty(self.doc(), parent) {
                break;
            }
            node = parent;
        }
    }

    /// The child of `top` that a node is in.
    fn top_in(&self, node: NodeId, top: NodeId) -> Option<NodeId> {
        let mut at = node;
        while let Some(parent) = self.parent_of(at) {
            if parent == top {
                return Some(at);
            }
            at = parent;
        }
        None
    }

    /// Where the caret is in a block that may have become empty.
    fn caret_in(&mut self, block: NodeId, caret: Place) -> Place {
        if crate::dom::connected(self.doc(), block) && collapsed(self.doc(), block) && block != self.host {
            self.keep_open(block);
            return Place { node: block, offset: 0 };
        }
        if block == self.host && collapsed(self.doc(), block) {
            for kid in self.kids(block) {
                self.remove(kid);
            }
            let br = self.element("br");
            self.insert(br, block, None);
            return Place { node: block, offset: 0 };
        }
        caret
    }

    /// Whether white space at a node is shown as it is.
    pub fn keeps_space(&self, node: NodeId) -> bool {
        let mut at = Some(node);
        while let Some(id) = at {
            let Some(n) = self.doc().get_node(id) else { return false };
            if let Some(style) = n.primary_styles() {
                use style::computed_values::white_space_collapse::T;
                return !matches!(style.clone_white_space_collapse(), T::Collapse | T::PreserveBreaks);
            }
            at = n.parent;
        }
        false
    }

    /// The character beside a place in its block; `None` at the edge of a line.
    fn beside(&self, place: Place, after: bool) -> Option<char> {
        let block = block_of(self.doc(), place.node, self.host);
        if is_text(self.doc(), place.node) {
            let text = data(self.doc(), place.node);
            let at = super::words::byte_of(&text, place.offset);
            let c = if after { text[at..].chars().next() } else { text[..at].chars().next_back() };
            if c.is_some() {
                return c;
            }
            let i = index_of(self.doc(), place.node);
            return self.beyond(self.parent_of(place.node)?, i + usize::from(after), after, block);
        }
        self.beyond(place.node, place.offset, after, block)
    }

    fn beyond(&self, parent: NodeId, at: usize, after: bool, block: NodeId) -> Option<char> {
        let kids = self.kids(parent);
        let rest: Vec<NodeId> = if after {
            kids.get(at..)?.to_vec()
        } else {
            kids.get(..at)?.iter().rev().copied().collect()
        };
        for kid in rest {
            if is_text(self.doc(), kid) {
                let text = data(self.doc(), kid);
                let c = if after { text.chars().next() } else { text.chars().next_back() };
                if c.is_some() {
                    return c;
                }
            } else if tag(self.doc(), kid) == "br" || is_block(self.doc(), kid) {
                return None;
            } else if flow::is_object(self.doc(), kid) {
                return Some(flow::BOX);
            } else if self.doc().get_node(kid).is_some_and(|n| n.is_element()) {
                let n = self.kids(kid).len();
                let found = self.beyond(kid, if after { 0 } else { n }, after, kid);
                if found.is_some() || !is_empty(self.doc(), kid) {
                    return found;
                }
            }
        }
        if parent == block {
            return None;
        }
        let i = index_of(self.doc(), parent);
        self.beyond(self.parent_of(parent)?, i + usize::from(after), after, block)
    }

    /// Spaces that would not be seen become ones that are: at the edge of a line and next
    /// to each other. The rest become plain ones.
    fn settle_spaces(&mut self, caret: Place) -> Place {
        if !is_text(self.doc(), caret.node) {
            // The text before or after it may end in a space.
            for (kid, end) in [(caret.offset.checked_sub(1), true), (Some(caret.offset), false)] {
                let kid = kid.and_then(|i| self.kids(caret.node).get(i).copied());
                if let Some(kid) = kid.filter(|k| is_text(self.doc(), *k)) {
                    let offset = if end { length(self.doc(), kid) } else { 0 };
                    self.settle_spaces(Place { node: kid, offset });
                }
            }
            return caret;
        }
        if self.keeps_space(caret.node) {
            return caret;
        }
        let text: Vec<char> = data(self.doc(), caret.node).chars().collect();
        let space = |c: char| matches!(c, ' ' | '\n' | '\t' | '\u{a0}');
        let at = {
            let whole = data(self.doc(), caret.node);
            whole[..super::words::byte_of(&whole, caret.offset)].chars().count()
        };
        let from = text[..at].iter().rposition(|c| !space(*c)).map_or(0, |i| i + 1);
        let to = text[at..].iter().position(|c| !space(*c)).map_or(text.len(), |i| at + i);
        if from == to {
            return caret;
        }
        let offset = |chars: usize| text[..chars].iter().map(|c| c.len_utf16()).sum::<usize>();
        let left = self.beside(Place { node: caret.node, offset: offset(from) }, false);
        let right = self.beside(Place { node: caret.node, offset: offset(to) }, true);
        // Plain spaces next to each other are one on the screen.
        let (mut seen, mut before_caret, mut run) = (0usize, 0usize, false);
        for (i, c) in text.iter().enumerate().take(to).skip(from) {
            let plain = *c != '\u{a0}';
            if i == at {
                before_caret = seen;
                run = false;
            }
            if !(plain && run) {
                seen += 1;
            }
            run = plain;
        }
        if at == to {
            before_caret = seen;
        }
        let mut new = String::new();
        for i in 0..seen {
            let edge = i == 0 && left.is_none() || i + 1 == seen && right.is_none();
            // The last one is plain, so that the line can break there.
            new.push(if edge || i + 1 < seen { '\u{a0}' } else { ' ' });
        }
        let caret = Place {
            offset: offset(from) + before_caret,
            ..caret
        };
        self.text(caret.node, offset(from), to - from, &new);
        caret
    }

    /// Puts text at a place. Its line breaks are characters here.
    pub fn insert_text(&mut self, place: Place, new: &str) -> Place {
        let filler = self.filler_after(place);
        let place = if filler.is_some() {
            self.before_filler(place)
        } else if std::mem::take(&mut self.exact) {
            place
        } else {
            self.typing_place(place)
        };
        let caret = if is_text(self.doc(), place.node) {
            self.text(place.node, place.offset, 0, new);
            Place {
                node: place.node,
                offset: place.offset + units(new),
            }
        } else {
            let node = self.text_node(new);
            let next = child_at(self.doc(), place);
            self.insert(node, place.node, next);
            Place {
                node,
                offset: units(new),
            }
        };
        if let Some(br) = filler {
            self.remove(br);
        }
        if new.contains([' ', '\u{a0}']) || self.touches_space(caret, new) {
            let start = Place {
                node: caret.node,
                offset: caret.offset - units(new),
            };
            let moved = self.settle_spaces(start).offset as isize - start.offset as isize;
            let caret = Place {
                offset: caret.offset.saturating_add_signed(moved),
                ..caret
            };
            return self.settle_spaces(caret);
        }
        caret
    }

    fn touches_space(&self, caret: Place, new: &str) -> bool {
        let start = Place {
            node: caret.node,
            offset: caret.offset - units(new),
        };
        let space = |c: Option<char>| matches!(c, Some(' ' | '\u{a0}'));
        space(self.beside(start, false)) || space(self.beside(caret, true))
    }

    /// The place of a caret that is at a filler which will go.
    fn before_filler(&self, place: Place) -> Place {
        if is_text(self.doc(), place.node) && data(self.doc(), place.node) == "\n" {
            return self.front(place.node);
        }
        place
    }

    /// Where typed text goes: to the end of the text before the caret, with the look of
    /// that, but not into a link that ends there.
    fn typing_place(&self, place: Place) -> Place {
        let block = block_of(self.doc(), place.node, self.host);
        let mut found = place;
        let at_front = !is_text(self.doc(), place.node) || place.offset == 0;
        if at_front {
            found = self.text_before(place, block).unwrap_or_else(|| self.into_text(place));
        }
        if !is_text(self.doc(), found.node) || found.offset < length(self.doc(), found.node) {
            return found;
        }
        let mut link = Some(found.node);
        let mut last = true;
        while let Some(id) = link.filter(|id| *id != self.host) {
            if flow::is_link(self.doc(), id) {
                let place = self.front(id);
                let after = Place {
                    offset: place.offset + 1,
                    ..place
                };
                let next = child_at(self.doc(), after).filter(|n| is_text(self.doc(), *n));
                return next.map_or(after, |node| Place { node, offset: 0 });
            }
            last &= self.next_of(id).is_none();
            if !last {
                break;
            }
            link = self.parent_of(id);
        }
        found
    }

    /// The end of the text right before a place in a block.
    fn text_before(&self, place: Place, block: NodeId) -> Option<Place> {
        let (mut node, mut at) = (place.node, place.offset);
        if is_text(self.doc(), node) {
            at = index_of(self.doc(), node);
            node = self.parent_of(node)?;
        }
        loop {
            for kid in self.kids(node).get(..at)?.iter().rev() {
                if is_block(self.doc(), *kid) || tag(self.doc(), *kid) == "br" || super::edit_attribute(self.doc(), *kid) == Some(false) {
                    return None;
                }
                if let Some(t) = self.last_text(*kid).filter(|t| !data(self.doc(), *t).is_empty()) {
                    return Some(Place {
                        node: t,
                        offset: length(self.doc(), t),
                    });
                }
                if !is_empty(self.doc(), *kid) {
                    return None;
                }
            }
            if node == block {
                return None;
            }
            at = index_of(self.doc(), node);
            node = self.parent_of(node)?;
        }
    }

    /// The text a place is next to, when there is one.
    fn into_text(&self, place: Place) -> Place {
        if is_text(self.doc(), place.node) {
            return place;
        }
        let kids = self.kids(place.node);
        let before = place.offset.checked_sub(1).and_then(|i| kids.get(i).copied());
        if let Some(t) = before.filter(|k| is_text(self.doc(), *k)) {
            return Place {
                node: t,
                offset: length(self.doc(), t),
            };
        }
        if let Some(t) = kids.get(place.offset).filter(|k| is_text(self.doc(), **k)) {
            return Place { node: *t, offset: 0 };
        }
        place
    }

    /// A break after a place that only keeps the block open.
    fn filler_after(&self, place: Place) -> Option<NodeId> {
        let (parent, at) = if is_text(self.doc(), place.node) {
            if place.offset < length(self.doc(), place.node) && data(self.doc(), place.node) != "\n" {
                return None;
            }
            (self.parent_of(place.node)?, index_of(self.doc(), place.node) + 1)
        } else {
            (place.node, place.offset)
        };
        let kids = self.kids(parent);
        // A line break of plain text at the very end does the same.
        if is_text(self.doc(), place.node) && place.offset == 0 && data(self.doc(), place.node) == "\n" && kids.len() == at {
            return Some(place.node);
        }
        let br = *kids.get(at)?;
        if tag(self.doc(), br) != "br" {
            return None;
        }
        let next = kids.get(at + 1);
        let starts = |k: Option<&NodeId>| k.is_none_or(|k| tag(self.doc(), *k) == "br" || is_block(self.doc(), *k));
        let alone = if is_text(self.doc(), place.node) {
            is_empty(self.doc(), place.node) && starts(at.checked_sub(2).and_then(|i| kids.get(i)))
        } else {
            starts(at.checked_sub(1).and_then(|i| kids.get(i)))
        };
        let last = next.is_none_or(|n| is_block(self.doc(), *n));
        // A break after text ends a line of its own only when more follows.
        (last && alone).then_some(br)
    }

    /// Starts a new paragraph at a place. The result is where the caret is then.
    pub fn split_paragraph(&mut self, place: Place) -> Place {
        let block = block_of(self.doc(), place.node, self.host);
        let name = tag(self.doc(), block).to_owned();
        if block == self.host || matches!(name.as_str(), "td" | "th" | "caption") {
            return self.split_in_host(place, block);
        }
        if name == "pre" {
            return self.insert_break(place);
        }
        let at_end = self.at_end(place, block);
        if name == "li" && collapsed_line(self.doc(), block) {
            return self.leave_list(block);
        }
        if self.at_start(place, block) && !at_end {
            // The empty line comes before, and the text stays in its element.
            let above = self.shell(block);
            let up = self.parent_of(block).unwrap_or(self.host);
            self.insert(above, up, Some(block));
            let br = self.element("br");
            self.insert(br, above, None);
            return place;
        }
        let heading = matches!(name.as_str(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6");
        let up = self.parent_of(block).unwrap_or(self.host);
        let after = self.next_of(block);
        let new = if at_end && heading { self.element("div") } else { self.shell(block) };
        self.insert(new, up, after);
        if at_end {
            let br = self.element("br");
            self.insert(br, new, None);
            return Place { node: new, offset: 0 };
        }
        let mut next = self.split_to(place, block);
        while let Some(node) = next {
            next = self.next_of(node);
            self.insert(node, new, None);
        }
        self.trim_edges(block, new);
        self.keep_open(block);
        self.keep_open(new);
        self.first_place(new)
    }

    /// Spaces at the end of one block and the start of the next stay seen.
    fn trim_edges(&mut self, before: NodeId, after: NodeId) {
        if let Some(t) = self.last_text(before) {
            let offset = length(self.doc(), t);
            self.settle_spaces(Place { node: t, offset });
        }
        if let Some(t) = self.first_text(after) {
            self.settle_spaces(Place { node: t, offset: 0 });
        }
    }

    pub fn first_text(&self, node: NodeId) -> Option<NodeId> {
        if is_text(self.doc(), node) {
            return Some(node);
        }
        self.kids(node).into_iter().find_map(|k| self.first_text(k))
    }

    pub fn last_text(&self, node: NodeId) -> Option<NodeId> {
        if is_text(self.doc(), node) {
            return Some(node);
        }
        self.kids(node).into_iter().rev().find_map(|k| self.last_text(k))
    }

    /// The first place in a block for the caret.
    pub fn first_place(&self, block: NodeId) -> Place {
        let mut node = block;
        loop {
            let Some(first) = self.kids(node).first().copied() else {
                return Place { node, offset: 0 };
            };
            if is_text(self.doc(), first) {
                return Place { node: first, offset: 0 };
            }
            if tag(self.doc(), first) == "br" || flow::is_object(self.doc(), first) {
                return Place { node, offset: 0 };
            }
            node = first;
        }
    }

    fn at_end(&self, place: Place, block: NodeId) -> bool {
        self.nothing_beside(place, block, true)
    }

    fn at_start(&self, place: Place, block: NodeId) -> bool {
        self.nothing_beside(place, block, false)
    }

    /// Whether nothing is between a place and an edge of its block but a break that keeps
    /// it open.
    fn nothing_beside(&self, place: Place, block: NodeId, after: bool) -> bool {
        let (mut node, mut at) = (place.node, place.offset);
        if is_text(self.doc(), node) {
            let text = data(self.doc(), node);
            let i = super::words::byte_of(&text, at);
            let rest = if after { &text[i..] } else { &text[..i] };
            if !rest.is_empty() {
                return false;
            }
            at = index_of(self.doc(), node) + usize::from(after);
            node = self.parent_of(node).unwrap_or(block);
        }
        loop {
            let kids = self.kids(node);
            let rest = if after { &kids[at.min(kids.len())..] } else { &kids[..at.min(kids.len())] };
            let seen: Vec<_> = rest.iter().filter(|k| !is_empty(self.doc(), **k)).collect();
            let only_break = after && seen.len() == 1 && tag(self.doc(), *seen[0]) == "br";
            if !seen.is_empty() && !only_break {
                return false;
            }
            if node == block {
                return true;
            }
            at = index_of(self.doc(), node) + usize::from(after);
            match self.parent_of(node) {
                Some(up) => node = up,
                None => return true,
            }
        }
    }

    /// The lines directly in the editor: what comes after the place goes into a block.
    fn split_in_host(&mut self, place: Place, host: NodeId) -> Place {
        let next = self.split_to(place, host);
        // The line ends at the next block or break.
        let mut line = Vec::new();
        let mut at = next;
        let mut end = None;
        while let Some(node) = at {
            if is_block(self.doc(), node) {
                break;
            }
            if tag(self.doc(), node) == "br" {
                end = Some(node);
                break;
            }
            line.push(node);
            at = self.next_of(node);
        }
        let new = self.element("div");
        self.insert(new, host, next);
        for node in &line {
            self.insert(*node, new, None);
        }
        if let Some(br) = end {
            self.remove(br);
        }
        // Nothing before it: the first line is an empty block too.
        let first = self.kids(host).first().copied() == Some(new);
        if first {
            let above = self.element("div");
            self.insert(above, host, Some(new));
            self.keep_open(above);
        }
        let before = self.previous_of(new);
        self.keep_open(new);
        if let Some(t) = before.and_then(|b| self.last_text(b)) {
            let offset = length(self.doc(), t);
            self.settle_spaces(Place { node: t, offset });
        }
        if let Some(t) = self.first_text(new) {
            self.settle_spaces(Place { node: t, offset: 0 });
        }
        self.first_place(new)
    }

    /// An empty item of a list becomes a line after it.
    pub fn leave_list(&mut self, item: NodeId) -> Place {
        let Some(list) = self.parent_of(item) else {
            return Place { node: item, offset: 0 };
        };
        let Some(up) = self.parent_of(list) else {
            return Place { node: item, offset: 0 };
        };
        let outer = tag(self.doc(), up) == "li" || matches!(tag(self.doc(), up), "ul" | "ol");
        let line = self.element(if outer { "li" } else { "div" });
        let after = self.next_of(list);
        // What follows it is a list of its own.
        let mut rest = self.next_of(item);
        let below = if rest.is_some_and(|_| self.kids(list).iter().any(|k| *k != item)) && self.previous_of(item).is_some() {
            let below = self.shell(list);
            self.attribute(below, "id", None);
            self.insert(below, up, after);
            while let Some(node) = rest {
                rest = self.next_of(node);
                self.insert(node, below, None);
            }
            Some(below)
        } else {
            after
        };
        let first = self.previous_of(item).is_none();
        let at = if first { Some(list) } else { below };
        let (into, at) = if tag(self.doc(), up) == "li" {
            (self.parent_of(up).unwrap_or(up), self.next_of(up))
        } else {
            (up, at)
        };
        self.insert(line, into, at);
        for kid in self.kids(item) {
            self.insert(kid, line, None);
        }
        self.remove(item);
        if self.kids(list).iter().all(|k| collapsed(self.doc(), *k)) {
            self.remove(list);
        }
        self.keep_open(line);
        self.first_place(line)
    }

    /// Puts a line break at a place.
    pub fn insert_break(&mut self, place: Place) -> Place {
        let block = block_of(self.doc(), place.node, self.host);
        if super::plain_only(self.doc(), self.host) {
            let last = self.at_end(place, block);
            let filler = self.filler_after(place);
            let (parent, next) = self.split_text(place);
            let line = self.text_node("\n");
            self.insert(line, parent, next);
            if last && filler.is_none() {
                // A break at the end shows only when another follows.
                let filler = self.text_node("\n");
                self.insert(filler, parent, next);
            }
            return match self.next_of(line).filter(|n| is_text(self.doc(), *n)) {
                Some(t) => Place { node: t, offset: 0 },
                None => Place {
                    node: line,
                    offset: 1,
                },
            };
        }
        let last = self.at_end(place, block) && self.filler_or_break(place).is_none();
        let (parent, next) = self.split_text(place);
        let br = self.element("br");
        self.insert(br, parent, next);
        if last {
            // A break at the end shows only when another follows.
            let filler = self.element("br");
            self.insert(filler, parent, next);
        }
        for t in [self.previous_of(br), self.next_of(br)].into_iter().flatten() {
            if is_text(self.doc(), t) {
                let offset = if Some(t) == self.next_of(br) { 0 } else { length(self.doc(), t) };
                self.settle_spaces(Place { node: t, offset });
            }
        }
        match self.next_of(br).filter(|n| is_text(self.doc(), *n)) {
            Some(t) => Place { node: t, offset: 0 },
            None => Place {
                node: parent,
                offset: index_of(self.doc(), br) + 1,
            },
        }
    }

    fn filler_or_break(&self, place: Place) -> Option<NodeId> {
        let (parent, at) = if is_text(self.doc(), place.node) {
            (self.parent_of(place.node)?, index_of(self.doc(), place.node) + 1)
        } else {
            (place.node, place.offset)
        };
        let kid = *self.kids(parent).get(at)?;
        (tag(self.doc(), kid) == "br").then_some(kid)
    }

    /// Takes an element away and leaves its children.
    pub fn unwrap(&mut self, node: NodeId) {
        let Some(parent) = self.parent_of(node) else { return };
        for kid in self.kids(node) {
            self.insert(kid, parent, Some(node));
        }
        self.remove(node);
    }
}

pub(crate) fn collapsed_line(doc: &BaseDocument, block: NodeId) -> bool {
    let Some(n) = doc.get_node(block) else { return true };
    n.children.iter().all(|k| tag(doc, *k) == "br" || collapsed(doc, *k)) && n.children.iter().filter(|k| tag(doc, **k) == "br").count() <= 1
}

fn inner_element(doc: &BaseDocument, node: NodeId) -> NodeId {
    let n = doc.get_node(node);
    n.filter(|n| !n.is_element()).and_then(|n| n.parent).unwrap_or(node)
}

/// The places around what is between two positions: as near to it as can be.
pub(crate) fn around(doc: &BaseDocument, flow: &Flow, from: usize, to: usize) -> Option<(Place, Place)> {
    let gap = |i: usize| flow.chars.get(i).is_none_or(|c| matches!(c.kind, Kind::Gap | Kind::Cell));
    let a = flow.place(doc, from, gap(from))?;
    let b = flow.block_front(doc, to).filter(|_| from + 1 == to);
    let b = match b {
        Some(b) => b,
        None => flow.place(doc, to, !gap(to.wrapping_sub(1)))?,
    };
    Some((a, b))
}

impl Editor<'_> {
    /// Replaces what is selected in an editor, with the events of that.
    pub(crate) fn edit_rich(
        &mut self,
        host: NodeId,
        range: Option<(usize, usize)>,
        edit: &Edit<'_>,
        join: Join,
        change: impl FnOnce(&mut Rich<'_, '_>, Place) -> Place,
    ) -> bool {
        self.flush();
        let Some((flow, a, f)) = sel::positions(self.doc) else {
            return false;
        };
        let (from, to) = range.unwrap_or((a.min(f), a.max(f)));
        let before = snap(self.doc);
        let raw = sel::ordered(self.doc);
        let ends = if from == to {
            raw.filter(|_| range.is_none()).map(|(p, _)| (p, p)).or_else(|| around(self.doc, &flow, from, to))
        } else {
            around(self.doc, &flow, from, to)
        };
        let Some(ends) = ends else { return false };
        let ranges = [ends];
        let told = Edit { ranges: &ranges, ..*edit };
        let moves = self.doc.tree().moves();
        let at = if edit.inner { inner_element(self.doc, ends.0.node) } else { host };
        if !self.before_input(at, &told) {
            return false;
        }
        let mut ends = ends;
        if self.doc.tree().moves() != moves || self.doc.needs_resolve() {
            // A listener changed the page: what is selected now counts.
            self.flush();
            let Some((flow, a, f)) = sel::positions(self.doc) else {
                return false;
            };
            if range.is_none() || !crate::dom::connected(self.doc, ends.0.node) || !crate::dom::connected(self.doc, ends.1.node) {
                match around(self.doc, &flow, a.min(f), a.max(f)) {
                    Some(now) => ends = now,
                    None => return false,
                }
            }
        }
        let mut rich = Rich::new(self, host);
        let mut at = ends.0;
        if from != to {
            at = rich.delete(ends.0, ends.1);
        }
        let caret = change(&mut rich, at);
        rich.done(Some(caret), before, Some(edit), join);
        true
    }
}
