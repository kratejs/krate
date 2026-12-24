//! What an app of macOS has whatever draws its pages: the application and its
//! delegate, windows, menus, dialogs, the dock, the tray and global shortcuts.
//!
//! Nothing here knows a webview. [`Desk`] has it all, and tells a [`Host`] what
//! happens: the webview layer of this crate, or the windows of another backend,
//! which find the same as `backend::mac`.
//!
//! AppKit calls back while a call is still running, so no `RefCell` is borrowed
//! across one, here and in a host.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate,
    NSApplicationTerminateReply, NSEvent, NSEventModifierFlags, NSEventSubtype, NSEventType,
    NSImage, NSSharingServicePicker,
};
use objc2_core_foundation::{CFRunLoop, kCFRunLoopCommonModes};
use objc2_foundation::{
    NSArray, NSBundle, NSData, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSProcessInfo,
    NSString, NSURL,
};

pub use super::chrome::FEATURES;
pub use super::dialogs;
pub use super::drops::{drag_entries, drag_items, drag_types, take_drops};
pub use super::menus::{Chosen, Menus};
pub use super::system::{appearance, displays, power, reduced_motion, set_theme, stay_awake};
pub use super::window::{Frame, MacWindow, id_of, main_height, native_rect};
use super::{badge, shortcut, system, tray};
pub use super::{clipboard, press::Press};
use crate::macmenu::{Top, of_webview, standard};
use crate::page::ZoomKey;
use crate::power::PowerEvent;
use crate::{Error, Event, Options, Result, WindowRef};

/// Who shows the pages. AppKit's callbacks tell it what happens, on the main
/// thread.
pub trait Host {
    fn desk(&self) -> &Desk;
    fn emit(&self, event: Event);
    /// Runs something once the callback that asks for it has returned.
    fn post(&self, job: Box<dyn FnOnce() + Send>);
    /// AppKit is ready for windows.
    fn launched(&self);
    /// Ends the app again, because a dialog was open.
    fn quit_later(&self);
    /// An item of the View menu.
    fn zoom_key(&self, key: ZoomKey);

    fn window(&self, id: WindowRef) -> Option<Rc<MacWindow>>;
    fn close_requested(&self, id: WindowRef);
    /// AppKit still uses the window, so it has to live on until the callback has
    /// returned.
    fn will_close(&self, id: WindowRef);
    fn visible_changed(&self, id: WindowRef, visible: bool);
    fn focus_changed(&self, id: WindowRef, focused: bool);
    fn sheet_ended(&self, id: WindowRef);
    /// The button for a new tab.
    fn new_tab(&self, id: WindowRef);
    /// The window was covered whole, or can be seen again.
    fn covered(&self, _: WindowRef, _covered: bool) {}
}

thread_local! {
    static HOST: RefCell<Option<Rc<dyn Host>>> = const { RefCell::new(None) };
}

/// Runs the body of a callback from AppKit. A panic must not unwind into it.
pub fn host<T>(fallback: T, body: impl FnOnce(&Rc<dyn Host>) -> T) -> T {
    let Some(host) = HOST.with(|h| h.borrow().clone()) else {
        return fallback;
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(&host))).unwrap_or(fallback)
}

/// Runs something in the main run loop. Any thread may ask. Not through the main
/// dispatch queue, which stands still while one of its blocks shows a dialog. The
/// common modes include those of dialogs and of open menus.
pub fn soon(job: impl FnOnce() + Send + 'static) {
    let Some(run_loop) = CFRunLoop::main() else {
        return;
    };
    let job = Cell::new(Some(job));
    let block = RcBlock::new(move || {
        if let Some(job) = job.take() {
            autoreleasepool(|_| job());
        }
    });
    // SAFETY: the run loop copies the block and runs it once, on the main thread;
    // what it captures may go there.
    unsafe {
        run_loop.perform_block(kCFRunLoopCommonModes.map(|m| m.as_ref()), Some(&block));
    }
    run_loop.wake_up();
}

