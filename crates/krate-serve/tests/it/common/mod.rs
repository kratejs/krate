//! A built fixture project and a client for the server tests.

#![allow(dead_code)]

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{HeaderMap, Method, Request, StatusCode};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use krate_serve::{BuiltSite, ServeOptions, Server};
use tokio::sync::oneshot;

pub fn repo() -> PathBuf {
    krate_diag::paths::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// Whether the prerequisites (a built runtime, node) are there; panics
/// under `KRATE_REQUIRE_E2E=1` when they are not.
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

/// What runs the server's JavaScript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// The Node sidecar.
    Node,
    /// The engines in the server's process.
    Opon,
}

/// Roots that are built once for each way.
pub type Roots = [OnceLock<PathBuf>; 2];

impl Way {
    /// The directory of a fixture for this way.
    pub fn dir(self, name: &str) -> PathBuf {
        let name = match self {
            Way::Node => name.to_owned(),
            Way::Opon => format!("{name}-opon"),
        };
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name)
    }

    /// The build of a fixture for this way, made when it is asked for first.
    pub fn once(self, roots: &'static Roots, make: impl FnOnce() -> PathBuf) -> &'static Path {
        roots[self as usize].get_or_init(make)
    }

    pub fn gate(self) -> &'static Gate {
        gate_of(self)
    }

    pub fn configure(self, cfg: &mut krate_config::Config) {
        if self == Way::Opon {
            for r in [
                &mut cfg.ssr.api_runtime,
                &mut cfg.ssr.middleware_runtime,
                &mut cfg.ssr.ssr_runtime,
            ] {
                *r = "opon".into();
            }
        }
    }

    pub fn config(self, root: &Path) -> krate_config::Config {
        let mut cfg = config(root);
        self.configure(&mut cfg);
        cfg
    }
}

/// Makes a test for each way of functions that take one.
macro_rules! both_ways {
    ($($name:ident),* $(,)?) => {
        mod node {
            $(#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn $name() {
                super::$name($crate::common::Way::Node).await;
            })*
        }
        mod opon {
            $(#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn $name() {
                super::$name($crate::common::Way::Opon).await;
            })*
        }
    };
}
pub(crate) use both_ways;

pub fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

pub fn link_runtime(root: &Path) {
    let dst = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    let _ = krate_diag::paths::link_dir(repo().join("packages/runtime"), &dst);
}

pub fn config(root: &Path) -> krate_config::Config {
    let mut cfg = krate_config::Config::default_for(root);
    cfg.seo.site_name = "Fixture".into();
    cfg.minify = true;
    cfg.redirects = vec![krate_config::model::Redirect {
        source: "/old-about".into(),
        destination: "/about/".into(),
        permanent: true,
        ..Default::default()
    }];
    let mut headers = std::collections::BTreeMap::new();
    headers.insert("x-rule".to_owned(), "about".to_owned());
    cfg.headers = vec![krate_config::model::HeaderRule {
        source: "/about/:path*".into(),
        headers: krate_config::gotype::GoMap(Some(headers)),
        ..Default::default()
    }];
    cfg
}

const SLOW_MS: u64 = 600;

/// How long to wait for what has to happen. Only a broken server takes it.
pub const WAIT: Duration = Duration::from_secs(120);

/// Waits for `f` to hold; false after [`WAIT`].
pub async fn eventually(mut f: impl AsyncFnMut() -> bool) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if f().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

/// A server that code of a fixture asks before it goes on. What comes after
/// is done when the test says so, not after a time that a slow machine may
/// have spent already. A name answers at once unless it was closed. Scripts
/// ask for `/open/<name>` and `/close/<name>`.
pub struct Gate {
    addr: SocketAddr,
    state: Arc<(std::sync::Mutex<GateState>, std::sync::Condvar)>,
}

#[derive(Default)]
struct GateState {
    closed: std::collections::BTreeSet<String>,
    asked: std::collections::BTreeMap<String, usize>,
}

