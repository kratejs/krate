//! `krate dev`: the dev server, its file watcher and live reload.
//!
//! Startup reads the config, scans the routes, starts watching and binds
//! the server. No page is built until a request asks for it (`--eager`
//! builds everything first, as `krate dev` in Go does).
//!
//! ```text
//! site       the server's Site over pages built on demand: entries,
//!            single-flight builds, invalidation, the LRU
//! sched      build slots with priorities (prefetch and warm-up low)
//! hub        the reload stream's subscribers and revisions
//! endpoints  /__krate/hotreload, client-error, status, state, open
//! watch      notify events, debounced into batches
//! ```
//!
//! The request pipeline, rendering, ISR, the sidecar and revalidation are
//! the production server's (`krate-serve`), unchanged.

pub mod devapi;
pub mod devlog;
pub mod endpoints;
pub mod feed;
pub mod hub;
pub mod proxy;
pub mod qr;
mod rustapi;
pub mod sched;
pub mod site;
pub mod text_patch;
pub mod watch;

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use krate_build::Builder;
use krate_build::dev::DevSession;
use krate_config::Config;
use krate_serve::site::{RoutePattern, ServerParts};
use krate_serve::{ServeOptions, Server};

pub use site::{DevSite, Limits};

/// The community plugins' ServeRequest/ServeResponse hooks for a server
/// of the project, or None when no plugin implements them.
pub fn plugin_serve_hooks(
    root: &Path,
    config: &krate_config::Config,
) -> Result<Option<Arc<dyn krate_serve::ServeHooks>>, String> {
    if !config.plugins.iter().any(|p| !p.module.is_empty()) {
        return Ok(None);
    }
    let host = krate_build::Builder::for_project(root, config.clone()).plugin_host()?;
    Ok(host
        .filter(|h| h.has_serve_hooks())
        .map(|h| Arc::new(PluginServeHooks(h)) as Arc<dyn krate_serve::ServeHooks>))
}

struct PluginServeHooks(krate_build::plugins::PluginHost);

impl krate_serve::ServeHooks for PluginServeHooks {
    fn serve_request(&self, ctx: &serde_json::Value) -> Result<Option<serde_json::Value>, String> {
        self.0.serve_request(ctx)
    }

    fn serve_response(&self, ctx: serde_json::Value) -> Result<serde_json::Value, String> {
        self.0.serve_response(ctx)
    }
}

const C_RED: &str = "\x1b[31m";
const C_YELLOW: &str = "\x1b[33m";
const C_RESET: &str = "\x1b[0m";

/// Called once the server listens.
pub type OnReady = Box<dyn FnOnce(&Started, &DevSite) + Send>;

/// Whether the settings load now; Err is the text to print.
pub type CheckConfig = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

/// A dev server that listens.
#[derive(Clone, Debug)]
pub struct Started {
    pub addr: std::net::SocketAddr,
    pub took: Duration,
    /// The base path the site is served under.
    pub base: String,
    pub pages: usize,
    pub api_routes: usize,
    /// The port that was asked for, when it was busy.
    pub busy: Option<u16>,
}

/// How `krate dev` runs.
pub struct DevOptions {
    pub root: PathBuf,
    pub config: Config,
    pub host: String,
    pub port: u16,
    /// `--port` was given: a busy port is an error, not the next one.
    pub port_fixed: bool,
    /// Build every page before serving (Go's behaviour).
    pub eager: bool,
    /// Build unvisited pages in the background while idle.
    pub warm: bool,
    pub verbose: bool,
    /// Where pages are written (default `.krate/dev-out`).
    pub out_dir: Option<PathBuf>,
    /// The restart-trigger files as they were before the config was read.
    pub snapshot: ConfigSnapshot,
    /// The debounce window of the watcher.
    pub debounce: Duration,
    pub limits: Limits,
    /// Called with the server's address once it listens.
    pub on_ready: Option<OnReady>,
    /// Asked before a changed config restarts the server: with one that does
    /// not load the server goes on with the previous settings.
    pub check_config: Option<CheckConfig>,
    /// What restarted the server, and when.
    pub restarted: Option<(String, Instant)>,
    /// `--mode`: which .env files apply.
    pub env_mode: Option<String>,
    /// The site is the UI of a desktop app.
    pub native: Option<Native>,
}

