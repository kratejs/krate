//! GTK 3 and WebKitGTK 4.1.
//!
//! Everything in [`Gtk`] happens on the main thread. C calls back into it
//! while Rust code is still in a GTK function (destroying a window emits
//! `destroy` before it returns), so no `RefCell` is borrowed across a call
//! into C.

pub mod bus;
mod chrome;
mod clipboard;
mod context;
mod dialogs;
mod downloads;
mod drops;
mod ffi;
mod later;
pub mod launcher;
pub mod media;
mod memory;
mod menus;
pub mod notify;
mod page;
mod panes;
mod park;
pub mod portal;
pub mod power;
mod probe;
mod remote;
mod scheme;
mod screen;
pub mod secrets;
pub mod shortcut;
mod site;
mod snapshot;
mod status_icon;
pub mod theme;
pub mod tray;
mod window;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::ffi::{CStr, c_int, c_void};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use bytes::Bytes;
pub use probe::{libraries, probe};

use self::ffi::{Api, NULL, Ptr, cstr};
use self::window::{View, Window};
use crate::chrome::{ChromeChange, ChromeState};
use crate::clipboard::Entry;
use crate::dialog::{Answer, Chosen, FileDialog, MessageDialog, Pressed};
use crate::download::Downloads;
use crate::engine::Endpoint;
use crate::layout::{Layout, Rect};
use crate::main_only::MainOnly;
use crate::memstat::{WebProcess, webkit_processes};
use crate::menu::{ContextOf, ContextPolicy, MenuItem, PageCommand};
use crate::page::{FindOptions, PdfOptions};
use crate::queue::Queue;
use crate::remote::{Remote, no_scripts};
use crate::screen::Display;
use crate::settle;
use crate::site::{Cookie, SiteData};
use crate::theme::Source;
use crate::tray::TrayIcon;
use crate::{
    AppHandle, Desktop, Error, Event, Options, Picture, Result, ViewEventKind, ViewOptions,
    ViewRef, WindowCommand, WindowOptions, WindowRef, WindowState,
};

/// `webkit_web_view_evaluate_javascript` and the request body came with it.
const MIN_WEBKIT: (u32, u32) = (2, 40);

static API: OnceLock<Api> = OnceLock::new();

fn api() -> &'static Api {
    API.get().expect("App::new loads the libraries first")
}

thread_local! {
    static CURRENT: OnceCell<Rc<Gtk>> = const { OnceCell::new() };
}

/// The app, for callbacks from C. They all run on the main thread.
fn current() -> Rc<Gtk> {
    CURRENT
        .with(|c| c.get().cloned())
        .expect("callbacks run on the main thread after App::new")
}

/// Runs the body of a callback from C. A panic must not unwind into GTK.
fn callback<T>(fallback: T, body: impl FnOnce(&Rc<Gtk>) -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(&current()))).unwrap_or(fallback)
}

pub(crate) struct Gtk {
    options: Options,
    /// The `WebKitWebContext` of the app's own pages.
    context: Ptr,
    windows: RefCell<BTreeMap<WindowRef, Rc<Window>>>,
    next_window: Cell<u64>,
    next_view: Cell<u64>,
    next_pane: Cell<u64>,
    next_round: Cell<u64>,
    app_menu: RefCell<Vec<MenuItem>>,
    context_policy: RefCell<ContextPolicy>,
    /// The engine's item that learns the misspelled word clicked last.
    learn: RefCell<Option<Owned>>,
    /// The cookies of the app are kept between runs.
    cookies_kept: Cell<bool>,
    downloads: Arc<Downloads>,
    /// Those of WebKit, by their number.
    engine_downloads: RefCell<BTreeMap<u64, Rc<downloads::Running>>>,
    status_icon: RefCell<Option<status_icon::StatusIcon>>,
    web: remote::Web,
    running: Cell<bool>,
    handle: AppHandle,
}

static QUEUE: OnceLock<Arc<Queue>> = OnceLock::new();

fn wake() {
    // SAFETY: g_idle_add_full may be called from any thread.
    unsafe { (api().glib.g_idle_add_full)(0, run_queue, NULL, None) };
}

unsafe extern "C" fn run_queue(_: Ptr) -> c_int {
    if let Some(queue) = QUEUE.get() {
        queue.run(|job| callback((), |gtk| job(&**gtk)));
    }
    0
}

pub struct App(Rc<Gtk>);

