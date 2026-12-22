//! The Go API host (Go's goAPISupervisor): the binary `krate build` (or
//! the dev server) compiled from `src/api/*.go`, run as a child and
//! reached over a private Unix socket (loopback TCP where none can be
//! made). Requests whose method and path a manifest route matches are
//! proxied to it, streaming both ways; the host itself resolves `{param}`
//! segments (`r.PathValue`).
//!
//! It starts when `.krate/goapi-routes.json` exists. A host that exits
//! unexpectedly stops taking requests until it is restarted (a rebuild in
//! dev, or the overlay's restart-sidecar), as in Go.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use hyper::header::{self, HeaderValue};
use hyper::{Request, StatusCode};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::oneshot;

use crate::body::{self, Body, Response};
use crate::sidecar::LogSink;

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

/// Where the host listens.
#[derive(Clone, Debug)]
enum Addr {
    #[cfg(unix)]
    Unix(PathBuf),
    Tcp(u16),
}

impl std::fmt::Display for Addr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            #[cfg(unix)]
            Addr::Unix(p) => write!(f, "{}", p.display()),
            Addr::Tcp(p) => write!(f, "http://localhost:{p}"),
        }
    }
}

/// A directory only this user can use (Go's privateDir): created 0700,
/// not a symlink, owned by the current user.
#[cfg(unix)]
fn private_dir(dir: &Path) -> bool {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    let _ = std::fs::create_dir_all(dir);
    let Ok(m) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    if !m.is_dir() || m.uid() != rustix::process::getuid().as_raw() {
        return false;
    }
    if m.mode() & 0o077 != 0
        && std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).is_err()
    {
        return false;
    }
    true
}

/// The socket path: `.krate/run/goapi.sock`, else a per-project directory
/// in the temp dir, when the path fits a socket address (Go's limit).
#[cfg(unix)]
fn socket_path(root: &Path) -> Option<PathBuf> {
    let mut dirs = vec![root.join(".krate").join("run")];
    let digest = ring::digest::digest(&ring::digest::SHA256, root.to_string_lossy().as_bytes());
    let hex: String = digest.as_ref()[..5]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    dirs.push(std::env::temp_dir().join(format!("krate-{hex}")));
    dirs.into_iter()
        .map(|d| (d.join("goapi.sock"), d))
        .find(|(p, d)| p.as_os_str().len() <= 100 && private_dir(d))
        .map(|(p, _)| p)
}

fn free_port() -> Option<u16> {
    std::net::TcpListener::bind("127.0.0.1:0")
        .ok()?
        .local_addr()
        .ok()
        .map(|a| a.port())
}

struct Running {
    addr: Addr,
    /// Stops the process; answered once it has exited.
    stop: oneshot::Sender<oneshot::Sender<()>>,
}

struct Inner {
    root: PathBuf,
    env: Vec<(String, String)>,
    log: Option<LogSink>,
    routes: RwLock<Vec<Route>>,
    running: tokio::sync::Mutex<Option<Running>>,
    /// The address requests go to while the host runs.
    addr: Mutex<Option<Addr>>,
}

/// The Go API host of a project; cheap to clone.
#[derive(Clone)]
pub struct GoHost(Arc<Inner>);

impl GoHost {
    /// The host for `root` when its manifest exists; started at once.
    pub async fn start(
        root: &Path,
        env: Vec<(String, String)>,
        log: Option<LogSink>,
    ) -> Option<GoHost> {
        manifest_path(root).is_file().then_some(())?;
        let h = GoHost(Arc::new(Inner {
            root: root.to_path_buf(),
            env,
            log,
            routes: RwLock::default(),
            running: tokio::sync::Mutex::new(None),
            addr: Mutex::new(None),
        }));
        match h.restart().await {
            Ok(n) => h.line(&format!("  * Go API -> {} ({n} routes)", h.where_()), false),
            Err(e) => h.line(&format!("  ! Go API sidecar not started: {e}"), true),
        }
        Some(h)
    }

    fn line(&self, text: &str, stderr: bool) {
        match &self.0.log {
            Some(f) => f(text, stderr),
            None if stderr => krate_diag::errln!("{text}"),
            None => krate_diag::outln!("{text}"),
        }
    }

    fn where_(&self) -> String {
        self.0
            .addr
            .lock()
            .expect("go addr")
            .as_ref()
            .map_or_else(String::new, ToString::to_string)
    }

    /// Whether it takes requests now.
    pub fn active(&self) -> bool {
        self.0.addr.lock().expect("go addr").is_some()
            && !self.0.routes.read().expect("go routes").is_empty()
    }

    pub fn matches(&self, method: &str, path: &str) -> bool {
        self.active() && route_matches(&self.0.routes.read().expect("go routes"), method, path)
    }

    pub fn allowed(&self, path: &str) -> Option<Vec<String>> {
        if !self.active() {
            return None;
        }
        allowed_methods(&self.0.routes.read().expect("go routes"), path)
    }

    /// The manifest's routes (the dev route list).
    pub fn routes(&self) -> Vec<Route> {
        self.0.routes.read().expect("go routes").clone()
    }

