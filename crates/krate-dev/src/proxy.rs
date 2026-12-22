//! `devServer.proxy`: requests below a configured path prefix go to a
//! backend while developing, so the page and its API share an origin.
//!
//! As in Go the longest prefix wins, the request path is kept (below the
//! target's own path) and the backend sees the Host the browser asked for,
//! with X-Forwarded-* beside it. Bodies stream both ways, and an upgrade
//! (a WebSocket) becomes a tunnel. Only the configured targets are ever
//! contacted: the host of the request line is ignored, and a path that
//! climbs out of its prefix is refused.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use hyper::body::Incoming;
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::{Request, StatusCode, Uri, Version};
use hyper_util::rt::TokioIo;
use krate_serve::body::{self, Body, Response};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The proxy rules of a project, longest prefix first.
pub struct Proxy {
    rules: Vec<Arc<Rule>>,
    max_body: u64,
}

struct Rule {
    /// "/api"; "" for every path.
    prefix: String,
    /// The target as configured, for messages.
    target: String,
    https: bool,
    host: String,
    port: u16,
    /// The target's own path without a trailing slash, and its query.
    path: String,
    query: String,
}

impl Rule {
    fn new(prefix: &str, target: &str) -> Result<Rule, String> {
        let invalid = |why: &str| format!("devServer.proxy[{prefix:?}]: {target:?} {why}");
        let uri: Uri = target.trim().parse().map_err(|_| invalid("is not a URL"))?;
        let https = match uri.scheme_str() {
            Some("http" | "ws") => false,
            Some("https" | "wss") => true,
            _ => return Err(invalid("needs to start with http:// or https://")),
        };
        let host = uri.host().unwrap_or("");
        if host.is_empty() {
            return Err(invalid("has no host"));
        }
        let trimmed = prefix.trim().trim_matches('/');
        Ok(Rule {
            prefix: if trimmed.is_empty() {
                String::new()
            } else {
                format!("/{trimmed}")
            },
            target: target.trim().to_owned(),
            https,
            // An IPv6 address without its brackets.
            host: host.trim_matches(['[', ']']).to_owned(),
            port: uri.port_u16().unwrap_or(if https { 443 } else { 80 }),
            path: uri.path().trim_end_matches('/').to_owned(),
            query: uri.query().unwrap_or("").to_owned(),
        })
    }

