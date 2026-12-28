//! Selection, ranges, commands and transfers as scripts ask for them, by name.
//! For compiled pages; `krate-script` has its own functions over the same
//! operations. Nodes are `NodeId::as_u64` numbers.

use crate::editing::sel::{self, Toward, Unit};
use crate::editing::transfer::{Allowed, Bytes, Effect, FileItem, Format, Item, Mode, Transfer};
use crate::editing::{self, field, ranges, words, Editor};
use crate::events::{Change, Dispatcher, UserEvent, UserKind};
use crate::toplayer::{self, PopoverKind};
use blitz_dom::live::Place;
use blitz_dom::{BaseDocument, NodeId};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// The data stores scripts have an object for, by number.
#[derive(Default)]
pub struct Scripted {
    transfers: RefCell<HashMap<u32, Transfer>>,
    next: Cell<u32>,
}

/// What an operation answers: numbers, or strings and bytes.
#[derive(Default)]
pub struct Answer {
    pub numbers: Vec<f64>,
    pub items: Vec<Vec<u8>>,
    /// What the operation copied, for the system clipboard.
    pub copied: Option<Vec<Format>>,
}

fn number(n: f64) -> Answer {
    Answer {
        numbers: vec![n],
        ..Answer::default()
    }
}

fn numbers(n: Vec<f64>) -> Answer {
    Answer {
        numbers: n,
        ..Answer::default()
    }
}

fn texts<S: Into<String>>(all: impl IntoIterator<Item = S>) -> Answer {
    Answer {
        items: all.into_iter().map(|s| s.into().into_bytes()).collect(),
        ..Answer::default()
    }
}

fn nid(value: f64) -> NodeId {
    NodeId::from_u64(if value < 0.0 { 0 } else { value as u64 })
}

fn num(id: NodeId) -> f64 {
    id.as_u64() as f64
}

fn place(node: f64, offset: f64) -> Place {
    Place {
        node: nid(node),
        offset: offset.max(0.0) as usize,
    }
}

fn at(p: Place) -> Answer {
    numbers(vec![num(p.node), p.offset as f64])
}

fn root_of(doc: &BaseDocument, mut node: NodeId) -> NodeId {
    while let Some(up) = doc.get_node(node).and_then(|n| n.parent) {
        node = up;
    }
    node
}

/// Whether the operation reads layout, which the host has to bring up to date.
#[must_use]
pub fn needs_layout(name: &str) -> bool {
    matches!(
        name,
        "animRead" | "execOn" | "execValue" | "selText" | "selModify" | "caretAt" | "rangeRects" | "setSel"
    )
}

impl Scripted {
    fn add(&self, transfer: &Transfer) -> u32 {
        let mut all = self.transfers.borrow_mut();
        if let Some((n, _)) = all.iter().find(|(_, t)| t.same(transfer)) {
            return *n;
        }
        let n = self.next.get() + 1;
        self.next.set(n);
        all.insert(n, transfer.clone());
        n
    }

    /// The number scripts know a transfer by.
    pub fn transfer(&self, transfer: &Transfer) -> u32 {
        self.add(transfer)
    }

    fn get(&self, n: f64) -> Option<Transfer> {
        self.transfers.borrow().get(&(n as u32)).cloned()
    }