impl DevOptions {
    pub fn new(root: PathBuf, config: Config) -> DevOptions {
        DevOptions {
            snapshot: ConfigSnapshot::capture(&root),
            root,
            config,
            host: String::new(),
            port: 0,
            port_fixed: false,
            eager: false,
            warm: false,
            verbose: false,
            out_dir: None,
            debounce: Duration::from_millis(75),
            limits: Limits::default(),
            on_ready: None,
            check_config: None,
            restarted: None,
            env_mode: None,
            native: None,
        }
    }
}

/// Why the dev server stopped.
#[derive(Debug, PartialEq, Eq)]
pub enum Exit {
    /// Ctrl+C or SIGTERM.
    Stopped,
    /// The config or the environment changed: start again.
    Restart(String),
}

/// Files at the project root whose change restarts the dev server.
pub fn restart_trigger(root: &Path, p: &Path) -> Option<String> {
    if p.parent() != Some(root) {
        return None;
    }
    let base = p.file_name()?.to_string_lossy().into_owned();
    let hit = base.starts_with("krate.config.")
        || base.starts_with("tailwind.config.")
        || base == "tsconfig.json"
        || base == ".env"
        || base.starts_with(".env.")
        || base == "package.json";
    hit.then_some(base)
}

/// Lockfiles: a change drops every page (dependencies may have changed).
fn is_lockfile(root: &Path, p: &Path) -> bool {
    p.parent() == Some(root)
        && p.file_name().is_some_and(|n| {
            matches!(
                n.to_string_lossy().as_ref(),
                "pnpm-lock.yaml" | "package-lock.json" | "yarn.lock" | "bun.lock" | "bun.lockb"
            )
        })
}

/// Digests of the restart-trigger files, taken before the config is read:
/// an edit made while the server starts is not lost.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigSnapshot(BTreeMap<String, Option<blake3::Hash>>);

impl ConfigSnapshot {
    pub fn capture(root: &Path) -> ConfigSnapshot {
        let mut m = BTreeMap::new();
        if let Ok(rd) = std::fs::read_dir(root) {
            for e in rd.flatten() {
                let p = e.path();
                if let Some(name) = restart_trigger(root, &p) {
                    m.insert(name, std::fs::read(&p).ok().map(|b| blake3::hash(&b)));
                }
            }
        }
        ConfigSnapshot(m)
    }

    /// The files that differ between two snapshots.
    pub fn changes(&self, next: &ConfigSnapshot) -> Vec<String> {
        let mut out: BTreeSet<String> = BTreeSet::new();
        for (k, v) in &self.0 {
            if next.0.get(k) != Some(v) {
                out.insert(k.clone());
            }
        }
        for k in next.0.keys() {
            if !self.0.contains_key(k) {
                out.insert(k.clone());
            }
        }
        out.into_iter().collect()
    }
}

/// What the UI of a desktop app needs of the dev server.
#[derive(Clone)]
pub struct Native {
    /// What the UI is built from in the place of files with host code.
    pub overlays: Arc<krate_build::overlay::Overlays>,
    /// Called with changed files before any page is built from them.
    pub host: Arc<dyn HostChanges>,
}

/// Follows the edits of host code.
pub trait HostChanges: Send + Sync {
    /// Brings the host code up to date and gives the files that are changes
    /// for the UI, or what is wrong. Runs on a thread that may block.
    fn changed(
        &self,
        batch: &watch::Batch,
        hub: &hub::Hub,
    ) -> Result<BTreeSet<PathBuf>, Vec<krate_diag::Diagnostic>>;

    /// Files that the host code was made of. Those outside of the project are
    /// watched too.
    fn inputs(&self) -> BTreeSet<PathBuf> {
        BTreeSet::new()
    }
}

/// The error of host code in the tabs.
const HOST: &str = "host";

