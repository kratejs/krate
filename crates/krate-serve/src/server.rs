//! The HTTP server: binding, the request pipeline and clean shutdown.
//!
//! A request goes through, in order: health checks, the base path, the
//! `trailingSlash: "never"` redirect and config redirects, middleware,
//! config rewrites, API routes, request-time pages, prerendered files and
//! finally the 404 page. Security headers and config header rules are
//! added to every response; compressible responses without a precompressed
//! sibling are compressed as they stream.

use std::convert::Infallible;
use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use hyper::body::Incoming;
use hyper::header::{self, HeaderName, HeaderValue};
use hyper::service::service_fn;
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto;
use krate_config::model::Config;
use tokio::net::TcpListener;

use crate::body::{self, Body, Response};
use crate::embedded::{self, Engines};
use crate::isr::IsrCache;
use crate::js::Js;
use crate::render::{self, PageError, PageRequest};
use crate::rules::{Pattern, RequestView, Rules};
use crate::sidecar::{Runtime, Sidecar, SidecarConfig};
use crate::site::{Resolved, Site};

/// The community plugins' ServeRequest and ServeResponse hooks (Go's
/// wirePluginServeHandlers). The contexts and results are Go's wire JSON
/// (`url`, `method`, `path`, `headers`, and `status`/`body` for a
/// response; a request result's `action` is `continue`, `rewrite` with
/// `newURL`, or `respond`).
pub trait ServeHooks: Send + Sync {
    /// The first result that is not `continue`, if any.
    fn serve_request(&self, ctx: &serde_json::Value) -> Result<Option<serde_json::Value>, String>;
    /// The response after every plugin's ServeResponse.
    fn serve_response(&self, ctx: serde_json::Value) -> Result<serde_json::Value, String>;
}

/// Renders a JSON `ImageResponse` spec to PNG bytes (wired from `krate-build::ogimage`).
pub type ImageRenderer = Arc<dyn Fn(&[u8]) -> Result<Vec<u8>, String> + Send + Sync>;

/// How a server is set up.
pub struct ServeOptions {
    /// The project root (the sidecar's working directory).
    pub root: PathBuf,
    pub config: Config,
    /// Listen address; port 0 picks a free one that browsers open.
    pub host: String,
    pub port: u16,
    /// Print one line per request.
    pub log_requests: bool,
    /// Development mode (no caching of HTML, modules re-imported on change).
    pub dev: bool,
    /// Plugin serve hooks; they run on the blocking pool.
    pub hooks: Option<Arc<dyn ServeHooks>>,
    /// Internal `ImageResponse` PNG renderer (`POST /__krate/internal/image`).
    pub image_renderer: Option<ImageRenderer>,
    /// `--mode`: which .env files the server's code gets (else KRATE_ENV,
    /// NODE_ENV, or development and production).
    pub env_mode: Option<String>,
}

/// The variables of the project's .env files, for the sidecar's
/// `process.env`. Those the shell sets are left out: they win.
fn project_env(opts: &ServeOptions) -> Vec<(String, String)> {
    let mut env = krate_config::Environ::from_process();
    if let Some(mode) = opts.env_mode.as_deref().filter(|m| !m.is_empty()) {
        env.set_shell("KRATE_ENV", mode);
    }
    if !opts.config.env_dir.is_empty() {
        env.dir = Some(opts.config.env_dir.clone());
    }
    let mode = env.mode(if opts.dev {
        "development"
    } else {
        "production"
    });
    // A file that cannot be read was reported when the config loaded.
    let files = env
        .load(&opts.root.to_string_lossy(), &mode)
        .unwrap_or_default();
    files
        .into_iter()
        .filter(|(k, _)| !env.shell.contains_key(k))
        .collect()
}

/// `trailingSlash`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slash {
    Always,
    Never,
    Ignore,
}

/// State shared by every connection.
pub struct App {
    pub site: Arc<dyn Site>,
    pub rules: Rules,
    static_route_headers: std::collections::HashMap<String, hyper::HeaderMap>,
    security: Vec<(HeaderName, HeaderValue)>,
    pub slash: Slash,
    base_path: String,
    /// The sidecar, once started (at bind when the site needs it, or later
    /// through [`App::ensure_sidecar`]).
    pub sidecar: std::sync::OnceLock<Sidecar>,
    /// How to start it (an error when `ssr.ssrRuntime` is invalid).
    sidecar_config: Result<SidecarConfig, String>,
    sidecar_start: std::sync::Mutex<()>,
    /// The engines in this process, once something runs in them.
    pub engines: std::sync::OnceLock<Engines>,
    engine_limits: embedded::Limits,
    /// The Go API host (`src/api/*.go`).
    pub go: crate::goapi::GoHost,
    /// The Rust API host (`src/api/*.rs`).
    pub rust: crate::rustapi::RustHost,
    /// The API routes compiled with scriptc.
    pub scriptc: crate::scriptcapi::ScriptcHost,
    pub isr: IsrCache,
    /// `ppr`: how long rendered runtime holes are cached.
    pub ppr: Option<Duration>,
    max_body: u64,
    middleware: Option<(PathBuf, Option<Vec<Pattern>>)>,
    public_dir: PathBuf,
    dev: bool,
    log: bool,
    seq: AtomicU64,
    hooks: Option<Arc<dyn ServeHooks>>,
    pub image_renderer: Option<ImageRenderer>,
    pub internal_secret: String,
    /// The key flash cookies are sealed with.
    flash_secret: String,
    /// `cors`, when enabled.
    cors: Option<crate::cors::Cors>,
    /// `server.trustProxy`: X-Forwarded-* from the client are kept.
    trust_proxy: bool,
    /// `compat.userAgent` in hybrid mode: documents vary on the user agent.
    ua_docs: bool,
    /// `@krate/auth`: route protection, rate limits, native cryptography.
    pub auth: crate::auth::Auth,
    /// The shared cache's invalidation channel (`cache.adapter: "redis"`).
    pub bus: Option<Arc<crate::rediscache::Bus>>,
}

impl App {
    /// The sidecar, started now if it was not (a dev page that turned
    /// request-time). Needs a tokio runtime.
    pub fn ensure_sidecar(&self) -> Result<&Sidecar, String> {
        if let Some(sc) = self.sidecar.get() {
            return Ok(sc);
        }
        let _g = self.sidecar_start.lock().expect("sidecar start");
        if let Some(sc) = self.sidecar.get() {
            return Ok(sc);
        }
        let cfg = self.sidecar_config.clone()?;
        let sc = Sidecar::start(cfg).map_err(|e| format!("starting the sidecar: {e}"))?;
        Ok(self.sidecar.get_or_init(|| sc))
    }

    /// What runs a server bundle. The sidecar starts now if nothing needed it
    /// so far; None when it cannot.
    pub fn js(&self, bundle: &std::path::Path) -> Option<Js> {
        if embedded::runs_here(bundle) {
            return self.engines().cloned().map(Js::Engines);
        }
        self.ensure_sidecar().ok().cloned().map(Js::Sidecar)
    }

    /// What runs a server action, by the path of its endpoint. One that is not
    /// there gets its 404 from either.
    pub(crate) fn action_js(&self, dir: &std::path::Path, path: &str) -> Option<Js> {
        let id = path.rsplit('/').next().unwrap_or(path);
        let files = crate::js::action_files(dir);
        match files.iter().find(|(known, _)| known == id) {
            Some((_, file)) => self.js(file),
            None if self.engines.get().is_some() => self.engines().cloned().map(Js::Engines),
            None => self.sidecar.get().cloned().map(Js::Sidecar),
        }
    }

    /// The engines, started now if they were not. Needs a tokio runtime.
    pub fn engines(&self) -> Option<&Engines> {
        let cfg = self.sidecar_config.as_ref().ok()?;
        Some(
            self.engines
                .get_or_init(|| start_engines(cfg, self.engine_limits, self.site.out_dir())),
        )
    }
}

/// Starts the engines with what the sidecar would get.
fn start_engines(cfg: &SidecarConfig, limits: embedded::Limits, out: &std::path::Path) -> Engines {
    // The sidecar inherits this process's variables.
    let mut env: std::collections::BTreeMap<String, String> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect();
    env.extend(cfg.env.iter().cloned());
    Engines::start(embedded::Options {
        cwd: krate_diag::paths::strip_verbatim(cfg.cwd.clone()),
        server_dir: krate_diag::paths::strip_verbatim(out.join(".krate")),
        env: env.into_iter().collect(),
        hot: cfg.hot,
        secret: cfg.secret.clone(),
        limits,
        log: cfg.log.clone().unwrap_or_else(|| {
            Arc::new(|line, stderr| {
                if stderr {
                    krate_diag::errln!("{line}");
                } else {
                    krate_diag::outln!("{line}");
                }
            })
        }),
        runtime: tokio::runtime::Handle::current(),
    })
}

