//! The response body: empty, one buffer, a bounded channel of chunks (files,
//! streamed renders) or a proxied sidecar body. Channels hold at most a few
//! chunks, so a slow client applies backpressure instead of growing memory.

use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::Bytes;
use http_body::{Body as HttpBody, Frame, SizeHint};
use hyper::StatusCode;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::mpsc;

pub type Response = hyper::Response<Body>;

/// Chunks a streamed body buffers before the producer waits.
const CHANNEL_DEPTH: usize = 8;
const FILE_CHUNK: usize = 64 * 1024;

pub struct Body(Inner);

enum Inner {
    Empty,
    Full(Option<Bytes>),
    /// A channel, and whether it streams a render (files do not).
    Chan(mpsc::Receiver<std::io::Result<Bytes>>, bool),
    Incoming(hyper::body::Incoming),
    /// What a script sends ([`crate::embedded`]), and the notice that it is
    /// not read any more.
    Script(
        mpsc::Receiver<std::io::Result<Bytes>>,
        #[allow(dead_code)] crate::embedded::Waiting,
    ),
    Limited(http_body_util::Limited<hyper::body::Incoming>),
}

impl Body {
    pub fn empty() -> Self {
        Body(Inner::Empty)
    }

    pub fn full(b: impl Into<Bytes>) -> Self {
        let b = b.into();
        if b.is_empty() {
            return Body::empty();
        }
        Body(Inner::Full(Some(b)))
    }

    /// A body fed by the returned sender; dropping the sender ends it.
    pub fn channel() -> (BodySender, Self) {
        let (tx, rx) = mpsc::channel(CHANNEL_DEPTH);
        (BodySender(tx), Body(Inner::Chan(rx, true)))
    }

    /// Whether the body is produced as it is sent (a streamed render, a
    /// proxied sidecar body): not complete before the response starts.
    pub fn is_streamed(&self) -> bool {
        match &self.0 {
            Inner::Chan(_, streamed) => *streamed,
            Inner::Incoming(_) | Inner::Limited(_) | Inner::Script(..) => true,
            Inner::Empty | Inner::Full(_) => false,
        }
    }

    pub fn incoming(b: hyper::body::Incoming) -> Self {
        Body(Inner::Incoming(b))
    }

    pub(crate) fn script(
        parts: mpsc::Receiver<std::io::Result<Bytes>>,
        waiting: crate::embedded::Waiting,
    ) -> Self {
        Body(Inner::Script(parts, waiting))
    }

    /// A request body that fails once it exceeds `limit` bytes.
    pub fn limited(b: hyper::body::Incoming, limit: u64) -> Self {
        Body(Inner::Limited(http_body_util::Limited::new(
            b,
            limit as usize,
        )))
    }

    /// `count` bytes of a file from `start`, read in chunks as the client
    /// takes them.
    pub async fn file_range(path: &Path, start: u64, count: u64) -> std::io::Result<Self> {
        let mut f = tokio::fs::File::open(path).await?;
        if start > 0 {
            f.seek(std::io::SeekFrom::Start(start)).await?;
        }
        let (tx, mut body) = Body::channel();
        if let Inner::Chan(_, streamed) = &mut body.0 {
            *streamed = false;
        }
        tokio::spawn(async move {
            let mut left = count;
            while left > 0 {
                let mut buf = vec![0u8; FILE_CHUNK.min(left as usize)];
                match f.read(&mut buf).await {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.truncate(n);
                        left -= n as u64;
                        if !tx.send(Bytes::from(buf)).await {
                            break;
                        }
                    }
                    Err(e) => {
                        tx.fail(e).await;
                        break;
                    }
                }
            }
        });
        Ok(body)
    }
}

/// The producing side of [`Body::channel`].
#[derive(Clone)]
pub struct BodySender(mpsc::Sender<std::io::Result<Bytes>>);

impl BodySender {
    /// Sends a chunk; false once the client is gone.
    pub async fn send(&self, b: impl Into<Bytes>) -> bool {
        let b = b.into();
        if b.is_empty() {
            return !self.0.is_closed();
        }
        self.0.send(Ok(b)).await.is_ok()
    }

    /// Ends the body with an error (the connection is aborted).
    pub async fn fail(&self, e: std::io::Error) {
        let _ = self.0.send(Err(e)).await;
    }

    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }

    /// Resolves once the client is gone.
    pub async fn closed(&self) {
        self.0.closed().await
    }
}

impl HttpBody for Body {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        match &mut self.0 {
            Inner::Empty => Poll::Ready(None),
            Inner::Full(b) => Poll::Ready(b.take().map(|b| Ok(Frame::data(b)))),
            Inner::Chan(rx, _) | Inner::Script(rx, _) => {
                rx.poll_recv(cx).map(|o| o.map(|r| r.map(Frame::data)))
            }
            Inner::Incoming(b) => Pin::new(b)
                .poll_frame(cx)
                .map(|o| o.map(|r| r.map_err(std::io::Error::other))),
            Inner::Limited(b) => Pin::new(b)
                .poll_frame(cx)
                .map(|o| o.map(|r| r.map_err(std::io::Error::other))),
        }
    }

    fn is_end_stream(&self) -> bool {
        match &self.0 {
            Inner::Empty => true,
            Inner::Full(b) => b.is_none(),
            Inner::Chan(..) | Inner::Script(..) => false,
            Inner::Incoming(b) => b.is_end_stream(),
            Inner::Limited(b) => b.is_end_stream(),
        }
    }

    fn size_hint(&self) -> SizeHint {
        match &self.0 {
            Inner::Empty => SizeHint::with_exact(0),
            Inner::Full(b) => SizeHint::with_exact(b.as_ref().map_or(0, |b| b.len() as u64)),
            Inner::Chan(..) | Inner::Script(..) => SizeHint::default(),
            Inner::Incoming(b) => b.size_hint(),
            Inner::Limited(b) => b.size_hint(),
        }
    }
}

/// A response with a status and its reason phrase as plain text.
pub fn status(code: StatusCode) -> Response {
    text(code, code.canonical_reason().unwrap_or(""))
}

pub fn text(code: StatusCode, msg: &str) -> Response {
    hyper::Response::builder()
        .status(code)
        .header(hyper::header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Body::full(format!("{msg}\n")))
        .expect("valid response")
}

pub fn json(code: StatusCode, v: &serde_json::Value) -> Response {
    hyper::Response::builder()
        .status(code)
        .header(hyper::header::CONTENT_TYPE, "application/json")
        .body(Body::full(v.to_string()))
        .expect("valid response")
}

pub fn html(code: StatusCode, b: impl Into<Bytes>) -> Response {
    hyper::Response::builder()
        .status(code)
        .header(hyper::header::CONTENT_TYPE, "text/html; charset=utf-8")
        .body(Body::full(b))
        .expect("valid response")
}

pub fn redirect(code: StatusCode, location: &str) -> Response {
    let mut r = hyper::Response::builder().status(code);
    if let Ok(v) = hyper::header::HeaderValue::from_str(location) {
        r = r.header(hyper::header::LOCATION, v);
    }
    r.body(Body::empty()).expect("valid response")
}
