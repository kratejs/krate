//! Krate Rust CLI (`krate-rs` during parallel parity development on `feat/rust`).

mod configcmd;

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use krate_build::Builder;
use krate_config::Config;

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
            let builder = Builder::new(Config::default_for(dir));
            match builder.build_all() {
                Ok(summary) => {
                    println!(
                        "Built {} page(s) ({} hit / {} miss)",
                        summary.pages_built, summary.cache_hits, summary.cache_misses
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
