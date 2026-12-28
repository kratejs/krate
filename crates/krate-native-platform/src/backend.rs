//! What shows the windows and pages of an app.
//!
//! That is the webview of the system, unless the program was linked with
//! another [`Backend`] and `app.json` asks for it. A backend is plain Rust in
//! the same process. It implements [`Native`], the calls of a toolkit that
//! places rectangles, and gets from [`Core`] what is the same for all of them:
//! windows and views by number, layouts and dividers, releasing and restoring,
//! menus, dialogs and the order of events. What only the engine of a browser
//! has is "unsupported" by default.

use std::path::PathBuf;

use krate_native_proto::manifest::LogicSpec;

pub use crate::desktop::{Job, Post};
/// The session bus and the desktop portal, for what a backend has no toolkit for.
#[cfg(target_os = "linux")]
pub use crate::linux::{bus, libraries, portal};
/// Windows, menus, dialogs and the rest of AppKit, for a backend of macOS.
#[cfg(target_os = "macos")]
pub use crate::mac::desk as mac;
pub use crate::main_only::MainOnly;
/// What a Win32 app has besides its pages.
#[cfg(windows)]
pub mod win32 {
    pub use crate::win::desk::{Desk, Hears, wake};
    pub use crate::win::window::{Extra, Hwnd};
    pub use crate::win::{chrome, dialogs, drag, system};
}
pub use crate::origin::{allowed, allowed_in_frame, route};
pub use crate::queue::{Queue, Wake};
pub use crate::toolkit::{Client, Core, Evaluated, Found, Native, View, Window};
use crate::{AppHandle, Options, Result, probe};

/// The renderer of an app that asks for none: the webview of the system.
pub const WEBVIEW: &str = "webview";

/// What `app.json` says about the renderer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Renderer {
    /// The name of a [`Backend`], or [`WEBVIEW`].
    pub name: String,
    /// The kind of window, for a backend that has several.
    pub window: String,
    /// The compiled code of the pages, when the build made it.
    pub logic: Option<LogicSpec>,
    /// Where the files of the app are.
    pub app_dir: PathBuf,
    /// The text of the app's `logic.json`, which says which pages are compiled.
    /// The files of a release are inside the program, its library is not.
    pub compiled: Option<String>,
    /// Where the library `logic.json` names was unpacked to, for a release
    /// that carries it inside the program. Else it is under `logic/`.
    pub library: Option<PathBuf>,
    /// The hash of what was unpacked there, checked again before it is loaded.
    pub library_sha256: Option<String>,
    /// The `fallbacks` of `app.json`: pattern and file.
    pub fallbacks: Vec<(String, String)>,
}

/// An event loop that has not started yet. It belongs to the main thread.
pub trait EventLoop {
    fn handle(&self) -> AppHandle;

    /// Runs until [`crate::Desktop::quit`]. After that every job that waits is
    /// dropped, which answers whoever waits for it.
    fn run(self: Box<Self>) -> Result<()>;
}

/// Shows an app without the webview of the system.
pub trait Backend: Sync {
    /// The value of `renderer` in `app.json` that stands for it.
    fn name(&self) -> &'static str;

    /// What it needs of this machine, for `krate-shell --doctor`.
    fn probe(&self) -> probe::Info;

    /// Prepares the only app of this process. Called on the main thread.
    fn start(&self, options: Options) -> Result<Box<dyn EventLoop>>;
}
