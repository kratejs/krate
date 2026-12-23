//! API routes in Rust (`src/api/*.rs`), compiled by the user's cargo and run
//! behind the server. The same routes in JavaScript and Go answer the same
//! requests in the same way; what only a program can show (state, streams,
//! panics, budgets, restarts) is checked on the Rust host alone.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::common::*;
use hyper::{Method, StatusCode};

const ECHO_RS: &str = r#"
use krate::prelude::*;

pub async fn GET(req: Request) -> Result<Response> {
    Ok(Response::json(&json!({
        "id": req.param::<String>("id")?,
        "q": req.query::<String>("q")?,
        "x": req.header("x-test"),
        "cookie": req.cookie("c"),
        "secret": std::env::var("ROUTE_SECRET").ok(),
        "path": req.path(),
        "mw": req.header("x-from-mw"),
    }))
    .header("x-reply", "yes")
    .cookie(Cookie::new("a", "1"))
    .cookie(Cookie::new("b", "2")))
}

pub async fn POST(req: Request) -> Result<(u16, Json<serde_json::Value>)> {
    Ok((201, Json(req.json().await?)))
}
"#;

const ECHO_TS: &str = r#"
export async function GET(req: Request, { params }: any) {
  const { id } = await params;
  const url = new URL(req.url);
  const cookie = /(?:^|; )c=([^;]*)/.exec(req.headers.get('cookie') || '');
  return new Response(JSON.stringify({
    id, q: url.searchParams.get('q'), x: req.headers.get('x-test'),
    cookie: cookie ? decodeURIComponent(cookie[1]) : null,
    secret: process.env.ROUTE_SECRET ?? null, path: url.pathname, mw: req.headers.get('x-from-mw'),
  }), { headers: [['content-type', 'application/json'], ['x-reply', 'yes'], ['set-cookie', 'a=1; Path=/'], ['set-cookie', 'b=2; Path=/']] });
}
export async function POST(req: Request) {
  return Response.json(await req.json(), { status: 201 });
}
"#;

const ECHO_GO: &str = r#"package api

import (
	"encoding/json"
	"net/http"
	"os"
)

func opt(s string) any {
	if s == "" {
		return nil
	}
	return s
}

func GET(w http.ResponseWriter, r *http.Request) {
	var cookie any
	if c, err := r.Cookie("c"); err == nil {
		cookie = c.Value
	}
	w.Header().Set("content-type", "application/json")
	w.Header().Set("x-reply", "yes")
	http.SetCookie(w, &http.Cookie{Name: "a", Value: "1", Path: "/"})
	http.SetCookie(w, &http.Cookie{Name: "b", Value: "2", Path: "/"})
	_ = json.NewEncoder(w).Encode(map[string]any{
		"id": r.PathValue("id"), "q": opt(r.URL.Query().Get("q")), "x": opt(r.Header.Get("x-test")),
		"cookie": cookie, "secret": opt(os.Getenv("ROUTE_SECRET")), "path": r.URL.EscapedPath(), "mw": opt(r.Header.Get("x-from-mw")),
	})
}

func POST(w http.ResponseWriter, r *http.Request) {
	var v any
	_ = json.NewDecoder(r.Body).Decode(&v)
	w.Header().Set("content-type", "application/json")
	w.WriteHeader(201)
	_ = json.NewEncoder(w).Encode(v)
}
"#;

