//! The dev server's [`Site`]: pages built on their first request.
//!
//! Each page has an entry: building, ready or failed (absent means not
//! built). Requests for a page that is building wait for that build
//! (single-flight). A file change marks the entries that read it stale:
//! the ones open in a tab (subscribed over SSE) build again at once and
//! their tabs reload; the others are dropped and build on their next
//! request.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use hyper::header::{self, HeaderName, HeaderValue};
use hyper::{Method, Request, StatusCode};
use krate_build::dev::{Built, DevSession, Failed, Resolution, Target};
use krate_build::routes::PageKind;
use krate_diag::{Diagnostic, Severity};
use krate_serve::body::{self, Body, Response};
use krate_serve::server::App;
use krate_serve::shell::Shell;
use krate_serve::sidecar::LogSink;
use krate_serve::site::{
    BoxFuture, HostNews, HostOutput, Intercept, Mode, Page, Params, Prepare, Resolved,
    RoutePattern, ServerParts, Site,
};
use tokio::sync::watch;

use crate::feed::{Event, Mark};
use crate::hub::{EVERY_PAGE, Hub, Kind};
use crate::sched::{HIGH, LOW, MID, Scheduler};
use crate::text_patch;

const C_RED: &str = "\x1b[31m";
const C_GREEN: &str = "\x1b[32m";
const C_DIM: &str = "\x1b[2m";
const C_RESET: &str = "\x1b[0m";

fn stylesheet(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("css"))
}

// FSEvents may deliver initial writes after the first build, either on
// their own or alongside a stylesheet edit. Compare only small regular
// scripts, falling back to normal invalidation on any read error.
fn script_digest(p: &Path) -> Option<blake3::Hash> {
    if !matches!(p.extension()?.to_str()?, "ts" | "tsx" | "js" | "jsx") {
        return None;
    }
    let meta = std::fs::symlink_metadata(p).ok()?;
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return None;
    }
    Some(blake3::hash(&std::fs::read(p).ok()?))
}

/// When a file was written: a save that puts the same text back is one too.
fn written_at(p: &Path) -> Option<std::time::SystemTime> {
    std::fs::symlink_metadata(p).ok()?.modified().ok()
}

/// The sources of pages that are built together: their digests and when they
/// were written, by [`source_as_built`] for the page.
type Sources = HashMap<PathBuf, (blake3::Hash, std::time::SystemTime)>;

fn sources(targets: &[Target]) -> Sources {
    let files: BTreeSet<&PathBuf> = targets.iter().map(|t| &t.route.source).collect();
    files
        .into_iter()
        .filter_map(|p| Some((p.clone(), script_digest(p).zip(written_at(p))?)))
        .collect()
}

/// A page's source as it was before its build, unless it was written since.
fn source_as_built(all: &Sources, source: &Path) -> Option<(blake3::Hash, std::time::SystemTime)> {
    let was = *all.get(source)?;
    (written_at(source) == Some(was.1)).then_some(was)
}

fn batch_scripts(files: &[PathBuf]) -> HashMap<&PathBuf, blake3::Hash> {
    if files.len() > 64 {
        return HashMap::new();
    }
    files
        .iter()
        .filter_map(|p| script_digest(p).map(|digest| (p, digest)))
        .collect()
}

/// A page that built.
pub struct Ready {
    pub built: Built,
    /// The page's source when the build started, unless it was written while
    /// the build ran: its digest and when it was written.
    source: Option<(blake3::Hash, std::time::SystemTime)>,
    /// The request-time page, for the server's renderer.
    page: Option<Arc<Page>>,
    /// The digests of the inputs as the build read them (an overflow rescan
    /// compares them).
    digests: Vec<(PathBuf, Option<blake3::Hash>)>,
}

type Outcome = Result<Arc<Ready>, Arc<Failed>>;

struct Flight {
    done: watch::Sender<Option<Outcome>>,
    priority: Arc<AtomicU8>,
    /// The change sequence when the build started.
    seq: u64,
    /// A file it read changed while it ran.
    dirty: bool,
}

enum State {
    Building(Flight),
    Ready(Arc<Ready>),
    Failed(Arc<Failed>),
}

struct Entry {
    target: Arc<Target>,
    state: State,
    used: u64,
}

#[derive(Default)]
struct Entries {
    map: HashMap<String, Entry>,
    tick: u64,
}

/// Limits of the ready pages kept.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub entries: usize,
    pub bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<usize>().ok());
        Limits {
            entries: env("KRATE_DEV_MAX_PAGES").unwrap_or(2048),
            bytes: env("KRATE_DEV_MAX_MB").unwrap_or(512) << 20,
        }
    }
}

/// Counters for `/__krate/state` and the tests.
#[derive(Default)]
pub struct Stats {
    pub builds: AtomicU64,
    pub failures: AtomicU64,
    pub evictions: AtomicU64,
}

/// The dev site's state (shared by the server, the watcher and the
/// build slots).
pub struct Inner {
    /// Keys of the pages an edit is building again, with the files of the
    /// edit.
    edited: Mutex<HashMap<String, Edited>>,
    /// Keys of the pages whose last build failed, with the errors printed.
    broken: Mutex<HashMap<String, String>>,
    /// What a request prepared, by its path: the page to render, none for a
    /// file. An edit, or a new list of the routes, may drop the page's entry
    /// before the same request renders it, and the file in the output is only
    /// the page's shell.
    prepared: Mutex<HashMap<String, Arc<Page>>>,
    /// The same for status pages, by their key.
    prepared_status: Mutex<HashMap<String, Arc<Ready>>>,
    pub session: Arc<DevSession>,
    pub hub: Arc<Hub>,
    sched: Scheduler,
    entries: Mutex<Entries>,
    /// URL path to the entry key that answers it.
    resolved: Mutex<HashMap<String, Option<String>>>,
    /// The entry keys of the tabs that were open when `resolved` was
    /// cleared, by URL path.
    shown: Mutex<HashMap<String, String>>,
    server: ServerParts,
    proxy: Option<crate::proxy::Proxy>,
    pub server_inputs: Mutex<BTreeSet<PathBuf>>,
    pub app: OnceLock<Weak<App>>,
    out: PathBuf,
    public: PathBuf,
    sidecar: bool,
    limits: Limits,
    /// Bumped for every batch of changes; builds compare against it.
    seq: AtomicU64,
    /// The files of the last batch of changes that was handled.
    handled: Mutex<Vec<String>>,
    /// Changed files by sequence, for builds that were running.
    changes: Mutex<Vec<(u64, BTreeSet<PathBuf>)>>,
    pub stats: Stats,
    /// The HTML files page builds wrote (entry keys).
    written: Mutex<HashSet<String>>,
    /// Site files written for the current state (sitemap, feeds).
    site_files: Mutex<bool>,
    /// Bumped when site files go stale: a write that started before keeps
    /// them stale.
    site_seq: AtomicU64,
    search_files: tokio::sync::Mutex<(u64, HashSet<PathBuf>)>,
    pub verbose: bool,
    /// Unix milliseconds when the server started (`/__krate/dev/info`).
    pub started_at: u64,
    pub last_request: Mutex<Instant>,
    /// The runtime the server runs on (build slots hand work back to it).
    rt: tokio::runtime::Handle,
    /// Asks the dev server to restart (a page needs the sidecar).
    pub restart: tokio::sync::watch::Sender<bool>,
    /// The file watcher, for the files pages read outside the project.
    watcher: OnceLock<crate::watch::Watcher>,
    /// The compiler of the Rust API routes.
    pub(crate) rust: crate::rustapi::Compiler,
}

/// The dev server's site. Cloning shares the state.
#[derive(Clone)]
pub struct DevSite(pub(crate) Arc<Inner>);

/// What the dev site needs at start.
pub struct SiteOptions {
    pub server: ServerParts,
    pub server_inputs: BTreeSet<PathBuf>,
    pub sidecar: bool,
    pub limits: Limits,
    pub slots: usize,
    pub verbose: bool,
    /// `devServer.proxy`.
    pub proxy: Option<crate::proxy::Proxy>,
}

impl DevSite {
    pub fn new(session: Arc<DevSession>, hub: Arc<Hub>, opts: SiteOptions) -> DevSite {
        let out = session.out_dir().to_path_buf();
        let public = session.public_dir();
        DevSite(Arc::new(Inner {
            sched: Scheduler::new(opts.slots),
            entries: Mutex::default(),
            resolved: Mutex::default(),
            shown: Mutex::default(),
            server: opts.server,
            proxy: opts.proxy,
            server_inputs: Mutex::new(opts.server_inputs),
            app: OnceLock::new(),
            out,
            public,
            sidecar: opts.sidecar,
            limits: opts.limits,
            seq: AtomicU64::new(0),
            handled: Mutex::default(),
            changes: Mutex::default(),
            stats: Stats::default(),
            written: Mutex::default(),
            site_files: Mutex::new(false),
            site_seq: AtomicU64::new(0),
            search_files: tokio::sync::Mutex::new((u64::MAX, HashSet::new())),
            edited: Mutex::default(),
            broken: Mutex::default(),
            prepared: Mutex::default(),
            prepared_status: Mutex::default(),
            verbose: opts.verbose,
            last_request: Mutex::new(Instant::now()),
            started_at: crate::hub::now_ms(),
            rt: tokio::runtime::Handle::current(),
            restart: tokio::sync::watch::channel(false).0,
            watcher: OnceLock::new(),
            rust: Default::default(),
            session,
            hub,
        }))
    }

    /// Ties the site to the server's state (its ISR cache).
    pub fn attach(&self, app: &Arc<App>) {
        let _ = self.0.app.set(Arc::downgrade(app));
    }

    /// Hands the site the file watcher (it stops with the site).
    pub fn set_watcher(&self, watcher: crate::watch::Watcher) {
        let inputs = self.0.server_inputs.lock().expect("server inputs").clone();
        watcher.watch_outside(&inputs);
        let _ = self.0.watcher.set(watcher);
    }

    pub fn inner(&self) -> &Arc<Inner> {
        &self.0
    }
}

/// Whether a request is a prefetch (built at low priority).
fn is_prefetch(h: &hyper::HeaderMap) -> bool {
    let has = |name: &str| {
        h.get(name)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.to_ascii_lowercase().contains("prefetch"))
    };
    has("sec-purpose") || has("purpose") || h.contains_key("x-krate-prefetch")
}

fn wants_html(h: &hyper::HeaderMap) -> bool {
    h.get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("text/html"))
}

/// The site files the dev server writes on request.
fn is_site_file(path: &str) -> bool {
    matches!(
        path,
        "/sitemap.xml"
            | "/robots.txt"
            | "/feed.xml"
            | "/atom.xml"
            | "/feed.json"
            | "/llms.txt"
            | "/llms-full.txt"
    ) || path.starts_with("/docs/data/")
        || path.starts_with("/docs/search/")
        || path.starts_with("/docs/") && path.ends_with("/index.md")
        || is_metadata_file(path)
}

