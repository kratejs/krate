//! `<Icon name="set:name">`: icons inlined as SVG at build time.
//!
//! A name with a colon is an Iconify icon (`lucide:home`); one without is
//! a project icon, `icons/<name>.svg`. Iconify icons are looked up in the
//! project's cache (`.krate/cache/icons/<set>/<name>.svg`), then in the
//! shared cache named by `KRATE_ICON_CACHE_DIR` (CI keeps one between runs
//! so a fresh checkout makes no API requests), then fetched from the
//! Iconify API and stored in both. `KRATE_ICON_OFFLINE=1` forbids the
//! network: an icon missing from the caches is an error.
//!
//! Every icon is resolved once per build, whichever page needs it first
//! (others wait), and its markup is sanitized before it is inlined: no
//! scripts, embedded documents, event handlers, external resources or
//! script URLs survive.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use krate_diag::{Diagnostic, escape};
use krate_ir::dom::{PropInput, attr_spec, attr_value};
use krate_ir::ir::{Builtin, PropValue};

/// The environment variable naming the shared icon cache.
pub const SHARED_CACHE_ENV: &str = "KRATE_ICON_CACHE_DIR";
/// The environment variable that forbids fetching icons.
pub const OFFLINE_ENV: &str = "KRATE_ICON_OFFLINE";
const API: &str = "https://api.iconify.design";
/// Requests made for one icon, at most.
const ATTEMPTS: u32 = 4;
/// The longest one request may take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// The longest one icon may take, retries and waits included.
const ICON_BUDGET: Duration = Duration::from_secs(15);
/// The longest a build spends on the Iconify API in all.
const BUILD_BUDGET: Duration = Duration::from_secs(60);
/// Redirects followed, each only to the API's own host.
const MAX_REDIRECTS: u32 = 3;

/// A resolved icon.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Icon {
    /// The sanitized markup inside the source `<svg>`.
    pub inner: String,
    /// The source's viewBox ("" for the 24x24 default).
    pub view_box: String,
    /// Paint attributes of the source root.
    pub paint: Vec<(String, String)>,
}

impl Icon {
    /// The root attributes the inlined `<svg>` carries: the namespace, the
    /// geometry, a 1em size, and the paint the source intended (a bare
    /// icon is drawn as a 2px currentColor stroke).
    pub(crate) fn base_attrs(&self) -> Vec<(String, String)> {
        let vb = if self.view_box.is_empty() {
            "0 0 24 24"
        } else {
            &self.view_box
        };
        let mut out = vec![
            ("xmlns".into(), "http://www.w3.org/2000/svg".into()),
            ("viewBox".into(), vb.to_owned()),
            ("width".into(), "1em".into()),
            ("height".into(), "1em".into()),
        ];
        let get = |k: &str| {
            self.paint
                .iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.clone())
        };
        let fill = get("fill");
        let stroke = get("stroke");
        if fill.is_some() || stroke.is_some() {
            for k in ["fill", "stroke", "stroke-width"] {
                if let Some(v) = get(k) {
                    out.push((k.into(), v));
                }
            }
        } else if !sets_paint(&self.inner) {
            out.push(("fill".into(), "none".into()));
            out.push(("stroke".into(), "currentColor".into()));
            out.push(("stroke-width".into(), "2".into()));
        }
        for k in ["stroke-linecap", "stroke-linejoin"] {
            if let Some(v) = get(k) {
                out.push((k.into(), v));
            }
        }
        out
    }
}

fn sets_paint(inner: &str) -> bool {
    let lower = inner.to_ascii_lowercase();
    ["fill", "stroke"].iter().any(|p| {
        lower.match_indices(p).any(|(i, _)| {
            i > 0
                && lower.as_bytes()[i - 1].is_ascii_whitespace()
                && lower[i + p.len()..].trim_start().starts_with('=')
        })
    })
}

/// Downloads an icon's SVG (`set`, `name`); a seam for tests.
pub trait Fetch: Send + Sync + std::fmt::Debug {
    fn fetch(&self, set: &str, name: &str) -> Result<Vec<u8>, String>;
}

type Slot = Arc<OnceLock<Result<Arc<Icon>, String>>>;