fn security_headers(cfg: &Config) -> Vec<(HeaderName, HeaderValue)> {
    let sec = &cfg.security;
    let pick = |v: &str, def: &'static str| {
        if v.is_empty() {
            def.to_owned()
        } else {
            v.to_owned()
        }
    };
    let mut out = Vec::new();
    let mut push = |name: &'static str, v: String| {
        if v.is_empty() || krate_config::model::header_disabled(&v) {
            return;
        }
        if let Ok(v) = HeaderValue::from_str(&v) {
            out.push((HeaderName::from_static(name), v));
        }
    };
    if sec.content_type_options.unwrap_or(true) {
        push("x-content-type-options", "nosniff".into());
    }
    push("x-frame-options", pick(&sec.frame_options, "DENY"));
    push(
        "referrer-policy",
        pick(&sec.referrer_policy, "strict-origin-when-cross-origin"),
    );
    push(
        "permissions-policy",
        pick(
            &sec.permissions_policy,
            "camera=(), microphone=(), geolocation=()",
        ),
    );
    let mut hsts = sec.hsts.clone();
    if hsts.is_empty()
        && cfg
            .seo
            .base_url
            .to_ascii_lowercase()
            .starts_with("https://")
    {
        hsts = "max-age=31536000; includeSubDomains".into();
    }
    push("strict-transport-security", hsts);
    if cfg.csp.enabled {
        let d = cfg.csp.directive.trim();
        push(
            "content-security-policy",
            if d.is_empty() {
                "frame-ancestors 'none'".into()
            } else {
                d.to_owned()
            },
        );
    }
    out
}

/// A bound server, ready to run.
pub struct Server {
    listener: TcpListener,
    internal: TcpListener,
    app: Arc<App>,
    grace: Duration,
    /// The shared cache's invalidation channel, while it runs.
    bus_task: Option<tokio::task::JoinHandle<()>>,
}

impl Server {
    /// Binds the listeners and starts the sidecar when the site needs one.
    /// The listener is bound first, so a taken port fails before anything
    /// is started.
    pub async fn bind(opts: ServeOptions, site: Arc<dyn Site>) -> Result<Server, String> {
        let cfg = &opts.config;
        let addr = format!(
            "{}:{}",
            if opts.host.is_empty() {
                "0.0.0.0"
            } else {
                opts.host.as_str()
            },
            opts.port
        );
        let listener = listen(&addr, opts.port == 0)
            .await
            .map_err(|e| format!("listening on {addr}: {e}"))?;
        // On-demand revalidation reaches the host on a loopback-only port.
        let internal = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("listening for revalidation: {e}"))?;
        let internal_addr = internal.local_addr().map_err(|e| e.to_string())?;
        let internal_secret = crate::sidecar::random_secret();

        let mut limit_redis = None;
        let bus = if cfg.cache.adapter == "redis" {
            let mut o = crate::rediscache::parse_url(&crate::rediscache::cache_url(&cfg.cache))
                .map_err(|e| format!("cache.url: {e}"))?;
            if cfg.cache.timeout_ms > 0 {
                o.timeout = Duration::from_millis(cfg.cache.timeout_ms as u64);
            }
            let prefix = match cfg.cache.prefix.as_str() {
                "" => "krate:",
                p => p,
            };
            limit_redis = Some((o.clone(), prefix.to_owned()));
            Some(Arc::new(crate::rediscache::Bus::new(o, &cfg.cache.prefix)))
        } else {
            None
        };
        // The API routes the build compiled with scriptc; dev compiles none.
        let mut compiled = crate::scriptcapi::Plan::default();
        if cfg.ssr.api_runtime.eq_ignore_ascii_case("scriptc") {
            if opts.dev {
                krate_diag::errln!(
                    "  * ssr.apiRuntime \"scriptc\" compiles API routes in krate build; krate dev runs them on Node"
                );
            } else {
                match crate::scriptcapi::Plan::read(&opts.root) {
                    Ok(p) => compiled = p,
                    Err(e) => krate_diag::errln!(
                        "  ! API routes run on Node, not scriptc: {e}; run krate build again"
                    ),
                }
            }
        }
        let needs_sidecar = site.needs_sidecar(&|route| compiled.has(route));
        let engine_limits = embedded::Limits::read(
            // As many as the sidecar would have workers, if that is set.
            [
                cfg.ssr.renderer_workers,
                cfg.ssr.api_workers,
                cfg.ssr.node_workers,
            ]
            .into_iter()
            .max()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n > 0),
            opts.dev,
            |name| std::env::var(name).ok(),
        );
        let sidecar_config = (|| -> Result<SidecarConfig, String> {
            let runtime = Runtime::parse(cfg.ssr.sidecar_runtime())?;
            let mut env = project_env(&opts);
            env.extend([
                (
                    "KRATE_HOST_URL".to_owned(),
                    format!("http://{internal_addr}"),
                ),
                ("KRATE_INTERNAL_SECRET".to_owned(), internal_secret.clone()),
                (
                    "KRATE_ROOT".to_owned(),
                    opts.root.to_string_lossy().into_owned(),
                ),
                // The manifest with the key that seals what actions capture
                // is in this server's output, wherever that is.
                (
                    "KRATE_ACTION_DIR".to_owned(),
                    krate_diag::paths::strip_verbatim(site.out_dir().join(".krate/actions"))
                        .to_string_lossy()
                        .into_owned(),
                ),
                (
                    "KRATE_PARENT_PID".to_owned(),
                    std::process::id().to_string(),
                ),
                // ssr.rendererWorkers / apiWorkers / nodeWorkers: one
                // sidecar renders pages and runs API routes, clustered.
                (
                    "KRATE_SIDECAR_WORKERS".to_owned(),
                    [
                        cfg.ssr.renderer_workers,
                        cfg.ssr.api_workers,
                        cfg.ssr.node_workers,
                        1,
                    ]
                    .into_iter()
                    .max()
                    .unwrap_or(1)
                    .to_string(),
                ),
                (
                    "NODE_ENV".to_owned(),
                    if opts.dev {
                        "development"
                    } else {
                        "production"
                    }
                    .to_owned(),
                ),
            ]);
            if let Some(spec) = crate::rediscache::cache_env(&cfg.cache) {
                env.push(("KRATE_CACHE".to_owned(), spec));
            }
            Ok(SidecarConfig {
                runtime,
                cwd: opts.root.clone(),
                env,
                hot: opts.dev,
                secret: crate::sidecar::random_secret(),
                log: site.sidecar_log(),
                ready_timeout: Duration::from_secs(if cfg.ssr.timeout > 0 {
                    (cfg.ssr.timeout as u64 / 1000).max(5)
                } else {
                    // As long as it may take to start: the first visitor of a
                    // slow machine waits, and gets the page.
                    crate::sidecar::START_LIMIT.as_secs()
                }),
            })
        })();
        // The API hosts get the sidecar's variables (revalidation host and
        // secret) as Go gives them the server env.
        let host_env = sidecar_config
            .as_ref()
            .map(|c| c.env.clone())
            .unwrap_or_default();
        let (go, rust, scriptc) = tokio::join!(
            crate::goapi::GoHost::start(&opts.root, host_env.clone(), site.api_host_output("go")),
            crate::rustapi::RustHost::start(
                &opts.root,
                opts.dev,
                host_env.clone(),
                site.api_host_output("rust")
            ),
            crate::scriptcapi::ScriptcHost::start(
                &opts.root,
                compiled,
                host_env,
                site.api_host_output("scriptc")
            ),
        );
        let sidecar = std::sync::OnceLock::new();
        if needs_sidecar {
            let sc = Sidecar::start(sidecar_config.clone()?)
                .map_err(|e| format!("starting the sidecar: {e}"))?;
            let _ = sidecar.set(sc);
        }
        let engines = std::sync::OnceLock::new();
        if site.needs_engines() {
            let cfg = sidecar_config.as_ref().map_err(Clone::clone)?;
            let _ = engines.set(start_engines(cfg, engine_limits, site.out_dir()));
        }

        let mut gate = None;
        let runs = |m: &std::path::Path| match embedded::runs_here(m) {
            true => engines.get().cloned().map(Js::Engines),
            false => sidecar.get().cloned().map(Js::Sidecar),
        };
        let middleware = match &site.server().middleware {
            Some(m) => match (runs(m), &sidecar_config) {
                (Some(js), Ok(cfg)) => {
                    let (matcher, auth) = middleware_info(&js, m).await;
                    gate = auth.map(|d| crate::auth::gate::Gate::new(Arc::new(d), &cfg.secret));
                    Some((m.clone(), matcher))
                }
                _ => Some((m.clone(), None)),
            },
            None => None,
        };
        if middleware.is_none() && !cfg.auth.protect.is_empty() && !opts.dev {
            krate_diag::errln!(
                "  [krate] auth.protect has rules, but no middleware applies them: export auth.middleware from src/middleware.ts"
            );
        }
        let auth = crate::auth::Auth::new(
            gate,
            cfg.auth.base_path_or_default().trim_end_matches('/'),
            crate::auth::limit::Limiter::new(limit_redis),
            match cfg.server.trusted_proxies {
                _ if !cfg.server.trust_proxy => 0,
                n => usize::try_from(n).unwrap_or(1).max(1),
            },
            opts.dev,
        );
        let max_entries = if cfg.ssr.max_cache_size > 0 {
            cfg.ssr.max_cache_size as usize
        } else {
            512
        };
        let max_bytes = if cfg.ssr.cache_memory > 0 {
            (cfg.ssr.cache_memory as usize) << 20
        } else {
            64 << 20
        };
        let base = cfg.base_path.trim_end_matches('/').to_owned();
        let slash = match cfg.trailing_slash_mode() {
            "never" => Slash::Never,
            "ignore" => Slash::Ignore,
            _ => Slash::Always,
        };
        let grace = Duration::from_secs(if cfg.server.shutdown_timeout > 0 {
            cfg.server.shutdown_timeout as u64
        } else {
            10
        });
        let app = Arc::new(App {
            rules: Rules::new(&cfg.redirects, &cfg.rewrites, &cfg.headers, &base),
            static_route_headers: crate::files::static_route_headers(site.out_dir())?,
            security: security_headers(cfg),
            slash,
            base_path: base,
            sidecar,
            sidecar_config,
            sidecar_start: std::sync::Mutex::new(()),
            engines,
            engine_limits,
            go,
            rust,
            scriptc,
            isr: IsrCache::new(max_entries, max_bytes),
            ppr: cfg.ppr.then(|| {
                Duration::from_secs(if cfg.ppr_revalidate > 0 {
                    cfg.ppr_revalidate as u64
                } else {
                    60
                })
            }),
            max_body: if cfg.server.max_body_size > 0 {
                cfg.server.max_body_size as u64
            } else {
                10 << 20
            },
            middleware,
            public_dir: opts.root.join(if cfg.public_dir.is_empty() {
                "public"
            } else {
                cfg.public_dir.as_str()
            }),
            dev: opts.dev,
            log: opts.log_requests,
            seq: AtomicU64::new(0),
            hooks: opts.hooks.clone(),
            image_renderer: opts.image_renderer.clone(),
            flash_secret: crate::actions::flash_secret(&internal_secret),
            cors: crate::cors::Cors::new(&cfg.cors),
            trust_proxy: cfg.server.trust_proxy,
            ua_docs: cfg.compat.user_agent && cfg.compat.mode_or_default() == "hybrid",
            auth,
            bus,
            internal_secret,
            site,
        });
        // Other instances' revalidations reach this one through the shared
        // cache's channel.
        let bus_task = app.bus.clone().map(|bus| {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
            let weak = Arc::downgrade(&app);
            // Applies the messages; it ends when the subscription does.
            tokio::spawn(async move {
                while let Some(msg) = rx.recv().await {
                    let Some(app) = weak.upgrade() else { break };
                    crate::revalidate::on_cluster_message(&app, &msg).await;
                }
            });
            tokio::spawn(async move { bus.subscribe(tx).await })
        });
        Ok(Server {
            listener,
            internal,
            app,
            grace,
            bus_task,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.listener.local_addr().expect("bound listener")
    }

    pub fn app(&self) -> &Arc<App> {
        &self.app
    }

    /// Serves until `shutdown` resolves, then stops accepting, lets
    /// in-flight requests finish (up to `server.shutdownTimeout`, 10 s by
    /// default) and stops the sidecar.
    pub async fn run(self, shutdown: impl Future<Output = ()>) -> Result<(), String> {
        let graceful = hyper_util::server::graceful::GracefulShutdown::new();
        let builder = auto::Builder::new(TokioExecutor::new());
        let internal_app = self.app.clone();
        let internal_task = tokio::spawn(serve_internal(self.internal, internal_app));
        tokio::pin!(shutdown);
        loop {
            tokio::select! {
                conn = self.listener.accept() => {
                    let Ok((stream, peer)) = conn else { continue };
                    let _ = stream.set_nodelay(true);
                    let app = self.app.clone();
                    let svc = service_fn(move |req| {
                        let app = app.clone();
                        async move { Ok::<_, Infallible>(handle(app, req, Some(peer)).await) }
                    });
                    let conn = builder.serve_connection_with_upgrades(TokioIo::new(stream), svc);
                    let conn = graceful.watch(conn.into_owned());
                    tokio::spawn(async move {
                        let _ = conn.await;
                    });
                }
                _ = &mut shutdown => break,
            }
        }
        drop(self.listener);
        if tokio::time::timeout(self.grace, graceful.shutdown())
            .await
            .is_err()
        {
            krate_diag::errln!(
                "  [krate] requests still running after {:?}; closing them",
                self.grace
            );
        }
        internal_task.abort();
        if let Some(t) = &self.bus_task {
            t.abort();
        }
        tokio::join!(
            self.app.go.stop(),
            self.app.rust.stop(),
            self.app.scriptc.stop()
        );
        if let Some(engines) = self.app.engines.get() {
            engines.stop();
        }
        if let Some(sc) = self.app.sidecar.get() {
            sc.stop(Duration::from_secs(3)).await;
        }
        Ok(())
    }
}

