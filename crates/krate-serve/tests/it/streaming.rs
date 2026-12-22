//! `<Suspense>` streaming (Go streams pages that use `<Suspense>`): the
//! page classifies as streaming, the document goes out with every fallback,
//! each slow boundary follows as it finishes (completion order), scripts
//! come last, and hydration keeps the streamed content (no fallback comes
//! back) with the page live. Concurrent requests stay apart.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use crate::common::*;
use hyper::StatusCode;

const PAGE: &str = r#"import { Suspense, use, useState, useDeferredValue, useSyncExternalStore } from "react";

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

export default function Page() {
  const [slow] = useState(() => later("slow done", 600));
  const [fast] = useState(() => later("fast done", 150));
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

fn fixture() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-suspense");
        let _ = std::fs::remove_dir_all(&root);
        write(
            &root,
            "package.json",
            r#"{"name":"suspense-fixture","private":true,"type":"module"}"#,
        );
        write(&root, "src/pages/s.tsx", PAGE);
        let dst = root.join("node_modules/@krate/runtime");
        std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
        krate_diag::paths::link_dir(repo().join("packages/runtime"), &dst).unwrap();
        let report = krate_build::Builder::for_project(&root, config(&root))
            .build(&krate_build::BuildOptions::default())
            .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
        assert!(report.succeeded(), "{:?}", report.diagnostics);
        root
    })
}

fn at(chunks: &[(Duration, bytes::Bytes)], needle: &str) -> Option<Duration> {
    let mut seen = String::new();
    for (t, c) in chunks {
        seen.push_str(&String::from_utf8_lossy(c));
        if seen.contains(needle) {
            return Some(*t);
        }
    }
    None
}

#[test]
fn suspense_pages_classify_as_streaming() {
    if !prerequisites() {
        return;
    }
    let root = fixture();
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fallbacks_first_then_boundaries_as_they_finish() {
    if !prerequisites() {
        return;
    }
    let srv = Running::start(fixture()).await;
    // A busy machine may read two parts at once, or the first one late: one
    // answer of a few with the parts apart shows that they are sent apart.
    let mut tries = 0;
    let (res, chunks, [doc, fast, slow]) = loop {
        let (res, chunks) = chunks(&srv.url("/s/")).await;
        assert_eq!(res.status, StatusCode::OK);
        let times = ["f", "fast", "slow"].map(|id| at(&chunks, &format!("id=\"{id}\"")).unwrap());
        let [doc, fast, slow] = times;
        let apart = doc + Duration::from_millis(100) <= fast
            && fast < slow
            && doc + Duration::from_millis(450) <= slow;
        tries += 1;
        if apart || tries == 5 {
            break (res, chunks, times);
        }
    };
    assert_eq!(res.header("cache-control"), "no-store");
    let body = res.text();
    // The document (both fallbacks, the boundary that resolved at once)
    // goes out before the boundaries; then the fast one, then the slow one.
    // (The promises take 150 and 600 ms from the render's start.)
    assert_eq!(at(&chunks, "id=\"fb-slow\""), at(&chunks, "id=\"fb-fast\""));
    assert!(doc + Duration::from_millis(100) <= fast, "{doc:?} {fast:?}");
    assert!(
        fast < slow && doc + Duration::from_millis(450) <= slow,
        "{fast:?} {slow:?}"
    );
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_streams_are_independent() {
    if !prerequisites() {
        return;
    }
    let srv = std::sync::Arc::new(Running::start(fixture()).await);
    let mut tasks = Vec::new();
    for _ in 0..12 {
        let srv = srv.clone();
        tasks.push(tokio::spawn(async move { chunks(&srv.url("/s/")).await }));
    }
    for t in tasks {
        let (res, c) = t.await.unwrap();
        let body = res.text();
        assert_eq!(body.matches("id=\"slow\"").count(), 1, "{body}");
        assert_eq!(body.matches("id=\"fast\"").count(), 1);
        assert!(at(&c, "id=\"f\"").unwrap() < at(&c, "id=\"slow\"").unwrap());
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
    let s = Running::start(fixture()).await;
    for engine in engines.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let script =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/streaming.mjs");
        let out = tokio::process::Command::new("node")
            .arg(&script)
            .arg(format!("http://{}/s/", s.addr))
            .arg(engine)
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
        // The fallback shows well before the slow content arrives.
        let (fb, slow) = (
            v["fallbackAt"].as_u64().unwrap(),
            v["slowAt"].as_u64().unwrap(),
        );
        assert!(fb + 100 < slow && slow >= 590, "{v}");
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
