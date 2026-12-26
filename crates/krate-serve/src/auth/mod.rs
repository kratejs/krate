//! `@krate/auth` in the server: what the JavaScript package does per
//! request, done before a request reaches the sidecar.
//!
//! - [`gate`]: `protect` rules. A session cookie is verified here, so an
//!   anonymous request is refused and a signed-in one gets its static page
//!   without JavaScript running.
//! - [`limit`]: the sign-in rate limits, shared by every sidecar worker and,
//!   with `cache.adapter: "redis"`, by every instance.
//! - [`pqc`]: ML-DSA, ML-KEM and X-Wing for `@krate/auth/pqc`.
//!
//! The rules come from the app's own resolved `defineAuth()` instance (see
//! [`describe`]), because code can add to or override `krate.config.ts`.
//! Whatever only JavaScript can decide (an `authorized` callback, database
//! sessions, a custom decoder) still runs there: this module either gives
//! the answer the package would give or gives none.

pub mod describe;
pub mod gate;
pub mod host;
pub mod limit;
pub mod pqc;
pub mod token;

use std::sync::Arc;

use hyper::header::{HeaderMap, HeaderName, HeaderValue};

use crate::body::Response;
use crate::js::Js;
use crate::server::App;
use describe::Descriptor;
use gate::Gate;
use limit::Limiter;

/// A verified session: `<payload>.<mac>` (see [`token::session_header`]).
pub const SESSION_HEADER: &str = "x-krate-auth-session";
/// The action the server already counted for the client's address.
pub const LIMITED_HEADER: &str = "x-krate-auth-limited";
/// The client's address behind a trusted proxy.
pub const CLIENT_IP_HEADER: &str = "x-krate-client-ip";

/// Whether a request header is one this server sets for `@krate/auth`.
pub fn is_internal_header(name: &str) -> bool {
    name.starts_with("x-krate-auth-") || name == CLIENT_IP_HEADER
}

/// Removes a client's own copies of the internal headers. Runs before
/// anything else reads the request.
pub fn strip_internal_headers(h: &mut HeaderMap) {
    let names: Vec<HeaderName> = h
        .keys()
        .filter(|k| is_internal_header(k.as_str()))
        .cloned()
        .collect();
    for n in names {
        h.remove(n);
    }
}

/// The address a request came from (Go's clientIP). `hops` is how many
/// trusted proxies are in front, 0 for none: `forwarded_headers` appended
/// the peer to X-Forwarded-For, and the client is that many entries before
/// it. The leftmost ones are whatever the client claims.
pub fn client_ip(h: &HeaderMap, hops: usize) -> String {
    let list = h
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let chain: Vec<&str> = list
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let at = chain.len().saturating_sub(1 + hops);
    chain.get(at).map_or("unknown", |ip| ip).to_owned()
}

/// The server's authentication state.
pub struct Auth {
    /// From the middleware module, when it is `auth.middleware`.
    gate: Option<Gate>,
    /// From the API route that serves the auth endpoints, asked for on the
    /// first request to it (the request that would load it anyway).
    handler: tokio::sync::OnceCell<Option<Arc<Descriptor>>>,
    /// Where the auth endpoints are when there is no gate to say.
    base_path: String,
    pub limiter: Limiter,
    /// Trusted proxies in front of the server.
    hops: usize,
    /// Development: modules change under the server, so the package decides.
    dev: bool,
}

impl Auth {
    pub fn new(
        gate: Option<Gate>,
        base_path: &str,
        limiter: Limiter,
        hops: usize,
        dev: bool,
    ) -> Auth {
        Auth {
            gate: gate.filter(|_| !dev),
            handler: tokio::sync::OnceCell::new(),
            base_path: base_path.to_owned(),
            limiter,
            hops,
            dev,
        }
    }

    pub fn gate(&self) -> Option<&Gate> {
        self.gate.as_ref()
    }

