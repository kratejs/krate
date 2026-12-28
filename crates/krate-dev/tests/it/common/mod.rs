//! A fixture project, a running dev server and a small HTTP and SSE client.

#![allow(dead_code)]

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::oneshot;

pub fn repo() -> PathBuf {
    krate_diag::paths::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// Whether a built runtime and node are there; panics under
/// `KRATE_REQUIRE_E2E=1` when they are not.
pub fn prerequisites() -> bool {
    let runtime = repo()
        .join("packages/runtime/dist/krate-features.json")
        .is_file();
    let node = std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if runtime && node {
        return true;
    }
    if std::env::var("KRATE_REQUIRE_E2E").is_ok_and(|v| v == "1") {
        panic!("KRATE_REQUIRE_E2E=1: the runtime is not built (pnpm build) or node is missing");
    }
    eprintln!("skipped: the runtime is not built or node is missing");
    false
}

pub fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    // Write and rename, as editors that save atomically do.
    let tmp = p.with_extension("krate-tmp");
    std::fs::write(&tmp, text).unwrap();
    std::fs::rename(&tmp, &p).unwrap();
}

/// A project with `files`, the workspace runtime linked in.
pub fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        "{\"name\":\"fixture\",\"private\":true}",
    );
    for (rel, text) in files {
        write(root, rel, text);
    }
    let dst = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    krate_diag::paths::link_dir(repo().join("packages/runtime"), &dst).unwrap();
    dir
}

/// How long to wait for what has to happen. Only a broken server takes it.
pub const WAIT: Duration = Duration::from_secs(120);

pub struct Dev {
    pub addr: SocketAddr,
    pub root: PathBuf,
    pub site: krate_dev::DevSite,
    stop: Option<oneshot::Sender<()>>,
    pub task: Option<tokio::task::JoinHandle<Result<krate_dev::Exit, String>>>,
}

impl Dev {
    pub async fn start(root: &Path, eager: bool) -> Dev {
        Self::start_with(root, |o| o.eager = eager).await
    }

    pub async fn start_with(root: &Path, f: impl FnOnce(&mut krate_dev::DevOptions)) -> Dev {
        let root = krate_diag::paths::canonicalize(&root).unwrap();
        let mut cfg = krate_config::Config::default_for(&root);
        cfg.minify = false;
        let mut opts = krate_dev::DevOptions::new(root.clone(), cfg);
        opts.host = "127.0.0.1".into();
        opts.port = 0;
        opts.port_fixed = true;
        opts.debounce = Duration::from_millis(30);
        f(&mut opts);
        let (ready_tx, ready_rx) = oneshot::channel();
        opts.on_ready = Some(Box::new(move |started, site| {
            let addr = started.addr;
            let _ = ready_tx.send((addr, site.clone()));
        }));
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(krate_dev::run(opts, async move {
            let _ = stop_rx.await;
        }));
        let (addr, site) = tokio::time::timeout(WAIT * 3, ready_rx)
            .await
            .expect("the dev server started")
            .expect("the dev server started");
        Dev {
            addr,
            root,
            site,
            stop: Some(stop_tx),
            task: Some(task),
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    pub async fn get(&self, path: &str) -> Resp {
        get(self.addr, path, &[("accept", "text/html")]).await
    }

    pub async fn state(&self) -> serde_json::Value {
        let r = get(self.addr, "/__krate/state", &[]).await;
        serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body))
    }

    pub async fn builds(&self) -> u64 {
        self.state().await["builds"].as_u64().unwrap()
    }

    /// Waits until no page builds, or will because of an edit.
    pub async fn idle(&self) -> serde_json::Value {
        self.reaches("pages still build", |st| st["busy"] == 0)
            .await
    }

