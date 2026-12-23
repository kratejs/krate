//! Reports of crashes, one JSON file each, in the directory of the app's logs.
//!
//! The Go host children write into the same directory: their runtime leaves
//! `pending-<pid>.log` when it dies, and so does this process for a signal.
//! Whoever lists the reports next turns the logs of dead processes into
//! reports. Nothing is sent anywhere.

use std::backtrace::Backtrace;
use std::fs::File;
use std::io;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use krate_native_platform::{fatal, system_info};
use serde::{Deserialize, Serialize};

use crate::scheme::panic::{describe, is_guarded};
use crate::sdk::dirs::AppInfo;

/// Tells children where the directory is.
pub const DIR_ENV: &str = "KRATE_CRASH_DIR";
/// Older ones are deleted.
const KEPT: usize = 50;
const MAX_STACK: usize = 64 << 10;

/// The fields and names are those of Go's `crashreport.Report`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Report {
    pub id: String,
    /// `panic`, `fatal` or `webview`.
    pub kind: String,
    /// RFC 3339.
    pub time: String,
    pub reason: String,
    pub app_id: String,
    pub app_version: String,
    pub os: String,
    pub arch: String,
    pub os_version: String,
    /// Of a Go host child that wrote the report itself.
    pub go_version: String,
    pub shell_version: String,
    /// `shell`, `host` or `webview`.
    pub process: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub window: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub view: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub stack: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub id: String,
    pub kind: String,
    pub time: String,
    pub reason: String,
}

pub struct Reports {
    dir: PathBuf,
    app: AppInfo,
    /// One at a time turns logs into reports.
    collecting: Mutex<()>,
}

