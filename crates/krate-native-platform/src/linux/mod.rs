//! GTK 3 and WebKitGTK 4.1.
//!
//! Everything in [`Gtk`] happens on the main thread. C calls back into it
//! while Rust code is still in a GTK function (destroying a window emits
//! `destroy` before it returns), so no `RefCell` is borrowed across a call
//! into C.

mod clipboard;
mod context;
mod dialogs;
mod drops;
mod ffi;
mod memory;
mod menus;
mod panes;
mod park;
mod probe;
mod scheme;
mod window;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::ffi::{CStr, c_int, c_void};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use bytes::Bytes;
pub use probe::probe;

use self::ffi::{Api, NULL, Ptr, cstr};
use self::window::{View, Window};
use crate::clipboard::Entry;
use crate::desktop::{Job, Post};
use crate::dialog::{Answer, Chosen, FileDialog, MessageDialog, Pressed};
use crate::layout::Layout;
use crate::menu::{ContextOf, ContextPolicy, MenuItem, PageCommand};
use crate::{
    AppHandle, Desktop, Error, Event, Options, Result, ViewEventKind, ViewOptions, ViewRef,
    WindowCommand, WindowOptions, WindowRef, WindowState,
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
    running: Cell<bool>,
    handle: AppHandle,
}

/// Work for the main thread. One idle source runs the whole queue.
#[derive(Default)]
struct Queue {
    jobs: Mutex<Vec<Job>>,
    scheduled: AtomicBool,
    stopped: AtomicBool,
}

static QUEUE: OnceLock<Arc<Queue>> = OnceLock::new();

impl Queue {
    fn take(&self) -> Vec<Job> {
        std::mem::take(&mut *self.jobs.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Post for Queue {
    fn post(&self, job: Job) {
        if self.stopped.load(Ordering::Acquire) {
            return;
        }
        self.jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(job);
        if !self.scheduled.swap(true, Ordering::AcqRel) {
            // SAFETY: g_idle_add_full may be called from any thread.
            unsafe { (api().glib.g_idle_add_full)(0, run_queue, NULL, None) };
        }
    }
}

unsafe extern "C" fn run_queue(_: Ptr) -> c_int {
    let Some(queue) = QUEUE.get() else { return 0 };
    // Cleared first, so that work posted from now on schedules a new run.
    queue.scheduled.store(false, Ordering::Release);
    for job in queue.take() {
        callback((), |gtk| job(&**gtk));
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
        let context = memory::new_context(&options)?;
        scheme::register(context);
        let queue = QUEUE.get_or_init(Arc::default).clone();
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
            running: Cell::new(false),
            handle: AppHandle::new(queue),
        });
        CURRENT.with(|c| c.set(gtk.clone()).ok());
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
        if let Some(queue) = QUEUE.get() {
            queue.stopped.store(true, Ordering::Release);
            // Dropping the jobs answers everybody who waits for one.
            drop(queue.take());
        }
        memory::clean_up();
        Ok(())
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

    fn layout(&self, window: WindowRef) -> Result<Layout<ViewRef>> {
        let w = self.window(window)?;
        w.read_ratios();
        let layout = w.layout.borrow().clone();
        Ok(layout)
    }

    fn navigate(&self, view: ViewRef, path: &str) -> Result<()> {
        self.view(view)?.1.load(path);
        Ok(())
    }

    fn eval(&self, view: ViewRef, js: &str) -> Result<()> {
        self.live_view(view)?.run(js);
        Ok(())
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

/// Carries a main-thread value through other threads, back to the main
/// thread. Dropping it elsewhere sends it home first.
struct MainOnly<T: 'static> {
    value: Option<T>,
    handle: AppHandle,
}

// SAFETY: the value is only reached through `take` on the main thread, and
// `Drop` posts it there instead of dropping it in place.
unsafe impl<T> Send for MainOnly<T> {}

/// The value alone, on its way to the main thread's queue.
struct Homebound<T>(#[allow(dead_code)] T);
// SAFETY: the closure that owns it is run or dropped by the queue, which
// belongs to the main thread.
unsafe impl<T> Send for Homebound<T> {}

impl<T> MainOnly<T> {
    fn new(value: T, handle: AppHandle) -> Self {
        assert!(handle.is_main_thread());
        Self {
            value: Some(value),
            handle,
        }
    }

    /// The value, on the main thread.
    fn take(mut self) -> Option<T> {
        assert!(self.handle.is_main_thread());
        self.value.take()
    }
}

impl<T> Drop for MainOnly<T> {
    fn drop(&mut self) {
        let Some(value) = self.value.take() else {
            return;
        };
        if self.handle.is_main_thread() {
            drop(value);
            return;
        }
        let home = Homebound(value);
        self.handle.post(move |_| drop(home));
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
