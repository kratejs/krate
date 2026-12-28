//! HTTP/1 between processes: turning our requests and responses into hyper's
//! and serving a [`Handler`] on a listener.

use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use http::StatusCode;
use http_body::Frame;
use http_body_util::{BodyExt, Limited};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use krate_native_platform::{Body, Handler, Request, Response};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::task::JoinSet;

const MAX_BODY: usize = 256 << 20;

/// Either end of a byte stream: a socket of any kind.
pub trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

struct OutBody(Body);

impl http_body::Body for OutBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let chunk = match &mut self.0 {
            Body::Full(b) if b.is_empty() => None,
            Body::Full(b) => Some(std::mem::take(b)),
            Body::Stream(rx) => match rx.poll_recv(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(chunk) => chunk,
            },
        };
        Poll::Ready(chunk.map(|c| Ok(Frame::data(c))))
    }
}

async fn read(r: hyper::Request<Incoming>) -> Result<Request, Response> {
    let (head, body) = r.into_parts();
    let target = head.uri.path_and_query().map_or("/", |p| p.as_str());
    let mut out = Request::new(head.method, target);
    out.headers = head.headers;
    match Limited::new(body, MAX_BODY).collect().await {
        Ok(b) => out.body = b.to_bytes(),
        Err(e) => return Err(Response::text(StatusCode::BAD_REQUEST, format!("{e}\n"))),
    }
    Ok(out)
}

/// Decides whether a request may pass; a response refuses it.
pub type Check = dyn Fn(&Request) -> Option<Response> + Send + Sync;

/// Serves connections until the future is dropped, which also ends the open
/// ones.
pub async fn serve<A, F, S>(mut accept: A, check: Arc<Check>, handler: Arc<dyn Handler>)
where
    A: FnMut() -> F,
    F: Future<Output = std::io::Result<S>>,
    S: Io + 'static,
{
    let mut connections = JoinSet::new();
    loop {
        let stream = tokio::select! {
            accepted = accept() => match accepted {
                Ok(stream) => stream,
                // Out of file descriptors, or a connection that is gone.
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
            Some(_) = connections.join_next() => continue,
        };
        let (check, handler) = (check.clone(), handler.clone());
        let service = service_fn(move |r| {
            let (check, handler) = (check.clone(), handler.clone());
            async move {
                let response = match read(r).await {
                    Ok(r) => match check(&r) {
                        Some(refused) => refused,
                        None => handler.handle(r).await,
                    },
                    Err(refused) => refused,
                };
                let mut out = hyper::Response::new(OutBody(response.body));
                *out.status_mut() = response.status;
                *out.headers_mut() = response.headers;
                Ok::<_, Infallible>(out)
            }
        });
        connections.spawn(
            hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service),
        );
    }
}