    fn matches(&self, path: &str) -> bool {
        path.strip_prefix(self.prefix.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }

    /// The path and query the backend is asked for.
    fn target_of(&self, uri: &Uri) -> String {
        let mut out = format!("{}{}", self.path, uri.path());
        let query = [self.query.as_str(), uri.query().unwrap_or("")];
        let query: Vec<&str> = query.into_iter().filter(|q| !q.is_empty()).collect();
        if !query.is_empty() {
            out.push('?');
            out.push_str(&query.join("&"));
        }
        out
    }
}

/// The path with its percent-encoded bytes decoded.
fn decoded(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| path.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(bytes[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether a server may read the path as one above it (`/api/../admin`,
/// also with an encoded dot or slash, encoded once more or a backslash).
fn climbs(path: &str) -> bool {
    let mut path = path.to_owned();
    for _ in 0..3 {
        if path.split(['/', '\\']).any(|s| s == "..") {
            return true;
        }
        let next = decoded(&path);
        if next == path {
            return false;
        }
        path = next;
    }
    path.split(['/', '\\']).any(|s| s == "..")
}

/// Headers of one connection, which a proxy does not pass on.
const HOP_BY_HOP: &[&str] = &[
    "connection",
    "proxy-connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// The protocol a message asks to switch to.
fn upgrade_of(h: &HeaderMap) -> Option<HeaderValue> {
    let asks = h
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|t| t.trim().eq_ignore_ascii_case("upgrade"));
    asks.then(|| h.get(header::UPGRADE).cloned()).flatten()
}

fn strip_hop_by_hop(h: &mut HeaderMap) {
    let named: Vec<HeaderName> = h
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|t| t.trim().parse().ok())
        .collect();
    for n in named {
        h.remove(n);
    }
    for n in HOP_BY_HOP {
        h.remove(*n);
    }
}

fn set_upgrade(h: &mut HeaderMap, protocol: HeaderValue) {
    h.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
    h.insert(header::UPGRADE, protocol);
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

impl Proxy {
    /// The rules of `devServer.proxy` (None without any) and what is wrong
    /// with those left out.
    pub fn new(cfg: &krate_config::Config) -> (Option<Proxy>, Vec<String>) {
        let mut rules = Vec::new();
        let mut problems = Vec::new();
        for (prefix, target) in cfg.dev_server.proxy.iter() {
            match Rule::new(prefix, target) {
                Ok(r) => rules.push(Arc::new(r)),
                Err(e) => problems.push(e),
            }
        }
        rules.sort_by(|a, b| (b.prefix.len(), &a.prefix).cmp(&(a.prefix.len(), &b.prefix)));
        let proxy = (!rules.is_empty()).then(|| Proxy {
            rules,
            max_body: cfg.max_body_bytes().max(0) as u64,
        });
        (proxy, problems)
    }

    /// The answer of the backend that takes this path, if one does. Krate's
    /// own dev endpoints and output are never a backend's.
    pub(crate) fn answer(
        &self,
        req: Request<Incoming>,
    ) -> Result<Pin<Box<dyn Future<Output = Response> + Send>>, Request<Incoming>> {
        let path = decoded(req.uri().path());
        if path == "/__krate" || path.starts_with("/__krate/") {
            return Err(req);
        }
        let Some(rule) = self.rules.iter().find(|r| r.matches(&path)).cloned() else {
            return Err(req);
        };
        if climbs(req.uri().path()) {
            return Ok(Box::pin(std::future::ready(body::text(
                StatusCode::BAD_REQUEST,
                "bad request path",
            ))));
        }
        let max_body = self.max_body;
        Ok(Box::pin(async move { forward(&rule, req, max_body).await }))
    }
}

async fn forward(rule: &Rule, req: Request<Incoming>, max_body: u64) -> Response {
    let length = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    if length.is_some_and(|n| n > max_body) {
        return body::text(StatusCode::PAYLOAD_TOO_LARGE, "request body too large");
    }
    let place = req.uri().path().to_owned();
    match try_forward(rule, req, max_body).await {
        Ok(r) => r,
        Err(why) => {
            krate_diag::errln!("  \x1b[33mProxy:\x1b[0m {place} -> {}: {why}", rule.target);
            let mut r = body::text(
                StatusCode::BAD_GATEWAY,
                &format!(
                    "devServer.proxy: {} did not answer ({why}). Is the backend running?",
                    rule.target
                ),
            );
            r.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            r
        }
    }
}

async fn try_forward(
    rule: &Rule,
    mut req: Request<Incoming>,
    max_body: u64,
) -> Result<Response, String> {
    let protocol = upgrade_of(req.headers());
    let client = protocol.is_some().then(|| hyper::upgrade::on(&mut req));
    let (mut parts, incoming) = req.into_parts();
    let uri = rule.target_of(&parts.uri);
    // HTTP/2 has the host in the URL.
    if !parts.headers.contains_key(header::HOST)
        && let Some(a) = parts.uri.authority()
        && let Ok(v) = HeaderValue::from_str(a.as_str())
    {
        parts.headers.insert(header::HOST, v);
    }
    parts.uri = uri.parse().map_err(|e| format!("{e}"))?;
    parts.version = Version::HTTP_11;
    strip_hop_by_hop(&mut parts.headers);
    if let Some(p) = &protocol {
        set_upgrade(&mut parts.headers, p.clone());
    }
    let out = Request::from_parts(parts, Body::limited(incoming, max_body));

    let stream = tokio::time::timeout(CONNECT_TIMEOUT, connect(rule))
        .await
        .map_err(|_| "it took too long to connect".to_owned())?
        .map_err(|e| e.to_string())?;
    let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|e| e.to_string())?;
    // It ends with the response, or when either side is dropped.
    tokio::spawn(async move {
        let _ = conn.with_upgrades().await;
    });
    let mut res = match send.send_request(out).await {
        Ok(r) => r,
        Err(e) if too_large(&e) => {
            return Ok(body::text(
                StatusCode::PAYLOAD_TOO_LARGE,
                "request body too large",
            ));
        }
        Err(e) => {
            return Err(std::error::Error::source(&e).map_or(e.to_string(), |s| s.to_string()));
        }
    };

    let switched = res.status() == StatusCode::SWITCHING_PROTOCOLS;
    let backend = switched.then(|| hyper::upgrade::on(&mut res));
    let agreed = upgrade_of(res.headers());
    let (mut parts, incoming) = res.into_parts();
    strip_hop_by_hop(&mut parts.headers);
    parts.version = Version::HTTP_11;
    let (Some(client), Some(backend)) = (client, backend) else {
        if switched {
            return Err("it switched protocols without being asked".into());
        }
        return Ok(Response::from_parts(parts, Body::incoming(incoming)));
    };
    if let Some(p) = agreed.or(protocol) {
        set_upgrade(&mut parts.headers, p);
    }
    tokio::spawn(async move {
        if let (Ok(a), Ok(b)) = tokio::join!(client, backend) {
            let _ = tokio::io::copy_bidirectional(&mut TokioIo::new(a), &mut TokioIo::new(b)).await;
        }
    });
    Ok(Response::from_parts(parts, Body::empty()))
}

/// Whether sending failed because the body passed `server.maxBodySize`.
fn too_large(e: &hyper::Error) -> bool {
    let mut cause = std::error::Error::source(e);
    while let Some(c) = cause {
        // An io::Error keeps the error it wraps out of its sources.
        let wrapped = c.downcast_ref::<io::Error>().and_then(|e| e.get_ref());
        if wrapped.is_some_and(|e| e.is::<http_body_util::LengthLimitError>()) {
            return true;
        }
        cause = c.source();
    }
    false
}

async fn connect(rule: &Rule) -> io::Result<Box<dyn Stream>> {
    let tcp = TcpStream::connect((rule.host.as_str(), rule.port)).await?;
    let _ = tcp.set_nodelay(true);
    if !rule.https {
        return Ok(Box::new(tcp));
    }
    Ok(Box::new(tls(&rule.host, tcp).await?))
}

async fn tls(host: &str, tcp: TcpStream) -> io::Result<impl Stream + use<>> {
    static CONFIG: std::sync::OnceLock<Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
    let config = CONFIG.get_or_init(|| Arc::new(krate_build::net::client_tls()));
    let name = rustls::pki_types::ServerName::try_from(host.to_owned())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    tokio_rustls::TlsConnector::from(config.clone())
        .connect(name, tcp)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(prefix: &str, target: &str) -> Rule {
        Rule::new(prefix, target).unwrap()
    }

    #[test]
    fn a_prefix_takes_whole_segments() {
        let api = rule("/api/", "http://localhost:1");
        assert!(api.matches("/api") && api.matches("/api/") && api.matches("/api/a"));
        assert!(!api.matches("/apis") && !api.matches("/") && !api.matches("/x/api"));
        assert!(rule("api", "http://localhost:1").matches("/api/a"));
        assert!(rule("/", "http://localhost:1").matches("/anything"));
    }

    #[test]
    fn the_path_is_kept_below_the_targets() {
        let of = |target: &str, uri: &str| rule("/api", target).target_of(&uri.parse().unwrap());
        assert_eq!(of("http://h:1", "/api/a%20b?x=1"), "/api/a%20b?x=1");
        assert_eq!(of("http://h:1/", "/api"), "/api");
        assert_eq!(of("http://h:1/v1/?k=2", "/api/a?x=1"), "/v1/api/a?k=2&x=1");
        // The host of an absolute request line is not used.
        assert_eq!(of("http://h:1", "http://other.test/api/a"), "/api/a");
    }

    #[test]
    fn targets_are_checked() {
        for bad in ["localhost:8080", "ftp://h", "/api", "", "http://"] {
            assert!(Rule::new("/api", bad).is_err(), "{bad}");
        }
        assert_eq!(rule("/a", "http://[::1]:81").host, "::1");
        assert_eq!(rule("/a", "https://h").port, 443);
    }

    #[test]
    fn a_path_cannot_climb_out_of_its_prefix() {
        for bad in [
            "/api/../admin",
            "/api/%2e%2e/admin",
            "/api/..%2fadmin",
            "/api/%252e%252e/admin",
            "/api/..\\admin",
            "/api/..%5cadmin",
        ] {
            assert!(climbs(bad), "{bad}");
        }
        for ok in [
            "/api/a..b",
            "/api/...",
            "/api/100%25",
            "/api/%2541",
            "/api/a%2Fb",
        ] {
            assert!(!climbs(ok), "{ok}");
        }
    }

    #[test]
    fn connection_headers_stay_on_their_connection() {
        let mut h = HeaderMap::new();
        h.insert("connection", HeaderValue::from_static("keep-alive, X-Hop"));
        h.insert("x-hop", HeaderValue::from_static("1"));
        h.insert("keep-alive", HeaderValue::from_static("5"));
        h.insert("x-app", HeaderValue::from_static("1"));
        assert!(upgrade_of(&h).is_none());
        strip_hop_by_hop(&mut h);
        assert_eq!(h.len(), 1);
        h.insert("connection", HeaderValue::from_static("Upgrade"));
        h.insert("upgrade", HeaderValue::from_static("websocket"));
        assert_eq!(upgrade_of(&h).unwrap(), "websocket");
    }
}
