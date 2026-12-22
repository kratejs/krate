//! HTTP on a real socket: browser mode, which serves the app on a loopback
//! port behind a session token.

use std::sync::Arc;

use http::{HeaderValue, StatusCode, header};
use krate_native_platform::{Handler, Request, Response};
use krate_native_proto::transport::{TOKEN_HEADER, constant_time_eq};
use tokio::net::TcpListener;

use crate::http1;

const TOKEN_PARAM: &str = "krate_token";

/// Admits only requests that carry the session token and are addressed to a
/// loopback name on our port, which stops DNS rebinding.
struct Guard {
    token: String,
    port: u16,
    /// Cookies are shared by all ports of a host, so the name has the port.
    cookie: String,
}

impl Guard {
    fn new(token: String, port: u16) -> Self {
        let cookie = format!("krate_token_{port}");
        Self {
            token,
            port,
            cookie,
        }
    }

    fn valid(&self, got: &str) -> bool {
        constant_time_eq(got.as_bytes(), self.token.as_bytes())
    }

    fn known_host(&self, host: &str) -> bool {
        ["127.0.0.1", "localhost", "[::1]"]
            .iter()
            .any(|name| host.strip_prefix(name) == Some(&format!(":{}", self.port)))
    }

    /// `None` lets the request through.
    fn check(&self, r: &Request) -> Option<Response> {
        let forbid = |why: &'static str| Some(Response::text(StatusCode::FORBIDDEN, why));
        let host = r.header("host").unwrap_or_default();
        if !self.known_host(host) {
            return forbid("forbidden host\n");
        }
        if let Some(token) = r.query_param(TOKEN_PARAM).filter(|t| !t.is_empty()) {
            if !self.valid(&token) {
                return forbid("forbidden\n");
            }
            return Some(self.sign_in(r));
        }
        let cookie = r
            .headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|c| c.trim().split_once('='))
            .any(|(name, value)| name == self.cookie && self.valid(value));
        if cookie {
            // SameSite does not help: another dev server on localhost is the
            // same site, and its pages would send the cookie along.
            return if same_origin(r, host) {
                None
            } else {
                forbid("forbidden: cross-origin request\n")
            };
        }
        if r.header(TOKEN_HEADER).is_some_and(|t| self.valid(t)) {
            return None;
        }
        forbid("forbidden: open the URL printed by krate-shell\n")
    }

    /// Turns the token of the first visit into a cookie.
    fn sign_in(&self, r: &Request) -> Response {
        let rest: Vec<_> = r
            .query
            .split('&')
            .filter(|p| !p.is_empty() && p.split('=').next() != Some(TOKEN_PARAM))
            .collect();
        // The path is one of ours again after decoding, so encode what a
        // header or a URL cannot carry. "//host" would leave the site.
        let mut to = String::from("/");
        for b in r.path().trim_start_matches('/').bytes() {
            if b.is_ascii_alphanumeric() || b"/-._~!$&'()*+,;=:@".contains(&b) {
                to.push(char::from(b));
            } else {
                to.push_str(&format!("%{b:02X}"));
            }
        }
        if !rest.is_empty() {
            to = format!("{to}?{}", rest.join("&"));
        }
        let cookie = format!(
            "{}={}; Path=/; HttpOnly; SameSite=Strict",
            self.cookie, self.token
        );
        let mut out = Response::new(StatusCode::FOUND)
            .header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        for (name, value) in [(header::SET_COOKIE, cookie), (header::LOCATION, to)] {
            if let Ok(value) = HeaderValue::from_str(&value) {
                out.headers.insert(name, value);
            }
        }
        out
    }
}

/// Whether a request with the cookie came from the app's own page. One
/// without these headers does not come from a browser page.
fn same_origin(r: &Request, host: &str) -> bool {
    let origin = r.header("origin").unwrap_or_default();
    (origin.is_empty() || origin == format!("http://{host}"))
        && matches!(
            r.header("sec-fetch-site").unwrap_or_default(),
            "" | "same-origin" | "none"
        )
}

fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).map_err(|e| format!("no random token: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// A loopback server that has a port but does not answer yet.
pub struct Browser {
    listener: TcpListener,
    guard: Arc<Guard>,
    pub url: String,
}

impl Browser {
    pub async fn bind(addr: &str) -> Result<Self, String> {
        let listener = TcpListener::bind(addr)
            .await
            .map_err(|e| format!("listening on {addr}: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let token = new_token()?;
        Ok(Self {
            url: format!("http://127.0.0.1:{port}/?{TOKEN_PARAM}={token}"),
            guard: Arc::new(Guard::new(token, port)),
            listener,
        })
    }

    /// Serves until it is dropped, which also ends the open connections.
    pub async fn serve(self, handler: Arc<dyn Handler>) {
        let Self {
            listener, guard, ..
        } = self;
        let accept = async || {
            let (stream, _) = listener.accept().await?;
            let _ = stream.set_nodelay(true);
            Ok(stream)
        };
        http1::serve(accept, Arc::new(move |r: &Request| guard.check(r)), handler).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::Method;

    fn request(target: &str, headers: &[(&'static str, &str)]) -> Request {
        let mut r = Request::new(Method::GET, target);
        r.headers
            .insert("host", HeaderValue::from_static("127.0.0.1:81"));
        for (k, v) in headers {
            r.headers.insert(*k, v.parse().expect("header"));
        }
        r
    }

    #[test]
    fn only_the_token_opens_the_door() {
        let g = Guard::new("s3cret".into(), 81);
        let refused = |r: &Request| g.check(r).is_some_and(|r| r.status == 403);
        let cookie = ("cookie", "a=b; krate_token_81=s3cret");
        for (target, headers) in [
            ("/", &[][..]),
            ("/__krate/signals?names=t.Count", &[]),
            ("/?krate_token=nope", &[]),
            ("/", &[("cookie", "krate_token_81=nope")]),
            ("/", &[("cookie", "krate_token_82=s3cret")]),
            ("/", &[("x-krate-token", "s3cre")]),
            // DNS rebinding.
            ("/?krate_token=s3cret", &[("host", "evil.example:81")]),
            ("/", &[cookie, ("host", "127.0.0.1:82")]),
            // Pages of another server on this machine.
            ("/", &[cookie, ("origin", "http://localhost:3000")]),
            ("/", &[cookie, ("sec-fetch-site", "same-site")]),
            ("/", &[cookie, ("sec-fetch-site", "cross-site")]),
        ] {
            assert!(refused(&request(target, headers)), "{target} {headers:?}");
        }
        for headers in [
            &[cookie][..],
            &[
                cookie,
                ("origin", "http://127.0.0.1:81"),
                ("sec-fetch-site", "same-origin"),
            ],
            &[cookie, ("host", "localhost:81")],
            &[("x-krate-token", "s3cret")],
        ] {
            assert!(
                g.check(&request("/tasks/1", headers)).is_none(),
                "{headers:?}"
            );
        }
    }

    #[test]
    fn the_first_visit_sets_a_cookie_and_cleans_the_url() {
        let g = Guard::new("s3cret".into(), 81);
        for (target, clean) in [
            ("/?krate_token=s3cret", "/"),
            ("/a%20b?x=1&krate_token=s3cret&y=%26", "/a%20b?x=1&y=%26"),
            ("//evil.example/?krate_token=s3cret", "/evil.example/"),
            (
                "/%0d%0aSet-Cookie:x?krate_token=s3cret",
                "/%0D%0ASet-Cookie:x",
            ),
        ] {
            let r = g.check(&request(target, &[])).expect("a redirect");
            assert_eq!(
                (r.status.as_u16(), &r.headers["location"]),
                (302, &HeaderValue::from_str(clean).expect("ascii"))
            );
            assert_eq!(
                r.headers["set-cookie"],
                "krate_token_81=s3cret; Path=/; HttpOnly; SameSite=Strict"
            );
        }
    }
}
