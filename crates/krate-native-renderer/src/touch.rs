//! Fingers and pens over a window. Each stays with what it went down on. A
//! finger that rests asks for the context menu. Over the menu bar and the
//! dividers a contact is the mouse.

use std::rc::Rc;
use std::time::{Duration, Instant};

use krate_doc::{Button, Contact, ContactPhase, SLOP};
use krate_native_platform::ViewRef;

use crate::input::{Target, Win};
use crate::window::Mods;

/// How long a finger rests before it is a long press, as in Windows.
const HOLD: Duration = Duration::from_millis(500);

/// A contact that is down.
pub struct Down {
    contact: Contact,
    /// The view it went down on; without one it acts as the mouse.
    view: Option<ViewRef>,
    at: (f64, f64),
    hold: Option<Instant>,
}

impl Win {
    /// Lets the finger or pen that is down in a page move the window. False when
    /// there is none, or the window cannot be moved so: the press goes the way of
    /// the mouse.
    pub(crate) fn carry(&self) -> bool {
        let held = self
            .contacts
            .borrow()
            .iter()
            .find(|d| d.contact.primary && d.view.is_some())
            .map(|d| (d.contact, d.view));
        let Some((contact, view)) = held else {
            return false;
        };
        if !self.os.move_by(0, 0) {
            return false;
        }
        let (x, y) = self.pointer.get();
        self.carried.set(Some((contact.id, x, y)));
        // The page has no more of it.
        if let Some(view) = view.and_then(|v| self.view(v))
            && let Target::View(view, x, y) = self.place_in(view, x, y)
        {
            let cancel = Contact {
                phase: ContactPhase::Cancel,
                ..contact
            };
            view.with(move |p| p.contact(x, y, cancel, 0));
        }
        self.contacts.borrow_mut().retain(|d| d.contact.id != contact.id);
        true
    }

    pub fn contact(self: &Rc<Self>, x: f64, y: f64, contact: Contact, mods: Mods) {
        if let Some((id, held_x, held_y)) = self.carried.get()
            && id == contact.id
        {
            match contact.phase {
                ContactPhase::Move => {
                    // The place is on the window, which follows: what is left is the way to go.
                    let (dx, dy) = ((x - held_x).round() as i32, (y - held_y).round() as i32);
                    self.os.move_by(dx, dy);
                    return;
                }
                ContactPhase::Up | ContactPhase::Cancel => return self.carried.set(None),
                ContactPhase::Down => self.carried.set(None),
            }
        }
        self.pointer.set((x, y));
        let id = (contact.id, contact.pen);
        let same = |d: &Down| (d.contact.id, d.contact.pen) == id;
        let found = self.contacts.borrow().iter().position(same);
        if contact.phase == ContactPhase::Down {
            let view = match self.target(x, y) {
                Target::View(view, ..) => Some(view),
                _ => None,
            };
            if let Some(view) = &view {
                self.focus.set(Some(view.id));
            }
            let held = !contact.pen && contact.primary && view.is_some();
            self.contacts.borrow_mut().push(Down {
                contact,
                view: view.map(|v| v.id),
                at: (x, y),
                hold: held.then(|| Instant::now() + HOLD),
            });
        }
        let ends = matches!(contact.phase, ContactPhase::Up | ContactPhase::Cancel);
        let view = match contact.phase {
            ContactPhase::Down => self.contacts.borrow().last().and_then(|d| d.view),
            _ => match found {
                Some(i) => self.contacts.borrow()[i].view,
                None => return,
            },
        };
        {
            let mut all = self.contacts.borrow_mut();
            if let Some(i) = all.iter().position(same) {
                let slop = f64::from(SLOP) * self.os.scale();
                let (from_x, from_y) = all[i].at;
                if (x - from_x).hypot(y - from_y) > slop {
                    all[i].hold = None;
                }
                if ends {
                    all.remove(i);
                }
            }
        }
        match view.and_then(|v| self.view(v)) {
            Some(view) => {
                if let Target::View(view, x, y) = self.place_in(view, x, y) {
                    view.with(move |p| p.contact(x, y, contact, mods));
                }
            }
            None => match contact.phase {
                ContactPhase::Down => {
                    self.moved(mods);
                    self.down(Button::Main, mods);
                }
                ContactPhase::Move => self.moved(mods),
                ContactPhase::Up => self.up(Button::Main, mods),
                ContactPhase::Cancel => self.press_lost(),
            },
        }
    }

    /// Makes long presses of fingers that rested. The result is when the next
    /// one is due.
    pub fn contact_tick(&self, now: Instant) -> Option<Instant> {
        let mut due = Vec::new();
        let mut next = None;
        for down in self.contacts.borrow_mut().iter_mut() {
            match down.hold {
                Some(at) if at <= now => {
                    down.hold = None;
                    due.extend(down.view.map(|v| (v, down.contact)));
                }
                at => next = [next, at].into_iter().flatten().min(),
            }
        }
        for (view, contact) in due {
            if let Some(view) = self.view(view) {
                view.with(move |p| p.long_press(contact));
            }
        }
        next
    }
}
