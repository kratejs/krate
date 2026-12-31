//! The static build: routes, pages, assets and site files, published as
//! one generation.
//!
//! ```text
//! routes       the pages directory: pages, layouts, dynamic routes with
//!              their generateStaticParams, status pages (404, 500, ...)
//! compile      krate-bundler: pages on rayon with per-page arenas,
//!              islands, the client bundle, server bundles; built-in tags
//!              (<Image>, <Icon>) and the document come from this crate's
//!              hooks, called on the page workers
//! public       public/ copied as is
//! images       variants of every <Image> source, encoded in parallel and
//!              cached by content
//! site files   sitemap.xml, robots.txt, route types, krate-env.d.ts
//! manifest     .krate/manifest.json: routes, files, modes
//! precompress  .br and .gz siblings, cached by content
//! publish      the staged output checked and swapped in
//! ```
//!
//! Concurrency: shared state is `Send + Sync` (the hooks, the image and
//! icon caches), every collection is ordered by route, and content hashes
//! name what may vary, so the output is the same for every thread count
//! and every run. Nothing is global: two builds in one process share
//! nothing.

pub mod cache;
pub mod cargo;
pub mod changes;
pub mod check;
pub mod content;
mod deferred;
pub mod deploy;
pub mod dev;
pub mod docs;
pub mod document;
pub mod filament;
pub mod goapi;
pub mod icons;
pub mod images;
mod island_resolver;
pub mod markdown;
pub mod metaroutes;
pub mod net;
pub mod ogimage;
pub mod overlay;
mod packs;
pub mod page_markdown;
pub mod pagefind;
pub mod plugins;
pub mod precompress;
pub mod public;
pub mod routes;
pub mod rustapi;
pub mod scriptc;
pub mod scriptcapi;
mod search;
pub mod site;
mod static_params;
mod static_routes;
mod stream;
pub mod summary;
pub mod toolrun;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use krate_bundler::{AppConfig, AppOutput, Document, Page, PageHooks, RolldownBundler};
use krate_config::Config;
use krate_diag::{Diagnostic, Severity};

use crate::document::{PageInfo, Shell};
use crate::island_resolver::build_app;
use crate::routes::{PageKind, RouteFile};

/// How to build.
#[derive(Clone, Debug, Default)]
pub struct BuildOptions {
    /// Publish the pages that built when others failed (the build still
    /// reports failure).
    pub keep_going: bool,
    /// Replace an output directory that a Krate build did not write
    /// (its dotfiles are kept).
    pub replace_out_dir: bool,
    /// Threads of the bundler's pool; None for `KRATE_BUNDLER_THREADS` or
    /// the available parallelism.
    pub bundler_threads: Option<usize>,
    /// Leave out the quality gates of `checks` (`krate check` runs them
    /// itself over the published output).
    pub skip_checks: bool,
    /// Match the standalone Go CLI on invalid collections. Live builds
    /// keep serving the previous generation.
    pub clear_invalid_content: bool,
    /// Measure compressed HTML for the CLI summary while writing it, on
    /// sites of at most this many pages.
    pub measure_html: usize,
    /// Returns freed heap memory to the OS. Called between stages, where
    /// a large build has just dropped much of what it held.
    pub trim_heap: Option<fn()>,
}

/// The quality gates a build ran (`checks` in the config).
#[derive(Clone, Debug, Default)]
pub struct ChecksRun {
    pub findings: Vec<check::Finding>,
    pub pages: usize,
    pub failing: bool,
}

/// A built page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltRoute {
    /// The URL path, without the base path ("/", "/about/").
    pub path: String,
    pub html_file: String,
    /// The source, relative to the project root.
    pub source: String,
    /// "ssg", "ssr", "isr" or "streaming".
    pub mode: String,
    pub kind: PageKind,
    /// The fallback template of a dynamic route.
    pub template: bool,
    /// The pattern of the dynamic route that listed this page.
    pub pattern: Option<String>,
}

impl BuiltRoute {
    /// The directory of a status page, with the route groups that tell it from
    /// another group's. The reserved suffix is needed only for the internal
    /// route identifying its server bundle.
    pub fn status_dir(&self) -> Option<&str> {
        let PageKind::Status(code) = self.kind else {
            return None;
        };
        Some(
            self.path
                .strip_suffix(&format!("__{code}/"))
                .unwrap_or(&self.path),
        )
    }
}

/// What a build did.
#[derive(Debug, Default)]
pub struct BuildReport {
    /// Summary sizes measured while the HTML was still in memory.
    pub html_gzip: std::collections::HashMap<String, usize>,
    /// The quality gates, when `checks` is configured.
    pub checks: Option<ChecksRun>,
    pub routes: Vec<BuiltRoute>,
    /// GET handlers actually emitted as files, separate from HTML pages.
    pub static_routes: Vec<String>,
    pub app: AppOutput,
    pub diagnostics: Vec<Diagnostic>,
    pub images: images::Report,
    pub precompress: Option<precompress::Report>,
    pub timings: Vec<(&'static str, Duration)>,
    /// Pages left out because they failed (with `keep_going`).
    pub failed: usize,
    /// Error diagnostics (with `keep_going`; without it any error fails
    /// the build). A build with errors exits 1 even when it published.
    pub errors: usize,
    /// What the build cache served, when it was on.
    pub cache: Option<cache::Stats>,
    /// The output's change report (`.krate/changes.json`).
    pub changes: Option<(usize, usize, usize)>,
}

impl BuildReport {
    /// Whether the build met every error-free condition.
    pub fn succeeded(&self) -> bool {
        self.failed == 0 && self.errors == 0
    }
}

fn error_count(diagnostics: &[Diagnostic]) -> usize {
    diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .count()
}

/// A failed build: nothing was published.
#[derive(Debug)]
pub struct BuildFailure {
    pub diagnostics: Vec<Diagnostic>,
    /// What the quality gates found, when the build got to them.
    pub checks: Option<ChecksRun>,
}

impl From<Vec<Diagnostic>> for BuildFailure {
    fn from(diagnostics: Vec<Diagnostic>) -> Self {
        BuildFailure {
            diagnostics,
            checks: None,
        }
    }
}

pub struct Builder {
    pub config: Config,
    /// The project root.
    pub root: PathBuf,
    /// The root before links were resolved.
    given_root: PathBuf,
    pub dev_mode: bool,
    /// The `--mode` the .env files are selected by (KRATE_ENV); the
    /// environment's KRATE_ENV or NODE_ENV, or the build's mode, when None.
    pub env_mode: Option<String>,
    /// Also print what plugins log for debugging (`KRATE_VERBOSE` does too).
    pub verbose: bool,
    /// The build is for a host that runs no code of the site.
    pub static_host: bool,
    /// Set for the UI of a desktop app: what stands in for files with host
    /// code.
    pub overlays: Option<Arc<overlay::Overlays>>,
}

impl Builder {
    /// A builder for the project in the current directory.
    pub fn new(config: Config) -> Self {
        Self::for_project(std::env::current_dir().unwrap_or_default(), config)
    }

    pub fn for_project(root: impl Into<PathBuf>, config: Config) -> Self {
        let given = krate_diag::paths::native(root);
        let root = krate_diag::paths::canonicalize(&given).unwrap_or_else(|_| given.clone());
        Self {
            config,
            root,
            given_root: given,
            dev_mode: false,
            env_mode: None,
            verbose: false,
            static_host: false,
            overlays: None,
        }
    }

    /// A configured path. The config's absolute paths start with the root as
    /// it was given: through a link, or a Windows short name.
    fn abs(&self, p: &str) -> PathBuf {
        let p = krate_diag::paths::native(p);
        match p.strip_prefix(&self.given_root) {
            Ok(rel) if rel.as_os_str().is_empty() => self.root.clone(),
            Ok(rel) => self.root.join(rel),
            // An absolute path replaces the root.
            Err(_) => self.root.join(p),
        }
    }

    pub fn pages_dir(&self) -> PathBuf {
        if self.config.pages_dir.is_empty() {
            self.abs("src/pages")
        } else {
            self.abs(&self.config.pages_dir)
        }
    }

    pub fn out_dir(&self) -> PathBuf {
        if self.config.out_dir.is_empty() {
            self.root.join("dist")
        } else {
            self.abs(&self.config.out_dir)
        }
    }

    pub fn public_dir(&self) -> PathBuf {
        if self.config.public_dir.is_empty() {
            self.root.join("public")
        } else {
            self.abs(&self.config.public_dir)
        }
    }

    /// The sources that are not read from their files as they are.
    pub(crate) fn module_source(
        &self,
        markdown: &Arc<markdown::MarkdownEnv>,
    ) -> Arc<dyn krate_bundler::ModuleSource> {
        let inner = Arc::new(markdown::MarkdownModules(markdown.clone()));
        match self.overlays.clone() {
            Some(overlays) => Arc::new(overlay::Overlaid { overlays, inner }),
            None => inner,
        }
    }

    /// The project's build lock (`.krate/build.lock`), held while a build
    /// runs.
    pub fn lock_path(&self) -> PathBuf {
        self.root.join(".krate/build.lock")
    }

    /// Waits for and takes the project's build lock.
    fn lock(&self) -> Result<std::fs::File, BuildFailure> {
        let path = self.lock_path();
        let fail = |e: std::io::Error| -> BuildFailure {
            vec![Diagnostic::error(format!(
                "cannot lock {}: {e}",
                path.display()
            ))]
            .into()
        };
        std::fs::create_dir_all(path.parent().unwrap_or(&self.root)).map_err(fail)?;
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(fail)?;
        f.lock().map_err(fail)?;
        Ok(f)
    }

    /// Where the build may publish: never over the project, its sources,
    /// pages or public files.
    pub fn publish_options(&self, opts: &BuildOptions) -> krate_bundler::publish::PublishOptions {
        krate_bundler::publish::PublishOptions {
            protected: vec![
                self.root.clone(),
                self.root.join("src"),
                self.pages_dir(),
                self.public_dir(),
            ],
            not_inside: vec![self.pages_dir(), self.public_dir()],
            replace_unmarked: opts.replace_out_dir,
            keep: Vec::new(),
            base_path: site::base_url_path(&self.config),
        }
    }

    /// The bundler stage's configuration for this project.
    pub fn app_config(&self) -> Result<AppConfig, Vec<Diagnostic>> {
        let runtime_dist = runtime_dist(&self.root).ok_or_else(|| {
            vec![
                Diagnostic::error("@krate/runtime is not installed or not built")
                    .with_code("KR1004")
                    .with_hint(
                        "run your package manager's install; add @krate/runtime to package.json if it is not there",
                    ),
            ]
        })?;
        let mut cfg = AppConfig::for_project(&self.root, runtime_dist);
        cfg.pages_dir = self.pages_dir();
        cfg.out_dir = self.out_dir();
        cfg.minify = self.config.minify;
        cfg.minify_server = self.config.should_minify_js()
            && deploy::server::SERVER_TARGETS.contains(&self.config.deploy.target.as_str());
        cfg.spa = self.config.spa.unwrap_or(true);
        cfg.native = self.overlays.is_some();
        cfg.static_host = self.static_host
            || cfg.native
            || self.config.output == "static"
            || self.config.deploy.target == "gh-pages";
        cfg.react_islands = self.config.react.islands.clone();
        cfg.compat = krate_css::signals::StyleMode::parse(&self.config.compat.mode_or_default());
        cfg.ua_documents =
            self.config.compat.user_agent && cfg.compat == krate_css::signals::StyleMode::Hybrid;
        cfg.resolver = krate_frontend::Resolver::from_config(&self.config);
        cfg.fonts = (&self.config.fonts).into();
        cfg.base_path = site::base_url_path(&self.config);
        cfg.public_dir = Some(self.public_dir());
        cfg.server_routes = self.server_routes();
        let here = krate_config::model::is_embedded_runtime;
        cfg.embedded = krate_bundler::embedded::Embedded {
            api: here(&self.config.ssr.api_runtime),
            middleware: here(&self.config.ssr.middleware_runtime),
            pages: here(&self.config.ssr.ssr_runtime),
        };
        cfg.server_external_packages = self.config.server_external_packages.clone();
        cfg.url_rules = cfg.server_routes.middleware.is_some()
            || (self.config.redirects.iter().map(|r| (&r.has, &r.missing)))
                .chain(self.config.rewrites.iter().map(|r| (&r.has, &r.missing)))
                .any(|(has, missing)| !has.is_empty() || !missing.is_empty());
        cfg.scenes = Some(Arc::new(filament::matc()));
        cfg.auth_config = self.config.auth.runtime_json();
        (cfg.env_defines, cfg.script_env) = self.env_defines(&cfg.base_path);
        let actions = krate_bundler::actions::discover(&self.root, &cfg.out_dir)
            .map_err(|e| vec![Diagnostic::error(e)])?;
        if !actions.is_empty() {
            let reg = krate_bundler::actions::ActionRegistry::new(&actions, &cfg.base_path);
            if !reg.errors().is_empty() {
                return Err(reg.errors().to_vec());
            }
            cfg.actions = Some(Arc::new(reg));
        }
        let tw = &self.config.tailwind;
        // Importing Tailwind turns it on unless the config says otherwise.
        let enabled = tw.enabled
            || (!tw.enabled_set && krate_css::project_uses_tailwind(&self.root, &cfg.out_dir));
        cfg.tailwind = Some(Arc::new(krate_css::TailwindProject::new(
            &self.root.to_string_lossy(),
            enabled,
            krate_css::TailwindOptions {
                scan_dirs: tw.scan_dirs.clone(),
                content_overrides: tw.content.clone(),
                preflight: tw.preflight,
                preflight_set: tw.preflight_set,
                strict: tw.strict,
                dark_mode: tw.dark_mode.clone(),
                execute_config: tw.execute_config,
                ..Default::default()
            },
        )));
        cfg.css_import_roots = self
            .config
            .css_import_roots
            .iter()
            .map(|r| self.root.join(r))
            .collect();
        Ok(cfg)
    }

