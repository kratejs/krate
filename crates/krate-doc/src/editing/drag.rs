//! Dragging, inside a page and across its edges: the events in their order, what may be
//! dropped where, and what a drop does to text.

use super::files;
use super::field;
use super::flow::{self};
use super::pointer::{ancestor, draggable, in_field, position_at, Held};
use super::sel;
use super::transfer::{Allowed, Bytes, Effect, FileItem, Format, Item, Mode, Transfer, HTML, TEXT, URIS};
use super::undo::Join;
use super::{host_of, html, is_editable, is_field, rich, Edit, Editor};
use crate::events::{UserEvent, UserKind, MOD_CTRL, MOD_SHIFT};
use blitz_dom::live::Place;
use blitz_dom::{BaseDocument, NodeId};

/// A drag that is going on.
pub(crate) struct Drag {
    /// What is dragged; `None` for what comes from another program.
    pub source: Option<NodeId>,
    /// What the source put into it.
    given: Transfer,
    /// What the elements under the pointer see of it.
    shown: Transfer,
    pub over: Option<NodeId>,
    /// What a drop would do where the pointer is.
    pub effect: Effect,
    /// Selected text that can be moved from where it is.
    text: Option<Source>,
    at: (f32, f32),
    mods: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    Field(NodeId, usize, usize),
    Page(Place, Place),
}

/// What a window needs to take a drag to other programs.
#[derive(Clone, Debug)]
pub struct DragOut {
    pub formats: Vec<Format>,
    pub allowed: Allowed,
    /// The element to show at the pointer.
    pub image: Option<NodeId>,
    /// Where in that the pointer is.
    pub hot: (f32, f32),
}

/// The formats in the order the elements under the pointer see them.
pub(super) fn sorted(items: &[Item]) -> Vec<Item> {
    let rank = |i: &Item| match i {
        Item::Text { mime, .. } => match mime.as_str() {
            TEXT => 0,
            URIS => 1,
            HTML => 2,
            _ => 3,
        },
        Item::File(_) => 4,
    };
    let mut items = items.to_vec();
    items.sort_by_key(rank);
    items
}

fn default_effect(allowed: Allowed, mods: u32) -> Effect {
    let wanted = match (mods & MOD_CTRL != 0, mods & MOD_SHIFT != 0) {
        (true, true) => Some(Effect::Link),
        (true, false) => Some(Effect::Copy),
        (false, true) => Some(Effect::Move),
        _ => None,
    };
    let order = [Effect::Copy, Effect::Move, Effect::Link];
    let any = order.into_iter().find(|e| allowed.has(*e)).unwrap_or(Effect::None);
    wanted.filter(|w| allowed.has(*w)).unwrap_or(any)
}

