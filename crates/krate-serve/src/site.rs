//! What the server serves: a [`Site`] answers which page or file a URL
//! names. [`BuiltSite`] reads a finished build (`.krate/manifest.json` in
//! the output directory). The dev server (Stage 10) implements [`Site`]
//! over pages it compiles on demand, and reuses everything else.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Deserialize;

use crate::shell::Shell;
use crate::sidecar::LogSink;

/// What happened to an API host that ran.
#[derive(Clone, Debug)]
pub enum HostNews {
    /// It exited; the text says how. Another is being started.
    Exited(String),
    /// It answers again.
    Back,
}

/// Where the output of an API host goes.
#[derive(Clone, Default)]
pub struct HostOutput {
    /// Its console lines (None: this process's console).
    pub log: Option<LogSink>,
    /// Told of its news in place of a line in the log.
    pub news: Option<Arc<dyn Fn(HostNews) + Send + Sync>>,
}

/// How a request-time page renders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Rendered for every request.
    Ssr,
    /// Rendered, then cached for `revalidate` seconds and refreshed in the
    /// background (stale-while-revalidate).
    Isr,
    /// Rendered per request, flushing the shell before slow holes finish.
    Streaming,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "ssr" => Some(Mode::Ssr),
            "isr" => Some(Mode::Isr),
            "streaming" => Some(Mode::Streaming),
            _ => None,
        }
    }
}

/// The default ISR window when a page does not state one.
pub const DEFAULT_REVALIDATE: u64 = 60;

/// A page rendered at request time.
#[derive(Debug)]
pub struct Page {
    /// The route as the build names it (`/posts/[id]/`).
    pub route: String,
    pub pattern: RoutePattern,
    pub mode: Mode,
    /// ISR window in seconds.
    pub revalidate: u64,
    /// The server bundle (absolute).
    pub bundle: PathBuf,
    /// The HTML shell (absolute).
    pub shell: PathBuf,
}

/// Route parameters of a match, in route order.
pub type Params = Vec<(String, String)>;

/// One segment of a file-system route.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Seg {
    Static(String),
    Param(String),
    CatchAll(String),
    OptionalCatchAll(String),
}

/// A route such as `/posts/[id]/` or `/docs/[...slug]/`.
#[derive(Debug, Clone)]
pub struct RoutePattern {
    segs: Vec<Seg>,
    /// The pattern as written, the tie-break between equal ranks.
    text: String,
}

impl RoutePattern {
    pub fn parse(route: &str) -> RoutePattern {
        let segs = route
            .split('/')
            .filter(|s| !s.is_empty())
            .map(|s| {
                if let Some(n) = s.strip_prefix("[[...").and_then(|s| s.strip_suffix("]]")) {
                    Seg::OptionalCatchAll(n.to_owned())
                } else if let Some(n) = s.strip_prefix("[...").and_then(|s| s.strip_suffix(']')) {
                    Seg::CatchAll(n.to_owned())
                } else if let Some(n) = s.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                    Seg::Param(n.to_owned())
                } else {
                    Seg::Static(s.to_owned())
                }
            })
            .collect();
        RoutePattern {
            segs,
            text: route.to_owned(),
        }
    }

    pub fn is_dynamic(&self) -> bool {
        self.segs.iter().any(|s| !matches!(s, Seg::Static(_)))
    }

    /// The parameters when `path` (decoded, any trailing slash) matches.
    pub fn matches(&self, path: &str) -> Option<Params> {
        let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let mut params = Vec::new();
        for (i, seg) in self.segs.iter().enumerate() {
            match seg {
                Seg::Static(s) => {
                    if parts.get(i) != Some(&s.as_str()) {
                        return None;
                    }
                }
                Seg::Param(n) => params.push((n.clone(), (*parts.get(i)?).to_owned())),
                Seg::CatchAll(n) => {
                    if parts.len() <= i {
                        return None;
                    }
                    params.push((n.clone(), parts[i..].join("/")));
                    return Some(params);
                }
                Seg::OptionalCatchAll(n) => {
                    if parts.len() > i {
                        params.push((n.clone(), parts[i..].join("/")));
                    }
                    return Some(params);
                }
            }
        }
        (parts.len() == self.segs.len()).then_some(params)
    }

    /// Sort key: more specific routes first, as the dev server orders them
    /// (see [`krate_config::route_order`]).
    /// The matching order key, shared with the dev server: the rank, then
    /// the pattern text, so patterns of the same shape (route groups) are
    /// tried in Go's order.
    pub fn key(&self) -> (Vec<u8>, String) {
        (self.rank(), self.text.clone())
    }

    pub fn rank(&self) -> Vec<u8> {
        use krate_config::route_order::{RouteSegment, rank};
        rank(self.segs.iter().map(|s| match s {
            Seg::Static(_) => RouteSegment::Static,
            Seg::Param(_) => RouteSegment::Param,
            Seg::CatchAll(_) => RouteSegment::CatchAll,
            Seg::OptionalCatchAll(_) => RouteSegment::OptionalCatchAll,
        }))
    }
}

