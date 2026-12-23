//! The last press of a mouse button in the app. Pages hear of a press in their
//! own process, so by the time they answer AppKit has forgotten it.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::Message;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSEvent, NSEventMask, NSEventType, NSWindow};
use objc2_foundation::NSPoint;

pub struct Press {
    last: Rc<RefCell<Option<Retained<NSEvent>>>>,
    /// Watches as long as the app runs.
    _monitor: Option<Retained<AnyObject>>,
}

impl Press {
    pub(super) fn new() -> Self {
        let last = Rc::new(RefCell::new(None));
        let seen = Rc::clone(&last);
        let watch = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: AppKit passes a live event.
            seen.replace(Some(unsafe { event.as_ref() }.retain()));
            event.as_ptr()
        });
        let presses = NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown;
        // SAFETY: the block gives the event back.
        let monitor =
            unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(presses, &watch) };
        Self {
            last,
            _monitor: monitor,
        }
    }

    /// The press of the left button, while that is still down.
    pub fn held(&self) -> Option<Retained<NSEvent>> {
        let press = self.last.borrow().clone()?;
        let left = press.r#type() == NSEventType::LeftMouseDown;
        (left && NSEvent::pressedMouseButtons() & 1 != 0).then_some(press)
    }

    /// Where the last press was, if it was in this window.
    pub fn place_in(&self, window: &NSWindow) -> Option<NSPoint> {
        let press = self.last.borrow().clone()?;
        (press.windowNumber() == window.windowNumber()).then(|| press.locationInWindow())
    }
}
