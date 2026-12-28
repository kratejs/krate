//! Windows. AppKit counts from the bottom of the main screen, the app from
//! its top.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSFloatingWindowLevel, NSNormalWindowLevel, NSResponder, NSScreen, NSView,
    NSVisualEffectView, NSWindow, NSWindowDelegate, NSWindowOcclusionState, NSWindowStyleMask,
};
use objc2_foundation::{
    NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
};

use krate_native_proto::manifest::PointSpec;

use super::chrome;
use super::desk::host;
use crate::chrome::Look;
use crate::layout::Rect;
use crate::toolkit::Client;
use crate::{WindowCommand, WindowOptions, WindowRef, WindowState};

/// The number of the window something belongs to.
pub struct Of(pub WindowRef);

define_class!(
    // SAFETY: only overrides two questions of NSWindow.
    #[unsafe(super(NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KrateWindow"]
    pub struct Frame;

    impl Frame {
        /// A window without a title bar takes no keys otherwise.
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool {
            true
        }
    }
);

define_class!(
    // SAFETY: NSObject has no rules for subclasses.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KrateWindowDelegate"]
    #[ivars = Of]
    struct Delegate;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the methods have the types of the protocol.
    unsafe impl NSWindowDelegate for Delegate {
        #[unsafe(method(windowShouldClose:))]
        fn should_close(&self, _: &NSWindow) -> bool {
            host((), |h| h.close_requested(self.ivars().0));
            false
        }

        #[unsafe(method(windowWillClose:))]
        fn will_close(&self, _: &NSNotification) {
            host((), |h| h.will_close(self.ivars().0));
        }

        #[unsafe(method(windowDidMiniaturize:))]
        fn did_miniaturize(&self, _: &NSNotification) {
            host((), |h| h.visible_changed(self.ivars().0, false));
        }

        #[unsafe(method(windowDidDeminiaturize:))]
        fn did_deminiaturize(&self, _: &NSNotification) {
            host((), |h| h.visible_changed(self.ivars().0, true));
        }

        // The user has a button for full screen, too.
        #[unsafe(method(windowWillEnterFullScreen:))]
        fn will_enter_full(&self, _: &NSNotification) {
            self.with_window(|w| w.full_changes(true));
        }

        #[unsafe(method(windowWillExitFullScreen:))]
        fn will_exit_full(&self, _: &NSNotification) {
            self.with_window(|w| w.full_changes(false));
        }

        #[unsafe(method(windowDidEnterFullScreen:))]
        fn did_enter_full(&self, _: &NSNotification) {
            self.full_changed(true);
        }

        #[unsafe(method(windowDidExitFullScreen:))]
        fn did_exit_full(&self, _: &NSNotification) {
            self.full_changed(false);
        }

        #[unsafe(method(windowDidFailToEnterFullScreen:))]
        fn failed_to_enter_full(&self, _: &NSWindow) {
            self.with_window(|w| w.full.set(Full::Is(false)));
        }

        #[unsafe(method(windowDidFailToExitFullScreen:))]
        fn failed_to_exit_full(&self, _: &NSWindow) {
            self.with_window(|w| w.full.set(Full::Is(true)));
        }

        #[unsafe(method(windowDidEndSheet:))]
        fn did_end_sheet(&self, _: &NSNotification) {
            host((), |h| h.sheet_ended(self.ivars().0));
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn did_become_key(&self, _: &NSNotification) {
            host((), |h| h.focus_changed(self.ivars().0, true));
        }

        #[unsafe(method(windowDidResignKey:))]
        fn did_resign_key(&self, _: &NSNotification) {
            host((), |h| h.focus_changed(self.ivars().0, false));
        }
    }

    impl Delegate {
        #[unsafe(method(windowDidChangeOcclusionState:))]
        fn did_change_occlusion(&self, _: &NSNotification) {
            let id = self.ivars().0;
            if let Some(w) = host(None, |h| h.window(id)) {
                let seen = w.frame.occlusionState().contains(NSWindowOcclusionState::Visible);
                host((), |h| h.covered(id, !seen));
            }
        }

        /// The button for a new tab in a tab bar. It is shown because
        /// somebody answers it.
        #[unsafe(method(newWindowForTab:))]
        fn new_tab(&self, _: Option<&AnyObject>) {
            host((), |h| h.new_tab(self.ivars().0));
        }
    }
);

impl Delegate {
    fn with_window(&self, f: impl FnOnce(&MacWindow)) {
        if let Some(w) = host(None, |h| h.window(self.ivars().0)) {
            f(&w);
        }
    }

    fn full_changed(&self, now: bool) {
        let id = self.ivars().0;
        self.with_window(|w| {
            let Some(wanted) = w.full_changed(now) else {
                return;
            };
            // AppKit is not done before this callback returns.
            let change = move || {
                if let Some(w) = host(None, |h| h.window(id)) {
                    w.set_full(wanted);
                }
            };
            host((), |h| h.post(Box::new(change)));
        });
    }
}

/// Full screen comes and goes with an animation, and AppKit ignores whoever
/// asks for it meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Full {
    Is(bool),
    /// On the way there.
    Changing(bool),
    /// On the way to the first one, and to go on to the second.
    Then(bool, bool),
}

