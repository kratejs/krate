//! The reload hub: every open tab's event stream, and the revision that
//! names the dev output's state.
//!
//! A document response carries the revision current when its request
//! arrived (`Server-Timing: krate-revision`). The tab's stream sends it
//! back (`?since=` or `Last-Event-ID`): a different revision means the
//! tab missed a rebuild between its document and its subscription, and it
//! reloads once.
//!
//! Each subscriber has a bounded queue. A subscriber that falls behind
//! loses its backlog and gets one full reload instead, which covers every
//! event it missed.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

/// The SSE event names the dev client listens to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Reload,
    BuildError,
    BuildWarnings,
    BuildStart,
    BuildEnd,
    ClientError,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Reload => "reload",
            Kind::BuildError => "build-error",
            Kind::BuildWarnings => "build-warnings",
            Kind::BuildStart => "build-start",
            Kind::BuildEnd => "build-end",
            Kind::ClientError => "client-error",
        }
    }
}

/// One event for one subscriber.
#[derive(Clone, Debug)]
pub struct Event {
    pub kind: Kind,
    /// The revision after this event (reloads only).
    pub revision: Option<String>,
    pub data: serde_json::Value,
}

impl Event {
    /// The event in SSE wire form.
    pub fn wire(&self) -> String {
        let mut s = String::new();
        if let Some(r) = &self.revision {
            s.push_str("id: ");
            s.push_str(r);
            s.push('\n');
        }
        s.push_str("event: ");
        s.push_str(self.kind.name());
        s.push_str("\ndata: ");
        s.push_str(&self.data.to_string());
        s.push_str("\n\n");
        s
    }
}

/// How many events a subscriber may have waiting.
const QUEUE: usize = 32;

/// A subscriber's queue.
pub struct Queue {
    events: Mutex<VecDeque<Event>>,
    notify: Notify,
}

impl Queue {
    /// The next event.
    pub async fn next(&self) -> Event {
        loop {
            let wait = self.notify.notified();
            if let Some(e) = self.events.lock().expect("queue").pop_front() {
                return e;
            }
            wait.await;
        }
    }

    fn push(&self, ev: Event) {
        let mut q = self.events.lock().expect("queue");
        if q.len() >= QUEUE {
            if ev.kind != Kind::Reload {
                return;
            }
            // The backlog is superseded by one full reload.
            q.clear();
            q.push_back(Event {
                data: serde_json::json!({}),
                ..ev
            });
        } else {
            q.push_back(ev);
        }
        drop(q);
        self.notify.notify_one();
    }
}

struct Sub {
    /// The URL path of the tab's document (below the base path).
    page: String,
    queue: Arc<Queue>,
}

struct State {
    revision: String,
    subs: HashMap<u64, Sub>,
    /// Failed sidecars and middleware that have not recovered, by source.
    server_errors: BTreeMap<String, serde_json::Value>,
    client_errors: VecDeque<serde_json::Value>,
}

/// Every open tab's stream. `Send + Sync`.
pub struct Hub {
    state: Mutex<State>,
    /// Set when the server stops: every stream ends.
    closed: tokio::sync::watch::Sender<bool>,
    next: AtomicU64,
    /// Reload events published (for `/__krate/state`).
    pub reloads: AtomicU64,
}

fn new_revision() -> String {
    krate_serve::sidecar::random_secret()[..16].to_owned()
}

impl Default for Hub {
    fn default() -> Self {
        Hub {
            state: Mutex::new(State {
                revision: new_revision(),
                subs: HashMap::new(),
                server_errors: BTreeMap::new(),
                client_errors: VecDeque::new(),
            }),
            next: AtomicU64::new(1),
            reloads: AtomicU64::new(0),
            closed: tokio::sync::watch::channel(false).0,
        }
    }
}

impl Hub {
    /// The revision now.
    pub fn revision(&self) -> String {
        self.state.lock().expect("hub").revision.clone()
    }