impl App {
    pub fn new(options: Options) -> Result<Self> {
        if rustix::thread::gettid() != rustix::process::getpid() {
            return Err(Error::failed("the app must be created on the main thread"));
        }
        if API.get().is_some() {
            return Err(Error::failed("a process has only one app"));
        }
        let loaded = Api::load().map_err(|m| Error::failed(probe::explain(&m)))?;
        let (major, minor, micro) = loaded.webkit_version();
        if (major, minor) < MIN_WEBKIT {
            return Err(Error::failed(format!(
                "WebKitGTK {major}.{minor}.{micro} is too old; {}.{} or newer is required (package libwebkit2gtk-4.1-0)",
                MIN_WEBKIT.0, MIN_WEBKIT.1
            )));
        }
        let api = API.get_or_init(|| loaded);
        if options.remote_port.is_some() {
            prepare_network();
        }
        let id = cstr(&options.app_id);
        // SAFETY: the strings outlive the calls, which copy them.
        unsafe {
            (api.glib.g_set_prgname)(id.as_ptr());
            (api.glib.g_set_application_name)(id.as_ptr());
            if (api.gtk.gtk_init_check)(std::ptr::null_mut(), NULL) == 0 {
                return Err(Error::failed(
                    "GTK found no display (is DISPLAY or WAYLAND_DISPLAY set?)",
                ));
            }
        }
        match options.icon.as_deref().map(clipboard::pixbuf) {
            // SAFETY: GTK is initialized and takes a reference of its own.
            Some(Ok(image)) => unsafe { (api.gtk.gtk_window_set_default_icon)(image.0) },
            Some(Err(e)) => eprintln!("krate: the icon of the app: {e}"),
            None => {}
        }
        if let Some(port) = options.remote_port {
            serve_inspector(port);
        }
        let context = memory::new_context(&options)?;
        scheme::register(context);
        downloads::watch(context);
        let queue = QUEUE
            .get_or_init(|| Arc::new(Queue::new(Box::new(wake))))
            .clone();
        let handle = AppHandle::new(queue);
        let downloads = Downloads::new(
            options.handler.clone(),
            options.runtime.clone(),
            options.choose_download.clone(),
            Arc::new({
                let handle = handle.clone();
                move |download| handle.post(move |_| current().emit(Event::Download(download)))
            }),
        );
        let gtk = Rc::new(Gtk {
            options,
            context,
            windows: RefCell::default(),
            next_window: Cell::new(1),
            next_view: Cell::new(1),
            next_pane: Cell::new(1),
            next_round: Cell::new(1),
            app_menu: RefCell::default(),
            context_policy: RefCell::default(),
            learn: RefCell::default(),
            downloads,
            engine_downloads: RefCell::default(),
            cookies_kept: Cell::new(false),
            status_icon: RefCell::default(),
            web: remote::Web::default(),
            running: Cell::new(false),
            handle,
        });
        CURRENT.with(|c| c.set(gtk.clone()).ok());
        gtk.sweep_partitions();
        screen::watch();
        Ok(Self(gtk))
    }

    pub fn handle(&self) -> AppHandle {
        self.0.handle.clone()
    }

    pub fn run(self) -> Result<()> {
        self.0.running.set(true);
        // SAFETY: GTK is initialized and this is the main thread.
        unsafe { (api().gtk.gtk_main)() };
        self.0.running.set(false);
        let _ = self.0.show_status_icon(None);
        if let Some(queue) = QUEUE.get() {
            queue.stop();
        }
        memory::clean_up();
        self.0.web.clean_up();
        Ok(())
    }
}

/// The inspector of WebKit is a page of its own. WebKit reads the address when
/// it makes the first context.
fn serve_inspector(port: u16) {
    // SAFETY: this runs on the main thread before WebKit starts anything.
    unsafe {
        std::env::set_var("WEBKIT_INSPECTOR_HTTP_SERVER", format!("127.0.0.1:{port}"));
    }
}

/// Makes what GIO has once for a process, before GTK has threads. With the
/// inspector WebKit asks for the proxy while it makes its context; libproxy
/// then waits for the session bus, which a thread of GTK is connecting while
/// it waits for a lock of the main thread.
fn prepare_network() {
    const SESSION: c_int = 2;
    let gio = &api().gio;
    // SAFETY: GIO keeps all three. Without a session bus there is none.
    unsafe {
        (gio.g_bus_get_sync)(SESSION, NULL, std::ptr::null_mut());
        (gio.g_network_monitor_get_default)();
        (gio.g_proxy_resolver_get_default)();
    }
}

