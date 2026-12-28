//! A finger or a pen on the screen. A pen acts as a mouse that has a pressure.
//! A finger does what it does in Chromium: pointer and touch events while it is
//! down, a pan (with `touch-action`) that cancels the pointer, and after a tap
//! the mouse events, the focus and the click.

use std::cell::Cell;

use blitz_dom::TouchPan;
use blitz_traits::events::{
    BlitzPointerEvent, BlitzPointerId, DomEvent, DomEventData, EventDispatchSource, PointerDetails,
    UiEvent,
};
use blitz_traits::node_id::NodeId;

use crate::events::{QUIET_MOUSE, QUIET_POINTER, QUIET_PRESS};
use crate::input::Button;
use crate::Doc;

/// How far a finger may move and still tap or hold, in CSS pixels.
pub const SLOP: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactPhase {
    Down,
    Move,
    Up,
    /// The system took it for something else: it never comes up.
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contact {
    /// Tells the fingers apart while they are down.
    pub id: u32,
    pub pen: bool,
    pub phase: ContactPhase,
    /// From 0 to 1.
    pub pressure: f32,
    /// In degrees.
    pub tilt: (i8, i8),
    /// The first of the fingers that are down.
    pub primary: bool,
}

thread_local! {
    static POINTER: Cell<f64> = const { Cell::new(0.0) };
}

/// What the pointer of the event that is being dispatched is, for scripts:
/// 0 for the mouse, else the thousandths of its pressure times 100000, plus its
/// `pointerId` times 10, plus 1 for a finger or 2 for a pen, and 2 more when it
/// is not the primary one.
pub fn pointer_code() -> f64 {
    POINTER.get()
}

fn code(c: &Contact) -> f64 {
    let pressure = f64::from((c.pressure.clamp(0.0, 1.0) * 1000.0).round());
    let id = f64::from((c.id % 1000) + 2);
    let kind = if c.pen { 2.0 } else { 1.0 } + if c.primary { 0.0 } else { 2.0 };
    pressure * 100_000.0 + id * 10.0 + kind
}

/// What a finger that is down does.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Touches the page.
    Touch,
    /// Rested long enough: it taps no more.
    Held,
    /// On a scrollbar: the mouse, which the page does not hear of.
    Mouse,
    /// Drags something of the page.
    Drag,
    /// Selects text; the menu comes when it is up.
    Select((NodeId, f32, f32)),
}

pub(crate) struct Gesture {
    id: u32,
    kind: Kind,
    start: (f32, f32),
    /// What it went down on, which the touch events keep going to.
    target: NodeId,
    /// It has not moved far, so it may tap, hold, or start to pan.
    near: bool,
    /// The page wants no gesture of this touch: no pan, no tap.
    refused: bool,
    /// The page wants no mouse events of it (`pointerdown` was prevented).
    no_mouse: bool,
    /// Its pointer was cancelled: only touch events go on.
    cancelled: bool,
    pan: Option<TouchPan>,
}

/// Whether a press there begins a drag of something.
fn draggable(doc: &blitz_dom::BaseDocument, mut at: Option<NodeId>) -> bool {
    while let Some(node) = at.and_then(|id| doc.get_node(id)) {
        if let Some(value) = node.attr(blitz_dom::local_name!("draggable")) {
            return value == "true";
        }
        at = node.parent;
    }
    false
}

/// Whether a long press there selects no text: what one presses is not read.
fn pressable(doc: &blitz_dom::BaseDocument, mut at: Option<NodeId>) -> bool {
    while let Some(node) = at.and_then(|id| doc.get_node(id)) {
        let named = node.element_data().is_some_and(|el| {
            matches!(&*el.name.local, "button" | "summary" | "select" | "a")
        });
        if named || node.attr(blitz_dom::local_name!("role")) == Some("button") {
            return true;
        }
        at = node.parent;
    }
    false
}

impl Doc {
    /// `c` is at a point of the viewport, in CSS pixels.
    pub fn contact(&mut self, x: f32, y: f32, c: &Contact, mods: u32) {
        POINTER.set(code(c));
        if c.pen {
            self.of_contact(c, |doc| match c.phase {
                ContactPhase::Down => doc.pointer_down(x, y, Button::Main, mods),
                ContactPhase::Move => doc.pointer_move(x, y, mods),
                ContactPhase::Up => doc.pointer_up(x, y, Button::Main, mods),
                ContactPhase::Cancel => doc.pointer_cancel(),
            });
        } else {
            match c.phase {
                ContactPhase::Down => self.finger_down(x, y, c, mods),
                ContactPhase::Move => self.finger_move(x, y, c, mods),
                ContactPhase::Up | ContactPhase::Cancel => self.finger_up(x, y, c, mods),
            }
        }
        POINTER.set(0.0);
    }