/// Lets the host code of an app follow a batch, which has the changes of the
/// UI afterwards. False when it is broken: its last state keeps running, with
/// the error in every window.
async fn host_changed(native: &Native, inner: &Arc<site::Inner>, batch: &mut watch::Batch) -> bool {
    let (host, hub, given) = (native.host.clone(), inner.hub.clone(), batch.clone());
    let started = Instant::now();
    let done = tokio::task::spawn_blocking(move || host.changed(&given, &hub)).await;
    match done {
        Ok(Ok(paths)) => {
            batch.paths = paths;
            inner.watch_outside(&native.host.inputs());
            if inner.hub.has_server_error(HOST) {
                inner.hub.clear_server_error(HOST);
                // Takes the error away in every window. No route has this
                // name, so none of them loads again.
                inner.hub.reload(Some(vec!["/__krate_clear".into()]), false);
            }
            true
        }
        Ok(Err(errors)) => {
            inner.api_errors(HOST, "Host code", &errors, started.elapsed());
            false
        }
        Err(_) => false,
    }
}

/// Why the settings do not load now, if they do not.
async fn settings_error(check: &Option<CheckConfig>) -> Option<String> {
    let check = check.clone()?;
    let checked = tokio::task::spawn_blocking(move || check()).await;
    checked.ok()?.err()
}

