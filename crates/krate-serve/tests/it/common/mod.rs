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

pub fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn link_runtime(root: &Path) {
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

/// The fixture: static pages, SSR, ISR, a dynamic route, a streaming page
/// with runtime components, API routes, middleware and a 404 page.
fn write_project(root: &Path) {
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
  revalidatePath('/isr');
  return Response.json({ ok: true });
}
"#,
    );
    write(
        root,
        "src/api/stream.ts",
        r#"export function GET() {
  const enc = new TextEncoder();
  const body = new ReadableStream({
    async start(c) {
      c.enqueue(enc.encode('first\n'));
      await new Promise((r) => setTimeout(r, 300));
      c.enqueue(enc.encode('second\n'));
      c.close();
    },
  });
  return new Response(body, { headers: { 'content-type': 'text/plain' } });
}
"#,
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
    write_project(&root);
    link_runtime(&root);
    let report = krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);
    root
}

/// Builds the fixture once per test binary.
pub fn fixture() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-fixture");
        let _ = std::fs::remove_dir_all(&root);
        write_project(&root);
        link_runtime(&root);
        let report = krate_build::Builder::for_project(&root, config(&root))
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

/// The body chunks of a response with the time each arrived.
pub async fn chunks(url: &str) -> (Res, Vec<(Duration, Bytes)>) {
    let client: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let start = Instant::now();
    let res = client
        .request(Request::get(url).body(Full::new(Bytes::new())).unwrap())
        .await
        .unwrap();
    let (parts, mut body) = res.into_parts();
    let mut out = Vec::new();
    let mut all = Vec::new();
    while let Some(f) = body.frame().await {
        if let Ok(d) = f.unwrap().into_data() {
            all.extend_from_slice(&d);
            out.push((start.elapsed(), d));
        }
    }
    (
        Res {
            status: parts.status,
            headers: parts.headers,
            body: Bytes::from(all),
        },
        out,
    )
}

pub fn slow_ms() -> u64 {
    SLOW_MS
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
