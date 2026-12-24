//! The pool on bundles written by hand.

use super::*;

struct Site {
    dir: tempfile::TempDir,
    engines: Engines,
    log: Arc<Mutex<Vec<String>>>,
}

fn limits() -> Limits {
    Limits {
        engines: 1,
        memory: 64 << 20,
        step: Duration::from_secs(60),
        idle: Duration::from_secs(3600),
    }
}

/// How long something may take that has to happen.
const WAIT: Duration = Duration::from_secs(120);

impl Site {
    fn new(limits: Limits, route: &str) -> Site {
        let dir = tempfile::tempdir().unwrap();
        let root = krate_diag::paths::canonicalize(dir.path()).unwrap();
        let server_dir = krate_diag::paths::strip_verbatim(root.join(".krate"));
        std::fs::create_dir_all(&server_dir).unwrap();
        std::fs::write(server_dir.join("a.opon.mjs"), route).unwrap();
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let lines = log.clone();
        let engines = Engines::start(Options {
            cwd: root,
            server_dir,
            env: vec![("SITE".into(), "x".into())],
            hot: false,
            secret: "s".into(),
            limits,
            log: Arc::new(move |l, _| lines.lock().unwrap().push(l.to_owned())),
            runtime: tokio::runtime::Handle::current(),
        });
        Site { dir, engines, log }
    }

    fn bundle(&self) -> PathBuf {
        self.engines.0.options.server_dir.join("a.opon.mjs")
    }

    fn ask(&self, query: &str) -> impl Future<Output = Response> + use<> {
        let bundle = crate::sidecar::header_text(&self.bundle().to_string_lossy());
        let engines = self.engines.clone();
        let req = Request::get("/")
            .header("x-krate-api-bundle", bundle)
            .header("x-krate-url", format!("http://a.test/api?{query}"))
            .body(Body::empty())
            .unwrap();
        async move { engines.send("/api", req).await.unwrap() }
    }

    async fn text(&self, query: &str) -> (u16, String) {
        read(self.ask(query).await).await
    }

    fn logged(&self, what: &str) -> bool {
        self.log.lock().unwrap().iter().any(|l| l.contains(what))
    }
}

