use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Instant, SystemTime};

use http::StatusCode;
use krate_native_platform::{Request, Response};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::{Frame, Payload, WireError};
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, JoinSet};

use super::{Event, Identity, Server, bad_request, error_payload, frames_response, guard, write};
use crate::registry::{Ctx, Export};

/// The running calls of every window, for the cancel endpoint.
#[derive(Default)]
pub(super) struct Calls(Mutex<HashMap<(Arc<str>, i64), AbortHandle>>);

impl Calls {
    fn insert(&self, key: (Arc<str>, i64), handle: AbortHandle) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, handle);
    }

    fn remove(&self, key: &(Arc<str>, i64)) -> Option<AbortHandle> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key)
    }
}

struct Call {
    id: i64,
    name: String,
    args: Payload,
}

fn parse_calls(frame: &Frame) -> Result<Vec<Call>, WireError> {
    let mut calls: Vec<Call> = Vec::new();
    let mut reader = frame.reader();
    reader.object(|r, key| {
        if key != "calls" {
            return r.skip().map(drop);
        }
        r.array(|r| {
            let (mut id, mut name, mut args) = (None, None, Payload::no_args());
            r.object(|r, key| {
                match key {
                    "id" => id = Some(r.int()?),
                    "fn" => name = Some(r.string()?.into_owned()),
                    "args" => args = frame.part(r.skip()?),
                    _ => drop(r.skip()?),
                }
                Ok(())
            })?;
            let (Some(id), Some(name)) = (id, name) else {
                return Err(WireError("a call needs id and fn".into()));
            };
            if calls.iter().any(|c| c.id == id) {
                return Err(WireError(format!("duplicate call id {id}")));
            }
            calls.push(Call { id, name, args });
            Ok(())
        })
    })?;
    reader.finish()?;
    Ok(calls)
}

/// The calls and streams a cancel request names.
fn parse_cancel(frame: &Frame) -> Result<(Vec<i64>, Vec<String>), WireError> {
    let (mut ids, mut streams) = (Vec::new(), Vec::new());
    let mut reader = frame.reader();
    reader.object(|r, key| match key {
        "ids" => r.array(|r| r.int().map(|i| ids.push(i))),
        "streams" => r.array(|r| r.string().map(|s| streams.push(s.into_owned()))),
        _ => r.skip().map(drop),
    })?;
    reader.finish()?;
    Ok((ids, streams))
}

impl Server {
    pub(super) async fn call(self: Arc<Self>, r: Request) -> Response {
        let calls = match Frame::parse(r.body.clone()).and_then(|f| parse_calls(&f)) {
            Ok(calls) => calls,
            Err(e) => return bad_request(e),
        };
        let who = self.identity(&r);
        let (tx, rx) = mpsc::channel(8);
        // Dropping the set, when the webview drops the response, aborts
        // whatever still runs.
        let mut running = JoinSet::new();
        let mut keys = HashMap::new();
        for call in calls {
            let key = (who.window.clone(), call.id);
            let handle = running.spawn(self.clone().run(who.clone(), call));
            keys.insert(handle.id(), key.clone());
            self.calls.insert(key, handle);
        }
        tokio::spawn(async move {
            loop {
                let done = tokio::select! {
                    done = running.join_next_with_id() => done,
                    () = tx.closed() => None,
                };
                let Some(done) = done else { break };
                let (id, frame) = match done {
                    Ok((id, frame)) => (id, Some(frame)),
                    Err(e) => (e.id(), None),
                };
                let Some(key) = keys.remove(&id) else {
                    continue;
                };
                self.calls.remove(&key);
                let frame = frame.unwrap_or_else(|| error_frame(key.1, &HostError::canceled()));
                if write(&tx, &frame).await.is_err() {
                    break;
                }
            }
            for key in keys.values() {
                self.calls.remove(key);
            }
        });
        frames_response(rx)
    }

    /// Runs one call to its result frame.
    async fn run(self: Arc<Self>, who: Identity, call: Call) -> Frame {
        let started = Instant::now();
        let export = self.options.registry.find(&call.name, self.caller(&who));
        let result = match export {
            Ok(Some(Export::Func(f))) => {
                let ctx = Ctx::from_window(who.window.clone());
                let args = call.args.clone();
                guard(async move { f(ctx, args).await })
                    .await
                    .unwrap_or_else(|p| Err(p.into_error(self.options.dev)))
            }
            Ok(Some(Export::Stream(f))) => {
                return self.start_stream(who, call.id, call.name, call.args, f);
            }
            Ok(_) => Err(HostError::not_found(format!(
                "no such function {:?}",
                call.name
            ))),
            Err(e) => Err(e),
        };
        self.observe(|| Event {
            kind: "call",
            id: call.id,
            name: call.name.clone(),
            window: who.window.clone(),
            time: SystemTime::now(),
            duration: started.elapsed(),
            error: result.as_ref().err().cloned(),
        });
        result_frame(call.id, result)
    }

    pub(super) fn cancel(&self, r: &Request) -> Response {
        let (ids, streams) = match Frame::parse(r.body.clone()).and_then(|f| parse_cancel(&f)) {
            Ok(named) => named,
            Err(e) => return bad_request(e),
        };
        let who = self.identity(r);
        for id in ids {
            // The entry is gone when the call finished; aborting is harmless
            // when it does so at the same time.
            let calls = self.calls.0.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(handle) = calls.get(&(who.window.clone(), id)) {
                handle.abort();
            }
        }
        for id in streams {
            self.streams.cancel(&id, &who.window);
        }
        Response::new(StatusCode::NO_CONTENT)
    }
}

fn error_frame(id: i64, e: &HostError) -> Frame {
    Frame::with_id(id, "err", &error_payload(e))
}

fn result_frame(id: i64, result: HostResult<Payload>) -> Frame {
    match result {
        Ok(value) => Frame::with_id(id, "ok", &value),
        Err(e) => error_frame(id, &e),
    }
}
