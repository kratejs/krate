//! Win32 and WebView2.
//!
//! Everything in [`Win`] happens on the main thread, which is a COM
//! single-threaded apartment with a message loop. Win32 calls back while a
//! call is still running (`SetWindowPos` sends `WM_SIZE` before it returns),
//! so no `RefCell` is borrowed across one.

mod badge;
pub mod chrome;
pub mod clipboard;
pub mod drag;
mod context;
pub mod desk;
pub mod dialogs;
mod downloads;
mod engine;
pub mod media;
mod menus;
pub mod notify;
mod page;
mod probe;
mod remote;
pub mod secrets;
mod shortcut;
mod site;
pub mod system;
mod tray;
mod webview;
pub mod window;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use bytes::Bytes;
pub use chrome::packaged;
pub use probe::probe;
pub use system::is_running;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, CreateIconFromResourceEx, DispatchMessageW, GetMessageW,
    HICON, LR_DEFAULTCOLOR, MSG, PostQuitMessage, TranslateMessage,
};
use windows::core::HSTRING;

use self::desk::{Desk, Hears};
use self::webview::Webview;
use self::window::Hwnd;
use crate::badge::BadgeChange;
use crate::chrome::{ChromeChange, ChromeState, Feature, JumpTask, Look, ThumbButton};
use crate::clipboard::Entry;
use crate::dialog::{Answer, Chosen, FileDialog, MessageDialog, Pressed};
use crate::engine::{DevTools, Endpoint, Extensions};
use crate::layout::Rect;
use crate::memstat::WebProcess;
use crate::menu::{MenuItem, PageCommand};
use crate::page::{FindOptions, PdfOptions, find_script};
use crate::power::{Awake, Sample};
use crate::queue::Queue;
use crate::remote::{Capabilities, Page, Proxy, Rules, Store};
use crate::screen::Display;
use crate::shortcut::Shortcut;
use crate::site::{Cookie, SiteData};
use crate::theme::{Appearance, Source};
use crate::toolkit::{Client, Core, Evaluated, Found, Native};
use crate::tray::TrayIcon;
use crate::{
    AppHandle, Error, Options, Result, ViewRef, WindowCommand, WindowOptions, WindowRef,
    WindowState,
};

thread_local! {
    static CORE: OnceCell<Rc<Core<Win>>> = const { OnceCell::new() };
}

static QUEUE: OnceLock<Arc<Queue>> = OnceLock::new();

pub(crate) struct Win {
    /// The one environment of the app, so that all its webviews share one
    /// browser process. It comes after the loop has started.
    environment: RefCell<Option<ICoreWebView2Environment>>,
    /// The views that wait for it.
    waiting: RefCell<Vec<(Hwnd, ViewRef)>>,
    ending: remote::Ending,
    desk: Rc<Desk>,
    /// The engine finds the drag regions of the style by itself.
    regions: Cell<bool>,
    data: PathBuf,
    failed: RefCell<Option<Error>>,
    downloads: downloads::Table,
    watches: engine::Watches,
    running: Cell<bool>,
}

impl std::ops::Deref for Win {
    type Target = Desk;

    fn deref(&self) -> &Desk {
        &self.desk
    }
}

struct Ears;

impl Hears for Ears {
    fn woken(&self) {
        run_queue();
    }

    fn event(&self, event: crate::Event) {
        callback((), |core| {
            if matches!(event, crate::Event::ThemeChanged) {
                core.native.repaint_pages();
            }
            core.emit(event);
        });
    }
}

/// The app, if it exists: windows get messages before it does.
fn try_core() -> Option<Rc<Core<Win>>> {
    CORE.with(|c| c.get().cloned())
}

/// Runs the body of a callback from Windows. A panic must not unwind into it.
fn callback<T>(fallback: T, body: impl FnOnce(&Rc<Core<Win>>) -> T) -> T {
    let Some(core) = try_core() else {
        return fallback;
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(&core))).unwrap_or(fallback)
}

/// The same for a callback of COM.
fn com(
    body: impl FnOnce(&Rc<Core<Win>>) -> windows::core::Result<()>,
) -> windows::core::Result<()> {
    callback(Err(E_FAIL.into()), body)
}

impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        Self::Failed(format!("{} (0x{:08x})", e.message(), e.code().0))
    }
}

