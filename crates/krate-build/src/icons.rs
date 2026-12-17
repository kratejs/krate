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
const ATTEMPTS: u32 = 5;
/// The longest a single icon waits for the API in total.
const WAIT_BUDGET: Duration = Duration::from_secs(45);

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
    fn base_attrs(&self) -> Vec<(String, String)> {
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

    /// Resolves an icon once per build.
    pub fn resolve(&self, name: &str) -> Result<Arc<Icon>, String> {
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

    fn resolve_uncached(&self, full: &str) -> Result<Icon, String> {
        let Some((set, name)) = full.split_once(':') else {
            if !valid_name(full) {
                return Err(format!("invalid local icon name {full:?}"));
            }
            let path = self.root.join("icons").join(format!("{full}.svg"));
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
        let icon = self.resolve(name).map_err(|e| {
            Box::new(
                Diagnostic::error(format!("<Icon name={name:?}> could not be resolved: {e}"))
                    .with_code("KR8804")
                    .with_span(file, 0, 0)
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

/// The Iconify API over HTTPS (rustls with ring, Mozilla's roots).
#[derive(Debug, Default)]
pub struct Iconify {
    agent: OnceLock<ureq::Agent>,
}

impl Iconify {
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
                .build();
            ureq::Agent::config_builder()
                .tls_config(tls)
                .timeout_global(Some(Duration::from_secs(10)))
                .http_status_as_error(false)
                .user_agent("krate-build")
                .build()
                .new_agent()
        })
    }
}

impl Fetch for Iconify {
    /// One icon, retrying network failures, 429 and 5xx with exponential
    /// backoff (honouring Retry-After) within a time budget.
    fn fetch(&self, set: &str, name: &str) -> Result<Vec<u8>, String> {
        let url = format!("{API}/{set}/{name}.svg");
        let mut waited = Duration::ZERO;
        let mut last = String::new();
        for attempt in 0..ATTEMPTS {
            let retry_after = match self.agent().get(&url).call() {
                Ok(mut resp) => {
                    let status = resp.status().as_u16();
                    let after = resp
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.trim().parse::<u64>().ok())
                        .map(Duration::from_secs);
                    match status {
                        200 => {
                            return resp
                                .body_mut()
                                .with_config()
                                .limit(1 << 20)
                                .read_to_vec()
                                .map_err(|e| format!("reading the icon: {e}"));
                        }
                        404 => {
                            return Err(format!(
                                "icon {set}:{name} not found in the Iconify registry"
                            ));
                        }
                        429 | 500..=599 => {
                            last = format!("the Iconify API answered {status}");
                            after
                        }
                        s => return Err(format!("the Iconify API answered {s}")),
                    }
                }
                Err(e) => {
                    last = format!("failed to reach the Iconify API: {e}");
                    None
                }
            };
            if attempt + 1 == ATTEMPTS {
                break;
            }
            let backoff = Duration::from_millis(500 << attempt).min(Duration::from_secs(8));
            let delay = retry_after.map_or(backoff, |a| a.max(backoff));
            if waited + delay > WAIT_BUDGET {
                break;
            }
            std::thread::sleep(delay);
            waited += delay;
        }
        Err(format!("{last} (gave up after {}s)", waited.as_secs()))
    }
}

/// The inner markup, viewBox and root paint of an SVG document (or of bare
/// inner markup, as older caches stored it), sanitized.
pub fn parse_svg(data: &str) -> Result<Icon, String> {
    let lower = data.to_ascii_lowercase();
    let Some(start) = lower.find("<svg") else {
        let probes = [
            "<path",
            "<g ",
            "<circle",
            "<rect",
            "<line",
            "<polyline",
            "<polygon",
            "<ellipse",
        ];
        if probes.iter().any(|p| lower.contains(p)) {
            return Ok(Icon {
                inner: sanitize(data.trim()),
                ..Icon::default()
            });
        }
        return Err("no <svg> element".into());
    };
    let tag = parse_start_tag(data, start).ok_or("an unterminated <svg> tag")?;
    let end = lower[tag.end..]
        .find("</svg>")
        .map(|i| tag.end + i)
        .ok_or("no </svg>")?;
    let mut icon = Icon {
        inner: sanitize(data[tag.end..end].trim()),
        ..Icon::default()
    };
    for a in &tag.attrs {
        let v = unescape(a.value.trim());
        match a.name.to_ascii_lowercase().as_str() {
            "viewbox" => icon.view_box = v,
            n @ ("fill" | "stroke" | "stroke-width" | "stroke-linecap" | "stroke-linejoin") => {
                icon.paint.push((n.to_owned(), v));
            }
            _ => {}
        }
    }
    Ok(icon)
}

/// Decodes character references as a browser does in attribute values:
/// numeric ones (`&#115;`, `&#x73;`, with or without `;`) and the named
/// ones that matter for URLs and markup.
fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let numeric = rest.strip_prefix("&#").map(|r| {
            let (hex, digits) = match r.strip_prefix(['x', 'X']) {
                Some(h) => (true, h),
                None => (false, r),
            };
            let n = digits
                .find(|c: char| {
                    !(if hex {
                        c.is_ascii_hexdigit()
                    } else {
                        c.is_ascii_digit()
                    })
                })
                .unwrap_or(digits.len());
            let value = u32::from_str_radix(&digits[..n], if hex { 16 } else { 10 }).ok();
            let used = 2 + usize::from(hex) + n + usize::from(digits[n..].starts_with(';'));
            (value.and_then(char::from_u32), n, used)
        });
        if let Some((Some(c), n, used)) = numeric
            && n > 0
        {
            out.push(c);
            rest = &rest[used..];
            continue;
        }
        let named = [
            ("&quot;", '"'),
            ("&apos;", '\''),
            ("&lt;", '<'),
            ("&gt;", '>'),
            ("&amp;", '&'),
            ("&colon;", ':'),
            ("&Tab;", '\t'),
            ("&NewLine;", '\n'),
        ];
        if let Some((name, c)) = named.iter().find(|(n, _)| rest.starts_with(n)) {
            out.push(*c);
            rest = &rest[name.len()..];
            continue;
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

#[derive(Debug)]
struct Attr {
    name: String,
    value: String,
    has_value: bool,
    quote: Option<u8>,
}

#[derive(Debug)]
struct StartTag {
    name: String,
    attrs: Vec<Attr>,
    self_closing: bool,
    /// Just past the closing `>`.
    end: usize,
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
}

/// Tokenizes the start tag at `s[i]` (`<` and a letter) as the HTML
/// tokenizer does, so the sanitizer and the browser agree on where a tag
/// and its attributes end.
fn parse_start_tag(s: &str, i: usize) -> Option<StartTag> {
    let b = s.as_bytes();
    let mut j = i + 1;
    while j < b.len() && !is_space(b[j]) && b[j] != b'/' && b[j] != b'>' {
        j += 1;
    }
    let mut tag = StartTag {
        name: s[i + 1..j].to_owned(),
        attrs: Vec::new(),
        self_closing: false,
        end: 0,
    };
    loop {
        let mut slash = false;
        while j < b.len() && (is_space(b[j]) || b[j] == b'/') {
            slash = b[j] == b'/';
            j += 1;
        }
        if j >= b.len() {
            return None;
        }
        if b[j] == b'>' {
            tag.self_closing = slash;
            tag.end = j + 1;
            return Some(tag);
        }
        let ns = j;
        if b[j] == b'=' {
            j += 1;
        }
        while j < b.len() && !is_space(b[j]) && b[j] != b'/' && b[j] != b'>' && b[j] != b'=' {
            j += 1;
        }
        let mut attr = Attr {
            name: s[ns..j].to_owned(),
            value: String::new(),
            has_value: false,
            quote: None,
        };
        let mut k = j;
        while k < b.len() && is_space(b[k]) {
            k += 1;
        }
        if k < b.len() && b[k] == b'=' {
            k += 1;
            while k < b.len() && is_space(b[k]) {
                k += 1;
            }
            if k >= b.len() {
                return None;
            }
            attr.has_value = true;
            match b[k] {
                q @ (b'"' | b'\'') => {
                    let e = s[k + 1..].find(q as char)?;
                    attr.quote = Some(q);
                    attr.value = s[k + 1..k + 1 + e].to_owned();
                    j = k + 2 + e;
                }
                b'>' => j = k,
                _ => {
                    let vs = k;
                    while k < b.len() && !is_space(b[k]) && b[k] != b'>' {
                        k += 1;
                    }
                    attr.value = s[vs..k].to_owned();
                    j = k;
                }
            }
        }
        tag.attrs.push(attr);
    }
}

/// Elements removed with everything inside them.
const DROP: &[&str] = &[
    "script",
    "foreignobject",
    "iframe",
    "frame",
    "frameset",
    "embed",
    "object",
    "applet",
    "meta",
    "link",
    "base",
];

fn dangerous_url(v: &str) -> bool {
    let v = unescape(v).trim().to_ascii_lowercase();
    let v: String = v
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && !c.is_control())
        .collect();
    v.starts_with("javascript:") || v.starts_with("data:") || v.starts_with("vbscript:")
}

/// CSS that imports or loads anything but an in-document fragment.
fn unsafe_css(css: &str) -> bool {
    let css = unescape(css).to_ascii_lowercase();
    if css.contains("@import") || css.contains("expression(") {
        return true;
    }
    css.split("url(").skip(1).any(|rest| {
        !rest
            .trim_start_matches([' ', '\t', '\r', '\n', '\x0c', '\'', '"'])
            .starts_with('#')
    })
}

fn drop_element(name: &str, tag: &StartTag) -> bool {
    if DROP.contains(&name) {
        return true;
    }
    match name {
        "image" => tag.attrs.iter().any(|a| {
            let n = a.name.to_ascii_lowercase();
            (n == "href" || n == "xlink:href") && !unescape(a.value.trim()).starts_with('#')
        }),
        "set" | "animate" | "animatetransform" | "animatemotion" => {
            tag.attrs
                .iter()
                .any(|a| match a.name.to_ascii_lowercase().as_str() {
                    "attributename" => {
                        let v = unescape(a.value.trim()).to_ascii_lowercase();
                        let v = v.trim_start_matches("xlink:");
                        matches!(v, "href" | "src" | "action") || v.starts_with("on")
                    }
                    "to" | "from" | "by" | "values" => dangerous_url(&a.value),
                    _ => false,
                })
        }
        _ => false,
    }
}

/// The index just past the close tag of the element started by `tag`,
/// counting nested elements of the same name.
fn block_end(s: &str, tag: &StartTag, name: &str) -> Option<usize> {
    let lower = s.to_ascii_lowercase();
    let raw = matches!(name, "script" | "style" | "iframe");
    let close = format!("</{name}");
    let open = format!("<{name}");
    let boundary = |i: usize| {
        i >= lower.len() || {
            let c = lower.as_bytes()[i];
            is_space(c) || c == b'>' || c == b'/'
        }
    };
    let mut depth = 1;
    let mut pos = tag.end;
    while pos < lower.len() {
        let next = lower[pos..].find('<')?;
        pos += next;
        if lower[pos..].starts_with(&close) && boundary(pos + close.len()) {
            let gt = lower[pos..].find('>')?;
            depth -= 1;
            pos += gt + 1;
            if depth == 0 {
                return Some(pos);
            }
            continue;
        }
        if !raw && lower[pos..].starts_with(&open) && boundary(pos + open.len()) {
            let inner = parse_start_tag(s, pos)?;
            if !inner.self_closing {
                depth += 1;
            }
            pos = inner.end;
            continue;
        }
        pos += 1;
    }
    None
}

fn rebuild(tag: &StartTag) -> String {
    let mut out = format!("<{}", tag.name);
    for a in &tag.attrs {
        let n = a.name.to_ascii_lowercase();
        if n.starts_with("on")
            || (n == "style" && unsafe_css(&a.value))
            || (matches!(n.as_str(), "href" | "xlink:href" | "src" | "action")
                && dangerous_url(&a.value))
        {
            continue;
        }
        out.push(' ');
        out.push_str(&a.name);
        if !a.has_value {
            continue;
        }
        let q = a.quote.map(char::from).or(if !a.value.contains('"') {
            Some('"')
        } else if !a.value.contains('\'') {
            Some('\'')
        } else {
            None
        });
        out.push('=');
        match q {
            Some(q) => {
                out.push(q);
                out.push_str(&a.value);
                out.push(q);
            }
            None => out.push_str(&a.value.replace(['"', '\''], "")),
        }
    }
    out.push_str(if tag.self_closing { " />" } else { ">" });
    out
}

/// Removes what could run code or load something from icon markup.
pub fn sanitize(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'<' {
            let next = s[i..].find('<').map_or(s.len(), |n| i + n);
            out.push_str(&s[i..next]);
            i = next;
            continue;
        }
        if s[i..].starts_with("<!--") {
            match s[i + 4..].find("-->") {
                Some(e) => {
                    i += 4 + e + 3;
                    continue;
                }
                None => return out,
            }
        }
        if i + 1 < b.len() && b[i + 1].is_ascii_alphabetic() {
            let Some(tag) = parse_start_tag(s, i) else {
                return out;
            };
            let name = tag.name.to_ascii_lowercase();
            if drop_element(&name, &tag) {
                if tag.self_closing {
                    i = tag.end;
                } else {
                    match block_end(s, &tag, &name) {
                        Some(e) => i = e,
                        None => return out,
                    }
                }
                continue;
            }
            if name == "style"
                && !tag.self_closing
                && let Some(e) = block_end(s, &tag, &name)
                && unsafe_css(&s[tag.end..e])
            {
                i = e;
                continue;
            }
            out.push_str(&rebuild(&tag));
            i = tag.end;
            continue;
        }
        if i + 1 >= b.len() || !matches!(b[i + 1], b'/' | b'!' | b'?') {
            out.push_str("&lt;");
            i += 1;
            continue;
        }
        // End tags, declarations, processing instructions: through the
        // first unquoted '>'.
        let mut j = i + 1;
        let mut quote = 0u8;
        while j < b.len() {
            let c = b[j];
            if quote != 0 {
                if c == quote {
                    quote = 0;
                }
            } else if c == b'"' || c == b'\'' {
                quote = c;
            } else if c == b'>' {
                break;
            }
            j += 1;
        }
        if j >= b.len() {
            return out;
        }
        out.push_str(&s[i..=j]);
        i = j + 1;
    }
    out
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
            ("<a href=\"javascript:alert(1)\">x</a>", "<a>x</a>"),
            ("<a href=\"java&#115;cript:x\">x</a>", "<a>x</a>"),
            ("<a href=\"java&#x73;cript:x\">x</a>", "<a>x</a>"),
            ("<a href=\"java&#115cript:x\">x</a>", "<a>x</a>"),
            ("<a href=\"jav\tascript&colon;x\">x</a>", "<a>x</a>"),
            (
                "<a href=\"https://x.dev/?a=1&amp;b=2\">x</a>",
                "<a href=\"https://x.dev/?a=1&amp;b=2\">x</a>",
            ),
            ("<image href=\"https://evil/x.png\"/><g/>", "<g />"),
            ("<image href=\"#local\"/>", "<image href=\"#local\" />"),
            ("<foreignObject><div>x</div></foreignObject><g/>", "<g />"),
            ("<style>@import url(x.css)</style><g/>", "<g />"),
            (
                "<style>.a{fill:url(#g)}</style>",
                "<style>.a{fill:url(#g)}</style>",
            ),
            (
                "<set attributeName=\"href\" to=\"javascript:x\"/><g/>",
                "<g />",
            ),
            ("<!-- c --><g/>", "<g />"),
            ("a < b", "a &lt; b"),
            ("<g title='a\"b'/>", "<g title='a\"b' />"),
            ("<g><script>", "<g>"),
        ];
        for (input, want) in cases {
            assert_eq!(sanitize(input), want, "{input}");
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
