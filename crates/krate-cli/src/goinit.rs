//! `krate go:init [dir]`: lets editors resolve the helper imports of Go API
//! routes.

use std::process::ExitCode;

use crate::cli::{C_BOLD, C_CYAN, C_GREEN, C_RESET, Cli, fail};

pub fn run(cli: &Cli) -> ExitCode {
    let project = match cli.load() {
        Ok(p) => p,
        Err(code) => return code,
    };
    match krate_build::goapi::init_workspace(&project.root) {
        Ok(notes) => {
            krate_diag::outln!(
                "{C_BOLD}{C_GREEN}  Go workspace ready for {}{C_RESET}",
                project.root.display()
            );
            for n in notes {
                krate_diag::outln!("  - {n}");
            }
            krate_diag::outln!("  Run {C_CYAN}krate doctor{C_RESET} to verify.");
            ExitCode::SUCCESS
        }
        Err(e) => fail("Go workspace error", e),
    }
}
