//! `krate mcp --http` (Go's mcp/http.go): MCP over HTTP. POST /mcp carries
//! one JSON-RPC message and answers with its response; GET /mcp is the
//! session's SSE stream of notifications; DELETE /mcp ends a session.
//! /healthz and /metrics report on the server. Each session runs its own
//! [`Server`] on a thread, as Go runs one per session.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::{Method, Request, Response, StatusCode};
use serde_json::Value;
use tokio::sync::{broadcast, oneshot};

use super::Server;
use super::audit::{self, RateLimiter};
use super::service::{Options, Service};

const MAX_SESSIONS: usize = 128;
const SESSION_TTL: Duration = Duration::from_secs(30 * 60);
const MAX_BODY: usize = 8 << 20;

type Body = http_body_util::combinators::BoxBody<Bytes, Infallible>;

/// One message for a session's server, with where its response goes.
type Job = (
    Value,
    Option<oneshot::Sender<String>>,
    Option<super::Cancellation>,
);

struct Session {
    id: String,
    last_seen: Mutex<Instant>,
    tx: mpsc::Sender<Job>,
    pending: super::PendingChecks,
    events: broadcast::Sender<(u64, String)>,
    history: Arc<Mutex<Vec<(u64, String)>>>,
}

impl Session {
    fn start(opts: &Options) -> Arc<Session> {
        let id = new_session_id();
        let (tx, rx) = mpsc::channel::<Job>();
        let (events, _) = broadcast::channel(256);
        let history = Arc::new(Mutex::new(Vec::new()));
        let opts = opts.clone();
        let (ev, hist, sid) = (events.clone(), history.clone(), id.clone());
        std::thread::spawn(move || {
            let mut srv = Server::with_options(opts);
            srv.set_client(&sid, true);
            let mut next = 0u64;
            while let Ok((msg, reply, flag)) = rx.recv() {
                srv.service.verify_cancel = flag.unwrap_or_default();
                let resp = srv.handle_value(&msg);
                srv.service.verify_cancel = Default::default();
                for frame in srv.take_notifications() {
                    next += 1;
                    let mut h = hist.lock().expect("history");
                    h.push((next, frame.clone()));
                    let n = h.len();
                    if n > 256 {
                        h.drain(..n - 256);
                    }
                    let _ = ev.send((next, frame));
                }
                if let (Some(reply), Some(resp)) = (reply, resp) {
                    let _ = reply.send(resp);
                }
            }
        });
        Arc::new(Session {
            id,
            last_seen: Mutex::new(Instant::now()),
            tx,
            pending: Default::default(),
            events,
            history,
        })
    }
}

#[derive(Default)]
struct Metrics {
    requests: AtomicI64,
    unauthorized: AtomicI64,
    rate_limited: AtomicI64,
    origin_rejected: AtomicI64,
}

struct State {
    opts: Options,
    /// The policy and audit log of the project.
    policy: super::policy::Policy,
    audit: audit::Sink,
    token: String,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    rate: Mutex<Option<RateLimiter>>,
    started: Instant,
    metrics: Metrics,
}

fn new_session_id() -> String {
    let mut b = [0u8; 16];
    if getrandom::fill(&mut b).is_err() {
        return format!(
            "krate-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn loopback_host(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    if host.is_empty() {
        return false;
    }
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn full(s: impl Into<Bytes>) -> Body {
    Full::new(s.into()).boxed()
}

/// Go's http.Error: the text and a newline, as text/plain.
fn http_error(status: StatusCode, msg: &str) -> Response<Body> {
    Response::builder()
        .status(status)
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("X-Content-Type-Options", "nosniff")
        .body(full(format!("{msg}\n")))
        .expect("response")
}

fn header<'r>(r: &'r Request<Incoming>, name: &str) -> &'r str {
    r.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
}

fn host_of(r: &Request<Incoming>) -> String {
    let h = header(r, "host");
    if !h.is_empty() {
        return h.to_string();
    }
    r.uri()
        .authority()
        .map(|a| a.to_string())
        .unwrap_or_default()
}

