//! `krate-shell` with the native renderer linked in. It runs every app: one that
//! asks for the webview gets it here too.

// A program for windows; what it prints still reaches a pipe.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use krate_native_platform::backend::Backend;
use krate_native_renderer::Renderer;
use krate_soft::Cpu;

static BACKENDS: &[&dyn Backend] = &[&Renderer { windows: &[&Cpu] }];

fn main() -> std::process::ExitCode {
    krate_shell::cli::main(std::env::args_os().skip(1).collect(), BACKENDS)
}