/// The icons of a build (`Send + Sync`).
#[derive(Debug)]
pub struct Icons {
    root: PathBuf,
    cache: PathBuf,
    shared: Option<PathBuf>,
    fetcher: Option<Box<dyn Fetch>>,
    resolved: Mutex<BTreeMap<String, Slot>>,
}

impl Icons {
    /// The icons of a project, with the caches and fetcher the environment
    /// asks for.
    pub fn new(root: &Path) -> Self {
        let shared = std::env::var_os(SHARED_CACHE_ENV)
            .filter(|v| !v.is_empty())
            .map(|v| {
                let p = PathBuf::from(v);
                std::path::absolute(&p).unwrap_or(p)
            });
        let offline = std::env::var(OFFLINE_ENV).is_ok_and(|v| !v.is_empty() && v != "0");
        let fetcher: Option<Box<dyn Fetch>> = if offline {
            None
        } else {
            Some(Box::new(Iconify::default()))
        };
        Self::with(root, shared, fetcher)
    }

    /// The icons of a project with explicit caches and fetcher (None for
    /// none: offline).
    pub fn with(root: &Path, shared: Option<PathBuf>, fetcher: Option<Box<dyn Fetch>>) -> Self {
        Icons {
            root: root.to_path_buf(),
            cache: root.join(".krate/cache/icons"),
            shared,
            fetcher,
            resolved: Mutex::default(),
        }
    }

    /// Resolves an icon, a fetched one once per build.
    pub fn resolve(&self, name: &str) -> Result<Arc<Icon>, String> {
        // The dev server keeps this across edits of the project's icons.
        if !name.contains(':') {
            return self.resolve_uncached(name).map(Arc::new);
        }
        let slot = self
            .resolved
            .lock()
            .expect("icons")
            .entry(name.to_owned())
            .or_default()
            .clone();
        slot.get_or_init(|| self.resolve_uncached(name).map(Arc::new))
            .clone()
    }

    pub(crate) fn local_path(&self, name: &str) -> Option<PathBuf> {
        valid_name(name).then(|| self.root.join("icons").join(format!("{name}.svg")))
    }

    fn resolve_uncached(&self, full: &str) -> Result<Icon, String> {
        let Some((set, name)) = full.split_once(':') else {
            let path = self
                .local_path(full)
                .ok_or_else(|| format!("invalid local icon name {full:?}"))?;
            let data = std::fs::read_to_string(&path).map_err(|_| {
                format!("local icon {full:?} not found (looked for icons/{full}.svg)")
            })?;
            return parse_svg(&data).map_err(|e| format!("local icon {full:?}: {e}"));
        };
        if !valid_name(set) || !valid_name(name) {
            return Err(format!("invalid icon name {full:?}"));
        }
        let local = self.cache.join(set).join(format!("{name}.svg"));
        if let Some(icon) = read_cached(&local) {
            return Ok(icon);
        }
        let shared = self
            .shared
            .as_ref()
            .map(|d| d.join(set).join(format!("{name}.svg")))
            .filter(|p| *p != local);
        if let Some(p) = &shared
            && let Ok(data) = std::fs::read(p)
            && let Some(icon) = std::str::from_utf8(&data)
                .ok()
                .and_then(|s| parse_svg(s).ok())
        {
            let _ = crate::precompress::write_atomic(&local, &data);
            return Ok(icon);
        }
        let Some(fetcher) = &self.fetcher else {
            return Err(format!(
                "{full} is not in the icon caches and fetching is off ({OFFLINE_ENV})"
            ));
        };
        let data = fetcher.fetch(set, name)?;
        let text =
            String::from_utf8(data.clone()).map_err(|_| "the icon is not UTF-8".to_owned())?;
        let icon = parse_svg(&text).map_err(|e| format!("malformed SVG for {full}: {e}"))?;
        // A cache that cannot be written only costs a fetch next time.
        let _ = crate::precompress::write_atomic(&local, &data);
        if let Some(p) = shared {
            let _ = crate::precompress::write_atomic(&p, &data);
        }
        Ok(icon)
    }

