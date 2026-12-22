//! Calls functions, streams and signals that live in another process.
//!
//! Arguments and results pass through without being decoded. The process can
//! be replaced while the app runs: a signal then connects again and brings the
//! new process's value, and nobody who watches it notices.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{Method, StatusCode, header};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::transport::{Endpoint, TOKEN_HEADER};
use krate_native_proto::wire::{Frame, FrameBuffer, Payload, write_string};
use serde::Deserialize;
use tokio::sync::watch;
use tokio::task::AbortHandle;

use super::socket::connect;
use crate::registry::{Ctx, Emitter, OPEN, Registration};
use crate::scheme::{FRAMES, WINDOW_HEADER};

const BACKOFF: Duration = Duration::from_millis(100);
const MAX_BACKOFF: Duration = Duration::from_secs(2);

/// Where the calls go: the running process, or nowhere.
pub struct Remote {
    target: watch::Sender<Option<Arc<Endpoint>>>,
    runtime: tokio::runtime::Handle,
}

fn unreachable(why: impl std::fmt::Display) -> HostError {
    HostError::new(
        "unavailable",
        format!("the host process is not reachable: {why}"),
    )
}

fn bad_result(why: impl std::fmt::Display) -> HostError {
    HostError::new("bad_result", why.to_string())
}

/// The frames of one response. Dropping it closes the connection, which tells
/// the other side to stop.
struct Reply {
    status: StatusCode,
    body: Incoming,
    buffer: FrameBuffer,
    connection: AbortHandle,
}

impl Drop for Reply {
    fn drop(&mut self) {
        self.connection.abort();
    }
}

impl Reply {
    async fn next(&mut self) -> HostResult<Option<Frame>> {
        loop {
            if let Some(frame) = self.buffer.next().map_err(bad_result)? {
                return Ok(Some(frame));
            }
            match self.body.frame().await {
                Some(Ok(f)) => {
                    if let Ok(data) = f.into_data() {
                        self.buffer.push(data);
                    }
                }
                Some(Err(e)) => return Err(unreachable(e)),
                None if self.buffer.is_empty() => return Ok(None),
                None => return Err(unreachable("the answer was cut off")),
            }
        }
    }
}

fn error_of(p: &Payload) -> HostError {
    #[derive(Deserialize)]
    struct Wire {
        #[serde(default)]
        code: String,
        #[serde(default)]
        message: String,
        #[serde(default)]
        data: Option<serde_json::Value>,
    }
    match p.decode::<Wire>() {
        Ok(w) => {
            let code = if w.code.is_empty() {
                "internal".into()
            } else {
                w.code
            };
            let mut e = HostError::new(code, w.message);
            e.data = w.data;
            e
        }
        Err(e) => bad_result(e),
    }
}

/// The member of a frame with one of these names.
fn member(frame: &Frame, names: &[&str]) -> HostResult<Option<(String, Payload)>> {
    let members = frame.members().map_err(bad_result)?;
    Ok(members
        .into_iter()
        .find(|(k, _)| names.contains(&k.as_str())))
}

