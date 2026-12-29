//! `krate migrate [nextjs] [dir] [--apply] [--install] [--verify] [--serve-check]
//! [--force] [--no-update-package] [--offline] [--skip-libs] [--diff]
//! [--backup-dir <dir>] [--report <path>] [--json]`,
//! `krate migrate verify [dir] [--backup <dir>] [--serve-check] [--json]`,
//! `krate migrate rollback <backup-dir> | --latest [dir]`, and
//! `krate migrate backups [dir] [--clean] [--json]`.

use std::path::Path;
use std::process::{Command, ExitCode};
use std::sync::Arc;

use krate_serve::{BuiltSite, ServeOptions, Server};
use krate_tools::migrate::{
    self, ApplyOptions, Report, Route, ScanOptions, Severity, go_json_indent,
};

use crate::cli::{C_GREEN, C_RED, C_RESET, Cli, VERSION};

pub fn run(cli: &Cli) -> ExitCode {
    let args = &cli.args;
    if args.len() < 2 {
        if migrate::is_next_project(".") {
            return run_next(cli, ".");
        }
        krate_diag::err!("{}", crate::help::command("migrate").unwrap_or_default());
        return ExitCode::FAILURE;
    }
    match args[1].as_str() {
        "nextjs" => {
            let root = args.get(2).map_or(".", String::as_str);
            run_next(cli, root)
        }
        "verify" => run_verify(cli),
        "backups" => run_backups(cli),
        "rollback" => run_rollback(cli),
        other => {
            if Path::new(other).is_dir() && migrate::is_next_project(other) {
                return run_next(cli, other);
            }
            krate_diag::errln!("{C_RED}Unknown migration:{C_RESET} {other}");
            krate_diag::errln!("Supported: nextjs, verify, backups, rollback");
            ExitCode::FAILURE
        }
    }
}

fn run_rollback(cli: &Cli) -> ExitCode {
    let dir = if cli.flags.latest {
        let root = cli.args.get(2).map_or(".", String::as_str);
        match migrate::latest_backup(root) {
            Ok(b) => b.path,
            Err(e) => {
                krate_diag::errln!("{C_RED}Rollback error:{C_RESET} {e}");
                return ExitCode::FAILURE;
            }
        }
    } else if !cli.flags.backup_dir.is_empty() {
        cli.flags.backup_dir.clone()
    } else {
        let Some(dir) = cli.args.get(2) else {
            krate_diag::errln!(
                "usage: krate migrate rollback <backup-dir>\n       krate migrate rollback --latest [dir]"
            );
            return ExitCode::FAILURE;
        };
        dir.clone()
    };
    if let Err(e) = migrate::rollback(&dir) {
        krate_diag::errln!("{C_RED}Rollback error:{C_RESET} {e}");
        return ExitCode::FAILURE;
    }
    krate_diag::outln!("migrate: rolled back {dir}");
    ExitCode::SUCCESS
}

