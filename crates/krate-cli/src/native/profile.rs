//! `krate native profile`: a CPU profile of the Go host for the next release,
//! or with `--memory` what the processes of the app cost.

use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::Duration;

use krate_diag::Diagnostic;
use krate_native::app::{Lookup, Target, effective};
use krate_native::memory;
use krate_native::release::Release;

use super::release::shells;
use crate::cli::{C_BOLD, C_CYAN, C_GREEN, C_RESET, Cli, Project, fail, rel_path, report};

/// The variable that asks for a profile. The Go host writes its own to this
/// path with an ending.
const VAR: &str = "KRATE_CPUPROFILE";
const ENDING: &str = ".gohost";

pub fn run(cli: &Cli) -> ExitCode {
    let idle = match duration(&cli.flags.native.idle) {
        Ok(idle) => idle.unwrap_or(Duration::from_secs(30)),
        Err(why) => return fail("Error", why),
    };
    let mut project = match cli.load() {
        Ok(project) => project,
        Err(code) => return code,
    };
    let _log = project.log("native profile");
    if project.env_mode.is_empty() {
        project.env_mode = "production".into();
    }
    if cli.flags.native.memory {
        measure(cli, &project, idle)
    } else {
        cpu(cli, &project)
    }
}

/// Reads `30s`, `1m30s`, `250ms` or `0`.
fn duration(text: &str) -> Result<Option<Duration>, String> {
    if text.is_empty() {
        return Ok(None);
    }
    let wrong = || format!("--idle needs a duration such as 30s or 1m, got {text:?}");
    let (mut rest, mut seconds) = (text, 0.0);
    if rest == "0" {
        return Ok(Some(Duration::ZERO));
    }
    while !rest.is_empty() {
        let end = rest.find(|c: char| !c.is_ascii_digit() && c != '.');
        let (number, more) = rest.split_at(end.ok_or_else(wrong)?);
        let end = more.find(|c: char| c.is_ascii_digit() || c == '.');
        let (unit, next) = more.split_at(end.unwrap_or(more.len()));
        let unit = match unit {
            "ms" => 0.001,
            "s" => 1.0,
            "m" => 60.0,
            "h" => 3600.0,
            _ => return Err(wrong()),
        };
        seconds += number.parse::<f64>().map_err(|_| wrong())? * unit;
        rest = next;
    }
    Duration::try_from_secs_f64(seconds)
        .map(Some)
        .map_err(|_| wrong())
}

fn measure(cli: &Cli, project: &Project, idle: Duration) -> ExitCode {
    let flags = &cli.flags.native;
    let root = &project.root;
    let out = if flags.out.is_empty() {
        "dist-native"
    } else {
        &*flags.out
    };
    let lookup = Lookup::for_app(&flags.shell, &project.config);
    let options = memory::Options {
        out: krate_diag::paths::native(root.join(out)),
        shell: &|parts| lookup.find_with(&Target::default(), parts),
        idle,
        verbose: cli.flags.verbose,
        log: &|line| krate_diag::outln!("{line}"),
    };
    krate_diag::outln!(
        "{C_BOLD}{C_CYAN}  Measuring the memory of native app {}{C_RESET}",
        root.display()
    );
    match memory::profile(project.builder(), &options) {
        Ok(found) => {
            krate_diag::outln!("\n{}", found.text());
            let path = rel_path(root, &options.out.join("report.json"));
            krate_diag::outln!("{C_BOLD}{C_GREEN}  Memory written to {path}{C_RESET}");
            ExitCode::SUCCESS
        }
        Err(errors) => {
            report(root, &errors);
            ExitCode::FAILURE
        }
    }
}