/// Lets the running copy of the app, which this process is about to tell of a
/// click, come to the front. Only the process the user started may do that.
pub fn allow_foreground() {
    // SAFETY: no preconditions. A refusal means that the window only blinks
    // in the taskbar.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

/// Text for Windows, which ends at the first NUL.
fn wide(text: &str) -> HSTRING {
    HSTRING::from(text.replace('\0', ""))
}

/// Makes an icon of a PNG image, which the caller destroys. None for an image
/// that is empty or none.
fn icon(png: &[u8], size: i32) -> Option<HICON> {
    if png.is_empty() {
        return None;
    }
    // SAFETY: the bytes have the length given. The number is the version of
    // the format.
    let made =
        unsafe { CreateIconFromResourceEx(png, true, 0x0003_0000, size, size, LR_DEFAULTCOLOR) };
    if let Err(e) = &made {
        eprintln!("krate: an icon is no usable PNG image: {e}");
    }
    made.ok()
}

pub struct App(Rc<Core<Win>>);

fn run_queue() {
    if let Some(queue) = QUEUE.get() {
        queue.run(|job| callback((), |core| job(&**core)));
    }
}

/// `%LOCALAPPDATA%`, which a service or a stripped environment may lack.
fn local_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map_or_else(std::env::temp_dir, PathBuf::from)
}

impl App {
    pub fn new(options: Options) -> Result<Self> {
        if QUEUE.get().is_some() {
            return Err(Error::failed("a process has only one app"));
        }
        let icon = options.icon.as_deref();
        let procedure = Some(window::on_message as _);
        let desk = Desk::new(&options.app_id, icon, procedure, Box::new(Ears))?;
        let queue = QUEUE
            .get_or_init(|| Arc::new(Queue::new(Box::new(desk::wake))))
            .clone();
        let native = Win {
            environment: RefCell::default(),
            waiting: RefCell::default(),
            ending: remote::Ending::default(),
            data: crate::wv2::data_dir(&local_data(), &options.app_id),
            desk,
            regions: Cell::new(false),
            failed: RefCell::default(),
            downloads: downloads::Table::default(),
            watches: engine::Watches::default(),
            running: Cell::new(false),
        };
        let core = Core::new(native, options, AppHandle::new(queue));
        CORE.with(|c| c.set(core.clone()).ok());
        core.native.listen();
        Ok(Self(core))
    }

    pub fn handle(&self) -> AppHandle {
        self.0.handle.clone()
    }

    pub fn run(self) -> Result<()> {
        let core = self.0;
        if let Err(e) = webview::start_environment(&core) {
            if let Some(queue) = QUEUE.get() {
                queue.stop();
            }
            return Err(e);
        }
        core.native.running.set(true);
        let mut message = MSG::default();
        // SAFETY: the message is written before it is read. -1 is an error,
        // which cannot be handled in any other way than by ending.
        unsafe {
            while GetMessageW(&raw mut message, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&raw const message);
                DispatchMessageW(&raw const message);
            }
        }
        core.native.running.set(false);
        // The windows first: closing the webviews lets the browser process
        // write its data and end.
        for id in core.window_ids() {
            if let Ok(w) = core.window(id) {
                core.native.destroy_window(&w.handle);
            }
        }
        if let Some(queue) = QUEUE.get() {
            queue.stop();
        }
        core.native.environment.take();
        core.native.end();
        core.native.failed.take().map_or(Ok(()), Err)
    }
}

impl Win {
    /// What is behind the pages follows the theme.
    fn repaint_pages(&self) {
        let Some(core) = try_core() else { return };
        for (w, _) in self.windows() {
            for webview in w.id().map(|id| core.webviews(id)).unwrap_or_default() {
                webview.repaint_under();
            }
        }
    }

    fn data(&self) -> &Path {
        &self.data
    }
}

impl Native for Win {
    type Window = Hwnd;
    type Webview = Rc<Webview>;
    const DIVIDER: i32 = 6;
    const SLOP: i32 = 2;
    const OVERLAYS: bool = true;
    const APP_FEATURES: &'static [Feature] = &[Feature::JumpList];

    fn current() -> Rc<Core<Self>> {
        try_core().expect("callbacks run on the main thread after App::new")
    }

    fn new_window(&self, id: WindowRef, options: &WindowOptions, look: &Look) -> Result<Hwnd> {
        self.create_window(id, options, look)
    }

    fn show_first(&self, window: &Hwnd) {
        window.show_first();
    }

