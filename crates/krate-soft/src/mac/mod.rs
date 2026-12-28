//! The windows on macOS, on AppKit itself.
//!
//! The platform crate has the application, the frames of windows, menus, dialogs
//! and the rest of what an app has whatever shows its pages (`backend::mac`).
//! This module adds the view a page is drawn into, its input, and the pictures.
//!
//! Everything happens on the main thread, inside AppKit's event loop. AppKit calls
//! back while a call is still running, so no `RefCell` is borrowed across one.
//! Dialogs, menus and a window that is being resized run loops of their own, in
//! which [`wake`], the timer and the display still call.

mod access;
mod date;
mod link;
mod picture;
mod view;
mod window;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use block2::RcBlock;
use bytes::Bytes;
use krate_native_platform::backend::mac::{
    self, Desk, FEATURES, Host, MacWindow, clipboard, dialogs, main_height, soon,
};
use krate_native_platform::badge::BadgeChange;
use krate_native_platform::chrome::{ActivationPolicy, Feature};
use krate_native_platform::clipboard::Entry;
use krate_native_platform::dialog::{Answer, Chosen, FileDialog, MessageDialog, Pressed};
use krate_native_platform::layout::Rect;
use krate_native_platform::menu::{ListEntry, MenuItem};
use krate_native_platform::page::ZoomKey;
use krate_native_platform::power::{Awake, Sample};
use krate_native_platform::screen::Display;
use krate_native_platform::shortcut::Shortcut;
use krate_native_platform::theme::{Appearance, Source};
use krate_native_platform::tray::TrayIcon;
use krate_native_platform::{Event, Options, Result, WindowRef, probe as report};
use krate_native_renderer::window::{
    App, Loop, OsWindow, Picked, Surface, SurfaceKind, SystemDialogs, SystemMenus, Toolkit, Waker,
    WindowEvent, WindowSpec,
};
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSEvent;
use objc2_core_foundation::{
    CFAbsoluteTimeGetCurrent, CFRetained, CFRunLoop, CFRunLoopTimer, kCFRunLoopCommonModes,
    kCFRunLoopDefaultMode,
};

use self::window::{Buried, SoftWindow};
use crate::apple::pace::Pace;
use crate::apple::places;

thread_local! {
    static KIT: RefCell<Option<Rc<Kit>>> = const { RefCell::new(None) };
}

/// The loop will call [`Kit::turn`] soon.
static WOKEN: AtomicBool = AtomicBool::new(false);

/// Longer than any app runs. The timer is set to the next time before.
const NEVER: f64 = 1e9;

/// Runs the body of a callback from AppKit. A panic must not unwind into it.
fn kit<T>(fallback: T, body: impl FnOnce(&Rc<Kit>) -> T) -> T {
    let Some(kit) = KIT.with(|k| k.borrow().clone()) else {
        return fallback;
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(&kit))).unwrap_or(fallback)
}

/// Lets the app have a turn. Any thread may ask, and many times come to one.
fn wake() {
    if !WOKEN.swap(true, Ordering::AcqRel) {
        soon(|| {
            // Cleared first, so that who asks from now on gets another one.
            WOKEN.store(false, Ordering::Release);
            kit((), |kit| kit.turn());
        });
    }
}

/// The display wants a picture of a window.
fn frame(id: WindowRef) {
    kit((), |kit| {
        // The display link may run ahead of an already due app timer.
        // Service it once before pausing, then look up the window again:
        // the turn may have closed it or changed its visibility.
        if kit
            .window(id)
            .is_some_and(|w| w.turn_before_pause(kit.app_due.get()))
        {
            kit.turn();
        }
        if let Some(window) = kit.window(id) {
            window.display_tick(kit);
        }
    });
}

pub fn probe() -> report::Display {
    report::Display {
        available: true,
        detail: "window server (not probed; needs a logged-in GUI session)".into(),
    }
}

pub fn start(options: &Options) -> Result<Box<dyn Loop>> {
    let desk = Desk::new(options)?;
    let kit = Rc::new(Kit {
        desk,
        app: OnceCell::new(),
        windows: RefCell::default(),
        graves: RefCell::default(),
        timer: timer(),
        app_due: Cell::new(None),
    });
    KIT.with(|k| k.replace(Some(kit.clone())));
    Desk::tell(kit.clone());
    Ok(Box::new(MacLoop(kit)))
}

