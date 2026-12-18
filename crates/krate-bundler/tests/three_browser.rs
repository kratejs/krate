//! A @krate/three scene in a chunk of its own (Go's three-chunks fixture):
//! behind lazy() and behind import(), in Chromium (KRATE_BROWSER, or
//! Chromium under KRATE_REQUIRE_E2E=1).
//!
//! The engine is bundled like an npm dependency and uses the page's runtime
//! through the global object, swapping `globalThis.h` while it builds the
//! scene: the chunk must not lose its `@krate/three/engine` import, the
//! runtime must be on the global object, and the scene's onMount must run
//! once the canvas is in the document.

mod common;
#[path = "common/react.rs"]
mod react;

use common::*;

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        let dst = to.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &dst);
        } else {
            std::fs::copy(&p, &dst).unwrap();
        }
    }
}

#[test]
fn three_scene_in_lazy_and_dynamic_chunks() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let Some(browser) = react::browser() else {
        eprintln!("skipped: KRATE_BROWSER is not set");
        return;
    };
    let three = repo().join("packages/three");
    let lib = three.join("node_modules/three");
    if !lib.join("package.json").is_file() {
        assert!(
            std::env::var("KRATE_REQUIRE_E2E").as_deref() != Ok("1"),
            "three is not installed for packages/three (pnpm install)"
        );
        eprintln!("skipped: three is not installed");
        return;
    }
    let root = project("three-chunks");
    copy_dir(
        &repo().join("packages/compiler/internal/build/testdata/three-chunks/src"),
        &root.join("src"),
    );
    write(
        &root,
        "package.json",
        r#"{"name":"three-chunks-fixture","private":true,"type":"module"}"#,
    );
    link_package(&root, "@krate/runtime", &repo().join("packages/runtime"));
    link_package(&root, "@krate/three", &three);
    link_package(&root, "three", &lib);
    let mut cfg = config(&root);
    cfg.minify = true;
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    // The page does not load the engine: the chunk holding three.js is
    // neither its script nor preloaded.
    let html = read(&cfg.out_dir, "index.html");
    let assets = cfg.out_dir.join("assets");
    let mut engine_chunks = 0;
    for e in std::fs::read_dir(&assets).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".js")
            && std::fs::read_to_string(e.path()).is_ok_and(|t| t.contains("WebGLRenderer"))
        {
            engine_chunks += 1;
            assert!(!html.contains(&name), "the page loads {name}");
        }
    }
    assert!(engine_chunks > 0, "no chunk holds three.js");
    let out = std::process::Command::new("node")
        .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/three_chunks.mjs"))
        .arg(&cfg.out_dir)
        .arg(&browser)
        .output()
        .expect("node");
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
