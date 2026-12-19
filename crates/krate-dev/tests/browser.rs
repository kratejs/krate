//! The dev server in real browsers (`KRATE_BROWSER=chromium`, `firefox`,
//! `webkit`, or a comma-separated list): a tab whose dev client loads only
//! after the page was edited catches up with one reload; with a tab open,
//! the last of many saves shows; a broken save shows the overlay in place
//! and the fix reloads; stylesheet and text edits show without a reload.

mod common;

use common::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reload_in_browsers() {
    let Ok(engines) = std::env::var("KRATE_BROWSER") else {
        eprintln!("skipped: set KRATE_BROWSER=chromium (or firefox, webkit, or a list)");
        return;
    };
    if !prerequisites() {
        return;
    }
    for engine in engines.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let dir = project(&[(
            "src/pages/index.tsx",
            "export default function Page() { return <main><h1>before</h1></main>; }\n",
        )]);
        let dev = Dev::start(dir.path(), false).await;
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/dev.mjs");
        let out = tokio::process::Command::new("node")
            .arg(&script)
            .arg(format!("http://{}", dev.addr))
            .arg(engine)
            .arg(&dev.root)
            .output()
            .await
            .expect("node");
        let stdout = String::from_utf8_lossy(&out.stdout);
        if stdout.contains("Executable doesn't exist")
            || String::from_utf8_lossy(&out.stderr).contains("Executable doesn't exist")
        {
            if std::env::var("KRATE_REQUIRE_E2E").is_ok_and(|v| v == "1") {
                panic!("{engine} is not installed");
            }
            eprintln!("skipped: {engine} is not installed");
            dev.stop().await;
            continue;
        }
        assert!(
            out.status.success(),
            "{engine}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_str(stdout.trim())
            .unwrap_or_else(|e| panic!("{engine}: {e}: {stdout}"));
        eprintln!("{engine}: {v}");
        assert!(v.get("failure").is_none(), "{engine}: {v}");
        assert!(
            v["serverTiming"]
                .as_str()
                .unwrap()
                .contains("krate-revision"),
            "{v}"
        );
        assert_eq!(v["held"], true, "{v}");
        assert_eq!(v["connections"], 2, "one catch-up navigation: {v}");
        assert!(v["freshMs"].as_u64().is_some(), "{v}");
        assert_eq!(v["overlayShown"], true, "{v}");
        assert_eq!(
            v["stillOldHeading"], true,
            "a broken save does not reload: {v}"
        );
        assert_eq!(v["recovered"], true, "{v}");
        assert_eq!(v["cssColor"], "rgb(0, 0, 255)", "{v}");
        assert_eq!(
            v["cssKeptPage"], true,
            "a stylesheet edit does not reload: {v}"
        );
        assert_eq!(v["textKeptPage"], true, "a text edit does not reload: {v}");
        assert_eq!(v["errors"], serde_json::json!([]), "{v}");
        dev.stop().await;
    }
}

/// The component inspector under the krate-rs dev server (Go's
/// renderer/devmarks.go protocol): the page carries data-kd markers and
/// the component table, hydrates with them, and Alt+I outlines the
/// instances. Chromium only.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn component_inspector_in_chromium() {
    if !std::env::var("KRATE_BROWSER").is_ok_and(|v| v.split(',').any(|e| e.trim() == "chromium")) {
        eprintln!("skipped: set KRATE_BROWSER=chromium");
        return;
    }
    if !prerequisites() {
        return;
    }
    let dir = project(&[
        (
            "src/components/Card.tsx",
            "export function Card({ title, children }: { title: string; children: any }) {\n  return <section class=\"card\"><h2>{title}</h2>{children}</section>;\n}\n",
        ),
        (
            "src/pages/index.tsx",
            "import { useState } from \"react\";\nimport { Card } from \"../components/Card\";\nfunction Counter() {\n  const [n, setN] = useState(0);\n  return <p><span id=\"n\">{n}</span><button id=\"inc\" onClick={() => setN(n + 1)}>+</button></p>;\n}\nexport default function Page() {\n  return <main><Card title=\"A\"><Counter /></Card></main>;\n}\n",
        ),
    ]);
    let dev = Dev::start(dir.path(), false).await;
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/inspector.mjs");
    let out = tokio::process::Command::new("node")
        .arg(&script)
        .arg(format!("http://{}", dev.addr))
        .arg("chromium")
        .output()
        .await
        .expect("node");
    dev.stop().await;
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    assert!(v.get("failure").is_none(), "{v}");
    assert_eq!(v["errors"], serde_json::json!([]), "{v}");
    assert_eq!(v["count"], "1", "the page hydrates with the markers: {v}");
    let names: Vec<&str> = v["table"]
        .as_array()
        .unwrap_or_else(|| panic!("no component table: {v}"))
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Page", "Card", "Counter"], "{v}");
    assert_eq!(v["table"][1]["file"], "src/components/Card.tsx", "{v}");
    assert_eq!(v["table"][1]["line"], 1, "{v}");
    assert_eq!(v["table"][2]["parent"], 1, "{v}");
    assert_eq!(
        v["marked"],
        serde_json::json!([["main", "0"], ["section", "1"], ["p", "2"]]),
        "{v}"
    );
    let outlines = v["outlines"].as_array().unwrap();
    assert!(!outlines.is_empty(), "Alt+I draws no outline: {v}");
}
