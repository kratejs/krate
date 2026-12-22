//! The window and webview layer of Krate Native.
//!
//! Each operating system has one module that implements [`Desktop`] with
//! plain synchronous code on the main thread. Every other thread holds an
//! [`AppHandle`] and sends closures there, so no widget ever leaves the thread
//! that owns it.

pub mod clipboard;
mod desktop;
pub mod dialog;
pub mod layout;
pub mod menu;
pub mod probe;
mod request;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod restore;
mod system;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as os;

#[cfg(not(target_os = "linux"))]
mod missing;
#[cfg(not(target_os = "linux"))]
use missing as os;

pub use desktop::{
    AppHandle, Desktop, Error, Event, Options, Result, Stopped, ViewEventKind, ViewOptions,
    WindowCommand, WindowEventKind, WindowOptions, WindowRef, WindowState,
};
pub use request::{Body, Handler, Request, Response, ResponseFuture, ViewRef, percent_decode};
pub use system::{SystemInfo, system_info};

/// The origin pages of the app load from.
pub const ORIGIN: &str = if cfg!(windows) {
    "https://app.localhost"
} else {
    "krate://app"
};

/// The application before its event loop runs. It belongs to the main thread.
pub struct App(os::App);

impl App {
    /// Prepares the toolkit. Must be called on the main thread, once.
    pub fn new(options: Options) -> Result<Self> {
        os::App::new(options).map(Self)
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

/// Looks for the system webview and a display without opening a window.
pub fn probe() -> probe::Info {
    os::probe()
}
