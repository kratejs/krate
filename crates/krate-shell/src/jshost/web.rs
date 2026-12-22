//! What the Web API modules in `js/webapi` need from Rust: URL parsing,
//! digests, random numbers, multipart bodies and HTTP.

use std::sync::OnceLock;
use std::time::Duration;

use ring::{digest, hmac, pbkdf2};
use serde::{Deserialize, Serialize};
use serde_json::json;
use url::Url;

/// A Web API module: its name, the modules it needs, its globals and source.
/// A module is evaluated when one of its globals is read for the first time.
pub struct Feature {
    pub name: &'static str,
    pub requires: &'static [&'static str],
    pub globals: &'static [&'static str],
    pub source: &'static str,
}

macro_rules! features {
    ($($name:literal $requires:tt => $globals:tt),* $(,)?) => {
        &[$(Feature {
            name: $name,
            requires: &$requires,
            globals: &$globals,
            source: include_str!(concat!("../../js/webapi/", $name, ".js")),
        }),*]
    };
}

pub const CORE: &str = include_str!("../../js/webapi/core.js");

#[rustfmt::skip]
pub const FEATURES: &[Feature] = features! {
    "console" [] => ["console"],
    "events" [] => ["DOMException", "Event", "EventTarget", "AbortSignal", "AbortController"],
    "timers" [] => ["setTimeout", "setInterval", "setImmediate", "clearTimeout", "clearInterval", "clearImmediate", "queueMicrotask", "performance"],
    "encoding" [] => ["btoa", "atob", "TextEncoder", "TextDecoder"],
    "clone" [] => ["structuredClone"],
    "url" [] => ["URLSearchParams", "URL"],
    "fetch" ["events", "url"] => ["Headers", "Request", "Response", "fetch", "WebSocket", "EventSource"],
    "streams" [] => ["ReadableStream", "ReadableStreamDefaultReader", "WritableStream", "TransformStream", "CompressionStream", "DecompressionStream"],
    "formdata" [] => ["Blob", "File", "FormData"],
    "crypto" [] => ["CryptoKey", "crypto"],
};

/// The parts of a URL as JSON, or `None` when it does not parse.
pub fn parse_url(input: &str, base: &str) -> Option<String> {
    let u = if base.is_empty() {
        Url::parse(input).ok()?
    } else {
        Url::parse(base).ok()?.join(input).ok()?
    };
    let hostname = u.host_str().unwrap_or_default();
    let port = u.port().map(|p| p.to_string()).unwrap_or_default();
    let host = if port.is_empty() {
        hostname.to_owned()
    } else {
        format!("{hostname}:{port}")
    };
    let after = |mark: char, v: Option<&str>| match v {
        Some(v) if !v.is_empty() => format!("{mark}{v}"),
        _ => String::new(),
    };
    Some(
        json!({
            "href": u.as_str(),
            "origin": u.origin().ascii_serialization(),
            "protocol": format!("{}:", u.scheme()),
            "username": u.username(),
            "password": u.password().unwrap_or_default(),
            "host": host,
            "hostname": hostname,
            "port": port,
            "pathname": u.path(),
            "search": after('?', u.query()),
            "hash": after('#', u.fragment()),
        })
        .to_string(),
    )
}

/// The most bytes a key derivation may ask for, against a typo.
const MAX_DERIVED: usize = 1 << 16;
const MAX_RANDOM: usize = 1 << 16;

