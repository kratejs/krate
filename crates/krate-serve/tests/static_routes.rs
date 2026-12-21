//! A synchronous server layout shares private data with static GET handlers.
//! Only the rows selected on the server may reach a hydratable component.

mod common;

use std::path::Path;

use common::*;
use hyper::StatusCode;
use krate_build::{BuildOptions, Builder};

fn project(root: &Path) {
    write(
        root,
        "package.json",
        r#"{"name":"static-get-tests","private":true}"#,
    );
    let runtime = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(repo().join("packages/runtime"), &runtime).unwrap();
    write(
        root,
        "src/data/rows.json",
        r#"[{"name":"Visible","public":true},{"name":"PRIVATE_SENTINEL","public":false}]"#,
    );
    write(
        root,
        "src/data/read.ts",
        r#"
        import 'server-only';
        import rows from './rows.json';
        export const names = rows.filter(r => r.public).map(r => r.name);
    "#,
    );
    write(root, "src/data/index.ts", "export * from './read';");
    write(
        root,
        "src/pages/_layout.tsx",
        r#"
        import {names} from '../data';
        export default function Layout({children}) {
          return <main><p>{names.join(', ')}</p>{children}</main>;
        }
    "#,
    );
    write(
        root,
        "src/pages/index.tsx",
        r#"
        import Counter from '../Counter';
        export default function Index() { return <Counter/>; }
    "#,
    );
    write(
        root,
        "src/Counter.tsx",
        r#"
        'use client';
        import { useState } from 'react';
        export default function Counter() {
          const [n, setN] = useState(0);
          return <button onClick={() => setN(n + 1)}>{n}</button>;
        }
    "#,
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn server_only_data_and_get_handlers_are_built_and_served() {
    if !prerequisites() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path();
    project(root);
    write(
        root,
        "src/pages/(public)/list.json/route.ts",
        r#"
        import {names} from '../../../data';
        export const dynamic = 'force-static';
        export function GET(request: Request) {
          return Response.json({names, path: new URL(request.url).pathname}, {
            headers: {'Access-Control-Allow-Origin': '*'}
          });
        }
    "#,
    );
    write(
        root,
        "src/pages/report.txt/route.ts",
        r#"
        import {names} from '../../data';
        export const dynamic = 'force-static';
        export async function GET() { return new Response(names.join('\n')+' ✓'); }
    "#,
    );
    write(
        root,
        "src/pages/request/route.ts",
        r#"
        // export const dynamic = 'force-static';
        throw new Error('must not evaluate a per-request handler');
        export const dynamic = 'force-dynamic';
        export function GET() { return Response.json({}); }
    "#,
    );
    write(
        root,
        "src/pages/[id]/data.bin/route.ts",
        r#"
        export const dynamic = 'force-static';
        export function generateStaticParams() { return [{ id: 'a' }]; }
        export async function GET(request, {params}) {
          return new Response(new Uint8Array([0, (await params).id.charCodeAt(0), 255]));
        }
    "#,
    );
    let cfg = config(root);
    let report = Builder::for_project(root, cfg.clone())
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:?}", f.diagnostics));
    assert_eq!(
        report.static_routes,
        ["/list.json", "/a/data.bin", "/report.txt"]
    );
    let out = root.join("dist");
    assert_eq!(std::fs::read(out.join("a/data.bin")).unwrap(), [0, 97, 255]);
    assert!(!out.join("request").exists());
    let html = std::fs::read_to_string(out.join("index.html")).unwrap();
    assert!(
        html.contains("<p>Visible</p>") && html.contains("<krate-island "),
        "{html}"
    );
    assert!(!html.contains("PRIVATE_SENTINEL"));
    for file in std::fs::read_dir(out.join("assets")).unwrap().flatten() {
        if file.path().extension().is_some_and(|ext| ext == "js") {
            let js = std::fs::read_to_string(file.path()).unwrap();
            assert!(
                !js.contains("PRIVATE_SENTINEL") && !js.contains("server-only"),
                "{file:?}"
            );
        }
    }
    let server = Running::start(root).await;
    let list = get(&server.url("/list.json"), &[]).await;
    assert_eq!(list.status, StatusCode::OK);
    assert_eq!(list.header("content-type"), "application/json");
    assert_eq!(list.header("access-control-allow-origin"), "*");
    let head = request(hyper::Method::HEAD, &server.url("/list.json"), &[], "").await;
    assert_eq!(head.header("access-control-allow-origin"), "*");
    assert!(head.body.is_empty());
    assert_eq!(list.text(), r#"{"names":["Visible"],"path":"/list.json"}"#);
    let text = get(&server.url("/report.txt"), &[]).await;
    assert_eq!(text.status, StatusCode::OK);
    assert_eq!(text.text(), "Visible ✓");
    assert_eq!(text.header("content-type"), "text/plain;charset=UTF-8");
    assert!(text.header("access-control-allow-origin").is_empty());
    server.stop().await;
    krate_build::deploy::emit("netlify", &cfg, root, &out, true).unwrap();
    let headers = std::fs::read_to_string(out.join("_headers")).unwrap();
    assert!(
        headers.contains("/list.json") && headers.contains("access-control-allow-origin: *"),
        "{headers}"
    );
}

#[test]
fn invalid_response_never_overwrites_a_public_file() {
    if !prerequisites() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path();
    project(root);
    write(root, "public/record.txt", "original");
    write(
        root,
        "src/pages/record.txt/route.ts",
        r#"
        export const dynamic = 'force-static';
        export function GET() { return new Response('replacement'); }
    "#,
    );
    let builder = Builder::for_project(root, config(root));
    let err = builder.build(&BuildOptions::default()).unwrap_err();
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.message.contains("conflicts with another build output")),
        "{err:?}"
    );
    assert!(!root.join("dist/record.txt").exists());
    std::fs::remove_file(root.join("public/record.txt")).unwrap();
    write(
        root,
        "src/pages/(group)/record.txt/route.ts",
        "export const dynamic = 'force-static'; export function GET() { return new Response('duplicate') }",
    );
    let err = builder.build(&BuildOptions::default()).unwrap_err();
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.message.contains("conflicts with another build output")),
        "{err:?}"
    );
    assert!(!root.join("dist/record.txt").exists());
    std::fs::remove_file(root.join("src/pages/(group)/record.txt/route.ts")).unwrap();
    write(
        root,
        "src/pages/record.txt/route.ts",
        r#"
        export const dynamic = 'force-static';
        export function GET() { return new Response('failure', {status: 503}); }
    "#,
    );
    let err = builder.build(&BuildOptions::default()).unwrap_err();
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.message.contains("200 Response")),
        "{err:?}"
    );
    assert!(!root.join("dist/record.txt").exists());
}