/// A file a URL resolves to without rendering.
pub enum Resolved {
    File(PathBuf),
    /// A directory URL without its trailing slash, whose index exists.
    DirIndex(PathBuf),
    /// A dynamic route's fallback template, with the URL's params.
    Template(PathBuf, Params),
}

/// A boxed future, for the hooks a site may implement.
pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// What [`Site::intercept`] did with a request.
pub enum Intercept {
    /// Not the site's: the pipeline handles it.
    Pass(hyper::Request<hyper::body::Incoming>),
    /// The site answers it (the dev server's own endpoints).
    Answer(BoxFuture<'static, crate::body::Response>),
}

/// A request about to be dispatched (see [`Site::prepare`]).
pub struct Prepare<'a> {
    pub method: &'a hyper::Method,
    /// Decoded, below the base path, after rewrites.
    pub path: &'a str,
    pub headers: &'a hyper::HeaderMap,
}

/// The routes and files a server answers. `Send + Sync`: one instance is
/// shared by every connection.
///
/// The last four methods are hooks with defaults for a finished build; the
/// dev server uses them to build pages on demand and to serve its own
/// endpoints.
pub trait Site: Send + Sync + 'static {
    /// The output directory static files are served from.
    fn out_dir(&self) -> &Path;
    /// The request-time page for a URL path, with its params.
    fn page(&self, path: &str) -> Option<(Arc<Page>, Params)>;
    /// The shell of a request-time page.
    fn shell(&self, page: &Page) -> std::io::Result<Arc<Shell>>;
    /// A prerendered page or file for a URL path.
    fn resolve(&self, path: &str) -> Option<Resolved>;
    /// Whether a dynamic route without a fallback matches the path (unknown
    /// params answer 404).
    fn closed_route(&self, path: &str) -> bool;
    /// The status page (404, 500) closest to a path.
    fn status_page(&self, code: u16, path: &str) -> Option<PathBuf>;

    /// The request-time page for a status page when it renders via SSR.
    fn status_ssr_page(&self, _code: u16, _path: &str) -> Option<Arc<Page>> {
        None
    }

    /// Ensures the status page for `code` at `path` is built (dev mode).
    fn prepare_status<'a>(&'a self, _code: u16, _path: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    /// Where prerendered documents and their user-agent siblings are.
    fn doc_root(&self) -> Option<&Path> {
        None
    }
    /// Every request-time page (for revalidation by pattern or layout).
    fn pages(&self) -> Vec<Arc<Page>>;
    /// API routes, middleware and actions the sidecar serves.
    fn server(&self) -> &ServerParts;

    /// Where the sidecar's console lines go (None: this process's console).
    fn sidecar_log(&self) -> Option<crate::sidecar::LogSink> {
        None
    }

    /// Where the output of an API host goes, by its language (`go`, `rust`).
    fn api_host_output(&self, _language: &str) -> HostOutput {
        Default::default()
    }

    /// Whether the server starts the JavaScript sidecar.
    fn needs_sidecar(&self, compiled: &dyn Fn(&str) -> bool) -> bool {
        self.runtimes(compiled).0
    }

    /// Whether the server starts the engines in its own process.
    fn needs_engines(&self) -> bool {
        self.runtimes(&|_| false).1
    }

    /// Whether some server code runs in the sidecar, and whether some runs in
    /// the server's own process. The API routes that `compiled` knows run in
    /// neither.
    fn runtimes(&self, compiled: &dyn Fn(&str) -> bool) -> (bool, bool) {
        let server = self.server();
        let pages = self.pages();
        let bundles = pages.iter().map(|p| p.bundle.as_path());
        let api = server.api.iter().filter(|(_, route, _)| !compiled(route));
        let api = api.map(|(_, _, f)| f.as_path());
        let mut both =
            (server.actions.as_deref()).map_or((false, false), crate::js::action_runtimes);
        for b in bundles.chain(api).chain(server.middleware.as_deref()) {
            match crate::embedded::runs_here(b) {
                true => both.1 = true,
                false => both.0 = true,
            }
        }
        both
    }

    /// Sees every request first (after the health checks), before the base
    /// path and the rules.
    fn intercept(&self, req: hyper::Request<hyper::body::Incoming>) -> Intercept {
        Intercept::Pass(req)
    }

    /// Runs before a request is dispatched to API routes, pages and files.
    /// An answer ends the request.
    fn prepare<'a>(
        &'a self,
        _req: &'a Prepare<'a>,
    ) -> BoxFuture<'a, Option<crate::body::Response>> {
        Box::pin(std::future::ready(None))
    }

    /// Headers taken when a request arrives and added to its response.
    fn stamp(
        &self,
        _method: &hyper::Method,
        _headers: &hyper::HeaderMap,
    ) -> Vec<(hyper::header::HeaderName, hyper::header::HeaderValue)> {
        Vec::new()
    }
}

