//! The dev overlay's API (Go's `devapi.go`): JSON endpoints under
//! `/__krate/dev`, guarded like the other dev endpoints.
//!
//! - `GET info`: version, start time, log file, docs URL, editors.
//! - `GET code?code=`: a diagnostic code's title and explanation.
//! - `GET route?path=`: the built page that serves a path, its sizes.
//! - `GET routes`: the page and API routes.
//! - `GET activity`: the build records.
//! - `GET logs?since=`: the dev server's console lines.
//! - `GET source?file=&line=&context=`: lines around a project file line.
//! - `GET html?path=`: the built document as text.
//! - `GET fix`, `POST fix`: code fixes (not planned by krate-rs yet: the
//!   preview lists none and applying answers 409).
//! - `POST action`: rebuild a page or everything, clear the cache, restart
//!   the server or its sidecar.

use std::io::{BufRead as _, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use http_body_util::BodyExt as _;
use hyper::header::{self, HeaderValue};
use hyper::{Method, Request, StatusCode};
use krate_serve::body::{self, Response};

use crate::site::Inner;

pub(crate) const BASE: &str = "/__krate/dev";
const DOCS_URL: &str = "https://krate.js.org/docs/reference/diagnostics/#";
const BODY_LIMIT: usize = 64 << 10;
const SOURCE_CONTEXT: usize = 6;
const SOURCE_CONTEXT_MAX: usize = 40;
const SOURCE_LINE_MAX: usize = 500;
const SOURCE_FILE_MAX: u64 = 8 << 20;
const ROUTE_PATHS_MAX: usize = 50;

/// The GUI editors the overlay offers when found on PATH (Go's list).
const EDITORS: &[(&str, &str)] = &[
    ("code", "VS Code"),
    ("code-insiders", "VS Code Insiders"),
    ("cursor", "Cursor"),
    ("windsurf", "Windsurf"),
    ("codium", "VSCodium"),
    ("trae", "Trae"),
    ("zed", "Zed"),
    ("subl", "Sublime Text"),
    ("webstorm", "WebStorm"),
    ("idea", "IntelliJ IDEA"),
    ("phpstorm", "PhpStorm"),
    ("pycharm", "PyCharm"),
    ("goland", "GoLand"),
    ("rider", "Rider"),
    ("rubymine", "RubyMine"),
    ("clion", "CLion"),
    ("studio", "Android Studio"),
    ("mate", "TextMate"),
];

/// Whether `path` is one of the API's endpoints.
pub(crate) fn is_endpoint(path: &str) -> bool {
    path.strip_prefix(BASE)
        .and_then(|r| r.strip_prefix('/'))
        .is_some_and(|name| {
            matches!(
                name,
                "info"
                    | "code"
                    | "route"
                    | "routes"
                    | "activity"
                    | "logs"
                    | "source"
                    | "html"
                    | "fix"
                    | "action"
            )
        })
}

pub(crate) async fn handle(inner: Arc<Inner>, req: Request<hyper::body::Incoming>) -> Response {
    let name = req.uri().path()[BASE.len() + 1..].to_owned();
    let query = parse_query(req.uri().query().unwrap_or(""));
    let q = |k: &str| {
        query
            .iter()
            .find(|(n, _)| n == k)
            .map_or("", |(_, v)| v.as_str())
    };
    let get = matches!(*req.method(), Method::GET | Method::HEAD);
    match name.as_str() {
        "fix" if *req.method() == Method::POST => match read_body(req).await {
            Ok(v) => apply_fix(&inner, &v),
            Err(r) => r,
        },
        "fix" if get => {
            let root = inner.session.root();
            let Some(rel) = fix_file(root, q("file")) else {
                return error(StatusCode::NOT_FOUND, "no such project file");
            };
            match krate_tools::fix::plan_file(root, &rel, &fix_codes(q("code"))) {
                Ok((_, changes)) => json(
                    StatusCode::OK,
                    &serde_json::json!({ "changes": fix_changes(&changes) }),
                ),
                Err(e) => json(
                    StatusCode::OK,
                    &serde_json::json!({ "changes": [], "skipped": e }),
                ),
            }
        }
        "fix" => method_not_allowed("GET, HEAD, POST"),
        "action" if *req.method() == Method::POST => match read_body(req).await {
            Ok(v) => action(&inner, &v).await,
            Err(r) => r,
        },
        "action" => method_not_allowed("POST"),
        _ if !get => method_not_allowed("GET, HEAD"),
        "info" => info(&inner),
        "code" => code(q("code")),
        "route" => route(&inner, q("path")).await,
        "routes" => json(StatusCode::OK, &routes(&inner)),
        "activity" => json(StatusCode::OK, &inner.hub.activity(inner.building())),
        "logs" => {
            let (seq, lines) = inner.hub.logs_since(q("since").parse().unwrap_or(0));
            json(
                StatusCode::OK,
                &serde_json::json!({ "seq": seq, "lines": lines }),
            )
        }
        "source" => source(&inner, q("file"), q("line"), q("context")),
        "html" => html(&inner, q("path")),
        _ => error(StatusCode::NOT_FOUND, "not found"),
    }
}

fn json(status: StatusCode, v: &serde_json::Value) -> Response {
    let mut r = body::json(status, v);
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    r.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    r
}

fn error(status: StatusCode, msg: &str) -> Response {
    json(status, &serde_json::json!({ "error": msg }))
}

fn method_not_allowed(allow: &'static str) -> Response {
    let mut r = error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
    r.headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static(allow));
    r
}

