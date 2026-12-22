//! How tools find and read a running dev server, as Go's `krate dev` does:
//!
//! - `.krate/dev-server.json`: `{pid, host, port, url, startedAt, logFile}`,
//!   written once the server listens and removed when it stops (only if it
//!   still names this process).
//! - `.krate/dev.log`: the console, mirrored line by line with a UTC time
//!   prefix and no colour codes, truncated past 4 MiB.
//! - `<logs.dir>/<time>.log`: the same copy of one run of a command, kept
//!   when the config turns `logs` on.
//!
//! The process's stdout and stderr are teed below the standard library (file
//! descriptors on Unix, the standard handles on Windows), so what a sidecar
//! that inherits them prints is logged too.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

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

    /// The log of one run: never truncated.
    fn append(path: &Path) -> std::io::Result<LogFile> {
        Ok(LogFile {
            file: std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?,
            written: 0,
            max: usize::MAX,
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
        let text = krate_diag::term::plain(text.trim_end_matches('\r'));
        let line = format!("{} {text}\n", log_time(now));
        if self.file.write_all(line.as_bytes()).is_ok() {
            self.written += line.len();
        }
    }
}

/// The open logs. The console is captured while there is one.
static SINKS: Mutex<Vec<(u64, LogFile)>> = Mutex::new(Vec::new());
static CAPTURE: Mutex<Option<capture::Capture>> = Mutex::new(None);
/// The console is captured: its lines reach the logs through it.
static CAPTURED: AtomicBool = AtomicBool::new(false);

fn sink_line(text: &str) {
    for (_, f) in SINKS.lock().expect("console logs").iter_mut() {
        f.line(text);
    }
}

/// Lines someone prints. They reach the logs here only while the console
/// itself is not captured.
pub fn mirror(text: &str) {
    if CAPTURED.load(Ordering::Relaxed) {
        return;
    }
    for l in text.strip_suffix('\n').unwrap_or(text).split('\n') {
        sink_line(l);
    }
}

/// Stops capturing the console until dropped, for someone who writes to the
/// terminal and gives the logs their lines with [`mirror`].
pub fn direct() -> Direct {
    let capture = CAPTURE.lock().expect("console capture").take();
    if let Some(c) = capture {
        c.stop();
    }
    CAPTURED.store(false, Ordering::Relaxed);
    Direct(())
}

#[must_use = "the console is captured again when it is dropped"]
pub struct Direct(());

impl Drop for Direct {
    fn drop(&mut self) {
        if !SINKS.lock().expect("console logs").is_empty() {
            let mut capture = CAPTURE.lock().expect("console capture");
            *capture = capture::Capture::start().ok();
            CAPTURED.store(capture.is_some(), Ordering::Relaxed);
        }
    }
}

/// Copies the console to a log until dropped.
pub struct Tee {
    id: u64,
}

impl Tee {
    fn new(file: LogFile) -> Tee {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        SINKS.lock().expect("console logs").push((id, file));
        let mut capture = CAPTURE.lock().expect("console capture");
        if capture.is_none() {
            *capture = capture::Capture::start().ok();
            CAPTURED.store(capture.is_some(), Ordering::Relaxed);
        }
        Tee { id }
    }
}

impl Drop for Tee {
    fn drop(&mut self) {
        let mut capture = CAPTURE.lock().expect("console capture");
        // Stopping writes out what is still on its way to the logs.
        if let Some(c) = capture.take() {
            c.stop();
        }
        let left = {
            let mut sinks = SINKS.lock().expect("console logs");
            sinks.retain(|(id, _)| *id != self.id);
            !sinks.is_empty()
        };
        if left {
            *capture = capture::Capture::start().ok();
        }
        CAPTURED.store(capture.is_some(), Ordering::Relaxed);
    }
}

/// Mirrors the console into `.krate/dev.log` until dropped (Go's
/// `TeeDevLog`). None when the file cannot be created.
pub fn tee(root: &Path) -> Option<Tee> {
    LogFile::create(root).ok().map(Tee::new)
}

/// The log of one run of a command (Go's `StartRunLog`).
pub struct RunLog {
    tee: Option<Tee>,
    path: PathBuf,
}

impl RunLog {
    /// Starts `<logs.dir>/<time>.log` when `logs.enabled` is set, and removes
    /// the oldest logs beyond `logs.keep`.
    pub fn start(
        root: &Path,
        logs: &krate_config::LogsConfig,
        command: &str,
    ) -> Result<Option<RunLog>, String> {
        if !logs.enabled {
            return Ok(None);
        }
        let dir = run_log_dir(root, &logs.dir)?;
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        // No colons: they are not allowed in Windows file names.
        let name = log_time(now_ms()).replace(':', "-");
        let path = dir.join(format!("{}.log", name.trim_end_matches('Z')));
        let mut file =
            LogFile::append(&path).map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        prune_run_logs(&dir, logs.keep, &path);
        file.line(&format!("krate {command}"));
        Ok(Some(RunLog {
            tee: Some(Tee::new(file)),
            path,
        }))
    }

    /// Ends the log and returns its file.
    pub fn finish(mut self) -> PathBuf {
        self.tee = None;
        std::mem::take(&mut self.path)
    }
}

/// `logs.dir` as an absolute path; it has to be inside the project.
fn run_log_dir(root: &Path, dir: &str) -> Result<PathBuf, String> {
    let shown = if dir.is_empty() { ".krate/logs" } else { dir };
    let root = krate_config::paths::clean(&root.to_string_lossy());
    let abs = if krate_config::paths::is_abs(shown) {
        krate_config::paths::clean(shown)
    } else {
        krate_config::paths::join2(&root, shown)
    };
    match Path::new(&abs).strip_prefix(&root) {
        Ok(rel) if !rel.as_os_str().is_empty() => Ok(PathBuf::from(abs)),
        _ => Err(format!(
            "logs.dir {dir:?} must be a directory inside the project"
        )),
    }
}

/// Removes the oldest logs so that at most `keep` remain (0: 20, negative:
/// all). Their names sort by time.
fn prune_run_logs(dir: &Path, keep: i64, current: &Path) {
    let keep = match usize::try_from(keep) {
        Ok(0) => 20,
        Ok(n) => n,
        Err(_) => return,
    };
    let mut logs: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "log") && p.is_file())
        .collect();
    logs.sort();
    let extra = logs.len().saturating_sub(keep);
    for p in logs.iter().take(extra).filter(|p| *p != current) {
        let _ = std::fs::remove_file(p);
    }
}

