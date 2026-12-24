//! Selecting, editing, the clipboard and dragging for scripts: thin functions over
//! `krate_doc::editing`, and its events on their way to the listeners of the page.

use crate::natives::{live_in, nid, num};
use crate::Shared;
use blitz_dom::live::Place;
use blitz_dom::{BaseDocument, NodeId};
use krate_doc::editing::sel::{self, Toward, Unit};
use krate_doc::editing::transfer::{Allowed, Bytes, Effect, FileItem, Format, Item, Mode, Transfer};
use krate_doc::editing::{self, dates, field, list, ranges, words, Editor};
use krate_doc::{Change, UserEvent, UserKind};
use rquickjs::function::Opt;
use rquickjs::{Ctx, Function, Object, TypedArray, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// The data stores scripts have an object for, by number.
#[derive(Default)]
pub(crate) struct Transfers {
    all: RefCell<HashMap<u32, Transfer>>,
    next: std::cell::Cell<u32>,
}

impl Transfers {
    fn add(&self, transfer: &Transfer) -> u32 {
        let mut all = self.all.borrow_mut();
        if let Some((n, _)) = all.iter().find(|(_, t)| t.same(transfer)) {
            return *n;
        }
        let n = self.next.get() + 1;
        self.next.set(n);
        all.insert(n, transfer.clone());
        n
    }

    fn get(&self, n: u32) -> Option<Transfer> {
        self.all.borrow().get(&n).cloned()
    }
}

fn place(node: f64, offset: f64) -> Place {
    Place {
        node: nid(node),
        offset: offset.max(0.0) as usize,
    }
}

fn out(p: Place) -> Vec<f64> {
    vec![num(p.node), p.offset as f64]
}

fn root_of(doc: &BaseDocument, mut node: NodeId) -> NodeId {
    while let Some(up) = doc.get_node(node).and_then(|n| n.parent) {
        node = up;
    }
    node
}

impl Shared {
    /// Runs something that selects or edits, and tells what became of the selection.
    pub(crate) fn edit<R>(&self, what: impl FnOnce(&mut Editor<'_>) -> R) -> R {
        let dispatcher = self.dispatcher.borrow().clone();
        let mut editor = Editor::new(self.doc(), &dispatcher, self.doc_time.get());
        let nested = dispatcher.set_editing(true);
        let done = what(&mut editor);
        dispatcher.set_editing(nested);
        if !nested {
            editor.note_selection();
        }
        // A script reads the clipboard right after it copied.
        if let Some(formats) = editing::take_outbox(self.doc()) {
            self.host.clipboard_write_formats(formats);
        }
        done
    }
}

/// The nodes that came or went, as the groups of wrappers they are in now: a list for the
/// document, led by 0, and one for each tree of its own, led by -1.
fn groups(s: &Shared, doc: &BaseDocument, changes: &[Change]) -> Vec<f64> {
    let live = s.live.borrow();
    let mut out = Vec::new();
    let mut roots: Vec<NodeId> = Vec::new();
    for change in changes {
        let (Change::Insert { node, .. } | Change::Remove { node, .. }) = change else {
            continue;
        };
        let root = root_of(doc, *node);
        if krate_doc::dom::connected(doc, *node) {
            out.push(0.0);
            live_in(doc, &live, *node, &mut out);
        } else if !roots.contains(&root) {
            roots.push(root);
        }
    }
    for root in roots {
        out.push(-1.0);
        live_in(doc, &live, root, &mut out);
        s.candidates.borrow_mut().push(root);
    }
    out
}

fn changes_out<'js>(ctx: &Ctx<'js>, changes: &[Change]) -> rquickjs::Result<rquickjs::Array<'js>> {
    let list = rquickjs::Array::new(ctx.clone())?;
    let id = |n: &Option<NodeId>| n.map_or(-1.0, num);
    for (i, change) in changes.iter().enumerate() {
        let one = rquickjs::Array::new(ctx.clone())?;
        match change {
            Change::Insert { node, parent, previous, next } | Change::Remove { node, parent, previous, next } => {
                one.set(0, i32::from(matches!(change, Change::Remove { .. })))?;
                one.set(1, num(*node))?;
                one.set(2, num(*parent))?;
                one.set(3, id(previous))?;
                one.set(4, id(next))?;
            }
            Change::Text { node, whole, .. } => {
                one.set(0, 2)?;
                one.set(1, num(*node))?;
                one.set(2, whole.as_str())?;
            }
            Change::Attribute { node, name, old, .. } => {
                one.set(0, 3)?;
                one.set(1, num(*node))?;
                one.set(2, name.as_str())?;
                one.set(3, old.as_deref())?;
            }
        }
        list.set(i, one)?;
    }
    Ok(list)
}

