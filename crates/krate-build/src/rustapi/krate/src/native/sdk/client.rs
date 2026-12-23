//! The way to the shell, which serves its operations to host code over a
//! private socket.

use std::convert::Infallible;
use std::future::{Future, poll_fn};
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::OnceLock;
use std::task::{Context, Poll, ready};

use futures_core::Stream;
use hyper::Method;
use hyper::body::{Body, Bytes, Incoming};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::listen::Io;
use crate::transport::{Endpoint, PARENT_ENV, TOKEN_HEADER};
use crate::wire::{Frame, FrameBuffer, Payload};
use crate::{Error, Result};

fn shell() -> Result<&'static Endpoint> {
    static SHELL: OnceLock<Option<Endpoint>> = OnceLock::new();
    let shell = SHELL.get_or_init(|| {
        let address = std::env::var(PARENT_ENV).ok()?;
        Endpoint::parse(&address).ok()
    });
    let none = "the native API is only there while the app runs";
    shell.as_ref().ok_or(Error::new("unavailable", none))
}

fn unreachable(why: impl std::fmt::Display) -> Error {
    Error::new("unavailable", format!("the shell does not answer: {why}"))
}

fn bad_result(why: impl std::fmt::Display) -> Error {
    Error::new("bad_result", why.to_string())
}

async fn connect(to: &Endpoint) -> std::io::Result<Box<dyn Io>> {
    Ok(match to {
        #[cfg(unix)]
        Endpoint::Unix(path) => Box::new(tokio::net::UnixStream::connect(path).await?),
        #[cfg(not(unix))]
        Endpoint::Unix(_) => return Err(std::io::ErrorKind::Unsupported.into()),
        Endpoint::Tcp { addr, .. } => {
            let io = tokio::net::TcpStream::connect(addr).await?;
            io.set_nodelay(true)?;
            Box::new(io)
        }
    })
}

/// A body in one piece.
struct Whole(Option<Bytes>);

impl Body for Whole {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<hyper::body::Frame<Bytes>, Infallible>>> {
        Poll::Ready(self.0.take().map(|b| Ok(hyper::body::Frame::data(b))))
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        hyper::body::SizeHint::with_exact(self.0.as_ref().map_or(0, |b| b.len() as u64))
    }
}

/// The frames of an answer. Dropping it closes the connection, which ends what
/// the shell does for it.
struct Reply {
    body: Pin<Box<Incoming>>,
    buffer: FrameBuffer,
    connection: tokio::task::AbortHandle,
}

impl Drop for Reply {
    fn drop(&mut self) {
        self.connection.abort();
    }
}

impl Reply {
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<Frame>>> {
        loop {
            if let Some(frame) = self.buffer.next().map_err(bad_result)? {
                return Poll::Ready(Ok(Some(frame)));
            }
            match ready!(self.body.as_mut().poll_frame(cx)) {
                Some(Ok(f)) => {
                    if let Ok(data) = f.into_data() {
                        self.buffer.push(data);
                    }
                }
                Some(Err(e)) => return Poll::Ready(Err(unreachable(e))),
                None if self.buffer.is_empty() => return Poll::Ready(Ok(None)),
                None => return Poll::Ready(Err(unreachable("the answer was cut off"))),
            }
        }
    }
}

async fn request(method: Method, path: &str, body: Bytes) -> Result<Reply> {
    let to = shell()?;
    let io = connect(to).await.map_err(unreachable)?;
    let (mut sender, connection) = http1::handshake(TokioIo::new(io))
        .await
        .map_err(unreachable)?;
    let connection = tokio::spawn(connection).abort_handle();
    let mut r = hyper::Request::builder()
        .method(method)
        .uri(path)
        .header("host", "krate-shell");
    if let Endpoint::Tcp { token, .. } = to {
        r = r.header(TOKEN_HEADER, token);
    }
    let r = r.body(Whole(Some(body))).map_err(bad_result)?;
    let answer = sender.send_request(r).await;
    if answer.is_err() {
        connection.abort();
    }
    Ok(Reply {
        body: Box::pin(answer.map_err(unreachable)?.into_body()),
        buffer: FrameBuffer::default(),
        connection,
    })
}

/// The member of a frame with one of these names.
fn member(frame: &Frame, names: &[&str]) -> Result<Option<(String, Payload)>> {
    let members = frame.members().map_err(bad_result)?;
    let mut members = members.into_iter();
    Ok(members.find(|(name, _)| names.contains(&name.as_str())))
}

