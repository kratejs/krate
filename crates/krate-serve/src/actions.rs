//! Server actions on the host (Go's action_handler.go and serve_flash.go).
//!
//! `POST /__krate/action/<id>` is guarded here (POST only, same origin, the
//! body limit, `no-store`, a sanitized same-origin return path for native
//! form posts) and run by the sidecar, which loads the action bundle named
//! by `.krate/actions/manifest.json`. A native form post whose action
//! called notFound(), forbidden() or unauthorized() gets the nearest status
//! page of the page it came from.
//!
//! After a native form post the sidecar redirects back with the returned
//! state in a sealed, HttpOnly `krate_flash` cookie. The next page request
//! carrying it gets the state rendered into a notice in the form that
//! posted (or a hidden carrier at the end of the body) and the cookie is
//! cleared; the hydrated form starts from the `data-krate-flash` payload.

use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hyper::body::Incoming;
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::{Method, Request, StatusCode};

use crate::body::{self, Body, Response};
use crate::server::App;

/// The action endpoint's path prefix.
pub const PREFIX: &str = "/__krate/action/";

/// The flash cookie and its clearing header.
const FLASH_COOKIE: &str = "krate_flash";
const FLASH_CLEAR: &str = "krate_flash=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax";
const FLASH_PREFIX: &str = "f1.";
const FLASH_AAD: &[u8] = b"krate-flash";

/// What the guard passes on to the sidecar.
pub(crate) struct ActionRequest<'a> {
    pub method: &'a Method,
    /// The path with the base path removed.
    pub path: &'a str,
    pub query: &'a str,
    pub headers: &'a HeaderMap,
}

fn header(h: &HeaderMap, name: impl header::AsHeaderName) -> &str {
    h.get(name).and_then(|v| v.to_str().ok()).unwrap_or("")
}

/// The host the client addressed (Go's requestHost).
fn request_host(h: &HeaderMap) -> &str {
    header(h, header::HOST)
}

/// Go's sameOriginActionRequest.
fn same_origin(h: &HeaderMap) -> bool {
    if header(h, "sec-fetch-site").eq_ignore_ascii_case("cross-site") {
        return false;
    }
    let origin = header(h, header::ORIGIN).trim();
    if origin.is_empty() {
        return true;
    }
    match origin_host(origin) {
        Some(host) => host.eq_ignore_ascii_case(request_host(h)),
        None => false,
    }
}

/// The host (with port) of an absolute http(s) URL.
fn origin_host(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .or_else(|| {
            let (scheme, rest) = url.split_once("://")?;
            (!scheme.is_empty()).then_some(rest)
        })?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or(host);
    (!host.is_empty()).then_some(host)
}

fn has_control(s: &str) -> bool {
    s.chars().any(|c| (c as u32) < 0x20 || c as u32 == 0x7f)
}

/// Go's sanitizeActionReturn: a same-origin path, or "".
pub(crate) fn sanitize_return(value: &str, h: &HeaderMap) -> String {
    let v = value.trim();
    if v.is_empty() {
        return String::new();
    }
    if v.starts_with('/')
        && !v.starts_with("//")
        && !v.contains(['\\', '\r', '\n'])
        && !has_control(v)
    {
        return v.to_owned();
    }
    let (scheme, rest) = match v.split_once("://") {
        Some((s, r)) if s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https") => (s, r),
        _ => return String::new(),
    };
    let _ = scheme;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..end];
    if host.is_empty() || !host.eq_ignore_ascii_case(request_host(h)) || has_control(rest) {
        return String::new();
    }
    let mut uri = rest[end..].split('#').next().unwrap_or("").to_owned();
    if uri.is_empty() || uri.starts_with('?') {
        uri.insert(0, '/');
    }
    uri
}

