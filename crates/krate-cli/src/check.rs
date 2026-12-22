//! `krate-rs check [dir]`: builds the site, then runs the quality gates
//! (accessibility, SEO, performance and custom rules) over the published
//! output. Without a `checks` key the built-in rules run with their
//! default severities. Exit 1 when a finding meets `failOn`.
//! `--no-build` checks the output as it is, without building.

use std::process::ExitCode;
use std::time::Instant;

use krate_build::BuildOptions;
use krate_build::check;

use crate::cli::{C_BOLD, C_CYAN, C_GRAY, C_GREEN, C_RED, C_RESET, C_YELLOW, Cli};

pub fn run(cli: &Cli) -> ExitCode {
    let no_build = cli.flags.no_build;
    let project = match cli.load() {
        Ok(p) => p,
        Err(code) => return code,
    };
    let _log = project.log("check");
    let root = project.root.clone();
    let builder = project.builder();
    let out = builder.out_dir();
    if !no_build {
        krate_diag::outln!(
            "{C_BOLD}{C_CYAN}  Building for checks {} -> {}{C_RESET}",
            root.display(),
            out.display()
        );
    }
    let start = Instant::now();
    let report = if no_build {
        None
    } else {
        Some(
            match project.build(
                &builder,
                &BuildOptions {
                    skip_checks: true,
                    ..Default::default()
                },
            ) {
                Ok(r) if r.succeeded() => r,
                Ok(r) => {
                    krate_diag::err!("{}", krate_diag::format_diagnostics(&r.diagnostics));
                    krate_diag::errln!("{C_RED}Build error:{C_RESET} the build failed");
                    return ExitCode::FAILURE;
                }
                Err(f) => {
                    krate_diag::err!("{}", krate_diag::format_diagnostics(&f.diagnostics));
                    krate_diag::errln!(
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
        krate_diag::err!("{}", krate_diag::format_diagnostics(&r.diagnostics));
    }
    let mut cfg = match check::site::config(&project.config, &root, true) {
        Ok(c) => c,
        Err(e) => {
            krate_diag::errln!("{C_RED}Check error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    if !cfg.active {
        krate_diag::outln!("{C_BOLD}{C_GREEN}  + No quality issues found.{C_RESET}");
        return ExitCode::SUCCESS;
    }
    let mut pages = check::site::pages(&out, report.as_ref());
    cfg.routes = check::route_set(&pages);
    let findings = match check::run(&cfg, &mut pages) {
        Ok(f) => f,
        Err(e) => {
            krate_diag::errln!("{C_RED}Check error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    if findings.is_empty() {
        krate_diag::outln!("{C_BOLD}{C_GREEN}  + No quality issues found.{C_RESET}");
        return ExitCode::SUCCESS;
    }
    let color = check::color_enabled();
    let (e, w) = check::counts(&findings);
    krate_diag::outln!(
        "\n{C_BOLD}{C_CYAN}  Quality report{C_RESET} {C_GRAY}({}){C_RESET}\n",
        check::summary(e, w, color)
    );
    krate_diag::out!("{}", check::format(&findings, color));
    krate_diag::outln!(
        "\n{C_CYAN}  Checks: {} in {}ms{C_RESET}",
        check::summary(e, w, color),
        start.elapsed().as_millis()
    );
    if check::failing(&findings, cfg.fail_on) {
        krate_diag::errln!("\n{C_BOLD}{C_RED}  x Quality checks failed.{C_RESET}");
        return ExitCode::FAILURE;
    }
    krate_diag::outln!(
        "\n{C_BOLD}{C_YELLOW}  ! Passed with warnings (failOn={}).{C_RESET}",
        cfg.fail_on
    );
    ExitCode::SUCCESS
}