/// One that never comes, until it is told when.
fn timer() -> Option<CFRetained<CFRunLoopTimer>> {
    let turn = RcBlock::new(|_: *mut CFRunLoopTimer| {
        autoreleasepool(|_| kit((), |kit| kit.turn()));
    });
    // SAFETY: the timer copies the block, which captures nothing.
    let timer = unsafe {
        CFRunLoopTimer::with_handler(
            None,
            CFAbsoluteTimeGetCurrent() + NEVER,
            NEVER,
            0,
            0,
            Some(&turn),
        )
    }?;
    // SAFETY: a constant of the framework.
    let modes = unsafe { kCFRunLoopCommonModes };
    CFRunLoop::main()?.add_timer(Some(&timer), modes);
    Some(timer)
}

pub struct Kit {
    pub desk: Desk,
    app: OnceCell<Rc<dyn App>>,
    /// Those that are open. The renderer owns them.
    windows: RefCell<BTreeMap<WindowRef, Weak<SoftWindow>>>,
    /// Those that will be closed.
    graves: RefCell<Vec<Buried>>,
    timer: Option<CFRetained<CFRunLoopTimer>>,
    app_due: Cell<Option<Instant>>,
}

impl Kit {
    pub fn window(&self, id: WindowRef) -> Option<Rc<SoftWindow>> {
        self.windows.borrow().get(&id)?.upgrade()
    }

    fn windows(&self) -> Vec<Rc<SoftWindow>> {
        let mut all = self.windows.borrow_mut();
        all.retain(|_, w| w.strong_count() > 0);
        all.values().filter_map(Weak::upgrade).collect()
    }

    /// The window of a handle that the renderer has.
    fn of(&self, window: &dyn OsWindow) -> Option<Rc<SoftWindow>> {
        let handle = window.handle();
        self.windows().into_iter().find(|w| w.handle() == handle)
    }

    /// Tells the app an event, which gets a turn after it.
    pub fn tell(&self, id: WindowRef, event: WindowEvent) {
        if let Some(app) = self.app.get() {
            app.window(id, event);
            wake();
        }
    }

    pub fn app(&self) -> Option<&Rc<dyn App>> {
        self.app.get()
    }

    fn bury(&self, window: Buried) {
        self.graves.borrow_mut().push(window);
        soon(|| {
            kit((), |kit| {
                let graves = kit.graves.take();
                graves.into_iter().for_each(Buried::close);
            });
        });
    }

    fn turn(&self) {
        // Nothing opens windows before AppKit is ready.
        if !self.desk.is_launched() || self.desk.has_ended() {
            return;
        }
        let Some(app) = self.app.get() else { return };
        // Do not expose the old deadline to callbacks inside this turn.
        self.app_due.set(None);
        let app_due = app.turn();
        let mut next = app_due;
        for window in self.windows() {
            // AppKit can change the flag after the command returns without
            // sending either the Dock or the occlusion notification.
            window.check_minimized();
            if let Some(at) = window.next_minimize_check() {
                next = Some(next.map_or(at, |n| n.min(at)));
            }
            let mut at = window.pace();
            if matches!(at, Pace::At(at) if at <= Instant::now()) {
                window.paint(self);
                at = window.pace();
            }
            if let Pace::At(at) = at {
                next = Some(next.map_or(at, |n| n.min(at)));
            }
        }
        self.app_due.set(app_due);
        let Some(timer) = &self.timer else { return };
        let after = next.map_or(NEVER, |at| {
            at.saturating_duration_since(Instant::now()).as_secs_f64()
        });
        timer.set_next_fire_date(CFAbsoluteTimeGetCurrent() + after);
    }
}

impl Host for Kit {
    fn desk(&self) -> &Desk {
        &self.desk
    }

    fn emit(&self, event: Event) {
        if let Some(app) = self.app.get() {
            match event {
                Event::DisplaysChanged => app.displays_changed(),
                event => app.system(event),
            }
            wake();
        }
    }

    fn post(&self, job: Box<dyn FnOnce() + Send>) {
        soon(job);
    }

    fn launched(&self) {
        wake();
    }

    fn quit_later(&self) {
        soon(|| kit((), |kit| kit.desk.quit()));
    }

