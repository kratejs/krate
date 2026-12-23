//! Plain windows for the native renderer, drawn on the CPU: `winit` for windows
//! and input, `softbuffer` to show the pixels, and no GPU.
//!
//! What a system adds is in a module of its own. Linux has one, for X11; under
//! Wayland the windows go through XWayland.

mod blit;
#[cfg(target_os = "linux")]
mod x11;

use krate_native_platform::{Options, Result, probe};
use krate_native_renderer::window::{Loop, WindowSystem};

/// The window named `cpu`.
pub struct Cpu;

impl WindowSystem for Cpu {
    fn name(&self) -> &'static str {
        "cpu"
    }

    #[cfg(target_os = "linux")]
    fn probe(&self) -> probe::Display {
        x11::probe()
    }

    #[cfg(target_os = "linux")]
    fn start(&self, options: &Options) -> Result<Box<dyn Loop>> {
        x11::start(options)
    }

    #[cfg(not(target_os = "linux"))]
    fn probe(&self) -> probe::Display {
        probe::Display::default()
    }

    #[cfg(not(target_os = "linux"))]
    fn start(&self, _: &Options) -> Result<Box<dyn Loop>> {
        Err(krate_native_platform::Error::Unsupported(
            "the CPU window of the native renderer".into(),
        ))
    }
}
