//! The window layer on a real display, with another program as the user: an X client
//! on Linux, events of the system on macOS and Windows. On Linux also the whole
//! renderer on it, as a screen reader hears it.
//!
//! It needs a display with a window manager and nobody else on it, so it runs
//! only with `KRATE_NATIVE_GUI=1`. Each part has a process of its own, because a
//! process has one event loop; an argument names the only one to run.

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod mac;
#[cfg(target_os = "linux")]
mod speech;
#[cfg(any(windows, target_os = "linux"))]
mod stage;
#[cfg(windows)]
mod win32;
#[cfg(target_os = "linux")]
mod x11;

fn main() {
    // As the harness would list them, for tools that ask.
    if std::env::args().any(|a| a == "--list") {
        return;
    }
    if std::env::var_os("KRATE_NATIVE_GUI").is_none_or(|v| v != "1") {
        println!("skipped: set KRATE_NATIVE_GUI=1 to test the windows on this display");
        return;
    }
    #[cfg(target_os = "linux")]
    {
        let asked = |name: &str| {
            let mut names = std::env::args()
                .skip(1)
                .filter(|a| !a.starts_with('-'))
                .peekable();
            names.peek().is_none() || names.any(|a| a == name)
        };
        if std::env::args().any(|a| a == speech::APP) {
            return speech::app();
        }
        if asked("speech") {
            speech::run();
        }
        if asked("x11") {
            x11::run();
        }
    }
    #[cfg(windows)]
    win32::run();
    #[cfg(target_os = "macos")]
    mac::run();
}
