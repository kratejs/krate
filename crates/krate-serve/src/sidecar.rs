//! Supervision of the JavaScript sidecar (Node, Bun or Deno) that renders
//! request-time pages and runs API routes and middleware.
//!
//! - The sidecar listens on `127.0.0.1:0` and reports the port the OS gave
//!   it on its first stdout line, so no port is picked ahead of time and
//!   none can be taken in between.
//! - Every request carries a random per-process secret
//!   (`x-krate-sidecar`); the sidecar refuses requests without it.
//! - A sidecar that exits is restarted with a growing delay. It exits by
//!   itself when the host closes its stdin, so a killed host leaves no
//!   orphan.
//! - On Unix it runs in its own process group; stopping it sends SIGTERM
//!   to the group, then SIGKILL after a grace period.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use hyper::Request;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::watch;

use crate::body::{Body, Response};

const SCRIPT: &str = include_str!("sidecar.mjs");
/// What the sidecar does with a request, shared with the engines
/// ([`crate::embedded`]).
pub(crate) const CORE: &str = include_str!("core.mjs");
/// How long a renderer may take to start: Node on a busy Windows machine
/// needs more than half a minute at times.
pub const START_LIMIT: Duration = Duration::from_secs(60);
/// How long a request waits once a start failed: the next one may work, but the
/// visitor is not kept for as long as a slow start takes.
const FAILED_LIMIT: Duration = Duration::from_secs(15);
const READY: &str = "KRATE_SIDECAR_READY ";

/// The JavaScript runtime that runs the sidecar (`ssr.ssrRuntime`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runtime {
    Node,
    Bun,
    Deno,
}

impl Runtime {
    pub fn parse(s: &str) -> Result<Runtime, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            // The engines in the server run what they can; a module that needs
            // Node says so, and gets this.
            "" | "node" | "opon" | "quickjs" => Ok(Runtime::Node),
            "bun" => Ok(Runtime::Bun),
            "deno" => Ok(Runtime::Deno),
            other => Err(format!(
                "unsupported ssrRuntime {other:?} (want opon, node, bun, or deno)"
            )),
        }
    }

    fn command(self, script: &Path) -> Command {
        let mut c = match self {
            Runtime::Node => Command::new("node"),
            Runtime::Bun => {
                let mut c = Command::new("bun");
                c.arg("run");
                c
            }
            Runtime::Deno => {
                let mut c = Command::new("deno");
                c.args([
                    "run",
                    "--allow-net",
                    "--allow-read",
                    "--allow-env",
                    "--allow-sys",
                ]);
                c
            }
        };
        c.arg(script);
        c
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Starting,
    Ready(u16),
    Failed(String),
    Stopped,
}

/// Settings of a sidecar.
#[derive(Clone)]
pub struct SidecarConfig {
    pub runtime: Runtime,
    /// Working directory (the project root, so packages resolve).
    pub cwd: PathBuf,
    /// Variables for the process (revalidation host URL and secret, ...).
    pub env: Vec<(String, String)>,
    /// Re-import modules whose files changed (dev).
    pub hot: bool,
    /// How long a request waits for a starting sidecar.
    pub ready_timeout: Duration,
    /// What every request must carry, and session headers are signed with.
    pub secret: String,
    /// Receives each console line of the sidecar (`stderr` set for its
    /// standard error). Without one the lines go to this process's console.
    pub log: Option<LogSink>,
}

/// A sidecar console line: (text, stderr).
pub type LogSink = Arc<dyn Fn(&str, bool) + Send + Sync>;

impl std::fmt::Debug for SidecarConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SidecarConfig")
            .field("runtime", &self.runtime)
            .field("cwd", &self.cwd)
            .field("hot", &self.hot)
            .field("ready_timeout", &self.ready_timeout)
            .field("log", &self.log.is_some())
            .finish_non_exhaustive()
    }
}

struct Inner {
    cfg: SidecarConfig,
    state: watch::Sender<State>,
    stopping: AtomicBool,
    /// Set to the grace period when the sidecar must stop.
    stop: watch::Sender<Option<Duration>>,
    /// Bumped to stop the running process; the supervisor starts it again.
    restart: watch::Sender<u64>,
    client: Client<HttpConnector, Body>,
    dispatch: tokio::sync::Semaphore,
    _dir: tempfile::TempDir,
    script: PathBuf,
}

/// A running sidecar; cheap to clone.
#[derive(Clone)]
pub struct Sidecar(Arc<Inner>);

/// Why a sidecar request failed.
#[derive(Debug)]
pub enum SidecarError {
    /// Not running or not reachable (answer 503).
    Unavailable(String),
}