    fn zoom_key(&self, key: ZoomKey) {
        if let Some(window) = self.desk.key_window() {
            self.tell(window, WindowEvent::Zoom(key));
        }
    }

    fn window(&self, id: WindowRef) -> Option<Rc<MacWindow>> {
        Some(self.window(id)?.frame.clone())
    }

    fn close_requested(&self, id: WindowRef) {
        self.tell(id, WindowEvent::CloseRequested);
    }

    fn will_close(&self, id: WindowRef) {
        self.tell(id, WindowEvent::Gone);
    }

    fn visible_changed(&self, id: WindowRef, _: bool) {
        if let Some(window) = self.window(id) {
            // A late Dock callback may belong to an earlier command.
            window.check_minimized();
        }
    }

    fn focus_changed(&self, id: WindowRef, focused: bool) {
        self.tell(id, WindowEvent::Focus(focused));
    }

    fn sheet_ended(&self, id: WindowRef) {
        self.tell(id, WindowEvent::SheetEnded);
    }

    fn new_tab(&self, id: WindowRef) {
        self.tell(id, WindowEvent::NewTab);
    }

    fn covered(&self, id: WindowRef, covered: bool) {
        if let Some(window) = self.window(id) {
            window.set_seen(!covered);
        }
    }
}

impl Toolkit for Kit {
    fn waker(&self) -> Waker {
        Arc::new(wake)
    }

    fn open(&self, id: WindowRef, spec: &WindowSpec<'_>) -> Result<Rc<dyn OsWindow>> {
        let window = Rc::new(SoftWindow::open(self, id, spec));
        self.windows.borrow_mut().insert(id, Rc::downgrade(&window));
        Ok(window)
    }

    /// The system shows all menus, lists and messages.
    fn surface(
        &self,
        _: SurfaceKind,
        _: Option<&dyn OsWindow>,
        _: Rect,
        _: &str,
    ) -> Option<Rc<dyn Surface>> {
        None
    }

    fn wait(&self, _: &dyn App, limit: Duration) {
        // SAFETY: a constant of the framework.
        let mode = unsafe { kCFRunLoopDefaultMode };
        CFRunLoop::run_in_mode(mode, limit.as_secs_f64(), true);
    }

    fn displays(&self) -> Result<Vec<Display>> {
        mac::displays(self.desk.mtm)
    }

    /// Only popups ask, which the system places.
    fn work_area(&self, _: i32, _: i32) -> Rect {
        let first = self.displays().ok().and_then(|all| all.into_iter().next());
        first.map_or(Rect::new(0, 0, 1280, 800), |d| {
            let px = |v: i32| (f64::from(v) * d.scale).round() as i32;
            Rect::new(
                px(d.work_x),
                px(d.work_y),
                px(d.work_width),
                px(d.work_height),
            )
        })
    }

    /// In the pixels of the main screen.
    fn pointer(&self) -> Option<(i32, i32)> {
        let at = NSEvent::mouseLocation();
        let scale = self.displays().ok()?.first()?.scale;
        let main = main_height(self.desk.mtm);
        Some(places::corner((at.x, at.y), 0.0, main, scale))
    }

    fn features(&self) -> Vec<Feature> {
        FEATURES.to_vec()
    }

    fn read_clipboard(&self, format: &str) -> Result<Option<Bytes>> {
        Ok(clipboard::read(format))
    }

    fn clipboard_formats(&self) -> Result<Vec<String>> {
        Ok(clipboard::formats())
    }

    fn write_clipboard(&self, entries: Vec<Entry>) -> Result<()> {
        clipboard::write(&entries)
    }

    fn can_choose_files(&self) -> Result<()> {
        Ok(())
    }

    fn choose_files(
        &self,
        parent: Option<&dyn OsWindow>,
        dialog: &FileDialog,
        answer: Answer<Chosen>,
    ) {
        match self.sheet_parent(parent) {
            Some(window) => dialogs::files_on(&window.frame.frame, dialog, answer),
            None => answer(dialogs::files(self.desk.mtm, dialog)),
        }
    }

    fn menus(&self) -> Option<&dyn SystemMenus> {
        Some(self)
    }

    fn dialogs(&self) -> Option<&dyn SystemDialogs> {
        Some(self)
    }

