//! What a Win32 app has besides its pages: its windows as the system knows
//! them, the message window, the tray, the taskbar, shortcuts, the clipboard.
//! Nothing here knows a webview, so another renderer uses it as it is.
//!
//! Everything happens on the main thread. Win32 calls back while a call is
//! still running, so no `RefCell` is borrowed across one.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicIsize, Ordering};

use bytes::Bytes;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, PostMessageW, RegisterWindowMessageW, WNDPROC,
};
use windows::core::w;

use super::window::{Extra, Hwnd, QUEUED};
use super::{badge, chrome, shortcut, system, tray, window};
use crate::theme::Source;
use crate::{Error, Event, Result};

thread_local! {
    static DESK: OnceCell<Rc<Desk>> = const { OnceCell::new() };
}

/// The window that receives the wake-ups.
static MESSAGES: AtomicIsize = AtomicIsize::new(0);

/// Who runs the event loop. Always called on the main thread.
pub trait Hears {
    /// [`wake`] was called.
    fn woken(&self);
    fn event(&self, event: Event);
    /// A menu of the system runs an event loop of its own, or no more.
    fn modal(&self, _on: bool) {}
}

pub struct Desk {
    pub(super) extra: RefCell<HashMap<isize, Rc<Extra>>>,
    pub app_id: String,
    /// The message Explorer sends when a window has its taskbar button.
    pub taskbar_created: u32,
    pub(super) tray: tray::Tray,
    pub(super) badge: badge::Shown,
    pub(super) theme: Cell<Source>,
    /// The machine is about to sleep, or did.
    pub(super) asleep: Cell<bool>,
    pub(super) locked: Cell<bool>,
    pub(super) shortcuts: shortcut::Keys,
    /// The image whose bitmap was promised to the clipboard.
    pub(super) promised: RefCell<Option<Bytes>>,
    pub(super) hears: Box<dyn Hears>,
}

/// The message window, on any thread.
pub(super) fn messages() -> HWND {
    HWND(MESSAGES.load(Ordering::Acquire) as *mut _)
}

/// Runs the body of a callback from Windows. A panic must not unwind into it.
pub(super) fn callback<T>(fallback: T, body: impl FnOnce(&Rc<Desk>) -> T) -> T {
    let Some(desk) = DESK.with(|d| d.get().cloned()) else {
        return fallback;
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(&desk))).unwrap_or(fallback)
}

/// Lets [`Hears::woken`] run soon. Called on any thread.
pub fn wake() {
    // A full queue refuses messages for a moment. Without the wake-up the
    // work would wait for the next one, so this tries for a while.
    for _ in 0..200 {
        // SAFETY: posting is allowed from any thread, also to a window that
        // is gone, which fails.
        if unsafe { PostMessageW(Some(messages()), QUEUED, WPARAM(0), LPARAM(0)) }.is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    eprintln!("krate: the main thread takes no messages");
}

impl Desk {
    /// Makes this thread that of the windows. Their messages go to the
    /// procedure given. Called once in a process.
    pub fn new(
        app_id: &str,
        icon: Option<&[u8]>,
        procedure: WNDPROC,
        hears: Box<dyn Hears>,
    ) -> Result<Rc<Self>> {
        // SAFETY: called once per process, on the thread of the windows.
        unsafe {
            // Fails when the manifest of the program has set it already.
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            OleInitialize(None)?;
        }
        chrome::name_process(app_id);
        window::register_classes(icon, procedure)?;
        MESSAGES.store(window::message_window()?.0.0 as isize, Ordering::Release);
        let desk = Rc::new(Self {
            extra: RefCell::default(),
            app_id: app_id.to_owned(),
            // SAFETY: the name is a constant.
            taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarButtonCreated")) },
            tray: tray::Tray::default(),
            badge: badge::Shown::default(),
            theme: Cell::new(Source::System),
            asleep: Cell::new(false),
            locked: Cell::new(false),
            shortcuts: shortcut::Keys::default(),
            promised: RefCell::default(),
            hears,
        });
        if DESK.with(|d| d.set(desk.clone())).is_err() {
            return Err(Error::failed("a process has only one app"));
        }
        Ok(desk)
    }

    /// Asks Windows for what it tells only when asked. After this events come.
    pub fn listen(&self) {
        system::watch(messages());
    }

    pub fn extra(&self, window: Hwnd) -> Option<Rc<Extra>> {
        self.extra.borrow().get(&window.key()).cloned()
    }

    /// The window was destroyed.
    pub fn forget(&self, window: Hwnd) {
        let gone = self.extra.borrow_mut().remove(&window.key());
        drop(gone);
    }

    /// The loop has ended.
    pub fn end(&self) {
        let _ = self.show_tray(None);
        self.drop_all_shortcuts();
        // SAFETY: the window is this process' own.
        let _ = unsafe { DestroyWindow(messages()) };
    }
}