/// What the metadata files of a pages directory (robots.ts, sitemap.ts,
/// manifest.ts, opengraph-image.tsx) are served as.
fn is_metadata_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or("");
    matches!(name, "sitemap.xml" | "robots.txt" | "manifest.webmanifest")
        || name.starts_with("opengraph-image")
        || name.starts_with("twitter-image")
}

impl Inner {
    /// The entry key for a URL path, or for a tab's identity (`key:...`,
    /// see [`Inner::tab_of`]).
    fn key_for(&self, path: &str) -> Option<String> {
        if let Some(k) = path.strip_prefix("key:") {
            return Some(k.to_owned());
        }
        let norm = krate_build::dev::normalize(path);
        if let Some(k) = self.resolved.lock().expect("resolved").get(&norm) {
            return k.clone();
        }
        None
    }

    /// Forgets what URL paths resolve to (the routes may have changed). The
    /// next request for one resolves it again; what the open tabs show is
    /// kept for their streams (see [`Inner::tab_key`]).
    fn forget_resolved(&self) {
        let open = self.hub.open_pages();
        let shown: HashMap<String, String> = open
            .into_iter()
            .filter_map(|p| Some((p.clone(), self.tab_key(&p)?)))
            .collect();
        *self.shown.lock().expect("shown") = shown;
        self.resolved.lock().expect("resolved").clear();
    }

    /// The entry key of the page an open tab shows. A stream without
    /// `?page=` is known by its URL path alone, which nothing resolves
    /// between a change of the routes and the tab's next request.
    fn tab_key(&self, page: &str) -> Option<String> {
        self.key_for(page)
            .or_else(|| self.shown.lock().expect("shown").get(page).cloned())
    }

    fn remember(&self, path: &str, key: Option<String>) {
        let mut r = self.resolved.lock().expect("resolved");
        if r.len() > 65_536 {
            r.clear();
        }
        r.insert(krate_build::dev::normalize(path), key);
    }

    /// The ready entry for a key, marking it used.
    fn ready(&self, key: &str) -> Option<Arc<Ready>> {
        let mut e = self.entries.lock().expect("entries");
        e.tick += 1;
        let tick = e.tick;
        let entry = e.map.get_mut(key)?;
        entry.used = tick;
        match &entry.state {
            State::Ready(r) => Some(r.clone()),
            _ => None,
        }
    }

    /// The page built, building it first when needed (one build for all
    /// concurrent requests).
    pub async fn ensure(self: &Arc<Self>, target: Target, priority: u8) -> Outcome {
        let key = target.key.clone();
        let mut rx = {
            let mut e = self.entries.lock().expect("entries");
            e.tick += 1;
            let tick = e.tick;
            match e.map.get_mut(&key) {
                Some(entry) => {
                    entry.used = tick;
                    match &entry.state {
                        State::Ready(r) => return Ok(r.clone()),
                        State::Failed(f) => return Err(f.clone()),
                        State::Building(f) => {
                            if f.priority.fetch_max(priority, Ordering::Relaxed) < priority {
                                self.sched.wake();
                            }
                            f.done.subscribe()
                        }
                    }
                }
                None => {
                    let (done, rx) = watch::channel(None);
                    let prio = Arc::new(AtomicU8::new(priority));
                    let target = Arc::new(target);
                    e.map.insert(
                        key.clone(),
                        Entry {
                            target: target.clone(),
                            state: State::Building(Flight {
                                done,
                                priority: prio.clone(),
                                seq: self.seq.load(Ordering::SeqCst),
                                dirty: false,
                            }),
                            used: tick,
                        },
                    );
                    let me = self.clone();
                    self.sched.submit(prio, move || me.run_build(&target));
                    rx
                }
            }
        };
        loop {
            if let Some(o) = rx.borrow_and_update().clone() {
                return o;
            }
            if rx.changed().await.is_err() {
                return Err(Arc::new(Failed {
                    diagnostics: vec![Diagnostic::error("the dev server stopped while building")],
                    inputs: BTreeSet::new(),
                }));
            }
        }
    }

    pub(crate) fn watch_outside(&self, inputs: &BTreeSet<PathBuf>) {
        if let Some(w) = self.watcher.get() {
            w.watch_outside(inputs);
        }
    }

    /// Keeps what a request prepared (see [`Inner::prepared`]).
    fn keep_prepared(&self, path: &str, page: Option<&Arc<Page>>) {
        let path = krate_build::dev::normalize(path);
        let mut all = self.prepared.lock().expect("prepared");
        match page {
            Some(p) => all.insert(path, p.clone()),
            None => all.remove(&path),
        };
    }

    /// Runs on a build slot.
    fn run_build(self: &Arc<Self>, target: &Arc<Target>) {
        let t0 = Instant::now();
        let written = written_at(&target.route.source);
        let source = script_digest(&target.route.source).zip(written);
        self.note_written([target.as_ref()]);
        let result = self.session.build(target);
        self.stats.builds.fetch_add(1, Ordering::Relaxed);
        let outcome: Outcome = match result {
            Ok(built) => {
                let digests = built
                    .inputs
                    .iter()
                    .map(|p| (p.clone(), self.session.digest_read(p)))
                    .collect();
                let page = request_time_page(&self.out, &built);
                let source = source.filter(|_| written_at(&target.route.source) == written);
                Ok(Arc::new(Ready {
                    built,
                    source,
                    page,
                    digests,
                }))
            }
            Err(f) => {
                self.stats.failures.fetch_add(1, Ordering::Relaxed);
                Err(Arc::new(f))
            }
        };
        self.watch_outside(match &outcome {
            Ok(r) => &r.built.inputs,
            Err(f) => &f.inputs,
        });
        self.log_build(target, &outcome, t0.elapsed());
        let (dirty, flight) = {
            let mut e = self.entries.lock().expect("entries");
            let Some(entry) = e.map.get_mut(&target.key) else {
                return;
            };
            let State::Building(f) = &entry.state else {
                return;
            };
            let inputs: BTreeSet<PathBuf> = match &outcome {
                Ok(r) => r.built.inputs.clone(),
                Err(f) => f.inputs.clone(),
            };
            let changed_since = self
                .changes
                .lock()
                .expect("changes")
                .iter()
                .filter(|(s, _)| *s > f.seq)
                .any(|(_, paths)| paths.iter().any(|p| inputs.contains(p)));
            let dirty = f.dirty || changed_since;
            let state = match &outcome {
                Ok(r) => State::Ready(r.clone()),
                Err(f) => State::Failed(f.clone()),
            };
            let State::Building(flight) = std::mem::replace(&mut entry.state, state) else {
                unreachable!()
            };
            (dirty, flight)
        };
        if let Ok(r) = &outcome
            && r.page.is_some()
            && let Some(app) = self.app.get().and_then(Weak::upgrade)
        {
            app.isr.invalidate(|_| true);
        }
        if dirty {
            // Before the build that ends here gives up its mark.
            self.mark_edited(&target.key, &BTreeSet::new());
        }
        let _ = flight.done.send(Some(outcome));
        if dirty {
            // It read a file that changed while it ran: its output and its
            // cached compile may be from the old contents.
            self.session.drop_cached(target);
            let me = self.clone();
            let key = target.key.clone();
            self.rt.spawn(async move {
                me.invalidate_keys(vec![key.clone()], Vec::new()).await;
                me.unmark_edited(&key);
            });
        }
        self.evict();
    }

    /// Builds of this page belong to an edit of these files until
    /// [`Self::unmark_edited`].
    fn mark_edited(&self, key: &str, files: &BTreeSet<PathBuf>) {
        let mut all = self.edited.lock().expect("edited");
        let e = all.entry(key.to_owned()).or_default();
        e.builds += 1;
        e.files.extend(files.iter().cloned());
    }

    fn unmark_edited(&self, key: &str) {
        let mut all = self.edited.lock().expect("edited");
        if let Some(e) = all.get_mut(key) {
            e.builds -= 1;
            if e.builds == 0 {
                all.remove(key);
            }
        }
    }

    fn log_build(&self, t: &Target, outcome: &Outcome, took: Duration) {
        let label;
        let path = match t.route.kind {
            PageKind::Status(code) => {
                label = format!("{code} page ({})", t.route.pattern);
                label.as_str()
            }
            PageKind::Page if t.template => t.pattern(),
            PageKind::Page => t.path.as_str(),
        };
        let hub = &self.hub;
        hub.note_build();
        // Pages an edit builds again are one line, printed with the edit.
        let edited = self.edited.lock().expect("edited").contains_key(&t.key);
        match outcome {
            Ok(r) => {
                let logged = format!(
                    "  {C_GREEN}built{C_RESET} {path} {C_DIM}({}, {:.0?}){C_RESET}",
                    r.built.mode, took
                );
                if self.broken.lock().expect("broken").remove(&t.key).is_some() {
                    hub.event(
                        Event::new(Mark::Done, format!("{path} fixed"), "").took(took),
                        &logged,
                    );
                } else if edited {
                    hub.quiet(&logged);
                } else {
                    hub.event(
                        Event::new(Mark::Done, path, r.built.mode.as_str()).took(took),
                        &logged,
                    );
                }
                self.report(&r.built.warnings);
            }
            Err(f) => {
                // The errors by what and where they are: the lines around one
                // may be what was edited.
                let text: String = f
                    .diagnostics
                    .iter()
                    .map(|d| format!("{}:{}:{} {}\n", d.file, d.line, d.col, d.message))
                    .collect();
                let before = self
                    .broken
                    .lock()
                    .expect("broken")
                    .insert(t.key.clone(), text.clone());
                // An edit that leaves the error as it was does not print it
                // again.
                let same = edited && before.is_some_and(|b| b == text);
                hub.event(
                    Event::new(
                        Mark::Failed,
                        path,
                        if same { "still failing" } else { "failed" },
                    )
                    .took(took),
                    &format!("  {C_RED}failed{C_RESET} {path} {C_DIM}({took:.0?}){C_RESET}"),
                );
                if same {
                    let all = krate_diag::report::for_terminal(self.session.root(), &f.diagnostics);
                    hub.quiet(all.trim_end());
                } else {
                    self.report(&f.diagnostics);
                }
            }
        }
        // The overlay's activity panel: one record per page build.
        let ms = took.as_secs_f64() * 1000.0;
        let (ok, diagnostics) = match outcome {
            Ok(_) => (true, 0),
            Err(f) => (false, f.diagnostics.len()),
        };
        hub.record_build(serde_json::json!({
            "id": hub.next_build_id(),
            "start": crate::hub::now_ms().saturating_sub(ms as u64),
            "durationMs": ms,
            "kind": "partial",
            "files": [],
            "routes": [reload_pattern(t)],
            "pages": 1,
            "ok": ok,
            "diagnostics": diagnostics,
        }));
    }

