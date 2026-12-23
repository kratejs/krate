//! AppKit and WKWebView.
//!
//! Everything in [`Mac`] happens on the main thread, inside AppKit's event
//! loop. AppKit calls back while a call is still running (closing a window
//! tells its delegate before `close` returns), so no `RefCell` is borrowed
//! across one.

// The process pool is deprecated because newer systems share one anyway; the
// older ones that are supported do not.
#![allow(deprecated)]

mod badge;
mod chrome;
mod clipboard;
mod dialogs;
mod downloads;
mod engine;
pub mod login;
pub mod media;
mod menus;
pub mod notify;
mod page;
mod press;
mod remote;
mod scheme;
pub mod secrets;
mod shortcut;
mod site;
mod system;
mod tray;
mod webview;
mod window;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use block2::RcBlock;
use bytes::Bytes;
use krate_native_proto::manifest::MemoryProfile;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate,
    NSApplicationTerminateReply, NSEvent, NSEventModifierFlags, NSEventSubtype, NSEventType,
    NSImage, NSSharingServicePicker,
};
use objc2_core_foundation::{CFRunLoop, kCFRunLoopCommonModes};
use objc2_foundation::{
    NSArray, NSBundle, NSData, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSString, NSURL,
};
use objc2_web_kit::WKProcessPool;

use self::scheme::Tasks;
use self::webview::Webview;
use self::window::MacWindow;
use crate::badge::BadgeChange;
use crate::chrome::{ActivationPolicy, ChromeChange, ChromeState, Feature, Look, ShareItems};
use crate::clipboard::Entry;
use crate::dialog::{Answer, Chosen, FileDialog, MessageDialog, Pressed};
use crate::engine::{Endpoint, Extensions};
use crate::layout::Rect;
use crate::memstat::WebProcess;
use crate::menu::{MenuItem, PageCommand};
use crate::page::{FindOptions, PdfOptions, ZoomKey};
use crate::power::{Awake, PowerEvent, Sample};
use crate::probe::{Display as ProbedDisplay, Info, Webview as WebviewInfo, info};
use crate::queue::Queue;
use crate::remote::{Capabilities, Page, Proxy, Rules, Store};
use crate::screen::Display;
use crate::shortcut::Shortcut;
use crate::site::{Cookie, SiteData};
use crate::theme::{Appearance, Source};
use crate::toolkit::{Client, Core, Evaluated, Found, Native};
use crate::tray::TrayIcon;
use crate::{
    AppHandle, Error, Event, Options, Result, ViewRef, WindowCommand, WindowOptions, WindowRef,
    WindowState,
};

/// The oldest system the shell is tested against.
const MIN_VERSION: &str = "12.0";

thread_local! {
    static CORE: OnceCell<Rc<Core<Mac>>> = const { OnceCell::new() };
}

static QUEUE: OnceLock<Arc<Queue>> = OnceLock::new();

pub(crate) struct Mac {
    mtm: MainThreadMarker,
    app: Retained<NSApplication>,
    /// The application does not hold on to it.
    _delegate: Retained<AppDelegate>,
    /// Shared by all webviews, which then share one web process.
    pool: Retained<WKProcessPool>,
    tasks: Tasks,
    web: remote::Web,
    menus: menus::Menus,
    press: press::Press,
    /// The share menu, which nobody else holds on to.
    picker: RefCell<Option<Retained<NSSharingServicePicker>>>,
    tray: RefCell<Option<tray::Tray>>,
    tile: badge::Tile,
    locked: Cell<bool>,
    shortcuts: shortcut::Keys,
    downloads: downloads::Table,
    extensions: Option<engine::Controller>,
    running: Cell<bool>,
    /// AppKit is ready for windows.
    launched: Cell<bool>,
    ended: Cell<bool>,
}

/// Runs the body of a callback from AppKit. A panic must not unwind into it.
fn callback<T>(fallback: T, body: impl FnOnce(&Rc<Core<Mac>>) -> T) -> T {
    let Some(core) = CORE.with(|c| c.get().cloned()) else {
        return fallback;
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(&core))).unwrap_or(fallback)
}

/// Runs the queue in the main run loop. Not through the main dispatch queue,
/// which stands still while one of its blocks shows a dialog. The common
/// modes include those of dialogs and of open menus.
fn wake() {
    let Some(run_loop) = CFRunLoop::main() else {
        return;
    };
    let block = RcBlock::new(run_queue);
    // SAFETY: the run loop copies the block, which captures nothing.
    unsafe {
        run_loop.perform_block(kCFRunLoopCommonModes.map(|m| m.as_ref()), Some(&block));
    }
    run_loop.wake_up();
}

