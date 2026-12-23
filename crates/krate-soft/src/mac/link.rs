//! Tells when the display wants the next picture.

use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use block2::RcBlock;
use krate_native_platform::WindowRef;
use krate_native_platform::backend::mac::soon;
use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2::sel;
use objc2_core_foundation::CFRetained;
use objc2_core_video::{CVDisplayLink, CVOptionFlags, CVReturn, CVTimeStamp};
use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes};
use objc2_quartz_core::CADisplayLink;

use super::view::Canvas;

pub enum Link {
    /// Since macOS 14. It follows the window from display to display.
    New(Retained<CADisplayLink>),
    /// It calls on a thread of its own.
    Old(CFRetained<CVDisplayLink>),
}

impl Link {
    /// One that rests. It calls `krateFrame:` of the view, or [`super::frame`].
    pub fn new(view: &Canvas, id: WindowRef) -> Option<Self> {
        if view.respondsToSelector(sel!(displayLinkWithTarget:selector:)) {
            // SAFETY: the view has the method, which takes the link.
            let link = unsafe { view.displayLinkWithTarget_selector(view, sel!(krateFrame:)) };
            link.setPaused(true);
            // SAFETY: a constant of the framework. The common modes are also those
            // of a resize, of menus and of dialogs.
            unsafe { link.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes) };
            return Some(Self::New(link));
        }
        Self::old(id)
    }

    #[allow(deprecated)]
    fn old(id: WindowRef) -> Option<Self> {
        let mut link: *mut CVDisplayLink = std::ptr::null_mut();
        // SAFETY: the pointer is written with an object that is the caller's own.
        let link = unsafe {
            CVDisplayLink::create_with_active_cg_displays(NonNull::from(&mut link));
            CFRetained::from_raw(NonNull::new(link)?)
        };
        let waiting = Arc::new(AtomicBool::new(false));
        let tell = RcBlock::new(
            move |_: NonNull<CVDisplayLink>,
                  _: NonNull<CVTimeStamp>,
                  _: NonNull<CVTimeStamp>,
                  _: CVOptionFlags,
                  _: NonNull<CVOptionFlags>|
                  -> CVReturn {
                // A main thread that is late gets one call and not many.
                if !waiting.swap(true, Ordering::AcqRel) {
                    let waiting = waiting.clone();
                    soon(move || {
                        waiting.store(false, Ordering::Release);
                        super::frame(id);
                    });
                }
                0
            },
        );
        // SAFETY: the link copies the block, whose captures may go to its thread.
        unsafe { link.set_output_handler(RcBlock::as_ptr(&tell)) };
        Some(Self::Old(link))
    }

    #[allow(deprecated)]
    pub fn run(&self, on: bool) {
        match self {
            Self::New(link) => {
                if link.isPaused() == on {
                    link.setPaused(!on);
                }
            }
            Self::Old(link) => {
                if link.is_running() != on {
                    if on {
                        link.start()
                    } else {
                        link.stop()
                    };
                }
            }
        }
    }

    /// The window is on this display now.
    #[allow(deprecated)]
    pub fn moved_to(&self, display: u32) {
        if let Self::Old(link) = self {
            link.set_current_cg_display(display);
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        match self {
            // It holds on to its target until then.
            Self::New(link) => link.invalidate(),
            Self::Old(_) => self.run(false),
        }
    }
}
