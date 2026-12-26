//! What a press of the pointer selects, and how the selection follows it.

use super::flow::{self, Flow, Kind};
use super::sel::{self, flow as flow_of, Unit};
use super::{field, host_of, is_field, Editor};
use crate::events::MOD_SHIFT;
use blitz_dom::live::Place;
use blitz_dom::{BaseDocument, CopyStyleGetters, NodeId};
use style::values::computed::UserSelect;

/// How far the pointer goes before a press becomes a drag.
pub(crate) const SLOP: f32 = 3.0;

/// A press that is going on.
#[derive(Default)]
pub(crate) struct Press {
    pub what: Held,
    /// Where it went down, in the viewport.
    pub at: (f32, f32),
    /// Where the pointer is.
    pub now: (f32, f32),
    pub mods: u32,
    /// The caret goes where the press was, unless it becomes a drag.
    pub inside: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Held {
    #[default]
    Nothing,
    /// It selects text of the page.
    Page,
    Field(NodeId),
    /// It drags this, once it has moved.
    Drag(NodeId),
    List(NodeId),
    Slider(NodeId),
}

/// The position nearest to a point of the viewport, in a part of the document. The second
/// is whether the point is on text.
pub(crate) fn position_at(doc: &BaseDocument, flow: &Flow, x: f32, y: f32) -> (usize, bool) {
    let scroll = doc.viewport_scroll();
    if let Some(hit) = doc.hit(x + scroll.x as f32, y + scroll.y as f32)
        && let Some(node) = doc.get_node(hit.node_id)
    {
        let object = doc.nearest_non_anonymous_ancestor(hit.node_id);
        if let Some(object) = object.filter(|o| flow::is_object(doc, *o) || super::edit_attribute(doc, *o) == Some(false))
            && let Some((a, b)) = flow.span(object).filter(|(a, b)| a < b)
            && b - a == 1
        {
            let r = doc.get_client_bounding_rect(object);
            let right = r.is_some_and(|r| f64::from(x) > r.x + r.width / 2.0);
            return (if right { b } else { a }, true);
        }
        if let Some(root) = node.inline_root_ancestor()
            && flow.roots().contains(&root.id)
            && let Some((left, top)) = flow::origin(doc, root.id)
            && let Some(layout) = flow::layout_of(doc, root.id)
        {
            return (
                in_layout(
                    doc,
                    flow,
                    root.id,
                    layout,
                    f64::from(x) - left,
                    f64::from(y) - top,
                ),
                true,
            );
        }
    }
    (nearest(doc, flow, f64::from(x), f64::from(y)), false)
}

/// The place in the document at a point of the viewport.
pub fn place_at(doc: &mut BaseDocument, scope: NodeId, x: f32, y: f32) -> Option<Place> {
    let flow = flow_of(doc, scope);
    let (at, _) = position_at(doc, &flow, x, y);
    flow.place(doc, at, true)
}

fn in_layout(
    doc: &BaseDocument,
    flow: &Flow,
    root: NodeId,
    layout: &parley::Layout<blitz_dom::node::TextBrush>,
    x: f64,
    y: f64,
) -> usize {
    let (x, y) = blitz_dom::node::Columns::for_root(doc, root, 1.0)
        .map_or((x, y), |c| c.logical_point(x, y));
    let scale = layout.scale();
    let cursor = parley::Cursor::from_point(layout, x as f32 * scale, y as f32 * scale);
    let at = flow.from_layout(root, cursor.index()).unwrap_or(0);
    // The end of a line is before the break or the space there.
    let line = layout.lines().find(|l| y as f32 * scale < l.metrics().block_max_coord);
    let end = line.map(|l| l.text_range().end);
    if end == Some(cursor.index()) && at > 0 {
        let last = flow.chars.get(at - 1);
        if last.is_some_and(|c| c.kind == Kind::Break || c.c == '\n') {
            return at - 1;
        }
    }
    at
}

/// The nearest text to a point that is on none: the line at its height, or the last one
/// above or first one below.
fn nearest(doc: &BaseDocument, flow: &Flow, x: f64, y: f64) -> usize {
    let mut best: Option<(f64, f64, NodeId)> = None;
    for root in flow.roots() {
        let Some(r) = doc.get_client_bounding_rect(*root) else { continue };
        let Some((top, height)) = shown(doc, *root, r.y, r.height) else { continue };
        let away = |from: f64, size: f64, at: f64| {
            if at < from {
                from - at
            } else if at > from + size {
                at - from - size
            } else {
                0.0
            }
        };
        let (dy, dx) = (away(top, height, y), away(r.x, r.width, x));
        if best.is_none_or(|(by, bx, _)| (dy, dx) < (by, bx)) {
            best = Some((dy, dx, *root));
        }
    }
    let Some((dy, _, root)) = best else { return 0 };
    let (Some((left, top)), Some(layout)) = (flow::origin(doc, root), flow::layout_of(doc, root)) else {
        return 0;
    };
    if dy > 0.0 {
        // Above everything is the start of it, below everything the end.
        let span = flow.root_ends(root);
        let below = doc.get_client_bounding_rect(root).is_some_and(|r| y > r.y + r.height);
        return if below { span.1 } else { span.0 };
    }
    in_layout(doc, flow, root, layout, x - left, y - top)
}

/// What is seen of a box, from top to bottom, in those that scroll it.
fn shown(doc: &BaseDocument, node: NodeId, y: f64, height: f64) -> Option<(f64, f64)> {
    use style::values::computed::Overflow;
    let (mut top, mut bottom) = (y, y + height);
    let root = doc.try_root_element().map(|n| n.id);
    let mut at = doc.get_node(node).and_then(|n| n.parent);
    while let Some(id) = at.filter(|id| Some(*id) != root) {
        let n = doc.get_node(id)?;
        let cuts = n.primary_styles().is_some_and(|s| s.clone_overflow_y() != Overflow::Visible);
        if cuts && let Some(r) = doc.get_client_bounding_rect(id) {
            top = top.max(r.y);
            bottom = bottom.min(r.y + r.height);
        }
        at = n.parent;
    }
    (top < bottom || height == 0.0).then_some((top, bottom - top))
}

impl Flow {
    /// The first and the last position in a layout.
    fn root_ends(&self, root: NodeId) -> (usize, usize) {
        let first = self.from_layout(root, 0).unwrap_or(0);
        let last = self.from_layout(root, usize::MAX / 2).unwrap_or(first);
        let last = if last > first && self.filler(last - 1) { last - 1 } else { last };
        (first, last)
    }
}

/// What a click count selects at a position.
fn unit_span(flow: &Flow, at: usize, unit: Unit) -> (usize, usize) {
    match unit {
        Unit::Word => {
            let (a, b) = flow.word(at, false);
            if a == b { flow.word(at, true) } else { (a, b) }
        }
        Unit::Paragraph => {
            let (a, b) = flow.paragraph(at);
            // With the break after it.
            let b = if b < flow.len() { b + 1 } else { b };
            (a, b.min(flow.len()))
        }
        _ => (at, at),
    }
}

/// The element that a press at a node would drag.
pub(crate) fn draggable(doc: &BaseDocument, node: NodeId) -> Option<NodeId> {
    let mut at = Some(node);
    while let Some(id) = at {
        let n = doc.get_node(id)?;
        if let Some(el) = n.element_data() {
            let own = el.attrs().iter().find(|a| &*a.name.local == "draggable");
            match own.map(|a| a.value.to_ascii_lowercase()).as_deref() {
                Some("true") => return Some(id),
                Some("false") => return None,
                _ => {}
            }
            let image = &*el.name.local == "img";
            if (image || flow::is_link(doc, id)) && !super::is_editable(doc, id) {
                return Some(id);
            }
        }
        at = n.parent;
    }
    None
}

impl Editor<'_> {
    /// The main button went down. The events of that and the focus are done with.
    pub fn press(&mut self, x: f32, y: f32, mods: u32) {
        self.flush();
        let scroll = self.doc.viewport_scroll();
        let hit = self.doc.hit(x + scroll.x as f32, y + scroll.y as f32);
        let node = hit.and_then(|h| self.doc.nearest_non_anonymous_ancestor(h.node_id));
        let count = self.doc.click_count().max(1);
        let press = &mut self.state().press;
        *press = Press {
            at: (x, y),
            now: (x, y),
            mods,
            ..Press::default()
        };
        self.state().undo.close();
        if self.doc.holds_scrollbar() {
            return;
        }
        let field = node.and_then(|n| ancestor(self.doc, n, |d, id| is_field(d, id)));
        if let Some(field) = field {
            self.press_field(field, x, y, mods, count);
            return;
        }
        let list = node.and_then(|n| crate::select::owner(self.doc, n));
        if let Some(list) = list {
            if self.press_list(list, node, x, y, mods) {
                self.state().press.what = Held::List(list);
            }
            return;
        }
        if let Some(slider) = node.filter(|n| super::list::is_slider(self.doc, *n)) {
            self.state().press.what = Held::Slider(slider);
            self.slide(slider, x);
            return;
        }
        if let Some(node) = node
            && let Some(what) = draggable(self.doc, node)
        {
            self.state().press.what = Held::Drag(what);
            return;
        }
        let Some(node) = node.or_else(|| self.doc.find_body_node().map(|b| b.id)) else {
            return;
        };
        if ancestor(self.doc, node, |d, id| matches!(super::rich::tag(d, id), "button" | "summary")).is_some() && host_of(self.doc, node).is_none() {
            return;
        }
        // Controls have no text to select, and a link is pressed to be followed.
        let link = ancestor(self.doc, node, flow::is_link).is_some() && !super::is_editable(self.doc, node);
        if matches!(super::rich::tag(self.doc, node), "input" | "select" | "progress" | "meter") || link && count == 1 {
            return;
        }
        let select = flow::user_select(self.doc, node);
        if select == UserSelect::None {
            return;
        }
        let Some(scope) = sel::scope_of(self.doc, node) else { return };
        let flow = flow_of(self.doc, scope);
        let (at, on_text) = position_at(self.doc, &flow, x, y);
        let now = sel::positions(self.doc).filter(|(f, ..)| f.scope == scope);
        if count == 1 && mods & MOD_SHIFT == 0 && on_text {
            // A press on what is selected drags it, or takes the selection away.
            if let Some((_, a, f)) = &now
                && a != f
                && (*a.min(f)..=*a.max(f)).contains(&at)
                && self.on_selection(&flow, *a.min(f), *a.max(f), x, y)
            {
                let first = flow.chars.get(*a.min(f)).map_or(node, |c| c.node);
                let press = &mut self.state().press;
                press.what = Held::Drag(first);
                press.inside = true;
                return;
            }
        }
        let start = flow.place(self.doc, at, true).map_or(node, |p| p.node);
        if select == UserSelect::All {
            let mut whole = node;
            while let Some(up) = self.doc.get_node(whole).and_then(|n| n.parent) {
                if flow::user_select(self.doc, up) != UserSelect::All {
                    break;
                }
                whole = up;
            }
            if let Some((a, b)) = flow.span(whole)
                && self.starts(start)
            {
                self.put_span(&flow, a, b, Unit::Character);
            }
            return;
        }
        if mods & MOD_SHIFT != 0
            && let Some((_, a, _)) = now
        {
            self.state().press.what = Held::Page;
            self.extend_to(&flow, a, at);
            return;
        }
        let unit = match count {
            1 => Unit::Character,
            2 => Unit::Word,
            _ => Unit::Paragraph,
        };
        if !self.starts(start) {
            return;
        }
        self.state().press.what = Held::Page;
        if unit == Unit::Character {
            // At the end of a line that wraps the caret stays on that line.
            let before = flow.line(self.doc, at, true) != flow.line(self.doc, at, false)
                && self.at_line_end(&flow, at, x, y);
            self.put(&flow, at, at, true, None);
            self.state().sel.before = before || flow.laid(at, false).is_none();
            if !before && !on_text {
                self.state().sel.before = true;
            }
            return;
        }
        // The word under the pointer, not the one that starts after its middle.
        let under = self.character_under(&flow, at, x, y);
        let (a, b) = unit_span(&flow, under, unit);
        self.put_span(&flow, a, b, unit);
    }