impl Editor<'_> {
    fn drag_event(&mut self, name: &'static str, target: NodeId, related: Option<NodeId>, own: bool) -> bool {
        let Some(drag) = &self.state().drag else { return true };
        let (x, y) = drag.at;
        let transfer = if own { drag.given.clone() } else { drag.shown.clone() };
        let mods = drag.mods;
        self.tell(&UserEvent {
            target,
            name,
            bubbles: true,
            cancelable: !matches!(name, "dragleave" | "dragend"),
            kind: UserKind::Drag {
                x,
                y,
                buttons: u8::from(name != "dragend"),
                mods,
                related,
                transfer: &transfer,
            },
        })
    }

    /// The pointer has moved far enough from a press on something that can be dragged.
    /// True when the drag goes on.
    pub fn start_drag(&mut self, mods: u32) -> bool {
        self.flush();
        let (what, at, inside) = {
            let p = &self.state().press;
            (p.what, p.at, p.inside)
        };
        let Held::Drag(node) = what else { return false };
        self.state().press.what = Held::Nothing;
        if self.doc.get_node(node).is_none() {
            return false;
        }
        let (items, text) = if inside { self.selected_items(node) } else { (items_of(self.doc, node), None) };
        let given = Transfer::of(items, Mode::ReadWrite);
        // The element that says it can be dragged goes before the selection it is in.
        let source = if inside && !is_field(self.doc, node) {
            let scroll = self.doc.viewport_scroll();
            let hit = self.doc.hit(at.0 + scroll.x as f32, at.1 + scroll.y as f32);
            let pressed = hit.and_then(|h| self.doc.nearest_non_anonymous_ancestor(h.node_id));
            pressed.and_then(|n| draggable(self.doc, n)).unwrap_or(node)
        } else {
            node
        };
        if source != node {
            given.get_mut().items = items_of(self.doc, source);
        }
        self.state().drag = Some(Drag {
            source: Some(source),
            given: given.clone(),
            shown: Transfer::default(),
            over: None,
            effect: Effect::None,
            text: text.filter(|_| source == node),
            at,
            mods,
        });
        if !self.drag_event("dragstart", source, None, true) || self.state().drag.is_none() {
            self.state().drag = None;
            return false;
        }
        given.set_mode(Mode::Protected);
        let allowed = {
            let data = given.get();
            Allowed {
                unset: false,
                ..data.allowed
            }
        };
        let shown = Transfer::of(
            sorted(&given.get().items).into_iter().filter(|i| !matches!(i, Item::File(f) if f.token == PICTURE)).collect(),
            Mode::Protected,
        );
        shown.get_mut().allowed = allowed;
        if let Some(drag) = &mut self.state().drag {
            drag.shown = shown;
        }
        // The press will not be a click any more.
        self.doc.forget_press();
        true
    }

    /// Tells the element under the pointer.
    pub fn drag_begins(&mut self) {
        let (now, mods) = (self.state().press.now, self.state().press.mods);
        self.drag_over(now.0, now.1, mods);
    }

    /// What a window takes to other programs, once when a drag starts.
    pub fn drag_out(&mut self) -> Option<DragOut> {
        let drag = self.state().drag.as_ref()?;
        let source = drag.source?;
        let (given, at) = (drag.given.clone(), drag.at);
        let mut formats = given.formats();
        for f in &mut formats {
            // Other programs take addresses in lines.
            if f.name == URIS && !f.data.ends_with(b"\n") {
                f.data.extend(b"\r\n");
            }
        }
        let data = given.get();
        let element = self.doc.get_node(source).filter(|n| n.is_element()).map(|n| n.id);
        let image = data.image.map(|(n, ..)| n).or(element);
        let r = image.and_then(|n| self.doc.get_client_bounding_rect(n));
        let hot = match data.image {
            Some((_, x, y)) => (x, y),
            None => r.map_or((0.0, 0.0), |r| (at.0 - r.x as f32, at.1 - r.y as f32)),
        };
        Some(DragOut {
            formats,
            allowed: data.allowed,
            image,
            hot,
        })
    }

    /// The elements that can be dropped on begin to hear of what another program drags.
    /// Only the types are known.
    pub fn drag_enters(&mut self, types: &[String], allowed: Allowed) {
        if self.state().drag.is_some() {
            return;
        }
        let items = types.iter().map(|t| {
            if t == URIS && !types.iter().any(|t| t == TEXT || t == HTML) || t.starts_with("image/") {
                Item::File(FileItem {
                    name: String::new(),
                    mime: String::new(),
                    bytes: Bytes::Here(std::rc::Rc::default()),
                    token: 0,
                })
            } else {
                Item::Text {
                    mime: t.clone(),
                    data: String::new(),
                }
            }
        });
        let shown = Transfer::of(sorted(&items.collect::<Vec<_>>()), Mode::Protected);
        shown.get_mut().allowed = Allowed { unset: false, ..allowed };
        self.state().drag = Some(Drag {
            source: None,
            given: Transfer::default(),
            shown,
            over: None,
            effect: Effect::None,
            text: None,
            at: (0.0, 0.0),
            mods: 0,
        });
    }

    pub fn dragging(&self) -> bool {
        super::state(self.doc).is_some_and(|s| s.drag.is_some())
    }

    fn under(&self, x: f32, y: f32) -> Option<NodeId> {
        let (w, h) = sel::viewport(self.doc);
        if x < 0.0 || y < 0.0 || f64::from(x) >= w || f64::from(y) >= h {
            return None;
        }
        let scroll = self.doc.viewport_scroll();
        let hit = self.doc.hit(x + scroll.x as f32, y + scroll.y as f32);
        let node = hit.and_then(|h| self.doc.nearest_non_anonymous_ancestor(h.node_id));
        node.or_else(|| self.doc.try_root_element().map(|n| n.id))
    }

    /// The pointer is at a place of the viewport with what it drags. The result is what a
    /// drop would do there.
    pub fn drag_over(&mut self, x: f32, y: f32, mods: u32) -> Effect {
        self.flush();
        let Some(drag) = &mut self.state().drag else {
            return Effect::None;
        };
        drag.at = (x, y);
        drag.mods = mods;
        let source = drag.source;
        if let Some(source) = source {
            if self.doc.get_node(source).is_some() {
                drag_effect(self, true, Effect::None);
                self.drag_event("drag", source, None, true);
            }
            if !self.dragging() {
                return Effect::None;
            }
        }
        let target = self.under(x, y);
        let old = self.state().drag.as_ref().and_then(|d| d.over);
        let old = old.filter(|o| self.doc.get_node(*o).is_some());
        if target != old {
            if let Some(drag) = &mut self.state().drag {
                drag.over = target;
            }
            if let Some(target) = target {
                self.default_effect();
                let took = !self.drag_event("dragenter", target, old, false);
                self.judge(target, took);
            } else if let Some(drag) = &mut self.state().drag {
                drag.effect = Effect::None;
            }
            if let Some(old) = old {
                drag_effect(self, false, Effect::None);
                self.drag_event("dragleave", old, target, false);
            }
        } else if let Some(target) = target {
            self.default_effect();
            let took = !self.drag_event("dragover", target, None, false);
            self.judge(target, took);
        }
        let effect = self.state().drag.as_ref().map_or(Effect::None, |d| d.effect);
        self.show_effect(effect);
        effect
    }

    /// Every event starts with what the source would like best.
    fn default_effect(&mut self) {
        let Some(drag) = &self.state().drag else { return };
        let allowed = drag.shown.get().allowed;
        let effect = default_effect(allowed, drag.mods);
        drag_effect(self, false, effect);
    }

    /// What a drop would do after an element heard of it.
    fn judge(&mut self, target: NodeId, took: bool) {
        let Some(drag) = &self.state().drag else { return };
        let (allowed, chosen) = {
            let data = drag.shown.get();
            (data.allowed, data.drop_effect)
        };
        let (text, mods) = (drag.text, drag.mods);
        let has_files = !files_of(&drag.shown).is_empty();
        let has_text = drag.shown.types().iter().any(|t| t == TEXT || t == HTML || t == URIS);
        let effect = if took {
            if allowed.has(chosen) { chosen } else { Effect::None }
        } else if has_files && files::takes_files(self.doc, target) {
            default_effect(allowed, mods)
        } else if has_text && takes_text(self.doc, target) {
            let moves = text.is_some_and(|t| moves_from(self.doc, t)) && mods & MOD_CTRL == 0;
            if moves && allowed.moves { Effect::Move } else { default_effect(allowed, mods) }
        } else {
            Effect::None
        };
        if let Some(drag) = &mut self.state().drag {
            drag.effect = effect;
        }
        if !took && effect != Effect::None {
            self.show_drop_caret(target);
        }
    }

    fn show_drop_caret(&mut self, _target: NodeId) {
        self.redraw();
    }

    fn show_effect(&mut self, effect: Effect) {
        use cursor_icon::CursorIcon;
        let icon = match effect {
            Effect::None => CursorIcon::NoDrop,
            Effect::Copy => CursorIcon::Copy,
            Effect::Link => CursorIcon::Alias,
            Effect::Move => CursorIcon::Grabbing,
        };
        self.doc.shell_provider.set_cursor(Some(icon));
    }

    /// The button went up over the page. `data` is what another program dragged. The
    /// result is what was done.
    pub fn drop_here(&mut self, x: f32, y: f32, mods: u32, data: Option<Vec<Format>>) -> Effect {
        let effect = self.drag_over(x, y, mods);
        let Some(drag) = &self.state().drag else {
            return Effect::None;
        };
        let (over, text, own) = (drag.over, drag.text, drag.source.is_some());
        let Some(target) = over.filter(|_| effect != Effect::None) else {
            self.drag_leaves();
            self.end_drag(Effect::None);
            return Effect::None;
        };
        if let Some(data) = data {
            let whole = Transfer::from_formats(data, Mode::ReadOnly);
            let shown = drag.shown.clone();
            let items = sorted(&whole.get().items);
            shown.get_mut().items = items;
        }
        let shown = drag.shown.clone();
        shown.set_mode(Mode::ReadOnly);
        drag_effect(self, false, effect);
        let went = self.drag_event("drop", target, None, false);
        if went && files::takes_files(self.doc, target) {
            files::give(self.doc, target, files_of(&shown));
        } else if went && self.doc.get_node(target).is_some() && takes_text(self.doc, target) {
            self.drop_text(target, x, y, &shown, if own { text } else { None }, effect);
        }
        shown.set_mode(Mode::Gone);
        self.end_drag(effect);
        effect
    }

    /// The pointer left the page with what it drags.
    pub fn drag_leaves(&mut self) {
        let Some(drag) = &mut self.state().drag else { return };
        drag.effect = Effect::None;
        if let Some(over) = drag.over.take().filter(|o| self.doc.get_node(*o).is_some()) {
            drag_effect(self, false, Effect::None);
            self.drag_event("dragleave", over, None, false);
        }
        if self.state().drag.as_ref().is_some_and(|d| d.source.is_none()) {
            self.state().drag = None;
        }
    }

    /// The drag is over: `dragend` at its source.
    pub fn end_drag(&mut self, effect: Effect) {
        let source = self.state().drag.as_ref().and_then(|d| d.source);
        if let Some(source) = source.filter(|s| crate::dom::connected(self.doc, *s)) {
            drag_effect(self, true, effect);
            self.drag_event("dragend", source, None, true);
        }
        if let Some(drag) = self.state().drag.take() {
            drag.given.set_mode(Mode::Gone);
        }
        self.doc.shell_provider.set_cursor(None);
        self.doc.update_cursor();
        self.redraw();
    }

    /// Escape, or the system took the pointer.
    pub fn cancel_drag(&mut self) {
        let own = self.state().drag.as_ref().is_some_and(|d| d.source.is_some());
        if own {
            self.end_drag(Effect::None);
        } else {
            self.drag_leaves();
        }
    }

    fn selected_items(&mut self, node: NodeId) -> (Vec<Item>, Option<Source>) {
        if is_field(self.doc, node) {
            let Some(s) = field::selection(self.doc, node) else {
                return (Vec::new(), None);
            };
            let text = field::text(self.doc, node).get(s.range()).unwrap_or_default().to_owned();
            let items = vec![Item::Text { mime: TEXT.into(), data: text }];
            return (items, Some(Source::Field(node, s.range().start, s.range().end)));
        }
        let Some((a, b)) = sel::ordered(self.doc) else {
            return (Vec::new(), None);
        };
        let items = vec![
            Item::Text {
                mime: HTML.into(),
                data: html::between(self.doc, a, b),
            },
            Item::Text {
                mime: TEXT.into(),
                data: sel::text(self.doc),
            },
        ];
        (items, Some(Source::Page(a, b)))
    }

    /// Puts dropped text where the pointer is, and takes it from where it was.
    fn drop_text(&mut self, target: NodeId, x: f32, y: f32, data: &Transfer, from: Option<Source>, effect: Effect) {
        self.flush();
        let field = ancestor(self.doc, target, is_field);
        let host = host_of(self.doc, target);
        // The place is kept while the text goes from where it was.
        let field_at = field.and_then(|f| {
            let (tx, ty) = in_field(self.doc, f, x, y)?;
            let input = self.doc.get_node(f)?.element_data()?.text_input_data()?;
            let layout = input.editor.try_layout()?;
            Some(parley::Cursor::from_point(layout, tx, ty).index())
        });
        let mark = match (field, host) {
            (None, Some(host)) => {
                let flow = sel::flow(self.doc, host);
                let (at, _) = position_at(self.doc, &flow, x, y);
                let place = flow.place(self.doc, at, true);
                place.map(|p| self.doc.living_mut().places.add(p))
            }
            _ => None,
        };
        let moved = effect == Effect::Move && from.is_some_and(|s| moves_from(self.doc, s));
        let mut field_at = field_at;
        if moved {
            let edit = Edit {
                inner: true,
                ..Edit::new("deleteByDrag")
            };
            match from {
                Some(Source::Field(f, a, b)) => {
                    // A drop into itself changes nothing.
                    if field == Some(f) && field_at.is_some_and(|at| (a..=b).contains(&at)) {
                        return;
                    }
                    self.focus(f);
                    field::select(self.doc, f, a, b, false);
                    self.edit_field(f, a..b, "", &edit, Join::No);
                    if field == Some(f) {
                        field_at = field_at.map(|at| if at >= b { at - (b - a) } else { at });
                    }
                }
                Some(Source::Page(a, b)) => {
                    if let Some(at) = mark.and_then(|m| self.doc.living()?.places.get(m)) {
                        use std::cmp::Ordering::{Greater, Less};
                        if sel::compare(self.doc, at, a) != Less && sel::compare(self.doc, at, b) != Greater {
                            return;
                        }
                    }
                    if let Some(from) = host_of(self.doc, a.node) {
                        self.focus(from);
                        sel::set(self.doc, a, b);
                        self.edit_rich(from, None, &edit, Join::No, |_, at| at);
                    }
                }
                None => {}
            }
        }
        if let (Some(f), Some(at)) = (field, field_at) {
            self.focus(f);
            let before = field::text(self.doc, f).len();
            let join = match from {
                Some(Source::Page(a, _)) if host_of(self.doc, a.node).is_none() => Join::PageDrop,
                _ => Join::No,
            };
            if self.enter_transfer(data, "insertFromDrop", false, Some((at, join))) {
                let more = field::text(self.doc, f).len().saturating_sub(before);
                field::select(self.doc, f, at, at + more, true);
            }
        } else if let (Some(host), Some(mark)) = (host, mark) {
            self.focus(host);
            let places = &mut self.doc.living_mut().places;
            let at = places.get(mark);
            places.remove(mark);
            if let Some(at) = at {
                sel::set(self.doc, at, at);
                // What is dropped stays between these two.
                let start = self.doc.living_mut().places.add(at);
                let done = self.enter_transfer(data, "insertFromDrop", false, None);
                let from = self.doc.living().and_then(|l| l.places.get(start));
                self.doc.living_mut().places.remove(start);
                if let (true, Some(from), Some((_, to))) = (done, from, sel::selection(self.doc)) {
                    sel::set(self.doc, from, to);
                }
            }
        }
        if moved {
            self.state().undo.merge_last();
        }
    }
}

