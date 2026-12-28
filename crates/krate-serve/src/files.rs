//! Static files from the build output: content types, precompressed
//! `.br`/`.gz` siblings chosen by `Accept-Encoding`, validators
//! (`ETag`, `Last-Modified`), conditional requests and single byte ranges.
//!
//! Files are streamed in fixed-size chunks, so serving a large file never
//! holds it in memory.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use bytes::Bytes;
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::{Method, StatusCode};

use crate::body::{Body, Response};

/// `Cache-Control` of content-hashed build assets.
pub const IMMUTABLE: &str = "public, max-age=31536000, immutable";

/// Build-time GET responses travel as ordinary files. Preserve their
/// response headers when serving that file, including on a HEAD request.
pub(crate) fn static_route_headers(out: &Path) -> Result<HashMap<String, HeaderMap>, String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Entry {
        url: String,
        #[serde(default)]
        content_type: String,
        #[serde(default)]
        headers: HashMap<String, String>,
    }
    let path = out.join(".krate/static-routes.json");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let entries: Vec<Entry> = serde_json::from_slice(&bytes)
        .map_err(|e| format!("{}: invalid static routes: {e}", path.display()))?;
    let mut routes = HashMap::new();
    for mut entry in entries {
        if !entry.content_type.is_empty() {
            entry
                .headers
                .insert("content-type".into(), entry.content_type);
        }
        let headers = HeaderMap::try_from(&entry.headers)
            .map_err(|e| format!("invalid headers for {}: {e}", entry.url))?;
        routes.insert(entry.url, headers);
    }
    Ok(routes)
}

/// Maps a decoded URL path to a file below `root`, refusing anything that
/// is not a plain relative path (`..`, drive prefixes, NUL, backslashes)
/// and hidden segments (`.krate`, `.git`, `.env`). On Windows also the other
/// names a file answers to: streams, short names and dropped endings.
pub fn safe_join(root: &Path, url_path: &str) -> Option<PathBuf> {
    if url_path.contains('\0') || url_path.contains('\\') {
        return None;
    }
    let mut out = root.to_path_buf();
    for seg in url_path.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if cfg!(windows) && is_windows_alias(seg, &out) {
            return None;
        }
        if seg == ".." || (seg.starts_with('.') && seg != ".well-known") {
            return None;
        }
        let mut comps = Path::new(seg).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(_)), None) => out.push(seg),
            _ => return None,
        }
    }
    Some(out)
}

/// Whether Windows would open something else than a file of this name in
/// `dir`: `a.txt::$DATA` and `a.txt.` are `a.txt`, `KRATE~1` can be `.krate`,
/// and `NUL` is a device.
fn is_windows_alias(seg: &str, dir: &Path) -> bool {
    if seg.contains(':') || seg.ends_with(['.', ' ']) {
        return true;
    }
    let stem = seg.split('.').next().unwrap_or(seg).trim_end();
    let device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .iter()
        .any(|d| stem.eq_ignore_ascii_case(d))
        || stem.get(..3).is_some_and(|p| {
            (p.eq_ignore_ascii_case("com") || p.eq_ignore_ascii_case("lpt"))
                && stem[3..].chars().count() == 1
                && stem[3..].contains(|c: char| c.is_numeric() && c != '0')
        });
    // A real name with a tilde resolves to itself.
    device
        || (seg.contains('~')
            && krate_diag::paths::canonicalize(dir.join(seg)).is_ok_and(|p| {
                p.file_name()
                    .is_none_or(|n| n.to_string_lossy().to_lowercase() != seg.to_lowercase())
            }))
}

/// Whether any segment of the path is hidden (starts with a dot, except
/// RFC 8615 `.well-known`).
pub fn has_hidden_segment(url_path: &str) -> bool {
    url_path
        .split('/')
        .any(|s| s.starts_with('.') && s != "." && s != ".well-known" && !s.is_empty())
}

