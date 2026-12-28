//! Server options ported from Go's serve_hardening.go and the API sidecar:
//! `cors`, `server.trustProxy` (X-Forwarded-* as the server observed them),
//! API `maxDuration` budgets (504 at the deadline, the handler aborted) and
//! the early hints of request-time pages.

use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::common::*;
use hyper::{Method, StatusCode};

const META_PAGE: &str = r#"export const dynamic = "force-dynamic";

export async function generateMetadata({ params }: { params: Promise<{ slug: string }> }) {
  const { slug } = await params;
  return { title: "Post " + slug, description: "About " + slug, openGraph: { title: "OG " + slug } };
}

export default async function Post({ params }: { params: Promise<{ slug: string }> }) {
  const { slug } = await params;
  return <h1 id="t">{slug}</h1>;
}
"#;

fn fixture(way: Way) -> &'static Path {
    static ROOTS: Roots = [const { OnceLock::new() }; 2];
    way.once(&ROOTS, || {
        let root = way.dir("krate-serve-options");
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "package.json", r#"{"name":"options-fixture","private":true,"type":"module"}"#);
        write(
            &root,
            "src/api/echo.ts",
            r#"export function GET(req: Request) {
  const h = (n: string) => req.headers.get(n);
  return Response.json({ for: h("x-forwarded-for"), proto: h("x-forwarded-proto"), host: h("x-forwarded-host"), real: h("x-real-ip") });
}
"#,
        );
        // The renderer starts when the test lets it.
        write(&root, ".env", "NODE_OPTIONS=--import=./start.mjs\n");
        write(
            &root,
            "start.mjs",
            &format!("await fetch('{}');\n", gate().url("start")),
        );
        write(
            &root,
            "src/api/quick.ts",
            "export const maxDuration = 1;\nexport function GET() { return Response.json({ quick: true }); }\n",
        );
        write(
            &root,
            "src/api/slow.ts",
            r#"export const maxDuration = 1;
let aborted = 0;
export async function GET(req: Request) {
  // Never answers by itself: only the limit ends it.
  if (!req.signal.aborted) await new Promise((r) => req.signal.addEventListener("abort", r));
  aborted++;
  return Response.json({ late: true });
}
export function POST() {
  return Response.json({ aborted });
}
"#,
        );
        write(
            &root,
            "src/pages/dyn.tsx",
            "import \"./dyn.css\";\nexport const dynamic = \"force-dynamic\";\nexport default function Dyn() {\n  return <p class=\"d\">dynamic</p>;\n}\n",
        );
        write(&root, "src/pages/dyn.css", ".d { color: red; }\n");
        write(
            &root,
            "src/pages/isr.tsx",
            "export const revalidate = 86400;\nexport default function Isr() {\n  return <p id=\"t\">{String(Date.now())}</p>;\n}\n",
        );
        write(
            &root,
            "src/api/reval.ts",
            "import { revalidatePath } from \"@krate/runtime/cache\";\nexport function POST() {\n  revalidatePath(\"/isr\");\n  return Response.json({ ok: true });\n}\n",
        );
        write(&root, "src/api/pid.ts", "export async function GET() {\n  await new Promise((r) => setTimeout(r, 200));\n  return Response.json({ pid: process.pid });\n}\n");
        write(
            &root,
            "src/pages/m/[slug].tsx",
            META_PAGE,
        );
        let dst = root.join("node_modules/@krate/runtime");
        std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
        krate_diag::paths::link_dir(repo().join("packages/runtime"), &dst).unwrap();
        let report = krate_build::Builder::for_project(&root, way.config(&root))
            .build(&krate_build::BuildOptions::default())
            .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
        assert!(report.succeeded(), "{:?}", report.diagnostics);
        root
    })
}

fn json(r: &Res) -> serde_json::Value {
    serde_json::from_slice(&r.body).unwrap_or_else(|_| panic!("not JSON: {}", r.text()))
}

