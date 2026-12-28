//! `<Suspense>` streaming (Go streams pages that use `<Suspense>`): the
//! page classifies as streaming, the document goes out with every fallback,
//! each slow boundary follows as it finishes (completion order), scripts
//! come last, and hydration keeps the streamed content (no fallback comes
//! back) with the page live. Concurrent requests stay apart.

use std::path::Path;
use std::sync::OnceLock;

use crate::common::*;
use hyper::StatusCode;

const PAGE: &str = r#"import { Suspense, use, useState, useDeferredValue, useSyncExternalStore } from "react";
import { useSearchParams } from "@krate/runtime";

function later(v: string, ms: number) {
  return new Promise<string>((r) => setTimeout(() => r(v), ms));
}

function Slow(props: { source: Promise<string>; id: string }) {
  const t = use(props.source);
  return <p id={props.id}>{t}</p>;
}

function Counter() {
  const [n, setN] = useState(0);
  const shown = useDeferredValue(n);
  const ext = useSyncExternalStore(() => () => {}, () => "client", () => "server");
  return <button id="inc" data-ext={ext} onClick={() => setN(n + 1)}>{shown}</button>;
}

// On the server when the test says so, in the browser after a time.
function part(name: string, ms: number, stream?: string | null) {
  if (typeof window !== "undefined") return later(name + " done", ms);
  return fetch("GATE-" + name + (stream ? "-" + stream : "")).then(() => name + " done");
}

export default function Page() {
  const stream = useSearchParams().get("stream");
  const [slow] = useState(() => part("slow", 600, stream));
  const [fast] = useState(() => part("fast", 150));
  return (
    <main>
      <h1 id="h">stream</h1>
      <Counter />
      <Suspense fallback={<p id="fb-slow">loading slow</p>}>
        <Slow source={slow} id="slow" />
      </Suspense>
      <Suspense fallback={<p id="fb-fast">loading fast</p>}>
        <Slow source={fast} id="fast" />
      </Suspense>
      <Suspense fallback={<p id="fb-now">never shown</p>}>
        <p id="now">at once</p>
      </Suspense>
      <footer id="f">end</footer>
    </main>
  );
}
"#;

fn fixture(way: Way) -> &'static Path {
    static ROOTS: Roots = [const { OnceLock::new() }; 2];
    way.once(&ROOTS, || {
        let root = way.dir("krate-serve-suspense");
        let _ = std::fs::remove_dir_all(&root);
        write(
            &root,
            "package.json",
            r#"{"name":"suspense-fixture","private":true,"type":"module"}"#,
        );
        for name in ["s", "parts", "shown"] {
            let text = PAGE.replace("GATE", &way.gate().url(name));
            write(&root, &format!("src/pages/{name}.tsx"), &text);
        }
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

#[test]
fn suspense_pages_classify_as_streaming() {
    if !prerequisites() {
        return;
    }
    let root = fixture(Way::Node);
    let manifest = std::fs::read_to_string(root.join("dist/.krate/manifest.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    let page = v["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"] == "/s/")
        .unwrap_or_else(|| panic!("{manifest}"));
    assert_eq!(page["mode"], "streaming", "{page}");
}

async fn fallbacks_first_then_boundaries_as_they_finish(way: Way) {
    if !prerequisites() {
        return;
    }
    let srv = Running::start(fixture(way)).await;
    // Each part waits until what comes before it is here: the document (both
    // fallbacks, the boundary that resolved at once) goes out before the
    // boundaries; then the fast one, though it is second, then the slow one.
    let (fast, slow) = ("parts-fast", "parts-slow");
    way.gate().close(fast);
    way.gate().close(slow);
    let mut res = read(&srv.url("/parts/")).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers["cache-control"], "no-store");
    res.until("id=\"f\"").await;
    for (id, there) in [
        ("fb-slow", true),
        ("fb-fast", true),
        ("fast", false),
        ("slow", false),
    ] {
        assert_eq!(
            res.text.contains(&format!("id=\"{id}\"")),
            there,
            "{id}: {}",
            res.text
        );
    }
    way.gate().open(fast);
    res.until("id=\"fast\"").await;
    assert!(!res.text.contains("id=\"slow\""), "{}", res.text);
    way.gate().open(slow);
    let body = res.rest().await;
    assert!(body.contains("id=\"slow\""), "{body}");
    assert!(
        body.contains("<!--k:ks2--><p id=\"now\">at once</p><!--/k:ks2-->"),
        "{body}"
    );
    assert!(!body.contains("fb-now"));
    // Scripts after the last boundary, so hydration sees the final markup.
    let last_tpl = body.rfind("data-krate-hole").unwrap();
    let first_module = body.find("type=\"module\"").unwrap();
    assert!(first_module > last_tpl, "{body}");
    assert!(body.contains("data-ext=\"server\""));
    srv.stop().await;
}

async fn concurrent_streams_are_independent(way: Way) {
    if !prerequisites() {
        return;
    }
    let srv = std::sync::Arc::new(Running::start(fixture(way)).await);
    let mut tasks = Vec::new();
    for i in 0..12 {
        let srv = srv.clone();
        tasks.push(tokio::spawn(async move {
            // A fast fetch can finish before Suspense sees it. Hold each slow
            // part until its own footer arrives, even if other requests queue.
            let slow = format!("s-slow-{i}");
            way.gate().close(&slow);
            let mut res = read(&srv.url(&format!("/s/?stream={i}"))).await;
            res.until("id=\"f\"").await;
            way.gate().open(&slow);
            assert!(res.text.contains("id=\"fb-slow\""), "{}", res.text);
            res.rest().await
        }));
    }
    for t in tasks {
        let body = t.await.unwrap();
        assert_eq!(body.matches("id=\"slow\"").count(), 1, "{body}");
        assert_eq!(body.matches("id=\"fast\"").count(), 1);
        assert!(body.find("id=\"f\"") < body.find("id=\"slow\""), "{body}");
    }
    std::sync::Arc::into_inner(srv).unwrap().stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn streamed_pages_hydrate_cleanly_in_browsers() {
    let Ok(engines) = std::env::var("KRATE_BROWSER") else {
        eprintln!("skipped: set KRATE_BROWSER=chromium (or firefox, webkit, or a list)");
        return;
    };
    if !prerequisites() {
        return;
    }
    let s = Running::start(fixture(Way::Node)).await;
    for engine in engines.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let script =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/streaming.mjs");
        let out = tokio::process::Command::new("node")
            .arg(&script)
            .arg(format!("http://{}/shown/", s.addr))
            .arg(engine)
            .arg(gate().url(""))
            .output()
            .await
            .expect("node");
        assert!(
            out.status.success(),
            "{engine}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{engine}: {e}: {}", String::from_utf8_lossy(&out.stdout)));
        assert!(v.get("failure").is_none(), "{v}");
        // The fallback shows before the slow content arrives.
        assert_eq!(v["fallbackFirst"], true, "{v}");
        // After hydration no fallback comes back and the page is live.
        assert_eq!(v["fallbackAfter"], false, "{v}");
        assert_eq!(v["count"], "2", "{v}");
        assert_eq!(v["ext"], "client", "{v}");
        assert_eq!(v["slowText"], "slow done", "{v}");
        assert_eq!(
            v["order"],
            serde_json::json!(["h", "inc", "slow", "fast", "now", "f"]),
            "{v}"
        );
        assert_eq!(v["errors"], serde_json::json!([]), "{v}");
    }
    s.stop().await;
}

both_ways!(
    fallbacks_first_then_boundaries_as_they_finish,
    concurrent_streams_are_independent,
);
