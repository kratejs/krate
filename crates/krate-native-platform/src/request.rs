//! Requests a page makes on the app origin, and the answers to them.
//!
//! The platform layer hands each request to a [`Handler`] in process; nothing
//! listens on the network. Dropping a response's body is how a webview says
//! that it no longer wants it.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use tokio::sync::mpsc;

/// Names one webview of this process. The platform hands them out and never
/// reuses one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ViewRef(pub u64);

impl fmt::Display for ViewRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone)]
pub struct Request {
    pub method: Method,
    /// The path, percent-decoded. `None` when it was not valid.
    pub path: Option<String>,
    /// The raw query without the `?`.
    pub query: String,
    pub headers: HeaderMap,
    pub body: Bytes,
    /// The webview that sent the request, as the platform saw it. Browser
    /// mode and the private sockets have none.
    pub view: Option<ViewRef>,
    /// Set when the webview holds back the end of a burst until more data
    /// arrives: how long to wait before sending an empty frame after one.
    pub quiet_flush: Option<Duration>,
}

impl Request {
    pub fn new(method: Method, target: &str) -> Self {
        let target = target.split('#').next().unwrap_or_default();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        Self {
            method,
            path: percent_decode(path),
            query: query.into(),
            headers: HeaderMap::new(),
            body: Bytes::new(),
            view: None,
            quiet_flush: None,
        }
    }

    pub fn path(&self) -> &str {
        self.path.as_deref().unwrap_or_default()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    /// The decoded value of a query parameter.
    pub fn query_param(&self, name: &str) -> Option<String> {
        self.query
            .split('&')
            .map(|p| p.split_once('=').unwrap_or((p, "")))
            .find(|(k, _)| *k == name)
            .and_then(|(_, v)| percent_decode(&v.replace('+', " ")))
    }
}

/// Decodes `%XX` sequences. `None` for a broken sequence or text that is not
/// UTF-8.
pub fn percent_decode(s: &str) -> Option<String> {
    if !s.contains('%') {
        return Some(s.into());
    }
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let mut digit = || char::from(bytes.next()?).to_digit(16);
        let (hi, lo) = (digit()?, digit()?);
        out.push(u8::try_from(hi * 16 + lo).ok()?);
    }
    String::from_utf8(out).ok()
}

/// What a response carries.
#[derive(Debug)]
pub enum Body {
    Full(Bytes),
    /// Chunks as the handler produces them. The channel is bounded, so a slow
    /// reader slows the producer down.
    Stream(mpsc::Receiver<Bytes>),
}

impl Body {
    /// The next chunk, or `None` at the end.
    pub async fn chunk(&mut self) -> Option<Bytes> {
        match self {
            Self::Full(b) if b.is_empty() => None,
            Self::Full(b) => Some(std::mem::take(b)),
            Self::Stream(rx) => rx.recv().await,
        }
    }

    /// Reads everything.
    pub async fn collect(mut self) -> Vec<u8> {
        let mut out = Vec::new();
        while let Some(c) = self.chunk().await {
            out.extend_from_slice(&c);
        }
        out
    }
}

#[derive(Debug)]
pub struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Body,
}

impl Response {
    pub fn new(status: StatusCode) -> Self {
        Self {
            status,
            headers: HeaderMap::new(),
            body: Body::Full(Bytes::new()),
        }
    }

    pub fn full(status: StatusCode, content_type: &'static str, body: impl Into<Bytes>) -> Self {
        let mut r = Self::new(status).header(
            http::header::CONTENT_TYPE,
            HeaderValue::from_static(content_type),
        );
        r.body = Body::Full(body.into());
        r
    }

    pub fn text(status: StatusCode, message: impl Into<Bytes>) -> Self {
        Self::full(status, "text/plain; charset=utf-8", message)
    }

    /// The answer to a method the endpoint does not take.
    pub fn wrong_method(allowed: &'static str) -> Self {
        Self::text(StatusCode::METHOD_NOT_ALLOWED, "method not allowed\n")
            .header(http::header::ALLOW, HeaderValue::from_static(allowed))
    }

    pub fn header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        self.headers.insert(name, value);
        self
    }

    pub fn content_type(&self) -> &str {
        self.headers
            .get(http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    }
}

pub type ResponseFuture = Pin<Box<dyn Future<Output = Response> + Send>>;

/// Serves the app origin. Called on any thread; the future runs on the async
/// runtime.
pub trait Handler: Send + Sync + 'static {
    fn handle(self: Arc<Self>, request: Request) -> ResponseFuture;

    /// A script of a page that the build compiled
    /// (`krate_native_proto::scripts`), by the name of its file.
    fn compiled(&self, _file: &str) -> Option<Vec<u8>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_are_split_and_decoded() {
        let r = Request::new(Method::GET, "/a%20b/%c3%a9?x=1+2&y=%26#frag");
        assert_eq!(r.path(), "/a b/\u{e9}");
        assert_eq!(r.query_param("x").as_deref(), Some("1 2"));
        assert_eq!(r.query_param("y").as_deref(), Some("&"));
        assert_eq!(r.query_param("z"), None);
        for bad in ["/%", "/%4", "/%zz", "/%ff"] {
            assert_eq!(Request::new(Method::GET, bad).path, None, "{bad}");
        }
    }
}
