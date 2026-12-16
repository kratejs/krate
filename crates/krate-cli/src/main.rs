//! Krate Rust CLI (`krate-rs` during parallel parity development on `feat/rust`).

mod configcmd;

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use krate_build::Builder;

const VERSION: &str = env!("CARGO_PKG_VERSION");

const COMMANDS: &[&str] = &[
    "build",
    "dev",
    "serve",
    "preview",
    "start",
    "types",
    "typecheck",
    "check",
    "fix",
    "migrate",
    "inspect",
    "deploy",
    "clean",
    "doctor",
    "explain",
    "info",
    "upgrade",
    "config",
    "plugin",
    "native",
    "init",
    "create",
    "mcp",
    "version",
    "help",
];

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        print_help();
        return ExitCode::SUCCESS;
    };

    match cmd {
        "version" | "--version" | "-v" => {
            println!("krate {VERSION} (rust)");
            ExitCode::SUCCESS
        }
        "help" | "--help" | "-h" => {
            print_help();
            ExitCode::SUCCESS
        }
        "build" => {
            let dir = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            let dir = dir.canonicalize().unwrap_or(dir);
            let root = dir.to_string_lossy().into_owned();
            let opts = krate_config::LoadOptions {
                command: "build".into(),
                mode: "production".into(),
                ..Default::default()
            };
            let (cfg, warnings) = krate_config::load_with(&root, &opts);
            for w in warnings {
                eprintln!("{w}");
            }
            let cfg = match cfg {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            };
            let start = std::time::Instant::now();
            match Builder::for_project(&dir, cfg).build_app() {
                Ok(out) => {
                    for d in &out.diagnostics {
                        eprintln!("{d}");
                    }
                    for p in &out.pages {
                        let islands: Vec<String> = p
                            .islands
                            .iter()
                            .map(|(t, n)| format!("{n} {}", t.as_str()))
                            .collect();
                        println!(
                            "  {} -> {}{}",
                            p.route,
                            p.html_file,
                            if islands.is_empty() {
                                String::new()
                            } else {
                                format!(" (islands: {})", islands.join(", "))
                            }
                        );
                    }
                    if env::var("KRATE_BUNDLE_REPORT").is_ok_and(|v| !v.is_empty()) {
                        let bundles = std::iter::once(("krate", &out.client))
                            .chain(out.islands.iter().map(|(t, b)| (t.as_str(), b)));
                        for (name, b) in bundles {
                            for f in &b.files {
                                println!("  [{name}] {} {} bytes", f.path, f.contents.len());
                                for m in &f.modules {
                                    println!("      {m}");
                                }
                            }
                        }
                        for (stage, t) in &out.timings {
                            println!("  {stage}: {t:.1?}");
                        }
                    }
                    println!(
                        "Built {} page(s) in {:.0?}",
                        out.pages.len(),
                        start.elapsed()
                    );
                    ExitCode::SUCCESS
                }
                Err(diags) => {
                    for d in diags {
                        eprintln!("{d}");
                    }
                    ExitCode::FAILURE
                }
            }
        }
        "config" => configcmd::run(&args),
        other if COMMANDS.contains(&other) => {
            eprintln!("krate-rs: subcommand `{other}` is scheduled in a later feat/rust stage");
            ExitCode::FAILURE
        }
        other => {
            eprintln!("krate-rs: unknown command `{other}` (run `krate-rs help`)");
            ExitCode::FAILURE
        }
    }
}

fn print_help() {
    println!("krate {VERSION} (rust workspace scaffold)");
    println!("Usage: krate-rs <command> [options]");
    println!("Commands: {}", COMMANDS.join(", "));
}