    fn at_line_end(&self, flow: &Flow, at: usize, x: f32, y: f32) -> bool {
        let Some(laid) = flow.laid(at, true) else {
            return false;
        };
        let Some([left, top, w, h]) = flow::caret_rect(self.doc, laid, 0.0) else {
            return false;
        };
        if w > 0.0 {
            (left..=left + w).contains(&f64::from(x))
        } else {
            (top..=top + h).contains(&f64::from(y))
        }
    }

    /// The position of the character a point is on.
    fn character_under(&self, flow: &Flow, at: usize, x: f32, _y: f32) -> usize {
        let Some(before) = at.checked_sub(1).filter(|i| flow.chars[*i].kind == Kind::Text) else {
            return at;
        };
        let Some((root, from, to)) = flow.painted(before, at).first().copied() else {
            return at;
        };
        let x = f64::from(x);
        let boxes = flow::boxes(self.doc, root, from, to);
        let on = boxes.iter().any(|b| x >= b[0] && x < b[0] + b[2] && f64::from(_y) >= b[1] && f64::from(_y) < b[1] + b[3]);
        if on { before } else { at }
    }

    fn on_selection(&self, flow: &Flow, from: usize, to: usize, x: f32, y: f32) -> bool {
        let (x, y) = (f64::from(x), f64::from(y));
        let parts = flow.painted(from, to);
        parts.iter().any(|(root, a, b)| {
            let boxes = flow::boxes(self.doc, *root, *a, *b);
            boxes.iter().any(|r| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3])
        })
    }

    /// Selects a word or paragraph, which stays selected while the pointer goes on.
    fn put_span(&mut self, flow: &Flow, a: usize, b: usize, unit: Unit) {
        self.put(flow, a, b, true, None);
        // After a break in the line the end is behind it.
        if unit == Unit::Paragraph
            && let Some(end) = flow.after_break(self.doc, b)
            && let Some((start, _)) = sel::selection(self.doc)
        {
            sel::set(self.doc, start, end);
        }
        let base = sel::selection(self.doc);
        let kept = &mut self.state().sel;
        kept.unit = unit;
        kept.base = base;
        kept.undirected = true;
    }

    /// Extends from an anchor, by words or paragraphs when it began like that.
    fn extend_to(&mut self, flow: &Flow, anchor: usize, at: usize) {
        let (unit, base) = {
            let s = &self.state().sel;
            (s.unit, s.base)
        };
        let base = base.filter(|_| unit != Unit::Character);
        let base = base.and_then(|(a, b)| Some((flow.position(self.doc, a)?, flow.position(self.doc, b)?)));
        let Some((a, b)) = base else {
            self.put(flow, anchor, at, at > anchor, None);
            return;
        };
        let (from, to) = unit_span(flow, at, unit);
        let (anchor, focus) = if from < a { (b, from) } else { (a, to.max(b)) };
        let kept = (self.state().sel.unit, self.state().sel.base);
        self.put(flow, anchor, focus, focus > anchor, None);
        let s = &mut self.state().sel;
        (s.unit, s.base) = kept;
    }

    /// The pointer moved with the main button down. True when it drags something now.
    pub fn drag_to(&mut self, x: f32, y: f32, mods: u32) -> bool {
        let (what, at) = {
            let p = &mut self.state().press;
            p.now = (x, y);
            p.mods = mods;
            (p.what, p.at)
        };
        match what {
            Held::Nothing => {}
            Held::Drag(_) => {
                let far = (x - at.0).abs().max((y - at.1).abs());
                return far > SLOP;
            }
            Held::Page => self.select_to(x, y),
            Held::Field(field) => {
                self.flush();
                let Some((tx, ty)) = in_field(self.doc, field, x, y) else {
                    return false;
                };
                self.doc.with_text_input(field, |mut d| d.extend_selection_to_point(tx, ty));
                self.doc.clamp_text_input_scroll(field);
                self.redraw();
            }
            Held::List(list) => self.drag_list(list, x, y),
            Held::Slider(slider) => self.slide(slider, x),
        }
        false
    }

    fn select_to(&mut self, x: f32, y: f32) {
        self.flush();
        let Some((anchor, _)) = sel::selection(self.doc) else { return };
        let scope = sel::scope_of(self.doc, anchor.node);
        let Some(scope) = scope else { return };
        let flow = flow_of(self.doc, scope);
        let (at, _) = position_at(self.doc, &flow, x, y);
        let Some(anchor) = flow.position(self.doc, anchor) else { return };
        self.extend_to(&flow, anchor, at);
    }

    /// Scrolls while the pointer holds a selection outside of what is in view. True when
    /// there is more to scroll.
    pub fn scroll_on(&mut self) -> bool {
        let (what, (x, y), mods) = {
            let p = &self.state().press;
            (p.what, p.now, p.mods)
        };
        let from = match what {
            Held::Page => sel::selection(self.doc).map(|(a, _)| a.node),
            Held::List(list) => return self.scroll_list(list, y),
            _ => None,
        };
        let from = from.or_else(|| self.state().drag.as_ref().and_then(|d| d.over));
        let Some(from) = from else { return false };
        if !scroll_around(self.doc, from, x, y, self.state_ref().is_some_and(|s| s.drag.is_some())) {
            return false;
        }
        if what == Held::Page {
            self.drag_to(x, y, mods);
        }
        true
    }

    fn state_ref(&self) -> Option<&super::State> {
        super::state(self.doc)
    }

    /// The main button went up.
    pub fn release(&mut self) {
        let press = std::mem::take(&mut self.state().press);
        match press.what {
            Held::Drag(_) if press.inside => {
                // It was a click on what is selected.
                self.flush();
                let Some((flow, a, _)) = sel::positions(self.doc) else { return };
                let edits = sel::selection(self.doc).is_some_and(|(a, _)| host_of(self.doc, a.node).is_some());
                let _ = a;
                if edits {
                    let (at, _) = position_at(self.doc, &flow, press.at.0, press.at.1);
                    self.put(&flow, at, at, true, None);
                } else if let Some(f) = super::focused_field(self.doc) {
                    self.caret_in_field(f, press.at.0, press.at.1);
                } else {
                    sel::clear(self.doc);
                }
            }
            Held::Field(f) => {
                if press.inside {
                    self.caret_in_field(f, press.at.0, press.at.1);
                }
                self.tell_select(f);
            }
            Held::List(list) => self.release_list(list),
            Held::Slider(slider) => self.release_slider(slider),
            _ => {}
        }
    }

    fn caret_in_field(&mut self, field: NodeId, x: f32, y: f32) {
        if let Some((tx, ty)) = in_field(self.doc, field, x, y) {
            self.doc.with_text_input(field, |mut d| d.move_to_point(tx, ty));
            self.redraw();
        }
    }

    fn press_field(&mut self, field: NodeId, x: f32, y: f32, mods: u32, count: u16) {
        let disabled = crate::dom::attribute(self.doc, field, "disabled").is_some();
        if disabled || super::focused(self.doc) != Some(field) {
            return;
        }
        let Some((tx, ty)) = in_field(self.doc, field, x, y) else {
            return;
        };
        // The selection of the page goes to the field.
        let place = Place {
            node: self.doc.get_node(field).and_then(|n| n.parent).unwrap_or(field),
            offset: super::index_of(self.doc, field),
        };
        if sel::selection(self.doc) != Some((place, place)) {
            sel::set(self.doc, place, place);
        }
        let selected = field::selection(self.doc, field);
        if count == 1
            && mods & MOD_SHIFT == 0
            && let Some(s) = selected.filter(|s| s.anchor != s.focus)
        {
            let mut on = false;
            let input = self.doc.get_node(field).and_then(|n| n.element_data()?.text_input_data());
            if let Some(input) = input {
                input.editor.selection_geometry_with(|r, _| {
                    on |= f64::from(tx) >= r.x0 && f64::from(tx) <= r.x1 && f64::from(ty) >= r.y0 && f64::from(ty) <= r.y1;
                });
            }
            if on && !s.range().is_empty() {
                let press = &mut self.state().press;
                press.what = Held::Drag(field);
                press.inside = true;
                return;
            }
        }
        self.state().press.what = Held::Field(field);
        self.doc.with_text_input(field, |mut d| match count {
            1 if mods & MOD_SHIFT != 0 => d.shift_click_extension(tx, ty),
            1 => d.move_to_point(tx, ty),
            2 => d.select_word_at_point(tx, ty),
            _ => d.select_hard_line_at_point(tx, ty),
        });
        self.redraw();
    }
}

