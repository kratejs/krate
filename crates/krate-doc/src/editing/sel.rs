//! The selection of the page: two places that follow the changes of the document, and
//! the ways to move them.

use super::flow::{self, Flow, Kind};
use super::{focused, host_of, state, state_mut, Editor};
use blitz_dom::live::{PaintedSelection, Place};
use blitz_dom::{BaseDocument, CopyStyleGetters, NodeId};
use parley::{Affinity, Cursor};
use std::rc::Rc;

/// How far a step goes, and what a drag selects at once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    #[default]
    Character,
    Word,
    Line,
    LineEdge,
    Sentence,
    SentenceEdge,
    Paragraph,
    ParagraphEdge,
    Document,
}

impl Unit {
    /// The name `Selection.modify` has for it.
    pub fn named(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "character" => Self::Character,
            "word" => Self::Word,
            "line" => Self::Line,
            "lineboundary" => Self::LineEdge,
            "sentence" => Self::Sentence,
            "sentenceboundary" => Self::SentenceEdge,
            "paragraph" => Self::Paragraph,
            "paragraphboundary" => Self::ParagraphEdge,
            "documentboundary" => Self::Document,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toward {
    Forward,
    Backward,
    Left,
    Right,
}

#[derive(Default)]
pub(crate) struct Kept {
    /// The numbers of the two places.
    ends: Option<(usize, usize)>,
    /// The focus belongs to the character before it: the end of a line that wraps.
    pub before: bool,
    /// Where the caret wants to be while it goes up and down.
    goal: Option<f64>,
    /// Neither end is the one that moves, as after a double click.
    pub undirected: bool,
    pub unit: Unit,
    /// What the first press selected, which stays selected.
    pub base: Option<(Place, Place)>,
    painted_at: u64,
    painted: Option<(Place, Place, bool)>,
    /// A match of a search is painted instead.
    aside: bool,
}

/// Anchor and focus.
pub fn selection(doc: &BaseDocument) -> Option<(Place, Place)> {
    let (a, f) = state(doc)?.sel.ends?;
    let places = &doc.living()?.places;
    let (a, f) = (places.get(a)?, places.get(f)?);
    let there = |p: &Place| crate::dom::connected(doc, p.node) || doc.root_node().id == p.node;
    (there(&a) && there(&f)).then_some((a, f))
}

/// The two ends in the order of the document.
pub fn ordered(doc: &BaseDocument) -> Option<(Place, Place)> {
    let (a, f) = selection(doc)?;
    Some(if compare(doc, a, f) == std::cmp::Ordering::Greater { (f, a) } else { (a, f) })
}

/// The order of two places in one tree.
pub fn compare(doc: &BaseDocument, a: Place, b: Place) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    if a.node == b.node {
        return a.offset.cmp(&b.offset);
    }
    let path = |mut node: NodeId| {
        let mut out = Vec::new();
        while let Some(parent) = doc.get_node(node).and_then(|n| n.parent) {
            out.push(super::index_of(doc, node));
            node = parent;
        }
        out.reverse();
        out
    };
    let (pa, pb) = (path(a.node), path(b.node));
    let common = pa.iter().zip(&pb).take_while(|(x, y)| x == y).count();
    match (pa.get(common), pb.get(common)) {
        (Some(x), Some(y)) => x.cmp(y),
        // One node is in the other: before or after the child it is in.
        (None, Some(y)) => {
            if a.offset <= *y {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        }
        (Some(x), None) => {
            if b.offset <= *x {
                Ordering::Greater
            } else {
                Ordering::Less
            }
        }
        (None, None) => Ordering::Equal,
    }
}

pub fn set(doc: &mut BaseDocument, anchor: Place, focus: Place) {
    let ends = state(doc).and_then(|s| s.sel.ends);
    let places = &mut doc.living_mut().places;
    let ends = match ends {
        Some((a, f)) => {
            places.set(a, anchor);
            places.set(f, focus);
            (a, f)
        }
        None => (places.add(anchor), places.add(focus)),
    };
    let s = state_mut(doc);
    s.sel.ends = Some(ends);
    s.sel.before = true;
    s.sel.goal = None;
    s.sel.undirected = false;
    s.sel.unit = Unit::Character;
    s.sel.base = None;
    s.sel.aside = false;
    s.style.clear();
    doc.shell_provider.request_redraw();
}

pub fn clear(doc: &mut BaseDocument) {
    let Some((a, f)) = state(doc).and_then(|s| s.sel.ends) else {
        return;
    };
    let places = &mut doc.living_mut().places;
    places.remove(a);
    places.remove(f);
    let sel = &mut state_mut(doc).sel;
    sel.ends = None;
    sel.base = None;
    sel.goal = None;
    doc.shell_provider.request_redraw();
}

/// The part of the document a selection at a place can reach.
pub fn scope_of(doc: &BaseDocument, node: NodeId) -> Option<NodeId> {
    // What cannot be edited in an editor is a page of its own.
    let mut at = Some(node);
    while let Some(id) = at {
        let up = doc.get_node(id).and_then(|n| n.parent);
        match super::edit_attribute(doc, id) {
            Some(false) if up.is_some_and(|up| super::is_editable(doc, up)) => return Some(id),
            Some(_) => break,
            None => at = up,
        }
    }
    host_of(doc, node)
        .or_else(|| doc.find_body_node().map(|b| b.id))
        .or_else(|| doc.try_root_element().map(|n| n.id))
}

/// The text of a part of the document as it is laid out now.
pub fn flow(doc: &mut BaseDocument, scope: NodeId) -> Rc<Flow> {
    let laid = doc.tree().work.resolved.get();
    if let Some(state) = state(doc)
        && let Some((_, flow)) = state.flows.iter().find(|(at, f)| *at == laid && f.scope == scope)
    {
        return flow.clone();
    }
    let flow = Rc::new(Flow::new(doc, scope));
    let flows = &mut state_mut(doc).flows;
    flows.retain(|(at, f)| *at == laid && f.scope != scope);
    flows.truncate(1);
    flows.push((laid, flow.clone()));
    flow
}

/// The smallest block that holds both ends of the selection, when it shows. What is
/// painted of the selection is in it, and it is laid out again with every change of
/// the page, however long that is.
fn block_of(doc: &BaseDocument, a: Place, f: Place) -> Option<NodeId> {
    let mut found = None;
    let mut at = Some(a.node);
    while let Some(id) = at {
        if flow::hidden(doc, id) && doc.get_node(id)?.is_element() {
            return None;
        }
        if found.is_none() && flow::is_block(doc, id) && !flow::is_object(doc, id) && doc.is_inside(f.node, id) {
            found = Some(id);
        }
        at = doc.get_node(id)?.parent;
    }
    found
}

/// The selection as positions of the flow it is in.
pub fn positions(doc: &mut BaseDocument) -> Option<(Rc<Flow>, usize, usize)> {
    let (a, f) = selection(doc)?;
    let scope = scope_of(doc, a.node).filter(|s| doc.is_inside(f.node, *s));
    let scope = scope.or_else(|| doc.find_body_node().map(|b| b.id)).or_else(|| doc.try_root_element().map(|n| n.id))?;
    let flow = flow(doc, scope);
    let at = |place: Place| {
        if doc.is_inside(place.node, scope) {
            return flow.position(doc, place);
        }
        // Around the body.
        let front = Place { node: scope, offset: 0 };
        Some(if compare(doc, place, front) == std::cmp::Ordering::Less { 0 } else { flow.len() })
    };
    let (a, f) = (at(a)?, at(f)?);
    Some((flow, a, f))
}

/// The selected text of the page.
pub fn text(doc: &mut BaseDocument) -> String {
    match positions(doc) {
        Some((flow, a, f)) => flow.text(a.min(f), a.max(f)),
        None => String::new(),
    }
}

/// Whether the caret of the page is shown and typed text goes to it.
pub fn typing_host(doc: &BaseDocument) -> Option<NodeId> {
    let (a, _) = selection(doc)?;
    let host = host_of(doc, a.node)?;
    let focus = focused(doc)?;
    doc.is_inside(focus, host).then_some(host).filter(|_| !super::is_field(doc, focus))
}

pub(crate) fn step_aside(doc: &mut BaseDocument, aside: bool) {
    if state(doc).is_none() {
        return;
    }
    let sel = &mut state_mut(doc).sel;
    sel.aside = aside;
    sel.painted_at = 0;
    if aside {
        doc.living_mut().painted = None;
    }
}

pub(super) fn paint(doc: &mut BaseDocument) {
    let laid = doc.tree().work.resolved.get();
    let now = selection(doc);
    let host = typing_host(doc);
    let Some(kept) = state(doc).map(|s| &s.sel) else {
        return;
    };
    if kept.aside {
        return;
    }
    let key = now.map(|(a, f)| (a, f, host.is_some()));
    let before = kept.before;
    if kept.painted_at == laid && kept.painted == key {
        return;
    }
    let mut painted = PaintedSelection::default();
    // Without an editor a click leaves both ends at one place, which shows nothing.
    let shows = now.filter(|(a, f)| a != f || host.is_some());
    let block = shows.filter(|_| host.is_none()).and_then(|(a, f)| block_of(doc, a, f));
    if let (Some((a, f)), Some(block)) = (shows, block) {
        let flow = flow(doc, block);
        if let (Some(a), Some(f)) = (flow.position(doc, a), flow.position(doc, f)) {
            painted.ranges = flow.painted(a.min(f), a.max(f));
        }
        if blitz_dom::verifying() {
            let whole = positions(doc).map(|(flow, a, f)| flow.painted(a.min(f), a.max(f)));
            assert_eq!(
                painted.ranges,
                whole.unwrap_or_default(),
                "KRATE_DOC_VERIFY_RESOLVE: a selection is painted otherwise in the whole page"
            );
        }
    } else if shows.is_some()
        && let Some((flow, a, f)) = positions(doc)
    {
        if a == f {
            painted.caret = host.and_then(|_| flow.laid(f, before));
        } else {
            painted.ranges = flow.painted(a.min(f), a.max(f));
        }
    }
    let sel = &mut state_mut(doc).sel;
    sel.painted_at = laid;
    sel.painted = key;
    let living = doc.living_mut();
    let painted = Some(painted);
    if living.painted != painted {
        living.painted = painted;
        doc.shell_provider.request_redraw();
    }
}

/// The caret of the editor with the keyboard in the viewport: x, y, width and height.
pub fn caret(doc: &mut BaseDocument) -> Option<[f64; 4]> {
    typing_host(doc)?;
    let before = state(doc)?.sel.before;
    let (flow, _, f) = positions(doc)?;
    if let Some(laid) = flow.laid(f, before) {
        return flow::caret_rect(doc, laid, 1.0);
    }
    let (_, place) = selection(doc)?;
    let node = doc.get_node(place.node)?;
    let element = if node.is_element() { node.id } else { node.parent? };
    let r = doc.get_client_bounding_rect(element)?;
    Some([r.x, r.y, 1.0, r.height.min(24.0)])
}

/// Whether the block at a position runs from right to left.
fn is_rtl(doc: &BaseDocument, flow: &Flow, at: usize) -> bool {
    use style::computed_values::direction::T as Direction;
    let c = flow.chars.get(at).or_else(|| flow.chars.get(at.checked_sub(1)?));
    let mut node = c.map_or(flow.scope, |c| c.node);
    loop {
        let Some(n) = doc.get_node(node) else { return false };
        if let Some(style) = n.primary_styles().filter(|_| flow::is_block(doc, node)) {
            return style.clone_direction() == Direction::Rtl;
        }
        match n.parent {
            Some(parent) => node = parent,
            None => return false,
        }
    }
}

/// The position in the line of another one that is nearest to a place on the screen.
pub(super) fn in_line(doc: &BaseDocument, flow: &Flow, line: usize, x: f64) -> usize {
    let (from, to) = flow.line(doc, line, false);
    let Some((root, byte, _)) = flow.laid(from, false) else {
        return from;
    };
    let (Some(layout), Some((left, top))) = (flow::layout_of(doc, root), flow::origin(doc, root))
    else {
        return from;
    };
    let scale = layout.scale();
    let g = Cursor::from_byte_index(layout, byte, Affinity::Downstream).geometry(layout, 0.0);
    let y = (g.y0 + g.y1) / 2.0;
    let advance = blitz_dom::node::Columns::for_root(doc, root, 1.0)
        .map_or(x - left, |c| c.logical_point(0.0, x - top).0);
    let cursor = Cursor::from_point(layout, advance as f32 * scale, y as f32);
    let at = flow.from_layout(root, cursor.index()).unwrap_or(from);
    at.clamp(from, to)
}

fn caret_x(doc: &BaseDocument, flow: &Flow, at: usize, before: bool) -> f64 {
    let Some(laid) = flow.laid(at, before) else {
        return 0.0;
    };
    let axis = usize::from(blitz_dom::node::Columns::for_root(doc, laid.0, 1.0).is_some());
    flow::caret_box(doc, laid).map_or(0.0, |b| b[axis])
}

/// A step from a position. The second is whether the caret belongs to the character
/// before it, the third where it wants to be on the screen while it goes up and down.
pub(super) fn step(
    doc: &BaseDocument,
    flow: &Flow,
    at: usize,
    before: bool,
    goal: Option<f64>,
    unit: Unit,
    toward: Toward,
) -> (usize, bool, Option<f64>) {
    let rtl = matches!(toward, Toward::Left | Toward::Right) && is_rtl(doc, flow, at);
    let forward = match toward {
        Toward::Forward => true,
        Toward::Backward => false,
        Toward::Left => rtl,
        Toward::Right => !rtl,
    };
    let end = flow.len();
    let last = if end > 0 && flow.filler(end - 1) { end - 1 } else { end };
    let done = |to: usize| (to.min(last), true, None);
    match unit {
        // As in Chromium the sides are those of the block, also in text of the other
        // direction.
        Unit::Character if forward => done(flow.next(at)),
        Unit::Character => done(flow.previous(at)),
        Unit::Word if forward => done(flow.next_word(at)),
        Unit::Word => done(flow.previous_word(at)),
        Unit::Sentence | Unit::SentenceEdge if forward => {
            let to = flow.next_sentence(at);
            // The break after a paragraph is not part of its last one.
            let gap = to > at + 1 && flow.chars[to - 1].kind == Kind::Gap;
            done(if gap { to - 1 } else { to })
        }
        Unit::Sentence | Unit::SentenceEdge => done(flow.previous_sentence(at)),
        Unit::LineEdge => {
            let (from, to) = flow.line(doc, at, before);
            if forward {
                (to, true, None)
            } else {
                (from, false, None)
            }
        }
        Unit::ParagraphEdge => {
            let (from, to) = flow.paragraph(at);
            done(if forward { to } else { from })
        }
        Unit::Document => done(if forward { last } else { 0 }),
        Unit::Line => {
            let x = goal.unwrap_or_else(|| caret_x(doc, flow, at, before));
            let (from, to) = flow.line(doc, at, before);
            if forward {
                let mut next = to;
                // Over the space at the end of the line and the break.
                while next < end && (next <= to || flow.line(doc, next, false).0 <= from) {
                    next += 1;
                }
                if next >= end && flow.line(doc, last, false).0 <= from {
                    return (to.min(last), true, Some(x));
                }
                return (in_line(doc, flow, next, x), false, Some(x));
            }
            if from == 0 {
                return (0, false, Some(x));
            }
            let above = (0..from).rev().find(|i| !matches!(flow.chars[*i].kind, Kind::Gap | Kind::Cell));
            match above {
                Some(i) => (in_line(doc, flow, i, x), false, Some(x)),
                None => (0, false, Some(x)),
            }
        }
        Unit::Paragraph => {
            let x = goal.unwrap_or_else(|| caret_x(doc, flow, at, before));
            let (from, to) = flow.paragraph(at);
            let near = if forward {
                if to + 1 > last {
                    return (last, true, Some(x));
                }
                to + 1
            } else {
                if from == 0 {
                    return (0, true, Some(x));
                }
                flow.paragraph(from - 1).0
            };
            let offset = at - from;
            let (a, b) = flow.paragraph(near);
            ((a + offset).min(b), true, Some(x))
        }
    }
}

/// The two ends when both are in one part of the document: a selection that starts in an
/// editor does not leave it, and none enters one halfway.
fn within(doc: &BaseDocument, anchor: Place, focus: Place) -> Place {
    let (a, f) = (host_of(doc, anchor.node), host_of(doc, focus.node));
    if a == f {
        return focus;
    }
    let after = compare(doc, anchor, focus) == std::cmp::Ordering::Less;
    match (a, f) {
        (Some(a), _) if !doc.is_inside(focus.node, a) => Place {
            node: a,
            offset: if after { super::length(doc, a) } else { 0 },
        },
        (_, Some(f)) => match doc.get_node(f).and_then(|n| n.parent) {
            Some(parent) => Place {
                node: parent,
                offset: super::index_of(doc, f) + usize::from(after),
            },
            None => focus,
        },
        _ => focus,
    }
}

impl Editor<'_> {
    /// Selects between two places, as a script does.
    pub fn select(&mut self, anchor: Place, focus: Place) {
        set(self.doc, anchor, focus);
        // The editor it is in gets the keyboard.
        if let Some(host) = host_of(self.doc, focus.node)
            && !focused(self.doc).is_some_and(|f| self.doc.is_inside(f, host))
        {
            self.focus(host);
            set(self.doc, anchor, focus);
        }
    }

    /// `Selection.modify`, and what the keys of the caret do.
    pub fn modify(&mut self, extend: bool, toward: Toward, unit: Unit) -> bool {
        self.flush();
        let Some((flow, a, f)) = positions(self.doc) else {
            return false;
        };
        let (kept_before, goal, undirected) = {
            let s = &self.state().sel;
            (s.before, s.goal, s.undirected)
        };
        let forward = match toward {
            Toward::Forward => true,
            Toward::Backward => false,
            side => (side == Toward::Right) != is_rtl(self.doc, &flow, f),
        };
        let (mut anchor, mut from) = (a, f);
        let mut before = kept_before;
        if !extend && a != f {
            // The caret comes out at the side it goes to.
            let side = if forward { a.max(f) } else { a.min(f) };
            if unit == Unit::Character {
                self.put(&flow, side, side, forward, None);
                return true;
            }
            from = side;
            before = forward;
        } else if extend && undirected && a != f {
            // The end in the direction of the first key moves.
            (anchor, from) = if forward { (a.min(f), a.max(f)) } else { (a.max(f), a.min(f)) };
        }
        let (to, before, goal) = step(self.doc, &flow, from, before, goal, unit, toward);
        if to == from && !extend && a == f && goal.is_none() {
            self.state().sel.goal = None;
            return false;
        }
        self.put(&flow, if extend { anchor } else { to }, to, before, goal);
        true
    }

    /// Selects between two positions of a flow.
    pub(super) fn put(&mut self, flow: &Flow, anchor: usize, focus: usize, before: bool, goal: Option<f64>) {
        let place = |at: usize, before: bool| flow.place(self.doc, at, before);
        let (Some(a), Some(f)) = (
            if anchor == focus { place(focus, before) } else { place(anchor, anchor > focus) },
            if focus > anchor && goal.is_none() { flow.block_front(self.doc, focus) } else { None }
                .or_else(|| place(focus, if anchor == focus { before } else { focus > anchor })),
        ) else {
            return;
        };
        let f = if anchor == focus { f } else { within(self.doc, a, f) };
        let style = std::mem::take(&mut self.state().style);
        set(self.doc, a, f);
        let s = self.state();
        s.sel.before = before;
        s.sel.goal = goal;
        if anchor == focus && goal.is_none() {
            s.style = style;
            s.style.clear();
        }
        self.scroll_to_caret(flow, focus);
    }

    /// Scrolls as little as it takes to show a position.
    pub(super) fn scroll_to_caret(&mut self, flow: &Flow, at: usize) {
        let laid = flow.laid(at, true);
        let Some(rect) = laid.and_then(|l| flow::caret_rect(self.doc, l, 1.0)) else {
            return;
        };
        let node = flow.chars.get(at.saturating_sub(1)).map_or(flow.scope, |c| c.node);
        reveal(self.doc, node, rect);
    }

    /// Selects everything: of the field or editor with the keyboard, or of the page.
    pub fn select_all(&mut self) -> bool {
        self.flush();
        if let Some(field) = super::focused_field(self.doc) {
            super::field::select(self.doc, field, 0, usize::MAX, false);
            self.tell_select(field);
            return true;
        }
        let host = typing_host(self.doc);
        let scope = host.or_else(|| self.doc.find_body_node().map(|b| b.id));
        let Some(scope) = scope else { return false };
        let flow = flow(self.doc, scope);
        let start = flow.place(self.doc, 0, false);
        let mut end = flow.len();
        if end > 0 && flow.filler(end - 1) {
            end -= 1;
        }
        let end = flow.place(self.doc, end, true);
        if let (Some(a), Some(f)) = (start, end) {
            // Everything starts before a table and ends after it, not in its cells.
            let (a, f) = (around_table(self.doc, scope, a, false), around_table(self.doc, scope, f, true));
            if !self.starts(a.node) {
                return true;
            }
            // A document selection cannot start inside a separate editing host.
            let a = if host.is_none() && host_of(self.doc, a.node).is_some() && host_of(self.doc, f.node).is_none() {
                f
            } else {
                a
            };
            set(self.doc, a, f);
            self.state().sel.undirected = true;
        }
        true
    }

    /// `selectstart`. True when the selection may start.
    pub(super) fn starts(&mut self, node: NodeId) -> bool {
        use crate::events::{UserEvent, UserKind};
        self.tell(&UserEvent {
            target: node,
            name: "selectstart",
            bubbles: true,
            cancelable: true,
            kind: UserKind::Plain,
        })
    }

    /// `select` at a field.
    pub(super) fn tell_select(&mut self, field: NodeId) {
        use crate::events::{UserEvent, UserKind};
        self.redraw();
        let Some(s) = super::field::selection(self.doc, field).filter(|s| s.anchor != s.focus) else {
            return;
        };
        let _ = s;
        self.tell(&UserEvent {
            target: field,
            name: "select",
            bubbles: true,
            cancelable: false,
            kind: UserKind::Later,
        });
    }
}

/// Scrolls the boxes around a node, and the viewport, until a rectangle of the viewport is
/// in view.
pub(super) fn reveal(doc: &mut BaseDocument, node: NodeId, mut r: [f64; 4]) {
    use blitz_dom::ScrollBehavior::Instant;
    let root = doc.try_root_element().map(|n| n.id);
    let mut at = doc.get_node(node).and_then(|n| n.parent);
    while let Some(id) = at {
        let Some(n) = doc.get_node(id) else { break };
        at = n.parent;
        if Some(id) == root || !n.is_element() {
            continue;
        }
        let scrolls = n.primary_styles().is_some_and(|s| {
            use style::values::computed::Overflow;
            !matches!(s.clone_overflow_y(), Overflow::Visible | Overflow::Clip)
        });
        if !scrolls {
            continue;
        }
        let Some(port) = doc.get_client_bounding_rect(id) else { continue };
        let border = n.final_layout().border;
        let (top, height) = (port.y + f64::from(border.top), f64::from(n.client_height()));
        let (left, width) = (port.x + f64::from(border.left), f64::from(n.client_width()));
        let offset = *n.scroll_offset();
        let by = |start: f64, size: f64, port: f64, extent: f64| {
            if start < port {
                start - port
            } else if start + size > port + extent {
                (start + size - port - extent).min(start - port)
            } else {
                0.0
            }
        };
        let (dx, dy) = (by(r[0], r[2], left, width), by(r[1], r[3], top, height));
        if dx != 0.0 || dy != 0.0 {
            doc.scroll_to(id, offset.x + dx, offset.y + dy, Instant);
            r[0] -= dx;
            r[1] -= dy;
        }
    }
    let Some(root) = root else { return };
    let (w, h) = viewport(doc);
    let scroll = doc.viewport_scroll();
    let by = |start: f64, size: f64, extent: f64| {
        if start < 0.0 {
            start
        } else if start + size > extent {
            start + size - extent
        } else {
            0.0
        }
    };
    let (dx, dy) = (by(r[0], r[2], w), by(r[1], r[3], h));
    if dx != 0.0 || dy != 0.0 {
        doc.scroll_to(root, scroll.x + dx, scroll.y + dy, Instant);
    }
}

/// The size of the viewport in CSS pixels.
/// The place before or after the outermost table a place is in, inside `scope`.
fn around_table(doc: &BaseDocument, scope: NodeId, place: Place, after: bool) -> Place {
    let mut out = place;
    let mut at = place.node;
    while let Some(parent) = doc.get_node(at).and_then(|n| n.parent).filter(|_| at != scope) {
        if super::rich::tag(doc, at) == "table" {
            out = Place { node: parent, offset: super::index_of(doc, at) + usize::from(after) };
        }
        at = parent;
    }
    out
}

pub fn viewport(doc: &BaseDocument) -> (f64, f64) {
    let v = doc.viewport();
    let scale = v.scale_f64();
    (f64::from(v.window_size.0) / scale, f64::from(v.window_size.1) / scale)
}
