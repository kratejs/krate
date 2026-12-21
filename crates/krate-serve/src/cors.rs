//! `cors` (Go's corsMiddleware) and the X-Forwarded-* headers of
//! `server.trustProxy` (Go's forwardedHeadersMiddleware).

use std::net::SocketAddr;

use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::{Method, StatusCode};

use crate::body::{self, Response};

/// A compiled CORS policy; None when `cors.enabled` is off.
pub struct Cors {
    origins: Vec<String>,
    allow_all: bool,
    wildcard: bool,
    credentials: bool,
    methods: HeaderValue,
    headers: HeaderValue,
    max_age: Option<HeaderValue>,
}

impl Cors {
    pub fn new(c: &krate_config::model::CorsConfig) -> Option<Cors> {
        if !c.enabled {
            return None;
        }
        let origins = if c.origins.is_empty() {
            vec!["*".to_owned()]
        } else {
            c.origins.clone()
        };
        let list = |v: &[String], d: &[&str]| {
            let s = if v.is_empty() {
                d.join(", ")
            } else {
                v.join(", ")
            };
            HeaderValue::from_str(&s).unwrap_or(HeaderValue::from_static(""))
        };
        Some(Cors {
            allow_all: origins.len() == 1 && origins[0] == "*",
            wildcard: origins.iter().any(|o| o == "*"),
            origins,
            credentials: c.credentials,
            methods: list(
                &c.methods,
                &["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"],
            ),
            headers: list(&c.headers, &["Content-Type", "Authorization"]),
            max_age: (c.max_age > 0)
                .then(|| HeaderValue::from_str(&c.max_age.to_string()).ok())
                .flatten(),
        })
    }

    /// The CORS headers of a request's response, and the answer to a
    /// preflight (which ends the request).
    pub fn apply(
        &self,
        method: &Method,
        h: &HeaderMap,
    ) -> (Vec<(HeaderName, HeaderValue)>, Option<Response>) {
        let mut out = Vec::new();
        // With an origin list the answer depends on Origin even when this
        // request is refused: caches must keep the answers apart.
        if !self.allow_all {
            out.push((header::VARY, HeaderValue::from_static("Origin")));
        }
        let origin = h
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let allowed = if self.allow_all && self.credentials {
            // A wildcard with credentials would let any site send them.
            None
        } else if self.allow_all {
            Some(HeaderValue::from_static("*"))
        } else if !origin.is_empty()
            && self
                .origins
                .iter()
                .any(|o| o == "*" || o.eq_ignore_ascii_case(origin))
            && !(self.credentials && self.wildcard)
        {
            HeaderValue::from_str(origin).ok()
        } else {
            None
        };
        if let Some(a) = allowed {
            out.push((header::ACCESS_CONTROL_ALLOW_ORIGIN, a));
            out.push((header::ACCESS_CONTROL_ALLOW_METHODS, self.methods.clone()));
            out.push((header::ACCESS_CONTROL_ALLOW_HEADERS, self.headers.clone()));
            if self.credentials {
                out.push((
                    header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
                    HeaderValue::from_static("true"),
                ));
            }
            if let Some(m) = &self.max_age {
                out.push((header::ACCESS_CONTROL_MAX_AGE, m.clone()));
            }
        }
        if *method == Method::OPTIONS && h.contains_key(header::ACCESS_CONTROL_REQUEST_METHOD) {
            if !self.allow_all {
                out.push((
                    header::VARY,
                    HeaderValue::from_static(
                        "Access-Control-Request-Method, Access-Control-Request-Headers",
                    ),
                ));
            }
            return (out, Some(body::status(StatusCode::NO_CONTENT)));
        }
        (out, None)
    }
}

/// Makes X-Forwarded-* reliable for everything downstream (the sidecar's
/// handlers, actions): without a trusted proxy the client's values are
/// replaced by what the server observed; behind one, the peer is appended
/// to X-Forwarded-For.
pub fn forwarded_headers(h: &mut HeaderMap, peer: Option<SocketAddr>, trust: bool) {
    let peer = peer.map(|p| p.ip().to_string()).unwrap_or_default();
    let xff = HeaderName::from_static("x-forwarded-for");
    if !trust {
        h.remove(header::FORWARDED);
        h.remove("x-real-ip");
        if let Ok(v) = HeaderValue::from_str(&peer) {
            h.insert(xff, v);
        }
        let host = h.get(header::HOST).cloned();
        match host {
            Some(v) => {
                h.insert("x-forwarded-host", v);
            }
            None => {
                h.remove("x-forwarded-host");
            }
        }
        h.insert("x-forwarded-proto", HeaderValue::from_static("http"));
    } else if !peer.is_empty() {
        // A proxy may add its entry as a header of its own: every line
        // counts, or the client's own line would be the only one left.
        let mut chain: Vec<&str> = h
            .get_all(&xff)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter(|v| !v.is_empty())
            .collect();
        chain.push(&peer);
        let v = chain.join(", ");
        if let Ok(v) = HeaderValue::from_str(&v) {
            h.insert(xff, v);
        }
    }
}