#[test]
fn layouts_supply_directory_params_for_index_pages_and_static_descendants() {
    use krate_build::dev::{DevSession, Resolution};

    if !prerequisites() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path();
    project(root);
    write(root, "content/en/index.md", "en");
    write(root, "content/fr/index.md", "fr");
    write(root, "content/excluded.txt", "not a directory");
    write(
        root,
        "jsconfig.json",
        r#"{"compilerOptions":{"baseUrl":".","paths":{"@content/*":["src/content/*"]}}}"#,
    );
    write(
        root,
        "src/content/list.ts",
        r#"
        import fs from 'node:fs';
        export function languages() {
          return fs.readdirSync('content', {withFileTypes:true})
            .filter(d => d.isDirectory()).map(d => d.name);
        }
    "#,
    );
    write(
        root,
        "src/pages/[lang]/_layout.tsx",
        r#"
        import {languages} from '@content/list';
        export const dynamicParams = false;
        export const metadata = {title: {default: 'Guide', template: '%s | Guide'}};
        export const generateStaticParams = () => languages().map(lang => ({lang}));
        export default function Layout({children}) { return <section>{children}</section>; }
    "#,
    );
    write(
        root,
        "src/pages/[lang]/index.tsx",
        r#"
        import {languages} from '@content/list';
        export async function generateMetadata({params}) {
          return {title: (await params).lang + ' of ' + languages().length};
        }
        export default async function Page({params}) { return <h1>{(await params).lang}</h1>; }
    "#,
    );
    write(
        root,
        "src/pages/[lang]/about.tsx",
        "export const metadata = {title: 'About'}; export default function Page(){return <h1>About</h1>}",
    );
    write(
        root,
        "src/pages/[lang]/[slug].tsx",
        r#"
        export const generateStaticParams = () => [{lang: 'en', slug: 'only'}];
        export default function Detail(){return <h1>Detail</h1>}
    "#,
    );
    let mut cfg = config(root);
    cfg.load_tsconfig_paths(root.to_str().unwrap(), &mut Vec::new());
    let builder = Builder::for_project(root, cfg);
    builder
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:?}", f.diagnostics));
    for lang in ["en", "fr"] {
        let index = std::fs::read_to_string(root.join(format!("dist/{lang}/index.html"))).unwrap();
        assert!(
            index.contains(&format!("<title>{lang} of 2</title>")),
            "{index}"
        );
        let about =
            std::fs::read_to_string(root.join(format!("dist/{lang}/about/index.html"))).unwrap();
        assert!(about.contains("<title>About | Guide</title>"), "{about}");
    }
    assert!(root.join("dist/en/only/index.html").is_file());
    assert!(!root.join("dist/excluded.txt").exists());
    assert!(!root.join("dist/[lang]").exists());
    let dev = DevSession::open(builder, root.join(".krate/dev-out")).unwrap();
    assert!(matches!(dev.resolve("/fr"), Resolution::Page(_)));
    assert!(matches!(dev.resolve("/it"), Resolution::NotFound));
    write(root, "content/it/index.md", "it");
    dev.forget(&[root.join("content/it/index.md")]);
    assert!(matches!(dev.resolve("/it"), Resolution::Page(_)));
    assert!(dev.all_targets().iter().any(|t| t.path == "/fr/about"));
}