    /// Go's `publicEnvDefines`: the build constants and the public
    /// variables of the project's .env files and the shell.
    /// Also returns the `process.env` of build-time scripts (Go's
    /// `scriptEnv`).
    fn env_defines(
        &self,
        base_path: &str,
    ) -> (
        krate_bundler::defines::Defines,
        std::collections::BTreeMap<String, String>,
    ) {
        let mut env = krate_config::Environ::from_process();
        if let Some(mode) = self.env_mode.as_deref().filter(|m| !m.is_empty()) {
            env.set_shell("KRATE_ENV", mode);
        }
        if !self.config.env_dir.is_empty() {
            env.dir = Some(self.config.env_dir.clone());
        }
        let mode = env.mode(if self.dev_mode {
            "development"
        } else {
            "production"
        });
        // A file that cannot be read was reported when the config loaded.
        let files = env
            .load(&self.root.to_string_lossy(), &mode)
            .unwrap_or_default();
        let defines = krate_bundler::defines::public_env(
            self.dev_mode,
            base_path,
            &self.config.public_env_prefixes(),
            &files,
            &env.shell,
        );
        (defines, env.merge(&files))
    }

    /// Go's envNotExposedHint: the KR8310 hint for the variable a client
    /// read names, given the public prefixes and what is set (`env`, the
    /// shell over the project's .env files).
    fn env_not_exposed_hint(
        &self,
        d: &Diagnostic,
        env: &std::collections::BTreeMap<String, String>,
    ) -> String {
        let name = d.env_name.as_str();
        if name.is_empty() {
            return d.hint.clone();
        }
        let prefixes = self.config.public_env_prefixes();
        let is_set = |n: &str| env.contains_key(n) || std::env::var_os(n).is_some();
        let cmd = if self.dev_mode {
            "krate dev"
        } else {
            "krate build"
        };
        let mut known = prefixes.clone();
        for p in ["KRATE_PUBLIC_", "NEXT_PUBLIC_"] {
            if !known.iter().any(|k| k == p) {
                known.push(p.to_owned());
            }
        }
        for p in &prefixes {
            let Some(rest) = name.strip_prefix(p.as_str()) else {
                continue;
            };
            for q in known.iter().filter(|q| *q != p) {
                let twin = format!("{q}{rest}");
                if !is_set(&twin) {
                    continue;
                }
                if prefixes.contains(q) {
                    return format!(
                        "{twin} is set but the code reads {name}. Read {twin} instead, or define {name}"
                    );
                }
                return format!(
                    "{twin} is set but the code reads {name}. Rename one of them, or add \"{q}\" to envPrefix in krate.config.ts"
                );
            }
            return format!(
                "{name} is not set when {cmd} runs. {}",
                self.env_files_hint()
            );
        }
        if let Some(q) = known
            .iter()
            .find(|q| name.starts_with(q.as_str()) && !prefixes.contains(q))
        {
            return format!(
                "{q} is not a public prefix in this project; add \"{q}\" to envPrefix in krate.config.ts, or rename the variable to KRATE_PUBLIC_{}",
                &name[q.len()..]
            );
        }
        let mut hint = d.hint.clone();
        if let Some(twin) = prefixes
            .iter()
            .map(|q| format!("{q}{name}"))
            .find(|t| is_set(t))
        {
            hint.push_str(&format!(" ({twin} is set: use that name)"));
        }
        hint
    }

    /// Where the .env values are read from (Go's envFilesHint).
    fn env_files_hint(&self) -> String {
        let shown = if self.config.env_dir.is_empty() {
            ".".to_owned()
        } else {
            let dir = Path::new(&self.config.env_dir);
            let abs = if dir.is_absolute() {
                dir.to_path_buf()
            } else {
                self.root.join(dir)
            };
            abs.strip_prefix(&self.root)
                .map(|r| r.to_string_lossy().replace('\\', "/"))
                .ok()
                .filter(|r| !r.is_empty())
                .unwrap_or_else(|| ".".into())
        };
        let mode = if self.dev_mode {
            "development"
        } else {
            "production"
        };
        let prefix = if shown == "." {
            String::new()
        } else {
            format!("{shown}/")
        };
        format!(
            "Define it in {prefix}.env (Krate loads .env, .env.{mode}, .env.local, .env.{mode}.local from {shown}) or export it in the build environment"
        )
    }

    /// API routes under `src/api` (files starting with `_` and `.d.ts`
    /// files are not routes) and `middleware.ts` at the root or in `src`.
    pub fn server_routes(&self) -> krate_bundler::server::ServerRoutes {
        let mut out = krate_bundler::server::ServerRoutes::default();
        let api_dir = self.abs("src/api");
        let mut files = Vec::new();
        collect_api_routes(&api_dir, &mut files);
        files.sort();
        for f in files {
            let Ok(rel) = f.strip_prefix(&api_dir) else {
                continue;
            };
            let rel = rel.with_extension("");
            let mut segs: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            if segs.last().is_some_and(|l| l == "index") {
                segs.pop();
            }
            let route = if segs.is_empty() {
                "/api".to_owned()
            } else {
                format!("/api/{}", segs.join("/"))
            };
            out.api.push((route, f));
        }
        out.middleware = [
            "middleware.ts",
            "src/middleware.ts",
            "middleware.js",
            "src/middleware.js",
        ]
        .iter()
        .map(|p| self.root.join(p))
        .find(|p| p.is_file());
        out
    }

    /// The Go route files, by route (`/api/users/{id}`) and source, with
    /// the methods they define.
    fn go_routes(&self) -> Vec<(String, PathBuf, Vec<String>)> {
        let Some(dir) = goapi::api_dir(&self.root, &self.config) else {
            return Vec::new();
        };
        goapi::scan_files(&dir)
            .into_iter()
            .filter_map(|f| {
                let methods = goapi::route_methods(&std::fs::read_to_string(&f).ok()?);
                let route = goapi::route_path(f.strip_prefix(&dir).unwrap_or(&f));
                (!methods.is_empty()).then_some((route, f, methods))
            })
            .collect()
    }

    /// The Rust API routes (`src/api/*.rs`), checked against those of the
    /// other languages. None without any.
    pub fn rust_api_plan(&self) -> Result<Option<rustapi::Plan>, Vec<Diagnostic>> {
        let mut others = self.server_routes().api;
        others.extend(self.go_routes().into_iter().map(|(r, f, _)| (r, f)));
        rustapi::plan(&self.root, &others)
    }

    /// The API routes of every language, by route (`krate inspect`).
    pub fn api_routes(&self) -> Vec<ApiRoute> {
        let js = self
            .server_routes()
            .api
            .into_iter()
            .map(|(route, f)| ApiRoute {
                route,
                source: self.rel(&f),
                language: "js",
                methods: Vec::new(),
            });
        let go = self
            .go_routes()
            .into_iter()
            .map(|(route, f, methods)| ApiRoute {
                route: route.replace('{', "[").replace('}', "]"),
                source: self.rel(&f),
                language: "go",
                methods: methods.into_iter().filter(|m| m != "Handler").collect(),
            });
        let rust = self.rust_api_plan().ok().flatten();
        let rust = rust
            .iter()
            .flat_map(rustapi::Plan::entries)
            .map(|e| ApiRoute {
                route: e.pattern,
                source: e.file,
                language: "rust",
                methods: e.methods.into_iter().filter(|m| !m.is_empty()).collect(),
            });
        let mut out: Vec<ApiRoute> = js.chain(go).chain(rust).collect();
        out.sort_by(|a, b| (&a.route, a.language).cmp(&(&b.route, b.language)));
        out
    }

    /// Compiles the Rust API routes for `krate start`; the compiler's
    /// warnings.
    fn build_rust_api(&self) -> Result<Vec<Diagnostic>, Vec<Diagnostic>> {
        use rustapi::{CompileError, Profile};
        let Some(plan) = self.rust_api_plan()? else {
            rustapi::remove_output(&self.root, Profile::Release);
            return Ok(Vec::new());
        };
        let doing = krate_diag::progress::phase("Rust API routes", None);
        let first = rustapi::is_first_build(&self.root, Profile::Release);
        let _crates = first.then(|| doing.item("compiling their crates (later builds reuse them)"));
        if first && !krate_diag::progress::shown() {
            krate_diag::errln!(
                "  > compiling the Rust API routes and their crates (later builds reuse them)"
            );
        }
        match rustapi::compile(&plan, Profile::Release, None) {
            Ok(b) => {
                krate_diag::errln!(
                    "  > Rust API host {} route(s) -> {}",
                    b.routes,
                    self.rel(&b.binary)
                );
                Ok(b.warnings)
            }
            Err(CompileError::Failed(d)) => Err(d),
            Err(CompileError::Cancelled) => Err(vec![Diagnostic::error("the build was stopped")]),
        }
    }

    /// Compiles API routes with scriptc when `ssr.apiRuntime` says so; the
    /// warnings about those that stay on Node.
    fn build_scriptc_api(&self) -> Result<Vec<Diagnostic>, Vec<Diagnostic>> {
        let ssr = &self.config.ssr;
        if self.dev_mode || !ssr.api_runtime.eq_ignore_ascii_case("scriptc") {
            if !self.dev_mode {
                scriptcapi::remove_output(&self.root);
            }
            return Ok(Vec::new());
        }
        let _doing = krate_diag::progress::phase("API routes with scriptc", None);
        let built = scriptcapi::build(&scriptcapi::Options {
            root: &self.root,
            routes: &self.server_routes().api,
            strict: ssr.scriptc_strict,
            resolver: &krate_frontend::Resolver::from_config(&self.config).import_resolver(),
            scriptc: None,
        })?;
        if let Some(p) = &built.program {
            krate_diag::errln!(
                "  > scriptc API host {} route(s) -> {}",
                built.routes,
                self.rel(p)
            );
        }
        Ok(built.warnings)
    }

    /// The bundler stage alone (Stage 6 behaviour): pages in `pages_dir`,
    /// minimal documents.
    pub fn build_app(&self) -> Result<AppOutput, Vec<Diagnostic>> {
        build_app(&self.app_config()?, &RolldownBundler)
    }

