//! `devServer.proxy`: what a backend is asked, and what comes back.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use crate::common::*;

/// A small HTTP/1.1 backend: it records the head of each request and
/// answers by its path.
struct Backend {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Backend {
    async fn start(name: &'static str) -> Backend {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                tokio::spawn(answer(s, name, log.clone()));
            }
        });
        Backend { addr, seen }
    }

    fn last(&self) -> String {
        self.seen
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default()
    }

    fn count(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

async fn answer(s: TcpStream, name: &str, log: Arc<Mutex<Vec<String>>>) {
    let mut s = BufReader::new(s);
    let mut head = String::new();
    loop {
        let mut line = String::new();
        if s.read_line(&mut line).await.unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        head.push_str(&line);
    }
    let lower = head.to_ascii_lowercase();
    log.lock().unwrap().push(head.clone());
    let path = head.split(' ').nth(1).unwrap_or("");
    if path.contains("/ws") {
        s.write_all(b"HTTP/1.1 101 Switching Protocols\r\nconnection: Upgrade\r\nupgrade: websocket\r\nsec-websocket-accept: yes\r\n\r\nhello ")
            .await
            .unwrap();
        let mut buf = [0u8; 64];
        while let Ok(n @ 1..) = s.read(&mut buf).await {
            let text = String::from_utf8_lossy(&buf[..n]).to_uppercase();
            if s.write_all(text.as_bytes()).await.is_err() {
                break;
            }
        }
        return;
    }
    if path.contains("/events") {
        s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: one\n\n")
            .await
            .unwrap();
        // The second event comes only once the reader has the first.
        let mut wait = [0u8; 1];
        let _ = tokio::time::timeout(Duration::from_secs(5), s.read(&mut wait)).await;
        let _ = s.write_all(b"data: two\n\n").await;
        return;
    }
    let length = lower
        .lines()
        .find_map(|l| l.strip_prefix("content-length: "))
        .and_then(|n| n.trim().parse::<usize>().ok())
        .unwrap_or(0);
    // A chunked body ends with an empty chunk; without it nothing is said.
    let mut chunks = String::new();
    while lower.contains("transfer-encoding: chunked") && chunks != "0\r\n" {
        chunks.clear();
        if s.read_line(&mut chunks).await.unwrap_or(0) == 0 {
            return;
        }
    }
    let mut body = vec![0u8; length];
    s.read_exact(&mut body).await.unwrap();
    let text = format!("{name} {path} {}", String::from_utf8_lossy(&body));
    let status = if path.contains("/teapot") {
        "418 Teapot"
    } else {
        "200 OK"
    };
    let out = format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close, x-hop\r\nx-hop: 1\r\nset-cookie: a=1\r\nset-cookie: b=2\r\nlocation: /elsewhere\r\n\r\n{text}",
        text.len()
    );
    let _ = s.write_all(out.as_bytes()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_body_over_the_limit_is_refused() {
    if !prerequisites() {
        return;
    }
    let b = Backend::start("one").await;
    let dir = project(&[(
        "src/pages/index.tsx",
        "export default function P() { return <main>page</main>; }\n",
    )]);
    let dev = Dev::start_with(dir.path(), |o| {
        let rules = [("/api".to_owned(), format!("http://{}", b.addr))];
        o.config.dev_server.proxy = krate_config::gotype::GoMap(Some(rules.into()));
        o.config.server.max_body_size = 10;
    })
    .await;
    assert_eq!(
        post(dev.addr, "/api/x", &[], "0123456789").await.status,
        200
    );
    assert_eq!(
        post(dev.addr, "/api/x", &[], "0123456789a").await.status,
        413
    );
    // Its size is not known before it is sent.
    let mut s = TcpStream::connect(dev.addr).await.unwrap();
    let chunk = "8\r\n01234567\r\n";
    s.write_all(format!("POST /api/x HTTP/1.1\r\nhost: a\r\ntransfer-encoding: chunked\r\n\r\n{chunk}{chunk}0\r\n\r\n").as_bytes())
        .await
        .unwrap();
    read_until(&mut s, "HTTP/1.1 413").await;
    let mut s = TcpStream::connect(dev.addr).await.unwrap();
    s.write_all(
        format!(
            "POST /api/x HTTP/1.1\r\nhost: a\r\ntransfer-encoding: chunked\r\n\r\n{chunk}0\r\n\r\n"
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    read_until(&mut s, "HTTP/1.1 200").await;
    dev.stop().await;
}

async fn dev_with(rules: &[(&str, String)]) -> (tempfile::TempDir, Dev) {
    let dir = project(&[
        (
            "src/pages/index.tsx",
            "export default function P() { return <main>page</main>; }\n",
        ),
        (
            "src/pages/apis.tsx",
            "export default function P() { return <main>not proxied</main>; }\n",
        ),
    ]);
    let dev = Dev::start_with(dir.path(), |o| {
        let rules = rules
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        o.config.dev_server.proxy = krate_config::gotype::GoMap(Some(rules));
    })
    .await;
    (dir, dev)
}

/// Reads until the text has `want`.
async fn read_until(s: &mut TcpStream, want: &str) -> String {
    let mut out = Vec::new();
    let mut buf = [0u8; 1024];
    let done = tokio::time::timeout(Duration::from_secs(4), async {
        while !String::from_utf8_lossy(&out).contains(want) {
            let n = s.read(&mut buf).await.unwrap();
            assert!(n > 0, "closed: {}", String::from_utf8_lossy(&out));
            out.extend_from_slice(&buf[..n]);
        }
    })
    .await;
    assert!(
        done.is_ok(),
        "no {want:?} in {}",
        String::from_utf8_lossy(&out)
    );
    String::from_utf8_lossy(&out).into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requests_below_a_prefix_go_to_its_backend() {
    if !prerequisites() {
        return;
    }
    let (one, two) = (Backend::start("one").await, Backend::start("two").await);
    let (_dir, dev) = dev_with(&[
        ("/api", format!("http://{}", one.addr)),
        ("/api/v2/", format!("http://{}/base/?key=1", two.addr)),
    ])
    .await;

    let r = post(
        dev.addr,
        "/api/users?x=1",
        &[
            ("x-app", "yes"),
            ("connection", "x-secret"),
            ("x-secret", "1"),
        ],
        "the body",
    )
    .await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (200, "one /api/users?x=1 the body")
    );
    // Every cookie arrives, the backend's connection headers do not.
    let cookies = r.headers.iter().filter(|(k, _)| k == "set-cookie").count();
    assert_eq!((cookies, r.header("x-hop")), (2, None));
    let head = one.last().to_ascii_lowercase();
    // The Host stays the one the browser asked for, as in Go.
    let host = format!("127.0.0.1:{}", dev.addr.port());
    assert!(head.contains(&format!("\r\nhost: {host}\r\n")), "{head}");
    assert!(
        head.contains(&format!("x-forwarded-host: {host}")),
        "{head}"
    );
    assert!(head.contains("x-forwarded-for: 127.0.0.1"), "{head}");
    assert!(
        head.contains("x-app: yes") && !head.contains("x-secret"),
        "{head}"
    );

    // A request without a body has none on the way.
    dev.get("/api/none").await;
    let head = one.last().to_ascii_lowercase();
    assert!(
        !head.contains("transfer-encoding") && !head.contains("content-length"),
        "{head}"
    );

    // The longest prefix wins; the path is kept below the target's own.
    let r = dev.get("/api/v2/a%20b?x=1").await;
    assert_eq!(r.body, "two /base/api/v2/a%20b?key=1&x=1 ");
    let r = dev.get("/api/v2x").await;
    assert_eq!(r.body, "one /api/v2x ");
    // A status and a redirect are the backend's own answer.
    let r = dev.get("/api/teapot").await;
    assert_eq!((r.status, r.header("location")), (418, Some("/elsewhere")));

    // Nothing else is sent there.
    let before = (one.count(), two.count());
    assert!(dev.get("/").await.body.contains("page"));
    assert!(dev.get("/apis/").await.body.contains("not proxied"));
    for path in [
        "/api/../admin",
        "/api/%2e%2e/admin",
        "/api/v2/..%2f..%2fadmin",
    ] {
        assert_eq!(dev.get(path).await.status, 400, "{path}");
    }
    assert_eq!((one.count(), two.count()), before);
    // The host of an absolute request line is not where it goes.
    let r = dev.get(&format!("http://{}/api/abs", two.addr)).await;
    assert_eq!(r.body, "one /api/abs ");
    assert_eq!(two.count(), before.1);
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn streams_and_websockets_pass_as_they_come() {
    if !prerequisites() {
        return;
    }
    let b = Backend::start("one").await;
    let (_dir, dev) = dev_with(&[("/", format!("http://{}", b.addr))]).await;

    let mut s = TcpStream::connect(dev.addr).await.unwrap();
    s.write_all(
        format!(
            "GET /events HTTP/1.1\r\nhost: {}\r\naccept-encoding: gzip\r\n\r\n",
            dev.addr
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    // The first event is here while the backend still holds the second.
    let start = std::time::Instant::now();
    read_until(&mut s, "data: one").await;
    assert!(start.elapsed() < Duration::from_secs(3));
    drop(s);

    let mut s = TcpStream::connect(dev.addr).await.unwrap();
    s.write_all(format!("GET /ws HTTP/1.1\r\nhost: {}\r\nconnection: keep-alive, Upgrade\r\nupgrade: websocket\r\nsec-websocket-key: k\r\n\r\n", dev.addr).as_bytes())
        .await
        .unwrap();
    let head = read_until(&mut s, "hello ").await.to_ascii_lowercase();
    assert!(
        head.starts_with("http/1.1 101") && head.contains("upgrade: websocket"),
        "{head}"
    );
    assert!(head.contains("sec-websocket-accept: yes"), "{head}");
    s.write_all(b"ping").await.unwrap();
    read_until(&mut s, "PING").await;
    s.write_all(b"again").await.unwrap();
    read_until(&mut s, "AGAIN").await;
    let sent = b.last().to_ascii_lowercase();
    assert!(
        sent.contains("sec-websocket-key: k") && sent.contains("upgrade: websocket"),
        "{sent}"
    );

    // Krate's own endpoints stay Krate's under a "/" rule.
    let before = b.count();
    assert_eq!(dev.get("/__krate/state").await.status, 200);
    assert_eq!(dev.get("/%5f_krate/x").await.status, 404);
    assert_eq!(b.count(), before);
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backend_that_is_down_is_a_502_that_names_it() {
    if !prerequisites() {
        return;
    }
    let gone = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = format!("http://{}", gone.local_addr().unwrap());
    drop(gone);
    let (_dir, dev) = dev_with(&[("/api", target.clone()), ("/bad", "localhost:1".into())]).await;
    let r = dev.get("/api/x").await;
    assert_eq!(
        (r.status, r.header("cache-control")),
        (502, Some("no-store"))
    );
    assert!(
        r.body.contains(&target) && r.body.contains("backend running"),
        "{}",
        r.body
    );
    // The dev server goes on; an unusable rule takes no requests.
    assert!(dev.get("/").await.body.contains("page"));
    assert_eq!(dev.get("/bad/x/").await.status, 404);
    dev.stop().await;
}
