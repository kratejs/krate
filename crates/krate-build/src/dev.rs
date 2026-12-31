//! Pages built on demand, for the dev server.
//!
//! A [`DevSession`] knows the project's routes from a scan of the pages
//! directory and builds nothing up front. [`DevSession::resolve`] maps a
//! URL to a [`Target`] (a route and the concrete page for that URL), and
//! [`DevSession::build`] compiles, bundles and renders that page into the
//! dev output directory:
//!
//! ```text
//! stage    the bundler stage with one page, into a private staging dir;
//!          the whole runtime as its own entry (no trimming), so pages
//!          built at different times share the same runtime chunks
//! publish  every staged file renamed into the output (hashed names are
//!          equal for equal content; a rename never shows a reader half a
//!          file); the document gets the dev client
//! record   what the page read: compiled inputs, bundle inputs, server
//!          bundle inputs; the watcher marks the page stale when one of
//!          them changes
//! ```
//!
//! Collections, the build cache and the docs plugin's routes load on the
//! first build, not at startup. Dynamic routes render any param; a param
//! that `generateStaticParams` does not list gets a warning, not a 404
//! (unless the route sets `dynamicParams = false`).
//!
//! Concurrency: a session is `Send + Sync`; builds of different pages run
//! at the same time and share the module and page caches.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use krate_bundler::app::CompiledPage;
use krate_bundler::{AppConfig, BuildCache, CachedModule, Page, RolldownBundler};
use krate_config::Config;
use krate_diag::{Diagnostic, Severity};

use crate::document::Shell;
use crate::island_resolver::build_app;
use crate::routes::{PageKind, RouteFile};
use crate::site::{SegmentKind, segment_param};
use crate::{Builder, Hooks, PlannedPage, content, docs, markdown, page_module_info};

/// The dev output directory: private, under `.krate` (the watcher ignores
/// it), so `krate build` can run while dev is up.
pub fn dev_out_dir(root: &Path) -> PathBuf {
    root.join(".krate/dev-out")
}

/// The page a URL names.
#[derive(Clone, Debug)]
pub struct Target {
    /// What identifies the page's entry: its HTML file in the output.
    pub key: String,
    /// The URL path without the base path ("/", "/blog/a").
    pub path: String,
    pub route: RouteFile,
    /// "ssg", "ssr", "isr" (streaming is known after the build).
    pub mode: String,
    /// A request-time dynamic route: one build serves every param.
    pub template: bool,
    page: PlannedPage,
    /// A param `generateStaticParams` does not list.
    pub unlisted: Option<String>,
}

impl Target {
    /// The route pattern ("/blog/[slug]"), as the dev client matches it.
    pub fn pattern(&self) -> &str {
        &self.route.pattern
    }
}

/// What a URL resolved to.
pub enum Resolution {
    Page(Box<Target>),
    /// A dynamic route with `dynamicParams = false` and an unlisted param.
    NotFound,
    None,
}

/// A built page.
#[derive(Clone, Debug)]
pub struct Built {
    pub key: String,
    pub path: String,
    pub pattern: String,
    /// The source, relative to the project.
    pub source: String,
    /// "ssg", "ssr", "isr" or "streaming".
    pub mode: String,
    /// ISR window in seconds (0 when the page does not set one).
    pub revalidate: u64,
    pub kind: PageKind,
    pub template: bool,
    /// The document, relative to the output directory.
    pub html_file: String,
    /// The server bundle of a request-time page, relative to the output.
    pub server_bundle: Option<String>,
    /// Every file the page was made from.
    pub inputs: BTreeSet<PathBuf>,
    /// Warnings of the build.
    pub warnings: Vec<Diagnostic>,
    /// The final `<head>` (the sitemap's noindex check).
    pub head: String,
    /// Bytes of the files the page owns (its document and server bundle).
    pub bytes: usize,
    pub elapsed: Duration,
    /// What the page read from the content collections (`None` without
    /// collections).
    pub content: Option<PageContent>,
    /// The scripts the page loads up front (its entry first), its island
    /// entries with the island ids each mounts, and its stylesheets, as
    /// output paths (the route panel's islands and budgets).
    pub scripts: Vec<String>,
    pub island_scripts: Vec<String>,
    pub island_ids: BTreeMap<String, Vec<String>>,
    pub stylesheets: Vec<String>,
}

/// A page's collection reads, for narrowing a collection edit to the
/// pages it changes.
#[derive(Clone, Debug)]
pub struct PageContent {
    /// The page's and its `generateStaticParams`' reads.
    pub reads: content::Reads,
    /// [`content::Content::digest`] of the reads when it was built.
    pub digest: String,
    /// Client code imports `krate/content`: the browser module carries
    /// whole collections, so any collection edit changes the page.
    pub wide: bool,
}

/// Whether a source file imports the content module.
fn imports_content(p: &Path) -> bool {
    let code = matches!(
        p.extension().and_then(|e| e.to_str()),
        Some("ts" | "tsx" | "js" | "jsx" | "mjs" | "mts" | "mdx")
    );
    code && std::fs::read_to_string(p).is_ok_and(|s| {
        content::SPECIFIERS
            .iter()
            .any(|spec| s.contains(&format!("\"{spec}\"")) || s.contains(&format!("'{spec}'")))
    })
}

/// A page that did not build.
#[derive(Clone, Debug)]
pub struct Failed {
    pub diagnostics: Vec<Diagnostic>,
    /// What to watch to try again: the page, its layouts and the files
    /// the diagnostics name.
    pub inputs: BTreeSet<PathBuf>,
}

/// Everything loaded on the first build: collections, the build cache,
/// the docs plugin's site.
struct Shared {
    md_env: Arc<markdown::MarkdownEnv>,
    /// The analyzer holds this Markdown environment and caches generated
    /// modules whose rewrites under .krate are invisible to the watcher.
    tiers: Mutex<Option<Arc<krate_bundler::tiers::TierAnalyzer>>>,
    images: Arc<crate::images::Images>,
    /// Imported files by URL, for `<Image src={imported}>`.
    imported: krate_bundler::client::AssetIndex,
    icons: Arc<crate::icons::Icons>,
    highlighter: Arc<krate_highlight::Registry>,
    content: Option<Arc<content::Content>>,
    provider: Option<Arc<content::ContentProvider>>,
    cache: Option<Arc<crate::cache::DiskCache>>,
    docs: Option<(docs::DocsSite, Option<(String, String)>)>,
    docs_routes: Vec<RouteFile>,
    /// The community plugins (Go runs their hooks in dev too) and the
    /// pages their GenerateRoutes added.
    plugins: Option<Arc<crate::plugins::PluginHost>>,
    plugin_routes: Vec<RouteFile>,
    /// Problems found while loading (shown with every failed page).
    diagnostics: Vec<Diagnostic>,
    shell: Shell,
}

/// The params `generateStaticParams` lists for a route, evaluated once.
type Listed = Option<BTreeSet<String>>;