/// Resolves on SIGINT or SIGTERM.
pub async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// The middleware's matcher (None runs it for every path) and, when it is
/// only `auth.middleware`, what that enforces.
async fn middleware_info(
    sc: &Js,
    bundle: &std::path::Path,
) -> (
    Option<Vec<Pattern>>,
    Option<crate::auth::describe::Descriptor>,
) {
    let Some(v) = ask_middleware(sc, bundle).await else {
        return (None, None);
    };
    let matcher = compile_matcher(&v["matcher"]);
    let auth = crate::auth::describe::Descriptor::parse(&v["auth"]);
    (matcher, auth)
}

/// None (every path) without a matcher, and with one that has a pattern
/// this server cannot read: leaving that pattern out would leave its paths
/// unguarded.
fn compile_matcher(v: &serde_json::Value) -> Option<Vec<Pattern>> {
    v.as_array()?
        .iter()
        .map(|m| {
            let p = m.as_str().and_then(Pattern::compile);
            if p.is_none() {
                krate_diag::errln!("  [krate] unsupported middleware matcher {m}: the middleware runs for every path");
            }
            p
        })
        .collect()
}

async fn ask_middleware(sc: &Js, bundle: &std::path::Path) -> Option<serde_json::Value> {
    let res = sc
        .post_json("/middleware-info", &serde_json::json!({ "bundle": bundle }))
        .await
        .ok()?;
    read_json(res.into_body()).await
}

pub(crate) async fn read_json(b: Body) -> Option<serde_json::Value> {
    use http_body_util::BodyExt;
    let bytes = http_body_util::Limited::new(b, 16 << 20)
        .collect()
        .await
        .ok()?
        .to_bytes();
    serde_json::from_slice(&bytes).ok()
}

/// The request as the pipeline sees it after rewrites.
struct Ctx {
    method: Method,
    /// HTTP/2 or later (early hints).
    h2: bool,
    /// Decoded path below the base path.
    path: String,
    query: String,
    headers: hyper::HeaderMap,
    extra: Vec<(HeaderName, HeaderValue)>,
}

impl App {
    /// The status page for `code` closest to the path of `req`, or a plain
    /// one. One under an async layout is rendered for the request; when that
    /// layout fails on a 404, the answer is the 500 page.
    pub async fn status_page(
        &self,
        code: StatusCode,
        req: &PageRequest,
        error: Option<&PageError>,
    ) -> Response {
        match self.status_page_of(code, req, error).await {
            Ok(r) => r,
            Err(e) => {
                let code = StatusCode::INTERNAL_SERVER_ERROR;
                let mut r = match self.status_page_of(code, req, Some(&e)).await {
                    Ok(r) => r,
                    Err(_) => self.status_file(code, req, Some(&e)).await,
                };
                r.headers_mut()
                    .insert("x-krate-error", HeaderValue::from_static("render"));
                r
            }
        }
    }

    async fn status_page_of(
        &self,
        code: StatusCode,
        req: &PageRequest,
        error: Option<&PageError>,
    ) -> Result<Response, PageError> {
        self.site.prepare_status(code.as_u16(), &req.path).await;
        // A missing script or image needs no page of its own.
        if (req.wants_html() || !crate::url::is_file_like(&req.path))
            && let Some(page) = self.site.status_ssr_page(code.as_u16(), &req.path)
            && let Some(res) = crate::render::render_status(self, &page, code, req, error).await?
        {
            return Ok(res);
        }
        Ok(self.status_file(code, req, error).await)
    }