    /// Waits for a state, for as long as it changes: a slow machine may have
    /// many builds to do before.
    async fn reaches(
        &self,
        what: &str,
        mut there: impl FnMut(&serde_json::Value) -> bool,
    ) -> serde_json::Value {
        let progress = |st: &serde_json::Value| (st["changed"].clone(), st["builds"].clone());
        let mut last = serde_json::Value::Null;
        let mut since = Instant::now();
        loop {
            let st = self.state().await;
            if there(&st) {
                return st;
            }
            if progress(&st) != progress(&last) {
                since = Instant::now();
            }
            assert!(since.elapsed() < WAIT, "{what}: {st}");
            last = st;
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// Waits until the server has handled every change made so far, and
    /// built what they ask for. The watcher tells of changes in their order:
    /// once it tells of a file written now, no earlier one is outstanding,
    /// which on macOS include the files written before the server started.
    pub async fn settle(&self) -> serde_json::Value {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let file = format!("src/settle-{n}.txt");
        std::fs::write(self.root.join(&file), "").unwrap();
        let told = |st: &serde_json::Value| {
            let changed = st["changed"].as_array().unwrap();
            changed.iter().any(|f| *f == *file)
        };
        self.reaches(&format!("the watcher did not tell of {file}"), told)
            .await;
        self.idle().await
    }

    /// How often the log says that this page was built.
    pub async fn built(&self, path: &str) -> usize {
        // The log leaves the last slash out.
        let page = match path.trim_end_matches('/') {
            "" => "/",
            p => p,
        };
        self.logged(&format!("\"built {page} (")).await
    }

    /// How often the dev server's log has this.
    pub async fn logged(&self, text: &str) -> usize {
        let logs = self.get("/__krate/dev/logs?since=0").await.body;
        logs.matches(text).count()
    }

    /// The events a tab got until now: the server sends it one more, which
    /// comes after them.
    pub async fn events(&self, tab: &mut Stream) -> Vec<Event> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let last = serde_json::json!({ "end": n });
        let hub = &self.site.inner().hub;
        let mut seen = Vec::new();
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            // A tab with too many events waiting is not sent this one.
            hub.send(krate_dev::hub::Kind::BuildStart, last.clone(), |_| true);
            while let Some(e) = tab.next(Duration::from_secs(1)).await {
                if e.data == last {
                    return seen;
                }
                if e.data.get("end").is_none() {
                    seen.push(e);
                }
            }
        }
        panic!("the last event did not come: {seen:?}");
    }

    pub async fn stop(mut self) -> krate_dev::Exit {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        let t = self.task.take().unwrap();
        tokio::time::timeout(WAIT, t)
            .await
            .expect("the dev server stopped")
            .unwrap()
            .unwrap()
    }
}