fn error_of(p: &Payload) -> Error {
    #[derive(serde::Deserialize)]
    struct Wire {
        code: String,
        message: String,
        #[serde(default)]
        data: Option<serde_json::Value>,
    }
    match p.decode::<Wire>() {
        Ok(w) => match w.data {
            Some(data) => Error::new(w.code, w.message).with_data(data),
            None => Error::new(w.code, w.message),
        },
        Err(e) => bad_result(e),
    }
}

async fn start(id: &str, args: &Payload) -> Result<(String, Payload)> {
    let mut json = String::from("{\"calls\":[{\"id\":1,\"fn\":");
    crate::wire::write_string(&mut json, id);
    json.push_str(",\"args\":");
    json.push_str(args.json());
    json.push_str("}]}");
    let body = Payload::new(json, args.blobs().to_vec())
        .into_frame()
        .encode();
    let mut reply = request(Method::POST, "/__krate/call", body).await?;
    let frame = poll_fn(|cx| reply.poll(cx)).await?;
    let frame = frame.ok_or_else(|| unreachable("no answer"))?;
    match member(&frame, &["ok", "stream", "err", "error"])? {
        Some((name, e)) if name.starts_with("err") => Err(error_of(&e)),
        Some(answer) => Ok(answer),
        None => Err(bad_result(format!("{id}: an answer without a result"))),
    }
}

/// What can be the arguments of [`call`]: a tuple, such as `("a", 1)`, or `()`
/// for none.
fn arguments<A: Serialize>(args: A) -> Result<Payload> {
    let args = Payload::encode(&args).map_err(|e| Error::new("bad_args", e.to_string()))?;
    Ok(if args.is_null() {
        Payload::no_args()
    } else {
        args
    })
}

/// Calls an operation of the shell by its id. The arguments are a tuple: `()`,
/// `("title",)`, `("main", 800, 600)`.
pub async fn call<A: Serialize, T: DeserializeOwned>(id: &str, args: A) -> Result<T> {
    let (name, value) = start(id, &arguments(args)?).await?;
    if name != "ok" {
        return Err(bad_result(format!("{id} is a stream: use subscribe")));
    }
    let bad = |e| bad_result(format!("{id}: {e}"));
    value.decode().map_err(bad)
}

type Opening = Pin<Box<dyn Future<Output = Result<Reply>> + Send>>;

/// The values of a stream of the shell, such as events. It is connected when it
/// is first read, and closed when it is dropped.
pub struct Subscription<T> {
    opening: Option<Opening>,
    reply: Option<Reply>,
    of: PhantomData<fn() -> T>,
}

/// Follows a stream of the shell by its id.
pub fn subscribe<A: Serialize, T: DeserializeOwned>(id: &str, args: A) -> Subscription<T> {
    let (args, id) = (arguments(args), id.to_owned());
    Subscription {
        opening: Some(Box::pin(async move {
            let (name, value) = start(&id, &args?).await?;
            if name != "stream" {
                return Err(bad_result(format!("{id} is no stream: use call")));
            }
            let stream: String = value.decode().map_err(bad_result)?;
            let path = format!("/__krate/stream/{stream}");
            request(Method::GET, &path, Bytes::new()).await
        })),
        reply: None,
        of: PhantomData,
    }
}

impl<T> Unpin for Subscription<T> {}

impl<T: DeserializeOwned> Subscription<T> {
    /// The next value. `None` is the end of the stream.
    pub async fn next(&mut self) -> Option<Result<T>> {
        poll_fn(|cx| Pin::new(&mut *self).poll_next(cx)).await
    }

    fn end(&mut self, e: Error) -> Poll<Option<Result<T>>> {
        self.reply = None;
        Poll::Ready(Some(Err(e)))
    }
}

impl<T: DeserializeOwned> Stream for Subscription<T> {
    type Item = Result<T>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if let Some(opening) = &mut self.opening {
            let opened = ready!(opening.as_mut().poll(cx));
            self.opening = None;
            match opened {
                Ok(reply) => self.reply = Some(reply),
                Err(e) => return self.end(e),
            }
        }
        loop {
            let Some(reply) = &mut self.reply else {
                return Poll::Ready(None);
            };
            let frame = match ready!(reply.poll(cx)) {
                Ok(Some(frame)) => frame,
                Ok(None) => {
                    self.reply = None;
                    return Poll::Ready(None);
                }
                Err(e) => return self.end(e),
            };
            match member(&frame, &["v", "end", "err", "error"]) {
                Ok(Some((name, value))) if name == "v" => {
                    return Poll::Ready(Some(value.decode().map_err(bad_result)));
                }
                Ok(Some((name, _))) if name == "end" => {
                    self.reply = None;
                    return Poll::Ready(None);
                }
                Ok(Some((_, e))) => return self.end(error_of(&e)),
                Ok(None) => {}
                Err(e) => return self.end(e),
            }
        }
    }
}
