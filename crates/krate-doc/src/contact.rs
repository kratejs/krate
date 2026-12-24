//! A finger or a pen on the screen. The engine pans with a finger (with a fling
//! and `touch-action`), sends touch events and makes a click of a tap; a pen
//! acts as a mouse that has a pressure.

use std::cell::Cell;

use blitz_traits::events::{BlitzPointerId, PointerDetails, UiEvent};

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
/// `pointerId` times 10, plus 1 for a finger or 2 for a pen.
pub fn pointer_code() -> f64 {
    POINTER.get()
}

fn code(c: &Contact) -> f64 {
    let pressure = f64::from((c.pressure.clamp(0.0, 1.0) * 1000.0).round());
    let id = f64::from((c.id % 1000) + 2);
    pressure * 100_000.0 + id * 10.0 + if c.pen { 2.0 } else { 1.0 }
}

impl Doc {
    /// `c` is at a point of the viewport, in CSS pixels.
    pub fn contact(&mut self, x: f32, y: f32, c: &Contact, mods: u32) {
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
        POINTER.set(code(c));
        if c.pen {
            match c.phase {
                ContactPhase::Down => self.pointer_down(x, y, Button::Main, mods),
                ContactPhase::Move => self.pointer_move(x, y, mods),
                ContactPhase::Up => self.pointer_up(x, y, Button::Main, mods),
                ContactPhase::Cancel => self.pointer_cancel(),
            }
        } else {
            self.finger(x, y, c, mods);
        }
        POINTER.set(0.0);
        self.contact = None;
    }

    fn finger(&mut self, x: f32, y: f32, c: &Contact, mods: u32) {
        self.pointer = Some((x, y));
        match c.phase {
            ContactPhase::Down => {
                if c.primary {
                    self.tap = Some((x, y));
                }
                self.buttons |= Button::Main.bit();
            }
            ContactPhase::Move => {
                if self.tap.is_some_and(|(tx, ty)| (x - tx).hypot(y - ty) > SLOP) {
                    self.tap = None;
                }
            }
            ContactPhase::Up | ContactPhase::Cancel => self.buttons &= !Button::Main.bit(),
        }
        let event = self.pointer(x, y, Button::Main, mods);
        let event = match c.phase {
            ContactPhase::Down => UiEvent::PointerDown(event),
            ContactPhase::Move => UiEvent::PointerMove(event),
            ContactPhase::Up => UiEvent::PointerUp(event),
            ContactPhase::Cancel => UiEvent::PointerCancel(event),
        };
        // A finger hovers over nothing once it is up.
        let scroll = self.doc.viewport_scroll();
        let under = self
            .doc
            .hit(x + scroll.x as f32, y + scroll.y as f32)
            .and_then(|hit| self.doc.nearest_non_anonymous_ancestor(hit.node_id));
        self.ui_event(event);
        // A tap moves the focus, as a press of the mouse does.
        if c.phase == ContactPhase::Up && c.primary && self.tap.take().is_some() {
            self.focus_pressed(under);
        }
    }

    /// A finger rested where it went down: it asks for the context menu there,
    /// as a right click does. False when it had moved away.
    pub fn long_press(&mut self, c: &Contact) -> bool {
        let Some((x, y)) = self.tap.take() else {
            return false;
        };
        let cancel = Contact {
            phase: ContactPhase::Cancel,
            ..*c
        };
        self.contact(x, y, &cancel, 0);
        self.pointer_down(x, y, Button::Secondary, 0);
        self.pointer_up(x, y, Button::Secondary, 0);
        true
    }
}
