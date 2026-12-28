//! `krate-shell` with the native renderer linked in. It runs every app: one that
//! asks for the webview gets it here too.

// A program for windows; what it prints still reaches a pipe.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use krate_native_platform::backend::Backend;
use krate_native_renderer::{Renderer, window::WindowSystem};
use krate_soft::Cpu;

static WINDOWS: &[&dyn WindowSystem] = &[
    &Cpu,
    #[cfg(all(feature = "gpui", windows, target_arch = "x86_64"))]
    &krate_soft::Gpui,
];

static BACKENDS: &[&dyn Backend] = &[&Renderer { windows: WINDOWS }];

fn main() -> std::process::ExitCode {
    krate_shell::cli::main(std::env::args_os().skip(1).collect(), BACKENDS)
}

#[cfg(test)]
mod tests {
    #[test]
    fn cpu_stays_first_and_gpui_requires_windows_x64_and_the_feature() {
        let names: Vec<_> = super::WINDOWS.iter().map(|system| system.name()).collect();
        if cfg!(all(feature = "gpui", windows, target_arch = "x86_64")) {
            assert_eq!(names, ["cpu", "gpui"]);
        } else {
            assert_eq!(names, ["cpu"]);
        }
    }
}