    /// The limits come from the instance that serves the endpoints: the
    /// middleware's may be another one, without the providers.
    async fn descriptor(&self, app: &App, path: &str) -> Option<Arc<Descriptor>> {
        let route = app.site.server().api_route(path);
        let asked = match route.and_then(|(_, bundle, _)| Some((app.js(bundle)?, bundle))) {
            Some((js, bundle)) => self
                .handler
                .get_or_try_init(|| async { ask(&js, bundle).await.ok_or(()) })
                .await
                // Not reached: asked again by the next request.
                .ok()
                .cloned()
                .flatten(),
            _ => None,
        };
        asked.or_else(|| self.gate.as_ref().map(|g| g.descriptor().clone()))
    }

    /// Counts a request to a rate-limited auth endpoint; the refusal once
    /// its address is over the limit.
    pub async fn limit_request(
        &self,
        app: &App,
        method: &hyper::Method,
        path: &str,
        headers: &mut HeaderMap,
    ) -> Option<Response> {
        if self.hops > 0
            && let Ok(v) = HeaderValue::from_str(&client_ip(headers, self.hops))
        {
            headers.insert(CLIENT_IP_HEADER, v);
        }
        if self.dev {
            return None;
        }
        let base = self
            .gate
            .as_ref()
            .map_or(self.base_path.as_str(), |g| g.descriptor().base_path());
        let rest = path.strip_prefix(base)?;
        if !rest.starts_with('/') {
            return None;
        }
        let d = self.descriptor(app, path).await?;
        let (route, window) = d.limit_for(method, rest)?;
        let action = HeaderValue::from_str(&route.action).ok()?;
        let key = format!("{}:ip:{}", route.action, client_ip(headers, self.hops));
        let r = self.limiter.consume(&key, route.max, window).await;
        if !r.allowed {
            return Some(d.rate_limited(headers, r.retry_after));
        }
        // The package skips the address check it would repeat.
        headers.insert(LIMITED_HEADER, action);
        None
    }
}

/// Asks what runs a bundle for the descriptor of a bundle's auth handler. None when
/// it could not be asked, `Some(None)` when the bundle has none.
async fn ask(sc: &Js, bundle: &std::path::Path) -> Option<Option<Arc<Descriptor>>> {
    let res = sc
        .post_json("/auth-info", &serde_json::json!({ "bundle": bundle }))
        .await
        .ok()?;
    if !res.status().is_success() {
        return None;
    }
    let v = crate::server::read_json(res.into_body()).await?;
    Some(Descriptor::parse(&v["auth"]).map(Arc::new))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_copies_of_internal_headers_are_removed() {
        let mut h = HeaderMap::new();
        for n in [
            SESSION_HEADER,
            LIMITED_HEADER,
            CLIENT_IP_HEADER,
            "x-krate-auth-other",
            "x-krate-action",
            "cookie",
        ] {
            h.append(HeaderName::from_static(n), HeaderValue::from_static("1"));
            h.append(HeaderName::from_static(n), HeaderValue::from_static("2"));
        }
        strip_internal_headers(&mut h);
        let mut left: Vec<&str> = h.keys().map(HeaderName::as_str).collect();
        left.sort_unstable();
        assert_eq!(left, ["cookie", "x-krate-action"]);
    }

    #[test]
    fn the_client_is_the_hop_before_a_trusted_proxy() {
        let ip = |xff: &str, hops| {
            let mut h = HeaderMap::new();
            h.insert("x-forwarded-for", HeaderValue::from_str(xff).unwrap());
            client_ip(&h, hops)
        };
        assert_eq!(ip("10.0.0.9", 0), "10.0.0.9");
        assert_eq!(ip("6.6.6.6, 1.2.3.4, 10.0.0.9", 1), "1.2.3.4");
        assert_eq!(ip("6.6.6.6, 1.2.3.4, 10.0.0.8, 10.0.0.9", 2), "1.2.3.4");
        assert_eq!(ip("10.0.0.9", 1), "10.0.0.9");
        assert_eq!(client_ip(&HeaderMap::new(), 1), "unknown");
    }
}