    /// Runs what makes events of the pointer of `c`, not of the mouse.
    fn of_contact<R>(&mut self, c: &Contact, run: impl FnOnce(&mut Self) -> R) -> R {
        let id = if c.pen {
            BlitzPointerId::PEN
        } else {
            BlitzPointerId::finger(u64::from(c.id % 1000))
        };
        let details = PointerDetails {
            pressure: f64::from(c.pressure),
            tilt_x: c.tilt.0,
            tilt_y: c.tilt.1,
            ..PointerDetails::default()
        };
        self.contact = Some((id, details, c.primary));
        let result = run(self);
        self.contact = None;
        result
    }

    /// Runs what acts as the mouse, telling only what `quiet` lets through.
    fn quietly<R>(&mut self, quiet: u8, run: impl FnOnce(&mut Self) -> R) -> R {
        let before = self.outcome.quiet.replace(quiet);
        let result = run(self);
        self.outcome.quiet.set(before);
        result
    }

    fn finger_event(
        &mut self,
        x: f32,
        y: f32,
        c: &Contact,
        mods: u32,
        make: fn(BlitzPointerEvent) -> UiEvent,
    ) {
        self.of_contact(c, |doc| {
            let event = doc.pointer(x, y, Button::Main, mods);
            doc.ui_event(make(event));
        });
    }

    /// Sends a touch event. True when a listener prevented it.
    #[allow(clippy::too_many_arguments)]
    fn touch_event(
        &mut self,
        target: NodeId,
        (x, y): (f32, f32),
        c: &Contact,
        mods: u32,
        cancelable: bool,
        make: fn(BlitzPointerEvent) -> DomEventData,
    ) -> bool {
        if self.doc.get_node(target).is_none() {
            return false;
        }
        self.of_contact(c, |doc| {
            let data = make(doc.pointer(x, y, Button::Main, mods));
            let mut event = DomEvent::new(target, data, EventDispatchSource::UserAgent);
            event.cancelable = cancelable;
            doc.outcome.touch_prevented.set(false);
            doc.driver().handle_dom_event(event);
            doc.outcome.touch_prevented.replace(false)
        })
    }

    fn node_under(&self, x: f32, y: f32) -> Option<NodeId> {
        let scroll = self.doc.viewport_scroll();
        self.doc
            .hit(x + scroll.x as f32, y + scroll.y as f32)
            .and_then(|hit| self.doc.nearest_non_anonymous_ancestor(hit.node_id))
            .or_else(|| self.doc.try_root_element().map(|root| root.id))
    }

    fn finger_down(&mut self, x: f32, y: f32, c: &Contact, mods: u32) {
        self.fingers.retain(|g| g.id != c.id);
        let Some(target) = self.node_under(x, y) else {
            return;
        };
        let scroll = self.doc.viewport_scroll();
        let bar = self.doc.scrollbar_at(x + scroll.x as f32, y + scroll.y as f32);
        let mut gesture = Gesture {
            id: c.id,
            kind: if bar { Kind::Mouse } else { Kind::Touch },
            start: (x, y),
            target,
            near: true,
            refused: false,
            no_mouse: false,
            cancelled: false,
            pan: None,
        };
        if bar {
            self.quietly(QUIET_POINTER | QUIET_MOUSE, |doc| {
                doc.pointer_down(x, y, Button::Main, mods);
            });
            self.fingers.push(gesture);
            return;
        }
        self.pointer = Some((x, y));
        self.buttons |= Button::Main.bit();
        self.outcome.press_prevented.set(false);
        // A new pointer comes from nowhere, whatever the last one left hovered.
        self.quietly(QUIET_POINTER | QUIET_MOUSE, |doc| {
            let event = doc.pointer(x, y, Button::Main, mods);
            doc.driver().handle_pointer_leave(&event);
        });
        self.finger_event(x, y, c, mods, UiEvent::PointerDown);
        gesture.no_mouse = self.outcome.press_prevented.get();
        // As in browsers, a finger stays with what it went down on.
        let id = BlitzPointerId::finger(u64::from(c.id % 1000));
        if self.doc.pointer_capture_target(id).is_none() {
            self.doc.set_pointer_capture(target, id);
        }
        gesture.refused =
            self.touch_event(target, (x, y), c, mods, true, DomEventData::TouchStart);
        self.fingers.push(gesture);
    }

