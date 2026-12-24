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

use krate_diag::term::plain as strip_ansi;

use crate::feed::{self, Feed};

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

/// The page of a stream that names none: a tool that follows every page.
pub const EVERY_PAGE: &str = "*";

struct Sub {
    /// The URL path of the tab's document (below the base path), or
    /// [`EVERY_PAGE`].
    page: String,
    queue: Arc<Queue>,
}

struct State {
    revision: String,
    subs: HashMap<u64, Sub>,
    /// Failed sidecars and middleware that have not recovered, by source.
    server_errors: BTreeMap<String, serde_json::Value>,
    client_errors: VecDeque<serde_json::Value>,
    /// Page builds finished (Go's `rebuilds`) and when the last one did
    /// (Unix ms, 0 before the first).
    rebuilds: u64,
    last_event_at: u64,
}

/// Every open tab's stream. `Send + Sync`.
pub struct Hub {
    state: Mutex<State>,
    /// Set when the server stops: every stream ends.
    closed: tokio::sync::watch::Sender<bool>,
    next: AtomicU64,
    /// Reload events published (for `/__krate/state`).
    pub reloads: AtomicU64,
    /// Build records for the overlay's activity panel, oldest first.
    activity: Mutex<Activity>,
    /// The dev server's console lines for the overlay's log panel.
    logs: Mutex<Logs>,
    /// What happened, for the terminal.
    feed: Feed,
}

#[derive(Default)]
struct Activity {
    builds: VecDeque<serde_json::Value>,
    last_good_at: u64,
}

#[derive(Default)]
struct Logs {
    seq: u64,
    lines: VecDeque<serde_json::Value>,
}

/// Records the activity panel keeps (Go keeps 100).
const ACTIVITY_MAX: usize = 100;
/// Log lines kept (Go's `devLogCap`), and a stored line's limit.
const LOG_MAX: usize = 500;
const LOG_LINE_MAX: usize = 4 << 10;

/// Unix milliseconds now.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// A console line's level from its words (Go's `logErrorRe`, `logWarnRe`).
fn log_level(text: &str) -> &'static str {
    let words = || {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
    };
    let error = words().any(|w| {
        matches!(
            w.to_ascii_lowercase().as_str(),
            "error"
                | "errors"
                | "failed"
                | "failure"
                | "panic"
                | "fatal"
                | "exception"
                | "uncaught"
                | "unhandled"
        ) || (w.len() > 5
            && w.ends_with("Error")
            && w.starts_with(|c: char| c.is_ascii_uppercase()))
    });
    if error {
        return "error";
    }
    let warn = words().any(|w| {
        let l = w.to_ascii_lowercase();
        matches!(l.as_str(), "warn" | "warns" | "warning" | "warnings")
            || w.ends_with("Warning")
            || l.starts_with("deprecat")
    });
    if warn { "warn" } else { "info" }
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
                rebuilds: 0,
                last_event_at: 0,
            }),
            next: AtomicU64::new(1),
            reloads: AtomicU64::new(0),
            closed: tokio::sync::watch::channel(false).0,
            activity: Mutex::default(),
            logs: Mutex::default(),
            feed: Feed::default(),
        }
    }
}

impl Hub {
    /// Records a finished build (`/__krate/dev/activity`).
    pub fn record_build(&self, record: serde_json::Value) {
        let mut a = self.activity.lock().expect("activity");
        if record["ok"] == true {
            let end = record["start"].as_u64().unwrap_or(0)
                + record["durationMs"].as_f64().unwrap_or(0.0) as u64;
            a.last_good_at = a.last_good_at.max(end);
        }
        a.builds.push_back(record);
        while a.builds.len() > ACTIVITY_MAX {
            a.builds.pop_front();
        }
    }

    /// The id the next build record takes.
    pub fn next_build_id(&self) -> usize {
        self.activity
            .lock()
            .expect("activity")
            .builds
            .back()
            .and_then(|b| b["id"].as_u64())
            .map_or(1, |i| i as usize + 1)
    }

