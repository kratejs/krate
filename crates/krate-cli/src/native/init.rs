//! `krate native init [dir]`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use krate_native::go::NATIVE_MODULE;
use krate_native::scaffold;

use crate::cli::{C_BOLD, C_GREEN, C_RESET, Cli, VERSION, report};

pub fn run(cli: &Cli) -> ExitCode {
    let dir = PathBuf::from(krate_config::paths::abs(cli.dir()));
    let options = scaffold::Options {
        go: cli.flags.native.go,
        rust: cli.flags.native.rust,
        version: VERSION,
        native: checkout(&dir),
    };
    let files = match scaffold::init(&dir, &options) {
        Ok(files) => files,
        Err(e) => {
            report(&dir, &[*e]);
            return ExitCode::FAILURE;
        }
    };
    krate_diag::outln!(
        "{C_BOLD}{C_GREEN}  Created a native app in {}{C_RESET}",
        cli.dir()
    );
    for file in files {
        krate_diag::outln!("    {file}");
    }
    krate_diag::outln!("\n  next:");
    if cli.dir() != "." {
        if cfg!(windows) {
            krate_diag::outln!(
                "    Set-Location -LiteralPath {}",
                super::shell_path(cli.dir())
            );
        } else {
            krate_diag::outln!("    cd {}", super::shell_path(cli.dir()));
        }
    }
    krate_diag::outln!("    npm install");
    if options.go && options.native.is_none() {
        krate_diag::outln!("    go get {NATIVE_MODULE}");
    }
    krate_diag::outln!("    npm run build");
    ExitCode::SUCCESS
}

/// The way from a directory in a checkout of Krate to its Go package for host
/// code, which is not published from there.
fn checkout(dir: &Path) -> Option<String> {
    let line = format!("module {NATIVE_MODULE}");
    let mut up = String::new();
    for above in dir.ancestors() {
        let native = above.join("packages/native");
        let text = std::fs::read_to_string(native.join("go.mod"));
        if text.is_ok_and(|t| t.lines().any(|l| l.trim() == line)) {
            return Some(format!("{up}packages/native"));
        }
        up.push_str("../");
    }
    None
}