async fn cors_answers_preflights_and_marks_responses(way: Way) {
    if !prerequisites() {
        return;
    }
    let srv = Running::start_with(fixture(way), |c| {
        c.cors.enabled = true;
        c.cors.origins = vec!["https://app.test".into()];
        c.cors.credentials = true;
        c.cors.max_age = 600;
    })
    .await;
    let pre = request(
        Method::OPTIONS,
        &srv.url("/api/echo"),
        &[
            ("origin", "https://app.test"),
            ("access-control-request-method", "PUT"),
        ],
        "",
    )
    .await;
    assert_eq!(pre.status, StatusCode::NO_CONTENT);
    assert_eq!(
        pre.header("access-control-allow-origin"),
        "https://app.test"
    );
    assert_eq!(pre.header("access-control-allow-credentials"), "true");
    assert_eq!(pre.header("access-control-max-age"), "600");
    assert_eq!(
        pre.header("access-control-allow-methods"),
        "GET, POST, PUT, PATCH, DELETE, OPTIONS"
    );
    let vary: Vec<&str> = pre
        .headers
        .get_all("vary")
        .iter()
        .map(|v| v.to_str().unwrap())
        .collect();
    assert!(vary.contains(&"Origin"), "{vary:?}");
    let other = get(&srv.url("/api/echo"), &[("origin", "https://evil.test")]).await;
    assert_eq!(other.status, StatusCode::OK);
    assert_eq!(other.header("access-control-allow-origin"), "");
    srv.stop().await;
}

async fn forwarded_headers_follow_trust_proxy(way: Way) {
    if !prerequisites() {
        return;
    }
    let spoof = [
        ("x-forwarded-for", "1.2.3.4"),
        ("x-forwarded-proto", "https"),
        ("x-real-ip", "1.2.3.4"),
    ];
    let srv = Running::start(fixture(way)).await;
    let v = json(&get(&srv.url("/api/echo"), &spoof).await);
    assert_eq!(v["for"], "127.0.0.1", "{v}");
    assert_eq!(v["proto"], "http");
    assert_eq!(v["host"], srv.addr.to_string());
    assert!(v["real"].is_null());
    srv.stop().await;
    let srv = Running::start_with(fixture(way), |c| c.server.trust_proxy = true).await;
    let v = json(&get(&srv.url("/api/echo"), &spoof).await);
    assert_eq!(v["for"], "1.2.3.4, 127.0.0.1", "{v}");
    assert_eq!(v["proto"], "https");
    srv.stop().await;
}

async fn api_routes_answer_504_at_their_max_duration(way: Way) {
    if !prerequisites() {
        return;
    }
    let srv = Running::start(fixture(way)).await;
    // Loads the route first: the limit counts that too, and a slow machine may
    // need more than one request for it.
    let loaded =
        async || json(&request(Method::POST, &srv.url("/api/slow"), &[], "").await)["aborted"] == 0;
    assert!(eventually(loaded).await, "the route does not load");
    let start = Instant::now();
    let r = get(&srv.url("/api/slow"), &[]).await;
    let took = start.elapsed();
    assert_eq!(r.status, StatusCode::GATEWAY_TIMEOUT, "{}", r.text());
    assert_eq!(json(&r)["error"], "Gateway Timeout");
    assert_eq!(r.header("cache-control"), "no-store");
    assert!(
        took >= Duration::from_millis(950) && took < WAIT,
        "{took:?}"
    );
    // The handler saw its request aborted.
    let aborted =
        async || json(&request(Method::POST, &srv.url("/api/slow"), &[], "").await)["aborted"] == 1;
    assert!(eventually(aborted).await, "the handler was not aborted");
    srv.stop().await;
}

/// The time a renderer takes to start is not the handler's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_start_does_not_use_up_the_budget_of_a_route() {
    if !prerequisites() {
        return;
    }
    let root = fixture(Way::Node);
    let asked = gate().asked("start");
    gate().close("start");
    let srv = Running::start(root).await;
    let url = srv.url("/api/quick");
    let first = tokio::spawn(async move { get(&url, &[]).await });
    assert!(eventually(async || gate().asked("start") > asked).await);
    // Longer than the route may take: an answer now would be a 504.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let waits = !first.is_finished();
    gate().open("start");
    let first = first.await.unwrap();
    assert!(waits, "{} {}", first.status, first.text());
    // Loading the route is its own time, which one request may not be enough
    // for on a slow machine.
    let url = srv.url("/api/quick");
    let answers = async || get(&url, &[]).await.status == StatusCode::OK;
    assert!(eventually(answers).await);
    srv.stop().await;
}