impl std::fmt::Display for SidecarError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SidecarError::Unavailable(m) => write!(f, "{m}"),
        }
    }
}

pub fn random_secret() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("OS randomness");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Text for a header the sidecar reads (its `headerText`): a path or a
/// route param may have any letter, a header only ASCII.
pub(crate) fn header_text(s: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if (b' '..=b'~').contains(&b) && b != b'%' {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

impl Sidecar {
    /// Writes the script and starts the supervisor (on the current tokio
    /// runtime).
    pub fn start(cfg: SidecarConfig) -> std::io::Result<Sidecar> {
        let sc = Sidecar::new(cfg)?;
        let sup = sc.clone();
        tokio::spawn(async move { sup.supervise().await });
        Ok(sc)
    }

    fn new(mut cfg: SidecarConfig) -> std::io::Result<Sidecar> {
        cfg.cwd = krate_diag::paths::strip_verbatim(cfg.cwd);
        let base = cfg.cwd.join(".krate/sidecar");
        let dir = if !cfg.cwd.as_os_str().is_empty() && std::fs::create_dir_all(&base).is_ok() {
            tempfile::Builder::new().prefix("run-").tempdir_in(&base)?
        } else {
            tempfile::Builder::new()
                .prefix("krate-sidecar-")
                .tempdir()?
        };
        let script = krate_diag::paths::strip_verbatim(dir.path().join("sidecar.mjs"));
        std::fs::write(&script, SCRIPT)?;
        std::fs::write(dir.path().join("core.mjs"), CORE)?;
        let mut http = HttpConnector::new();
        http.set_nodelay(true);
        let client = Client::builder(TokioExecutor::new())
            .pool_idle_timeout(Duration::from_secs(30))
            .build(http);
        let (state, _) = watch::channel(State::Starting);
        let (stop, _) = watch::channel(None);
        let (restart, _) = watch::channel(0);
        Ok(Sidecar(Arc::new(Inner {
            cfg,
            state,
            stopping: AtomicBool::new(false),
            stop,
            restart,
            client,
            dispatch: tokio::sync::Semaphore::new(96),
            _dir: dir,
            script,
        })))
    }

    async fn supervise(self) {
        let mut stop_rx = self.0.stop.subscribe();
        let mut restart_rx = self.0.restart.subscribe();
        let mut delay = Duration::from_millis(100);
        loop {
            if self.0.stopping.load(Ordering::SeqCst) {
                break;
            }
            let started = std::time::Instant::now();
            restart_rx.mark_unchanged();
            match self.spawn_once().await {
                Ok(mut child) => {
                    // `wait` closes the child's stdin, which tells the
                    // sidecar its host is gone: keep it open here.
                    let _stdin = child.stdin.take();
                    let stop_requested = async {
                        stop_rx
                            .wait_for(Option::is_some)
                            .await
                            .map(|g| (*g).unwrap_or_default())
                            .unwrap_or_default()
                    };
                    let status = tokio::select! {
                        s = child.wait() => s,
                        _ = restart_rx.changed() => {
                            // Asked to restart: stop it and start again at once.
                            terminate(&child);
                            if tokio::time::timeout(Duration::from_secs(3), child.wait()).await.is_err() {
                                kill_group(&child);
                                let _ = child.kill().await;
                            }
                            let _ = child.wait().await;
                            self.0.state.send_replace(State::Starting);
                            delay = Duration::from_millis(100);
                            continue;
                        }
                        grace = stop_requested => {
                            terminate(&child);
                            if tokio::time::timeout(grace, child.wait()).await.is_err() {
                                kill_group(&child);
                                let _ = child.kill().await;
                            }
                            let _ = child.wait().await;
                            break;
                        }
                    };
                    if self.0.stopping.load(Ordering::SeqCst) {
                        break;
                    }
                    let why = match status {
                        Ok(s) => format!("the sidecar exited ({s})"),
                        Err(e) => format!("the sidecar failed: {e}"),
                    };
                    self.line(&format!("  [krate] {why}; restarting"), true);
                    self.0.state.send_replace(State::Failed(why));
                }
                Err(e) => {
                    self.line(&format!("  [krate] {e}"), true);
                    self.0.state.send_replace(State::Failed(e));
                }
            }
            if started.elapsed() > Duration::from_secs(30) {
                delay = Duration::from_millis(100);
            }
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = stop_rx.wait_for(Option::is_some) => break,
            }
            delay = (delay * 2).min(Duration::from_secs(5));
            self.0.state.send_replace(State::Starting);
        }
        self.0.state.send_replace(State::Stopped);
    }

    /// Starts the process and waits for its ready line.
    async fn spawn_once(&self) -> Result<Child, String> {
        let cfg = &self.0.cfg;
        let mut cmd = cfg.runtime.command(&self.0.script);
        cmd.current_dir(&cfg.cwd)
            .envs(cfg.env.iter().map(|(k, v)| (k, v)))
            .env("KRATE_SIDECAR_SECRET", &self.0.cfg.secret)
            .env("KRATE_SIDECAR_HOT", if cfg.hot { "1" } else { "0" })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(if cfg.log.is_some() {
                Stdio::piped()
            } else {
                Stdio::inherit()
            })
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("starting the {:?} sidecar: {e}", cfg.runtime))?;
        let stdout = child.stdout.take().expect("piped stdout");
        if let Some(err) = child.stderr.take() {
            let me = self.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(err).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    me.line(&line, true);
                }
            });
        }
        let mut lines = BufReader::new(stdout).lines();
        let ready = tokio::time::timeout(START_LIMIT, async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(json) = line.strip_prefix(READY) {
                    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
                    return v["port"].as_u64().and_then(|p| u16::try_from(p).ok());
                }
                self.line(&line, false);
            }
            None
        })
        .await;
        let port = match ready {
            Ok(Some(p)) => p,
            Ok(None) => {
                let _ = child.kill().await;
                return Err("the sidecar exited before it was ready".into());
            }
            Err(_) => {
                let _ = child.kill().await;
                return Err(format!(
                    "the sidecar did not start within {} s",
                    START_LIMIT.as_secs()
                ));
            }
        };
        // Forward the rest of its output.
        let me = self.clone();
        tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                me.line(&line, false);
            }
        });
        self.0.state.send_replace(State::Ready(port));
        Ok(child)
    }

    /// A console line of the sidecar: to the log sink, else the console.
    fn line(&self, text: &str, stderr: bool) {
        match &self.0.cfg.log {
            Some(f) => f(text, stderr),
            None if stderr => krate_diag::errln!("{text}"),
            None => krate_diag::outln!("{text}"),
        }
    }

    /// Stops the running process; the supervisor starts it again at once
    /// (the dev overlay's restart-sidecar).
    pub fn restart(&self) {
        // Requests from now on wait for the new process.
        self.0.state.send_replace(State::Starting);
        self.0.restart.send_modify(|n| *n += 1);
    }

    /// Waits until the sidecar is ready; its port.
    pub async fn port(&self) -> Result<u16, SidecarError> {
        let mut rx = self.0.state.subscribe();
        let start = tokio::time::Instant::now();
        let mut limit = self.0.cfg.ready_timeout;
        loop {
            match &*rx.borrow_and_update() {
                State::Ready(p) => return Ok(*p),
                State::Stopped => {
                    return Err(SidecarError::Unavailable("the sidecar was stopped".into()));
                }
                State::Failed(_) => limit = limit.min(FAILED_LIMIT),
                State::Starting => {}
            }
            match tokio::time::timeout_at(start + limit, rx.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => {
                    return Err(SidecarError::Unavailable("the sidecar is gone".into()));
                }
                Err(_) => break,
            }
        }
        Err(SidecarError::Unavailable(match &*self.0.state.borrow() {
            State::Failed(m) => m.clone(),
            _ => "the sidecar is not ready".into(),
        }))
    }

    /// Sends a request to `path` on the sidecar, adding the secret.
    pub async fn send(&self, path: &str, mut req: Request<Body>) -> Result<Response, SidecarError> {
        // Smooth cold bursts before opening hundreds of loopback connections.
        // Release at response headers, never hold a permit for a stream. A
        // nested fetch can depend on a request already holding a permit, so
        // bound the wait and allow progress even if every slot is occupied.
        // In particular, never retry a POST after a transport error.
        let _slot = tokio::time::timeout(Duration::from_millis(200), self.0.dispatch.acquire())
            .await
            .ok();
        let port = self.port().await?;
        let uri: hyper::Uri = format!("http://127.0.0.1:{port}{path}")
            .parse()
            .map_err(|e| SidecarError::Unavailable(format!("{e}")))?;
        *req.uri_mut() = uri;
        req.headers_mut().insert(
            "x-krate-sidecar",
            self.0
                .cfg
                .secret
                .parse()
                .expect("hex secret is a header value"),
        );
        self.0
            .client
            .request(req)
            .await
            .map(|r| r.map(Body::incoming))
            .map_err(|e| SidecarError::Unavailable(format!("the sidecar is unreachable: {e}")))
    }

    /// Posts JSON and returns the response.
    pub async fn post_json(
        &self,
        path: &str,
        v: &serde_json::Value,
    ) -> Result<Response, SidecarError> {
        let req = Request::post("/")
            .header(hyper::header::CONTENT_TYPE, "application/json")
            .body(Body::full(v.to_string()))
            .expect("valid request");
        self.send(path, req).await
    }

    /// Stops the sidecar for good: SIGTERM to its process group, then
    /// SIGKILL after `grace`. Returns once it has exited.
    pub async fn stop(&self, grace: Duration) {
        self.0.stopping.store(true, Ordering::SeqCst);
        self.0.stop.send_replace(Some(grace));
        let mut rx = self.0.state.subscribe();
        let _ = rx.wait_for(|s| *s == State::Stopped).await;
    }

    pub fn secret(&self) -> &str {
        &self.0.cfg.secret
    }
}