/// A POST's JSON body (Content-Type application/json, at most 64 KiB).
async fn read_body(req: Request<hyper::body::Incoming>) -> Result<serde_json::Value, Response> {
    let json_type = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"));
    if !json_type {
        return Err(error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Content-Type must be application/json",
        ));
    }
    let Ok(b) = http_body_util::Limited::new(req.into_body(), BODY_LIMIT)
        .collect()
        .await
    else {
        return Err(error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request body too large",
        ));
    };
    serde_json::from_slice(&b.to_bytes())
        .map_err(|_| error(StatusCode::BAD_REQUEST, "invalid JSON body"))
}

fn parse_query(q: &str) -> Vec<(String, String)> {
    q.split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (decode(k), decode(v))
        })
        .collect()
}

/// Percent-decoding of a query component (`+` is a space).
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn info(inner: &Inner) -> Response {
    let cfg = inner.session.config();
    let available: Vec<serde_json::Value> = EDITORS
        .iter()
        .filter(|(id, _)| on_path(id))
        .map(|(id, label)| serde_json::json!({ "id": id, "label": label }))
        .collect();
    json(
        StatusCode::OK,
        &serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "startedAt": inner.started_at,
            "logFile": if crate::devlog::log_path(inner.session.root()).is_file() { ".krate/dev.log" } else { "" },
            "docsURL": DOCS_URL,
            "editor": {
                "configured": cfg.dev_server.editor.trim(),
                "available": available,
            },
        }),
    )
}

/// Whether a command is on PATH.
fn on_path(cmd: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| {
        let p = dir.join(cmd);
        if cfg!(windows) {
            p.with_extension("exe").is_file() || p.with_extension("cmd").is_file()
        } else {
            is_executable(&p)
        }
    })
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(p: &Path) -> bool {
    p.is_file()
}

fn code(code: &str) -> Response {
    let code = code.trim().to_ascii_uppercase();
    match krate_diag::lookup(&code).filter(|_| !code.is_empty()) {
        Some(c) => json(
            StatusCode::OK,
            &serde_json::json!({
                "code": c.code,
                "title": c.title,
                "explanation": c.explanation,
                "docsURL": format!("{DOCS_URL}{}", c.code.to_ascii_lowercase()),
            }),
        ),
        None => error(StatusCode::NOT_FOUND, "unknown diagnostic code"),
    }
}

/// A URL path below the base path, as the session resolves it.
fn site_path(inner: &Inner, p: &str) -> String {
    let p = if p.is_empty() { "/" } else { p };
    let base = inner.session.base_path();
    let p = if !base.is_empty() {
        p.strip_prefix(base).unwrap_or(p)
    } else {
        p
    };
    if p.starts_with('/') {
        p.to_owned()
    } else {
        format!("/{p}")
    }
}