/// The server code a build produced for the sidecar.
#[derive(Debug, Default, Clone)]
pub struct ServerParts {
    /// API route bundles: `(pattern, bundle)`, most specific first.
    pub api: Vec<(RoutePattern, String, PathBuf)>,
    /// The middleware bundle and its matcher sources.
    pub middleware: Option<PathBuf>,
    /// The server action bundles (`.krate/actions`, with its manifest).
    pub actions: Option<PathBuf>,
    /// API routes' `maxDuration` budgets in seconds, by route.
    pub max_duration: std::collections::HashMap<String, u64>,
}

impl ServerParts {
    pub fn api_route(&self, path: &str) -> Option<(&str, &Path, Params)> {
        self.api
            .iter()
            .find_map(|(p, route, f)| Some((route.as_str(), f.as_path(), p.matches(path)?)))
    }
}

#[derive(Deserialize, Default)]
struct Manifest {
    #[serde(default)]
    pages: Vec<ManifestPage>,
    #[serde(default)]
    templates: Vec<ManifestPage>,
    #[serde(default, rename = "statusPages")]
    status_pages: Vec<ManifestStatus>,
    #[serde(default, rename = "serverBundles")]
    server_bundles: Vec<ManifestBundle>,
    #[serde(default, rename = "staticOnlyRoutes")]
    static_only_routes: Vec<String>,
    #[serde(default, rename = "apiRoutes")]
    api_routes: Vec<ManifestBundle>,
    #[serde(default)]
    middleware: Option<String>,
}

#[derive(Deserialize)]
struct ManifestPage {
    path: String,
    file: String,
    /// The dynamic route that listed the page.
    #[serde(default)]
    pattern: Option<String>,
    #[serde(default)]
    source: String,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    revalidate: Option<u64>,
}

#[derive(Deserialize)]
struct ManifestStatus {
    status: u16,
    #[serde(default)]
    dir: String,
    file: String,
    /// The route of its server bundle, when it is rendered per request.
    #[serde(default)]
    route: String,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    source: String,
}

/// A status page with the directory it answers for.
struct Status {
    code: u16,
    dir: String,
    /// The directory of its source.
    source: String,
    file: PathBuf,
    page: Option<Arc<Page>>,
}

#[derive(Deserialize)]
struct ManifestBundle {
    route: String,
    file: String,
    /// API routes: `export const maxDuration` in seconds.
    #[serde(default, rename = "maxDuration")]
    max_duration: u64,
}