    /// Builds the site into the output directory. On failure the previous
    /// output is retained unless clear_invalid_content is requested.
    pub fn build(&self, opts: &BuildOptions) -> Result<BuildReport, BuildFailure> {
        // Builds of one project share its caches (precompressed and image
        // variants, island renders): they run one at a time, so a cache
        // prune never removes what a concurrent build just wrote.
        let _project = self.lock()?;
        let mut timings = Vec::new();
        let t = Instant::now();
        let mut diagnostics = Vec::new();
        let mut app = self.app_config()?;
        let pages_dir = app.pages_dir.clone();
        let scan = routes::scan(&pages_dir);
        diagnostics.extend(scan.diagnostics.iter().cloned());
        let plugin_host = match self.plugin_host() {
            Ok(h) => h.map(Arc::new),
            Err(e) => {
                diagnostics.push(Diagnostic::error(e));
                None
            }
        };
        let plugin_run = plugin_host
            .clone()
            .map(|h| Arc::new(plugins::PageRun::new(h)));

        let doing = krate_diag::progress::phase("content", None);
        // Markdown, code highlighting and content collections.
        let images = Arc::new(images::Images::new(
            &self.root,
            &self.public_dir(),
            &self.config,
        ));
        let imported = krate_bundler::client::AssetIndex::default();
        images.set_imported(imported.clone());
        app.asset_index = Some(imported);
        let highlighter = Arc::new(krate_highlight::Registry::new());
        let md_env = Arc::new(markdown::MarkdownEnv::new(
            &self.config,
            &self.root,
            highlighter.clone(),
            Some(images.clone()),
        ));
        for name in &md_env.unknown_themes {
            diagnostics.push(
                Diagnostic::error(format!("markdown.codeTheme {name:?} is not a known theme"))
                    .with_severity(Severity::Warning)
                    .with_hint(
                        "use a chroma theme name such as github, github-dark, dracula or nord",
                    ),
            );
        }
        let collections = content::collections(&self.config);
        let mut invalid_content = false;
        let content = if collections.is_empty() {
            None
        } else {
            let (c, d) = content::Content::load(&self.root, &collections, &md_env);
            invalid_content = error_count(&d) > 0;
            diagnostics.extend(d);
            Some(Arc::new(c))
        };
        if let Some(c) = &content {
            self.write_content_types(c)?;
        }
        let provider = content
            .clone()
            .map(|c| Arc::new(content::ContentProvider::new(c)));
        app.module_source = Some(self.module_source(&md_env));
        app.hosts = provider
            .clone()
            .map(|p| p as Arc<dyn krate_bundler::HostProvider>);
        app.code_css = self
            .config
            .markdown
            .code_highlight
            .then(|| md_env.theme_css());
        // The page cache cannot replay what per-page plugin hooks do.
        let page_hooks = plugin_host.as_ref().is_some_and(|h| h.has_page_hooks());
        // Opt-in for sites whose full set of compiled page bodies would
        // exceed available memory. All batches share one staging transaction.
        let batch_size = std::env::var("KRATE_STATIC_BATCH_SIZE")
            .ok()
            .map(|v| {
                v.parse::<std::num::NonZeroUsize>()
                    .map(|n| n.get())
                    .map_err(|_| {
                        vec![Diagnostic::error(
                            "KRATE_STATIC_BATCH_SIZE must be a positive integer",
                        )]
                    })
            })
            .transpose()?;
        let build_cache = (batch_size.is_none() && !cache::disabled() && !page_hooks).then(|| {
            Arc::new(cache::DiskCache::open(
                &self.root,
                cache::identity(&self.root, &app.runtime_dist, &self.config),
                provider.clone(),
                images.clone(),
                md_env.clone(),
                self.overlays.clone(),
            ))
        });
        app.cache = build_cache
            .clone()
            .map(|c| c as Arc<dyn krate_bundler::BuildCache>);
        // The docs plugin's pages, generated as page modules.
        let mut route_files = scan.routes.clone();
        let docs_site = match docs::DocsOptions::from_config(&self.config) {
            Some(opts) => {
                let run = plugin_run
                    .as_ref()
                    .filter(|r| r.host.has_markdown_transforms());
                let transform = |p: &docs::DocPage, html: String| match run {
                    Some(r) => r.docs_markdown(&p.source, &p.title, &p.url, html),
                    None => html,
                };
                let (site, generated) = self.docs_site(
                    opts,
                    content.as_deref(),
                    &md_env,
                    &mut diagnostics,
                    run.is_some()
                        .then_some(&transform as docs::HtmlTransform<'_>),
                )?;
                route_files.extend(generated);
                Some(site)
            }
            None => None,
        };
        if let Some(h) = &plugin_host {
            let _doing = krate_diag::progress::phase("plugins", None);
            self.run_build_hooks(h, &scan.routes, &mut route_files, &mut diagnostics);
        }
        drop(doing);
        timings.push(("content", t.elapsed()));
        // Go API routes: the Go host is compiled before the pages, as in Go.
        let t = Instant::now();
        match goapi::build(&self.root, &self.config) {
            Ok(Some(b)) => krate_diag::errln!(
                "  > Go host {} route(s) -> {}",
                b.routes,
                self.rel(&b.binary)
            ),
            Ok(None) => {}
            Err(d) => return Err(d.into()),
        }
        timings.push(("go host", t.elapsed()));
        let t = Instant::now();
        diagnostics.extend(self.build_rust_api()?);
        timings.push(("rust api host", t.elapsed()));
        diagnostics.extend(self.build_scriptc_api()?);
        let t = Instant::now();
        diagnostics.extend(unsupported_config(&self.config, &self.root));
        if self.config.sourcemap {
            diagnostics.push(
                Diagnostic::error(
                    "sourcemap: true is not supported by krate-rs yet; no source maps were written",
                )
                .with_severity(Severity::Warning),
            );
        }
        if images::Options::avif_unavailable(&self.config) {
            diagnostics.push(
                Diagnostic::error(
                    "images.formats asks for AVIF, but this build of Krate has no AVIF encoder; AVIF variants were left out",
                )
                .with_severity(Severity::Warning)
                .with_hint("use a build with the avif feature (the default)"),
            );
        }
        let planned = self.plan_pages(&route_files, &app, &mut diagnostics);
        if planned.is_empty() {
            diagnostics.push(
                Diagnostic::error(format!("no pages in {}", self.rel(&pages_dir)))
                    .with_code("KR1007")
                    .with_hint("create src/pages/index.tsx, or set pagesDir in krate.config.ts to the folder that has your pages"),
            );
            return Err(diagnostics.into());
        }
        timings.push(("routes", t.elapsed()));
        if !opts.keep_going && error_count(&diagnostics) > 0 {
            if invalid_content
                && opts.clear_invalid_content
                && !self.dev_mode
                && let Err(errors) = krate_bundler::publish::Generation::clear_owned(
                    &app.out_dir,
                    &self.publish_options(opts),
                )
            {
                diagnostics.extend(errors);
            }
            return Err(diagnostics.into());
        }

        let generation =
            krate_bundler::publish::Generation::begin(&app.out_dir, &self.publish_options(opts))?;
        let staging = generation.dir().to_path_buf();

        let doing = krate_diag::progress::phase("public files", None);
        // public/ first: build output of the same name wins.
        let t = Instant::now();
        let (public_files, skipped) = public::copy_public(&self.public_dir(), &staging)
            .map_err(|e| vec![Diagnostic::error(format!("copying public/: {e}"))])?;
        for s in skipped {
            diagnostics.push(
                Diagnostic::error(format!(
                    "{} links outside the public directory and was not copied",
                    self.rel(&s)
                ))
                .with_severity(Severity::Warning),
            );
        }
        if let Some(h) = &plugin_host {
            write_plugin_files(&staging, h.take_files())?;
        }
        timings.push(("public", t.elapsed()));
        drop(doing);

        let icons = Arc::new(icons::Icons::new(&self.root));
        // Metadata routes, before the pages: their heads take the images.
        let t = Instant::now();
        let doing = krate_diag::progress::phase("metadata routes", None);
        let meta = self.metadata_routes(&planned, &app);
        drop(doing);
        diagnostics.extend(meta.diagnostics);
        write_plugin_files(&staging, meta.files)?;
        if app.static_host
            && let Some(c) = &build_cache
        {
            c.set_page_salt("static host".into());
        }
        if !meta.meta.by_dir.is_empty() {
            if let Some(c) = &build_cache {
                let files = serde_json::to_string(&meta.meta.by_dir).unwrap_or_default();
                c.set_page_salt(format!("{} {files}", app.static_host));
            }
            app.meta_files = Some(Arc::new(meta.meta));
        }
        timings.push(("metadata-routes", t.elapsed()));
        if let Some(run) = plugin_run.as_ref().filter(|r| r.host.has("AfterParse")) {
            let t = Instant::now();
            after_parse(run, &planned, &mut app);
            timings.push(("after-parse", t.elapsed()));
        }
        app.out_dir = staging.clone();
        app.publish = false;
        let t = Instant::now();
        let fixed;
        let adaptive;
        let bundler: &dyn krate_bundler::Bundler =
            if let Some(exact) = explicit_bundler_threads(opts.bundler_threads) {
                fixed = RolldownBundler::with_threads(exact);
                &fixed
            } else {
                adaptive = RolldownBundler::with_adaptive_threads(default_bundler_threads(None));
                &adaptive
            };
        let size = batch_size.unwrap_or(planned.len());
        let batched = size < planned.len();
        let measure_html = planned.len() <= opts.measure_html;
        if batched
            && (page_hooks
                || opts.keep_going
                || planned.iter().any(|p| p.mode != "ssg" || p.rank == 2))
        {
            return Err(vec![Diagnostic::error("static batching requires static pages without page plugins, fallback templates or keep-going")].into());
        }
        // Only defer pages when no consumer needs the staged HTML earlier.
        let eligible = batched
            && plugin_host.is_none()
            && docs_site.is_none()
            && public_files.is_empty()
            && self.config.checks.0.is_none()
            && !self.dev_mode;
        let workers = static_threads("KRATE_BUILD_THREADS", size.min(planned.len()));
        let disk = if eligible
            && planned.len() >= 4096
            && workers >= 4
            && rayon::current_thread_index().is_none()
            && std::env::var_os("KRATE_PRECOMPRESS_THREADS").is_none()
        {
            workers.div_ceil(3).clamp(2, 4)
        } else {
            0
        };
        let mut queue = deferred::Queue::default();
        if disk > 0 {
            let compress = &self.config.compress;
            queue.pipeline = Some(
                stream::Pipeline::new(
                    &staging,
                    disk,
                    [
                        compress.brotli.unwrap_or(true),
                        compress.gzip.unwrap_or(true),
                    ],
                    measure_html,
                )
                .map_err(|e| vec![Diagnostic::error(format!("starting page writers: {e}"))])?,
            );
        }
        let deferred = eligible.then(|| Arc::new(queue));
        let mut heads = BTreeMap::new();
        let mut result: Option<AppOutput> = None;
        let count = planned.len();
        let mut routes = Vec::with_capacity(count);
        // The page pool and disk writers share the static worker budget.
        let pool = if rayon::current_thread_index().is_none() {
            let jobs = size.min(count);
            let threads = if batched {
                workers - disk
            } else {
                default_build_threads(jobs)
            };
            Some(
                rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .thread_name(|i| format!("krate-page-{i}"))
                    .build()
                    .map_err(|e| vec![Diagnostic::error(format!("creating page workers: {e}"))])?,
            )
        } else {
            None
        };
        let mut remaining = planned.into_iter();
        while remaining.len() > 0 {
            let batch: Vec<_> = remaining.by_ref().take(size).map(Arc::new).collect();
            let hooks = Arc::new(Hooks {
                shell: Shell::from_config(&self.config).with_public_dir(self.public_dir()),
                pages: batch
                    .iter()
                    .map(|p| (p.page.html_file.clone(), p.clone()))
                    .collect(),
                images: images.clone(),
                icons: icons.clone(),
                cache: build_cache.clone(),
                highlighter: highlighter.clone(),
                deferred: deferred.clone(),
                heads: Mutex::default(),
                body_end: BTreeMap::new(),
                plugins: plugin_run.clone(),
            });
            app.pages = Some(batch.iter().map(|p| p.page.clone()).collect());
            app.hooks = Some(hooks.clone());
            let build = || build_app(&app, bundler);
            let mut part = match &pool {
                Some(pool) => pool.install(build),
                None => build(),
            }?;
            app.pages = None;
            app.hooks = None;
            // A client or server bundle needs a whole-program linking pass.
            // Never publish separate partial bundles over each other.
            if batched
                && (!part.client.files.is_empty()
                    || part.islands.is_some()
                    || !part.server_bundles.is_empty()
                    || !part.server_routes.api.is_empty()
                    || part.server_routes.middleware.is_some()
                    || part.pages.iter().any(|p| p.streaming || p.dynamic))
            {
                return Err(vec![Diagnostic::error("static batching requires script-free pages without islands or server routes. Unset KRATE_STATIC_BATCH_SIZE to build the whole application together")].into());
            }
            // Only robots exclusions affect the sitemap. Release each
            // page's render inputs with its batch.
            heads.append(&mut hooks.heads.lock().expect("heads"));
            drop(hooks);
            let built: BTreeMap<&str, &krate_bundler::BuiltPage> = part
                .pages
                .iter()
                .map(|p| (p.html_file.as_str(), p))
                .collect();
            routes.extend(
                batch
                    .into_iter()
                    .filter(|p| built.contains_key(p.page.html_file.as_str()))
                    .map(Arc::unwrap_or_clone)
                    .map(|p| BuiltRoute {
                        path: p.path,
                        source: self.rel(&p.page.source),
                        mode: match built.get(p.page.html_file.as_str()) {
                            Some(b) if p.mode == "ssg" && b.streaming => "streaming".into(),
                            // Its build-time render read a request API.
                            Some(b) if p.mode == "ssg" && b.dynamic => "ssr".into(),
                            _ => p.mode,
                        },
                        html_file: p.page.html_file,
                        kind: p.kind,
                        template: p.rank == 2,
                        pattern: p.page.pattern.filter(|_| p.rank == 1),
                    }),
            );

            if let Some(out) = &mut result {
                out.pages.append(&mut part.pages);
                out.cache_hits += part.cache_hits;
                out.cache_misses += part.cache_misses;
                out.diagnostics.append(&mut part.diagnostics);
                for (label, elapsed) in part.timings {
                    if let Some((_, total)) = out.timings.iter_mut().find(|(k, _)| *k == label) {
                        *total += elapsed;
                    } else {
                        out.timings.push((label, elapsed));
                    }
                }
            } else {
                if batched {
                    part.pages
                        .reserve_exact(count.saturating_sub(part.pages.len()));
                }
                result = Some(part);
            }
        }
        drop(remaining);
        drop(pool);
        let mut output = result.expect("nonempty page plan");
        // Bundle files are already written to staging; release their raw byte
        // buffers before site generation and precompression to lower peak RSS.
        for f in &mut output.client.files {
            f.contents = Vec::new();
        }
        if let Some(islands) = &mut output.islands {
            for f in &mut islands.files {
                f.contents = Vec::new();
            }
        }

        let (report_hits, report_misses) = (output.cache_hits, output.cache_misses);
        timings.push(("pages", t.elapsed()));
        timings.extend(output.timings.iter().map(|(n, d)| (*n, *d)));
        diagnostics.extend(output.diagnostics.iter().map(|d| {
            let mut d = d.clone();
            if d.code.as_str() == "KR8310" {
                d.hint = self.env_not_exposed_hint(&d, &app.script_env);
            }
            d
        }));
        // Keep the compiler for static GET handlers only. On the common
        // path then_some drops it before the heap trim and image processing.
        let handler_app = (!scan.handlers.is_empty()).then_some(app);
        if let Some(trim) = opts.trim_heap {
            trim();
        }
        if let (Some(h), Some(run)) = (&plugin_host, &plugin_run) {
            diagnostics.extend(run.take_diagnostics());
            let mut files = h.take_files();
            files.extend(
                run.stylesheets()
                    .into_iter()
                    .map(|(p, c)| (p, c.into_bytes())),
            );
            write_plugin_files(&staging, files)?;
        }
        let failed = count - routes.len();
        if failed > 0 && !opts.keep_going {
            diagnostics.push(Diagnostic::error(format!(
                "{failed} page(s) failed to build; nothing was published"
            )));
            return Err(diagnostics.into());
        }

        // The pages are final: the search index is built beside the stages
        // up to the compression of everything else.
        let engine = search::engine(&self.config);
        let files = if engine.is_some() {
            search::publish(
                &self.config,
                docs_site.as_ref().map(|d| &d.0),
                &staging,
                routes
                    .iter()
                    .filter(|r| r.kind == PageKind::Page && !r.template && r.mode == "ssg")
                    .map(|r| (r.path.as_str(), r.html_file.as_str())),
            )
            .map_err(|e| vec![Diagnostic::error(format!("writing search index: {e}"))])?
        } else {
            Vec::new()
        };
        let mut search = (engine == Some("pagefind")).then(|| {
            pagefind::Pending::start(
                &staging,
                files,
                pagefind::Options::default(),
                build_cache
                    .as_ref()
                    .map(|_| self.root.join(".krate/cache/pagefind.bin")),
            )
        });
        let write_search = |search: &mut Option<pagefind::Pending>,
                            diagnostics: &mut Vec<Diagnostic>| {
            search.take().map_or_else(Vec::new, |s| {
                s.write().unwrap_or_else(|e| {
                    diagnostics.push(
                        Diagnostic::error(format!(
                            "docs search: pagefind: {e} (the search falls back to the JSON index)"
                        ))
                        .with_severity(Severity::Warning),
                    );
                    Vec::new()
                })
            })
        };

        let t = Instant::now();
        let image_report = images
            .write_variants(&staging)
            .map_err(|e| vec![Diagnostic::error(format!("writing image variants: {e}"))])?;
        // Local files Markdown documents show, at their hashed URLs.
        for (url, src) in md_env.assets() {
            let dest = staging.join(url.trim_start_matches('/'));
            let bytes = std::fs::read(&src).map_err(|e| {
                vec![Diagnostic::error(format!(
                    "reading {}: {e}",
                    self.rel(&src)
                ))]
            })?;
            precompress::write_atomic(&dest, &bytes)
                .map_err(|e| vec![Diagnostic::error(format!("writing {url}: {e}"))])?;
        }
        timings.push(("images", t.elapsed()));

        let t = Instant::now();
        let doing = krate_diag::progress::phase("site files", None);

        if let Some((site, search_js)) = &docs_site {
            let write = |rel: &str, text: &str| -> Result<(), BuildFailure> {
                precompress::write_atomic(&staging.join(rel), text.as_bytes())
                    .map_err(|e| vec![Diagnostic::error(format!("writing {rel}: {e}"))].into())
            };
            write("docs/data/sidebar.json", &site.sidebar_json())?;
            if let Some((js, url)) = search_js {
                let name = url.rsplit('/').next().unwrap_or("search.js");
                write(&format!("docs/search/{name}"), js)?;
                write("docs/search/search.css", docs::DocsSite::search_css())?;
            }
            self.write_page_markdown(&staging, site, &public_files)?;
        }
        self.write_feeds(
            &staging,
            docs_site.as_ref().map(|d| &d.0),
            content.as_deref(),
            &md_env,
            &mut diagnostics,
        )?;
        self.write_llms(
            &staging,
            docs_site.as_ref().map(|d| &d.0),
            content.as_deref(),
            &md_env,
        )?;
        self.write_site_files(
            &staging,
            &routes,
            &heads,
            &public_files,
            content.as_deref(),
            &mut diagnostics,
        )?;
        let static_only: Vec<String> = route_files
            .iter()
            .filter(|r| r.is_dynamic() && matches!(r.kind, PageKind::Page))
            .filter(|r| {
                !routes
                    .iter()
                    .any(|b| b.template && b.source == self.rel(&r.source))
            })
            .map(|r| r.pattern.clone())
            .collect();
        if let (Some(h), Some(run)) = (&plugin_host, &plugin_run)
            && h.has("AfterBuild")
        {
            write_search(&mut search, &mut diagnostics);
            let mut ctx = plugins::BuildResultCtx {
                root: self.root.to_string_lossy().into_owned(),
                out_dir: self.out_dir().to_string_lossy().into_owned(),
                pages: run.results(),
                css: site_css(&staging),
                dev_mode: self.dev_mode,
            };
            h.set_staging(Some(staging.clone()));
            let doing = krate_diag::progress::phase("plugins", None);
            let res = h.after_build(&mut ctx);
            drop(doing);
            h.set_staging(None);
            if let Err(e) = res {
                diagnostics.push(Diagnostic::error(format!("AfterBuild: {e}")));
            }
            write_plugin_files(&staging, h.take_files())?;
        }
        let static_routes = match handler_app {
            Some(app) => static_routes::build(&app, &self.config, &scan.handlers)?,
            None => Vec::new(),
        };
        write_manifest(&self.root, &staging, &routes, &output, &static_only)?;
        timings.push(("site files", t.elapsed()));
        drop(doing);
        let t = Instant::now();
        let checks_run = if opts.skip_checks {
            None
        } else {
            self.run_checks(&staging, &output, &routes, &mut diagnostics)
        };
        timings.push(("checks", t.elapsed()));
        // Any error fails the build and keeps the previous output, unless
        // the caller asked to publish what built.
        let errors = error_count(&diagnostics);
        if errors > 0 && !opts.keep_going {
            return Err(BuildFailure {
                diagnostics,
                checks: checks_run,
            });
        }

        // Release intermediate build structures (docs HTML, content
        // collections, markdown/image/icon caches, page plans, plugin state)
        // before precompression allocates Brotli/Gzip encoder buffers.
        drop(heads);
        drop(docs_site);
        drop(content);
        drop(provider);
        drop(md_env);
        drop(images);
        drop(icons);
        drop(highlighter);
        drop(route_files);
        drop(public_files);
        drop(plugin_run);
        drop(plugin_host);

        let t = Instant::now();
        let compress = &self.config.compress;
        let mut digests = precompress::Digests::new();
        let mut precompress = if compress.brotli.unwrap_or(true) || compress.gzip.unwrap_or(true) {
            let (r, known) = precompress::precompress_staged(
                &staging,
                &precompress::Options {
                    brotli: compress.brotli.unwrap_or(true),
                    gzip: compress.gzip.unwrap_or(true),
                    cache_dir: batch_size
                        .is_none()
                        .then(|| self.root.join(".krate/cache/precompress")),
                },
                || write_search(&mut search, &mut diagnostics),
            )
            .map_err(|e| vec![Diagnostic::error(format!("precompressing: {e}"))])?;
            digests = known;
            Some(r)
        } else {
            write_search(&mut search, &mut diagnostics);
            None
        };
        timings.push(("precompress", t.elapsed()));

        let _doing = krate_diag::progress::phase("publishing", None);
        let t = Instant::now();
        // The change report names every file but itself; it is written
        // once the file list is final.
        let out_rel = changes::out_rel(&self.root, &self.out_dir());
        precompress::write_atomic(&staging.join(changes::FILE), b"{}\n")
            .map_err(|e| vec![Diagnostic::error(format!("writing the change report: {e}"))])?;
        let mut published_digests = None;
        let mut change_counts = None;
        let mut html_gzip = std::collections::HashMap::new();
        generation.publish_with_generated(
            |dir, files| {
                let mut digests = digests;
                let Some(queue) = deferred else {
                    return Ok(digests);
                };
                let mut queue = Arc::into_inner(queue).expect("page hooks released");
                let mut known = queue.flush(
                    dir,
                    files,
                    measure_html.then_some(&mut html_gzip),
                    &mut precompress,
                    compress.brotli.unwrap_or(true),
                    compress.gzip.unwrap_or(true),
                )?;
                if let Some(pipe) = queue.pipeline.take() {
                    pipe.finish(
                        dir,
                        files,
                        measure_html.then_some(&mut html_gzip),
                        &mut precompress,
                        &mut known,
                    )?;
                }
                digests.append(&mut known);
                Ok(digests)
            },
            |dir, files, known| {
                let current = changes::hash_inventory(dir, &out_rel, files, known)?;
                let report = changes::report(&self.root, &out_rel, &current);
                change_counts = Some((
                    report.added.len(),
                    report.changed.len(),
                    report.removed.len(),
                ));
                precompress::write_atomic(&dir.join(changes::FILE), report.to_json().as_bytes())?;
                published_digests = Some(current);
                Ok(())
            },
        )?;
        if let Some(d) = published_digests {
            let _ = changes::save(&self.root, &out_rel, d);
        }
        if let Some(c) = &build_cache {
            c.finish();
        }
        timings.push(("publish", t.elapsed()));
        diagnostics
            .sort_by(|a, b| (&a.file, a.line, &a.message).cmp(&(&b.file, b.line, &b.message)));
        diagnostics.dedup();
        Ok(BuildReport {
            html_gzip,
            checks: checks_run,
            routes,
            static_routes,
            app: output,
            diagnostics,
            images: image_report,
            precompress,
            timings,
            failed,
            errors,
            cache: build_cache.map(|c| {
                let mut s = c.stats();
                s.page_hits = report_hits;
                s.page_misses = report_misses;
                s
            }),
            changes: change_counts,
        })
    }

    /// The quality gates of `checks` over the staged output. Findings at or
    /// above `failOn` fail the build.
    fn run_checks(
        &self,
        staging: &Path,
        output: &AppOutput,
        routes: &[BuiltRoute],
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Option<ChecksRun> {
        let mut cfg = match check::site::config(&self.config, &self.root, false) {
            Ok(c) => c,
            Err(e) => {
                diagnostics.push(Diagnostic::error(e));
                return None;
            }
        };
        if !cfg.active {
            return None;
        }
        let mut pages = check::site::pages_of(staging, &output.pages, routes);
        cfg.routes = check::route_set(&pages);
        let findings = match check::run(&cfg, &mut pages) {
            Ok(f) => f,
            Err(e) => {
                diagnostics.push(Diagnostic::error(format!("running checks: {e}")));
                return None;
            }
        };
        let failing = check::failing(&findings, cfg.fail_on);
        if failing {
            let (errors, _) = check::counts(&findings);
            diagnostics.push(Diagnostic::error(format!(
                "quality checks failed ({errors} error(s))"
            )));
        }
        Some(ChecksRun {
            findings,
            pages: pages.len(),
            failing,
        })
    }

    /// The community plugins of the config, loaded.
    pub fn plugin_host(&self) -> Result<Option<plugins::PluginHost>, String> {
        let mut env: Vec<(String, String)> = std::env::vars().collect();
        if !env.iter().any(|(k, v)| k == "NODE_ENV" && !v.is_empty()) {
            env.push(("NODE_ENV".into(), "production".into()));
        }
        let verbose =
            self.verbose || std::env::var("KRATE_VERBOSE").is_ok_and(|v| !v.is_empty() && v != "0");
        plugins::PluginHost::new(
            &self.config.plugins,
            plugins::HostOptions {
                root: self.root.clone(),
                out_dir: self.out_dir(),
                pages_dir: self.pages_dir(),
                dev: self.dev_mode,
                verbose,
                config_json: krate_config::json::marshal(&krate_config::gotype::GoType::encode(
                    &self.config,
                )),
                env,
            },
            plugins::stderr_logger(verbose),
        )
    }

    /// BeforeBuild and GenerateRoutes: plugin files are kept for the
    /// output, generated pages join the routes.
    pub(crate) fn run_build_hooks(
        &self,
        host: &plugins::PluginHost,
        sources: &[RouteFile],
        route_files: &mut Vec<RouteFile>,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let mut ctx = plugins::BuildCtx {
            root: self.root.to_string_lossy().into_owned(),
            out_dir: self.out_dir().to_string_lossy().into_owned(),
            pages: sources
                .iter()
                .map(|r| r.source.to_string_lossy().into_owned())
                .collect(),
            generated_pages: Vec::new(),
            dev_mode: self.dev_mode,
        };
        if let Err(e) = host.before_build(&mut ctx) {
            diagnostics.push(Diagnostic::error(format!("BeforeBuild: {e}")));
        }
        let pages_dir = self.pages_dir();
        let add = |generated: &[plugins::GeneratedPage], route_files: &mut Vec<RouteFile>| {
            for g in generated {
                let route = g.route.trim_matches('/');
                if route_files.iter().any(|r| r.source == Path::new(&g.path)) {
                    continue;
                }
                route_files.push(RouteFile {
                    source: krate_diag::paths::native(&g.path),
                    rel: format!("krate-plugin/{route}"),
                    kind: PageKind::Page,
                    pattern: format!("/{route}"),
                    layouts: if g.root_layout {
                        routes::root_layouts(&pages_dir)
                    } else {
                        Vec::new()
                    },
                    errors: Vec::new(),
                    segment: None,
                });
            }
        };
        add(&ctx.generated_pages, route_files);
        ctx.pages = route_files
            .iter()
            .map(|r| r.source.to_string_lossy().into_owned())
            .collect();
        let before = ctx.generated_pages.len();
        if let Err(e) = host.generate_routes(&mut ctx) {
            diagnostics.push(Diagnostic::error(format!("GenerateRoutes: {e}")));
        }
        add(&ctx.generated_pages[before..], route_files);
    }

    /// The docs plugin's site, and its pages as route files (their modules
    /// written under `.krate/gen/docs`).
    #[allow(clippy::type_complexity)]
    fn docs_site(
        &self,
        opts: docs::DocsOptions,
        content: Option<&content::Content>,
        env: &markdown::MarkdownEnv,
        diagnostics: &mut Vec<Diagnostic>,
        transform: Option<docs::HtmlTransform<'_>>,
    ) -> Result<((docs::DocsSite, Option<(String, String)>), Vec<RouteFile>), BuildFailure> {
        let dir = self.root.join(&opts.content_dir);
        let entries = match content.and_then(|c| c.entries_in(&dir)) {
            Some(e) => e.to_vec(),
            None => {
                let (e, d) = content::Content::load_entries(&self.root, &dir, env);
                diagnostics.extend(d);
                e
            }
        };
        let git = if opts.last_updated {
            git_lastmods(&self.root, &dir)
        } else {
            BTreeMap::new()
        };
        let site = docs::DocsSite::new(opts, &entries, &self.root, &git);
        let base = site::base_url_path(&self.config);
        let search = site.opts.search.enabled.then(|| site.search_script(&base));
        let style = site::UrlStyle::from_config(&self.config);
        let protected = self.protected_paths();
        let cx = docs::GenContext {
            root: &self.root,
            protected: &protected,
            heading_anchors: self.config.markdown.heading_anchors,
            search_url: search.as_ref().map(|(_, u)| u.clone()),
            origin: style.origin.clone(),
            base_path: base.clone(),
            feeds: self.feed_links(),
            math: self.config.markdown.math,
            mermaid: self.config.markdown.mermaid,
            transform,
        };
        let generated = site
            .generate(&cx)
            .map_err(|e| vec![Diagnostic::error(format!("writing the docs pages: {e}"))])?;
        // Generated modules of pages that no longer exist go.
        let keep: std::collections::BTreeSet<PathBuf> =
            generated.iter().map(|g| g.source.clone()).collect();
        remove_stale(&docs::gen_dir(&self.root).join("docs"), &keep);
        let pages_dir = self.pages_dir();
        let routes = generated
            .into_iter()
            .map(|g| RouteFile {
                rel: format!("krate-docs{}", g.path.trim_end_matches('/')),
                kind: PageKind::Page,
                pattern: g.path.trim_end_matches('/').to_owned(),
                layouts: if g.root_layout {
                    routes::root_layouts(&pages_dir)
                } else {
                    Vec::new()
                },
                errors: Vec::new(),
                segment: None,
                source: g.source,
            })
            .collect();
        Ok(((site, search), routes))
    }

    /// The feed links docs pages advertise: (href, type, title).
    fn feed_links(&self) -> Vec<(String, String, String)> {
        let Some(o) = site::plugin_options(&self.config, "feed") else {
            return Vec::new();
        };
        let get = |k: &str| o.get(k).and_then(|v| v.as_str()).unwrap_or("").to_owned();
        let mut base = self.config.seo.base_url.trim_end_matches('/').to_owned();
        if base.is_empty() {
            base = get("baseUrl").trim_end_matches('/').to_owned();
        }
        if base.is_empty() {
            return Vec::new();
        }
        let site_base = feed_site_base(&base, &site::base_url_path(&self.config));
        let kind = match get("type").to_lowercase().as_str() {
            "" => "all".to_owned(),
            k => k.to_owned(),
        };
        let mut out = Vec::new();
        for (k, file, ty, title) in [
            ("rss", "/feed.xml", "application/rss+xml", "RSS"),
            ("atom", "/atom.xml", "application/atom+xml", "Atom"),
            ("json", "/feed.json", "application/feed+json", "JSON Feed"),
        ] {
            if kind == k || kind == "all" {
                out.push((
                    format!("{site_base}{file}"),
                    ty.to_owned(),
                    title.to_owned(),
                ));
            }
        }
        out
    }

    /// The feed plugin's RSS, Atom and JSON feeds of the docs pages.
    fn write_feeds(
        &self,
        out: &Path,
        docs_site: Option<&docs::DocsSite>,
        content: Option<&content::Content>,
        env: &markdown::MarkdownEnv,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Result<(), BuildFailure> {
        let Some(o) = site::plugin_options(&self.config, "feed") else {
            return Ok(());
        };
        let get = |k: &str| o.get(k).and_then(|v| v.as_str()).unwrap_or("").to_owned();
        let mut base = get("baseUrl").trim_end_matches('/').to_owned();
        if base.is_empty() {
            base = self.config.seo.base_url.trim_end_matches('/').to_owned();
        }
        if base.is_empty() {
            diagnostics.push(Diagnostic::error(
                "feed plugin requires option \"baseUrl\" (e.g. https://example.com) or seo.baseUrl in config",
            ));
            return Ok(());
        }
        let docs_opts = docs::DocsOptions::from_config(&self.config);
        let mut content_dir = get("contentDir");
        if content_dir.is_empty() {
            content_dir = docs_opts
                .as_ref()
                .map_or_else(|| "src/content/docs".to_owned(), |d| d.content_dir.clone());
        }
        let mut title = get("title");
        if title.is_empty() {
            title = docs_opts
                .as_ref()
                .map(|d| d.title.clone())
                .unwrap_or_default();
        }
        if title.is_empty() {
            title = self.config.seo.site_name.clone();
        }
        if title.is_empty() {
            title = "Feed".into();
        }
        let mut description = get("description");
        if description.is_empty() {
            description = self.config.seo.description.clone();
        }
        let language = Some(get("language"))
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| "en".into());
        let count = o
            .get("count")
            .and_then(serde_json::Value::as_u64)
            .filter(|c| *c > 0)
            .unwrap_or(20) as usize;
        let mut prefix = get("pathPrefix");
        if prefix.is_empty() {
            prefix = docs::BASE.into();
        }
        let prefix = format!("/{}", prefix.trim_matches('/'));
        let pages = self.doc_pages(&content_dir, docs_site, content, env, true);
        let style = site::UrlStyle::from_config(&self.config);
        let mut feed = site::Feed {
            site: feed_site_base(&base, &style.base_path),
            title,
            description,
            language,
            items: Vec::new(),
            now: format!("{}T00:00:00Z", build_day()),
        };
        for p in pages.iter().filter(|p| !p.draft) {
            let path = match p.path.as_str() {
                "index" => format!("{prefix}/"),
                other => format!(
                    "{prefix}/{}/",
                    other.strip_suffix("/index").unwrap_or(other)
                ),
            };
            let date = if p.date.is_empty() {
                &p.updated
            } else {
                &p.date
            };
            feed.items.push(site::FeedItem {
                title: p.title.clone(),
                url: style.canonical(&base, &path),
                summary: p.description.clone(),
                date: if date.is_empty() {
                    String::new()
                } else {
                    docs::rfc3339(date)
                },
                updated: if p.updated.is_empty() {
                    String::new()
                } else {
                    docs::rfc3339(&p.updated)
                },
            });
        }
        feed.sort_and_limit(count);
        let kind = match get("type").to_lowercase().as_str() {
            "" => "all".to_owned(),
            k => k.to_owned(),
        };
        let write = |rel: &str, text: &str| -> Result<(), BuildFailure> {
            precompress::write_atomic(&out.join(rel), text.as_bytes())
                .map_err(|e| vec![Diagnostic::error(format!("writing {rel}: {e}"))].into())
        };
        if kind == "rss" || kind == "all" {
            write("feed.xml", &feed.rss())?;
        }
        if kind == "atom" || kind == "all" {
            write("atom.xml", &feed.atom())?;
        }
        if kind == "json" || kind == "all" {
            write("feed.json", &feed.json())?;
        }
        Ok(())
    }

    /// The docs pages of a content directory: the docs site's when it
    /// reads the same directory, else rendered here.
    fn doc_pages(
        &self,
        content_dir: &str,
        docs_site: Option<&docs::DocsSite>,
        content: Option<&content::Content>,
        env: &markdown::MarkdownEnv,
        git_dates: bool,
    ) -> Vec<docs::DocPage> {
        let dir = self.root.join(content_dir);
        if let Some(d) = docs_site
            && self.root.join(&d.opts.content_dir) == dir
        {
            return d.pages.clone();
        }
        let entries = match content.and_then(|c| c.entries_in(&dir)) {
            Some(e) => e.to_vec(),
            None => content::Content::load_entries(&self.root, &dir, env).0,
        };
        let opts = docs::DocsOptions::from_config(&self.config).unwrap_or_default();
        let dates = if git_dates {
            git_lastmods(&self.root, &dir)
        } else {
            BTreeMap::new()
        };
        docs::DocsSite::new(opts, &entries, &self.root, &dates).pages
    }

    /// The paths `auth.protect` covers.
    fn protected_paths(&self) -> Vec<String> {
        let rules = &self.config.auth.protect;
        rules.iter().map(|r| r.source.clone()).collect()
    }

    /// The Markdown of the docs pages (see [`page_markdown`]), except where
    /// the public directory has the file; the paths written.
    fn write_page_markdown(
        &self,
        out: &Path,
        site: &docs::DocsSite,
        public_files: &[String],
    ) -> Result<Vec<String>, BuildFailure> {
        let base = site::base_url_path(&self.config);
        let mut written = Vec::new();
        for (rel, text) in page_markdown::files(site, &self.protected_paths(), &base) {
            if !public_files.contains(&rel) {
                precompress::write_atomic(&out.join(&rel), text.as_bytes())
                    .map_err(|e| vec![Diagnostic::error(format!("writing {rel}: {e}"))])?;
                written.push(rel);
            }
        }
        Ok(written)
    }

    /// The llms plugin's `llms.txt` (an index of the docs pages) and
    /// `llms-full.txt` (their Markdown). Pages behind `auth.protect` are in
    /// neither.
    fn write_llms(
        &self,
        out: &Path,
        docs_site: Option<&docs::DocsSite>,
        content: Option<&content::Content>,
        env: &markdown::MarkdownEnv,
    ) -> Result<(), BuildFailure> {
        let Some(o) = site::plugin_options(&self.config, "llms") else {
            return Ok(());
        };
        let get = |k: &str| o.get(k).and_then(|v| v.as_str()).unwrap_or("").to_owned();
        let mut base = get("baseUrl").trim_end_matches('/').to_owned();
        if base.is_empty() {
            base = self.config.seo.base_url.trim_end_matches('/').to_owned();
        }
        let docs_opts = docs::DocsOptions::from_config(&self.config);
        let mut content_dir = get("contentDir");
        if content_dir.is_empty() {
            content_dir = docs_opts
                .as_ref()
                .map_or_else(|| "src/content/docs".to_owned(), |d| d.content_dir.clone());
        }
        let mut title = get("title");
        if title.is_empty() {
            title = docs_opts
                .as_ref()
                .map(|d| d.title.clone())
                .unwrap_or_default();
        }
        if title.is_empty() {
            title = self.config.seo.site_name.clone();
        }
        if title.is_empty() {
            title = "Documentation".into();
        }
        let mut description = get("description");
        if description.is_empty() {
            description = self.config.seo.description.clone();
        }
        let mut prefix = get("pathPrefix");
        if prefix.is_empty() {
            prefix = docs::BASE.into();
        }
        let prefix = format!("/{}", prefix.trim_matches('/'));
        let mut pages = self.doc_pages(&content_dir, docs_site, content, env, false);
        let protected = self.protected_paths();
        pages.retain(|p| !p.draft && !page_markdown::is_protected(&protected, &p.url));
        pages.sort_by(|a, b| {
            a.dir_name()
                .cmp(b.dir_name())
                .then_with(|| a.order.cmp(&b.order))
                .then_with(|| a.path.cmp(&b.path))
        });
        let style = site::UrlStyle::from_config(&self.config);
        let url = |p: &docs::DocPage| -> String {
            let path = match p.path.as_str() {
                "index" => format!("{prefix}/"),
                other => format!(
                    "{prefix}/{}/",
                    other.strip_suffix("/index").unwrap_or(other)
                ),
            };
            if base.is_empty() {
                format!("{}{}", style.base_path, path)
            } else {
                style.canonical(&base, &path)
            }
        };
        let mut index = format!("# {title}\n\n");
        let mut full = index.clone();
        if !description.is_empty() {
            index.push_str(&format!("> {description}\n\n"));
            full.push_str(&format!("> {description}\n\n"));
        }
        let mut last_dir: Option<&str> = None;
        for p in &pages {
            let dir = if p.dir_name().is_empty() {
                "Docs"
            } else {
                p.dir_name()
            };
            if last_dir != Some(dir) {
                index.push_str(&format!("## {dir}\n\n"));
                last_dir = Some(dir);
            }
            index.push_str(&format!("- [{}]({})", p.title, url(p)));
            if !p.description.is_empty() {
                index.push_str(&format!(": {}", p.description));
            }
            index.push('\n');
            full.push_str(&format!(
                "# {}\n\nURL: {}\n\n{}\n\n---\n\n",
                p.title,
                url(p),
                page_markdown::body(p, &pages, &style.base_path).trim()
            ));
        }
        let write = |rel: &str, text: &str| -> Result<(), BuildFailure> {
            precompress::write_atomic(&out.join(rel), text.as_bytes())
                .map_err(|e| vec![Diagnostic::error(format!("writing {rel}: {e}"))].into())
        };
        write("llms.txt", &index)?;
        if !matches!(o.get("full"), Some(serde_json::Value::Bool(false))) {
            write("llms-full.txt", &full)?;
        }
        Ok(())
    }

    /// Writes the type declarations a build writes, without building (`krate
    /// types`): the routes found on disk, a dynamic one by its pattern, and
    /// the content collections, which are validated. Plugins do not run, so
    /// pages they generate are left out. Returns what was found wrong; the
    /// declarations are written whatever the content holds.
    pub fn generate_types(&self) -> Vec<Diagnostic> {
        let scan = routes::scan(&self.pages_dir());
        let mut diagnostics = scan.diagnostics;
        let typed: Vec<site::TypedRoute> = scan
            .routes
            .iter()
            .filter(|r| !matches!(r.kind, PageKind::Status(_)))
            .map(|r| site::TypedRoute {
                pattern: r.pattern.clone(),
                source: self.rel(&r.source),
                mode: "ssg".into(),
            })
            .collect();
        let collections = content::collections(&self.config);
        if !collections.is_empty() {
            let env = markdown::MarkdownEnv::new(
                &self.config,
                &self.root,
                Arc::new(krate_highlight::Registry::new()),
                None,
            );
            let (content, found) = content::Content::load(&self.root, &collections, &env);
            diagnostics.extend(found);
            if let Err(e) = self.write_content_types(&content) {
                diagnostics.extend(e.diagnostics);
            }
        }
        if let Err(e) = write_route_types(&self.root, &typed, !collections.is_empty()) {
            diagnostics.push(Diagnostic::error(e.to_string()));
        }
        diagnostics
    }

    /// `.krate/types/content.d.ts` and the ambient `krate/content`
    /// declaration beside the sources (`src/krate-content.d.ts`).
    fn write_content_types(&self, c: &content::Content) -> Result<(), BuildFailure> {
        write_if_changed(&self.root.join(".krate/types/content.d.ts"), &c.types_dts())?;
        let src = self.root.join("src");
        let ambient = if src.is_dir() {
            src.join("krate-content.d.ts")
        } else {
            self.root.join("krate-content.d.ts")
        };
        write_if_changed(&ambient, &c.module_dts())
    }

    /// A path relative to the project root, with `/`.
    fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.root)
            .unwrap_or(p)
            .to_string_lossy()
            .replace('\\', "/")
    }

