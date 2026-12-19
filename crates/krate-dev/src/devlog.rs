//! How tools find and read a running dev server, as Go's `krate dev` does:
//!
//! - `.krate/dev-server.json`: `{pid, host, port, url, startedAt, logFile}`,
//!   written once the server listens and removed when it stops (only if it
//!   still names this process).
//! - `.krate/dev.log`: the console, mirrored line by line with a UTC time
//!   prefix and no colour codes, truncated past 4 MiB. On Unix the process's
//!   stdout and stderr are teed at the descriptor level, so sidecar output
//!   that inherits them is logged too; elsewhere the dev server's own
//!   console lines are.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// The discovery file of a project's dev server.
pub fn record_path(root: &Path) -> PathBuf {
    root.join(".krate").join("dev-server.json")
}

/// The file `krate dev` mirrors its console into.
pub fn log_path(root: &Path) -> PathBuf {
    root.join(".krate").join("dev.log")
}

/// Removes the discovery record when dropped.
pub struct RecordGuard {
    path: PathBuf,
}

impl Drop for RecordGuard {
    fn drop(&mut self) {
        let mine = std::fs::read(&self.path)
            .ok()
            .and_then(|d| serde_json::from_slice::<serde_json::Value>(&d).ok())
            .is_some_and(|v| v["pid"].as_u64() == Some(u64::from(std::process::id())));
        if mine {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// The host a URL names for a bound host (Go's `displayHost`).
pub fn display_host(bind: &str) -> String {
    match bind.trim() {
        "" | "0.0.0.0" | "::" | "[::]" | "127.0.0.1" => "localhost".to_owned(),
        h => h.to_owned(),
    }
}

/// Writes `.krate/dev-server.json` for this process (Go's
/// `writeDevServerRecord`).
pub fn write_record(root: &Path, bind_host: &str, port: u16) -> Option<RecordGuard> {
    let path = record_path(root);
    std::fs::create_dir_all(path.parent()?).ok()?;
    let host = display_host(bind_host);
    let url = if host.contains(':') && !host.starts_with('[') {
        format!("http://[{host}]:{port}")
    } else {
        format!("http://{host}:{port}")
    };
    let mut rec = serde_json::Map::new();
    rec.insert("pid".into(), std::process::id().into());
    rec.insert("host".into(), host.into());
    rec.insert("port".into(), port.into());
    rec.insert("url".into(), url.into());
    rec.insert("startedAt".into(), rfc3339_ms(now_ms()).into());
    if log_path(root).is_file() {
        rec.insert("logFile".into(), ".krate/dev.log".into());
    }
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(rec)).ok()?;
    std::fs::write(&path, text).ok()?;
    Some(RecordGuard { path })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// (year, month, day, hour, minute, second) in UTC.
fn civil(ms: u64) -> (i64, u32, u32, u64, u64, u64) {
    let secs = (ms / 1000) as i64;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400) as u64);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d, rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Go's `DevLogTimeFormat` (`2006-01-02T15:04:05Z`).
pub fn log_time(ms: u64) -> String {
    let (y, m, d, h, mi, s) = civil(ms);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// RFC 3339 in UTC with milliseconds (Go's time JSON accepts it).
pub fn rfc3339_ms(ms: u64) -> String {
    let (y, m, d, h, mi, s) = civil(ms);
    format!(
        "{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{:03}Z",
        ms % 1000
    )
}

/// `text` without terminal control sequences (Go's `devLogANSI`).
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Go's `devLogMax`.
const LOG_MAX: usize = 4 << 20;

/// The open `.krate/dev.log`.
pub struct LogFile {
    file: std::fs::File,
    written: usize,
    max: usize,
}

impl LogFile {
    pub fn create(root: &Path) -> std::io::Result<LogFile> {
        let path = log_path(root);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Ok(LogFile {
            file: std::fs::File::create(path)?,
            written: 0,
            max: LOG_MAX,
        })
    }

    /// Appends one console line (without its newline).
    pub fn line(&mut self, text: &str) {
        let now = now_ms();
        if self.written > self.max {
            let _ = self.file.set_len(0);
            let _ = std::io::Seek::seek(&mut self.file, std::io::SeekFrom::Start(0));
            self.written = 0;
            let _ = writeln!(self.file, "{} [log truncated]", log_time(now));
        }
        let text = strip_ansi(text.trim_end_matches('\r'));
        let line = format!("{} {text}\n", log_time(now));
        if self.file.write_all(line.as_bytes()).is_ok() {
            self.written += line.len();
        }
    }
}

static SINK: Mutex<Option<LogFile>> = Mutex::new(None);
/// The descriptors are teed: console lines reach the log through them.
static FD_TEE: AtomicBool = AtomicBool::new(false);

fn sink_line(text: &str) {
    if let Some(f) = SINK.lock().expect("dev log").as_mut() {
        f.line(text);
    }
}

/// A console line the dev server printed. It reaches the log here only when
/// the descriptors are not teed.
pub(crate) fn mirror(text: &str) {
    if FD_TEE.load(Ordering::Relaxed) {
        return;
    }
    for l in text.split('\n') {
        sink_line(l);
    }
}

/// Mirrors the console into `.krate/dev.log` until dropped (Go's
/// `TeeDevLog`). None when the file cannot be created.
pub fn tee(root: &Path) -> Option<Tee> {
    let f = LogFile::create(root).ok()?;
    *SINK.lock().expect("dev log") = Some(f);
    #[cfg(unix)]
    let fd = unix::start().ok();
    #[cfg(unix)]
    FD_TEE.store(fd.is_some(), Ordering::Relaxed);
    Some(Tee {
        #[cfg(unix)]
        fd,
    })
}

/// The active mirror.
pub struct Tee {
    #[cfg(unix)]
    fd: Option<unix::FdTee>,
}

impl Drop for Tee {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(t) = self.fd.take() {
            t.stop();
        }
        FD_TEE.store(false, Ordering::Relaxed);
        *SINK.lock().expect("dev log") = None;
    }
}

#[cfg(unix)]
mod unix {
    use std::io::{Read as _, Write as _};
    use std::os::fd::{AsFd as _, OwnedFd};
    use std::sync::Arc;
    use std::time::Duration;

    pub(super) struct FdTee {
        out: Arc<std::fs::File>,
        err: Arc<std::fs::File>,
        done: std::sync::mpsc::Receiver<()>,
    }

    /// Points fd 1 and 2 at pipes whose readers copy every byte to the
    /// original descriptors and every line to the log.
    pub(super) fn start() -> std::io::Result<FdTee> {
        let _ = std::io::stdout().flush();
        let out = Arc::new(std::fs::File::from(rustix::io::dup(
            std::io::stdout().as_fd(),
        )?));
        let err = Arc::new(std::fs::File::from(rustix::io::dup(
            std::io::stderr().as_fd(),
        )?));
        let (r1, w1) = rustix::pipe::pipe()?;
        let (r2, w2) = rustix::pipe::pipe()?;
        let (tx, done) = std::sync::mpsc::channel();
        for (r, orig) in [(r1, out.clone()), (r2, err.clone())] {
            let tx = tx.clone();
            std::thread::Builder::new()
                .name("krate-dev-log".into())
                .spawn(move || {
                    pump(r, &orig);
                    let _ = tx.send(());
                })?;
        }
        rustix::stdio::dup2_stdout(&w1)?;
        rustix::stdio::dup2_stderr(&w2)?;
        Ok(FdTee { out, err, done })
    }

    fn pump(r: OwnedFd, orig: &std::fs::File) {
        let mut r = std::fs::File::from(r);
        let mut buf = [0u8; 8192];
        let mut partial: Vec<u8> = Vec::new();
        loop {
            let n = match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            let _ = (&*orig).write_all(&buf[..n]);
            partial.extend_from_slice(&buf[..n]);
            while let Some(i) = partial.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = partial.drain(..=i).collect();
                super::sink_line(&String::from_utf8_lossy(&line[..i]));
            }
        }
        if !partial.is_empty() {
            super::sink_line(&String::from_utf8_lossy(&partial));
        }
    }

    impl FdTee {
        /// Restores fd 1 and 2 and lets the readers drain (briefly: a child
        /// that still holds a pipe keeps its reader open).
        pub(super) fn stop(self) {
            let _ = std::io::stdout().flush();
            let _ = rustix::stdio::dup2_stdout(&*self.out);
            let _ = rustix::stdio::dup2_stderr(&*self.err);
            for _ in 0..2 {
                if self.done.recv_timeout(Duration::from_millis(500)).is_err() {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_use_go_formats() {
        // 2026-12-19T10:20:30.045Z
        let ms = 1_797_675_630_045;
        assert_eq!(log_time(ms), "2026-12-19T10:20:30Z");
        assert_eq!(rfc3339_ms(ms), "2026-12-19T10:20:30.045Z");
    }

    #[test]
    fn log_lines_are_plain_and_truncated() {
        let t = tempfile::tempdir().unwrap();
        let mut f = LogFile::create(t.path()).unwrap();
        f.max = 40;
        f.line("  \x1b[32mbuilt\x1b[0m / \x1b[2m(ssg)\x1b[0m\r");
        let text = std::fs::read_to_string(log_path(t.path())).unwrap();
        assert!(text.ends_with("Z   built / (ssg)\n"), "{text:?}");
        f.line("second");
        f.line("third");
        let text = std::fs::read_to_string(log_path(t.path())).unwrap();
        assert!(!text.contains("built"), "{text:?}");
        assert!(text.contains(" [log truncated]\n"), "{text:?}");
        assert!(text.ends_with(" third\n"), "{text:?}");
    }

    #[test]
    fn the_record_names_this_process_and_goes_away() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join(".krate")).unwrap();
        std::fs::write(log_path(t.path()), "").unwrap();
        let g = write_record(t.path(), "0.0.0.0", 4321).unwrap();
        let v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(record_path(t.path())).unwrap()).unwrap();
        assert_eq!(v["pid"], std::process::id());
        assert_eq!(v["host"], "localhost");
        assert_eq!(v["port"], 4321);
        assert_eq!(v["url"], "http://localhost:4321");
        assert_eq!(v["logFile"], ".krate/dev.log");
        assert!(v["startedAt"].as_str().unwrap().ends_with('Z'));
        drop(g);
        assert!(!record_path(t.path()).exists());
        // A record another process wrote stays.
        std::fs::write(record_path(t.path()), r#"{"pid":1,"port":3000}"#).unwrap();
        drop(RecordGuard {
            path: record_path(t.path()),
        });
        assert!(record_path(t.path()).exists());
    }
}