/// Runs the dev server until `shutdown` resolves or a restart is needed.
pub async fn run(mut opts: DevOptions, shutdown: impl Future<Output = ()>) -> Result<Exit, String> {
    let t0 = Instant::now();
    let root = krate_diag::paths::canonicalize(&opts.root)
        .map_err(|e| format!("{}: {e}", opts.root.display()))?;
    let out = opts
        .out_dir
        .clone()
        .unwrap_or_else(|| krate_build::dev::dev_out_dir(&root));
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    // Clean stale temp directories left in `.krate` by killed runs.
    if let Ok(rd) = std::fs::read_dir(root.join(".krate")) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("prerender-") || name.starts_with("island-ssr-") {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    let mut builder = Builder::for_project(&root, opts.config.clone());
    builder.dev_mode = true;
    builder.env_mode = opts.env_mode.clone();
    builder.verbose = opts.verbose;
    builder.overlays = opts.native.as_ref().map(|n| n.overlays.clone());
    let session = Arc::new(
        DevSession::open(builder, out.clone())
            .map_err(|d| krate_diag::report::for_terminal(&root, &d))?,
    );
    krate_diag::err!(
        "{}",
        krate_diag::report::for_terminal(&root, &session.scan_diagnostics.read().expect("scan"))
    );

    // Watch before anything is read for a page: every later edit is seen.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<watch::Batch>();
    let mut ignore = vec![
        root.join(".krate"),
        out.clone(),
        root.join("node_modules"),
        root.join(".git"),
    ];
    let prod_out = Builder::for_project(&root, opts.config.clone()).out_dir();
    ignore.push(prod_out);
    let runtime_dist = krate_diag::paths::canonicalize(session.runtime_dist())
        .unwrap_or_else(|_| session.runtime_dist().to_path_buf());
    let watcher = watch::start(
        &root,
        std::slice::from_ref(&runtime_dist),
        ignore,
        opts.debounce,
        move |b| tx.send(b).is_ok(),
    )
    .map_err(|e| format!("watching {}: {e}", root.display()))?;

    // API routes and middleware: bundled once, rebuilt when they change.
    let sources = session.server_sources();
    let mut server = ServerParts::default();
    let mut server_inputs = BTreeSet::new();
    if !sources.api.is_empty() || sources.middleware.is_some() || session.has_actions() {
        let s = session.clone();
        match tokio::task::spawn_blocking(move || s.build_server_routes()).await {
            Ok(Ok(routes)) => {
                let mut api: Vec<(RoutePattern, String, PathBuf)> = routes
                    .api
                    .iter()
                    .map(|(r, f)| (RoutePattern::parse(r), r.clone(), out.join(f)))
                    .collect();
                api.sort_by_cached_key(|(p, _, _)| p.key());
                server = ServerParts {
                    api,
                    middleware: routes.middleware.map(|m| out.join(m)),
                    // Actions added while the server runs are served too.
                    actions: Some(out.join(".krate/actions")),
                    max_duration: routes
                        .max_duration
                        .iter()
                        .map(|(r, s)| (r.clone(), *s as u64))
                        .collect(),
                };
                server_inputs = routes.inputs;
            }
            Ok(Err(d)) => {
                krate_diag::errln!("  {C_RED}API routes failed to build{C_RESET}");
                krate_diag::err!("{}", krate_diag::report::for_terminal(&root, &d));
            }
            Err(e) => return Err(format!("building the API routes: {e}")),
        }
    }
    let go_routes = krate_build::goapi::api_dir(&root, &opts.config)
        .map_or(0, |d| krate_build::goapi::scan_files(&d).len());
    let rust_routes = krate_build::rustapi::route_files(&root).len();
    let api_count = sources.api.len() + go_routes + rust_routes;
    let api_files: BTreeSet<PathBuf> = sources
        .api
        .iter()
        .map(|(_, f)| f.clone())
        .chain(sources.middleware.iter().cloned())
        .collect();
    let tp = Instant::now();
    let in_node = |f: &PathBuf| !krate_serve::embedded::runs_here(f);
    let pages_in_node = !krate_config::model::is_embedded_runtime(&opts.config.ssr.ssr_runtime);
    let sidecar = server.api.iter().any(|(_, _, f)| in_node(f))
        || server.middleware.as_ref().is_some_and(in_node)
        || (pages_in_node && session.any_request_time());
    if std::env::var_os("KRATE_DEV_TIMINGS").is_some() {
        krate_diag::errln!(
            "  startup {:?}, page analysis {:?}",
            t0.elapsed(),
            tp.elapsed()
        );
    }
    // Go API routes: the Go host is compiled before the server starts it,
    // as `krate dev` in Go does; a failure is shown and fixed by an edit.
    let go_errors = if krate_build::goapi::has_sources(&root, &opts.config) {
        let (r, c) = (root.clone(), opts.config.clone());
        match tokio::task::spawn_blocking(move || krate_build::goapi::build(&r, &c)).await {
            Ok(Ok(_)) => Vec::new(),
            Ok(Err(d)) => {
                krate_diag::errln!("  {C_RED}Go API Compilation Error{C_RESET}");
                krate_diag::err!("{}", krate_diag::report::for_terminal(&root, &d));
                d
            }
            Err(e) => return Err(format!("building the Go API routes: {e}")),
        }
    } else {
        Vec::new()
    };
    let hub = Arc::new(hub::Hub::default());
    let slots = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(2, 8));
    let (proxy, problems) = proxy::Proxy::new(&opts.config);
    for p in problems {
        krate_diag::errln!("  {C_YELLOW}warning{C_RESET} {p}; the rule is ignored");
    }
    let site = DevSite::new(
        session.clone(),
        hub.clone(),
        site::SiteOptions {
            server,
            server_inputs,
            sidecar,
            limits: opts.limits,
            slots,
            verbose: opts.verbose,
            proxy,
        },
    );
    site.set_watcher(watcher);
    if let Some(native) = &opts.native {
        site.inner().watch_outside(&native.host.inputs());
    }
    if opts.eager {
        hub.quiet("  Building every page (--eager)...");
        let te = Instant::now();
        let (ok, failed) = site.inner().build_eagerly().await;
        let how = match failed {
            0 => feed::count(ok, "page"),
            n => format!("{}, {n} failed", feed::count(ok, "page")),
        };
        let mark = if failed == 0 {
            feed::Mark::Done
        } else {
            feed::Mark::Failed
        };
        hub.event(
            feed::Event::new(mark, "every page", how.clone()).took(te.elapsed()),
            &format!("  built {how} in {:.0?}", te.elapsed()),
        );
    }

    // Bind: without --port a busy port moves on to the next free one.
    let host = if opts.host.is_empty() {
        "127.0.0.1".to_owned()
    } else {
        opts.host.clone()
    };
    let mut port = opts.port;
    let hooks = plugin_serve_hooks(&root, &opts.config)?;
    let image_renderer: krate_serve::server::ImageRenderer = Arc::new(|body| {
        let s = std::str::from_utf8(body).map_err(|e| e.to_string())?;
        let spec = krate_build::ogimage::parse_spec(s)?;
        krate_build::ogimage::render(&spec).map_err(|e| e.to_string())
    });
    let srv = loop {
        let o = ServeOptions {
            root: root.clone(),
            config: opts.config.clone(),
            host: host.clone(),
            port,
            log_requests: opts.verbose,
            dev: true,
            hooks: hooks.clone(),
            image_renderer: Some(image_renderer.clone()),
            env_mode: opts.env_mode.clone(),
        };
        match Server::bind(o, Arc::new(site.clone())).await {
            Ok(s) => break s,
            Err(e)
                if !opts.port_fixed
                    && port != 0
                    && e.contains("in use")
                    && port < opts.port.saturating_add(20) =>
            {
                port += 1;
            }
            Err(e) => return Err(e),
        }
    };
    site.attach(srv.app());
    // The Rust API routes compile beside the running server, once it has
    // said that it is there. The first requests know the routes.
    rustapi::announce(site.inner(), &srv.app());
    let rust = tokio::spawn(rustapi::compile_changes(site.inner().clone()));
    if !go_errors.is_empty() {
        site.inner().show_api_errors("go", "Go API", &go_errors);
    }
    let addr = srv.local_addr();
    let shown = devlog::display_host(&host);
    let local = format!("http://{shown}:{}{}/", addr.port(), session.base_path());
    let took = t0.elapsed();
    let busy = (port != opts.port && opts.port != 0).then_some(opts.port);
    // dev.log keeps the lines tools look for.
    hub.quiet(&format!("  Krate dev server ready in {took:.0?}"));
    hub.quiet(&format!("  Local: {local}"));
    if let Some((what, since)) = opts.restarted.take() {
        hub.event(
            feed::Event::new(feed::Mark::Restart, what, "server restarted").took(since.elapsed()),
            "  restarted",
        );
    }
    // Tools (the MCP server) find the server through this record.
    let _record = devlog::write_record(&root, &host, addr.port());
    if let Some(f) = opts.on_ready.take() {
        let started = Started {
            addr,
            took,
            base: session.base_path().to_owned(),
            pages: session
                .routes()
                .iter()
                .filter(|r| matches!(r.kind, krate_build::routes::PageKind::Page))
                .count(),
            api_routes: api_count,
            busy,
        };
        f(&started, &site);
    }
    site.inner().rust.changed();

    // An edit to the config between the snapshot and the watch.
    let missed = opts.snapshot.changes(&ConfigSnapshot::capture(&root));
    let (restart_tx, mut restart_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let check_config = opts.check_config.take();
    let mut broken_settings: Option<String> = None;
    if let Some(f) = missed.first() {
        match settings_error(&check_config).await {
            Some(text) => {
                site.inner().settings_failed(f, &text);
                broken_settings = Some(f.clone());
            }
            None => {
                let _ = restart_tx.send(f.clone());
            }
        }
    }
    let mut need = site.inner().restart.subscribe();
    {
        let tx = restart_tx.clone();
        tokio::spawn(async move {
            while need.changed().await.is_ok() {
                if *need.borrow() {
                    let _ = tx.send("the dev overlay's restart".into());
                    return;
                }
            }
        });
    }
    let inner = site.inner().clone();
    let pages_dir = session.pages_dir();
    let api_dir = krate_diag::paths::native(root.join("src/api"));
    let config = opts.config.clone();
    let started_with = opts.snapshot.clone();
    let native = opts.native.clone();
    let changes = tokio::spawn(async move {
        // The edits that wait for host code to be repaired.
        let mut held = BTreeSet::new();
        while let Some(mut batch) = rx.recv().await {
            let _handled = inner.handling(&batch.paths);
            if inner.verbose {
                krate_diag::outln!("  changed: {:?}", batch.paths);
            }
            // A Go API source: the host is compiled again and restarted.
            // In an app it is host code, which is no API.
            if native.is_none()
                && batch
                    .paths
                    .iter()
                    .any(|p| p.extension().is_some_and(|e| e == "go"))
            {
                inner.go_changed().await;
            }
            if batch.rescan || batch.paths.iter().any(|p| inner.rust.reads(&root, p)) {
                inner.rust.changed();
            }
            // macOS also reports edits made shortly before the watch began:
            // only a file that differs from what the server read counts.
            if batch
                .paths
                .iter()
                .any(|p| restart_trigger(&root, p).is_some())
            {
                let changed = started_with.changes(&ConfigSnapshot::capture(&root));
                if let Some(name) = changed.into_iter().next() {
                    if let Some(text) = settings_error(&check_config).await {
                        inner.settings_failed(&name, &text);
                        broken_settings = Some(name);
                        continue;
                    }
                    let _ = restart_tx.send(name);
                    continue;
                }
                // A broken edit was undone: the settings are those in use.
                if let Some(name) = broken_settings.take() {
                    inner.settings_repaired(&name);
                    continue;
                }
            }
            if let Some(native) = &native {
                batch.paths.append(&mut held);
                let all = batch.paths.clone();
                if !host_changed(native, &inner, &mut batch).await {
                    held = all;
                    continue;
                }
                if batch.paths.is_empty() && !batch.rescan {
                    continue;
                }
            }
            // A new or removed API route or middleware changes the routes
            // the server was started with. The folder is read again: an event
            // may name a folder only, or a source of the Go or Rust host.
            let api_changed = batch.paths.iter().any(|p| p.starts_with(&api_dir)) && {
                let now = Builder::for_project(&root, config.clone())
                    .server_routes()
                    .api;
                let now: BTreeSet<&PathBuf> = now.iter().map(|(_, f)| f).collect();
                now != api_files
                    .iter()
                    .filter(|f| f.starts_with(&api_dir))
                    .collect()
            };
            if api_changed
                || batch
                    .paths
                    .iter()
                    .any(|p| is_middleware(&root, p) && p.exists() != api_files.contains(p))
            {
                let _ = restart_tx.send("the API routes".into());
                continue;
            }
            if batch
                .paths
                .iter()
                .any(|p| is_lockfile(&root, p) || p.starts_with(&runtime_dist))
            {
                inner.hub.event(
                    feed::Event::new(
                        feed::Mark::Change,
                        "dependencies",
                        "every page builds again",
                    ),
                    "  dependencies changed; every page builds again",
                );
                inner.drop_all().await;
                continue;
            }
            let _ = &pages_dir;
            inner.changed(batch.paths, batch.rescan).await;
        }
    });
    if opts.warm {
        tokio::spawn(site.inner().clone().warm_up());
    }

    let reason = tokio::sync::Mutex::new(None::<String>);
    let stop = async {
        tokio::select! {
            _ = shutdown => {}
            r = restart_rx.recv() => {
                *reason.lock().await = r;
            }
        }
        // Open tabs' streams would hold the graceful shutdown.
        hub.close();
    };
    let served = srv.run(stop).await;
    changes.abort();
    site.inner().rust.stop();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), rust).await;
    served?;
    let r = reason.lock().await.take();
    Ok(match r {
        Some(name) => {
            hub.quiet(&format!("  {name} changed; restarting..."));
            Exit::Restart(name)
        }
        None => Exit::Stopped,
    })
}