    /// Registers a tab showing `page`. The revision is read under the same
    /// lock, so an event is either before it (and reflected by it) or
    /// delivered on the queue.
    pub fn subscribe(&self, page: String) -> (u64, Arc<Queue>, String) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let queue = Arc::new(Queue {
            events: Mutex::new(VecDeque::new()),
            notify: Notify::new(),
        });
        let mut st = self.state.lock().expect("hub");
        st.subs.insert(
            id,
            Sub {
                page,
                queue: queue.clone(),
            },
        );
        (id, queue, st.revision.clone())
    }

    /// Ends every stream (the server is stopping).
    pub fn close(&self) {
        let _ = self.closed.send(true);
    }

    /// Resolves once the server stops.
    pub async fn closing(&self) {
        let mut rx = self.closed.subscribe();
        let _ = rx.wait_for(|c| *c).await;
    }

    pub fn unsubscribe(&self, id: u64) {
        self.state.lock().expect("hub").subs.remove(&id);
    }

    /// The URL paths of the open tabs.
    pub fn open_pages(&self) -> Vec<String> {
        let st = self.state.lock().expect("hub");
        let mut v: Vec<String> = st.subs.values().map(|s| s.page.clone()).collect();
        v.sort();
        v.dedup();
        v
    }

    pub fn subscribers(&self) -> usize {
        self.state.lock().expect("hub").subs.len()
    }

    /// A rebuild finished: a new revision, and a reload for the tabs that
    /// show one of `routes` (route patterns; None reloads every tab).
    pub fn reload(&self, routes: Option<Vec<String>>, css_only: bool) {
        self.reload_with(routes, css_only, None);
    }

    /// A reload that may carry text edits by route pattern (`textPatch`):
    /// a tab on one of those routes applies them in place.
    pub fn reload_with(
        &self,
        routes: Option<Vec<String>>,
        css_only: bool,
        text_patch: Option<serde_json::Value>,
    ) {
        let mut st = self.state.lock().expect("hub");
        st.revision = new_revision();
        self.reloads.fetch_add(1, Ordering::Relaxed);
        let mut data = serde_json::json!({ "cssOnly": css_only });
        if let Some(r) = routes {
            data["pages"] = r.into();
        }
        if let Some(p) = text_patch {
            data["textPatch"] = p;
        }
        let ev = Event {
            kind: Kind::Reload,
            revision: Some(st.revision.clone()),
            data,
        };
        for s in st.subs.values() {
            s.queue.push(ev.clone());
        }
    }

    /// Sends an event to the tabs whose page passes `to`.
    pub fn send(&self, kind: Kind, data: serde_json::Value, to: impl Fn(&str) -> bool) {
        let st = self.state.lock().expect("hub");
        let ev = Event {
            kind,
            revision: None,
            data,
        };
        for s in st.subs.values().filter(|s| to(&s.page)) {
            s.queue.push(ev.clone());
        }
    }

    /// A browser reported an error: kept for `/__krate/state` and echoed to
    /// every tab.
    pub fn client_error(&self, err: serde_json::Value) {
        {
            let mut st = self.state.lock().expect("hub");
            st.client_errors.push_back(err.clone());
            while st.client_errors.len() > 50 {
                st.client_errors.pop_front();
            }
        }
        self.send(
            Kind::ClientError,
            serde_json::json!({ "type": "client-error", "clientError": err }),
            |_| true,
        );
    }

    /// A server-side part failed (shown in every tab until it recovers).
    pub fn server_error(&self, source: &str, err: serde_json::Value) {
        self.state
            .lock()
            .expect("hub")
            .server_errors
            .insert(source.to_owned(), err.clone());
        self.send(
            Kind::ClientError,
            serde_json::json!({ "type": "client-error", "clientError": err }),
            |_| true,
        );
    }

    pub fn clear_server_error(&self, source: &str) {
        self.state.lock().expect("hub").server_errors.remove(source);
    }

    pub fn server_errors(&self) -> Vec<serde_json::Value> {
        self.state
            .lock()
            .expect("hub")
            .server_errors
            .values()
            .cloned()
            .collect()
    }

    pub fn client_errors(&self) -> Vec<serde_json::Value> {
        self.state
            .lock()
            .expect("hub")
            .client_errors
            .iter()
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reload_bumps_the_revision_and_reaches_subscribers() {
        let hub = Hub::default();
        let (_, q, r0) = hub.subscribe("/".into());
        hub.reload(Some(vec!["/".into()]), false);
        let ev = q.next().await;
        assert_eq!(ev.kind, Kind::Reload);
        assert_ne!(ev.revision.as_deref(), Some(r0.as_str()));
        assert_eq!(ev.revision.unwrap(), hub.revision());
        assert_eq!(ev.data["pages"][0], "/");
    }

    #[tokio::test]
    async fn a_slow_subscriber_gets_one_full_reload() {
        let hub = Hub::default();
        let (_, q, _) = hub.subscribe("/a".into());
        for _ in 0..(QUEUE + 5) {
            hub.reload(Some(vec!["/b".into()]), false);
        }
        let events: Vec<Event> = q.events.lock().unwrap().drain(..).collect();
        // The backlog became one full reload (no pages: every tab
        // reloads), followed by the events after it.
        assert_eq!(events.len(), 5);
        assert!(events[0].data.get("pages").is_none());
        assert_eq!(
            events.last().unwrap().revision.as_deref(),
            Some(hub.revision().as_str())
        );
    }

    #[test]
    fn wire_format() {
        let e = Event {
            kind: Kind::Reload,
            revision: Some("r1".into()),
            data: serde_json::json!({}),
        };
        assert_eq!(e.wire(), "id: r1\nevent: reload\ndata: {}\n\n");
    }
}