    /// Keeps the ready pages within the limits, dropping the least recently
    /// used ones that no tab shows.
    fn evict(&self) {
        let open: BTreeSet<String> = self
            .hub
            .open_pages()
            .iter()
            .filter_map(|p| self.tab_key(p))
            .collect();
        let mut e = self.entries.lock().expect("entries");
        loop {
            let (count, bytes) = e
                .map
                .values()
                .filter_map(|x| match &x.state {
                    State::Ready(r) => Some(r.built.bytes),
                    _ => None,
                })
                .fold((0usize, 0usize), |(c, b), x| (c + 1, b + x));
            if count <= self.limits.entries && bytes <= self.limits.bytes {
                return;
            }
            let victim = e
                .map
                .iter()
                .filter(|(k, x)| matches!(x.state, State::Ready(_)) && !open.contains(*k))
                .min_by_key(|(_, x)| x.used)
                .map(|(k, _)| k.clone());
            let Some(k) = victim else { return };
            e.map.remove(&k);
            self.stats.evictions.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The page a URL path resolves to and its ready build, when it has
    /// one (the overlay's route panel).
    pub(crate) fn ready_for_path(&self, path: &str) -> Option<(Target, Arc<Ready>)> {
        let krate_build::dev::Resolution::Page(t) = self.session.resolve(path) else {
            return None;
        };
        let ready = self.ready(&t.key)?;
        Some((*t, ready))
    }

    /// A panel can arrive between invalidation and the background refresh.
    /// Join that build for a previously requested path, without warming
    /// arbitrary routes just because a panel queried them.
    pub(crate) async fn panel_for_path(
        self: &Arc<Self>,
        path: &str,
    ) -> Option<(Target, Arc<Ready>)> {
        let Resolution::Page(t) = self.session.resolve(path) else {
            return None;
        };
        if let Some(ready) = self.ready(&t.key) {
            return Some((*t, ready));
        }
        if self.key_for(path).as_deref() != Some(t.key.as_str()) {
            return None;
        }
        let ready = self.ensure((*t).clone(), MID).await.ok()?;
        Some((*t, ready))
    }

    /// The ready builds (the overlay's route list).
    pub(crate) fn ready_builds(&self) -> Vec<Arc<Ready>> {
        self.entries
            .lock()
            .expect("entries")
            .map
            .values()
            .filter_map(|e| match &e.state {
                State::Ready(r) => Some(r.clone()),
                _ => None,
            })
            .collect()
    }

    /// Whether a page is building now.
    pub(crate) fn building(&self) -> bool {
        self.oldest_flight().is_some()
    }

    /// Starts the sidecar for a page, unless the server runs it itself.
    fn start_sidecar_for(&self, page: Option<&Arc<Page>>, why: &str) {
        if !page.is_some_and(|p| krate_serve::embedded::runs_here(&p.bundle)) {
            self.start_sidecar(why);
        }
    }

    /// Starts the sidecar if it is not running (a page turned request-time
    /// or actions were added), without restarting the server.
    fn start_sidecar(&self, why: &str) {
        let Some(app) = self.app.get().and_then(std::sync::Weak::upgrade) else {
            return;
        };
        if app.sidecar.get().is_some() {
            return;
        }
        self.hub.event(
            Event::new(Mark::Note, "renderer", format!("started: {why}")),
            &format!("  {why}; starting the renderer"),
        );
        if let Err(e) = app.ensure_sidecar() {
            self.hub
                .log("krate", &format!("  {C_RED}{e}{C_RESET}"), true);
        }
    }

    /// Restarts the sidecar (the overlay's restart-sidecar); false when
    /// none runs.
    pub(crate) fn restart_sidecar(&self) -> bool {
        let Some(app) = self.app.get().and_then(std::sync::Weak::upgrade) else {
            return false;
        };
        let (sidecar, engines) = (app.sidecar.get(), app.engines.get());
        if sidecar.is_none() && engines.is_none() {
            return false;
        }
        self.hub.event(
            Event::new(Mark::Restart, "renderer", "restarted from the overlay"),
            "  restarting the sidecar (requested by the dev overlay)...",
        );
        if let Some(sc) = sidecar {
            sc.restart();
        }
        if let Some(e) = engines {
            e.restart();
        }
        true
    }

    /// The output directory of the dev build.
    pub(crate) fn out_dir(&self) -> &Path {
        &self.out
    }

    /// Says in the state that these changes were handled, once the returned
    /// value is dropped.
    pub(crate) fn handling(
        self: &Arc<Self>,
        paths: &BTreeSet<PathBuf>,
    ) -> impl Drop + Send + use<> {
        struct Handling(Arc<Inner>, Vec<String>);
        impl Drop for Handling {
            fn drop(&mut self) {
                *self.0.handled.lock().expect("handled") = std::mem::take(&mut self.1);
            }
        }
        let files = paths.iter().take(100).map(|p| self.session.rel(p));
        Handling(self.clone(), files.collect())
    }

    /// The keys of the entries the open tabs show. For a stream that follows
    /// every page these are the pages used last.
    fn open_keys(&self) -> BTreeSet<String> {
        let pages = self.hub.open_pages();
        let mut keys: BTreeSet<String> = pages.iter().filter_map(|p| self.tab_key(p)).collect();
        if pages.iter().any(|p| p == EVERY_PAGE) {
            let e = self.entries.lock().expect("entries");
            let mut used: Vec<(u64, &String)> = e.map.iter().map(|(k, x)| (x.used, k)).collect();
            used.sort_unstable_by(|a, b| b.cmp(a));
            keys.extend(used.iter().take(FOLLOWED_MAX).map(|(_, k)| (*k).clone()));
        }
        keys
    }

    /// Files changed: the entries that read them are stale.
    pub async fn changed(self: &Arc<Self>, paths: BTreeSet<PathBuf>, rescan: bool) {
        let mut paths: BTreeSet<PathBuf> =
            paths.into_iter().map(krate_diag::paths::native).collect();
        if rescan {
            paths.extend(self.rescan_digests());
        }
        let list: Vec<PathBuf> = paths.iter().cloned().collect();
        // A file that gained, changed or lost server actions: the action
        // bundles are built again, and the pages (whose bundles take the
        // actions' proxies) when the set of actions changed.
        let mut actions_changed = false;
        if paths.iter().any(|p| self.session.touches_actions(p)) {
            match self.session.refresh_actions() {
                Ok(set_changed) => {
                    actions_changed = set_changed;
                    if !set_changed {
                        self.rebuild_server_routes().await;
                    }
                }
                Err(d) => {
                    self.report(&d);
                    self.hub.send(
                        Kind::BuildError,
                        serde_json::json!({ "diagnostics": diag_json(&d, &self.session) }),
                        |_| true,
                    );
                }
            }
        }
        self.session.forget(&list);
        if rescan {
            self.session.forget_resolution();
        }
        // Only now: a build that starts before the caches forget the files may
        // still read the old ones, so it has to count as older than the change.
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        // Build completion takes entries before changes. Do not take the
        // entries lock while holding changes on the watcher thread.
        let oldest = self.oldest_flight().unwrap_or(seq);
        {
            let mut c = self.changes.lock().expect("changes");
            c.push((seq, paths.clone()));
            // Builds older than the oldest one running do not need these.
            c.retain(|(s, _)| *s >= oldest);
        }
        self.site_files_stale();

        let pages_dir = self.session.pages_dir();
        // Every page bundle takes the actions' proxies: a changed set of
        // actions drops them all, as a new or removed page does.
        let mut structural = actions_changed
            || paths.iter().any(|p| {
                p.starts_with(&pages_dir)
                    && is_route_file(p)
                    && (!p.exists() || !self.known_source(p))
            });
        let content_dirs = self.session.content_dirs();
        let mut content = paths
            .iter()
            .any(|p| content_dirs.iter().any(|d| p.starts_with(d)));
        // A plugin's code: the plugins load again and every page rebuilds
        // with them.
        let plugin_paths = self.session.plugin_paths();
        let plugin = paths
            .iter()
            .any(|p| plugin_paths.iter().any(|d| p.starts_with(d)));
        content |= plugin;
        if rescan {
            // Lost events may hide added or removed pages, and collection
            // entries (their files are not recorded per page).
            let before: Vec<PathBuf> = self
                .session
                .routes()
                .into_iter()
                .map(|r| r.source)
                .collect();
            self.session.rescan();
            let after: Vec<PathBuf> = self
                .session
                .routes()
                .into_iter()
                .map(|r| r.source)
                .collect();
            structural |= before != after;
            content |= !content_dirs.is_empty();
        }
        // A collection entry edit: the collections are loaded again and
        // only the pages whose reads now give other values are dropped
        // (the docs plugin's content still drops every page).
        let docs_dir = self.session.docs_dir();
        let docs = docs_dir
            .as_ref()
            .is_some_and(|d| paths.iter().any(|p| p.starts_with(d)));
        if content && !structural && !rescan && !docs && !plugin {
            self.collections_changed(&paths, list).await;
            return;
        }
        if docs && !structural && !rescan && !plugin && self.docs_changed(&paths, &list).await {
            return;
        }
        if structural || content {
            // Running builds may have planned against the old routes.
            for entry in self.entries.lock().expect("entries").map.values_mut() {
                if let State::Building(f) = &mut entry.state {
                    f.dirty = true;
                }
            }
            if content {
                self.session.reload_shared();
            }
            self.session.rescan();
            self.forget_resolved();
            // A client may fetch a new page as soon as its action answers.
            // Install the route table before exposing the new action bundle.
            if actions_changed {
                // Only one that asks for Node would start it later.
                let here = krate_config::model::is_embedded_runtime;
                if self.session.has_actions() && !here(&self.session.config().ssr.ssr_runtime) {
                    self.start_sidecar("server actions were added");
                }
                self.rebuild_server_routes().await;
            }
            // Site files written while the routes were scanned again list
            // the old ones.
            self.site_files_stale();
            let keys: Vec<String> = self
                .entries
                .lock()
                .expect("entries")
                .map
                .keys()
                .cloned()
                .collect();
            self.invalidate_keys(keys, list).await;
            return;
        }
        // Entries that read a changed file, and failed entries (a fix may
        // be in a file they did not get to read). A running build checks
        // the change log against its inputs when it finishes.
        // An initial write can arrive on its own after the first request.
        // It is no edit when the build read the file as it is now, and
        // nothing wrote it since that build started.
        let scripts = if !rescan && !list.iter().any(|p| stylesheet(p)) {
            batch_scripts(&list)
        } else {
            HashMap::new()
        };
        let stale: Vec<String> = self
            .entries
            .lock()
            .expect("entries")
            .map
            .iter()
            .filter(|(_, entry)| match &entry.state {
                State::Ready(r) => r.digests.iter().any(|(p, after)| {
                    paths.contains(p)
                        && !(entry.target.route.source == *p
                            && r.source.is_some_and(|(digest, written)| {
                                *after == Some(digest)
                                    && scripts.get(p) == Some(&digest)
                                    && written_at(p) == Some(written)
                            }))
                }),
                State::Failed(_) => true,
                State::Building(_) => false,
            })
            .map(|(k, _)| k.clone())
            .collect();
        let has_api = !self.server.api.is_empty() || self.server.middleware.is_some();
        if has_api
            && paths.iter().any(|p| {
                self.server_inputs
                    .lock()
                    .expect("server inputs")
                    .contains(p)
            })
        {
            self.rebuild_server_routes().await;
        }
        if stale.is_empty() {
            return;
        }
        self.invalidate_keys(stale, list).await;
    }

    /// Collection entries changed: the pages that read other values now,
    /// that embed collections in their client code or that read a changed
    /// file are stale.
    async fn collections_changed(self: &Arc<Self>, paths: &BTreeSet<PathBuf>, list: Vec<PathBuf>) {
        for entry in self.entries.lock().expect("entries").map.values_mut() {
            if let State::Building(f) = &mut entry.state {
                f.dirty = true;
            }
        }
        self.session.reload_shared();
        self.forget_resolved();
        let session = self.session.clone();
        let content = tokio::task::spawn_blocking(move || session.content())
            .await
            .ok()
            .flatten();
        self.site_files_stale();
        let stale: Vec<String> = self
            .entries
            .lock()
            .expect("entries")
            .map
            .iter()
            .filter(|(_, entry)| match &entry.state {
                State::Ready(r) => {
                    r.built.inputs.iter().any(|i| paths.contains(i))
                        || match (&r.built.content, &content) {
                            (Some(pc), Some(c)) => pc.wide || c.digest(&pc.reads) != pc.digest,
                            (None, _) => false,
                            (Some(_), None) => true,
                        }
                }
                State::Failed(_) => true,
                State::Building(_) => false,
            })
            .map(|(k, _)| k.clone())
            .collect();
        if self.verbose {
            self.hub.log(
                "krate",
                &format!("  collection edit: {} page(s) stale", stale.len()),
                false,
            );
        }
        self.invalidate_keys(stale, list).await;
    }

    /// A docs content edit: the docs pages are generated again (only
    /// changed modules are rewritten) and the pages whose inputs now differ
    /// are dropped, as a collection edit does. False when the docs routes
    /// changed: the caller drops every page.
    async fn docs_changed(self: &Arc<Self>, paths: &BTreeSet<PathBuf>, list: &[PathBuf]) -> bool {
        let before: Vec<String> = self
            .session
            .routes()
            .into_iter()
            .map(|r| r.pattern)
            .collect();
        for entry in self.entries.lock().expect("entries").map.values_mut() {
            if let State::Building(f) = &mut entry.state {
                f.dirty = true;
            }
        }
        self.session.reload_shared();
        let session = self.session.clone();
        let (after, content) = tokio::task::spawn_blocking(move || {
            let after: Vec<String> = session.routes().into_iter().map(|r| r.pattern).collect();
            (after, session.content())
        })
        .await
        .unwrap_or_default();
        if before != after {
            return false;
        }
        self.forget_resolved();
        self.site_files_stale();
        let ready: Vec<(String, Arc<Ready>)> = self
            .entries
            .lock()
            .expect("entries")
            .map
            .iter()
            .filter_map(|(k, e)| match &e.state {
                State::Ready(r) => Some((k.clone(), r.clone())),
                _ => None,
            })
            .collect();
        let mut memo: HashMap<PathBuf, Option<blake3::Hash>> = HashMap::new();
        let mut stale: Vec<String> = ready
            .into_iter()
            .filter(|(_, r)| {
                r.built.inputs.iter().any(|i| paths.contains(i))
                    || r.digests.iter().any(|(p, d)| {
                        let now = memo
                            .entry(p.clone())
                            .or_insert_with(|| std::fs::read(p).ok().map(|b| blake3::hash(&b)));
                        now != d
                    })
                    || match (&r.built.content, &content) {
                        (Some(pc), Some(c)) => pc.wide || c.digest(&pc.reads) != pc.digest,
                        (None, _) => false,
                        (Some(_), None) => true,
                    }
            })
            .map(|(k, _)| k)
            .collect();
        stale.extend(
            self.entries
                .lock()
                .expect("entries")
                .map
                .iter()
                .filter(|(_, e)| matches!(e.state, State::Failed(_)))
                .map(|(k, _)| k.clone()),
        );
        if self.verbose {
            self.hub.log(
                "krate",
                &format!("  docs edit: {} page(s) stale", stale.len()),
                false,
            );
        }
        self.invalidate_keys(stale, list.to_vec()).await;
        true
    }

    fn known_source(&self, p: &Path) -> bool {
        self.session.routes().iter().any(|r| r.source == p)
    }

    fn oldest_flight(&self) -> Option<u64> {
        self.entries
            .lock()
            .expect("entries")
            .map
            .values()
            .filter_map(|e| match &e.state {
                State::Building(f) => Some(f.seq),
                _ => None,
            })
            .min()
    }

    /// The recorded inputs whose contents differ from their digest at
    /// build time (after the OS dropped events).
    fn rescan_digests(&self) -> Vec<PathBuf> {
        let ready: Vec<Arc<Ready>> = self
            .entries
            .lock()
            .expect("entries")
            .map
            .values()
            .filter_map(|e| match &e.state {
                State::Ready(r) => Some(r.clone()),
                _ => None,
            })
            .collect();
        let mut memo: HashMap<PathBuf, Option<blake3::Hash>> = HashMap::new();
        let mut out = BTreeSet::new();
        for r in ready {
            for (p, d) in &r.digests {
                let now = memo
                    .entry(p.clone())
                    .or_insert_with(|| std::fs::read(p).ok().map(|b| blake3::hash(&b)));
                if now != d {
                    out.insert(p.clone());
                }
            }
        }
        out.into_iter().collect()
    }

    /// Drops entries: the open ones build again now and their tabs
    /// reload; the others build on their next request.
    pub async fn invalidate_keys(self: &Arc<Self>, keys: Vec<String>, files: Vec<PathBuf>) {
        let started = Instant::now();
        let open = self.open_keys();
        let mut rebuild = Vec::new();
        let mut refresh = Vec::new();
        let mut patterns = BTreeSet::new();
        // The changed files the dropped pages read (an editor's temporary
        // file is not one).
        let mut read: BTreeSet<&PathBuf> = BTreeSet::new();
        let mut unchanged = if files.iter().any(|p| stylesheet(p)) {
            batch_scripts(&files)
        } else {
            HashMap::new()
        };
        // The documents of the open static pages before the edit, for text
        // patches (Go: at most 8 pages, one per route).
        let mut before: Vec<(String, String)> = Vec::new();
        {
            let mut e = self.entries.lock().expect("entries");
            for k in &keys {
                let Some(entry) = e.map.get(k) else { continue };
                if matches!(entry.state, State::Building(_)) {
                    continue;
                }
                patterns.insert(reload_pattern(&entry.target));
                let target = entry.target.clone();
                if let State::Ready(r) = &entry.state {
                    for file in files.iter().filter(|f| r.built.inputs.contains(*f)) {
                        read.insert(file);
                        if let Some(now) = unchanged.get(file)
                            && !r
                                .digests
                                .iter()
                                .any(|(path, digest)| path == file && digest.as_ref() == Some(now))
                        {
                            unchanged.remove(file);
                        }
                    }
                }
                if open.contains(k)
                    && let State::Ready(r) = &entry.state
                    && let Some(html) = self.label_source(&r.built)
                {
                    before.push((k.clone(), html));
                }
                e.map.remove(k);
                if open.contains(k) {
                    rebuild.push(target);
                } else if refresh.len() < REFRESH_MAX {
                    refresh.push(target);
                }
            }
        }
        if patterns.is_empty() {
            return;
        }
        // Pages no tab shows build again in the background after the open
        // ones, so their next request finds them ready (Go rebuilds them at
        // edit time) and one that failed says when it is fixed. Pages never
        // requested stay unbuilt.
        let _refresh = Refresh {
            site: self.clone(),
            targets: refresh,
            files: files.iter().cloned().collect(),
        };
        // The pages the edit concerns, with those an earlier save of the same
        // file is still building.
        let concerned = {
            let e = self.entries.lock().expect("entries");
            let edited = self.edited.lock().expect("edited");
            let again = edited
                .iter()
                .filter(|(_, of)| files.iter().any(|f| of.files.contains(f)))
                .filter_map(|(key, _)| e.map.get(key))
                .map(|entry| reload_pattern(&entry.target));
            again
                .chain(patterns.iter().cloned())
                .collect::<BTreeSet<_>>()
                .len()
        };
        // Stylesheets alone changed: open tabs swap their sheets (Go's
        // `cssOnly`).
        let css_only = read.iter().any(|f| stylesheet(f))
            && read
                .iter()
                .all(|f| stylesheet(f) || unchanged.contains_key(*f));
        if css_only {
            read.retain(|f| stylesheet(f));
        }
        let shown: Vec<&PathBuf> = if read.is_empty() {
            // Not what an editor wrote and moved into place, unless a file
            // that is gone is all there is.
            let there: Vec<&PathBuf> = files.iter().filter(|f| f.exists()).collect();
            if there.is_empty() {
                files.iter().collect()
            } else {
                there
            }
        } else {
            read.into_iter().collect()
        };
        let rel: Vec<String> = shown.iter().map(|f| self.session.rel(f)).collect();
        let edit = |how: &str, built: bool| {
            let Some(first) = rel.first() else { return };
            let what = match rel.len() {
                1 => first.clone(),
                n => format!("{first} +{}", n - 1),
            };
            let pages = crate::feed::count(concerned, "page");
            let how = format!("{pages}, {how}");
            let logged = format!("  {what} changed: {how}");
            let event = Event::new(Mark::Change, what, how);
            // Without a tab nothing was built for it yet.
            let event = if built {
                event.took(started.elapsed())
            } else {
                event
            };
            self.hub.event(event, &logged);
        };
        if rebuild.is_empty() {
            edit("no tab open", false);
            self.hub
                .reload(Some(patterns.into_iter().collect()), css_only);
            return;
        }
        let patchable = !css_only
            && rebuild.len() <= 8
            && rebuild.len() == patterns.len()
            && before.len() == rebuild.len()
            && self.static_edits_allowed();
        self.hub.send(
            Kind::BuildStart,
            serde_json::json!({ "files": rel }),
            |_| true,
        );
        let t0 = Instant::now();
        let edit_files: BTreeSet<PathBuf> = files.iter().cloned().collect();
        let building: Vec<String> = rebuild.iter().map(|t| t.key.clone()).collect();
        for key in &building {
            self.mark_edited(key, &edit_files);
        }
        let builds = rebuild.into_iter().map(|t| {
            let me = self.clone();
            async move { ((*t).clone(), me.ensure((*t).clone(), HIGH).await) }
        });
        let results = join_all(builds).await;
        for key in &building {
            self.unmark_edited(key);
        }
        let mut failed: Vec<(Target, Arc<Failed>)> = Vec::new();
        let mut patch = serde_json::Map::new();
        for (t, r) in results {
            match r {
                Err(f) => failed.push((t, f)),
                Ok(ready) if patchable => {
                    let old = before.iter().find(|(k, _)| *k == t.key).map(|(_, h)| h);
                    if let (Some(old), Some(new)) = (old, self.label_source(&ready.built))
                        && let Some(edits) = text_patch::label_patch(old, &new)
                    {
                        patch.insert(
                            reload_pattern(&t),
                            serde_json::to_value(edits).unwrap_or_default(),
                        );
                    }
                }
                Ok(_) => {}
            }
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let record = serde_json::json!({
            "id": self.hub.next_build_id(),
            "start": crate::hub::now_ms().saturating_sub(ms as u64),
            "durationMs": ms,
            "kind": if css_only { "css-only" } else { "partial" },
            "files": rel,
            "routes": patterns.iter().collect::<Vec<_>>(),
            "pages": patterns.len(),
            "ok": failed.is_empty(),
            "diagnostics": failed.iter().map(|(_, f)| f.diagnostics.len()).sum::<usize>(),
        });
        self.hub.record_build(record.clone());
        self.hub.send(
            Kind::BuildEnd,
            serde_json::json!({ "build": record }),
            |_| true,
        );
        // A tab whose page failed shows the errors instead of reloading
        // into the error page.
        let failed_paths = failed;
        if !failed_paths.is_empty() {
            for (t, f) in &failed_paths {
                let key = t.key.clone();
                let me = self.clone();
                self.hub.send(
                    Kind::BuildError,
                    serde_json::json!({ "diagnostics": diag_json(&f.diagnostics, &self.session) }),
                    move |p| p == EVERY_PAGE || me.tab_key(p).as_deref() == Some(key.as_str()),
                );
            }
            let failed_patterns: BTreeSet<String> = failed_paths
                .iter()
                .map(|(t, _)| reload_pattern(t))
                .collect();
            let ok: Vec<String> = patterns.difference(&failed_patterns).cloned().collect();
            if !ok.is_empty() {
                self.hub.reload(Some(ok), false);
            }
            return;
        }
        let how = match (css_only, patch.is_empty()) {
            (true, _) => "styles swapped",
            (false, false) => "text patched",
            (false, true) => "reloaded",
        };
        edit(how, true);
        self.hub.reload_with(
            Some(patterns.into_iter().collect()),
            css_only,
            (!patch.is_empty()).then(|| serde_json::Value::Object(patch)),
        );
    }

    /// A static page's document, when a text edit may patch it in place
    /// (Go's `devLabelSource`: not a dynamic or status route, at most
    /// 512 KiB).
    fn label_source(&self, b: &Built) -> Option<String> {
        if b.mode != "ssg"
            || b.template
            || b.server_bundle.is_some()
            || b.kind != PageKind::Page
            || b.pattern.contains('[')
        {
            return None;
        }
        let path = self.out.join(&b.html_file);
        if std::fs::metadata(&path).ok()?.len() > 512 << 10 {
            return None;
        }
        std::fs::read_to_string(path).ok()
    }

    /// Text patches are off when a request may not get the built file
    /// (Go: middleware, rewrites, a proxy, user-agent variants, module
    /// plugins).
    fn static_edits_allowed(&self) -> bool {
        let cfg = self.session.config();
        self.server.middleware.is_none()
            && cfg.rewrites.is_empty()
            && cfg.dev_server.proxy.is_empty()
            && !(cfg.compat.user_agent && cfg.compat.mode_or_default() == "hybrid")
            && cfg.plugins.iter().all(|p| p.module.is_empty())
    }

    /// Drops every entry (a lockfile or the runtime changed).
    pub async fn drop_all(self: &Arc<Self>) {
        self.session.forget_all();
        self.forget_resolved();
        let keys: Vec<String> = self
            .entries
            .lock()
            .expect("entries")
            .map
            .keys()
            .cloned()
            .collect();
        self.invalidate_keys(keys, Vec::new()).await;
        self.hub.reload(None, false);
    }

    /// Compile errors of an API host (`go` or `rust`): shown in the terminal
    /// and in every tab until a build succeeds.
    pub(crate) fn api_errors(&self, key: &str, label: &str, d: &[Diagnostic], took: Duration) {
        self.hub.event(
            Event::new(Mark::Failed, label, "failed").took(took),
            &format!("  {C_RED}{label} Compilation Error{C_RESET}"),
        );
        self.report(d);
        self.show_api_errors(key, label, d);
    }

    pub(crate) fn show_api_errors(&self, key: &str, label: &str, d: &[Diagnostic]) {
        let err = serde_json::json!({
            "kind": "server",
            "source": label,
            "message": d.first().map_or_else(String::new, |x| x.message.clone()),
            "detail": d.iter().map(diag_line).collect::<Vec<_>>().join("\n"),
        });
        self.hub.server_error(key, err);
        self.hub.send(
            Kind::BuildError,
            serde_json::json!({ "diagnostics": diag_json(d, &self.session) }),
            |_| true,
        );
    }

    /// A `.go` file changed: the Go host is compiled again (Go's
    /// BuildAllGoAPI) and, when it built, restarted with the new routes.
    pub(crate) async fn go_changed(self: &Arc<Self>) {
        self.hub.quiet("  Compiling changed Go API routes...");
        let started = Instant::now();
        let root = self.session.root().to_path_buf();
        let cfg = self.session.config().clone();
        let res = tokio::task::spawn_blocking(move || krate_build::goapi::build(&root, &cfg)).await;
        match res {
            Ok(Ok(built)) => {
                self.hub.clear_server_error("go");
                let Some(app) = self.app() else {
                    return;
                };
                if built.is_none() {
                    app.go.stop().await;
                } else {
                    match app.go.restart().await {
                        Ok(n) => self.hub.event(
                            Event::new(
                                Mark::Change,
                                "Go API",
                                format!("restarted, {}", crate::feed::count(n, "route")),
                            )
                            .took(started.elapsed()),
                            &format!("  * Go API sidecar restarted ({n} routes)"),
                        ),
                        Err(e) => self.hub.log("go", &format!("  ! Go API: {e}"), true),
                    }
                }
                self.hub.reload(None, false);
            }
            Ok(Err(d)) => self.api_errors("go", "Go API", &d, started.elapsed()),
            Err(_) => {}
        }
    }

    /// Restarts an API host (restart-sidecar `go` or `rust`); false when it
    /// does not run.
    pub(crate) fn restart_api_host(&self, target: &str) -> bool {
        let Some(app) = self.app() else {
            return false;
        };
        let (go, label) = match target {
            "go" if app.go.active() => (true, "Go API"),
            "rust" if app.rust.active() => (false, "Rust API"),
            _ => return false,
        };
        let (hub, src) = (self.hub.clone(), target.to_owned());
        tokio::spawn(async move {
            let done = if go {
                app.go.restart().await
            } else {
                app.rust.restart().await
            };
            match done {
                Ok(_) => hub.event(
                    Event::new(Mark::Restart, label, "restarted from the overlay"),
                    &format!("  * {label} host restarted from the overlay"),
                ),
                Err(e) => hub.log(&src, &format!("  ! {label}: {e}"), true),
            }
        });
        true
    }

    /// The server's state, while it runs.
    pub(crate) fn app(&self) -> Option<Arc<App>> {
        self.app.get()?.upgrade()
    }

    /// A changed config that does not load: said here and in open tabs, while
    /// the server goes on.
    pub(crate) fn settings_failed(&self, file: &str, text: &str) {
        self.hub.event(
            Event::new(Mark::Failed, file, "still using the previous settings"),
            &format!("  {file} failed to load; the previous settings stay"),
        );
        self.hub.log("krate", text.trim_end(), true);
        let message = krate_diag::term::plain(text);
        self.hub.send(
            Kind::BuildError,
            serde_json::json!({ "diagnostics": [{
                "file": file,
                "message": message.trim(),
                "hint": "the dev server goes on with the previous settings until the file loads",
                "severity": "error",
            }] }),
            |_| true,
        );
    }

    /// The config is again what the server runs with.
    pub(crate) fn settings_repaired(&self, file: &str) {
        self.hub.event(
            Event::new(Mark::Done, format!("{file} fixed"), ""),
            &format!("  {file} loads again"),
        );
        self.hub.reload(None, false);
    }

    /// Prints diagnostics, and keeps them for the overlay's log panel.
    pub(crate) fn report(&self, diags: &[Diagnostic]) {
        if !diags.is_empty() {
            let text = krate_diag::report::for_terminal(self.session.root(), diags);
            self.hub.log("krate", text.trim_end(), true);
        }
    }

    async fn rebuild_server_routes(self: &Arc<Self>) {
        let started = Instant::now();
        let session = self.session.clone();
        let res = tokio::task::spawn_blocking(move || session.build_server_routes()).await;
        match res {
            Ok(Ok(routes)) => {
                self.watch_outside(&routes.inputs);
                // A route that moved to Node, or from it, has another bundle:
                // the route table is made at the start.
                let known: BTreeSet<&PathBuf> = self.server.api.iter().map(|(_, _, f)| f).collect();
                let files = routes.api.iter().map(|(_, f)| self.out.join(f));
                let middleware = routes.middleware.as_ref().map(|m| self.out.join(m));
                let moved = files.into_iter().any(|f| !known.contains(&f))
                    || (middleware.is_some() && middleware != self.server.middleware);
                if moved {
                    self.restart.send_replace(true);
                }
                *self.server_inputs.lock().expect("server inputs") = routes.inputs;
                self.hub.event(
                    Event::new(Mark::Change, "API routes", "rebuilt").took(started.elapsed()),
                    &format!("  {C_GREEN}rebuilt{C_RESET} API routes"),
                );
                self.hub.clear_server_error("api");
            }
            Ok(Err(d)) => {
                self.hub.event(
                    Event::new(Mark::Failed, "API routes", "failed").took(started.elapsed()),
                    &format!("  {C_RED}failed{C_RESET} API routes"),
                );
                self.report(&d);
                self.hub.send(
                    Kind::BuildError,
                    serde_json::json!({ "diagnostics": diag_json(&d, &self.session) }),
                    |_| true,
                );
            }
            Err(_) => {}
        }
    }

    /// The page a request names, built. An answer when it failed.
    async fn prepare_page(self: &Arc<Self>, req: &Prepare<'_>) -> Option<Response> {
        if !matches!(*req.method, Method::GET | Method::HEAD) {
            return None;
        }
        *self.last_request.lock().expect("last request") = Instant::now();
        let path = req.path;
        if path == "/chunks/krate-dev.js" {
            return Some(self.dev_client().await);
        }
        if let Some(file) = self.session.runtime_file(path) {
            // Versioned by the runtime's contents: cached for good.
            return Some(
                krate_serve::files::serve_file(
                    req.method,
                    req.headers,
                    &file,
                    krate_serve::files::IMMUTABLE,
                )
                .await,
            );
        }
        if self.session.matches_handler(path) {
            let session = self.session.clone();
            let url = path.to_owned();
            let generated = tokio::task::spawn_blocking(move || session.static_get(&url))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
            match generated {
                Ok(Some(get)) => {
                    let mut response = hyper::Response::builder()
                        .header(header::CONTENT_LENGTH, get.body.len())
                        .body(if req.method == Method::HEAD {
                            Body::empty()
                        } else {
                            Body::full(get.body)
                        })
                        .expect("static response");
                    response.headers_mut().insert(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static(krate_serve::files::content_type(path)),
                    );
                    response
                        .headers_mut()
                        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                    for (k, v) in get.headers {
                        if let (Ok(name), Ok(value)) = (
                            HeaderName::from_bytes(k.as_bytes()),
                            HeaderValue::from_str(&v),
                        ) {
                            response.headers_mut().insert(name, value);
                        }
                    }
                    return Some(response);
                }
                Err(e) => {
                    krate_diag::errln!("static GET {path}: {e}");
                    return Some(body::text(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "static GET build failed",
                    ));
                }
                Ok(None) => {}
            }
        }
        if (path.starts_with("/pagefind/") || path == "/docs/data/search-index.json")
            && self.session.wants_search()
        {
            if !self.search_file(path).await {
                return Some(body::text(
                    StatusCode::NOT_FOUND,
                    "Search asset unavailable",
                ));
            }
            return None;
        }
        if is_site_file(path) {
            self.site_files().await;
            return None;
        }
        if krate_serve::url::is_file_like(path) || path.starts_with("/api/") || path == "/api" {
            return None;
        }
        // A page built for this URL is answered without resolving it again
        // (any edit to it drops its entry).
        if let Some(key) = self.key_for(path)
            && let Some(r) = self.ready(&key)
        {
            self.keep_prepared(path, r.page.as_ref());
            return None;
        }
        let priority = if is_prefetch(req.headers) { LOW } else { HIGH };
        let session = self.session.clone();
        let p = path.to_owned();
        let resolution = tokio::task::spawn_blocking(move || session.resolve(&p))
            .await
            .ok()?;
        let target = match resolution {
            Resolution::Page(t) => *t,
            Resolution::NotFound | Resolution::None => {
                self.remember(path, None);
                self.keep_prepared(path, None);
                self.drop_page_file(path);
                self.ensure_status(404, path).await;
                return None;
            }
        };
        self.remember(path, Some(target.key.clone()));
        match self.ensure(target.clone(), priority).await {
            Ok(r) => {
                self.keep_prepared(path, r.page.as_ref());
                // An async page may not say so: its build finds out.
                let request_time = target.mode != "ssg" || r.page.is_some();
                if request_time {
                    let why = format!(
                        "{} renders per request",
                        self.session.rel(&target.route.source)
                    );
                    self.start_sidecar_for(r.page.as_ref(), &why);
                }
                if request_time {
                    let me = self.clone();
                    let p = path.to_owned();
                    tokio::spawn(async move { me.ensure_status(404, &p).await });
                }
                None
            }
            Err(f) => Some(self.error_page(&target, &f, req.method)),
        }
    }

    fn note_written<'a>(&self, targets: impl IntoIterator<Item = &'a Target>) {
        let mut written = self.written.lock().expect("written pages");
        written.extend(targets.into_iter().map(|t| t.key.clone()));
    }

    /// Removes what an earlier build wrote for a path no page serves now
    /// (its source was deleted or renamed): the file server would answer
    /// with it. Files a plugin wrote stay.
    fn drop_page_file(&self, path: &str) {
        let path = &*krate_build::routes::storable_path(path);
        let key = format!("{}/index.html", path.trim_matches('/'));
        let key = key.trim_start_matches('/');
        if !self.written.lock().expect("written pages").remove(key) {
            return;
        }
        let url = format!("/{}", path.trim_matches('/'));
        if let Some(dir) = krate_serve::files::safe_join(&self.out, &url).filter(|d| d.is_dir()) {
            for name in ["index.html", "index.html.gz", "index.html.br"] {
                let _ = std::fs::remove_file(dir.join(name));
            }
        }
    }

    /// Builds the status page for a path when there is one.
    async fn ensure_status(self: &Arc<Self>, code: u16, path: &str) {
        let session = self.session.clone();
        let p = path.to_owned();
        let Ok(Some(t)) =
            tokio::task::spawn_blocking(move || session.status_target(code, &p)).await
        else {
            return;
        };
        let key = t.key.clone();
        let built = self.ensure(t, HIGH).await;
        let mut all = self.prepared_status.lock().expect("prepared status");
        match built {
            Ok(r) => all.insert(key, r),
            Err(_) => all.remove(&key),
        };
    }

    /// The status page for a path, as [`Inner::ensure_status`] left it: an
    /// edit since may have dropped its entry.
    fn status_ready(&self, code: u16, path: &str) -> Option<Arc<Ready>> {
        let t = self.session.status_target(code, path)?;
        self.ready(&t.key).or_else(|| {
            let all = self.prepared_status.lock().expect("prepared status");
            all.get(&t.key).cloned()
        })
    }

    async fn search_file(self: &Arc<Self>, path: &str) -> bool {
        let mut current = self.search_files.lock().await;
        let seq = self.site_seq.load(Ordering::SeqCst);
        if current.0 != seq {
            let session = self.session.clone();
            let targets = tokio::task::spawn_blocking(move || session.all_targets())
                .await
                .unwrap_or_default();
            let builds = targets
                .into_iter()
                .filter(|t| t.route.kind == PageKind::Page && t.mode == "ssg")
                .map(|t| {
                    let me = self.clone();
                    async move { me.ensure(t, HIGH).await }
                });
            let files: Vec<_> = join_all(builds)
                .await
                .into_iter()
                .filter_map(|r| {
                    r.ok()
                        .filter(|r| !r.built.template && r.built.mode == "ssg")
                        .map(|r| (r.built.path.clone(), r.built.html_file.clone()))
                })
                .collect();
            let session = self.session.clone();
            match tokio::task::spawn_blocking(move || session.pagefind(&files)).await {
                Ok(Ok(written)) => *current = (seq, written),
                Ok(Err(e)) => {
                    krate_diag::errln!("search: {e}");
                    return false;
                }
                Err(_) => return false,
            }
        }
        self.site_seq.load(Ordering::SeqCst) == seq
            && current
                .1
                .contains(&self.out.join(path.trim_start_matches('/')))
    }

    async fn site_files(self: &Arc<Self>) {
        if *self.site_files.lock().expect("site files") {
            return;
        }
        let seq = self.site_seq.load(Ordering::SeqCst);
        let heads: BTreeMap<String, String> = self
            .entries
            .lock()
            .expect("entries")
            .map
            .iter()
            .filter_map(|(k, e)| match &e.state {
                State::Ready(r) => Some((k.clone(), r.built.head.clone())),
                _ => None,
            })
            .collect();
        let session = self.session.clone();
        match tokio::task::spawn_blocking(move || session.write_site_files(&heads)).await {
            Ok(Ok(warnings)) => {
                self.report(&warnings);
            }
            Ok(Err(d)) => {
                self.report(&d);
            }
            Err(_) => {}
        }
        let mut fresh = self.site_files.lock().expect("site files");
        *fresh = self.site_seq.load(Ordering::SeqCst) == seq;
    }

    /// Site files (sitemap, feeds) are written again on their next request.
    fn site_files_stale(&self) {
        let mut fresh = self.site_files.lock().expect("site files");
        self.site_seq.fetch_add(1, Ordering::SeqCst);
        *fresh = false;
    }

    async fn dev_client(&self) -> Response {
        let file = self.session.runtime_dist().join("krate-dev.js");
        let js = tokio::fs::read(&file)
            .await
            .unwrap_or_else(|_| FALLBACK_CLIENT.as_bytes().to_vec());
        let mut r = hyper::Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/javascript; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::full(js))
            .expect("valid response");
        r.headers_mut()
            .insert("x-krate-dev", HeaderValue::from_static("1"));
        r
    }

    /// The page shown for a page that failed to build: its diagnostics,
    /// and the dev client, which shows the overlay and reloads once a save
    /// fixes it.
    fn error_page(&self, t: &Target, f: &Failed, method: &Method) -> Response {
        let mut html = String::from(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Build failed</title></head><body style=\"font-family:system-ui,sans-serif;padding:2rem;color:#222\"><h1>Build failed</h1>",
        );
        html.push_str(&format!(
            "<p>{} did not build. Fix the errors below; this page reloads when it builds.</p><pre style=\"white-space:pre-wrap\">",
            esc(&self.session.rel(&t.route.source))
        ));
        let text = krate_diag::report::render(
            &f.diagnostics,
            krate_diag::report::Style {
                root: self.session.root(),
                unicode: true,
                width: 100,
            },
        );
        html.push_str(&krate_diag::escape::html(&krate_diag::term::plain(&text)));
        html.push_str("</pre>");
        html.push_str(&self.session.bootstrap_tags());
        html.push_str("</body></html>");
        let mut r = body::html(StatusCode::INTERNAL_SERVER_ERROR, html);
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if *method == Method::HEAD {
            *r.body_mut() = Body::empty();
        }
        r
    }

    /// The failure of the page a tab shows, if it failed.
    fn failure_for(&self, page: &str) -> Option<Arc<Failed>> {
        if page == EVERY_PAGE {
            let e = self.entries.lock().expect("entries");
            let failed = e.map.values().filter_map(|x| match &x.state {
                State::Failed(f) => Some((x.used, f)),
                _ => None,
            });
            return failed.max_by_key(|(used, _)| *used).map(|(_, f)| f.clone());
        }
        let key = self.tab_key(page)?;
        match &self.entries.lock().expect("entries").map.get(&key)?.state {
            State::Failed(f) => Some(f.clone()),
            _ => None,
        }
    }

    /// Builds pages no one asked for yet in background batches while the
    /// server is idle (batching shares Rolldown + graph setup across pages,
    /// ~15x faster than building one by one).
    pub async fn warm_up(self: Arc<Self>) {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let session = self.session.clone();
        let targets = tokio::task::spawn_blocking(move || session.all_targets())
            .await
            .unwrap_or_default();
        let total = targets.len();
        let mut built_count = 0usize;
        for chunk in targets.chunks(32) {
            loop {
                let idle = self.last_request.lock().expect("last request").elapsed()
                    > Duration::from_secs(1);
                if idle && self.sched.busy() == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            let pending: Vec<Target> = {
                let e = self.entries.lock().expect("entries");
                chunk
                    .iter()
                    .filter(|t| !e.map.contains_key(&t.key))
                    .cloned()
                    .collect()
            };
            if pending.is_empty() {
                built_count += chunk.len();
                continue;
            }
            let t0 = Instant::now();
            let batch_len = pending.len();
            self.note_written(&pending);
            let session = self.session.clone();
            let (built_targets, results, digests, sources) =
                tokio::task::spawn_blocking(move || {
                    let sources = sources(&pending);
                    let results = session.build_set(&pending);
                    let files: BTreeSet<PathBuf> = results
                        .iter()
                        .filter_map(|r| r.as_ref().ok())
                        .flat_map(|b| b.inputs.iter().cloned())
                        .collect();
                    use rayon::prelude::*;
                    let digests: HashMap<PathBuf, Option<blake3::Hash>> = files
                        .into_par_iter()
                        .map(|p| {
                            let d = std::fs::read(&p).ok().map(|b| blake3::hash(&b));
                            (p, d)
                        })
                        .collect();
                    (pending, results, digests, sources)
                })
                .await
                .unwrap_or_default();
            let mut ok = 0usize;
            let mut e = self.entries.lock().expect("entries");
            for (t, r) in built_targets.into_iter().zip(results) {
                if e.map.contains_key(&t.key) {
                    continue;
                }
                let state = match r {
                    Ok(built) => {
                        ok += 1;
                        let digests = built
                            .inputs
                            .iter()
                            .map(|p| (p.clone(), digests.get(p).copied().flatten()))
                            .collect();
                        self.watch_outside(&built.inputs);
                        let page = request_time_page(&self.out, &built);
                        State::Ready(Arc::new(Ready {
                            built,
                            source: source_as_built(&sources, &t.route.source),
                            page,
                            digests,
                        }))
                    }
                    Err(f) => State::Failed(Arc::new(f)),
                };
                if !t.template && t.route.kind == PageKind::Page {
                    let p = t.path.clone();
                    self.remember(&p, Some(t.key.clone()));
                }
                e.map.insert(
                    t.key.clone(),
                    Entry {
                        target: Arc::new(t),
                        state,
                        used: 0,
                    },
                );
            }
            drop(e);
            built_count += batch_len;
            krate_diag::outln!(
                "  warmed {ok}/{batch_len} pages ({built_count}/{total}) in {:.1?}",
                t0.elapsed()
            );
        }
    }

    /// Builds every page in one bundler run before serving (`--eager`,
    /// what `krate dev` in Go does at startup).
    pub async fn build_eagerly(self: &Arc<Self>) -> (usize, usize) {
        let session = self.session.clone();
        let (targets, results, digests, sources) = tokio::task::spawn_blocking(move || {
            let t0 = Instant::now();
            // Like run_build, distinguish delayed initial writes from real edits.
            // Planning reads the page modules too. Snapshot once per route,
            // before expanding it into potentially many concrete pages.
            let sources: HashMap<_, _> = session
                .routes()
                .into_par_iter()
                .filter_map(|r| {
                    let written = written_at(&r.source)?;
                    let digest = script_digest(&r.source)?;
                    Some((r.source, (digest, written)))
                })
                .collect();
            let targets = session.all_targets();
            let t1 = Instant::now();
            let results = session.build_set_in(&targets, true);
            let t2 = Instant::now();
            // Pages share most inputs: read each file once.
            let files: BTreeSet<PathBuf> = results
                .iter()
                .filter_map(|r| r.as_ref().ok())
                .flat_map(|b| b.inputs.iter().cloned())
                .collect();
            use rayon::prelude::*;
            let digests: HashMap<PathBuf, Option<blake3::Hash>> = files
                .into_par_iter()
                .map(|p| {
                    let d = std::fs::read(&p).ok().map(|b| blake3::hash(&b));
                    (p, d)
                })
                .collect();
            if std::env::var_os("KRATE_DEV_TIMINGS").is_some() {
                krate_diag::errln!(
                    "  eager: plan {:?}, build {:?}, digests {:?}",
                    t1 - t0,
                    t2 - t1,
                    t2.elapsed()
                );
            }
            (targets, results, digests, sources)
        })
        .await
        .expect("eager build");
        self.note_written(&targets);
        let (mut ok, mut failed) = (0, 0);
        let mut e = self.entries.lock().expect("entries");
        for (t, r) in targets.into_iter().zip(results) {
            let state = match r {
                Ok(built) => {
                    ok += 1;
                    let digests = built
                        .inputs
                        .iter()
                        .map(|p| (p.clone(), digests.get(p).copied().flatten()))
                        .collect();
                    self.watch_outside(&built.inputs);
                    let page = request_time_page(&self.out, &built);
                    State::Ready(Arc::new(Ready {
                        built,
                        source: source_as_built(&sources, &t.route.source),
                        page,
                        digests,
                    }))
                }
                Err(f) => {
                    failed += 1;
                    self.report(&f.diagnostics);
                    State::Failed(Arc::new(f))
                }
            };
            if !t.template && t.route.kind == PageKind::Page {
                let p = t.path.clone();
                self.remember(&p, Some(t.key.clone()));
            }
            e.map.insert(
                t.key.clone(),
                Entry {
                    target: Arc::new(t),
                    state,
                    used: 0,
                },
            );
        }
        (ok, failed)
    }

    /// The state for `/__krate/state` and `/__krate/status`.
    fn state_json(&self) -> serde_json::Value {
        let e = self.entries.lock().expect("entries");
        let mut pages: Vec<serde_json::Value> = e
            .map
            .iter()
            .map(|(k, x)| {
                let (state, ms) = match &x.state {
                    State::Building(_) => ("building", None),
                    State::Ready(r) => ("ready", Some(r.built.elapsed.as_secs_f64() * 1000.0)),
                    State::Failed(_) => ("failed", None),
                };
                serde_json::json!({ "key": k, "route": x.target.route.pattern, "state": state, "ms": ms })
            })
            .collect();
        pages.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
        // Go's DevSnapshot: every failed page's diagnostics, one flat list
        // of Go's Diagnostic shape.
        let mut failed = false;
        let mut diagnostics: Vec<serde_json::Value> = Vec::new();
        for x in e.map.values() {
            if let State::Failed(f) = &x.state {
                failed = true;
                for d in f.diagnostics.iter() {
                    let mut d = d.clone();
                    if !d.file.is_empty() {
                        d.file = self.session.rel(Path::new(&d.file));
                    }
                    diagnostics.push(serde_json::to_value(&d).unwrap_or_default());
                }
            }
        }
        drop(e);
        let (rebuilds, last_event_at) = self.hub.build_events();
        // Pages that build now, or will because of an edit.
        let busy = self.edited.lock().expect("edited").len() + self.sched.busy();
        let mut v = serde_json::json!({
            "pid": std::process::id(),
            "revision": self.hub.revision(),
            "buildOk": !failed,
            "built": true,
            "rebuilds": rebuilds,
            "pages": pages,
            "diagnostics": diagnostics,
            "builds": self.stats.builds.load(Ordering::Relaxed),
            "failures": self.stats.failures.load(Ordering::Relaxed),
            "evictions": self.stats.evictions.load(Ordering::Relaxed),
            "reloads": self.hub.reloads.load(Ordering::Relaxed),
            "busy": busy,
            "changed": *self.handled.lock().expect("handled"),
            "subscribers": self.hub.subscribers(),
            "sidecar": self.sidecar
                || self
                    .app
                    .get()
                    .and_then(std::sync::Weak::upgrade)
                    .is_some_and(|a| a.sidecar.get().is_some()),
            "openPages": self.hub.open_pages().into_iter().filter(|p| p != EVERY_PAGE).collect::<Vec<_>>(),
            "clientErrors": self.hub.client_errors(),
            "serverErrors": self.hub.server_errors(),
        });
        if last_event_at > 0 {
            v["lastEventAt"] = crate::devlog::rfc3339_ms(last_event_at).into();
        }
        v
    }
}

/// The route the dev client matches a reload against: the pattern, or
/// `/404` (and the like) for a status page, which every tab showing one
/// reloads for.
fn reload_pattern(t: &Target) -> String {
    match t.route.kind {
        PageKind::Status(code) => format!("/{code}"),
        PageKind::Page => t.route.pattern.clone(),
    }
}

/// A page an edit builds again.
#[derive(Default)]
struct Edited {
    /// The builds that end this; a save during one starts another.
    builds: usize,
    files: BTreeSet<PathBuf>,
}

/// Stale pages rebuilt in the background at most per edit.
const REFRESH_MAX: usize = 256;
/// How many pages an edit builds at once for a stream that follows every page.
const FOLLOWED_MAX: usize = 32;

/// Starts the background rebuilds when it goes out of scope, that is
/// after the open pages built and the reload went out.
struct Refresh {
    site: Arc<Inner>,
    targets: Vec<Arc<Target>>,
    /// The files of the edit.
    files: BTreeSet<PathBuf>,
}

impl Drop for Refresh {
    fn drop(&mut self) {
        for t in std::mem::take(&mut self.targets) {
            let me = self.site.clone();
            // The edit has its line already.
            me.mark_edited(&t.key, &self.files);
            self.site.rt.spawn(async move {
                let _ = me.ensure((*t).clone(), MID).await;
                me.unmark_edited(&t.key);
            });
        }
    }
}

/// The server's page record of a request-time page.
fn request_time_page(out: &Path, b: &Built) -> Option<Arc<Page>> {
    let mode = Mode::parse(&b.mode)?;
    let bundle = b.server_bundle.as_ref()?;
    let raw = if b.template || b.pattern.contains('[') {
        b.pattern.as_str()
    } else {
        b.path.as_str()
    };
    let route = if raw == "/" {
        "/".to_owned()
    } else {
        format!("{}/", raw.trim_end_matches('/'))
    };
    Some(Arc::new(Page {
        pattern: RoutePattern::parse(&route),
        route,
        mode,
        revalidate: if b.revalidate > 0 {
            b.revalidate
        } else {
            krate_serve::site::DEFAULT_REVALIDATE
        },
        bundle: out.join(bundle),
        shell: out.join(&b.html_file),
    }))
}

fn is_route_file(p: &Path) -> bool {
    matches!(
        p.extension().and_then(|e| e.to_str()),
        Some("tsx" | "jsx" | "ts" | "js" | "md" | "mdx")
    ) || p.extension().is_none()
}

pub fn diag_line(d: &Diagnostic) -> String {
    if d.file.is_empty() {
        d.message.clone()
    } else if d.line > 0 {
        format!("{}:{}:{}: {}", d.file, d.line, d.col, d.message)
    } else {
        format!("{}: {}", d.file, d.message)
    }
}

/// Diagnostics as the dev overlay reads them.
fn diag_json(ds: &[Diagnostic], session: &DevSession) -> serde_json::Value {
    ds.iter()
        .map(|d| {
            let file = if d.file.is_empty() {
                String::new()
            } else {
                session.rel(Path::new(&d.file))
            };
            let path = session.root().join(&file);
            let text = std::fs::read_to_string(&path).ok().filter(|_| d.line > 0);
            serde_json::json!({
                "file": file,
                "line": d.line,
                "col": d.col,
                "message": d.message,
                "hint": d.hint,
                "code": d.code,
                "source": d.source,
                "title": krate_diag::lookup(d.code.as_str()).map(|c| c.title),
                "docs": krate_diag::report::docs_url(d.code.as_str()),
                "frame": krate_diag::report::frame(d, text.as_deref()),
                "severity": if d.severity == Severity::Error { "error" } else { "warning" },
            })
        })
        .collect()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The reload client when the runtime's dev bundle is missing.
const FALLBACK_CLIENT: &str = "(function(){var c=window.__KRATE_DEV__||{};var u=c.sse||'/__krate/hotreload';var e=performance.getEntriesByType&&performance.getEntriesByType('navigation')[0];var r=e&&e.serverTiming&&e.serverTiming.find(function(m){return m.name==='krate-revision'});if(r)u+=(u.indexOf('?')<0?'?':'&')+'since='+encodeURIComponent(r.description);var s=new EventSource(u);s.addEventListener('reload',function(){location.reload()});s.addEventListener('build-error',function(e){try{console.error('Krate build error',JSON.parse(e.data).diagnostics)}catch(_){}});})();";

async fn join_all<F: std::future::Future + Send + 'static>(
    futs: impl IntoIterator<Item = F>,
) -> Vec<F::Output>
where
    F::Output: Send + 'static,
{
    let handles: Vec<_> = futs.into_iter().map(tokio::spawn).collect();
    let mut out = Vec::with_capacity(handles.len());
    for h in handles {
        if let Ok(v) = h.await {
            out.push(v);
        }
    }
    out
}

/// Console lines of a server process, by its log source.
fn log_of(hub: &Arc<Hub>, src: &str) -> LogSink {
    let hub = Arc::downgrade(hub);
    let src = src.to_owned();
    Arc::new(move |text: &str, stderr: bool| match hub.upgrade() {
        Some(h) => h.log(&src, text, stderr),
        None if stderr => krate_diag::errln!("{text}"),
        None => krate_diag::outln!("{text}"),
    })
}

/// An API host exited by itself, or is back.
fn host_news(hub: &Hub, label: &str, news: HostNews) {
    match news {
        HostNews::Exited(how) => hub.event(
            Event::new(Mark::Failed, label, format!("exited, {how}")),
            &format!("  [krate] the {label} host exited ({how}); restarting"),
        ),
        HostNews::Back => hub.event(
            Event::new(Mark::Restart, label, "restarted"),
            &format!("  * {label} host restarted"),
        ),
    }
}

impl Site for DevSite {
    fn out_dir(&self) -> &Path {
        &self.0.out
    }

    fn page(&self, path: &str) -> Option<(Arc<Page>, Params)> {
        if let Some(key) = self.0.key_for(path)
            && let Some(r) = self.0.ready(&key)
        {
            let page = r.page.clone()?;
            let params = page.pattern.matches(path)?;
            return Some((page, params));
        }
        let prepared = {
            let all = self.0.prepared.lock().expect("prepared");
            all.get(&krate_build::dev::normalize(path)).cloned()
        };
        if let Some(page) = prepared
            && let Some(params) = page.pattern.matches(path)
        {
            return Some((page, params));
        }
        // Fallback: match any ready request-time template page by pattern
        // (e.g. dynamic routes built by `--eager` before a concrete path was
        // recorded in `resolved`).
        let e = self.0.entries.lock().expect("entries");
        let mut best: Option<(Arc<Page>, Params)> = None;
        for entry in e.map.values() {
            if entry.target.route.kind != PageKind::Page {
                continue;
            }
            let State::Ready(r) = &entry.state else {
                continue;
            };
            let Some(page) = &r.page else {
                continue;
            };
            if let Some(params) = page.pattern.matches(path) {
                let replace = best
                    .as_ref()
                    .is_none_or(|(b, _)| page.pattern.key() < b.pattern.key());
                if replace {
                    best = Some((page.clone(), params));
                }
            }
        }
        best
    }

    fn shell(&self, page: &Page) -> std::io::Result<Arc<Shell>> {
        Ok(Arc::new(Shell::parse(std::fs::read_to_string(
            &page.shell,
        )?)))
    }

    fn resolve(&self, path: &str) -> Option<Resolved> {
        let stored = krate_build::routes::storable_path(path);
        for (dir, path) in [(&self.0.out, &*stored), (&self.0.public, path)] {
            let Some(file) = krate_serve::files::safe_join(dir, path) else {
                continue;
            };
            match std::fs::metadata(&file) {
                Ok(m) if m.is_file() => return Some(Resolved::File(file)),
                Ok(m) if m.is_dir() => {
                    let index = file.join("index.html");
                    if index.is_file() && dir == &self.0.out {
                        return Some(if path.ends_with('/') {
                            Resolved::File(index)
                        } else {
                            Resolved::DirIndex(index)
                        });
                    }
                }
                _ => {}
            }
        }
        if !path.ends_with('/') && !krate_serve::url::is_file_like(path) {
            let html = krate_serve::files::safe_join(&self.0.out, &stored)?.with_extension("html");
            if html.is_file() {
                return Some(Resolved::File(html));
            }
        }
        None
    }

    fn closed_route(&self, _path: &str) -> bool {
        false
    }

    fn status_page(&self, code: u16, path: &str) -> Option<PathBuf> {
        let r = self.0.status_ready(code, path)?;
        Some(self.0.out.join(&r.built.html_file))
    }

    fn status_ssr_page(&self, code: u16, path: &str) -> Option<Arc<Page>> {
        self.0.status_ready(code, path)?.page.clone()
    }

    fn prepare_status<'a>(&'a self, code: u16, path: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            self.0.ensure_status(code, path).await;
            let ready = self.0.status_ready(code, path);
            let page = ready.and_then(|r| r.page.clone());
            if let Some(t) = self.0.session.status_target(code, path)
                && (t.mode != "ssg" || page.is_some())
            {
                let why = format!(
                    "{} renders per request",
                    self.0.session.rel(&t.route.source)
                );
                self.0.start_sidecar_for(page.as_ref(), &why);
            }
        })
    }

    fn pages(&self) -> Vec<Arc<Page>> {
        self.0
            .entries
            .lock()
            .expect("entries")
            .map
            .values()
            .filter_map(|e| match &e.state {
                State::Ready(r) => r.page.clone(),
                _ => None,
            })
            .collect()
    }

    fn server(&self) -> &ServerParts {
        &self.0.server
    }

    fn needs_sidecar(&self, _compiled: &dyn Fn(&str) -> bool) -> bool {
        self.0.sidecar
    }

    /// The sidecar's lines reach the overlay's log panel as `ssr` (Go's
    /// attachSidecarOutput); the terminal and dev log get them as before.
    fn sidecar_log(&self) -> Option<LogSink> {
        Some(log_of(&self.0.hub, "ssr"))
    }

    fn api_host_output(&self, language: &str) -> HostOutput {
        let label = if language == "go" {
            "Go API"
        } else {
            "Rust API"
        };
        let hub = Arc::downgrade(&self.0.hub);
        HostOutput {
            log: Some(log_of(&self.0.hub, language)),
            news: Some(Arc::new(move |news| {
                if let Some(h) = hub.upgrade() {
                    host_news(&h, label, news);
                }
            })),
        }
    }

    fn intercept(&self, req: Request<hyper::body::Incoming>) -> Intercept {
        let path = req.uri().path();
        let endpoint = matches!(
            path,
            "/__krate/hotreload"
                | "/__krate/client-error"
                | "/__krate/status"
                | "/__krate/state"
                | "/__krate/open"
        ) || crate::devapi::is_endpoint(path);
        if !endpoint {
            let Some(proxy) = &self.0.proxy else {
                return Intercept::Pass(req);
            };
            return match proxy.answer(req) {
                Ok(answer) => Intercept::Answer(answer),
                Err(req) => Intercept::Pass(req),
            };
        }
        let inner = self.0.clone();
        Intercept::Answer(Box::pin(async move {
            crate::endpoints::handle(inner, req).await
        }))
    }

    fn prepare<'a>(&'a self, req: &'a Prepare<'a>) -> BoxFuture<'a, Option<Response>> {
        Box::pin(self.0.prepare_page(req))
    }

    fn stamp(&self, method: &Method, headers: &hyper::HeaderMap) -> Vec<(HeaderName, HeaderValue)> {
        if *method != Method::GET || !wants_html(headers) {
            return Vec::new();
        }
        let v = format!("krate-revision;desc=\"{}\"", self.0.hub.revision());
        HeaderValue::from_str(&v)
            .map(|v| vec![(HeaderName::from_static("server-timing"), v)])
            .unwrap_or_default()
    }
}

