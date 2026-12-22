use std::convert::Infallible;
use std::fmt::{Display, Write};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use hyper::StatusCode;
use hyper::body::{Bytes, Frame, SizeHint};
use hyper::header::{
    CACHE_CONTROL, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, LOCATION, SET_COOKIE,
};
use serde::Serialize;
use tokio::sync::mpsc;
use tokio::time::{Instant, Sleep};

use crate::{Cookie, Error, Result};

/// A response, built in one expression:
/// `Response::json(&user).status(201).header("x-id", 7)`.
///
/// A value that cannot be sent (a header with a line break, JSON that does
/// not serialize) makes the response a logged 500.
pub struct Response {
    status: StatusCode,
    headers: HeaderMap,
    body: ResponseBody,
    failed: Option<Error>,
}

impl Response {
    /// An empty response.
    pub fn new(status: u16) -> Response {
        Response::with(None, ResponseBody::Full(Bytes::new())).status(status)
    }

    /// 204.
    pub fn no_content() -> Response {
        Response::new(204)
    }

    pub fn json(value: &(impl Serialize + ?Sized)) -> Response {
        match serde_json::to_vec(value) {
            Ok(b) => Response::bytes("application/json", b),
            Err(e) => Response::new(500).fail(e.into()),
        }
    }

    pub fn text(text: impl Into<String>) -> Response {
        Response::bytes("text/plain; charset=utf-8", text.into())
    }

    pub fn html(html: impl Into<String>) -> Response {
        Response::bytes("text/html; charset=utf-8", html.into())
    }

    pub fn bytes(content_type: &str, body: impl Into<Bytes>) -> Response {
        Response::with(Some(content_type), ResponseBody::Full(body.into()))
    }

    /// 307, which keeps the method. `.status(303)` makes a GET of a POST,
    /// `.status(308)` is permanent.
    pub fn redirect(location: &str) -> Response {
        Response::new(307).header(LOCATION.as_str(), location)
    }

    /// A body written while it is sent.
    ///
    /// ```ignore
    /// Response::stream("text/csv", |out| async move {
    ///     while let Some(row) = rows.next().await? {
    ///         out.send(row.to_csv()).await?;
    ///     }
    ///     Ok(())
    /// })
    /// ```
    ///
    /// `send` waits while the client is slow, and the closure is dropped
    /// when the client leaves. An error cuts the response off.
    pub fn stream<F, Fut>(content_type: &str, write: F) -> Response
    where
        F: FnOnce(StreamSender) -> Fut,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let (tx, rx) = mpsc::channel(8);
        Response::with(
            Some(content_type),
            ResponseBody::Stream(Streaming {
                rx,
                write: Some(Box::pin(write(StreamSender(tx)))),
                failed: false,
                ping: None,
            }),
        )
    }

    /// Server-sent events, for `EventSource` in the page.
    ///
    /// ```ignore
    /// Response::events(|events| async move {
    ///     loop {
    ///         events.send(Event::json(&stats())?.name("stats")).await?;
    ///         tokio::time::sleep(Duration::from_secs(1)).await;
    ///     }
    /// })
    /// ```
    ///
    /// A comment is sent after 15 quiet seconds, so proxies keep the
    /// connection open.
    pub fn events<F, Fut>(write: F) -> Response
    where
        F: FnOnce(EventSender) -> Fut,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let mut r = Response::stream("text/event-stream", |out| write(EventSender(out)))
            .header(CACHE_CONTROL.as_str(), "no-cache");
        if let ResponseBody::Stream(s) = &mut r.body {
            s.ping = Some(Box::pin(tokio::time::sleep(QUIET)));
        }
        r
    }

    fn with(content_type: Option<&str>, body: ResponseBody) -> Response {
        let r = Response {
            status: StatusCode::OK,
            headers: HeaderMap::new(),
            body,
            failed: None,
        };
        match content_type {
            Some(t) => r.header(CONTENT_TYPE.as_str(), t),
            None => r,
        }
    }

    fn fail(mut self, e: Error) -> Response {
        self.failed.get_or_insert(e);
        self
    }

    pub fn status(mut self, status: u16) -> Response {
        match StatusCode::from_u16(status) {
            Ok(s) => {
                self.status = s;
                self
            }
            Err(_) => self.fail(Error::internal(format!("{status} is not an HTTP status"))),
        }
    }

    /// Sets a header, replacing one with the same name.
    pub fn header(mut self, name: &str, value: impl Display) -> Response {
        match header(name, &value.to_string()) {
            Ok((n, v)) => {
                self.headers.insert(n, v);
                self
            }
            Err(e) => self.fail(e),
        }
    }

    /// Adds a header beside those with the same name.
    pub fn append_header(mut self, name: &str, value: impl Display) -> Response {
        match header(name, &value.to_string()) {
            Ok((n, v)) => {
                self.headers.append(n, v);
                self
            }
            Err(e) => self.fail(e),
        }
    }

    pub fn cookie(self, cookie: Cookie) -> Response {
        self.append_header(SET_COOKIE.as_str(), cookie.header())
    }

    pub fn status_code(&self) -> StatusCode {
        self.status
    }

    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    pub fn headers_mut(&mut self) -> &mut HeaderMap {
        &mut self.headers
    }

    /// The body when it is not streamed, for tests of a handler.
    pub fn body_bytes(&self) -> Option<&Bytes> {
        match &self.body {
            ResponseBody::Full(b) => Some(b),
            ResponseBody::Stream(_) => None,
        }
    }

    /// The response to send. `what` (method and path) names it in the log.
    pub(crate) fn finish(self, what: &str) -> hyper::Response<ResponseBody> {
        if let Some(e) = self.failed {
            return e.respond(what).finish(what);
        }
        let mut r = hyper::Response::new(self.body);
        *r.status_mut() = self.status;
        *r.headers_mut() = self.headers;
        r
    }
}