    fn finger_move(&mut self, x: f32, y: f32, c: &Contact, mods: u32) {
        let Some(at) = self.fingers.iter().position(|g| g.id == c.id) else {
            return;
        };
        let mut g = self.fingers.remove(at);
        match g.kind {
            Kind::Mouse | Kind::Select(_) => {
                self.quietly(QUIET_POINTER | QUIET_MOUSE, |doc| doc.pointer_move(x, y, mods));
            }
            Kind::Drag => {
                let before = self.dragging();
                self.finger_drag = true;
                self.quietly(QUIET_POINTER | QUIET_MOUSE, |doc| doc.pointer_move(x, y, mods));
                self.finger_drag = false;
                // The page hears that the finger is taken when the drag begins.
                if !before && self.dragging() {
                    g.cancelled = true;
                    self.finger_event(x, y, c, mods, UiEvent::PointerCancel);
                    self.touch_event(g.target, (x, y), c, mods, false, DomEventData::TouchCancel);
                }
            }
            Kind::Touch | Kind::Held => {
                self.pointer = Some((x, y));
                let (dx, dy) = (x - g.start.0, y - g.start.1);
                let left = g.near && dx.hypot(dy) > SLOP;
                if left {
                    g.near = false;
                }
                if !g.cancelled {
                    self.finger_event(x, y, c, mods, UiEvent::PointerMove);
                }
                let panning = g.pan.is_some();
                let prevented = self.touch_event(
                    g.target,
                    (x, y),
                    c,
                    mods,
                    !panning,
                    DomEventData::TouchMove,
                );
                g.refused |= prevented;
                if let Some(pan) = &mut g.pan {
                    if self.doc.pan_move(pan, x, y) {
                        self.shell.mark_redraw();
                    }
                } else if left && c.primary && !g.refused {
                    // The way it went first says what it pans.
                    let (across, down) = self.doc.touch_pan_axes(g.target);
                    if if dx.abs() > dy.abs() { across } else { down } {
                        g.pan = Some(self.doc.start_pan(g.target, x, y));
                        g.cancelled = true;
                        self.finger_event(x, y, c, mods, UiEvent::PointerCancel);
                    }
                }
            }
        }
        self.fingers.insert(at, g);
    }

    fn finger_up(&mut self, x: f32, y: f32, c: &Contact, mods: u32) {
        let Some(at) = self.fingers.iter().position(|g| g.id == c.id) else {
            return;
        };
        let g = self.fingers.remove(at);
        if self.fingers.is_empty() {
            self.buttons &= !Button::Main.bit();
        }
        let lost = c.phase == ContactPhase::Cancel;
        match g.kind {
            Kind::Mouse => self.quietly(QUIET_POINTER | QUIET_MOUSE, |doc| {
                if lost {
                    doc.pointer_cancel();
                } else {
                    doc.pointer_up(x, y, Button::Main, mods);
                }
            }),
            Kind::Drag if self.dragging() => {
                self.quietly(QUIET_POINTER | QUIET_MOUSE, |doc| {
                    if lost {
                        doc.edit(|ed| ed.cancel_drag());
                    } else {
                        doc.pointer_up(x, y, Button::Main, mods);
                    }
                    doc.buttons &= !Button::Main.bit();
                });
            }
            Kind::Select(menu) => {
                self.buttons &= !Button::Main.bit();
                self.edit(|ed| ed.release());
                if !lost {
                    self.shell.context_menu(menu.0, menu.1, menu.2);
                }
            }
            Kind::Touch | Kind::Held | Kind::Drag => {
                let dragged = g.kind == Kind::Drag;
                if dragged {
                    // It never moved: no drag, and the menu of the thing.
                    self.quietly(QUIET_POINTER | QUIET_MOUSE, |doc| doc.pointer_cancel());
                }
                self.pointer = Some((x, y));
                if !g.cancelled {
                    let make = if lost { UiEvent::PointerCancel } else { UiEvent::PointerUp };
                    self.finger_event(x, y, c, mods, make);
                }
                let make = if lost { DomEventData::TouchCancel } else { DomEventData::TouchEnd };
                // As in Chromium, the end of a touch that panned cannot be prevented.
                let cancelable = !lost && g.pan.is_none();
                let prevented = self.touch_event(g.target, (x, y), c, mods, cancelable, make);
                // A finger hovers over nothing once it is up.
                self.pointer = None;
                if let Some(pan) = g.pan {
                    self.doc.end_pan(pan);
                } else if lost || !c.primary {
                } else if dragged {
                    self.context_menu_of(g.target, x, y, c);
                    if let Some(menu) = self.outcome.context_menu.take() {
                        self.shell.context_menu(menu.0, menu.1, menu.2);
                    }
                } else if g.kind == Kind::Touch && g.near && !g.refused && !prevented {
                    self.tap(x, y, mods, g.no_mouse);
                }
            }
        }
    }