impl Inner {
    /// What page a tab's stream is for: the page key its document names
    /// (`?page=`), else the URL path of its Referer. A stream with neither is
    /// no tab: it follows every page.
    pub(crate) fn tab_of(&self, query: &str, h: &hyper::HeaderMap) -> String {
        let named = query
            .split('&')
            .filter_map(|kv| kv.split_once('='))
            .find(|(k, _)| *k == "page")
            .and_then(|(_, v)| krate_serve::url::clean_path(&format!("/{v}")))
            .map(|p| p.trim_start_matches('/').to_owned())
            .filter(|k| !k.is_empty());
        match named {
            Some(k) => format!("key:{k}"),
            None if !h.contains_key(header::REFERER) => EVERY_PAGE.to_owned(),
            None => self.page_of_referer(h),
        }
    }

    /// The URL path of the page a tab shows, from its stream request's
    /// Referer (below the base path).
    pub(crate) fn page_of_referer(&self, h: &hyper::HeaderMap) -> String {
        let r = h
            .get(header::REFERER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<hyper::Uri>().ok())
            .map(|u| u.path().to_owned())
            .unwrap_or_else(|| "/".into());
        let base = self.session.base_path();
        let p = if !base.is_empty() {
            r.strip_prefix(base).map(str::to_owned).unwrap_or(r)
        } else {
            r
        };
        let p = krate_serve::url::clean_path(&p).unwrap_or(p);
        krate_build::dev::normalize(&p)
    }

    pub(crate) fn sse_catch_up(&self, page: &str) -> Option<String> {
        let f = self.failure_for(page)?;
        Some(
            crate::hub::Event {
                kind: Kind::BuildError,
                revision: None,
                data: serde_json::json!({ "diagnostics": diag_json(&f.diagnostics, &self.session) }),
            }
            .wire(),
        )
    }

    pub(crate) fn state(&self) -> serde_json::Value {
        self.state_json()
    }
}