fn run_queue() {
    let Some(queue) = QUEUE.get() else { return };
    // Before the app has launched its work waits; the delegate runs it then.
    if callback(false, |core| core.native.launched.get()) {
        queue.run(|job| autoreleasepool(|_| callback((), |core| job(&**core))));
    }
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and the class does not
    // implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KrateAppDelegate"]
    struct AppDelegate;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for AppDelegate {}

    // SAFETY: the methods have the types of the protocol.
    unsafe impl NSApplicationDelegate for AppDelegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _: &NSNotification) {
            callback((), |core| {
                core.native.launched.set(true);
                core.native.activate();
            });
            run_queue();
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn terminate_after_last_window(&self, _: &NSApplication) -> bool {
            false
        }

        /// `terminate:` would end the process without returning from `run`.
        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _: &NSApplication) -> NSApplicationTerminateReply {
            callback((), |core| core.native.quit());
            NSApplicationTerminateReply::TerminateCancel
        }

        #[unsafe(method(applicationDidChangeScreenParameters:))]
        fn screens_changed(&self, _: &NSNotification) {
            callback((), |core| core.emit(Event::DisplaysChanged));
        }

        #[unsafe(method(applicationSupportsSecureRestorableState:))]
        fn secure_state(&self, _: &NSApplication) -> bool {
            true
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _: &NSApplication, visible: bool) -> bool {
            if !visible {
                callback((), |core| core.emit(Event::Reopened));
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
            callback((), |core| {
                // The first of them may come before the app has a window.
                let event = Event::Opened { files, urls };
                core.handle.post(move |_| Mac::current().emit(event));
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
            callback((), |core| core.native.quit());
        }

        #[unsafe(method(krateZoomIn:))]
        fn zoom_in(&self, _: Option<&AnyObject>) {
            callback((), |core| page::zoom_key(core, ZoomKey::In));
        }

        #[unsafe(method(krateZoomOut:))]
        fn zoom_out(&self, _: Option<&AnyObject>) {
            callback((), |core| page::zoom_key(core, ZoomKey::Out));
        }

        #[unsafe(method(krateZoomReset:))]
        fn zoom_reset(&self, _: Option<&AnyObject>) {
            callback((), |core| page::zoom_key(core, ZoomKey::Reset));
        }
    }
);

impl AppDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: the initializer of NSObject.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

/// Drops what WebKit keeps of the pages in memory, once the first one had time
/// to load and then every two minutes. The app has all of it.
async fn empty_cache(app: AppHandle) {
    let mut wait = Duration::from_secs(5);
    loop {
        tokio::time::sleep(wait).await;
        app.post(|_| {
            if let Some(mtm) = MainThreadMarker::new() {
                site::empty_memory_cache(mtm);
            }
        });
        wait = Duration::from_secs(120);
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

pub struct App(Rc<Core<Mac>>);

impl App {
    pub fn new(options: Options) -> Result<Self> {
        let Some(mtm) = MainThreadMarker::new() else {
            return Err(Error::failed("the app must be created on the main thread"));
        };
        if QUEUE.get().is_some() {
            return Err(Error::failed("a process has only one app"));
        }
        let queue = QUEUE
            .get_or_init(|| Arc::new(Queue::new(Box::new(wake))))
            .clone();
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
        let native = Mac {
            mtm,
            menus: menus::Menus::new(mtm, &app, &delegate),
            app,
            _delegate: delegate,
            pool: webview::process_pool(mtm),
            press: press::Press::new(),
            extensions: options.extensions.then(engine::Controller::new).flatten(),
            picker: RefCell::default(),
            tasks: Tasks::default(),
            web: remote::Web::default(),
            tray: RefCell::default(),
            tile: badge::Tile::default(),
            locked: Cell::new(false),
            shortcuts: shortcut::Keys::default(),
            downloads: downloads::Table::default(),
            running: Cell::new(false),
            launched: Cell::new(false),
            ended: Cell::new(false),
        };
        let handle = AppHandle::new(queue);
        if options.memory == MemoryProfile::Minimal {
            options.runtime.spawn(empty_cache(handle.clone()));
        }
        let core = Core::new(native, options, handle);
        CORE.with(|c| c.set(core.clone()).ok());
        Ok(Self(core))
    }

    pub fn handle(&self) -> AppHandle {
        self.0.handle.clone()
    }

    pub fn run(self) -> Result<()> {
        let core = self.0;
        core.native.running.set(true);
        // `run` also returns when a dialog was stopped in its place.
        while !core.native.ended.get() {
            core.native.app.run();
        }
        core.native.running.set(false);
        let _ = core.native.show_tray(None);
        core.native.drop_all_shortcuts();
        for id in core.window_ids() {
            if let Ok(w) = core.window(id) {
                core.native.destroy_window(&w.handle);
            }
        }
        if let Some(queue) = QUEUE.get() {
            queue.stop();
        }
        core.native.app.setDelegate(None);
        Ok(())
    }
}

pub fn probe() -> Info {
    let base = info();
    let version = base.os_version.clone();
    let part = |s: &str| -> Vec<u32> { s.split('.').filter_map(|p| p.parse().ok()).collect() };
    let ok = version.is_empty() || part(&version) >= part(MIN_VERSION);
    let mut webview = WebviewInfo {
        name: "WKWebView".into(),
        present: true,
        min_version: MIN_VERSION.into(),
        ok,
        ..WebviewInfo::default()
    };
    if !ok {
        webview.error = format!("macOS {version} is older than {MIN_VERSION}");
        webview.hint = "update macOS".into();
    }
    webview.version = version;
    Info {
        webview,
        display: ProbedDisplay {
            available: true,
            detail: "window server (not probed; needs a logged-in GUI session)".into(),
        },
        ..base
    }
}

impl Mac {
    fn activate(&self) {
        // The replacement is new in macOS 14 and may refuse.
        #[allow(deprecated)]
        self.app.activateIgnoringOtherApps(true);
    }

    /// The window that has the keyboard.
    fn key_window(&self) -> Option<WindowRef> {
        let key = self.app.keyWindow()?;
        window::id_of(&key)
    }
}

impl Native for Mac {
    type Window = Rc<MacWindow>;
    type Webview = Rc<Webview>;
    const DIVIDER: i32 = 1;
    const SLOP: i32 = 3;
    const ONE_BAR: bool = true;
    const APP_FEATURES: &'static [Feature] = &[Feature::Share, Feature::Dock];

    fn current() -> Rc<Core<Self>> {
        CORE.with(|c| c.get().cloned())
            .expect("callbacks run on the main thread after App::new")
    }

    fn new_window(
        &self,
        id: WindowRef,
        options: &WindowOptions,
        look: &Look,
    ) -> Result<Rc<MacWindow>> {
        let window = MacWindow::new(self.mtm, id, options, look);
        let spec = &options.chrome;
        if !spec.tabbing_identifier.is_empty() || !spec.tabbing_mode.is_empty() {
            window.set_tabbing(&spec.tabbing_identifier, &spec.tabbing_mode);
        }
        Ok(Rc::new(window))
    }

    fn show_first(&self, window: &Rc<MacWindow>) {
        window.show_first();
    }

    fn new_webview(
        &self,
        window: &Rc<MacWindow>,
        view: ViewRef,
        remote: Option<&Rc<Page>>,
    ) -> Result<Option<Rc<Webview>>> {
        let core = Self::current();
        let options = &core.options;
        if let Some(page) = remote {
            let webview = self.new_remote_webview(options, view, page)?;
            window.add(&webview.web);
            return Ok(Some(webview));
        }
        let extensions = self.extensions.as_ref();
        let webview = Webview::new(self.mtm, options, &self.pool, extensions, view);
        window.add(&webview.web);
        Ok(Some(Rc::new(webview)))
    }

    fn destroy_webview(&self, webview: Rc<Webview>) {
        self.tasks.end_all(webview.view);
        webview.close();
        // WebKit may still be in a callback of this webview.
        let last = crate::main_only::MainOnly::new(webview, Self::current().handle.clone());
        Self::current().handle.post(move |_| drop(last.take()));
    }

    fn destroy_window(&self, window: &Rc<MacWindow>) {
        window.close();
    }

    fn command(&self, window: &Rc<MacWindow>, command: &WindowCommand) {
        if matches!(command, WindowCommand::Focus) {
            self.activate();
        }
        window.command(command);
    }

    fn state(&self, window: &Rc<MacWindow>) -> WindowState {
        window.state()
    }

    fn frame(&self, window: &Rc<MacWindow>) -> Rect {
        let s = window.frame.frame().size;
        let at = window.state();
        Rect::new(at.x, at.y, s.width as i32, s.height as i32)
    }

    fn displays(&self) -> Result<Vec<Display>> {
        system::displays(self.mtm)
    }

    fn client(&self, window: &Rc<MacWindow>) -> Client {
        window.client()
    }

    fn place(&self, webview: &Rc<Webview>, rect: Rect) {
        webview.place(rect);
    }

    fn dividers_moved(&self, window: &Rc<MacWindow>) {
        window.repaint();
    }

    fn focus(&self, window: &Rc<MacWindow>, webview: &Rc<Webview>) {
        window.focus(&webview.web);
    }

    fn load(&self, webview: &Rc<Webview>, url: &str) {
        webview.load(url);
    }

    fn url(&self, webview: &Rc<Webview>) -> String {
        webview.url()
    }

    fn capabilities(&self) -> Capabilities {
        remote::capabilities()
    }

    fn load_with(&self, webview: &Rc<Webview>, url: &str, headers: &BTreeMap<String, String>) {
        webview.load_with(url, headers);
    }

    fn set_agent(&self, webview: &Rc<Webview>, agent: &str) {
        webview.set_agent(agent);
    }

    fn set_rules(&self, store: &Rc<Store>, rules: Rules, answer: Answer<Result<()>>) -> Result<()> {
        self.compile_rules(store, rules, answer)
    }

    fn set_proxy(&self, store: &Rc<Store>, proxy: Proxy) -> Result<()> {
        self.use_proxy(store, proxy)
    }

    fn clear_partition(
        &self,
        store: &Rc<Store>,
        what: SiteData,
        answer: Answer<Result<()>>,
    ) -> Result<()> {
        site::clear(&*self.store_of(store)?, what, answer);
        Ok(())
    }

    fn run(&self, webview: &Rc<Webview>, js: &str) {
        webview.run(js, None);
    }

    fn ask(&self, webview: &Rc<Webview>, js: &str, answer: Evaluated) {
        webview.run(js, Some(answer));
    }

    fn page_command(&self, webview: &Rc<Webview>, command: &PageCommand) -> Result<()> {
        webview.command(command)
    }

    fn set_bar(&self, _: Option<&Rc<MacWindow>>, items: &[MenuItem]) -> Result<()> {
        self.menus.set_bar(self.mtm, items);
        Ok(())
    }

    fn popup(
        &self,
        id: WindowRef,
        window: &Rc<MacWindow>,
        items: &[MenuItem],
        at: Option<(i32, i32)>,
    ) {
        self.menus.popup(self.mtm, id, window, items, at);
    }

    fn file_dialog(&self, _: Option<Rc<MacWindow>>, dialog: &FileDialog, answer: Answer<Chosen>) {
        answer(dialogs::files(self.mtm, dialog));
    }

    fn message_dialog(
        &self,
        _: Option<Rc<MacWindow>>,
        dialog: &MessageDialog,
        answer: Answer<Pressed>,
    ) {
        answer(dialogs::message(self.mtm, dialog));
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

    fn features(&self) -> Vec<Feature> {
        use Feature as F;
        vec![
            F::TitleBar,
            F::Transparent,
            F::Vibrancy,
            F::TrafficLights,
            F::Drag,
            F::Document,
            F::Sheets,
            F::Tabs,
        ]
    }

    fn set_look(&self, window: &Rc<MacWindow>, _: &Look, look: &Look) -> Result<()> {
        window.dress(look)
    }

    fn read_chrome(&self, window: &Rc<MacWindow>, state: &mut ChromeState) {
        window.read_chrome(state);
    }

    fn set_clear(&self, webview: &Rc<Webview>, clear: bool) {
        chrome::set_clear(&webview.web, clear);
    }

    fn title_bar_double_click(&self, window: &Rc<MacWindow>) -> bool {
        window.double_click()
    }

    fn change_chrome(&self, window: &Rc<MacWindow>, change: &ChromeChange) -> Result<()> {
        use ChromeChange as C;
        match change {
            C::StartDrag => return self.drag(window),
            C::DocumentEdited(on) => window.set_edited(*on),
            C::RepresentedFile(path) => window.represent(path),
            C::MergeWindows => window.merge_windows(),
            C::MoveTabToNewWindow => window.leave_tabs(),
            other => return Err(other.feature().missing()),
        }
        Ok(())
    }

    fn set_tabbing(&self, window: &Rc<MacWindow>, id: &str, mode: &str) {
        window.set_tabbing(id, mode);
    }

    fn tabs(&self, window: &Rc<MacWindow>) -> Vec<WindowRef> {
        window.tab_group()
    }

    fn begin_sheet(&self, parent: &Rc<MacWindow>, child: &Rc<MacWindow>) {
        parent.begin_sheet(child);
    }

    fn end_sheet(&self, parent: &Rc<MacWindow>, child: &Rc<MacWindow>) {
        parent.end_sheet(child);
    }

    fn share(&self, window: &Rc<MacWindow>, items: &ShareItems) {
        self.show_share(window, items);
    }

    fn take_shortcut(&self, name: &str, keys: &Shortcut) -> Result<()> {
        self.add_shortcut(name, keys)
    }

    fn give_shortcut(&self, name: &str) {
        self.drop_shortcut(name);
    }

    fn zoom(&self, webview: &Rc<Webview>) -> Result<f64> {
        Ok(webview.zoom())
    }

    fn set_zoom(&self, webview: &Rc<Webview>, zoom: f64) -> Result<()> {
        webview.zoom_to(zoom);
        Ok(())
    }

    fn find(
        &self,
        webview: &Rc<Webview>,
        text: &str,
        options: FindOptions,
        fresh: bool,
        found: Found,
    ) {
        webview.find(self.mtm, text, options, fresh, found);
    }

    /// Safari finds the pages by itself.
    fn web_processes(&self, webviews: &[Rc<Webview>]) -> (Vec<(u32, WebProcess)>, Vec<String>) {
        system::web_processes(webviews.iter().map(|w| &**w.web))
    }

    fn endpoint(&self, options: &Options) -> Option<Endpoint> {
        (options.remote_port.is_some() && options.debug).then(|| Endpoint {
            kind: "safari",
            ..Endpoint::default()
        })
    }

    fn extensions(&self, _: &Options) -> Option<&dyn Extensions> {
        self.extensions.is_some().then_some(self as _)
    }

    fn capture(&self, webview: &Rc<Webview>, answer: Answer<Result<Bytes>>) -> Result<()> {
        webview.capture(self.mtm, answer);
        Ok(())
    }

    fn print_pdf(
        &self,
        window: &Rc<MacWindow>,
        webview: &Rc<Webview>,
        options: &PdfOptions,
        to: &Path,
        answer: Answer<Result<()>>,
    ) -> Result<()> {
        webview.print_file(self.mtm, window, options, to, answer);
        Ok(())
    }

    fn print(&self, window: &Rc<MacWindow>, webview: &Rc<Webview>) -> Result<()> {
        webview.print_dialog(window);
        Ok(())
    }

    fn cancel_running(&self, id: u64) -> bool {
        self.cancel_running(id)
    }

    fn cookies(&self, url: &str, answer: Answer<Result<Vec<Cookie>>>) -> Result<()> {
        self.read_cookies(url, answer)
    }

    fn set_cookie(&self, url: &str, cookie: &Cookie, answer: Answer<Result<()>>) -> Result<()> {
        self.write_cookie(url, cookie, answer)
    }

    fn delete_cookie(&self, url: &str, name: &str, answer: Answer<Result<()>>) -> Result<()> {
        self.remove_cookie(url, name, answer)
    }

    fn clear_site_data(&self, what: SiteData, answer: Answer<Result<()>>) -> Result<()> {
        self.clear_data(what, answer)
    }

    fn set_tray(&self, icon: Option<&TrayIcon>) -> Result<()> {
        self.show_tray(icon)
    }

    fn appearance(&self) -> Result<Appearance> {
        Ok(system::appearance())
    }

    fn set_theme(&self, source: Source) {
        system::set_theme(&self.app, source);
    }

    fn power(&self) -> Result<Sample> {
        Ok(system::power(self.locked.get()))
    }

    fn stay_awake(&self, reason: &str, display: bool) -> Result<Awake> {
        system::stay_awake(reason, display)
    }

    fn change_badge(&self, change: &BadgeChange) -> Result<()> {
        self.change_tile(change);
        Ok(())
    }

    fn set_activation_policy(&self, policy: ActivationPolicy) -> Result<()> {
        self.set_policy(policy)
    }

    fn quit(&self) {
        if !self.running.get() {
            return;
        }
        // `stop` ends the innermost loop, so a dialog has to go first.
        if self.app.modalWindow().is_some() {
            self.app.abortModal();
            Self::current().handle.quit();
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

/// The action of "Quit", which the app's delegate takes.
fn quit_action() -> objc2::runtime::Sel {
    sel!(krateQuit:)
}