/// A finished build in an output directory.
pub struct BuiltSite {
    out: PathBuf,
    pages: Vec<Arc<Page>>,
    /// The route rank of each page without a request-time render, by its path
    /// with the slashes trimmed.
    prerendered: HashMap<String, Vec<u8>>,
    templates: Vec<(RoutePattern, PathBuf)>,
    closed: Vec<RoutePattern>,
    status: Vec<Status>,
    /// The source directory of each page, when route groups have status pages
    /// for the same URLs.
    owners: Vec<(RoutePattern, String)>,
    server: ServerParts,
    shells: Mutex<HashMap<PathBuf, Arc<Shell>>>,
}

impl BuiltSite {
    /// The status page of the directory closest to `path`.
    fn status_of(&self, code: u16, path: &str) -> Option<&Status> {
        let mut near = self
            .status
            .iter()
            .filter(|s| s.code == code)
            .filter(|s| status_dir_matches(s.dir.trim_end_matches('/'), path));
        if self.owners.is_empty() {
            return near.next();
        }
        // The one above the page at this URL, else one outside the groups.
        let owner = self.owners.iter().find(|(p, _)| p.matches(path).is_some());
        let rank = |s: &Status| match owner {
            Some((_, dir)) if in_dir(dir, &s.source) => (2, s.source.len()),
            _ => (u8::from(!has_group(&s.source)), s.dir.len()),
        };
        let mut best = near.next()?;
        for s in near {
            if rank(s) > rank(best) {
                best = s;
            }
        }
        Some(best)
    }

    /// Reads the build in `out`. A missing manifest is a site of static
    /// files only; a corrupt one is an error (it would silently drop every
    /// request-time page).
    pub fn open(out: &Path) -> Result<BuiltSite, String> {
        let out =
            krate_diag::paths::canonicalize(out).map_err(|e| format!("{}: {e}", out.display()))?;
        let path = out.join(".krate/manifest.json");
        let manifest: Manifest = match std::fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b)
                .map_err(|e| format!("{}: corrupt build manifest: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Manifest::default(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let bundles: HashMap<&str, &str> = manifest
            .server_bundles
            .iter()
            .map(|b| (b.route.as_str(), b.file.as_str()))
            .collect();
        let mut pages = Vec::new();
        let mut prerendered = HashMap::new();
        let mut templates = Vec::new();
        for (p, template) in manifest
            .pages
            .iter()
            .map(|p| (p, false))
            .chain(manifest.templates.iter().map(|p| (p, true)))
        {
            let pattern = RoutePattern::parse(&p.path);
            match (Mode::parse(&p.mode), bundles.get(p.path.as_str())) {
                (Some(mode), Some(bundle)) => pages.push(Arc::new(Page {
                    route: p.path.clone(),
                    pattern,
                    mode,
                    revalidate: p
                        .revalidate
                        .filter(|r| *r > 0)
                        .unwrap_or(DEFAULT_REVALIDATE),
                    bundle: out.join(bundle),
                    shell: out.join(&p.file),
                })),
                _ if template => templates.push((pattern, out.join(&p.file))),
                _ => {
                    let route = p.pattern.as_deref().map(RoutePattern::parse);
                    prerendered.insert(
                        p.path.trim_matches('/').to_owned(),
                        route.unwrap_or(pattern).rank(),
                    );
                }
            }
        }
        pages.sort_by_cached_key(|p| p.pattern.key());
        templates.sort_by_cached_key(|(p, _)| p.key());
        let mut api: Vec<(RoutePattern, String, PathBuf)> = manifest
            .api_routes
            .iter()
            .map(|b| {
                (
                    RoutePattern::parse(&b.route),
                    b.route.clone(),
                    out.join(&b.file),
                )
            })
            .collect();
        api.sort_by_cached_key(|(p, _, _)| p.key());
        let mut status: Vec<Status> = manifest
            .status_pages
            .iter()
            .map(|s| Status {
                code: s.status,
                dir: s.dir.clone(),
                source: source_dir(&s.source).to_owned(),
                file: out.join(&s.file),
                page: Mode::parse(&s.mode)
                    .zip(bundles.get(s.route.as_str()))
                    .map(|(mode, bundle)| {
                        Arc::new(Page {
                            route: s.route.clone(),
                            pattern: RoutePattern::parse(&s.route),
                            mode,
                            revalidate: DEFAULT_REVALIDATE,
                            bundle: out.join(bundle),
                            shell: out.join(&s.file),
                        })
                    }),
            })
            .collect();
        // Deepest directory first.
        status.sort_by_key(|s| std::cmp::Reverse(s.dir.len()));
        let mut owners: Vec<(RoutePattern, String)> = Vec::new();
        if manifest.status_pages.iter().any(|s| has_group(&s.file)) {
            owners.extend(manifest.pages.iter().chain(&manifest.templates).map(|p| {
                let dir = source_dir(&p.source).to_owned();
                (RoutePattern::parse(&p.path), dir)
            }));
            owners.sort_by_cached_key(|(p, _)| p.key());
        }
        Ok(BuiltSite {
            server: ServerParts {
                api,
                middleware: manifest.middleware.map(|m| out.join(m)),
                actions: Some(out.join(".krate/actions"))
                    .filter(|d| d.join("manifest.json").is_file()),
                max_duration: manifest
                    .api_routes
                    .iter()
                    .filter(|b| b.max_duration > 0)
                    .map(|b| (b.route.clone(), b.max_duration))
                    .collect(),
            },
            closed: manifest
                .static_only_routes
                .iter()
                .map(|r| RoutePattern::parse(r))
                .collect(),
            out,
            pages,
            prerendered,
            templates,
            status,
            owners,
            shells: Mutex::new(HashMap::new()),
        })
    }
}

impl Site for BuiltSite {
    fn out_dir(&self) -> &Path {
        &self.out
    }

