//! Server code that runs in the server's own process (`ssr.apiRuntime`,
//! `ssr.middlewareRuntime` and `ssr.ssrRuntime` set to "opon"): a pool of
//! engines, each on a thread of its own, that take the requests a sidecar
//! would get, in the same form ([`crate::sidecar`]).
//!
//! - A request goes to an engine without one. When all have work, one more
//!   starts, up to a limit; from then on engines share: while a request waits
//!   for a fetch or a timer, its engine goes on with another. The async context
//!   (`js/context.js`) keeps their stores apart, as Node's does. So requests
//!   that wait for each other, and streams that stay open, hold up nobody.
//! - Module state lives in an engine, as it does in a process of a clustered
//!   sidecar.
//! - A script that runs for too long without a pause is stopped, and its engine
//!   replaced: what it was doing fails, what waited goes to another. One that
//!   has used up its memory ends when its requests are done.
//! - Engines that are idle for a while end, but for one.

mod crypto;
mod engine;
mod fetch;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak, mpsc as std_mpsc};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::BodyExt as _;
use hyper::{Request, StatusCode};
use tokio::sync::{mpsc, oneshot};

use crate::body::{self, Body, Response};
use crate::sidecar::{LogSink, SidecarError};
use engine::{Busy, Call, End, Head, Incoming, Job, Outgoing};

/// Request bodies up to this size are read before an engine is asked.
const WHOLE: u64 = 1 << 20;

/// The ending of server bundles that run here. The build decides it for each
/// module (krate-bundler), so a bundle always runs where it was made for.
pub const BUNDLE_SUFFIX: &str = ".opon.mjs";

/// Whether a server bundle runs in the server's process.
pub fn runs_here(bundle: &Path) -> bool {
    bundle
        .file_name()
        .is_some_and(|n| n.to_string_lossy().ends_with(BUNDLE_SUFFIX))
}

/// What the engines may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// How many engines there are at most.
    pub engines: usize,
    /// The memory of one engine's heap, in bytes.
    pub memory: usize,
    /// How long a script may run without a pause.
    pub step: Duration,
    /// How long one of several engines stays without work.
    pub idle: Duration,
}

impl Limits {
    /// The limits of a server: `engines` from its configuration, if it says,
    /// and what `KRATE_JS_ENGINES`, `KRATE_JS_MEMORY_MB` and `KRATE_JS_TIMEOUT`
    /// (seconds, or with a unit) say instead. In development there is one, so
    /// module state behaves as in one process.
    pub fn read(engines: Option<usize>, dev: bool, env: impl Fn(&str) -> Option<String>) -> Limits {
        let number = |name| env(name).and_then(|v| v.trim().parse::<usize>().ok());
        let mut limits = Limits::default();
        if dev {
            limits.engines = 1;
        }
        if let Some(n) = number("KRATE_JS_ENGINES").or(engines) {
            limits.engines = n.clamp(1, 256);
        }
        if let Some(mb) = number("KRATE_JS_MEMORY_MB") {
            limits.memory = mb.clamp(16, 1 << 16) << 20;
        }
        if let Some(t) = env("KRATE_JS_TIMEOUT").as_deref().and_then(duration) {
            limits.step = t;
        }
        limits
    }
}

/// "30s", "500ms", "2m", or seconds.
fn duration(text: &str) -> Option<Duration> {
    let text = text.trim();
    let digits = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let n: f64 = digits.trim().parse().ok()?;
    let unit = match &text[digits.len()..] {
        "ms" => 0.001,
        "" | "s" => 1.0,
        "m" => 60.0,
        _ => return None,
    };
    Duration::try_from_secs_f64(n * unit)
        .ok()
        .filter(|d| !d.is_zero())
}