/// The document's hook for the events the engine does not know. True when a listener
/// prevented what comes next.
pub(crate) fn on_user(sh: &Rc<Shared>, event: &UserEvent<'_>, doc: &mut BaseDocument) -> bool {
    let regroup = match event.kind {
        UserKind::Changes(changes) => groups(sh, doc, changes),
        _ => Vec::new(),
    };
    let top = sh.depth.get() == 0;
    if matches!(event.kind, UserKind::Changes(_)) && top {
        sh.jobs_wait.set(true);
        sh.wake();
    }
    let s = sh.clone();
    let told = sh.enter(doc, |ctx| {
        let Some(f) = s.entry(ctx, |e| &e.user) else {
            return false;
        };
        let call = || -> rquickjs::Result<bool> {
            let o = Object::new(ctx.clone())?;
            o.set("target", num(event.target))?;
            o.set("type", event.name)?;
            o.set("bubbles", event.bubbles)?;
            o.set("cancelable", event.cancelable)?;
            o.set("top", top)?;
            let kind = match event.kind {
                UserKind::Plain => 0,
                UserKind::Later => 1,
                UserKind::Input {
                    input_type,
                    data,
                    transfer,
                    composing,
                    ranges,
                } => {
                    o.set("inputType", input_type)?;
                    o.set("data", data)?;
                    o.set("transfer", transfer.map(|t| s.transfers.add(t)))?;
                    o.set("composing", composing)?;
                    let flat = |(a, b): &(Place, Place)| [num(a.node), a.offset as f64, num(b.node), b.offset as f64];
                    let ranges: Vec<f64> = ranges.iter().flat_map(flat).collect();
                    o.set("ranges", ranges)?;
                    2
                }
                UserKind::Clipboard(transfer) => {
                    o.set("transfer", s.transfers.add(transfer))?;
                    3
                }
                UserKind::Drag {
                    x,
                    y,
                    buttons,
                    mods,
                    related,
                    transfer,
                } => {
                    o.set("x", f64::from(x))?;
                    o.set("y", f64::from(y))?;
                    o.set("buttons", i32::from(buttons))?;
                    o.set("mods", mods)?;
                    o.set("related", related.map_or(-1.0, num))?;
                    o.set("transfer", s.transfers.add(transfer))?;
                    4
                }
                UserKind::Changes(changes) => {
                    o.set("groups", regroup)?;
                    o.set("changes", changes_out(ctx, changes)?)?;
                    5
                }
                UserKind::Submit => 6,
            };
            o.set("kind", kind)?;
            f.call::<_, bool>((o,))
        };
        match call() {
            Ok(prevented) => prevented,
            Err(e) => {
                let (message, stack) = crate::caught(ctx, e);
                s.log(crate::Level::Error, format!("Uncaught {message}"), stack);
                false
            }
        }
    });
    told.unwrap_or(false)
}

