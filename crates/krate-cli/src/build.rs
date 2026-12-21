//! `krate-rs build [dir] [--config <path>] [--out-dir <path>] [--mode <name>]
//! [--precompress] [--no-summary] [--keep-going] [--replace-out-dir]`.
//!
//! Exit codes as `krate build`: 0 when the site was built and published,
//! 1 for a config error or a failed build (the previous output is kept).

use std::io::Write as _;
use std::process::ExitCode;
use std::time::Instant;

use krate_build::{BuildOptions, Builder};
use krate_config::cli::{Invocation, load_command};

const C_RED: &str = "\x1b[31m";
const C_GREEN: &str = "\x1b[32m";
const C_BOLD: &str = "\x1b[1m";
const C_DIM: &str = "\x1b[90m";
const C_RESET: &str = "\x1b[0m";

const USAGE: &str = "Usage: krate build [dir] [--config <path>] [--out-dir <path>] [--mode <name>] [--precompress] [--no-summary] [--keep-going] [--replace-out-dir] [--profile]\n\nCompile the project to static output.\n--profile prints the time of each stage, what the build cache reused and what changed in the output.\nPrints a per-route size table (gzip); --no-summary hides it. --keep-going publishes the pages that built when others failed (the build still fails).\nThe output directory is only replaced when a Krate build wrote it; --replace-out-dir allows replacing another directory (its dotfiles are kept).\nFiles in the output that no build wrote (.git, CNAME) are kept.\nFor large script-free static sites, set KRATE_STATIC_BATCH_SIZE to a positive page count (e.g. 4096). This disables build and compression caches and keeps publication atomic where supported.\n";

pub fn run(argv: &[String]) -> ExitCode {
    if argv.iter().skip(1).any(|a| a == "--help" || a == "-h") {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let keep_going = argv.iter().any(|a| a == "--keep-going");
    let replace_out_dir = argv.iter().any(|a| a == "--replace-out-dir");
    let no_summary = argv.iter().any(|a| a == "--no-summary");
    let profile = argv.iter().any(|a| a == "--profile");
    let args: Vec<String> = argv
        .iter()
        .filter(|a| *a != "--keep-going" && *a != "--replace-out-dir" && *a != "--profile")
        .cloned()
        .collect();
    let loaded = match load_command(&Invocation::from_process(args)) {
        Ok(l) => l,
        Err(msg) => {
            eprint!("{msg}");
            return ExitCode::FAILURE;
        }
    };
    eprint!("{}", loaded.stderr);
    let start = Instant::now();
    let mut builder = Builder::for_project(&loaded.root, loaded.config);
    builder.env_mode = Some(loaded.flags.mode.clone());
    println!(
        "{C_BOLD}  Building {} -> {}{C_RESET}",
        loaded.root,
        builder.out_dir().display()
    );
    let result = builder.build(&BuildOptions {
        keep_going,
        replace_out_dir,
        clear_invalid_content: true,
        measure_html: !no_summary,
        trim_heap: Some(crate::trim_heap),
        ..Default::default()
    });
    let mut stderr = std::io::stderr().lock();
    match result {
        Ok(report) => {
            if !report.diagnostics.is_empty() {
                let _ = write!(
                    stderr,
                    "{}",
                    krate_diag::format_diagnostics(&report.diagnostics)
                );
            }
            if profile || std::env::var("KRATE_BUILD_TIMINGS").is_ok_and(|v| !v.is_empty()) {
                for (stage, t) in &report.timings {
                    println!("  {C_DIM}{stage}: {t:.1?}{C_RESET}");
                }
            }
            if profile {
                match &report.cache {
                    Some(c) => println!(
                        "  build cache: {} hit / {} miss ({} modules, {} bundles reused)",
                        c.page_hits, c.page_misses, c.module_hits, c.bundle_hits
                    ),
                    None if std::env::var_os("KRATE_STATIC_BATCH_SIZE").is_some() => {
                        println!("  build cache: off (static batches)")
                    }
                    None => println!("  build cache: off (KRATE_NO_BUILD_CACHE)"),
                }
                if let Some((a, c, r)) = report.changes {
                    println!("  changes: {a} added, {c} changed, {r} removed");
                }
            }
            print_checks(
                &report,
                std::env::var("KRATE_VERBOSE").is_ok_and(|v| !v.is_empty()),
            );
            if !no_summary {
                print!(
                    "{}",
                    krate_build::summary::table(&builder.out_dir(), &report)
                );
            }
            let pages = report.routes.len();
            if !report.succeeded() {
                let _ = writeln!(
                    stderr,
                    "{C_RED}Build failed:{C_RESET} {} page(s) failed, {} error(s); the {pages} page(s) that built were published (--keep-going)",
                    report.failed, report.errors
                );
                return ExitCode::FAILURE;
            }
            println!(
                "\n{C_BOLD}{C_GREEN}  Done! (built in {:.3}s){C_RESET}",
                start.elapsed().as_secs_f64()
            );
            ExitCode::SUCCESS
        }
        Err(failure) => {
            let _ = writeln!(
                stderr,
                "{}",
                krate_diag::format_diagnostics(&failure.diagnostics)
            );
            let _ = writeln!(stderr, "{C_RED}Build error:{C_RESET} the build failed");
            ExitCode::FAILURE
        }
    }
}

/// The in-build quality gates: error findings (warnings too when
/// verbose), then a one-line tally.
pub fn print_checks(report: &krate_build::BuildReport, verbose: bool) {
    use krate_build::check;
    let Some(run) = &report.checks else { return };
    let color = check::color_enabled();
    if run.findings.is_empty() {
        if verbose {
            println!(
                "  {C_GREEN}+{C_RESET} Quality checks passed ({} pages)",
                run.pages
            );
        }
        return;
    }
    let shown: Vec<check::Finding> = run
        .findings
        .iter()
        .filter(|f| verbose || f.severity == krate_config::checks::Severity::Error)
        .cloned()
        .collect();
    if !shown.is_empty() {
        print!("{}", check::format(&shown, color));
    }
    let (e, w) = check::counts(&run.findings);
    println!(
        "  \x1b[36m*{C_RESET} Checks: {}",
        check::summary(e, w, color)
    );
}
