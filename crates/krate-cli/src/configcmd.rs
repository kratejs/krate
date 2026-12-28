//! `krate-rs config`: runs krate_config::cli and prints its output.

use std::io::Write;
use std::process::ExitCode;

use krate_config::cli::run_config;

use crate::cli::Cli;

pub fn run(cli: &Cli) -> ExitCode {
    let out = run_config(&cli.invocation());
    let _ = std::io::stderr().write_all(out.stderr.as_bytes());
    let _ = std::io::stdout().write_all(out.stdout.as_bytes());
    ExitCode::from(out.code as u8)
}