fn query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (crate::url::decode_query(k) == name).then(|| crate::url::decode_query(v))
    })
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Handles `/__krate/action/<id>`.
pub(crate) async fn handle(
    app: &Arc<App>,
    req: ActionRequest<'_>,
    dir: &Path,
    incoming: Incoming,
) -> Response {
    let h = req.headers;
    let fetch_mode = header(h, "x-krate-action").eq_ignore_ascii_case("fetch");
    let fail = |status: StatusCode, msg: &str| -> Response {
        if fetch_mode || header(h, header::ACCEPT).contains("application/json") {
            no_store(body::json(
                status,
                &serde_json::json!({ "ok": false, "error": { "message": msg } }),
            ))
        } else {
            no_store(body::text(status, &format!("{msg}\n")))
        }
    };
    if req.method != Method::POST {
        let mut r = fail(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
        r.headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("POST"));
        return r;
    }
    if !same_origin(h) {
        return fail(StatusCode::FORBIDDEN, "cross-site server action rejected");
    }
    let limit = app.max_body();
    if header(h, header::CONTENT_LENGTH)
        .parse::<u64>()
        .is_ok_and(|n| n > limit)
    {
        return fail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "server action request body too large",
        );
    }
    let mut ret = sanitize_return(
        &query_param(req.query, "__krate_return").unwrap_or_default(),
        h,
    );
    if ret.is_empty() {
        ret = sanitize_return(header(h, "x-krate-return"), h);
    }
    if ret.is_empty() && !fetch_mode {
        ret = sanitize_return(header(h, header::REFERER), h);
    }
    let Some(sc) = app.sidecar.get() else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "renderer unavailable");
    };
    let url = if req.query.is_empty() {
        format!("{}{}", app.base_path(), req.path)
    } else {
        format!("{}{}?{}", app.base_path(), req.path, req.query)
    };
    let mut b = Request::builder().method(Method::POST);
    for (k, v) in h {
        if crate::server::forwardable(k) {
            b = b.header(k, v);
        }
    }
    if fetch_mode {
        b = b.header("x-krate-action", "fetch");
    }
    if !ret.is_empty() {
        b = b.header("x-krate-return", ret.as_str());
    }
    b = b
        .header("x-krate-url", crate::sidecar::header_text(&url))
        .header(
            "x-krate-action-dir",
            crate::sidecar::header_text(&dir.to_string_lossy()),
        )
        .header("x-krate-action-path", crate::sidecar::header_text(req.path));
    let fwd = match b.body(Body::limited(incoming, limit)) {
        Ok(r) => r,
        Err(_) => return fail(StatusCode::BAD_REQUEST, "invalid server action request"),
    };
    let res = match sc.send("/action", fwd).await {
        Ok(r) => r,
        Err(e) => {
            krate_diag::errln!("  [krate] action sidecar unavailable: {e}");
            let mut r = fail(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable");
            r.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
            return r;
        }
    };
    let (mut parts, b) = res.into_parts();
    let fallback = parts.headers.remove("x-krate-fallback").is_some();
    if fallback && !fetch_mode && matches!(parts.status.as_u16(), 401 | 403 | 404) {
        // The nearest status page of the page the form was posted from.
        let from = ret
            .split(['?', '#'])
            .next()
            .filter(|p| !p.is_empty())
            .unwrap_or("/");
        let from = from
            .strip_prefix(app.base_path())
            .filter(|p| p.starts_with('/'))
            .unwrap_or(from);
        let page = crate::render::PageRequest::new(&Method::GET, from, "", h);
        let mut r = app.status_page(parts.status, &page, None).await;
        for c in parts.headers.get_all(header::SET_COOKIE) {
            r.headers_mut().append(header::SET_COOKIE, c.clone());
        }
        return no_store(r);
    }
    // The sidecar sets no-store too: one header, not two.
    parts.headers.remove(header::CACHE_CONTROL);
    no_store(hyper::Response::from_parts(parts, Body::incoming(b)))
}

/// The key flash cookies are sealed with: `KRATE_FLASH_SECRET` when set,
/// else the per-process internal secret (Go's flashSecretFor).
pub(crate) fn flash_secret(internal: &str) -> String {
    match std::env::var("KRATE_FLASH_SECRET") {
        Ok(v) if !v.is_empty() => v,
        _ => internal.to_owned(),
    }
}

fn flash_key(secret: &str) -> ring::aead::LessSafeKey {
    let sum = ring::digest::digest(
        &ring::digest::SHA256,
        format!("krate-flash-seal\0{secret}").as_bytes(),
    );
    let unbound = ring::aead::UnboundKey::new(&ring::aead::AES_256_GCM, sum.as_ref())
        .expect("a SHA-256 sum is an AES-256 key");
    ring::aead::LessSafeKey::new(unbound)
}

/// Go's openFlash: the JSON of a sealed flash cookie value; unsealed when
/// there is no secret.
pub fn open_flash(secret: &str, value: &str) -> Option<Vec<u8>> {
    if secret.is_empty() {
        return URL_SAFE_NO_PAD.decode(value.trim_end_matches('=')).ok();
    }
    let buf = URL_SAFE_NO_PAD
        .decode(value.strip_prefix(FLASH_PREFIX)?)
        .ok()?;
    if buf.len() < 12 + 16 {
        return None;
    }
    let (iv, rest) = buf.split_at(12);
    let nonce = ring::aead::Nonce::try_assume_unique_for_key(iv).ok()?;
    let mut data = rest.to_vec();
    let plain = flash_key(secret)
        .open_in_place(nonce, ring::aead::Aad::from(FLASH_AAD), &mut data)
        .ok()?;
    Some(plain.to_vec())
}

