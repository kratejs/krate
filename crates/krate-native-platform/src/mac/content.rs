//! The view of a window that holds webviews, and draws and moves the dividers
//! between them.

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSColor, NSCursor, NSEvent, NSRectFill, NSResponder, NSView};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize};
use objc2_web_kit::WKWebView;

use super::window::{MacWindow, Of, native_rect};
use super::{Mac, callback};
use crate::layout::Axis;
use crate::toolkit::Native;
use crate::{WindowOptions, WindowRef};

define_class!(
    // SAFETY: the overrides keep to what NSView asks of them.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KrateContentView"]
    #[ivars = Of]
    /// Holds the webviews, and draws and moves the dividers between them.
    pub struct Content;

    impl Content {
        /// Counts from the top, like the layout.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            // SAFETY: the same method of NSView.
            unsafe { msg_send![super(self), setFrameSize: size] }
            callback((), |core| {
                core.resized(self.ivars().0);
                if let Ok(w) = core.window(self.ivars().0) {
                    w.handle.place_lights();
                }
            });
        }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) {
            callback((), |core| {
                NSColor::separatorColor().set();
                for (_, r) in core.dividers(self.ivars().0) {
                    NSRectFill(native_rect(r));
                }
            });
        }

        /// A thin divider can also be grabbed a little beside it, where the
        /// webviews are.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            if self.grabs(point) {
                Some(Retained::into_super(self.retain_self()))
            } else {
                // SAFETY: the same method of NSView.
                unsafe { msg_send![super(self), hitTest: point] }
            }
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let (x, y) = self.position(event);
            callback(false, |core| core.grab_divider(self.ivars().0, x, y));
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let (x, y) = self.position(event);
            callback(false, |core| core.drag_divider(self.ivars().0, x, y));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _: &NSEvent) {
            callback(false, |core| core.drop_divider(self.ivars().0));
            if let Some(window) = self.window() {
                window.invalidateCursorRectsForView(self);
            }
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            callback((), |core| {
                let slop = f64::from(Mac::SLOP);
                for (axis, r) in core.dividers(self.ivars().0) {
                    #[allow(deprecated)]
                    let cursor = match axis {
                        Axis::Horizontal => NSCursor::resizeLeftRightCursor(),
                        Axis::Vertical => NSCursor::resizeUpDownCursor(),
                    };
                    let mut r = native_rect(r);
                    r.origin.x -= slop;
                    r.origin.y -= slop;
                    r.size.width += 2.0 * slop;
                    r.size.height += 2.0 * slop;
                    self.addCursorRect_cursor(r, &cursor);
                }
            });
        }
    }
);

impl Content {
    pub fn new(mtm: MainThreadMarker, id: WindowRef, o: &WindowOptions) -> Retained<Self> {
        let content = Self::alloc(mtm).set_ivars(Of(id));
        // SAFETY: the designated initializer of NSView.
        unsafe { msg_send![super(content), initWithFrame: MacWindow::first_rect(o)] }
    }

    /// Whether there is a divider at a point of the view around this one.
    fn grabs(&self, point: NSPoint) -> bool {
        // SAFETY: the superview lives while its child is asked.
        let from = unsafe { self.superview() };
        let p = self.convertPoint_fromView(point, from.as_deref());
        callback(false, |core| {
            let at = core.divider_at(self.ivars().0, p.x as i32, p.y as i32);
            at.is_some()
        })
    }

    fn position(&self, event: &NSEvent) -> (i32, i32) {
        let p = self.convertPoint_fromView(event.locationInWindow(), None);
        (p.x as i32, p.y as i32)
    }

    fn retain_self(&self) -> Retained<Self> {
        // SAFETY: the object is alive, as it is borrowed.
        unsafe { Retained::retain(std::ptr::from_ref(self).cast_mut()) }
            .expect("a borrowed object is not null")
    }
}

impl MacWindow {
    pub fn add(&self, web: &WKWebView) {
        // WebKit takes a window on no screen for one that is covered, and
        // stops the animation frames of its page.
        // SAFETY: the private setter takes one BOOL and is only sent where it
        // exists.
        unsafe {
            if self.offscreen && web.respondsToSelector(sel!(_setWindowOcclusionDetectionEnabled:))
            {
                let () = msg_send![web, _setWindowOcclusionDetectionEnabled: false];
            }
        }
        self.content.addSubview(web);
    }

    pub fn focus(&self, web: &WKWebView) {
        self.frame.makeFirstResponder(Some(web));
    }
}
