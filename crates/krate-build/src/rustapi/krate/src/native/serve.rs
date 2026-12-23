//! The program: answers the shell over a private socket. The protocol is in
//! `packages/native/PROTOCOL.md`.

use std::collections::HashMap;
use std::convert::Infallible;
use std::future::{Future, poll_fn};
use std::io::{Read, Write};
use std::pin::{Pin, pin};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_core::Stream;
use hyper::body::{Body, Bytes, Incoming};
use hyper::header::{CONTENT_TYPE, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, StatusCode};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use tokio::task::{AbortHandle, JoinSet};

use super::ctx::{Alive, Args, Ctx};
use super::guard::{self, Guarded};
use super::signal::Signal;
use crate::listen::{Io, Listener, parent_gone, terminated};
use crate::transport::{Endpoint, SOCKET_ENV, TOKEN_ENV, TOKEN_HEADER};
use crate::wire::{Frame, MAX_FRAME, Payload, WireError};
use crate::{Error, Result};

type Answer<T> = Pin<Box<dyn Future<Output = Result<T>> + Send>>;
/// The encoded values of a stream or a signal.
pub type Values = Pin<Box<dyn Stream<Item = Result<Payload>> + Send>>;
pub type Init = fn() -> Answer<()>;

/// What the page can call or read.
pub enum Export {
    Func(fn(Ctx, Args) -> Answer<Payload>),
    Stream(fn(Ctx, Args) -> Answer<Values>),
    Signal(fn() -> Values),
}

/// By their ids.
pub type Exports = &'static [(&'static str, Export)];

/// A stream that was started and not opened yet ends after this.
const STREAM_TTL: Duration = Duration::from_secs(30);
const MAX_NAMES: usize = 256;
const WINDOW_HEADER: &str = "x-krate-window";
const FRAMES: &str = "application/x-krate-frames";
/// Runs the functions that stdin lists and ends, for the build.
const BAKE: &str = "--krate-bake";
/// Goes before the results, because the code may print too.
const BAKED: &str = "\u{1}krate-baked ";

/// Code that is not async may block, so it gets a thread for that.
pub async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    match tokio::task::spawn_blocking(move || guard::run(work)).await {
        Ok(done) => done?,
        Err(_) => Err(Error::new("canceled", "the program ends")),
    }
}

struct Encoded<S, F> {
    from: Pin<Box<S>>,
    encode: F,
}

impl<S, F> Unpin for Encoded<S, F> {}

