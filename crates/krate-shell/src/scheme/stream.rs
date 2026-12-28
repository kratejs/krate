use std::collections::HashMap;
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Instant, SystemTime};

use http::StatusCode;
use krate_native_platform::{Request, Response};
use krate_native_proto::HostError;
use krate_native_proto::wire::{Frame, Payload};
use tokio::sync::{mpsc, oneshot};

use super::{
    Event, Identity, STREAM_TTL, Server, error_payload, frames_response, guard, refuse, write,
};
use crate::registry::{Ctx, Emitter, StreamFn};

/// The streams that were started and not read to their end.
#[derive(Default)]
pub(super) struct Streams {
    next: AtomicU64,
    open: Mutex<HashMap<String, Stream>>,
}

struct Stream {
    who: Identity,
    /// Hands the response channel to the waiting producer. Taken when the
    /// page opens the stream, which it can do once.
    start: Option<oneshot::Sender<mpsc::Sender<bytes::Bytes>>>,
    /// Dropping it ends the producer.
    _alive: oneshot::Sender<()>,
}

impl Streams {
    fn with<T>(&self, f: impl FnOnce(&mut HashMap<String, Stream>) -> T) -> T {
        f(&mut self.open.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub(super) fn cancel(&self, id: &str, window: &str) {
        self.with(|open| {
            if open.get(id).is_some_and(|s| *s.who.window == *window) {
                open.remove(id);
            }
        });
    }
}

impl Server {
    /// Parks a producer until the page opens its stream and returns the
    /// result frame that names the stream.
    pub(super) fn start_stream(
        self: Arc<Self>,
        who: Identity,
        call: i64,
        name: String,
        args: Payload,
        f: Arc<StreamFn>,
    ) -> Frame {
        let id = format!("s{}", self.streams.next.fetch_add(1, Ordering::Relaxed) + 1);
        let (start, started) = oneshot::channel();
        let (alive, canceled) = oneshot::channel();
        let stream = Stream {
            who: who.clone(),
            start: Some(start),
            _alive: alive,
        };
        self.streams.with(|open| open.insert(id.clone(), stream));
        let frame = Frame::with_id(
            call,
            "stream",
            // The id is plain ASCII.
            &Payload::from_json(format!("\"{id}\"")),
        );
        tokio::spawn(async move {
            let opened = Instant::now();
            let event = |kind, error| Event {
                kind,
                id: call,
                name: name.clone(),
                window: who.window.clone(),
                time: SystemTime::now(),
                duration: opened.elapsed(),
                error,
            };
            self.observe(|| event("stream-open", None));
            let error = tokio::select! {
                error = self.produce(&who, started, args, f) => error,
                _ = canceled => Some(HostError::canceled()),
            };
            self.streams.with(|open| open.remove(&id));
            self.observe(|| event("stream-end", error));
        });
        frame
    }

    /// Runs a producer from the moment its stream is opened. Returns the
    /// error it ended with.
    async fn produce(
        &self,
        who: &Identity,
        started: oneshot::Receiver<mpsc::Sender<bytes::Bytes>>,
        args: Payload,
        f: Arc<StreamFn>,
    ) -> Option<HostError> {
        let Ok(Ok(out)) = tokio::time::timeout(STREAM_TTL, started).await else {
            return Some(HostError::canceled());
        };
        let (emitter, mut values) = Emitter::channel();
        let ctx = Ctx::from_window(who.window.clone());
        let mut producer = pin!(guard(async move { f(ctx, args, emitter).await }));
        let mut result = None;
        let result = loop {
            tokio::select! {
                biased;
                // A reader that is gone ends the producer.
                () = out.closed() => return Some(HostError::canceled()),
                value = values.recv() => match (value, result.take()) {
                    (Some(v), done) => {
                        result = done;
                        if write(&out, &Frame::with_key("v", &v)).await.is_err() {
                            return Some(HostError::canceled());
                        }
                    }
                    (None, Some(r)) => break r,
                    (None, None) => break producer.await,
                },
                r = &mut producer, if result.is_none() => {
                    // What it sent last still goes out, but a clone of the
                    // emitter kept elsewhere cannot hold the stream open.
                    values.close();
                    result = Some(r);
                }
            }
        };
        let error = match result {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(e),
            Err(p) => Some(p.into_error(self.options.dev)),
        };
        let last = match &error {
            None => Frame::from_json("{\"end\":true}"),
            Some(e) => Frame::with_key("err", &error_payload(e)),
        };
        let _ = write(&out, &last).await;
        error
    }

    /// Opens a stream for reading. The producer runs with the permissions of
    /// the view that started it, so another view must not take its values.
    /// Without a native identity the id is all there is, as for calls.
    pub(super) fn open_stream(&self, r: &Request, id: &str) -> Response {
        let who = self.identity(r);
        let start = self.streams.with(|open| {
            let s = open.get_mut(id)?;
            if s.who.native && s.who != who {
                return None;
            }
            s.start.take()
        });
        let (tx, rx) = mpsc::channel(1);
        match start.map(|s| s.send(tx)) {
            Some(Ok(())) => frames_response(rx),
            _ => refuse(
                StatusCode::NOT_FOUND,
                &HostError::not_found("unknown or already opened stream"),
            ),
        }
    }
}