const FILES: &[(&str, &str)] = &[
    (".env", "ROUTE_SECRET=from-file\n"),
    (
        "src/pages/isr.tsx",
        "export const revalidate = 600;\nexport default function Isr() { return <p id=\"t\">{String(Date.now())}</p>; }\n",
    ),
    (
        "src/middleware.ts",
        r#"export function middleware(req: Request) {
  if (new URL(req.url).pathname.endsWith('/blocked')) return new Response('blocked', { status: 403 });
  const headers = new Headers(req.headers);
  headers.set('x-from-mw', 'yes');
  return new Response(null, { headers: { 'x-middleware-next': '1', 'x-middleware-override-headers': [...headers.keys()].join(','), ...Object.fromEntries([...headers].map(([k, v]) => ['x-middleware-request-' + k, v])) } });
}
export const config = { matcher: ['/api/rs/:path*', '/api/js/:path*', '/api/go/:path*'] };
"#,
    ),
    ("src/api/rs/[id].rs", ECHO_RS),
    ("src/api/js/[id].ts", ECHO_TS),
    (
        "src/api/_state.rs",
        r#"
use std::sync::atomic::AtomicU64;

pub struct State {
    pub hits: AtomicU64,
    pub made: u32,
}

pub async fn init() -> krate::Result<State> {
    Ok(State { hits: AtomicU64::new(0), made: std::process::id() })
}
"#,
    ),
    (
        "src/api/hits.rs",
        r#"
use std::sync::atomic::Ordering;
use crate::_state::State;

// Not async: it runs on a thread that may block.
pub fn GET() -> krate::Json<(u64, u32)> {
    let state = krate::state::<State>();
    std::thread::sleep(std::time::Duration::from_millis(5));
    krate::Json((state.hits.fetch_add(1, Ordering::SeqCst) + 1, state.made))
}

pub fn DELETE() {
    std::process::exit(3)
}
"#,
    ),
    (
        "src/api/stream.rs",
        r#"
use std::time::Duration;
use krate::prelude::*;

pub async fn GET() -> Response {
    Response::stream("text/plain", |out| async move {
        out.send("first\n").await?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        out.send("second\n").await
    })
}

/// Counts the bytes of a body that is larger than it holds in memory.
pub async fn POST(req: Request) -> Result<Json<usize>> {
    let (mut body, mut n) = (req.body()?, 0);
    while let Some(chunk) = body.chunk().await? {
        n += chunk.len();
    }
    Ok(Json(n))
}
"#,
    ),
    (
        "src/api/events.rs",
        r#"
use std::sync::atomic::{AtomicU32, Ordering};
use krate::prelude::*;

static OPEN: AtomicU32 = AtomicU32::new(0);
struct Open;
impl Drop for Open {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::SeqCst);
    }
}

pub async fn GET(req: Request) -> Response {
    let last = req.header("last-event-id").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    Response::events(move |events| async move {
        OPEN.fetch_add(1, Ordering::SeqCst);
        let _open = Open;
        for i in last + 1.. {
            events.send(Event::json(&json!({ "n": i }))?.name("tick").id(i)).await?;
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        Ok(())
    })
}

pub async fn POST() -> Json<u32> {
    Json(OPEN.load(Ordering::SeqCst))
}
"#,
    ),
    (
        "src/api/fail.rs",
        r#"
use krate::prelude::*;

pub async fn GET(req: Request) -> Result<String> {
    match req.query::<String>("how")?.as_deref() {
        Some("panic") => panic!("secret detail"),
        Some("io") => Ok(std::fs::read_to_string("/no/such/secret/file")?),
        Some("status") => Err(Error::conflict("taken")),
        _ => Ok(req.query::<u32>("n")?.unwrap_or(0).to_string()),
    }
}
"#,
    ),
    (
        "src/api/slow.rs",
        r#"
use std::sync::atomic::{AtomicU32, Ordering};
use krate::prelude::*;

pub const MAX_DURATION: u64 = 1;
static DROPPED: AtomicU32 = AtomicU32::new(0);
struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        DROPPED.fetch_add(1, Ordering::SeqCst);
    }
}

pub async fn GET() -> &'static str {
    let _guard = Guard;
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    "late"
}

