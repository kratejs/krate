//! Input: pointer, wheel, keyboard and text. Each call becomes a `UiEvent`
//! that the engine turns into DOM events; those pass the listeners
//! (`events.rs`) and then run their default actions: hover and active
//! state, focus, text editing, checkboxes, labels, links, scrolling.

use crate::editing::drag::DragOut;
use crate::editing::transfer::{Allowed, Effect, Format, TEXT};
use crate::editing::{self, Editor};
use crate::events::{Handler, MOD_ALT, MOD_CTRL, MOD_META, MOD_SHIFT};
use crate::Doc;
use atomic_refcell::AtomicRefCell;
use blitz_dom::{local_name, CopyStyleGetters, EventDriver, NodeId};
use blitz_traits::events::{
    BlitzKeyEvent, BlitzPointerEvent, BlitzPointerId, BlitzWheelDelta,
    BlitzWheelEvent, BlitzWheelPhase, BlitzWheelSource, DomEvent, DomEventData,
    EventDispatchSource, KeyState, MouseEventButton, MouseEventButtons, Point, PointerCoords,
    PointerDetails, UiEvent,
};
use blitz_traits::shell::ShellProvider;
use keyboard_types::{Code, Key, Location, Modifiers, NamedKey};
use std::str::FromStr;
use std::sync::Arc;
use stylo_dom::ElementState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Main,
    Auxiliary,
    Secondary,
}

impl Button {
    fn dom(self) -> MouseEventButton {
        match self {
            Button::Main => MouseEventButton::Main,
            Button::Auxiliary => MouseEventButton::Auxiliary,
            Button::Secondary => MouseEventButton::Secondary,
        }
    }
    pub(crate) fn bit(self) -> u8 {
        match self {
            Button::Main => 1,
            Button::Secondary => 2,
            Button::Auxiliary => 4,
        }
    }
}

fn modifiers(bits: u32) -> Modifiers {
    let mut mods = Modifiers::empty();
    if bits & MOD_SHIFT != 0 {
        mods |= Modifiers::SHIFT;
    }
    if bits & MOD_CTRL != 0 {
        mods |= Modifiers::CONTROL;
    }
    if bits & MOD_ALT != 0 {
        mods |= Modifiers::ALT;
    }
    if bits & MOD_META != 0 {
        mods |= Modifiers::META;
    }
    mods
}

/// The DOM `code` of a key, as far as the `key` value tells.
fn code_for(key: &str) -> Code {
    let mut chars = key.chars();
    let guess = match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => format!("Key{}", c.to_ascii_uppercase()),
        (Some(c), None) if c.is_ascii_digit() => format!("Digit{c}"),
        (Some(' '), None) => "Space".to_string(),
        _ => key.to_string(),
    };
    Code::from_str(&guess).unwrap_or(Code::Unidentified)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwipePhase {
    Began,
    Moved,
    Ended,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwipeSource {
    Wheel,
    Fingers,
    /// The system goes on after the fingers have lifted.
    Momentum,
}

/// Scrolling as a system tells it that knows of fingers: by pixels, positive to
/// the right and down the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Swipe {
    pub dx: f64,
    pub dy: f64,
    pub source: SwipeSource,
    pub phase: SwipePhase,
}

/// A key as a system tells it that knows more than its name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeyPress {
    /// The DOM `key` value.
    pub key: String,
    /// The DOM `code` value. Empty when it is not known.
    pub code: &'static str,
    /// The DOM `location` value.
    pub location: u32,
    pub mods: u32,
    pub repeat: bool,
    /// What the key does in a text field, as commands of the key bindings of
    /// macOS such as `moveWordLeft:`. `None` leaves it to the document.
    pub commands: Option<Vec<String>>,
}

impl KeyPress {
    fn event(&self, state: KeyState) -> BlitzKeyEvent {
        let mut event = key_event(&self.key, self.mods, state, self.repeat);
        if let Ok(code) = Code::from_str(self.code) {
            event.code = code;
        }
        event.location = match self.location {
            1 => Location::Left,
            2 => Location::Right,
            3 => Location::Numpad,
            _ => Location::Standard,
        };
        event
    }
}

fn key_event(key: &str, mods: u32, state: KeyState, repeat: bool) -> BlitzKeyEvent {
    let parsed = match NamedKey::from_str(key) {
        Ok(named) => Key::Named(named),
        Err(_) => Key::Character(key.to_string()),
    };
    let text = match &parsed {
        Key::Character(c) if mods & (MOD_CTRL | MOD_META) == 0 => Some(c.as_str().into()),
        _ => None,
    };
    BlitzKeyEvent {
        code: code_for(key),
        key: parsed,
        modifiers: modifiers(mods),
        location: Location::Standard,
        is_auto_repeating: repeat,
        is_composing: false,
        state,
        text,
    }
}

/// Whether a click or a script can focus an element, and its tabindex.
/// Stricter than the engine's flag about `disabled`, and it lets an element
/// with a negative `tabindex` take the focus, as browsers do.
pub fn focusable(doc: &blitz_dom::BaseDocument, id: NodeId) -> Option<i32> {
    let el = doc.get_node(id)?.element_data()?;
    // Inert content (an `inert` subtree, the page behind a modal dialog)
    // takes no focus.
    if crate::toplayer::inert(doc, id) {
        return None;
    }
    let tag = &el.name.local;
    let control = *tag == local_name!("button")
        || *tag == local_name!("input")
        || *tag == local_name!("select")
        || *tag == local_name!("textarea");
    if control && el.attr(local_name!("disabled")).is_some() {
        return None;
    }
    if *tag == local_name!("input") && el.attr(local_name!("type")) == Some("hidden") {
        return None;
    }
    if let Some(index) = el
        .attr(local_name!("tabindex"))
        .and_then(|v| v.trim().parse::<i32>().ok())
    {
        return Some(index);
    }
    let by_default = control
        || *tag == local_name!("summary")
        || *tag == local_name!("iframe")
        || ((*tag == local_name!("a") || *tag == local_name!("area"))
            && el.attr(local_name!("href")).is_some())
        || el
            .attr(local_name!("contenteditable"))
            .is_some_and(|v| v != "false");
    by_default.then_some(0)
}