    /// One operation. `n` has the numbers and nodes among its arguments, `s`
    /// its strings and bytes, each in their order.
    pub fn call(
        &self,
        doc: &mut BaseDocument,
        out: &Dispatcher,
        time: f64,
        name: &str,
        n: &[f64],
        s: &[&[u8]],
    ) -> Answer {
        let (numbers_given, strings_given) = (n, s);
        let n = |i: usize| n.get(i).copied().unwrap_or(0.0);
        let text = |i: usize| String::from_utf8_lossy(s.get(i).copied().unwrap_or_default());
        let mut copied = None;
        let mut edit = |doc: &mut BaseDocument, what: &mut dyn FnMut(&mut Editor<'_>)| {
            let mut editor = Editor::new(doc, out, time);
            let nested = out.set_editing(true);
            what(&mut editor);
            out.set_editing(nested);
            if !nested {
                editor.note_selection();
            }
            copied = editing::take_outbox(editor.doc);
        };
        macro_rules! edit {
            (|$ed:ident| $body:expr) => {{
                let mut done = None;
                edit(doc, &mut |$ed| done = Some($body));
                done.expect("the edit ran")
            }};
        }
        let mut answer = match name {
            "selGet" => match sel::selection(doc) {
                Some((a, f)) => {
                    let back = sel::compare(doc, a, f) == std::cmp::Ordering::Greater;
                    let back = f64::from(u8::from(back));
                    numbers(vec![
                        num(a.node),
                        a.offset as f64,
                        num(f.node),
                        f.offset as f64,
                        back,
                    ])
                }
                None => Answer::default(),
            },
            "selSet" => {
                edit!(|ed| ed.select(place(n(0), n(1)), place(n(2), n(3))));
                Answer::default()
            }
            "selClear" => {
                edit!(|ed| sel::clear(ed.doc));
                Answer::default()
            }
            "selText" => {
                // While a field has the selection it is that of the field.
                if let Some(f) = editing::focused_field(doc) {
                    let range = field::selection(doc, f).map(|s| s.range());
                    let found = range.and_then(|r| field::text(doc, f).get(r));
                    texts([found.unwrap_or_default().to_string()])
                } else {
                    texts([sel::text(doc)])
                }
            }
            "selModify" => {
                let all = [
                    Toward::Forward,
                    Toward::Backward,
                    Toward::Left,
                    Toward::Right,
                ];
                let toward = all[(n(1).max(0.0) as usize).min(3)];
                if let Some(unit) = Unit::named(&text(0)) {
                    edit!(|ed| ed.modify(n(0) != 0.0, toward, unit));
                }
                Answer::default()
            }
            "selDelete" => {
                edit!(|ed| ed.delete_selection_of_page());
                Answer::default()
            }
            "place" => number(doc.living_mut().places.add(place(n(0), n(1))) as f64),
            "placeGet" => doc
                .living()
                .and_then(|l| l.places.get(n(0) as usize))
                .map_or_else(Answer::default, at),
            "placeSet" => {
                doc.living_mut()
                    .places
                    .set(n(0) as usize, place(n(1), n(2)));
                Answer::default()
            }
            "placeFree" => {
                doc.living_mut().places.remove(n(0) as usize);
                number(1.0)
            }
            "placeCompare" => {
                let (a, b) = (place(n(0), n(1)), place(n(2), n(3)));
                if root_of(doc, a.node) != root_of(doc, b.node) {
                    number(-2.0)
                } else {
                    number(sel::compare(doc, a, b) as i32 as f64)
                }
            }
            "anim" | "animRead" => crate::waapi::call(doc, numbers_given, strings_given),
            "length" => number(editing::length(doc, nid(n(0))) as f64),
            "rangeText" => texts([ranges::text(doc, place(n(0), n(1)), place(n(2), n(3)))]),
            "rangeDelete" => at(edit!(|ed| ed.range_delete(place(n(0), n(1)), place(n(2), n(3))))),
            "rangeExtract" => at(edit!(|ed| ed.range_extract(
                place(n(0), n(1)),
                place(n(2), n(3)),
                nid(n(4))
            ))),
            "rangeClone" => {
                edit!(|ed| ed.range_clone(place(n(0), n(1)), place(n(2), n(3)), nid(n(4))));
                Answer::default()
            }
            "rangeRects" => {
                let mut found = Vec::new();
                ranges::rects(doc, place(n(0), n(1)), place(n(2), n(3)), &mut found);
                numbers(found.into_iter().flatten().collect())
            }
            "replaceText" => {
                let node = nid(n(0));
                let whole = editing::length(doc, node);
                let offset = (n(1) as usize).min(whole);
                let count = (n(2) as usize).min(whole - offset);
                doc.mutate().replace_text(node, offset, count, &text(0));
                Answer::default()
            }
            "splitPlaces" => {
                let (node, offset, rest) = (nid(n(0)), n(1) as usize, nid(n(2)));
                let parent = doc.get_node(node).and_then(|n| n.parent);
                let index = editing::index_of(doc, node);
                if doc.living().is_some() {
                    let parent = parent.unwrap_or(node);
                    doc.living_mut()
                        .places
                        .split((node, offset), rest, (parent, index + 1));
                }
                Answer::default()
            }
            "mergePlaces" => {
                if doc.living().is_some() {
                    doc.living_mut()
                        .places
                        .merge(nid(n(0)), nid(n(1)), n(2) as usize);
                }
                Answer::default()
            }
            "caretAt" => {
                let scroll = doc.viewport_scroll();
                let (x, y) = (n(0), n(1));
                let hit = doc.hit((x + scroll.x) as f32, (y + scroll.y) as f32);
                let node = hit.and_then(|h| doc.nearest_non_anonymous_ancestor(h.node_id));
                node.and_then(|node| sel::scope_of(doc, node))
                    .and_then(|scope| editing::pointer::place_at(doc, scope, x as f32, y as f32))
                    .map_or_else(Answer::default, at)
            }
            "exec" => number(f64::from(u8::from(edit!(|ed| ed.exec(&text(0), &text(1)))))),
            "execEnabled" => number(f64::from(u8::from(edit!(|ed| ed.asked_enabled(&text(0)))))),
            "execOn" => number(f64::from(u8::from(edit!(|ed| ed.is_on(&text(0)))))),
            "execValue" => texts([edit!(|ed| ed.value_of(&text(0)))]),
            "execSupported" => number(f64::from(u8::from(Editor::supported(&text(0))))),
            "clicks" => number(f64::from(doc.click_count())),
            "setSel" => {
                let (id, back) = (nid(n(0)), n(3) != 0.0);
                let value = field::text(doc, id);
                let (a, b) = (
                    words::byte_of(value, n(1) as usize),
                    words::byte_of(value, n(2) as usize),
                );
                let (a, b) = if back { (b, a) } else { (a, b) };
                let before = field::selection(doc, id);
                edit!(|ed| {
                    field::select(ed.doc, id, a, b, true);
                    ed.close_typing();
                });
                number(f64::from(u8::from(before != field::selection(doc, id))))
            }
            "fieldSel" => {
                let id = nid(n(0));
                match field::selection(doc, id) {
                    Some(found) => {
                        let value = field::text(doc, id);
                        let range = found.range();
                        numbers(vec![
                            words::units(value, range.start) as f64,
                            words::units(value, range.end) as f64,
                            f64::from(u8::from(found.anchor > found.focus)),
                        ])
                    }
                    None => Answer::default(),
                }
            }
            "popKind" => match toplayer::popover_kind(doc, nid(n(0))) {
                Some(PopoverKind::Auto) => texts(["auto"]),
                Some(PopoverKind::Manual) => texts(["manual"]),
                Some(PopoverKind::Hint) => texts(["hint"]),
                None => Answer::default(),
            },
            "popOpen" => number(f64::from(u8::from(toplayer::popover_open(doc, nid(n(0)))))),
            "popSet" => {
                let invoker = (n(2) >= 0.0).then(|| nid(n(2)));
                toplayer::set_popover_open(doc, nid(n(0)), n(1) != 0.0, invoker);
                Answer::default()
            }
            "popAncestor" => number(toplayer::popover_ancestor(doc, nid(n(0))).map_or(-1.0, num)),
            "popHideUntil" => {
                let until = (n(0) >= 0.0).then(|| nid(n(0)));
                numbers(
                    toplayer::hide_until(doc, until)
                        .into_iter()
                        .map(num)
                        .collect(),
                )
            }
            // A handle to the files and how often they changed.
            "inputFiles" => match super::files::of(doc, nid(n(0))) {
                Some((files, times)) => numbers(vec![f64::from(self.add(&files)), f64::from(times)]),
                None => Answer::default(),
            },
            "pickFiles" => {
                super::files::ask(doc, nid(n(0)));
                Answer::default()
            }
            "popInvoked" => toplayer::invoked(doc, nid(n(0)))
                .map_or_else(Answer::default, |(target, action)| {
                    texts([num(target).to_string(), action])
                }),
            "topLayer" => numbers(toplayer::items(doc).into_iter().map(num).collect()),
            "isModal" => number(f64::from(u8::from(toplayer::is_modal(doc, nid(n(0)))))),
            "setPrevFocus" => {
                let previous = (n(1) >= 0.0).then(|| nid(n(1)));
                toplayer::set_previous_focus(doc, nid(n(0)), previous);
                Answer::default()
            }
            "takePrevFocus" => {
                number(toplayer::take_previous_focus(doc, nid(n(0))).map_or(-1.0, num))
            }
            "autofocusIn" => number(toplayer::autofocus_target(doc, nid(n(0))).map_or(-1.0, num)),
            _ => self.data(name, &n, &text, s),
        };
        answer.copied = copied;
        answer
    }