pub fn native_rect(r: Rect) -> NSRect {
    NSRect::new(
        NSPoint::new(r.x.into(), r.y.into()),
        NSSize::new(r.width.into(), r.height.into()),
    )
}

/// The app's number for a window, if it is one of its own.
pub fn id_of(window: &NSWindow) -> Option<WindowRef> {
    let delegate = window.delegate()?;
    // SAFETY: every object can be asked for its class.
    let own: bool =
        unsafe { msg_send![&*delegate, isKindOfClass: <Delegate as objc2::ClassType>::class()] };
    if !own {
        return None;
    }
    let delegate: *const ProtocolObject<dyn NSWindowDelegate> = &*delegate;
    // SAFETY: the class was just checked.
    Some(unsafe { &*delegate.cast::<Delegate>() }.ivars().0)
}

/// Far from every screen, down and to the left.
const NOWHERE: f64 = -30_000.0;

pub struct MacWindow {
    pub frame: Retained<Frame>,
    /// The window does not hold on to it.
    _delegate: Retained<Delegate>,
    pub content: Retained<NSView>,
    pub resizable: bool,
    pub(super) offscreen: bool,
    full: Cell<Full>,
    /// The material behind the content.
    pub effect: RefCell<Option<Retained<NSVisualEffectView>>>,
    /// Where the app wants the traffic lights, and how far they are apart.
    pub lights: RefCell<Option<PointSpec>>,
    pub spacing: Cell<f64>,
}

/// The height of the screen whose lower left corner is the origin.
pub fn main_height(mtm: MainThreadMarker) -> f64 {
    let first = NSScreen::screens(mtm).firstObject();
    first.map_or(0.0, |s| s.frame().size.height)
}

impl MacWindow {
    /// Where the content of a window is before it has a place.
    pub fn first_rect(o: &WindowOptions) -> NSRect {
        let size = NSSize::new(o.width.max(1).into(), o.height.max(1).into());
        NSRect::new(NSPoint::ZERO, size)
    }

    pub fn new(
        mtm: MainThreadMarker,
        id: WindowRef,
        o: &WindowOptions,
        look: &Look,
        content: Retained<NSView>,
    ) -> Self {
        let mut style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable;
        if o.resizable {
            style |= NSWindowStyleMask::Resizable;
        }
        // One without a frame may be outside all screens, where WebKit still
        // draws it.
        let style = if o.offscreen {
            NSWindowStyleMask::Borderless
        } else {
            chrome::styled(style, look.title_bar)
        };
        // SAFETY: the designated initializers with their own types.
        let (frame, delegate): (Retained<Frame>, Retained<Delegate>) = unsafe {
            let delegate = Delegate::alloc(mtm).set_ivars(Of(id));
            (
                msg_send![
                    Frame::alloc(mtm),
                    initWithContentRect: Self::first_rect(o),
                    styleMask: style,
                    backing: NSBackingStoreType::Buffered,
                    defer: false,
                ],
                msg_send![super(delegate), init],
            )
        };
        // SAFETY: the window is owned here, so AppKit must not release it.
        unsafe { frame.setReleasedWhenClosed(false) };
        frame.setTitle(&NSString::from_str(&o.title));
        frame.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        frame.setContentView(Some(&content));
        if o.offscreen {
            frame.setFrameOrigin(NSPoint::new(NOWHERE, NOWHERE));
            frame.setHasShadow(false);
            frame.setIgnoresMouseEvents(true);
            frame.setExcludedFromWindowsMenu(true);
        } else {
            frame.center();
        }
        let window = Self {
            frame,
            _delegate: delegate,
            content,
            resizable: o.resizable,
            offscreen: o.offscreen,
            full: Cell::new(Full::Is(false)),
            effect: RefCell::default(),
            lights: RefCell::default(),
            spacing: Cell::new(0.0),
        };
        // A plain window is left to AppKit.
        if *look != Look::default()
            && let Err(e) = window.dress(look)
        {
            eprintln!("krate: a window lacks what was asked for: {e}");
        }
        window
    }