impl Doc {
    /// Feeds one input event through the listeners and the default actions.
    pub fn ui_event(&mut self, event: UiEvent) {
        self.ui_event_with(event, |_| {});
    }

    /// The same with something that comes between the release of a button and the click.
    fn ui_event_with(&mut self, event: UiEvent, between: impl FnOnce(&mut Self)) {
        let focus_before = self.doc.get_focussed_node_id();
        let from_pointer = matches!(event, UiEvent::PointerDown(_) | UiEvent::PointerUp(_));
        if matches!(event, UiEvent::PointerUp(_)) {
            self.doc.hold_clicks(true);
            self.driver().handle_ui_event(event);
            self.doc.hold_clicks(false);
            between(self);
            self.flush_events();
        } else {
            self.driver().handle_ui_event(event);
        }
        let focus = self.doc.get_focussed_node_id();
        if from_pointer && focus != focus_before {
            if let Some(id) = focus {
                self.drop_focus_ring(id);
            }
        }
    }

    pub(crate) fn driver(&mut self) -> EventDriver<'_, Handler> {
        let handler = Handler {
            listeners: self.listeners.clone(),
            outcome: self.outcome.clone(),
            hook: self.hook.clone(),
            own_tab: true,
        };
        EventDriver::new(&mut self.doc, handler)
    }

    /// Dispatches the events the document queued itself (focus, input).
    pub(crate) fn flush_events(&mut self) {
        self.driver().flush_pending_events();
    }

    /// Dispatches an event at a node as the engine would: listeners first,
    /// then the default action unless one of them prevented it.
    pub fn dispatch(&mut self, target: NodeId, data: DomEventData) {
        if self.doc.get_node(target).is_none() {
            return;
        }
        let event = DomEvent::new(target, data, EventDispatchSource::UserAgent);
        self.driver().handle_dom_event(event);
    }

    pub(crate) fn pointer(&self, x: f32, y: f32, button: Button, mods: u32) -> BlitzPointerEvent {
        let scroll = self.doc.viewport_scroll();
        BlitzPointerEvent {
            id: self.contact.map_or(BlitzPointerId::MOUSE, |c| c.0),
            is_primary: self.contact.is_none_or(|c| c.2),
            coords: PointerCoords {
                page_x: x + scroll.x as f32,
                page_y: y + scroll.y as f32,
                screen_x: x,
                screen_y: y,
                client_x: x,
                client_y: y,
            },
            button: button.dom(),
            buttons: MouseEventButtons::from_bits_truncate(self.buttons),
            mods: modifiers(mods),
            details: self.contact.map_or_else(PointerDetails::default, |c| c.1),
            element: Point::default(),
            active_pointers: Arc::new(AtomicRefCell::new(Vec::new())),
        }
    }

    /// The pointer moved to a point of the viewport, in CSS pixels.
    pub fn pointer_move(&mut self, x: f32, y: f32, mods: u32) {
        self.pointer = Some((x, y));
        if self.dragging() {
            self.edit(|ed| {
                ed.drag_over(x, y, mods);
            });
            return;
        }
        let event = self.pointer(x, y, Button::Main, mods);
        self.ui_event(UiEvent::PointerMove(event));
        if self.buttons & Button::Main.bit() != 0 && editing::state(&self.doc).is_some() {
            let starts = self.edit(|ed| ed.drag_to(x, y, mods));
            if starts {
                self.start_drag(mods);
            }
        }
    }

    /// Whether something is dragged, from here or from another program.
    pub fn dragging(&self) -> bool {
        editing::state(&self.doc).is_some_and(|s| s.drag.is_some())
    }

    /// Whether what is dragged is from this page.
    pub fn drags_own(&self) -> bool {
        editing::state(&self.doc).and_then(|s| s.drag.as_ref()).is_some_and(|d| d.source.is_some())
    }

    /// A press on something that can be dragged went far enough.
    fn start_drag(&mut self, mods: u32) {
        let pressed = self.doc.pressed_node();
        if !self.edit(|ed| ed.start_drag(mods)) {
            return;
        }
        // The press goes no further as one.
        if let (Some(node), Some((x, y))) = (pressed, self.pointer) {
            let event = self.pointer(x, y, Button::Main, mods);
            self.dispatch(node, DomEventData::PointerCancel(event));
        }
        // What a finger drags stays in the page: the systems take only drags of a mouse.
        if !self.finger_drag {
            self.shell.drag_started();
        }
        self.edit(|ed| ed.drag_begins());
    }

    /// What a window takes to other programs of the drag that has just started.
    pub fn drag_out(&mut self) -> Option<DragOut> {
        self.edit(|ed| ed.drag_out())
    }

    /// Another program drags something over the page, of which only the types are known.
    /// The result is what a drop would do there.
    pub fn drag_enter(&mut self, types: &[String], allowed: Allowed) {
        self.edit(|ed| ed.drag_enters(types, allowed));
    }

    pub fn drag_over(&mut self, x: f32, y: f32, mods: u32) -> Effect {
        self.pointer = Some((x, y));
        self.edit(|ed| ed.drag_over(x, y, mods))
    }

    /// It was dropped, with `data` when it is that of another program.
    pub fn drag_drop(&mut self, x: f32, y: f32, mods: u32, data: Option<Vec<Format>>) -> Effect {
        self.pointer = Some((x, y));
        self.edit(|ed| ed.drop_here(x, y, mods, data))
    }

    pub fn drag_leave(&mut self) {
        if self.dragging() {
            self.edit(|ed| ed.drag_leaves());
        }
    }

    /// The drag that began here is over elsewhere: another program took it, or none.
    pub fn drag_end(&mut self, effect: Effect) {
        if self.dragging() {
            self.buttons &= !Button::Main.bit();
            self.edit(|ed| ed.end_drag(effect));
        }
    }

    /// Whether the pointer holds something that scrolls by itself: a selection that is
    /// dragged out of what is in view. [`Self::scroll_on`] does a step of that.
    pub fn scrolls_on(&self) -> bool {
        let pressed = editing::state(&self.doc).is_some_and(|s| s.press.what != editing::pointer::Held::Nothing);
        pressed && self.buttons & Button::Main.bit() != 0 || self.dragging()
    }

    /// True when something moved, and more may.
    pub fn scroll_on(&mut self) -> bool {
        self.scrolls_on() && self.edit(|ed| ed.scroll_on())
    }

    /// Does something with the selection and the text, and tells what became of the
    /// selection.
    pub(crate) fn edit<R>(&mut self, what: impl FnOnce(&mut Editor<'_>) -> R) -> R {
        let out = self.dispatcher();
        let mut editor = Editor::new(&mut self.doc, &out, self.now);
        let nested = out.set_editing(true);
        let done = what(&mut editor);
        out.set_editing(nested);
        if !nested {
            editor.note_selection();
        }
        if !self.doc.needs_resolve_at(self.now) {
            editing::paint(&mut self.doc);
        }
        done
    }

    pub fn pointer_down(&mut self, x: f32, y: f32, button: Button, mods: u32) {
        self.pointer = Some((x, y));
        self.buttons |= button.bit();
        let scroll = self.doc.viewport_scroll();
        self.doc.count_press(x + scroll.x as f32, y + scroll.y as f32);
        let event = self.pointer(x, y, button, mods);
        let focus_before = self.doc.get_focussed_node_id();
        self.outcome.press_prevented.set(false);
        self.ui_event(UiEvent::PointerDown(event));
        // A press focuses the focusable element it lands in, unless a
        // listener prevented its default. The engine does that for text
        // fields only.
        if matches!(button, Button::Main | Button::Secondary)
            && !self.outcome.press_prevented.get()
            && self.doc.get_focussed_node_id() == focus_before
        {
            self.focus_pressed(self.doc.get_hover_node_id());
        }
        if button == Button::Main && !self.outcome.press_prevented.get() {
            self.press_date_field(x, y);
            self.edit(|ed| ed.press(x, y, mods));
        }
        // A press on a closed select opens its list.
        if button == Button::Main && !self.outcome.press_prevented.get() {
            let select = self
                .doc
                .get_hover_node_id()
                .and_then(|id| crate::select::owner(&self.doc, id));
            if let Some(select) = select {
                self.open_select(select);
            }
        }
    }

    /// The focusable element under the pointer gets the focus. Outside of all
    /// that take it the page has it.
    pub(crate) fn focus_pressed(&mut self, under: Option<NodeId>) {
        if self.doc.holds_scrollbar() {
            return;
        }
        let before = self.doc.get_focussed_node_id();
        let target = under.and_then(|id| self.focusable_ancestor(id));
        match target {
            Some(id) if Some(id) != before => {
                if self.doc.set_focus_to(id) {
                    self.drop_focus_ring(id);
                    self.flush_events();
                }
            }
            Some(_) => {}
            None if self.focused().is_some() => {
                self.doc.clear_focus();
                self.flush_events();
            }
            None => {}
        }
    }

    /// The answer of the dialog that `Effects::pick_files` asked for.
    pub fn choose_files(&mut self, input: NodeId, paths: Vec<std::path::PathBuf>) {
        editing::files::give_paths(&mut self.doc, input, paths);
        self.request_redraw();
    }

    /// Asks for the list of a closed select that can be used.
    pub fn open_select(&mut self, select: NodeId) -> bool {
        let usable = crate::select::model(&self.doc, select)
            .is_some_and(|m| !m.is_list() && !m.disabled && !m.options.is_empty());
        if usable {
            self.shell.select_popup(select);
        }
        usable
    }

    /// Asks for the picker of a date field that can be changed.
    pub fn show_picker(&mut self, input: NodeId) -> bool {
        let usable = self.doc.date_picker(input).is_some();
        if usable {
            self.doc.ask_date_picker(input);
        }
        usable
    }

    /// What the picker of a date field starts from.
    pub fn date_picker(&mut self, input: NodeId) -> Option<crate::picker::Picker> {
        let info = self.doc.date_picker(input)?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let today = now.map_or(0, |d| d.as_secs() / 86_400) as i64;
        Some(crate::picker::Picker::new(info, today))
    }

    /// The user chose a value in the picker. True when it is another one;
    /// `Effects::select_changed` then names the field.
    pub fn choose_date(&mut self, input: NodeId, value: &str) -> bool {
        if !self.contains(input) || crate::dom::value(&self.doc, input).as_deref() == Some(value) {
            return false;
        }
        crate::dom::set_value(&mut self.doc, input, value);
        self.shell.select_changed(input);
        self.request_redraw();
        true
    }

    /// Runs the Rust listeners of `input` and `change` at a select, or a
    /// slider, whose choice the user changed (`Effects::select_changed`).
    pub fn emit_select_events(&mut self, select: NodeId) {
        let value = crate::dom::value(&self.doc, select).unwrap_or_default();
        let dispatcher = self.dispatcher();
        dispatcher.emit_input(&mut self.doc, select, &value);
        dispatcher.emit_change(&mut self.doc, select, &value);
    }

    pub fn select_model(&self, select: NodeId) -> Option<crate::SelectModel> {
        crate::select::model(&self.doc, select)
    }

    /// The user chose the option at `index` of a select. True when that
    /// changed its choice; `Effects::select_changed` then names it.
    pub fn select_choose(&mut self, select: NodeId, index: usize) -> bool {
        let changed = crate::select::choose(&mut self.doc, select, index);
        if changed {
            self.shell.select_changed(select);
        }
        changed
    }

    /// The default action of a key on a focused closed select, as on Linux
    /// Chromium: the arrows, Home, End and typed text change the choice
    /// without opening the list; Space, Enter, F4 and Alt with an arrow
    /// open it. True when the key was the select's.
    fn select_key(&mut self, select: NodeId, key: &str, mods: u32) -> bool {
        let Some(model) = crate::select::model(&self.doc, select) else {
            return false;
        };
        if model.is_list() || model.disabled {
            return false;
        }
        if mods & (MOD_CTRL | MOD_META) != 0 {
            return false;
        }
        let at = model.selected_index();
        let alt = mods & MOD_ALT != 0;
        let to = match key {
            "ArrowDown" | "ArrowUp" if alt => return self.open_select(select),
            "F4" | " " | "Enter" => return self.open_select(select),
            _ if alt => return false,
            "ArrowDown" | "ArrowRight" => model.step(at, true),
            "ArrowUp" | "ArrowLeft" => model.step(at, false),
            "Home" | "PageUp" => model.step(None, true),
            "End" | "PageDown" => model.step(None, false),
            _ if key.chars().count() == 1 => {
                let now = std::time::Instant::now();
                let fresh = self
                    .typeahead
                    .1
                    .is_none_or(|last| now.duration_since(last).as_millis() > 1000);
                if fresh {
                    self.typeahead.0.clear();
                }
                let grew = !self.typeahead.0.is_empty();
                self.typeahead.0.push_str(key);
                self.typeahead.1 = Some(now);
                let text = self.typeahead.0.clone();
                // The same letter again walks through the options it starts.
                let first = text.chars().next();
                let same = text.chars().all(|c| Some(c) == first);
                if same && text.chars().count() > 1 {
                    let letter: String = text.chars().take(1).collect();
                    model.type_ahead(at, &letter, false)
                } else {
                    model.type_ahead(at, &text, grew)
                }
            }
            _ => return false,
        };
        if let Some(index) = to {
            self.select_choose(select, index);
        }
        true
    }

    pub fn pointer_up(&mut self, x: f32, y: f32, button: Button, mods: u32) {
        self.pointer = Some((x, y));
        self.buttons &= !button.bit();
        if button == Button::Main && self.dragging() {
            self.edit(|ed| {
                ed.drop_here(x, y, mods, None);
            });
            return;
        }
        // A drag that ended without the button leaves no click.
        let event = self.pointer(x, y, button, mods);
        self.outcome.context_menu.set(None);
        self.ui_event_with(UiEvent::PointerUp(event), |doc| {
            if button == Button::Main && editing::state(&doc.doc).is_some() {
                doc.edit(|ed| ed.release());
            }
        });
        if let Some((target, x, y)) = self.outcome.context_menu.take() {
            self.shell.context_menu(target, x, y);
        }
    }

    /// Whoever had the pointer lost it without a release (the window
    /// manager took it to move the window): no button is down any more,
    /// which `pointercancel` tells.
    pub fn pointer_cancel(&mut self) {
        let held = std::mem::take(&mut self.buttons) != 0;
        if held && editing::state(&self.doc).is_some() {
            editing::state_mut(&mut self.doc).press = Default::default();
            if self.dragging() {
                self.edit(|ed| ed.cancel_drag());
            }
        }
        if let Some((x, y)) = self.pointer.filter(|_| held) {
            let event = self.pointer(x, y, Button::Main, 0);
            self.ui_event(UiEvent::PointerCancel(event));
        }
    }

    /// The page changed under a pointer that did not move: when another
    /// element is under it now, the hover follows, with the events a move
    /// to that point would cause. Browsers do this after layout.
    pub fn refresh_pointer(&mut self) {
        let Some((x, y)) = self.pointer.filter(|_| !self.dragging()) else {
            return;
        };
        let scroll = self.doc.viewport_scroll();
        let under = self
            .doc
            .hit(x + scroll.x as f32, y + scroll.y as f32)
            .and_then(|hit| self.doc.nearest_non_anonymous_ancestor(hit.node_id));
        if under != self.doc.get_hover_node_id() {
            self.pointer_move(x, y, 0);
        }
    }

    /// The pointer left the window.
    pub fn pointer_leave(&mut self) {
        let (x, y) = self.pointer.take().unwrap_or((-1.0, -1.0));
        let event = self.pointer(x, y, Button::Main, 0);
        self.ui_event(UiEvent::PointerLeave(event));
    }

    /// A press and release at one point.
    pub fn click_at(&mut self, x: f32, y: f32) {
        self.pointer_move(x, y, 0);
        self.pointer_down(x, y, Button::Main, 0);
        self.pointer_up(x, y, Button::Main, 0);
    }

    /// Wheel or touchpad scrolling at a point of the viewport. `dx` and `dy`
    /// follow the DOM: positive scrolls right and down. `lines` says the
    /// amounts are wheel notches, not CSS pixels. `precise` marks a touchpad.
    #[allow(clippy::too_many_arguments)]
    pub fn wheel(
        &mut self,
        x: f32,
        y: f32,
        dx: f64,
        dy: f64,
        lines: bool,
        precise: bool,
        mods: u32,
    ) {
        // The engine's delta says how the content moves.
        let delta = if lines {
            BlitzWheelDelta::Lines(-dx, -dy)
        } else {
            BlitzWheelDelta::Pixels(-dx, -dy)
        };
        let source = if precise {
            BlitzWheelSource::Unknown
        } else {
            BlitzWheelSource::Wheel
        };
        self.roll((x, y), delta, (source, BlitzWheelPhase::Moved), mods);
    }

    /// Scrolling by a system that tells of fingers and of the momentum they
    /// leave. A gesture that is mostly along an axis scrolls along that alone.
    pub fn swipe(&mut self, x: f32, y: f32, swipe: &Swipe, mods: u32) {
        let source = match swipe.source {
            SwipeSource::Wheel => BlitzWheelSource::Wheel,
            SwipeSource::Fingers => BlitzWheelSource::Finger,
            SwipeSource::Momentum => BlitzWheelSource::Momentum,
        };
        let phase = match swipe.phase {
            SwipePhase::Began => BlitzWheelPhase::Started,
            SwipePhase::Moved => BlitzWheelPhase::Moved,
            SwipePhase::Ended => BlitzWheelPhase::Ended,
            SwipePhase::Cancelled => BlitzWheelPhase::Cancelled,
        };
        let delta = BlitzWheelDelta::Pixels(-swipe.dx, -swipe.dy);
        self.roll((x, y), delta, (source, phase), mods);
    }

    /// Two fingers moved apart by a part of their distance, or together when it is
    /// negative. The page hears what Chromium tells of it: a wheel with Control
    /// held. Nothing scrolls.
    pub fn pinch(&mut self, x: f32, y: f32, by: f64, mods: u32) {
        let up = 100.0 * by.max(-0.99).ln_1p();
        self.doc.set_wheel_scrolls(false);
        let delta = BlitzWheelDelta::Pixels(0.0, up);
        let kind = (BlitzWheelSource::Wheel, BlitzWheelPhase::Moved);
        self.roll((x, y), delta, kind, mods | MOD_CTRL);
        self.doc.set_wheel_scrolls(true);
    }

    fn roll(
        &mut self,
        (x, y): (f32, f32),
        delta: BlitzWheelDelta,
        (source, phase): (BlitzWheelSource, BlitzWheelPhase),
        mods: u32,
    ) {
        if self.pointer != Some((x, y)) {
            self.pointer_move(x, y, mods);
        }
        let pointer = self.pointer(x, y, Button::Main, mods);
        let event = BlitzWheelEvent {
            delta,
            phase,
            source,
            coords: pointer.coords,
            buttons: pointer.buttons,
            mods: pointer.mods,
            element: Point::default(),
        };
        self.ui_event(UiEvent::Wheel(event));
        // What is under the pointer changed without the pointer moving.
        if self.doc.refresh_hover() {
            self.shell.mark_redraw();
        }
    }

    /// A key went down. `key` is the DOM `key` value: `Tab`, `Enter`,
    /// `ArrowLeft`, `a`, ... Returns whether a listener prevented the
    /// default action.
    pub fn key_down(&mut self, key: &str, mods: u32, repeat: bool) -> bool {
        self.key_press(&KeyPress {
            key: key.to_owned(),
            mods,
            repeat,
            ..KeyPress::default()
        })
    }

    /// The same with all a system knows of the key.
    pub fn key_press(&mut self, press: &KeyPress) -> bool {
        let (key, mods) = (&*press.key, press.mods);
        let event = press.event(KeyState::Pressed);
        let commands = press.commands.as_ref();
        let commands = commands.map(|c| c.iter().map(|c| c.as_str().into()).collect());
        self.doc.set_key_commands(commands);
        let prevented = self.press(event, key, mods);
        self.doc.set_key_commands(None);
        prevented
    }

    /// Shows a key to the listeners alone. True when one of them prevented what it
    /// does; that is not done here in any case.
    pub fn key_heard(&mut self, press: &KeyPress) -> bool {
        self.outcome.keydown_prevented.set(false);
        self.doc.set_key_commands(Some(Vec::new()));
        self.ui_event(UiEvent::KeyDown(press.event(KeyState::Pressed)));
        self.doc.set_key_commands(None);
        self.outcome.keydown_prevented.get()
    }

    /// Does what a command of the key bindings of macOS says in the text field
    /// with the focus.
    pub fn key_command(&mut self, command: &str) {
        self.edit(|ed| {
            ed.mac_command(command);
        });
    }

    fn press(&mut self, event: BlitzKeyEvent, key: &str, mods: u32) -> bool {
        self.outcome.keydown_prevented.set(false);
        let named = match &event.key {
            Key::Named(named) => Some(*named),
            Key::Character(_) => None,
        };
        let commands = self.doc.take_key_commands();
        if named == Some(NamedKey::Escape) && self.dragging() {
            // The button is still down, and its release is no click.
            self.edit(|ed| ed.cancel_drag());
            return true;
        }
        let space = key == " ";
        let typed = event.clone();
        self.ui_event(UiEvent::KeyDown(event));
        let prevented = self.outcome.keydown_prevented.get();
        if prevented {
            return true;
        }
        if named == Some(NamedKey::Tab) && mods & (MOD_CTRL | MOD_ALT | MOD_META) == 0 {
            // Tab goes through the segments of a date field first.
            if self.date_field().is_some_and(|id| self.edit(|ed| ed.date_key(id, key, mods))) {
                return false;
            }
            let back = mods & MOD_SHIFT != 0;
            self.focus_step(back);
            if let Some(id) = self.date_field() {
                self.doc.enter_date_segment(id, if back { usize::MAX } else { 0 });
            }
            return false;
        }
        if self.control_key(key, mods) {
            return false;
        }
        if let Some(commands) = commands.filter(|_| self.focus_takes_text()) {
            // The system has told what the key does.
            for command in &commands {
                self.key_command(command);
            }
            if !commands.is_empty() || mods & MOD_META == 0 {
                return false;
            }
        }
        if self.edit(|ed| ed.key(key, mods)) {
            return false;
        }
        // What the key types is told on its own.
        let plain = mods & (MOD_CTRL | MOD_ALT | MOD_META) == 0;
        let enter = named == Some(NamedKey::Enter);
        if enter && mods & MOD_ALT == 0 || plain && named.is_none() {
            if let Some(target) = self.key_target() {
                self.outcome.keydown_prevented.set(false);
                self.dispatch(target, DomEventData::KeyPress(typed));
                if self.outcome.keydown_prevented.get() {
                    return true;
                }
            }
            if enter {
                let shift = mods & MOD_SHIFT != 0;
                if self.edit(|ed| ed.enter(shift)) {
                    return false;
                }
            } else if self.edit(|ed| ed.type_text(key)) {
                return false;
            }
        }
        match named {
            Some(NamedKey::Enter) => self.activate_focused(false),
            _ if space => self.activate_focused(true),
            _ => {}
        }
        false
    }

    /// Where the events of keys go.
    fn key_target(&self) -> Option<NodeId> {
        self.focused()
            .or_else(|| self.doc.find_body_node().map(|b| b.id))
            .or_else(|| self.doc.try_root_element().map(|n| n.id))
    }

    /// The focused element, when it is a date or time field.
    fn date_field(&self) -> Option<NodeId> {
        let id = self.focused()?;
        (!self.doc.date_segments(id).is_empty()).then_some(id)
    }

    /// A press on a segment of a date field enters it.
    fn press_date_field(&mut self, x: f32, y: f32) {
        let Some(id) = self.date_field() else {
            return;
        };
        if self.doc.get_hover_node_id() != Some(id) {
            return;
        }
        let pressed = self.doc.date_segments(id).iter().position(|span| {
            self.rect(*span).is_some_and(|[left, top, width, height]| {
                let (x, y) = (f64::from(x), f64::from(y));
                x >= left && x < left + width && y >= top && y < top + height
            })
        });
        let button = self.doc.date_button(id).and_then(|b| self.rect(b));
        let on_button = button.is_some_and(|[left, _, width, _]| {
            f64::from(x) >= left - 2.0 && f64::from(x) < left + width + 2.0
        });
        if on_button {
            self.doc.enter_date_segment(id, usize::MAX);
            self.show_picker(id);
        } else {
            self.doc.enter_date_segment(id, pressed.unwrap_or(0));
        }
    }

    /// The keys of a select, a slider, a number and a group of radio buttons.
    fn control_key(&mut self, key: &str, mods: u32) -> bool {
        let Some(focused) = self.focused() else {
            return false;
        };
        let Some(el) = self.doc.get_node(focused).and_then(|n| n.element_data()) else {
            return false;
        };
        if el.name.local == local_name!("select") {
            return self.edit(|ed| ed.list_key(focused, key, mods))
                || self.select_key(focused, key, mods);
        }
        if el.name.local != local_name!("input") {
            return false;
        }
        let kind = el.attr(local_name!("type")).unwrap_or_default();
        // As in Chromium: Alt with an arrow anywhere, Enter or Space at the
        // button.
        if self.date_field() == Some(focused)
            && ((mods & MOD_ALT != 0 && matches!(key, "ArrowDown" | "ArrowUp"))
                || (matches!(key, "Enter" | " ") && self.doc.date_at_button(focused)))
        {
            return self.show_picker(focused);
        }
        if self.date_field() == Some(focused) {
            return self.edit(|ed| ed.date_key(focused, key, mods));
        }
        if kind == "number" || kind.eq_ignore_ascii_case("range") {
            return self.edit(|ed| ed.number_key(focused, key, mods));
        }
        if mods & (MOD_CTRL | MOD_ALT | MOD_META) != 0 {
            return false;
        }
        let forward = match key {
            "ArrowDown" | "ArrowRight" => true,
            "ArrowUp" | "ArrowLeft" => false,
            _ => return false,
        };
        self.radio_step(forward)
    }

    pub fn key_up(&mut self, key: &str, mods: u32) {
        let event = key_event(key, mods, KeyState::Released, false);
        self.ui_event(UiEvent::KeyUp(event));
    }

    pub fn key_release(&mut self, press: &KeyPress) {
        self.ui_event(UiEvent::KeyUp(press.event(KeyState::Released)));
    }

    /// Text from the keyboard or an input method, inserted into the
    /// focused text field.
    pub fn insert_text(&mut self, text: &str) {
        self.edit(|ed| ed.type_text(text));
    }

    /// Answers a clipboard read (`Effects::clipboard_read`).
    pub fn paste(&mut self, text: &str) {
        self.paste_formats(vec![Format::new(TEXT, text)], false);
    }

    /// The same with every format there is on it, or with its text alone.
    pub fn paste_formats(&mut self, formats: Vec<Format>, plain: bool) {
        self.edit(|ed| ed.paste(formats, plain));
    }

    /// The focused element. `None` while the page itself has the focus
    /// (the engine then names the root element).
    pub fn focused(&self) -> Option<NodeId> {
        let root = self.doc.try_root_element().map(|n| n.id);
        self.doc
            .get_focussed_node_id()
            .filter(|id| Some(*id) != root)
    }

    pub fn hovered(&self) -> Option<NodeId> {
        self.doc.get_hover_node_id()
    }

    /// Whether the keyboard is in a field for a password.
    pub fn focus_is_secret(&self) -> bool {
        let el = self.focused().and_then(|id| self.doc.get_node(id));
        el.and_then(|n| n.element_data()).is_some_and(|el| {
            el.name.local == local_name!("input")
                && el
                    .attr(local_name!("type"))
                    .is_some_and(|t| t.eq_ignore_ascii_case("password"))
        })
    }

    /// Whether the focused element is a text field or an editor, so that typed text and
    /// input methods go to it.
    pub fn focus_takes_text(&self) -> bool {
        self.focused().is_some_and(|id| self.is_text_field(id))
            || editing::sel::typing_host(&self.doc).is_some()
    }

    pub(crate) fn is_text_field(&self, id: NodeId) -> bool {
        editing::is_field(&self.doc, id)
    }

    fn focusable_ancestor(&self, mut id: NodeId) -> Option<NodeId> {
        loop {
            if focusable(&self.doc, id).is_some() {
                return Some(id);
            }
            id = self.doc.get_node(id)?.parent?;
        }
    }

    /// A focus that the pointer caused shows no ring, except in a text
    /// field. Browsers decide `:focus-visible` the same way.
    fn drop_focus_ring(&mut self, id: NodeId) {
        if self.is_text_field(id) {
            return;
        }
        self.doc
            .snapshot_node_and(id, ElementState::FOCUSRING, |node| {
                if let Some(el) = node.element_data_mut() {
                    el.element_state.remove(ElementState::FOCUSRING);
                }
                node.mark_ancestors_dirty();
            });
    }

    /// The elements Tab stops at, in order: positive `tabindex` values
    /// first, ascending, then the rest in document order. Elements that are
    /// not rendered are left out, and of a radio group only the checked
    /// button (or the first) takes part.
    pub fn tab_order(&self) -> Vec<NodeId> {
        let mut found: Vec<(i32, NodeId)> = Vec::new();
        let mut radio_groups: Vec<(String, usize, bool)> = Vec::new();
        let mut stack = vec![self.doc.root_element().id];
        while let Some(id) = stack.pop() {
            let Some(node) = self.doc.get_node(id) else {
                continue;
            };
            let Some(el) = node.element_data() else {
                continue;
            };
            let Some(style) = node.primary_styles() else {
                continue;
            };
            if style.get_box().display.is_none() {
                continue;
            }
            for &child in node.flat_children().iter().rev() {
                stack.push(child);
            }
            // A negative tabindex takes an element out of the Tab order; it
            // can still be focused by a click or a script.
            let Some(tabindex) = focusable(&self.doc, id).filter(|t| *t >= 0) else {
                continue;
            };
            if style.clone_visibility() != Visibility::Visible {
                continue;
            }
            let radio = el.name.local == local_name!("input")
                && el.attr(local_name!("type")) == Some("radio");
            if radio {
                if let Some(name) = el.attr(local_name!("name")) {
                    let checked = el.checkbox_input_checked() == Some(true);
                    match radio_groups.iter_mut().find(|g| g.0 == name) {
                        Some(group) => {
                            // The checked button replaces the group's stand-in.
                            if checked && !group.2 {
                                found[group.1] = (tabindex, id);
                                group.2 = true;
                            }
                            continue;
                        }
                        None => radio_groups.push((name.to_string(), found.len(), checked)),
                    }
                }
            }
            found.push((tabindex, id));
        }
        let mut order: Vec<NodeId> = Vec::with_capacity(found.len());
        let mut positive: Vec<(i32, NodeId)> =
            found.iter().copied().filter(|(t, _)| *t > 0).collect();
        positive.sort_by_key(|(t, _)| *t);
        order.extend(positive.into_iter().map(|(_, id)| id));
        order.extend(found.into_iter().filter(|(t, _)| *t <= 0).map(|(_, id)| id));
        order
    }

    /// A script or click can focus a node outside the Tab order. In that
    /// case look for the nearest eligible stop in flat tree order. A node
    /// without a slot may be focused but absent from this tree. Return
    /// Some(None) at an edge and None when the start is absent.
    fn tab_from_unlisted(
        &self,
        start: NodeId,
        order: &[NodeId],
        backwards: bool,
    ) -> Option<Option<NodeId>> {
        let stops: std::collections::HashSet<_> = order.iter().copied().collect();
        let mut stack = vec![self.doc.root_element().id];
        let mut previous = None;
        let mut past_start = false;
        while let Some(id) = stack.pop() {
            if id == start {
                if backwards {
                    return Some(previous);
                }
                past_start = true;
            } else if stops.contains(&id) {
                if past_start {
                    return Some(Some(id));
                }
                previous = Some(id);
            }
            if let Some(node) = self.doc.get_node(id) {
                stack.extend(node.flat_children().iter().rev().copied());
            }
        }
        past_start.then_some(None)
    }

    /// Moves the focus to the next or previous Tab stop. At an edge, the
    /// document relinquishes focus. A later traversal can enter at either end.
    pub fn focus_step(&mut self, backwards: bool) -> Option<NodeId> {
        let order = self.tab_order();
        let focused = self.focused();
        let current = focused.and_then(|id| order.iter().position(|n| *n == id));
        let next = match (current, backwards) {
            (Some(i), false) => order.get(i + 1).copied(),
            (Some(i), true) => i.checked_sub(1).map(|i| order[i]),
            (None, _) => focused
                .and_then(|id| self.tab_from_unlisted(id, &order, backwards))
                .unwrap_or_else(|| {
                    if backwards { order.last() } else { order.first() }.copied()
                }),
        };
        let Some(id) = next else {
            self.blur();
            return None;
        };
        if self.doc.set_focus_to(id) {
            // Keyboard focus selects the text of a single-line field.
            let single_line = self
                .doc
                .get_node(id)
                .and_then(|n| n.element_data())
                .is_some_and(|el| el.name.local == local_name!("input"));
            if single_line && self.is_text_field(id) {
                self.doc
                    .with_text_input(id, |mut driver| driver.select_all());
            }
            self.scroll_into_view(id);
            self.flush_events();
            self.edit(|ed| ed.focused_by_key(id));
        }
        Some(id)
    }

    /// An arrow key on a focused radio button: the next (or previous)
    /// button of its group that is enabled and rendered, wrapping around,
    /// takes the focus and is clicked, which checks it (as Chromium does,
    /// with a simulated click). The group is the buttons of the same name
    /// in the same form, or outside any form.
    fn radio_step(&mut self, forward: bool) -> bool {
        let Some(id) = self.focused() else {
            return false;
        };
        let radio_name = |doc: &blitz_dom::BaseDocument, id: NodeId| -> Option<String> {
            let el = doc.get_node(id)?.element_data()?;
            (el.name.local == local_name!("input") && el.attr(local_name!("type")) == Some("radio"))
                .then(|| el.attr(local_name!("name")).map(str::to_string))
                .flatten()
                .filter(|n| !n.is_empty())
        };
        let Some(name) = radio_name(&self.doc, id) else {
            return false;
        };
        let form_of = |doc: &blitz_dom::BaseDocument, mut id: NodeId| -> Option<NodeId> {
            while let Some(p) = doc.get_node(id).and_then(|n| n.parent) {
                if doc
                    .get_node(p)
                    .and_then(|n| n.element_data())
                    .is_some_and(|el| el.name.local == local_name!("form"))
                {
                    return Some(p);
                }
                id = p;
            }
            None
        };
        let form = form_of(&self.doc, id);
        let mut group = Vec::new();
        let mut stack = vec![self.doc.root_element().id];
        while let Some(n) = stack.pop() {
            let Some(node) = self.doc.get_node(n) else {
                continue;
            };
            if node
                .primary_styles()
                .is_some_and(|s| s.get_box().display.is_none())
            {
                continue;
            }
            for &child in node.flat_children().iter().rev() {
                stack.push(child);
            }
            if radio_name(&self.doc, n).as_deref() == Some(name.as_str())
                && form_of(&self.doc, n) == form
                && (n == id || focusable(&self.doc, n).is_some())
            {
                group.push(n);
            }
        }
        let Some(at) = group.iter().position(|n| *n == id) else {
            return false;
        };
        if group.len() < 2 {
            return true;
        }
        let len = group.len();
        let next = group[if forward {
            (at + 1) % len
        } else {
            (at + len - 1) % len
        }];
        if self.doc.set_focus_to(next) {
            self.scroll_into_view(next);
            self.flush_events();
        }
        self.click(next);
        true
    }

    /// Enter on a focused link or button, Space on a button, checkbox or
    /// radio button: a click on it.
    fn activate_focused(&mut self, space: bool) {
        let Some(id) = self.focused() else {
            return;
        };
        let Some(el) = self.doc.get_node(id).and_then(|n| n.element_data()) else {
            return;
        };
        let tag = &el.name.local;
        let kind = el.attr(local_name!("type")).unwrap_or("");
        let toggles = *tag == local_name!("input") && matches!(kind, "checkbox" | "radio");
        let button = *tag == local_name!("button")
            || *tag == local_name!("summary")
            || (*tag == local_name!("input") && matches!(kind, "button" | "submit" | "reset" | "file"));
        let link = *tag == local_name!("a") && el.attr(local_name!("href")).is_some();
        let role_button = el.attr(local_name!("role")) == Some("button");
        let activates = if space {
            toggles || button || role_button
        } else {
            button || link || role_button
        };
        if activates {
            self.click(id);
        }
    }

    /// A click on an element without a pointer: the `click` event at its
    /// centre and the default action.
    pub fn click(&mut self, id: NodeId) {
        let (x, y) = self
            .rect(id)
            .map(|r| {
                let scroll = self.doc.viewport_scroll();
                (
                    (r[0] + r[2] / 2.0 - scroll.x) as f32,
                    (r[1] + r[3] / 2.0 - scroll.y) as f32,
                )
            })
            .unwrap_or((0.0, 0.0));
        self.doc.forget_press();
        let mut event = self.pointer(x, y, Button::Main, 0);
        event.buttons = MouseEventButtons::None;
        self.dispatch(id, DomEventData::Click(event));
    }

    /// Requests made by the document since the last call.
    pub fn take_effects(&mut self) -> crate::Effects {
        let mut effects = self.shell.take();
        if let Some(formats) = editing::take_outbox(&mut self.doc) {
            let text = formats.iter().find(|f| f.name == TEXT);
            effects.clipboard_write = Some(text.map(Format::text).unwrap_or_default());
            effects.clipboard_formats = Some(formats);
        }
        effects.pick_files = editing::files::take_asked(&mut self.doc);
        effects.date_popup = self.doc.take_date_picker_asked();
        effects
            .select_changed
            .extend(editing::files::take_given(&mut self.doc));
        if let Some(plain) = editing::take_paste_asked(&mut self.doc) {
            effects.clipboard_read = true;
            effects.clipboard_plain = plain;
        }
        effects
    }

    /// Notes that something visible changed outside event handling.
    pub fn request_redraw(&self) {
        self.shell.request_redraw();
    }
}

use style::computed_values::visibility::T as Visibility;

/// The event data of a `click` without a pointer, as `element.click()`
/// sends it: at the origin, no button held.
pub fn dom_click_event() -> BlitzPointerEvent {
    BlitzPointerEvent {
        id: BlitzPointerId::MOUSE,
        is_primary: true,
        coords: PointerCoords {
            page_x: 0.0,
            page_y: 0.0,
            screen_x: 0.0,
            screen_y: 0.0,
            client_x: 0.0,
            client_y: 0.0,
        },
        button: Button::Main.dom(),
        buttons: MouseEventButtons::None,
        mods: modifiers(0),
        details: PointerDetails::default(),
        element: Point::default(),
        active_pointers: Arc::new(AtomicRefCell::new(Vec::new())),
    }
}