    fn new_webview(
        &self,
        window: &Hwnd,
        view: ViewRef,
        _: Option<&Rc<Page>>,
    ) -> Result<Option<Rc<Webview>>> {
        self.request_webview(*window, view)?;
        Ok(None)
    }

    fn destroy_webview(&self, webview: Rc<Webview>) {
        remote::closing(&Self::current(), &webview);
        webview.close();
    }

    fn destroy_window(&self, window: &Hwnd) {
        window.destroy();
    }

    fn command(&self, window: &Hwnd, command: &WindowCommand) {
        self.window_command(*window, command);
    }

    fn state(&self, window: &Hwnd) -> WindowState {
        self.window_state(*window)
    }

    fn frame(&self, window: &Hwnd) -> Rect {
        window.frame()
    }

    fn displays(&self) -> Result<Vec<Display>> {
        system::displays()
    }

    fn client(&self, window: &Hwnd) -> Client {
        window.client()
    }

    /// The size goes through the process of the browser, so an answer of the
    /// page says nothing about what is still on its way.
    const ANSWERS: u32 = u32::MAX;

    /// That has the zoom and the text size of the system in it.
    fn ratio(&self, _: &Rc<Webview>) -> Option<f64> {
        None
    }

    fn place(&self, webview: &Rc<Webview>, rect: Rect) {
        webview.place(rect);
    }

    fn dividers_moved(&self, window: &Hwnd) {
        window.repaint();
    }

    fn set_visible(&self, webview: &Rc<Webview>, visible: bool) {
        webview.set_visible(visible);
    }