/// Seconds since 1970 as `2026-12-22T10:00:00Z`.
fn rfc3339(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Years that begin in March have the leap day at their end.
    let days = days + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day_of_month = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    format!(
        "{:04}-{month:02}-{day_of_month:02}T{:02}:{:02}:{:02}Z",
        year + era * 400 + next,
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

fn base36(mut n: u128) -> String {
    let mut digits = Vec::new();
    loop {
        digits.push(char::from_digit((n % 36) as u32, 36).unwrap_or('0'));
        n /= 36;
        if n == 0 {
            return digits.iter().rev().collect();
        }
    }
}

/// An id is part of a path, and pages choose it.
fn is_id(id: &str) -> bool {
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    id.strip_prefix("crash-")
        .is_some_and(|rest| !rest.is_empty() && rest.chars().all(allowed))
}

/// The kind and the reason in what a dying process printed.
fn parse(log: &str) -> Option<(&'static str, &str)> {
    let log = log.trim();
    let first = log.lines().next()?;
    let known = log.lines().find_map(|line| {
        [("panic", "panic: "), ("fatal", "fatal error: ")]
            .into_iter()
            .find_map(|(kind, start)| Some((kind, line.strip_prefix(start)?)))
    });
    Some(known.unwrap_or(("fatal", first)))
}

#[cfg(unix)]
fn is_alive(pid: u32) -> bool {
    let pid = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw);
    // Only a process that is gone gives this answer.
    pid.is_some_and(|p| rustix::process::test_kill_process(p) != Err(rustix::io::Errno::SRCH))
}

#[cfg(windows)]
fn is_alive(pid: u32) -> bool {
    krate_native_platform::is_running(pid)
}

impl Reports {
    pub fn new(dir: PathBuf, app: &AppInfo) -> Self {
        Self {
            dir,
            app: app.clone(),
            collecting: Mutex::default(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn make_dir(&self) -> io::Result<()> {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&self.dir)
    }

    /// Keeps a report with the kind, reason and so on given, and returns its
    /// id.
    pub fn write(&self, mut r: Report, at: SystemTime) -> io::Result<Summary> {
        static LAST: AtomicU32 = AtomicU32::new(0);
        let at = at.duration_since(UNIX_EPOCH).unwrap_or_default();
        let number = LAST.fetch_add(1, Ordering::Relaxed) + 1;
        r.id = format!(
            "crash-{}-{}-{number}",
            base36(at.as_millis()),
            std::process::id()
        );
        r.time = rfc3339(at.as_secs());
        let system = system_info();
        (r.os, r.arch) = (system.os.into(), system.arch.into());
        r.os_version = system.version;
        r.app_id.clone_from(&self.app.id);
        r.app_version.clone_from(&self.app.version);
        r.shell_version = concat!(env!("CARGO_PKG_VERSION"), " (rust)").into();
        if r.stack.len() > MAX_STACK {
            r.stack.truncate(r.stack.floor_char_boundary(MAX_STACK));
            r.stack.push_str("\n... (truncated)\n");
        }
        self.make_dir()?;
        let json = serde_json::to_vec_pretty(&r)?;
        // Readable for the user alone, as temporary files are.
        let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
        io::Write::write_all(&mut file, &json)?;
        file.persist(self.file(&r.id)).map_err(|e| e.error)?;
        for old in self.stored().into_iter().skip(KEPT) {
            let _ = std::fs::remove_file(self.file(&old.id));
        }
        Ok(Summary {
            id: r.id,
            kind: r.kind,
            time: r.time,
            reason: r.reason,
        })
    }

    fn file(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn names(&self) -> Vec<String> {
        let entries = std::fs::read_dir(&self.dir).into_iter().flatten().flatten();
        entries
            .filter_map(|e| e.file_name().into_string().ok())
            .collect()
    }

    fn stored(&self) -> Vec<Summary> {
        let ids = self.names().into_iter().filter_map(|name| {
            let id = name.strip_suffix(".json")?;
            is_id(id).then(|| id.to_owned())
        });
        let mut all: Vec<Summary> = ids
            .filter_map(|id| {
                let r = self.read(&id).ok().flatten()?;
                Some(Summary {
                    id,
                    kind: r.kind,
                    time: r.time,
                    reason: r.reason,
                })
            })
            .collect();
        all.sort_by(|a, b| (&b.time, &b.id).cmp(&(&a.time, &a.id)));
        all
    }

    /// The newest first, and which of them are new because their process was
    /// found dead.
    pub fn list(&self) -> (Vec<Summary>, Vec<Summary>) {
        let new = self.collect();
        (self.stored(), new)
    }

    /// `None` when there is no such report.
    pub fn read(&self, id: &str) -> io::Result<Option<Report>> {
        if !is_id(id) {
            return Ok(None);
        }
        match std::fs::read(self.file(id)) {
            Ok(json) => Ok(Some(serde_json::from_slice(&json)?)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Whether the id can be one; a report that is gone is fine.
    pub fn delete(&self, id: &str) -> io::Result<bool> {
        if !is_id(id) {
            return Ok(false);
        }
        match std::fs::remove_file(self.file(id)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(true),
        }
    }

    /// Turns the logs of processes that are gone into reports.
    pub fn collect(&self) -> Vec<Summary> {
        self.collect_of(is_alive)
    }

    fn collect_of(&self, is_alive: impl Fn(u32) -> bool) -> Vec<Summary> {
        let _one = self
            .collecting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut new = Vec::new();
        for name in self.names() {
            let pid = name
                .strip_prefix("pending-")
                .and_then(|n| n.strip_suffix(".log"))
                .and_then(|n| n.parse().ok());
            if pid.is_none_or(|pid| pid == std::process::id() || is_alive(pid)) {
                continue;
            }
            let path = self.dir.join(name);
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let log = String::from_utf8_lossy(&bytes);
            if let Some((kind, reason)) = parse(&log) {
                let written = std::fs::metadata(&path).and_then(|m| m.modified());
                let report = Report {
                    kind: kind.into(),
                    reason: reason.into(),
                    // Only Go has these.
                    process: if log.contains("goroutine ") {
                        "host"
                    } else {
                        "shell"
                    }
                    .into(),
                    stack: log.trim().into(),
                    ..Report::default()
                };
                match self.write(report, written.unwrap_or_else(|_| SystemTime::now())) {
                    Ok(summary) => new.push(summary),
                    // The log stays for the next try.
                    Err(_) => continue,
                }
            }
            let _ = std::fs::remove_file(path);
        }
        new
    }

    /// Lets this process leave a report when it dies. The guard is for a
    /// process that ends as it should.
    pub fn watch_process(&self) -> io::Result<PendingLog> {
        self.make_dir()?;
        let path = self.dir.join(format!("pending-{}.log", std::process::id()));
        fatal::note_in(File::create(&path)?);
        Ok(PendingLog(path))
    }
}

/// Takes the empty log away.
pub struct PendingLog(PathBuf);

impl Drop for PendingLog {
    fn drop(&mut self) {
        // A signal may be what ends the process while this runs.
        if std::fs::metadata(&self.0).is_ok_and(|m| m.len() == 0) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

/// Runs the app. A panic that ends it leaves a report with its stack.
pub fn guard<T>(reports: &Reports, run: impl FnOnce() -> T) -> T {
    let last: Arc<Mutex<String>> = Arc::default();
    let (stack, main) = (last.clone(), std::thread::current().id());
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().id() == main && !is_guarded() {
            let trace = Backtrace::force_capture();
            *stack.lock().unwrap_or_else(PoisonError::into_inner) = format!("{info}\n{trace}");
        }
        previous(info);
    }));
    std::panic::catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|panic| {
        let report = Report {
            kind: "panic".into(),
            reason: describe(panic.as_ref()),
            process: "shell".into(),
            stack: std::mem::take(&mut last.lock().unwrap_or_else(PoisonError::into_inner)),
            ..Report::default()
        };
        // It is on stderr in any case.
        let _ = reports.write(report, SystemTime::now());
        std::panic::resume_unwind(panic)
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn reports(dir: &Path) -> Reports {
        let app = AppInfo {
            id: "a.b".into(),
            name: "App".into(),
            version: "1.2.3".into(),
        };
        Reports::new(dir.join("crashes"), &app)
    }

    fn report(reason: &str) -> Report {
        Report {
            kind: "webview".into(),
            reason: reason.into(),
            process: "webview".into(),
            ..Report::default()
        }
    }

    #[test]
    fn a_report_is_a_file() {
        let dir = tempfile::tempdir().expect("a directory");
        let r = reports(dir.path());
        assert_eq!(r.list(), (vec![], vec![]), "without a directory");
        let at = UNIX_EPOCH + Duration::from_secs(1_798_000_000);
        let first = r.write(report("crashed"), at).expect("written");
        assert_eq!(first.time, "2026-12-23T04:26:40Z");
        let mut long = report("killed");
        long.stack = "\u{e9}".repeat(MAX_STACK);
        let second = r.write(long, at + Duration::from_secs(1)).expect("written");
        assert_eq!(r.list().0, [second.clone(), first.clone()]);

        let read = r.read(&second.id).expect("read").expect("there");
        assert_eq!(
            (read.app_id.as_str(), read.app_version.as_str()),
            ("a.b", "1.2.3")
        );
        assert!(read.stack.ends_with("(truncated)\n") && read.stack.len() < MAX_STACK + 30);
        let json = std::fs::read_to_string(r.file(&first.id)).expect("a file");
        assert!(!json.contains("\"stack\""), "{json}");

        for bad in ["crash-../x", "../crash-1", "crash-", "crash-A", ""] {
            assert_eq!(r.read(bad).expect("no error"), None, "{bad}");
            assert!(!r.delete(bad).expect("no error"), "{bad}");
        }
        assert!(r.delete(&first.id).expect("deleted"));
        assert!(r.delete(&first.id).expect("gone already"));
        assert_eq!(r.list().0, [second]);
    }

    #[test]
    fn only_the_newest_are_kept() {
        let dir = tempfile::tempdir().expect("a directory");
        let r = reports(dir.path());
        for n in 0..KEPT as u64 + 3 {
            let at = UNIX_EPOCH + Duration::from_secs(1000 + n);
            r.write(report(&n.to_string()), at).expect("written");
        }
        let all = r.list().0;
        assert_eq!(all.len(), KEPT);
        assert_eq!(all[KEPT - 1].reason, "3");
    }

    #[test]
    fn the_log_of_a_dead_process_becomes_a_report() {
        let dir = tempfile::tempdir().expect("a directory");
        let r = reports(dir.path());
        r.make_dir().expect("made");
        let log = |pid: u32, text: &str| {
            let path = r.dir.join(format!("pending-{pid}.log"));
            std::fs::write(&path, text).expect("written");
            path
        };
        let go = log(1, "panic: oh no\r\n\ngoroutine 1 [running]:\nmain.main()\n");
        let quiet = log(2, "\n");
        let alive = log(3, "panic: not yet");
        let own = log(std::process::id(), "panic: me");
        let mut new = r.collect_of(|pid| pid == 3);
        assert_eq!(new.len(), 1);
        let s = new.remove(0);
        assert_eq!((s.kind.as_str(), s.reason.as_str()), ("panic", "oh no"));
        let read = r.read(&s.id).expect("read").expect("there");
        assert_eq!(read.process, "host");
        assert!(read.stack.ends_with("main.main()"));
        assert!(!go.exists() && !quiet.exists() && alive.exists() && own.exists());

        log(4, "fatal error: SIGSEGV (invalid memory access)\n");
        log(5, "something else\nmore");
        let mut new = r.collect_of(|pid| pid == 3);
        new.sort_by(|a, b| a.reason.cmp(&b.reason));
        let told: Vec<_> = new.iter().map(|s| (&*s.kind, &*s.reason)).collect();
        assert_eq!(
            told,
            [
                ("fatal", "SIGSEGV (invalid memory access)"),
                ("fatal", "something else")
            ]
        );
    }

    #[test]
    fn a_panic_that_ends_the_app_is_reported() {
        let dir = tempfile::tempdir().expect("a directory");
        let r = reports(dir.path());
        assert_eq!(guard(&r, || 7), 7);
        assert_eq!(r.list().0, []);
        let run = AssertUnwindSafe(|| guard(&r, || panic!("no {}", "way")));
        std::panic::catch_unwind(run).expect_err("the panic goes on");
        let all = r.list().0;
        assert_eq!(
            (all[0].kind.as_str(), all[0].reason.as_str()),
            ("panic", "no way")
        );
        let read = r.read(&all[0].id).expect("read").expect("there");
        assert!(read.stack.contains("reports.rs"), "{}", read.stack);
    }

    #[test]
    fn times() {
        for (seconds, text) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_399, "2000-02-28T23:59:59Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (1_735_689_599, "2024-12-31T23:59:59Z"),
            (4_107_542_400, "2100-03-01T00:00:00Z"),
        ] {
            assert_eq!(rfc3339(seconds), text);
        }
        assert_eq!(base36(0), "0");
        assert_eq!(base36(36 * 36 + 35), "10z");
    }
}
