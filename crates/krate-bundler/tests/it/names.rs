//! The names a native build asks for beside the chunks.

use krate_bundler::{BundleRequest, Bundler, EntryPoint, Platform, RolldownBundler};
use std::collections::BTreeSet;

/// A page with functions of a runtime, one of them used once.
fn request(dir: &std::path::Path) -> BundleRequest {
    let runtime = dir.join("node_modules/@krate/runtime/dist");
    std::fs::create_dir_all(&runtime).expect("a directory");
    let signal = "const pendingEffects = [];\n\
        // \u{e9}: a position after wide text\n\
        function once(x) { try { pendingEffects.push(x, '\u{e9}'); } finally { console.log(x); } }\n\
        export function createEffect(fn) { once(fn); once(1); return fn(); }\n\
        export function untrack(fn) { return createEffect(fn) + createEffect(() => 1); }\n";
    std::fs::write(runtime.join("signal.js"), signal).expect("written");
    let page = "import { createEffect, untrack } from './node_modules/@krate/runtime/dist/signal.js';\n\
        window.a = [createEffect(() => 2), untrack(() => 3), untrack];\n";
    std::fs::write(dir.join("page.js"), page).expect("written");
    let mut req = BundleRequest::new(Platform::Browser, dir.to_path_buf());
    req.minify = true;
    req.entries = vec![EntryPoint {
        name: "page".into(),
        module: dir.join("page.js").to_string_lossy().into_owned(),
    }];
    req
}

#[test]
fn chunks_are_the_same_and_have_names_beside_them() {
    let tmp = tempfile::tempdir().expect("a directory");
    let req = request(tmp.path());
    let before = RolldownBundler.bundle(&req).expect("bundles");
    let names = tmp.path().join("names");
    krate_bundler::names::write_to(names.clone());
    let after = RolldownBundler.bundle(&req).expect("bundles");
    assert_eq!(before.files.len(), after.files.len());
    for (a, b) in before.files.iter().zip(&after.files) {
        assert_eq!((&a.path, &a.contents), (&b.path, &b.contents));
    }
    let entry = after.entry("page").expect("the page");
    let file = entry.path.rsplit('/').next().unwrap_or_default();
    let text = std::fs::read_to_string(names.join(format!("{file}.names"))).expect("the names");
    let found: BTreeSet<&str> = text
        .lines()
        .filter(|l| l.starts_with("is "))
        .filter_map(|l| l.split(' ').nth(2))
        .collect();
    for want in ["signal#createEffect", "signal#pendingEffects", "signal#untrack"] {
        assert!(found.contains(want), "{want} in\n{text}");
    }
}
