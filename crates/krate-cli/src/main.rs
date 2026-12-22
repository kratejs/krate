//! Krate Rust CLI (`krate-rs` during parallel parity development on `feat/rust`).

mod build;
mod check;
mod cli;
mod configcmd;
mod deploy;
mod dev;
mod display;
mod fix;
mod goinit;
mod help;
mod mcp;
mod migrate;
mod misc;
mod notify;
mod pkgmgr;
mod plugin;
mod proc;
mod selfexe;
mod serve;
mod tree;
mod types;
mod upgrade;
mod versions;

use std::env;
use std::process::ExitCode;

use cli::{C_CYAN, C_RED, C_RESET, Cli, VERSION};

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
    let argv: Vec<String> = env::args().skip(1).collect();
    krate_diag::term::init(argv.iter().any(|a| a == "--simple"));
    let _terminal = Restore;
    start(argv)
}

/// Gives the terminal back its modes when `main` ends, by a panic too.
struct Restore;

impl Drop for Restore {
    fn drop(&mut self) {
        krate_diag::term::restore();
    }
}

fn start(argv: Vec<String>) -> ExitCode {
    selfexe::sweep();
    // `krate native` has flags of its own.
    if argv.first().is_some_and(|c| c == "native") {
        krate_diag::errln!("krate-rs: subcommand `native` is scheduled in a later feat/rust stage");
        return ExitCode::FAILURE;
    }
    let cli = match Cli::parse(argv) {
        Ok(c) => c,
        Err(msg) => {
            krate_diag::err!("{msg}");
            return ExitCode::FAILURE;
        }
    };
    let code = run(&cli);
    notify::finish();
    code
}

fn run(cli: &Cli) -> ExitCode {
    let cmd = cli.command();
    let wants_help = cli.args.iter().skip(1).any(|a| a == "--help" || a == "-h");
    // `krate mcp install` has its own.
    if wants_help
        && !(cmd == "mcp" && cli.dir() == "install")
        && let Some(text) = help::command(cmd)
    {
        krate_diag::out!("{text}");
        return ExitCode::SUCCESS;
    }
    match cmd {
        "" => {
            krate_diag::err!("{}", help::USAGE);
            ExitCode::FAILURE
        }
        "version" | "--version" | "-v" => {
            krate_diag::outln!("krate v{VERSION} (rust)");
            ExitCode::SUCCESS
        }
        "help" | "--help" | "-h" => {
            let topic = cli.args.get(1).and_then(|c| help::command(c));
            krate_diag::out!("{}", topic.unwrap_or(help::USAGE));
            ExitCode::SUCCESS
        }
        "build" => build::run(cli),
        "check" => check::run(cli),
        "fix" => fix::run(cli),
        "deploy" => deploy::run(cli),
        "mcp" => mcp::run(cli),
        "migrate" => migrate::run(cli),
        "types" => types::types(cli),
        "typecheck" => types::typecheck(cli),
        "go:init" => goinit::run(cli),
        "upgrade" => upgrade::run(cli),
        "plugin" => plugin::run(cli),
        "explain" => misc::explain(cli),
        "clean" => misc::clean(cli),
        "info" => misc::info(cli),
        "doctor" => misc::doctor(cli),
        "inspect" => misc::inspect(cli),
        "init" | "create" => misc::init(cmd),
        "dev" => dev::run(cli),
        "config" => configcmd::run(cli),
        "serve" | "preview" | "start" => serve::run(cli),
        other => {
            krate_diag::errln!("{C_RED}Unknown command:{C_RESET} {other}");
            krate_diag::errln!("Run {C_CYAN}krate help{C_RESET} for usage.");
            ExitCode::FAILURE
        }
    }
}
