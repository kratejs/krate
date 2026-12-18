//! `krate-rs migrate nextjs [dir] [--apply] [--verify] [--force]
//! [--no-update-package] [--report <path>] [--json]` and
//! `krate-rs migrate rollback <backup-dir>` (Go's cmd/krate/migratecmd.go).

use std::process::ExitCode;

use krate_tools::migrate::{self, ApplyOptions, Report, ScanOptions, Severity, go_json_indent};

const C_RED: &str = "\x1b[31m";
const C_RESET: &str = "\x1b[0m";
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Default)]
struct Flags {
    apply: bool,
    force: bool,
    json: bool,
    verify: bool,
    no_update_package: bool,
    report: String,
    config: String,
    args: Vec<String>,
}

fn parse(argv: &[String]) -> Flags {
    let mut f = Flags::default();
    let mut i = 0;
    while i < argv.len() {
        let a = &argv[i];
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v.to_string())),
            _ => (a.as_str(), None),
        };
        let mut value = |i: &mut usize| -> String {
            if let Some(v) = &inline {
                return v.clone();
            }
            *i += 1;
            argv.get(*i).cloned().unwrap_or_default()
        };
        match name {
            "--apply" => f.apply = true,
            "--force" => f.force = true,
            "--json" => f.json = true,
            "--verify" => f.verify = true,
            "--no-update-package" => f.no_update_package = true,
            "--report" => f.report = value(&mut i),
            "--config" | "-c" => f.config = value(&mut i),
            _ => f.args.push(a.clone()),
        }
        i += 1;
    }
    f
}

fn usage() {
    eprint!(
        "Usage: krate migrate nextjs [dir] [--apply] [--verify] [--force] [--no-update-package] [--report <path>]\n       krate migrate rollback <backup-dir>\n\nPlan or apply a framework migration. Dry-run by default. package.json is updated unless --no-update-package.\n"
    );
}

pub fn run(argv: &[String]) -> ExitCode {
    let flags = parse(argv);
    let args = &flags.args;
    if args.len() < 2 {
        usage();
        return ExitCode::FAILURE;
    }
    match args[1].as_str() {
        "nextjs" => run_next(&flags),
        "rollback" => {
            let Some(dir) = args.get(2) else {
                eprintln!("usage: krate migrate rollback <backup-dir>");
                return ExitCode::FAILURE;
            };
            if let Err(e) = migrate::rollback(dir) {
                eprintln!("{C_RED}Rollback error:{C_RESET} {e}");
                return ExitCode::FAILURE;
            }
            println!("migrate: rolled back {dir}");
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("{C_RED}Unknown migration:{C_RESET} {other}");
            eprintln!("Supported: nextjs, rollback");
            ExitCode::FAILURE
        }
    }
}

fn run_next(flags: &Flags) -> ExitCode {
    let root = flags.args.get(2).map_or(".", String::as_str);
    let abs = krate_config::paths::abs(root);
    if let Err(e) = krate_config::load::check_explicit_config(&abs, &flags.config) {
        eprintln!("{C_RED}Config error:{C_RESET} {e}");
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
            eprintln!("{C_RED}Migration plan error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    if !flags.report.is_empty() {
        if let Err(e) = write_report(&flags.report, &rep) {
            eprintln!("{C_RED}Report error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
        if !flags.json {
            println!("migration report: {}", flags.report);
        }
    }
    if !flags.apply {
        if flags.json {
            println!("{}", go_json_indent(&rep));
            return ExitCode::SUCCESS;
        }
        print_plan(&rep);
        if !rep.files.is_empty() {
            let n = rep.files.iter().filter(|f| f.overwrites).count();
            if n > 0 {
                println!(
                    "\nDry run. {n} file(s) above already exist, so --apply needs --force.\nThe originals are backed up first and `krate migrate rollback` restores them."
                );
            } else {
                println!("\nDry run. Re-run with --apply to write these files.");
            }
        }
        return ExitCode::SUCCESS;
    }
    if flags.verify {
        let missing = migrate::unresolved_krate_packages(&rep);
        if !missing.is_empty() {
            eprintln!(
                "{C_RED}Cannot verify:{C_RESET} {} does not resolve from {}, so nothing was written.",
                missing.join(", "),
                rep.root
            );
            eprintln!(
                "  Install the dependencies first (the plan adds them to package.json; npm/pnpm/yarn/bun install), then re-run with --apply --verify."
            );
            eprintln!(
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
            eprintln!("{C_RED}Migration error:{C_RESET} {e}");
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
                eprintln!("{C_RED}Verification error:{C_RESET} {e}");
                return ExitCode::FAILURE;
            }
        };
        if flags.json {
            println!("{}", migrate::applied_json(&rep, &res, Some(&ver)));
            return if ver.ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
        let (out, ok) = migrate::verify::format_migration_verification(&ver);
        print!("{out}");
        if !ok {
            eprintln!(
                "\nVerification failed. Keep the backup or roll back with:\n  krate migrate rollback {}",
                res.backup_dir
            );
            return ExitCode::FAILURE;
        }
    }
    if flags.json {
        println!("{}", migrate::applied_json(&rep, &res, None));
        return ExitCode::SUCCESS;
    }
    println!(
        "migrate: wrote {} file(s) from {}",
        res.written.len(),
        rep.root
    );
    println!("  backup: {}", res.backup_dir);
    if !res.moved.is_empty() {
        println!("  moved aside into the backup: {}", res.moved.join(", "));
    }
    println!("  rollback: krate migrate rollback {}", res.backup_dir);
    if !rep.manual.is_empty() {
        print_manual(&rep);
    }
    ExitCode::SUCCESS
}

fn print_plan(rep: &Report) {
    println!("Next.js migration plan: {}", rep.root);
    if !rep.detected.is_empty() {
        println!("  detected: [{}]", rep.detected.join(" "));
    }
    let pf = rep
        .preflight
        .clone()
        .unwrap_or_else(|| migrate::compute_preflight(rep));
    print!("{}", migrate::format_preflight(&pf));
    if !rep.files.is_empty() {
        println!("\nPlanned files:");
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
        println!("  {marker} {src} -> {}{note}", f.target);
        for r in &f.rewrites {
            println!("      {r}");
        }
    }
    for w in &rep.warnings {
        println!("  warning: {w}");
    }
    for n in &rep.info {
        println!("  info: {n}");
    }
    if !rep.move_aside.is_empty() {
        println!(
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
    println!("\nManual follow-up:");
    for m in &rep.manual {
        let src = if m.source.is_empty() {
            &rep.root
        } else {
            &m.source
        };
        if m.severity == Severity::Advisory {
            println!("  ! {src} (advisory): {}", m.reason);
        } else {
            println!("  ! {src}: {}", m.reason);
        }
        if !m.hint.is_empty() {
            println!("      hint: {}", m.hint);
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