pub async fn POST() -> Json<u32> {
    Json(DROPPED.load(Ordering::SeqCst))
}
"#,
    ),
    (
        "src/api/reval.rs",
        "pub async fn POST() -> krate::Result<String> {\n    let done = krate::revalidate_path(\"/isr\").await?;\n    Ok(done.revalidated.len().to_string())\n}\n",
    ),
    (
        "src/api/form.rs",
        r#"
use krate::prelude::*;

#[derive(Deserialize, Serialize)]
pub struct Input {
    name: String,
    age: Option<u8>,
    #[serde(default)]
    tags: Vec<String>,
}

pub async fn POST(req: Request) -> Result<Json<Input>> {
    Ok(Json(req.form().await?))
}
"#,
    ),
    // The more specific pattern serves, whatever its language.
    (
        "src/api/mix/[id].rs",
        "pub async fn ANY(r: krate::Request) -> String { format!(\"rust {}\", r.method()) }\n",
    ),
    (
        "src/api/mix/me.ts",
        "export function GET() { return new Response('js me'); }\n",
    ),
    (
        "src/api/mix/[...rest].ts",
        "export function GET() { return new Response('js rest'); }\n",
    ),
    (
        "src/api/opt/[[...rest]].rs",
        "pub async fn GET(r: krate::Request) -> krate::Result<String> { Ok(format!(\"[{}]\", r.param::<String>(\"rest\")?)) }\n",
    ),
];

fn has_go() -> bool {
    std::process::Command::new("go")
        .arg("version")
        .output()
        .is_ok()
}

fn ready() -> bool {
    if !prerequisites() {
        return false;
    }
    if krate_build::rustapi::cargo_version(Path::new(".")).is_ok() {
        return true;
    }
    if std::env::var("KRATE_REQUIRE_E2E").is_ok_and(|v| v == "1") {
        panic!("KRATE_REQUIRE_E2E=1: cargo is missing");
    }
    eprintln!("skipped: cargo is not installed");
    false
}

fn fixture() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate serve rust é");
        let _ = std::fs::remove_dir_all(&root);
        write(
            &root,
            "package.json",
            r#"{"name":"rust-api-fixture","private":true,"type":"module"}"#,
        );
        for (rel, text) in FILES {
            write(&root, rel, text);
        }
        if has_go() {
            write(&root, "src/api/go/[id].go", ECHO_GO);
            write(
                &root,
                "src/api/mix/go.go",
                "package api\n\nimport \"net/http\"\n\nfunc Handler(w http.ResponseWriter, r *http.Request) { w.Write([]byte(\"go\")) }\n",
            );
        }
        let dst = root.join("node_modules/@krate/runtime");
        std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
        krate_diag::paths::link_dir(repo().join("packages/runtime"), &dst).unwrap();
        let report = krate_build::Builder::for_project(&root, config(&root))
            .build(&krate_build::BuildOptions::default())
            .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
        assert!(report.succeeded(), "{:?}", report.diagnostics);
        // The compiler's output is large, and the server needs none of it.
        let _ = std::fs::remove_dir_all(root.join(".krate/cache/rust-api"));
        root
    })
}

fn languages() -> Vec<&'static str> {
    if has_go() {
        vec!["js", "go", "rs"]
    } else {
        vec!["js", "rs"]
    }
}