/// The content type for a file name.
pub fn content_type(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "rss" => "application/rss+xml; charset=utf-8",
        "atom" => "application/atom+xml; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "glb" => "model/gltf-binary",
        "gltf" => "model/gltf+json",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

/// Encodings a client accepts, from `Accept-Encoding` with q-values.
#[derive(Debug, Default, Clone, Copy)]
pub struct Accepts {
    pub br: bool,
    pub gzip: bool,
}

pub fn accepts(headers: &HeaderMap) -> Accepts {
    let mut out = Accepts::default();
    let mut star = None;
    let mut explicit_br = None;
    let mut explicit_gzip = None;
    for v in headers.get_all(header::ACCEPT_ENCODING) {
        let Ok(v) = v.to_str() else { continue };
        for item in v.split(',') {
            let mut parts = item.split(';');
            let name = parts.next().unwrap_or("").trim().to_ascii_lowercase();
            let q = parts
                .filter_map(|p| p.trim().strip_prefix("q="))
                .find_map(|q| q.trim().parse::<f32>().ok())
                .unwrap_or(1.0);
            let ok = q > 0.0;
            match name.as_str() {
                "br" => explicit_br = Some(ok),
                "gzip" | "x-gzip" => explicit_gzip = Some(ok),
                "*" => star = Some(ok),
                _ => {}
            }
        }
    }
    out.br = explicit_br.or(star).unwrap_or(false);
    out.gzip = explicit_gzip.or(star).unwrap_or(false);
    out
}

/// One file to send: the representation chosen and its metadata.
struct Chosen {
    path: PathBuf,
    encoding: Option<&'static str>,
    len: u64,
    modified: Option<SystemTime>,
}

fn stat_file(p: &Path) -> Option<std::fs::Metadata> {
    std::fs::metadata(p).ok().filter(|m| m.is_file())
}

fn choose(file: &Path, meta: &std::fs::Metadata, acc: Accepts) -> (Chosen, bool) {
    let mut variants = false;
    for (enc, ok, ext) in [("br", acc.br, "br"), ("gzip", acc.gzip, "gz")] {
        let mut sib = file.as_os_str().to_owned();
        sib.push(".");
        sib.push(ext);
        let sib = PathBuf::from(sib);
        if let Some(m) = stat_file(&sib) {
            variants = true;
            if ok {
                return (
                    Chosen {
                        path: sib,
                        encoding: Some(enc),
                        len: m.len(),
                        modified: m.modified().ok(),
                    },
                    true,
                );
            }
        }
    }
    (
        Chosen {
            path: file.to_path_buf(),
            encoding: None,
            len: meta.len(),
            modified: meta.modified().ok(),
        },
        variants,
    )
}

fn etag(c: &Chosen) -> String {
    let nanos = c
        .modified
        .and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    match c.encoding {
        Some(e) => format!("W/\"{:x}-{:x}-{e}\"", c.len, nanos),
        None => format!("W/\"{:x}-{:x}\"", c.len, nanos),
    }
}

fn etag_matches(list: &str, tag: &str) -> bool {
    let weak = |s: &str| s.trim().trim_start_matches("W/").to_owned();
    let want = weak(tag);
    list.split(',').any(|t| t.trim() == "*" || weak(t) == want)
}

/// A parsed single `Range: bytes=` request.
fn parse_range(v: &str, len: u64) -> Option<Result<(u64, u64), ()>> {
    let spec = v.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        // Multiple ranges: answer with the whole file.
        return None;
    }
    let (a, b) = spec.split_once('-')?;
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        if n == 0 || len == 0 {
            return Some(Err(()));
        }
        let n = n.min(len);
        return Some(Ok((len - n, len - 1)));
    }
    let start: u64 = a.parse().ok()?;
    if start >= len {
        return Some(Err(()));
    }
    let end = if b.is_empty() {
        len - 1
    } else {
        b.parse::<u64>().ok()?.min(len - 1)
    };
    if end < start {
        return None;
    }
    Some(Ok((start, end)))
}