impl Error {
    /// The response for an error, logging what the client is not told.
    pub(crate) fn respond(self, what: &str) -> Response {
        let detail = self.detail();
        if let Some(d) = &detail {
            eprintln!("  [krate] {what}: {d}");
        }
        let message = detail
            .filter(|_| crate::server::dev())
            .unwrap_or_else(|| self.message().to_owned());
        Response::json(&serde_json::json!({ "error": message }))
            .status(self.status().as_u16())
            .header(CACHE_CONTROL.as_str(), "no-store")
    }
}

fn header(name: &str, value: &str) -> Result<(HeaderName, HeaderValue)> {
    Ok((
        name.parse()
            .map_err(|_| Error::internal(format!("{name:?} is not a header name")))?,
        HeaderValue::from_str(value)
            .map_err(|_| Error::internal(format!("the {name} header cannot hold {value:?}")))?,
    ))
}

/// What a handler may return.
#[diagnostic::on_unimplemented(
    message = "a handler cannot return `{Self}`",
    label = "not a response",
    note = "return a `Response`, `Json(value)`, text, a status with one of them such as `(201, Json(value))`, an `Option` (none is a 404) or a `Result` of these",
    note = "a function that returns a future must be an `async fn`"
)]
pub trait IntoResponse {
    fn into_response(self) -> Response;

    #[doc(hidden)]
    fn respond(self, _what: &str) -> Response
    where
        Self: Sized,
    {
        self.into_response()
    }
}

impl IntoResponse for Response {
    fn into_response(self) -> Response {
        self
    }
}

/// A value sent as JSON.
#[derive(Clone, Copy, Debug)]
pub struct Json<T>(pub T);

impl<T: Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        Response::json(&self.0)
    }
}

impl IntoResponse for serde_json::Value {
    fn into_response(self) -> Response {
        Response::json(&self)
    }
}

impl IntoResponse for &'static str {
    fn into_response(self) -> Response {
        Response::text(self)
    }
}

impl IntoResponse for String {
    fn into_response(self) -> Response {
        Response::text(self)
    }
}

impl IntoResponse for Vec<u8> {
    fn into_response(self) -> Response {
        Response::bytes("application/octet-stream", self)
    }
}

impl IntoResponse for Bytes {
    fn into_response(self) -> Response {
        Response::bytes("application/octet-stream", self)
    }
}

impl IntoResponse for () {
    fn into_response(self) -> Response {
        Response::no_content()
    }
}

impl IntoResponse for StatusCode {
    fn into_response(self) -> Response {
        Response::new(self.as_u16())
    }
}

impl IntoResponse for Infallible {
    fn into_response(self) -> Response {
        match self {}
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        self.respond("API route")
    }

    fn respond(self, what: &str) -> Response {
        Error::respond(self, what)
    }
}

impl<T: IntoResponse> IntoResponse for (u16, T) {
    fn into_response(self) -> Response {
        self.1.into_response().status(self.0)
    }