impl<S: Stream, F: FnMut(S::Item) -> Result<Payload>> Stream for Encoded<S, F> {
    type Item = Result<Payload>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        match this.from.as_mut().poll_next(cx) {
            Poll::Ready(Some(item)) => Poll::Ready(Some((this.encode)(item))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// The values of a stream, each made by `encode`.
pub fn values<S, F>(from: S, encode: F) -> Values
where
    S: Stream + Send + 'static,
    F: FnMut(S::Item) -> Result<Payload> + Send + 'static,
{
    Box::pin(Encoded {
        from: Box::pin(from),
        encode,
    })
}

struct Followed<T: 'static>(super::signal::Watch<'static, T>);

impl<T: Serialize + Send> Stream for Followed<T> {
    type Item = Result<Payload>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_with(cx, |v| {
            Some(Payload::encode(v).map_err(|e| Error::new("bad_result", e.to_string())))
        })
    }
}

impl<T: Serialize + Send> Signal<T> {
    /// The encoded values, for the generated program. A method, so that it is
    /// found through a `LazyLock`.
    #[doc(hidden)]
    pub fn __values(&'static self) -> Values {
        Box::pin(Followed(self.watch()))
    }
}

/// A frame in the body of a response.
type Chunk = Bytes;

/// The body of a response. Dropping it, which happens when the shell closes
/// the connection, ends what makes it.
struct Frames(Pin<Box<dyn Stream<Item = Chunk> + Send>>);

impl Body for Frames {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<hyper::body::Frame<Bytes>, Infallible>>> {
        let next = self.0.as_mut().poll_next(cx);
        next.map(|c| c.map(|c| Ok(hyper::body::Frame::data(c))))
    }
}

/// A stream of a function that is asked for each item.
struct From<F>(F);

impl<F: FnMut(&mut Context<'_>) -> Poll<Option<Chunk>> + Unpin> Stream for From<F> {
    type Item = Chunk;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Chunk>> {
        (self.0)(cx)
    }
}

type Response = hyper::Response<Frames>;

fn frames(
    status: StatusCode,
    next: impl FnMut(&mut Context<'_>) -> Poll<Option<Chunk>> + Unpin + Send + 'static,
) -> Response {
    let mut r = hyper::Response::new(Frames(Box::pin(From(next))));
    *r.status_mut() = status;
    let kind = HeaderValue::from_static(FRAMES);
    r.headers_mut().insert(CONTENT_TYPE, kind);
    r
}

fn one(status: StatusCode, frame: Option<Frame>) -> Response {
    let mut chunk = frame.map(|f| f.encode());
    frames(status, move |_| Poll::Ready(chunk.take()))
}

fn error_payload(e: &Error) -> Payload {
    #[derive(Serialize)]
    struct Wire<'e> {
        code: &'e str,
        message: String,
        data: Option<&'e serde_json::Value>,
    }
    let wire = Wire {
        code: e.code(),
        message: e.to_string(),
        data: e.data(),
    };
    Payload::encode(&wire).unwrap_or_else(|_| Payload::null())
}

fn refuse(status: StatusCode, code: &'static str, why: impl std::fmt::Display) -> Response {
    let e = Error::new(code, why.to_string());
    one(status, Some(Frame::with_key("error", &error_payload(&e))))
}

struct Call {
    id: i64,
    name: String,
    args: Payload,
}

fn parse_calls(frame: &Frame) -> Result<Vec<Call>, WireError> {
    let mut calls = Vec::new();
    let mut reader = frame.reader();
    reader.object(|r, key| {
        if key != "calls" {
            return r.skip().map(drop);
        }
        r.array(|r| {
            let (mut id, mut name, mut args) = (None, None, Payload::no_args());
            r.object(|r, key| {
                match key {
                    "id" => id = Some(r.int()?),
                    "fn" => name = Some(r.string()?.into_owned()),
                    "args" => args = frame.part(r.skip()?),
                    _ => {
                        r.skip()?;
                    }
                }
                Ok(())
            })?;
            let (Some(id), Some(name)) = (id, name) else {
                return Err(WireError("a call needs id and fn".into()));
            };
            calls.push(Call { id, name, args });
            Ok(())
        })
    })?;
    reader.finish()?;
    Ok(calls)
}

fn parse_cancel(frame: &Frame) -> Result<(Vec<i64>, Vec<String>), WireError> {
    let (mut ids, mut streams) = (Vec::new(), Vec::new());
    let mut reader = frame.reader();
    reader.object(|r, key| match key {
        "ids" => r.array(|r| r.int().map(|i| ids.push(i))),
        "streams" => r.array(|r| r.string().map(|s| streams.push(s.into_owned()))),
        _ => r.skip().map(drop),
    })?;
    reader.finish()?;
    Ok((ids, streams))
}

/// A stream that waits for its reader, with what tells its code that nobody
/// reads.
struct Parked {
    values: Values,
    alive: Alive,
}

struct Server {
    exports: HashMap<&'static str, &'static Export>,
    /// Asked of every request on a port.
    endpoint: Endpoint,
    parked: Mutex<(u64, HashMap<String, Parked>)>,
    /// The running calls by window and id, to cancel them.
    calls: Mutex<HashMap<(String, i64), AbortHandle>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The key that names the export in the table, which lives as long as the
/// program.
fn find<'s>(server: &'s Server, name: &str) -> Option<(&'static str, &'s Export)> {
    let (name, export) = server.exports.get_key_value(name)?;
    Some((name, export))
}

impl Server {
    async fn answer(self: Arc<Self>, r: hyper::Request<Incoming>) -> Response {
        let token = r.headers().get(TOKEN_HEADER).map(HeaderValue::as_bytes);
        if !self.endpoint.admits(token) {
            return refuse(StatusCode::UNAUTHORIZED, "unauthorized", "wrong token");
        }
        let window = r.headers().get(WINDOW_HEADER);
        let window = window.and_then(|w| w.to_str().ok()).unwrap_or("");
        let window = window.to_owned();
        let path = r.uri().path().to_owned();
        match (r.method(), path.as_str()) {
            (&Method::POST, "/__krate/call") => {
                let body = read(r.into_body()).await;
                match body.and_then(|f| parse_calls(&f)) {
                    Ok(calls) => self.call(&window, calls),
                    Err(e) => refuse(StatusCode::BAD_REQUEST, "bad_request", e),
                }
            }
            (&Method::POST, "/__krate/cancel") => {
                let body = read(r.into_body()).await;
                match body.and_then(|f| parse_cancel(&f)) {
                    Ok((ids, streams)) => {
                        for id in ids {
                            if let Some(call) = lock(&self.calls).get(&(window.clone(), id)) {
                                call.abort();
                            }
                        }
                        for id in streams {
                            lock(&self.parked).1.remove(&id);
                        }
                        one(StatusCode::NO_CONTENT, None)
                    }
                    Err(e) => refuse(StatusCode::BAD_REQUEST, "bad_request", e),
                }
            }
            (&Method::GET, "/__krate/signals") => self.signals(r.uri().query().unwrap_or("")),
            (&Method::GET, path) if path.starts_with("/__krate/stream/") => {
                self.stream(&path["/__krate/stream/".len()..])
            }
            _ => refuse(StatusCode::NOT_FOUND, "not_found", "no such path"),
        }
    }