/// Answers a GET or HEAD for `file` (an existing regular file).
pub async fn serve_file(
    method: &Method,
    headers: &HeaderMap,
    file: &Path,
    cache_control: &str,
) -> Response {
    serve_file_with_headers(method, headers, file, cache_control, None).await
}

pub(crate) async fn serve_file_with_headers(
    method: &Method,
    headers: &HeaderMap,
    file: &Path,
    cache_control: &str,
    route_headers: Option<&HeaderMap>,
) -> Response {
    let Some(meta) = stat_file(file) else {
        return crate::body::status(StatusCode::NOT_FOUND);
    };
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let ctype = content_type(name);
    let (chosen, variants) = choose(file, &meta, accepts(headers));
    // Evaluate conditional requests against the validators we actually
    // send. The file server still owns byte ranges and content encoding.
    let value = |key| route_headers?.get(key)?.to_str().ok();
    let tag = value(header::ETAG)
        .map(str::to_owned)
        .unwrap_or_else(|| etag(&chosen));
    let modified = value(header::LAST_MODIFIED)
        .and_then(|v| httpdate::parse_http_date(v).ok())
        .or(chosen.modified);
    let last_mod = modified.map(httpdate::fmt_http_date);

    let mut b = hyper::Response::builder()
        .header(header::CONTENT_TYPE, ctype)
        .header(header::ETAG, &tag)
        .header(header::CACHE_CONTROL, cache_control);
    if let Some(lm) = &last_mod {
        b = b.header(header::LAST_MODIFIED, lm);
    }
    if let Some(route) = route_headers {
        let response = b.headers_mut().expect("valid file headers");
        for (name, value) in route {
            if !matches!(
                *name,
                header::ETAG
                    | header::LAST_MODIFIED
                    | header::CONTENT_LENGTH
                    | header::CONTENT_ENCODING
                    | header::CONTENT_RANGE
                    | header::ACCEPT_RANGES
            ) {
                response.insert(name.clone(), value.clone());
            }
        }
    }
    if variants {
        b = b.header(header::VARY, "Accept-Encoding");
    }
    if let Some(enc) = chosen.encoding {
        b = b.header(header::CONTENT_ENCODING, enc);
    }

    // Conditional requests: If-None-Match wins over If-Modified-Since.
    let not_modified = match headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    {
        Some(inm) => etag_matches(inm, &tag),
        None => match (
            headers
                .get(header::IF_MODIFIED_SINCE)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| httpdate::parse_http_date(v).ok()),
            modified,
        ) {
            (Some(since), Some(m)) => trunc_secs(m) <= since,
            _ => false,
        },
    };
    if not_modified {
        return b
            .status(StatusCode::NOT_MODIFIED)
            .body(Body::empty())
            .expect("valid response");
    }

    let len = chosen.len;
    b = b.header(header::ACCEPT_RANGES, "bytes");
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .filter(|_| if_range_ok(headers, &tag, modified))
        .and_then(|v| parse_range(v, len));
    let (status, start, count) = match range {
        Some(Err(())) => {
            return b
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{len}"))
                .body(Body::empty())
                .expect("valid response");
        }
        Some(Ok((s, e))) => {
            b = b.header(header::CONTENT_RANGE, format!("bytes {s}-{e}/{len}"));
            (StatusCode::PARTIAL_CONTENT, s, e - s + 1)
        }
        None => (StatusCode::OK, 0, len),
    };
    b = b
        .status(status)
        .header(header::CONTENT_LENGTH, count.to_string());
    if *method == Method::HEAD {
        return b.body(Body::empty()).expect("valid response");
    }
    match Body::file_range(&chosen.path, start, count).await {
        Ok(body) => b.body(body).expect("valid response"),
        Err(_) => crate::body::status(StatusCode::NOT_FOUND),
    }
}

