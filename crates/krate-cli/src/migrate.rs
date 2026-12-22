//! `krate-rs migrate nextjs [dir] [--apply] [--verify] [--force]
//! [--no-update-package] [--report <path>] [--json]` and
//! `krate-rs migrate rollback <backup-dir>` (Go's cmd/krate/migratecmd.go).

use std::process::ExitCode;

use krate_tools::migrate::{self, ApplyOptions, Report, ScanOptions, Severity, go_json_indent};

use crate::cli::{C_RED, C_RESET, Cli, VERSION};

pub fn run(cli: &Cli) -> ExitCode {
    let args = &cli.args;
    if args.len() < 2 {
        krate_diag::err!("{}", crate::help::command("migrate").unwrap_or_default());
        return ExitCode::FAILURE;
    }
    match args[1].as_str() {
        "nextjs" => run_next(cli),
        "rollback" => {
            let Some(dir) = args.get(2) else {
                krate_diag::errln!("usage: krate migrate rollback <backup-dir>");
                return ExitCode::FAILURE;
            };
            if let Err(e) = migrate::rollback(dir) {
                krate_diag::errln!("{C_RED}Rollback error:{C_RESET} {e}");
                return ExitCode::FAILURE;
            }
            krate_diag::outln!("migrate: rolled back {dir}");
            ExitCode::SUCCESS
        }
        other => {
            krate_diag::errln!("{C_RED}Unknown migration:{C_RESET} {other}");
            krate_diag::errln!("Supported: nextjs, rollback");
            ExitCode::FAILURE
        }
    }
}