    /// The `<svg>` of an `<Icon>`, or None when its name is not known at
    /// build time (the tag's own render stays).
    pub fn render(&self, tag: &Builtin<'_>, file: &str) -> Result<Option<String>, Box<Diagnostic>> {
        let krate_ir::ir::BuiltinData::Icon { name } = tag.data else {
            return Ok(None);
        };
        let Some(name) = name else {
            return Ok(None);
        };
        let (at_file, line, col) = crate::images::tag_position(&self.root, tag, file);
        let icon = self.resolve(name).map_err(|e| {
            Box::new(
                Diagnostic::error(format!("<Icon name={name:?}> could not be resolved: {e}"))
                    .with_code("KR8840")
                    .with_span(at_file.clone(), line, col)
                    .with_hint("add icons/<name>.svg for a local icon, or check the set:name (such as lucide:home) and access to api.iconify.design; fetched icons are cached under .krate/cache/icons"),
            )
        })?;
        let mut attrs = icon.base_attrs();
        let mut set = |name: String, value: String| {
            attrs.retain(|(n, _)| *n != name);
            attrs.push((name, value));
        };
        for p in tag.props {
            if p.name == "name" {
                continue;
            }
            let PropValue::Static(js) = p.value else {
                // A value only known in the browser: the icon renders
                // without it rather than not at all.
                continue;
            };
            let input = prop_input(js);
            if p.name == "size" {
                if let Some(v) = attr_value("width", krate_ir::dom::AttrRule::String, &input) {
                    set("width".into(), v.clone());
                    set("height".into(), v);
                }
                continue;
            }
            let Some((attr, rule)) = attr_spec("svg", p.name) else {
                continue;
            };
            if p.name == "style" && !matches!(input, PropInput::Str(_)) {
                continue;
            }
            if let Some(v) = attr_value(&attr, rule, &input) {
                set(attr.into_owned(), v);
            }
        }
        let mut out = String::from("<svg");
        for (k, v) in &attrs {
            let _ = write!(out, " {k}=\"{}\"", escape::html_attr(v));
        }
        out.push('>');
        out.push_str(&icon.inner);
        out.push_str("</svg>");
        Ok(Some(out))
    }
}

/// A prop's build-time value from its JavaScript source.
fn prop_input(js: &str) -> PropInput {
    let t = js.trim();
    match t {
        "null" | "undefined" => PropInput::Nullish,
        "true" => PropInput::Bool(true),
        "false" => PropInput::Bool(false),
        _ => {
            if let Ok(n) = t.parse::<f64>() {
                return PropInput::Number(n);
            }
            if let Ok(s) = serde_json::from_str::<String>(t) {
                return PropInput::Str(s);
            }
            if let Some(s) = t.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
                return PropInput::Str(s.to_owned());
            }
            PropInput::Object {
                string: "[object Object]".into(),
            }
        }
    }
}

/// Letters, digits, `_`, `-` and `.`, at most 64: never a path or a URL
/// part.
fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s != "."
        && s != ".."
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn read_cached(path: &Path) -> Option<Icon> {
    let data = std::fs::read_to_string(path).ok()?;
    match parse_svg(&data) {
        Ok(i) => Some(i),
        Err(_) => {
            // A broken cache file is dropped and fetched again.
            let _ = std::fs::remove_file(path);
            None
        }
    }
}

/// The Iconify API over HTTPS (rustls with ring). Certificates are checked
/// against the OS store where it can be read, else Mozilla's roots.
/// Redirects are followed only to the API's own host, one request takes at
/// most 5 s, one icon 15 s with its retries, and a build 60 s in all.
#[derive(Debug)]
pub struct Iconify {
    api: String,
    agent: OnceLock<ureq::Agent>,
    icon_budget: Duration,
    build_budget: Duration,
    /// When the first request of the build was made.
    started: OnceLock<std::time::Instant>,
}

impl Default for Iconify {
    fn default() -> Self {
        Iconify::with_api(API)
    }
}