pub struct Resp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Resp {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// The document's revision (`Server-Timing: krate-revision;desc="..."`).
    pub fn revision(&self) -> String {
        let t = self.header("server-timing").unwrap_or("");
        t.split("desc=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .unwrap_or("")
            .to_owned()
    }
}

async fn request(addr: SocketAddr, path: &str, headers: &[(&str, &str)]) -> TcpStream {
    send_raw(addr, "GET", path, headers, "").await
}

async fn send_raw(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> TcpStream {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nhost: 127.0.0.1:{}\r\nconnection: close\r\n",
        addr.port()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if method != "GET" {
        req.push_str(&format!("content-length: {}\r\n", body.len()));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).await.unwrap();
    s
}

pub async fn post(addr: SocketAddr, path: &str, headers: &[(&str, &str)], body: &str) -> Resp {
    read_resp(send_raw(addr, "POST", path, headers, body).await).await
}

pub async fn get(addr: SocketAddr, path: &str, headers: &[(&str, &str)]) -> Resp {
    read_resp(request(addr, path, headers).await).await
}

/// Like `get`; status 0 while the server restarts and takes no connection.
pub async fn try_get(addr: SocketAddr, path: &str) -> Resp {
    let up = TcpStream::connect(addr).await.is_ok();
    if !up {
        return Resp {
            status: 0,
            headers: Vec::new(),
            body: String::new(),
        };
    }
    get(addr, path, &[]).await
}

async fn read_resp(mut s: TcpStream) -> Resp {
    let mut raw = Vec::new();
    // Windows resets the connection of a server that is restarting; what it
    // sent before counts, and nothing is status 0.
    let _ = tokio::time::timeout(Duration::from_secs(300), s.read_to_end(&mut raw))
        .await
        .expect("a response");
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect();
    let chunked = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("transfer-encoding") && v.contains("chunked"));
    let body = if chunked {
        dechunk(body)
    } else {
        body.to_owned()
    };
    Resp {
        status,
        headers,
        body,
    }
}

fn dechunk(mut s: &str) -> String {
    let mut out = String::new();
    while let Some((size, rest)) = s.split_once("\r\n") {
        let n = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
        if n == 0 || rest.len() < n {
            break;
        }
        out.push_str(&rest[..n]);
        s = rest[n..].trim_start_matches("\r\n");
    }
    out
}

/// One SSE event.
#[derive(Debug, Clone)]
pub struct Event {
    pub id: Option<String>,
    pub name: String,
    pub data: serde_json::Value,
}

/// An open event stream, as a tab showing `page` holds it, or with "" as a
/// tool that follows every page does.
pub struct Stream {
    lines: tokio::io::Lines<BufReader<TcpStream>>,
    /// The part of the next event that is here.
    id: Option<String>,
    name: String,
    data: String,
}

impl Stream {
    pub async fn open(addr: SocketAddr, page: &str, since: &str) -> Stream {
        let referer = format!("http://127.0.0.1:{}{page}", addr.port());
        let path = if since.is_empty() {
            "/__krate/hotreload".to_owned()
        } else {
            format!("/__krate/hotreload?since={since}")
        };
        let mut headers = vec![("accept", "text/event-stream")];
        if !page.is_empty() {
            headers.push(("referer", &referer));
        }
        let s = request(addr, &path, &headers).await;
        let mut lines = BufReader::new(s).lines();
        while let Some(l) = lines.next_line().await.unwrap() {
            if l.is_empty() {
                break;
            }
        }
        Stream {
            lines,
            id: None,
            name: String::new(),
            data: String::new(),
        }
    }

    /// The next event, within `wait`.
    pub async fn next(&mut self, wait: Duration) -> Option<Event> {
        let deadline = Instant::now() + wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = tokio::time::timeout(left, self.lines.next_line())
                .await
                .ok()?
                .ok()??;
            // Chunk-size lines of the chunked encoding.
            if !line.is_empty()
                && line.chars().all(|c| c.is_ascii_hexdigit())
                && self.name.is_empty()
                && self.data.is_empty()
            {
                continue;
            }
            if let Some(v) = line.strip_prefix("id: ") {
                self.id = Some(v.to_owned());
            } else if let Some(v) = line.strip_prefix("event: ") {
                self.name = v.to_owned();
            } else if let Some(v) = line.strip_prefix("data: ") {
                self.data = v.to_owned();
            } else if line.is_empty() && !self.name.is_empty() {
                let data = std::mem::take(&mut self.data);
                return Some(Event {
                    id: self.id.take(),
                    name: std::mem::take(&mut self.name),
                    data: serde_json::from_str(&data).unwrap_or(serde_json::Value::Null),
                });
            }
        }
    }

    /// Events until one named `name` (and the ones before it).
    pub async fn until(&mut self, name: &str, wait: Duration) -> Option<(Event, Vec<Event>)> {
        let deadline = Instant::now() + wait;
        let mut seen = Vec::new();
        loop {
            let e = self
                .next(deadline.saturating_duration_since(Instant::now()))
                .await?;
            if e.name == name {
                return Some((e, seen));
            }
            seen.push(e);
        }
    }
}

/// Waits for `f` to hold.
pub async fn eventually(wait: Duration, mut f: impl AsyncFnMut() -> bool) -> bool {
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        if f().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}
