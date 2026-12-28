//! Events for whoever listens: windows, menus, the tray and so on.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;
use serde::Serialize;
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;

use super::access;
use crate::registry::{Emitter, Registration};

/// A listener this far behind loses the oldest events.
const QUEUE: usize = 256;
/// Events kept for the first listener.
const KEEP: usize = 8;

/// Hands every event to all open streams of one id. Publishing never blocks,
/// so the main thread may do it.
pub struct Topic {
    /// Made for the first listener: it takes 20 KB, and most topics have none.
    live: OnceLock<broadcast::Sender<Payload>>,
    waiting: Mutex<VecDeque<Payload>>,
}

impl Topic {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            live: OnceLock::new(),
            waiting: Mutex::default(),
        })
    }

    pub fn publish<T: Serialize + ?Sized>(&self, event: &T) {
        if let Ok(event) = Payload::encode(event) {
            // Nobody listening is fine.
            if let Some(live) = self.live.get() {
                let _ = live.send(event);
            }
        }
    }

    /// How many listen now.
    pub fn listeners(&self) -> usize {
        self.live.get().map_or(0, broadcast::Sender::receiver_count)
    }

    /// Publishes an event that may come before any page can listen, such as
    /// the click that started the app. The next listener gets it.
    pub fn publish_kept<T: Serialize + ?Sized>(&self, event: &T) {
        let Ok(event) = Payload::encode(event) else {
            return;
        };
        // Under the lock, so that a listener that comes right now gets the
        // event once: from here or from the channel.
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(live) = self.live.get().filter(|live| live.receiver_count() > 0) {
            let _ = live.send(event);
            return;
        }
        if waiting.len() == KEEP {
            waiting.pop_front();
        }
        waiting.push_back(event);
    }

    fn listen(&self) -> (VecDeque<Payload>, broadcast::Receiver<Payload>) {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        let live = self.live.get_or_init(|| broadcast::channel(QUEUE).0);
        (std::mem::take(&mut *waiting), live.subscribe())
    }

    /// Sends every event from now on until the listener is gone.
    pub fn follow(&self, out: Emitter) -> impl Future<Output = HostResult<()>> + Send + use<> {
        let (kept, mut live) = self.listen();
        async move {
            for event in kept {
                out.send(event).await?;
            }
            loop {
                match live.recv().await {
                    Ok(event) => out.send(event).await?,
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return Ok(()),
                }
            }
        }
    }

    /// The stream a page opens with `id`.
    pub fn stream(self: &Arc<Self>, id: &'static str) -> Registration {
        let topic = self.clone();
        Registration::stream(id, access(id), move |_, _, out| topic.follow(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{Ctx, Export};
    use tokio::sync::mpsc;

    fn open(topic: &Arc<Topic>) -> mpsc::Receiver<Payload> {
        let Export::Stream(f) = topic.stream("krate/window.events").export else {
            unreachable!("a stream")
        };
        let (out, values) = Emitter::channel();
        tokio::spawn(f(Ctx::default(), Payload::no_args(), out));
        values
    }

    async fn next(values: &mut mpsc::Receiver<Payload>) -> String {
        values.recv().await.expect("open").json().to_owned()
    }

    #[tokio::test]
    async fn every_listener_gets_every_event() {
        let topic = Topic::new();
        topic.publish(&0);
        let (mut a, mut b) = (open(&topic), open(&topic));
        topic.publish(&1);
        topic.publish("two");
        for values in [&mut a, &mut b] {
            assert_eq!(next(values).await, "1", "what came before is gone");
            assert_eq!(next(values).await, "\"two\"");
        }
        drop(a);
        topic.publish(&3);
        assert_eq!(next(&mut b).await, "3");
    }

    #[tokio::test]
    async fn kept_events_wait_for_one_listener() {
        let topic = Topic::new();
        for n in 0..KEEP + 2 {
            topic.publish_kept(&n);
        }
        let mut a = open(&topic);
        topic.publish_kept(&"live");
        for n in 2..KEEP + 2 {
            assert_eq!(next(&mut a).await, n.to_string());
        }
        assert_eq!(next(&mut a).await, "\"live\"");
        let mut b = open(&topic);
        topic.publish(&"after");
        assert_eq!(
            next(&mut b).await,
            "\"after\"",
            "kept events are delivered once"
        );
    }

    #[tokio::test]
    async fn a_slow_listener_loses_the_oldest() {
        let topic = Topic::new();
        let mut a = open(&topic);
        for n in 0..QUEUE + 10 {
            topic.publish(&n);
        }
        assert_eq!(next(&mut a).await, "10");
    }
}