fn is_dynamic(pattern: &str) -> bool {
    pattern.contains('[')
}

/// The params a concrete path fills in a pattern.
fn params(pattern: &str, path: &str) -> serde_json::Map<String, serde_json::Value> {
    let mut out = serde_json::Map::new();
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    for (i, seg) in pattern.trim_matches('/').split('/').enumerate() {
        let Some(name) = seg.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
            continue;
        };
        if let Some(rest) = name
            .strip_prefix("[...")
            .or_else(|| name.strip_prefix("..."))
        {
            let rest = rest.trim_end_matches(']');
            out.insert(
                rest.to_owned(),
                segs.get(i..)
                    .map(|s| s.join("/"))
                    .unwrap_or_default()
                    .into(),
            );
            break;
        }
        if let Some(v) = segs.get(i) {
            out.insert(name.to_owned(), (*v).into());
        }
    }
    out
}

async fn route(inner: &Arc<Inner>, p: &str) -> Response {
    let path = site_path(inner, p);
    let Some((t, ready)) = inner.panel_for_path(&path).await else {
        return error(
            StatusCode::NOT_FOUND,
            &format!("no built page serves {path}"),
        );
    };
    let b = &ready.built;
    let pattern = t.route.pattern.clone();
    let root = inner.session.root();
    let rel = |p: &Path| {
        p.strip_prefix(root)
            .unwrap_or(p)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let dynamic = is_dynamic(&pattern);
    let static_paths = if dynamic {
        inner
            .ready_builds()
            .iter()
            .filter(|r| r.built.source == b.source && !is_dynamic(&r.built.path))
            .count()
    } else {
        0
    };
    let mut info = serde_json::json!({
        "path": path,
        "pattern": pattern,
        "source": b.source,
        "mode": b.mode,
        "params": params(&pattern, &path),
        "dynamic": dynamic,
        "staticPaths": static_paths,
        "layouts": t.route.layouts.iter().map(|l| rel(l)).collect::<Vec<_>>(),
        "islands": [],
        "document": b.html_file,
    });
    if b.revalidate > 0 {
        info["revalidate"] = b.revalidate.into();
    }
    let doc = inner.out_dir().join(&b.html_file);
    if let Ok(meta) = std::fs::metadata(&doc)
        && let Ok(t) = meta.modified()
        && let Ok(d) = t.duration_since(std::time::UNIX_EPOCH)
    {
        info["builtAt"] = (d.as_millis() as u64).into();
    }
    let html = std::fs::read_to_string(&doc).ok();
    if let Some(html) = &html {
        info["sizes"] = sizes(inner, html);
    }
    info["islands"] = islands(inner, b).into();
    // checks.budget, and what the page ships as the checks measure it.
    let cfg = inner.session.config();
    let root_s = root.to_string_lossy();
    if let Ok(chk) = krate_config::checks::from_map(cfg.checks.0.as_ref(), &root_s, None) {
        let budget = budget_json(
            chk.js_budget_bytes,
            chk.hydration_budget_bytes,
            chk.island_budget_bytes,
            chk.route_budget_bytes,
        );
        if budget.as_object().is_some_and(|m| !m.is_empty()) {
            info["budget"] = budget;
            if let Some(html) = &html {
                let out = inner.out_dir();
                let size = |f: &String| file_len(&out.join(f));
                let js: i64 = b.scripts.iter().map(size).sum();
                let hydration = b.scripts.first().map_or(0, size);
                let island: i64 = b.island_scripts.iter().map(size).sum();
                let css: i64 = b.stylesheets.iter().map(size).sum();
                let route = html.len() as i64 + css + js + island;
                info["budgetUsage"] = budget_json(js, hydration, island, route);
            }
        }
    }
    json(StatusCode::OK, &info)
}

fn file_len(p: &Path) -> i64 {
    std::fs::metadata(p).map_or(0, |m| m.len() as i64)
}

/// Go's DevRouteBudget: zero fields are left out.
fn budget_json(js: i64, hydration: i64, island: i64, route: i64) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for (k, v) in [
        ("js", js),
        ("hydration", hydration),
        ("islandJS", island),
        ("route", route),
    ] {
        if v != 0 {
            m.insert(k.into(), v.into());
        }
    }
    serde_json::Value::Object(m)
}

