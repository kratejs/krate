//! `krate build [dir]`: see [`crate::help`] for its flags.
//!
//! Exit codes as `krate build`: 0 when the site was built and published,
//! 1 for a config error or a failed build (the previous output is kept).

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use krate_build::{BuildOptions, BuildReport, summary};

use crate::cli::{C_BOLD, C_CYAN, C_GRAY, C_GREEN, C_RED, C_RESET, C_YELLOW, Cli, Project, fail};

pub fn run(cli: &Cli) -> ExitCode {
    for (flag, value) in [
        ("--cpuprofile", &cli.flags.cpu_profile),
        ("--memprofile", &cli.flags.mem_profile),
    ] {
        if !value.is_empty() {
            krate_diag::errln!(
                "  {C_YELLOW}! {flag}:{C_RESET} no profile was written; it was a profile of the Go compiler. --profile prints the time of each stage."
            );
        }
    }
    let project = match cli.load() {
        Ok(p) => p,
        Err(code) => return code,
    };
    let _log = project.log("build");
    if cli.flags.watch {
        return watch(cli, project);
    }
    match build(cli, &project) {
        Some(_) => ExitCode::SUCCESS,
        None => ExitCode::FAILURE,
    }
}

/// Builds, then builds again whenever files change. A failed first build
/// ends the command; after that failures are printed and the last good
/// output stays.
fn watch(cli: &Cli, mut project: Project) -> ExitCode {
    let (tx, changes) = std::sync::mpsc::channel();
    // Started before the first build: an edit made meanwhile is not lost.
    let watcher = krate_dev::watch::start(
        &project.root,
        &[],
        vec![project.builder().out_dir()],
        Duration::from_millis(150),
        move |batch| tx.send(batch).is_ok(),
    );
    let watcher = match watcher {
        Ok(w) => w,
        Err(e) => {
            return fail(
                "Error",
                format!("cannot watch {}: {e}", project.root.display()),
            );
        }
    };
    let Some(report) = build(cli, &project) else {
        return ExitCode::FAILURE;
    };
    let follow = |report: &BuildReport| {
        let inputs: std::collections::BTreeSet<PathBuf> = report
            .app
            .pages
            .iter()
            .flat_map(|p| &p.inputs)
            .map(PathBuf::from)
            .collect();
        watcher.watch_outside(&inputs);
    };
    follow(&report);
    krate_diag::outln!("  {C_GRAY}watching for changes (Ctrl+C stops){C_RESET}");
    while let Ok(batch) = changes.recv() {
        let out = project.builder().out_dir();
        let mut paths = batch
            .paths
            .iter()
            .filter(|p| !is_own_write(p, &out))
            .peekable();
        if paths.peek().is_none() && !batch.rescan {
            continue;
        }
        if let Some(file) = paths.find_map(|p| krate_dev::restart_trigger(&project.root, p)) {
            krate_diag::outln!("\n  {C_YELLOW}{file} changed; reloading configuration...{C_RESET}");
            match cli.load() {
                Ok(p) => project = p,
                Err(_) => {
                    krate_diag::errln!("  still using the previous settings");
                    continue;
                }
            }
        }
        if let Some(report) = build(cli, &project) {
            follow(&report);
            if let Some((added, changed, removed)) = report.changes {
                krate_diag::outln!(
                    "{C_BOLD}{C_CYAN}  Rebuilt:{C_RESET} {added} file(s) added, {changed} changed, {removed} removed"
                );
            }
        }
    }
    fail("Error", "the file watcher stopped")
}

/// Files that change because of a build and not for one: the declarations it
/// writes beside the sources, the directory it stages the output in
/// (`.dist.next-1234`), and logs, which its own output may be sent to.
fn is_own_write(p: &Path, out: &Path) -> bool {
    let name = |p: &Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let file = name(p);
    let staged = format!(".{}.", name(out));
    matches!(file.as_str(), "krate-env.d.ts" | "krate-content.d.ts")
        || file.ends_with(".log")
        || out.parent().is_some_and(|dir| {
            p.strip_prefix(dir).is_ok_and(|rel| {
                rel.components()
                    .next()
                    .is_some_and(|c| c.as_os_str().to_string_lossy().starts_with(&staged))
            })
        })
}

