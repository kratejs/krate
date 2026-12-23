//! Not-found and error pages: under an async layout they render for the
//! request (Next.js; Go sends the prerendered error page), the error page
//! gets the digest of the failure, and its `reset` loads the page again.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::common::*;
use hyper::StatusCode;

const RUNTIME: &str =
    "import { cookies, headers, notFound, redirect } from \"@krate/runtime/server\";\n";

fn site(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "package.json",
        r#"{"name":"status-pages","private":true,"type":"module"}"#,
    );
    for (file, text) in files {
        write(&root, file, &text.replace("RUNTIME", RUNTIME));
    }
    let dst = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    krate_diag::paths::link_dir(repo().join("packages/runtime"), &dst).unwrap();
    let report = krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);
    root
}

/// Fails until the browser has the `ok` cookie.
const FLAKY: &str = "RUNTIMEexport default async function P() { if (!(await cookies()).get('ok')) throw new Error('secret <boom>'); return <main id=\"fine\">fine</main>; }\n";

fn dynamic_site(name: &str) -> PathBuf {
    site(
        name,
        &[
            (
                "src/pages/_layout.tsx",
                "RUNTIMEexport default async function L({ children }: any) { const h = await headers(); if (h.get('x-fail')) throw new Error('layout boom'); if (h.get('x-anon')) redirect('/login/'); return <div><header id=\"who\">Hello {(await cookies()).get('user')?.value ?? 'nobody'}</header>{children}</div>; }\n",
            ),
            (
                "src/pages/index.tsx",
                "export default function P() { return <main>home</main>; }\n",
            ),
            ("src/pages/flaky.tsx", FLAKY),
            (
                "src/pages/gone.tsx",
                "RUNTIMEexport default async function P() { notFound(); }\n",
            ),
            (
                "src/pages/not-found.tsx",
                "export default function N() { return <main id=\"nf\">nothing here</main>; }\n",
            ),
            (
                "src/pages/error.tsx",
                "export default function E({ error, reset }: any) { return <main id=\"err\"><i id=\"m\">{error.message}</i><i id=\"d\">{error.digest}</i><button onClick={reset}>Try again</button></main>; }\n",
            ),
            ("src/pages/app/flaky.tsx", FLAKY),
            (
                "src/ui/retry.tsx",
                "\"use client\";\nexport function Retry({ error, retry }: any) { return <p><i id=\"d\">{error.digest}</i><button onClick={retry}>Try again</button></p>; }\n",
            ),
            (
                "src/pages/app/error.tsx",
                "import { Retry } from '../../ui/retry';\nexport default function E(props: any) { return <main id=\"app-err\"><Retry error={props.error} retry={props.retry} /></main>; }\n",
            ),
        ],
    )
}

fn dynamic() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| dynamic_site("krate-serve-status-dynamic"))
}

fn plain() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        site(
            "krate-serve-status-plain",
            &[
                ("src/pages/_layout.tsx", "export default function L({ children }: any) { return <div><header>Site</header>{children}</div>; }\n"),
                (
                    "src/pages/go.tsx",
                    "RUNTIMEexport default async function P() { redirect('/flaky/'); }\n",
                ),
                (
                    "src/pages/go-arrow.tsx",
                    "RUNTIMEconst P = async () => redirect('/flaky/');\nexport default P;\n",
                ),
                ("src/pages/flaky.tsx", FLAKY),
                ("src/pages/error.tsx", "'use client';\nimport { useEffect } from 'react';\nexport default function E({ error, reset }: any) { useEffect(() => { document.title = error.digest; }, [error]); return <main id=\"err\"><i id=\"m\">{error.message}</i><i id=\"d\">{error.digest}</i><button onClick={reset}>Try again</button></main>; }\n"),
            ],
        )
    })
}

/// The text of the element `<i id="{id}">`.
fn text_of<'a>(html: &'a str, id: &str) -> &'a str {
    let from = html
        .split_once(&format!("id=\"{id}\""))
        .unwrap_or_else(|| panic!("no #{id}: {html}"))
        .1;
    let from = &from[from.find('>').unwrap() + 1..];
    // Hydration markers around the text.
    from[..from.find("</").unwrap()]
        .split("-->")
        .find(|t| !t.starts_with("<!--"))
        .unwrap_or("")
        .split("<!--")
        .next()
        .unwrap()
}

fn is_digest(d: &str) -> bool {
    d.len() == 10 && d.bytes().all(|b| b.is_ascii_hexdigit())
}

