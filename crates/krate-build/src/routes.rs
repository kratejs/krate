//! File-based routing: which files under the pages directory are pages,
//! the URL and output file of each, their layouts, and the pages of
//! dynamic routes.
//!
//! ```text
//! index.tsx, home.tsx          /                    index.html
//! about.tsx, about/index.tsx   /about/              about/index.html
//! (group)/pricing.tsx          /pricing/            pricing/index.html
//! video/[id].tsx               /video/<id>/         one page per param set
//! docs/[...slug].tsx           /docs/a/b/           catch-all
//! 404.tsx, not-found.tsx       404.html in its directory (status 404)
//! error.tsx, 500.tsx           500.html (and 403, 401 for forbidden,
//!                              unauthorized)
//! _layout.tsx                  wraps the pages of its directory and below
//! _*, loading, template        not pages
//! @slot/                       parallel route slots, not pages
//! ```
//!
//! These are the URLs and files a deployed Krate site has, so they follow
//! the established layout exactly.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use krate_bundler::app::ErrorBoundary;
use krate_diag::Diagnostic;

use crate::site::{SegmentKind as ParamKind, segment_param};

/// The role of a page file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PageKind {
    Page,
    /// A not-found, error, forbidden or unauthorized page: written as
    /// `<status>.html` in its directory and served for other URLs.
    Status(u16),
}

/// A page file and where it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteFile {
    pub source: PathBuf,
    /// The source relative to the pages directory, without extension,
    /// with `/` ("blog/[slug]").
    pub rel: String,
    pub kind: PageKind,
    /// The URL pattern, without the base path: "/", "/about",
    /// "/video/[id]"; for a status page, its directory ("/" or "/docs").
    pub pattern: String,
    /// Layouts, outermost first.
    pub layouts: Vec<PathBuf>,
    /// The error pages that catch what the page throws, outermost first.
    pub errors: Vec<ErrorBoundary>,
    /// The directory of a status page with its route groups ("(app)"), when
    /// a page of another group has the same role for the same URLs.
    pub segment: Option<String>,
}

impl RouteFile {
    /// Whether the pattern has dynamic segments.
    pub fn is_dynamic(&self) -> bool {
        self.pattern.split('/').any(|s| segment_param(s).is_some())
    }

    /// Where a page without params is written: its URL path, or the
    /// directory of a status page that shares it with another group's.
    pub fn place(&self) -> String {
        self.segment
            .as_ref()
            .map_or_else(|| self.pattern.clone(), |s| format!("/{s}"))
    }

    /// The output file of the page for a URL path ("/a/b" gives
    /// "a/b/index.html", "/" gives "index.html").
    pub fn html_file(&self, path: &str) -> String {
        let dir = path.trim_matches('/');
        match self.kind {
            PageKind::Status(code) if dir.is_empty() => format!("{code}.html"),
            PageKind::Status(code) => format!("{dir}/{code}.html"),
            PageKind::Page if dir.is_empty() => "index.html".into(),
            PageKind::Page => format!("{dir}/index.html"),
        }
    }
}