/// Sets what an event says a drop does: at the source, or at the element under the pointer.
fn drag_effect(ed: &mut Editor<'_>, own: bool, effect: Effect) {
    if let Some(drag) = &ed.state().drag {
        let transfer = if own { &drag.given } else { &drag.shown };
        transfer.get_mut().drop_effect = effect;
    }
}

fn takes_text(doc: &BaseDocument, target: NodeId) -> bool {
    match ancestor(doc, target, is_field) {
        Some(f) => field::writable(doc, f),
        None => is_editable(doc, target),
    }
}

fn files_of(transfer: &Transfer) -> Vec<FileItem> {
    let data = transfer.get();
    let files = data.items.iter().filter_map(|i| match i {
        Item::File(f) if f.token != PICTURE => Some(f.clone()),
        _ => None,
    });
    files.collect()
}

/// Whether text can be taken from where it is dragged from.
fn moves_from(doc: &BaseDocument, from: Source) -> bool {
    match from {
        Source::Field(f, ..) => doc.get_node(f).is_some() && field::writable(doc, f),
        Source::Page(a, b) => host_of(doc, a.node).is_some() && host_of(doc, a.node) == host_of(doc, b.node),
    }
}

/// Marks the file that a dragged image is for other programs.
const PICTURE: u32 = u32::MAX;

/// What an element is when it is dragged.
fn items_of(doc: &BaseDocument, node: NodeId) -> Vec<Item> {
    let text = |mime: &str, data: String| Item::Text { mime: mime.into(), data };
    let absolute = |name: &str| {
        let value = crate::dom::attribute(doc, node, name)?;
        Some(doc.base_url().join(&value).map_or(value, |u| u.to_string()))
    };
    let mut markup = String::new();
    crate::dom::outer_html(doc, node, &mut markup);
    if flow::is_link(doc, node) {
        let url = absolute("href").unwrap_or_default();
        return vec![text(URIS, url.clone()), text(TEXT, url), text(HTML, markup)];
    }
    if rich::tag(doc, node) == "img" {
        let url = absolute("src").unwrap_or_default();
        let picture = FileItem {
            name: "image".into(),
            mime: String::new(),
            bytes: Bytes::Here(std::rc::Rc::default()),
            token: PICTURE,
        };
        return vec![text(URIS, url), text(HTML, markup), Item::File(picture)];
    }
    Vec::new()
}