    /// The pages to build: one per static route, one per param set of a
    /// dynamic route (and its fallback template when it serves other
    /// params), and the status pages.
    fn plan_pages(
        &self,
        routes: &[RouteFile],
        app: &AppConfig,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Vec<PlannedPage> {
        let mut out: Vec<PlannedPage> = Vec::new();
        let mut slugs: BTreeMap<String, usize> = BTreeMap::new();
        let mut slug_of = |base: &str| -> String {
            let clean: String = base
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect();
            let clean = clean.trim_matches('-').to_owned();
            let clean = if clean.is_empty() {
                "index".to_owned()
            } else {
                clean
            };
            let n = slugs.entry(clean.clone()).or_insert(0);
            *n += 1;
            if *n == 1 {
                clean
            } else {
                format!("{clean}-{n}")
            }
        };
        use rayon::prelude::*;
        // Size planning by source files, not generated routes. Avoid
        // creating a global Rayon pool that outlives the planning pass.
        let planner = std::sync::OnceLock::new();
        let doing = krate_diag::progress::phase("routes", Some(routes.len()));
        let inspect = |r: &RouteFile| {
            let _item = doing.item(&r.pattern);
            let info = route_module_info(r);
            // A layout can own generateStaticParams for a child page.
            let params = info
                .params_source
                .as_deref()
                .filter(|_| r.is_dynamic() && !matches!(r.kind, PageKind::Status(_)))
                .map(|source| {
                    planner
                        .get_or_init(|| static_params::Planner::new(app))
                        .evaluate(source)
                });
            (info, params)
        };
        let workers = default_build_threads(routes.len());
        let infos: Vec<_> = if routes.len() <= 4 || workers == 1 {
            routes.iter().map(inspect).collect()
        } else if rayon::current_thread_index().is_some() {
            routes.par_iter().map(inspect).collect()
        } else if let Ok(pool) = rayon::ThreadPoolBuilder::new().num_threads(workers).build() {
            pool.install(|| routes.par_iter().map(inspect).collect())
        } else {
            routes.iter().map(inspect).collect()
        };
        drop(doing);
        for (r, (info, params)) in routes.iter().zip(infos) {
            let page =
                |path: &str, slug: String, props: Option<String>, pattern: Option<String>| Page {
                    route: route_path(path, r.kind),
                    slug,
                    source: r.source.clone(),
                    layouts: r.layouts.clone(),
                    errors: r.errors.clone(),
                    html_file: r.html_file(path),
                    props,
                    pattern,
                };
            if !r.is_dynamic() || matches!(r.kind, PageKind::Status(_)) {
                out.push(PlannedPage {
                    rank: 0,
                    page: page(&r.place(), slug_of(&r.rel), error_props(r.kind), None),
                    path: route_path(&r.place(), r.kind),
                    mode: info.mode.clone(),
                    kind: r.kind,
                    lang: info.lang.clone(),
                });
                continue;
            }
            // A dynamic route: its listed params, then the fallback
            // template when other params are served too.
            let mut listed = 0;
            if let (Some(source), Some(params)) = (&info.params_source, params) {
                match params {
                    Ok(sets) => {
                        for params in sets {
                            let path =
                                match routes::fill_pattern(&r.pattern, &params) {
                                    Ok(p) => p,
                                    Err(e) => {
                                        diagnostics.push(
                                            Diagnostic::error(format!(
                                                "generateStaticParams of {}: {e}",
                                                self.rel(source)
                                            ))
                                            .with_span(source.to_string_lossy(), 0, 0),
                                        );
                                        continue;
                                    }
                                };
                            let props = serde_json::json!({
                                "params": routes::page_params(&r.pattern, &path)
                            });
                            listed += 1;
                            out.push(PlannedPage {
                                rank: 1,
                                page: page(
                                    &path,
                                    slug_of(&format!("{}-{path}", r.rel)),
                                    Some(props.to_string()),
                                    // The browser reads the params from
                                    // the URL: one entry for the route.
                                    Some(r.pattern.clone()),
                                ),
                                path: route_path(&path, r.kind),
                                mode: info.mode.clone(),
                                kind: r.kind,
                                lang: info.lang.clone(),
                            });
                        }
                    }
                    Err(d) => diagnostics.push(*d),
                }
            }
            let serves_others = match info.dynamic_params {
                Some(v) => v,
                None => info.params_source.is_none() || info.mode != "ssg",
            };
            if serves_others {
                let names = site::route_params(&r.pattern);
                let params: serde_json::Map<String, serde_json::Value> = names
                    .iter()
                    .map(|n| (n.clone(), routes::sentinel(n).into()))
                    .collect();
                let props = serde_json::json!({ "params": params });
                out.push(PlannedPage {
                    rank: 2,
                    page: page(
                        &r.pattern,
                        slug_of(&format!("{}-template", r.rel)),
                        Some(props.to_string()),
                        Some(r.pattern.clone()),
                    ),
                    path: route_path(&r.pattern, r.kind),
                    mode: info.mode.clone(),
                    kind: r.kind,
                    lang: info.lang.clone(),
                });
            } else if listed == 0 && info.params_source.is_none() {
                diagnostics.push(
                    Diagnostic::error(format!(
                        "{} is a dynamic route with dynamicParams = false and no generateStaticParams: it serves no page",
                        self.rel(&r.source)
                    ))
                    .with_hint("export generateStaticParams from the page, or remove dynamicParams = false"),
                );
            }
        }
        // Two pages for one file: the more specific one wins (a static
        // route over a listed param set, as in Next.js); two equally
        // specific ones are a conflict.
        drop(slugs);
        // Sort once, keeping declaration order among equal priorities.
        out.sort_by(|a, b| (&a.page.html_file, a.rank).cmp(&(&b.page.html_file, b.rank)));
        if !out
            .windows(2)
            .any(|w| w[0].page.html_file == w[1].page.html_file)
        {
            return out;
        }
        let mut plans = out.into_iter().peekable();
        let mut out = Vec::new();
        while let Some(first) = plans.next() {
            let file = first.page.html_file.clone();
            let mut candidates = vec![first];
            while plans.peek().is_some_and(|p| p.page.html_file == file) {
                candidates.push(plans.next().unwrap());
            }
            let best = candidates[0].rank;
            let same: Vec<&PlannedPage> = candidates.iter().filter(|p| p.rank == best).collect();
            if same.len() > 1 {
                let sources: Vec<String> = same.iter().map(|p| self.rel(&p.page.source)).collect();
                diagnostics.push(
                    Diagnostic::error(format!(
                        "{} all write {file}; none of them is more specific",
                        sources.join(" and ")
                    ))
                    .with_hint("change the params one of them lists, or rename a route"),
                );
                continue;
            }
            for loser in &candidates[1..] {
                diagnostics.push(
                    Diagnostic::error(format!(
                        "{} lists params for {}, which {} serves; the more specific page is built",
                        self.rel(&loser.page.source),
                        loser.path,
                        self.rel(&candidates[0].page.source)
                    ))
                    .with_severity(Severity::Warning),
                );
            }
            out.push(candidates.swap_remove(0));
        }
        out
    }

    /// The metadata routes of the pages directory, built into the staged
    /// output; the param sets of dynamic pages come from the plan.
    fn metadata_routes(&self, planned: &[PlannedPage], app: &AppConfig) -> metaroutes::Built {
        let mut page_params: BTreeMap<String, Vec<serde_json::Map<String, serde_json::Value>>> =
            BTreeMap::new();
        let need_params = !metaroutes::find(&app.pages_dir).is_empty();
        for p in planned.iter().filter(|_| need_params) {
            let (Some(pattern), Some(props)) = (&p.page.pattern, &p.page.props) else {
                continue;
            };
            let Some(params) = serde_json::from_str::<serde_json::Value>(props)
                .ok()
                .and_then(|v| v.get("params").and_then(|p| p.as_object().cloned()))
            else {
                continue;
            };
            // The fallback template's placeholder params are not a set.
            if p.rank != 1 {
                continue;
            }
            page_params
                .entry(pattern.trim_matches('/').to_owned())
                .or_default()
                .push(params);
        }
        metaroutes::build(&metaroutes::Context {
            root: &self.root,
            pages_dir: &app.pages_dir,
            runtime_dist: &app.runtime_dist,
            base_path: &app.base_path,
            env: &app.script_env,
            app,
            page_params: &page_params,
        })
    }

    /// Whether a sitemap.ts or robots.ts at the site root (Go's
    /// conventionFile: the pages directory or a root route group) writes
    /// the file, so the sitemap or robots plugin and config do not. Says
    /// so (KR7133) when the plugin or config would have.
    fn metadata_file_wins(
        &self,
        kind: metaroutes::Kind,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> bool {
        let Some(file) = metaroutes::find(&self.pages_dir())
            .into_iter()
            .find(|f| f.kind == kind && f.url_dir.is_empty())
        else {
            return false;
        };
        let cfg = &self.config;
        let has_plugin = |n: &str| cfg.plugins.iter().any(|p| p.name == n);
        let (would_run, out, source) = match kind {
            metaroutes::Kind::Sitemap => (
                !cfg.seo.base_url.is_empty() || has_plugin("sitemap"),
                "sitemap.xml",
                "the sitemap plugin",
            ),
            _ => (
                has_plugin("robots")
                    || !cfg.robots.allow.is_empty()
                    || !cfg.robots.disallow.is_empty()
                    || !cfg.robots.sitemap.is_empty()
                    || !cfg.seo.base_url.is_empty(),
                "robots.txt",
                "the robots plugin and the robots config",
            ),
        };
        if would_run {
            let name = file
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            diagnostics.push(
                Diagnostic::error(format!(
                    "{name} defines {out}, so {source} did not write it"
                ))
                .with_code("KR7133")
                .with_severity(Severity::Warning)
                .with_span(self.rel(&file.path), 0, 0)
                .with_hint(format!(
                    "remove {name} or the plugin/config to silence this"
                )),
            );
        }
        true
    }

    fn write_site_files(
        &self,
        out: &Path,
        routes: &[BuiltRoute],
        heads: &BTreeMap<String, String>,
        public_files: &[String],
        content: Option<&content::Content>,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Result<(), BuildFailure> {
        let write = |rel: &str, text: &str| -> Result<(), BuildFailure> {
            precompress::write_atomic(&out.join(rel), text.as_bytes())
                .map_err(|e| vec![Diagnostic::error(format!("writing {rel}: {e}"))].into())
        };
        // A file in public/ is the site's own and wins.
        let wants_sitemap = !public_files.iter().any(|f| f == "sitemap.xml")
            && !self.metadata_file_wins(metaroutes::Kind::Sitemap, diagnostics);
        let has_sitemap_config = !self.config.seo.base_url.trim().is_empty()
            || site::plugin_options(&self.config, "sitemap").is_some();
        if wants_sitemap && has_sitemap_config {
            let today = build_day();
            let lastmods = git_lastmods(&self.root, &self.pages_dir());
            let site_routes: Vec<site::SiteRoute> = routes
                .iter()
                .map(|r| site::SiteRoute {
                    path: r.path.clone(),
                    source: r.source.clone(),
                    mode: r.mode.clone(),
                    error_page: matches!(r.kind, PageKind::Status(_)),
                    template: r.template,
                    head: heads.get(&r.html_file).cloned().unwrap_or_default(),
                    lastmod: lastmods.get(&r.source).cloned(),
                })
                .collect();
            match site::sitemap(&self.config, &site_routes, &today) {
                Ok(Some(xml)) => write("sitemap.xml", &xml)?,
                Ok(None) => {}
                Err(e) => diagnostics.push(Diagnostic::error(e)),
            }
        }
        if !public_files.iter().any(|f| f == "robots.txt")
            && !self.metadata_file_wins(metaroutes::Kind::Robots, diagnostics)
            && let Some(txt) = site::robots(&self.config)
        {
            write("robots.txt", &txt)?;
        }
        // Route types live in the project, not the output.
        let typed: Vec<site::TypedRoute> = routes
            .iter()
            .filter(|r| !matches!(r.kind, PageKind::Status(_)))
            .map(|r| site::TypedRoute {
                pattern: r.path.clone(),
                source: r.source.clone(),
                mode: r.mode.clone(),
            })
            .collect();
        write_route_types(&self.root, &typed, content.is_some())
            .map_err(|e| vec![Diagnostic::error(e.to_string())].into())
    }
}

/// Writes `.krate/types/routes.d.ts` and the `krate-env.d.ts` bridge for
/// routes (Go's GenerateTypes); `content` adds the content collection
/// types to the bridge. Unchanged files are left alone.
pub fn write_route_types(
    root: &Path,
    typed: &[site::TypedRoute],
    content: bool,
) -> std::io::Result<()> {
    let put = |path: &Path, text: &str| -> std::io::Result<()> {
        if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
            return Ok(());
        }
        precompress::write_atomic(path, text.as_bytes())
            .map_err(|e| std::io::Error::new(e.kind(), format!("writing {}: {e}", path.display())))
    };
    let types_dir = root.join(".krate/types");
    let routes_dts = types_dir.join("routes.d.ts");
    put(&routes_dts, &(site::route_types(typed) + "\n"))?;
    let src = root.join("src");
    let bridge = if src.is_dir() {
        src.join("krate-env.d.ts")
    } else {
        root.join("krate-env.d.ts")
    };
    let content_dts = types_dir.join("content.d.ts");
    let content_spec = content.then(|| site::rel_import_spec(&bridge, &content_dts));
    let text = site::env_bridge(
        &site::rel_import_spec(&bridge, &routes_dts),
        content_spec.as_deref(),
    );
    put(&bridge, &text)
}

/// A page to build, with what the build knows about it.
#[derive(Clone, Debug)]
struct PlannedPage {
    page: Page,
    /// How specific the page is for its URL: a static route (0) wins over
    /// a listed param set (1), which wins over a fallback template (2).
    rank: u8,
    /// The URL path, without the base path.
    path: String,
    mode: String,
    kind: PageKind,
    lang: Option<String>,
}

/// One API route of a project.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ApiRoute {
    /// `/api/users/[id]`.
    pub route: String,
    pub source: String,
    /// `js` (also TypeScript), `go` or `rust`.
    pub language: &'static str,
    /// Where the source names them; none for a handler of every method.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub methods: Vec<String>,
}

fn collect_api_routes(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('_') || (name.starts_with('.') && name != ".well-known") {
            continue;
        }
        if p.is_dir() {
            if name != "node_modules" {
                collect_api_routes(&p, out);
            }
        } else if [".ts", ".js", ".tsx", ".jsx", ".mts", ".mjs"]
            .iter()
            .any(|x| name.ends_with(x))
            && !name.ends_with(".d.ts")
            && !name.contains(".test.")
        {
            out.push(p);
        }
    }
}

/// The props the build renders an error page with: what the server says of
/// any failure, and a place for the digest of this one.
fn error_props(kind: PageKind) -> Option<String> {
    (kind == PageKind::Status(500)).then(|| {
        serde_json::json!({ "error": {
            "name": "Error",
            "message": "Internal Server Error",
            "digest": krate_diag::ERROR_DIGEST,
        } })
        .to_string()
    })
}

/// The bundler's route for a URL path ("/" or "/about/"). Status pages get
/// a dedicated `__<code>` suffix so their server bundles never collide with
/// normal pages at the same directory (e.g. `templates/index.tsx` vs
/// `templates/404.tsx`, or `index.tsx` vs `404.tsx`).
fn route_path(path: &str, kind: PageKind) -> String {
    let p = path.trim_matches('/');
    match (p.is_empty(), kind) {
        (true, PageKind::Page) => "/".into(),
        (false, PageKind::Page) => format!("/{p}/"),
        (true, PageKind::Status(code)) => format!("/__{code}/"),
        (false, PageKind::Status(code)) => format!("/{p}/__{code}/"),
    }
}

/// What the build reads from a page module without compiling it.
#[derive(Clone, Debug, Default)]
struct ModuleInfo {
    mode: String,
    /// The ISR window in seconds.
    revalidate: i64,
    lang: Option<String>,
    dynamic_params: Option<bool>,
    params_source: Option<PathBuf>,
}

/// A layout can supply all params for its index and static descendants.
/// A page's own generator takes precedence. Never use an ancestor's list
/// as complete when the route adds a dynamic segment below that layout.
fn route_module_info(route: &RouteFile) -> ModuleInfo {
    let mut info = page_module_info(&route.source);
    if route.is_dynamic() && info.params_source.is_none() {
        for layout in route.layouts.iter().rev() {
            let Some(dir) = layout.parent() else { continue };
            let Ok(child) = route.source.strip_prefix(dir) else {
                continue;
            };
            if child
                .with_extension("")
                .iter()
                .any(|s| site::segment_param(&s.to_string_lossy()).is_some())
            {
                break;
            }
            let parent = page_module_info(layout);
            if parent.params_source.is_some() {
                info.params_source = parent.params_source;
                info.dynamic_params = info.dynamic_params.or(parent.dynamic_params);
                break;
            }
        }
    }
    info
}

fn page_module_info(path: &Path) -> ModuleInfo {
    // A Markdown page is static.
    if krate_bundler::sources::is_markdown(&path.to_string_lossy()) {
        return ModuleInfo {
            mode: "ssg".into(),
            ..Default::default()
        };
    }
    let Ok(src) = std::fs::read_to_string(path) else {
        return ModuleInfo {
            mode: "ssg".into(),
            ..Default::default()
        };
    };
    let alloc = oxc_allocator::Allocator::default();
    let st = oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx());
    let ret = oxc_parser::Parser::new(&alloc, &src, st).parse();
    let p = path.to_string_lossy();
    let route = krate_frontend::graph::route_exports(&ret.program, &src, &p);
    ModuleInfo {
        mode: route.render_mode.0.as_str().to_owned(),
        revalidate: route.render_mode.1,
        lang: Some(route.page_config.lang.clone()).filter(|l| !l.is_empty()),
        dynamic_params: route.page_config.dynamic_params,
        params_source: route.has_generate_static_params.then(|| path.to_path_buf()),
    }
}