/// A static GET response generated on demand in dev.
pub struct StaticGet {
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

/// The files a session knows are there.
#[derive(Default)]
struct Known {
    files: HashSet<PathBuf>,
    /// Raised by every change: a build that started before one may have read
    /// files that are gone.
    changes: u64,
}

/// The project, served page by page.
pub struct DevSession {
    builder: Builder,
    base: AppConfig,
    /// The server actions as discovered last (see [`DevSession::refresh_actions`]).
    actions: RwLock<Option<Arc<krate_bundler::actions::ActionRegistry>>>,
    out: PathBuf,
    staging: PathBuf,
    routes: RwLock<Arc<Vec<RouteFile>>>,
    handlers: RwLock<Arc<Vec<(PathBuf, String)>>>,
    pub scan_diagnostics: RwLock<Vec<Diagnostic>>,
    shared: Mutex<Option<Arc<Shared>>>,
    listed: Mutex<HashMap<PathBuf, Arc<Listed>>>,
    seq: AtomicU64,
    /// The modules, bundles and rendered islands builds share.
    memo: Arc<krate_bundler::session::Session>,
    /// Files that were there when a build read them or a change of them was
    /// handled: a change of another one may be a new file.
    known: Mutex<Known>,
    /// Reused across dev page builds so lazy requests do not spin up a new
    /// Tokio runtime and thread pool per page.
    bundler: krate_bundler::RolldownThreads,
    /// Preloaded runtime manifest reused across dev page builds.
    manifest: Option<Arc<krate_renderer::runtime::RuntimeManifest>>,
    bootstrap: serde_json::Value,
    /// Where the runtime's modules are served (below the base path).
    runtime_path: String,
}

impl DevSession {
    /// Opens a project for on-demand builds into `out`. Only the config
    /// and the pages directory are read.
    pub fn open(builder: Builder, out: PathBuf) -> Result<DevSession, Vec<Diagnostic>> {
        let mut base = builder.app_config()?;
        base.out_dir = out.clone();
        base.publish = false;
        // Readable output, and no minifier on every page build
        // (KRATE_DEV_MINIFY=1 minifies as the build does).
        base.minify = std::env::var("KRATE_DEV_MINIFY").is_ok_and(|v| v == "1");
        base.minify_server = false;
        let runtime_path = format!("/_krate/runtime-{}", runtime_version(&base.runtime_dist));
        base.runtime_url = Some(format!("{}{runtime_path}", base.base_path));
        // Component inspector markers (dev only; see krate_renderer::devmarks).
        base.dev_inspect = true;
        let cfg = &builder.config;
        // The pages of an app are no site an editor opens.
        base.source_locations = builder.overlays.is_none()
            && (cfg.dev_server.source_locations
                || krate_frontend::jsxsrc::env_enabled(
                    std::env::var(krate_frontend::jsxsrc::ENV_VAR)
                        .ok()
                        .as_deref(),
                ));
        let mut bootstrap = serde_json::json!({
            "sse": "/__krate/hotreload",
            "errors": "/__krate/client-error",
            "open": "/__krate/open",
            "api": "/__krate/dev",
            "version": env!("CARGO_PKG_VERSION"),
            "overlay": cfg.dev_server.overlay.unwrap_or(true),
            "toolbar": cfg.dev_server.toolbar.unwrap_or(true),
            "basePath": base.base_path,
        });
        if builder.overlays.is_some() {
            // The shell of the app stands between its windows and this server,
            // and knows which one an error is from. Webviews have no
            // EventSource for its scheme, so it makes frames of the news.
            for (key, path) in [
                ("frames", "/__krate/hmr"),
                ("errors", "/__krate/dev/client-error"),
                ("events", "/__krate/dev/events"),
                ("memory", "/__krate/dev/memory"),
            ] {
                bootstrap[key] = path.into();
            }
        }
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let bundler_threads = (threads / 2).clamp(1, 4);
        let bundler = RolldownBundler::with_threads(bundler_threads);
        let manifest = std::fs::read_to_string(base.runtime_dist.join("krate-features.json"))
            .ok()
            .and_then(|text| krate_renderer::runtime::RuntimeManifest::parse(&text).ok())
            .map(
                |m| match std::fs::read_to_string(base.runtime_dist.join("index.js")) {
                    Ok(index) => Arc::new(m.with_index(&index)),
                    Err(_) => Arc::new(m),
                },
            );
        let session = DevSession {
            staging: out.join(".krate/dev-staging"),
            out,
            actions: RwLock::new(base.actions.clone()),
            base,
            routes: RwLock::default(),
            handlers: RwLock::default(),
            scan_diagnostics: RwLock::default(),
            shared: Mutex::default(),
            listed: Mutex::default(),
            seq: AtomicU64::new(0),
            memo: Arc::default(),
            known: Mutex::default(),
            bundler,
            manifest,
            bootstrap,
            runtime_path,
            builder,
        };
        let _ = std::fs::remove_dir_all(&session.staging);
        session.rescan();
        Ok(session)
    }

    pub fn root(&self) -> &Path {
        &self.builder.root
    }

    pub fn config(&self) -> &Config {
        &self.builder.config
    }

    pub fn out_dir(&self) -> &Path {
        &self.out
    }

    pub fn pages_dir(&self) -> PathBuf {
        self.builder.pages_dir()
    }

    pub fn public_dir(&self) -> PathBuf {
        self.builder.public_dir()
    }

    /// The runtime's dist directory.
    pub fn runtime_dist(&self) -> &Path {
        &self.base.runtime_dist
    }

    /// The runtime module a URL path (below the base path) names, when it
    /// is one: pages import the runtime's own modules, served as they are.
    pub fn runtime_file(&self, path: &str) -> Option<PathBuf> {
        let rel = path.strip_prefix(&self.runtime_path)?.strip_prefix('/')?;
        if rel
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
            || !rel.ends_with(".js")
        {
            return None;
        }
        Some(self.base.runtime_dist.join(rel))
    }

    /// The base path ("" or "/docs").
    pub fn base_path(&self) -> &str {
        &self.base.base_path
    }

    /// Scans the pages directory again (a page was added or removed).
    pub fn rescan(&self) {
        let scan = crate::routes::scan(&self.base.pages_dir);
        *self.scan_diagnostics.write().expect("scan") = scan.diagnostics;
        *self.handlers.write().expect("handlers") = Arc::new(scan.handlers);
        let mut routes = scan.routes;
        sort_routes(&mut routes);
        *self.routes.write().expect("routes") = Arc::new(routes);
        self.listed.lock().expect("listed").clear();
    }

    /// Avoid a blocking task on ordinary page and asset requests.
    pub fn matches_handler(&self, path: &str) -> bool {
        self.handlers
            .read()
            .expect("handlers")
            .iter()
            .any(|(_, pattern)| {
                pattern == path || (pattern.contains('[') && match_pattern(pattern, path).is_some())
            })
    }

    /// Evaluate the same handlers as a build without publishing stale files
    /// to the dev output. Read module dependencies afresh on each request.
    pub fn static_get(&self, path: &str) -> Result<Option<StaticGet>, String> {
        let handlers = self.handlers.read().expect("handlers").clone();
        let mut response = None;
        for (source, pattern) in handlers.iter() {
            if match_pattern(pattern, path).is_none() {
                continue;
            }
            crate::static_routes::render(
                &self.base,
                self.config(),
                source,
                pattern,
                Some(path),
                |mut entry, body| {
                    if response.is_some()
                        || self.public_dir().join(&entry.file[1..]).exists()
                        || self
                            .routes
                            .read()
                            .expect("routes")
                            .iter()
                            .any(|r| r.kind == PageKind::Page && r.pattern == path)
                    {
                        return Err(format!("{path} conflicts with another build output"));
                    }
                    if !entry.content_type.is_empty() {
                        entry
                            .headers
                            .insert("content-type".into(), entry.content_type);
                    }
                    response = Some(StaticGet {
                        headers: entry.headers,
                        body,
                    });
                    Ok(())
                },
            )?;
        }
        Ok(response)
    }

    /// Forgets what the first build loaded (collections, the docs site,
    /// the build cache): a collection entry changed.
    pub fn reload_shared(&self) {
        *self.shared.lock().expect("shared") = None;
        self.listed.lock().expect("listed").clear();
    }

    /// Whether a route renders per request (`ssr`, `isr`, `streaming`
    /// modes), by the page analysis the build uses: the dev server starts
    /// the sidecar for it at once.
    pub fn any_request_time(&self) -> bool {
        use rayon::prelude::*;
        self.routes()
            .par_iter()
            .any(|r| page_module_info(&r.source).mode != "ssg")
    }

    /// The content collections as loaded now (loads them).
    pub fn content(&self) -> Option<Arc<content::Content>> {
        self.shared().ok()?.content.clone()
    }

    /// The docs plugin's content directory, when the plugin is on.
    pub fn docs_dir(&self) -> Option<PathBuf> {
        docs::DocsOptions::from_config(&self.builder.config)
            .map(|o| self.builder.root.join(&o.content_dir))
    }

    /// Whether the first build's state is loaded.
    pub fn shared_loaded(&self) -> bool {
        self.shared.lock().expect("shared").is_some()
    }

    /// The files whose change reloads collections and the docs site.
    pub fn content_inputs(&self) -> BTreeSet<PathBuf> {
        let Some(s) = self.shared.lock().expect("shared").clone() else {
            return BTreeSet::new();
        };
        let mut out = s.content.as_ref().map(|c| c.inputs()).unwrap_or_default();
        if let Some((site, _)) = &s.docs {
            out.insert(self.builder.root.join(&site.opts.content_dir));
        }
        out
    }

    /// The community plugins' module files and directories (an edit there
    /// loads the plugins again).
    pub fn plugin_paths(&self) -> Vec<PathBuf> {
        self.builder
            .config
            .plugins
            .iter()
            .filter(|p| !p.module.is_empty())
            .filter_map(|p| crate::plugins::resolve_module(&p.module, &self.builder.root).ok())
            .map(|f| match f.parent() {
                // A package's directory, or the plugin file itself.
                Some(d)
                    if d != self.builder.root
                        && f.file_stem().is_some_and(|s| s == "index" || s == "plugin") =>
                {
                    d.to_path_buf()
                }
                _ => f,
            })
            .collect()
    }

