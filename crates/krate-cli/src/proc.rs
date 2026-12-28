//! Running tools found on PATH: package managers and version checks.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::time::{Duration, Instant};

/// The file a tool's name runs. npm-style tools are `.cmd` files on Windows,
/// which `Command` runs (and quotes for) only when named in full.
pub fn find(name: &str) -> Option<PathBuf> {
    find_in(name, &std::env::var_os("PATH")?)
}

fn find_in(name: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) {
        ["exe", "cmd", "bat"].map(|e| format!("{name}.{e}")).into()
    } else {
        vec![name.to_owned()]
    };
    std::env::split_paths(path)
        .filter(|d| d.is_absolute())
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|p| runnable(p))
}

fn runnable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    p.is_file()
}

/// A command for a tool, or the message that it is missing.
pub fn command(name: &str) -> Result<Command, String> {
    find(name)
        .map(Command::new)
        .ok_or_else(|| format!("{name} was not found on PATH"))
}

/// The first line a tool prints for `arg`, or "" when it is missing or fails.
pub fn version(name: &str, arg: &str) -> String {
    command(name)
        .ok()
        .and_then(|mut c| c.arg(arg).stdin(std::process::Stdio::null()).output().ok())
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .map(|l| l.trim().to_owned())
        })
        .unwrap_or_default()
}

/// Runs a tool on this terminal, ending it after `limit`.
pub fn run(
    dir: &Path,
    name: &str,
    args: &[String],
    limit: Option<Duration>,
) -> Result<ExitStatus, String> {
    let mut child = command(name)?
        .args(args)
        .current_dir(dir)
        .spawn()
        .map_err(|e| format!("starting {name}: {e}"))?;
    let Some(limit) = limit else {
        return child.wait().map_err(|e| e.to_string());
    };
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Ok(status);
        }
        if start.elapsed() > limit {
            // A .cmd file leaves the real process running when it is ended.
            if cfg!(windows) {
                let _ = Command::new("taskkill")
                    .args(["/T", "/F", "/PID", &child.id().to_string()])
                    .output();
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{name} did not finish within {limit:?}"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_are_found_by_their_file() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a dir"), t.path().join("b"));
        for d in [&a, &b] {
            std::fs::create_dir_all(d).unwrap();
        }
        let file = if cfg!(windows) { "tool.cmd" } else { "tool" };
        // A file that cannot run (npm's shell script on Windows) is passed by.
        std::fs::write(a.join("tool"), "").unwrap();
        std::fs::write(b.join(file), "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(b.join(file), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = std::env::join_paths([&a, &b]).unwrap();
        assert_eq!(find_in("tool", &path), Some(b.join(file)));
        assert_eq!(find_in("missing", &path), None);
    }
}