pub fn random(n: usize) -> Result<Vec<u8>, String> {
    if n > MAX_RANDOM {
        return Err("invalid random length".into());
    }
    let mut out = vec![0; n];
    getrandom::fill(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

pub fn hash(name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    let algorithm = match name {
        "sha1" => &digest::SHA1_FOR_LEGACY_USE_ONLY,
        "sha256" => &digest::SHA256,
        "sha384" => &digest::SHA384,
        "sha512" => &digest::SHA512,
        _ => return Err(format!("unsupported hash {name:?}")),
    };
    Ok(digest::digest(algorithm, data).as_ref().to_vec())
}

pub fn sign(name: &str, key: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
    let algorithm = match name {
        "sha1" => hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
        "sha256" => hmac::HMAC_SHA256,
        "sha384" => hmac::HMAC_SHA384,
        "sha512" => hmac::HMAC_SHA512,
        _ => return Err(format!("unsupported hash {name:?}")),
    };
    let key = hmac::Key::new(algorithm, key);
    Ok(hmac::sign(&key, data).as_ref().to_vec())
}

pub fn derive(
    name: &str,
    password: &[u8],
    salt: &[u8],
    iterations: u32,
    size: usize,
) -> Result<Vec<u8>, String> {
    let algorithm = match name {
        "sha1" => pbkdf2::PBKDF2_HMAC_SHA1,
        "sha256" => pbkdf2::PBKDF2_HMAC_SHA256,
        "sha384" => pbkdf2::PBKDF2_HMAC_SHA384,
        "sha512" => pbkdf2::PBKDF2_HMAC_SHA512,
        _ => return Err(format!("unsupported hash {name:?}")),
    };
    let rounds = std::num::NonZeroU32::new(iterations)
        .filter(|_| (1..=MAX_DERIVED).contains(&size))
        .ok_or_else(|| format!("pbkdf2: invalid iterations {iterations} or length {size}"))?;
    let mut out = vec![0; size];
    pbkdf2::derive(algorithm, rounds, salt, password, &mut out);
    Ok(out)
}

#[derive(Serialize)]
struct Part {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    filename: Option<String>,
    #[serde(rename = "type", skip_serializing_if = "String::is_empty")]
    media: String,
    /// Where the part's bytes are in the data that goes with the list.
    off: usize,
    len: usize,
}

/// The value of a parameter such as `boundary` in a header value.
fn parameter(header: &str, name: &str) -> Option<String> {
    let mut rest = header.split_once(';')?.1;
    loop {
        rest = rest.trim_start_matches([' ', '\t', ';']);
        let (key, after) = rest.split_once('=')?;
        let mut value = String::new();
        if let Some(quoted) = after.strip_prefix('"') {
            let mut chars = quoted.char_indices();
            let mut end = quoted.len();
            while let Some((i, c)) = chars.next() {
                match c {
                    '"' => {
                        end = i + 1;
                        break;
                    }
                    // Browsers send Windows paths with plain backslashes, so
                    // only a quote or another backslash is escaped by one.
                    '\\' if quoted[i + 1..].starts_with(['"', '\\']) => {
                        value.extend(chars.next().map(|(_, c)| c));
                    }
                    c => value.push(c),
                }
            }
            rest = &quoted[end..];
        } else {
            let end = after.find(';').unwrap_or(after.len());
            value.push_str(after[..end].trim());
            rest = &after[end..];
        }
        if key.trim().eq_ignore_ascii_case(name) {
            return Some(value);
        }
    }
}

fn find(data: &[u8], what: &[u8], from: usize) -> Option<usize> {
    let rest = data.get(from..)?;
    rest.windows(what.len())
        .position(|w| w == what)
        .map(|i| from + i)
}

/// Splits a `multipart/form-data` body. Returns a JSON list of the parts and
/// their bytes, one after the other.
pub fn parse_multipart(content_type: &str, body: &[u8]) -> (String, Vec<u8>) {
    match split_multipart(content_type, body) {
        Ok((parts, data)) => (json!({ "parts": parts }).to_string(), data),
        Err(e) => (json!({ "error": e }).to_string(), Vec::new()),
    }
}

fn split_multipart(content_type: &str, body: &[u8]) -> Result<(Vec<Part>, Vec<u8>), String> {
    let multipart = content_type
        .trim_start()
        .get(..10)
        .is_some_and(|t| t.eq_ignore_ascii_case("multipart/"));
    let boundary = parameter(content_type, "boundary")
        .filter(|b| multipart && !b.is_empty())
        .ok_or("missing multipart boundary")?;
    // Every boundary but the first starts with the line break before it.
    let mark = format!("\r\n--{boundary}").into_bytes();
    let mut at = if body.starts_with(&mark[2..]) {
        mark.len() - 2
    } else {
        find(body, &mark, 0).ok_or("no part found")? + mark.len()
    };
    let (mut parts, mut data) = (Vec::new(), Vec::new());
    loop {
        if body[at..].starts_with(b"--") {
            return Ok((parts, data));
        }
        let line = find(body, b"\r\n", at).ok_or("unexpected end of the body")?;
        // A part without headers has its blank line right here.
        let (head, start) = if body[line..].starts_with(b"\r\n\r\n") {
            (&body[line..line], line + 4)
        } else {
            let end = find(body, b"\r\n\r\n", line).ok_or("unexpected end of the headers")?;
            (&body[line + 2..end], end + 4)
        };
        let end = find(body, &mark, start.saturating_sub(2)).ok_or("unexpected end of a part")?;
        let content = body.get(start..end).unwrap_or_default();
        let head = String::from_utf8_lossy(head);
        let header = |name: &str| {
            head.split("\r\n")
                .filter_map(|l| l.split_once(':'))
                .find(|(k, _)| k.trim().eq_ignore_ascii_case(name))
                .map(|(_, v)| v.trim().to_owned())
        };
        let disposition = header("content-disposition").ok_or("invalid content-disposition")?;
        let filename = parameter(&disposition, "filename");
        let media = match &filename {
            Some(_) => header("content-type").unwrap_or_else(|| "application/octet-stream".into()),
            None => String::new(),
        };
        parts.push(Part {
            name: parameter(&disposition, "name").unwrap_or_default(),
            filename,
            media,
            off: data.len(),
            len: content.len(),
        });
        data.extend_from_slice(content);
        at = end + mark.len();
    }
}

const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: u32 = 20;
/// The largest response body a host fetch keeps in memory.
const MAX_RESPONSE: u64 = 1 << 30;

/// HTTP for the whole shell, with the certificates the system trusts.
// The provider is ring, as everywhere in Krate; the newer one needs a C
// compiler and an assembler for the target.
#[allow(deprecated)]
pub fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let certs: Vec<_> = rustls_native_certs::load_native_certs()
            .certs
            .iter()
            .map(|c| ureq::tls::Certificate::from_der(c.as_ref()).to_owned())
            .collect();
        let roots = if certs.is_empty() {
            ureq::tls::RootCerts::WebPki
        } else {
            ureq::tls::RootCerts::Specific(std::sync::Arc::new(certs))
        };
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(std::sync::Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .root_certs(roots)
            .build();
        ureq::Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .build()
            .new_agent()
    })
}