#[tokio::test(flavor = "multi_thread")]
async fn status_pages_render_for_the_request_under_an_async_layout() {
    if !prerequisites() {
        return;
    }
    let s = Running::start(dynamic()).await;
    let ann = ("cookie", "user=ann");
    // A URL without a route, a file name typed in a browser, notFound().
    for (path, accept) in [
        ("/nope/", "*/*"),
        ("/a/b/c/", "*/*"),
        ("/old.html", "text/html"),
        ("/gone/", "*/*"),
    ] {
        let r = get(&s.url(path), &[ann, ("accept", accept)]).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(r.header("cache-control"), "no-store", "{path}");
        let html = r.text();
        assert!(
            html.contains("Hello ann") && html.contains("nothing here"),
            "{path}: {html}"
        );
    }
    // The error page, in the layout, without what went wrong.
    let r = get(&s.url("/flaky/"), &[ann]).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(r.header("x-krate-error"), "render");
    let html = r.text();
    assert!(
        html.contains("Hello ann") && !html.contains("secret"),
        "{html}"
    );
    assert_eq!(text_of(&html, "m"), "Internal Server Error");
    assert!(is_digest(text_of(&html, "d")), "{html}");
    let app = get(&s.url("/app/flaky/"), &[ann]).await.text();
    assert!(
        app.contains("Hello ann") && app.contains("app-err"),
        "{app}"
    );
    // The layout fails: the error page without it, for any URL.
    for path in ["/", "/nope/", "/flaky/"] {
        let r = get(&s.url(path), &[ann, ("x-fail", "1")]).await;
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{path}");
        let html = r.text();
        assert!(!html.contains("Hello"), "{path}: {html}");
        assert!(is_digest(text_of(&html, "d")), "{path}: {html}");
    }
    // A layout that sends the visitor to sign in does so everywhere.
    let r = get(&s.url("/nope/"), &[("x-anon", "1")]).await;
    assert_eq!(r.status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(r.header("location"), "/login/");
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prerendered_error_page_names_the_failure() {
    if !prerequisites() {
        return;
    }
    let s = Running::start(plain()).await;
    let r = get(&s.url("/flaky/"), &[]).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    let html = r.text();
    assert_eq!(text_of(&html, "m"), "Internal Server Error");
    let digest = text_of(&html, "d");
    assert!(is_digest(digest), "{html}");
    assert!(
        html.contains(&format!(
            "id=\"__krate_error\">{{\"digest\":\"{digest}\"}}</script>"
        )),
        "{html}"
    );
    s.stop().await;
}

/// The same pages from the portable server of `krate deploy`.
#[tokio::test(flavor = "multi_thread")]
async fn status_pages_of_a_node_deploy_render_for_the_request() {
    if !prerequisites() {
        return;
    }
    let root = dynamic_site("krate-serve-status-deploy");
    let out = root.join("dist");
    krate_build::deploy::emit("node", &config(&root), &root, &out, false).unwrap();
    let port = crate::deploy::free_port();
    let _child = crate::deploy::Child(
        std::process::Command::new("node")
            .arg(out.join(".krate/server/server.mjs"))
            .env("PORT", port.to_string())
            .env("HOST", "127.0.0.1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("node"),
    );
    for _ in 0..100 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            break;
        }
    }
    let url = |path: &str| format!("http://127.0.0.1:{port}{path}");
    let ann = ("cookie", "user=ann");
    for path in ["/nope/", "/gone/"] {
        let r = get(&url(path), &[ann]).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{path}");
        let html = r.text();
        assert!(
            html.contains("Hello ann") && html.contains("nothing here"),
            "{path}: {html}"
        );
    }
    let r = get(&url("/flaky/"), &[ann]).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    let html = r.text();
    assert!(
        html.contains("Hello ann") && html.contains("krate-island") && !html.contains("secret"),
        "{html}"
    );
    assert!(is_digest(text_of(&html, "d")), "{html}");
    // The layout fails: the error page without it, for any URL.
    for path in ["/", "/nope/", "/gone/"] {
        let r = get(&url(path), &[ann, ("x-fail", "1")]).await;
        assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR, "{path}");
        assert_eq!(r.header("x-krate-error"), "render", "{path}");
        assert_eq!(r.header("cache-control"), "no-store", "{path}");
        let html = r.text();
        assert!(
            !html.contains("Hello") && is_digest(text_of(&html, "d")),
            "{path}: {html}"
        );
    }
    // A layout that sends the visitor to sign in does so everywhere.
    let r = get(&url("/nope/"), &[("x-anon", "1")]).await;
    assert_eq!(r.status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(r.header("location"), "/login/");
    assert_eq!(r.header("cache-control"), "no-store");
}

/// A page that only redirects has no JSX to know it by.
#[tokio::test(flavor = "multi_thread")]
async fn an_async_page_that_only_redirects() {
    if !prerequisites() {
        return;
    }
    let s = Running::start(plain()).await;
    for path in ["/go/", "/go-arrow/"] {
        let r = get(&s.url(path), &[]).await;
        assert_eq!(r.status, StatusCode::TEMPORARY_REDIRECT, "{path}");
        assert_eq!(r.header("location"), "/flaky/", "{path}");
    }
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn try_again_loads_the_page_again_in_browsers() {
    let Ok(engines) = std::env::var("KRATE_BROWSER") else {
        eprintln!("skipped: set KRATE_BROWSER=chromium (or firefox, webkit, or a list)");
        return;
    };
    if !prerequisites() {
        return;
    }
    for (root, paths) in [
        (dynamic(), &["/flaky/", "/app/flaky/"][..]),
        (plain(), &["/flaky/"][..]),
    ] {
        let s = Running::start(root).await;
        for engine in engines.split(',').map(str::trim).filter(|e| !e.is_empty()) {
            let out = tokio::process::Command::new("node")
                .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/status_pages.mjs"))
                .arg(format!("http://{}", s.addr))
                .arg(engine)
                .args(paths)
                .output()
                .await
                .expect("node");
            assert!(
                out.status.success(),
                "{engine}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let v: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(v.len(), paths.len());
            for v in v {
                assert_eq!(v["status"], 500, "{v}");
                assert_eq!(v["digest"], v["sent"], "{v}");
                assert!(is_digest(v["digest"].as_str().unwrap()), "{v}");
                assert_eq!(v["after"], "fine", "{v}");
                assert_eq!(v["errors"], serde_json::json!([]), "{v}");
            }
        }
        s.stop().await;
    }
}