async fn read(res: Response) -> (u16, String) {
    let (parts, body) = res.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (parts.status.as_u16(), text)
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    tokio::time::timeout(WAIT, async {
        while !f() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("never: {what}"));
}

/// Answers `?wait=n` when `?go=n` was asked for.
const DOORS: &str = r#"
const doors = new Map();
const door = (n) => { if (!doors.has(n)) { let open; const p = new Promise((ok) => { open = ok; }); doors.set(n, { p, open }); } return doors.get(n); };
let asked = 0;
export async function GET(req) {
  const q = new URL(req.url).searchParams;
  asked++;
  if (q.has('go')) door(q.get('go')).open();
  if (q.has('wait')) await door(q.get('wait')).p;
  return Response.json({ asked, site: process.env.SITE });
}
"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_request_does_not_hold_up_its_engine() {
    let s = Site::new(limits(), DOORS);
    let first = tokio::spawn(s.ask("wait=1"));
    let second = s.text("go=1").await;
    assert_eq!(second.0, 200, "{}", second.1);
    let (status, text) = read(first.await.unwrap()).await;
    assert_eq!((status, text.as_str()), (200, r#"{"asked":2,"site":"x"}"#));
    assert_eq!(s.engines.count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn engines_come_with_the_work_and_go_without() {
    let more = Limits {
        engines: 3,
        idle: Duration::from_millis(20),
        ..limits()
    };
    let s = Site::new(
        more,
        "export const GET = (req) => new Response(new ReadableStream({ start(c) { c.enqueue(new TextEncoder().encode('x')); } }));",
    );
    let mut open = Vec::new();
    for want in [1, 2, 3, 3] {
        open.push(s.ask("").await);
        assert_eq!(s.engines.count(), want);
    }
    drop(open);
    eventually("one engine is left", || s.engines.count() == 1).await;
    assert_eq!(s.ask("").await.status(), 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_endless_loop_costs_its_engine_only() {
    let short = Limits {
        step: Duration::from_millis(300),
        ..limits()
    };
    let s = Site::new(
        short,
        "let n = 0; export const GET = (req) => { if (req.url.endsWith('loop')) for (;;) {} return Response.json(++n); };",
    );
    // Loading may take longer than a step on a slow machine.
    let mut first = (0, String::new());
    for _ in 0..100 {
        first = s.text("").await;
        if first.0 == 200 {
            break;
        }
    }
    assert_eq!(first, (200, "1".into()));
    let (status, text) = s.text("loop").await;
    assert_eq!(
        (status, text.as_str()),
        (500, r#"{"error":"Internal Server Error"}"#)
    );
    assert!(s.logged("without a pause"));
    // Its state is gone with it.
    let mut next = s.text("").await;
    while next.0 != 200 {
        next = s.text("").await;
    }
    assert_eq!(next.1, "1");
    // A render tells of each part.
    let frames = read(stopped(Some(br#"{"holes":["page","h1"]}"#))).await.1;
    assert_eq!(frames.lines().count(), 2, "{frames}");
    assert!(frames.contains(r#""status":500"#), "{frames}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_engine_that_is_full_is_replaced() {
    let s = Site::new(
        limits(),
        "const kept = []; let n = 0; export const GET = (req) => { n++; if (req.url.endsWith('hoard')) for (;;) kept.push(new Array(1e5).fill(n)); return Response.json(n); };",
    );
    assert_eq!(s.text("").await, (200, "1".into()));
    assert_eq!(s.text("hoard").await.0, 500);
    eventually("the engine is replaced", || s.logged("used up its 64 MB")).await;
    assert_eq!(s.text("").await, (200, "1".into()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_leaves_aborts_its_request() {
    let s = Site::new(
        limits(),
        r#"
let aborted = 0;
export async function GET(req) {
  if (req.url.endsWith('count')) return Response.json(aborted);
  const gone = new Promise((ok) => req.signal.addEventListener('abort', ok));
  gone.then(() => aborted++);
  if (req.url.endsWith('stream')) return new Response(new ReadableStream({ start(c) { c.enqueue('part'); } }));
  await gone;
}
"#,
    );
    let waiting = tokio::spawn(s.ask("wait"));
    let stream = s.ask("stream").await;
    assert_eq!(s.text("count").await.1, "0");
    waiting.abort();
    drop(stream);
    let mut seen = String::new();
    for _ in 0..10_000 {
        seen = s.text("count").await.1;
        if seen == "2" {
            break;
        }
    }
    assert_eq!(seen, "2");
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_but_bundles_can_be_imported() {
    let s = Site::new(
        limits(),
        "export const GET = async (req) => { const name = new URL(req.url).searchParams.get('n'); try { await import(name); return new Response('loaded'); } catch (e) { return new Response(e.message); } };",
    );
    std::fs::write(s.dir.path().join("out.mjs"), "export default 1;").unwrap();
    std::fs::write(s.dir.path().join(".krate/b.mjs"), "export default 1;").unwrap();
    assert_eq!(s.text("n=./b.mjs").await.1, "loaded");
    assert_eq!(s.text("n=node:crypto").await.1, "loaded");
    let outside = s.dir.path().join("out.mjs");
    for name in [
        "../out.mjs",
        "node:fs",
        "zod",
        "krate:core",
        "/etc/passwd",
        &outside.to_string_lossy(),
    ] {
        let said = s.text(&format!("n={name}")).await.1;
        assert!(said.contains("KR7160"), "{name}: {said}");
    }
    // Nor does the server's side of the engine show.
    let s = Site::new(
        limits(),
        "export const GET = () => Response.json([typeof globalThis[Symbol.for('krate.web')].server, process.env.KRATE_SIDECAR_SECRET ?? null, typeof __krate_frame]);",
    );
    assert_eq!(s.text("").await.1, r#"["undefined",null,"undefined"]"#);
}

/// A body over the size that is read first comes in parts, and ends with the
/// client.
#[tokio::test(flavor = "multi_thread")]
async fn large_bodies_come_in_parts() {
    let s = Site::new(
        limits(),
        r#"
let ended = '';
export const GET = () => Response.json(ended);
export async function POST(req) {
  let n = 0, parts = 0;
  try { for await (const c of req.body) { n += c.length; parts++; ended = 'reading'; } } catch (e) { ended = e.message; throw e; }
  return Response.json([n, parts > 1]);
}
"#,
    );
    let post = |body: Body| {
        let bundle = crate::sidecar::header_text(&s.bundle().to_string_lossy());
        let req = Request::post("/")
            .header("x-krate-api-bundle", bundle)
            .header("x-krate-url", "http://a.test/api")
            .body(body)
            .unwrap();
        let engines = s.engines.clone();
        async move { engines.send("/api", req).await.unwrap() }
    };
    let (parts, body) = Body::channel();
    let asked = tokio::spawn(post(body));
    for _ in 0..40 {
        assert!(parts.send(vec![7u8; 50_000]).await);
    }
    drop(parts);
    let said = read(asked.await.unwrap()).await;
    assert_eq!(said, (200, "[2000000,true]".into()));
    s.engines.restart();

    let (parts, body) = Body::channel();
    let asked = tokio::spawn(post(body));
    assert!(parts.send(vec![7u8; 10]).await);
    let until = async |want: &str| {
        let mut said = String::new();
        for _ in 0..100_000 {
            said = s.text("").await.1;
            if said == want {
                break;
            }
        }
        assert_eq!(said, want);
    };
    until(r#""reading""#).await;
    asked.abort();
    until(r#""the client went away""#).await;
}

/// As Node has them: HTTP/2 sends each cookie in a header of its own.
#[tokio::test(flavor = "multi_thread")]
async fn repeated_headers_are_joined_or_dropped() {
    let s = Site::new(
        limits(),
        "export const GET = (req) => Response.json(['cookie', 'host', 'accept'].map((n) => req.headers.get(n)).concat(req.cookies.get('b').value));",
    );
    let req = Request::get("/")
        .header(
            "x-krate-api-bundle",
            crate::sidecar::header_text(&s.bundle().to_string_lossy()),
        )
        .header("x-krate-url", "http://a.test/api")
        .header("cookie", "a=1")
        .header("cookie", "b=2")
        .header("host", "a.test")
        .header("host", "b.test")
        .header("accept", "x/a")
        .header("accept", "x/b")
        .body(Body::empty())
        .unwrap();
    let said = read(s.engines.send("/api", req).await.unwrap()).await.1;
    assert_eq!(said, r#"["a=1; b=2","a.test","x/a, x/b","2"]"#);
}

/// A request begins without the stores of the one that ran before it.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_starts_with_a_context_of_its_own() {
    let s = Site::new(
        limits(),
        r#"
import { AsyncLocalStorage } from 'node:async_hooks';
const store = new AsyncLocalStorage();
export async function GET(req) {
  const before = store.getStore() ?? null;
  store.enterWith(new URL(req.url).search);
  await new Promise((ok) => setTimeout(ok, 1));
  return Response.json([before, store.getStore()]);
}
"#,
    );
    for q in ["a", "b", "c"] {
        assert_eq!(s.text(q).await.1, format!(r#"[null,"?{q}"]"#));
    }
}

#[test]
fn limits_from_the_environment() {
    let read = |engines, dev, env: &[(&str, &str)]| {
        Limits::read(engines, dev, |name| {
            env.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned())
        })
    };
    assert_eq!(read(None, true, &[]).engines, 1);
    assert_eq!(read(Some(3), true, &[]).engines, 3);
    let l = read(
        Some(3),
        false,
        &[
            ("KRATE_JS_ENGINES", "5"),
            ("KRATE_JS_MEMORY_MB", "100"),
            ("KRATE_JS_TIMEOUT", "500ms"),
        ],
    );
    assert_eq!((l.engines, l.memory), (5, 100 << 20));
    assert_eq!(l.step, Duration::from_millis(500));
    assert_eq!(duration("2m"), Some(Duration::from_secs(120)));
    assert_eq!((duration("0"), duration("x")), (None, None));
}