/// What a scan found.
#[derive(Debug, Default)]
pub struct Scan {
    pub routes: Vec<RouteFile>,
    /// Candidate GET handlers and their URL patterns, without route groups.
    pub handlers: Vec<(PathBuf, String)>,
    /// Markdown and MDX pages (also in `routes`).
    pub markdown: Vec<PathBuf>,
    /// Files that look like pages but are not built here (endpoints,
    /// route handlers, metadata routes), with the reason.
    pub skipped: Vec<(PathBuf, &'static str)>,
    pub diagnostics: Vec<Diagnostic>,
}

const SCRIPT_EXTENSIONS: &[&str] = &["tsx", "jsx", "ts", "js"];
const LAYOUT_NAMES: &[&str] = &["_layout.tsx", "_layout.ts", "_layout.jsx", "_layout.js"];
/// Error pages that are also boundaries in the browser. A 500.tsx is only
/// the server's page.
const ERROR_NAMES: &[&str] = &["error.tsx", "error.ts", "error.jsx", "error.js"];
fn status_of(base: &str) -> Option<u16> {
    Some(match base {
        "404" | "not-found" => 404,
        "500" | "error" => 500,
        "403" | "forbidden" => 403,
        "401" | "unauthorized" => 401,
        _ => return None,
    })
}

fn is_group(seg: &str) -> bool {
    seg.len() > 2 && seg.starts_with('(') && seg.ends_with(')')
}

/// Scans the pages directory.
pub fn scan(pages_dir: &Path) -> Scan {
    let mut files = Vec::new();
    walk(pages_dir, &mut files);
    files.sort();
    let mut out = Scan::default();
    let mut segments = HashMap::new();
    for f in files {
        let rel_path = f.strip_prefix(pages_dir).unwrap_or(&f);
        let rel_full = rel_path.to_string_lossy().replace('\\', "/");
        let file_name = rel_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some((stem, ext)) = file_name.rsplit_once('.') else {
            continue;
        };
        let markdown = ext == "md" || ext == "mdx";
        if markdown {
            out.markdown.push(f.clone());
        }
        if !(markdown || SCRIPT_EXTENSIONS.contains(&ext)) || file_name.ends_with(".d.ts") {
            continue;
        }
        if stem.starts_with('_') || matches!(stem, "loading" | "template") {
            continue;
        }
        if rel_full.starts_with("api/") {
            out.skipped
                .push((f.clone(), "files under pages/api are not pages"));
            continue;
        }
        // `feed.xml.ts`, `page.server.tsx`: endpoints and tier variants.
        if stem.contains('.')
            && !matches!(
                segment_param(stem),
                Some((_, ParamKind::CatchAll | ParamKind::OptionalCatchAll))
            )
        {
            out.skipped
                .push((f.clone(), "endpoints and tier variants are not pages"));
            continue;
        }
        if stem == "route" {
            if !markdown && !rel_full.split('/').any(|s| s.starts_with('_')) {
                let dir = rel_full.rsplit_once('/').map_or("", |(d, _)| d);
                out.handlers.push((f.clone(), url_of(dir)));
            }
            out.skipped
                .push((f.clone(), "route handlers are not pages"));
            continue;
        }
        if crate::metaroutes::classify(&file_name).is_some() {
            out.skipped
                .push((f.clone(), "metadata routes are not pages"));
            continue;
        }
        if ext == "ts" || ext == "js" {
            let src = std::fs::read_to_string(&f).unwrap_or_default();
            let own = has_default_export(&src);
            if !own && !reexports_default(&src) {
                continue;
            }
            if ext == "ts"
                && let Some(at) = krate_bundler::entry_exports::borrowed_component(&src)
            {
                out.diagnostics.push(borrowed_page(&f, &src, at, own));
            }
            if !own && ext == "ts" {
                out.skipped.push((
                    f.clone(),
                    "a page that exports the component of another module is a .tsx file",
                ));
                continue;
            }
        }
        let rel = match rel_full.rsplit_once('.') {
            Some((r, _)) => r.to_owned(),
            None => rel_full.clone(),
        };
        let dir_rel = rel.rsplit_once('/').map_or("", |(d, _)| d);
        let kind = status_of(stem).map_or(PageKind::Page, PageKind::Status);
        let pattern = match kind {
            PageKind::Status(_) => url_of(dir_rel),
            PageKind::Page => {
                let mut r = rel.as_str();
                if let Some(x) = r.strip_suffix("/index") {
                    r = x;
                }
                if r == "index" || r == "home" {
                    r = "";
                }
                url_of(r)
            }
        };
        let Segment {
            layouts,
            mut errors,
        } = f
            .parent()
            .map(|dir| segment_of(dir, pages_dir, &mut segments))
            .unwrap_or_default();
        // An error page renders outside its own boundary: what it throws
        // goes to the next one up.
        if kind == PageKind::Status(500) {
            errors.retain(|e| e.source.parent() != f.parent());
        }
        out.routes.push(RouteFile {
            source: f,
            rel,
            kind,
            pattern,
            layouts,
            errors,
            segment: None,
        });
    }
    // Route groups are not in the URL, but each can have its own status pages:
    // they answer for the pages below them.
    let mut roles: HashMap<(String, PageKind), Vec<usize>> = HashMap::new();
    for (i, r) in out.routes.iter().enumerate() {
        if matches!(r.kind, PageKind::Status(_)) {
            let role = (r.pattern.clone(), r.kind);
            roles.entry(role).or_default().push(i);
        }
    }
    for same in roles.into_values().filter(|same| same.len() > 1) {
        for i in same {
            let r = &mut out.routes[i];
            let dir = r.rel.rsplit_once('/').map_or("", |(d, _)| d);
            if has_group(dir) {
                r.segment = Some(dir.to_owned());
            }
        }
    }
    // Two files for one URL (index.tsx and home.tsx, about.tsx and
    // about/index.tsx): the first in path order wins, the other is an
    // error.
    let mut seen: HashMap<(String, PageKind), PathBuf> = HashMap::with_capacity(out.routes.len());
    out.routes.retain(|r| {
        let key = (r.place(), r.kind);
        if let Some(first) = seen.get(&key) {
            out.diagnostics.push(
                Diagnostic::error(format!(
                    "{} and {} are both the page for {}",
                    first.display(),
                    r.source.display(),
                    r.pattern
                ))
                .with_hint("remove or rename one of them"),
            );
            return false;
        }
        seen.insert(key, r.source.clone());
        true
    });
    out
}

/// Whether a relative path goes through a route group.
pub(crate) fn has_group(rel: &str) -> bool {
    rel.split('/').any(is_group)
}

/// "/" + the segments of a relative path, route groups removed.
pub(crate) fn url_of(rel: &str) -> String {
    let segs: Vec<&str> = rel
        .split('/')
        .filter(|s| !s.is_empty() && !is_group(s))
        .collect();
    format!("/{}", segs.join("/"))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let path = e.path();
        if entry_is_dir(&e) {
            // Parallel route slots (@name) render inside their layout.
            // Keep `.well-known` for RFC 8615 routes (e.g. security.txt).
            if name.starts_with('@')
                || (name.starts_with('.') && name != ".well-known")
                || name == "node_modules"
            {
                continue;
            }
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// Whether a directory entry is a directory, links followed. The entry's
/// own type answers without a stat for all but links.
pub(crate) fn entry_is_dir(e: &std::fs::DirEntry) -> bool {
    match e.file_type() {
        Ok(t) if !t.is_symlink() => t.is_dir(),
        _ => e.path().is_dir(),
    }
}

/// What wraps the pages of a directory.
#[derive(Clone, Default)]
struct Segment {
    layouts: Vec<PathBuf>,
    errors: Vec<ErrorBoundary>,
}

/// The `_layout` and `error` files from the pages directory down to `dir`.
/// The files of one directory share them, so each directory is looked up
/// once. An error page is inside the layout next to it.
fn segment_of(dir: &Path, pages_dir: &Path, known: &mut HashMap<PathBuf, Segment>) -> Segment {
    if let Some(s) = known.get(dir) {
        return s.clone();
    }
    let mut segment = match dir.parent() {
        Some(parent) if dir != pages_dir && dir.starts_with(pages_dir) => {
            segment_of(parent, pages_dir, known)
        }
        _ => Segment::default(),
    };
    let find = |names: &[&str]| names.iter().map(|n| dir.join(n)).find(|p| p.is_file());
    segment.layouts.extend(find(LAYOUT_NAMES));
    if let Some(source) = find(ERROR_NAMES) {
        segment.errors.push(ErrorBoundary {
            layouts: segment.layouts.len(),
            source,
        });
    }
    known.insert(dir.to_path_buf(), segment.clone());
    segment
}

/// The layouts of the pages directory's root (a generated page that asks
/// for the site's root layout gets these).
pub fn root_layouts(pages_dir: &Path) -> Vec<PathBuf> {
    LAYOUT_NAMES
        .iter()
        .map(|n| pages_dir.join(n))
        .find(|p| p.is_file())
        .into_iter()
        .collect()
}

/// The warning for a `.ts` page whose component is another module's: a page
/// renders it as a tag, which only a `.tsx` file can hold. `built` is for the
/// forms that still render in the browser.
fn borrowed_page(path: &Path, src: &str, at: usize, built: bool) -> Diagnostic {
    let line = src[..at].matches('\n').count() + 1;
    let col = at - src[..at].rfind('\n').map_or(0, |i| i + 1) + 1;
    let what = if built {
        "this .ts page takes its component from another module, so its HTML is empty until the browser has run its script"
    } else {
        "this .ts file is not built: a page that takes its component from another module has to be a .tsx file"
    };
    let name = path
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Diagnostic::error(what)
        .with_severity(krate_diag::Severity::Warning)
        .with_span(path.to_string_lossy(), line as i64, col as i64)
        .with_hint(format!(
            "rename it to {name}.tsx, or start its name with an underscore when it is not a page"
        ))
}

/// Whether the text of a `.ts`/`.js` file in the pages directory
/// default-exports something (a page component); other modules there are
/// helpers.
fn has_default_export(src: &str) -> bool {
    src.contains("export default") || src.contains("as default")
}

/// Whether a file exports the default export of another module as its own:
/// `export { default } from "./Home"`.
fn reexports_default(src: &str) -> bool {
    src.match_indices("export").any(|(i, word)| {
        src[i + word.len()..]
            .trim_start()
            .strip_prefix('{')
            .and_then(|rest| rest.split_once('}'))
            .is_some_and(|(names, rest)| {
                rest.trim_start().starts_with("from")
                    && names.split(',').any(|n| n.trim() == "default")
            })
    })
}

/// The params of one page of a dynamic route.
pub type Params = serde_json::Map<String, serde_json::Value>;

/// The URL path of a dynamic route for `params`: `/video/[id]` with
/// `{id: "abc"}` gives `/video/abc`. A catch-all takes an array of
/// segments or a string with `/`; an optional catch-all may be missing.
pub fn fill_pattern(pattern: &str, params: &Params) -> Result<String, String> {
    let mut out = Vec::new();
    for seg in pattern.split('/').filter(|s| !s.is_empty()) {
        let Some((name, kind)) = segment_param(seg) else {
            out.push(seg.to_owned());
            continue;
        };
        let value = params.get(name);
        let parts: Vec<String> = match (value, kind) {
            (None | Some(serde_json::Value::Null), ParamKind::OptionalCatchAll) => Vec::new(),
            (None, _) => return Err(format!("missing the {name:?} param")),
            (
                Some(serde_json::Value::Array(a)),
                ParamKind::CatchAll | ParamKind::OptionalCatchAll,
            ) => a.iter().map(param_text).collect::<Result<_, _>>()?,
            (Some(v), ParamKind::CatchAll | ParamKind::OptionalCatchAll) => {
                param_text(v)?.split('/').map(str::to_owned).collect()
            }
            (Some(v), ParamKind::One) => {
                let t = param_text(v)?;
                if t.contains('/') {
                    return Err(format!("the {name:?} param {t:?} contains a slash"));
                }
                vec![t]
            }
        };
        // Splitting the empty slug of an index document produces [""]. Only
        // the optional catch-all can represent that document at the root.
        if matches!(kind, ParamKind::OptionalCatchAll)
            && matches!(parts.as_slice(),[only] if only.is_empty())
        {
            continue;
        }
        for p in parts {
            if !portable_segment(&p) {
                return Err(format!("the {name:?} param has an invalid segment {p:?}"));
            }
            out.push(p);
        }
    }
    Ok(format!("/{}", out.join("/")))
}

#[test]
fn migrate_empty_optional_slug_is_an_index_only() {
    let mut params = Params::new();
    params.insert("slug".into(), serde_json::json!([""]));
    assert_eq!(fill_pattern("/docs/[[...slug]]", &params).unwrap(), "/docs");
    assert!(fill_pattern("/docs/[...slug]", &params).is_err());
    params.insert("slug".into(), serde_json::json!(["a", ""]));
    assert!(fill_pattern("/docs/[[...slug]]", &params).is_err());
}

/// A path segment that names a directory inside the output on every OS:
/// not empty, `.` or `..`; no separators, drive prefixes (`C:`) or
/// characters Windows reserves; no trailing dot or space; not a Windows
/// device name (`CON`, `nul.txt`, `COM1`).
pub(crate) fn portable_segment(p: &str) -> bool {
    const RESERVED: &[&str] = &["CON", "PRN", "AUX", "NUL"];
    if p.is_empty() || p == "." || p == ".." || p.ends_with(['.', ' ']) {
        return false;
    }
    if p.chars().any(|c| {
        c.is_control() || matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*')
    }) {
        return false;
    }
    let stem = p
        .split('.')
        .next()
        .unwrap_or(p)
        .trim_end()
        .to_ascii_uppercase();
    let device = RESERVED.contains(&stem.as_str())
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    !device
}

/// The path of a page's files for a URL path. `krate dev` renders URLs no one
/// listed, whose segments may not be file names on Windows: those have the
/// characters in question percent-encoded, on every system.
pub fn storable_path(path: &str) -> std::borrow::Cow<'_, str> {
    // A segment that looks encoded is encoded too, so no two URLs share a file.
    let encoded = |s: &str| {
        s.as_bytes()
            .windows(3)
            .any(|w| w[0] == b'%' && w[1].is_ascii_hexdigit() && w[2].is_ascii_hexdigit())
    };
    let kept = |s: &str| s.is_empty() || (portable_segment(s) && !encoded(s));
    if path.split('/').all(kept) {
        return path.into();
    }
    let segments: Vec<String> = path
        .split('/')
        .map(|s| {
            if kept(s) {
                return s.to_owned();
            }
            let mut out = String::with_capacity(s.len() + 8);
            for (i, c) in s.char_indices() {
                let end = i + c.len_utf8() == s.len();
                let device = i == 0 && !portable_segment(s) && portable_segment(&format!("_{s}"));
                if c.is_control()
                    || matches!(c, '%' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*')
                    || (end && matches!(c, '.' | ' '))
                    || device
                {
                    let mut utf8 = [0; 4];
                    for b in c.encode_utf8(&mut utf8).bytes() {
                        out.push_str(&format!("%{b:02X}"));
                    }
                } else {
                    out.push(c);
                }
            }
            out
        })
        .collect();
    segments.join("/").into()
}

fn param_text(v: &serde_json::Value) -> Result<String, String> {
    match v {
        serde_json::Value::String(s) => Ok(s.clone()),
        serde_json::Value::Number(n) => Ok(n.to_string()),
        other => Err(format!("a param must be a string, not {other}")),
    }
}

/// The params a page receives for a URL of its route: strings, and for a
/// catch-all the segments joined with `/` (what the browser computes from
/// the URL too, see the bundler's krateRouteParams).
pub fn page_params(pattern: &str, path: &str) -> Params {
    let segs: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let mut out = Params::new();
    for (i, seg) in segs.iter().enumerate() {
        let Some((name, kind)) = segment_param(seg) else {
            continue;
        };
        let v = match kind {
            ParamKind::One => parts.get(i).copied().unwrap_or("").to_owned(),
            _ => parts.get(i..).map(|p| p.join("/")).unwrap_or_default(),
        };
        out.insert(name.to_owned(), v.into());
        if kind != ParamKind::One {
            break;
        }
    }
    out
}

/// The placeholder a fallback template is rendered with for a param; the
/// server substitutes the matched URL segment per request.
pub fn sentinel(name: &str) -> String {
    format!("__KRATE_PARAM_{name}__")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(v: serde_json::Value) -> Params {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn patterns_fill_and_read_back() {
        let p = params(serde_json::json!({"id": "abc"}));
        assert_eq!(fill_pattern("/video/[id]", &p).unwrap(), "/video/abc");
        let p = params(serde_json::json!({"slug": ["a", "b"]}));
        assert_eq!(fill_pattern("/docs/[...slug]", &p).unwrap(), "/docs/a/b");
        assert_eq!(
            fill_pattern("/docs/[[...slug]]", &Params::new()).unwrap(),
            "/docs"
        );
        assert!(fill_pattern("/video/[id]", &Params::new()).is_err());
        let bad = params(serde_json::json!({"id": "../x"}));
        assert!(fill_pattern("/video/[id]", &bad).is_err());
        for bad in [
            "C:", "a:b", "x?", "a*", "a|b", "a<b", "a\"b", "con", "NUL.txt", "com1", "lpt9.md",
            "a.", "a ", "\u{1}",
        ] {
            let p = params(serde_json::json!({ "id": bad }));
            assert!(fill_pattern("/video/[id]", &p).is_err(), "{bad:?}");
        }
        // A catch-all never leaves the output, whatever its segments.
        for bad in [
            serde_json::json!(["a", "..", "b"]),
            serde_json::json!(["C:", "x"]),
            serde_json::json!("a/../../x"),
            serde_json::json!("a\\..\\x"),
            serde_json::json!(["/etc"]),
        ] {
            let p = params(serde_json::json!({ "slug": bad }));
            assert!(fill_pattern("/docs/[...slug]", &p).is_err(), "{p:?}");
        }
        for ok in ["caf\u{e9}", "a.b", "v1.2", "com10", "console", "-x_"] {
            let p = params(serde_json::json!({ "id": ok }));
            assert_eq!(
                fill_pattern("/video/[id]", &p).unwrap(),
                format!("/video/{ok}")
            );
        }
        assert_eq!(
            page_params("/docs/[...slug]", "/docs/a/b"),
            params(serde_json::json!({"slug": "a/b"}))
        );
    }

    #[test]
    fn w5a_scan_catch_all_files() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["[...slug].tsx", "[[...path]].tsx", "page.server.tsx"] {
            std::fs::write(dir.path().join(file), "").unwrap();
        }
        let result = scan(dir.path());
        assert_eq!(result.routes.len(), 2);
        assert_eq!(result.skipped.len(), 1);
    }

    #[test]
    fn ts_pages_that_borrow_their_component_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        for (file, text) in [
            ("a.ts", "// a\n  export { default } from '../Home';"),
            ("b.ts", "import H from '../Home';\nexport default H;"),
            ("c.ts", "export { Home as default } from '../Home';"),
            ("d.ts", "export default function D() { return null; }"),
            ("e.ts", "export const helper = 1;"),
            ("f.js", "export { default } from '../Home';"),
            ("g.tsx", "export { default } from '../Home';"),
        ] {
            std::fs::write(dir.path().join(file), text).unwrap();
        }
        let s = scan(dir.path());
        let built: Vec<&str> = s.routes.iter().map(|r| r.rel.as_str()).collect();
        assert_eq!(built, ["b", "c", "d", "f", "g"]);
        let warned: Vec<(String, i64, i64, bool)> = s
            .diagnostics
            .iter()
            .map(|d| {
                assert!(d.is_warning() && d.hint.contains(".tsx"), "{d:?}");
                let file = Path::new(&d.file).file_name().unwrap();
                let left_out = d.message.contains("not built");
                (file.to_string_lossy().into_owned(), d.line, d.col, left_out)
            })
            .collect();
        assert_eq!(
            warned,
            [
                ("a.ts".into(), 2, 3, true),
                ("b.ts".into(), 2, 1, false),
                ("c.ts".into(), 1, 1, false)
            ]
        );
    }

    #[test]
    fn scans_conventions() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        for f in [
            "index.tsx",
            "about.tsx",
            "_layout.tsx",
            "loading.tsx",
            "404.tsx",
            "(marketing)/pricing.tsx",
            "blog/index.tsx",
            "blog/[slug].tsx",
            "blog/_layout.tsx",
            "blog/error.tsx",
            "feed.xml.ts",
            "sitemap.ts",
            "notes.md",
            "@modal/login.tsx",
            "api/hello.ts",
        ] {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "export default function P() { return null }").unwrap();
        }
        let s = scan(&dir);
        let got: Vec<(String, String, PageKind, usize)> = s
            .routes
            .iter()
            .map(|r| (r.rel.clone(), r.pattern.clone(), r.kind, r.layouts.len()))
            .collect();
        assert_eq!(
            got,
            vec![
                (
                    "(marketing)/pricing".into(),
                    "/pricing".into(),
                    PageKind::Page,
                    1
                ),
                ("404".into(), "/".into(), PageKind::Status(404), 1),
                ("about".into(), "/about".into(), PageKind::Page, 1),
                (
                    "blog/[slug]".into(),
                    "/blog/[slug]".into(),
                    PageKind::Page,
                    2
                ),
                (
                    "blog/error".into(),
                    "/blog".into(),
                    PageKind::Status(500),
                    2
                ),
                ("blog/index".into(), "/blog".into(), PageKind::Page, 2),
                ("index".into(), "/".into(), PageKind::Page, 1),
                ("notes".into(), "/notes".into(), PageKind::Page, 1),
            ]
        );
        assert_eq!(s.markdown.len(), 1);
        assert_eq!(s.skipped.len(), 3);
        // The error page is around the pages of its directory, inside the
        // layout there, and not around itself.
        let errors: Vec<usize> = s.routes.iter().map(|r| r.errors.len()).collect();
        assert_eq!(errors, [0, 0, 0, 1, 0, 1, 0, 0]);
        assert_eq!(
            s.routes[5].errors,
            [ErrorBoundary {
                layouts: 2,
                source: dir.join("blog/error.tsx"),
            }]
        );
        let blog_error = &s.routes[4];
        assert_eq!(blog_error.html_file("/blog"), "blog/500.html");
        assert_eq!(s.routes[1].html_file("/"), "404.html");
        assert_eq!(s.routes[2].html_file("/about"), "about/index.html");
    }

