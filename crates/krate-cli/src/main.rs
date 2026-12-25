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
mod native;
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

/// Set with `OPON_JIT` when this process set that, not the user.
const JIT_OFF: &str = "KRATE_BUILD_JIT_OFF";

/// Whether a command only builds: its scripts are short, and compiling them to
/// machine code costs more than it saves. `krate native dev` and `run` start
/// apps, which inherit what is set here.
fn only_builds(argv: &[String]) -> bool {
    // `krate native` has flags of its own.
    let args = krate_config::cli::parse_flags(argv).map_or_else(|_| argv.to_vec(), |(_, a)| a);
    let mut words = args.iter().map(String::as_str);
    match words.next() {
        Some("build" | "check" | "deploy") => true,
        Some("native") => words.next() == Some("build"),
        _ => false,
    }
}

/// Turns the engine's JIT off for builds, unless the user said what they want,
/// and on again in a server that a build started.
#[allow(unsafe_code)]
fn tune_engine(argv: &[String]) {
    // SAFETY: this is the start of main, before any other thread.
    unsafe {
        if only_builds(argv) {
            if env::var_os("OPON_JIT").is_none() {
                env::set_var("OPON_JIT", "0");
                env::set_var(JIT_OFF, "1");
            }
        } else if env::var_os(JIT_OFF).is_some() {
            env::remove_var("OPON_JIT");
            env::remove_var(JIT_OFF);
        }
    }
}

fn main() -> ExitCode {
    let argv: Vec<String> = env::args().skip(1).collect();
    tune_engine(&argv);
    tune_allocator();
    krate_diag::term::init(argv.iter().any(|a| a == "--simple"));
    let _terminal = Restore;
    on_a_full_stack(|| start(argv))
}

/// Of the first thread's stack musl only counts what was used so far, and the
/// JavaScript engine takes that for all there is. A thread has it from the
/// start.
#[cfg(target_env = "musl")]
fn on_a_full_stack(f: impl FnOnce() -> ExitCode + Send) -> ExitCode {
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .name("krate".into())
            .stack_size(8 << 20)
            .spawn_scoped(s, f)
            .expect("starting a thread")
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

#[cfg(not(target_env = "musl"))]
fn on_a_full_stack(f: impl FnOnce() -> ExitCode) -> ExitCode {
    f()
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
        let code = native::run(argv[1..].to_vec());
        notify::finish();
        return code;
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

#[cfg(test)]
mod tests {
    #[test]
    fn commands_that_only_build() {
        let only = |line: &str| {
            let argv: Vec<String> = line.split(' ').map(str::to_owned).collect();
            super::only_builds(&argv)
        };
        for line in [
            "build",
            "--mode test build .",
            "check",
            "deploy --target node",
            "native build",
        ] {
            assert!(only(line), "{line}");
        }
        for line in [
            "dev",
            "serve",
            "start build",
            "preview",
            "native dev",
            "native run",
            "--help",
        ] {
            assert!(!only(line), "{line}");
        }
    }
}
