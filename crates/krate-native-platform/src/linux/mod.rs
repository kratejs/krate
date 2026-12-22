//! GTK 3 and WebKitGTK 4.1.
//!
//! Everything in [`Gtk`] happens on the main thread. C calls back into it
//! while Rust code is still in a GTK function (destroying a window emits
//! `destroy` before it returns), so no `RefCell` is borrowed across a call
//! into C.

mod ffi;
mod memory;
mod probe;
mod scheme;
mod window;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::ffi::{c_int, c_void};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

pub use probe::probe;

use self::ffi::{Api, NULL, Ptr, cstr};
use self::window::{View, Window};
use crate::desktop::{Job, Post};
use crate::{AppHandle, Desktop, Error, Event, Options, Result, ViewRef, WindowOptions, WindowRef};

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

    fn find_view(&self, wanted: impl Fn(&View) -> bool) -> Option<(Rc<Window>, View)> {
        self.windows
            .borrow()
            .values()
            .find(|w| wanted(&w.view))
            .map(|w| (w.clone(), w.view.clone()))
    }

    fn view(&self, view: ViewRef) -> Result<(Rc<Window>, View)> {
        self.find_view(|v| v.id == view).ok_or(Error::Closed)
    }
}

impl Desktop for Gtk {
    fn open_window(&self, options: WindowOptions) -> Result<(WindowRef, ViewRef)> {
        self.new_window(options)
    }

    fn close_window(&self, window: WindowRef) -> Result<()> {
        let w = self.window(window)?;
        // SAFETY: the window is in the table, so its widget is alive.
        unsafe { (api().gtk.gtk_widget_destroy)(w.widget) };
        Ok(())
    }

    fn set_title(&self, window: WindowRef, title: &str) -> Result<()> {
        let w = self.window(window)?;
        // SAFETY: as above; GTK copies the string.
        unsafe { (api().gtk.gtk_window_set_title)(w.widget, cstr(title).as_ptr()) };
        Ok(())
    }

    fn set_size(&self, window: WindowRef, width: i32, height: i32) -> Result<()> {
        self.window(window)?.resize(width, height);
        Ok(())
    }

    fn navigate(&self, view: ViewRef, path: &str) -> Result<()> {
        self.view(view)?.1.load(path);
        Ok(())
    }

    fn eval(&self, view: ViewRef, js: &str) -> Result<()> {
        let (_, view) = self.view(view)?;
        // The length is given, so the script may hold anything.
        let len = isize::try_from(js.len()).map_err(|_| Error::failed("the script is too long"))?;
        // SAFETY: the view is alive; WebKit copies the script.
        unsafe {
            (api().webkit.webkit_web_view_evaluate_javascript)(
                view.widget,
                js.as_ptr().cast(),
                len,
                std::ptr::null(),
                std::ptr::null(),
                NULL,
                NULL,
                NULL,
            );
        }
        Ok(())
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
        (!p.is_null()).then_some(Self(p))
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