    /// The status page as the build wrote it.
    async fn status_file(
        &self,
        code: StatusCode,
        req: &PageRequest,
        error: Option<&PageError>,
    ) -> Response {
        let page = match self.site.status_page(code.as_u16(), &req.path) {
            Some(f) => crate::files::read_small(&f).await,
            None => None,
        };
        let page = page.map(|b| {
            if code == StatusCode::INTERNAL_SERVER_ERROR {
                crate::render::with_digest(b, error.map_or("", |e| e.digest.as_str()))
            } else {
                b
            }
        });
        let mut r = match page {
            Some(b) => body::html(code, b),
            None if code == StatusCode::NOT_FOUND => body::text(code, "404 page not found"),
            None if code == StatusCode::INTERNAL_SERVER_ERROR => body::html(
                code,
                "<!doctype html><title>500</title><h1>Internal Server Error</h1>",
            ),
            None => body::status(code),
        };
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        r
    }

    /// The request body limit (`server.maxBodySize`).
    pub fn max_body(&self) -> u64 {
        self.max_body
    }

    pub(crate) fn dev(&self) -> bool {
        self.dev
    }

    /// The deployment base path ("" or "/docs").
    pub fn base_path(&self) -> &str {
        &self.base_path
    }

    fn cache_control(&self, url_path: &str) -> &'static str {
        if crate::files::is_hashed_asset(url_path)
            && !self
                .public_dir
                .join(url_path.trim_start_matches('/'))
                .is_file()
        {
            crate::files::IMMUTABLE
        } else if self.dev {
            "no-store"
        } else {
            "no-cache"
        }
    }
}

/// The not-found page for a request.
async fn not_found(app: &App, ctx: &Ctx, path: &str) -> Response {
    let req = PageRequest::new(&ctx.method, path, &ctx.query, &ctx.headers);
    app.status_page(StatusCode::NOT_FOUND, &req, None).await
}

async fn handle(app: Arc<App>, mut req: Request<Incoming>, peer: Option<SocketAddr>) -> Response {
    let start = Instant::now();
    crate::auth::strip_internal_headers(req.headers_mut());
    crate::cors::forwarded_headers(req.headers_mut(), peer, app.trust_proxy);
    let (cors, preflight) = match &app.cors {
        Some(c) => c.apply(req.method(), req.headers()),
        None => (Vec::new(), None),
    };
    let method = req.method().clone();
    let raw_path = req.uri().path().to_owned();
    let accept = req.headers().get(header::ACCEPT_ENCODING).cloned();
    let range = req.headers().contains_key(header::RANGE);
    let id = app.seq.fetch_add(1, Ordering::Relaxed) + 1;
    let rule_headers = {
        let host = req
            .headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        let view = RequestView {
            headers: req.headers(),
            query: req.uri().query().unwrap_or(""),
            host,
        };
        let path = crate::url::clean_path(&raw_path).unwrap_or_default();
        app.rules.headers(&path, &view)
    };
    let stamp = app.site.stamp(req.method(), req.headers());
    // ServeRequest: a plugin may answer or rewrite the path first.
    let hook_url = app.hooks.as_ref().map(|_| hook_url(&req));
    if let (Some(hooks), Some(url)) = (&app.hooks, &hook_url) {
        match serve_request_hook(hooks, &req, url).await {
            Ok(HookRequest::Respond(r)) => return r,
            Ok(HookRequest::Rewrite(p)) => {
                let q = req
                    .uri()
                    .query()
                    .map(|q| format!("?{q}"))
                    .unwrap_or_default();
                if let Ok(uri) = format!("{p}{q}").parse() {
                    *req.uri_mut() = uri;
                }
            }
            Ok(HookRequest::Continue) => {}
            Err(e) => krate_diag::errln!("  \x1b[33mServeRequest plugin error:\x1b[0m {e}"),
        }
    }
    let (res, _original, mut extra) = match preflight {
        Some(r) => (r, raw_path.clone(), Vec::new()),
        None => route(&app, req).await,
    };
    extra.extend(stamp);
    extra.extend(cors);
    // ServeResponse: complete bodies only (Go buffers what did not flush).
    let res = match (&app.hooks, &hook_url) {
        (Some(hooks), Some(url)) if !res.body().is_streamed() => {
            serve_response_hook(hooks, res, url, &method, &raw_path).await
        }
        _ => res,
    };
    let mut res = finish(
        &app,
        res,
        rule_headers,
        extra,
        accept.as_ref(),
        range,
        &method,
    );
    if let Ok(v) = HeaderValue::from_str(&format!("req-{id}")) {
        res.headers_mut().insert("x-request-id", v);
    }
    if app.log {
        krate_diag::outln!(
            "  {} {} {} {:.1?}",
            method,
            raw_path,
            res.status().as_u16(),
            start.elapsed()
        );
    }
    res
}

/// What a ServeRequest hook decided.
enum HookRequest {
    Continue,
    Rewrite(String),
    Respond(Response),
}

/// The request URL the hooks see (Go's "http://" + Host + RequestURI).
fn hook_url<B>(req: &Request<B>) -> String {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("localhost");
    let uri = req.uri().path_and_query().map_or("/", |p| p.as_str());
    format!("http://{host}{uri}")
}

/// Go's headerMap: one value per name, the first.
fn header_map(h: &hyper::HeaderMap) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for (k, v) in h {
        if m.contains_key(k.as_str()) {
            continue;
        }
        if let Ok(v) = v.to_str() {
            m.insert(canonical_header(k.as_str()), v.into());
        }
    }
    serde_json::Value::Object(m)
}

