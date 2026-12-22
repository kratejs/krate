//! The host process: answers the Krate server over a private socket. The
//! server has matched the route already; its number and parameters come in
//! headers, with a secret only that server knows.

use std::convert::Infallible;
use std::future::Future;
use std::io::Write;
use std::panic::AssertUnwindSafe;
use std::pin::Pin;
use std::process::ExitCode;
use std::sync::OnceLock;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll};
use std::time::Duration;

use hyper::body::Incoming;
use hyper::header::{ALLOW, HeaderMap};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::sync::{mpsc, watch};

use crate::response::ResponseBody;
use crate::{Error, IntoResponse, Request, Response, Result};

type HandlerFuture = Pin<Box<dyn Future<Output = Response> + Send>>;
pub type Handler = fn(Request, String) -> HandlerFuture;
/// A route's handlers by method; an empty method takes any other.
pub type Route = &'static [(&'static str, Handler)];
pub type Init = fn() -> Pin<Box<dyn Future<Output = Result<()>> + Send>>;

pub fn async0<F, Fut>(handler: F, _req: Request, what: String) -> HandlerFuture
where
    F: FnOnce() -> Fut,
    Fut: Future<Output: IntoResponse> + Send + 'static,
{
    let run = handler();
    Box::pin(async move { run.await.respond(&what) })
}

pub fn async1<F, Fut>(handler: F, req: Request, what: String) -> HandlerFuture
where
    F: FnOnce(Request) -> Fut,
    Fut: Future<Output: IntoResponse> + Send + 'static,
{
    let run = handler(req);
    Box::pin(async move { run.await.respond(&what) })
}

pub fn sync0<F, R>(handler: F, _req: Request, what: String) -> HandlerFuture
where
    F: FnOnce() -> R + Send + 'static,
    R: IntoResponse,
{
    blocking(move || handler().respond(&what))
}

pub fn sync1<F, R>(handler: F, req: Request, what: String) -> HandlerFuture
where
    F: FnOnce(Request) -> R + Send + 'static,
    R: IntoResponse,
{
    blocking(move || handler(req).respond(&what))
}

/// Handlers that are not async may block, so they get a thread for it.
fn blocking(run: impl FnOnce() -> Response + Send + 'static) -> HandlerFuture {
    Box::pin(async move {
        match tokio::task::spawn_blocking(run).await {
            Ok(r) => r,
            Err(e) => match e.try_into_panic() {
                Ok(p) => std::panic::resume_unwind(p),
                Err(_) => Response::new(503),
            },
        }
    })
}

/// A panic in a handler is a 500, as a returned error is.
struct Caught(HandlerFuture);

impl Future for Caught {
    type Output = std::thread::Result<Response>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let f = &mut self.0;
        match std::panic::catch_unwind(AssertUnwindSafe(|| f.as_mut().poll(cx))) {
            Ok(p) => p.map(Ok),
            Err(p) => Poll::Ready(Err(p)),
        }
    }
}

/// Whether `krate dev` runs this process: errors are shown to the client.
pub(crate) fn dev() -> bool {
    static DEV: OnceLock<bool> = OnceLock::new();
    *DEV.get_or_init(|| std::env::var("KRATE_API_HOST_DEV").is_ok_and(|v| v == "1"))
}

const SECRET: &str = "x-krate-host-secret";
const ROUTE: &str = "x-krate-host-route";
const PARAMS: &str = "x-krate-host-params";

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// The route's number and parameters, taken out of the headers.
fn target(headers: &mut HeaderMap, secret: &str) -> Option<(usize, Vec<(String, String)>)> {
    let sent = headers.remove(SECRET)?;
    if !same(sent.as_bytes(), secret.as_bytes()) {
        return None;
    }
    let route = headers.remove(ROUTE)?.to_str().ok()?.parse().ok()?;
    let params = match headers.remove(PARAMS) {
        Some(p) => crate::values::pairs(p.to_str().ok()?),
        None => Vec::new(),
    };
    Some((route, params))
}

async fn answer(
    routes: &'static [Route],
    secret: &'static str,
    req: hyper::Request<Incoming>,
) -> hyper::Response<ResponseBody> {
    let (mut parts, body) = req.into_parts();
    let what = format!("{} {}", parts.method, parts.uri.path());
    let Some((route, params)) = target(&mut parts.headers, secret) else {
        return Response::new(403).finish(&what);
    };
    let route = routes.get(route).copied().unwrap_or_default();
    let find = |m: &str| route.iter().find(|(n, _)| *n == m).map(|(_, h)| *h);
    let method = parts.method.as_str();
    let handler = find(method)
        .or_else(|| find("GET").filter(|_| method == "HEAD"))
        .or_else(|| find(""));
    let Some(handler) = handler else {
        let allow: Vec<_> = route.iter().map(|(n, _)| *n).collect();
        return Error::new(405, "Method Not Allowed")
            .respond(&what)
            .header(ALLOW.as_str(), allow.join(", "))
            .finish(&what);
    };
    let req = Request::from_parts(parts, params, body);
    let name = what.clone();
    let run = async move { handler(req, name).await };
    match Caught(Box::pin(run)).await {
        Ok(r) => r.finish(&what),
        Err(p) => {
            let text = p
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| p.downcast_ref::<&str>().copied())
                .unwrap_or("no message");
            Error::internal(format!("the handler panicked: {text}"))
                .respond(&what)
                .finish(&what)
        }
    }
}