impl Iconify {
    /// A client for an Iconify-compatible API at `api` (tests use a local
    /// server).
    pub fn with_api(api: &str) -> Self {
        Iconify {
            api: api.trim_end_matches('/').to_owned(),
            agent: OnceLock::new(),
            icon_budget: ICON_BUDGET,
            build_budget: BUILD_BUDGET,
            started: OnceLock::new(),
        }
    }

    /// Sets the per-icon and per-build time budgets.
    pub fn with_budgets(mut self, icon: Duration, build: Duration) -> Self {
        self.icon_budget = icon;
        self.build_budget = build;
        self
    }

    // ring has no post-quantum key exchange, which rustls now flags. The
    // connection only downloads public icon SVGs, and ring builds with a
    // plain C compiler on every platform, where aws-lc-rs needs cmake (and
    // NASM on Windows).
    #[allow(deprecated)]
    fn agent(&self) -> &ureq::Agent {
        self.agent.get_or_init(|| {
            let tls = ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::Rustls)
                .unversioned_rustls_crypto_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .root_certs(root_certs())
                .build();
            ureq::Agent::config_builder()
                .tls_config(tls)
                .timeout_global(Some(REQUEST_TIMEOUT))
                .max_redirects(0)
                .http_status_as_error(false)
                .user_agent("krate-build")
                .build()
                .new_agent()
        })
    }

    /// The host (and port) of a URL.
    fn host(url: &str) -> Option<&str> {
        let rest = url.split_once("://")?.1;
        Some(rest.split(['/', '?', '#']).next().unwrap_or(rest))
    }

    /// A redirect target this client follows: the API's own scheme and
    /// host.
    fn allowed_redirect(&self, location: &str) -> bool {
        let scheme = |u: &str| u.split_once("://").map(|(s, _)| s.to_ascii_lowercase());
        scheme(location) == scheme(&self.api)
            && Self::host(location).map(str::to_ascii_lowercase)
                == Self::host(&self.api).map(str::to_ascii_lowercase)
    }

    /// One GET with pinned redirects: (status, Retry-After, body).
    fn get(&self, url: &str) -> Result<(u16, Option<Duration>, Vec<u8>), String> {
        let name = url.rsplit_once("://").map_or(url, |(_, u)| u);
        let _doing = krate_diag::progress::phase(name, None);
        let mut url = url.to_owned();
        for _ in 0..=MAX_REDIRECTS {
            let mut resp = self
                .agent()
                .get(&url)
                .call()
                .map_err(|e| format!("failed to reach the Iconify API: {e}"))?;
            let status = resp.status().as_u16();
            let header = |name: &str| {
                resp.headers()
                    .get(name)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned)
            };
            if (300..400).contains(&status) {
                let location = header("location").unwrap_or_default();
                let next = if location.starts_with('/') {
                    format!("{}{location}", self.api_origin())
                } else {
                    location
                };
                if !self.allowed_redirect(&next) {
                    return Err(format!(
                        "the Iconify API redirected to {next:?}, outside {}; not followed",
                        self.api
                    ));
                }
                url = next;
                continue;
            }
            let after = header("retry-after")
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(Duration::from_secs);
            let body = if status == 200 {
                resp.body_mut()
                    .with_config()
                    .limit(1 << 20)
                    .read_to_vec()
                    .map_err(|e| format!("reading the icon: {e}"))?
            } else {
                Vec::new()
            };
            return Ok((status, after, body));
        }
        Err(format!(
            "the Iconify API redirected more than {MAX_REDIRECTS} times"
        ))
    }

    fn api_origin(&self) -> String {
        match self.api.split_once("://") {
            Some((scheme, rest)) => {
                format!("{scheme}://{}", rest.split('/').next().unwrap_or(rest))
            }
            None => self.api.clone(),
        }
    }
}

/// The OS certificate store when it can be read, else Mozilla's roots
/// (webpki-roots).
pub(crate) fn root_certs() -> ureq::tls::RootCerts {
    let loaded = rustls_native_certs::load_native_certs();
    let certs: Vec<ureq::tls::Certificate<'static>> = loaded
        .certs
        .iter()
        .map(|c| ureq::tls::Certificate::from_der(c.as_ref()).to_owned())
        .collect();
    if certs.is_empty() {
        ureq::tls::RootCerts::WebPki
    } else {
        ureq::tls::RootCerts::Specific(Arc::new(certs))
    }
}

