//! The Rust API host: the executable `krate build` (or the dev server)
//! compiled from `src/api/*.rs`, run by the supervisor in
//! [`crate::apihost`].
//!
//! Routes are matched here, with the same patterns and order as pages and
//! JavaScript routes. The host gets the route's number and parameters in
//! headers, with a secret, and answers nobody else.
//!
//! In dev the routes are known before their host: requests wait while it
//! compiles, and get the compiler's message when it cannot.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hyper::Method;
use tokio::sync::watch;

use crate::apihost::{Addr, Endpoint, Launch, Process, Ready};
use crate::site::{HostOutput, Params, RoutePattern};

pub(crate) const SECRET_HEADER: &str = "x-krate-host-secret";
pub(crate) const ROUTE_HEADER: &str = "x-krate-host-route";
pub(crate) const PARAMS_HEADER: &str = "x-krate-host-params";

/// One entry of `routes.json`.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteSpec {
    pub pattern: String,
    /// An empty one takes every method.
    pub methods: Vec<String>,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub max_duration: Option<u64>,
}

#[derive(serde::Deserialize)]
struct Manifest {
    binary: String,
    routes: Vec<RouteSpec>,
}

pub(crate) struct Route {
    /// Its place in `routes.json`.
    pub id: usize,
    pattern: RoutePattern,
    pub spec: RouteSpec,
}

impl Route {
    pub fn rank(&self) -> Vec<u8> {
        self.pattern.rank()
    }

    /// The methods of the Allow header; None when the route takes this one.
    pub fn refuses(&self, method: &Method) -> Option<Vec<String>> {
        let has = |m: &str| self.spec.methods.iter().any(|x| x == m);
        if has("") || has(method.as_str()) || (method == Method::HEAD && has("GET")) {
            return None;
        }
        Some(
            ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"]
                .into_iter()
                .filter(|m| has(m) || *m == "OPTIONS" || (*m == "HEAD" && has("GET")))
                .map(str::to_owned)
                .collect(),
        )
    }
}

/// Most specific first.
#[derive(Default)]
pub(crate) struct Routes(Vec<Arc<Route>>);

impl Routes {
    fn new(specs: Vec<RouteSpec>) -> Routes {
        let mut all: Vec<Arc<Route>> = specs
            .into_iter()
            .enumerate()
            .map(|(id, spec)| {
                Arc::new(Route {
                    id,
                    pattern: RoutePattern::parse(&spec.pattern),
                    spec,
                })
            })
            .collect();
        all.sort_by_cached_key(|r| r.pattern.key());
        Routes(all)
    }

    fn find(&self, path: &str) -> Option<(Arc<Route>, Params)> {
        self.0.iter().find_map(|r| {
            let mut params = r.pattern.matches(path)?;
            // `[[...rest]]` of a path that ends before it.
            if let Some(name) = r
                .spec
                .pattern
                .rsplit('/')
                .next()
                .and_then(|s| s.strip_prefix("[[...")?.strip_suffix("]]"))
                && !params.iter().any(|(n, _)| n == name)
            {
                params.push((name.to_owned(), String::new()));
            }
            Some((r.clone(), params))
        })
    }
}

/// What the dev server does with sources newer than the host.
#[derive(Default)]
enum Newer {
    #[default]
    None,
    Compiling(Routes),
    /// They do not compile, or their host does not start.
    Broken(Routes, String),
}

/// The Rust API host of a project; cheap to clone. A project without Rust
/// routes has one that never started.
#[derive(Clone)]
pub struct RustHost {
    process: Process<Routes>,
    prepare: Arc<dyn Fn() -> Result<Launch<Routes>, String> + Send + Sync>,
    newer: Arc<watch::Sender<Newer>>,
    secret: Arc<str>,
}

pub(crate) type Live = (Arc<Endpoint<Routes>>, Arc<Route>, Params);

fn output_dir(root: &Path, dev: bool) -> PathBuf {
    root.join(".krate")
        .join("rust-api")
        .join(if dev { "dev" } else { "release" })
}