    /// The directories of the content collections and the docs plugin
    /// (any file added there reloads them).
    pub fn content_dirs(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = content::collections(&self.builder.config)
            .values()
            .map(|c| self.builder.root.join(&c.dir))
            .collect();
        if let Some(o) = docs::DocsOptions::from_config(&self.builder.config) {
            out.push(self.builder.root.join(&o.content_dir));
        }
        out
    }

    /// The digest of `path` as the builds read it. What a build keeps in
    /// memory is older than the file from when it is saved until the watcher
    /// tells of it.
    pub fn digest_read(&self, path: &Path) -> Option<blake3::Hash> {
        if let Some(s) = self.shared.lock().expect("shared").as_ref() {
            if let Some(t) = s.tiers.lock().expect("tiers").as_ref()
                && let Some(text) = t.cached_file(&path.to_string_lossy())
            {
                return Some(blake3::hash(text.as_bytes()));
            }
            if let Some(d) = s.cache.as_ref().and_then(|c| c.known_digest(path)) {
                return Some(d);
            }
        }
        std::fs::read(path).ok().map(|b| blake3::hash(&b))
    }

    /// Files changed: the build cache reads them again.
    pub fn forget(&self, paths: &[PathBuf]) {
        // A params export can read an imported helper or a content directory.
        self.listed.lock().expect("listed").clear();
        // A stylesheet may hold Tailwind directives (`@theme`, `@utility`).
        if paths
            .iter()
            .any(|p| p.extension().is_some_and(|e| e == "css"))
            && let Some(tw) = &self.base.tailwind
        {
            tw.refresh();
        }
        self.memo.forget_files(paths);
        let shared = self.shared.lock().expect("shared");
        let tiers = shared
            .as_ref()
            .and_then(|s| s.tiers.lock().expect("tiers").clone());
        if self.files_moved(paths) {
            self.memo.forget_bundles();
            self.base.resolver.forget();
            if let Some(t) = &tiers {
                t.invalidate_resolution();
            }
        }
        if let Some(t) = &tiers {
            t.invalidate(paths);
        }
        if let Some(c) = shared.as_ref().and_then(|s| s.cache.as_ref()) {
            c.forget(paths);
        }
    }

    /// Any file may have been added or removed (events were lost).
    pub fn forget_resolution(&self) {
        self.memo.forget_bundles();
        self.base.resolver.forget();
        if let Some(s) = self.shared.lock().expect("shared").as_ref()
            && let Some(t) = s.tiers.lock().expect("tiers").as_ref()
        {
            t.invalidate_resolution();
        }
    }

    /// Whether imports may resolve to other files after changes of these: one
    /// was added or removed, or one says how imports resolve. An edit of a
    /// file builds read is neither, and what an editor wrote beside it and
    /// moved into its place is not either.
    fn files_moved(&self, paths: &[PathBuf]) -> bool {
        self.base.resolver.files_changed();
        let mut known = self.known.lock().expect("known files");
        known.changes += 1;
        let known = &mut known.files;
        let mut moved = false;
        for p in paths {
            let now = std::fs::metadata(p);
            // A file that was gone while a page was built is known too.
            moved |= self.base.resolver.saw_otherwise(p, now.is_ok());
            match now {
                Ok(m) => {
                    let json = p.extension().is_some_and(|e| e == "json");
                    moved |= m.is_dir() || json || known.insert(p.clone());
                }
                Err(_) => {
                    let before = known.len();
                    known.retain(|k| !k.starts_with(p));
                    moved |= known.len() < before;
                }
            }
        }
        moved
    }

    /// Every file changed (a lockfile or the runtime): the build cache reads
    /// them all again.
    pub fn forget_all(&self) {
        self.listed.lock().expect("listed").clear();
        if let Some(tw) = &self.base.tailwind {
            tw.refresh();
        }
        self.memo.forget_bundles();
        self.base.resolver.forget();
        if let Some(s) = self.shared.lock().expect("shared").as_ref() {
            *s.tiers.lock().expect("tiers") = None;
            if let Some(c) = &s.cache {
                c.forget_all();
            }
        }
    }

    /// How often builds reused a bundle or a render of islands.
    pub fn reuse(&self) -> krate_bundler::session::SessionStats {
        self.memo.stats()
    }

    /// Drops the cached compile of a page (a file it read changed while
    /// it built).
    pub fn drop_cached(&self, t: &Target) {
        if let Some(s) = self.shared.lock().expect("shared").as_ref()
            && let Some(c) = &s.cache
        {
            c.drop_page(&t.page.page);
        }
    }