/// The place in the text at a point of the viewport.
fn caret_at(s: &Shared, x: f64, y: f64) -> Vec<f64> {
    s.flush();
    let doc = s.doc();
    let scroll = doc.viewport_scroll();
    let hit = doc.hit((x + scroll.x) as f32, (y + scroll.y) as f32);
    let Some(node) = hit.and_then(|h| doc.nearest_non_anonymous_ancestor(h.node_id)) else {
        return Vec::new();
    };
    let Some(scope) = sel::scope_of(doc, node) else {
        return Vec::new();
    };
    editing::pointer::place_at(doc, scope, x as f32, y as f32).map_or_else(Vec::new, out)
}

/// The rectangles of a range, as `getClientRects` lists them: each text on each of its
/// lines, and the elements that are whole in it.
fn rects(s: &Shared, a: Place, b: Place) -> Vec<f64> {
    s.flush();
    let doc = s.doc();
    let mut out = Vec::new();
    ranges::rects(doc, a, b, &mut out);
    out.into_iter().flatten().collect()
}

pub(crate) fn install<'js>(ctx: &Ctx<'js>, sh: &Rc<Shared>, o: &Object<'js>) -> rquickjs::Result<()> {
    macro_rules! def {
        ($name:literal, |$s:ident $(, $a:ident : $t:ty)*| -> $r:ty $body:block) => {{
            let $s = sh.clone();
            o.set($name, Function::new(ctx.clone(), move |$($a: $t),*| -> $r { $body })?)?;
        }};
        ($name:literal, |$s:ident $(, $a:ident : $t:ty)*| $body:expr) => {{
            let $s = sh.clone();
            o.set($name, Function::new(ctx.clone(), move |$($a: $t),*| $body)?)?;
        }};
    }

    // The selection of the page.
    def!("selGet", |s| -> Vec<f64> {
        match sel::selection(s.doc()) {
            Some((a, f)) => {
                let back = sel::compare(s.doc(), a, f) == std::cmp::Ordering::Greater;
                vec![num(a.node), a.offset as f64, num(f.node), f.offset as f64, f64::from(u8::from(back))]
            }
            None => Vec::new(),
        }
    });
    def!("selSet", |s, a: f64, ao: f64, f: f64, fo: f64| {
        s.edit(|ed| ed.select(place(a, ao), place(f, fo)))
    });
    def!("selClear", |s| s.edit(|ed| sel::clear(ed.doc)));
    def!("selText", |s| -> String {
        s.flush();
        let doc = s.doc();
        // While a field has the selection it is that of the field.
        if let Some(f) = editing::focused_field(doc) {
            let range = field::selection(doc, f).map(|s| s.range());
            return range.and_then(|r| field::text(doc, f).get(r)).unwrap_or_default().to_string();
        }
        sel::text(doc)
    });
    def!("selModify", |s, extend: i32, toward: i32, unit: String| {
        let toward = [Toward::Forward, Toward::Backward, Toward::Left, Toward::Right][toward.clamp(0, 3) as usize];
        if let Some(unit) = Unit::named(&unit) {
            s.edit(|ed| ed.modify(extend != 0, toward, unit));
        }
    });
    def!("selDelete", |s| s.edit(|ed| ed.delete_selection_of_page()));
    def!("caretAt", |s, x: f64, y: f64| -> Vec<f64> { caret_at(&s, x, y) });

    // Places that move with the document, for ranges.
    def!("place", |s, node: f64, offset: f64| -> f64 {
        s.doc().living_mut().places.add(place(node, offset)) as f64
    });
    def!("placeGet", |s, at: f64| -> Vec<f64> {
        s.doc().living().and_then(|l| l.places.get(at as usize)).map_or_else(Vec::new, out)
    });
    def!("placeSet", |s, at: f64, node: f64, offset: f64| {
        s.doc().living_mut().places.set(at as usize, place(node, offset))
    });
    // From a finalizer: the document may not be in scope.
    def!("placeFree", |s, at: f64| -> i32 {
        if s.has_doc() {
            s.doc().living_mut().places.remove(at as usize);
            return 1;
        }
        0
    });
    def!("placeCompare", |s, a: f64, ao: f64, b: f64, bo: f64| -> i32 {
        let doc = s.doc();
        if root_of(doc, nid(a)) != root_of(doc, nid(b)) {
            return -2;
        }
        sel::compare(doc, place(a, ao), place(b, bo)) as i32
    });
    def!("length", |s, node: f64| -> f64 { editing::length(s.doc(), nid(node)) as f64 });
    def!("rangeText", |s, a: f64, ao: f64, b: f64, bo: f64| -> String {
        ranges::text(s.doc(), place(a, ao), place(b, bo))
    });
    def!("rangeDelete", |s, a: f64, ao: f64, b: f64, bo: f64| -> Vec<f64> {
        out(s.edit(|ed| ed.range_delete(place(a, ao), place(b, bo))))
    });
    def!("rangeExtract", |s, a: f64, ao: f64, b: f64, bo: f64, into: f64| -> Vec<f64> {
        out(s.edit(|ed| ed.range_extract(place(a, ao), place(b, bo), nid(into))))
    });
    def!("rangeClone", |s, a: f64, ao: f64, b: f64, bo: f64, into: f64| {
        s.edit(|ed| ed.range_clone(place(a, ao), place(b, bo), nid(into)))
    });
    def!("rangeRects", |s, a: f64, ao: f64, b: f64, bo: f64| -> Vec<f64> {
        rects(&s, place(a, ao), place(b, bo))
    });
    def!("replaceText", |s, node: f64, offset: f64, count: f64, text: String| {
        let doc = s.doc();
        let node = nid(node);
        let whole = editing::length(doc, node);
        let offset = (offset as usize).min(whole);
        let count = (count as usize).min(whole - offset);
        doc.mutate().replace_text(node, offset, count, &text);
    });
    // `splitText`: the places after the cut go with the text there.
    def!("splitPlaces", |s, node: f64, offset: f64, rest: f64| {
        let doc = s.doc();
        let (node, rest) = (nid(node), nid(rest));
        let parent = doc.get_node(node).and_then(|n| n.parent);
        let index = editing::index_of(doc, node);
        if doc.living().is_some() {
            let parent = parent.unwrap_or(node);
            doc.living_mut().places.split((node, offset as usize), rest, (parent, index + 1));
        }
    });
    def!("mergePlaces", |s, from: f64, into: f64, by: f64| {
        if s.doc().living().is_some() {
            s.doc().living_mut().places.merge(nid(from), nid(into), by as usize);
        }
    });

    // Commands.
    def!("exec", |s, name: String, value: String| -> bool { s.edit(|ed| ed.exec(&name, &value)) });
    def!("execEnabled", |s, name: String| -> bool { s.edit(|ed| ed.asked_enabled(&name)) });
    def!("execOn", |s, name: String| -> bool {
        s.flush();
        s.edit(|ed| ed.is_on(&name))
    });
    def!("execValue", |s, name: String| -> String {
        s.flush();
        s.edit(|ed| ed.value_of(&name))
    });
    def!("execSupported", |_s, name: String| -> bool { Editor::supported(&name) });

    // Fields.
    def!("fieldSel", |s, id: f64| -> Vec<f64> {
        let doc = s.doc();
        let id = nid(id);
        let Some(found) = field::selection(doc, id) else {
            return Vec::new();
        };
        let text = field::text(doc, id);
        let range = found.range();
        vec![
            words::units(text, range.start) as f64,
            words::units(text, range.end) as f64,
            f64::from(u8::from(found.anchor > found.focus)),
        ]
    });
    // A handle to what the user gave a file input, and how often that changed.
    def!("inputFiles", |s, id: f64| -> Vec<f64> {
        let found = krate_doc::editing::files::of(s.doc(), nid(id));
        found.map_or_else(Vec::new, |(files, times)| {
            vec![f64::from(s.transfers.add(&files)), f64::from(times)]
        })
    });
    def!("pickFiles", |s, id: f64| { krate_doc::editing::files::ask(s.doc(), nid(id)) });
    def!("setSel", |s, id: f64, start: f64, end: f64, back: i32| -> bool {
        let id = nid(id);
        if field::selection(s.doc(), id).is_none() {
            s.flush();
        }
        let text = field::text(s.doc(), id);
        let (a, b) = (words::byte_of(text, start as usize), words::byte_of(text, end as usize));
        let (a, b) = if back != 0 { (b, a) } else { (a, b) };
        let before = field::selection(s.doc(), id);
        s.edit(|ed| {
            field::select(ed.doc, id, a, b, true);
            ed.close_typing();
        });
        before != field::selection(s.doc(), id)
    });
    def!("stepped", |s, id: f64, text: String, by: f64| -> Option<String> {
        list::stepped(s.doc(), nid(id), &text, by)
    });
    def!("sanitize", |s, id: f64, kind: String, text: String| -> String {
        list::sanitized(s.doc(), nid(id), &kind, &text)
    });
    def!("numberValidity", |s, id: f64, kind: String, text: String| -> Vec<bool> {
        list::faults(s.doc(), nid(id), &kind, &text).to_vec()
    });
    def!("dateNumber", |_s, kind: String, text: String| -> f64 { dates::number(&kind, &text).unwrap_or(f64::NAN) });
    def!("dateText", |_s, kind: String, number: f64| -> String { dates::text(&kind, number) });
    def!("clipMayWrite", |s| -> bool { s.host.clipboard_may_write() });
    def!("clicks", |s| -> i32 { i32::from(s.doc().click_count()) });
    // What the pointer of the event is, see `krate_doc::pointer_code`.
    def!("pointer", |_s| -> f64 { krate_doc::pointer_code() });

    // The data of clipboards and drags.
    def!("dtNew", |s| -> u32 { s.transfers.add(&Transfer::default()) });
    def!("dtFree", |s, t: u32| {
        s.transfers.all.borrow_mut().remove(&t);
    });
    def!("dtTypes", |s, t: u32| -> Vec<String> { s.transfers.get(t).map(|t| t.types()).unwrap_or_default() });
    def!("dtGet", |s, t: u32, format: String| -> String {
        s.transfers.get(t).map(|t| t.text(&format)).unwrap_or_default()
    });
    def!("dtSet", |s, t: u32, format: String, text: String| {
        if let Some(t) = s.transfers.get(t) {
            t.set_text(&format, &text);
        }
    });
    def!("dtClear", |s, t: u32, format: Opt<String>| {
        if let Some(t) = s.transfers.get(t) {
            t.clear(format.0.as_deref());
        }
    });
    def!("dtEffects", |s, t: u32| -> Vec<String> {
        s.transfers.get(t).map_or_else(Vec::new, |t| {
            let t = t.get();
            vec![t.drop_effect.name().to_string(), t.allowed.name().to_string()]
        })
    });
    def!("dtSetEffect", |s, t: u32, allowed: i32, name: String| {
        let Some(t) = s.transfers.get(t) else { return };
        if allowed == 0 {
            if let Some(effect) = Effect::named(&name) {
                t.get_mut().drop_effect = effect;
            }
        } else if t.get().mode == Mode::ReadWrite {
            if let Some(allowed) = Allowed::named(&name) {
                t.get_mut().allowed = allowed;
            }
        }
    });
    // Kind and type of each item.
    def!("dtItems", |s, t: u32| -> Vec<String> {
        let Some(t) = s.transfers.get(t) else { return Vec::new() };
        let t = t.get();
        if t.mode == Mode::Gone {
            return Vec::new();
        }
        let of = |i: &Item| match i {
            Item::Text { mime, .. } => ["string".to_string(), mime.clone()],
            Item::File(f) => ["file".to_string(), f.mime.clone()],
        };
        t.items.iter().flat_map(of).collect()
    });
    def!("dtRemove", |s, t: u32, at: f64| {
        let Some(t) = s.transfers.get(t) else { return };
        let mut t = t.get_mut();
        if t.mode == Mode::ReadWrite && (at as usize) < t.items.len() {
            t.items.remove(at as usize);
        }
    });
    // Name, type, size, time of change and token of a file; nothing while it is protected.
    {
        let s = sh.clone();
        o.set(
            "dtFile",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>, t: u32, at: f64| -> rquickjs::Result<rquickjs::Array<'js>> {
                let a = rquickjs::Array::new(ctx)?;
                let Some(t) = s.transfers.get(t) else { return Ok(a) };
                let t = t.get();
                if matches!(t.mode, Mode::Protected | Mode::Gone) {
                    return Ok(a);
                }
                if let Some(Item::File(f)) = t.items.get(at as usize) {
                    let (size, changed) = f.facts();
                    a.set(0, f.name.as_str())?;
                    a.set(1, f.mime.as_str())?;
                    a.set(2, size as f64)?;
                    a.set(3, changed)?;
                    a.set(4, f.token)?;
                }
                Ok(a)
            })?,
        )?;
        let s = sh.clone();
        o.set(
            "dtFileKeep",
            Function::new(ctx.clone(), move |t: u32, at: f64| -> u32 {
                // The file outlives the event it came with.
                let file = s.transfers.get(t).and_then(|t| match t.get().items.get(at as usize) {
                    Some(Item::File(f)) => Some(f.clone()),
                    _ => None,
                });
                let Some(file) = file else { return 0 };
                s.transfers.add(&Transfer::of(vec![Item::File(file)], Mode::ReadOnly))
            })?,
        )?;
        let s = sh.clone();
        o.set(
            "dtFileBytes",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>, t: u32| -> rquickjs::Result<Option<TypedArray<'js, u8>>> {
                let t = s.transfers.get(t);
                let bytes = t.and_then(|t| match t.get().items.first() {
                    Some(Item::File(f)) => f.read().ok(),
                    _ => None,
                });
                bytes.map(|b| TypedArray::<u8>::new(ctx, b)).transpose()
            })?,
        )?;
        let s = sh.clone();
        o.set(
            "dtAddFile",
            Function::new(ctx.clone(), move |t: u32, name: String, mime: String, bytes: Value<'js>, token: u32| {
                let Some(t) = s.transfers.get(t) else { return };
                let mut t = t.get_mut();
                if t.mode == Mode::ReadWrite {
                    t.items.push(Item::File(FileItem {
                        name,
                        mime,
                        bytes: Bytes::Here(Rc::new(crate::natives::bytes_of(&bytes).unwrap_or_default())),
                        token,
                    }));
                }
            })?,
        )?;
        let s = sh.clone();
        o.set(
            "clipWriteFormats",
            Function::new(ctx.clone(), move |names: Vec<String>, data: Vec<Value<'js>>| {
                let formats = names.iter().zip(&data);
                let formats = formats.map(|(n, d)| Format::new(n, crate::natives::bytes_of(d).unwrap_or_default()));
                s.host.clipboard_write_formats(formats.collect());
            })?,
        )?;
        let s = sh.clone();
        o.set(
            "clipReadFormat",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String| -> rquickjs::Result<Option<TypedArray<'js, u8>>> {
                let found = s.host.clipboard_read_format(&name);
                found.map(|b| TypedArray::<u8>::new(ctx, b)).transpose()
            })?,
        )?;
    }
    def!("clipFormats", |s| -> Option<Vec<String>> { s.host.clipboard_formats() });
    def!("dtImage", |s, t: u32, node: f64, x: f64, y: f64| {
        if let Some(t) = s.transfers.get(t) {
            t.get_mut().image = Some((nid(node), x as f32, y as f32));
        }
    });
    Ok(())
}