    /// Go's findRouteStack: from the inside out, an error page outside its
    /// own boundary but inside the ones above; 500.tsx is only a page.
    #[test]
    fn error_boundaries_of_nested_directories() {
        let tmp = tempfile::tempdir().unwrap();
        for f in [
            "error.tsx",
            "a/_layout.tsx",
            "a/error.jsx",
            "a/not-found.tsx",
            "a/b/500.tsx",
            "a/b/index.tsx",
        ] {
            let p = tmp.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "").unwrap();
        }
        let s = scan(tmp.path());
        let got: Vec<(&str, Vec<(usize, String)>)> = s
            .routes
            .iter()
            .map(|r| {
                let of = |e: &ErrorBoundary| {
                    let rel = e.source.strip_prefix(tmp.path()).unwrap();
                    (e.layouts, rel.to_string_lossy().replace('\\', "/"))
                };
                (r.rel.as_str(), r.errors.iter().map(of).collect())
            })
            .collect();
        let root = (0, "error.tsx".to_owned());
        let a = (1, "a/error.jsx".to_owned());
        assert_eq!(
            got,
            [
                ("a/b/500", vec![root.clone(), a.clone()]),
                ("a/b/index", vec![root.clone(), a.clone()]),
                ("a/error", vec![root.clone()]),
                ("a/not-found", vec![root, a]),
                ("error", vec![]),
            ]
        );
    }

    #[test]
    fn first_of_two_files_for_one_url_wins() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("about")).unwrap();
        for f in ["about.tsx", "about/index.tsx", "about/404.tsx", "home.tsx"] {
            std::fs::write(dir.path().join(f), "").unwrap();
        }
        let s = scan(dir.path());
        let rels: Vec<&str> = s.routes.iter().map(|r| r.rel.as_str()).collect();
        // The status page of /about has its URL but is another kind.
        assert_eq!(rels, ["about/404", "about/index", "home"]);
        assert_eq!(s.diagnostics.len(), 1);
        assert!(
            s.diagnostics[0]
                .message
                .contains("are both the page for /about")
        );
    }

    #[test]
    fn route_groups_have_status_pages_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        for f in [
            "(app)/error.tsx",
            "(app)/x/404.tsx",
            "(site)/error.tsx",
            "(site)/500.tsx",
            "(site)/x/404.tsx",
            "(site)/y/404.tsx",
            "error.tsx",
        ] {
            let p = dir.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "").unwrap();
        }
        let s = scan(dir.path());
        let files: Vec<String> = s.routes.iter().map(|r| r.html_file(&r.place())).collect();
        assert_eq!(
            files,
            [
                "(app)/500.html",
                "(app)/x/404.html",
                "(site)/500.html",
                "(site)/x/404.html",
                // No other group has one there.
                "y/404.html",
                "500.html",
            ]
        );
        // error.tsx and 500.tsx of one directory are one role.
        assert_eq!(s.diagnostics.len(), 1, "{:?}", s.diagnostics);
    }

    #[test]
    fn urls_have_files_on_every_system() {
        for same in ["/", "/blog/a", "/caf\u{e9} 50%/[slug]", "/a/"] {
            assert_eq!(storable_path(same), same);
        }
        for (url, file) in [
            ("/a\"<", "/a%22%3C"),
            ("/a%22", "/a%2522"),
            ("/con/x", "/%63on/x"),
            ("/NUL.txt", "/%4EUL.txt"),
            ("/a./b ", "/a%2E/b%20"),
            ("/\u{1}?", "/%01%3F"),
            ("/c:/..", "/c%3A/.%2E"),
        ] {
            let stored = storable_path(url);
            assert_eq!(stored, file);
            assert!(stored.split('/').skip(1).all(portable_segment), "{stored}");
        }
    }
}