    /// The operations on the data of clipboards and drags.
    fn data<'a>(
        &self,
        name: &str,
        n: &dyn Fn(usize) -> f64,
        text: &dyn Fn(usize) -> std::borrow::Cow<'a, str>,
        s: &[&[u8]],
    ) -> Answer {
        match name {
            "dtNew" => number(f64::from(self.add(&Transfer::default()))),
            "dtFree" => {
                self.transfers.borrow_mut().remove(&(n(0) as u32));
                Answer::default()
            }
            "dtTypes" => texts(self.get(n(0)).map(|t| t.types()).unwrap_or_default()),
            "dtGet" => texts([self
                .get(n(0))
                .map(|t| t.text(&text(0)))
                .unwrap_or_default()]),
            "dtSet" => {
                if let Some(t) = self.get(n(0)) {
                    t.set_text(&text(0), &text(1));
                }
                Answer::default()
            }
            "dtClear" => {
                if let Some(t) = self.get(n(0)) {
                    t.clear((!s.is_empty()).then(|| text(0)).as_deref());
                }
                Answer::default()
            }
            "dtEffects" => texts(self.get(n(0)).map_or_else(Vec::new, |t| {
                let t = t.get();
                vec![t.drop_effect.name(), t.allowed.name()]
            })),
            "dtSetEffect" => {
                if let Some(t) = self.get(n(0)) {
                    if n(1) == 0.0 {
                        if let Some(effect) = Effect::named(&text(0)) {
                            t.get_mut().drop_effect = effect;
                        }
                    } else if t.get().mode == Mode::ReadWrite
                        && let Some(allowed) = Allowed::named(&text(0))
                    {
                        t.get_mut().allowed = allowed;
                    }
                }
                Answer::default()
            }
            // Kind and type of each item.
            "dtItems" => {
                let Some(t) = self.get(n(0)) else {
                    return Answer::default();
                };
                let t = t.get();
                if t.mode == Mode::Gone {
                    return Answer::default();
                }
                texts(t.items.iter().flat_map(|i| match i {
                    Item::Text { mime, .. } => ["string".to_string(), mime.clone()],
                    Item::File(f) => ["file".to_string(), f.mime.clone()],
                }))
            }
            "dtRemove" => {
                if let Some(t) = self.get(n(0)) {
                    let mut t = t.get_mut();
                    if t.mode == Mode::ReadWrite && (n(1) as usize) < t.items.len() {
                        t.items.remove(n(1) as usize);
                    }
                }
                Answer::default()
            }
            // Name, type, size, time of change and token of a file; nothing
            // while it is protected.
            "dtFile" => {
                let Some(t) = self.get(n(0)) else {
                    return Answer::default();
                };
                let t = t.get();
                if matches!(t.mode, Mode::Protected | Mode::Gone) {
                    return Answer::default();
                }
                match t.items.get(n(1) as usize) {
                    Some(Item::File(f)) => {
                        let (size, changed) = f.facts();
                        texts([
                            f.name.clone(),
                            f.mime.clone(),
                            size.to_string(),
                            changed.to_string(),
                            f.token.to_string(),
                        ])
                    }
                    _ => Answer::default(),
                }
            }
            // The file outlives the event it came with.
            "dtFileKeep" => {
                let file = self
                    .get(n(0))
                    .and_then(|t| match t.get().items.get(n(1) as usize) {
                        Some(Item::File(f)) => Some(f.clone()),
                        _ => None,
                    });
                number(file.map_or(0.0, |file| {
                    let kept = Transfer::of(vec![Item::File(file)], Mode::ReadOnly);
                    f64::from(self.add(&kept))
                }))
            }
            "dtFileBytes" => {
                let bytes = self.get(n(0)).and_then(|t| match t.get().items.first() {
                    Some(Item::File(f)) => f.read().ok(),
                    _ => None,
                });
                Answer {
                    items: bytes.into_iter().collect(),
                    ..Answer::default()
                }
            }
            "dtAddFile" => {
                if let Some(t) = self.get(n(0)) {
                    let mut t = t.get_mut();
                    if t.mode == Mode::ReadWrite {
                        t.items.push(Item::File(FileItem {
                            name: text(0).into_owned(),
                            mime: text(1).into_owned(),
                            bytes: Bytes::Here(Rc::new(
                                s.get(2).copied().unwrap_or_default().to_vec(),
                            )),
                            token: n(1) as u32,
                        }));
                    }
                }
                Answer::default()
            }
            "dtImage" => {
                if let Some(t) = self.get(n(0)) {
                    t.get_mut().image = Some((nid(n(1)), n(2) as f32, n(3) as f32));
                }
                Answer::default()
            }
            _ => Answer::default(),
        }
    }
}