/// Go's mcpAuthorized, in constant time.
fn authorized(r: &Request<Incoming>, token: &str) -> bool {
    if token.is_empty() {
        return true;
    }
    let got = header(r, "authorization").as_bytes();
    let want = format!("Bearer {token}");
    let want = want.as_bytes();
    if got.len() != want.len() {
        return false;
    }
    got.iter().zip(want).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

impl State {
    fn reject(&self, r: &Request<Incoming>, remote: &str, reason: &str) {
        self.audit.record(audit::Record {
            event: "security_reject".into(),
            status: "rejected".into(),
            reason: reason.into(),
            method: r.method().to_string(),
            path: r.uri().path().into(),
            remote_addr: audit::rate_limit_key(remote),
            ..Default::default()
        });
    }

    fn allows_host(&self, host: &str) -> bool {
        self.policy.allows_host(host)
    }

    /// Go's originAllowed.
    fn origin_allowed(&self, r: &Request<Incoming>) -> bool {
        let origin = header(r, "origin");
        if origin.is_empty() {
            return true;
        }
        let Some(rest) = origin.split_once("://").map(|(_, rest)| rest) else {
            return false;
        };
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
        if host.is_empty() || !host.eq_ignore_ascii_case(&host_of(r)) {
            return false;
        }
        self.allows_host(host)
    }

    /// Go's session: an existing session by id, or a new one for none.
    fn session(&self, id: &str) -> Option<Arc<Session>> {
        let now = Instant::now();
        let mut sessions = self.sessions.lock().expect("sessions");
        sessions
            .retain(|_, s| now.duration_since(*s.last_seen.lock().expect("seen")) <= SESSION_TTL);
        if !id.is_empty() {
            let s = sessions.get(id)?;
            *s.last_seen.lock().expect("seen") = now;
            return Some(s.clone());
        }
        if sessions.len() >= MAX_SESSIONS {
            return None;
        }
        let s = Session::start(&self.opts);
        sessions.insert(s.id.clone(), s.clone());
        Some(s)
    }

    async fn handle(self: Arc<Self>, r: Request<Incoming>, remote: String) -> Response<Body> {
        match r.uri().path() {
            "/mcp" => self.handle_mcp(r, remote).await,
            "/healthz" => self.health(&r, &remote),
            "/metrics" => self.metrics(&r, &remote),
            _ => http_error(StatusCode::NOT_FOUND, "404 page not found"),
        }
    }

    async fn handle_mcp(self: Arc<Self>, r: Request<Incoming>, remote: String) -> Response<Body> {
        self.metrics.requests.fetch_add(1, Ordering::Relaxed);
        if !self.allows_host(&host_of(&r)) || !self.origin_allowed(&r) {
            self.metrics.origin_rejected.fetch_add(1, Ordering::Relaxed);
            self.reject(&r, &remote, "host_or_origin");
            return http_error(StatusCode::FORBIDDEN, "host or origin is not allowed");
        }
        if !authorized(&r, &self.token) {
            self.metrics.unauthorized.fetch_add(1, Ordering::Relaxed);
            self.reject(&r, &remote, "unauthorized");
            let mut resp = http_error(StatusCode::UNAUTHORIZED, "unauthorized");
            resp.headers_mut()
                .insert("WWW-Authenticate", "Bearer".parse().expect("header"));
            return resp;
        }
        let limited = self
            .rate
            .lock()
            .expect("rate")
            .as_mut()
            .map(|l| l.allow(&audit::rate_limit_key(&remote)));
        if let Some((false, retry)) = limited {
            self.metrics.rate_limited.fetch_add(1, Ordering::Relaxed);
            self.reject(&r, &remote, "rate_limited");
            let secs = ((retry.as_secs_f64() + 0.999) as i64).max(1);
            let mut resp = http_error(StatusCode::TOO_MANY_REQUESTS, "rate limit exceeded");
            resp.headers_mut()
                .insert("Retry-After", secs.to_string().parse().expect("header"));
            return resp;
        }
        match *r.method() {
            Method::GET => self.sse(&r),
            Method::POST => self.post(r).await,
            Method::DELETE => {
                let id = header(&r, "mcp-session-id").to_string();
                self.sessions.lock().expect("sessions").remove(&id);
                Response::builder()
                    .status(StatusCode::NO_CONTENT)
                    .body(full(""))
                    .expect("response")
            }
            _ => {
                let mut resp = http_error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
                resp.headers_mut()
                    .insert("Allow", "GET, POST, DELETE".parse().expect("header"));
                resp
            }
        }
    }

    async fn post(&self, r: Request<Incoming>) -> Response<Body> {
        let sid = header(&r, "mcp-session-id").to_string();
        let body = match Limited::new(r.into_body(), MAX_BODY).collect().await {
            Ok(b) => b.to_bytes(),
            Err(_) => {
                return http_error(StatusCode::PAYLOAD_TOO_LARGE, "request body too large");
            }
        };
        let body = String::from_utf8_lossy(&body).trim().to_string();
        if body.is_empty() {
            return http_error(StatusCode::BAD_REQUEST, "empty request");
        }
        let Some(sess) = self.session(&sid) else {
            return http_error(StatusCode::NOT_FOUND, "unknown or exhausted MCP session");
        };
        let with_session = |mut resp: Response<Body>| {
            resp.headers_mut()
                .insert("Mcp-Session-Id", sess.id.parse().expect("header"));
            resp
        };
        let msg: Value = match serde_json::from_str(&body) {
            Ok(v) => v,
            Err(_) => {
                return with_session(http_error(
                    StatusCode::BAD_REQUEST,
                    "invalid JSON-RPC request",
                ));
            }
        };
        if msg["method"].as_str().is_none_or(str::is_empty) {
            return with_session(http_error(
                StatusCode::BAD_REQUEST,
                "invalid JSON-RPC request",
            ));
        }
        let flag = sess.pending.observe(&msg);
        if msg.get("id").is_none_or(Value::is_null) {
            let _ = sess.tx.send((msg, None, flag));
            return with_session(
                Response::builder()
                    .status(StatusCode::ACCEPTED)
                    .body(full(""))
                    .expect("response"),
            );
        }
        let (tx, rx) = oneshot::channel();
        if sess.tx.send((msg, Some(tx), flag)).is_err() {
            return with_session(http_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "session closed",
            ));
        }
        match tokio::time::timeout(Duration::from_secs(300), rx).await {
            Ok(Ok(resp)) => with_session(
                Response::builder()
                    .header("Content-Type", "application/json")
                    .body(full(format!("{resp}\n")))
                    .expect("response"),
            ),
            Ok(Err(_)) => {
                with_session(http_error(StatusCode::REQUEST_TIMEOUT, "request cancelled"))
            }
            Err(_) => with_session(http_error(StatusCode::GATEWAY_TIMEOUT, "request timed out")),
        }
    }

    fn sse(&self, r: &Request<Incoming>) -> Response<Body> {
        let Some(sess) = self.session(header(r, "mcp-session-id")) else {
            return http_error(StatusCode::NOT_FOUND, "unknown or exhausted MCP session");
        };
        let last: u64 = header(r, "last-event-id").parse().unwrap_or(0);
        let mut rx = sess.events.subscribe();
        let replay: Vec<(u64, String)> = sess
            .history
            .lock()
            .expect("history")
            .iter()
            .filter(|(id, _)| *id > last)
            .cloned()
            .collect();
        let event = |id: u64, data: &str| {
            Ok::<_, Infallible>(Frame::data(Bytes::from(format!(
                "id: {id}\nevent: message\ndata: {data}\n\n"
            ))))
        };
        let (tx, out) = tokio::sync::mpsc::channel::<Result<Frame<Bytes>, Infallible>>(64);
        tokio::spawn(async move {
            for (id, data) in replay {
                if tx.send(event(id, &data)).await.is_err() {
                    return;
                }
            }
            if tx
                .send(Ok(Frame::data(Bytes::from_static(b": connected\n\n"))))
                .await
                .is_err()
            {
                return;
            }
            let mut tick = tokio::time::interval(Duration::from_secs(15));
            tick.tick().await;
            loop {
                let frame = tokio::select! {
                    ev = rx.recv() => match ev {
                        Ok((id, data)) => event(id, &data),
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => return,
                    },
                    _ = tick.tick() => Ok(Frame::data(Bytes::from_static(b": keepalive\n\n"))),
                };
                if tx.send(frame).await.is_err() {
                    return;
                }
            }
        });
        let stream = ChannelStream(out);
        Response::builder()
            .header("Mcp-Session-Id", sess.id.as_str())
            .header("Content-Type", "text/event-stream")
            .header("Cache-Control", "no-store")
            .header("Connection", "keep-alive")
            .body(BodyExt::boxed(StreamBody::new(stream)))
            .expect("response")
    }

    fn health(&self, r: &Request<Incoming>, remote: &str) -> Response<Body> {
        if !self.allows_host(&host_of(r)) {
            self.reject(r, remote, "host");
            return http_error(StatusCode::FORBIDDEN, "host is not allowed");
        }
        if r.method() != Method::GET {
            let mut resp = http_error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
            resp.headers_mut()
                .insert("Allow", "GET".parse().expect("header"));
            return resp;
        }
        let active = self.sessions.lock().expect("sessions").len();
        let body = serde_json::json!({
            "activeSessions": active,
            "status": "ok",
            "uptimeSeconds": self.started.elapsed().as_secs(),
        });
        Response::builder()
            .header("Content-Type", "application/json")
            .header("Cache-Control", "no-store")
            .body(full(format!("{body}\n")))
            .expect("response")
    }

    fn metrics(&self, r: &Request<Incoming>, remote: &str) -> Response<Body> {
        if !self.allows_host(&host_of(r)) {
            self.reject(r, remote, "host");
            return http_error(StatusCode::FORBIDDEN, "host is not allowed");
        }
        if !authorized(r, &self.token) {
            self.reject(r, remote, "unauthorized");
            let mut resp = http_error(StatusCode::UNAUTHORIZED, "unauthorized");
            resp.headers_mut()
                .insert("WWW-Authenticate", "Bearer".parse().expect("header"));
            return resp;
        }
        if r.method() != Method::GET {
            let mut resp = http_error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
            resp.headers_mut()
                .insert("Allow", "GET".parse().expect("header"));
            return resp;
        }
        let active = self.sessions.lock().expect("sessions").len();
        let m = &self.metrics;
        let mut b = String::new();
        for (name, help, kind, v) in [
            (
                "krate_mcp_http_requests_total",
                "HTTP requests to /mcp.",
                "counter",
                m.requests.load(Ordering::Relaxed),
            ),
            (
                "krate_mcp_http_unauthorized_total",
                "Requests rejected for missing or invalid credentials.",
                "counter",
                m.unauthorized.load(Ordering::Relaxed),
            ),
            (
                "krate_mcp_http_rate_limited_total",
                "Requests rejected by the rate limiter.",
                "counter",
                m.rate_limited.load(Ordering::Relaxed),
            ),
            (
                "krate_mcp_http_origin_rejected_total",
                "Requests rejected by host or origin checks.",
                "counter",
                m.origin_rejected.load(Ordering::Relaxed),
            ),
            (
                "krate_mcp_sessions_active",
                "Current persistent MCP sessions.",
                "gauge",
                active as i64,
            ),
        ] {
            b.push_str(&format!(
                "# HELP {name} {help}\n# TYPE {name} {kind}\n{name} {v}\n"
            ));
        }
        Response::builder()
            .header("Content-Type", "text/plain; version=0.0.4; charset=utf-8")
            .header("Cache-Control", "no-store")
            .body(full(b))
            .expect("response")
    }
}

