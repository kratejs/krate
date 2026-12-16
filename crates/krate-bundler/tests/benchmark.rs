//! The benchmark fixture (packages/benchmark/fixtures/krate) built with
//! the Rust pipeline: DOM-equivalent to React's render of the page (and to
//! the Go compiler's build of it with `KRATE_GO_BIN=<go krate binary>`),
//! hydrated in Chromium with `KRATE_BROWSER=chromium`, and no more gzipped
//! JavaScript than the Go build ships.
//!
//! The fixture is copied into the test's temp directory; nothing is
//! written under packages/.

mod common;
#[path = "../../krate-ir/tests/common/mod.rs"]
mod ircommon;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::*;

fn fixture() -> PathBuf {
    repo().join("packages/benchmark/fixtures/krate")
}

fn copy_fixture(name: &str) -> PathBuf {
    let root = project(name);
    for f in ["krate.config.ts", "package.json", "tsconfig.json"] {
        std::fs::copy(fixture().join(f), root.join(f)).unwrap();
    }
    copy_dir(&fixture().join("src"), &root.join("src"));
    // The runtime, as an installed project has it.
    link_package(&root, "@krate/runtime", &repo().join("packages/runtime"));
    root
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            copy_dir(&p, &to.join(e.file_name()));
        } else {
            std::fs::copy(&p, to.join(e.file_name())).unwrap();
        }
    }
}

fn gzip_len(bytes: &[u8]) -> usize {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    e.write_all(bytes).unwrap();
    e.finish().unwrap().len()
}

/// The page as React renders it (key-less list rows, one text node per
/// expression).
fn react_dom() -> Vec<String> {
    let mut html = String::from("<main><h1>Benchmark</h1><p>Count: 0</p><button>+</button><ul>");
    for i in 0..100 {
        html.push_str(&format!("<li>Item {i}</li>"));
    }
    html.push_str("</ul></main>");
    ircommon::canonical(&html)
}

/// The content of the root element of a Go-built page (unquoted
/// attributes, minified).
fn go_root(html: &str) -> &str {
    let start = html.find("<div id=root>").expect("go root") + "<div id=root>".len();
    let end = html
        .rfind("</div> <script")
        .or_else(|| html.rfind("</div>"))
        .unwrap();
    &html[start..end]
}

#[test]
fn benchmark_fixture_matches_react_and_go() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = copy_fixture("benchmark-rust");
    let cfg = {
        let mut c = config(&root);
        c.minify = true;
        c
    };
    let started = std::time::Instant::now();
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let rust_time = started.elapsed();
    let html = read(&cfg.out_dir, "index.html");
    let body = root_html(&html);
    let ours = ircommon::canonical(body);
    assert_eq!(
        ours,
        react_dom(),
        "{}",
        ircommon::line_diff(&react_dom(), &ours)
    );

    // Gzipped JavaScript the page loads up front.
    let page = &out.pages[0];
    assert!(page.islands.is_empty());
    let js: usize = page
        .scripts
        .iter()
        .map(|f| gzip_len(&std::fs::read(cfg.out_dir.join(f)).unwrap()))
        .sum();
    eprintln!("rust: {js} bytes of gzipped JS, built in {rust_time:?}");

    if let Ok(go) = std::env::var("KRATE_GO_BIN")
        && !go.is_empty()
    {
        let go_root_dir = copy_fixture("benchmark-go");
        let t = std::time::Instant::now();
        let run = Command::new(&go)
            .arg("build")
            .arg(".")
            .current_dir(&go_root_dir)
            .output()
            .expect("go krate");
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let go_time = t.elapsed();
        let go_html = std::fs::read_to_string(go_root_dir.join("dist/index.html")).unwrap();
        let theirs = ircommon::canonical(go_root(&go_html));
        assert_eq!(ours, theirs, "{}", ircommon::line_diff(&theirs, &ours));
        // Go's own report of the page's gzipped JavaScript (the scripts
        // and the chunks they load).
        let summary: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(go_root_dir.join(".krate/build-summary.json")).unwrap(),
        )
        .unwrap();
        let go_js = summary["routes"][0]["gzipJs"].as_u64().unwrap() as usize;
        eprintln!("go: {go_js} bytes of gzipped JS, built in {go_time:?}");
        assert!(js <= go_js, "rust ships {js} gzipped bytes, go {go_js}");
    }

    if let Ok(b) = std::env::var("KRATE_BROWSER")
        && !b.trim().is_empty()
    {
        let dir = root.join(".smoke");
        std::fs::create_dir_all(&dir).unwrap();
        let plan = serde_json::json!({
            "root": cfg.out_dir, "browser": b.trim(),
            "pages": [{ "path": "/", "steps": [
                { "text": "p", "is": "Count: 0" },
                { "click": "button" },
                { "text": "p", "is": "Count: 1" },
                { "click": "button" },
                { "text": "p", "is": "Count: 2" },
                { "count": "li", "is": 100 }
            ]}]
        });
        std::fs::write(dir.join("plan.json"), plan.to_string()).unwrap();
        let status = Command::new("node")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/smoke.mjs"))
            .arg(dir.join("plan.json"))
            .arg(dir.join("out.json"))
            .status()
            .expect("node");
        assert!(status.success());
        let r: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("out.json")).unwrap()).unwrap();
        for key in ["errors", "failures", "created", "removed", "attrs"] {
            assert!(
                r["/"][key].as_array().is_none_or(|a| a.is_empty()),
                "{key}: {}",
                r["/"][key]
            );
        }
    }
}