    /// The activity panel's payload (Go's `BuildActivitySnapshot`).
    pub fn activity(&self, building: bool) -> serde_json::Value {
        let a = self.activity.lock().expect("activity");
        let mut v = serde_json::json!({
            "builds": a.builds.iter().collect::<Vec<_>>(),
            "building": building,
        });
        if a.last_good_at > 0 {
            v["lastGoodAt"] = a.last_good_at.into();
        }
        v
    }

    /// Prints a console line and keeps it for the overlay's log panel
    /// (`src` is Go's log source: krate, browser, ...).
    pub fn log(&self, src: &str, text: &str, stderr: bool) {
        if stderr {
            krate_diag::errln!("{text}");
        } else {
            krate_diag::outln!("{text}");
        }
        self.keep(src, text);
    }

    /// Shows an event on the terminal. dev.log and the overlay's log panel
    /// get `logged`, in the format tools read there.
    pub fn event(&self, event: feed::Event, logged: &str) {
        self.feed.print(event);
        self.quiet(logged);
    }

    /// A line for dev.log and the log panel only.
    pub fn quiet(&self, logged: &str) {
        crate::devlog::mirror(logged);
        self.keep("krate", logged);
    }

    /// Keeps a line for the overlay's log panel.
    fn keep(&self, src: &str, text: &str) {
        let plain = strip_ansi(text);
        let plain = plain.trim();
        if plain.is_empty() {
            return;
        }
        let mut line = plain.to_owned();
        if line.len() > LOG_LINE_MAX {
            let mut cut = LOG_LINE_MAX;
            while !line.is_char_boundary(cut) {
                cut -= 1;
            }
            line.truncate(cut);
            line.push_str("...");
        }
        let mut l = self.logs.lock().expect("logs");
        l.seq += 1;
        let entry = serde_json::json!({
            "seq": l.seq,
            "t": now_ms(),
            "src": src,
            "lvl": log_level(plain),
            "text": line,
        });
        l.lines.push_back(entry);
        while l.lines.len() > LOG_MAX {
            l.lines.pop_front();
        }
    }

    /// The log lines after `since`, and the last sequence number.
    pub fn logs_since(&self, since: u64) -> (u64, Vec<serde_json::Value>) {
        let l = self.logs.lock().expect("logs");
        let lines = l
            .lines
            .iter()
            .filter(|x| x["seq"].as_u64().unwrap_or(0) > since)
            .cloned()
            .collect();
        (l.seq, lines)
    }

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
            let mut kept = err.clone();
            if let Some(m) = kept.as_object_mut() {
                m.insert("time".into(), crate::devlog::rfc3339_ms(now_ms()).into());
            }
            st.client_errors.push_back(kept);
            // Go's maxClientErrors.
            while st.client_errors.len() > 100 {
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

    pub fn has_server_error(&self, source: &str) -> bool {
        let state = self.state.lock().expect("hub");
        state.server_errors.contains_key(source)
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

    /// A page build finished (Go counts every published build result).
    pub fn note_build(&self) {
        let mut st = self.state.lock().expect("hub");
        st.rebuilds += 1;
        st.last_event_at = now_ms();
    }

    /// Build events published so far and the time of the last one (Unix
    /// ms, 0 before the first).
    pub fn build_events(&self) -> (u64, u64) {
        let st = self.state.lock().expect("hub");
        (st.rebuilds, st.last_event_at)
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

#[cfg(test)]
mod log_tests {
    use super::*;

    #[test]
    fn log_lines_are_classified_and_kept() {
        assert_eq!(log_level("  failed /about (3ms)"), "error");
        assert_eq!(log_level("TypeError: x is undefined"), "error");
        assert_eq!(log_level("warning KR1001 something"), "warn");
        assert_eq!(log_level("built / (ssg, 4ms)"), "info");
        let hub = Hub::default();
        hub.log("krate", "  \x1b[32mbuilt\x1b[0m /", false);
        hub.log("browser", "boom", true);
        let (seq, lines) = hub.logs_since(1);
        assert_eq!(seq, 2);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["src"], "browser");
        assert_eq!(hub.logs_since(0).1[0]["text"], "built /");
    }
}
