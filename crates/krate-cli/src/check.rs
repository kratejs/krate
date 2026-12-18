//! `krate-rs check [dir]`: builds the site, then runs the quality gates
//! (accessibility, SEO, performance and custom rules) over the published
//! output. Without a `checks` key the built-in rules run with their
//! default severities. Exit 1 when a finding meets `failOn`.
//! `--no-build` checks the output as it is, without building.

use std::process::ExitCode;
use std::time::Instant;

use krate_build::check;
use krate_build::{BuildOptions, Builder};
use krate_config::cli::{Invocation, load_command};

const C_RED: &str = "\x1b[31m";
const C_GREEN: &str = "\x1b[32m";
const C_YELLOW: &str = "\x1b[33m";
const C_CYAN: &str = "\x1b[36m";
const C_GRAY: &str = "\x1b[90m";
const C_BOLD: &str = "\x1b[1m";
const C_RESET: &str = "\x1b[0m";

pub fn run(argv: &[String]) -> ExitCode {
    if argv.iter().skip(1).any(|a| a == "--help" || a == "-h") {
        print!(
            "Usage: krate check [dir] [--no-build]\n\nRun compiler-enforced quality gates (a11y/SEO/perf) on the built output.\n--no-build checks the current output without building it first.\n"
        );
        return ExitCode::SUCCESS;
    }
    let no_build = argv.iter().any(|a| a == "--no-build");
    let args: Vec<String> = argv
        .iter()
        .filter(|a| *a != "--no-build")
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
    let root = std::path::PathBuf::from(&loaded.root);
    let builder = Builder::for_project(&loaded.root, loaded.config.clone());
    let out = builder.out_dir();
    if !no_build {
        println!(
            "{C_BOLD}{C_CYAN}  Building for checks {} -> {}{C_RESET}",
            loaded.root,
            out.display()
        );
    }
    let start = Instant::now();
    let report = if no_build {
        None
    } else {
        Some(
            match builder.build(&BuildOptions {
                skip_checks: true,
                ..Default::default()
            }) {
                Ok(r) if r.succeeded() => r,
                Ok(r) => {
                    eprint!("{}", krate_diag::format_diagnostics(&r.diagnostics));
                    eprintln!("{C_RED}Build error:{C_RESET} the build failed");
                    return ExitCode::FAILURE;
                }
                Err(f) => {
                    eprint!("{}", krate_diag::format_diagnostics(&f.diagnostics));
                    eprintln!(
                        "{C_RED}Build error:{C_RESET} the build failed; the previous output was kept"
                    );
                    return ExitCode::FAILURE;
                }
            },
        )
    };
    if let Some(r) = &report
        && !r.diagnostics.is_empty()
    {
        eprint!("{}", krate_diag::format_diagnostics(&r.diagnostics));
    }
    let mut cfg = match check::site::config(&loaded.config, &root, true) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{C_RED}Check error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    if !cfg.active {
        println!("{C_BOLD}{C_GREEN}  + No quality issues found.{C_RESET}");
        return ExitCode::SUCCESS;
    }
    let mut pages = check::site::pages(&out, report.as_ref());
    cfg.routes = check::route_set(&pages);
    let findings = match check::run(&cfg, &mut pages) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{C_RED}Check error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    if findings.is_empty() {
        println!("{C_BOLD}{C_GREEN}  + No quality issues found.{C_RESET}");
        return ExitCode::SUCCESS;
    }
    let color = check::color_enabled();
    let (e, w) = check::counts(&findings);
    println!(
        "\n{C_BOLD}{C_CYAN}  Quality report{C_RESET} {C_GRAY}({}){C_RESET}\n",
        check::summary(e, w, color)
    );
    print!("{}", check::format(&findings, color));
    println!(
        "\n{C_CYAN}  Checks: {} in {}ms{C_RESET}",
        check::summary(e, w, color),
        start.elapsed().as_millis()
    );
    if check::failing(&findings, cfg.fail_on) {
        eprintln!("\n{C_BOLD}{C_RED}  x Quality checks failed.{C_RESET}");
        return ExitCode::FAILURE;
    }
    println!(
        "\n{C_BOLD}{C_YELLOW}  ! Passed with warnings (failOn={}).{C_RESET}",
        cfg.fail_on
    );
    ExitCode::SUCCESS
}