pub(crate) fn ancestor(doc: &BaseDocument, node: NodeId, is: impl Fn(&BaseDocument, NodeId) -> bool) -> Option<NodeId> {
    let mut at = Some(node);
    while let Some(id) = at {
        if is(doc, id) {
            return Some(id);
        }
        at = doc.get_node(id)?.parent;
    }
    None
}

/// A point of the viewport in the text of a field, in the units of its editor.
pub(crate) fn in_field(doc: &BaseDocument, field: NodeId, x: f32, y: f32) -> Option<(f32, f32)> {
    let node = doc.get_node(field)?;
    let input = node.element_data()?.text_input_data()?;
    let r = doc.get_client_bounding_rect(field)?;
    let l = node.final_layout();
    let scale = input.editor.try_layout()?.scale();
    let mut tx = x - r.x as f32 - l.padding.left - l.border.left;
    let mut ty = y - r.y as f32 - l.padding.top - l.border.top;
    if input.is_multiline {
        ty += input.scroll_offset;
    } else {
        ty -= node.text_input_v_centering_offset(f64::from(scale)) as f32;
        tx += input.scroll_offset;
    }
    Some((tx * scale, ty * scale))
}

/// One step of scrolling toward a point outside of the boxes around a node, or near their
/// edges while something is dragged. True when something moved.
pub(crate) fn scroll_around(doc: &mut BaseDocument, node: NodeId, x: f32, y: f32, dragging: bool) -> bool {
    use blitz_dom::ScrollBehavior::Instant;
    let (x, y) = (f64::from(x), f64::from(y));
    let margin = if dragging { 20.0 } else { 0.0 };
    let toward = |at: f64, from: f64, size: f64| {
        if at < from + margin {
            (at - from - margin).max(-50.0).min(-4.0)
        } else if at > from + size - margin {
            (at - from - size + margin).clamp(4.0, 50.0)
        } else {
            0.0
        }
    };
    let root = doc.try_root_element().map(|n| n.id);
    let mut at = Some(node);
    while let Some(id) = at {
        let Some(n) = doc.get_node(id) else { break };
        at = n.parent;
        if Some(id) == root || !n.is_element() {
            continue;
        }
        let scrolls = n.primary_styles().is_some_and(|s| {
            use style::values::computed::Overflow;
            matches!(s.clone_overflow_y(), Overflow::Auto | Overflow::Scroll)
        });
        let Some(r) = doc.get_client_bounding_rect(id).filter(|_| scrolls) else {
            continue;
        };
        let before = *n.scroll_offset();
        let (dx, dy) = (toward(x, r.x, r.width), toward(y, r.y, r.height));
        if dx != 0.0 || dy != 0.0 {
            doc.scroll_to(id, before.x + dx, before.y + dy, Instant);
            if doc.get_node(id).is_some_and(|n| *n.scroll_offset() != before) {
                doc.shell_provider.request_redraw();
                return true;
            }
        }
    }
    let Some(root) = root else { return false };
    let (w, h) = sel::viewport(doc);
    // At the edge of the window the pointer cannot go further.
    let near = |at: f64, size: f64| {
        let edge = if dragging { margin } else { 16.0 };
        if at < edge {
            (at - edge).max(-50.0)
        } else if at > size - edge {
            (at - size + edge).min(50.0)
        } else {
            0.0
        }
    };
    let (dx, dy) = (near(x, w), near(y, h));
    let before = doc.viewport_scroll();
    if dx != 0.0 || dy != 0.0 {
        doc.scroll_to(root, before.x + dx, before.y + dy, Instant);
        if doc.viewport_scroll() != before {
            doc.shell_provider.request_redraw();
            return true;
        }
    }
    false
}