enum Listener {
    #[cfg(unix)]
    Unix(tokio::net::UnixListener),
    Tcp(tokio::net::TcpListener),
}

impl Listener {
    async fn bind() -> std::io::Result<(Listener, u16)> {
        #[cfg(unix)]
        if let Some(path) = std::env::var_os("KRATE_API_HOST_SOCKET") {
            return Ok((Listener::Unix(tokio::net::UnixListener::bind(path)?), 0));
        }
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let port = l.local_addr()?.port();
        Ok((Listener::Tcp(l), port))
    }
}

/// Serves until the parent process asks it to stop (SIGTERM) or is gone
/// (stdin closes).
pub fn serve(routes: &'static [Route], init: Option<Init>) -> ExitCode {
    let secret: &'static str = match std::env::var("KRATE_API_HOST_SECRET") {
        Ok(s) if !s.is_empty() => s.leak(),
        _ => {
            eprintln!("This program runs the site's Rust API routes. Krate starts it.");
            return ExitCode::FAILURE;
        }
    };
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("  [krate] the Rust API host cannot start: {e}");
            return ExitCode::FAILURE;
        }
    };
    let code = rt.block_on(run(routes, init, secret));
    rt.shutdown_background();
    code
}

async fn run(routes: &'static [Route], init: Option<Init>, secret: &'static str) -> ExitCode {
    let (stop, mut stopped) = watch::channel(false);
    // A blocking read: tokio's stdin would hold the shutdown.
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        let _ = stop.send(true);
    });
    if let Some(init) = init
        && let Err(e) = init().await
    {
        eprintln!("  [krate] init in src/api/_state.rs failed: {e}");
        return ExitCode::FAILURE;
    }
    let listener = match Listener::bind().await {
        Ok((l, port)) => {
            println!("KRATE_API_HOST_READY {port}");
            let _ = std::io::stdout().flush();
            l
        }
        Err(e) => {
            eprintln!("  [krate] the Rust API host cannot listen: {e}");
            return ExitCode::FAILURE;
        }
    };
    // Every connection holds a sender: the channel closes with the last one.
    let (open, mut closed) = mpsc::channel::<()>(1);
    let terminate = terminated();
    tokio::pin!(terminate);
    loop {
        tokio::select! {
            _ = &mut terminate => break,
            _ = stopped.changed() => break,
            conn = accept(&listener) => match conn {
                Ok(io) => {
                    let (open, stopped) = (open.clone(), stopped.clone());
                    tokio::spawn(connection(io, routes, secret, stopped, open));
                }
                // Out of file descriptors: accepting at once fails again.
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            },
        }
    }
    drop(open);
    let end = tokio::time::Instant::now() + Duration::from_secs(4);
    let _ = tokio::time::timeout_at(end, closed.recv()).await;
    while crate::state::RUNNING.load(Ordering::SeqCst) > 0 && tokio::time::Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    ExitCode::SUCCESS
}

trait Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin> Io for T {}

async fn accept(l: &Listener) -> std::io::Result<Box<dyn Io>> {
    Ok(match l {
        #[cfg(unix)]
        Listener::Unix(l) => Box::new(l.accept().await?.0),
        Listener::Tcp(l) => {
            let s = l.accept().await?.0;
            let _ = s.set_nodelay(true);
            Box::new(s)
        }
    })
}

async fn connection(
    io: Box<dyn Io>,
    routes: &'static [Route],
    secret: &'static str,
    mut stopped: watch::Receiver<bool>,
    _open: mpsc::Sender<()>,
) {
    let service =
        service_fn(
            move |req| async move { Ok::<_, Infallible>(answer(routes, secret, req).await) },
        );
    let conn = http1::Builder::new().serve_connection(TokioIo::new(io), service);
    tokio::pin!(conn);
    tokio::select! {
        _ = conn.as_mut() => return,
        _ = stopped.changed() => conn.as_mut().graceful_shutdown(),
    }
    let _ = conn.await;
}

#[cfg(unix)]
async fn terminated() {
    use tokio::signal::unix::{SignalKind, signal};
    match signal(SignalKind::terminate()) {
        Ok(mut s) => {
            s.recv().await;
        }
        Err(_) => std::future::pending().await,
    }
}

/// Elsewhere the parent closes stdin.
#[cfg(not(unix))]
async fn terminated() {
    std::future::pending().await
}