fn json(r: &Res) -> serde_json::Value {
    serde_json::from_slice(&r.body).unwrap_or_else(|_| panic!("not JSON: {}", r.text()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_route_in_every_language_answers_alike() {
    if !ready() {
        return;
    }
    let srv = Running::start_with(fixture(), |c| {
        c.cors.enabled = true;
        c.cors.origins = vec!["https://app.test".into()];
        c.server.max_body_size = 1000;
    })
    .await;
    let mut answers = Vec::new();
    for lang in languages() {
        let url = |rest: &str| srv.url(&format!("/api/{lang}/{rest}"));
        let mut seen = Vec::new();
        let mut note = |what: &str, r: &Res| {
            let cookies: Vec<_> = r
                .headers
                .get_all("set-cookie")
                .iter()
                .map(|v| v.to_str().unwrap().to_owned())
                .collect();
            // The order of Allow, and the type of an empty body, differ
            // between the JavaScript sidecar and the server's own answers.
            let mut allow: Vec<_> = r.header("allow").split(", ").collect();
            allow.sort_unstable();
            let kind = r.header("content-type");
            let kind = if r.status == StatusCode::NO_CONTENT {
                ""
            } else {
                kind
            };
            seen.push(format!(
                "{what}: {} type={kind} allow={allow:?} reply={} cookies={cookies:?} cors={} body={}",
                r.status.as_u16(),
                r.header("x-reply"),
                r.header("access-control-allow-origin"),
                serde_json::from_slice::<std::collections::BTreeMap<String, serde_json::Value>>(
                    &r.body
                )
                .map_or_else(|_| r.text(), |v| format!("{v:?}"))
                .replace(&format!("/api/{lang}/"), "/api/LANG/"),
            ));
        };
        let h = [
            ("x-test", "t"),
            ("cookie", "z=0; c=v%201"),
            ("origin", "https://app.test"),
        ];
        // Go keeps a cookie's escapes.
        let h = if lang == "go" {
            [h[0], ("cookie", "z=0; c=\"v 1\""), h[2]]
        } else {
            h
        };
        note("get", &get(&url("%C3%A9%20%25?q=a%2Bb+c"), &h).await);
        note("bare", &get(&url("1"), &[]).await);
        note(
            "post",
            &request(Method::POST, &url("1"), &[], r#"{"a":[1,null]}"#).await,
        );
        note("blocked", &get(&url("blocked"), &[]).await);
        let head = request(Method::HEAD, &url("1"), &[], "").await;
        assert!(head.body.is_empty());
        note("head", &head);
        note(
            "options",
            &request(Method::OPTIONS, &url("1"), &[], "").await,
        );
        note("put", &request(Method::PUT, &url("1"), &[], "").await);
        note("no route", &get(&url("1/2"), &[]).await);
        if lang != "go" {
            // Go's proxy has no answer of its own for these.
            let big = "x".repeat(1001);
            assert_eq!(
                request(Method::POST, &url("1"), &[], &big).await.status,
                StatusCode::PAYLOAD_TOO_LARGE,
                "{lang}"
            );
        }
        answers.push((lang, seen));
    }
    let (_, js) = &answers[0];
    let mut differ = Vec::new();
    for (lang, seen) in &answers[1..] {
        for (a, b) in js.iter().zip(seen).filter(|(a, b)| a != b) {
            differ.push(format!("js {a}\n{lang} {b}"));
        }
    }
    assert!(differ.is_empty(), "{}", differ.join("\n"));
    assert!(
        js[0].contains(r#""id": String("é %")"#) && js[0].contains("from-file"),
        "{}",
        js[0]
    );
    srv.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn handlers_state_and_errors() {
    if !ready() {
        return;
    }
    let srv = Running::start_with(fixture(), |c| c.base_path = "/base".into()).await;
    let at = |p: &str| srv.url(&format!("/base{p}"));
    // The base path is the server's, not the route's.
    let v = json(&get(&at("/api/rs/1"), &[]).await);
    assert_eq!(v["path"], "/api/rs/1");
    let (a, b) = (
        get(&at("/api/hits"), &[]).await,
        get(&at("/api/hits"), &[]).await,
    );
    let (a, b) = (json(&a), json(&b));
    assert_eq!(b[0].as_u64(), a[0].as_u64().map(|n| n + 1));
    assert_eq!(a[1], b[1]);

    let generic = r#"{"error":"Internal Server Error"}"#;
    for (query, status, body) in [
        ("how=panic", 500, generic),
        ("how=io", 500, generic),
        ("how=status", 409, r#"{"error":"taken"}"#),
        (
            "n=x",
            400,
            r#"{"error":"invalid n: invalid digit found in string"}"#,
        ),
        ("n=7", 200, "7"),
    ] {
        let r = get(&at(&format!("/api/fail?{query}")), &[]).await;
        assert_eq!(
            (r.status.as_u16(), r.text().as_str()),
            (status, body),
            "{query}"
        );
    }
    let bad = request(Method::POST, &at("/api/rs/1"), &[], "{").await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert!(bad.text().contains("invalid JSON"), "{}", bad.text());

    let kind = [("content-type", "application/x-www-form-urlencoded")];
    let r = request(
        Method::POST,
        &at("/api/form"),
        &kind,
        "name=a+b&tags=x&tags=y&age=",
    )
    .await;
    assert_eq!(r.text(), r#"{"name":"a b","age":null,"tags":["x","y"]}"#);
    let kind = [("content-type", "multipart/form-data; boundary=B")];
    let form = "--B\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\nc\r\n--B--\r\n";
    let r = request(Method::POST, &at("/api/form"), &kind, form).await;
    assert_eq!(json(&r)["name"], "c", "{}", r.text());

    for (path, text) in [
        ("/api/mix/7", "rust GET"),
        ("/api/mix/me", "js me"),
        ("/api/mix/7/8", "js rest"),
        ("/api/opt", "[]"),
        ("/api/opt/a/b", "[a/b]"),
    ] {
        assert_eq!(get(&at(path), &[]).await.text(), text, "{path}");
    }
    if has_go() {
        assert_eq!(get(&at("/api/mix/go"), &[]).await.text(), "go");
    }
    let r = request(Method::DELETE, &at("/api/mix/7"), &[], "").await;
    assert_eq!(r.text(), "rust DELETE");

    let before = get(&at("/isr/"), &[]).await.text();
    assert_eq!(get(&at("/isr/"), &[]).await.text(), before);
    let r = request(Method::POST, &at("/api/reval"), &[], "").await;
    assert_eq!(r.text(), "1");
    assert_ne!(get(&at("/isr/"), &[]).await.text(), before);
    srv.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn streams_budgets_and_restarts() {
    if !ready() {
        return;
    }
    let srv = Running::start(fixture()).await;
    let (r, parts) = chunks(&srv.url("/api/stream")).await;
    assert_eq!(r.text(), "first\nsecond\n");
    assert!(
        parts[0].0 + Duration::from_millis(200) < parts[parts.len() - 1].0,
        "the first chunk waited for the last: {parts:?}"
    );
    let r = request(
        Method::POST,
        &srv.url("/api/stream"),
        &[],
        &"x".repeat(3 << 20),
    )
    .await;
    assert_eq!(r.text(), (3 << 20).to_string());

    // The writer of an event stream stops when its reader leaves.
    let open = async || {
        let r = request(Method::POST, &srv.url("/api/events"), &[], "").await;
        r.text().parse::<u32>().unwrap()
    };
    let mut c = tokio::net::TcpStream::connect(srv.addr).await.unwrap();
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        c.write_all(b"GET /api/events HTTP/1.1\r\nhost: x\r\nlast-event-id: 4\r\n\r\n")
            .await
            .unwrap();
        let mut text = String::new();
        while !text.contains("data: {\"n\":6}") {
            let mut buf = [0; 4096];
            let n = c.read(&mut buf).await.unwrap();
            assert!(n > 0, "{text}");
            text.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        assert!(text.contains("content-type: text/event-stream"), "{text}");
        assert!(
            text.contains("event: tick\nid: 5\ndata: {\"n\":5}\n\n"),
            "{text}"
        );
    }
    assert_eq!(open().await, 1);
    drop(c);
    let end = Instant::now() + Duration::from_secs(10);
    while open().await > 0 {
        assert!(Instant::now() < end, "the writer still runs");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let start = Instant::now();
    let r = get(&srv.url("/api/slow"), &[]).await;
    assert_eq!(r.status, StatusCode::GATEWAY_TIMEOUT, "{}", r.text());
    assert!(start.elapsed() < Duration::from_millis(2500));
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let r = request(Method::POST, &srv.url("/api/slow"), &[], "").await;
        if r.text() == "1" {
            break;
        }
        assert!(Instant::now() < end, "the handler was not dropped");
    }

    // A host that exits is started again, with new state. The next request
    // waits for it, also when the server has not noticed the exit yet.
    for _ in 0..4 {
        let pid = json(&get(&srv.url("/api/hits"), &[]).await)[1].clone();
        let r = request(Method::DELETE, &srv.url("/api/hits"), &[], "").await;
        assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
        let r = get(&srv.url("/api/hits"), &[]).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        assert_eq!(json(&r)[0], 1);
        assert_ne!(json(&r)[1], pid);
    }
    srv.stop().await;
}
