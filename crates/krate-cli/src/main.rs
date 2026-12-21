//! Krate Rust CLI (`krate-rs` during parallel parity development on `feat/rust`).

mod build;
mod check;
mod configcmd;
mod deploy;
mod dev;
mod fix;
mod mcp;
mod migrate;
mod misc;
mod serve;

use std::env;
use std::process::ExitCode;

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

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[allow(unsafe_code)]
fn tune_allocator() {
    // Cap glibc malloc arenas so multi-threaded dev builds (Rayon + Tokio +
    // Rolldown IO) do not accumulate gigabytes of fragmented per-thread arenas.
    const M_ARENA_MAX: i32 = -8;
    unsafe extern "C" {
        fn mallopt(param: i32, value: i32) -> i32;
    }
    unsafe {
        mallopt(M_ARENA_MAX, 4);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn tune_allocator() {}

/// Gives the free pages of every glibc arena back to the OS: glibc itself
/// only shrinks the top of an arena.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[allow(unsafe_code)]
fn trim_heap() {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    // SAFETY: malloc_trim takes no pointers and is thread safe.
    unsafe {
        malloc_trim(0);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn trim_heap() {}

fn main() -> ExitCode {
    tune_allocator();
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        print_help();
        return ExitCode::SUCCESS;
    };

    if args.iter().skip(1).any(|a| a == "--help" || a == "-h")
        && let Some(text) = misc::help(cmd)
    {
        print!("{text}");
        return ExitCode::SUCCESS;
    }
    match cmd {
        "version" | "--version" | "-v" => {
            println!("krate {VERSION} (rust)");
            ExitCode::SUCCESS
        }
        "help" | "--help" | "-h" => {
            print_help();
            ExitCode::SUCCESS
        }
        "build" => build::run(&args),
        "check" => check::run(&args),
        "fix" => fix::run(&args),
        "deploy" => deploy::run(&args),
        "mcp" => mcp::run(&args),
        "migrate" => migrate::run(&args),
        "explain" => misc::explain(&args),
        "clean" => misc::clean(&args),
        "info" => misc::info(&args),
        "doctor" => misc::doctor(&args),
        "inspect" => misc::inspect(&args),
        "init" | "create" => misc::init(cmd),
        "dev" => dev::run(&args),
        "config" => configcmd::run(&args),
        "serve" | "preview" | "start" => serve::run(&args),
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