/// The console between the process and its terminal: stdout and stderr are
/// pointed at pipes whose readers pass every byte on and every line to the
/// logs.
mod capture {
    use std::io::{Read, Write};
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    pub(super) struct Capture {
        console: console::Console,
        done: Receiver<()>,
    }

    impl Capture {
        pub(super) fn start() -> std::io::Result<Capture> {
            let _ = std::io::stdout().flush();
            let (r1, w1) = std::io::pipe()?;
            let (r2, w2) = std::io::pipe()?;
            let (out, err) = console::outputs()?;
            let (tx, done) = std::sync::mpsc::channel();
            let pump = |r, to| {
                let tx = tx.clone();
                std::thread::Builder::new()
                    .name("krate-console-log".into())
                    .spawn(move || {
                        copy(r, to);
                        let _ = tx.send(());
                    })
            };
            pump(r1, out)?;
            pump(r2, err)?;
            Ok(Capture {
                console: console::Console::redirect(w1, w2)?,
                done,
            })
        }

        /// Gives the process its console back and lets the readers finish
        /// (briefly: a child that still holds a pipe keeps its reader open).
        pub(super) fn stop(self) {
            let _ = std::io::stdout().flush();
            self.console.restore();
            for _ in 0..2 {
                if self.done.recv_timeout(Duration::from_millis(500)).is_err() {
                    break;
                }
            }
        }
    }