pub struct Desk {
    pub mtm: MainThreadMarker,
    pub app: Retained<NSApplication>,
    /// The application does not hold on to it.
    _delegate: Retained<AppDelegate>,
    pub menus: Menus,
    pub press: Press,
    /// The share menu, which nobody else holds on to.
    pub(super) picker: RefCell<Option<Retained<NSSharingServicePicker>>>,
    pub(super) tray: RefCell<Option<tray::Tray>>,
    pub(super) tile: badge::Tile,
    pub(super) locked: Cell<bool>,
    pub(super) shortcuts: shortcut::Keys,
    running: Cell<bool>,
    launched: Cell<bool>,
    ended: Cell<bool>,
}

/// The name of the program, for its own menu.
fn name() -> String {
    let name = NSProcessInfo::processInfo().processName().to_string();
    if name.trim().is_empty() {
        "App".into()
    } else {
        name
    }
}

impl Desk {
    /// The application with its menus, for a renderer without webviews. One for
    /// a process.
    pub fn new(options: &Options) -> Result<Self> {
        Self::with_menus(options, &standard(&name()))
    }

    pub(super) fn of_webview(options: &Options) -> Result<Self> {
        Self::with_menus(options, &of_webview(&name()))
    }

    fn with_menus(options: &Options, menus: &[Top]) -> Result<Self> {
        let Some(mtm) = MainThreadMarker::new() else {
            return Err(Error::failed("the app must be created on the main thread"));
        };
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(if options.agent {
            NSApplicationActivationPolicy::Accessory
        } else {
            NSApplicationActivationPolicy::Regular
        });
        if let Some(png) = &options.icon {
            show_in_dock(&app, png);
        }
        let delegate = AppDelegate::new(mtm);
        app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        system::watch(&delegate);
        Ok(Self {
            mtm,
            menus: Menus::new(mtm, &app, &delegate, menus),
            app,
            _delegate: delegate,
            press: Press::new(),
            picker: RefCell::default(),
            tray: RefCell::default(),
            tile: badge::Tile::default(),
            locked: Cell::new(false),
            shortcuts: shortcut::Keys::default(),
            running: Cell::new(false),
            launched: Cell::new(false),
            ended: Cell::new(false),
        })
    }

    /// Whom the callbacks tell from now on.
    pub fn tell(host: Rc<dyn Host>) {
        HOST.with(|h| h.replace(Some(host)));
    }

    /// Nobody is told any more.
    pub fn hush() {
        let host = HOST.with(|h| h.take());
        drop(host);
    }

    pub fn is_launched(&self) -> bool {
        self.launched.get()
    }

    pub fn has_ended(&self) -> bool {
        self.ended.get()
    }

    pub fn is_locked(&self) -> bool {
        self.locked.get()
    }

    /// Runs until [`Self::quit`], and takes away what outlives windows.
    pub fn run(&self) {
        self.running.set(true);
        // `run` also returns when a dialog was stopped in its place.
        while !self.ended.get() {
            self.app.run();
        }
        self.running.set(false);
        let _ = self.show_tray(None);
        self.drop_all_shortcuts();
    }

    /// The application tells its delegate nothing more.
    pub fn leave(&self) {
        self.app.setDelegate(None);
    }

    pub fn activate(&self) {
        // The replacement is new in macOS 14 and may refuse.
        #[allow(deprecated)]
        self.app.activateIgnoringOtherApps(true);
    }

    /// The window that has the keyboard.
    pub fn key_window(&self) -> Option<WindowRef> {
        let key = self.app.keyWindow()?;
        id_of(&key)
    }