/// Percent-encodes what has a meaning in a query.
fn escape(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'/' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

impl Remote {
    pub fn new(runtime: tokio::runtime::Handle) -> Arc<Self> {
        Arc::new(Self {
            target: watch::channel(None).0,
            runtime,
        })
    }

    /// Points at another process. Open signal connections move over at once.
    pub fn set_target(&self, to: Option<Endpoint>) {
        self.target.send_replace(to.map(Arc::new));
    }

    async fn request(
        &self,
        to: &Endpoint,
        method: Method,
        path: &str,
        window: &str,
        body: Bytes,
    ) -> HostResult<Reply> {
        let io = connect(to).await.map_err(unreachable)?;
        let (mut sender, connection) =
            hyper::client::conn::http1::handshake::<_, Full<Bytes>>(TokioIo::new(io))
                .await
                .map_err(unreachable)?;
        let connection = tokio::spawn(connection).abort_handle();
        let mut r = http::Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, "krate-host")
            .header(header::CONTENT_TYPE, FRAMES);
        if !window.is_empty() {
            r = r.header(WINDOW_HEADER, window);
        }
        if let Endpoint::Tcp { token, .. } = to {
            r = r.header(TOKEN_HEADER, token);
        }
        let r = r.body(Full::new(body)).map_err(HostError::internal)?;
        let response = sender.send_request(r).await.map_err(unreachable)?;
        let (head, body) = response.into_parts();
        Ok(Reply {
            status: head.status,
            body,
            buffer: FrameBuffer::default(),
            connection,
        })
    }

    fn current(&self) -> HostResult<Arc<Endpoint>> {
        let target = self.target.borrow().clone();
        target.ok_or_else(|| unreachable("it is not running"))
    }

    /// Posts one call and returns the member that answers it.
    async fn post(&self, id: &str, ctx: &Ctx, args: Payload) -> HostResult<(String, Payload)> {
        let to = self.current()?;
        let mut json = String::from("{\"calls\":[{\"id\":1,\"fn\":");
        write_string(&mut json, id);
        json.push_str(",\"args\":");
        json.push_str(args.json());
        json.push_str("}]}");
        let body = Payload::new(json, args.blobs().to_vec())
            .into_frame()
            .encode();
        let mut reply = self
            .request(&to, Method::POST, "/__krate/call", &ctx.window, body)
            .await?;
        let frame = reply
            .next()
            .await?
            .ok_or_else(|| unreachable("it did not answer"))?;
        let answer = member(&frame, &["ok", "stream", "err", "error"])?
            .ok_or_else(|| bad_result(format!("{id}: the host answered without a result")))?;
        match answer.0.as_str() {
            "err" | "error" => Err(error_of(&answer.1)),
            _ => Ok(answer),
        }
    }

    pub async fn call(&self, id: &str, ctx: &Ctx, args: Payload) -> HostResult<Payload> {
        match self.post(id, ctx, args).await? {
            (name, value) if name == "ok" => Ok(value),
            _ => Err(bad_result(format!("{id}: the host opened a stream"))),
        }
    }

    pub async fn stream(&self, id: &str, ctx: &Ctx, args: Payload, out: Emitter) -> HostResult<()> {
        let (name, value) = self.post(id, ctx, args).await?;
        let stream: String = value.decode().map_err(bad_result)?;
        if name != "stream" {
            return Err(bad_result(format!("{id}: the host did not open a stream")));
        }
        let path = format!("/__krate/stream/{}", escape(&stream));
        let to = self.current()?;
        let mut reply = self
            .request(&to, Method::GET, &path, &ctx.window, Bytes::new())
            .await?;
        while let Some(frame) = reply.next().await? {
            match member(&frame, &["v", "end", "err", "error"])? {
                Some((name, value)) if name == "v" => out.send(value).await?,
                Some((name, _)) if name == "end" => return Ok(()),
                Some((_, value)) => return Err(error_of(&value)),
                None => {}
            }
        }
        Err(unreachable(format!("the stream {id} was cut off")))
    }

    /// Follows a signal until nobody watches it any more.
    pub fn signal(self: &Arc<Self>, id: &str) -> watch::Receiver<Option<Payload>> {
        let (values, rx) = watch::channel(None);
        let (remote, id) = (self.clone(), id.to_owned());
        self.runtime.spawn(async move {
            tokio::select! {
                () = remote.follow(&id, &values) => {}
                () = values.closed() => {}
            }
        });
        rx
    }

    async fn follow(&self, id: &str, values: &watch::Sender<Option<Payload>>) {
        let mut target = self.target.subscribe();
        let mut wait = BACKOFF;
        loop {
            let to = target.borrow_and_update().clone();
            let read = async {
                let Some(to) = &to else { return false };
                self.read_signal(to, id, values).await
            };
            tokio::select! {
                // A new process is tried at once.
                changed = target.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    wait = BACKOFF;
                    continue;
                }
                got_value = read => if got_value { wait = BACKOFF },
            }
            tokio::select! {
                _ = target.changed() => wait = BACKOFF,
                () = tokio::time::sleep(wait) => wait = (wait * 2).min(MAX_BACKOFF),
            }
        }
    }

    /// Reads one connection to its end. Returns whether a value came.
    async fn read_signal(
        &self,
        to: &Endpoint,
        id: &str,
        values: &watch::Sender<Option<Payload>>,
    ) -> bool {
        let path = format!("/__krate/signals?names={}", escape(id));
        let request = self.request(to, Method::GET, &path, "", Bytes::new());
        let Ok(mut reply) = request.await else {
            return false;
        };
        let mut got = false;
        while reply.status == StatusCode::OK
            && let Ok(Some(frame)) = reply.next().await
        {
            if let Ok(Some((_, value))) = member(&frame, &["v"]) {
                values.send_replace(Some(value));
                got = true;
            }
        }
        got
    }

    /// Registrations that forward to the process.
    pub fn exports(
        self: &Arc<Self>,
        funcs: &[String],
        streams: &[String],
        signals: &[String],
    ) -> Vec<Registration> {
        let mut out = Vec::new();
        for id in funcs {
            let (remote, name): (_, Arc<str>) = (self.clone(), id.as_str().into());
            out.push(Registration::func(id, OPEN, move |ctx, args| {
                let (remote, name) = (remote.clone(), name.clone());
                async move { remote.call(&name, &ctx, args).await }
            }));
        }
        for id in streams {
            let (remote, name): (_, Arc<str>) = (self.clone(), id.as_str().into());
            out.push(Registration::stream(id, OPEN, move |ctx, args, to| {
                let (remote, name) = (remote.clone(), name.clone());
                async move { remote.stream(&name, &ctx, args, to).await }
            }));
        }
        for id in signals {
            let (remote, name) = (self.clone(), id.clone());
            out.push(Registration::signal(id, OPEN, move || remote.signal(&name)));
        }
        out
    }

    /// What a JavaScript child registered, as it reports itself: the kind of
    /// some exports is only known when their code runs.
    pub async fn list(&self) -> HostResult<[Vec<String>; 3]> {
        #[derive(Deserialize)]
        struct List {
            #[serde(default)]
            funcs: Vec<String>,
            #[serde(default)]
            streams: Vec<String>,
            #[serde(default)]
            signals: Vec<String>,
        }
        let to = self.current()?;
        let path = "/__krate/hostchild/list";
        let mut reply = self
            .request(&to, Method::GET, path, "", Bytes::new())
            .await?;
        let mut json = Vec::new();
        while let Some(f) = reply.body.frame().await {
            if let Ok(data) = f.map_err(unreachable)?.into_data() {
                json.extend_from_slice(&data);
            }
        }
        if reply.status != StatusCode::OK {
            return Err(unreachable(format!("status {}", reply.status)));
        }
        let l: List = serde_json::from_slice(&json).map_err(bad_result)?;
        Ok([l.funcs, l.streams, l.signals])
    }
}