fn trunc_secs(t: SystemTime) -> SystemTime {
    match t.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(d.as_secs()),
        Err(_) => t,
    }
}

fn if_range_ok(headers: &HeaderMap, tag: &str, modified: Option<SystemTime>) -> bool {
    let Some(v) = headers.get(header::IF_RANGE).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    if v.starts_with('"') || v.starts_with("W/") {
        // Generated validators are weak. Static responses may supply a strong one.
        return !v.starts_with("W/") && v == tag;
    }
    match (httpdate::parse_http_date(v), modified) {
        (Ok(d), Some(m)) => trunc_secs(m) == d,
        _ => false,
    }
}

/// Whether a URL path names a content-hashed build asset (cached forever);
/// the deploy adapters share the definition.
pub fn is_hashed_asset(url_path: &str) -> bool {
    krate_config::paths::is_hashed_asset(url_path)
}

/// Builds a `HeaderValue`, dropping values that are not valid header text.
pub fn header_value(v: &str) -> Option<HeaderValue> {
    HeaderValue::from_str(v).ok()
}

/// Bytes of a small file read whole (status pages, templates).
pub async fn read_small(p: &Path) -> Option<Bytes> {
    tokio::fs::read(p).await.ok().map(Bytes::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_only_plain_paths() {
        let root = Path::new("/srv");
        assert_eq!(
            safe_join(root, "/a/b.js"),
            Some(PathBuf::from("/srv/a/b.js"))
        );
        assert_eq!(safe_join(root, "/a/../b"), None);
        assert_eq!(safe_join(root, "/.krate/manifest.json"), None);
        assert_eq!(safe_join(root, "/a\\b"), None);
        assert_eq!(safe_join(root, "/a\0"), None);
        for seg in [
            "a.txt::$DATA", "a.txt:x", "a.txt.", "a.txt ", "nul", "CON.txt", "com1", "LPT9.log", "com\u{b9}",
        ] {
            assert!(is_windows_alias(seg, root), "{seg:?}");
        }
        for seg in ["a.txt", "console.js", "com10", "com0", "common", "a~1.js", "null", "\u{e9}t\u{e9}"] {
            assert!(!is_windows_alias(seg, root), "{seg:?}");
        }
        assert_eq!(safe_join(root, "//a//b/"), Some(PathBuf::from("/srv/a/b")));
    }

    #[test]
    fn negotiates_encodings() {
        let mut h = HeaderMap::new();
        h.insert(header::ACCEPT_ENCODING, "gzip, br;q=0".parse().unwrap());
        let a = accepts(&h);
        assert!(a.gzip && !a.br);
        h.insert(
            header::ACCEPT_ENCODING,
            "*;q=0.5, gzip;q=0".parse().unwrap(),
        );
        let a = accepts(&h);
        assert!(a.br && !a.gzip);
        let a = accepts(&HeaderMap::new());
        assert!(!a.br && !a.gzip);
    }

    #[test]
    fn parses_ranges() {
        assert_eq!(parse_range("bytes=0-9", 100), Some(Ok((0, 9))));
        assert_eq!(parse_range("bytes=90-", 100), Some(Ok((90, 99))));
        assert_eq!(parse_range("bytes=-10", 100), Some(Ok((90, 99))));
        assert_eq!(parse_range("bytes=100-", 100), Some(Err(())));
        assert_eq!(parse_range("bytes=0-1,4-5", 100), None);
        assert_eq!(parse_range("items=0-1", 100), None);
    }

    #[test]
    fn hashed_assets() {
        assert!(is_hashed_asset("/assets/index-xQ8bdSRk.js"));
        assert!(is_hashed_asset("/assets/fonts/inter-AbCdEf12.woff2"));
        assert!(is_hashed_asset("/_krate/images/0123abcd_q75_800.webp"));
        assert!(!is_hashed_asset("/assets/logo.png"));
        assert!(!is_hashed_asset("/index-xQ8bdSRk.js"));
    }
}