impl Fetch for Iconify {
    /// One icon, retrying network failures, 429 and 5xx with exponential
    /// backoff (honouring Retry-After) within the icon's and the build's
    /// time budgets.
    fn fetch(&self, set: &str, name: &str) -> Result<Vec<u8>, String> {
        let url = format!("{}/{set}/{name}.svg", self.api);
        let start = std::time::Instant::now();
        let build_start = *self.started.get_or_init(std::time::Instant::now);
        let left = || {
            self.icon_budget
                .saturating_sub(start.elapsed())
                .min(self.build_budget.saturating_sub(build_start.elapsed()))
        };
        let mut last = String::new();
        for attempt in 0..ATTEMPTS {
            if left().is_zero() {
                break;
            }
            let retry_after = match self.get(&url) {
                Ok((200, _, body)) => return Ok(body),
                Ok((404, _, _)) => {
                    return Err(format!(
                        "icon {set}:{name} not found in the Iconify registry"
                    ));
                }
                Ok((status @ (429 | 500..=599), after, _)) => {
                    last = format!("the Iconify API answered {status}");
                    after
                }
                Ok((status, _, _)) => return Err(format!("the Iconify API answered {status}")),
                Err(e) if e.contains("redirect") => return Err(e),
                Err(e) => {
                    last = e;
                    None
                }
            };
            if attempt + 1 == ATTEMPTS {
                break;
            }
            let backoff = Duration::from_millis(500 << attempt).min(Duration::from_secs(4));
            let delay = retry_after.map_or(backoff, |a| a.max(backoff));
            if delay >= left() {
                break;
            }
            std::thread::sleep(delay);
        }
        Err(format!(
            "{last} (gave up after {:.1}s)",
            start.elapsed().as_secs_f64()
        ))
    }
}

/// The SVG namespace.
const SVG_NS: &str = "http://www.w3.org/2000/svg";
/// The XLink namespace (`xlink:href`).
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

/// Elements an inlined icon keeps: shapes, groups, gradients, clipping,
/// masks, filters and text. Anything else is dropped with its content.
const ELEMENTS: &[&str] = &[
    "g",
    "defs",
    "symbol",
    "path",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "rect",
    "linearGradient",
    "radialGradient",
    "stop",
    "pattern",
    "clipPath",
    "mask",
    "marker",
    "use",
    "title",
    "desc",
    "text",
    "tspan",
    "filter",
    "feBlend",
    "feColorMatrix",
    "feComponentTransfer",
    "feComposite",
    "feDropShadow",
    "feFlood",
    "feFuncA",
    "feFuncB",
    "feFuncG",
    "feFuncR",
    "feGaussianBlur",
    "feImage",
    "feMerge",
    "feMergeNode",
    "feMorphology",
    "feOffset",
    "feTile",
];

/// Elements whose text content is kept (escaped).
const TEXT_ELEMENTS: &[&str] = &["title", "desc", "text", "tspan"];

/// Elements that are nothing without a same-document reference.
const NEEDS_HREF: &[&str] = &["use", "feImage"];

/// Geometry and presentation attributes an icon may carry.
const ATTRIBUTES: &[&str] = &[
    "id",
    "class",
    "d",
    "x",
    "y",
    "x1",
    "y1",
    "x2",
    "y2",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "fx",
    "fy",
    "fr",
    "dx",
    "dy",
    "rotate",
    "width",
    "height",
    "points",
    "pathLength",
    "transform",
    "transform-origin",
    "viewBox",
    "preserveAspectRatio",
    "offset",
    "gradientUnits",
    "gradientTransform",
    "spreadMethod",
    "patternUnits",
    "patternContentUnits",
    "patternTransform",
    "clipPathUnits",
    "maskUnits",
    "maskContentUnits",
    "markerUnits",
    "markerWidth",
    "markerHeight",
    "refX",
    "refY",
    "orient",
    "filterUnits",
    "primitiveUnits",
    "in",
    "in2",
    "result",
    "stdDeviation",
    "mode",
    "operator",
    "k1",
    "k2",
    "k3",
    "k4",
    "values",
    "type",
    "tableValues",
    "slope",
    "intercept",
    "amplitude",
    "exponent",
    "radius",
    "edgeMode",
    "text-anchor",
    "dominant-baseline",
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "letter-spacing",
    "textLength",
    "lengthAdjust",
    "style",
];

