//! No-JavaScript check: for every browser differential fixture that uses
//! class components, `React.lazy` or `useId`, the server HTML this crate
//! writes must be the DOM React's server renderer produces.
//!
//! The React side is a committed golden (tests/fixtures/nojs.json, from
//! scripts/render-nojs.mjs: renderToStaticMarkup with packages/react-oracle).
//! Both sides are parsed as HTML fragments and normalized as krate-ir's
//! React differential normalizes them (comments and Krate attributes
//! dropped, attributes sorted, adjacent text merged), so hydration markers
//! do not count. Fixtures that expect a build diagnostic do not build and
//! are not checked. Fixtures that cannot match yet are listed with a reason
//! in tests/fixtures/nojs_divergences.json; the test fails on any unlisted
//! difference and on a listed fixture that now matches.

#[path = "../../krate-ir/tests/common/mod.rs"]
mod common;
mod features;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use krate_ir::{FsLoader, ModuleSet, compile_page_in};
use krate_renderer::html::{HtmlOptions, render_page};
use oxc_allocator::Allocator;

fn fixtures_dir() -> PathBuf {
    common::repo_root().join("packages/compiler/internal/build/testdata/reactbrowser")
}

/// The fixtures to check: (name, path).
fn selected() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for area in ["r18", "r19"] {
        let dir = fixtures_dir().join(area);
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .expect("fixture dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "tsx"))
            .collect();
        files.sort();
        for path in files {
            let src = std::fs::read_to_string(&path).expect("fixture");
            let spec: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(path.with_extension("steps.json")).expect("steps"),
            )
            .expect("steps json");
            if !features::uses_features(&src) || spec.get("expectBuildDiagnostic").is_some() {
                continue;
            }
            let stem = path.file_stem().expect("stem").to_string_lossy();
            out.push((format!("{area}/{stem}"), path));
        }
    }
    out
}

fn server_html(path: &Path) -> Result<String, String> {
    let ctx = common::context();
    let alloc = Allocator::default();
    let src = std::fs::read_to_string(path).expect("source");
    // The page with the modules it imports (the fixtures' ../lib helpers).
    let mut set = ModuleSet::new();
    let page = set
        .add_entry(&alloc, &path.to_string_lossy(), &src, &ctx.tiers)
        .map_err(|e| format!("{e:?}"))?;
    set.load_imports(&alloc, &ctx.tiers, &FsLoader::default());
    let ir = compile_page_in(&ctx, &alloc, &set, page, &[]).map_err(|e| e.to_string())?;
    Ok(render_page(&ir, HtmlOptions::default()))
}

#[test]
fn server_html_matches_react_without_javascript() {
    let golden_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/nojs.json");
    let golden: BTreeMap<String, Option<String>> =
        serde_json::from_str(&std::fs::read_to_string(&golden_path).expect("nojs.json"))
            .expect("json");
    let listed: BTreeMap<String, String> = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/nojs_divergences.json"),
        )
        .expect("nojs_divergences.json"),
    )
    .expect("json");
    let fixtures = selected();
    for name in listed.keys() {
        assert!(
            fixtures.iter().any(|(n, _)| n == name),
            "nojs_divergences.json lists unknown fixture {name}"
        );
    }
    assert_eq!(
        golden.keys().cloned().collect::<Vec<_>>(),
        fixtures.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
        "the golden is stale: rerun scripts/render-nojs.mjs"
    );
    let mut failures = Vec::new();
    let mut matched = 0;
    for (name, path) in &fixtures {
        // React's server render throws: nothing to compare.
        let Some(react) = &golden[name] else { continue };
        let krate = match server_html(path) {
            Ok(h) => h,
            Err(e) => {
                failures.push(format!("{name}: krate error: {e}"));
                continue;
            }
        };
        let (r, k) = (common::canonical(react), common::canonical(&krate));
        if r == k {
            matched += 1;
            if listed.contains_key(name) {
                failures.push(format!(
                    "{name} now matches React: remove it from nojs_divergences.json"
                ));
            }
        } else if !listed.contains_key(name) {
            failures.push(format!(
                "{name} differs from React's server HTML:\n{}  react raw: {react}\n  krate raw: {krate}\n",
                common::line_diff(&r, &k)
            ));
        }
    }
    println!(
        "no-JS check: {} fixtures, {matched} match React's server HTML, {} listed",
        fixtures.len(),
        listed.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
