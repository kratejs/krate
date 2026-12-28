// A program for windows; what it prints still reaches a pipe.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    krate_shell::cli::main(std::env::args_os().skip(1).collect(), &[])
}
