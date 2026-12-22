//! `krate types [dir]` writes the route and content declarations without a
//! build; `krate typecheck [dir]` writes them and runs the project's tsc.

use std::process::ExitCode;

use krate_tools::typecheck::{self, Error};

use crate::cli::{C_BOLD, C_CYAN, C_GREEN, C_RED, C_RESET, Cli, Project, fail};

/// Writes the declarations; false when something in the project is wrong.
fn generate(project: &Project) -> bool {
    let found = project.builder().generate_types();
    if !found.is_empty() {
        krate_diag::err!("{}", krate_diag::format_diagnostics(&found));
    }
    let errors = found
        .iter()
        .filter(|d| d.severity == krate_diag::Severity::Error)
        .count();
    if errors > 0 {
        krate_diag::errln!(
            "{C_RED}Type error:{C_RESET} {errors} error(s) in the routes or content"
        );
    }
    errors == 0
}

pub fn types(cli: &Cli) -> ExitCode {
    let project = match cli.load() {
        Ok(p) => p,
        Err(code) => return code,
    };
    krate_diag::outln!(
        "{C_BOLD}{C_CYAN}  Generating types for {}{C_RESET}",
        project.root.display()
    );
    if !generate(&project) {
        return ExitCode::FAILURE;
    }
    krate_diag::outln!(
        "{C_BOLD}{C_GREEN}  Types written to {}{C_RESET}",
        project.root.join(".krate").join("types").display()
    );
    ExitCode::SUCCESS
}

pub fn typecheck(cli: &Cli) -> ExitCode {
    let project = match cli.load() {
        Ok(p) => p,
        Err(code) => return code,
    };
    if !generate(&project) {
        return ExitCode::FAILURE;
    }
    match typecheck::run(&project.root) {
        Ok(o) => {
            krate_diag::out!("{}", o.output.text);
            if !o.ok {
                return ExitCode::FAILURE;
            }
            krate_diag::outln!("{C_BOLD}{C_GREEN}  No type errors{C_RESET}");
            ExitCode::SUCCESS
        }
        Err(e @ Error::NotInstalled) => {
            let pm = crate::pkgmgr::detect(&project.root);
            let args = crate::pkgmgr::add_args(pm, &project.root, &["typescript".into()], true);
            fail(
                "Type check error",
                format!("{e}; add it with `{pm} {}`", args.join(" ")),
            )
        }
        Err(e) => fail("Type check error", e),
    }
}