/// Go's DevRouteIsland list: each island entry the page loads, one row per
/// island id it mounts, with the entry's gzipped size.
fn islands(inner: &Inner, b: &krate_build::dev::Built) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    for (chunk, ids) in &b.island_ids {
        let Ok(data) = std::fs::read(inner.out_dir().join(chunk)) else {
            continue;
        };
        let gz = gzip_len(&data);
        let fallback = [Path::new(chunk)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()];
        let ids: &[String] = if ids.is_empty() { &fallback } else { ids };
        for id in ids {
            out.push(serde_json::json!({ "id": id, "chunk": chunk, "gzip": gz }));
        }
    }
    out
}

/// The document's own bytes and the scripts and stylesheets it loads,
/// raw and gzipped (the dev overlay script left out, as in Go).
fn sizes(inner: &Inner, html: &str) -> serde_json::Value {
    let (scripts, styles) = page_refs(html);
    let mut s = serde_json::json!({
        "html": html.len(),
        "gzipHtml": gzip_len(html.as_bytes()),
        "js": 0, "css": 0, "gzipJs": 0, "gzipCss": 0, "gzipRuntime": 0, "gzipIslands": 0,
    });
    let add = |s: &mut serde_json::Value, k: &str, n: usize| {
        s[k] = (s[k].as_u64().unwrap_or(0) + n as u64).into();
    };
    for src in scripts {
        if src.ends_with("/krate-dev.js") || src.contains("krate-dev.") {
            continue;
        }
        let Some(path) = out_file(inner, &src) else {
            continue;
        };
        let Ok(data) = std::fs::read(&path) else {
            continue;
        };
        let gz = gzip_len(&data);
        add(&mut s, "js", data.len());
        add(&mut s, "gzipJs", gz);
        if inner.session.runtime_file(&src).is_some() {
            add(&mut s, "gzipRuntime", gz);
        }
    }
    for href in styles {
        if let Some(path) = out_file(inner, &href)
            && let Ok(data) = std::fs::read(&path)
        {
            add(&mut s, "css", data.len());
            add(&mut s, "gzipCss", gzip_len(&data));
        }
    }
    s
}

/// The file a same-origin URL in a document names: a dev output file or
/// a served runtime module.
fn out_file(inner: &Inner, url: &str) -> Option<PathBuf> {
    if url.contains("://") || url.starts_with("//") {
        return None;
    }
    let path = url.split(['?', '#']).next()?;
    let path = site_path(inner, path);
    if let Some(f) = inner.session.runtime_file(&path) {
        return Some(f);
    }
    krate_serve::files::safe_join(inner.out_dir(), &path).filter(|p| p.is_file())
}

/// `<script src>` and stylesheet `<link href>` values of a document.
fn page_refs(html: &str) -> (Vec<String>, Vec<String>) {
    let attr = |tag: &str, name: &str| -> Option<String> {
        let at = tag.find(&format!(" {name}="))? + name.len() + 2;
        let rest = &tag[at..];
        let (q, rest) = match rest.chars().next()? {
            c @ ('"' | '\'') => (c, &rest[1..]),
            _ => (' ', rest),
        };
        Some(rest.split(q).next()?.to_owned())
    };
    let mut scripts = Vec::new();
    let mut styles = Vec::new();
    for part in html.split('<').skip(1) {
        let tag = part.split('>').next().unwrap_or("");
        if tag.starts_with("script ") {
            scripts.extend(attr(tag, "src"));
        } else if tag.starts_with("link ") && tag.contains("stylesheet") {
            styles.extend(attr(tag, "href"));
        } else if tag.starts_with("link ") && tag.contains("modulepreload") {
            scripts.extend(attr(tag, "href"));
        }
    }
    scripts.sort();
    scripts.dedup();
    (scripts, styles)
}