impl Scripted {
    /// A [`UserEvent`] as compiled logic is told it: the numbers start with the
    /// kind, the target and the flags (bubbles 1, cancelable 2, top 4), the
    /// strings with what the kind has; the name goes beside them.
    pub fn told(&self, event: &UserEvent<'_>, top: bool) -> (Vec<f64>, Vec<Vec<u8>>) {
        let flags = u8::from(event.bubbles)
            | u8::from(event.cancelable) << 1
            | u8::from(top) << 2;
        let mut n = vec![0.0, num(event.target), f64::from(flags)];
        let mut s: Vec<Vec<u8>> = Vec::new();
        let node = |id: Option<NodeId>| id.map_or(-1.0, num);
        n[0] = match event.kind {
            UserKind::Plain => 0.0,
            UserKind::Later => 1.0,
            UserKind::Input {
                input_type,
                data,
                transfer,
                composing,
                ranges,
            } => {
                n.push(f64::from(u8::from(composing)));
                n.push(f64::from(u8::from(data.is_some())));
                n.push(transfer.map_or(-1.0, |t| f64::from(self.add(t))));
                for (a, b) in ranges {
                    let flat = [num(a.node), a.offset as f64, num(b.node), b.offset as f64];
                    n.extend(flat);
                }
                s.push(input_type.into());
                s.push(data.unwrap_or_default().into());
                2.0
            }
            UserKind::Clipboard(transfer) => {
                n.push(f64::from(self.add(transfer)));
                3.0
            }
            UserKind::Drag {
                x,
                y,
                buttons,
                mods,
                related,
                transfer,
            } => {
                n.push(f64::from(self.add(transfer)));
                n.extend([
                    f64::from(x),
                    f64::from(y),
                    f64::from(buttons),
                    f64::from(mods),
                    node(related),
                ]);
                4.0
            }
            // Six numbers and two strings for each.
            UserKind::Changes(changes) => {
                for change in changes {
                    let (numbers, a, b) = match change {
                        Change::Insert {
                            node: id,
                            parent,
                            previous,
                            next,
                        } => (
                            [0.0, num(*id), num(*parent), node(*previous), node(*next)],
                            None,
                            None,
                        ),
                        Change::Remove {
                            node: id,
                            parent,
                            previous,
                            next,
                        } => (
                            [1.0, num(*id), num(*parent), node(*previous), node(*next)],
                            None,
                            None,
                        ),
                        Change::Text {
                            node: id, whole, ..
                        } => ([2.0, num(*id), -1.0, -1.0, -1.0], Some(whole), None),
                        Change::Attribute {
                            node: id,
                            name,
                            old,
                            ..
                        } => ([3.0, num(*id), -1.0, -1.0, -1.0], Some(name), old.as_ref()),
                    };
                    n.extend(numbers);
                    n.push(f64::from(u8::from(b.is_some())));
                    s.push(a.map_or_else(Vec::new, |a| a.clone().into_bytes()));
                    s.push(b.map_or_else(Vec::new, |b| b.clone().into_bytes()));
                }
                5.0
            }
            UserKind::Submit => 6.0,
        };
        (n, s)
    }
}