    pub fn quit(&self) {
        if !self.running.get() {
            return;
        }
        // `stop` ends the innermost loop, so a dialog has to go first.
        if self.app.modalWindow().is_some() {
            self.app.abortModal();
            host((), |h| h.quit_later());
            return;
        }
        self.ended.set(true);
        self.app.stop(None);
        // The loop looks at this only after an event.
        let event = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::ApplicationDefined,
            NSPoint::ZERO,
            NSEventModifierFlags::empty(),
            0.0,
            0,
            None,
            NSEventSubtype::ApplicationActivated.0,
            0,
            0,
        );
        if let Some(event) = event {
            self.app.postEvent_atStart(&event, true);
        }
    }
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and the class does not
    // implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KrateAppDelegate"]
    pub struct AppDelegate;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for AppDelegate {}

    // SAFETY: the methods have the types of the protocol.
    unsafe impl NSApplicationDelegate for AppDelegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _: &NSNotification) {
            host((), |h| {
                h.desk().launched.set(true);
                h.desk().activate();
            });
            host((), |h| h.launched());
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn terminate_after_last_window(&self, _: &NSApplication) -> bool {
            false
        }

        /// `terminate:` would end the process without returning from `run`.
        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _: &NSApplication) -> NSApplicationTerminateReply {
            host((), |h| h.desk().quit());
            NSApplicationTerminateReply::TerminateCancel
        }

        #[unsafe(method(applicationDidChangeScreenParameters:))]
        fn screens_changed(&self, _: &NSNotification) {
            host((), |h| h.emit(Event::DisplaysChanged));
        }

        #[unsafe(method(applicationSupportsSecureRestorableState:))]
        fn secure_state(&self, _: &NSApplication) -> bool {
            true
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _: &NSApplication, visible: bool) -> bool {
            if !visible {
                host((), |h| h.emit(Event::Reopened));
            }
            true
        }

        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _: &NSApplication, list: &NSArray<NSURL>) {
            let (mut files, mut urls) = (Vec::new(), Vec::new());
            for url in list {
                match url.path().filter(|_| url.isFileURL()) {
                    Some(path) => files.push(path.to_string().into()),
                    None => urls.extend(url.absoluteString().map(|u| u.to_string())),
                }
            }
            host((), |h| {
                // The first of them may come before the app has a window.
                let event = Event::Opened { files, urls };
                h.post(Box::new(move || host((), |h| h.emit(event))));
            });
        }
    }

    impl AppDelegate {
        #[unsafe(method(krateTheme:))]
        fn theme(&self, _: &NSNotification) {
            system::theme_changed();
        }

        #[unsafe(method(krateSleep:))]
        fn sleep(&self, _: &NSNotification) {
            system::power_event(PowerEvent::Suspend);
        }

        #[unsafe(method(krateWake:))]
        fn wake(&self, _: &NSNotification) {
            system::power_event(PowerEvent::Resume);
        }

        #[unsafe(method(krateLock:))]
        fn lock(&self, _: &NSNotification) {
            system::power_event(PowerEvent::Lock);
        }

        #[unsafe(method(krateUnlock:))]
        fn unlock(&self, _: &NSNotification) {
            system::power_event(PowerEvent::Unlock);
        }

        #[unsafe(method(krateQuit:))]
        fn quit(&self, _: Option<&AnyObject>) {
            host((), |h| h.desk().quit());
        }

        #[unsafe(method(krateZoomIn:))]
        fn zoom_in(&self, _: Option<&AnyObject>) {
            host((), |h| h.zoom_key(ZoomKey::In));
        }

        #[unsafe(method(krateZoomOut:))]
        fn zoom_out(&self, _: Option<&AnyObject>) {
            host((), |h| h.zoom_key(ZoomKey::Out));
        }

        #[unsafe(method(krateZoomReset:))]
        fn zoom_reset(&self, _: Option<&AnyObject>) {
            host((), |h| h.zoom_key(ZoomKey::Reset));
        }
    }
);

impl AppDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: the initializer of NSObject.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

/// Shows an image in the dock and in the switcher of apps. An app in a bundle
/// with an icon keeps that one.
fn show_in_dock(app: &NSApplication, png: &[u8]) {
    let bundle = NSBundle::mainBundle();
    let named = ["CFBundleIconFile", "CFBundleIconName"].iter().any(|key| {
        let key = NSString::from_str(key);
        bundle.objectForInfoDictionaryKey(&key).is_some()
    });
    if named {
        return;
    }
    match NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(png)) {
        // SAFETY: the image is one, which is all that the method asks for.
        Some(image) => unsafe { app.setApplicationIconImage(Some(&image)) },
        None => eprintln!("krate: the icon of the app is no usable PNG image"),
    }
}