    fn respond(self, what: &str) -> Response {
        self.1.respond(what).status(self.0)
    }
}

impl<T: IntoResponse> IntoResponse for (StatusCode, T) {
    fn into_response(self) -> Response {
        (self.0.as_u16(), self.1).into_response()
    }

    fn respond(self, what: &str) -> Response {
        (self.0.as_u16(), self.1).respond(what)
    }
}

impl<T: IntoResponse> IntoResponse for Option<T> {
    fn into_response(self) -> Response {
        self.respond("API route")
    }

    fn respond(self, what: &str) -> Response {
        match self {
            Some(v) => v.respond(what),
            None => Error::not_found("Not Found").respond(what),
        }
    }
}

impl<T: IntoResponse, E: Into<Box<dyn std::error::Error + Send + Sync>>> IntoResponse
    for Result<T, E>
{
    fn into_response(self) -> Response {
        self.respond("API route")
    }

    fn respond(self, what: &str) -> Response {
        match self {
            Ok(v) => v.respond(what),
            Err(e) => Error::from_source(e.into()).respond(what),
        }
    }
}

/// Writes the body of [`Response::stream`].
#[derive(Clone)]
pub struct StreamSender(mpsc::Sender<Bytes>);

impl StreamSender {
    /// Sends a chunk, waiting while the client has not taken the last ones.
    /// An error once the client is gone.
    pub async fn send(&self, chunk: impl Into<Bytes>) -> Result<()> {
        let chunk = chunk.into();
        if chunk.is_empty() {
            return Ok(());
        }
        self.0.send(chunk).await.map_err(|_| Gone.into())
    }
}

#[derive(Debug)]
struct Gone;

impl Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the client is gone")
    }
}

impl std::error::Error for Gone {}

/// Writes the events of [`Response::events`].
#[derive(Clone)]
pub struct EventSender(StreamSender);

impl EventSender {
    /// Sends an event, or text as the data of one.
    pub async fn send(&self, event: impl Into<Event>) -> Result<()> {
        self.0.send(event.into().encode()).await
    }
}

/// A server-sent event.
#[derive(Clone, Debug, Default)]
pub struct Event {
    data: String,
    head: String,
}

impl Event {
    pub fn new(data: impl Into<String>) -> Event {
        Event {
            data: data.into(),
            head: String::new(),
        }
    }

    pub fn json(value: &(impl Serialize + ?Sized)) -> Result<Event> {
        Ok(Event::new(serde_json::to_string(value)?))
    }

    fn field(mut self, name: &str, value: &dyn Display) -> Event {
        let value = value.to_string().replace(['\r', '\n'], " ");
        let _ = writeln!(self.head, "{name}: {value}");
        self
    }

    /// The name `addEventListener` takes; `message` without one.
    pub fn name(self, name: &str) -> Event {
        self.field("event", &name)
    }

    /// What the browser sends as `Last-Event-ID` when it connects again.
    pub fn id(self, id: impl Display) -> Event {
        self.field("id", &id)
    }

    /// How long the browser waits before it connects again.
    pub fn retry(self, after: Duration) -> Event {
        self.field("retry", &after.as_millis())
    }

    fn encode(self) -> String {
        let mut out = self.head;
        for line in self.data.replace("\r\n", "\n").split(['\n', '\r']) {
            let _ = writeln!(out, "data: {line}");
        }
        out.push('\n');
        out
    }
}

impl<T: Into<String>> From<T> for Event {
    fn from(data: T) -> Event {
        Event::new(data)
    }
}

const QUIET: Duration = Duration::from_secs(15);

pub(crate) enum ResponseBody {
    Full(Bytes),
    Stream(Streaming),
}

/// The writer runs inside the body: polling the body runs it, and dropping
/// the body (the client left) drops it.
pub(crate) struct Streaming {
    rx: mpsc::Receiver<Bytes>,
    write: Option<Pin<Box<dyn Future<Output = Result<()>> + Send>>>,
    failed: bool,
    ping: Option<Pin<Box<Sleep>>>,
}