fn gzip_len(data: &[u8]) -> usize {
    use std::io::Write as _;
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = e.write_all(data);
    e.finish().map_or(0, |v| v.len())
}

fn routes(inner: &Inner) -> serde_json::Value {
    let root = inner.session.root();
    let built = inner.ready_builds();
    let mut pages: Vec<serde_json::Value> = Vec::new();
    for r in inner.session.routes() {
        if r.kind != krate_build::routes::PageKind::Page {
            continue;
        }
        let source = r.rel.replace('\\', "/");
        let mine: Vec<_> = built
            .iter()
            .filter(|b| b.built.pattern == r.pattern && !b.built.template)
            .collect();
        let mut paths: Vec<String> = if is_dynamic(&r.pattern) {
            mine.iter().map(|b| b.built.path.clone()).collect()
        } else {
            vec![r.pattern.clone()]
        };
        paths.sort();
        paths.dedup();
        paths.truncate(ROUTE_PATHS_MAX);
        let mut e = serde_json::json!({
            "pattern": r.pattern,
            "source": source,
            "kind": "page",
            "paths": paths,
        });
        // Unbuilt pages have no known mode yet: Go's default.
        let b = mine.first();
        e["mode"] = b.map_or("ssg", |b| b.built.mode.as_str()).into();
        if let Some(b) = b
            && b.built.revalidate > 0
        {
            e["revalidate"] = b.built.revalidate.into();
        }
        pages.push(e);
    }
    pages.sort_by(|a, b| a["pattern"].as_str().cmp(&b["pattern"].as_str()));
    let mut api: Vec<serde_json::Value> = inner
        .session
        .server_sources()
        .api
        .iter()
        .map(|(pattern, src)| {
            let source = src
                .strip_prefix(root)
                .unwrap_or(src)
                .to_string_lossy()
                .replace('\\', "/");
            let paths: Vec<String> = if is_dynamic(pattern) {
                Vec::new()
            } else {
                vec![pattern.clone()]
            };
            serde_json::json!({ "pattern": pattern, "source": source, "kind": "api", "paths": paths })
        })
        .collect();
    // Go API routes, from the Go host's manifest (Go's goRoutes).
    let mut go: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for r in krate_build::goapi::load_manifest(root).unwrap_or_default() {
        let methods = go.entry(r.path.clone()).or_default();
        if !r.method.is_empty() {
            methods.push(r.method);
        }
    }
    for (pattern, mut methods) in go {
        methods.sort();
        // Go routes take precedence over a JS route of the same path.
        if let Some(e) = api.iter_mut().find(|e| e["pattern"] == pattern.as_str()) {
            e["methods"] = methods.into();
            if let Some(m) = e.as_object_mut() {
                m.remove("source");
            }
            continue;
        }
        let paths: Vec<String> = if pattern.contains('{') || is_dynamic(&pattern) {
            Vec::new()
        } else {
            vec![pattern.clone()]
        };
        let mut e = serde_json::json!({ "pattern": pattern, "kind": "api", "paths": paths });
        if !methods.is_empty() {
            e["methods"] = methods.into();
        }
        api.push(e);
    }
    for r in inner.app().map(|a| a.rust.routes()).unwrap_or_default() {
        let paths = if is_dynamic(&r.pattern) {
            Vec::new()
        } else {
            vec![r.pattern.clone()]
        };
        let mut e = serde_json::json!({ "pattern": r.pattern, "source": r.file, "kind": "api", "paths": paths });
        if !r.methods.iter().any(String::is_empty) {
            e["methods"] = r.methods.into();
        }
        api.push(e);
    }
    api.sort_by(|a, b| a["pattern"].as_str().cmp(&b["pattern"].as_str()));
    pages.extend(api);
    serde_json::Value::Array(pages)
}