/// Presentation attributes, also the CSS properties `style` may set.
const PAINT: &[&str] = &[
    "fill",
    "fill-opacity",
    "fill-rule",
    "clip-path",
    "clip-rule",
    "mask",
    "filter",
    "stroke",
    "stroke-width",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-opacity",
    "opacity",
    "color",
    "display",
    "visibility",
    "stop-color",
    "stop-opacity",
    "flood-color",
    "flood-opacity",
    "lighting-color",
    "marker-start",
    "marker-mid",
    "marker-end",
    "vector-effect",
    "shape-rendering",
    "paint-order",
    "mix-blend-mode",
    "isolation",
    "color-interpolation-filters",
    "transform-origin",
    "transform-box",
];

/// The inner markup, viewBox and root paint of an SVG document (or of bare
/// inner markup, as older caches stored it), rebuilt from an allow-list.
///
/// Icon markup comes from the network and from shared caches, so it is
/// untrusted. It is parsed as XML (no DTD: entity tricks fail), and only
/// SVG shape, group, gradient, clipping, mask, filter and text elements
/// with geometry and presentation attributes are kept. `href` survives
/// only as a same-document `#id`, `url()` only as `url(#id)`, and values
/// with CSS escapes or markup characters are dropped. Comments, processing
/// instructions and unknown elements go with their content. Every value is
/// escaped on output, so the HTML parser sees exactly the tree built here.
pub fn parse_svg(data: &str) -> Result<Icon, String> {
    let wrapped;
    let text = if data.contains("<svg") {
        data
    } else {
        let probes = [
            "<path",
            "<g ",
            "<g>",
            "<circle",
            "<rect",
            "<line",
            "<polyline",
            "<polygon",
            "<ellipse",
        ];
        if !probes.iter().any(|p| data.contains(p)) {
            return Err("no <svg> element".into());
        }
        wrapped = format!("<svg xmlns=\"{SVG_NS}\">{data}</svg>");
        &wrapped
    };
    let doc = roxmltree::Document::parse_with_options(
        text.trim(),
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 100_000,
            ..Default::default()
        },
    )
    .map_err(|e| format!("not well-formed SVG: {e}"))?;
    let root = doc.root_element();
    if root.tag_name().name() != "svg" || !svg_namespace(root.tag_name().namespace()) {
        return Err("the root element is not <svg>".into());
    }
    let mut icon = Icon::default();
    for a in root.attributes() {
        if a.namespace().is_some() {
            continue;
        }
        match a.name() {
            "viewBox" if is_number_list(a.value()) => icon.view_box = a.value().trim().to_owned(),
            n @ ("fill" | "stroke" | "stroke-width" | "stroke-linecap" | "stroke-linejoin") => {
                if let Some(v) = safe_value(n, a.value()) {
                    icon.paint.push((n.to_owned(), v));
                }
            }
            _ => {}
        }
    }
    let mut out = String::new();
    for c in root.children() {
        write_node(c, &mut out);
    }
    icon.inner = out;
    Ok(icon)
}

/// Removes what could run code or load something from icon markup (the
/// inner markup of an `<svg>`), see [`parse_svg`].
pub fn sanitize(s: &str) -> Result<String, String> {
    parse_svg(&format!("<svg xmlns=\"{SVG_NS}\">{s}</svg>")).map(|i| i.inner)
}

fn svg_namespace(ns: Option<&str>) -> bool {
    ns.is_none_or(|n| n == SVG_NS)
}