    fn copy(mut r: impl Read, mut to: impl Write) {
        let mut buf = [0u8; 8192];
        let mut partial: Vec<u8> = Vec::new();
        loop {
            let n = match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            let _ = to.write_all(&buf[..n]);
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

    #[cfg(unix)]
    mod console {
        use std::fs::File;
        use std::io::PipeWriter;
        use std::os::fd::AsFd as _;

        pub struct Console {
            out: File,
            err: File,
        }

        pub fn outputs() -> std::io::Result<(File, File)> {
            Ok((
                File::from(std::io::stdout().as_fd().try_clone_to_owned()?),
                File::from(std::io::stderr().as_fd().try_clone_to_owned()?),
            ))
        }

        impl Console {
            pub fn redirect(out: PipeWriter, err: PipeWriter) -> std::io::Result<Console> {
                let (o, e) = outputs()?;
                rustix::stdio::dup2_stdout(&out)?;
                if let Err(e) = rustix::stdio::dup2_stderr(&err) {
                    let _ = rustix::stdio::dup2_stdout(&o);
                    return Err(e.into());
                }
                Ok(Console { out: o, err: e })
            }

            pub fn restore(self) {
                let _ = rustix::stdio::dup2_stdout(&self.out);
                let _ = rustix::stdio::dup2_stderr(&self.err);
            }
        }
    }

    /// The standard library asks Windows for the standard handles on every
    /// write and when it starts a child, so replacing them redirects both.
    #[cfg(windows)]
    #[allow(unsafe_code)]
    mod console {
        use std::io::{PipeWriter, Write};
        use std::os::windows::io::{AsHandle as _, AsRawHandle as _, OwnedHandle};

        use krate_diag::console::Stream;
        use krate_diag::term::caps;
        use windows_sys::Win32::Foundation::HANDLE;
        use windows_sys::Win32::System::Console::{
            GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle, WriteConsoleW,
        };

        pub struct Console {
            out: HANDLE,
            err: HANDLE,
            // The pipe ends the standard handles name while redirected.
            _pipes: (PipeWriter, PipeWriter),
        }

        // SAFETY: standard handles are process wide, not bound to a thread.
        unsafe impl Send for Console {}

        /// Where the console output goes. A terminal takes UTF-16: bytes
        /// would be read in its code page.
        pub enum Output {
            File(std::fs::File),
            Terminal(OwnedHandle, Vec<u8>),
        }

        fn output(h: OwnedHandle, stream: Stream) -> Output {
            if caps().of(stream).terminal {
                Output::Terminal(h, Vec::new())
            } else {
                Output::File(h.into())
            }
        }

        pub fn outputs() -> std::io::Result<(Output, Output)> {
            Ok((
                output(
                    std::io::stdout().as_handle().try_clone_to_owned()?,
                    Stream::Out,
                ),
                output(
                    std::io::stderr().as_handle().try_clone_to_owned()?,
                    Stream::Err,
                ),
            ))
        }

        impl Write for Output {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                let (h, pending) = match self {
                    Output::File(f) => return f.write(buf),
                    Output::Terminal(h, pending) => (h, pending),
                };
                pending.extend_from_slice(buf);
                // A character cut by the end of the buffer waits for its rest.
                let end = match std::str::from_utf8(pending) {
                    Err(e) if e.error_len().is_none() => e.valid_up_to(),
                    _ => pending.len(),
                };
                let ready: Vec<u8> = pending.drain(..end).collect();
                let text: Vec<u16> = String::from_utf8_lossy(&ready).encode_utf16().collect();
                let mut rest = text.as_slice();
                while !rest.is_empty() {
                    let mut n = 0;
                    // SAFETY: the pointer and length are of `rest`.
                    let ok = unsafe {
                        WriteConsoleW(
                            h.as_raw_handle(),
                            rest.as_ptr(),
                            rest.len() as u32,
                            &mut n,
                            std::ptr::null(),
                        )
                    };
                    if ok == 0 || n == 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    rest = &rest[n as usize..];
                }
                Ok(buf.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        impl Console {
            pub fn redirect(out: PipeWriter, err: PipeWriter) -> std::io::Result<Console> {
                // SAFETY: the pipes stay open while the standard handles
                // name them: `restore` runs before they are closed.
                unsafe {
                    let c = Console {
                        out: GetStdHandle(STD_OUTPUT_HANDLE),
                        err: GetStdHandle(STD_ERROR_HANDLE),
                        _pipes: (out, err),
                    };
                    if SetStdHandle(STD_OUTPUT_HANDLE, c._pipes.0.as_raw_handle()) == 0
                        || SetStdHandle(STD_ERROR_HANDLE, c._pipes.1.as_raw_handle()) == 0
                    {
                        let e = std::io::Error::last_os_error();
                        c.restore();
                        return Err(e);
                    }
                    Ok(c)
                }
            }

            pub fn restore(self) {
                // SAFETY: the handles the process started with stay open.
                unsafe {
                    SetStdHandle(STD_OUTPUT_HANDLE, self.out);
                    SetStdHandle(STD_ERROR_HANDLE, self.err);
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
    fn a_run_log_is_named_by_time_and_old_ones_go() {
        let t = tempfile::tempdir().unwrap();
        let logs = |enabled, dir: &str, keep| krate_config::LogsConfig {
            enabled,
            dir: dir.into(),
            keep,
        };
        assert!(
            RunLog::start(t.path(), &logs(false, "", 0), "build")
                .unwrap()
                .is_none()
        );
        for bad in ["..", ".", "../x", "a/../.."] {
            let e = RunLog::start(t.path(), &logs(true, bad, 0), "build")
                .err()
                .unwrap();
            assert!(e.contains("inside the project"), "{bad}: {e}");
        }
        let dir = t.path().join("logs dir");
        std::fs::create_dir_all(&dir).unwrap();
        for d in 1..5 {
            let old = format!("2020-01-0{d}T00-00-00.log");
            std::fs::write(dir.join(old), "").unwrap();
        }
        std::fs::write(dir.join("notes.txt"), "").unwrap();
        let log = RunLog::start(t.path(), &logs(true, "logs dir", 2), "build")
            .unwrap()
            .unwrap();
        let path = log.finish();
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(names, ["2020-01-04T00-00-00.log", &name, "notes.txt"]);
        assert!(!name.contains(':') && name.len() == "2020-01-04T00-00-00.log".len());
        let text = std::fs::read_to_string(path).unwrap();
        assert!(
            text.lines().next().unwrap().ends_with("Z krate build"),
            "{text}"
        );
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