/// Go's canonical MIME header key ("x-test" is "X-Test").
fn canonical_header(k: &str) -> String {
    k.split('-')
        .map(|p| {
            let mut c = p.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + &c.as_str().to_ascii_lowercase(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join("-")
}

fn hook_headers(r: &mut Response, v: Option<&serde_json::Value>) {
    for (k, v) in v.and_then(|h| h.as_object()).into_iter().flatten() {
        if let (Ok(k), Some(Ok(v))) = (
            HeaderName::from_bytes(k.as_bytes()),
            v.as_str().map(HeaderValue::from_str),
        ) {
            r.headers_mut().insert(k, v);
        }
    }
}

async fn serve_request_hook<B>(
    hooks: &Arc<dyn ServeHooks>,
    req: &Request<B>,
    url: &str,
) -> Result<HookRequest, String> {
    let ctx = serde_json::json!({
        "url": url,
        "method": req.method().as_str(),
        "path": req.uri().path(),
        "headers": header_map(req.headers()),
    });
    let hooks = hooks.clone();
    let res = tokio::task::spawn_blocking(move || hooks.serve_request(&ctx))
        .await
        .map_err(|e| e.to_string())??;
    let Some(res) = res else {
        return Ok(HookRequest::Continue);
    };
    let s = |k: &str| res.get(k).and_then(|v| v.as_str()).unwrap_or("");
    match s("action") {
        "respond" => {
            let status = res.get("status").and_then(|v| v.as_u64()).unwrap_or(0);
            let Ok(code) = StatusCode::from_u16(status as u16) else {
                return Ok(HookRequest::Continue);
            };
            if status == 0 {
                return Ok(HookRequest::Continue);
            }
            let mut r = hyper::Response::new(Body::full(s("body").to_owned()));
            *r.status_mut() = code;
            hook_headers(&mut r, res.get("headers"));
            Ok(HookRequest::Respond(r))
        }
        "rewrite" if !s("newURL").is_empty() => Ok(HookRequest::Rewrite(s("newURL").to_owned())),
        _ => Ok(HookRequest::Continue),
    }
}

async fn serve_response_hook(
    hooks: &Arc<dyn ServeHooks>,
    res: Response,
    url: &str,
    method: &Method,
    path: &str,
) -> Response {
    use http_body::Body as _;
    use http_body_util::BodyExt;
    let (mut parts, b) = res.into_parts();
    let bytes = match b.collect().await {
        Ok(c) => c.to_bytes(),
        Err(_) => bytes::Bytes::new(),
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let ctx = serde_json::json!({
        "url": url,
        "method": method.as_str(),
        "path": path,
        "status": parts.status.as_u16(),
        "headers": header_map(&parts.headers),
        "body": text,
    });
    let hooks = hooks.clone();
    let out = tokio::task::spawn_blocking(move || hooks.serve_response(ctx)).await;
    let out = match out {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            krate_diag::errln!("  \x1b[33mServeResponse plugin error:\x1b[0m {e}");
            return hyper::Response::from_parts(parts, Body::full(bytes));
        }
        Err(e) => {
            krate_diag::errln!("  \x1b[33mServeResponse plugin error:\x1b[0m {e}");
            return hyper::Response::from_parts(parts, Body::full(bytes));
        }
    };
    if let Some(st) = out.get("status").and_then(|v| v.as_u64())
        && let Ok(code) = StatusCode::from_u16(st as u16)
    {
        parts.status = code;
    }
    let body = out.get("body").and_then(|v| v.as_str()).unwrap_or("");
    let body = if body == text {
        bytes
    } else {
        bytes::Bytes::from(body.to_owned())
    };
    parts.headers.remove(header::CONTENT_LENGTH);
    let mut r = hyper::Response::from_parts(parts, Body::full(body));
    hook_headers(&mut r, out.get("headers"));
    // The headers map holds the original Content-Length.
    let len = r.body().size_hint().exact().unwrap_or(0);
    if let Ok(v) = HeaderValue::from_str(&len.to_string()) {
        r.headers_mut().insert(header::CONTENT_LENGTH, v);
    }
    r
}

/// Adds security and rule headers and compresses the body when it helps.
fn finish(
    app: &App,
    mut res: Response,
    rule_headers: Vec<(String, String)>,
    extra: Vec<(HeaderName, HeaderValue)>,
    accept: Option<&HeaderValue>,
    range: bool,
    method: &Method,
) -> Response {
    let h = res.headers_mut();
    for (k, v) in &app.security {
        h.insert(k.clone(), v.clone());
    }
    for (k, v) in extra {
        if k == header::SET_COOKIE || k == header::VARY {
            h.append(k, v);
        } else {
            h.insert(k, v);
        }
    }
    let immutable = h
        .get(header::CACHE_CONTROL)
        .is_some_and(|v| v.as_bytes() == crate::files::IMMUTABLE.as_bytes());
    for (k, v) in rule_headers {
        let (Ok(k), Ok(v)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(&v),
        ) else {
            continue;
        };
        if k == header::CACHE_CONTROL && immutable {
            continue;
        }
        h.insert(k, v);
    }
    crate::compress::maybe_compress(res, accept, range, method)
}

fn method_not_allowed(allow: &'static str) -> Response {
    let mut r = body::text(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
    r.headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static(allow));
    r
}

fn page_method_ok(method: &Method) -> Result<(), Response> {
    match *method {
        Method::GET | Method::HEAD => Ok(()),
        Method::OPTIONS => {
            let mut r = hyper::Response::builder()
                .status(StatusCode::NO_CONTENT)
                .body(Body::empty())
                .expect("valid response");
            r.headers_mut().insert(
                header::ALLOW,
                HeaderValue::from_static("GET, HEAD, OPTIONS"),
            );
            Err(r)
        }
        _ => Err(method_not_allowed("GET, HEAD")),
    }
}

/// The 301 `trailingSlash: "always"` sends a directory URL without its slash
/// to. Relative, so it stays right under a base path.
fn slash_redirect(path: &str, query: &str) -> Response {
    let last = path.rsplit('/').next().unwrap_or("");
    let mut target = format!("./{}/", crate::url::encode_segment(last));
    if !query.is_empty() {
        target.push('?');
        target.push_str(query);
    }
    body::redirect(StatusCode::MOVED_PERMANENTLY, &target)
}

async fn route(
    app: &Arc<App>,
    req: Request<Incoming>,
) -> (Response, String, Vec<(HeaderName, HeaderValue)>) {
    let raw_path = req.uri().path().to_owned();
    if raw_path != "/healthz" && raw_path != "/readyz" {
        match app.site.intercept(req) {
            crate::site::Intercept::Answer(f) => return (f.await, raw_path, Vec::new()),
            crate::site::Intercept::Pass(r) => return route_pipeline(app, r).await,
        }
    }
    route_pipeline(app, req).await
}

async fn route_pipeline(
    app: &Arc<App>,
    req: Request<Incoming>,
) -> (Response, String, Vec<(HeaderName, HeaderValue)>) {
    let (parts, incoming) = req.into_parts();
    let raw_path = parts.uri.path().to_owned();
    let query = parts.uri.query().unwrap_or("").to_owned();
    match raw_path.as_str() {
        "/healthz" => return (body::text(StatusCode::OK, "ok"), raw_path, Vec::new()),
        "/readyz" => {
            let ready = match app.sidecar.get() {
                Some(sc) => tokio::time::timeout(Duration::from_millis(200), sc.port())
                    .await
                    .is_ok_and(|r| r.is_ok()),
                None => true,
            };
            let r = if ready {
                body::text(StatusCode::OK, "ready")
            } else {
                body::text(StatusCode::SERVICE_UNAVAILABLE, "not ready")
            };
            return (r, raw_path, Vec::new());
        }
        _ => {}
    }
    // Krate's server-only output is not part of the site: a plain 404,
    // as Go's server answers it (not the site's not-found page).
    if internal_output_path(&raw_path) {
        let mut r = body::text(StatusCode::NOT_FOUND, "404 page not found");
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return (r, raw_path, Vec::new());
    }
    let Some(mut path) = crate::url::clean_path(&raw_path) else {
        return (body::status(StatusCode::BAD_REQUEST), raw_path, Vec::new());
    };
    if !app.base_path.is_empty() {
        let base = app.base_path.as_str();
        if path == base {
            path = "/".into();
        } else if let Some(rest) = path.strip_prefix(base).filter(|r| r.starts_with('/')) {
            path = rest.to_owned();
        } else {
            let req = PageRequest::new(&parts.method, &path, "", &parts.headers);
            let r = app.status_page(StatusCode::NOT_FOUND, &req, None).await;
            return (r, raw_path, Vec::new());
        }
    }
    let original = path.clone();
    let host = parts
        .headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
        .to_owned();

    // trailingSlash "never": any URL ending in "/" goes to its slashless form.
    if app.slash == Slash::Never
        && path.len() > 1
        && path.ends_with('/')
        && !path.starts_with("/__krate")
    {
        let mut target = format!("{}{}", app.base_path, raw_path.trim_end_matches('/'));
        target = format!("/{}", target.trim_start_matches(['/', '\\']));
        if !query.is_empty() {
            target.push('?');
            target.push_str(&query);
        }
        return (
            body::redirect(StatusCode::PERMANENT_REDIRECT, &target),
            original,
            Vec::new(),
        );
    }
    {
        let view = RequestView {
            headers: &parts.headers,
            query: &query,
            host: &host,
        };
        let full = format!("{}{}", app.base_path, path);
        if let Some(r) = app.rules.redirect(&full, &view) {
            let code = StatusCode::from_u16(r.status).unwrap_or(StatusCode::FOUND);
            return (body::redirect(code, &r.location), original, Vec::new());
        }
    }
    if crate::files::has_hidden_segment(&path) {
        let req = PageRequest::new(&parts.method, &path, &query, &parts.headers);
        let r = app.status_page(StatusCode::NOT_FOUND, &req, None).await;
        return (r, original, Vec::new());
    }

    let mut ctx = Ctx {
        h2: parts.version >= hyper::Version::HTTP_2,
        method: parts.method.clone(),
        path,
        query,
        headers: parts.headers,
        extra: Vec::new(),
    };

    if let Some(r) = app
        .auth
        .limit_request(app, &ctx.method, &ctx.path, &mut ctx.headers)
        .await
    {
        return (r, original, Vec::new());
    }

    let mut protected = false;
    if let Some((bundle, matcher)) = &app.middleware
        && matcher
            .as_ref()
            .is_none_or(|m| m.iter().any(|p| p.matches(&ctx.path).is_some()))
    {
        let answer = match &app.auth.gate() {
            Some(gate) => auth_gate(app, gate, bundle, &mut ctx, &mut protected).await,
            None => run_middleware(app, bundle, &mut ctx).await,
        };
        if let Some(r) = answer {
            let extra = std::mem::take(&mut ctx.extra);
            return (r, original, extra);
        }
    }

    if app.rules.has_rewrites() {
        let view = RequestView {
            headers: &ctx.headers,
            query: &ctx.query,
            host: &host,
        };
        if let Some(dest) = app.rules.rewrite(&ctx.path, &view)
            && dest.starts_with('/')
        {
            let (p, q) = dest.split_once('?').unwrap_or((&dest, ""));
            if let Some(clean) = crate::url::clean_path(p) {
                ctx.path = clean;
                if !q.is_empty() {
                    ctx.query = if ctx.query.is_empty() {
                        q.to_owned()
                    } else {
                        format!("{q}&{}", ctx.query)
                    };
                }
            }
        }
    }

    let mut res = dispatch(app, &mut ctx, incoming).await;
    if protected && !ctx.path.starts_with("/api/") {
        keep_private(&mut res);
    }
    let extra = std::mem::take(&mut ctx.extra);
    (res, original, extra)
}

async fn dispatch(app: &Arc<App>, ctx: &mut Ctx, incoming: Incoming) -> Response {
    if let Some(dir) = &app.site.server().actions
        && ctx.path.starts_with(crate::actions::PREFIX)
    {
        let req = crate::actions::ActionRequest {
            method: &ctx.method,
            path: &ctx.path,
            query: &ctx.query,
            headers: &ctx.headers,
        };
        return crate::actions::handle(app, req, dir, incoming).await;
    }
    // A page request after a native action form post: the page carries the
    // action's returned state.
    if ctx.method == Method::GET
        && !ctx.path.starts_with("/__krate")
        && (!crate::url::is_file_like(&ctx.path) || ctx.path.ends_with(".html"))
        && let Some(f) = crate::actions::request_flash(&ctx.headers, &app.flash_secret)
    {
        crate::actions::strip_for_flash(&mut ctx.headers);
        let r = Box::pin(dispatch_page(app, ctx, incoming)).await;
        return crate::actions::with_flash(r, &f).await;
    }
    dispatch_page(app, ctx, incoming).await
}

async fn dispatch_page(app: &Arc<App>, ctx: &mut Ctx, incoming: Incoming) -> Response {
    let path = ctx.path.clone();
    if app.ua_docs && crate::ua::is_html_doc(&path) {
        // The document varies on the user agent (not hashed assets).
        ctx.extra
            .push((header::VARY, HeaderValue::from_static("User-Agent")));
        ctx.extra
            .push((header::VARY, HeaderValue::from_static("Sec-CH-UA")));
        ctx.extra.push((
            HeaderName::from_static("accept-ch"),
            HeaderValue::from_static("Sec-CH-UA"),
        ));
        let get = |n: header::HeaderName| {
            ctx.headers
                .get(n)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_owned()
        };
        let kind = if crate::ua::prefers_legacy(
            &get(header::USER_AGENT),
            &get(HeaderName::from_static("sec-ch-ua")),
        ) {
            "legacy"
        } else {
            "modern"
        };
        if matches!(ctx.method, Method::GET | Method::HEAD)
            && let Some(root) = app.site.doc_root()
            && let Some(f) = crate::ua::sibling(root, &path, kind)
            && let Some(b) = crate::files::read_small(&f).await
        {
            let mut r = body::html(StatusCode::OK, b);
            r.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            return r;
        }
    }
    let prepared = app
        .site
        .prepare(&crate::site::Prepare {
            method: &ctx.method,
            path: &path,
            headers: &ctx.headers,
        })
        .await;
    if let Some(r) = prepared {
        return r;
    }
    if path.starts_with("/api/") || path == "/api" {
        // The most specific Rust route comes before what the other
        // languages have for the path.
        if let Some(r) = app.rust.find(&path) {
            let rank = r.rank();
            let js = app.site.server().api_route(&path);
            let js = js.map(|(route, ..)| krate_config::route_order::pattern_rank(route));
            if js.is_none_or(|x| rank < x) && app.go.rank(&path).is_none_or(|x| rank < x) {
                return rust_api(app, ctx, &r, incoming).await;
            }
        }
        // Go API routes come first (Go's precedence), then a Go-only path
        // answers the methods it does not define with 405 and Allow.
        if app.go.active() {
            let g = &app.go;
            if g.matches(ctx.method.as_str(), &path) {
                return g
                    .proxy(
                        &ctx.method,
                        &crate::url::request_target(&ctx.path, &ctx.query),
                        &ctx.headers,
                        Body::limited(incoming, app.max_body),
                    )
                    .await;
            }
            if app.site.server().api_route(&path).is_none()
                && let Some(allowed) = g.allowed(&path)
                && let Some(r) = crate::goapi::method_response(&ctx.method, &allowed)
            {
                return r;
            }
        }
        if let Some((route, bundle, params)) = app.site.server().api_route(&path) {
            let budget = app
                .site
                .server()
                .max_duration
                .get(route)
                .map_or_else(api_timeout, |s| Duration::from_secs(*s));
            if app.scriptc.has(route) {
                return scriptc_api(app, ctx, route, incoming, budget).await;
            }
            return proxy_api(app, ctx, bundle.to_path_buf(), params, incoming, budget).await;
        }
        if app.site.resolve(&path).is_none() {
            let mut r = body::json(
                StatusCode::NOT_FOUND,
                &serde_json::json!({ "error": "API Route Not Found" }),
            );
            r.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return r;
        }
    }
    // An exact static GET (including an extensionless one) precedes a
    // dynamic SSR pattern and its page-only trailing-slash redirect.
    let route_headers = app.static_route_headers.get(path.trim_end_matches('/'));
    let file_like = crate::url::is_file_like(&path);
    if route_headers.is_none()
        && !file_like
        && let Some((page, params)) = app.site.page(&path)
    {
        if let Err(r) = page_method_ok(&ctx.method) {
            return r;
        }
        if app.slash == Slash::Always && !path.ends_with('/') {
            return slash_redirect(&path, &ctx.query);
        }
        let req = PageRequest::new(&ctx.method, &path, &ctx.query, &ctx.headers);
        // Early hints: hyper cannot send a 103, so on HTTP/2 document
        // requests the page's preloads go on the response, whose headers
        // leave before a streamed body.
        let hints = (ctx.h2
            && ctx.method == Method::GET
            && ctx
                .headers
                .get(header::ACCEPT)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|a| a.contains("text/html")))
        .then(|| app.site.shell(&page).ok())
        .flatten()
        .map(|s| crate::shell::early_hints(s.text()));
        let mut res = render::serve_page(app, page, params, req).await;
        for link in hints.unwrap_or_default() {
            if let Ok(v) = HeaderValue::from_str(&link) {
                res.headers_mut().append(header::LINK, v);
            }
        }
        return res;
    }
    match app.site.resolve(&path) {
        Some(Resolved::File(f)) => {
            if let Err(r) = page_method_ok(&ctx.method) {
                return r;
            }
            if path == "/404" || path == "/404/" || path == "/404.html" {
                return not_found(app, &ctx, &path).await;
            }
            let cc = app.cache_control(&path);
            crate::files::serve_file_with_headers(&ctx.method, &ctx.headers, &f, cc, route_headers)
                .await
        }
        Some(Resolved::DirIndex(f)) => {
            if let Err(r) = page_method_ok(&ctx.method) {
                return r;
            }
            if app.slash == Slash::Always {
                return slash_redirect(&path, &ctx.query);
            }
            let cc = app.cache_control(&path);
            crate::files::serve_file(&ctx.method, &ctx.headers, &f, cc).await
        }
        Some(Resolved::Template(f, params)) if !app.site.closed_route(&path) => {
            if let Err(r) = page_method_ok(&ctx.method) {
                return r;
            }
            if app.slash == Slash::Always && !path.ends_with('/') {
                return slash_redirect(&path, &ctx.query);
            }
            match crate::files::read_small(&f).await {
                Some(b) => {
                    let html = krate_diag::params::fill(&String::from_utf8_lossy(&b), &params);
                    let mut r = body::html(StatusCode::OK, html);
                    r.headers_mut()
                        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
                    if ctx.method == Method::HEAD {
                        *r.body_mut() = Body::empty();
                    }
                    r
                }
                None => not_found(app, &ctx, &path).await,
            }
        }
        _ => {
            if app.slash == Slash::Always
                && !path.ends_with('/')
                && !file_like
                && !path.starts_with("/api")
                && !path.starts_with("/__krate")
                && matches!(ctx.method, Method::GET | Method::HEAD)
                && path != "/404"
            {
                // Unknown URLs 404 at their canonical form.
                return slash_redirect(&path, &ctx.query);
            }
            not_found(app, &ctx, &path).await
        }
    }
}

/// Request headers never passed to the sidecar from the client.
pub(crate) fn forwardable(name: &HeaderName) -> bool {
    let n = name.as_str();
    if crate::auth::is_internal_header(n) {
        // The server's own: a client's copy was removed on arrival.
        return true;
    }
    !(n.starts_with("x-krate-")
        || n == "x-middleware-subrequest"
        || n == "connection"
        || n == "keep-alive"
        || n == "transfer-encoding"
        || n == "upgrade"
        || n == "proxy-connection"
        || n == "te")
}

/// The request budget of API routes without `maxDuration`
/// (`KRATE_API_TIMEOUT_MS`, 30 s by default, as Go's sidecar).
fn api_timeout() -> Duration {
    std::env::var("KRATE_API_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|ms| *ms > 0)
        .map_or(Duration::from_secs(30), Duration::from_millis)
}

/// The URL of a request as its API handler sees it.
fn api_url(ctx: &Ctx) -> String {
    let host = ctx
        .headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("localhost");
    let scheme = ctx
        .headers
        .get("x-forwarded-proto")
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|s| s.eq_ignore_ascii_case("https"))
        .map_or("http", |_| "https");
    let path = crate::url::path_in_url(&ctx.path);
    if ctx.query.is_empty() {
        format!("{scheme}://{host}{path}")
    } else {
        format!("{scheme}://{host}{path}?{}", ctx.query)
    }
}

async fn proxy_api(
    app: &Arc<App>,
    ctx: &Ctx,
    bundle: PathBuf,
    params: crate::site::Params,
    incoming: Incoming,
    budget: Duration,
) -> Response {
    let Some(js) = app.js(&bundle) else {
        return body::status(StatusCode::SERVICE_UNAVAILABLE);
    };
    if declares_too_much(app, ctx) {
        return too_large();
    }
    let url = api_url(ctx);
    let params: serde_json::Map<String, serde_json::Value> =
        params.into_iter().map(|(k, v)| (k, v.into())).collect();
    let mut b = Request::builder().method(ctx.method.clone());
    for (k, v) in &ctx.headers {
        if forwardable(k) {
            b = b.header(k, v);
        }
    }
    b = b
        .header(
            "x-krate-api-bundle",
            crate::sidecar::header_text(&bundle.to_string_lossy()),
        )
        .header(
            "x-krate-api-params",
            crate::sidecar::header_text(&serde_json::Value::Object(params).to_string()),
        )
        .header("x-krate-url", crate::sidecar::header_text(&url));
    let req = match b.body(Body::limited(incoming, app.max_body)) {
        Ok(r) => r,
        Err(_) => return body::status(StatusCode::BAD_REQUEST),
    };
    // The budget is the handler's: a sidecar that still starts, which a slow
    // machine takes long for, does not use it up.
    if let Err(e) = js.ready().await {
        krate_diag::errln!("  [krate] API sidecar unavailable: {e}");
        return unavailable();
    }
    // A handler still running at its budget is answered 504; dropping the
    // call closes the sidecar connection, which aborts the handler's signal.
    let Ok(sent) = tokio::time::timeout(budget, js.send("/api", req)).await else {
        return over_budget(ctx, budget);
    };
    match sent {
        Ok(res) => res,
        Err(e) => {
            krate_diag::errln!("  [krate] API sidecar unavailable: {e}");
            unavailable()
        }
    }
}

/// Whether the request says that its body is over `server.maxBodySize`.
fn declares_too_much(app: &App, ctx: &Ctx) -> bool {
    ctx.headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|len| len > app.max_body)
}

fn too_large() -> Response {
    body::json(
        StatusCode::PAYLOAD_TOO_LARGE,
        &serde_json::json!({ "error": "Payload Too Large" }),
    )
}

fn unavailable() -> Response {
    let mut r = body::json(
        StatusCode::SERVICE_UNAVAILABLE,
        &serde_json::json!({ "error": "Service Unavailable" }),
    );
    r.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    r
}

fn over_budget(ctx: &Ctx, budget: Duration) -> Response {
    krate_diag::errln!(
        "  [krate] API route exceeded its request budget of {}s (maxDuration or KRATE_API_TIMEOUT_MS): {} {}",
        budget.as_secs_f64(),
        ctx.method,
        ctx.path
    );
    let mut r = body::json(
        StatusCode::GATEWAY_TIMEOUT,
        &serde_json::json!({ "error": "Gateway Timeout" }),
    );
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Sends a request to the Rust API host, streaming both ways.
async fn rust_api(
    app: &Arc<App>,
    ctx: &Ctx,
    route: &crate::rustapi::Route,
    incoming: Incoming,
) -> Response {
    use crate::apihost::SendError;
    use crate::rustapi::{PARAMS_HEADER, ROUTE_HEADER, SECRET_HEADER, params_header};
    if let Some(allowed) = route.refuses(&ctx.method)
        && let Some(r) = crate::goapi::method_response(&ctx.method, &allowed)
    {
        return r;
    }
    if declares_too_much(app, ctx) {
        return too_large();
    }
    let mut body = Body::limited(incoming, app.max_body);
    // A host that exited a moment ago is started again: a request it has not
    // seen goes to the next one.
    let mut again = true;
    loop {
        let (host, route, params) = match app.rust.live(&ctx.path).await {
            Ok(l) => l,
            Err(e) if app.dev => {
                return body::json(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &serde_json::json!({ "error": e }),
                );
            }
            Err(e) => {
                krate_diag::errln!("  [krate] {} {}: {e}", ctx.method, ctx.path);
                return unavailable();
            }
        };
        let mut b = Request::builder()
            .method(ctx.method.clone())
            .uri(crate::url::request_target(&ctx.path, &ctx.query));
        for (k, v) in &ctx.headers {
            if forwardable(k) && !crate::auth::is_internal_header(k.as_str()) {
                b = b.header(k, v);
            }
        }
        b = b
            .header(SECRET_HEADER, app.rust.secret())
            .header(ROUTE_HEADER, route.id)
            .header(PARAMS_HEADER, params_header(&params));
        let Ok(req) = b.body(body) else {
            return body::status(StatusCode::BAD_REQUEST);
        };
        // Dropping the call closes the connection, which drops the handler.
        let budget = route
            .spec
            .max_duration
            .map_or_else(api_timeout, Duration::from_secs);
        let e = match tokio::time::timeout(budget, host.send(req)).await {
            Err(_) => return over_budget(ctx, budget),
            Ok(Ok(res)) => {
                let (parts, b) = res.into_parts();
                return hyper::Response::from_parts(parts, Body::incoming(b));
            }
            Ok(Err(SendError::TooLarge)) => return too_large(),
            Ok(Err(SendError::Unsent(req, e))) => {
                if std::mem::take(&mut again) && app.rust.gone(&host).await {
                    body = req.into_body();
                    continue;
                }
                e
            }
            Ok(Err(SendError::Failed(e))) => e,
        };
        krate_diag::errln!(
            "  [krate] {} {}: the Rust API host failed: {e}",
            ctx.method,
            ctx.path
        );
        return unavailable();
    }
}

/// Sends a request to the routes compiled with scriptc, streaming both ways.
async fn scriptc_api(
    app: &Arc<App>,
    ctx: &Ctx,
    route: &str,
    incoming: Incoming,
    budget: Duration,
) -> Response {
    use crate::apihost::SendError;
    use crate::scriptcapi::{ROUTE_HEADER, SECRET_HEADER, URL_HEADER};
    if declares_too_much(app, ctx) {
        return too_large();
    }
    let mut body = Body::limited(incoming, app.max_body);
    let mut again = true;
    loop {
        let host = match app.scriptc.live().await {
            Ok(h) => h,
            Err(e) => {
                krate_diag::errln!("  [krate] {} {}: {e}", ctx.method, ctx.path);
                return unavailable();
            }
        };
        let mut b = Request::builder()
            .method(ctx.method.clone())
            .uri(crate::url::request_target(&ctx.path, &ctx.query));
        for (k, v) in &ctx.headers {
            if forwardable(k) && !crate::auth::is_internal_header(k.as_str()) {
                b = b.header(k, v);
            }
        }
        b = b
            .header(SECRET_HEADER, app.scriptc.secret())
            .header(ROUTE_HEADER, crate::sidecar::header_text(route))
            .header(URL_HEADER, crate::sidecar::header_text(&api_url(ctx)));
        let Ok(req) = b.body(body) else {
            return body::status(StatusCode::BAD_REQUEST);
        };
        // Dropping the call closes the connection, which aborts the handler's
        // signal.
        let e = match tokio::time::timeout(budget, host.send(req)).await {
            Err(_) => return over_budget(ctx, budget),
            Ok(Ok(res)) => {
                let (parts, b) = res.into_parts();
                return hyper::Response::from_parts(parts, Body::incoming(b));
            }
            Ok(Err(SendError::TooLarge)) => return too_large(),
            Ok(Err(SendError::Unsent(req, e))) => {
                if std::mem::take(&mut again) && app.scriptc.gone(&host).await {
                    body = req.into_body();
                    continue;
                }
                e
            }
            Ok(Err(SendError::Failed(e))) => e,
        };
        krate_diag::errln!(
            "  [krate] {} {}: the scriptc API host failed: {e}",
            ctx.method,
            ctx.path
        );
        return unavailable();
    }
}

/// The URL middleware sees. None when the Host header is not a host: what
/// it adds would stand in the way of the path that is served.
fn middleware_url(app: &App, ctx: &Ctx) -> Option<String> {
    let host = ctx
        .headers
        .get(header::HOST)
        .map_or(Some("localhost"), |h| h.to_str().ok())
        .filter(|h| crate::url::is_host(h))?;
    let scheme = crate::cors::scheme(&ctx.headers);
    let path = crate::url::path_in_url(&ctx.path);
    let mut url = format!("{scheme}://{host}{}{path}", app.base_path);
    if !ctx.query.is_empty() {
        url.push('?');
        url.push_str(&ctx.query);
    }
    Some(url)
}

/// Applies `protect` rules without the sidecar where that gives the answer
/// the middleware would; else runs the middleware.
async fn auth_gate(
    app: &Arc<App>,
    gate: &crate::auth::gate::Gate,
    bundle: &std::path::Path,
    ctx: &mut Ctx,
    protected: &mut bool,
) -> Option<Response> {
    use crate::auth::gate::{GateRequest, Verdict};
    let Some(url) = middleware_url(app, ctx).and_then(|u| url::Url::parse(&u).ok()) else {
        return Some(body::status(StatusCode::BAD_REQUEST));
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let checked = gate.check(
        &GateRequest {
            url: &url,
            path: &ctx.path,
            headers: &ctx.headers,
        },
        now,
    );
    *protected = checked.protected;
    if let Some(v) = checked.session {
        ctx.headers.insert(crate::auth::SESSION_HEADER, v);
    }
    match checked.verdict {
        Verdict::Pass => None,
        Verdict::Answer(r) => Some(r),
        Verdict::Script => run_middleware(app, bundle, ctx).await,
    }
}

/// Keeps a protected page out of shared caches, which would hand it to the
/// next visitor without asking.
fn keep_private(res: &mut Response) {
    let h = res.headers_mut();
    let private = h
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("no-store") || v.contains("private"));
    if !private {
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-cache"),
        );
    }
}

/// Runs the middleware; a response when it answers the request itself.
/// Fails closed (5xx) whenever middleware is configured and cannot execute,
/// so auth/gate middleware is never silently bypassed.
async fn run_middleware(
    app: &Arc<App>,
    bundle: &std::path::Path,
    ctx: &mut Ctx,
) -> Option<Response> {
    let Some(js) = app.js(bundle) else {
        krate_diag::errln!("  [krate] middleware unavailable: sidecar not running");
        return Some(body::status(StatusCode::SERVICE_UNAVAILABLE));
    };
    let Some(url) = middleware_url(app, ctx) else {
        return Some(body::status(StatusCode::BAD_REQUEST));
    };
    let headers: Vec<(String, String)> = ctx
        .headers
        .iter()
        .filter(|(k, _)| forwardable(k))
        .filter_map(|(k, v)| Some((k.as_str().to_owned(), v.to_str().ok()?.to_owned())))
        .collect();
    let body = serde_json::json!({
        "bundle": bundle,
        "url": url,
        "method": ctx.method.as_str(),
        "headers": headers,
    });
    let res = match js.post_json("/middleware", &body).await {
        Ok(r) => r,
        Err(e) => {
            krate_diag::errln!("  [krate] middleware unavailable: {e}");
            return Some(body::status(StatusCode::SERVICE_UNAVAILABLE));
        }
    };
    let status = res.status();
    let Some(v) = read_json(res.into_body()).await else {
        krate_diag::errln!("  [krate] middleware returned invalid response (HTTP {status})");
        return Some(body::status(StatusCode::INTERNAL_SERVER_ERROR));
    };
    if !status.is_success() || v["error"].is_string() {
        let msg = v["error"].as_str().unwrap_or("middleware failed");
        krate_diag::errln!("  [krate] middleware error (HTTP {status}): {msg}");
        return Some(
            app.status_page(
                StatusCode::INTERNAL_SERVER_ERROR,
                &PageRequest::new(&ctx.method, &ctx.path, &ctx.query, &ctx.headers),
                None,
            )
            .await,
        );
    }
    let pairs = |key: &str| -> Vec<(HeaderName, HeaderValue)> {
        v[key]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|p| {
                        let k = HeaderName::from_bytes(p[0].as_str()?.as_bytes()).ok()?;
                        let val = HeaderValue::from_str(p[1].as_str()?).ok()?;
                        Some((k, val))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let headers = pairs("headers");
    for (k, val) in pairs("requestHeaders") {
        ctx.headers.insert(k, val);
    }
    match v["action"].as_str() {
        Some("next") => {
            ctx.extra.extend(headers);
            None
        }
        Some("rewrite") => {
            ctx.extra.extend(headers);
            let dest = v["url"].as_str().unwrap_or("");
            let target = hyper::Uri::try_from(dest).ok();
            let (p, q) = match &target {
                Some(u) => (u.path().to_owned(), u.query().unwrap_or("").to_owned()),
                None => return None,
            };
            let p = p
                .strip_prefix(&app.base_path)
                .filter(|_| !app.base_path.is_empty())
                .map(str::to_owned)
                .unwrap_or(p);
            if let Some(clean) = crate::url::clean_path(&p) {
                ctx.path = clean;
                ctx.query = q;
            }
            None
        }
        Some("redirect") => {
            let code = StatusCode::from_u16(v["status"].as_u64().unwrap_or(307) as u16)
                .unwrap_or(StatusCode::TEMPORARY_REDIRECT);
            let mut r = body::redirect(code, v["location"].as_str().unwrap_or("/"));
            for (k, val) in headers {
                // The sidecar also includes the redirect target in headers.
                if k != hyper::header::LOCATION {
                    r.headers_mut().append(k, val);
                }
            }
            Some(r)
        }
        Some("respond") => {
            let code = StatusCode::from_u16(v["status"].as_u64().unwrap_or(200) as u16)
                .unwrap_or(StatusCode::OK);
            let data = {
                use base64::Engine as _;
                base64::engine::general_purpose::STANDARD
                    .decode(v["body"].as_str().unwrap_or(""))
                    .unwrap_or_default()
            };
            let mut r = hyper::Response::builder()
                .status(code)
                .body(Body::full(data))
                .expect("valid response");
            for (k, val) in headers {
                r.headers_mut().append(k, val);
            }
            Some(r)
        }
        _ => {
            krate_diag::errln!(
                "  [krate] middleware error: {}",
                v["error"].as_str().unwrap_or("unknown")
            );
            Some(
                app.status_page(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &PageRequest::new(&ctx.method, &ctx.path, &ctx.query, &ctx.headers),
                    None,
                )
                .await,
            )
        }
    }
}

/// The loopback-only internal endpoint: POST /__krate/internal/revalidate.
async fn serve_internal(listener: TcpListener, app: Arc<App>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let app = app.clone();
        tokio::spawn(async move {
            let svc = service_fn(move |req: Request<Incoming>| {
                let app = app.clone();
                async move { Ok::<_, Infallible>(crate::revalidate::handle(&app, req).await) }
            });
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), svc)
                .await;
        });
    }
}

