//! State in the URL: a change of only the query or the hash leaves a page
//! the build rendered as it is, and a page rendered per request keeps the
//! focus while its new document is swapped in (`KRATE_BROWSER=chromium`,
//! `firefox`, `webkit`, or a comma-separated list).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::common::*;

const PAGE: &str = r#"import { useState } from 'react';
import { Link, useRouter, useSearchParams } from '@krate/runtime';
EXPORTS
export default function Page() {
  const router = useRouter();
  const query = useSearchParams();
  const [n, setN] = useState(0);
  return <main>
    <button id="count" onClick={() => setN(n + 1)}>{n}</button>
    <input id="q" aria-label="Search" defaultValue={query.get('q') ?? ''} onInput={(e) => router.replace('?q=' + e.currentTarget.value, { scroll: false })} />
    <p id="seen">{query.toString()}</p>
    <button id="push" onClick={() => router.push('?p=2')}>push</button>
    <Link id="link" href="/still?p=3">link</Link>
    <button id="hash" onClick={() => router.push('#end')}>hash</button>
    <div style={{ height: '3000px' }}>tall</div>
    <h2 id="end">end</h2>
    <div style={{ height: '2000px' }}>tall</div>
  </main>;
}
"#;

fn project(name: &str, middleware: bool) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    let w = |rel: &str, text: &str| write(&root, rel, text);
    w(
        "package.json",
        r#"{"name":"state","private":true,"type":"module"}"#,
    );
    w("src/pages/still.tsx", &PAGE.replace("EXPORTS", ""));
    w(
        "src/pages/live.tsx",
        &PAGE.replace("EXPORTS", "export const dynamic = 'force-dynamic';"),
    );
    w(
        "src/pages/index.tsx",
        "import { useState } from 'react';\nexport default function Home() { const [n, setN] = useState(0); return <main><button onClick={() => setN(n + 1)}>{n}</button><a id=\"to-list\" href=\"/list/\">list</a></main>; }\n",
    );
    w(
        "src/pages/list.tsx",
        "export const dynamic = 'force-dynamic';\nexport default async function List({ searchParams }) { const { page } = await searchParams; return <main><p id=\"server\">page {page ?? 1}</p><a id=\"next\" href=\"/list/?page=2\">next</a></main>; }\n",
    );
    if middleware {
        w(
            "src/middleware.ts",
            "export function middleware() { return new Response(null, { headers: { 'x-middleware-next': '1' } }); }\n",
        );
    }
    let runtime = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    krate_diag::paths::link_dir(repo().join("packages/runtime"), &runtime).unwrap();
    krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    root
}

async fn drive(name: &str, middleware: bool, check: impl Fn(&Value)) {
    let Ok(engines) = std::env::var("KRATE_BROWSER") else {
        eprintln!("skipped: set KRATE_BROWSER=chromium (or firefox, webkit, or a list)");
        return;
    };
    if !prerequisites() {
        return;
    }
    let root = project(name, middleware);
    let s = Running::start_with(&root, |_| {}).await;
    for engine in engines.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let out = tokio::process::Command::new("node")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/url_state.mjs"))
            .arg(format!("http://{}", s.addr))
            .arg(engine)
            .output()
            .await
            .expect("node");
        assert!(
            out.status.success(),
            "{engine}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: Value = serde_json::from_slice(&out.stdout).expect("result");
        let at = |v: &Value| json!([v["url"], v["seen"], v["count"], v["top"]]);
        // The page's state, its input and the caret outlive every step.
        let still = &v["still"];
        assert_eq!(
            at(&still["typed"]),
            json!(["?q=tema", "q=tema", "1", "top"]),
            "{engine}: {v}"
        );
        assert_eq!(still["typed"]["focused"], "q", "{engine}: {v}");
        assert_eq!(still["typed"]["caret"], 3, "{engine}: {v}");
        assert_eq!(still["kept"], json!([true, 0]), "{engine}: {v}");
        assert_eq!(
            at(&still["pushed"]),
            json!(["?p=2", "p=2", "1", "top"]),
            "{engine}: {v}"
        );
        assert_eq!(
            at(&still["linked"]),
            json!(["?p=3", "p=3", "1", "top"]),
            "{engine}: {v}"
        );
        assert_eq!(
            at(&still["hash"]),
            json!(["?p=3#end", "p=3", "1", "scrolled"]),
            "{engine}: {v}"
        );
        assert_eq!(
            at(&still["back"]),
            json!(["?p=2", "p=2", "1", "top"]),
            "{engine}: {v}"
        );
        assert_eq!(
            at(&still["first"]),
            json!(["?q=tema", "q=tema", "1", "top"]),
            "{engine}: {v}"
        );
        assert_eq!(
            at(&still["forward"]),
            json!(["?p=2", "p=2", "1", "top"]),
            "{engine}: {v}"
        );
        // Rendered per request: a new document, the focus where it was.
        let live = &v["live"];
        assert_eq!(live["typed"]["url"], "?q=tema", "{engine}: {v}");
        assert_eq!(live["typed"]["seen"], "q=tema", "{engine}: {v}");
        assert_eq!(live["typed"]["focused"], "q", "{engine}: {v}");
        assert_eq!(live["typed"]["caret"], 3, "{engine}: {v}");
        assert_eq!(live["kept"][1], 0, "{engine}: {v}");
        assert_eq!(live["requests"], 4, "{engine}: {v}");
        assert_eq!(v["plain"]["first"]["server"], "page 1", "{engine}: {v}");
        assert_eq!(v["plain"]["next"]["server"], "page 2", "{engine}: {v}");
        for part in ["still", "live", "plain"] {
            assert_eq!(v[part]["errors"], json!([]), "{engine}: {v}");
        }
        check(&v);
    }
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_query_leaves_a_static_page_in_place() {
    drive("krate-serve-url-state", false, |v| {
        assert_eq!(v["still"]["requests"], 0, "{v}");
    })
    .await;
}

/// Middleware may answer another query with another page, so the server is
/// asked; the page stays when it answers with the same one.
#[tokio::test(flavor = "multi_thread")]
async fn middleware_sees_a_new_query_of_a_static_page() {
    drive("krate-serve-url-state-mw", true, |v| {
        assert!(v["still"]["requests"].as_u64().unwrap() >= 6, "{v}");
    })
    .await;
}