/// A body stream over a channel of frames.
struct ChannelStream(tokio::sync::mpsc::Receiver<Result<Frame<Bytes>, Infallible>>);

impl futures_core::Stream for ChannelStream {
    type Item = Result<Frame<Bytes>, Infallible>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

/// Go's ServeHTTP: serves until the process stops.
pub fn serve(opts: Options, addr: &str, token: &str) -> Result<(), String> {
    let (host, _) = addr
        .rsplit_once(':')
        .ok_or_else(|| format!("invalid MCP address {addr:?}: missing port in address"))?;
    if token.is_empty() && !loopback_host(host) {
        return Err(format!(
            "refusing to expose unauthenticated MCP on {addr}; set a bearer token or bind loopback"
        ));
    }
    let svc = Service::new(opts.clone());
    let (limit, window) = svc.policy.rate_limit();
    let state = Arc::new(State {
        opts,
        policy: svc.policy.clone(),
        audit: svc.audit_sink(),
        token: token.to_string(),
        sessions: Mutex::new(HashMap::new()),
        rate: Mutex::new(RateLimiter::new(limit, window)),
        started: Instant::now(),
        metrics: Metrics::default(),
    });
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(|e| format!("listen tcp {addr}: {e}"))?;
        loop {
            let Ok((stream, peer)) = listener.accept().await else {
                continue;
            };
            let state = state.clone();
            tokio::spawn(async move {
                let io = hyper_util::rt::TokioIo::new(stream);
                let svc = hyper::service::service_fn(move |r| {
                    let state = state.clone();
                    let remote = peer.to_string();
                    async move { Ok::<_, Infallible>(state.handle(r, remote).await) }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .timer(hyper_util::rt::TokioTimer::new())
                    .header_read_timeout(Duration::from_secs(10))
                    .serve_connection(io, svc)
                    .await;
            });
        }
    })
}

#[cfg(test)]
mod verify_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn http_sessions_isolate_replay_requests_and_cancellation() {
        let root = tempfile::tempdir().unwrap();
        let opts = Options {
            root: root.path().into(),
            allow_tasks: vec!["browser".into()],
            ..Default::default()
        };
        let a = Session::start(&opts);
        let b = Session::start(&opts);
        let msg = json!({"id":4,"method":"tools/call","params":{"name":"verify_recheck","arguments":{"runId":"missing"}}});
        let flag = a.pending.observe(&msg).unwrap();
        b.pending
            .observe(&json!({"method":"notifications/cancelled","params":{"requestId":4}}));
        assert!(!flag.load(Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        a.tx.send((msg, Some(tx), Some(flag))).unwrap();
        let answer: Value = serde_json::from_str(&rx.blocking_recv().unwrap()).unwrap();
        assert_eq!(answer["result"]["isError"], true);
        assert!(
            answer["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("expired")
        );
    }
}