/// Settings of the engines.
pub struct Options {
    /// `process.cwd()`.
    pub cwd: PathBuf,
    /// `<output>/.krate`: the only directory modules load from.
    pub server_dir: PathBuf,
    /// `process.env`.
    pub env: Vec<(String, String)>,
    /// Load modules again when their files change, and show errors in full.
    pub hot: bool,
    /// What session headers are signed with.
    pub secret: String,
    pub limits: Limits,
    /// Receives each console line.
    pub log: LogSink,
    /// Runs the fetches.
    pub runtime: tokio::runtime::Handle,
}

struct Member {
    id: u64,
    jobs: std_mpsc::Sender<Job>,
    load: Arc<AtomicUsize>,
    /// It takes no more requests.
    full: Arc<AtomicBool>,
}

struct Pool {
    options: Arc<Options>,
    members: Mutex<Vec<Member>>,
    closed: AtomicBool,
    next: AtomicU64,
    /// Why the last engine did not start.
    failure: Mutex<Option<String>>,
}

/// The engines of a server; cheap to clone.
#[derive(Clone)]
pub struct Engines(Arc<Pool>);

/// Tells the engine when nobody waits for an answer any more.
pub struct Waiting {
    id: u64,
    jobs: std_mpsc::Sender<Job>,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        // One that is answered is not known there any more.
        let _ = self.jobs.send(Job::Abort(self.id));
    }
}

impl Pool {
    /// Starts an engine. The caller holds the lock.
    fn start(self: &Arc<Self>, members: &mut Vec<Member>) -> std::io::Result<()> {
        let (jobs, queue) = std_mpsc::channel();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let full = Arc::new(AtomicBool::new(false));
        let (pool, options) = (Arc::downgrade(self), self.options.clone());
        let (own, says_full) = (jobs.clone(), full.clone());
        std::thread::Builder::new()
            .name(format!("krate-js-{id}"))
            .stack_size(engine::THREAD_STACK)
            .spawn(move || {
                // It is gone for the others however it ends.
                let _gone = Gone(pool.clone(), id);
                let ended = match engine::Engine::new(options.clone(), own) {
                    Ok(e) => e.run(&queue, &says_full, || leave(&pool, id)),
                    Err(e) => {
                        (options.log)(&format!("  [krate] {e}"), true);
                        if let Some(pool) = pool.upgrade() {
                            *pool.failure.lock().expect("failure") = Some(e);
                        }
                        End::Closed
                    }
                };
                if let (End::Broken(mut calls), Some(pool)) = (ended, pool.upgrade()) {
                    pool.forget(id);
                    // Those that came until it was forgotten.
                    calls.extend(engine::calls(&queue));
                    // A body that still comes in goes to this one only.
                    for call in calls {
                        if !matches!(call.body, Incoming::Parts(_)) {
                            pool.dispatch(call);
                        }
                    }
                }
            })?;
        members.push(Member {
            id,
            jobs,
            load: Arc::default(),
            full,
        });
        Ok(())
    }

    fn forget(&self, id: u64) {
        self.members.lock().expect("engines").retain(|m| m.id != id);
    }

    /// The engine for the next request, which counts as busy from now on.
    fn pick(self: &Arc<Self>) -> Result<(std_mpsc::Sender<Job>, Busy), String> {
        if self.closed.load(Ordering::SeqCst) {
            return Err("the server is stopping".into());
        }
        let mut members = self.members.lock().expect("engines");
        members.retain(|m| !m.full.load(Ordering::SeqCst));
        let idle = members.iter().any(|m| m.load.load(Ordering::SeqCst) == 0);
        if !idle
            && members.len() < self.options.limits.engines
            && let Err(e) = self.start(&mut members)
            && members.is_empty()
        {
            return Err(format!("starting an engine: {e}"));
        }
        let m = members
            .iter()
            .min_by_key(|m| m.load.load(Ordering::SeqCst))
            .expect("an engine");
        Ok((m.jobs.clone(), Busy::new(&m.load)))
    }

    /// Gives a request that has not begun to another engine.
    fn dispatch(self: &Arc<Self>, mut call: Call) {
        if let Ok((jobs, busy)) = self.pick() {
            call.busy = busy;
            let _ = jobs.send(Job::Call(call));
        }
    }
}

