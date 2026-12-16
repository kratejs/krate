//! `krate-rs config`: runs krate_config::cli and prints its output.

use std::io::Write;
use std::process::ExitCode;

use krate_config::cli::{Invocation, run_config};

/// Runs `krate config` with the arguments after the program name.
pub fn run(argv: &[String]) -> ExitCode {
    let out = run_config(&Invocation::from_process(argv.to_vec()));
    let _ = std::io::stderr().write_all(out.stderr.as_bytes());
    let _ = std::io::stdout().write_all(out.stdout.as_bytes());
    ExitCode::from(out.code as u8)
}