/// The build's hooks: built-in tags and documents, on the page workers.
#[derive(Debug)]
struct Hooks {
    deferred: Option<Arc<deferred::Queue>>,
    shell: Shell,
    pages: std::collections::HashMap<String, Arc<PlannedPage>>,
    images: Arc<images::Images>,
    icons: Arc<icons::Icons>,
    cache: Option<Arc<cache::DiskCache>>,
    /// The heads that keep their page out of the sitemap, by HTML file.
    heads: Mutex<BTreeMap<String, String>>,
    highlighter: Arc<krate_highlight::Registry>,
    /// Markup added before `</body>` by HTML file (the dev client).
    body_end: BTreeMap<String, String>,
    /// Community plugins' page hooks.
    plugins: Option<Arc<plugins::PageRun>>,
}

impl PageHooks for Hooks {
    fn defer_html(&self, page: &Page, html: &str) -> bool {
        self.deferred
            .as_ref()
            .is_some_and(|q| q.push(&page.html_file, html))
    }

    fn rendered(
        &self,
        page: &Page,
        html: &mut String,
        has_js: bool,
    ) -> krate_bundler::RenderedEdit {
        let Some(run) = &self.plugins else {
            return krate_bundler::RenderedEdit::default();
        };
        let planned = self.pages.get(&page.html_file).map(Arc::as_ref);
        let (head, stylesheets) =
            run.rendered(&page.source, &out_name(planned, page), html, has_js);
        krate_bundler::RenderedEdit { head, stylesheets }
    }