    /// Stops the running process and waits for it to exit.
    pub async fn stop(&self) {
        *self.0.addr.lock().expect("go addr") = None;
        let r = self.0.running.lock().await.take();
        if let Some(r) = r {
            let (tx, rx) = oneshot::channel();
            if r.stop.send(tx).is_ok() {
                let _ = tokio::time::timeout(Duration::from_secs(6), rx).await;
            }
            #[cfg(unix)]
            if let Addr::Unix(p) = &r.addr {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    /// Reads the manifest again and starts the host anew (a rebuild, or
    /// the overlay's restart-sidecar). The number of routes.
    pub async fn restart(&self) -> Result<usize, String> {
        self.stop().await;
        let routes = load(&self.0.root).unwrap_or_default();
        if routes.is_empty() {
            *self.0.routes.write().expect("go routes") = Vec::new();
            return Err("no Go API routes".into());
        }
        let n = routes.len();
        *self.0.routes.write().expect("go routes") = routes;
        if let Err(e) = self.spawn().await {
            *self.0.routes.write().expect("go routes") = Vec::new();
            return Err(e);
        }
        Ok(n)
    }

    async fn spawn(&self) -> Result<(), String> {
        let bin = binary_path(&self.0.root);
        if !bin.is_file() {
            return Err(format!(
                "{} is missing; build the project first",
                bin.display()
            ));
        }
        #[cfg(unix)]
        let addr = match socket_path(&self.0.root) {
            Some(p) => {
                let _ = std::fs::remove_file(&p);
                Addr::Unix(p)
            }
            None => Addr::Tcp(free_port().ok_or("no free loopback port")?),
        };
        #[cfg(not(unix))]
        let addr = Addr::Tcp(free_port().ok_or("no free loopback port")?);
        let mut cmd = tokio::process::Command::new(&bin);
        cmd.current_dir(&self.0.root)
            .envs(self.0.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        match &addr {
            #[cfg(unix)]
            Addr::Unix(p) => {
                cmd.env("KRATE_GOAPI_SOCKET", p);
                cmd.env("KRATE_GOAPI_PORT", free_port().unwrap_or(0).to_string());
            }
            Addr::Tcp(p) => {
                cmd.env_remove("KRATE_GOAPI_SOCKET");
                cmd.env("KRATE_GOAPI_PORT", p.to_string());
            }
        }
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("starting {}: {e}", bin.display()))?;
        for (pipe, stderr) in [
            (
                child
                    .stdout
                    .take()
                    .map(|p| Box::new(p) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
                false,
            ),
            (
                child
                    .stderr
                    .take()
                    .map(|p| Box::new(p) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
                true,
            ),
        ] {
            let Some(pipe) = pipe else { continue };
            let me = self.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(pipe).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    me.line(&l, stderr);
                }
            });
        }
        // Wait until it accepts connections (Go's waitReady, 10 s).
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(Some(st)) = child.try_wait() {
                return Err(format!("the Go API host exited during startup ({st})"));
            }
            if connect(&addr).await.is_ok() {
                break;
            }
            if tokio::time::Instant::now() > deadline {
                stop_child(&mut child).await;
                return Err(format!(
                    "Go API host did not accept connections on {addr} within 10s (check its output above)"
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let (stop_tx, mut stop_rx) = oneshot::channel::<oneshot::Sender<()>>();
        *self.0.addr.lock().expect("go addr") = Some(addr.clone());
        *self.0.running.lock().await = Some(Running {
            addr,
            stop: stop_tx,
        });
        let me = self.clone();
        tokio::spawn(async move {
            tokio::select! {
                st = child.wait() => {
                    // Unexpected: stop routing to it until it is restarted.
                    *me.0.addr.lock().expect("go addr") = None;
                    let why = st.map_or_else(|e| e.to_string(), |s| s.to_string());
                    me.line(&format!("  Go API sidecar exited unexpectedly: {why}"), true);
                }
                ack = &mut stop_rx => {
                    stop_child(&mut child).await;
                    if let Ok(ack) = ack {
                        let _ = ack.send(());
                    }
                }
            }
        });
        Ok(())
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
        let addr = self.0.addr.lock().expect("go addr").clone();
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
        let Some(addr) = addr else {
            return fail("the Go API host is not running".into());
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
        let mut sender = match connect(&addr).await {
            Ok(s) => s,
            Err(e) => return fail(e),
        };
        match sender.send_request(req).await {
            Ok(res) => {
                let (parts, b) = res.into_parts();
                hyper::Response::from_parts(parts, Body::incoming(b))
            }
            Err(e) => fail(e.to_string()),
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

fn hop_by_hop(n: &str) -> bool {
    matches!(
        n,
        "connection"
            | "proxy-connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

async fn stop_child(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = child
        .id()
        .and_then(|p| rustix::process::Pid::from_raw(p as i32))
    {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::TERM);
        if tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .is_ok()
        {
            return;
        }
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}

type Sender = hyper::client::conn::http1::SendRequest<Body>;

/// A fresh HTTP/1 connection to the host.
async fn connect(addr: &Addr) -> Result<Sender, String> {
    async fn over<S>(s: S) -> Result<Sender, String>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
    {
        let (sender, conn) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(s))
            .await
            .map_err(|e| e.to_string())?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        Ok(sender)
    }
    match addr {
        #[cfg(unix)]
        Addr::Unix(p) => {
            over(
                tokio::net::UnixStream::connect(p)
                    .await
                    .map_err(|e| e.to_string())?,
            )
            .await
        }
        Addr::Tcp(port) => {
            let s = tokio::net::TcpStream::connect(("127.0.0.1", *port))
                .await
                .map_err(|e| e.to_string())?;
            let _ = s.set_nodelay(true);
            over(s).await
        }
    }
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
