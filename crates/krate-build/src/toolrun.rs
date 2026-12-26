//! Running a language toolchain (go, cargo) for the API route hosts.

use std::ffi::OsStr;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// What a finished command printed.
pub(crate) struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

pub(crate) enum RunError {
    /// It could not start, or took too long.
    Failed(String),
    /// `cancel` was set.
    Cancelled,
}

/// A program of PATH. Tools of npm are `.cmd` files on Windows.
pub fn program(name: &str) -> Option<PathBuf> {
    program_in(name, &std::env::var_os("PATH")?)
}

/// A program of a list of directories.
pub fn program_in(name: &str, path: &OsStr) -> Option<PathBuf> {
    let endings: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    std::env::split_paths(path)
        .flat_map(|dir| endings.iter().map(move |e| dir.join(format!("{name}{e}"))))
        .find(|p| p.is_file())
}

/// Go's `execx.Timeout`: a duration env var (`0`/`off`/`none` disables).
pub fn timeout(var: &str, def: Duration) -> Option<Duration> {
    let v = std::env::var(var).unwrap_or_default();
    let v = v.trim();
    if v.is_empty() {
        return Some(def);
    }
    if matches!(v.to_ascii_lowercase().as_str(), "0" | "off" | "none") {
        return None;
    }
    let (num, unit) = v.split_at(v.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(v.len()));
    let n: f64 = num.parse().ok().unwrap_or(-1.0);
    let secs = match unit {
        "h" => n * 3600.0,
        "m" => n * 60.0,
        "s" => n,
        "ms" => n / 1000.0,
        _ => -1.0,
    };
    Some(if secs >= 0.0 {
        Duration::from_secs_f64(secs)
    } else {
        def
    })
}

/// Runs `cmd` (called `what` in messages), stopping it after `limit` or
/// once `cancel` is set. A command that can be cancelled gets a process
/// group, so the compilers it started stop with it.
pub(crate) fn run(
    mut cmd: Command,
    what: &str,
    limit: Option<Duration>,
    cancel: Option<&AtomicBool>,
) -> Result<Output, RunError> {
    #[cfg(unix)]
    if cancel.is_some() {
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| RunError::Failed(format!("running {what}: {e}")))?;
    fn collect(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut b);
            }
            String::from_utf8_lossy(&b).into_owned()
        })
    }
    let (out, err) = (collect(child.stdout.take()), collect(child.stderr.take()));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {}
            Err(e) => return Err(RunError::Failed(e.to_string())),
        }
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            kill(&mut child, true);
            return Err(RunError::Cancelled);
        }
        if let Some(l) = limit.filter(|l| start.elapsed() > *l) {
            kill(&mut child, cancel.is_some());
            return Err(RunError::Failed(format!(
                "{what} did not finish within {l:?}"
            )));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Ok(Output {
        ok: status.success(),
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}

fn kill(child: &mut Child, group: bool) {
    #[cfg(unix)]
    if group && let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    #[cfg(windows)]
    if group {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(any(unix, windows)))]
    let _ = group;
    let _ = child.kill();
    let _ = child.wait();
}