    fn client_icon(&self, name: &str) -> Option<serde_json::Value> {
        let icon = self.icons.resolve(name).ok()?;
        let attrs: BTreeMap<_, _> = icon.base_attrs().into_iter().collect();
        Some(serde_json::json!([attrs, icon.inner]))
    }

    fn server_icon(
        &self,
        pages: &[&Page],
        name: &str,
    ) -> Result<Option<krate_bundler::ServerIcon>, String> {
        let file = (!name.contains(':'))
            .then(|| self.icons.local_path(name))
            .flatten();
        if let (Some(cache), Some(path)) = (&self.cache, &file) {
            for page in pages {
                cache.record_builtin_input(page, path);
            }
        }
        let icon = self.icons.resolve(name)?;
        Ok(Some(krate_bundler::ServerIcon {
            attrs: icon.base_attrs(),
            inner: icon.inner.clone(),
            file,
        }))
    }

    fn builtin(
        &self,
        page: &Page,
        tag: &krate_ir::ir::Builtin<'_>,
    ) -> Result<Option<String>, Box<Diagnostic>> {
        let file = page.source.to_string_lossy();
        match tag.kind {
            krate_ir::ir::BuiltinKind::Image => self.images.render(tag, &file),
            krate_ir::ir::BuiltinKind::Icon => {
                if let Some(cache) = &self.cache
                    && let krate_ir::ir::BuiltinData::Icon { name: Some(name) } = tag.data
                    && let Some(path) = self.icons.local_path(name)
                {
                    cache.record_builtin_input(page, &path);
                }
                self.icons.render(tag, &file)
            }
            krate_ir::ir::BuiltinKind::SyntaxHighlight => Ok(self.syntax_highlight(tag)),
            _ => Ok(None),
        }
    }