fn run_backups(cli: &Cli) -> ExitCode {
    let root = cli.args.get(2).map_or(".", String::as_str);
    if cli.flags.clean {
        match migrate::clean_backups(root) {
            Ok(removed) => {
                if cli.flags.json {
                    krate_diag::outln!("{}", go_json_indent(&removed));
                } else if removed.is_empty() {
                    krate_diag::outln!("migrate: no backups to remove");
                } else {
                    krate_diag::outln!("migrate: removed {} backup(s)", removed.len());
                    for p in removed {
                        krate_diag::outln!("  - {p}");
                    }
                }
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                krate_diag::errln!("{C_RED}Backup error:{C_RESET} {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    let backups = match migrate::list_backups(root) {
        Ok(b) => b,
        Err(e) => {
            krate_diag::errln!("{C_RED}Backup error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    if cli.flags.json {
        krate_diag::outln!("{}", go_json_indent(&backups));
        return ExitCode::SUCCESS;
    }
    if backups.is_empty() {
        krate_diag::outln!("No migration backups found.");
        return ExitCode::SUCCESS;
    }
    krate_diag::outln!("Migration backups ({}):", backups.len());
    for b in &backups {
        let moved = if b.moved.is_empty() {
            String::new()
        } else {
            format!(", moved: {}", b.moved.join(", "))
        };
        krate_diag::outln!(
            "  {}  [{}]  {} ({} file(s){moved})",
            b.name,
            b.framework,
            b.created,
            b.file_count
        );
        krate_diag::outln!("    rollback: krate migrate rollback {}", b.path);
    }
    ExitCode::SUCCESS
}

fn run_verify(cli: &Cli) -> ExitCode {
    let root = cli.args.get(2).map_or(".", String::as_str);
    let expected: Vec<Route> = if !cli.flags.backup_dir.is_empty() {
        match migrate::read_backup_routes(&cli.flags.backup_dir) {
            Ok(r) => r,
            Err(e) => {
                krate_diag::errln!("{C_RED}Verification error:{C_RESET} {e}");
                return ExitCode::FAILURE;
            }
        }
    } else if let Ok(latest) = migrate::latest_backup(root) {
        latest.routes
    } else {
        Vec::new()
    };
    let ver = match migrate::verify::verify_migration(root, &expected) {
        Ok(v) => v,
        Err(e) => {
            krate_diag::errln!("{C_RED}Verification error:{C_RESET} {e}");
            return ExitCode::FAILURE;
        }
    };
    let serve = if cli.flags.serve_check && ver.ok() {
        let routes = ver.actual_routes.clone().unwrap_or_default();
        match run_serve_check(root, &routes) {
            Ok(s) => Some(s),
            Err(e) => {
                krate_diag::errln!("{C_RED}Serve check error:{C_RESET} {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    let all_ok = ver.ok() && serve.as_ref().is_none_or(|s| s.ok);
    if cli.flags.json {
        if let Some(s) = &serve {
            let mut val = serde_json::to_value(&ver).unwrap_or(serde_json::Value::Null);
            if let Some(obj) = val.as_object_mut() {
                obj.insert("serveCheck".into(), s.to_json());
            }
            krate_diag::outln!("{}", go_json_indent(&val));
        } else {
            krate_diag::outln!("{}", go_json_indent(&ver));
        }
        return if all_ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    let (out, ok) = migrate::verify::format_migration_verification(&ver);
    krate_diag::out!("{out}");
    if let Some(s) = &serve {
        print_serve_check(s);
    }
    if ok && all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn run_next(cli: &Cli, root: &str) -> ExitCode {
    let flags = &cli.flags;
    let abs = krate_config::paths::abs(root);
    if let Err(e) = krate_config::load::check_explicit_config(&abs, &flags.config_path) {
        krate_diag::errln!("{C_RED}Config error:{C_RESET} {e}");
        return ExitCode::FAILURE;
    }
    let opts = ScanOptions {
        no_update_package: flags.no_update_package,
        krate_version: VERSION.to_string(),
        offline: flags.offline,
        skip_libs: flags.skip_libs,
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
        if flags.diff {
            let diff = migrate::format_plan_diff(&rep);
            if diff.is_empty() {
                krate_diag::outln!("No file diffs.");
            } else {
                krate_diag::out!("{diff}");
            }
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
    if flags.verify && !flags.install {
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
                "  Or pass --apply --install --verify to install dependencies automatically, or run --apply and then `krate migrate verify`."
            );
            return ExitCode::FAILURE;
        }
    }
    let res = match migrate::apply(
        &rep,
        &ApplyOptions {
            force: flags.force,
            backup_dir: flags.backup_dir.clone(),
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
    if flags.install
        && let Err(e) = install_dependencies(&rep.root, flags.json)
    {
        krate_diag::errln!("{C_RED}Install error:{C_RESET} {e}");
        krate_diag::errln!(
            "  The migration was applied. Roll back with:\n  krate migrate rollback {}",
            res.backup_dir
        );
        return ExitCode::FAILURE;
    }
    if flags.verify {
        let ver = match migrate::verify::verify_migration(root, &rep.routes) {
            Ok(v) => v,
            Err(e) => {
                krate_diag::errln!("{C_RED}Verification error:{C_RESET} {e}");
                return ExitCode::FAILURE;
            }
        };
        let serve = if flags.serve_check && ver.ok() {
            let routes = ver.actual_routes.clone().unwrap_or_default();
            match run_serve_check(root, &routes) {
                Ok(s) => Some(s),
                Err(e) => {
                    krate_diag::errln!("{C_RED}Serve check error:{C_RESET} {e}");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            None
        };
        let all_ok = ver.ok() && serve.as_ref().is_none_or(|s| s.ok);
        if flags.json {
            krate_diag::outln!("{}", migrate::applied_json(&rep, &res, Some(&ver)));
            return if all_ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
        let (out, ok) = migrate::verify::format_migration_verification(&ver);
        krate_diag::out!("{out}");
        if let Some(s) = &serve {
            print_serve_check(s);
        }
        if !ok || !all_ok {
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

fn install_dependencies(root: &str, quiet: bool) -> Result<(), String> {
    let (pm, args) = migrate::detect_package_manager(root);
    if !quiet {
        krate_diag::outln!(
            "migrate: installing dependencies with `{pm} {}`...",
            args.join(" ")
        );
    }
    let output = Command::new(pm)
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|e| format!("failed to run `{pm} {}`: {e}", args.join(" ")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let tail: String = stderr
            .lines()
            .rev()
            .take(8)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        return Err(format!(
            "`{pm} {}` exited with {}{}",
            args.join(" "),
            output.status,
            if tail.is_empty() {
                String::new()
            } else {
                format!(":\n{tail}")
            }
        ));
    }
    Ok(())
}

#[derive(Clone, Debug)]
struct ServeRouteCheck {
    route: String,
    status: u16,
    ok: bool,
    error: String,
}

#[derive(Clone, Debug)]
struct ServeCheckResult {
    ok: bool,
    checked: usize,
    skipped: usize,
    routes: Vec<ServeRouteCheck>,
}

impl ServeCheckResult {
    fn to_json(&self) -> serde_json::Value {
        let routes: Vec<serde_json::Value> = self
            .routes
            .iter()
            .map(|r| {
                let mut m = serde_json::Map::new();
                m.insert("route".into(), serde_json::json!(r.route));
                m.insert("status".into(), serde_json::json!(r.status));
                m.insert("ok".into(), serde_json::json!(r.ok));
                if !r.error.is_empty() {
                    m.insert("error".into(), serde_json::json!(r.error));
                }
                serde_json::Value::Object(m)
            })
            .collect();
        serde_json::json!({
            "ok": self.ok,
            "checked": self.checked,
            "skipped": self.skipped,
            "routes": routes,
        })
    }
}

fn is_concrete_route(route: &str) -> bool {
    !route.contains('[') && !route.contains(':') && !route.contains('*')
}

fn run_serve_check(root: &str, routes: &[String]) -> Result<ServeCheckResult, String> {
    let abs = krate_config::paths::abs(root);
    let config = krate_config::load::load_with(&abs, &Default::default())
        .0
        .map_err(|e| format!("load migrated config: {e}"))?;
    let builder = krate_build::Builder::for_project(&abs, config.clone());
    let out = builder.out_dir();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("create runtime: {e}"))?;

    let mut concrete = Vec::new();
    let mut skipped = 0;
    for r in routes {
        if is_concrete_route(r) {
            concrete.push(r.clone());
        } else {
            skipped += 1;
        }
    }
    if concrete.is_empty() {
        return Ok(ServeCheckResult {
            ok: true,
            checked: 0,
            skipped,
            routes: Vec::new(),
        });
    }

    let root_path = std::path::PathBuf::from(&abs);
    rt.block_on(async move {
        let site = Arc::new(BuiltSite::open(&out)?);
        let hooks = krate_dev::plugin_serve_hooks(&root_path, &config)?;
        let server = Server::bind(
            ServeOptions {
                root: root_path,
                config,
                host: "127.0.0.1".into(),
                port: 0,
                log_requests: false,
                dev: false,
                hooks,
                image_renderer: None,
                env_mode: None,
            },
            site,
        )
        .await?;
        let addr = server.local_addr();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let handle = tokio::spawn(async move {
            let _ = server
                .run(async move {
                    let _ = rx.await;
                })
                .await;
        });

        let mut results = Vec::with_capacity(concrete.len());
        for route in concrete {
            match http_get_status(addr, &route).await {
                Ok(status) => {
                    let ok = (200..400).contains(&status);
                    results.push(ServeRouteCheck {
                        route,
                        status,
                        ok,
                        error: if ok {
                            String::new()
                        } else {
                            format!("HTTP {status}")
                        },
                    });
                }
                Err(error) => {
                    results.push(ServeRouteCheck {
                        route,
                        status: 0,
                        ok: false,
                        error,
                    });
                }
            }
        }
        let _ = tx.send(());
        let _ = handle.await;
        let all_ok = results.iter().all(|r| r.ok);
        Ok(ServeCheckResult {
            ok: all_ok,
            checked: results.len(),
            skipped,
            routes: results,
        })
    })
}

async fn http_get_status(addr: std::net::SocketAddr, path: &str) -> Result<u16, String> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut stream = tokio::net::TcpStream::connect(addr)
        .await
        .map_err(|e| e.to_string())?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader
        .read_line(&mut status_line)
        .await
        .map_err(|e| e.to_string())?;
    let code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("invalid HTTP response: {}", status_line.trim()))?;
    Ok(code)
}

fn print_serve_check(s: &ServeCheckResult) {
    if s.ok {
        krate_diag::outln!(
            "  {C_GREEN}serve check:{C_RESET} {} route(s) responded OK{}",
            s.checked,
            if s.skipped > 0 {
                format!(" ({} dynamic skipped)", s.skipped)
            } else {
                String::new()
            }
        );
    } else {
        krate_diag::outln!("  {C_RED}serve check failed:{C_RESET}");
        for r in s.routes.iter().filter(|r| !r.ok) {
            krate_diag::outln!("    - {}: {}", r.route, r.error);
        }
    }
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
    let enriched = migrate::enrich_manual_items(rep);
    krate_diag::outln!("\nManual follow-up:");
    for m in &enriched {
        let src = if m.source.is_empty() {
            rep.root.clone()
        } else if let Some(line) = m.line {
            format!("{}:{line}", m.source)
        } else {
            m.source.clone()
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