fn write_node(n: roxmltree::Node<'_, '_>, out: &mut String) {
    if n.is_text() {
        let parent = n.parent_element().map(|p| p.tag_name().name());
        if parent.is_some_and(|p| TEXT_ELEMENTS.contains(&p)) {
            out.push_str(&escape_text(n.text().unwrap_or("")));
        }
        return;
    }
    if !n.is_element() {
        // Comments and processing instructions.
        return;
    }
    let tag = n.tag_name();
    if !svg_namespace(tag.namespace()) {
        return;
    }
    let name = tag.name();
    if name == "a" {
        // A link is unwrapped: its drawing stays, the navigation goes.
        for c in n.children() {
            write_node(c, out);
        }
        return;
    }
    if !ELEMENTS.contains(&name) {
        return;
    }
    let mut attrs: Vec<(&str, String)> = Vec::new();
    let mut href = None;
    for a in n.attributes() {
        let local = a.name();
        match a.namespace() {
            None => {}
            Some(XLINK_NS) if local == "href" => {}
            Some(_) => continue,
        }
        if local == "href" {
            if is_fragment(a.value()) {
                href = Some(a.value().to_owned());
            }
            continue;
        }
        if !ATTRIBUTES.contains(&local) && !PAINT.contains(&local) {
            continue;
        }
        let value = if local == "style" {
            safe_style(a.value())
        } else {
            safe_value(local, a.value())
        };
        if let Some(v) = value {
            attrs.retain(|(k, _)| *k != local);
            attrs.push((local, v));
        }
    }
    if NEEDS_HREF.contains(&name) && href.is_none() {
        return;
    }
    out.push('<');
    out.push_str(name);
    for (k, v) in &attrs {
        let _ = write!(out, " {k}=\"{}\"", escape_attr(v));
    }
    if let Some(h) = &href {
        let _ = write!(out, " href=\"{}\"", escape_attr(h));
    }
    let mut inner = String::new();
    for c in n.children() {
        write_node(c, &mut inner);
    }
    if inner.is_empty() {
        out.push_str(" />");
    } else {
        out.push('>');
        out.push_str(&inner);
        let _ = write!(out, "</{name}>");
    }
}

/// `#id`: a reference inside the document.
fn is_fragment(v: &str) -> bool {
    let v = v.trim();
    v.len() > 1
        && v.starts_with('#')
        && v[1..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
}

fn is_number_list(v: &str) -> bool {
    !v.trim().is_empty()
        && v.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ' ' | ',' | '.' | '-' | '+' | 'e' | 'E'))
}

/// An attribute value without anything a browser could turn into a
/// request or code: no escapes, no markup characters, and `url()` only as
/// `url(#id)`.
fn safe_value(name: &str, v: &str) -> Option<String> {
    let v = v.trim();
    if v.chars().any(|c| {
        matches!(c, '\\' | '<' | '>' | '`' | '{' | '}' | ';' | '@')
            || (c.is_control() && !c.is_ascii_whitespace())
    }) {
        return None;
    }
    let lower = v.to_ascii_lowercase();
    if lower.contains("javascript:")
        || lower.contains("data:")
        || lower.contains("expression(")
        || lower.contains("image(")
        || lower.contains("image-set(")
        || lower.contains("element(")
        || lower.contains("/*")
    {
        return None;
    }
    if name != "id" && name != "class" && !urls_are_fragments(&lower) {
        return None;
    }
    if name == "id"
        && !v
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
    {
        return None;
    }
    Some(v.to_owned())
}

/// Every `url(` in a value is `url(#id)` (quoted or not).
fn urls_are_fragments(lower: &str) -> bool {
    let mut rest = lower;
    while let Some(i) = rest.find("url") {
        let after = rest[i + 3..].trim_start();
        if let Some(args) = after.strip_prefix('(') {
            let inner = args.trim_start().trim_start_matches(['"', '\'']);
            let end = inner.find(')').unwrap_or(inner.len());
            let target = inner[..end].trim_end().trim_end_matches(['"', '\'']);
            if !is_fragment(target) {
                return false;
            }
        }
        rest = &rest[i + 3..];
    }
    true
}

/// A `style` attribute rebuilt from its presentation declarations.
fn safe_style(v: &str) -> Option<String> {
    let mut decls = Vec::new();
    for d in v.split(';') {
        let Some((prop, value)) = d.split_once(':') else {
            continue;
        };
        let prop = prop.trim().to_ascii_lowercase();
        if !PAINT.contains(&prop.as_str())
            && !matches!(prop.as_str(), "font-size" | "font-family" | "font-weight")
        {
            continue;
        }
        if let Some(v) = safe_value(&prop, value) {
            decls.push(format!("{prop}:{v}"));
        }
    }
    (!decls.is_empty()).then(|| decls.join(";"))
}

