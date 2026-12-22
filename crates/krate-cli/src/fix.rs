//! `krate-rs fix [dir] [--apply] [--verbose]`: conservative, parse-gated
//! source fixes (see krate_tools::fix). Dry run by default.

use std::process::ExitCode;

use crate::cli::{C_RED, C_RESET, Cli};

pub fn run(cli: &Cli) -> ExitCode {
    let apply = cli.flags.apply;
    let abs = match cli.project_dir() {
        Ok(p) => p,
        Err(code) => return code,
    };
    let res = match krate_tools::fix::run(&abs, apply) {
        Ok(r) => r,
        Err(e) => {
            krate_diag::errln!("{C_RED}Fix error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    if res.changes.is_empty() {
        krate_diag::outln!(
            "fix: no safe fixes found ({} file(s) skipped as unparseable)",
            res.skipped.len()
        );
        return ExitCode::SUCCESS;
    }
    let noun = if res.changes.len() == 1 {
        "change"
    } else {
        "changes"
    };
    if apply {
        krate_diag::outln!("fix: applied {} {noun}", res.changes.len());
    } else {
        krate_diag::outln!("fix: {} safe {noun} (dry run)", res.changes.len());
    }
    for c in &res.changes {
        krate_diag::outln!(
            "  {}:{}:{}  {}  {} -> {}",
            c.file,
            c.line,
            c.col,
            c.code,
            c.from,
            c.to
        );
    }
    if !apply {
        krate_diag::outln!("Re-run with --apply to write these changes.");
    }
    if cli.flags.verbose {
        for s in &res.skipped {
            krate_diag::errln!("  skipped {}: {}", s.file, s.reason);
        }
    }
    ExitCode::SUCCESS
}