    /// Runs calls, each on its own, and answers them as they finish.
    fn call(self: Arc<Self>, window: &str, calls: Vec<Call>) -> Response {
        // Dropping the set ends what still runs.
        let mut running = JoinSet::new();
        let mut waiting = HashMap::new();
        for call in calls {
            let key = (window.to_owned(), call.id);
            let task = self.clone().run(key.0.clone(), call);
            let handle = running.spawn(task);
            waiting.insert(handle.id(), key.clone());
            lock(&self.calls).insert(key, handle);
        }
        let mut waiting = Waiting(self, waiting);
        frames(StatusCode::OK, move |cx| {
            running.poll_join_next_with_id(cx).map(|done| {
                let (id, frame) = match done? {
                    Ok((id, frame)) => (id, Some(frame)),
                    Err(e) => (e.id(), None),
                };
                let key = waiting.done(id)?;
                let frame = frame.unwrap_or_else(|| {
                    let e = Error::new("canceled", "context canceled");
                    Frame::with_id(key.1, "err", &error_payload(&e))
                });
                Some(frame.encode())
            })
        })
    }

    async fn run(self: Arc<Self>, window: String, call: Call) -> Frame {
        let done = Guarded(Box::pin(self.clone().result(window, &call))).await;
        match done {
            Ok((key, value)) => Frame::with_id(call.id, key, &value),
            Err(e) => Frame::with_id(call.id, "err", &error_payload(&e)),
        }
    }

    async fn result(
        self: Arc<Self>,
        window: String,
        call: &Call,
    ) -> Result<(&'static str, Payload)> {
        let Some((name, export)) = find(&self, &call.name) else {
            let message = format!("no such function {:?}", call.name);
            return Err(Error::new("not_found", message));
        };
        let args = Args::read(name, &call.args)?;
        let (ctx, alive) = Ctx::new(&window);
        match export {
            Export::Func(f) => {
                let value = f(ctx, args).await?;
                drop(alive);
                Ok(("ok", value))
            }
            Export::Stream(f) => {
                let values = f(ctx, args).await?;
                let id = self.park(Parked { values, alive });
                // The id is plain ASCII.
                Ok(("stream", Payload::from_json(format!("\"{id}\""))))
            }
            Export::Signal(_) => Err(Error::new("not_found", format!("{name} is a signal"))),
        }
    }

    fn park(self: &Arc<Self>, stream: Parked) -> String {
        let id = {
            let mut parked = lock(&self.parked);
            parked.0 += 1;
            let id = format!("s{}", parked.0);
            parked.1.insert(id.clone(), stream);
            id
        };
        let (server, late) = (Arc::downgrade(self), id.clone());
        tokio::spawn(async move {
            tokio::time::sleep(STREAM_TTL).await;
            if let Some(server) = server.upgrade() {
                let old = lock(&server.parked).1.remove(&late);
                drop(old);
            }
        });
        id
    }

    fn stream(&self, id: &str) -> Response {
        let Some(mut stream) = lock(&self.parked).1.remove(id) else {
            let why = "unknown or already opened stream";
            return refuse(StatusCode::NOT_FOUND, "not_found", why);
        };
        let mut open = true;
        frames(StatusCode::OK, move |cx| {
            let _ = &stream.alive;
            if !open {
                return Poll::Ready(None);
            }
            let next = guard::run(|| stream.values.as_mut().poll_next(cx));
            let frame = match next {
                Ok(Poll::Pending) => return Poll::Pending,
                Ok(Poll::Ready(Some(Ok(v)))) => Frame::with_key("v", &v),
                Ok(Poll::Ready(None)) => {
                    open = false;
                    Frame::from_json("{\"end\":true}")
                }
                Ok(Poll::Ready(Some(Err(e)))) | Err(e) => {
                    open = false;
                    Frame::with_key("err", &error_payload(&e))
                }
            };
            Poll::Ready(Some(frame.encode()))
        })
    }

