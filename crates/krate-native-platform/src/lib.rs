//! The window and webview layer of Krate Native.
//!
//! Each operating system has one module that implements [`Desktop`] with
//! plain synchronous code on the main thread. Every other thread holds an
//! [`AppHandle`] and sends closures there, so no widget ever leaves the thread
//! that owns it.

pub mod backend;
pub mod badge;
pub mod chrome;
pub mod clipboard;
mod desktop;
pub mod dialog;
// WebView2 downloads from the app origin by itself.
#[cfg_attr(windows, allow(dead_code))]
pub mod download;
pub mod engine;
pub mod fatal;
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(test, allow(dead_code))]
mod hit;
#[cfg(any(windows, target_os = "macos", test))]
// Each system uses its part of it, and the tests all.
#[allow(dead_code)]
mod hotkey;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod image;
#[cfg(any(windows, target_os = "macos", test))]
// Each system uses its part of it, and the tests all.
#[allow(dead_code)]
mod keys;
pub mod layout;
pub mod login;
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(test, allow(dead_code))]
mod macclip;
#[cfg(any(target_os = "macos", test))]
mod macmenu;
mod main_only;
pub mod memstat;
pub mod menu;
pub mod notify;
mod origin;
pub mod page;
pub mod permission;
mod picture;
pub mod power;
pub mod probe;
mod queue;
pub mod remote;
mod request;
mod restore;
pub mod screen;
pub mod secrets;
mod settle;
pub mod shortcut;
pub mod site;
#[cfg(any(windows, test))]
#[cfg_attr(test, allow(dead_code))]
mod stream;
mod system;
pub mod theme;
// Each backend uses its part of it.
#[allow(dead_code)]
mod toolkit;
pub mod tray;
#[cfg(any(windows, test))]
#[cfg_attr(test, allow(dead_code))]
mod winclip;
#[cfg(any(windows, test))]
#[cfg_attr(test, allow(dead_code))]
mod winlook;
#[cfg(any(windows, test))]
#[cfg_attr(test, allow(dead_code))]
mod wintoast;
#[cfg(any(windows, test))]
#[cfg_attr(test, allow(dead_code))]
mod wv2;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as os;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac as os;

#[cfg(windows)]
mod win;
#[cfg(windows)]
use win as os;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod missing;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
use missing as os;

use backend::{Backend, EventLoop};
pub use desktop::{
    AppHandle, Desktop, Error, Event, Options, Queried, Result, Stopped, ViewEventKind,
    ViewOptions, WindowCommand, WindowEventKind, WindowOptions, WindowRef, WindowState,
};
pub use picture::Picture;
pub use request::{Body, Handler, Request, Response, ResponseFuture, ViewRef, percent_decode};
pub use system::{SystemInfo, system_info, ui_locale};
#[cfg(windows)]
pub use win::{allow_foreground, is_running};

/// The origin pages of the app load from.
pub const ORIGIN: &str = if cfg!(windows) {
    "https://app.localhost"
} else {
    "krate://app"
};

/// The application before its event loop runs. It belongs to the main thread.
pub struct App(Box<dyn EventLoop>);

impl App {
    /// Prepares the toolkit of the system, with its webview. Must be called on
    /// the main thread, once.
    pub fn new(options: Options) -> Result<Self> {
        // Decided when it is compiled, so that nothing of it is linked.
        if cfg!(not(feature = "webview")) {
            return Err(Error::Unsupported("the webview in this shell".into()));
        }
        Ok(Self(Box::new(os::App::new(options)?)))
    }

    /// The same with another backend.
    pub fn with(backend: &dyn Backend, options: Options) -> Result<Self> {
        backend.start(options).map(Self)
    }

    pub fn handle(&self) -> AppHandle {
        self.0.handle()
    }

    /// Runs the event loop until the app quits. `ready` runs in it first.
    pub fn run(self, ready: impl FnOnce(&dyn Desktop) + Send + 'static) -> Result<()> {
        self.handle().post(ready);
        self.0.run()
    }
}

impl EventLoop for os::App {
    fn handle(&self) -> AppHandle {
        os::App::handle(self)
    }

    fn run(self: Box<Self>) -> Result<()> {
        os::App::run(*self)
    }
}

/// Looks for the system webview and a display without opening a window.
pub fn probe() -> probe::Info {
    if cfg!(not(feature = "webview")) {
        return probe::info();
    }
    os::probe()
}