    pub fn show_first(&self) {
        if self.offscreen {
            self.frame.orderFront(None);
        } else {
            self.frame.makeKeyAndOrderFront(None);
        }
    }

    pub fn close(&self) {
        self.frame.close();
    }

    pub fn repaint(&self) {
        self.content.setNeedsDisplay(true);
        self.frame.invalidateCursorRectsForView(&self.content);
    }

    pub fn client(&self) -> Client {
        let size = self.content.bounds().size;
        Client {
            width: size.width as i32,
            height: size.height as i32,
            scale: 1.0,
        }
    }

    fn set_full(&self, on: bool) {
        match self.full.get() {
            Full::Is(now) if now != on => {
                self.full.set(Full::Changing(on));
                self.frame.toggleFullScreen(None);
            }
            Full::Is(_) => {}
            Full::Changing(to) | Full::Then(to, _) => self.full.set(Full::Then(to, on)),
        }
    }

    /// AppKit starts to change. When the app asked for it, it may have asked
    /// for more by now.
    fn full_changes(&self, to: bool) {
        if let Full::Is(_) = self.full.get() {
            self.full.set(Full::Changing(to));
        }
    }

    /// Tells what is still wanted.
    fn full_changed(&self, now: bool) -> Option<bool> {
        let before = self.full.replace(Full::Is(now));
        if !now {
            self.place_lights();
        }
        match before {
            Full::Then(_, wanted) => Some(wanted),
            _ => None,
        }
    }

    fn has(&self, style: NSWindowStyleMask) -> bool {
        self.frame.styleMask().contains(style)
    }

    pub fn command(&self, command: &WindowCommand) {
        use WindowCommand as C;
        let w = &self.frame;
        match command {
            C::SetTitle(title) => w.setTitle(&NSString::from_str(&title.replace('\0', ""))),
            C::SetSize(width, height) => {
                let f = w.frame();
                let top = NSPoint::new(f.origin.x, f.origin.y + f.size.height);
                w.setContentSize(NSSize::new((*width).max(1).into(), (*height).max(1).into()));
                // It would grow upwards otherwise.
                w.setFrameTopLeftPoint(top);
            }
            C::SetPosition(x, y) => {
                let top = main_height(w.mtm()) - f64::from(*y);
                w.setFrameTopLeftPoint(NSPoint::new((*x).into(), top));
            }
            C::SetAlwaysOnTop(on) => w.setLevel(if *on {
                NSFloatingWindowLevel
            } else {
                NSNormalWindowLevel
            }),
            C::SetFullscreen(on) => self.set_full(*on),
            C::Minimize => w.miniaturize(None),
            C::Maximize => {
                if !w.isZoomed() {
                    // A window that cannot be resized does not zoom.
                    if !self.resizable {
                        return;
                    }
                    w.zoom(None);
                }
            }
            C::Restore => {
                if self.has(NSWindowStyleMask::FullScreen) {
                    self.set_full(false);
                    return;
                }
                if w.isMiniaturized() {
                    w.deminiaturize(None);
                }
                if self.resizable && w.isZoomed() {
                    w.zoom(None);
                }
            }
            C::Focus => {
                if w.isMiniaturized() {
                    w.deminiaturize(None);
                }
                w.makeKeyAndOrderFront(None);
            }
            C::Show => w.orderFront(None),
            C::Hide => w.orderOut(None),
            C::Close | C::SetDecorated(_) | C::SetPreventClose(_) | C::Release => {}
        }
    }

    pub fn state(&self) -> WindowState {
        let w = &self.frame;
        let f = w.frame();
        let client = self.client();
        WindowState {
            x: f.origin.x as i32,
            y: (main_height(w.mtm()) - f.origin.y - f.size.height) as i32,
            width: client.width,
            height: client.height,
            // A window that cannot be resized says it is always zoomed.
            maximized: self.resizable && w.isZoomed() && !self.has(NSWindowStyleMask::FullScreen),
            minimized: w.isMiniaturized(),
            fullscreen: self.has(NSWindowStyleMask::FullScreen),
            always_on_top: w.level() >= NSFloatingWindowLevel,
            // The core knows.
            decorated: true,
            visible: w.isVisible() || w.isMiniaturized(),
            focused: w.isKeyWindow(),
            title: w.title().to_string(),
        }
    }
}