/// The gate of fixtures that run in the sidecar.
pub fn gate() -> &'static Gate {
    Way::Node.gate()
}

/// Each way has a gate: its tests run at the same time and use the same names.
fn gate_of(way: Way) -> &'static Gate {
    static GATES: [OnceLock<Gate>; 2] = [const { OnceLock::new() }; 2];
    GATES[way as usize].get_or_init(|| {
        // Pages in a browser ask it too.
        let listener = loop {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            if !krate_serve::server::browsers_refuse(l.local_addr().unwrap().port()) {
                break l;
            }
        };
        let gate = Gate {
            addr: listener.local_addr().unwrap(),
            state: Arc::default(),
        };
        let state = gate.state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let gate = Gate {
                    addr: stream.local_addr().unwrap(),
                    state: state.clone(),
                };
                std::thread::spawn(move || gate.answer(stream));
            }
        });
        gate
    })
}

impl Gate {
    pub fn url(&self, name: &str) -> String {
        format!("http://{}/{name}", self.addr)
    }

    pub fn close(&self, name: &str) {
        self.state.0.lock().unwrap().closed.insert(name.to_owned());
    }

    pub fn open(&self, name: &str) {
        self.state.0.lock().unwrap().closed.remove(name);
        self.state.1.notify_all();
    }

    /// How often the fixtures came to this name.
    pub fn asked(&self, name: &str) -> usize {
        let state = self.state.0.lock().unwrap();
        state.asked.get(name).copied().unwrap_or(0)
    }

    fn answer(&self, stream: std::net::TcpStream) {
        use std::io::{BufRead as _, Write as _};
        let mut lines = std::io::BufReader::new(&stream).lines();
        let Some(Ok(first)) = lines.next() else {
            return;
        };
        while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
        let path = first.split(' ').nth(1).unwrap_or("/").trim_matches('/');
        if let Some(name) = path.strip_prefix("open/") {
            self.open(name);
        } else if let Some(name) = path.strip_prefix("close/") {
            self.close(name);
        } else {
            let mut state = self.state.0.lock().unwrap();
            *state.asked.entry(path.to_owned()).or_default() += 1;
            while state.closed.contains(path) {
                state = self.state.1.wait(state).unwrap();
            }
        }
        let _ = (&stream)
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\nconnection: close\r\n\r\nopen");
    }
}

/// A deployed `server.mjs`; it ends with this value.
pub struct NodeServer {
    pub base: String,
    child: std::process::Child,
}

impl Drop for NodeServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts a deployed `server.mjs` on a port of its own choice that browsers open.
pub async fn node_server(server: &Path, env: &[(&str, &str)]) -> NodeServer {
    loop {
        let s = start_node_server(server, env).await;
        let port = s.base.trim_end_matches('/').rsplit(':').next();
        let port = port.and_then(|p| p.parse().ok()).expect("a port");
        if !krate_serve::server::browsers_refuse(port) {
            return s;
        }
    }
}

async fn start_node_server(server: &Path, env: &[(&str, &str)]) -> NodeServer {
    let mut child = std::process::Command::new("node")
        .arg(server)
        .current_dir(server.parent().unwrap())
        .env("PORT", "0")
        .env("HOST", "127.0.0.1")
        .envs(env.iter().copied())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("node");
    let out = child.stdout.take().unwrap();
    let mut server = NodeServer {
        base: String::new(),
        child,
    };
    let (tx, rx) = oneshot::channel();
    // Read to its end, so that the server can always write.
    std::thread::spawn(move || {
        use std::io::BufRead as _;
        let mut tx = Some(tx);
        for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
            if let Some((_, url)) = line.split_once("listening on ")
                && let Some(tx) = tx.take()
            {
                let _ = tx.send(url.trim().to_owned());
            }
        }
    });
    server.base = tokio::time::timeout(WAIT, rx)
        .await
        .expect("server.mjs did not listen")
        .expect("server.mjs ended");
    server
}