/// The scheme the client used (X-Forwarded-Proto after
/// [`forwarded_headers`]).
pub fn scheme(h: &HeaderMap) -> &'static str {
    let proto = h
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .unwrap_or("");
    if proto.eq_ignore_ascii_case("https") {
        "https"
    } else {
        "http"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(origins: &[&str], credentials: bool) -> Cors {
        Cors::new(&krate_config::model::CorsConfig {
            enabled: true,
            origins: origins.iter().map(|s| (*s).to_owned()).collect(),
            credentials,
            max_age: 600,
            ..Default::default()
        })
        .unwrap()
    }

    fn get<'a>(v: &'a [(HeaderName, HeaderValue)], n: &str) -> Vec<&'a str> {
        v.iter()
            .filter(|(k, _)| k.as_str() == n)
            .map(|(_, v)| v.to_str().unwrap())
            .collect()
    }

    #[test]
    fn cors_follows_go() {
        let mut h = HeaderMap::new();
        h.insert(header::ORIGIN, HeaderValue::from_static("https://a.test"));
        let (out, pre) = cfg(&["*"], false).apply(&Method::GET, &h);
        assert!(pre.is_none());
        assert_eq!(get(&out, "access-control-allow-origin"), ["*"]);
        assert!(get(&out, "vary").is_empty());
        // A wildcard never combines with credentials.
        let (out, _) = cfg(&["*"], true).apply(&Method::GET, &h);
        assert!(get(&out, "access-control-allow-origin").is_empty());
        let list = cfg(&["https://a.test"], true);
        let (out, _) = list.apply(&Method::GET, &h);
        assert_eq!(get(&out, "access-control-allow-origin"), ["https://a.test"]);
        assert_eq!(get(&out, "access-control-allow-credentials"), ["true"]);
        assert_eq!(get(&out, "access-control-max-age"), ["600"]);
        assert_eq!(get(&out, "vary"), ["Origin"]);
        h.insert(header::ORIGIN, HeaderValue::from_static("https://b.test"));
        let (out, _) = list.apply(&Method::GET, &h);
        assert!(get(&out, "access-control-allow-origin").is_empty());
        h.insert(
            header::ACCESS_CONTROL_REQUEST_METHOD,
            HeaderValue::from_static("PUT"),
        );
        let (out, pre) = list.apply(&Method::OPTIONS, &h);
        assert_eq!(pre.unwrap().status(), StatusCode::NO_CONTENT);
        assert_eq!(get(&out, "vary").len(), 2);
    }

    #[test]
    fn forwarded_headers_follow_go() {
        let peer: SocketAddr = "10.0.0.7:5000".parse().unwrap();
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("site.test"));
        h.insert("x-forwarded-for", HeaderValue::from_static("1.2.3.4"));
        h.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        h.insert("x-real-ip", HeaderValue::from_static("1.2.3.4"));
        let mut a = h.clone();
        forwarded_headers(&mut a, Some(peer), false);
        assert_eq!(a["x-forwarded-for"], "10.0.0.7");
        assert_eq!(a["x-forwarded-proto"], "http");
        assert_eq!(a["x-forwarded-host"], "site.test");
        assert!(!a.contains_key("x-real-ip"));
        assert_eq!(scheme(&a), "http");
        let mut b = h.clone();
        forwarded_headers(&mut b, Some(peer), true);
        assert_eq!(b["x-forwarded-for"], "1.2.3.4, 10.0.0.7");
        assert_eq!(scheme(&b), "https");
    }

    #[test]
    fn every_forwarded_for_line_is_kept() {
        let mut h = HeaderMap::new();
        for v in ["6.6.6.6", "1.2.3.4"] {
            h.append("x-forwarded-for", HeaderValue::from_static(v));
        }
        forwarded_headers(&mut h, Some("10.0.0.9:1".parse().unwrap()), true);
        let all: Vec<_> = h.get_all("x-forwarded-for").iter().collect();
        assert_eq!(all, ["6.6.6.6, 1.2.3.4, 10.0.0.9"]);
    }
}
