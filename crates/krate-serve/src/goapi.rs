//! The Go API host (Go's goAPISupervisor): the binary `krate build` (or
//! the dev server) compiled from `src/api/*.go`, run by the shared
//! supervisor in [`crate::apihost`]. Requests whose method and path a
//! manifest route matches are proxied to it, streaming both ways; the host
//! itself resolves `{param}` segments (`r.PathValue`).
//!
//! It starts when `.krate/goapi-routes.json` exists.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hyper::header::{self, HeaderValue};
use hyper::{Request, StatusCode};

use crate::apihost::{Addr, Launch, Process, Ready, SendError, free_port, hop_by_hop};
use crate::body::{self, Body, Response};
use crate::site::HostOutput;

/// One manifest route: an empty method handles every method.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct Route {
    #[serde(default)]
    pub method: String,
    pub path: String,
}

#[derive(serde::Deserialize)]
struct Manifest {
    #[serde(default)]
    routes: Vec<Route>,
}

/// `<root>/.krate/goapi-routes.json`.
pub fn manifest_path(root: &Path) -> PathBuf {
    root.join(".krate").join("goapi-routes.json")
}

fn binary_path(root: &Path) -> PathBuf {
    root.join(".krate").join(if cfg!(windows) {
        "goapi-server.exe"
    } else {
        "goapi-server"
    })
}

fn load(root: &Path) -> Option<Vec<Route>> {
    let data = std::fs::read(manifest_path(root)).ok()?;
    serde_json::from_slice::<Manifest>(&data)
        .ok()
        .map(|m| m.routes)
}

/// Whether `path` matches a pattern whose `{param}` segments match one
/// segment each.
fn path_matches(path: &str, pattern: &str) -> bool {
    let p: Vec<&str> = path.trim_matches('/').split('/').collect();
    let q: Vec<&str> = pattern.trim_matches('/').split('/').collect();
    p.len() == q.len()
        && q.iter()
            .zip(&p)
            .all(|(a, b)| (a.starts_with('{') && a.ends_with('}')) || a == b)
}

/// Go's RouteMatches: HEAD matches a GET route.
pub fn route_matches(routes: &[Route], method: &str, path: &str) -> bool {
    routes.iter().any(|r| {
        (r.method.is_empty()
            || r.method.eq_ignore_ascii_case(method)
            || (method.eq_ignore_ascii_case("HEAD") && r.method.eq_ignore_ascii_case("GET")))
            && path_matches(path, &r.path)
    })
}

/// Go's AllowedMethods: the methods the routes define for `path` (HEAD
/// with GET, OPTIONS always), `["*"]` for a handler of every method, None
/// when no route has the path.
pub fn allowed_methods(routes: &[Route], path: &str) -> Option<Vec<String>> {
    let mut seen = std::collections::BTreeSet::new();
    let mut found = false;
    for r in routes.iter().filter(|r| path_matches(path, &r.path)) {
        found = true;
        if r.method.is_empty() {
            return Some(vec!["*".into()]);
        }
        seen.insert(r.method.to_ascii_uppercase());
    }
    if !found {
        return None;
    }
    if seen.contains("GET") {
        seen.insert("HEAD".into());
    }
    seen.insert("OPTIONS".into());
    let mut out = Vec::new();
    for m in ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"] {
        if seen.remove(m) {
            out.push(m.to_owned());
        }
    }
    out.extend(seen);
    Some(out)
}

/// The rank of the most specific route that has `path`, comparable with
/// [`crate::site::RoutePattern::rank`].
fn best_rank(routes: &[Route], path: &str) -> Option<Vec<u8>> {
    routes
        .iter()
        .filter(|r| path_matches(path, &r.path))
        .map(|r| {
            krate_config::route_order::pattern_rank(&r.path.replace('{', "[").replace('}', "]"))
        })
        .min()
}

/// The variables that tell Go's `runtime.Serve` where to listen.
fn listen(addr: &Addr) -> Vec<(&'static str, String)> {
    match addr {
        #[cfg(unix)]
        Addr::Unix(p) => vec![
            ("KRATE_GOAPI_SOCKET", p.to_string_lossy().into_owned()),
            ("KRATE_GOAPI_PORT", free_port().unwrap_or(0).to_string()),
        ],
        // An empty socket is none, also where the shell sets one.
        Addr::Tcp(p) => vec![
            ("KRATE_GOAPI_SOCKET", String::new()),
            ("KRATE_GOAPI_PORT", p.to_string()),
        ],
    }
}

/// The Go API host of a project; cheap to clone. A project without Go
/// routes has one that never started.
#[derive(Clone)]
pub struct GoHost {
    process: Process<Vec<Route>>,
    prepare: Arc<dyn Fn() -> Result<Launch<Vec<Route>>, String> + Send + Sync>,
}

impl GoHost {
    /// The host for `root`, started when its manifest exists.
    pub async fn start(root: &Path, env: Vec<(String, String)>, output: HostOutput) -> GoHost {
        let dir = root.to_path_buf();
        let host = GoHost {
            process: Process::new("Go API", "goapi", root, output),
            prepare: Arc::new(move || {
                let routes = load(&dir).unwrap_or_default();
                if routes.is_empty() {
                    return Err("no Go API routes".into());
                }
                Ok(Launch {
                    program: binary_path(&dir),
                    env: listen,
                    vars: env.clone(),
                    ready: Ready::Accepts,
                    timeout: Duration::from_secs(10),
                    routes,
                })
            }),
        };
        if manifest_path(root).is_file() {
            match host.process.start(host.prepare.clone()).await {
                Ok(e) => host.process.line(
                    &format!("  * Go API -> {} ({} routes)", e.address(), e.routes.len()),
                    false,
                ),
                Err(e) => host
                    .process
                    .line(&format!("  ! Go API sidecar not started: {e}"), true),
            }
        }
        host
    }