/// Seals flash JSON as the sidecar does (tests, and a host that writes
/// one itself).
pub fn seal_flash(secret: &str, plain: &[u8], iv: [u8; 12]) -> String {
    let mut data = plain.to_vec();
    flash_key(secret)
        .seal_in_place_append_tag(
            ring::aead::Nonce::assume_unique_for_key(iv),
            ring::aead::Aad::from(FLASH_AAD),
            &mut data,
        )
        .expect("sealing a flash value");
    let mut out = iv.to_vec();
    out.extend_from_slice(&data);
    format!("{FLASH_PREFIX}{}", URL_SAFE_NO_PAD.encode(out))
}

/// The flash state a page request carries: the payload as base64url JSON
/// (what the page carries for the hydrated form), its action id and its
/// returned state (Go's requestFlash).
pub(crate) struct Flash {
    pub raw: String,
    pub action: String,
    pub result: serde_json::Value,
}

pub(crate) fn request_flash(h: &HeaderMap, secret: &str) -> Option<Flash> {
    let value = h
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k == FLASH_COOKIE).then(|| v.trim().trim_matches('"').to_owned())
        })
        .filter(|v| !v.is_empty())?;
    let raw = open_flash(secret, &value)?;
    let v: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let action = v.get("a")?.as_str().filter(|a| !a.is_empty())?.to_owned();
    Some(Flash {
        raw: URL_SAFE_NO_PAD.encode(&raw),
        action,
        result: v.get("r").cloned().unwrap_or(serde_json::Value::Null),
    })
}

fn secret_key(k: &str) -> bool {
    let l = k.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "passphrase",
        "passcode",
        "pwd",
        "secret",
        "token",
        "cvc",
        "cvv",
    ]
    .iter()
    .any(|w| l.contains(w))
        || l == "pass"
        || l == "otp"
        || l.contains("apikey")
        || l.contains("api_key")
        || l.contains("api-key")
}