fn listen(addr: &Addr) -> Vec<(&'static str, String)> {
    match addr {
        #[cfg(unix)]
        Addr::Unix(p) => vec![("KRATE_API_HOST_SOCKET", p.to_string_lossy().into_owned())],
        Addr::Tcp(_) => Vec::new(),
    }
}

impl RustHost {
    /// The host for `root`. A production server starts it when the build
    /// made one; the dev server compiles it first.
    pub async fn start(
        root: &Path,
        dev: bool,
        mut env: Vec<(String, String)>,
        output: HostOutput,
    ) -> RustHost {
        let dir = output_dir(root, dev);
        let secret = crate::sidecar::random_secret();
        env.push(("KRATE_API_HOST_SECRET".into(), secret.clone()));
        env.push((
            "KRATE_API_HOST_DEV".into(),
            if dev { "1" } else { "0" }.into(),
        ));
        let from = dir.clone();
        let host = RustHost {
            process: Process::new("Rust API", "rustapi", root, output),
            prepare: Arc::new(move || {
                let path = from.join("routes.json");
                let text =
                    std::fs::read(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
                let m: Manifest = serde_json::from_slice(&text)
                    .map_err(|e| format!("reading {}: {e}", path.display()))?;
                Ok(Launch {
                    program: from.join(&m.binary),
                    env: listen,
                    vars: env.clone(),
                    ready: Ready::Line("KRATE_API_HOST_READY"),
                    // `init` in _state.rs may connect to a database.
                    timeout: Duration::from_secs(60),
                    routes: Routes::new(m.routes),
                })
            }),
            newer: Arc::new(watch::channel(Newer::None).0),
            secret: secret.into(),
        };
        if !dev && dir.join("routes.json").is_file() {
            match host.process.start(host.prepare.clone()).await {
                Ok(e) => host.process.line(
                    &format!(
                        "  * Rust API -> {} ({} routes)",
                        e.address(),
                        e.routes.0.len()
                    ),
                    false,
                ),
                Err(e) => host
                    .process
                    .line(&format!("  ! Rust API host not started: {e}"), true),
            }
        }
        host
    }

    /// Whether a host runs, or is being started again.
    pub fn active(&self) -> bool {
        self.process.with_routes(|_| ()).is_some()
    }

    /// The routes served or being compiled (the dev route list).
    pub fn routes(&self) -> Vec<RouteSpec> {
        let specs = |r: &Routes| r.0.iter().map(|r| r.spec.clone()).collect::<Vec<_>>();
        match &*self.newer.borrow() {
            Newer::Compiling(r) => specs(r),
            Newer::Broken(r, _) if !r.0.is_empty() => specs(r),
            _ => self.process.with_routes(specs).unwrap_or_default(),
        }
    }

    /// The dev server compiles a host with these routes: requests to those
    /// the running host does not have wait for it.
    pub fn compiling(&self, routes: Vec<RouteSpec>) {
        self.newer
            .send_replace(Newer::Compiling(Routes::new(routes)));
    }

    /// What was announced cannot be compiled.
    pub fn broken(&self, why: String) {
        self.newer.send_modify(|n| {
            let routes = match std::mem::take(n) {
                Newer::Compiling(r) | Newer::Broken(r, _) => r,
                Newer::None => Routes::default(),
            };
            *n = Newer::Broken(routes, why);
        });
    }

    /// The compiler made the host that runs already.
    pub fn unchanged(&self) {
        self.newer.send_replace(Newer::None);
    }

    /// Starts the host the last build made; the old one serves until the new
    /// one does. The number of routes.
    pub async fn restart(&self) -> Result<usize, String> {
        match self.process.swap(self.prepare.clone()).await {
            Ok(e) => {
                self.newer.send_replace(Newer::None);
                Ok(e.routes.0.len())
            }
            Err(e) => {
                self.broken(e.clone());
                Err(e)
            }
        }
    }

    /// Stops the host and forgets its routes.
    pub async fn stop(&self) {
        self.newer.send_replace(Newer::None);
        self.process.stop().await;
    }

    pub(crate) fn secret(&self) -> &str {
        &self.secret
    }

    /// The route that has this path, for its rank and methods.
    pub(crate) fn find(&self, path: &str) -> Option<Arc<Route>> {
        let live = self.process.with_routes(|r| r.find(path)).flatten();
        live.or_else(|| match &*self.newer.borrow() {
            Newer::Compiling(r) | Newer::Broken(r, _) => r.find(path),
            Newer::None => None,
        })
        .map(|(r, _)| r)
    }

    /// See [`Process::gone`].
    pub(crate) async fn gone(&self, host: &Arc<Endpoint<Routes>>) -> bool {
        self.process.gone(host).await
    }

    /// The host that serves this path, once there is one.
    pub(crate) async fn live(&self, path: &str) -> Result<Live, String> {
        let mut newer = self.newer.subscribe();
        loop {
            let endpoint = self.process.endpoint();
            if let Some(e) = &endpoint
                && let Some((route, params)) = e.routes.find(path)
            {
                return Ok((e.clone(), route, params));
            }
            let compiling = match &*newer.borrow_and_update() {
                Newer::Compiling(_) => true,
                Newer::Broken(r, why) if r.find(path).is_some() => return Err(why.clone()),
                _ => false,
            };
            if compiling {
                // The sender lives as long as `self`.
                let _ = newer.changed().await;
            } else if endpoint.is_some() {
                return Err("the route is gone".into());
            } else {
                self.process.wait().await?;
            }
        }
    }
}

/// `name=value&name=value`, with everything but letters, digits and `-._~`
/// encoded: headers carry ASCII only.
pub(crate) fn params_header(params: &Params) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let encode = |out: &mut String, s: &str| {
        for b in s.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
                out.push(b as char);
            } else {
                let _ = write!(out, "%{b:02X}");
            }
        }
    };
    for (k, v) in params {
        if !out.is_empty() {
            out.push('&');
        }
        encode(&mut out, k);
        out.push('=');
        encode(&mut out, v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(pattern: &str, methods: &[&str]) -> RouteSpec {
        RouteSpec {
            pattern: pattern.into(),
            methods: methods.iter().map(|m| (*m).to_owned()).collect(),
            file: String::new(),
            max_duration: None,
        }
    }

    #[test]
    fn the_most_specific_route_wins() {
        let r = Routes::new(vec![
            spec("/api/[...all]", &["GET"]),
            spec("/api/users/[id]", &["GET", "PUT"]),
            spec("/api/users/me", &[""]),
            spec("/api/docs/[[...rest]]", &["POST"]),
        ]);
        let find = |p: &str| {
            let (r, params) = r.find(p).unwrap();
            (r.id, params_header(&params))
        };
        assert_eq!(find("/api/users/me"), (2, String::new()));
        assert_eq!(find("/api/users/\u{e9} %"), (1, "id=%C3%A9%20%25".into()));
        assert_eq!(find("/api/x/y"), (0, "all=x%2Fy".into()));
        assert_eq!(find("/api/docs"), (3, "rest=".into()));
        let (users, _) = r.find("/api/users/1").unwrap();
        assert!(users.refuses(&Method::HEAD).is_none());
        assert_eq!(
            users.refuses(&Method::POST).unwrap(),
            ["GET", "HEAD", "PUT", "OPTIONS"]
        );
        assert!(
            r.find("/api/users/me")
                .unwrap()
                .0
                .refuses(&Method::PATCH)
                .is_none()
        );
    }

    #[tokio::test]
    async fn requests_wait_for_the_compiler() {
        let t = tempfile::tempdir().unwrap();
        let h = RustHost::start(t.path(), true, Vec::new(), HostOutput::default()).await;
        assert!(h.find("/api/a").is_none());
        h.compiling(vec![spec("/api/a", &["GET"])]);
        assert!(h.find("/api/a").is_some());
        let waiting = tokio::spawn({
            let h = h.clone();
            async move { h.live("/api/a").await.err() }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiting.is_finished());
        h.broken("mismatched types".into());
        assert_eq!(waiting.await.unwrap().as_deref(), Some("mismatched types"));
        h.stop().await;
        assert!(h.find("/api/a").is_none());
        assert!(!h.active());
    }
}