    /// Whether the project has Go routes to serve.
    pub fn active(&self) -> bool {
        self.process.with_routes(|r| !r.is_empty()).unwrap_or(false)
    }

    pub fn matches(&self, method: &str, path: &str) -> bool {
        self.process
            .with_routes(|r| route_matches(r, method, path))
            .unwrap_or(false)
    }

    pub fn allowed(&self, path: &str) -> Option<Vec<String>> {
        self.process.with_routes(|r| allowed_methods(r, path))?
    }

    pub(crate) fn rank(&self, path: &str) -> Option<Vec<u8>> {
        self.process.with_routes(|r| best_rank(r, path))?
    }

    /// The manifest's routes (the dev route list).
    pub fn routes(&self) -> Vec<Route> {
        self.process.with_routes(Clone::clone).unwrap_or_default()
    }

    /// Stops the running process and waits for it to exit.
    pub async fn stop(&self) {
        self.process.stop().await;
    }

    /// Reads the manifest again and starts the host anew (a rebuild, or the
    /// overlay's restart-sidecar); the old one serves until then. The number
    /// of routes.
    pub async fn restart(&self) -> Result<usize, String> {
        let e = self.process.swap(self.prepare.clone()).await?;
        Ok(e.routes.len())
    }

    /// Proxies a request to the host, streaming the body both ways (Go's
    /// ReverseProxy: the Host is kept, hop-by-hop headers dropped).
    pub async fn proxy(
        &self,
        method: &hyper::Method,
        path_and_query: &str,
        headers: &hyper::HeaderMap,
        body: Body,
    ) -> Response {
        let fail = |e: String| {
            krate_diag::errln!("  Go API proxy error {method} {path_and_query}: {e}");
            let mut r = body::json(
                StatusCode::BAD_GATEWAY,
                &serde_json::json!({ "error": "Bad Gateway" }),
            );
            r.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            r
        };
        let (mut body, mut again) = (body, true);
        loop {
            let host = match self.process.wait().await {
                Ok(h) => h,
                Err(e) => return fail(e),
            };
            let mut b = Request::builder()
                .method(method.clone())
                .uri(path_and_query);
            for (k, v) in headers {
                if !hop_by_hop(k.as_str()) && !crate::auth::is_internal_header(k.as_str()) {
                    b = b.header(k, v);
                }
            }
            let req = match b.body(body) {
                Ok(r) => r,
                Err(e) => return fail(e.to_string()),
            };
            match host.send(req).await {
                Ok(res) => {
                    let (parts, b) = res.into_parts();
                    return hyper::Response::from_parts(parts, Body::incoming(b));
                }
                // It exited a moment ago and has not seen the request.
                Err(SendError::Unsent(req, e)) => {
                    if !std::mem::take(&mut again) || !self.process.gone(&host).await {
                        return fail(e);
                    }
                    body = req.into_body();
                }
                Err(SendError::TooLarge) => return fail("the body is too large".into()),
                Err(SendError::Failed(e)) => return fail(e),
            }
        }
    }
}

/// Go's writeGoMethodResponse: OPTIONS answers 204, other methods 405,
/// both with Allow. None for a handler of every method.
pub fn method_response(method: &hyper::Method, allowed: &[String]) -> Option<Response> {
    if allowed == ["*"] {
        return None;
    }
    let mut r = if method == hyper::Method::OPTIONS {
        body::status(StatusCode::NO_CONTENT)
    } else {
        body::json(
            StatusCode::METHOD_NOT_ALLOWED,
            &serde_json::json!({ "error": "Method Not Allowed" }),
        )
    };
    let h = r.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&allowed.join(", ")) {
        h.insert(header::ALLOW, v);
    }
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    Some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(m: &str, p: &str) -> Route {
        Route {
            method: m.into(),
            path: p.into(),
        }
    }

    #[test]
    fn routes_match_like_go() {
        let routes = [
            r("GET", "/api/test"),
            r("POST", "/api/test"),
            r("", "/api/users/{id}"),
        ];
        assert!(route_matches(&routes, "GET", "/api/test"));
        assert!(route_matches(&routes, "HEAD", "/api/test"));
        assert!(!route_matches(&routes, "PUT", "/api/test"));
        assert!(route_matches(&routes, "DELETE", "/api/users/7"));
        assert!(!route_matches(&routes, "GET", "/api/users/7/x"));
        assert_eq!(
            allowed_methods(&routes, "/api/test").unwrap(),
            ["GET", "HEAD", "POST", "OPTIONS"]
        );
        assert_eq!(allowed_methods(&routes, "/api/users/1").unwrap(), ["*"]);
        assert!(allowed_methods(&routes, "/api/none").is_none());
        let res = method_response(&hyper::Method::PUT, &["GET".into(), "OPTIONS".into()]).unwrap();
        assert_eq!(res.status(), 405);
        assert_eq!(res.headers()["allow"], "GET, OPTIONS");
        let res = method_response(&hyper::Method::OPTIONS, &["GET".into()]).unwrap();
        assert_eq!(res.status(), 204);
        assert!(method_response(&hyper::Method::PUT, &["*".into()]).is_none());
    }
}