    /// The mouse events of a tap, the focus they bring, and the click.
    fn tap(&mut self, x: f32, y: f32, mods: u32, no_mouse: bool) {
        let quiet = if no_mouse {
            QUIET_POINTER | QUIET_MOUSE | QUIET_PRESS
        } else {
            QUIET_POINTER
        };
        // The mouse comes from where the last tap left it, so that what it leaves hears of it.
        if let Some((from_x, from_y)) = self.tapped.replace((x, y)) {
            self.quietly(QUIET_POINTER | QUIET_MOUSE, |doc| {
                doc.pointer_move(from_x, from_y, mods);
            });
        }
        self.quietly(quiet, |doc| {
            doc.pointer_move(x, y, mods);
            doc.pointer_down(x, y, Button::Main, mods);
            doc.pointer_up(x, y, Button::Main, mods);
        });
        // What is under it stays hovered, but no pointer is there to follow the page.
        self.pointer = None;
    }

    /// Sends `contextmenu`; what did not prevent it is in the outcome.
    fn context_menu_of(&mut self, target: NodeId, x: f32, y: f32, c: &Contact) {
        self.outcome.context_menu.set(None);
        self.of_contact(c, |doc| {
            let data = DomEventData::ContextMenu(doc.pointer(x, y, Button::Secondary, 0));
            doc.dispatch(target, data);
        });
    }

    /// A finger rested where it went down: it takes what can be dragged, else it
    /// asks for the context menu and selects the word there. False when it had
    /// moved away, or the page took the touch for itself.
    pub fn long_press(&mut self, c: &Contact) -> bool {
        let Some(at) = self.fingers.iter().position(|g| g.id == c.id) else {
            return false;
        };
        let g = &self.fingers[at];
        if g.kind != Kind::Touch || !g.near || g.refused || !c.primary {
            return false;
        }
        let ((x, y), target) = (g.start, g.target);
        POINTER.set(code(c));
        let kind = if draggable(&self.doc, Some(target)) {
            self.quietly(QUIET_POINTER | QUIET_MOUSE, |doc| {
                doc.pointer_down(x, y, Button::Main, 0);
            });
            Kind::Drag
        } else {
            self.context_menu_of(target, x, y, c);
            match self.outcome.context_menu.take() {
                Some(menu) if self.select_word(x, y, target) => Kind::Select(menu),
                Some(menu) => {
                    self.focus_pressed(Some(target));
                    self.shell.context_menu(menu.0, menu.1, menu.2);
                    Kind::Held
                }
                None => Kind::Held,
            }
        };
        POINTER.set(0.0);
        if let Some(g) = self.fingers.get_mut(at) {
            g.kind = kind;
        }
        true
    }

    /// Selects the word at a point as a double click would, and keeps the press
    /// so that a finger that goes on extends it.
    fn select_word(&mut self, x: f32, y: f32, under: NodeId) -> bool {
        // Only on words of its own, or in a field: the engine would take the nearest.
        let words = self.doc.get_node(under).is_some_and(|node| {
            node.element_data().is_some_and(|el| el.text_input_data().is_some())
                || node.children.iter().any(|&child| {
                    let text = self.doc.get_node(child).and_then(|c| c.text_data());
                    text.is_some_and(|t| !t.content.trim().is_empty())
                })
        });
        if !words || pressable(&self.doc, Some(under)) {
            return false;
        }
        let scroll = self.doc.viewport_scroll();
        self.doc.forget_press();
        self.doc.count_press(x + scroll.x as f32, y + scroll.y as f32);
        self.quietly(QUIET_POINTER | QUIET_MOUSE, |doc| {
            doc.pointer_down(x, y, Button::Main, 0);
        });
        let selected = !self.edit_state().selection.trim().is_empty();
        if !selected {
            self.quietly(QUIET_POINTER | QUIET_MOUSE, |doc| doc.pointer_cancel());
        }
        selected
    }
}