#[cfg(unix)]
fn terminate(child: &Child) {
    use rustix::process::{Pid, Signal, kill_process_group};
    if let Some(pid) = child.id().and_then(|p| Pid::from_raw(p as i32)) {
        let _ = kill_process_group(pid, Signal::TERM);
    }
}

#[cfg(not(unix))]
fn terminate(_child: &Child) {}

#[cfg(unix)]
fn kill_group(child: &Child) {
    use rustix::process::{Pid, Signal, kill_process_group};
    if let Some(pid) = child.id().and_then(|p| Pid::from_raw(p as i32)) {
        let _ = kill_process_group(pid, Signal::KILL);
    }
}

#[cfg(windows)]
fn kill_group(child: &Child) {
    if let Some(pid) = child.id() {
        let _ = std::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

#[cfg(not(any(unix, windows)))]
fn kill_group(_child: &Child) {}

/// Reads newline-delimited JSON frames from a sidecar body as they arrive.
pub struct Frames {
    body: Body,
    buf: Vec<u8>,
    done: bool,
}

/// The largest frame accepted (a rendered page).
const MAX_FRAME: usize = 64 << 20;

impl Frames {
    pub fn new(body: Body) -> Frames {
        Frames {
            body,
            buf: Vec::new(),
            done: false,
        }
    }

    /// The next frame; `Ok(None)` at the end.
    pub async fn next(&mut self) -> Result<Option<serde_json::Value>, String> {
        use http_body_util::BodyExt;
        loop {
            if let Some(nl) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=nl).collect();
                if line.len() <= 1 {
                    continue;
                }
                return serde_json::from_slice(&line[..line.len() - 1])
                    .map(Some)
                    .map_err(|e| format!("bad frame from the sidecar: {e}"));
            }
            if self.done {
                return Ok(None);
            }
            match self.body.frame().await {
                Some(Ok(f)) => {
                    if let Ok(data) = f.into_data() {
                        self.buf.extend_from_slice(&data);
                        if self.buf.len() > MAX_FRAME {
                            return Err("a sidecar frame is too large".into());
                        }
                    }
                }
                Some(Err(e)) => return Err(format!("reading from the sidecar: {e}")),
                None => self.done = true,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The clock here is the test's: it stands still while something runs.
    #[tokio::test(start_paused = true)]
    async fn a_request_waits_for_a_slow_start_but_not_for_a_broken_one() {
        let dir = tempfile::tempdir().unwrap();
        let sc = Sidecar::new(SidecarConfig {
            runtime: Runtime::Node,
            cwd: dir.path().to_path_buf(),
            env: Vec::new(),
            hot: false,
            ready_timeout: START_LIMIT,
            secret: random_secret(),
            log: None,
        })
        .unwrap();
        let ask = || {
            let (sc, asked) = (sc.clone(), tokio::time::Instant::now());
            tokio::spawn(async move { (sc.port().await, asked.elapsed()) })
        };
        let request = ask();
        tokio::time::sleep(Duration::from_secs(45)).await;
        sc.0.state.send_replace(State::Ready(4000));
        assert_eq!(request.await.unwrap().0.unwrap(), 4000);

        sc.0.state.send_replace(State::Failed("no luck".into()));
        let (answer, took) = ask().await.unwrap();
        assert!(answer.unwrap_err().to_string().contains("no luck"));
        assert!(took >= FAILED_LIMIT && took < START_LIMIT, "{took:?}");
    }

    #[test]
    fn header_text_is_ascii_and_reversible() {
        let text = super::header_text("C:\\Users\\Jos\u{e9}\\100% #1");
        assert_eq!(text, "C:\\Users\\Jos%C3%A9\\100%25 #1");
    }
}