struct Gone(Weak<Pool>, u64);

impl Drop for Gone {
    fn drop(&mut self) {
        if let Some(pool) = self.0.upgrade() {
            pool.forget(self.1);
        }
    }
}

/// Whether an idle engine may end: not the last one, and not when a request is
/// on its way to it.
fn leave(pool: &Weak<Pool>, id: u64) -> bool {
    let Some(pool) = pool.upgrade() else {
        return true;
    };
    let mut members = pool.members.lock().expect("engines");
    if members.len() < 2 {
        return false;
    }
    let Some(at) = members.iter().position(|m| m.id == id) else {
        return true;
    };
    let idle = members[at].load.load(Ordering::SeqCst) == 0;
    if idle {
        members.remove(at);
    }
    idle
}

impl Engines {
    /// Starts the first engine.
    pub fn start(options: Options) -> Engines {
        let engines = Engines(Arc::new(Pool {
            options: Arc::new(options),
            members: Mutex::default(),
            closed: AtomicBool::new(false),
            next: AtomicU64::new(1),
            failure: Mutex::default(),
        }));
        // One that cannot start is reported by the first request.
        let _ = engines
            .0
            .start(&mut engines.0.members.lock().expect("engines"));
        engines
    }

    /// How many engines there are.
    pub fn count(&self) -> usize {
        self.0.members.lock().expect("engines").len()
    }

    /// Ends the engines; requests from now on get new ones (the dev overlay's
    /// restart-sidecar).
    pub fn restart(&self) {
        let old = std::mem::take(&mut *self.0.members.lock().expect("engines"));
        for m in old {
            let _ = m.jobs.send(Job::Close);
        }
    }

    pub fn stop(&self) {
        self.0.closed.store(true, Ordering::SeqCst);
        self.restart();
    }

