//! Event dispatch. Input arrives as a `UiEvent`; the document turns it into
//! DOM events (the engine's `EventDriver`), each of which travels the
//! listeners registered here (capture, target, bubble) before its default
//! action runs. A listener can prevent the default action and stop the
//! propagation, as in a browser.
//!
//! Listeners are Rust closures. They receive the engine's document, so a
//! listener can change the page; a script engine will sit behind this
//! interface.

use crate::editing::transfer::Transfer;
use blitz_dom::live::Place;
use blitz_dom::{BaseDocument, Document, EventHandler, NodeId};
use blitz_traits::events::{DomEvent, DomEventData, EventState};
use keyboard_types::{Key, Modifiers};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Capture = 1,
    Target = 2,
    Bubble = 3,
}

/// Modifier bits of [`Payload::mods`].
pub const MOD_SHIFT: u32 = 1;
pub const MOD_CTRL: u32 = 2;
pub const MOD_ALT: u32 = 4;
pub const MOD_META: u32 = 8;

/// The part of an event's data a host can use without knowing the engine's
/// types. Fields an event does not have are zero or empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Payload {
    /// Pointer position in viewport coordinates.
    pub x: f32,
    pub y: f32,
    /// Wheel movement in CSS pixels.
    pub delta_x: f32,
    pub delta_y: f32,
    /// DOM `button`: 0 main, 1 auxiliary, 2 secondary.
    pub button: i32,
    /// DOM `buttons` bit set.
    pub buttons: u32,
    pub mods: u32,
    /// DOM `key` of a keyboard event, the value of an `input` event, the
    /// text of a composition event.
    pub text: String,
}

/// The stop of the window on the path of an event: after the document in
/// the bubble phase, before it in the capture phase. It names no node of
/// any document, so a listener registered on it hears every event that
/// travels the whole path, and events dispatched at the window itself.
pub fn window_node() -> NodeId {
    NodeId::from_u64(u64::MAX)
}

/// The interned name of an event type a script made up (`krate:navigate`):
/// dispatch keeps names as static strings, and a page names few of them.
pub fn event_name(name: &str) -> &'static str {
    thread_local! {
        static NAMES: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    }
    NAMES.with(|n| {
        let mut n = n.borrow_mut();
        if let Some(found) = n.iter().find(|x| **x == name) {
            return *found;
        }
        let leaked: &'static str = Box::leak(name.to_string().into_boxed_str());
        n.push(leaked);
        leaked
    })
}

thread_local! {
    static SERIAL: Cell<u64> = const { Cell::new(0) };
}

/// One DOM event on its way through the listeners.
pub struct Event<'a> {
    /// The DOM event type: `click`, `keydown`, `input`, ...
    pub name: &'static str,
    /// Unique per dispatch: the listeners of one dispatch see one event.
    pub serial: u64,
    /// What the dispatcher of a synthetic event passed along (the id of
    /// the event object of the code that made it), 0 for other events.
    pub token: u64,
    pub target: NodeId,
    pub current_target: NodeId,
    pub phase: Phase,
    pub bubbles: bool,
    pub cancelable: bool,
    /// False for an event a script dispatched.
    pub trusted: bool,
    pub data: &'a DomEventData,
    default_prevented: bool,
    propagation_stopped: bool,
    immediate_stopped: bool,
}

impl Event<'_> {
    /// Keeps the default action from running. No effect on an event that is
    /// not cancelable.
    pub fn prevent_default(&mut self) {
        if self.cancelable {
            self.default_prevented = true;
        }
    }

    /// The event visits the remaining listeners of the current node and
    /// then stops.
    pub fn stop_propagation(&mut self) {
        self.propagation_stopped = true;
    }

    pub fn stop_immediate_propagation(&mut self) {
        self.propagation_stopped = true;
        self.immediate_stopped = true;
    }

    pub fn default_prevented(&self) -> bool {
        self.default_prevented
    }

    pub fn payload(&self) -> Payload {
        payload(self.data)
    }
}

pub fn mods_bits(mods: Modifiers) -> u32 {
    let mut bits = 0;
    if mods.contains(Modifiers::SHIFT) {
        bits |= MOD_SHIFT;
    }
    if mods.contains(Modifiers::CONTROL) {
        bits |= MOD_CTRL;
    }
    if mods.contains(Modifiers::ALT) {
        bits |= MOD_ALT;
    }
    if mods.contains(Modifiers::META) {
        bits |= MOD_META;
    }
    bits
}