/// `$<env>/<id>`, or the fallback under the home directory.
fn app_dir(env: &str, fallback: &str, id: &str) -> PathBuf {
    let base = std::env::var_os(env).filter(|v| !v.is_empty()).map_or_else(
        || PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(fallback),
        PathBuf::from,
    );
    base.join(id)
}

impl Gtk {
    fn emit(&self, event: Event) {
        (self.options.on_event)(self, event);
    }

    fn window(&self, window: WindowRef) -> Result<Rc<Window>> {
        self.windows
            .borrow()
            .get(&window)
            .cloned()
            .ok_or(Error::Closed)
    }

    fn find_view(&self, wanted: impl Fn(&View) -> bool) -> Option<(Rc<Window>, Rc<View>)> {
        self.windows.borrow().values().find_map(|w| {
            let views = w.views.borrow();
            let view = views.iter().find(|v| wanted(v))?;
            Some((w.clone(), view.clone()))
        })
    }

    fn view(&self, view: ViewRef) -> Result<(Rc<Window>, Rc<View>)> {
        self.find_view(|v| v.id == view).ok_or(Error::Closed)
    }

    /// The view, if it has a webview.
    fn live_view(&self, view: ViewRef) -> Result<Rc<View>> {
        let (_, view) = self.view(view)?;
        if view.widget().is_null() {
            return Err(Error::failed("the window is released; show it first"));
        }
        Ok(view)
    }
}

type Evaluated = Box<dyn FnOnce(String)>;

/// Runs JavaScript in a webview. `answer` gets what it evaluates to as text,
/// or the empty string when it failed.
fn ask(view: Ptr, js: &str, answer: Option<Evaluated>) {
    // A script is far smaller than the address space.
    let len = js.len().cast_signed();
    let (ready, data): (Option<ffi::ReadyFn>, Ptr) = match answer {
        Some(answer) => (Some(on_answer), Box::into_raw(Box::new(answer)).cast()),
        None => (None, NULL),
    };
    // SAFETY: the view is alive; WebKit copies the script, whose length is
    // given, and calls `on_answer` once.
    unsafe {
        (api().webkit.webkit_web_view_evaluate_javascript)(
            view,
            js.as_ptr().cast(),
            len,
            std::ptr::null(),
            std::ptr::null(),
            NULL,
            ready,
            data,
        );
    }
}

unsafe extern "C" fn on_answer(view: Ptr, result: Ptr, answer: Ptr) {
    // SAFETY: `ask` made it, and WebKit calls this once.
    let answer = unsafe { Box::from_raw(answer.cast::<Evaluated>()) };
    let mut error = NULL;
    // SAFETY: these are the arguments of the callback; what they return is
    // ours to free.
    let text = unsafe {
        let value =
            (api().webkit.webkit_web_view_evaluate_javascript_finish)(view, result, &raw mut error);
        if !error.is_null() {
            (api().glib.g_error_free)(error);
        }
        Owned::new(value).map_or_else(String::new, |value| {
            let s = (api().jsc.jsc_value_to_string)(value.0);
            let out = ffi::text(s.cast());
            (api().glib.g_free)(s);
            out
        })
    };
    callback((), |_| answer(text));
}

type Later = Option<Box<dyn FnOnce()>>;