/// Go's flashMessages: the human-readable strings of returned state.
fn flash_messages(v: &serde_json::Value) -> Vec<String> {
    fn walk(v: &serde_json::Value, depth: usize, out: &mut Vec<String>) {
        if depth > 3 {
            return;
        }
        match v {
            serde_json::Value::String(s) => {
                let s = s.trim();
                if !s.is_empty() {
                    out.push(s.to_owned());
                }
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, depth + 1, out)),
            serde_json::Value::Object(m) => {
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort();
                for k in keys {
                    if secret_key(k) {
                        continue;
                    }
                    let x = &m[k];
                    if x.is_string() || x.is_array() || x.is_object() {
                        walk(x, depth + 1, out);
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(v, 0, &mut out);
    out
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// The end of the opening tag of the first `<form>` posting to `action`.
fn action_form_end(page: &str, action: &str) -> Option<usize> {
    let lower = page.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<form") {
        let start = from + i;
        let after = lower.as_bytes().get(start + 5).copied().unwrap_or(b'>');
        let end = start + lower[start..].find('>')?;
        from = end;
        if !(after.is_ascii_whitespace() || after == b'>' || after == b'/') {
            continue;
        }
        let tag = &page[start..=end];
        if let Some(p) = tag.find(PREFIX) {
            let id: String = tag[p + PREFIX.len()..]
                .chars()
                .take_while(|c| {
                    !matches!(c, '"' | '\'' | '?' | '#' | '&' | '/' | '>') && !c.is_whitespace()
                })
                .collect();
            if id == action {
                return Some(end + 1);
            }
        }
    }
    None
}

/// Go's injectFlashNotice.
pub(crate) fn inject_notice(page: &str, f: &Flash) -> Option<String> {
    let msgs = flash_messages(&f.result);
    let at = if msgs.is_empty() {
        None
    } else {
        action_form_end(page, &f.action)
    };
    match at {
        Some(at) => {
            let mut n = format!(
                "<div class=\"krate-flash\" role=\"alert\" data-krate-action=\"{}\" data-krate-flash=\"{}\">",
                esc(&f.action),
                esc(&f.raw)
            );
            for m in msgs {
                n.push_str("<p>");
                n.push_str(&esc(&m));
                n.push_str("</p>");
            }
            n.push_str("</div>");
            Some(format!("{}{n}{}", &page[..at], &page[at..]))
        }
        None => {
            let end = page.to_ascii_lowercase().rfind("</body")?;
            Some(format!(
                "{}<template data-krate-action=\"{}\" data-krate-flash=\"{}\"></template>{}",
                &page[..end],
                esc(&f.action),
                esc(&f.raw),
                &page[end..]
            ))
        }
    }
}

/// Puts flash state into a page response (200 HTML, not encoded) and
/// clears the cookie; other responses pass unchanged.
pub(crate) async fn with_flash(res: Response, f: &Flash) -> Response {
    let html = res.status() == StatusCode::OK
        && res
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|t| t.starts_with("text/html"))
        && !res.headers().contains_key(header::CONTENT_ENCODING);
    if !html {
        return res;
    }
    let (mut parts, b) = res.into_parts();
    let bytes = crate::server::collect(b).await;
    let page = String::from_utf8_lossy(&bytes);
    let Some(out) = inject_notice(&page, f) else {
        return hyper::Response::from_parts(parts, Body::full(bytes));
    };
    parts
        .headers
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    parts.headers.remove(header::ETAG);
    parts.headers.remove(header::LAST_MODIFIED);
    parts.headers.remove(header::CONTENT_LENGTH);
    parts
        .headers
        .append(header::SET_COOKIE, HeaderValue::from_static(FLASH_CLEAR));
    hyper::Response::from_parts(parts, Body::full(out.into_bytes()))
}

/// Request headers removed from a page request that carries flash state:
/// the page is rendered fresh, never answered with 304, a range or a
/// precompressed file.
pub(crate) fn strip_for_flash(h: &mut HeaderMap) {
    for n in [
        header::IF_NONE_MATCH,
        header::IF_MODIFIED_SINCE,
        header::IF_MATCH,
        header::IF_UNMODIFIED_SINCE,
        header::IF_RANGE,
        header::RANGE,
        header::ACCEPT_ENCODING,
    ] {
        h.remove(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(
                header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        h
    }

    #[test]
    fn same_origin_follows_go() {
        assert!(same_origin(&headers(&[("host", "a.test")])));
        assert!(same_origin(&headers(&[
            ("host", "a.test"),
            ("origin", "http://a.test")
        ])));
        assert!(!same_origin(&headers(&[
            ("host", "a.test"),
            ("origin", "http://b.test")
        ])));
        assert!(!same_origin(&headers(&[
            ("host", "a.test"),
            ("sec-fetch-site", "cross-site")
        ])));
        assert!(!same_origin(&headers(&[
            ("host", "a.test"),
            ("origin", "null")
        ])));
    }

    #[test]
    fn return_paths_stay_on_the_site() {
        let h = headers(&[("host", "a.test:8080")]);
        assert_eq!(sanitize_return("/x?y=1", &h), "/x?y=1");
        assert_eq!(sanitize_return("//evil.test/x", &h), "");
        assert_eq!(sanitize_return("/a\\b", &h), "");
        assert_eq!(sanitize_return("http://a.test:8080/p?q#h", &h), "/p?q");
        assert_eq!(sanitize_return("http://a.test:8080", &h), "/");
        assert_eq!(sanitize_return("https://evil.test/p", &h), "");
        assert_eq!(sanitize_return("javascript:alert(1)", &h), "");
    }

    #[test]
    fn flash_round_trip_and_notice() {
        let sealed = seal_flash(
            "s3cret",
            br#"{"a":"abc","r":{"error":"Name is required","password":"x"}}"#,
            [7; 12],
        );
        assert!(open_flash("other", &sealed).is_none());
        let h = headers(&[("cookie", &format!("x=1; krate_flash={sealed}"))]);
        let f = request_flash(&h, "s3cret").unwrap();
        assert_eq!(f.action, "abc");
        let page = "<html><body><form method=\"post\" action=\"/__krate/action/abc\" data-krate-action><input></form></body></html>";
        let out = inject_notice(page, &f).unwrap();
        assert!(out.contains("data-krate-action><div class=\"krate-flash\" role=\"alert\" data-krate-action=\"abc\""), "{out}");
        assert!(
            out.contains("<p>Name is required</p></div><input>"),
            "{out}"
        );
        assert!(!out.contains("<p>x</p>"));
        // No form for the action: a hidden carrier before </body>.
        let out = inject_notice("<body><p>hi</p></body>", &f).unwrap();
        assert!(out.ends_with("></template></body>"), "{out}");
    }
}
