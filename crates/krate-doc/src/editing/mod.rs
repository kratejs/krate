//! Selecting and editing, as a user of a browser expects it: the selection of the page
//! and of its fields, typing, deleting and undoing, the clipboard, dragging, and list
//! boxes. Nothing here knows a window system or a script engine: input comes from
//! [`Doc`](crate::Doc), and [`Dispatcher::tell`] takes the events to whoever listens.
//!
//! The state is made when something is selected or edited first
//! (`BaseDocument::living_mut`), so that other pages pay nothing.

pub mod commands;
pub mod compose;
pub mod dates;
pub mod drag;
pub mod field;
pub mod files;
pub mod flow;
pub mod html;
pub mod list;
pub mod pointer;
pub mod ranges;
pub mod rich;
pub mod script;
pub mod sel;
pub mod transfer;
pub mod undo;
pub mod words;

use crate::events::{Dispatcher, UserEvent, UserKind};
use blitz_dom::live::Place;
use blitz_dom::{BaseDocument, NodeId};
use flow::Flow;
use std::rc::Rc;
use transfer::Transfer;

/// What is kept of a document in which something was selected or edited.
#[derive(Default)]
pub struct State {
    pub(crate) sel: sel::Kept,
    pub(crate) undo: undo::History,
    pub(crate) press: pointer::Press,
    pub(crate) drag: Option<drag::Drag>,
    pub(crate) list: list::Lists,
    /// Styles for what is typed next, on or off, by the name of their command.
    pub(crate) style: Vec<(&'static str, bool)>,
    pub(crate) composing: Option<compose::Composing>,
    /// What the user gave the file inputs, those that have new ones, and the
    /// one that wants a dialog.
    pub(crate) files: Vec<files::Given>,
    pub(crate) given: Vec<NodeId>,
    pub(crate) pick: Option<NodeId>,
    /// What the clipboard of the system gets.
    pub(crate) outbox: Option<Vec<transfer::Format>>,
    /// Somebody wants what is on it; `true` for its text alone.
    pub(crate) paste_asked: Option<bool>,
    flows: Vec<(u64, Rc<Flow>)>,
    /// What scripts were told of the selection last.
    told: Told,
    /// Selection of the last field to lose focus without another field taking it.
    blurred_field: Option<(NodeId, usize, usize)>,
    /// It has moved since, even if it is there again.
    moved: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Told {
    page: Option<(Place, Place)>,
    field: Option<(NodeId, usize, usize)>,
}

pub fn state(doc: &BaseDocument) -> Option<&State> {
    doc.living()?.state.as_ref()?.downcast_ref()
}

pub fn state_mut(doc: &mut BaseDocument) -> &mut State {
    let slot = &mut doc.living_mut().state;
    if !slot.as_ref().is_some_and(|s| s.is::<State>()) {
        *slot = Some(Box::<State>::default());
    }
    match slot.as_mut().and_then(|s| s.downcast_mut()) {
        Some(state) => state,
        None => unreachable!("it was made above"),
    }
}

/// The document with the listeners of its events: what every command works on.
pub struct Editor<'a> {
    pub doc: &'a mut BaseDocument,
    pub out: &'a Dispatcher,
    /// A script does the edit, which gets no `beforeinput`.
    pub(crate) quiet: bool,
    /// Whoever asks for the edit tells its events.
    pub(crate) silent: bool,
    /// The time of the document's animations.
    time: f64,
}

/// The place of a node among its siblings.
pub fn index_of(doc: &BaseDocument, node: NodeId) -> usize {
    let parent = doc.get_node(node).and_then(|n| doc.get_node(n.parent?));
    parent.and_then(|p| p.children.iter().position(|c| *c == node)).unwrap_or(0)
}

/// Units of a text, or children.
pub fn length(doc: &BaseDocument, node: NodeId) -> usize {
    let Some(n) = doc.get_node(node) else { return 0 };
    if let Some(t) = n.text_data() {
        return t.content.encode_utf16().count();
    }
    if let Some(c) = crate::dom::comment(doc, node) {
        return c.encode_utf16().count();
    }
    n.children.len()
}

/// What `contenteditable` says at an element itself.
pub fn edit_attribute(doc: &BaseDocument, node: NodeId) -> Option<bool> {
    let el = doc.get_node(node)?.element_data()?;
    let value = el.attrs().iter().find(|a| &*a.name.local == "contenteditable")?;
    match value.value.to_ascii_lowercase().as_str() {
        "" | "true" | "plaintext-only" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Whether a node is in something that is edited in place.
pub fn is_editable(doc: &BaseDocument, node: NodeId) -> bool {
    let mut at = Some(node);
    while let Some(id) = at {
        if let Some(on) = edit_attribute(doc, id) {
            return on;
        }
        at = doc.get_node(id).and_then(|n| n.parent);
    }
    false
}

/// The outermost element that is edited together with a node.
pub fn host_of(doc: &BaseDocument, node: NodeId) -> Option<NodeId> {
    let mut found = None;
    let mut at = Some(node);
    while let Some(id) = at {
        match edit_attribute(doc, id) {
            Some(true) => found = Some(id),
            Some(false) => break,
            None => {}
        }
        at = doc.get_node(id).and_then(|n| n.parent);
    }
    found
}

/// Whether only plain text can be entered.
pub fn plain_only(doc: &BaseDocument, host: NodeId) -> bool {
    crate::dom::attribute(doc, host, "contenteditable").is_some_and(|v| v.eq_ignore_ascii_case("plaintext-only"))
}

/// A field that takes text, also one that is read only.
pub fn is_field(doc: &BaseDocument, node: NodeId) -> bool {
    let el = doc.get_node(node).and_then(|n| n.element_data());
    el.is_some_and(|e| {
        e.text_input_data().is_some()
            && match &*e.name.local {
                "textarea" => true,
                "input" => !matches!(
                    e.attr(blitz_dom::local_name!("type")).unwrap_or_default().to_ascii_lowercase().as_str(),
                    "range" | "color" | "date" | "month" | "week" | "time" | "datetime-local"
                ),
                _ => false,
            }
    })
}

/// Hands what a command left for the clipboard to whoever has one.
pub fn take_outbox(doc: &mut BaseDocument) -> Option<Vec<transfer::Format>> {
    state(doc).filter(|s| s.outbox.is_some())?;
    state_mut(doc).outbox.take()
}

/// Whether somebody wants what is on the clipboard; `true` for its text alone.
pub fn take_paste_asked(doc: &mut BaseDocument) -> Option<bool> {
    state(doc).filter(|s| s.paste_asked.is_some())?;
    state_mut(doc).paste_asked.take()
}

pub fn focused(doc: &BaseDocument) -> Option<NodeId> {
    let root = doc.try_root_element().map(|n| n.id);
    doc.get_focussed_node_id().filter(|id| Some(*id) != root)
}

/// The field with the keyboard.
pub fn focused_field(doc: &BaseDocument) -> Option<NodeId> {
    focused(doc).filter(|id| is_field(doc, *id))
}

/// Whether something of the history or the selection needs a tree that is not in the
/// document any more.
pub fn holds(doc: &BaseDocument, root: NodeId) -> bool {
    state(doc).is_some_and(|s| s.undo.holds(doc, root))
}

/// Brings what is painted of the selection up to date.
pub fn paint(doc: &mut BaseDocument) {
    if state(doc).is_some() {
        sel::paint(doc);
    }
}

impl<'a> Editor<'a> {
    pub fn new(doc: &'a mut BaseDocument, out: &'a Dispatcher, time: f64) -> Self {
        Self {
            doc,
            out,
            quiet: false,
            silent: false,
            time,
        }
    }

    pub(crate) fn state(&mut self) -> &mut State {
        state_mut(self.doc)
    }

    /// Lays out what changed.
    pub fn flush(&mut self) {
        self.doc.resolve_for_script(self.time);
    }

    pub fn redraw(&mut self) {
        self.doc.shell_provider.request_redraw();
    }

    /// Tells an event. False when a listener prevented what comes next.
    pub(crate) fn tell(&mut self, event: &UserEvent<'_>) -> bool {
        !self.out.tell(self.doc, event)
    }

    /// `beforeinput`. True when the edit goes on.
    pub(crate) fn before_input(&mut self, target: NodeId, edit: &Edit<'_>) -> bool {
        let go = self.quiet || self.silent || self.tell(&UserEvent {
            target,
            name: "beforeinput",
            bubbles: true,
            cancelable: !edit.fixed,
            kind: edit.kind(),
        });
        go && self.doc.get_node(target).is_some()
    }

    pub(crate) fn input(&mut self, target: NodeId, edit: &Edit<'_>) {
        if self.silent {
            return;
        }
        self.tell(&UserEvent {
            target,
            name: "input",
            bubbles: true,
            cancelable: false,
            kind: Edit {
                ranges: &[],
                transfer: edit.transfer.filter(|_| !edit.plain),
                ..*edit
            }
            .kind(),
        });
    }

    /// Tells `selectionchange` when the selection is another one than scripts know.
    pub fn note_selection(&mut self) {
        note_selection(self.doc, self.out, false);
    }
}

/// Whether anything was selected here, so that a change may have to be told.
pub fn watched(doc: &BaseDocument) -> bool {
    state(doc).is_some()
}

/// See [`Editor::note_selection`]. After a script changed the document (`script`), only
/// what texts did to the selection is told, and not what nodes did that went.
pub fn note_selection(doc: &mut BaseDocument, out: &Dispatcher, script: bool) {
    let field = focused_field(doc);
    if state(doc).is_none() && field.is_none() {
        return;
    }
    let field = field.and_then(|f| {
        let s = field::selection(doc, f)?;
        Some((f, s.anchor, s.focus))
    });
    let page = sel::selection(doc);
    let old = state(doc).map(|s| s.told.clone()).unwrap_or_default();
    let now = Told { page, field };
    let moved = state(doc).is_some_and(|s| s.moved);
    let blurred_field = state(doc).and_then(|s| s.blurred_field);
    if old == now && !moved {
        return;
    }
    let pushed = doc.living_mut().places.take_pushed();
    // Losing focus or returning to an unchanged caret does not select anything.
    let quiet = old.page == now.page
        && (now.field.is_none()
            || old.field.is_none()
                && (now.field == blurred_field || now.field.is_some_and(|f| f.1 == 0 && f.2 == 0)));
    let same_field = old.field == now.field;
    let kept = state_mut(doc);
    kept.blurred_field = if now.field.is_none() { old.field.or(blurred_field) } else { None };
    kept.told = now;
    kept.moved = false;
    if !moved && (quiet || script && same_field && !pushed) {
        return;
    }
    let target = match field {
        Some((f, ..)) if old.page == state(doc).and_then(|s| s.told.page) => f,
        _ => doc.root_node().id,
    };
    out.tell(
        doc,
        &UserEvent {
            target,
            name: "selectionchange",
            bubbles: field.is_some(),
            cancelable: false,
            kind: UserKind::Later,
        },
    );
}

/// What an `input` or `beforeinput` event says.
#[derive(Clone, Copy)]
pub struct Edit<'e> {
    pub input_type: &'static str,
    pub data: Option<&'e str>,
    pub transfer: Option<&'e Transfer>,
    pub composing: bool,
    /// Nobody can prevent it.
    pub fixed: bool,
    /// `beforeinput` goes to the element at the selection, not to the editor.
    pub inner: bool,
    /// `input` does not say what was put in.
    pub plain: bool,
    /// What will be replaced, in the page.
    pub ranges: &'e [(Place, Place)],
}

impl<'e> Edit<'e> {
    pub fn new(input_type: &'static str) -> Self {
        Self {
            input_type,
            data: None,
            transfer: None,
            composing: false,
            fixed: false,
            inner: false,
            plain: false,
            ranges: &[],
        }
    }

    pub fn text(input_type: &'static str, data: &'e str) -> Self {
        Self {
            data: Some(data),
            ..Self::new(input_type)
        }
    }

    fn kind(&self) -> UserKind<'e> {
        UserKind::Input {
            input_type: self.input_type,
            data: self.data,
            transfer: self.transfer,
            composing: self.composing,
            ranges: self.ranges,
        }
    }
}