/// Bytes of a full response body (tests and small internal answers).
pub async fn collect(b: Body) -> Bytes {
    use http_body_util::BodyExt;
    b.collect().await.map(|c| c.to_bytes()).unwrap_or_default()
}

/// Whether a request targets Krate's server-only output (`/.krate/...`), a
/// segment page's per-request shell (`/x/__404/`) or the server files
/// older builds wrote into the site root. Encoded, backslash and repeated
/// separators are normalized first.
fn internal_output_path(raw: &str) -> bool {
    let decoded = crate::url::decode(raw).replace('\\', "/");
    let mut segs: Vec<&str> = Vec::new();
    for seg in decoded.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                segs.pop();
            }
            s => segs.push(s),
        }
    }
    if segs.first() == Some(&".krate") {
        return true;
    }
    let shell = match segs.as_slice() {
        [.., last] if matches!(*last, "__401" | "__403" | "__404" | "__500") => true,
        [.., dir, "index.html"] if matches!(*dir, "__401" | "__403" | "__404" | "__500") => true,
        _ => false,
    };
    shell || segs.as_slice() == ["server-manifest.json"] || segs.first() == Some(&"api-node")
}

/// Whether browsers refuse to open a port, as other protocols have it. These are
/// the "bad ports" of the Fetch standard that a system may give out.
pub fn browsers_refuse(port: u16) -> bool {
    matches!(
        port,
        1719 | 1720 | 1723 | 2049 | 3659 | 4045 | 4190 | 5060 | 5061 | 6000 | 6566 | 6665
            ..=6669 | 6679 | 6697 | 10080
    )
}