    fn app_features(&self) -> &'static [Feature] {
        &[Feature::Share, Feature::Dock]
    }

    fn reduced_motion(&self) -> bool {
        mac::reduced_motion()
    }

    fn appearance(&self) -> Result<Appearance> {
        Ok(mac::appearance())
    }

    fn classic_scrollbars(&self) -> bool {
        // NSScrollerStyleLegacy: "Always" in the settings, or a mouse.
        let class = objc2::class!(NSScroller);
        let style: isize = unsafe { objc2::msg_send![class, preferredScrollerStyle] };
        std::env::var("KRATE_SCROLLBARS").map_or(style == 0, |v| v == "classic")
    }

    fn set_theme(&self, source: Source, _: bool) {
        mac::set_theme(&self.desk.app, source);
    }

    fn set_tray(&self, icon: Option<&TrayIcon>) -> Result<()> {
        self.desk.show_tray(icon)
    }

    fn change_badge(&self, change: &BadgeChange) -> Result<()> {
        self.desk.change_tile(change);
        Ok(())
    }

    fn set_activation_policy(&self, policy: ActivationPolicy) -> Result<()> {
        self.desk.set_policy(policy)
    }

    fn take_shortcut(&self, name: &str, keys: &Shortcut) -> Result<()> {
        self.desk.add_shortcut(name, keys)
    }

    fn give_shortcut(&self, name: &str) {
        self.desk.drop_shortcut(name);
    }

    fn power(&self) -> Result<Sample> {
        Ok(mac::power(self.desk.is_locked()))
    }

    fn stay_awake(&self, reason: &str, display: bool) -> Result<Awake> {
        mac::stay_awake(reason, display)
    }

    fn quit(&self) {
        self.desk.quit();
    }
}

impl Kit {
    /// The window a dialog hangs on. One that cannot be seen has none.
    fn sheet_parent(&self, parent: Option<&dyn OsWindow>) -> Option<Rc<SoftWindow>> {
        let window = self.of(parent?)?;
        let frame = &window.frame.frame;
        (frame.isVisible() && !frame.isMiniaturized()).then_some(window)
    }

    /// Shows a menu of the system over a window. The release of the button goes to
    /// the menu.
    fn over(&self, window: &dyn OsWindow, show: impl FnOnce(&SoftWindow)) {
        if let Some(window) = self.of(window) {
            show(&window);
            window.view.release_lost();
        }
    }
}

impl SystemMenus for Kit {
    fn set_bar(&self, items: &[MenuItem]) -> Result<()> {
        self.desk.menus.set_bar(self.desk.mtm, items);
        Ok(())
    }

    fn popup(
        &self,
        window: &dyn OsWindow,
        items: &[MenuItem],
        at: Option<(i32, i32)>,
        picked: Picked,
    ) {
        self.over(window, |w| {
            let menus = &self.desk.menus;
            menus.choose(self.desk.mtm, &w.view, items, at, picked);
        });
    }

    fn list(&self, window: &dyn OsWindow, entries: &[ListEntry], over: Rect, picked: Picked) {
        self.over(window, |w| {
            let menus = &self.desk.menus;
            menus.list(self.desk.mtm, &w.view, entries, over, picked);
        });
    }
}

impl SystemDialogs for Kit {
    fn message(
        &self,
        over: Option<&dyn OsWindow>,
        dialog: &MessageDialog,
        answer: Answer<Pressed>,
    ) {
        match self.sheet_parent(over) {
            Some(window) => dialogs::message_on(&window.frame.frame, dialog, answer),
            None => answer(dialogs::message(self.desk.mtm, dialog)),
        }
    }

    fn ask(&self, dialog: &MessageDialog, text: Option<&str>) -> (Pressed, String) {
        match text {
            Some(text) => dialogs::prompt(self.desk.mtm, dialog, text),
            None => (dialogs::message(self.desk.mtm, dialog), String::new()),
        }
    }
}

struct MacLoop(Rc<Kit>);

impl Loop for MacLoop {
    fn toolkit(&self) -> Rc<dyn Toolkit> {
        self.0.clone()
    }

    fn run(self: Box<Self>, app: Rc<dyn App>) -> Result<()> {
        let kit = self.0;
        let _ = kit.app.set(app);
        kit.desk.run();
        kit.desk.leave();
        Ok(())
    }
}
