//! The app origin: static files, the call endpoint, streams and signals, as
//! `packages/native/PROTOCOL.md` describes them.

mod assets;
mod call;
pub(crate) mod panic;
mod signals;
mod stream;
mod upstream;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use http::{HeaderName, HeaderValue, Method, StatusCode, header};
use krate_native_platform::{Body, Handler, Request, Response, ResponseFuture};
use krate_native_proto::HostError;
use krate_native_proto::route::RouteMatcher;
use krate_native_proto::wire::{Frame, Payload};
use tokio::sync::mpsc;

pub use assets::{Asset, Assets, DirAssets};
pub use panic::{Panicked, guard};
pub use upstream::Upstream;

use crate::registry::{Caller, Registry};

/// Prerendered pages carry inline module scripts and inline styles, so both
/// stay allowed; everything else is limited to the app origin.
pub const DEFAULT_CSP: &str = "default-src 'self'; \
    script-src 'self' 'unsafe-inline'; \
    style-src 'self' 'unsafe-inline'; \
    connect-src 'self'; \
    img-src 'self' data: blob:; \
    font-src 'self' data:; \
    object-src 'none'; \
    base-uri 'self'; \
    form-action 'self'; \
    frame-ancestors 'none'";

pub const FRAMES: &str = "application/x-krate-frames";
/// Names the window of a request where no native view does.
pub const WINDOW_HEADER: &str = "x-krate-window";

const STREAM_TTL: Duration = Duration::from_secs(30);

/// Tells which window or view a request really came from, or `None` when the
/// platform attached no view to it.
pub type Identify = dyn Fn(&Request) -> Option<Arc<str>> + Send + Sync;

pub struct Options {
    pub registry: Arc<Registry>,
    pub assets: Option<Arc<dyn Assets>>,
    /// Has the pages instead of `assets` while an app is developed.
    pub upstream: Option<Upstream>,
    pub fallbacks: RouteMatcher,
    /// Puts panic messages and stacks in the errors a page sees.
    pub dev: bool,
    /// Skips the permission checks: for the private socket of the app's own
    /// child processes.
    pub trusted: bool,
    pub identify: Option<Box<Identify>>,
    /// Receives host traffic for the dev inspector. Must be quick.
    pub observe: Option<Box<dyn Fn(Event) + Send + Sync>>,
}

impl Options {
    pub fn new(registry: Arc<Registry>) -> Self {
        Self {
            registry,
            assets: None,
            upstream: None,
            fallbacks: RouteMatcher::default(),
            dev: false,
            trusted: false,
            identify: None,
            observe: None,
        }
    }
}

/// One piece of host traffic.
#[derive(Debug, Clone)]
pub struct Event {
    /// `call`, `stream-open`, `stream-end`, `signal-open` or `signal`.
    pub kind: &'static str,
    /// The call's id, 0 for signals.
    pub id: i64,
    pub name: String,
    pub window: Arc<str>,
    pub time: SystemTime,
    /// How long a call ran or a stream was open.
    pub duration: Duration,
    pub error: Option<HostError>,
}

/// The window a request belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Identity {
    window: Arc<str>,
    /// The platform vouches for it. Otherwise it is what the page claims.
    native: bool,
}

pub struct Server {
    options: Options,
    calls: call::Calls,
    streams: stream::Streams,
}

impl Server {
    pub fn new(options: Options) -> Arc<Self> {
        Arc::new(Self {
            options,
            calls: Default::default(),
            streams: Default::default(),
        })
    }

    fn identity(&self, r: &Request) -> Identity {
        if let Some(window) = self.options.identify.as_ref().and_then(|f| f(r)) {
            return Identity {
                window,
                native: true,
            };
        }
        Identity {
            window: r.header(WINDOW_HEADER).unwrap_or_default().into(),
            native: false,
        }
    }

    fn caller<'a>(&self, identity: &'a Identity) -> Caller<'a> {
        if self.options.trusted {
            Caller::Trusted
        } else {
            Caller::Scoped(&identity.window)
        }
    }

    fn observe(&self, event: impl FnOnce() -> Event) {
        if let Some(f) = &self.options.observe {
            f(event());
        }
    }

    async fn serve(self: Arc<Self>, r: Request) -> Response {
        let path = r.path().to_owned();
        let Some(op) = path.strip_prefix("/__krate/") else {
            return match self.options.upstream {
                Some(pages) => pages.forward(&r).await,
                None => self.serve_static(&r).await,
            };
        };
        let (allowed, get) = match op {
            "call" | "cancel" => ("POST", false),
            "signals" => ("GET", true),
            _ if op.starts_with("stream/") => ("GET", true),
            // The overlay of the pages asks the server that made them.
            _ => {
                return match self.options.upstream {
                    Some(pages) => pages.forward(&r).await,
                    None => not_found(),
                };
            }
        };
        if r.method != if get { Method::GET } else { Method::POST } {
            return Response::wrong_method(allowed);
        }
        match op {
            "call" => self.call(r).await,
            "cancel" => self.cancel(&r),
            "signals" => self.signals(r),
            _ => self.open_stream(&r, op.trim_start_matches("stream/")),
        }
    }
}

impl Handler for Server {
    fn handle(self: Arc<Self>, request: Request) -> ResponseFuture {
        Box::pin(async move {
            self.serve(request)
                .await
                .header(
                    header::CONTENT_SECURITY_POLICY,
                    HeaderValue::from_static(DEFAULT_CSP),
                )
                .header(
                    HeaderName::from_static("x-content-type-options"),
                    HeaderValue::from_static("nosniff"),
                )
        })
    }
}

fn not_found() -> Response {
    Response::text(StatusCode::NOT_FOUND, "404 page not found\n")
}

/// The wire form `{"code", "message", "data"}` of an error.
fn error_payload(e: &HostError) -> Payload {
    let mut json = String::from("{\"code\":");
    krate_native_proto::wire::write_string(&mut json, &e.code);
    json.push_str(",\"message\":");
    krate_native_proto::wire::write_string(&mut json, &e.message);
    json.push_str(",\"data\":");
    match e.data.as_ref().map(serde_json::to_string) {
        Some(Ok(data)) => json.push_str(&data),
        _ => json.push_str("null"),
    }
    json.push('}');
    Payload::from_json(json)
}

/// Refuses a whole request, as opposed to a call in it.
fn refuse(status: StatusCode, e: &HostError) -> Response {
    let frame = Frame::with_key("error", &error_payload(e));
    Response::full(status, FRAMES, frame.encode())
}

fn bad_request(e: impl ToString) -> Response {
    refuse(
        StatusCode::BAD_REQUEST,
        &HostError::new("bad_request", e.to_string()),
    )
}

fn frames_response(rx: mpsc::Receiver<Bytes>) -> Response {
    let mut r = Response::full(StatusCode::OK, FRAMES, Bytes::new());
    r.body = Body::Stream(rx);
    r
}

/// Writes one frame to a response. Fails when the webview is gone.
async fn write(
    tx: &mpsc::Sender<Bytes>,
    frame: &Frame,
) -> Result<(), mpsc::error::SendError<Bytes>> {
    for chunk in frame.chunks() {
        tx.send(chunk).await?;
    }
    Ok(())
}
