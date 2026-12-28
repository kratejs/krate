//! The windows on Windows: Win32 with nothing in between, drawn with GDI.
//!
//! What a window of the app is, its frame, the dialogs, the clipboard, the tray
//! and the taskbar come from `krate_native_platform::backend::win32`, which the
//! webview uses too. Here is what a window without one needs: its pixels, its
//! input, menus, and a loop.
//!
//! Windows calls back in the middle of calls, and the renderer takes no call while
//! one of its own runs. So the window procedures only write down what happened, and
//! [`hub::Hub::go`] tells it when nothing else is going on.
#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(windows)]
mod access;
#[cfg(windows)]
mod canvas;
mod compose;
#[cfg(windows)]
mod drops;
#[cfg(all(feature = "gpui", windows, target_arch = "x86_64"))]
pub(crate) mod gpui;
#[cfg(windows)]
mod hub;
#[cfg(windows)]
mod ime;
#[cfg(windows)]
mod keyboard;
mod keys;
#[cfg(windows)]
mod kit;
mod math;
#[cfg(windows)]
mod surface;
#[cfg(windows)]
mod touch;
#[cfg(windows)]
mod text;
#[cfg(windows)]
mod window;

#[cfg(windows)]
pub use kit::{probe, start};