#[test]
fn early_hints_list_the_shell_preloads() {
    if !prerequisites() {
        return;
    }
    let shell = std::fs::read_to_string(fixture(Way::Node).join("dist/dyn/index.html")).unwrap();
    let hints = krate_serve::shell::early_hints(&shell);
    assert!(!hints.is_empty(), "{shell}");
    for h in &hints {
        assert!(
            h.starts_with("</")
                && (h.contains("; rel=preload; as=") || h.ends_with("; rel=modulepreload")),
            "{h}"
        );
    }
}

async fn generate_metadata_runs_per_request(way: Way) {
    if !prerequisites() {
        return;
    }
    let srv = Running::start(fixture(way)).await;
    for slug in ["hello", "other"] {
        let r = get(&srv.url(&format!("/m/{slug}/")), &[]).await;
        assert_eq!(r.status, StatusCode::OK);
        let html = r.text();
        let head = &html[..html.find("</head>").unwrap()];
        assert_eq!(head.matches("<title>").count(), 1, "{head}");
        assert!(
            head.contains(&format!("<title>Post {slug}</title>")),
            "{head}"
        );
        assert!(
            head.contains(&format!("content=\"About {slug}\"")),
            "{head}"
        );
        assert!(head.contains(&format!("content=\"OG {slug}\"")), "{head}");
    }
    srv.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_sidecar_clusters_for_its_worker_settings() {
    if !prerequisites() {
        return;
    }
    let srv = std::sync::Arc::new(
        Running::start_with(fixture(Way::Node), |c| c.ssr.renderer_workers = 2).await,
    );
    // The system gives a connection to one of them; a slow machine may have
    // only the first one up.
    let mut pids = std::collections::BTreeSet::new();
    let both = async || {
        let mut tasks = Vec::new();
        for _ in 0..12 {
            let srv = srv.clone();
            tasks.push(tokio::spawn(async move {
                json(&get(&srv.url("/api/pid"), &[]).await)
            }));
        }
        for t in tasks {
            pids.insert(t.await.unwrap()["pid"].as_u64().unwrap());
        }
        pids.len() >= 2
    };
    assert!(eventually(both).await, "one worker answers everything");
    assert_eq!(pids.len(), 2, "{pids:?}");
    // Pages render too.
    assert_eq!(get(&srv.url("/m/x/"), &[]).await.status, StatusCode::OK);
    std::sync::Arc::into_inner(srv).unwrap().stop().await;
}

/// Two instances share a Redis cache: a revalidation on one reaches the
/// other through the invalidation channel. Needs a Redis at
/// KRATE_TEST_REDIS_URL (e.g. a local container).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn revalidations_reach_other_instances_through_redis() {
    let Ok(url) = std::env::var("KRATE_TEST_REDIS_URL") else {
        eprintln!("skipped: set KRATE_TEST_REDIS_URL=redis://127.0.0.1:<port>");
        return;
    };
    if !prerequisites() {
        return;
    }
    let shared = |c: &mut krate_config::Config| {
        c.cache.adapter = "redis".into();
        c.cache.url = url.clone();
        c.cache.prefix = format!("krate-test-{}:", std::process::id());
    };
    let a = Running::start_with(fixture(Way::Node), shared).await;
    let b = Running::start_with(fixture(Way::Node), shared).await;
    for s in [&a, &b] {
        assert_eq!(
            get(&s.url("/isr/"), &[]).await.header("x-krate-cache"),
            "MISS"
        );
        assert_eq!(
            get(&s.url("/isr/"), &[]).await.header("x-krate-cache"),
            "HIT"
        );
    }
    let r = request(Method::POST, &a.url("/api/reval"), &[], "").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(
        get(&a.url("/isr/"), &[]).await.header("x-krate-cache"),
        "MISS"
    );
    // The other one may not have subscribed yet: then the next one reaches it.
    let reached = async || {
        request(Method::POST, &a.url("/api/reval"), &[], "").await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        get(&b.url("/isr/"), &[]).await.header("x-krate-cache") == "MISS"
    };
    assert!(
        eventually(reached).await,
        "the other instance kept its cached page"
    );
    a.stop().await;
    b.stop().await;
}

both_ways!(
    cors_answers_preflights_and_marks_responses,
    forwarded_headers_follow_trust_proxy,
    api_routes_answer_504_at_their_max_duration,
    generate_metadata_runs_per_request,
);