    fn shared(&self) -> Result<Arc<Shared>, Vec<Diagnostic>> {
        let mut slot = self.shared.lock().expect("shared");
        if let Some(s) = slot.as_ref() {
            return Ok(s.clone());
        }
        let b = &self.builder;
        let mut diagnostics = Vec::new();
        let images = Arc::new(crate::images::Images::new(
            &b.root,
            &b.public_dir(),
            &b.config,
        ));
        let imported = krate_bundler::client::AssetIndex::default();
        images.set_imported(imported.clone());
        let highlighter = Arc::new(krate_highlight::Registry::new());
        let md_env = Arc::new(
            markdown::MarkdownEnv::new(
                &b.config,
                &b.root,
                highlighter.clone(),
                Some(images.clone()),
            )
            .with_source_locations(self.base.source_locations),
        );
        let collections = content::collections(&b.config);
        let content = if collections.is_empty() {
            None
        } else {
            let (c, d) = content::Content::load(&b.root, &collections, &md_env);
            diagnostics.extend(d);
            Some(Arc::new(c))
        };
        if let Some(c) = &content {
            b.write_content_types(c).map_err(|f| f.diagnostics)?;
        }
        let provider = content
            .clone()
            .map(|c| Arc::new(content::ContentProvider::new(c)));
        let plugins = match b.plugin_host() {
            Ok(h) => h.map(Arc::new),
            Err(e) => {
                diagnostics.push(Diagnostic::error(e));
                None
            }
        };
        // The page cache cannot replay what per-page plugin hooks do.
        let page_hooks = plugins.as_ref().is_some_and(|h| h.has_page_hooks());
        let cache = (!crate::cache::disabled() && !page_hooks).then(|| {
            let c = crate::cache::DiskCache::open(
                &b.root,
                crate::cache::identity(&b.root, &self.base.runtime_dist, &b.config),
                provider.clone(),
                images.clone(),
                md_env.clone(),
                b.overlays.clone(),
            );
            // Dev pages carry the inspector's markers: their records are
            // never a production build's.
            c.set_page_salt(if self.base.source_locations {
                "dev-inspect-located".into()
            } else {
                "dev-inspect".into()
            });
            Arc::new(c)
        });
        let (docs, docs_routes) = match docs::DocsOptions::from_config(&b.config) {
            Some(opts) => {
                let run = plugins
                    .as_ref()
                    .filter(|h| h.has_markdown_transforms())
                    .map(|h| crate::plugins::PageRun::new(h.clone()));
                let transform = |p: &docs::DocPage, html: String| match &run {
                    Some(r) => r.docs_markdown(&p.source, &p.title, &p.url, html),
                    None => html,
                };
                let (site, generated) = b
                    .docs_site(
                        opts,
                        content.as_deref(),
                        &md_env,
                        &mut diagnostics,
                        run.is_some()
                            .then_some(&transform as docs::HtmlTransform<'_>),
                    )
                    .map_err(|f| f.diagnostics)?;
                if let Some(r) = &run {
                    diagnostics.extend(r.take_diagnostics());
                }
                (Some(site), generated)
            }
            None => (None, Vec::new()),
        };
        // BeforeBuild and GenerateRoutes run when the session loads (and
        // again when it reloads); their files go to the dev output.
        let mut plugin_routes = Vec::new();
        if let Some(h) = &plugins {
            let scanned: Vec<RouteFile> = self.routes.read().expect("routes").as_ref().clone();
            let mut all = scanned.clone();
            all.extend(docs_routes.iter().cloned());
            let known = all.len();
            b.run_build_hooks(h, &scanned, &mut all, &mut diagnostics);
            plugin_routes = all.split_off(known);
            if let Err(f) = crate::write_plugin_files(&self.out, h.take_files()) {
                diagnostics.extend(f.diagnostics);
            }
        }
        let shared = Arc::new(Shared {
            shell: Shell::from_config(&b.config).with_public_dir(b.public_dir()),
            icons: Arc::new(crate::icons::Icons::new(&b.root)),
            tiers: Mutex::default(),
            md_env,
            images,
            imported,
            highlighter,
            content,
            provider,
            cache,
            docs,
            docs_routes,
            plugins,
            plugin_routes,
            diagnostics,
        });
        *slot = Some(shared.clone());
        Ok(shared)
    }

    /// Every route: the pages directory's, then the docs plugin's and the
    /// community plugins' (which load the session on first use).
    pub fn routes(&self) -> Vec<RouteFile> {
        let mut out: Vec<RouteFile> = self.routes.read().expect("routes").as_ref().clone();
        let plugins = self
            .builder
            .config
            .plugins
            .iter()
            .any(|p| !p.module.is_empty());
        if (plugins || docs::DocsOptions::from_config(&self.builder.config).is_some())
            && let Ok(s) = self.shared()
        {
            out.extend(s.docs_routes.iter().cloned());
            out.extend(s.plugin_routes.iter().cloned());
            sort_routes(&mut out);
        }
        out
    }

    /// The page for a URL path (decoded, without the base path).
    pub fn resolve(&self, path: &str) -> Resolution {
        let routes = self.routes();
        let norm = normalize(path);
        for r in routes.iter().filter(|r| r.kind == PageKind::Page) {
            let Some(params) = match_pattern(&r.pattern, &norm) else {
                continue;
            };
            return match self.target(r, &norm, params) {
                Some(t) => Resolution::Page(Box::new(t)),
                None => Resolution::NotFound,
            };
        }
        Resolution::None
    }

    /// The status page (404, 500, ...) closest to a URL path.
    pub fn status_target(&self, code: u16, path: &str) -> Option<Target> {
        let norm = normalize(path);
        let routes = self.routes();
        // Where groups have pages for the same URLs, the page there says
        // which one it is (as in krate-serve's BuiltSite::status_of).
        let grouped = routes.iter().any(|r| r.segment.is_some());
        let owner = routes
            .iter()
            .filter(|r| grouped && r.kind == PageKind::Page)
            .find(|r| match_pattern(&r.pattern, &norm).is_some());
        let rank = |r: &RouteFile| {
            let dir = r.source.parent();
            if !grouped {
                (0, r.pattern.len())
            } else if owner.zip(dir).is_some_and(|(o, d)| o.source.starts_with(d)) {
                (2, r.rel.len())
            } else {
                let grouped = crate::routes::has_group(&r.rel);
                (usize::from(!grouped), r.pattern.len())
            }
        };
        let mut best: Option<&RouteFile> = None;
        for r in routes.iter().filter(|r| r.kind == PageKind::Status(code)) {
            let dir = r.pattern.trim_end_matches('/');
            if status_dir_matches(dir, &norm) && best.is_none_or(|b| rank(b) < rank(r)) {
                best = Some(r);
            }
        }
        let r = best?.clone();
        let info = page_module_info(&r.source);
        let page = PlannedPage {
            page: Page {
                route: crate::route_path(&r.place(), r.kind),
                slug: slug_of(&r.rel, ""),
                source: r.source.clone(),
                layouts: r.layouts.clone(),
                errors: r.errors.clone(),
                html_file: r.html_file(&r.place()),
                props: crate::error_props(r.kind),
                pattern: None,
            },
            rank: 0,
            path: crate::route_path(&r.place(), r.kind),
            mode: info.mode.clone(),
            kind: r.kind,
            lang: info.lang.clone(),
        };
        Some(Target {
            key: page.page.html_file.clone(),
            path: r.pattern.clone(),
            mode: info.mode,
            template: false,
            page,
            unlisted: None,
            route: r,
        })
    }

    fn target(&self, r: &RouteFile, path: &str, params: crate::routes::Params) -> Option<Target> {
        let info = crate::route_module_info(r);
        let dynamic = r.is_dynamic();
        let request_time = info.mode != "ssg";
        let mut unlisted = None;
        if dynamic
            && !request_time
            && let Some(source) = &info.params_source
        {
            let listed = self.listed(r, source);
            if let Some(set) = listed.as_ref()
                && !set.contains(path)
            {
                if info.dynamic_params == Some(false) {
                    return None;
                }
                unlisted = Some(format!(
                    "{} is not listed by generateStaticParams of {}: it renders in dev, but `krate build` does not prerender it",
                    path,
                    self.builder.rel(source)
                ));
            }
        } else if dynamic && info.dynamic_params == Some(false) && info.params_source.is_none() {
            return None;
        }
        // A request-time dynamic route renders every param per request
        // from one build: its template, as `krate build` writes it.
        let template = dynamic && request_time;
        let (page_path, props) = if template {
            let names = crate::site::route_params(&r.pattern);
            let sentinels: serde_json::Map<String, serde_json::Value> = names
                .iter()
                .map(|n| (n.clone(), crate::routes::sentinel(n).into()))
                .collect();
            (
                r.pattern.clone(),
                Some(serde_json::json!({ "params": sentinels }).to_string()),
            )
        } else if dynamic {
            (
                path.to_owned(),
                Some(serde_json::json!({ "params": params }).to_string()),
            )
        } else {
            (r.pattern.clone(), None)
        };
        let page = PlannedPage {
            page: Page {
                route: crate::route_path(&page_path, r.kind),
                slug: slug_of(&r.rel, if dynamic && !template { path } else { "" }),
                source: r.source.clone(),
                layouts: r.layouts.clone(),
                errors: r.errors.clone(),
                html_file: r.html_file(&crate::routes::storable_path(&page_path)),
                props,
                pattern: dynamic.then(|| r.pattern.clone()),
            },
            rank: if template { 2 } else { u8::from(dynamic) },
            path: crate::route_path(&page_path, r.kind),
            mode: info.mode.clone(),
            kind: r.kind,
            lang: info.lang.clone(),
        };
        Some(Target {
            key: page.page.html_file.clone(),
            path: if template {
                r.pattern.clone()
            } else {
                path.to_owned()
            },
            route: r.clone(),
            mode: info.mode,
            template,
            page,
            unlisted,
        })
    }

    /// The URL paths `generateStaticParams` lists for a route, evaluated
    /// once per session (and again after its inputs change).
    fn listed(&self, r: &RouteFile, source: &Path) -> Arc<Listed> {
        if let Some(l) = self.listed.lock().expect("listed").get(&r.source) {
            return l.clone();
        }
        let mut app = self.base.clone();
        app.actions = self.actions();
        if let Ok(s) = self.shared() {
            app.module_source = Some(self.builder.module_source(&s.md_env));
            app.hosts = s
                .provider
                .clone()
                .map(|p| p as Arc<dyn krate_bundler::HostProvider>);
        }
        let listed = crate::static_params::evaluate(&app, source)
            .ok()
            .map(|sets| {
                sets.iter()
                    .filter_map(|p| crate::routes::fill_pattern(&r.pattern, p).ok())
                    .collect()
            });
        let listed = Arc::new(listed);
        self.listed
            .lock()
            .expect("listed")
            .insert(r.source.clone(), listed.clone());
        listed
    }

    /// Every page `krate build` would build (`krate dev --eager`, the
    /// idle warm-up, the sitemap and Pagefind).
    pub fn all_targets(&self) -> Vec<Target> {
        use rayon::prelude::*;
        // Each route parses its page module: in parallel, in route order.
        let per_route: Vec<Vec<Target>> = self
            .routes()
            .par_iter()
            .map(|r| self.route_targets(r))
            .collect();
        let mut out: Vec<Target> = per_route.into_iter().flatten().collect();
        let mut seen = BTreeSet::new();
        out.retain(|t| seen.insert(t.key.clone()));
        out
    }

    /// The targets of one route (`all_targets`).
    fn route_targets(&self, r: &RouteFile) -> Vec<Target> {
        let mut out = Vec::new();
        {
            let r = r.clone();
            match r.kind {
                PageKind::Status(code) => {
                    if let Some(t) = self.status_target(code, &r.pattern)
                        && t.route.source == r.source
                    {
                        out.push(t);
                    }
                }
                PageKind::Page if !r.is_dynamic() => {
                    if let Some(t) = self.target(&r, &r.pattern, Default::default()) {
                        out.push(t);
                    }
                }
                PageKind::Page => {
                    let info = crate::route_module_info(&r);
                    if info.mode != "ssg" {
                        let params = crate::routes::page_params(&r.pattern, &r.pattern);
                        if let Some(t) = self.target(&r, &r.pattern, params) {
                            out.push(t);
                        }
                        return out;
                    }
                    if let Some(source) = &info.params_source
                        && let Some(paths) = self.listed(&r, source).as_ref()
                    {
                        for p in paths {
                            let params = crate::routes::page_params(&r.pattern, p);
                            if let Some(t) = self.target(&r, p, params) {
                                out.push(t);
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// Builds one page.
    pub fn build(&self, t: &Target) -> Result<Built, Failed> {
        self.build_set(std::slice::from_ref(t))
            .pop()
            .expect("one result per target")
    }

    /// Builds pages in one bundler run (`--eager`): their client code is
    /// split into chunks across pages, as `krate build` does.
    pub fn build_set(&self, targets: &[Target]) -> Vec<Result<Built, Failed>> {
        self.build_set_in(targets, false)
    }

    /// `build_set`, writing straight into the output directory when
    /// `direct` (`--eager` builds before the server listens, so no reader
    /// can see a half-written file).
    pub fn build_set_in(&self, targets: &[Target], direct: bool) -> Vec<Result<Built, Failed>> {
        let mut results = self.build_targets(targets, direct);
        if self.base.source_locations {
            // The marks moved the columns of the lines they are on.
            for r in &mut results {
                let list = match r {
                    Ok(b) => &mut b.warnings,
                    Err(f) => &mut f.diagnostics,
                };
                krate_frontend::jsxsrc::unmark_diagnostics(self.root(), list);
            }
        }
        results
    }

    fn build_targets(&self, targets: &[Target], direct: bool) -> Vec<Result<Built, Failed>> {
        let t0 = Instant::now();
        let fail_all = |diagnostics: Vec<Diagnostic>| -> Vec<Result<Built, Failed>> {
            targets
                .iter()
                .map(|t| {
                    Err(Failed {
                        inputs: failure_inputs(t, &diagnostics, self.root()),
                        diagnostics: diagnostics.clone(),
                    })
                })
                .collect()
        };
        let shared = match self.shared() {
            Ok(s) => s,
            Err(d) => return fail_all(d),
        };
        let load_errors: Vec<Diagnostic> = shared
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .cloned()
            .collect();
        if !load_errors.is_empty() {
            return fail_all(load_errors);
        }
        let changes = self.known.lock().expect("known files").changes;
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        let staging = if direct {
            self.out.clone()
        } else {
            self.staging.join(format!("{}-{n}", std::process::id()))
        };
        if !direct {
            let _ = std::fs::remove_dir_all(&staging);
        }
        let recorder = Arc::new(Recorder {
            inner: shared.cache.clone(),
            inputs: Mutex::default(),
        });
        let plugin_run = shared
            .plugins
            .clone()
            .map(|h| Arc::new(crate::plugins::PageRun::new(h)));
        let hooks = Arc::new(Hooks {
            shell: shared.shell.clone(),
            pages: targets
                .iter()
                .map(|t| (t.page.page.html_file.clone(), Arc::new(t.page.clone())))
                .collect(),
            images: shared.images.clone(),
            icons: shared.icons.clone(),
            cache: shared.cache.clone(),
            highlighter: shared.highlighter.clone(),
            deferred: None,
            heads: Mutex::default(),
            body_end: targets
                .iter()
                .map(|t| (t.key.clone(), self.client_tag(t)))
                .collect(),
            plugins: plugin_run.clone(),
        });
        let mut app = self.base.clone();
        app.out_dir = staging.clone();
        app.pages = Some(targets.iter().map(|t| t.page.page.clone()).collect());
        app.hooks = Some(hooks.clone());
        app.cache = Some(recorder.clone() as Arc<dyn BuildCache>);
        app.asset_index = Some(shared.imported.clone());
        app.module_source = Some(self.builder.module_source(&shared.md_env));
        app.hosts = shared
            .provider
            .clone()
            .map(|p| p as Arc<dyn krate_bundler::HostProvider>);
        app.code_css = self
            .builder
            .config
            .markdown
            .code_highlight
            .then(|| shared.md_env.theme_css());
        app.manifest = self.manifest.clone();
        app.session = Some(self.memo.clone());
        // Plugins look at the files of a build in its directory.
        app.published = (!direct && shared.plugins.is_none()).then(|| self.out.clone());
        let tiers = {
            // Keep the registry and its cached proxies together across refresh_actions.
            let actions = self.actions.read().expect("actions");
            app.actions = actions.clone();
            let mut slot = shared.tiers.lock().expect("tiers");
            slot.get_or_insert_with(|| {
                let action_rt = app
                    .runtime_dist
                    .join("actions.js")
                    .to_string_lossy()
                    .replace('\\', "/");
                Arc::new(
                    krate_bundler::tiers::TierAnalyzer::new(
                        app.resolver.clone(),
                        app.react_islands.clone(),
                    )
                    .with_sources(app.module_source.clone())
                    .with_actions(app.actions.clone(), action_rt)
                    .with_source_locations(app.located_root()),
                )
            })
            .clone()
        };
        app.tiers = Some(tiers);
        app.server_routes = Default::default();
        let output = build_app(&app, &self.bundler);
        // KRATE_DEV_TIMINGS=1: the bundler's stages of every build.
        if std::env::var_os("KRATE_DEV_TIMINGS").is_some()
            && let Ok(o) = &output
        {
            krate_diag::errln!("  timings {:?} total {:?}", o.timings, t0.elapsed());
        }
        let output = match output {
            Ok(o) => o,
            Err(d) => {
                if !direct {
                    let _ = std::fs::remove_dir_all(&staging);
                }
                return fail_all(d);
            }
        };
        let mut extra_errors = Vec::new();
        // The plugins' page hook failures, injected stylesheets and files,
        // then AfterBuild over the pages of this build.
        if let (Some(h), Some(run)) = (&shared.plugins, &plugin_run) {
            extra_errors.extend(run.take_diagnostics());
            let mut files = h.take_files();
            files.extend(
                run.stylesheets()
                    .into_iter()
                    .map(|(p, c)| (p, c.into_bytes())),
            );
            if h.has("AfterBuild") {
                let mut ctx = crate::plugins::BuildResultCtx {
                    root: self.builder.root.to_string_lossy().into_owned(),
                    out_dir: self.out.to_string_lossy().into_owned(),
                    pages: run.results(),
                    css: crate::site_css(&staging),
                    dev_mode: true,
                };
                if let Err(e) = h.after_build(&mut ctx) {
                    extra_errors.push(Diagnostic::error(format!("AfterBuild: {e}")));
                }
                files.extend(h.take_files());
            }
            if let Err(f) = crate::write_plugin_files(&staging, files) {
                extra_errors.extend(f.diagnostics);
            }
        }
        if let Err(e) = shared.images.write_new_variants(&staging) {
            extra_errors.push(Diagnostic::error(format!("writing image variants: {e}")));
        }
        for (url, src) in shared.md_env.assets() {
            let dest = self.out.join(url.trim_start_matches('/'));
            if dest.is_file() {
                continue;
            }
            match std::fs::read(&src) {
                Ok(bytes) => {
                    if let Err(e) = crate::precompress::write_atomic(&dest, &bytes) {
                        extra_errors.push(Diagnostic::error(format!("writing {url}: {e}")));
                    }
                }
                Err(e) => extra_errors.push(Diagnostic::error(format!(
                    "reading {}: {e}",
                    self.builder.rel(&src)
                ))),
            }
        }
        let heads = hooks.heads.lock().expect("heads").clone();
        let built: BTreeMap<&str, &krate_bundler::BuiltPage> = output
            .pages
            .iter()
            .map(|p| (p.html_file.as_str(), p))
            .collect();
        // Documents carry the dev client already (the document hook).
        let tp = Instant::now();
        if !direct {
            if let Err(e) = publish(&staging, &self.out, &BTreeMap::new()) {
                extra_errors.push(Diagnostic::error(format!("publishing the page: {e}")));
            }
            let _ = std::fs::remove_dir_all(&staging);
        }
        if std::env::var_os("KRATE_DEV_TIMINGS").is_some() {
            krate_diag::errln!("  publish {:?}", tp.elapsed());
        }
        let inputs = recorder.inputs.lock().expect("inputs").clone();
        let mut shared_inputs: BTreeSet<PathBuf> = BTreeSet::new();
        for f in output
            .client
            .watch_files
            .iter()
            .chain(output.islands.iter().flat_map(|o| &o.watch_files))
        {
            if !krate_frontend::resolve::in_node_modules(f) && Path::new(f).is_absolute() {
                shared_inputs.insert(PathBuf::from(f));
            }
        }
        let elapsed = t0.elapsed();
        let warnings: Vec<Diagnostic> = output
            .diagnostics
            .iter()
            .chain(&shared.diagnostics)
            .filter(|d| d.severity != Severity::Error)
            .cloned()
            .collect();
        let errors: Vec<Diagnostic> = output
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .cloned()
            .chain(extra_errors)
            .collect();
        let results: Vec<Result<Built, Failed>> = targets
            .iter()
            .map(|t| {
                let Some(b) = built.get(t.key.as_str()) else {
                    let own: Vec<Diagnostic> = errors
                        .iter()
                        .filter(|d| targets.len() == 1 || diag_belongs(d, t, &inputs))
                        .cloned()
                        .collect();
                    let diagnostics = if own.is_empty() {
                        vec![Diagnostic::error(format!(
                            "{} failed to build",
                            self.builder.rel(&t.route.source)
                        ))]
                    } else {
                        own
                    };
                    return Err(Failed {
                        inputs: failure_inputs(t, &diagnostics, self.root()),
                        diagnostics,
                    });
                };
                let mut page_inputs: BTreeSet<PathBuf> = inputs
                    .get(&t.key)
                    .into_iter()
                    .flatten()
                    .map(PathBuf::from)
                    .collect();
                page_inputs.insert(t.route.source.clone());
                page_inputs.extend(t.route.layouts.iter().cloned());
                if targets.len() == 1 {
                    page_inputs.extend(shared_inputs.iter().cloned());
                }
                let server_bundle = output
                    .server_bundles
                    .iter()
                    .find(|s| s.route == t.page.page.route)
                    .map(|s| {
                        page_inputs.extend(s.watch_files.iter().map(PathBuf::from));
                        s.file.clone()
                    });
                let mode = if t.mode == "ssg" && b.streaming {
                    "streaming".to_owned()
                } else if t.mode == "ssg" && b.dynamic {
                    "ssr".to_owned()
                } else {
                    t.mode.clone()
                };
                let mut bytes = file_len(&self.out.join(&t.key));
                if let Some(s) = &server_bundle {
                    bytes += file_len(&self.out.join(s));
                }
                let mut warnings = warnings.clone();
                if let Some(w) = &t.unlisted {
                    warnings.push(
                        Diagnostic::error(w.clone())
                            .with_severity(Severity::Warning)
                            .with_span(t.route.source.to_string_lossy(), 0, 0),
                    );
                }
                let content = shared.provider.as_ref().map(|p| {
                    let mut reads = p.reads(&t.key);
                    reads.extend(&p.reads(&format!("params:{}", t.route.source.display())));
                    PageContent {
                        digest: p.content.digest(&reads),
                        reads,
                        wide: !b.scripts.is_empty()
                            && page_inputs.iter().any(|f| imports_content(f)),
                    }
                });
                Ok(Built {
                    key: t.key.clone(),
                    path: t.path.clone(),
                    pattern: t.route.pattern.clone(),
                    source: self.builder.rel(&t.route.source),
                    revalidate: if t.mode == "isr" {
                        page_module_info(&t.route.source).revalidate.max(0) as u64
                    } else {
                        0
                    },
                    mode,
                    kind: t.route.kind,
                    template: t.template,
                    html_file: t.key.clone(),
                    server_bundle,
                    inputs: page_inputs,
                    warnings,
                    head: heads.get(&t.key).cloned().unwrap_or_default(),
                    bytes: bytes + t.key.len(),
                    elapsed,
                    content,
                    scripts: b.scripts.clone(),
                    island_scripts: b.island_scripts.clone(),
                    island_ids: b.island_ids.clone(),
                    stylesheets: b.stylesheets.clone(),
                })
            })
            .collect();
        drop(built);
        drop(output);
        let mut known = self.known.lock().expect("known files");
        if known.changes == changes {
            let read = results.iter().filter_map(|r| r.as_ref().ok());
            known
                .files
                .extend(read.flat_map(|b| b.inputs.iter().cloned()));
        }
        drop(known);
        trim_when_idle();
        results
    }

    /// The dev client tags a document gets before `</body>`.
    fn client_tag(&self, t: &Target) -> String {
        let mut cfg = self.bootstrap.clone();
        // The stream names the page it shows: the server rebuilds the
        // pages open in a tab right away.
        let key: String = t
            .key
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"/._-".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect();
        cfg["sse"] = format!("/__krate/hotreload?page={key}").into();
        if self.builder.overlays.is_some() {
            cfg["frames"] = format!("/__krate/hmr?page={key}").into();
        }
        cfg["page"] = serde_json::json!({
            "route": t.route.pattern,
            "source": self.builder.rel(&t.route.source),
            "mode": t.mode,
        });
        dev_client_tags(&cfg, self.base_path())
    }

    /// The dev client tags for a page the server writes itself (the
    /// error page of a page that failed).
    pub fn bootstrap_tags(&self) -> String {
        dev_client_tags(&self.bootstrap, self.base_path())
    }

    /// The API routes and middleware, bundled into the output.
    pub fn build_server_routes(&self) -> Result<ServerRoutes, Vec<Diagnostic>> {
        let mut app = self.base.clone();
        app.actions = self.actions();
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        let staging = self.staging.join(format!("{}-api-{n}", std::process::id()));
        app.out_dir = staging.clone();
        if let Ok(s) = self.shared() {
            app.module_source = Some(self.builder.module_source(&s.md_env));
            app.hosts = s
                .provider
                .clone()
                .map(|p| p as Arc<dyn krate_bundler::HostProvider>);
            app.cache = s.cache.clone().map(|c| c as Arc<dyn BuildCache>);
        }
        let built = krate_bundler::build_server_routes(&app, &self.bundler);
        let result = built.and_then(|b| {
            publish(&staging, &self.out, &BTreeMap::new())
                .map_err(|e| vec![Diagnostic::error(format!("publishing the API routes: {e}"))])?;
            Ok(ServerRoutes {
                api: b.api,
                max_duration: b.max_duration,
                middleware: b.middleware,
                inputs: b
                    .watch_files
                    .iter()
                    .filter(|f| !krate_frontend::resolve::in_node_modules(f))
                    .map(PathBuf::from)
                    .chain(app.server_routes.api.iter().map(|(_, f)| f.clone()))
                    .chain(app.server_routes.middleware.iter().cloned())
                    .collect(),
            })
        });
        let _ = std::fs::remove_dir_all(&staging);
        result
    }

    /// The API route sources and the middleware (what `krate build` would
    /// bundle).
    pub fn server_sources(&self) -> krate_bundler::server::ServerRoutes {
        self.base.server_routes.clone()
    }

    /// Whether the project has server actions (bundled with the API routes).
    pub fn has_actions(&self) -> bool {
        self.actions().is_some()
    }

    /// The server actions as discovered last.
    pub fn actions(&self) -> Option<Arc<krate_bundler::actions::ActionRegistry>> {
        self.actions.read().expect("actions").clone()
    }

    /// Whether a changed file may add, change or remove server actions:
    /// it has a `"use server"` directive now, or held actions before.
    pub fn touches_actions(&self, p: &Path) -> bool {
        fn has_directive(p: &Path, depth: usize) -> bool {
            if p.is_dir() {
                // A new directory is reported without its files.
                return depth < 8
                    && std::fs::read_dir(p)
                        .is_ok_and(|rd| rd.flatten().any(|e| has_directive(&e.path(), depth + 1)));
            }
            krate_bundler::actions::is_action_source(p)
                && std::fs::read_to_string(p).is_ok_and(|t| t.contains("use server"))
        }
        let known = self.actions().is_some_and(|r| {
            let s = p.to_string_lossy();
            r.has(&s) || r.has_under(&s)
        });
        known || has_directive(p, 0)
    }

    /// Discovers the server actions again (a file gained or lost them, or
    /// an action module changed). Returns whether the set of actions
    /// changed; an inline action that cannot be hoisted is an error.
    pub fn refresh_actions(&self) -> Result<bool, Vec<Diagnostic>> {
        let found = krate_bundler::actions::discover(&self.builder.root, &self.out)
            .map_err(|e| vec![Diagnostic::error(e)])?;
        let reg = (!found.is_empty())
            .then(|| krate_bundler::actions::ActionRegistry::new(&found, &self.base.base_path));
        if let Some(r) = &reg
            && !r.errors().is_empty()
        {
            return Err(r.errors().to_vec());
        }
        let ids = |r: &Option<Arc<krate_bundler::actions::ActionRegistry>>| {
            r.as_ref().map(|r| r.ids()).unwrap_or_default()
        };
        let reg = reg.map(Arc::new);
        let shared = self.shared.lock().expect("shared");
        let mut cur = self.actions.write().expect("actions");
        let changed = ids(&cur) != ids(&reg);
        *cur = reg;
        if changed && let Some(s) = shared.as_ref() {
            *s.tiers.lock().expect("tiers") = None;
        }
        Ok(changed)
    }

    /// Writes the site files a URL names (sitemap, robots.txt, feeds,
    /// llms.txt, the docs data and search) into the output. `built` are
    /// the heads of the pages built so far (their noindex); the others
    /// count as indexable. Pagefind is [`DevSession::pagefind`].
    pub fn write_site_files(
        &self,
        heads: &BTreeMap<String, String>,
    ) -> Result<Vec<Diagnostic>, Vec<Diagnostic>> {
        let shared = self.shared()?;
        let mut diagnostics = Vec::new();
        let mut markdown = Vec::new();
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        let staging = self
            .staging
            .join(format!("{}-site-{n}", std::process::id()));
        let b = &self.builder;
        let public = crate::public::list_public(&b.public_dir());
        let result = (|| -> Result<(), crate::BuildFailure> {
            if let Some((site, search_js)) = &shared.docs {
                let write = |rel: &str, text: &str| -> Result<(), crate::BuildFailure> {
                    crate::precompress::write_atomic(&staging.join(rel), text.as_bytes())
                        .map_err(|e| vec![Diagnostic::error(format!("writing {rel}: {e}"))].into())
                };
                write("docs/data/sidebar.json", &site.sidebar_json())?;
                if let Some((js, url)) = search_js {
                    let name = url.rsplit('/').next().unwrap_or("search.js");
                    write(&format!("docs/search/{name}"), js)?;
                    write("docs/search/search.css", docs::DocsSite::search_css())?;
                }
                markdown = b.write_page_markdown(&staging, site, &public)?;
            }
            b.write_feeds(
                &staging,
                shared.docs.as_ref().map(|d| &d.0),
                shared.content.as_deref(),
                &shared.md_env,
                &mut diagnostics,
            )?;
            b.write_llms(
                &staging,
                shared.docs.as_ref().map(|d| &d.0),
                shared.content.as_deref(),
                &shared.md_env,
            )?;
            let routes: Vec<crate::BuiltRoute> = self
                .all_targets()
                .iter()
                .map(|t| crate::BuiltRoute {
                    path: t.page.path.clone(),
                    html_file: t.key.clone(),
                    source: b.rel(&t.route.source),
                    mode: t.mode.clone(),
                    kind: t.route.kind,
                    template: t.template,
                    pattern: None,
                })
                .collect();
            // robots.ts, sitemap.ts, manifest.ts and image files. Those of
            // dynamic pages need the build's param sets.
            if !crate::metaroutes::find(&self.base.pages_dir).is_empty() {
                let meta = b.metadata_routes(&[], &self.base);
                diagnostics.extend(meta.diagnostics);
                crate::write_plugin_files(&staging, meta.files)?;
            }
            b.write_site_files(
                &staging,
                &routes,
                heads,
                &public,
                shared.content.as_deref(),
                &mut diagnostics,
            )?;
            Ok(())
        })();
        let published = result.map_err(|f| f.diagnostics).and_then(|()| {
            publish(&staging, &self.out, &BTreeMap::new())
                .map_err(|e| vec![Diagnostic::error(format!("publishing the site files: {e}"))])
        });
        let _ = std::fs::remove_dir_all(&staging);
        if published.is_ok() {
            // Of pages that are gone, drafts now, or written no more.
            markdown.extend(public);
            remove_page_markdown(&self.out, "docs", &markdown);
        }
        published.map(|()| diagnostics)
    }

    pub fn wants_search(&self) -> bool {
        crate::search::engine(&self.builder.config).is_some()
    }

    pub fn pagefind(&self, routes: &[(String, String)]) -> Result<HashSet<PathBuf>, String> {
        let shared = self
            .shared()
            .map_err(|_| "could not load search configuration")?;
        let cfg = &self.builder.config;
        let files = crate::search::publish(
            cfg,
            shared.docs.as_ref().map(|d| &d.0),
            &self.out,
            routes
                .iter()
                .map(|(url, file)| (url.as_str(), file.as_str())),
        )?;
        let mut written = HashSet::from([self.out.join("docs/data/search-index.json")]);
        if crate::search::engine(cfg) == Some("pagefind") {
            match crate::pagefind::publish(&self.out, files) {
                Ok(paths) => written.extend(paths),
                Err(e) => krate_diag::errln!("search: {e}. Falling back to JSON."),
            }
        }
        Ok(written)
    }

    /// The pages directory's and the project's paths relative to the root.
    pub fn rel(&self, p: &Path) -> String {
        self.builder.rel(p)
    }
}

/// The API routes and middleware the dev server bundled.
#[derive(Clone, Debug, Default)]
pub struct ServerRoutes {
    /// `(route, bundle relative to the output)`.
    pub api: Vec<(String, String)>,
    /// API routes' `maxDuration` in seconds.
    pub max_duration: std::collections::BTreeMap<String, i64>,
    pub middleware: Option<String>,
    pub inputs: BTreeSet<PathBuf>,
}

/// A version of the runtime's dist (its feature manifest and every
/// module's size and mtime), so its modules can be cached for good.
fn runtime_version(dist: &Path) -> String {
    let mut h = blake3::Hasher::new();
    h.update(&std::fs::read(dist.join("krate-features.json")).unwrap_or_default());
    let mut files: Vec<(String, u64, u128)> = std::fs::read_dir(dist)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            let name = e.file_name().to_string_lossy().into_owned();
            name.ends_with(".js").then(|| {
                let t = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos());
                (name, m.len(), t)
            })
        })
        .collect();
    files.sort();
    for (n, l, t) in files {
        h.update(format!("{n}:{l}:{t}\n").as_bytes());
    }
    h.finalize().to_hex()[..12].to_owned()
}

/// The dev client's bootstrap and script.
fn dev_client_tags(cfg: &serde_json::Value, base_path: &str) -> String {
    // `</` cannot end the inline script early.
    let json = cfg.to_string().replace("</", "<\\/");
    format!(
        "<script>window.__KRATE_DEV__={json};</script>\n<script src=\"{base_path}/chunks/krate-dev.js\"></script>\n"
    )
}

/// The page's own diagnostics among a shared run's errors.
fn diag_belongs(d: &Diagnostic, t: &Target, inputs: &HashMap<String, BTreeSet<String>>) -> bool {
    if d.file.is_empty() {
        return true;
    }
    let file = Path::new(&d.file);
    file == t.route.source
        || t.route.layouts.iter().any(|l| l == file)
        || inputs
            .get(&t.key)
            .is_some_and(|i| i.contains(&file.to_string_lossy().into_owned()))
}

fn failure_inputs(t: &Target, diagnostics: &[Diagnostic], root: &Path) -> BTreeSet<PathBuf> {
    let mut out: BTreeSet<PathBuf> = std::iter::once(t.route.source.clone())
        .chain(t.route.layouts.iter().cloned())
        .collect();
    for d in diagnostics {
        if !d.file.is_empty() {
            let p = Path::new(&d.file);
            out.insert(if p.is_absolute() {
                p.to_path_buf()
            } else {
                root.join(p)
            });
        }
    }
    out
}

fn file_len(p: &Path) -> usize {
    std::fs::metadata(p).map_or(0, |m| m.len() as usize)
}

/// Moves every file staged under `from` to the same path under `to`. A
/// rename replaces a file in one step, so a reader sees the old or the new
/// file, never part of one. Documents named in `docs` get the dev client
/// before `</body>`.
fn publish(from: &Path, to: &Path, docs: &BTreeMap<String, String>) -> std::io::Result<()> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return Ok(());
        };
        for e in rd {
            let e = e?;
            if e.file_type()?.is_dir() {
                walk(&e.path(), out)?;
            } else {
                out.push(e.path());
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(from, &mut files)?;
    let move_file = |f: &PathBuf| -> std::io::Result<()> {
        let rel = f.strip_prefix(from).expect("staged file");
        let rel_s = rel.to_string_lossy().replace('\\', "/");
        let dest = to.join(rel);
        if let Some(d) = dest.parent() {
            std::fs::create_dir_all(d)?;
        }
        if let Some(tags) = docs.get(&rel_s) {
            let html = std::fs::read_to_string(f)?;
            let html = match html.rfind("</body>") {
                Some(i) => format!("{}{tags}{}", &html[..i], &html[i..]),
                None => format!("{html}{tags}"),
            };
            std::fs::write(f, html)?;
        }
        rename_retrying(f, &dest)
    };
    // The few files of one page take less time than waking the pool.
    if files.len() <= 8 {
        return files.iter().try_for_each(move_file);
    }
    use rayon::prelude::*;
    files.par_iter().try_for_each(move_file)
}

/// Removes the `index.md` files below `rel` that are not in `keep`.
fn remove_page_markdown(out: &Path, rel: &str, keep: &[String]) {
    for e in std::fs::read_dir(out.join(rel))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = e.file_name();
        let path = format!("{rel}/{}", name.to_string_lossy());
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            remove_page_markdown(out, &path, keep);
        } else if name == "index.md" && !keep.contains(&path) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

fn rename_retrying(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        let mut delay = std::time::Duration::from_millis(20);
        for _ in 0..5 {
            match std::fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                    std::thread::sleep(delay);
                    delay *= 2;
                }
                Err(e) => return Err(e),
            }
        }
    }
    std::fs::rename(from, to)
}

/// A path with one leading slash and none at the end ("/" stays).
pub fn normalize(path: &str) -> String {
    let t = path.trim_matches('/');
    if t.is_empty() {
        "/".into()
    } else {
        format!("/{t}")
    }
}

/// Routes in matching order: more specific first (static segments before
/// params before catch-alls, segment by segment). The end of a pattern
/// ranks first, so `/docs` comes before `/docs/[[...rest]]`.
fn sort_routes(routes: &mut [RouteFile]) {
    routes.sort_by_cached_key(|r| {
        (
            krate_config::route_order::pattern_rank(&r.pattern),
            r.pattern.clone(),
        )
    });
}

/// The params of a URL path when it matches a route pattern.
pub fn match_pattern(pattern: &str, path: &str) -> Option<crate::routes::Params> {
    let segs: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    for (i, seg) in segs.iter().enumerate() {
        match segment_param(seg) {
            None => {
                if parts.get(i) != Some(seg) {
                    return None;
                }
            }
            Some((_, SegmentKind::One)) => {
                parts.get(i)?;
            }
            Some((_, SegmentKind::CatchAll)) => {
                return (parts.len() > i).then(|| crate::routes::page_params(pattern, path));
            }
            Some((_, SegmentKind::OptionalCatchAll)) => {
                return Some(crate::routes::page_params(pattern, path));
            }
        }
    }
    (parts.len() == segs.len()).then(|| crate::routes::page_params(pattern, path))
}

/// Reports whether a status-page directory pattern (e.g. `""`, `"/templates"`,
/// `"/showcase/[id]"`) covers `path` (e.g. `"/showcase/x"`).
fn status_dir_matches(dir: &str, path: &str) -> bool {
    let dir = dir.trim_matches('/');
    if dir.is_empty() {
        return true;
    }
    let d_segs: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    let p_segs: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    if p_segs.len() < d_segs.len() {
        return false;
    }
    for (d, p) in d_segs.iter().zip(p_segs.iter()) {
        if d.starts_with("[...") && d.ends_with(']') {
            return true;
        }
        if d.starts_with('[') && d.ends_with(']') {
            continue;
        }
        if d != p {
            return false;
        }
    }
    true
}

/// A bundle name for a page: its source and, for a param page, its path.
fn slug_of(rel: &str, path: &str) -> String {
    let base = format!("{rel}-{path}");
    let clean: String = base
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let mut clean = clean.trim_matches('-').to_owned();
    while clean.contains("--") {
        clean = clean.replace("--", "-");
    }
    if clean.is_empty() {
        "index".into()
    } else {
        clean
    }
}

/// The build cache as one build sees it, recording what each page read.
#[derive(Debug)]
struct Recorder {
    inner: Option<Arc<crate::cache::DiskCache>>,
    inputs: Mutex<HashMap<String, BTreeSet<String>>>,
}

impl Recorder {
    fn record<'a>(&self, page: &Page, inputs: impl IntoIterator<Item = &'a String>) {
        self.inputs
            .lock()
            .expect("inputs")
            .entry(page.html_file.clone())
            .or_default()
            .extend(inputs.into_iter().cloned());
    }
}

impl BuildCache for Recorder {
    fn page(&self, page: &Page) -> Option<CompiledPage> {
        let c = self.inner.as_ref()?.page(page)?;
        self.record(page, &c.inputs);
        Some(c)
    }