fn source(inner: &Inner, file: &str, line: &str, context: &str) -> Response {
    let root = inner.session.root();
    let Some(abs) = safe_project_path(root, file) else {
        return error(StatusCode::NOT_FOUND, "no such project file");
    };
    let line: usize = line.parse().unwrap_or(0);
    let ctx = context.parse::<usize>().unwrap_or(SOURCE_CONTEXT);
    match read_source_frame(root, &abs, line, ctx) {
        Some(v) => json(StatusCode::OK, &v),
        None => error(StatusCode::NOT_FOUND, "not a readable text file"),
    }
}

/// The project-relative path of the file a fix request names.
fn fix_file(root: &Path, file: &str) -> Option<String> {
    let abs = safe_project_path(root, file)?;
    let rel = abs.strip_prefix(root).ok()?;
    Some(rel.to_string_lossy().replace('\\', "/"))
}

fn fix_codes(code: &str) -> Vec<String> {
    let code = code.trim();
    if code.is_empty() {
        return Vec::new();
    }
    code.split(',').map(str::to_owned).collect()
}

/// Go's DevFixChange list.
fn fix_changes(changes: &[krate_tools::fix::Change]) -> Vec<serde_json::Value> {
    changes
        .iter()
        .map(|c| {
            serde_json::json!({
                "file": c.file.replace('\\', "/"),
                "line": c.line,
                "col": c.col,
                "code": c.code,
                "from": c.from,
                "to": c.to,
            })
        })
        .collect()
}

/// POST /__krate/dev/fix: `{file, code}` applies one file's safe fixes,
/// `{all: true}` every file's (Go's applyFix).
fn apply_fix(inner: &Inner, v: &serde_json::Value) -> Response {
    let root = inner.session.root();
    if v["all"] == true {
        return match krate_tools::fix::run(root, true) {
            Ok(r) => json(
                StatusCode::OK,
                &serde_json::json!({ "applied": true, "changes": fix_changes(&r.changes) }),
            ),
            Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e),
        };
    }
    let Some(rel) = fix_file(root, v["file"].as_str().unwrap_or("")) else {
        return error(StatusCode::NOT_FOUND, "no such project file");
    };
    match krate_tools::fix::apply_file(root, &rel, &fix_codes(v["code"].as_str().unwrap_or(""))) {
        Ok(changes) => json(
            StatusCode::OK,
            &serde_json::json!({ "applied": !changes.is_empty(), "changes": fix_changes(&changes) }),
        ),
        Err(e) => error(StatusCode::CONFLICT, &e),
    }
}

/// A project file a request names (relative to the root, or absolute
/// inside it).
fn safe_project_path(root: &Path, file: &str) -> Option<PathBuf> {
    let file = file.trim();
    if file.is_empty() {
        return None;
    }
    let p = Path::new(file);
    let rel = if p.is_absolute() {
        p.strip_prefix(root).ok()?.to_string_lossy().into_owned()
    } else {
        file.to_owned()
    };
    krate_serve::files::safe_join(root, &format!("/{}", rel.replace('\\', "/")))
}

/// The lines around `line` (1-based; 0 means the top) of a text file;
/// binary and very large files are refused.
fn read_source_frame(
    root: &Path,
    abs: &Path,
    line: usize,
    ctx: usize,
) -> Option<serde_json::Value> {
    let ctx = ctx.min(SOURCE_CONTEXT_MAX);
    let meta = std::fs::metadata(abs).ok()?;
    if meta.is_dir() || meta.len() > SOURCE_FILE_MAX {
        return None;
    }
    let mut f = std::fs::File::open(abs).ok()?;
    let mut head = vec![0u8; 8192];
    let n = f.read(&mut head).ok()?;
    if head[..n].contains(&0) {
        return None;
    }
    let f = std::fs::File::open(abs).ok()?;
    let line = line.max(1);
    let start = line.saturating_sub(ctx).max(1);
    let end = line + ctx;
    let mut lines = Vec::new();
    for (i, l) in std::io::BufReader::new(f).lines().enumerate() {
        let i = i + 1;
        if i < start {
            continue;
        }
        if i > end {
            break;
        }
        let mut text = l.ok()?.trim_end_matches('\r').to_owned();
        if text.len() > SOURCE_LINE_MAX {
            let mut cut = SOURCE_LINE_MAX;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text.truncate(cut);
            text.push_str("...");
        }
        lines.push(text);
    }
    let file = abs
        .strip_prefix(root)
        .unwrap_or(abs)
        .to_string_lossy()
        .replace('\\', "/");
    Some(serde_json::json!({
        "file": file,
        "lang": source_lang(abs),
        "start": start,
        "lines": lines,
    }))
}