    fn page(&self, path: &str) -> Option<(Arc<Page>, Params)> {
        let (page, params) = self
            .pages
            .iter()
            .find_map(|p| Some((p, p.pattern.matches(path)?)))?;
        // A prerendered page with a more specific route answers instead.
        if page.pattern.is_dynamic() {
            let rank = page.pattern.rank();
            if self
                .prerendered
                .get(path.trim_matches('/'))
                .is_some_and(|r| *r <= rank)
                || self
                    .templates
                    .iter()
                    .take_while(|(p, _)| p.rank() < rank)
                    .any(|(p, _)| p.matches(path).is_some())
            {
                return None;
            }
        }
        Some((page.clone(), params))
    }

    fn shell(&self, page: &Page) -> std::io::Result<Arc<Shell>> {
        if let Some(s) = self.shells.lock().expect("shell cache").get(&page.shell) {
            return Ok(s.clone());
        }
        let text = std::fs::read_to_string(&page.shell)?;
        let shell = Arc::new(Shell::parse(text));
        self.shells
            .lock()
            .expect("shell cache")
            .insert(page.shell.clone(), shell.clone());
        Ok(shell)
    }

    fn resolve(&self, path: &str) -> Option<Resolved> {
        let file = crate::files::safe_join(&self.out, path)?;
        let meta = std::fs::metadata(&file).ok();
        match meta {
            Some(m) if m.is_file() => return Some(Resolved::File(file)),
            Some(m) if m.is_dir() => {
                let index = file.join("index.html");
                if index.is_file() {
                    return Some(if path.ends_with('/') {
                        Resolved::File(index)
                    } else {
                        Resolved::DirIndex(index)
                    });
                }
            }
            _ => {}
        }
        // `/about` may also be `about.html` (status pages, flat output).
        if !path.ends_with('/') && !crate::url::is_file_like(path) {
            let html = file.with_extension("html");
            if html.is_file() {
                return Some(Resolved::File(html));
            }
        }
        self.templates
            .iter()
            .find_map(|(p, f)| Some(Resolved::Template(f.clone(), p.matches(path)?)))
    }

    fn closed_route(&self, path: &str) -> bool {
        self.closed.iter().any(|p| p.matches(path).is_some())
    }

    fn status_page(&self, code: u16, path: &str) -> Option<PathBuf> {
        self.status_of(code, path)
            .map(|s| s.file.clone())
            .or_else(|| {
                let f = self.out.join(format!("{code}.html"));
                f.is_file().then_some(f)
            })
    }

    fn status_ssr_page(&self, code: u16, path: &str) -> Option<Arc<Page>> {
        self.status_of(code, path)?.page.clone()
    }

    fn pages(&self) -> Vec<Arc<Page>> {
        self.pages.clone()
    }

