//! `krate native <command>`: desktop apps from a project.

use std::process::ExitCode;

use krate_native::{HostModule, Project, lean, placement, target};

use crate::cli::{C_BOLD, C_GREEN, C_RED, C_RESET, C_YELLOW, Cli, report};

const USAGE: &str = "Usage: krate native <command> [dir] [flags]

Build desktop apps from a Krate project (experimental).

Commands:
  check      Check host code placement and native target restrictions
";

/// The commands that only the Go version has so far.
const LATER: [&str; 13] = [
    "init", "dev", "build", "test", "profile", "package", "sign", "notarize", "keygen", "rollout",
    "patch", "doctor", "plugin",
];

/// Takes the arguments after `native`.
pub fn run(argv: Vec<String>) -> ExitCode {
    let cli = match Cli::parse(argv) {
        Ok(cli) => cli,
        Err(message) => {
            krate_diag::err!("{message}");
            return ExitCode::FAILURE;
        }
    };
    match cli.command() {
        "help" | "--help" | "-h" => {
            krate_diag::out!("{USAGE}");
            ExitCode::SUCCESS
        }
        "check" => check(&cli),
        "" => {
            krate_diag::err!("{USAGE}");
            ExitCode::FAILURE
        }
        name if LATER.contains(&name) => {
            krate_diag::errln!(
                "{C_RED}Error:{C_RESET} krate native {name} is not part of this version yet"
            );
            ExitCode::FAILURE
        }
        name => {
            krate_diag::errln!("{C_RED}Unknown native command:{C_RESET} {name}\n");
            krate_diag::err!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn warn(message: &str) {
    krate_diag::outln!("{C_YELLOW}  ! {message}{C_RESET}");
}

fn check(cli: &Cli) -> ExitCode {
    let loaded = match cli.load() {
        Ok(loaded) => loaded,
        Err(code) => return code,
    };
    let root = &loaded.root;
    let project = Project::read(root, &loaded.config);
    let placed = placement::analyze(&project);
    let mut errors = placed.errors.clone();
    errors.extend(target::check(&project));
    errors.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    let warnings = lean::check(&project, &placed);

    if loaded.config.native.is_none() {
        warn("No `native` block in the config; using defaults.");
    }
    placed.warnings.iter().for_each(|w| warn(w));
    report(root, &errors);
    report(root, &warnings);
    if !warnings.is_empty() {
        warn(&format!(
            "{} lean-page warning(s): memory hygiene for the webview (see docs native/memory)",
            warnings.len()
        ));
    }
    summary(&placed.modules);
    if errors.is_empty() {
        krate_diag::outln!("\n{C_BOLD}{C_GREEN}  + Native check passed.{C_RESET}");
        ExitCode::SUCCESS
    } else {
        krate_diag::errln!(
            "\n{C_BOLD}{C_RED}  x Native check failed: {} error(s).{C_RESET}",
            errors.len()
        );
        ExitCode::FAILURE
    }
}

/// Lists the modules with host code and their functions.
fn summary(modules: &[HostModule]) {
    if modules.is_empty() {
        krate_diag::outln!("host modules: none");
        return;
    }
    krate_diag::outln!("host modules: {}", modules.len());
    for m in modules {
        let kind = m.whole.map_or("inline", placement::Source::as_str);
        let names: Vec<&str> = m.funcs.iter().map(|f| &*f.name).collect();
        let list = if names.is_empty() {
            String::new()
        } else {
            format!(": {}", names.join(", "))
        };
        krate_diag::outln!("  {} ({kind}){list}", m.rel);
    }
}
