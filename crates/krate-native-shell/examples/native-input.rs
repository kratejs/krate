//! Builds the regular native shell under a separate name, so that
//! scripts/native-example-input.mjs can link test-only AppKit events into
//! this binary without replacing the workspace's krate-shell-native.

use krate_native_platform::backend::Backend;
use krate_native_renderer::Renderer;
use krate_soft::Cpu;

static BACKENDS: &[&dyn Backend] = &[&Renderer { windows: &[&Cpu] }];

fn main() -> std::process::ExitCode {
    krate_shell::cli::main(std::env::args_os().skip(1).collect(), BACKENDS)
}