    fn document(&self, page: &Page, doc: &Document<'_>) -> String {
        let planned = self.pages.get(&page.html_file).map(Arc::as_ref);
        let info = PageInfo {
            path: planned.map_or(page.route.as_str(), |p| p.path.as_str()),
            error_page: planned.is_some_and(|p| matches!(p.kind, PageKind::Status(_))),
            lang: planned.and_then(|p| p.lang.as_deref()),
        };
        let mut head = self.shell.head(doc.heads, &info);
        let mut html = match &self.plugins {
            Some(run) => {
                let mut body = doc.body.to_owned();
                run.finished(
                    &page.source,
                    &page.html_file,
                    &out_name(planned, page),
                    info.error_page,
                    !doc.scripts.is_empty(),
                    &mut body,
                    &mut head,
                );
                let doc = Document {
                    body: &body,
                    ..doc.clone()
                };
                self.shell.document(&head, &info, &doc)
            }
            None => self.shell.document(&head, &info, doc),
        };
        if let Some(tags) = self.body_end.get(&page.html_file) {
            match html.rfind("</body>") {
                Some(i) => html.insert_str(i, tags),
                None => html.push_str(tags),
            }
        }
        if site::noindex(&head) {
            self.heads
                .lock()
                .expect("heads")
                .insert(page.html_file.clone(), head);
        }
        html
    }
}

/// Runs AfterParse once per page module and puts the sources printed from
/// edited AST documents in front of the build's other module sources, so
/// every reader of the page (planning, tiers, the client compiler) sees
/// the edit.
fn after_parse(run: &plugins::PageRun, planned: &[PlannedPage], app: &mut AppConfig) {
    use rayon::prelude::*;
    let inner = app.module_source.clone();
    let sources: BTreeSet<&Path> = planned.iter().map(|p| p.page.source.as_path()).collect();
    let edits: BTreeMap<String, String> = sources
        .into_par_iter()
        .filter_map(|src| {
            let key = src.to_string_lossy().into_owned();
            let text = match inner.as_ref().and_then(|m| m.load(&key)) {
                Some(Ok(t)) => t,
                Some(Err(_)) => return None,
                None => std::fs::read_to_string(src).ok()?,
            };
            run.parsed(src, &text).map(|s| (key, s))
        })
        .collect();
    if !edits.is_empty() {
        app.module_source = Some(Arc::new(EditedSources { edits, inner }));
    }
}

/// Page sources AfterParse edited, over the build's other module sources.
#[derive(Debug)]
struct EditedSources {
    edits: BTreeMap<String, String>,
    inner: Option<Arc<dyn krate_bundler::ModuleSource>>,
}

impl krate_bundler::ModuleSource for EditedSources {
    fn load(&self, path: &str) -> Option<Result<String, Vec<Diagnostic>>> {
        if let Some(s) = self.edits.get(path) {
            return Some(Ok(s.clone()));
        }
        self.inner.as_ref()?.load(path)
    }
}

/// A page's name in plugin contexts, as Go's pageToOutput gives it: the
/// URL path without slashes ("." for the root, "__404" for a status page).
/// `planned.path` and `page.route` already include any `__<code>` suffix
/// from `route_path`.
fn out_name(planned: Option<&PlannedPage>, page: &Page) -> String {
    let path = planned.map_or(page.route.as_str(), |p| p.path.as_str());
    let dir = path.trim_matches('/');
    if dir.is_empty() {
        ".".into()
    } else {
        dir.to_owned()
    }
}

/// Writes plugin files and route pages into the staged output.
pub(crate) fn write_plugin_files(
    staging: &Path,
    files: Vec<(String, Vec<u8>)>,
) -> Result<(), BuildFailure> {
    for (rel, bytes) in files {
        precompress::write_atomic(&staging.join(&rel), &bytes).map_err(|e| {
            vec![Diagnostic::error(format!(
                "writing the plugin file {rel}: {e}"
            ))]
        })?;
    }
    Ok(())
}

/// The site's stylesheets concatenated in path order (AfterBuild's
/// `ctx.css`).
pub(crate) fn site_css(staging: &Path) -> String {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if e.file_name() != ".krate" {
                    walk(&p, out);
                }
            } else if p.extension().is_some_and(|x| x == "css") {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    walk(staging, &mut files);
    files.sort();
    files
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .collect::<Vec<_>>()
        .join("\n")
}

impl Hooks {
    /// `<SyntaxHighlight>` with code known at build time: chroma's token
    /// markup in `<pre class="chroma">`.
    fn syntax_highlight(&self, tag: &krate_ir::ir::Builtin<'_>) -> Option<String> {
        let krate_ir::ir::BuiltinData::Code {
            lang,
            code,
            highlight,
        } = tag.data
        else {
            return None;
        };
        let code = code?.trim();
        let lines = highlight.unwrap_or("");
        let lang = lang.unwrap_or("");
        if lang.is_empty() {
            return Some(format!(
                "<pre><code>{}</code></pre>",
                krate_markdown::escape::attr(code)
            ));
        }
        let marked = self
            .highlighter
            .highlight(code, lang, lines, highlight.is_some());
        let attr = if lines.is_empty() {
            String::new()
        } else {
            format!(
                " data-highlight-lines=\"{}\"",
                krate_markdown::escape::attr(lines)
            )
        };
        Some(format!(
            "<pre class=\"chroma\"{attr}><code class=\"language-{}\">{marked}</code></pre>",
            krate_markdown::escape::attr(lang)
        ))
    }
}

/// `.krate/manifest.json` in the output: what a server needs to serve the
/// build (routes, their files and modes, fallback templates, status pages,
/// server bundles).
fn write_manifest(
    root: &Path,
    out: &Path,
    routes: &[BuiltRoute],
    app: &AppOutput,
    static_only: &[String],
) -> Result<(), BuildFailure> {
    // Borrow the route strings instead of allocating a JSON object per page.
    #[derive(serde::Serialize)]
    struct Entry<'a> {
        path: &'a str,
        file: &'a str,
        source: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        pattern: Option<&'a str>,
        mode: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        revalidate: Option<i64>,
    }
    #[derive(serde::Serialize)]
    struct Manifest<'a> {
        version: u8,
        pages: Vec<Entry<'a>>,
        templates: Vec<Entry<'a>>,
        #[serde(flatten)]
        extra: serde_json::Value,
    }
    let mut pages = Vec::with_capacity(routes.len());
    let mut templates = Vec::new();
    let mut status = Vec::new();
    for r in routes {
        let entry = Entry {
            path: &r.path,
            file: &r.html_file,
            source: &r.source,
            pattern: r.pattern.as_deref(),
            mode: &r.mode,
            revalidate: (r.mode == "isr")
                .then(|| page_module_info(&root.join(&r.source)).revalidate),
        };
        match (r.kind, r.template) {
            (PageKind::Status(code), _) => status.push(serde_json::json!({
                "status": code,
                "dir": r.status_dir().map(|d| match crate::routes::url_of(d).as_str() {
                    "/" => "/".to_owned(),
                    d => format!("{d}/"),
                }),
                "source": r.source,
                "file": r.html_file,
                "route": r.path,
                "mode": r.mode,
            })),
            (_, true) => templates.push(entry),
            _ => pages.push(entry),
        }
    }
    let server: Vec<serde_json::Value> = app
        .server_bundles
        .iter()
        .map(|b| serde_json::json!({ "route": b.route, "file": b.file }))
        .collect();
    let mut manifest = serde_json::json!({
        "statusPages": status,
        "serverBundles": server,
        "staticOnlyRoutes": static_only,
    });

    let routes = &app.server_routes;
    if !routes.api.is_empty() {
        manifest["apiRoutes"] = routes
            .api
            .iter()
            .map(|(route, file)| {
                let mut e = serde_json::json!({ "route": route, "file": file });
                if let Some(s) = routes.max_duration.get(route) {
                    e["maxDuration"] = (*s).into();
                }
                e
            })
            .collect();
    }
    if let Some(m) = &routes.middleware {
        manifest["middleware"] = m.clone().into();
    }
    let manifest = Manifest {
        version: 1,
        pages,
        templates,
        extra: manifest,
    };
    precompress::write_atomic_with(&out.join(".krate/manifest.json"), |mut w| {
        serde_json::to_writer_pretty(&mut w, &manifest).map_err(std::io::Error::other)?;
        w.write_all(b"\n")
    })
    .map_err(|e| vec![Diagnostic::error(format!("writing the manifest: {e}"))].into())
}