/// One build with its output. None when it failed.
fn build(cli: &Cli, project: &Project) -> Option<BuildReport> {
    let flags = &cli.flags;
    let verbose = flags.verbose || std::env::var("KRATE_VERBOSE").is_ok_and(|v| !v.is_empty());
    let start = Instant::now();
    let builder = project.builder();
    krate_diag::outln!(
        "{C_BOLD}  Building {} -> {}{C_RESET}",
        project.root.display(),
        builder.out_dir().display()
    );
    let opts = BuildOptions {
        keep_going: flags.keep_going,
        replace_out_dir: flags.replace_out_dir,
        clear_invalid_content: true,
        measure_html: if flags.table {
            usize::MAX
        } else {
            summary::COMPARED_ROUTES
        },
        trim_heap: Some(crate::trim_heap),
        ..Default::default()
    };
    let result = project.build(&builder, &opts);
    match result {
        Ok(report) => {
            if !report.diagnostics.is_empty() {
                crate::cli::report(&project.root, &report.diagnostics);
            }
            if flags.profile || std::env::var("KRATE_BUILD_TIMINGS").is_ok_and(|v| !v.is_empty()) {
                for (stage, t) in &report.timings {
                    krate_diag::outln!("  {C_GRAY}{stage}: {t:.1?}{C_RESET}");
                }
            }
            if flags.profile {
                match &report.cache {
                    Some(c) => krate_diag::outln!(
                        "  build cache: {} hit / {} miss ({} modules, {} bundles reused)",
                        c.page_hits,
                        c.page_misses,
                        c.module_hits,
                        c.bundle_hits
                    ),
                    None if std::env::var_os("KRATE_STATIC_BATCH_SIZE").is_some() => {
                        krate_diag::outln!("  build cache: off (static batches)")
                    }
                    None => krate_diag::outln!("  build cache: off (KRATE_NO_BUILD_CACHE)"),
                }
                if let Some((a, c, r)) = report.changes {
                    krate_diag::outln!("  changes: {a} added, {c} changed, {r} removed");
                }
            }
            if let Some(run) = &report.checks {
                print_checks(run, verbose);
            }
            if let Err(e) = sizes(project, &builder.out_dir(), &report, flags.table)
                && verbose
            {
                krate_diag::errln!(
                    "  {C_YELLOW}! could not save the sizes of this build:{C_RESET} {e}"
                );
            }
            let pages = report.routes.len();
            if !report.succeeded() {
                krate_diag::errln!(
                    "{C_RED}Build failed:{C_RESET} {} page(s) failed, {} error(s); the {pages} page(s) that built were published (--keep-going)",
                    report.failed,
                    report.errors
                );
                return None;
            }
            krate_diag::outln!(
                "{C_BOLD}{C_GREEN}  Done! {pages} {} (built in {:.3}s){C_RESET}",
                if pages == 1 { "page" } else { "pages" },
                start.elapsed().as_secs_f64()
            );
            Some(report)
        }
        Err(failure) => {
            if let Some(run) = &failure.checks {
                print_checks(run, verbose);
            }
            crate::cli::report(&project.root, &failure.diagnostics);
            krate_diag::errln!("{C_RED}Build error:{C_RESET} the build failed");
            None
        }
    }
}

/// Keeps the sizes of a build for the next one, and prints them with
/// `--table`.
fn sizes(project: &Project, out: &Path, report: &BuildReport, print: bool) -> std::io::Result<()> {
    let root = &project.root;
    if !print && report.routes.len() > summary::COMPARED_ROUTES {
        return summary::forget(root);
    }
    let now = summary::measure(out, report);
    if print {
        krate_diag::outln!("{}", summary::table(&now, summary::load(root).as_ref()));
    }
    summary::save(root, &now)
}

/// Budget warnings a build prints; `krate check` lists them all.
const BUDGET_WARNINGS: usize = 25;

/// The in-build quality gates: errors and what is over budget (every
/// warning when verbose), then a one-line tally.
fn print_checks(run: &krate_build::ChecksRun, verbose: bool) {
    use krate_build::check;
    let color = check::color_enabled();
    if run.findings.is_empty() {
        if verbose {
            krate_diag::outln!(
                "  {C_GREEN}+{C_RESET} Quality checks passed ({} pages)",
                run.pages
            );
        }
        return;
    }
    let (errors, _) = check::counts(&run.findings);
    // With `failOn: "warn"` the warnings are what stopped the build.
    let verbose = verbose || (run.failing && errors == 0);
    let mut budget = 0;
    let shown: Vec<check::Finding> = run
        .findings
        .iter()
        .filter(|f| {
            if verbose || f.severity == krate_config::checks::Severity::Error {
                return true;
            }
            let over = f.rule.ends_with("-budget");
            budget += usize::from(over);
            over && budget <= BUDGET_WARNINGS
        })
        .cloned()
        .collect();
    if !shown.is_empty() {
        krate_diag::out!("{}", check::format(&shown, color));
    }
    if budget > BUDGET_WARNINGS {
        krate_diag::outln!(
            "  {C_GRAY}... and {} more over budget; `krate check` lists them{C_RESET}",
            budget - BUDGET_WARNINGS
        );
    }
    let (e, w) = check::counts(&run.findings);
    krate_diag::outln!(
        "  {C_CYAN}*{C_RESET} Checks: {}",
        check::summary(e, w, color)
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_does_not_start_the_next_one() {
        let out = Path::new("/app/dist");
        for own in [
            "/app/.dist.next-12-34",
            "/app/.dist.next-12-34/index.html",
            "/app/src/krate-env.d.ts",
            "/app/build.log",
        ] {
            assert!(is_own_write(Path::new(own), out), "{own}");
        }
        for source in ["/app/.env", "/app/src/pages/.dist.tsx", "/app/distance.ts"] {
            assert!(!is_own_write(Path::new(source), out), "{source}");
        }
    }
}