/// The fixture: static pages, SSR, ISR, a dynamic route, a streaming page
/// with runtime components, API routes, middleware and a 404 page.
fn write_project(root: &Path, way: Way) {
    write(
        root,
        "package.json",
        r#"{"name":"serve-fixture","private":true,"type":"module"}"#,
    );
    write(
        root,
        "src/pages/index.tsx",
        "export default function Home() { return <main><h1>Home</h1><p>static</p></main>; }\n",
    );
    write(
        root,
        "src/pages/about.tsx",
        "export default function About() { return <main><h1>About</h1></main>; }\n",
    );
    write(
        root,
        "src/pages/404.tsx",
        "export default function NotFound() { return <main><h1>Nothing here</h1></main>; }\n",
    );
    write(
        root,
        "src/pages/ssr.tsx",
        r#"import { getRequestContext } from '@krate/runtime/server';
export const dynamic = 'force-dynamic';
let renders = 0;
export default async function Ssr() {
  renders++;
  const ctx = getRequestContext();
  const items = Array.from({ length: 80 }, (_, i) => 'item ' + i);
  return <main><h1>SSR</h1><p id="hdr">{ctx ? ctx.headers.get('x-test') || 'none' : 'no context'}</p><p id="n">{String(renders)}</p><ul>{items.map((t) => <li>{t}</li>)}</ul></main>;
}
"#,
    );
    write(
        root,
        "src/pages/isr.tsx",
        r#"export const revalidate = 1;
let renders = 0;
export default async function Isr() {
  renders++;
  return <main><h1>ISR</h1><p id="n">{String(renders)}</p></main>;
}
"#,
    );
    // Fresh for as long as any test runs.
    write(
        root,
        "src/pages/kept.tsx",
        "export const revalidate = 86400;\nlet renders = 0;\nexport default async function Kept() {\n  renders++;\n  return <main><p id=\"n\">{String(renders)}</p></main>;\n}\n",
    );
    write(
        root,
        "src/pages/posts/[id].tsx",
        r#"import { Head } from '@krate/runtime';
import { notFound, redirect } from '@krate/runtime/server';
export const dynamic = 'force-dynamic';
export default async function Post({ params }) {
  const { id } = await params;
  if (id === 'missing') notFound();
  if (id === 'old') redirect('/about/');
  const title = await Promise.resolve('Post ' + id);
  return <main><Head><title>{title}</title><meta name="description" content={'About post ' + id} /></Head><h1>{title}</h1></main>;
}
"#,
    );
    write(
        root,
        "src/components/Slow.runtime.tsx",
        &format!(
            "export default async function Slow({{ label }}: {{ label: string }}) {{\n  await new Promise((r) => setTimeout(r, {SLOW_MS}));\n  return <p id=\"slow\">{{label}} done</p>;\n}}\n"
        ),
    );
    write(
        root,
        "src/components/Fast.runtime.tsx",
        "export default function Fast({ label }: { label: string }) { return <p id=\"fast\">{label} at {String(Date.now())}</p>; }\n",
    );
    // Test both the per-hole cache path and the server stream that
    // includes a hydratable client component.
    let stream = r#"// @server
import { Suspense } from '@krate/runtime';
import Slow from '../components/Slow.runtime';
import Fast from '../components/Fast.runtime';
import Inc from '../components/Inc';
export default function Stream() {
  return <main><h1>Stream</h1><Fast label="fast" /><Suspense fallback={<p id="fallback">loading</p>}><Slow label="slow" /></Suspense><Inc /><footer>end</footer></main>;
}
"#;
    write(root, "src/pages/stream.tsx", stream);
    write(
        root,
        "src/pages/holes.tsx",
        &stream
            .replace("import Inc from '../components/Inc';", "")
            .replace("<Inc />", ""),
    );
    // The same pages with a slow part that waits for the test.
    let gated = |name: &str| {
        write(
            root,
            &format!("src/components/{name}.runtime.tsx"),
            &format!(
                "export default async function Slow({{ label }}: {{ label: string }}) {{\n  await fetch('{}', {{ cache: 'no-store' }});\n  return <p id=\"slow\">{{label}} done</p>;\n}}\n",
                way.gate().url(name)
            ),
        );
        stream.replace("Slow.runtime", &format!("{name}.runtime"))
    };
    write(root, "src/pages/gated.tsx", &gated("Gated"));
    write(root, "src/pages/shown.tsx", &gated("Shown"));
    write(root, "src/pages/leaving.tsx", &gated("Leaving"));
    let holes = gated("Cached");
    write(
        root,
        "src/pages/cached.tsx",
        &holes
            .replace("import Inc from '../components/Inc';", "")
            .replace("<Inc />", ""),
    );
    // Cached pages that read the request, in every way there is.
    write(
        root,
        "src/pages/isr-query.tsx",
        "export const revalidate = 86400;\nexport default async function Page({ searchParams }: any) {\n  const { q } = await searchParams;\n  return <main><p id=\"v\">{q ?? 'none'}</p></main>;\n}\n",
    );
    write(
        root,
        "src/pages/isr-hook.tsx",
        "'use client';\nimport { useSearchParams } from '@krate/runtime';\nexport const revalidate = 86400;\nexport default function Page() { return <main><p id=\"v\">{useSearchParams().get('q') ?? 'none'}</p></main>; }\n",
    );
    write(
        root,
        "src/pages/isr-title.tsx",
        "export const revalidate = 86400;\nexport async function generateMetadata({ searchParams }: any) { return { title: 'q ' + ((await searchParams).q ?? 'none') }; }\nexport default async function Page() { return <main><h1>Title</h1></main>; }\n",
    );
    write(
        root,
        "src/pages/isr-late.tsx",
        "import { Suspense } from 'react';\nimport { cookies } from '@krate/runtime/server';\nexport const revalidate = 86400;\nasync function Who() {\n  await new Promise((r) => setTimeout(r, 60));\n  return <p id=\"v\">{(await cookies()).get('q')?.value ?? 'none'}</p>;\n}\nexport default async function Page() { return <main><Suspense fallback={<i>wait</i>}><Who /></Suspense></main>; }\n",
    );
    // It takes the query and does not look at it.
    write(
        root,
        "src/pages/isr-unread.tsx",
        "export const revalidate = 86400;\nexport async function generateMetadata({ params }: any) { await params; return { title: 'Unread' }; }\nexport default async function Page(props: any) { const { searchParams, ...rest } = props; return <main><h1>{typeof searchParams + Object.keys(rest).length}</h1></main>; }\n",
    );
    // A runtime component that fails per request: the page keeps the
    // component's build-time markup (krate start and the portable server).
    write(
        root,
        "src/components/Flaky.runtime.tsx",
        "import { getRequestContext } from '@krate/runtime/server';\nexport default function Flaky({ id }: { id: string }) {\n  const ctx = getRequestContext();\n  if (ctx && ctx.headers.get('x-fail')) throw new Error('flaky failed');\n  return <p id={id}>flaky ok</p>;\n}\n",
    );
    write(
        root,
        "src/pages/flaky.tsx",
        "// @server\nimport { Suspense } from '@krate/runtime';\nimport Flaky from '../components/Flaky.runtime';\nexport default function Page() { return <main><h1>Flaky</h1><Flaky id=\"flaky\" /><Suspense fallback={<p id=\"wait\">wait</p>}><Flaky id=\"late\" /></Suspense></main>; }\n",
    );
    write(
        root,
        "src/pages/flaky-isr.tsx",
        "// @server\nimport Flaky from '../components/Flaky.runtime';\nexport const revalidate = 60;\nexport default function Page() { return <main><h1>Flaky ISR</h1><Flaky id=\"flaky\" /></main>; }\n",
    );
    // A server page imports runtime components; its interactive part is a
    // client component (Go's composition rule).
    write(
        root,
        "src/components/Inc.tsx",
        r#"import { createSignal } from '@krate/runtime';
export default function Inc() {
  const [n, setN] = createSignal(0);
  return <button id="inc" onClick={() => setN(n() + 1)}>{n()}</button>;
}
"#,
    );
    write(
        root,
        "src/api/hello.ts",
        "export function GET(req: Request) { return Response.json({ hello: new URL(req.url).searchParams.get('name') }); }\n",
    );
    write(
        root,
        "src/api/users/[id].ts",
        r#"export async function GET(_req: Request, ctx: { params: Promise<{ id: string }> }) {
  const { id } = await ctx.params;
  return Response.json({ id });
}
export async function POST(req: Request, ctx: { params: Promise<{ id: string }> }) {
  const { id } = await ctx.params;
  return Response.json({ id, body: await req.json() }, { status: 201, headers: { 'x-created': id } });
}
"#,
    );
    write(
        root,
        "src/api/revalidate.ts",
        r#"import { revalidatePath } from '@krate/runtime/cache';
export function POST() {
  revalidatePath('/kept');
  return Response.json({ ok: true });
}
"#,
    );
    write(
        root,
        "src/api/stream.ts",
        &r#"export function GET() {
  const enc = new TextEncoder();
  const body = new ReadableStream({
    async start(c) {
      c.enqueue(enc.encode('first\n'));
      await fetch('GATE', { cache: 'no-store' });
      c.enqueue(enc.encode('second\n'));
      c.close();
    },
  });
  return new Response(body, { headers: { 'content-type': 'text/plain' } });
}
"#
        .replace("GATE", &way.gate().url("api-stream")),
    );
    write(
        root,
        "src/middleware.ts",
        r#"export function middleware(req: Request) {
  const path = new URL(req.url).pathname;
  if (path === '/mw-block/redirect/') return new Response(null, {
    status: 307, headers: [['Location', '/about/'], ['Set-Cookie', 'a=1'], ['Set-Cookie', 'b=2']]
  });
  if (path.startsWith('/mw-block')) return new Response('blocked', { status: 403 });
  return new Response(null, { headers: { 'x-middleware-next': '1', 'x-mw': 'yes' } });
}
export const config = { matcher: ['/about/:path*', '/mw-block/:path*'] };
"#,
    );
    let big: String = (0..400)
        .map(|i| format!("line {i} of a compressible file\n"))
        .collect();
    write(root, "public/big.txt", &big);
}