pub fn payload(data: &DomEventData) -> Payload {
    use DomEventData as D;
    match data {
        D::PointerMove(e)
        | D::PointerDown(e)
        | D::PointerUp(e)
        | D::PointerCancel(e)
        | D::GotPointerCapture(e)
        | D::LostPointerCapture(e)
        | D::PointerEnter(e)
        | D::PointerLeave(e)
        | D::PointerOver(e)
        | D::PointerOut(e)
        | D::MouseMove(e)
        | D::MouseDown(e)
        | D::MouseUp(e)
        | D::MouseEnter(e)
        | D::MouseLeave(e)
        | D::MouseOver(e)
        | D::MouseOut(e)
        | D::TouchStart(e)
        | D::TouchMove(e)
        | D::TouchEnd(e)
        | D::TouchCancel(e)
        | D::Click(e)
        | D::ContextMenu(e)
        | D::DoubleClick(e) => Payload {
            x: e.client_x(),
            y: e.client_y(),
            button: e.button as i32,
            buttons: e.buttons.bits() as u32,
            mods: mods_bits(e.mods),
            ..Payload::default()
        },
        D::Wheel(e) => {
            let (dx, dy) = e.delta.to_pixels(20.0);
            Payload {
                x: e.client_x(),
                y: e.client_y(),
                delta_x: dx as f32,
                delta_y: dy as f32,
                buttons: e.buttons.bits() as u32,
                mods: mods_bits(e.mods),
                ..Payload::default()
            }
        }
        D::KeyDown(e) | D::KeyUp(e) | D::KeyPress(e) => Payload {
            mods: mods_bits(e.modifiers),
            text: match &e.key {
                Key::Character(c) => c.to_string(),
                Key::Named(named) => named.to_string(),
            },
            ..Payload::default()
        },
        D::Input(e) => Payload {
            text: e.value.clone(),
            ..Payload::default()
        },
        D::Ime(e) => Payload {
            text: match e {
                blitz_traits::events::BlitzImeEvent::Preedit(text, _)
                | blitz_traits::events::BlitzImeEvent::Commit(text) => text.clone(),
                _ => String::new(),
            },
            ..Payload::default()
        },
        _ => Payload::default(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ListenerId(pub u64);

type Callback = Rc<RefCell<dyn FnMut(&mut Event<'_>, &mut BaseDocument)>>;

struct Entry {
    id: ListenerId,
    name: Box<str>,
    capture: bool,
    callback: Callback,
}

#[derive(Default)]
struct Table {
    next: u64,
    by_node: HashMap<NodeId, Vec<Entry>>,
    count: usize,
}

/// The listener table of one document. Cloning gives another handle to the
/// same table, so a listener can register and remove listeners while an
/// event is being dispatched; the change applies from the next node on.
#[derive(Clone, Default)]
pub struct Listeners(Rc<RefCell<Table>>);

impl Listeners {
    /// Registers `callback` for events of type `name` on `node`. The node of
    /// the document itself (`Doc::document_node`) is the last stop of every
    /// bubbling event and the first of the capture phase.
    pub fn add(
        &self,
        node: NodeId,
        name: &str,
        capture: bool,
        callback: impl FnMut(&mut Event<'_>, &mut BaseDocument) + 'static,
    ) -> ListenerId {
        let mut table = self.0.borrow_mut();
        table.next += 1;
        table.count += 1;
        let id = ListenerId(table.next);
        table.by_node.entry(node).or_default().push(Entry {
            id,
            name: name.into(),
            capture,
            callback: Rc::new(RefCell::new(callback)),
        });
        id
    }

    pub fn remove(&self, id: ListenerId) -> bool {
        let mut table = self.0.borrow_mut();
        let mut found = false;
        table.by_node.retain(|_, entries| {
            let before = entries.len();
            entries.retain(|e| e.id != id);
            found |= entries.len() != before;
            !entries.is_empty()
        });
        if found {
            table.count -= 1;
        }
        found
    }

    /// Drops the listeners of a node that left the document for good.
    pub fn remove_node(&self, node: NodeId) {
        let mut table = self.0.borrow_mut();
        if let Some(entries) = table.by_node.remove(&node) {
            table.count -= entries.len();
        }
    }

    pub fn clear(&self) {
        let mut table = self.0.borrow_mut();
        table.by_node.clear();
        table.count = 0;
    }

    pub fn len(&self) -> usize {
        self.0.borrow().count
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The callbacks of `node` for `name` in registration order. Taken as a
    /// snapshot so that a callback may change the table.
    fn matching(&self, node: NodeId, name: &str, phase: Phase) -> Vec<Callback> {
        let table = self.0.borrow();
        let Some(entries) = table.by_node.get(&node) else {
            return Vec::new();
        };
        entries
            .iter()
            .filter(|e| {
                &*e.name == name
                    && match phase {
                        Phase::Capture => e.capture,
                        Phase::Bubble => !e.capture,
                        Phase::Target => true,
                    }
            })
            .map(|e| e.callback.clone())
            .collect()
    }
}

/// What a script engine made of one DOM event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hooked {
    /// A script listener called `preventDefault`.
    pub prevented: bool,
    /// The script side ran the default action itself (the activation of a
    /// checkbox, a form submission); the engine must not run its own.
    pub handled: bool,
}

/// The script engine's entry: called once per DOM event after the Rust
/// listeners and before the default action. It runs the script listeners
/// (capture, target, bubble) itself.
pub type ScriptHook = Rc<dyn Fn(&DomEvent, &mut BaseDocument, bool) -> Hooked>;

/// An event of editing, the clipboard, dragging or a selection. The engine knows none
/// of them; [`Dispatcher::tell`] takes them to the listeners.
pub struct UserEvent<'e> {
    pub target: NodeId,
    pub name: &'static str,
    pub bubbles: bool,
    pub cancelable: bool,
    pub kind: UserKind<'e>,
}

#[derive(Clone, Copy)]
pub enum UserKind<'e> {
    Plain,
    /// It is told in a task of its own, and several that wait are one.
    Later,
    Input {
        input_type: &'static str,
        data: Option<&'e str>,
        transfer: Option<&'e Transfer>,
        composing: bool,
        ranges: &'e [(Place, Place)],
    },
    Clipboard(&'e Transfer),
    Drag {
        x: f32,
        y: f32,
        buttons: u8,
        mods: u32,
        /// Where the pointer came from or goes to.
        related: Option<NodeId>,
        transfer: &'e Transfer,
    },
    /// Not an event: what an edit did to the document, for `MutationObserver` and for
    /// whoever keeps handles of nodes.
    Changes(&'e [Change]),
    /// Not an event: Enter in a field asks its form to be submitted.
    Submit,
}

/// One change of the document by an edit.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// A node came into another, between two of its children.
    Insert {
        node: NodeId,
        parent: NodeId,
        previous: Option<NodeId>,
        next: Option<NodeId>,
    },
    Remove {
        node: NodeId,
        parent: NodeId,
        previous: Option<NodeId>,
        next: Option<NodeId>,
    },
    /// Units of a text were replaced.
    Text {
        node: NodeId,
        offset: usize,
        old: String,
        new: String,
        /// All of it, as it was.
        whole: String,
    },
    Attribute {
        node: NodeId,
        name: String,
        old: Option<String>,
        new: Option<String>,
    },
}

/// The `token` of an event as Rust listeners see it when [`Dispatcher::tell`] sends
/// it: the user hook gets it too.
pub const TOLD: u64 = u64::MAX;

/// The script engine's entry for a [`UserEvent`]. True when a listener prevented what
/// comes next.
pub type UserHook = Rc<dyn Fn(&UserEvent<'_>, &mut BaseDocument) -> bool>;

/// Everything one dispatch needs, apart from the document: the listener
/// table, the script hook and the outcome cell. A script engine keeps a
/// copy to dispatch from inside a listener, where the `Doc` is borrowed.
#[derive(Clone, Default)]
pub struct Dispatcher {
    pub(crate) listeners: Listeners,
    pub(crate) outcome: Outcome,
    pub(crate) hook: Option<ScriptHook>,
    pub(crate) user: Option<UserHook>,
}

impl Dispatcher {
    /// Notes that an edit goes on, or that it does not. The result is what was so before.
    pub fn set_editing(&self, on: bool) -> bool {
        self.outcome.editing.replace(on)
    }

    /// Whether an edit goes on, which tells of the selection when it is done.
    pub fn is_editing(&self) -> bool {
        self.outcome.editing.get()
    }

    /// Whether scripts listen too.
    pub fn scripted(&self) -> bool {
        self.user.is_some()
    }

    /// Tells a [`UserEvent`]: the Rust listeners first, then the scripts. True when one
    /// of them prevented what comes next.
    pub fn tell(&self, doc: &mut BaseDocument, event: &UserEvent<'_>) -> bool {
        if doc.get_node(event.target).is_none() {
            return false;
        }
        let mut prevented = false;
        let told = !matches!(event.kind, UserKind::Changes(_) | UserKind::Submit);
        if told && !self.listeners.is_empty() {
            let text = match event.kind {
                UserKind::Input { .. } if event.name == "input" => crate::dom::value(doc, event.target),
                UserKind::Input { data, .. } => data.map(str::to_owned),
                _ => None,
            };
            let data = DomEventData::Input(blitz_traits::events::BlitzInputEvent {
                value: text.unwrap_or_default(),
            });
            prevented = run_path(
                &self.listeners,
                doc,
                event.target,
                event.name,
                event.bubbles,
                event.cancelable,
                true,
                TOLD,
                &data,
            );
        }
        if let Some(user) = &self.user
            && doc.get_node(event.target).is_some()
        {
            prevented |= user(event, doc);
        }
        prevented && event.cancelable
    }

    fn driver<'a>(&self, doc: &'a mut BaseDocument) -> blitz_dom::EventDriver<'a, Handler> {
        blitz_dom::EventDriver::new(
            doc,
            Handler {
                listeners: self.listeners.clone(),
                outcome: self.outcome.clone(),
                hook: self.hook.clone(),
                own_tab: true,
            },
        )
    }

    /// Dispatches the events the document queued itself (focus, input).
    pub fn flush(&self, doc: &mut BaseDocument) {
        self.driver(doc).flush_pending_events();
    }

    /// Runs the listeners for an event a script made up, and nothing else:
    /// such an event has no default action (a `pointerup` a script
    /// dispatches presses nothing and makes no click). Returns whether a
    /// listener prevented the default.
    pub fn notify(&self, doc: &mut BaseDocument, event: &DomEvent) -> bool {
        dispatch(&self.listeners, event, doc)
    }

    /// Runs the Rust listeners of `change` at a form control, with its value
    /// as the event's text. The engine has no such event, and a script
    /// engine dispatches its own.
    pub fn emit_change(&self, doc: &mut BaseDocument, target: NodeId, value: &str) {
        let event = DomEvent::new(
            target,
            DomEventData::Input(blitz_traits::events::BlitzInputEvent {
                value: value.to_string(),
            }),
            blitz_traits::events::EventDispatchSource::UserAgent,
        );
        dispatch_as(&self.listeners, &event, "change", doc);
    }

    /// Runs the Rust listeners of `input` at a form control.
    pub fn emit_input(&self, doc: &mut BaseDocument, target: NodeId, value: &str) {
        let event = DomEvent::new(
            target,
            DomEventData::Input(blitz_traits::events::BlitzInputEvent {
                value: value.to_string(),
            }),
            blitz_traits::events::EventDispatchSource::UserAgent,
        );
        dispatch(&self.listeners, &event, doc);
    }

    /// Dispatches one event: listeners, then the default action.
    pub fn dispatch(&self, doc: &mut BaseDocument, target: NodeId, data: DomEventData) {
        if doc.get_node(target).is_none() {
            return;
        }
        let event = DomEvent::new(
            target,
            data,
            blitz_traits::events::EventDispatchSource::UserAgent,
        );
        self.driver(doc).handle_dom_event(event);
    }

    /// Dispatches an event built by the caller (a script's `dispatchEvent`).
    pub fn dispatch_event(&self, doc: &mut BaseDocument, event: DomEvent) {
        if doc.get_node(event.target).is_some() {
            self.driver(doc).handle_dom_event(event);
        }
    }

    /// Runs the listeners of an event a script made up, of any type, at
    /// `target` (a node, or `window_node`). See `dispatch_synthetic`.
    pub fn synthetic(
        &self,
        doc: &mut BaseDocument,
        target: NodeId,
        name: &str,
        bubbles: bool,
        cancelable: bool,
        token: u64,
    ) -> bool {
        dispatch_synthetic(
            &self.listeners,
            doc,
            target,
            name,
            bubbles,
            cancelable,
            token,
        )
    }

    /// Runs the listeners of an event the user caused that the engine does
    /// not dispatch itself (`input` and `change` of a box a click toggled):
    /// trusted, without data, without a default action.
    pub fn user_event(
        &self,
        doc: &mut BaseDocument,
        target: NodeId,
        name: &str,
        bubbles: bool,
    ) -> bool {
        let data = DomEventData::Input(blitz_traits::events::BlitzInputEvent {
            value: String::new(),
        });
        run_path(
            &self.listeners,
            doc,
            target,
            event_name(name),
            bubbles,
            false,
            true,
            0,
            &data,
        )
    }

    /// Fires an event the user agent sends (`toggle`, `close`, `cancel`):
    /// trusted, with `text` as its data (a toggle's old and new state).
    /// Returns whether a listener prevented the default.
    pub fn fire(
        &self,
        doc: &mut BaseDocument,
        target: NodeId,
        name: &str,
        bubbles: bool,
        cancelable: bool,
        text: &str,
    ) -> bool {
        let data = DomEventData::Input(blitz_traits::events::BlitzInputEvent {
            value: text.to_string(),
        });
        run_path(
            &self.listeners,
            doc,
            target,
            event_name(name),
            bubbles,
            cancelable,
            true,
            0,
            &data,
        )
    }

    /// Whether the host registered no listeners of its own.
    pub fn listeners_empty(&self) -> bool {
        self.listeners.is_empty()
    }

    pub fn ui_event(&self, doc: &mut BaseDocument, event: blitz_traits::events::UiEvent) {
        self.driver(doc).handle_ui_event(event);
    }
}

/// What the dispatch of the last event came to; `Doc` reads it to run the
/// default actions it implements itself.
#[derive(Clone, Default)]
pub(crate) struct Outcome {
    /// A listener called `prevent_default` on a `keydown`.
    pub keydown_prevented: Rc<Cell<bool>>,
    /// A listener prevented the default of a `pointerdown` or `mousedown`:
    /// the press must not move the focus.
    pub press_prevented: Rc<Cell<bool>>,
    /// A `contextmenu` event went through without being prevented: its
    /// target and the point in the viewport.
    pub context_menu: Rc<Cell<Option<(NodeId, f32, f32)>>>,
    pub editing: Rc<Cell<bool>>,
    /// Which events nobody hears, `QUIET_POINTER` and its like: a finger
    /// acts as a mouse for a moment and the page has heard of it already.
    pub quiet: Rc<Cell<u8>>,
    /// A listener prevented the default of the last touch event.
    pub touch_prevented: Rc<Cell<bool>>,
}

/// The pointer events are not told.
pub(crate) const QUIET_POINTER: u8 = 1;
/// The mouse events are not told.
pub(crate) const QUIET_MOUSE: u8 = 2;
/// The press does nothing: neither focus nor selection.
pub(crate) const QUIET_PRESS: u8 = 4;

thread_local! {
    static LOST: Cell<Option<NodeId>> = const { Cell::new(None) };
    static RELATED: Cell<Option<NodeId>> = const { Cell::new(None) };
}

/// The other node of the focus event that is being dispatched: its
/// `relatedTarget`.
pub fn related_target() -> Option<NodeId> {
    RELATED.get()
}

/// Notes who lost the focus, for the events that say who got it.
fn relate(event: &DomEvent, focused: Option<NodeId>) {
    use DomEventData as D;
    match event.data {
        D::Blur(_) => {
            LOST.set(Some(event.target));
            RELATED.set(focused);
        }
        D::FocusOut(_) => RELATED.set(focused),
        D::Focus(_) => RELATED.set(LOST.take()),
        _ => {}
    }
}

/// The engine calls this once per DOM event, before the default action.
pub(crate) struct Handler {
    pub listeners: Listeners,
    pub outcome: Outcome,
    pub hook: Option<ScriptHook>,
    /// The document runs the default action of Tab itself (tab order), so
    /// the engine's is always prevented.
    pub own_tab: bool,
}

impl EventHandler for Handler {
    fn handle_event(
        &mut self,
        _chain: &[NodeId],
        event: &mut DomEvent,
        doc: &mut dyn Document,
        state: &mut EventState,
    ) {
        if matches!(
            event.data,
            DomEventData::Blur(_) | DomEventData::FocusOut(_) | DomEventData::Focus(_)
        ) {
            let focused = doc.inner().get_focussed_node_id();
            relate(event, focused);
        }
        let is_tab = self.own_tab
            && matches!(&event.data, DomEventData::KeyDown(e) if e.key == Key::Named(keyboard_types::NamedKey::Tab));
        use DomEventData as D;
        // What the engine does for a finger by itself (panning, the click of a
        // tap) is done by `contact`, which knows the order of a browser.
        let finger = matches!(&event.data,
            D::PointerDown(e) | D::PointerMove(e) | D::PointerUp(e) | D::PointerCancel(e)
                if e.is_finger());
        let quiet = self.outcome.quiet.get();
        if quiet != 0 && event.is_trusted() {
            let pointer = matches!(
                event.data,
                D::PointerDown(_)
                    | D::PointerMove(_)
                    | D::PointerUp(_)
                    | D::PointerCancel(_)
                    | D::PointerOver(_)
                    | D::PointerOut(_)
                    | D::PointerEnter(_)
                    | D::PointerLeave(_)
            );
            let mouse = matches!(
                event.data,
                D::MouseDown(_)
                    | D::MouseMove(_)
                    | D::MouseUp(_)
                    | D::MouseOver(_)
                    | D::MouseOut(_)
                    | D::MouseEnter(_)
                    | D::MouseLeave(_)
            );
            if pointer && quiet & QUIET_POINTER != 0 || mouse && quiet & QUIET_MOUSE != 0 {
                if quiet & QUIET_PRESS != 0 && matches!(event.data, D::PointerDown(_)) {
                    self.outcome.press_prevented.set(true);
                    state.prevent_default();
                }
                return;
            }
        }
        let mut prevented = false;
        if !self.listeners.is_empty() {
            let mut guard = doc.inner_mut();
            let inner: &mut BaseDocument = &mut guard;
            prevented = dispatch(&self.listeners, event, inner);
        }
        let mut handled = false;
        if let Some(hook) = &self.hook {
            let mut guard = doc.inner_mut();
            let inner: &mut BaseDocument = &mut guard;
            let out = hook(event, inner, prevented);
            prevented |= out.prevented;
            handled = out.handled;
        }
        if matches!(event.data, DomEventData::Blur(_)) {
            let mut guard = doc.inner_mut();
            if crate::editing::state(&guard).is_some() {
                crate::editing::state_mut(&mut guard).undo.close();
            }
        }
        if matches!(event.data, DomEventData::KeyDown(_) | DomEventData::KeyPress(_)) {
            self.outcome.keydown_prevented.set(prevented);
        }
        if matches!(event.data, D::TouchStart(_) | D::TouchMove(_) | D::TouchEnd(_) | D::TouchCancel(_)) {
            self.outcome.touch_prevented.set(prevented && event.cancelable);
        }
        if prevented
            && matches!(
                event.data,
                DomEventData::PointerDown(_) | DomEventData::MouseDown(_)
            )
        {
            self.outcome.press_prevented.set(true);
        }
        if let DomEventData::Click(_) = &event.data
            && !prevented
            && !handled
        {
            let mut guard = doc.inner_mut();
            let inner: &mut BaseDocument = &mut guard;
            crate::editing::files::ask(inner, event.target);
        }
        if let DomEventData::ContextMenu(e) = &event.data {
            if !prevented {
                self.outcome.context_menu.set(Some((
                    event.target,
                    e.coords.client_x,
                    e.coords.client_y,
                )));
            }
        }
        // What keys do is up to the document (`editing`).
        let own_key = matches!(event.data, DomEventData::KeyDown(_) | DomEventData::KeyPress(_));
        // A select takes no text.
        let own_select = matches!(event.data, DomEventData::Ime(_)) && {
            let guard = doc.inner();
            guard
                .get_node(event.target)
                .and_then(|n| n.element_data())
                .is_some_and(|el| &*el.name.local == "select")
        };
        // The secondary button opens a context menu: it neither moves the
        // caret nor changes the selection.
        let secondary = matches!(
            &event.data,
            DomEventData::PointerDown(e) | DomEventData::MouseDown(e)
                if e.button == blitz_traits::events::MouseEventButton::Secondary
        );
        if prevented || handled || is_tab || own_key || own_select || secondary || finger {
            state.prevent_default();
        }
    }
}

/// Runs the listeners for one event. Returns whether the default action was
/// prevented.
pub(crate) fn dispatch(listeners: &Listeners, event: &DomEvent, doc: &mut BaseDocument) -> bool {
    dispatch_as(listeners, event, event.data.name(), doc)
}

/// Runs the listeners for an event under a type the engine has no data
/// for (`change`): the listeners see `name`, and the data of `event`.
pub(crate) fn dispatch_as(
    listeners: &Listeners,
    event: &DomEvent,
    name: &'static str,
    doc: &mut BaseDocument,
) -> bool {
    run_path(
        listeners,
        doc,
        event.target,
        name,
        event.bubbles,
        event.cancelable,
        event.is_trusted(),
        0,
        &event.data,
    )
}

/// Dispatches an event a script made up, of any type (`CustomEvent`): the
/// listeners along the path of `target`, nothing else (such an event has no
/// default action). `target` may be the window (`window_node`). `token`
/// reaches the listeners. Returns whether a listener prevented the default.
pub fn dispatch_synthetic(
    listeners: &Listeners,
    doc: &mut BaseDocument,
    target: NodeId,
    name: &str,
    bubbles: bool,
    cancelable: bool,
    token: u64,
) -> bool {
    let data = DomEventData::Input(blitz_traits::events::BlitzInputEvent {
        value: String::new(),
    });
    run_path(
        listeners,
        doc,
        target,
        event_name(name),
        bubbles,
        cancelable,
        false,
        token,
        &data,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_path(
    listeners: &Listeners,
    doc: &mut BaseDocument,
    target: NodeId,
    name: &'static str,
    bubbles: bool,
    cancelable: bool,
    trusted: bool,
    token: u64,
    data: &DomEventData,
) -> bool {
    let window = window_node();
    // Target first, then its ancestors, then the document and the window.
    // An event at the window travels the window alone; one at a node of a
    // detached tree stops at the root of that tree.
    let path = if target == window {
        vec![window]
    } else {
        if doc.get_node(target).is_none() {
            return false;
        }
        let mut path = doc.node_chain(target);
        let document = doc.root_node().id;
        if path.last() == Some(&document) || crate::dom::connected(doc, target) {
            if path.last() != Some(&document) {
                path.push(document);
            }
            path.push(window);
        }
        path
    };
    let serial = SERIAL.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    let mut ev = Event {
        name,
        serial,
        token,
        target,
        current_target: target,
        phase: Phase::Capture,
        bubbles,
        cancelable,
        trusted,
        data,
        default_prevented: false,
        propagation_stopped: false,
        immediate_stopped: false,
    };
    let visit = |ev: &mut Event<'_>, node: NodeId, phase: Phase, doc: &mut BaseDocument| {
        ev.current_target = node;
        ev.phase = phase;
        for callback in listeners.matching(node, ev.name, phase) {
            // A listener that dispatches into itself is skipped, not a panic.
            if let Ok(mut callback) = callback.try_borrow_mut() {
                callback(ev, doc);
            }
            if ev.immediate_stopped {
                break;
            }
        }
        !ev.propagation_stopped
    };
    'walk: {
        for &node in path[1..].iter().rev() {
            if !visit(&mut ev, node, Phase::Capture, doc) {
                break 'walk;
            }
        }
        if !visit(&mut ev, path[0], Phase::Target, doc) {
            break 'walk;
        }
        if ev.bubbles {
            for &node in &path[1..] {
                if !visit(&mut ev, node, Phase::Bubble, doc) {
                    break 'walk;
                }
            }
        }
    }
    ev.default_prevented
}
