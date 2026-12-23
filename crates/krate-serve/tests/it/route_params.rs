//! The params of dynamic routes: useParams(), the `params` prop of pages
//! and layouts and the other router hooks, in the HTML the server sends and
//! in the hydrated page (`KRATE_BROWSER=chromium`, `firefox`, `webkit`, or a
//! comma-separated list).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Value, json};

use crate::common::*;

/// A page of `[id]` that throws when it hydrates without its params.
const PAGE: &str = r#"import { useState } from 'react';
import { useParams, usePathname, useSearchParams } from '@krate/runtime';
import Links from 'LINKS';
const names = { x: 'Ex', y: 'Why' };
EXPORTS
export default function Page({ params }) {
  const all = useParams();
  const path = usePathname();
  const query = useSearchParams();
  const [n, setN] = useState(0);
  const text = Object.values(all).flat()[0]?.toUpperCase();
  return <main><button onClick={() => setN(n + 1)}>{n}</button><b id="p">{JSON.stringify(params)}</b><b id="u">{JSON.stringify(all)}</b><i id="t">{text}</i><i id="path">{path}</i><i id="q">{query.get('q')}</i><Links /></main>;
}
"#;

fn page(depth: usize, exports: &str) -> String {
    PAGE.replace("LINKS", &format!("{}links", "../".repeat(depth)))
        .replace("EXPORTS", exports)
}

fn sources(name: &str, base: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    let w = |rel: &str, text: &str| write(&root, rel, text);
    w(
        "package.json",
        r#"{"name":"params","private":true,"type":"module"}"#,
    );
    w(
        "src/links.tsx",
        "import { Link } from '@krate/runtime';\nexport default function Links() { return <nav><Link id=\"home\" href=\"/\">h</Link><Link id=\"y\" href=\"/one/y\">y</Link><Link id=\"docs\" href=\"/docs/a/b\">d</Link><Link id=\"r\" href=\"/req/x?q=2\">r</Link></nav>; }\n",
    );
    w("src/pages/index.tsx", &page(1, ""));
    w(
        "src/pages/one/[id].tsx",
        &page(
            2,
            "export const generateStaticParams = () => [{ id: 'x' }, { id: 'y' }, { id: 'caf\u{e9} 50%' }];\nexport const dynamicParams = true;\nexport async function generateMetadata({ params }) { return { title: params.id + ' ' + (await params).id }; }",
        ),
    );
    w(
        "src/pages/docs/[...slug].tsx",
        &page(
            2,
            "export const generateStaticParams = () => [{ slug: ['a', 'b'] }];",
        ),
    );
    w(
        "src/pages/opt/[[...slug]].tsx",
        &page(
            2,
            "export const generateStaticParams = () => [{}, { slug: ['a', 'b'] }];",
        ),
    );
    w("src/pages/any/[...rest].tsx", &page(2, ""));
    w(
        "src/pages/req/[id].tsx",
        &page(2, "export const dynamic = 'force-dynamic';"),
    );
    w(
        "src/pages/(shop)/[locale]/items/[id]/index.tsx",
        &page(
            5,
            "export const generateStaticParams = () => [{ locale: 'de', id: 'x' }];",
        ),
    );
    w(
        "src/pages/(shop)/[locale]/_layout.tsx",
        "import { useParams } from '@krate/runtime';\nexport default function Outer({ children, params }) { const all = useParams(); return <section><em id=\"outer\">{params.locale} {all.locale}</em>{children}</section>; }\n",
    );
    w(
        "src/pages/(shop)/[locale]/items/_layout.tsx",
        "export default function Inner({ children, params: { id } }) { return <div><em id=\"inner\">{id}</em>{children}</div>; }\n",
    );
    // A Preact island under a synchronous, an async and a per-request page.
    w(
        "src/island.tsx",
        "\"use client\";\nimport { useState } from 'react';\nimport { useParams, usePathname } from '@krate/runtime';\nexport default function Island({ name }: any) { const all = useParams(); const path = usePathname(); const [n, setN] = useState(0); return <div><button onClick={() => setN(n + 1)}>{n}</button><b id=\"i\">{JSON.stringify(all)}</b><i id=\"ip\">{path}</i><i id=\"in\">{name}</i></div>; }\n",
    );
    for (dir, exports, head, body) in [
        (
            "sync",
            "export const generateStaticParams = () => [{ id: 'x' }];\nexport const dynamicParams = true;",
            "function",
            "const { id } = params;",
        ),
        (
            "async",
            "export const generateStaticParams = () => [{ id: 'x' }];",
            "async function",
            "const { id } = await params;",
        ),
        (
            "live",
            "export const dynamic = 'force-dynamic';",
            "async function",
            "const { id } = await params;",
        ),
    ] {
        w(
            &format!("src/pages/{dir}/[id].tsx"),
            &format!(
                "import Island from '../../island';\n{exports}\nexport default {head} Page({{ params }}) {{ {body} return <main><b id=\"p\">{{id}}</b><Island /><a id=\"next\" href=\"{base}/{dir}/y\">y</a></main>; }}\n"
            ),
        );
    }
    // Templates: one that only writes its param, and one that looks it up.
    w(
        "src/pages/plain/[id].tsx",
        "import { useState } from 'react';\nexport default function Page({ params }) { const [n, setN] = useState(0); return <main><button onClick={() => setN(n + 1)}>{n}</button><b id=\"p\">{params.id}</b></main>; }\n",
    );
    w(
        "src/pages/look/[id].tsx",
        "import { useState } from 'react';\nconst items = [{ id: 'x', name: 'Ex' }];\nexport default function Page({ params }) { const [n, setN] = useState(0); const one = items.find((i) => i.id === params.id); return <main><button onClick={() => setN(n + 1)}>{n}</button><b id=\"p\">{one ? one.name : 'no ' + params.id}</b></main>; }\n",
    );
    w(
        "src/pages/local/[id].tsx",
        "import { useState } from 'react';\nconst items = [{ id: 'x', name: 'Ex' }];\nexport default function Page({ params }) { const [n, setN] = useState(0); const seen = localStorage.getItem('none') ?? 'new'; const one = items.find((i) => i.id === params.id); return <main><button onClick={() => setN(n + 1)}>{n}</button><b id=\"p\">{one.name} {seen}</b></main>; }\n",
    );
    // A server page's fallback template: the island's props are JSON.
    w(
        "src/pages/fixed/[id].tsx",
        "// @server\nimport Island from '../../island';\nexport default function Page({ params }) { return <main><b id=\"p\">{params.id}</b><Island name={params.id} /></main>; }\n",
    );
    let runtime = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    krate_diag::paths::link_dir(repo().join("packages/runtime"), &runtime).unwrap();
    root
}

