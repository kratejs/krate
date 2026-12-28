use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use krate_native_platform::{Request, Response};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::{Frame, Payload};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep_until};

use super::{Event, Identity, Server, bad_request, error_payload, frames_response, write};
use crate::registry::Export;

const MAX_NAMES: usize = 256;

type Watched = watch::Receiver<Option<Payload>>;

impl Server {
    pub(super) fn signals(self: Arc<Self>, r: Request) -> Response {
        let mut names: Vec<String> = Vec::new();
        for n in r.query_param("names").unwrap_or_default().split(',') {
            if !n.is_empty() && !names.iter().any(|x| x == n) {
                names.push(n.into());
            }
        }
        if names.is_empty() || names.len() > MAX_NAMES {
            return bad_request(format!("names must list 1 to {MAX_NAMES} signals"));
        }
        let who = self.identity(&r);
        let (tx, rx) = mpsc::channel(4);
        tokio::spawn(async move {
            tokio::select! {
                () = self.watch(&who, names, &tx, r.quiet_flush) => {}
                () = tx.closed() => {}
            }
        });
        frames_response(rx)
    }

    fn find_signal(&self, who: &Identity, name: &str) -> HostResult<Watched> {
        match self.options.registry.find(name, self.caller(who))? {
            Some(Export::Signal(f)) => Ok(f()),
            _ => Err(HostError::not_found(format!("no such signal {name:?}"))),
        }
    }

    /// Sends the current value of each signal and then every change. A reader
    /// slower than a signal gets its latest value, not every value.
    async fn watch(
        &self,
        who: &Identity,
        names: Vec<String>,
        tx: &mpsc::Sender<Bytes>,
        quiet_flush: Option<Duration>,
    ) {
        // Each task waits for the next change of one signal and hands the
        // receiver back.
        let mut waiting = JoinSet::new();
        for name in names {
            match self.find_signal(who, &name) {
                Ok(rx) => {
                    self.observe(|| signal_event("signal-open", &name));
                    waiting.spawn(next_change(name, rx, true));
                }
                Err(e) => {
                    let frame = Frame::for_signal(&name, "err", &error_payload(&e));
                    if write(tx, &frame).await.is_err() {
                        return;
                    }
                }
            }
        }
        let mut flush_at: Option<Instant> = None;
        loop {
            let flush = async {
                match flush_at {
                    Some(at) => sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            let changed = tokio::select! {
                changed = waiting.join_next() => changed,
                () = flush => {
                    flush_at = None;
                    if write(tx, &Frame::from_json("{}")).await.is_err() {
                        return;
                    }
                    continue;
                }
            };
            match changed {
                None => return,
                // The signal's source is gone; the others go on.
                Some(Err(_) | Ok(None)) => {}
                Some(Ok(Some((name, rx, value)))) => {
                    self.observe(|| signal_event("signal", &name));
                    if write(tx, &Frame::for_signal(&name, "v", &value))
                        .await
                        .is_err()
                    {
                        return;
                    }
                    flush_at = quiet_flush.map(|d| Instant::now() + d);
                    waiting.spawn(next_change(name, rx, false));
                }
            }
        }
    }
}

async fn next_change(
    name: String,
    mut rx: Watched,
    mut first: bool,
) -> Option<(String, Watched, Payload)> {
    loop {
        if !std::mem::take(&mut first) {
            rx.changed().await.ok()?;
        }
        let value = rx.borrow_and_update().clone();
        if let Some(value) = value {
            return Some((name, rx, value));
        }
    }
}

fn signal_event(kind: &'static str, name: &str) -> Event {
    Event {
        kind,
        id: 0,
        name: name.into(),
        window: "".into(),
        time: SystemTime::now(),
        duration: Duration::ZERO,
        error: None,
    }
}
