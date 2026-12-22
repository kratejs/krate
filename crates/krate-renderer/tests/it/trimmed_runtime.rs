//! Runtime trimming: the pieces of @krate/runtime a page needs.
//!
//! `feature_sets_are_minimal` checks the computed sets for hand-picked
//! pages (it needs the runtime's dist, `pnpm --filter @krate/runtime
//! build`). `trimmed_pages_run_in_chromium` (KRATE_BROWSER=chromium) builds
//! the pages against only the selected prebuilt pieces and drives them.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use krate_ir::IrContext;
use krate_renderer::runtime::{Features, RuntimeManifest, prelude_imports};
use krate_renderer::{PageSource, render_page};
use serde_json::{Value, json};

fn repo() -> PathBuf {
    krate_diag::paths::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../.."))
        .expect("repo")
}

fn manifest() -> Option<RuntimeManifest> {
    let p = repo().join("packages/runtime/dist/krate-features.json");
    let text = std::fs::read_to_string(p).ok()?;
    Some(RuntimeManifest::parse(&text).expect("manifest"))
}

fn page(name: &str) -> PageSource {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/client")
        .join(format!("{name}.tsx"));
    PageSource {
        path: krate_diag::paths::native(&path)
            .to_string_lossy()
            .into_owned(),
        source: std::fs::read_to_string(&path).expect("page"),
    }
}

fn features(m: &RuntimeManifest, name: &str) -> Features {
    let r = render_page(&IrContext::default(), &page(name));
    r.usage.features(m)
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn feature_sets_are_minimal() {
    let Some(m) = manifest() else {
        eprintln!("skipped: runtime dist not built");
        return;
    };
    let cases: &[(&str, &[&str], bool)] = &[
        // State, derived values and regions: the core alone.
        ("counter", &[], false),
        ("cond", &[], false),
        ("context", &[], false),
        ("effects", &[], false),
        // Keyed lists.
        ("list", &["list"], false),
        // Class components and error boundaries.
        ("class", &["classes"], false),
        // Suspense, lazy and use().
        ("suspense", &["list"], true),
        // Form actions, useActionState, useOptimistic, useFormStatus.
        ("actions", &["actions"], false),
    ];
    for (name, want, suspense) in cases {
        let f = features(&m, name);
        assert!(
            f.missing.is_empty(),
            "{name}: names no piece exports: {:?}",
            f.missing
        );
        assert_eq!(f.features, set(want), "{name}: features");
        assert_eq!(f.suspense, *suspense, "{name}: suspense");
    }
}

#[test]
fn trimmed_pages_run_in_chromium() {
    if std::env::var("KRATE_BROWSER")
        .unwrap_or_default()
        .to_lowercase()
        != "chromium"
    {
        eprintln!("skipped: set KRATE_BROWSER=chromium");
        return;
    }
    let m = manifest().expect("runtime dist missing: run pnpm --filter @krate/runtime build");
    let work = match std::env::var("KRATE_RENDERER_WORK") {
        Ok(d) if !d.is_empty() => PathBuf::from(d).join("trimmed"),
        _ => PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-renderer-trimmed"),
    };
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).expect("work");
    let prelude = work.join("prelude.js");
    std::fs::write(&prelude, krate_renderer::client::PRELUDE).expect("prelude");

    // name, clicks, the root's text after them
    let cases: &[(&str, &[&str], &str)] = &[
        ("counter", &["button", "button"], ": 2 (4)"),
        ("list", &["li"], ""),
        ("class", &[], ""),
        ("cond", &["button:nth-of-type(1)"], "onaxzeroflipinc"),
    ];
    let ctx = IrContext::default();
    let mut pages = Vec::new();
    for (name, clicks, _) in cases {
        let src = page(name);
        let r = render_page(&ctx, &src);
        let f = r.usage.features(&m);
        let mut pieces = vec![m.core.file.clone()];
        for feat in &f.features {
            pieces.push(m.features[feat].file.clone());
        }
        if f.suspense {
            pieces.push(m.suspense.file.clone());
        }
        let dir = work.join(name);
        std::fs::create_dir_all(&dir).expect("dir");
        let module = dir.join("page.js");
        std::fs::write(&module, &r.module.code).expect("module");
        let entry = dir.join("entry.js");
        std::fs::write(&entry, &r.entry.code).expect("entry");
        let globals: BTreeSet<String> = r
            .usage
            .names
            .iter()
            .cloned()
            .chain(prelude_imports())
            .collect();
        pages.push(json!({
            "name": name,
            "out": work.join("www").join(name),
            "entry": entry,
            "modules": { src.path.clone(): module },
            "html": r.html,
            "pieces": pieces,
            "globals": globals,
            "clicks": clicks,
        }));
    }
    let plan = work.join("plan.json");
    let result = work.join("result.json");
    std::fs::write(
        &plan,
        serde_json::to_string(&json!({
            "repo": repo(),
            "dist": repo().join("packages/runtime/dist"),
            "prelude": prelude,
            "root": work.join("www"),
            "pages": pages,
            "result": result,
        }))
        .expect("json"),
    )
    .expect("plan");
    let status = std::process::Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/trimmed.mjs"))
        .arg(&plan)
        .status()
        .expect("node");
    assert!(status.success(), "trimmed.mjs failed");
    let out: Value =
        serde_json::from_str(&std::fs::read_to_string(&result).expect("result")).expect("json");
    for (name, _, want) in cases {
        let r = &out[*name];
        assert_eq!(r["errors"], json!([]), "{name}: page errors");
        assert_eq!(r["text"].as_str().expect("text"), *want, "{name}: text");
    }
}
