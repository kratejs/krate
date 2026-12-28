//! `error.tsx` in the browser: a component below it that throws while it
//! renders, in an effect or in an update is replaced by the page, in its
//! layouts, until `reset()` (Go's client error boundary).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::common::*;

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let dst = to.join(e.file_name());
        if e.path().is_dir() {
            copy(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), dst).unwrap();
        }
    }
}

fn site(name: &str, edit: impl FnOnce(&Path)) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/error-boundary");
    copy(&fixture, &root);
    let dst = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    krate_diag::paths::link_dir(repo().join("packages/runtime"), &dst).unwrap();
    edit(&root);
    let report = krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);
    root
}

fn with_errors() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| site("krate-serve-error-boundary", |_| {}))
}

/// The document of a page and the code it loads with it.
fn page(root: &Path, html: &str) -> (String, String) {
    let doc = std::fs::read_to_string(root.join("dist").join(html)).unwrap();
    let mut code = String::new();
    for part in doc
        .split('"')
        .filter(|p| p.starts_with("/assets/") && p.ends_with(".js"))
    {
        code.push_str(&std::fs::read_to_string(root.join("dist").join(&part[1..])).unwrap());
    }
    (doc, code)
}

#[test]
fn only_pages_that_can_fail_have_a_boundary() {
    if !prerequisites() {
        return;
    }
    let root = with_errors();
    let (doc, code) = page(root, "shop/index.html");
    // Inside the layout, around the page.
    let at = |s: &str| doc.find(s).unwrap_or_else(|| panic!("no {s}: {doc}"));
    assert!(
        at("<h1>Shop</h1><!--krate:error:0-->") < at("id=\"content\""),
        "{doc}"
    );
    assert!(
        at("<!--/krate:error--><p id=\"after\">") > at("id=\"content\""),
        "{doc}"
    );
    assert!(
        code.contains("krate:error") && code.contains("id:`error`"),
        "{code}"
    );
    let (doc, _) = page(root, "shop/inner/index.html");
    assert!(
        doc.contains("<!--krate:error:0--><!--krate:error:1-->"),
        "{doc}"
    );
    // A page above no error page, and the error page itself, have none.
    for html in ["index.html", "other/index.html", "shop/500.html"] {
        let (doc, code) = page(root, html);
        assert!(!doc.contains("krate:error"), "{html}: {doc}");
        assert!(!code.contains("krate:error"), "{html}");
    }
}

/// The bytes of pages the error page is not for do not depend on it.
#[test]
fn pages_without_one_are_as_before() {
    if !prerequisites() {
        return;
    }
    // Without state in the root layout: its pages would hydrate for that.
    let still = |root: &Path| {
        write(
            root,
            "src/pages/_layout.tsx",
            "export default function L({ children }: any) { return <div>{children}</div>; }\n",
        );
        std::fs::remove_dir_all(root.join("src/pages/app")).unwrap();
        std::fs::remove_dir_all(root.join("src/pages/shop/inner")).unwrap();
    };
    let with = site("krate-serve-error-boundary-with", still);
    let without = site("krate-serve-error-boundary-without", |root| {
        still(root);
        std::fs::remove_file(root.join("src/pages/shop/error.tsx")).unwrap();
    });
    let (doc, code) = page(&with, "shop/plain/index.html");
    assert_eq!(
        (doc.contains("<script type=\"module\""), code.as_str()),
        (false, ""),
        "{doc}"
    );
    assert_eq!(doc, page(&without, "shop/plain/index.html").0);
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_are_caught_in_browsers() {
    let Ok(engines) = std::env::var("KRATE_BROWSER") else {
        eprintln!("skipped: set KRATE_BROWSER=chromium (or firefox, webkit, or a list)");
        return;
    };
    if !prerequisites() {
        return;
    }
    let s = Running::start(with_errors()).await;
    for engine in engines.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/error_boundary.mjs");
        let out = tokio::process::Command::new("node")
            .arg(script)
            .arg(format!("http://{}", s.addr))
            .args([engine, "server"])
            .output()
            .await
            .expect("node");
        assert!(
            out.status.success(),
            "{engine}:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    s.stop().await;
}

/// A Preact or React island that fails says so (Go's KrateIslandBoundary).
/// Its own class boundary comes first; those of the page around it and
/// error.tsx do not see it. A prop the page fails to compute is the page's
/// error, as in React (Go computes it in the island).
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_island_says_so_in_browsers() {
    let Ok(engines) = std::env::var("KRATE_BROWSER") else {
        eprintln!("skipped: set KRATE_BROWSER=chromium (or firefox, webkit, or a list)");
        return;
    };
    if !prerequisites() {
        return;
    }
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-island-errors");
    let _ = std::fs::remove_dir_all(&root);
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    copy(&tests.join("fixtures/island-errors"), &root);
    for name in ["kit", "kit-react"] {
        copy(&root.join("kit"), &root.join("node_modules").join(name));
        write(
            &root,
            &format!("node_modules/{name}/package.json"),
            &format!(r#"{{"name":"{name}","version":"1.0.0","type":"module","main":"index.js"}}"#),
        );
    }
    let store = repo().join("node_modules/.pnpm/node_modules");
    for (name, target) in [
        ("@krate/runtime", repo().join("packages/runtime")),
        ("preact", store.join("preact")),
        ("react", store.join("react")),
        ("react-dom", store.join("react-dom")),
        ("scheduler", store.join("scheduler")),
    ] {
        let link = root.join("node_modules").join(name);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        krate_diag::paths::link_dir(krate_diag::paths::canonicalize(&target).unwrap(), link)
            .unwrap();
    }
    let mut cfg = config(&root);
    cfg.react.islands = vec!["kit-react".into()];
    let report = krate_build::Builder::for_project(&root, cfg)
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);
    let s = Running::start(&root).await;
    for engine in engines.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let out = tokio::process::Command::new("node")
            .arg(tests.join("browser/island_errors.mjs"))
            .arg(format!("http://{}", s.addr))
            .args([engine, "/", "/live/"])
            .output()
            .await
            .expect("node");
        assert!(
            out.status.success(),
            "{engine}:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    s.stop().await;
}