    fn store_page(&self, page: &Page, compiled: &CompiledPage, inputs: &BTreeSet<String>) {
        self.record(page, inputs);
        if let Some(c) = &self.inner {
            c.store_page(page, compiled, inputs);
        }
    }

    fn module(&self, path: &str, source: &str) -> Option<CachedModule> {
        self.inner.as_ref()?.module(path, source)
    }

    fn store_module(&self, path: &str, source: &str, module: &CachedModule) {
        if let Some(c) = &self.inner {
            c.store_module(path, source, module);
        }
    }

    fn bundle(&self, name: &str, request: &str) -> Option<krate_bundler::BundleOutput> {
        self.inner.as_ref()?.bundle(name, request)
    }

    fn store_bundle(&self, name: &str, request: &str, output: &krate_bundler::BundleOutput) {
        if let Some(c) = &self.inner {
            c.store_bundle(name, request, output);
        }
    }
}

/// Has the allocator give freed memory back once no page was built for a
/// moment. It takes tens of milliseconds, which an edit should not wait for.
fn trim_when_idle() {
    const IDLE: Duration = Duration::from_secs(2);
    /// Pages built one after another are not idle, and keep no more than
    /// this long of memory.
    const LATEST: Duration = Duration::from_secs(30);
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if LAST.lock().expect("trim").replace(Instant::now()).is_some() {
        // A thread waits already.
        return;
    }
    let wait = || {
        let start = Instant::now();
        loop {
            std::thread::sleep(IDLE);
            let mut last = LAST.lock().expect("trim");
            if last.is_none_or(|t| t.elapsed() >= IDLE) || start.elapsed() >= LATEST {
                *last = None;
                break;
            }
        }
        trim_allocator();
    };
    let thread = std::thread::Builder::new().name("krate-dev-trim".into());
    if thread.spawn(wait).is_err() {
        *LAST.lock().expect("trim") = None;
    }
}

/// Returns freed glibc heap pages across thread arenas back to the OS, so
/// long-running lazy dev sessions do not grow monotonically.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[allow(unsafe_code)]
fn trim_allocator() {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    unsafe {
        malloc_trim(0);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn trim_allocator() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_match_like_the_server() {
        assert!(match_pattern("/", "/").is_some());
        assert!(match_pattern("/a", "/b").is_none());
        let p = match_pattern("/blog/[slug]", "/blog/x").unwrap();
        assert_eq!(p["slug"], "x");
        assert!(match_pattern("/blog/[slug]", "/blog/x/y").is_none());
        assert!(match_pattern("/docs/[...rest]", "/docs").is_none());
        assert_eq!(
            match_pattern("/docs/[...rest]", "/docs/a/b").unwrap()["rest"],
            "a/b"
        );
        assert!(match_pattern("/shop/[[...rest]]", "/shop").is_some());
        assert_eq!(normalize("/a/b/"), "/a/b");
        assert_eq!(normalize(""), "/");
    }

    #[test]
    fn static_routes_sort_first() {
        let r = |p: &str| RouteFile {
            source: PathBuf::from(p),
            rel: p.into(),
            kind: PageKind::Page,
            pattern: p.into(),
            layouts: Vec::new(),
            errors: Vec::new(),
            segment: None,
        };
        let mut v = vec![
            r("/blog/[slug]"),
            r("/[[...rest]]"),
            r("/[...all]"),
            r("/blog/new"),
            r("/"),
        ];
        sort_routes(&mut v);
        let order: Vec<&str> = v.iter().map(|r| r.pattern.as_str()).collect();
        assert_eq!(
            order,
            [
                "/",
                "/blog/new",
                "/blog/[slug]",
                "/[...all]",
                "/[[...rest]]"
            ]
        );
    }

    #[test]
    fn publish_moves_files_and_adds_the_client() {
        let t = tempfile::tempdir().unwrap();
        let from = t.path().join("stage");
        let to = t.path().join("out");
        std::fs::create_dir_all(from.join("a")).unwrap();
        std::fs::write(
            from.join("a/index.html"),
            "<html><body><p>x</p></body></html>",
        )
        .unwrap();
        std::fs::write(from.join("x.js"), "1").unwrap();
        let docs = BTreeMap::from([("a/index.html".to_owned(), "<script></script>".to_owned())]);
        publish(&from, &to, &docs).unwrap();
        assert_eq!(
            std::fs::read_to_string(to.join("a/index.html")).unwrap(),
            "<html><body><p>x</p><script></script></body></html>"
        );
        assert_eq!(std::fs::read_to_string(to.join("x.js")).unwrap(), "1");
    }
}
