//! Plain windows for the native renderer, drawn on the CPU.
//!
//! Each system has a module of its own. Linux has one for X11, on `winit` and
//! `softbuffer`; under Wayland the windows go through XWayland. Those of macOS
//! and Windows are on AppKit and Win32 themselves, for the reasons in
//! `../krate-native/DESIGN.md`.

#[cfg(any(target_os = "macos", test))]
mod apple;
mod blit;
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod mac;
#[cfg(any(windows, test))]
mod win32;
#[cfg(target_os = "linux")]
mod x11;

use krate_native_platform::{Options, Result, probe};
use krate_native_renderer::window::{Loop, WindowSystem};

#[cfg(all(feature = "gpui", windows, target_arch = "x86_64"))]
pub use win32::gpui::Gpui;

/// The window named `cpu`.
pub struct Cpu;

#[cfg(target_os = "macos")]
use mac as os;
#[cfg(windows)]
use win32 as os;
#[cfg(target_os = "linux")]
use x11 as os;

/// A system without windows of this kind.
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod os {
    use super::{Loop, Options, Result, probe};

    pub fn probe() -> probe::Display {
        probe::Display::default()
    }

    pub fn start(_: &Options) -> Result<Box<dyn Loop>> {
        Err(krate_native_platform::Error::Unsupported(
            "the CPU window of the native renderer".into(),
        ))
    }
}

impl WindowSystem for Cpu {
    fn name(&self) -> &'static str {
        "cpu"
    }

    fn probe(&self) -> probe::Display {
        os::probe()
    }

    fn start(&self, options: &Options) -> Result<Box<dyn Loop>> {
        os::start(options)
    }
}