fn built(name: &str, base: &str) -> PathBuf {
    let root = sources(name, base);
    let mut cfg = config(&root);
    cfg.base_path = base.into();
    krate_build::Builder::for_project(&root, cfg)
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    root
}

/// The site at the root of its host, which tests only read.
fn site() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| built("krate-serve-params", ""))
}

/// The texts of a page of the test's PAGE.
fn shows(params: Value, all: Value, text: &str, path: &str) -> Value {
    json!({ "#p": params.to_string(), "#u": all.to_string(), "#t": text, "#path": path })
}

fn cases() -> Value {
    let x = || shows(json!({"id":"x"}), json!({"id":"x"}), "X", "/one/x");
    let y = || shows(json!({"id":"y"}), json!({"id":"y"}), "Y", "/one/y");
    let docs = || {
        shows(
            json!({"slug":"a/b"}),
            json!({"slug":["a","b"]}),
            "A",
            "/docs/a/b",
        )
    };
    let home = || json!({ "#u": "{}", "#t": "", "#path": "/" });
    let hostile = "\"'><script>\u{2028}&";
    let mut request = shows(json!({"id":"x"}), json!({"id":"x"}), "X", "/req/x");
    request["#q"] = "2".into();
    let mut nested = shows(
        json!({"locale":"de","id":"x"}),
        json!({"locale":"de","id":"x"}),
        "DE",
        "/de/items/x",
    );
    nested["#outer"] = "de de".into();
    nested["#inner"] = "x".into();
    json!([
        [["/local/x/", json!({"#p": "Ex new"})]],
        [["/plain/a%22%3C/", json!({"#p": "a\"<"})]],
        [["/look/x/", json!({"#p": "Ex"})]],
        [["/look/z/", json!({"#p": "no z"})]],
        [
            ["/one/x/", x()],
            ["#y", y()],
            ["#docs", docs()],
            ["#home", home()],
            ["#r", request],
            ["back", home()],
            ["back", docs()],
            ["back", y()],
            ["back", x()],
            ["forward", y()]
        ],
        [["/", home()], ["#y", y()]],
        [[
            "/one/caf%C3%A9%2050%25/",
            shows(
                json!({"id":"caf\u{e9} 50%"}),
                json!({"id":"caf\u{e9} 50%"}),
                "CAF\u{c9} 50%",
                "/one/caf%C3%A9%2050%25"
            )
        ]],
        [[
            "/one/other/",
            shows(
                json!({"id":"other"}),
                json!({"id":"other"}),
                "OTHER",
                "/one/other"
            )
        ]],
        [["/opt/", shows(json!({"slug":""}), json!({}), "", "/opt")]],
        [[
            "/opt/a/b/",
            shows(
                json!({"slug":"a/b"}),
                json!({"slug":["a","b"]}),
                "A",
                "/opt/a/b"
            )
        ]],
        [[
            "/any/%22'%3E%3Cscript%3E%E2%80%A8&/%3C/script%3E/",
            json!({ "#p": json!({ "rest": format!("{hostile}/</script>") }).to_string(), "#u": json!({ "rest": [hostile, "<", "script>"] }).to_string() })
        ]],
        [["/de/items/x/", nested]],
        [
            [
                "/sync/x/",
                json!({"#p":"x","#i":"{\"id\":\"x\"}","#ip":"/sync/x"})
            ],
            [
                "#next",
                json!({"#p":"y","#i":"{\"id\":\"y\"}","#ip":"/sync/y"})
            ],
            ["back", json!({"#p":"x","#i":"{\"id\":\"x\"}"})]
        ],
        [[
            "/async/x/",
            json!({"#p":"x","#i":"{\"id\":\"x\"}","#ip":"/async/x"})
        ]],
        [[
            "/fixed/a%22%3C/",
            json!({"#p":"a\"<","#i":"{\"id\":\"a\\\"<\"}","#ip":"/fixed/a%22%3C","#in":"a\"<"})
        ]],
        [
            [
                "/live/x/",
                json!({"#p":"x","#i":"{\"id\":\"x\"}","#ip":"/live/x"})
            ],
            [
                "#next",
                json!({"#p":"y","#i":"{\"id\":\"y\"}","#ip":"/live/y"})
            ],
            ["back", json!({"#p":"x","#i":"{\"id\":\"x\"}"})]
        ],
    ])
}