#[derive(Deserialize)]
struct FetchRequest {
    url: String,
    #[serde(default)]
    method: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    #[serde(default)]
    redirect: String,
}

/// Runs one `fetch`. Blocks. Returns the head of the response as JSON, and
/// its body.
pub fn fetch(payload: &str, body: Vec<u8>) -> Result<(String, Vec<u8>), String> {
    use ureq::ResponseExt;
    let r: FetchRequest =
        serde_json::from_str(payload).map_err(|e| format!("invalid fetch request: {e}"))?;
    let method = if r.method.is_empty() {
        "GET"
    } else {
        &r.method
    };
    let mut request = http::Request::builder().method(method).uri(&r.url);
    for (name, value) in &r.headers {
        request = request.header(name, value);
    }
    let bodiless = body.is_empty() && matches!(method, "GET" | "HEAD" | "OPTIONS");
    let failed = |e: ureq::Error| format!("fetch failed: {e}");
    let built = |e: http::Error| format!("failed to create request: {e}");
    let (follow, strict) = match r.redirect.as_str() {
        "manual" => (0, false),
        "error" => (0, true),
        _ => (MAX_REDIRECTS, true),
    };
    macro_rules! send {
        ($body:expr) => {{
            let request = request.body($body).map_err(built)?;
            let request = agent()
                .configure_request(request)
                .timeout_global(Some(FETCH_TIMEOUT))
                .max_redirects(follow)
                .max_redirects_will_error(strict)
                .save_redirect_history(true)
                .allow_non_standard_methods(true)
                .build();
            agent().run(request).map_err(failed)?
        }};
    }
    let mut response = if bodiless { send!(()) } else { send!(body) };
    // The history starts with the address asked for.
    let redirected = response.get_redirect_history().is_some_and(|h| h.len() > 1);
    let headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    let head = json!({
        "status": response.status().as_u16(),
        "statusText": response.status().canonical_reason().unwrap_or_default(),
        "headers": headers,
        "url": response.get_uri().to_string(),
        "redirected": redirected,
    });
    let data = response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_to_vec()
        .map_err(|e| format!("failed to read response: {e}"))?;
    Ok((head.to_string(), data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multipart_bodies() {
        let body = b"--b\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n1\r\n\r\n2\r\n--b\r\ncontent-disposition: form-data; name=\"f\"; filename=\"C:\\dir\\x \\\"y\\\".txt\"\r\nContent-Type: text/plain\r\n\r\n\r\n--b--\r\n";
        let (list, data) = parse_multipart("multipart/form-data; charset=x; boundary=\"b\"", body);
        let list: serde_json::Value = serde_json::from_str(&list).expect("json");
        assert_eq!(
            list,
            json!({"parts": [
                {"name": "a", "off": 0, "len": 6},
                {"name": "f", "filename": "C:\\dir\\x \"y\".txt", "type": "text/plain", "off": 6, "len": 0},
            ]})
        );
        assert_eq!(data, b"1\r\n\r\n2");
        for (kind, body) in [
            ("text/plain", &b"x"[..]),
            ("multipart/form-data", b"x"),
            ("multipart/form-data; boundary=b", b"--b\r\nx"),
            ("multipart/form-data; boundary=b", b""),
        ] {
            assert!(parse_multipart(kind, body).0.contains("error"), "{kind}");
        }
    }

    #[test]
    fn known_digests() {
        let hex = |b: Vec<u8>| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(
            hex(hash("sha1", b"abc").expect("sha1")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(sign("sha256", b"Jefe", b"what do ya want for nothing?").expect("hmac")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(
            hex(derive("sha1", b"password", b"salt", 2, 20).expect("pbkdf2")),
            "ea6c014dc72d6f8ccd1ed92ace1d41f0d8de8957"
        );
        assert!(
            hash("md5", b"").is_err()
                && derive("sha1", b"", b"", 0, 1).is_err()
                && random(1 << 20).is_err()
        );
        assert_eq!(random(16).expect("random").len(), 16);
    }
}