/// Runs `job` on the main thread after a while.
fn after(delay: std::time::Duration, job: impl FnOnce() + 'static) {
    unsafe extern "C" fn run(job: Ptr) -> c_int {
        // SAFETY: the source owns the box until `done`.
        let job = unsafe { (*job.cast::<Later>()).take() };
        if let Some(job) = job {
            callback((), |_| job());
        }
        0
    }
    unsafe extern "C" fn done(job: Ptr) {
        // SAFETY: GLib calls this once, when the source goes away.
        drop(unsafe { Box::from_raw(job.cast::<Later>()) });
    }
    let job: Box<Later> = Box::new(Some(Box::new(job)));
    let ms = u32::try_from(delay.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: the box lives until `done`.
    unsafe { (api().glib.g_timeout_add_full)(0, ms, run, Box::into_raw(job).cast(), Some(done)) };
}

/// The next number of a counter.
fn next(counter: &Cell<u64>) -> u64 {
    counter.replace(counter.get() + 1)
}

impl Desktop for Gtk {
    fn open_window(&self, options: WindowOptions) -> Result<(WindowRef, ViewRef)> {
        self.new_window(options)
    }

    fn control(&self, window: WindowRef, command: WindowCommand) -> Result<()> {
        self.command(window, command)
    }

    fn window_state(&self, window: WindowRef) -> Result<WindowState> {
        Ok(self.window(window)?.state())
    }

    fn window_frame(&self, window: WindowRef) -> Result<Rect> {
        let s = self.window(window)?.state();
        Ok(Rect::new(s.x, s.y, s.width, s.height))
    }

    fn displays(&self) -> Result<Vec<Display>> {
        screen::displays()
    }

    fn add_view(&self, window: WindowRef, options: ViewOptions) -> Result<ViewRef> {
        self.new_pane(window, options)
    }

    fn remove_view(&self, view: ViewRef) -> Result<()> {
        self.drop_pane(view, ViewEventKind::Removed)
    }

    fn focus_view(&self, view: ViewRef) -> Result<()> {
        let widget = self.live_view(view)?.widget();
        // SAFETY: the view is alive.
        unsafe { (api().gtk.gtk_widget_grab_focus)(widget) };
        Ok(())
    }

    fn view_path(&self, view: ViewRef) -> Result<String> {
        Ok(self.view(view)?.1.route())
    }

    fn set_layout(&self, window: WindowRef, layout: Layout<ViewRef>) -> Result<()> {
        self.new_layout(window, layout)
    }

    fn when_settled(&self, window: WindowRef, answer: Answer<()>) {
        settle::when_settled(self, window, Box::new(move |_| answer(())));
    }

    fn layout(&self, window: WindowRef) -> Result<Layout<ViewRef>> {
        let w = self.window(window)?;
        w.read_ratios();
        let layout = w.layout.borrow().clone();
        Ok(layout)
    }

    fn navigate(&self, view: ViewRef, path: &str) -> Result<()> {
        let view = self.view(view)?.1;
        if let Some(page) = &view.remote {
            page.check(path)?;
        }
        view.load(path);
        Ok(())
    }

    fn eval(&self, view: ViewRef, js: &str) -> Result<()> {
        let view = self.live_view(view)?;
        if view.remote.is_some() {
            return Err(no_scripts());
        }
        view.run_in_page(js);
        Ok(())
    }

    fn zoom(&self, view: ViewRef) -> Result<f64> {
        self.page_zoom(view)
    }

    fn set_zoom(&self, view: ViewRef, zoom: f64) -> Result<()> {
        self.zoom_page(view, zoom)
    }

    fn find(&self, view: ViewRef, text: &str, options: FindOptions) -> Result<()> {
        self.find_text(view, text, options)
    }

    fn stop_find(&self, view: ViewRef) -> Result<()> {
        self.end_find(view)
    }

    fn capture(&self, view: ViewRef, whole: bool, answer: Answer<Result<Picture>>) -> Result<()> {
        self.capture_page(view, whole, answer)
    }

    fn print_pdf(
        &self,
        view: ViewRef,
        options: &PdfOptions,
        to: &Path,
        answer: Answer<Result<()>>,
    ) -> Result<()> {
        self.print_file(view, options, to, answer)
    }

    fn web_processes(&self) -> (Vec<(u32, WebProcess)>, Vec<String>) {
        (webkit_processes(), Vec::new())
    }

    fn endpoint(&self) -> Option<Endpoint> {
        self.options.remote_port.map(|port| Endpoint {
            kind: "webkit-inspector",
            url: format!("http://127.0.0.1:{port}"),
            port,
        })
    }

    fn print(&self, view: ViewRef) -> Result<()> {
        self.show_print_dialog(view)
    }

    fn file_dialog(
        &self,
        parent: Option<WindowRef>,
        dialog: FileDialog,
        answer: Answer<Chosen>,
    ) -> Result<()> {
        self.show_file_dialog(parent, &dialog, answer)
    }

    fn message_dialog(
        &self,
        parent: Option<WindowRef>,
        dialog: MessageDialog,
        answer: Answer<Pressed>,
    ) -> Result<()> {
        self.show_message(parent, &dialog, answer);
        Ok(())
    }

    fn set_app_menu(&self, items: Vec<MenuItem>) -> Result<()> {
        self.change_app_menu(items);
        Ok(())
    }

    fn popup_menu(
        &self,
        window: WindowRef,
        items: Vec<MenuItem>,
        at: Option<(i32, i32)>,
    ) -> Result<()> {
        self.popup(window, &items, at)
    }

    fn set_context_menu(&self, of: ContextOf, policy: ContextPolicy) -> Result<()> {
        self.change_context(of, policy)
    }

    fn page_command(&self, window: WindowRef, command: PageCommand) -> Result<()> {
        self.run_in_page(window, &command)
    }

    fn read_clipboard(&self, format: &str, answer: Answer<Option<Bytes>>) -> Result<()> {
        clipboard::read(format, answer);
        Ok(())
    }

    fn clipboard_formats(&self, answer: Answer<Vec<String>>) -> Result<()> {
        clipboard::formats(answer);
        Ok(())
    }

    fn write_clipboard(&self, entries: Vec<Entry>) -> Result<()> {
        clipboard::write(entries)
    }

    fn chrome(&self, window: WindowRef) -> Result<ChromeState> {
        Ok(self.window(window)?.chrome_state())
    }

    fn change_chrome(&self, window: WindowRef, change: ChromeChange) -> Result<()> {
        self.change_window_chrome(&*self.window(window)?, change)
    }

    fn cancel_download(&self, id: u64) -> bool {
        self.stop_download(id)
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

    fn remote(&self) -> Option<&dyn Remote> {
        Some(self)
    }

    fn set_theme(&self, _: Source, dark: bool) -> Result<()> {
        // GTK draws its title bars and menus in it, and WebKit tells pages.
        let name = c"gtk-application-prefer-dark-theme".as_ptr();
        // SAFETY: GTK is initialized; the property is a gboolean, and NULL
        // ends the list.
        unsafe {
            let settings = (api().gtk.gtk_settings_get_default)();
            (api().gobject.g_object_set)(settings, name, c_int::from(dark), NULL);
        }
        Ok(())
    }

    fn set_tray(&self, icon: Option<TrayIcon>) -> Result<()> {
        self.show_status_icon(icon)
    }

    fn quit(&self) {
        if self.running.get() {
            // SAFETY: the loop runs.
            unsafe { (api().gtk.gtk_main_quit)() };
        }
    }
}

/// A GObject reference this process owns.
struct Owned(Ptr);

impl Owned {
    /// Takes over a reference.
    fn new(p: Ptr) -> Option<Self> {
        // Not then_some, which would make one of a null pointer and drop it.
        (!p.is_null()).then(|| Self(p))
    }

    /// Adds a reference to a borrowed object.
    ///
    /// # Safety
    /// `p` is a live GObject.
    unsafe fn share(p: Ptr) -> Self {
        // SAFETY: the caller guarantees it.
        Self(unsafe { (api().gobject.g_object_ref)(p) })
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the reference is ours, and values of this type stay on the
        // main thread (see MainOnly).
        unsafe { (api().gobject.g_object_unref)(self.0) };
    }
}

/// Connects a handler whose data is a box. The connection owns the box and
/// frees it when the object goes away, so the handler may only borrow it.
fn connect_boxed<T>(object: Ptr, signal: &CStr, handler: *const c_void, data: T) {
    unsafe extern "C" fn free<T>(data: Ptr, _closure: Ptr) {
        // SAFETY: GObject calls this once, for the box made below.
        drop(unsafe { Box::from_raw(data.cast::<T>()) });
    }
    // SAFETY: as in connect; the handlers cast the data back to a T.
    unsafe {
        let handler = std::mem::transmute::<*const c_void, ffi::Callback>(handler);
        (api().gobject.g_signal_connect_data)(
            object,
            signal.as_ptr(),
            handler,
            Box::into_raw(Box::new(data)).cast(),
            free::<T> as *mut c_void,
            0,
        );
    }
}

fn connect(object: Ptr, signal: &str, handler: *const c_void, data: u64) {
    // SAFETY: every handler has the signature of the signal it is used for,
    // and the data is a plain number.
    unsafe {
        let handler = std::mem::transmute::<*const c_void, ffi::Callback>(handler);
        (api().gobject.g_signal_connect_data)(
            object,
            cstr(signal).as_ptr(),
            handler,
            data as usize as Ptr,
            NULL,
            0,
        );
    }
}