    fn runtimes(&self, compiled: &dyn Fn(&str) -> bool) -> (bool, bool) {
        let server = self.server();
        let pages = self.pages.iter().map(|p| p.bundle.as_path());
        let status = self.status.iter().filter_map(|s| s.page.as_deref());
        let api = server.api.iter().filter(|(_, route, _)| !compiled(route));
        let api = api.map(|(_, _, f)| f.as_path());
        let actions = server.actions.as_deref();
        let mut both = actions.map_or((false, false), crate::js::action_runtimes);
        for b in pages
            .chain(status.map(|p| p.bundle.as_path()))
            .chain(api)
            .chain(server.middleware.as_deref())
        {
            match crate::embedded::runs_here(b) {
                true => both.1 = true,
                false => both.0 = true,
            }
        }
        both
    }

    fn server(&self) -> &ServerParts {
        &self.server
    }

    fn doc_root(&self) -> Option<&Path> {
        Some(&self.out)
    }
}

/// The directory of a source path.
fn source_dir(source: &str) -> &str {
    source.rsplit_once('/').map_or("", |(d, _)| d)
}

/// Whether `dir` is `above` or below it.
fn in_dir(dir: &str, above: &str) -> bool {
    dir.strip_prefix(above)
        .is_some_and(|r| r.is_empty() || r.starts_with('/'))
}

/// Whether a path goes through a route group ("(app)").
fn has_group(path: &str) -> bool {
    path.split('/')
        .any(|s| s.len() > 2 && s.starts_with('(') && s.ends_with(')'))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Go's compareRouteSpecificity (routematch.go), the oracle.
    fn go_compare(a: &str, b: &str) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        let kind = |s: &Seg| match s {
            Seg::Static(_) => 0,
            Seg::Param(_) => 1,
            Seg::CatchAll(_) => 2,
            Seg::OptionalCatchAll(_) => 3,
        };
        let (sa, sb) = (RoutePattern::parse(a).segs, RoutePattern::parse(b).segs);
        for (x, y) in sa.iter().zip(&sb) {
            if kind(x) != kind(y) {
                return kind(x).cmp(&kind(y));
            }
            if let (Seg::Static(p), Seg::Static(q)) = (x, y)
                && p != q
            {
                return p.cmp(q);
            }
        }
        if sa.len() != sb.len() {
            if sa.len() > sb.len() && matches!(sa[sb.len()], Seg::OptionalCatchAll(_)) {
                return Ordering::Greater;
            }
            if sb.len() > sa.len() && matches!(sb[sa.len()], Seg::OptionalCatchAll(_)) {
                return Ordering::Less;
            }
            return sb.len().cmp(&sa.len());
        }
        a.cmp(b)
    }

    /// Serve (and dev, which sorts by the same key) pick the route Go
    /// picks for every URL: static, dynamic, catch-all and optional
    /// catch-all patterns, and same-shaped patterns from route groups.
    #[test]
    fn route_order_picks_what_go_picks() {
        let patterns = [
            "/",
            "/[[...all]]",
            "/about",
            "/[slug]",
            "/[id]",
            "/blog",
            "/blog/[slug]",
            "/blog/[...rest]",
            "/blog/[[...opt]]",
            "/blog/new",
            "/blog/[slug]/edit",
            "/docs/[[...rest]]",
            "/docs",
            "/docs/[...all]",
            "/shop/[cat]/[item]",
            "/shop/[cat]/new",
            "/shop/[...path]",
            "/[lang]/about",
            "/[lang]/[page]",
        ];
        let urls = [
            "/",
            "/about",
            "/x",
            "/blog",
            "/blog/new",
            "/blog/a",
            "/blog/a/edit",
            "/blog/a/b",
            "/docs",
            "/docs/a",
            "/docs/a/b",
            "/shop/c/new",
            "/shop/c/i",
            "/shop/c",
            "/shop/a/b/c",
            "/en/about",
            "/en/x",
            "/a/b/c/d",
        ];
        let mut ours: Vec<RoutePattern> = patterns.iter().map(|p| RoutePattern::parse(p)).collect();
        ours.sort_by_cached_key(RoutePattern::key);
        let mut go: Vec<&str> = patterns.to_vec();
        go.sort_by(|a, b| go_compare(a, b));
        for url in urls {
            let a = ours
                .iter()
                .find(|p| p.matches(url).is_some())
                .map(|p| p.text.as_str());
            let b = go
                .iter()
                .find(|p| RoutePattern::parse(p).matches(url).is_some())
                .copied();
            assert_eq!(a, b, "{url}");
        }
    }

