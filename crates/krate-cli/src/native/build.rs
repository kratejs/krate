//! `krate native build [dir]`.

use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use krate_native::app::{self, App, Build, Lookup, Target, shell};
use krate_native::package;
use krate_native::release::Made;
use krate_native::release::report::Report;

use crate::cli::{
    C_BOLD, C_CYAN, C_GREEN, C_RED, C_RESET, C_YELLOW, Cli, Project, fail, rel_path, report,
};

pub fn run(cli: &Cli) -> ExitCode {
    let flags = &cli.flags.native;
    let mut targets = match targets(&flags.targets) {
        Ok(targets) => targets,
        Err(code) => return code,
    };
    let mut project = match cli.load() {
        Ok(project) => project,
        Err(code) => return code,
    };
    if flags.release && is_universal(cli, &project) {
        both_processors(cli, &mut targets);
    }
    let _log = project.log("native build");
    if project.env_mode.is_empty() {
        project.env_mode = "production".into();
    }
    let root = project.builder().root;
    // `never` keeps the shell and the app apart, in a release too.
    let one_file = flags.release
        && project
            .config
            .effective_native()
            .is_none_or(|n| n.release.compile != "never");
    if one_file || flags.layout == "executable" {
        return super::release::run(cli, project, targets);
    }
    if targets.len() > 1 {
        return fail(
            "Error",
            "a build of the shell with the app beside it is for one target; use --release for several",
        );
    }
    let options = Build {
        target: targets.into_iter().next().unwrap_or_default(),
        verbose: cli.flags.verbose,
        ..Build::new(&root, &flags.out)
    };
    // A path that somebody gave is wrong before a long build and not after it.
    let shell = Lookup::for_app(&flags.shell, &project.config).find(&options.target);
    if let (Err(why), false) = (&shell, flags.shell.is_empty() || flags.shell == "auto") {
        return fail("Error", why);
    }
    krate_diag::outln!(
        "{C_BOLD}{C_CYAN}  Building native app {} -> {}{C_RESET}",
        root.display(),
        rel_path(&root, &options.out)
    );
    let start = Instant::now();
    let built = {
        let _progress = crate::display::start(project.simple);
        app::build(project.builder(), &options)
    };
    let app = match built {
        Ok(app) => app,
        Err(errors) => {
            report(&root, &errors);
            krate_diag::errln!("{C_RED}Build error:{C_RESET} the native build failed");
            return ExitCode::FAILURE;
        }
    };
    report(&root, &app.warnings);
    let program = match shell {
        Ok(shell) => match shell::distribute(
            &options.out,
            &app.dir,
            &shell,
            &app.manifest.product_name,
            &options.target,
        ) {
            Ok(path) => Ok(path),
            Err(e) => return fail("Build error", format!("assembling the distributable: {e}")),
        },
        Err(why) => Err(why),
    };
    print(&root, &app, program.as_deref().ok());
    if flags.release {
        let made = program.as_ref().ok().map(|program| Made {
            target: options.target.clone(),
            program: program.clone(),
            size: std::fs::metadata(program).map_or(0, |m| m.len()),
        });
        let native = app::effective(&project.config);
        let made: Vec<Made> = made.into_iter().collect();
        let report = Report::of_directory(&root, &options.out, &app, &native, &made);
        if let Err(errors) = report.write(&options.out) {
            crate::cli::report(&root, &errors);
            return ExitCode::FAILURE;
        }
    }
    krate_diag::outln!(
        "\n{C_BOLD}{C_GREEN}  Done! (built in {:.3}s){C_RESET}",
        start.elapsed().as_secs_f64()
    );
    match program {
        Ok(program) => {
            if options.target == Target::default() {
                super::launch(&program, None);
            }
        }
        Err(why) => {
            krate_diag::outln!("  {C_YELLOW}! {why}{C_RESET}");
            let name = if app.manifest.renderer == "native" {
                "krate-shell-native"
            } else {
                "krate-shell"
            };
            if options.target == Target::default() {
                super::launch(&app.dir, Some(name));
            }
        }
    }
    ExitCode::SUCCESS
}