/// Builds a fresh copy of the fixture in `<target tmp>/<name>` (for tests
/// that change the output, such as a deploy).
pub fn fixture_copy(name: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    write_project(&root, Way::Node);
    link_runtime(&root);
    let report = krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);
    root
}

/// The fixture with the sidecar, built once per test binary.
pub fn fixture() -> &'static Path {
    fixture_for(Way::Node)
}

pub fn fixture_for(way: Way) -> &'static Path {
    static ROOTS: Roots = [const { OnceLock::new() }; 2];
    way.once(&ROOTS, || {
        let root = way.dir("krate-serve-fixture");
        let _ = std::fs::remove_dir_all(&root);
        write_project(&root, way);
        link_runtime(&root);
        let report = krate_build::Builder::for_project(&root, way.config(&root))
            .build(&krate_build::BuildOptions::default())
            .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
        assert!(report.succeeded(), "{:?}", report.diagnostics);
        root
    })
}

/// A running server.
pub struct Running {
    pub addr: SocketAddr,
    pub app: Arc<krate_serve::server::App>,
    stop: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<Result<(), String>>>,
}

impl Running {
    pub async fn start(root: &Path) -> Running {
        Running::start_with(root, |_| {}).await
    }

    pub async fn start_with(root: &Path, edit: impl FnOnce(&mut krate_config::Config)) -> Running {
        let site = Arc::new(BuiltSite::open(&root.join("dist")).unwrap());
        let mut cfg = config(root);
        // One process, or one engine: module state is in one place.
        cfg.ssr.renderer_workers = 1;
        edit(&mut cfg);
        let server = Server::bind(
            ServeOptions {
                root: root.to_path_buf(),
                config: cfg,
                host: "127.0.0.1".into(),
                port: 0,
                log_requests: false,
                dev: false,
                hooks: None,
                image_renderer: None,
                env_mode: None,
            },
            site,
        )
        .await
        .unwrap();
        let addr = server.local_addr();
        let app = server.app().clone();
        let (tx, rx) = oneshot::channel();
        let task = tokio::spawn(server.run(async {
            let _ = rx.await;
        }));
        Running {
            addr,
            app,
            stop: Some(tx),
            task: Some(task),
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    /// Stops what runs the site's JavaScript; the server goes on without.
    pub async fn stop_js(&self) {
        if let Some(sc) = self.app.sidecar.get() {
            sc.stop(Duration::from_secs(3)).await;
        }
        if let Some(e) = self.app.engines.get() {
            e.stop();
        }
    }

    /// Stops the server and waits for it (and its sidecar) to finish.
    pub async fn stop(mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.task.take() {
            t.await.unwrap().unwrap();
        }
    }
}

pub struct Res {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Res {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }
}

pub async fn request(method: Method, url: &str, headers: &[(&str, &str)], body: &str) -> Res {
    let client: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let mut b = Request::builder().method(method).uri(url);
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    let res = client
        .request(b.body(Full::new(Bytes::from(body.to_owned()))).unwrap())
        .await
        .unwrap();
    let (parts, body) = res.into_parts();
    let body = body.collect().await.unwrap().to_bytes();
    Res {
        status: parts.status,
        headers: parts.headers,
        body,
    }
}

pub async fn get(url: &str, headers: &[(&str, &str)]) -> Res {
    request(Method::GET, url, headers, "").await
}

/// A response that is read as it comes.
pub struct Reading {
    pub status: StatusCode,
    pub headers: HeaderMap,
    /// What came so far.
    pub text: String,
    body: hyper::body::Incoming,
}

pub async fn read(url: &str) -> Reading {
    let client: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let req = Request::get(url).body(Full::new(Bytes::new())).unwrap();
    let (parts, body) = client.request(req).await.unwrap().into_parts();
    Reading {
        status: parts.status,
        headers: parts.headers,
        text: String::new(),
        body,
    }
}

impl Reading {
    /// Reads until this has come. (The parts tests look for are ASCII.)
    pub async fn until(&mut self, want: &str) {
        while !self.text.contains(want) {
            let next = tokio::time::timeout(WAIT, self.body.frame()).await;
            let Ok(Some(frame)) = next else {
                panic!("no {want:?} in {}", self.text);
            };
            if let Ok(d) = frame.unwrap().into_data() {
                self.text.push_str(&String::from_utf8_lossy(&d));
            }
        }
    }

    /// Reads to the end.
    pub async fn rest(mut self) -> String {
        let rest = self.body.collect().await.unwrap().to_bytes();
        self.text.push_str(&String::from_utf8_lossy(&rest));
        self.text
    }
}

/// Runs the steps of each case in each engine (see browser/route_params.mjs).
pub async fn drive(
    addr: std::net::SocketAddr,
    base: &str,
    engines: &str,
    cases: &serde_json::Value,
) {
    for engine in engines.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let out = tokio::process::Command::new("node")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/route_params.mjs"))
            .arg(format!("http://{addr}{base}"))
            .arg(engine)
            .arg(cases.to_string())
            .output()
            .await
            .expect("node");
        assert!(
            out.status.success(),
            "{engine}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let problems: Vec<String> = serde_json::from_slice(&out.stdout).expect("result");
        assert!(problems.is_empty(), "{engine}:\n{}", problems.join("\n"));
    }
}