fn source_lang(p: &Path) -> &'static str {
    let ext = p
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "tsx" => "tsx",
        "ts" | "mts" | "cts" => "ts",
        "jsx" => "jsx",
        "js" | "mjs" | "cjs" => "js",
        "css" => "css",
        "json" => "json",
        "md" => "md",
        "mdx" => "mdx",
        "go" => "go",
        "rs" => "rust",
        "html" | "htm" => "html",
        "svg" => "svg",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        _ => "text",
    }
}

fn html(inner: &Inner, p: &str) -> Response {
    let path = site_path(inner, p);
    let doc = inner
        .ready_for_path(&path)
        .map(|(_, r)| inner.out_dir().join(&r.built.html_file));
    let Some(data) = doc.and_then(|d| std::fs::read(d).ok()) else {
        return error(
            StatusCode::NOT_FOUND,
            &format!("no built document for {path}"),
        );
    };
    let mut r = body::text(StatusCode::OK, &String::from_utf8_lossy(&data));
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    r.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    r
}

async fn action(inner: &Arc<Inner>, req: &serde_json::Value) -> Response {
    let name = req["action"].as_str().unwrap_or("");
    let accepted = || {
        json(
            StatusCode::ACCEPTED,
            &serde_json::json!({ "ok": true, "action": name }),
        )
    };
    match name {
        "rebuild-page" => {
            let route = req["route"].as_str().unwrap_or("");
            let path = site_path(inner, route);
            let Some((t, _)) = inner.ready_for_path(&path) else {
                return error(StatusCode::NOT_FOUND, &format!("no page serves {route}"));
            };
            inner.session.drop_cached(&t);
            let me = inner.clone();
            tokio::spawn(async move { me.invalidate_keys(vec![t.key], Vec::new()).await });
            accepted()
        }
        "rebuild-all" | "clear-cache" => {
            let me = inner.clone();
            tokio::spawn(async move { me.drop_all().await });
            accepted()
        }
        "restart-server" => {
            inner.hub.log(
                "krate",
                "  \x1b[33mrestarting (requested by the dev overlay)...\x1b[0m",
                false,
            );
            let _ = inner.restart.send(true);
            accepted()
        }
        "restart-sidecar" => match req["target"].as_str().unwrap_or("") {
            // One sidecar runs every request-time page and API route.
            "ssr" | "api" if inner.restart_sidecar() => accepted(),
            t @ ("go" | "rust") if inner.restart_api_host(t) => accepted(),
            "ssr" | "api" | "go" | "rust" => {
                error(StatusCode::CONFLICT, "that sidecar is not running")
            }
            _ => error(
                StatusCode::BAD_REQUEST,
                "target must be ssr, api, go or rust",
            ),
        },
        _ => error(StatusCode::BAD_REQUEST, "unknown action"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert!(is_endpoint("/__krate/dev/route"));
        assert!(!is_endpoint("/__krate/dev/nope"));
        assert!(!is_endpoint("/__krate/devx/route"));
        assert_eq!(decode("a%2Fb+c"), "a/b c");
        assert_eq!(decode("100%"), "100%");
        let p = params("/blog/[slug]/[...rest]", "/blog/a/x/y/");
        assert_eq!(p["slug"], "a");
        assert_eq!(p["rest"], "x/y");
        let (s, c) = page_refs(
            "<link rel=\"stylesheet\" href=\"/a.css\"><script type=\"module\" src=\"/b.js\"></script><link rel=\"modulepreload\" href=\"/c.js\">",
        );
        assert_eq!(s, ["/b.js", "/c.js"]);
        assert_eq!(c, ["/a.css"]);
        assert_eq!(source_lang(Path::new("x.mjs")), "js");
    }
}
