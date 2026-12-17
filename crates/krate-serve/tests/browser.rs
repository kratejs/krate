//! The server in real browsers (`KRATE_BROWSER=chromium`, `firefox`,
//! `webkit`, or a comma-separated list): a streamed page shows its shell
//! and fallback before the slow runtime component, swaps it in, then
//! hydrates with the runtime components' markup kept; request-time
//! `<head>` content, SSR, ISR and the 404 page; no page errors.

mod common;

use common::*;

#[tokio::test(flavor = "multi_thread")]
async fn streaming_and_hydration_in_browsers() {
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
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/serve.mjs");
        let out = tokio::process::Command::new("node")
            .arg(&script)
            .arg(format!("http://{}", s.addr))
            .arg(engine)
            .arg(slow_ms().to_string())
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
        let slow = slow_ms() as u64;
        assert_eq!(v["fastEarly"], true, "{v}");
        assert_eq!(v["slowEarly"], false, "{v}");
        assert!(v["fallbackAt"].as_u64().unwrap() < slow, "{v}");
        assert!(v["slowAt"].as_u64().unwrap() >= slow, "{v}");
        assert_eq!(v["fallbackGone"], true, "{v}");
        assert_eq!(v["count"], "2", "{v}");
        assert_eq!(v["fastText"], v["fastAfter"], "{v}");
        assert_eq!(v["slowAfter"], "slow done", "{v}");
        assert_eq!(
            v["order"],
            serde_json::json!(["h1", "fast", "slow", "inc", "footer"]),
            "{v}"
        );
        assert_eq!(v["title"], "Post 42", "{v}");
        assert_eq!(v["description"], "About post 42", "{v}");
        assert_eq!(v["heading"], "Post 42", "{v}");
        assert_eq!(v["ssrHeader"], engine, "{v}");
        assert!(
            matches!(v["isrCache"].as_str(), Some("MISS" | "HIT" | "STALE")),
            "{v}"
        );
        assert_eq!(v["missingStatus"], 404, "{v}");
        assert_eq!(v["missingText"], "Nothing here", "{v}");
        assert_eq!(v["errors"], serde_json::json!([]), "{v}");
    }
    s.stop().await;
}
