//! What a dev run adds to the origin: hot reload messages, the log of host
//! traffic and the errors pages report.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderValue, Method, StatusCode, header};
use krate_native_platform::{Body, Request, Response};
use krate_native_proto::wire::{Date, Frame, Payload};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc, watch};

use crate::scheme::{Event, FRAMES};

const KEEP_EVENTS: usize = 500;
const KEEP_ALIVE: Duration = Duration::from_secs(25);
const MAX_CLIENT_ERROR: usize = 64 << 10;
const MAX_STACK_LINES: usize = 12;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Logged {
    seq: i64,
    kind: &'static str,
    #[serde(skip_serializing_if = "is_zero")]
    id: i64,
    #[serde(rename = "fn")]
    name: String,
    #[serde(skip_serializing_if = "str::is_empty")]
    window: Arc<str>,
    time: String,
    #[serde(skip_serializing_if = "is_zero")]
    dur_ns: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    code: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    message: String,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// The news of the build.
pub const HMR: &str = "/__krate/hmr";

pub struct DevTools {
    hmr: broadcast::Sender<Bytes>,
    /// The build error on show, for windows that open after it.
    build_error: Mutex<Option<Bytes>>,
    events: Mutex<VecDeque<(i64, Bytes)>>,
    /// The number of the newest event.
    newest: watch::Sender<i64>,
}

fn stream(rx: mpsc::Receiver<Bytes>) -> Response {
    let mut r = Response::full(StatusCode::OK, FRAMES, Bytes::new())
        .header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r.body = Body::Stream(rx);
    r
}

pub(crate) fn hmr_frame(json: impl Into<Bytes>) -> Bytes {
    Frame::with_key("hmr", &Payload::from_json(json)).encode()
}

impl DevTools {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            hmr: broadcast::channel(64).0,
            build_error: Mutex::default(),
            events: Mutex::default(),
            newest: watch::channel(0).0,
        })
    }

    /// Sends one message of the build to every window.
    pub fn publish(&self, message: &str) -> Result<(), String> {
        let value: serde_json::Value =
            serde_json::from_str(message).map_err(|e| format!("hmr message is not JSON: {e}"))?;
        if !value.is_object() {
            return Err("hmr message must be a JSON object".into());
        }
        let frame = hmr_frame(value.to_string());
        let mut shown = self
            .build_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match value["type"].as_str() {
            Some("build-error") => *shown = Some(frame.clone()),
            Some("reload") => *shown = None,
            _ => {}
        }
        // Nobody listening is fine.
        let _ = self.hmr.send(frame);
        Ok(())
    }

    /// Records host traffic.
    pub fn record(&self, e: Event) {
        let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        let seq = *self.newest.borrow() + 1;
        let (code, message) = e
            .error
            .map(|e| (e.code.into_owned(), e.message))
            .unwrap_or_default();
        let logged = Logged {
            seq,
            kind: e.kind,
            id: e.id,
            name: e.name,
            window: e.window,
            time: Date::from(e.time).to_string(),
            dur_ns: i64::try_from(e.duration.as_nanos()).unwrap_or(i64::MAX),
            code,
            message,
        };
        let json = serde_json::to_string(&logged).unwrap_or_default();
        events.push_back((
            seq,
            Frame::with_key("ev", &Payload::from_json(json)).encode(),
        ));
        if events.len() > KEEP_EVENTS {
            events.pop_front();
        }
        self.newest.send_replace(seq);
    }

    /// Answers the dev endpoints. `window` is where the request came from.
    pub fn serve(self: &Arc<Self>, r: &Request, window: Option<&str>) -> Option<Response> {
        let (method, answer): (_, fn(&Arc<Self>, &Request, Option<&str>) -> Response) =
            match r.path() {
                HMR => (Method::GET, |d, _, _| d.serve_hmr()),
                "/__krate/dev/events" => (Method::GET, |d, r, _| d.serve_events(r)),
                "/__krate/dev/client-error" => (Method::POST, |_, r, w| client_error(r, w)),
                _ => return None,
            };
        if r.method != method {
            return Some(Response::wrong_method(if method == Method::GET {
                "GET"
            } else {
                "POST"
            }));
        }
        Some(answer(self, r, window))
    }

    fn serve_hmr(self: &Arc<Self>) -> Response {
        let (tx, rx) = mpsc::channel(4);
        let mut messages = self.hmr.subscribe();
        let shown = self
            .build_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        tokio::spawn(async move {
            let hello = hmr_frame(r#"{"type":"connected"}"#);
            for frame in [Some(hello), shown].into_iter().flatten() {
                if tx.send(frame).await.is_err() {
                    return;
                }
            }
            loop {
                let frame = tokio::select! {
                    m = messages.recv() => match m {
                        Ok(frame) => frame,
                        // A window that fell behind misses old messages.
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => return,
                    },
                    () = tokio::time::sleep(KEEP_ALIVE) => hmr_frame(r#"{"type":"ping"}"#),
                    () = tx.closed() => return,
                };
                if tx.send(frame).await.is_err() {
                    return;
                }
            }
        });
        stream(rx)
    }

    /// The events after `since`; with `follow=1` also those still to come.
    fn serve_events(self: &Arc<Self>, r: &Request) -> Response {
        let mut since: i64 = r
            .query_param("since")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let follow = r.query_param("follow").as_deref() == Some("1");
        let (tx, rx) = mpsc::channel(16);
        let dev = self.clone();
        let mut newest = self.newest.subscribe();
        tokio::spawn(async move {
            loop {
                let fresh: Vec<_> = {
                    let events = dev.events.lock().unwrap_or_else(PoisonError::into_inner);
                    events.iter().filter(|(n, _)| *n > since).cloned().collect()
                };
                for (n, frame) in fresh {
                    if tx.send(frame).await.is_err() {
                        return;
                    }
                    since = n;
                }
                if !follow {
                    return;
                }
                tokio::select! {
                    r = newest.wait_for(|n| *n > since) => if r.is_err() { return },
                    () = tx.closed() => return,
                }
            }
        });
        stream(rx)
    }
}

/// What the dev overlay posts when a page fails.
#[derive(Default, Deserialize)]
#[serde(default)]
struct ClientError {
    message: String,
    stack: String,
    url: String,
    line: i64,
    col: i64,
    kind: String,
    window: String,
}

fn client_error(r: &Request, window: Option<&str>) -> Response {
    let body = &r.body[..r.body.len().min(MAX_CLIENT_ERROR)];
    if let Ok(e) = serde_json::from_slice::<ClientError>(body)
        && !e.message.is_empty()
    {
        // The shell knows the window better than the page does.
        for line in e.log_lines(window.unwrap_or(&e.window)) {
            eprintln!("krate-shell: {line}");
        }
    }
    Response::new(StatusCode::NO_CONTENT)
}

impl ClientError {
    fn log_lines(&self, window: &str) -> Vec<String> {
        let window = if window.is_empty() { "main" } else { window };
        let prefix = match self.kind.as_str() {
            "unhandledrejection" => "unhandled rejection: ",
            "console" => "console.error: ",
            _ => "",
        };
        let head = format!(
            "{prefix}{}",
            self.message.lines().next().unwrap_or_default()
        );
        let mut first = format!("[webview] {window}: {head}");
        if self.stack.trim().is_empty() && !self.url.is_empty() {
            first += &match self.line {
                1.. => format!(" ({}:{}:{})", self.url, self.line, self.col),
                _ => format!(" ({})", self.url),
            };
        }
        let mut out = vec![first];
        let stack = self
            .stack
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && *l != head);
        for (n, line) in stack.enumerate() {
            if n == MAX_STACK_LINES {
                out.push("[webview]     ...".into());
                break;
            }
            out.push(format!("[webview]     {line}"));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use krate_native_proto::wire::FrameBuffer;
    use std::time::SystemTime;

    async fn next(body: &mut Body, buffer: &mut FrameBuffer) -> String {
        loop {
            if let Some(f) = buffer.next().expect("a frame") {
                return f.json().to_owned();
            }
            buffer.push(body.chunk().await.expect("more"));
        }
    }

    #[tokio::test]
    async fn a_late_window_still_sees_the_build_error() {
        let dev = DevTools::new();
        assert!(dev.publish("nope").is_err() && dev.publish("[1]").is_err());
        dev.publish(r#"{"type":"build-error","message":"x"}"#)
            .expect("valid");
        let get = || {
            dev.serve(&Request::new(Method::GET, "/__krate/hmr"), None)
                .expect("served")
                .body
        };
        let (mut body, mut b) = (get(), FrameBuffer::default());
        assert_eq!(
            next(&mut body, &mut b).await,
            r#"{"hmr":{"type":"connected"}}"#
        );
        assert!(next(&mut body, &mut b).await.contains("build-error"));
        dev.publish(r#"{"type":"reload"}"#).expect("valid");
        assert_eq!(
            next(&mut body, &mut b).await,
            r#"{"hmr":{"type":"reload"}}"#
        );
        let (mut body, mut b) = (get(), FrameBuffer::default());
        next(&mut body, &mut b).await;
        dev.publish(r#"{"type":"css"}"#).expect("valid");
        assert!(
            next(&mut body, &mut b).await.contains("css"),
            "the error is not shown any more"
        );
    }

    #[tokio::test]
    async fn events_are_numbered_and_followed() {
        let dev = DevTools::new();
        let event = |name: &str| Event {
            kind: "call",
            id: 1,
            name: name.into(),
            window: "main".into(),
            time: SystemTime::UNIX_EPOCH,
            duration: Duration::from_nanos(5),
            error: None,
        };
        for i in 0..KEEP_EVENTS + 2 {
            dev.record(event(&format!("a.{i}")));
        }
        let r = Request::new(Method::GET, "/__krate/dev/events?since=501&follow=1");
        let (mut body, mut b) = (
            dev.serve(&r, None).expect("served").body,
            FrameBuffer::default(),
        );
        assert_eq!(
            next(&mut body, &mut b).await,
            r#"{"ev":{"seq":502,"kind":"call","id":1,"fn":"a.501","window":"main","time":"1970-01-01T00:00:00.000Z","durNs":5}}"#
        );
        dev.record(event("late"));
        assert!(next(&mut body, &mut b).await.contains(r#""seq":503"#));
        let all = dev
            .serve(&Request::new(Method::GET, "/__krate/dev/events"), None)
            .expect("served");
        let mut b = FrameBuffer::default();
        b.push(all.body.collect().await.into());
        let mut n = 0;
        while b.next().expect("a frame").is_some() {
            n += 1;
        }
        assert_eq!(n, KEEP_EVENTS);
    }

    #[test]
    fn client_errors_print_like_a_terminal_log() {
        let e = ClientError {
            message: "boom\nmore".into(),
            stack: "Error: boom\n  at a.js:1\n".into(),
            kind: "unhandledrejection".into(),
            ..Default::default()
        };
        assert_eq!(
            e.log_lines(""),
            [
                "[webview] main: unhandled rejection: boom",
                "[webview]     Error: boom",
                "[webview]     at a.js:1"
            ]
        );
        let e = ClientError {
            message: "x".into(),
            url: "/a.js".into(),
            line: 3,
            col: 4,
            ..Default::default()
        };
        assert_eq!(e.log_lines("w2"), ["[webview] w2: x (/a.js:3:4)"]);
    }
}
