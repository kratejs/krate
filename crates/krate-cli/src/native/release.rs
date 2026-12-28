//! `krate native build --release`.

use std::process::ExitCode;
use std::time::Instant;

use krate_native::app::shell::Parts;
use krate_native::app::{Build, Lookup, Target};
use krate_native::release::Release;
use krate_native::release::download::Shells;

use super::build::print;
use crate::cli::{
    C_BOLD, C_CYAN, C_GREEN, C_RED, C_RESET, C_YELLOW, Cli, Project, VERSION, rel_path, report,
};
use crate::{notify, versions};

/// Finds shells for all systems.
pub fn shells(asked: &str, config: &krate_config::Config) -> Shells {
    Shells {
        lookup: Lookup::for_app(asked, config),
        registry: versions::registry(),
        version: VERSION.into(),
        cache: notify::cache_dir(),
    }
}

pub fn run(cli: &Cli, project: Project, targets: Vec<Target>) -> ExitCode {
    let flags = &cli.flags.native;
    let root = project.builder().root;
    let shells = shells(&flags.shell, &project.config);
    let release = Release {
        out: Build::new(&root, &flags.out).out,
        targets,
        verbose: cli.flags.verbose,
        shell: &|target: &Target, parts: Parts| shells.find(target, parts),
    };
    krate_diag::outln!(
        "{C_BOLD}{C_CYAN}  Building native release {} -> {}{C_RESET}",
        root.display(),
        rel_path(&root, &release.out)
    );
    let start = Instant::now();
    let built = {
        let _progress = crate::display::start(project.simple);
        release.build(project.builder())
    };
    let done = match built {
        Ok(done) => done,
        Err(errors) => {
            report(&root, &errors);
            krate_diag::errln!("{C_RED}Build error:{C_RESET} the native release failed");
            return ExitCode::FAILURE;
        }
    };
    report(&root, &done.app.warnings);
    for note in &done.notes {
        krate_diag::outln!("  {C_YELLOW}! {note}{C_RESET}");
    }
    print(&root, &done.app, None);
    krate_diag::outln!("");
    for made in &done.made {
        krate_diag::outln!(
            "    {:<14} {}  {:.1} MB",
            format!("{}/{}", made.target.os, made.target.arch),
            rel_path(&root, &made.program),
            made.size as f64 / 1e6
        );
    }
    krate_diag::outln!(
        "\n{C_BOLD}{C_GREEN}  Done! (built in {:.3}s){C_RESET}",
        start.elapsed().as_secs_f64()
    );
    let here = done.made.iter().find(|m| m.target == Target::default());
    if let Some(made) = here {
        krate_diag::outln!("  run it with: {}", rel_path(&root, &made.program));
    }
    ExitCode::SUCCESS
}