/// Listens; with `any`, on a port that browsers open.
async fn listen(addr: &str, any: bool) -> std::io::Result<TcpListener> {
    // Those that are no good are kept until the end, or they come again.
    let mut refused = Vec::new();
    loop {
        let listener = TcpListener::bind(addr).await?;
        if !any || !browsers_refuse(listener.local_addr()?.port()) {
            return Ok(listener);
        }
        refused.push(listener);
    }
}

#[cfg(test)]
mod internal_tests {
    #[test]
    fn ports_that_browsers_refuse() {
        let some = [80, 3000, 5062, 6000, 6668, 8080, 10080, 49152];
        let refused = some.into_iter().filter(|p| super::browsers_refuse(*p));
        assert_eq!(refused.collect::<Vec<_>>(), [6000, 6668, 10080]);
    }

    #[test]
    fn an_unreadable_matcher_guards_every_path() {
        let c = |v| super::compile_matcher(&v).map(|m| m.len());
        assert_eq!(c(serde_json::json!(["/a/:path*", "/b"])), Some(2));
        assert_eq!(c(serde_json::json!(["/a", "/b/{x}"])), None);
        assert_eq!(c(serde_json::json!(["/a", 1])), None);
        assert_eq!(c(serde_json::Value::Null), None);
    }

    #[test]
    fn internal_output_paths() {
        for p in [
            "/.krate",
            "/.krate/manifest.json",
            "/%2ekrate/x",
            "/a/../.krate/x",
            "//.krate//y",
            "/x/__404/",
            "/x/__500/index.html",
            "/server-manifest.json",
            "/api-node/a.js",
        ] {
            assert!(super::internal_output_path(p), "{p}");
        }
        for p in ["/", "/about/", "/krate/x", "/.well-known/x", "/x/__4040/"] {
            assert!(!super::internal_output_path(p), "{p}");
        }
    }
}