fn run_next(cli: &Cli) -> ExitCode {
    let flags = &cli.flags;
    let root = cli.args.get(2).map_or(".", String::as_str);
    let abs = krate_config::paths::abs(root);
    if let Err(e) = krate_config::load::check_explicit_config(&abs, &flags.config_path) {
        krate_diag::errln!("{C_RED}Config error:{C_RESET} {e}");
        return ExitCode::FAILURE;
    }
    let opts = ScanOptions {
        no_update_package: flags.no_update_package,
        krate_version: VERSION.to_string(),
        ..Default::default()
    };
    let rep = match migrate::scan_next_with_options(root, &opts) {
        Ok(r) => r,
        Err(e) => {
            krate_diag::errln!("{C_RED}Migration plan error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    if !flags.report.is_empty() {
        if let Err(e) = write_report(&flags.report, &rep) {
            krate_diag::errln!("{C_RED}Report error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
        if !flags.json {
            krate_diag::outln!("migration report: {}", flags.report);
        }
    }
    if !flags.apply {
        if flags.json {
            krate_diag::outln!("{}", go_json_indent(&rep));
            return ExitCode::SUCCESS;
        }
        print_plan(&rep);
        if !rep.files.is_empty() {
            let n = rep.files.iter().filter(|f| f.overwrites).count();
            if n > 0 {
                krate_diag::outln!(
                    "\nDry run. {n} file(s) above already exist, so --apply needs --force.\nThe originals are backed up first and `krate migrate rollback` restores them."
                );
            } else {
                krate_diag::outln!("\nDry run. Re-run with --apply to write these files.");
            }
        }
        return ExitCode::SUCCESS;
    }
    if flags.verify {
        let missing = migrate::unresolved_krate_packages(&rep);
        if !missing.is_empty() {
            krate_diag::errln!(
                "{C_RED}Cannot verify:{C_RESET} {} does not resolve from {}, so nothing was written.",
                missing.join(", "),
                rep.root
            );
            krate_diag::errln!(
                "  Install the dependencies first (the plan adds them to package.json; npm/pnpm/yarn/bun install), then re-run with --apply --verify."
            );
            krate_diag::errln!(
                "  Or run --apply without --verify and run `krate build` once the packages are installed."
            );
            return ExitCode::FAILURE;
        }
    }
    let res = match migrate::apply(
        &rep,
        &ApplyOptions {
            force: flags.force,
            ..Default::default()
        },
    ) {
        Ok(r) => r,
        Err(e) => {
            krate_diag::errln!("{C_RED}Migration error:{C_RESET} {e}");
            if !flags.json && !rep.manual.is_empty() {
                print_manual(&rep);
            }
            return ExitCode::FAILURE;
        }
    };
    if flags.verify {
        let ver = match migrate::verify::verify_migration(root, &rep.routes) {
            Ok(v) => v,
            Err(e) => {
                krate_diag::errln!("{C_RED}Verification error:{C_RESET} {e}");
                return ExitCode::FAILURE;
            }
        };
        if flags.json {
            krate_diag::outln!("{}", migrate::applied_json(&rep, &res, Some(&ver)));
            return if ver.ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
        let (out, ok) = migrate::verify::format_migration_verification(&ver);
        krate_diag::out!("{out}");
        if !ok {
            krate_diag::errln!(
                "\nVerification failed. Keep the backup or roll back with:\n  krate migrate rollback {}",
                res.backup_dir
            );
            return ExitCode::FAILURE;
        }
    }
    if flags.json {
        krate_diag::outln!("{}", migrate::applied_json(&rep, &res, None));
        return ExitCode::SUCCESS;
    }
    krate_diag::outln!(
        "migrate: wrote {} file(s) from {}",
        res.written.len(),
        rep.root
    );
    krate_diag::outln!("  backup: {}", res.backup_dir);
    if !res.moved.is_empty() {
        krate_diag::outln!("  moved aside into the backup: {}", res.moved.join(", "));
    }
    krate_diag::outln!("  rollback: krate migrate rollback {}", res.backup_dir);
    if !rep.manual.is_empty() {
        print_manual(&rep);
    }
    ExitCode::SUCCESS
}

fn print_plan(rep: &Report) {
    krate_diag::outln!("Next.js migration plan: {}", rep.root);
    if !rep.detected.is_empty() {
        krate_diag::outln!("  detected: [{}]", rep.detected.join(" "));
    }
    let pf = rep
        .preflight
        .clone()
        .unwrap_or_else(|| migrate::compute_preflight(rep));
    krate_diag::out!("{}", migrate::format_preflight(&pf));
    if !rep.files.is_empty() {
        krate_diag::outln!("\nPlanned files:");
    }
    for f in &rep.files {
        let marker = if f.conflict { "!" } else { "+" };
        let src = if f.source.is_empty() {
            "(generated)"
        } else {
            &f.source
        };
        let note = if f.overwrites {
            "  (exists: needs --force, backup is made)"
        } else {
            ""
        };
        krate_diag::outln!("  {marker} {src} -> {}{note}", f.target);
        for r in &f.rewrites {
            krate_diag::outln!("      {r}");
        }
    }
    for w in &rep.warnings {
        krate_diag::outln!("  warning: {w}");
    }
    for n in &rep.info {
        krate_diag::outln!("  info: {n}");
    }
    if !rep.move_aside.is_empty() {
        krate_diag::outln!(
            "\n--apply moves the original Next route tree(s) into the backup so Krate does not build them twice: {}\n  `krate migrate rollback` moves them back.",
            rep.move_aside.join(", ")
        );
    }
    print_manual(rep);
}

fn print_manual(rep: &Report) {
    if rep.manual.is_empty() {
        return;
    }
    krate_diag::outln!("\nManual follow-up:");
    for m in &rep.manual {
        let src = if m.source.is_empty() {
            &rep.root
        } else {
            &m.source
        };
        if m.severity == Severity::Advisory {
            krate_diag::outln!("  ! {src} (advisory): {}", m.reason);
        } else {
            krate_diag::outln!("  ! {src}: {}", m.reason);
        }
        if !m.hint.is_empty() {
            krate_diag::outln!("      hint: {}", m.hint);
        }
    }
}

fn write_report(path: &str, rep: &Report) -> Result<(), String> {
    let abs = krate_config::paths::abs(path);
    if let Some(dir) = std::path::Path::new(&abs).parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&abs, format!("{}\n", go_json_indent(rep))).map_err(|e| e.to_string())
}