#[tokio::test(flavor = "multi_thread")]
async fn exact_get_precedes_dynamic_ssr_and_honors_its_response_validators() {
    if !prerequisites() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path();
    project(root);
    write(
        root,
        "src/pages/about/[slug].tsx",
        r#"export const dynamic = 'force-dynamic';
        export default async function Topic() { return <h1>Other topic</h1> }"#,
    );
    write(
        root,
        "src/pages/about/feed/route.ts",
        r#"export const dynamic = 'force-static';
        export function GET() {
          return new Response('abcdef', {headers: {
            'content-type': 'application/x-example', 'x-rule': 'handler',
            etag: '"fixed"', 'last-modified': 'Sun, 06 Nov 1994 08:49:37 GMT'
          }});
        }"#,
    );
    Builder::for_project(root, config(root))
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:?}", f.diagnostics));
    let server = Running::start(root).await;
    let url = server.url("/about/feed");
    let feed = get(&url, &[]).await;
    assert_eq!(feed.text(), "abcdef");
    assert_eq!(feed.header("content-type"), "application/x-example");
    assert_eq!(feed.header("x-rule"), "about");
    assert_eq!(feed.header("etag"), r#""fixed""#);
    for validator in ["etag", "last-modified"] {
        let name = if validator == "etag" {
            "if-none-match"
        } else {
            "if-modified-since"
        };
        let res = get(&url, &[(name, feed.header(validator))]).await;
        assert_eq!(res.status, StatusCode::NOT_MODIFIED);
        assert!(res.body.is_empty());
        assert_eq!(res.header("etag"), feed.header("etag"));
    }
    let partial = get(
        &url,
        &[("range", "bytes=1-2"), ("if-range", feed.header("etag"))],
    )
    .await;
    assert_eq!(partial.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(partial.text(), "bc");
    assert_eq!(partial.header("content-range"), "bytes 1-2/6");
    assert!(
        get(&server.url("/about/other/"), &[])
            .await
            .text()
            .contains("Other topic")
    );
    server.stop().await;
}