fn cpu(cli: &Cli, project: &Project) -> ExitCode {
    let flags = &cli.flags.native;
    let root = &project.root;
    let dest = if flags.out.is_empty() {
        effective(&project.config).release.pgo
    } else {
        flags.out.clone()
    };
    let dest = krate_diag::paths::native(root.join(dest));
    krate_diag::outln!(
        "{C_BOLD}{C_CYAN}  Profiling native app {}{C_RESET}",
        root.display()
    );
    let shells = shells(&flags.shell, &project.config);
    let work = root.join(".krate/native/profile");
    let release = Release {
        out: krate_diag::paths::native(&work),
        targets: vec![Target::default()],
        verbose: cli.flags.verbose,
        shell: &|target, parts| shells.find(target, parts),
    };
    let built = {
        let _progress = crate::display::start(project.simple);
        release.build(project.builder())
    };
    let done = match built {
        Ok(done) => done,
        Err(errors) => {
            report(root, &errors);
            return fail("Profile error", "the native release failed");
        }
    };
    let Some(made) = done.made.first().filter(|_| done.app.code.go.is_some()) else {
        return refuse(
            root,
            "the app has no Go host code, which is all that a profile makes faster: the shell and QuickJS are compiled ahead",
            "--memory measures what the app costs; krate native dev --debug-host opens Node, Bun and Deno to a profiler",
        );
    };
    let profile = release.out.join("cpu.pprof");
    let own = release.out.join(format!("cpu.pprof{ENDING}"));
    let _ = std::fs::remove_file(&own);
    let mut command = Command::new(&made.program);
    command.env(VAR, &profile);
    if flags.browser {
        command.arg("--browser");
    }
    krate_diag::outln!(
        "  use the app, then close its window (or press Ctrl-C) to write the profile"
    );
    if let Err(why) = follow(command) {
        return fail(
            "Profile error",
            format!("{}: {why}", made.program.display()),
        );
    }
    let size = match keep(&own, &dest) {
        Ok(Some(size)) => size,
        Ok(None) => {
            return refuse(
                root,
                "the Go host wrote no profile",
                "it is written when the app ends in the usual way: close its window or press Ctrl-C; a killed process writes nothing",
            );
        }
        Err(e) => return fail("Profile error", format!("writing {}: {e}", dest.display())),
    };
    let path = rel_path(root, &dest);
    krate_diag::outln!(
        "\n{C_BOLD}{C_GREEN}  Profile of the Go host saved to {path} ({:.1} KB){C_RESET}",
        size as f64 / 1e3
    );
    krate_diag::outln!("  the next krate native build --release gives it to go build as -pgo");
    ExitCode::SUCCESS
}

fn refuse(root: &Path, why: &str, hint: &str) -> ExitCode {
    let error = Diagnostic::error(why).with_code("KR7214").with_hint(hint);
    report(root, &[error]);
    ExitCode::FAILURE
}

/// Copies the profile when there is something in it.
fn keep(from: &Path, to: &Path) -> std::io::Result<Option<u64>> {
    if std::fs::metadata(from).map_or(0, |m| m.len()) == 0 {
        return Ok(None);
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::copy(from, to).map(Some)
}

/// Runs the app until it ends. Ctrl-C reaches the app from the terminal, and
/// must not end this process before the profile is there.
fn follow(mut command: Command) -> std::io::Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        let mut child = command.spawn()?;
        let mut asked: Option<std::time::Instant> = None;
        while child.try_wait()?.is_none() {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    asked.get_or_insert_with(std::time::Instant::now);
                }
                () = tokio::time::sleep(Duration::from_millis(100)) => {}
            }
            if asked.is_some_and(|at| at.elapsed() > Duration::from_secs(10)) {
                child.kill()?;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        let read = |t| duration(t).expect("a duration");
        assert_eq!(read(""), None);
        assert_eq!(read("0"), Some(Duration::ZERO));
        assert_eq!(read("1m30s"), Some(Duration::from_secs(90)));
        assert_eq!(read("250ms"), Some(Duration::from_millis(250)));
        for wrong in ["30", "s", "-1s", "1 s", "1x"] {
            assert!(duration(wrong).is_err(), "{wrong}");
        }
    }
}