/// The absolute base a feed's URLs start with: the origin and the base
/// path, unless the origin already ends with it.
fn feed_site_base(origin: &str, base_path: &str) -> String {
    let origin = origin.trim_end_matches('/');
    if base_path.is_empty() || origin.ends_with(base_path) {
        origin.to_owned()
    } else {
        format!("{origin}{base_path}")
    }
}

/// Removes files under `dir` that are not in `keep` (generated modules of
/// pages that are gone), and the directories left empty.
fn remove_stale(dir: &Path, keep: &std::collections::BTreeSet<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            remove_stale(&p, keep);
            let _ = std::fs::remove_dir(&p);
        } else if !keep.contains(&p) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

fn write_if_changed(path: &Path, text: &str) -> Result<(), BuildFailure> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    precompress::write_atomic(path, text.as_bytes()).map_err(|e| {
        vec![Diagnostic::error(format!(
            "writing {}: {e}",
            path.display()
        ))]
        .into()
    })
}

/// The build's date (YYYY-MM-DD, UTC): `SOURCE_DATE_EPOCH` when set, for
/// reproducible builds, else today.
pub fn build_day() -> String {
    let secs = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64)
        });
    site::ymd(secs)
}

/// The last commit date (YYYY-MM-DD, UTC) of every file under `dir` that
/// git knows, by path relative to `root`: one `git log` for the whole
/// directory. Empty outside a repository or without git. Paths are read
/// NUL-separated (`-z`), so names with non-ASCII characters match.
pub fn git_lastmods(root: &Path, dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let top = std::process::Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(root)
        .output();
    let Ok(top) = top else { return out };
    if !top.status.success() {
        return out;
    }
    let top = PathBuf::from(String::from_utf8_lossy(&top.stdout).trim());
    let log = std::process::Command::new("git")
        .args([
            "log",
            "-z",
            "--format=%x01%cI",
            "--name-only",
            "--no-renames",
            "--",
        ])
        .arg(dir)
        .current_dir(root)
        .output();
    let Ok(log) = log else { return out };
    let root_real = krate_diag::paths::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    for (date, files) in parse_git_log(&log.stdout) {
        for f in files {
            let abs = top.join(f);
            if let Ok(rel) = abs.strip_prefix(&root_real) {
                out.entry(rel.to_string_lossy().replace('\\', "/"))
                    .or_insert_with(|| date.clone());
            }
        }
    }
    out
}

/// `git log -z --format=%x01%cI --name-only` output: per commit, newest
/// first, its date (UTC day) and files.
fn parse_git_log(out: &[u8]) -> Vec<(String, Vec<String>)> {
    let text = String::from_utf8_lossy(out);
    let mut commits = Vec::new();
    for chunk in text.split('\u{1}').skip(1) {
        let mut parts = chunk.split('\0');
        let Some(date) = parts.next().and_then(utc_day) else {
            continue;
        };
        let files = parts
            .map(|f| f.trim_start_matches('\n'))
            .filter(|f| !f.is_empty())
            .map(str::to_owned)
            .collect();
        commits.push((date, files));
    }
    commits
}

/// The UTC day of a strict ISO 8601 time (`2026-12-17T00:30:00+02:00`
/// gives 2026-12-16).
fn utc_day(iso: &str) -> Option<String> {
    let iso = iso.trim();
    let num = |s: &str| s.parse::<i64>().ok();
    let (y, mo, d) = (
        num(iso.get(0..4)?)?,
        num(iso.get(5..7)?)?,
        num(iso.get(8..10)?)?,
    );
    let (h, mi, se) = (
        num(iso.get(11..13)?)?,
        num(iso.get(14..16)?)?,
        num(iso.get(17..19)?)?,
    );
    let zone = iso.get(19..)?;
    let offset = match zone {
        "Z" | "" => 0,
        z => {
            let sign = match z.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            sign * (num(z.get(1..3)?)? * 3600 + num(z.get(4..6)?)? * 60)
        }
    };
    let days = site::days_from_civil(y, u32::try_from(mo).ok()?, u32::try_from(d).ok()?);
    Some(site::ymd(days * 86_400 + h * 3600 + mi * 60 + se - offset))
}

/// @krate/runtime's dist: `KRATE_RUNTIME_DIST`; else, for a project
/// inside a pnpm workspace that has @krate/runtime as one of its packages
/// (Krate's own repository), that package: the compiler and its runtime
/// are developed together, and an installed release of the runtime can be
/// older than the protocol this compiler emits; else the package in the
/// project's (or an ancestor's) node_modules.
pub fn runtime_dist(root: &Path) -> Option<PathBuf> {
    if let Ok(d) = std::env::var("KRATE_RUNTIME_DIST")
        && !d.is_empty()
    {
        return Some(krate_diag::paths::native(d));
    }
    if let Some(d) = workspace_runtime(root) {
        return Some(d);
    }
    let mut dir = Some(root);
    while let Some(d) = dir {
        let dist = d.join("node_modules/@krate/runtime/dist");
        if dist.join("krate-features.json").is_file() {
            return krate_diag::paths::canonicalize(&dist).ok();
        }
        dir = d.parent();
    }
    None
}

/// The dist of a built @krate/runtime that is a package of the pnpm
/// workspace `root` is in (`pnpm-workspace.yaml` globs of the form
/// `dir/*` or `dir`).
fn workspace_runtime(root: &Path) -> Option<PathBuf> {
    let mut dir = Some(root);
    while let Some(d) = dir {
        if let Ok(text) = std::fs::read_to_string(d.join("pnpm-workspace.yaml")) {
            let mut in_packages = false;
            for line in text.lines() {
                let t = line.trim();
                if !line.starts_with(' ') && !line.starts_with('-') {
                    in_packages = t == "packages:";
                    continue;
                }
                let Some(glob) = t.strip_prefix("- ").filter(|_| in_packages) else {
                    continue;
                };
                let glob = glob.trim_matches(['\'', '"']);
                let candidates: Vec<PathBuf> = match glob.strip_suffix("/*") {
                    Some(parent) => std::fs::read_dir(d.join(parent))
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|e| e.path())
                        .collect(),
                    None => vec![d.join(glob)],
                };
                for c in candidates {
                    let is_runtime = std::fs::read_to_string(c.join("package.json"))
                        .ok()
                        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                        .is_some_and(|v| v["name"] == "@krate/runtime");
                    if is_runtime && c.join("dist/krate-features.json").is_file() {
                        return krate_diag::paths::canonicalize(c.join("dist")).ok();
                    }
                }
            }
            return None;
        }
        dir = d.parent();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_runtime_wins_over_an_installed_release() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        std::fs::write(
            ws.join("pnpm-workspace.yaml"),
            "packages:\n  - packages/*\n  - site\n",
        )
        .unwrap();
        let rt = ws.join("packages/runtime");
        std::fs::create_dir_all(rt.join("dist")).unwrap();
        std::fs::write(rt.join("package.json"), r#"{"name":"@krate/runtime"}"#).unwrap();
        std::fs::write(rt.join("dist/krate-features.json"), "{}").unwrap();
        let installed = ws.join("site/node_modules/@krate/runtime/dist");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join("krate-features.json"), "{}").unwrap();
        assert_eq!(
            workspace_runtime(&ws.join("site")),
            Some(krate_diag::paths::canonicalize(rt.join("dist")).unwrap())
        );
        // Outside a workspace the installed package is used.
        let lone = tempfile::tempdir().unwrap();
        assert_eq!(workspace_runtime(lone.path()), None);
    }

    #[test]
    fn git_dates_are_utc_days_and_paths_are_exact() {
        assert_eq!(
            utc_day("2026-12-17T00:30:00+02:00").as_deref(),
            Some("2026-12-16")
        );
        assert_eq!(
            utc_day("2026-12-31T23:30:00-01:00").as_deref(),
            Some("2027-01-01")
        );
        assert_eq!(
            utc_day("2026-03-01T12:00:00Z").as_deref(),
            Some("2026-03-01")
        );
        let log = "\u{1}2026-12-17T00:30:00+02:00\0\nsrc/pages/caf\u{e9}.tsx\0src/pages/a b.tsx\0\u{1}2026-01-02T10:00:00+00:00\0\nsrc/pages/x.tsx\0";
        assert_eq!(
            parse_git_log(log.as_bytes()),
            vec![
                (
                    "2026-12-16".to_owned(),
                    vec![
                        "src/pages/caf\u{e9}.tsx".to_owned(),
                        "src/pages/a b.tsx".to_owned()
                    ]
                ),
                ("2026-01-02".to_owned(), vec!["src/pages/x.tsx".to_owned()]),
            ]
        );
    }
}

/// Config keys the Go build reads that krate-rs accepts but does not act
/// on yet: each one set gets a warning instead of being dropped silently.
const UNSUPPORTED_CONFIG: &[(&str, &str)] = &[
    ("i18n", "localised routes are not built yet"),
    ("auth", "the auth routes are not built yet"),
    (
        "prefetch",
        "links prefetch on hover and focus; other prefetch modes are not supported yet",
    ),
];

fn unsupported_config(config: &Config, root: &Path) -> Vec<Diagnostic> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&config.to_json()) else {
        return Vec::new();
    };
    // Only what the project sets: the defaults have some of these.
    let defaults = serde_json::from_str::<serde_json::Value>(&Config::default_for(root).to_json())
        .unwrap_or_default();
    let set = |v: &serde_json::Value| match v {
        serde_json::Value::Null => false,
        serde_json::Value::Array(a) => !a.is_empty(),
        serde_json::Value::Object(o) => !o.is_empty(),
        serde_json::Value::String(s) => !s.is_empty(),
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(_) => true,
    };
    let mut out = Vec::new();
    out.extend(
        UNSUPPORTED_CONFIG
            .iter()
            .filter(|(key, _)| {
                let at = |root| {
                    key.split('.')
                        .try_fold(root, |v: &serde_json::Value, k| v.get(k))
                };
                at(&json).is_some_and(set) && at(&json) != at(&defaults)
            })
            .map(|(key, why)| {
                Diagnostic::error(format!(
                "krate.config.ts sets `{key}`, which krate-rs does not support yet; it was ignored"
            ))
            .with_severity(Severity::Warning)
            .with_span("krate.config.ts", 0, 0)
            .with_hint(*why)
            }),
    );
    out
}

/// Default upper bound on parallel page-compilation threads.
/// Each page worker holds its own oxc allocator, semantic model and IR;
/// benchmarks across 7..145-page sites show contention and RSS rising past 6
/// threads, while smaller sites perform best with fewer workers.
const DEFAULT_MAX_BUILD_THREADS: usize = 6;

/// Default upper bound on adaptive Rolldown bundler worker threads.
/// Individual bundles scale from 1 (tiny single-entry) up to 4 (large
/// multi-entry sites) via `RolldownBundler::with_adaptive_threads`.
const DEFAULT_MAX_BUNDLER_THREADS: usize = 4;

fn adaptive_build_target(pages: usize) -> usize {
    if pages <= 1 {
        1
    } else if pages <= 4 {
        2
    } else if pages <= 12 {
        pages.div_ceil(2).min(4)
    } else {
        DEFAULT_MAX_BUILD_THREADS
    }
}

fn default_build_threads(pages: usize) -> usize {
    let cap = pages.max(1);
    if let Some(configured) = std::env::var("KRATE_BUILD_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
    {
        return configured.min(cap).max(1);
    }
    let avail = std::thread::available_parallelism()
        .map_or(DEFAULT_MAX_BUILD_THREADS, |n| n.get())
        .min(DEFAULT_MAX_BUILD_THREADS);
    adaptive_build_target(pages).min(avail).min(cap).max(1)
}

fn explicit_bundler_threads(explicit: Option<usize>) -> Option<usize> {
    if let Some(n) = explicit {
        return Some(n.max(1));
    }
    std::env::var("KRATE_BUNDLER_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
}

fn default_bundler_threads(explicit: Option<usize>) -> usize {
    if let Some(n) = explicit_bundler_threads(explicit) {
        return n;
    }
    std::thread::available_parallelism()
        .map_or(DEFAULT_MAX_BUNDLER_THREADS, |n| {
            n.get().min(DEFAULT_MAX_BUNDLER_THREADS)
        })
        .max(1)
}

/// Static batches have a bounded working set. Leave the normal build and
/// large-file compression caps unchanged. Worker overrides are per stage.
fn static_threads(variable: &str, jobs: usize) -> usize {
    let available = std::thread::available_parallelism().map_or(1, usize::from);
    let requested = std::env::var(variable)
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|&n| n > 0);
    static_worker_count(available, jobs, requested)
}

fn static_worker_count(available: usize, jobs: usize, requested: Option<usize>) -> usize {
    requested.unwrap_or(available.min(16)).min(jobs).max(1)
}

#[cfg(test)]
mod llms_tests {
    #[test]
    fn batch_workers_follow_host_work_and_overrides() {
        for cores in [1, 2, 4, 8, 12, 16, 32, 64] {
            assert_eq!(super::static_worker_count(cores, 8192, None), cores.min(16));
        }
        assert_eq!(super::static_worker_count(18, 3, None), 3);
        assert_eq!(super::static_worker_count(18, 40, Some(2)), 2);
        assert_eq!(super::static_worker_count(18, 3, Some(8)), 3);
    }

    #[test]
    fn bounded_build_threads_respects_page_count_and_explicit_bundler_threads() {
        assert_eq!(super::default_build_threads(0), 1);
        assert_eq!(super::default_build_threads(1), 1);
        assert!(super::default_build_threads(3) <= 2);
        assert_eq!(super::adaptive_build_target(1), 1);
        assert_eq!(super::adaptive_build_target(4), 2);
        assert_eq!(super::adaptive_build_target(7), 4);
        assert_eq!(super::adaptive_build_target(21), 6);
        assert_eq!(super::adaptive_build_target(145), 6);
        assert_eq!(super::default_bundler_threads(Some(2)), 2);
        assert_eq!(super::default_bundler_threads(Some(0)), 1);
    }
}