async fn in_browsers(base: &str) {
    let Ok(engines) = std::env::var("KRATE_BROWSER") else {
        eprintln!("skipped: set KRATE_BROWSER=chromium (or firefox, webkit, or a list)");
        return;
    };
    if !prerequisites() {
        return;
    }
    let root = match base {
        "" => site().to_path_buf(),
        _ => built("krate-serve-params-base", base),
    };
    let s = Running::start_with(&root, |c| c.base_path = base.into()).await;
    drive(s.addr, base, &engines, &cases()).await;
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn params_reach_the_live_page_in_dev() {
    let Ok(engines) = std::env::var("KRATE_BROWSER") else {
        eprintln!("skipped: set KRATE_BROWSER=chromium (or firefox, webkit, or a list)");
        return;
    };
    if !prerequisites() {
        return;
    }
    let root = krate_diag::paths::canonicalize(sources("krate-serve-params-dev", "")).unwrap();
    let mut cfg = config(&root);
    cfg.minify = false;
    let mut opts = krate_dev::DevOptions::new(root, cfg);
    opts.host = "127.0.0.1".into();
    opts.port = 0;
    opts.port_fixed = true;
    let (ready, started) = tokio::sync::oneshot::channel();
    opts.on_ready = Some(Box::new(move |started, _| {
        let _ = ready.send(started.addr);
    }));
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let dev = tokio::spawn(krate_dev::run(opts, async move {
        let _ = stopped.await;
    }));
    let addr = started.await.expect("the dev server started");
    drive(addr, "", &engines, &cases()).await;
    let _ = stop.send(());
    dev.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn params_reach_the_live_page() {
    in_browsers("").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn params_reach_the_live_page_under_a_base_path() {
    in_browsers("/shop").await;
}

/// The HTML has the params before any script runs, and none can leave the
/// text or attribute it is in. A static page knows nothing of routes.
#[tokio::test(flavor = "multi_thread")]
async fn params_are_in_the_html_and_escaped() {
    if !prerequisites() {
        return;
    }
    let s = Running::start_with(site(), |_| {}).await;
    let html = |path: &'static str| {
        let s = &s;
        async move { get(&format!("http://{}{path}", s.addr), &[]).await.text() }
    };
    for path in ["/live/x/", "/async/x/", "/sync/x/", "/req/x/"] {
        let h = html(path).await;
        assert!(h.contains("{&quot;id&quot;:&quot;x&quot;}"), "{path}: {h}");
    }
    // A page that looks its param up has the right text before any script.
    let h = html("/look/x/").await;
    assert!(h.contains(">Ex<"), "{h}");
    let h = html("/look/a%3Cb/").await;
    assert!(h.contains(">no a&lt;b<"), "{h}");
    let h = html("/one/other/").await;
    assert!(h.contains(">OTHER<"), "{h}");
    // One that writes it is a file, filled in.
    let h = html("/plain/a%22%3C/").await;
    assert!(
        h.contains(">a&quot;&lt;<") && !h.contains("krate-varies"),
        "{h}"
    );
    // One that needs the browser to render stays a file too.
    let h = html("/local/x/").await;
    assert!(!h.contains("krate-varies"), "{h}");
    let h = html("/docs/a/b/").await;
    assert!(
        h.contains("{&quot;slug&quot;:[&quot;a&quot;,&quot;b&quot;]}"),
        "{h}"
    );
    for path in [
        "/any/%22'%3E%3Cscript%3Eevil()%E2%80%A8/%3C/script%3E/",
        "/plain/%22'%3E%3Cscript%3Eevil()%E2%80%A8/",
        "/req/%22'%3E%3Cscript%3Eevil()%E2%80%A8/",
        "/live/%22'%3E%3Cscript%3Eevil()%E2%80%A8/",
    ] {
        let h = html(path).await;
        assert!(h.contains("evil()"), "{path}: {h}");
        assert!(
            path.starts_with("/live")
                || path.starts_with("/plain")
                || h.contains(
                    "/%22'%3E%3Cscript%3Eevil()%E2%80%A8"
                        .replace('\'', "&#39;")
                        .as_str()
                ),
            "{path}: {h}"
        );
        assert!(
            !h.contains("<script>evil") && !h.contains("\"'>"),
            "{path}: {h}"
        );
        assert!(
            !h.contains("__KRATE_PARAM_rest__") && !h.contains("__KRATE_PARAM_id__"),
            "{path}: {h}"
        );
    }
    s.stop().await;
    for f in std::fs::read_dir(site().join("dist/assets")).unwrap() {
        let f = f.unwrap();
        if f.file_name().to_string_lossy().starts_with("index-")
            && f.path().extension().is_some_and(|e| e == "js")
        {
            assert!(
                !std::fs::read_to_string(f.path())
                    .unwrap()
                    .contains("__KRATE_ROUTE__=\"")
            );
        }
    }
}

#[test]
fn a_template_escapes_a_param_for_its_place() {
    let fill = |html: &str, params: &[(&str, &str)]| {
        let params: Vec<(String, String)> = params
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        krate_diag::params::fill(html, &params)
    };
    assert_eq!(
        fill(
            "<b>__KRATE_PARAM_id__</b><i c=\"{&quot;a&quot;:&quot;__KRATE_PARAMJSON_id__&quot;}\"></i><a href=\"/v/__KRATE_PARAMURL_id__\">",
            &[("id", "a\"\\<\u{e9}/b")]
        ),
        "<b>a&quot;\\&lt;\u{e9}/b</b><i c=\"{&quot;a&quot;:&quot;a\\&quot;\\\\&lt;\u{e9}/b&quot;}\"></i><a href=\"/v/a%22%5C%3C%C3%A9/b\">"
    );
    // A value is never filled itself, and other names stay.
    assert_eq!(
        fill(
            "__KRATE_PARAM_a__ __KRATE_PARAM_b__ __KRATE_PARAM_c__ __KRATE_PARAMX",
            &[("a", "__KRATE_PARAM_b__"), ("b", "1")]
        ),
        "__KRATE_PARAM_b__ 1 __KRATE_PARAM_c__ __KRATE_PARAMX"
    );
}

/// `generateMetadata` for a URL the build did not list: one that only writes
/// its params is in the file, any other runs per request.
#[tokio::test(flavor = "multi_thread")]
async fn metadata_of_unlisted_params() {
    if !prerequisites() {
        return;
    }
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-params-meta");
    let _ = std::fs::remove_dir_all(&root);
    let page =
        "export default function P({ params }) { return <main><h1>{params.id}</h1></main>; }\n";
    let listed = "export const generateStaticParams = () => [{ id: 'x' }];\nexport const dynamicParams = true;\n";
    let look = format!(
        "import {{ posts }} from '../../posts';\n{listed}export async function generateMetadata({{ params }}) {{ const {{ id }} = await params; const p = posts.find((p) => p.id === id); return {{ title: p ? p.title : 'None' }}; }}\n{page}"
    );
    let plain = format!(
        "{listed}export async function generateMetadata({{ params }}, parent) {{ const {{ id }} = await params; return {{ title: `Post ${{id}}`, description: 'About ' + id, alternates: {{ canonical: '/plain/' + id }} }}; }}\n{page}"
    );
    for (rel, text) in [
        (
            "package.json",
            r#"{"name":"meta","private":true,"type":"module"}"#,
        ),
        (
            "src/posts.ts",
            "export const posts = [{ id: 'x', title: 'Ex' }, { id: 'new', title: 'New one' }];\n",
        ),
        ("src/pages/look/[id].tsx", look.as_str()),
        ("src/pages/plain/[id].tsx", plain.as_str()),
        (
            "src/pages/laid/_layout.tsx",
            "export function generateMetadata({ params }) { return { title: params.id.toUpperCase() }; }\nexport default function L({ children }) { return <div>{children}</div>; }\n",
        ),
        ("src/pages/laid/[id].tsx", page),
    ] {
        write(&root, rel, text);
    }
    let dst = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    krate_diag::paths::link_dir(repo().join("packages/runtime"), &dst).unwrap();
    krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    let s = Running::start(&root).await;
    for (path, want) in [
        ("/look/x/", "<title>Ex</title>"),
        ("/look/new/", "<title>New one</title>"),
        ("/look/zz/", "<title>None</title>"),
        ("/laid/ab/", "<title>AB</title>"),
        ("/plain/x/", "<title>Post x</title>"),
        (
            "/plain/caf%C3%A9%22%3C/",
            "<title>Post caf\u{e9}&quot;&lt;</title>",
        ),
        (
            "/plain/caf%C3%A9%22%3C/",
            "content=\"About caf\u{e9}&quot;&lt;\"",
        ),
        ("/plain/caf%C3%A9%22%3C/", "/plain/caf%C3%A9%22%3C"),
    ] {
        let h = get(&s.url(path), &[]).await.text();
        assert!(h.contains(want), "{path}: {want} is not in {h}");
        assert!(!h.contains("__KRATE_PARAM"), "{path}: {h}");
    }
    s.stop().await;
    let mode = |route: &str| {
        let m = std::fs::read_to_string(root.join("dist/.krate/manifest.json")).unwrap();
        let m: Value = serde_json::from_str(&m).unwrap();
        let t = m["templates"].as_array().unwrap().iter();
        let mut t = t.filter(|t| t["path"] == route);
        t.next().unwrap()["mode"].as_str().unwrap().to_owned()
    };
    assert_eq!(mode("/plain/[id]/"), "ssg");
    assert_eq!(mode("/look/[id]/"), "ssr");
    assert_eq!(mode("/laid/[id]/"), "ssr");

    // On a host that runs no code every route stays a file, with a warning.
    let mut builder = krate_build::Builder::for_project(&root, config(&root));
    builder.static_host = true;
    let report = builder.build(&Default::default()).unwrap();
    let named: Vec<&str> = report
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("a static host cannot render it"))
        .map(|d| d.message.split(' ').next().unwrap())
        .collect();
    assert_eq!(
        named,
        ["/laid/[id]/", "/look/[id]/"],
        "{:#?}",
        report.diagnostics
    );
    for r in ["/plain/[id]/", "/look/[id]/", "/laid/[id]/"] {
        assert_eq!(mode(r), "ssg");
    }
    let dist = root.join("dist");
    assert!(krate_build::deploy::server_features(&dist).is_empty());
    let cfg = krate_config::Config::default_for(&root);
    krate_build::deploy::emit("gh-pages", &cfg, &root, &dist, false).unwrap();
    assert!(dist.join("look/[id]/index.html").is_file());
}