impl Streaming {
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Option<std::io::Result<Bytes>>> {
        if let Some(w) = &mut self.write
            && let Poll::Ready(r) = w.as_mut().poll(cx)
        {
            self.write = None;
            if let Err(e) = r {
                eprintln!("  [krate] a streamed API response failed: {e}");
                self.failed = true;
            }
        }
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(b)) => {
                if let Some(p) = &mut self.ping {
                    p.as_mut().reset(Instant::now() + QUIET);
                }
                Poll::Ready(Some(Ok(b)))
            }
            Poll::Ready(None) if self.failed => {
                self.failed = false;
                Poll::Ready(Some(Err(std::io::Error::other("the handler failed"))))
            }
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => {
                if let Some(p) = &mut self.ping
                    && p.as_mut().poll(cx).is_ready()
                {
                    p.as_mut().reset(Instant::now() + QUIET);
                    let _ = p.as_mut().poll(cx);
                    return Poll::Ready(Some(Ok(Bytes::from_static(b":\n\n"))));
                }
                Poll::Pending
            }
        }
    }
}

impl hyper::body::Body for ResponseBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<std::io::Result<Frame<Bytes>>>> {
        match self.get_mut() {
            ResponseBody::Full(b) if b.is_empty() => Poll::Ready(None),
            ResponseBody::Full(b) => Poll::Ready(Some(Ok(Frame::data(std::mem::take(b))))),
            ResponseBody::Stream(s) => s.poll(cx).map(|o| o.map(|r| r.map(Frame::data))),
        }
    }

    fn is_end_stream(&self) -> bool {
        matches!(self, ResponseBody::Full(b) if b.is_empty())
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            ResponseBody::Full(b) => SizeHint::with_exact(b.len() as u64),
            ResponseBody::Stream(_) => SizeHint::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(r: impl IntoResponse) -> (u16, String) {
        let r = r.respond("GET /").finish("GET /");
        let body = match r.body() {
            ResponseBody::Full(b) => String::from_utf8_lossy(b).into_owned(),
            ResponseBody::Stream(_) => "stream".into(),
        };
        (r.status().as_u16(), body)
    }

    #[test]
    fn what_handlers_return() {
        assert_eq!(sent("hi"), (200, "hi".into()));
        assert_eq!(sent(()), (204, String::new()));
        assert_eq!(sent((201, Json(vec![1, 2]))), (201, "[1,2]".into()));
        let not_found = r#"{"error":"Not Found"}"#;
        assert_eq!(sent(None::<String>), (404, not_found.into()));
        let e: Result<String> = Err(Error::conflict("taken"));
        assert_eq!(sent(e), (409, r#"{"error":"taken"}"#.into()));
        // Other error types: the client learns nothing, a krate error keeps
        // its status.
        let io: Result<String, std::io::Error> = Err(std::io::Error::other("secret"));
        let generic = r#"{"error":"Internal Server Error"}"#;
        assert_eq!(sent(io), (500, generic.into()));
        let boxed: Result<(), Box<dyn std::error::Error + Send + Sync>> =
            Err(Error::forbidden("no").into());
        assert_eq!(sent(boxed), (403, r#"{"error":"no"}"#.into()));
        assert_eq!(sent(Response::text("x").header("a", "b\nc")).0, 500);
        assert_eq!(sent(Response::text("x").status(99)).0, 500);
    }

    #[test]
    fn cookies_and_events_are_encoded() {
        let r = Response::no_content()
            .cookie(Cookie::new("a", "1; \u{e9}").http_only().same_site("Lax"))
            .cookie(Cookie::delete("b"));
        let set: Vec<_> = r.headers().get_all("set-cookie").iter().collect();
        assert_eq!(set[0], "a=1%3B%20%C3%A9; Path=/; HttpOnly; SameSite=Lax");
        assert_eq!(set[1], "b=; Path=/; Max-Age=0");
        assert_eq!(
            Event::new("one\ntwo").name("t").id(7).encode(),
            "event: t\nid: 7\ndata: one\ndata: two\n\n"
        );
    }

    #[tokio::test]
    async fn a_stream_waits_and_ends_with_its_writer() {
        let r = Response::stream("text/plain", |out| async move {
            for i in 0..20 {
                out.send(format!("{i} ")).await?;
            }
            Err(Error::internal("cut"))
        });
        let ResponseBody::Stream(mut s) = r.body else {
            panic!("not a stream")
        };
        let mut text = String::new();
        let mut failed = false;
        while let Some(c) = std::future::poll_fn(|cx| s.poll(cx)).await {
            match c {
                Ok(c) => text.push_str(&String::from_utf8_lossy(&c)),
                Err(_) => failed = true,
            }
        }
        assert!(text.ends_with("18 19 "), "{text}");
        assert!(failed);
    }
}
