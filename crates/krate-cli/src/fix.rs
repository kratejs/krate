//! `krate-rs fix [dir] [--apply] [--verbose]`: conservative, parse-gated
//! source fixes (see krate_tools::fix). Dry run by default.

use std::process::ExitCode;

const C_RED: &str = "\x1b[31m";
const C_RESET: &str = "\x1b[0m";

pub fn run(argv: &[String]) -> ExitCode {
    if argv.iter().skip(1).any(|a| a == "--help" || a == "-h") {
        print!(
            "Usage: krate fix [dir] [--apply]\n\nApply conservative, parse-gated source fixes. Dry-run by default.\n"
        );
        return ExitCode::SUCCESS;
    }
    let apply = argv.iter().any(|a| a == "--apply");
    let verbose = argv.iter().any(|a| a == "--verbose" || a == "-v");
    let root = argv
        .iter()
        .skip(1)
        .find(|a| !a.starts_with('-'))
        .map_or(".", String::as_str);
    let abs = match std::path::absolute(root) {
        Ok(p) if p.is_dir() => p,
        Ok(p) => {
            eprintln!(
                "{C_RED}Error:{C_RESET} project directory {} does not exist",
                p.display()
            );
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("{C_RED}Error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    let res = match krate_tools::fix::run(&abs, apply) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{C_RED}Fix error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    if res.changes.is_empty() {
        println!(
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
        println!("fix: applied {} {noun}", res.changes.len());
    } else {
        println!("fix: {} safe {noun} (dry run)", res.changes.len());
    }
    for c in &res.changes {
        println!(
            "  {}:{}:{}  {}  {} -> {}",
            c.file, c.line, c.col, c.code, c.from, c.to
        );
    }
    if !apply {
        println!("Re-run with --apply to write these changes.");
    }
    if verbose {
        for s in &res.skipped {
            eprintln!("  skipped {}: {}", s.file, s.reason);
        }
    }
    ExitCode::SUCCESS
}