fn is_middleware(root: &Path, p: &Path) -> bool {
    [
        "middleware.ts",
        "src/middleware.ts",
        "middleware.js",
        "src/middleware.js",
    ]
    .iter()
    .any(|m| root.join(m) == p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_triggers_are_root_config_files() {
        let root = Path::new("/p");
        assert_eq!(
            restart_trigger(root, Path::new("/p/krate.config.ts")).as_deref(),
            Some("krate.config.ts")
        );
        assert!(restart_trigger(root, Path::new("/p/.env.local")).is_some());
        assert!(restart_trigger(root, Path::new("/p/src/krate.config.ts")).is_none());
        assert!(is_lockfile(root, Path::new("/p/pnpm-lock.yaml")));
    }

    #[test]
    fn snapshots_name_changed_files() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        std::fs::write(root.join("krate.config.ts"), "a").unwrap();
        let a = ConfigSnapshot::capture(root);
        std::fs::write(root.join("krate.config.ts"), "b").unwrap();
        std::fs::write(root.join(".env"), "X=1").unwrap();
        let b = ConfigSnapshot::capture(root);
        assert_eq!(
            a.changes(&b),
            vec![".env".to_owned(), "krate.config.ts".to_owned()]
        );
        assert!(b.changes(&b).is_empty());
    }
}