    fn focus(&self, _: &Hwnd, webview: &Rc<Webview>) {
        webview.focus();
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

    /// The rules add their headers to every request.
    fn load_with(&self, webview: &Rc<Webview>, url: &str, _: &BTreeMap<String, String>) {
        webview.load(url);
    }

    fn set_agent(&self, webview: &Rc<Webview>, agent: &str) {
        if let Err(e) = remote::set_agent(&webview.page, agent) {
            eprintln!("krate: the user agent was not set: {e}");
        }
    }

    /// They are read at every request.
    fn set_rules(&self, store: &Rc<Store>, rules: Rules, answer: Answer<Result<()>>) -> Result<()> {
        store.rules.replace(rules);
        answer(Ok(()));
        Ok(())
    }

    fn set_proxy(&self, _: &Rc<Store>, _: Proxy) -> Result<()> {
        let what = "a proxy for one partition (WebView2 has one for the whole browser)";
        Err(Error::Unsupported(what.into()))
    }

    fn clear_partition(
        &self,
        store: &Rc<Store>,
        what: SiteData,
        answer: Answer<Result<()>>,
    ) -> Result<()> {
        remote::clear(store, what, answer)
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

    fn set_bar(&self, window: Option<&Hwnd>, items: &[MenuItem]) -> Result<()> {
        window.map_or(Ok(()), |w| self.set_menu(*w, items))
    }

    fn popup(&self, id: WindowRef, window: &Hwnd, items: &[MenuItem], at: Option<(i32, i32)>) {
        if let Some((item, checked)) = menus::popup(*window, items, at) {
            Self::current().menu_clicked(item, Some(id), checked);
        }
    }

    fn file_dialog(&self, parent: Option<Hwnd>, dialog: &FileDialog, answer: Answer<Chosen>) {
        answer(dialogs::files(parent, dialog));
    }

    fn message_dialog(
        &self,
        parent: Option<Hwnd>,
        dialog: &MessageDialog,
        answer: Answer<Pressed>,
    ) {
        answer(dialogs::message(parent, &self.app_id, dialog));
    }

    fn read_clipboard(&self, format: &str) -> Result<Option<Bytes>> {
        clipboard::read(format)
    }

    fn clipboard_formats(&self) -> Result<Vec<String>> {
        clipboard::formats()
    }

    fn write_clipboard(&self, entries: Vec<Entry>) -> Result<()> {
        clipboard::write(&entries)
    }

    fn features(&self) -> Vec<Feature> {
        self.chrome_features()
    }

    fn set_look(&self, window: &Hwnd, _: &Look, look: &Look) -> Result<()> {
        self.dress(*window, look)
    }

    fn read_chrome(&self, window: &Hwnd, state: &mut ChromeState) {
        self.read_window_chrome(*window, state);
        state.native_regions = self.regions.get();
    }

    fn set_clear(&self, webview: &Rc<Webview>, clear: bool) {
        webview.set_clear(clear);
    }

    fn change_chrome(&self, window: &Hwnd, change: &ChromeChange) -> Result<()> {
        match change {
            ChromeChange::StartDrag => window.grab(None),
            ChromeChange::StartResize(edge) => window.grab(Some(*edge)),
            other => return Err(other.feature().missing()),
        }
        Ok(())
    }

    fn set_thumbs(&self, window: &Hwnd, buttons: &[ThumbButton]) -> Result<()> {
        self.thumbnail(*window, buttons)
    }

    fn take_shortcut(&self, name: &str, keys: &Shortcut) -> Result<()> {
        self.add_shortcut(name, keys)
    }

    fn give_shortcut(&self, name: &str) {
        self.drop_shortcut(name);
    }

    fn zoom(&self, webview: &Rc<Webview>) -> Result<f64> {
        webview.zoom()
    }

    fn set_zoom(&self, webview: &Rc<Webview>, zoom: f64) -> Result<()> {
        webview.zoom_to(zoom)
    }

    fn find(
        &self,
        webview: &Rc<Webview>,
        text: &str,
        options: FindOptions,
        fresh: bool,
        found: Found,
    ) {
        let script = find_script(text, options, fresh);
        let count = |n: String| found(n.parse().unwrap_or(0));
        webview.run(&script, Some(Box::new(count)));
    }

    fn capture(&self, webview: &Rc<Webview>, answer: Answer<Result<Bytes>>) -> Result<()> {
        webview.capture(answer)
    }

    fn print_pdf(
        &self,
        _: &Hwnd,
        webview: &Rc<Webview>,
        options: &PdfOptions,
        to: &Path,
        answer: Answer<Result<()>>,
    ) -> Result<()> {
        webview.print_file(self, options, to, answer)
    }

    fn print(&self, _: &Hwnd, webview: &Rc<Webview>) -> Result<()> {
        webview.print_dialog()
    }

    fn cancel_running(&self, id: u64) -> bool {
        self.cancel_running(id)
    }

    fn cookies(&self, url: &str, answer: Answer<Result<Vec<Cookie>>>) -> Result<()> {
        site::cookies(&Self::current(), url, answer)
    }

    fn set_cookie(&self, url: &str, cookie: &Cookie, answer: Answer<Result<()>>) -> Result<()> {
        site::set_cookie(&Self::current(), url, cookie)?;
        answer(Ok(()));
        Ok(())
    }

    fn delete_cookie(&self, url: &str, name: &str, answer: Answer<Result<()>>) -> Result<()> {
        site::delete_cookie(&Self::current(), url, name, answer)
    }

    fn clear_site_data(&self, what: SiteData, answer: Answer<Result<()>>) -> Result<()> {
        site::clear(&Self::current(), what, answer)
    }

    fn set_tray(&self, icon: Option<&TrayIcon>) -> Result<()> {
        self.show_tray(icon)
    }

    fn appearance(&self) -> Result<Appearance> {
        Ok(system::appearance())
    }

    fn set_theme(&self, source: Source) {
        self.follow(source);
        self.repaint_pages();
    }

    fn power(&self) -> Result<Sample> {
        Ok(self.read_power())
    }

    fn stay_awake(&self, reason: &str, display: bool) -> Result<Awake> {
        system::stay_awake(reason, display)
    }

    fn change_badge(&self, change: &BadgeChange) -> Result<()> {
        self.change_taskbar(change)
    }

    fn set_jump_list(&self, tasks: &[JumpTask]) -> Result<()> {
        self.jump_list(tasks)
    }

    fn web_processes(&self, _: &[Rc<Webview>]) -> (Vec<(u32, WebProcess)>, Vec<String>) {
        // Of all webviews at once.
        match self.processes() {
            Ok(all) => (all, Vec::new()),
            Err(e) => (Vec::new(), vec![format!("the processes of WebView2: {e}")]),
        }
    }

    fn endpoint(&self, options: &Options) -> Option<Endpoint> {
        options.remote_port.map(|port| Endpoint {
            kind: "cdp",
            url: format!("http://127.0.0.1:{port}"),
            port,
        })
    }

    fn devtools(&self) -> Option<&dyn DevTools> {
        Some(self)
    }

    fn extensions(&self, options: &Options) -> Option<&dyn Extensions> {
        options.extensions.then_some(self as _)
    }

    fn quit(&self) {
        if self.running.get() {
            // SAFETY: this is the thread of the loop.
            unsafe { PostQuitMessage(0) };
        }
    }
}
