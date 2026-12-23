//! `krate native package [dir]`.

use std::path::Path;
use std::process::ExitCode;

use krate_native::app::{self, Build, Target};
use krate_native::package::{Package, UNIVERSAL, target};

use super::build::is_universal;
use crate::cli::{
    C_BOLD, C_CYAN, C_GREEN, C_RED, C_RESET, C_YELLOW, Cli, Project, rel_path, report,
};

pub fn run(cli: &Cli) -> ExitCode {
    let project = match cli.load() {
        Ok(project) => project,
        Err(code) => return code,
    };
    package(cli, &project)
}

/// Packages the targets of the flags.
pub fn package(cli: &Cli, project: &Project) -> ExitCode {
    let flags = &cli.flags.native;
    let root = project.builder().root;
    let mut targets = Vec::new();
    for text in &flags.targets {
        let Some(target) = target(text) else {
            report(Path::new("."), &[app::unknown_target(text)]);
            return ExitCode::FAILURE;
        };
        targets.push(target);
    }
    if targets.is_empty() {
        let here = Target::default();
        targets.push((here.os, here.arch));
    }
    if is_universal(cli, project) {
        for (os, arch) in &mut targets {
            if os == "darwin" {
                *arch = UNIVERSAL.into();
            }
        }
        targets.dedup();
    }
    let native = app::effective(&project.config);
    let out = Build::new(&root, &flags.out).out;
    for (os, arch) in targets {
        krate_diag::outln!("{C_BOLD}{C_CYAN}  Packaging for {os}/{arch}{C_RESET}");
        let package = Package {
            out: out.clone(),
            os,
            arch,
            formats: flags.formats.clone(),
            base_url: flags.update_base_url.clone(),
            tools: None,
        };
        let done = match package.run(&root, &native) {
            Ok(done) => done,
            Err(errors) => {
                report(&root, &errors);
                krate_diag::errln!("{C_RED}Package error:{C_RESET} packaging failed");
                return ExitCode::FAILURE;
            }
        };
        for a in &done.artifacts {
            let size = std::fs::metadata(&a.path).ok().filter(|m| m.is_file());
            let size = size.map(|m| format!("  {:.1} MB", m.len() as f64 / 1e6));
            let detail = if a.detail.is_empty() {
                String::new()
            } else {
                format!("  ({})", a.detail)
            };
            krate_diag::outln!(
                "    {C_GREEN}+{C_RESET} {:<17} {}{}{detail}",
                a.format,
                rel_path(&root, &a.path),
                size.unwrap_or_default()
            );
        }
        for note in &done.notes {
            krate_diag::outln!("  {C_YELLOW}! {note}{C_RESET}");
        }
    }
    ExitCode::SUCCESS
}
