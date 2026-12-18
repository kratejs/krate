//! User-agent documents (Go's legacyDocEnabled and the UA siblings): with
//! `compat: { mode: "hybrid", userAgent: true }` a page with CSS signals
//! is written three times, the hybrid `index.html` (both halves of the
//! stylesheet and the feature-gated shim), `index.modern.html` (the
//! `:has()` half, no shim) and `index.legacy.html` (the class half and
//! the shim), and the server sends each visitor its variant.

mod common;

use std::path::PathBuf;

use common::*;
use hyper::StatusCode;

const PAGE: &str = r#"import { createCSSToggle } from '@krate/runtime';
export default function Menu() {
  const [open, setOpen] = createCSSToggle(false);
  return <div><button onClick={() => setOpen(!open())}>menu</button><p showIf={open()}>items</p></div>;
}
"#;

fn stylesheets(html: &str, root: &std::path::Path) -> String {
    html.match_indices("href=\"/assets/styles-")
        .map(|(i, _)| {
            let s = &html[i + "href=\"/".len()..];
            let rel = &s[..s.find('"').unwrap()];
            std::fs::read_to_string(root.join("dist").join(rel)).unwrap()
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn hybrid_pages_get_modern_and_legacy_siblings() {
    if !prerequisites() {
        return;
    }
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-ua-docs");
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "package.json",
        r#"{"name":"ua","private":true,"type":"module"}"#,
    );
    write(&root, "src/pages/menu.tsx", PAGE);
    write(
        &root,
        "src/pages/plain.tsx",
        "export default function Plain() { return <p>plain</p>; }\n",
    );
    let dst = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(repo().join("packages/runtime"), &dst).unwrap();
    let mut cfg = config(&root);
    cfg.compat.mode = "hybrid".into();
    cfg.compat.user_agent = true;
    let report = krate_build::Builder::for_project(&root, cfg.clone())
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);
    assert!(
        !report
            .diagnostics
            .iter()
            .any(|d| d.message.contains("compat")),
        "{:?}",
        report.diagnostics
    );

    let dist = root.join("dist/menu");
    let hybrid = std::fs::read_to_string(dist.join("index.html")).unwrap();
    let modern = std::fs::read_to_string(dist.join("index.modern.html")).unwrap();
    let legacy = std::fs::read_to_string(dist.join("index.legacy.html")).unwrap();
    // A page without CSS signals has no siblings.
    assert!(!root.join("dist/plain/index.modern.html").exists());

    // The hybrid document: both halves, the gated shim, the no-JS reveal.
    let css = stylesheets(&hybrid, &root);
    // (Minified: the blocks' sentinel comments are gone.)
    assert!(
        css.contains("@supports selector(:has(*))")
            && css.contains("@supports not selector(:has(*))"),
        "{css}"
    );
    assert!(
        hybrid.contains("CSS.supports('selector(:has(*))')"),
        "{hybrid}"
    );
    assert!(hybrid.contains("__krateHasShim"), "{hybrid}");
    assert!(hybrid.contains("<noscript><style>"), "{hybrid}");
    // Modern: the :has() rules only, no shim.
    let css = stylesheets(&modern, &root);
    assert!(
        css.contains(":has(") && !css.contains("@supports") && !css.contains("-c-on"),
        "{css}"
    );
    assert!(!modern.contains("__krateHasShim"), "{modern}");
    // Legacy: the class rules and the unconditional shim.
    let css = stylesheets(&legacy, &root);
    assert!(
        !css.contains(":has(") && !css.contains("@supports") && css.contains("-c-on"),
        "{css}"
    );
    assert!(
        legacy.contains("__krateHasShim") && !legacy.contains("CSS.supports('selector"),
        "{legacy}"
    );

    let s = Running::start_with(&root, |c| {
        c.compat.mode = "hybrid".into();
        c.compat.user_agent = true;
    })
    .await;
    let chrome =
        "Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
    let old = "Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko) Chrome/100.0.0.0 Safari/537.36";
    let r = get(&s.url("/menu/"), &[("user-agent", chrome)]).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.text(), modern);
    assert!(r.header("vary").contains("User-Agent"), "{:?}", r.headers);
    let r = get(&s.url("/menu/"), &[("user-agent", old)]).await;
    assert_eq!(r.text(), legacy);
    s.stop().await;
}