fn escape_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_icon_markup() {
        let cases = [
            ("<path d=\"M0 0\"/>", "<path d=\"M0 0\" />"),
            (
                "<script>alert(1)</script><path d=\"x\"/>",
                "<path d=\"x\" />",
            ),
            ("<g onclick=\"alert(1)\"><path/></g>", "<g><path /></g>"),
            ("<a href=\"javascript:alert(1)\"><path/></a>", "<path />"),
            ("<use href=\"https://evil/x.svg#a\"/><g/>", "<g />"),
            ("<use href=\"#a\"/>", "<use href=\"#a\" />"),
            (
                "<use xmlns:x=\"http://www.w3.org/1999/xlink\" x:href=\"#a\"/>",
                "<use href=\"#a\" />",
            ),
            ("<feImage href=\"https://evil/x.png\"/><g/>", "<g />"),
            ("<image href=\"#local\"/><g/>", "<g />"),
            ("<foreignObject><div>x</div></foreignObject><g/>", "<g />"),
            ("<style>@import url(x.css)</style><g/>", "<g />"),
            ("<g fill=\"url(#g)\"/>", "<g fill=\"url(#g)\" />"),
            ("<g fill=\"url(https://evil/x)\"/>", "<g />"),
            ("<g fill=\"u\\72l(https://evil/x)\"/>", "<g />"),
            (
                "<g style=\"fill:red;background:url(https://evil)\"/>",
                "<g style=\"fill:red\" />",
            ),
            ("<g style=\"fill:url('https://evil')\"/>", "<g />"),
            (
                "<set attributeName=\"href\" to=\"javascript:x\"/><g/>",
                "<g />",
            ),
            ("<!-- c --><g/>", "<g />"),
            ("<?pi x?><g/>", "<g />"),
            (
                "<title>a &lt;b&gt; &amp; c</title>",
                "<title>a &lt;b&gt; &amp; c</title>",
            ),
            (
                "<g id=\"x&quot; onload=&quot;a()\" class=\"a&quot;b\"/>",
                "<g class=\"a&quot;b\" />",
            ),
        ];
        for (input, want) in cases {
            assert_eq!(sanitize(input).unwrap(), want, "{input}");
        }
        for bad in [
            "<g><script>",
            "a < b",
            "<!DOCTYPE svg [<!ENTITY x \"y\">]><g>&x;</g>",
        ] {
            assert!(sanitize(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parses_svg_documents() {
        let icon = parse_svg(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\" fill=\"currentColor\"><path d=\"M1 1\"/></svg>",
        )
        .unwrap();
        assert_eq!(icon.view_box, "0 0 16 16");
        assert_eq!(icon.inner, "<path d=\"M1 1\" />");
        let attrs = icon.base_attrs();
        assert!(attrs.contains(&("fill".into(), "currentColor".into())));
        let bare = parse_svg("<svg><path d=\"M1 1\"/></svg>").unwrap();
        assert!(
            bare.base_attrs()
                .contains(&("stroke".into(), "currentColor".into()))
        );
        let painted = parse_svg("<svg><path fill=\"red\" d=\"M1 1\"/></svg>").unwrap();
        assert!(!painted.base_attrs().iter().any(|(k, _)| k == "stroke"));
        assert!(parse_svg("hello").is_err());
        let hostile = parse_svg(
            "<svg fill=\"url(https://evil)\" viewBox=\"0 0 1 1&quot;&gt;&lt;img\"><path/></svg>",
        )
        .unwrap();
        assert!(hostile.paint.is_empty() && hostile.view_box.is_empty());
    }

    #[test]
    fn names() {
        assert!(valid_name("arrow-right"));
        assert!(!valid_name("../x"));
        assert!(!valid_name(".."));
        assert!(!valid_name("a/b"));
        assert!(!valid_name(""));
    }
}