/// Whether apps for macOS run on both processors.
pub fn is_universal(cli: &Cli, project: &Project) -> bool {
    let native = app::effective(&project.config);
    cli.flags.native.universal || native.bundle.macos.universal
}

/// An app for both processors is made of the builds for each.
fn both_processors(cli: &Cli, targets: &mut Vec<Target>) {
    for os in ["darwin", "windows"] {
        let asked = os == "darwin" || cli.flags.native.universal;
        if asked && targets.iter().any(|t| t.os == os) {
            for arch in ["arm64", "amd64"] {
                let target = Target::parse(&format!("{os}/{arch}"));
                targets.extend(target.filter(|t| !targets.contains(t)));
            }
        }
    }
}

/// What to build for a target of a package.
fn parts(text: &str) -> Vec<Target> {
    if let Some(target) = Target::parse(text) {
        return vec![target];
    }
    let Some((os, arch, _)) = package::target(text) else {
        return Vec::new();
    };
    let one = |arch: &str| Target::parse(&format!("{os}/{arch}"));
    if arch == package::UNIVERSAL {
        [one("arm64"), one("amd64")].into_iter().flatten().collect()
    } else {
        one(&arch).into_iter().collect()
    }
}

/// The targets of the flags, each once, or this machine.
pub fn targets(asked: &[String]) -> Result<Vec<Target>, ExitCode> {
    let mut targets = Vec::new();
    for text in asked {
        let parts = parts(text);
        if parts.is_empty() {
            report(Path::new("."), &[app::unknown_target(text)]);
            return Err(ExitCode::FAILURE);
        }
        for target in parts {
            if !targets.contains(&target) {
                targets.push(target);
            }
        }
    }
    if targets.is_empty() {
        targets.push(Target::default());
    }
    Ok(targets)
}

/// What the app consists of.
pub fn print(root: &Path, app: &App, program: Option<&Path>) {
    for note in &app.notes {
        krate_diag::outln!("  {C_YELLOW}! {note}{C_RESET}");
    }
    let m = &app.manifest;
    krate_diag::outln!(
        "\n  {C_GREEN}+{C_RESET} {} {} ({})",
        m.product_name,
        m.version,
        m.app_id
    );
    let line = |name: &str, text: &str| krate_diag::outln!("    {name:<12} {text}");
    // A release has it inside its program.
    if !app.dir.starts_with(krate_native::Code::dir_of(root)) {
        line("app", &rel_path(root, &app.dir));
    }
    let permissions = m.permissions.join(", ");
    line(
        "permissions",
        if permissions.is_empty() {
            "none"
        } else {
            &permissions
        },
    );
    if let Some(host) = &m.host_js {
        line("host js", &host.bundle);
    }
    let served = |[funcs, streams, signals]: [&Vec<String>; 3]| {
        format!(
            "({} funcs, {} streams, {} signals)",
            funcs.len(),
            streams.len(),
            signals.len()
        )
    };
    for c in &m.host_children {
        let served = served([&c.funcs, &c.streams, &c.signals]);
        line(
            &format!("{} host", c.runtime),
            &format!("{} {served}", c.entry),
        );
    }
    if let Some(go) = &m.go_host {
        let served = served([&go.funcs, &go.streams, &go.signals]);
        line("go host", &format!("{} {served}", go.binary));
    }
    if let Some(rust) = &m.rust_host {
        let served = served([&rust.funcs, &rust.streams, &rust.signals]);
        line("rust host", &format!("{} {served}", rust.binary));
    }
    if !m.workers.is_empty() {
        let names: Vec<&str> = m.workers.iter().map(|w| &*w.name).collect();
        line("workers", &names.join(", "));
    }
    if !m.fallbacks.is_empty() {
        line("dynamic", &format!("{} route(s)", m.fallbacks.len()));
    }
    if let Some(dir) = program.and_then(Path::parent) {
        line("to give away", &rel_path(root, dir));
    }
}