    /// Runs a request, as [`crate::sidecar::Sidecar::send`] does. Dropping the
    /// call or the answer aborts it.
    pub async fn send(
        &self,
        route: &'static str,
        req: Request<Body>,
    ) -> Result<Response, SidecarError> {
        let (parts, body) = req.into_parts();
        let headers: Vec<(&str, std::borrow::Cow<'_, str>)> = parts
            .headers
            .iter()
            .map(|(k, v)| (k.as_str(), String::from_utf8_lossy(v.as_bytes())))
            .collect();
        let head = serde_json::json!({ "method": parts.method.as_str(), "headers": headers });
        // A small body comes first, so that no engine waits for a slow client.
        let small = http_body::Body::size_hint(&body)
            .upper()
            .is_some_and(|n| n <= WHOLE);
        let mut rest = None;
        let body = if http_body::Body::is_end_stream(&body) {
            Incoming::None
        } else if small {
            match body.collect().await {
                Ok(b) => Incoming::Whole(b.to_bytes()),
                Err(e) => return Err(SidecarError::Unavailable(format!("reading a request: {e}"))),
            }
        } else {
            let (wanted, asked) = mpsc::unbounded_channel();
            rest = Some((body, asked));
            Incoming::Parts(wanted)
        };
        let failed = matches!(route, "/render").then(|| match &body {
            Incoming::Whole(b) => b.clone(),
            _ => Bytes::new(),
        });
        let id = self.0.next.fetch_add(1, Ordering::Relaxed);
        let (jobs, busy) = self.0.pick().map_err(SidecarError::Unavailable)?;
        let (to, answer) = oneshot::channel();
        let call = Call {
            id,
            route,
            head: head.to_string(),
            body,
            to,
            busy,
        };
        if let Err(std_mpsc::SendError(Job::Call(call))) = jobs.send(Job::Call(call)) {
            // It ended a moment ago.
            self.0.dispatch(call);
        }
        let waiting = Waiting {
            id,
            jobs: jobs.clone(),
        };
        if let Some((body, asked)) = rest {
            tokio::spawn(hand_on(id, body, asked, jobs));
        }
        match answer.await {
            Ok(head) => Ok(response(head, waiting)),
            Err(_) => {
                let failure = self.0.failure.lock().expect("failure").take();
                match failure {
                    Some(e) => Err(SidecarError::Unavailable(e)),
                    None => Ok(stopped(failed.as_deref())),
                }
            }
        }
    }

    /// Runs a request in every engine; their answers.
    pub async fn everywhere(&self, route: &'static str, body: &serde_json::Value) -> Vec<Response> {
        let mut answers = Vec::new();
        {
            let members = self.0.members.lock().expect("engines");
            for m in members.iter() {
                let (to, answer) = oneshot::channel();
                let id = self.0.next.fetch_add(1, Ordering::Relaxed);
                let _ = m.jobs.send(Job::Call(Call {
                    id,
                    route,
                    head: r#"{"method":"POST","headers":[]}"#.into(),
                    body: Incoming::Whole(body.to_string().into()),
                    to,
                    busy: Busy::new(&m.load),
                }));
                let jobs = m.jobs.clone();
                answers.push((answer, Waiting { id, jobs }));
            }
        }
        let mut out = Vec::new();
        for (answer, waiting) in answers {
            // One that ended has nothing left to drop.
            if let Ok(head) = answer.await {
                out.push(response(head, waiting));
            }
        }
        out
    }
}

/// Hands on the parts of a body as the script asks for them.
async fn hand_on(
    id: u64,
    mut body: Body,
    mut asked: mpsc::UnboundedReceiver<()>,
    jobs: std_mpsc::Sender<Job>,
) {
    while asked.recv().await.is_some() {
        let part = loop {
            match body.frame().await {
                None => break Ok(None),
                Some(Err(e)) => break Err(e.to_string()),
                Some(Ok(f)) => {
                    if let Ok(data) = f.into_data() {
                        break Ok(Some(data));
                    }
                }
            }
        };
        let last = !matches!(part, Ok(Some(_)));
        if jobs.send(Job::Part(id, part)).is_err() || last {
            return;
        }
    }
}

fn response(head: Head, waiting: Waiting) -> Response {
    let mut res = hyper::Response::builder()
        .status(StatusCode::from_u16(head.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR));
    for (k, v) in &head.headers {
        // The length of a complete body is the server's to say.
        if k == "transfer-encoding" || k == "connection" {
            continue;
        }
        if let Ok(v) = hyper::header::HeaderValue::from_bytes(v.as_bytes()) {
            res = res.header(k.as_str(), v);
        }
    }
    let body = match head.body {
        Outgoing::Whole(b) => Body::full(b),
        Outgoing::Parts(parts) => Body::script(parts, waiting),
    };
    res.body(body)
        .unwrap_or_else(|_| body::status(StatusCode::INTERNAL_SERVER_ERROR))
}

/// The answer to a request whose engine was stopped: for a render a failed
/// frame for each hole, for anything else what an error in it gets.
fn stopped(render: Option<&[u8]>) -> Response {
    const WHAT: &str = "the script was stopped: it ran too long without a pause";
    let Some(render) = render else {
        return body::json(
            StatusCode::INTERNAL_SERVER_ERROR,
            &serde_json::json!({ "error": "Internal Server Error" }),
        );
    };
    let asked: serde_json::Value = serde_json::from_slice(render).unwrap_or_default();
    let digest = &crate::sidecar::random_secret()[..10];
    krate_diag::errln!(
        "[krate] render error in {} (digest {digest}): {WHAT}",
        asked["route"].as_str().unwrap_or("?")
    );
    let frames: String = asked["holes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|id| {
            let frame = serde_json::json!({ "id": id, "status": 500, "error": WHAT, "digest": digest, "noStore": true });
            format!("{frame}\n")
        })
        .collect();
    hyper::Response::new(Body::full(frames))
}

#[cfg(test)]
mod tests;