    #[test]
    fn a_more_specific_prerendered_page_beats_a_request_time_route() {
        let dir = std::env::temp_dir().join(format!("krate-serve-order-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".krate")).unwrap();
        std::fs::write(
            dir.join(".krate/manifest.json"),
            r#"{"pages":[{"path":"/","file":"index.html","mode":"ssg"},
                {"path":"/blog/a/","file":"blog/a/index.html","mode":"ssg"},
                {"path":"/docs/b/","file":"docs/b/index.html","mode":"ssg","pattern":"/docs/[...rest]"},
                {"path":"/docs/c/","file":"docs/c/index.html","mode":"ssg","pattern":"/docs/[slug]"}],
              "templates":[{"path":"/[[...path]]/","file":"all.html","mode":"ssr"},
                {"path":"/users/[id]/","file":"users.html","mode":"ssg"},
                {"path":"/users/[id]/edit/","file":"edit.html","mode":"ssr"},
                {"path":"/docs/[...rest]/","file":"docs.html","mode":"ssg"},
                {"path":"/docs/[slug]/","file":"doc.html","mode":"ssr"}],
              "serverBundles":[{"route":"/[[...path]]/","file":"all.mjs"},
                {"route":"/users/[id]/edit/","file":"edit.mjs"},
                {"route":"/docs/[slug]/","file":"doc.mjs"}]}"#,
        )
        .unwrap();
        let site = BuiltSite::open(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let page = |path: &str| site.page(path).map(|(p, _)| p.route.clone());
        for path in ["/", "/blog/a/", "/blog/a", "/users/1/", "/docs/a/b/", "/docs/c/"] {
            assert_eq!(page(path), None, "{path}");
        }
        assert_eq!(page("/blog/b/").as_deref(), Some("/[[...path]]/"));
        assert_eq!(page("/users/").as_deref(), Some("/[[...path]]/"));
        assert_eq!(page("/users/1/edit/").as_deref(), Some("/users/[id]/edit/"));
        assert_eq!(page("/docs/a/").as_deref(), Some("/docs/[slug]/"));
        assert_eq!(page("/docs/b/").as_deref(), Some("/docs/[slug]/"));
    }

    #[test]
    fn index_ranks_before_an_optional_catch_all() {
        let mut v: Vec<RoutePattern> = ["/[[...rest]]", "/docs/[[...rest]]", "/", "/docs", "/[id]"]
            .iter()
            .map(|p| RoutePattern::parse(p))
            .collect();
        v.sort_by_key(|p| p.rank());
        let found: Vec<bool> = ["/", "/docs", "/x", "/docs/a"]
            .iter()
            .map(|u| v.iter().find(|p| p.matches(u).is_some()).is_some())
            .collect();
        assert_eq!(found, [true; 4]);
        // `/` is answered by the index page, not the catch-all.
        let first_for_root = v.iter().position(|p| p.matches("/").is_some());
        let root = v
            .iter()
            .position(|p| p.rank() == RoutePattern::parse("/").rank());
        assert_eq!(first_for_root, root);
    }

    #[test]
    fn route_patterns() {
        let p = RoutePattern::parse("/posts/[id]/");
        assert_eq!(
            p.matches("/posts/7/"),
            Some(vec![("id".into(), "7".into())])
        );
        assert_eq!(p.matches("/posts/7/x"), None);
        let c = RoutePattern::parse("/docs/[...slug]/");
        assert_eq!(
            c.matches("/docs/a/b"),
            Some(vec![("slug".into(), "a/b".into())])
        );
        assert_eq!(c.matches("/docs/"), None);
        let o = RoutePattern::parse("/shop/[[...rest]]/");
        assert_eq!(o.matches("/shop"), Some(vec![]));
        assert!(RoutePattern::parse("/posts/new/").rank() < p.rank());
        assert_eq!(RoutePattern::parse("/").matches("/"), Some(vec![]));
    }
}