    fn signals(&self, query: &str) -> Response {
        let names = query.split('&').find_map(|p| p.strip_prefix("names="));
        let names = unescape(names.unwrap_or(""));
        let names: Vec<&str> = names.split(',').filter(|n| !n.is_empty()).collect();
        if names.is_empty() || names.len() > MAX_NAMES {
            let why = format!("names must list 1 to {MAX_NAMES} signals");
            return refuse(StatusCode::BAD_REQUEST, "bad_request", why);
        }
        let mut errors = Vec::new();
        let mut open: Vec<(&'static str, Values)> = Vec::new();
        for name in names {
            match find(self, name) {
                Some((name, Export::Signal(f))) => match guard::run(f) {
                    Ok(values) => open.push((name, values)),
                    Err(e) => errors.push(Frame::for_signal(name, "err", &error_payload(&e))),
                },
                _ => {
                    let e = Error::new("not_found", format!("no such signal {name:?}"));
                    errors.push(Frame::for_signal(name, "err", &error_payload(&e)));
                }
            }
        }
        // The one that is asked first, so that a busy signal lets others through.
        let mut first = 0;
        frames(StatusCode::OK, move |cx| {
            if let Some(e) = errors.pop() {
                return Poll::Ready(Some(e.encode()));
            }
            if open.is_empty() {
                return Poll::Ready(None);
            }
            for n in 0..open.len() {
                let at = (first + n) % open.len();
                let (name, values) = &mut open[at];
                if let Ok(Poll::Ready(Some(value))) = guard::run(|| values.as_mut().poll_next(cx)) {
                    first = at + 1;
                    let frame = match &value {
                        Ok(v) => Frame::for_signal(name, "v", v),
                        Err(e) => Frame::for_signal(name, "err", &error_payload(e)),
                    };
                    return Poll::Ready(Some(frame.encode()));
                }
            }
            Poll::Pending
        })
    }
}

/// The calls of a response that are not answered yet.
struct Waiting(Arc<Server>, HashMap<tokio::task::Id, (String, i64)>);

impl Waiting {
    fn done(&mut self, id: tokio::task::Id) -> Option<(String, i64)> {
        let key = self.1.remove(&id)?;
        lock(&self.0.calls).remove(&key);
        Some(key)
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let mut calls = lock(&self.0.calls);
        for key in self.1.values() {
            calls.remove(key);
        }
    }
}

async fn read(body: Incoming) -> Result<Frame, WireError> {
    let mut body = pin!(body);
    let mut all = Vec::new();
    while let Some(part) = poll_fn(|cx| body.as_mut().poll_frame(cx)).await {
        let part = part.map_err(|e| WireError(e.to_string()))?;
        if let Ok(data) = part.into_data() {
            all.extend_from_slice(&data);
        }
        if all.len() > MAX_FRAME {
            return Err(WireError("the frame is too large".into()));
        }
    }
    Frame::parse(all.into())
}

fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = bytes.get(at + 1..at + 3).filter(|_| bytes[at] == b'%');
        let hex = hex.and_then(|h| std::str::from_utf8(h).ok());
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(b) => {
                out.push(b);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    let cores = std::thread::available_parallelism().map_or(2, usize::from);
    tokio::runtime::Builder::new_multi_thread()
        // Each has a stack and an arena; blocking code has threads of its own.
        .worker_threads(cores.clamp(2, 4))
        .thread_name("krate-host")
        .enable_all()
        .build()
}

/// Runs the program: serves until the shell asks it to stop or is gone.
pub fn serve(exports: Exports, init: Option<Init>) -> ExitCode {
    let bake = std::env::args().nth(1).is_some_and(|a| a == BAKE);
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("the Rust host cannot start: {e}");
            return ExitCode::FAILURE;
        }
    };
    let done = rt.block_on(async {
        if bake {
            self::bake(exports).await
        } else {
            run(exports, init).await
        }
    });
    rt.shutdown_background();
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

async fn listen(address: &str) -> std::io::Result<(Listener, Endpoint, String)> {
    let endpoint = Endpoint::parse(address).map_err(std::io::Error::other)?;
    match endpoint {
        #[cfg(unix)]
        Endpoint::Unix(path) => {
            let _ = std::fs::remove_file(&path);
            let l = tokio::net::UnixListener::bind(&path)?;
            Ok((Listener::Unix(l), Endpoint::Unix(path), "ready".into()))
        }
        #[cfg(not(unix))]
        Endpoint::Unix(_) => Err(std::io::ErrorKind::Unsupported.into()),
        Endpoint::Tcp { .. } => {
            let token = std::env::var(TOKEN_ENV).unwrap_or_default();
            if token.is_empty() {
                return Err(std::io::Error::other(format!("{TOKEN_ENV} is not set")));
            }
            let (l, port) = Listener::loopback().await?;
            let addr = (std::net::Ipv4Addr::LOCALHOST, port).into();
            let ready = format!("ready tcp:{addr}");
            Ok((l, Endpoint::Tcp { addr, token }, ready))
        }
    }
}

async fn run(exports: Exports, init: Option<Init>) -> Result<(), String> {
    let Ok(address) = std::env::var(SOCKET_ENV) else {
        return Err("This program runs the host code of an app. The app starts it.".into());
    };
    let mut gone = parent_gone();
    if let Some(init) = init {
        let made = Guarded(Box::pin(async move { init().await }));
        tokio::select! {
            made = made => made.map_err(|e| format!("init in src/_state.rs failed: {e}"))?,
            _ = gone.changed() => return Ok(()),
        }
    }
    let (listener, endpoint, ready) = listen(&address)
        .await
        .map_err(|e| format!("the Rust host cannot listen: {e}"))?;
    let server = Arc::new(Server {
        exports: exports.iter().map(|(id, e)| (*id, e)).collect(),
        endpoint,
        parked: Mutex::default(),
        calls: Mutex::default(),
    });
    {
        let mut out = std::io::stdout().lock();
        // On a line of its own, whatever `init` printed.
        let _ = writeln!(out, "{ready}").and_then(|()| out.flush());
    }
    let mut terminate = pin!(terminated());
    loop {
        tokio::select! {
            () = &mut terminate => break,
            _ = gone.changed() => break,
            conn = listener.accept() => match conn {
                Ok(io) => drop(tokio::spawn(connection(io, server.clone()))),
                // Out of file descriptors: accepting at once fails again.
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            },
        }
    }
    if let Endpoint::Unix(path) = &server.endpoint {
        let _ = std::fs::remove_file(path);
    }
    crate::state::finish(Duration::from_millis(1500)).await;
    Ok(())
}

async fn connection(io: Box<dyn Io>, server: Arc<Server>) {
    let service = service_fn(move |r| {
        let server = server.clone();
        async move { Ok::<_, Infallible>(server.answer(r).await) }
    });
    // An error is a shell that left.
    let _ = http1::Builder::new()
        .serve_connection(TokioIo::new(io), service)
        .await;
}

/// Calls the functions of the build and writes their values.
async fn bake(exports: Exports) -> Result<(), String> {
    #[derive(Deserialize)]
    struct Asked {
        id: String,
        args: Box<serde_json::value::RawValue>,
    }
    #[derive(Serialize, Default)]
    struct Baked {
        #[serde(skip_serializing_if = "Option::is_none")]
        ok: Option<Box<serde_json::value::RawValue>>,
        code: String,
        err: String,
    }
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| e.to_string())?;
    let asked: Vec<Asked> = serde_json::from_str(&input).map_err(|e| e.to_string())?;
    let mut all = Vec::new();
    for a in asked {
        let found = exports.iter().find(|(id, _)| *id == a.id);
        let done = Guarded(Box::pin(async {
            let Some((id, Export::Func(f))) = found else {
                return Err(Error::new("not_found", "no such function"));
            };
            let (ctx, _alive) = Ctx::new("");
            f(
                ctx,
                Args::read(id, &Payload::from_json(a.args.get().to_owned()))?,
            )
            .await
        }));
        all.push(match done.await {
            Ok(p) if !p.blobs().is_empty() => Baked {
                code: "bad_result".into(),
                err: "bytes cannot be part of the page".into(),
                ..Baked::default()
            },
            Ok(p) => Baked {
                ok: serde_json::value::RawValue::from_string(p.json().to_owned()).ok(),
                ..Baked::default()
            },
            Err(e) => Baked {
                code: e.code().to_owned(),
                err: e.to_string(),
                ..Baked::default()
            },
        });
    }
    let text = serde_json::to_string(&all).map_err(|e| e.to_string())?;
    let mut out = std::io::stdout().lock();
    writeln!(out, "\n{BAKED}{text}")
        .and_then(|()| out.flush())
        .map_err(|e| e.to_string())
}
