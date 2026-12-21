#![cfg(unix)]
use krate_build::{BuildOptions, Builder};
use std::path::Path;

fn write(root: &Path, path: &str, body: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn site() -> Option<tempfile::TempDir> {
    let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/runtime");
    if !runtime.join("dist/krate-features.json").exists() || !krate_bundler::node_eval::available()
    {
        assert_ne!(std::env::var("KRATE_REQUIRE_E2E").as_deref(), Ok("1"));
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("node_modules/@krate")).unwrap();
    std::os::unix::fs::symlink(runtime, root.join("node_modules/@krate/runtime")).unwrap();
    write(
        root,
        "tsconfig.json",
        r#"{"compilerOptions":{"baseUrl":".","paths":{"@lib/*":["lib/*"]}}}"#,
    );
    Some(dir)
}

fn builder(root: &Path) -> Builder {
    let mut cfg = krate_config::Config::default_for(root);
    cfg.load_tsconfig_paths(&root.to_string_lossy(), &mut vec![]);
    Builder::for_project(root, cfg)
}

#[test]
fn pinned_page_reads_project_env_with_layout_tags_css_and_client_mount() {
    let Some(dir) = site() else { return };
    let root = dir.path();
    write(root, ".env.local", "W4A_SERVER_VALUE=project-value\n");
    write(root, "css/site.css", "main { color: red }");
    write(
        root,
        "src/pages/_layout.tsx",
        r#"import 'css/site.css';
import { onMount } from '@krate/runtime';
export default function Layout({children}) {
    onMount(() => { document.title = "browser" });
    return <><Head><title>Title</title></Head><main>{children}</main></>;
}"#,
    );
    write(
        root,
        "src/pages/index.tsx",
        r#"export const dynamic = 'force-static';
export default async function Page() { return <p>{process.env.W4A_SERVER_VALUE}</p>; }"#,
    );
    let report = builder(root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|e| panic!("{:?}", e.diagnostics));
    assert_eq!(report.routes[0].mode, "ssg");
    let html = std::fs::read_to_string(root.join("dist/index.html")).unwrap();
    assert!(html.contains("project-value"), "{html}");
}

#[test]
fn unpinned_and_placeholder_pages_defer_data_and_allow_server_captures() {
    let Some(dir) = site() else { return };
    let root = dir.path();
    write(
        root,
        "src/button.tsx",
        r#"export function Button({id}) {
    async function save() { 'use server'; return id; }
    return <form action={save}/>;
}"#,
    );
    for name in ["index", "[id]"] {
        write(
            root,
            &format!("src/pages/{name}.tsx"),
            r#"import {Button} from '../button';
export default async function Page() {
    if (typeof window === 'undefined') throw Error('query at build time');
    return <Button id="one"/>;
}"#,
        );
    }
    let report = builder(root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|e| panic!("{:?}", e.diagnostics));
    assert_eq!(report.routes.len(), 2);
    assert!(
        report.routes.iter().all(|r| r.mode == "ssr"),
        "{:?}",
        report.routes
    );
    write(
        root,
        "src/pages/index.tsx",
        "import {Button} from '../button'; export default function Page(){return <Button id='static'/>}",
    );
    let failure = builder(root)
        .build(&BuildOptions::default())
        .err()
        .expect("unsealed static action");
    assert!(
        failure
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "KR7001"),
        "{:?}",
        failure.diagnostics
    );
}

#[test]
fn node_static_params_keep_ts_paths() {
    let Some(dir) = site() else { return };
    let root = dir.path();
    write(
        root,
        "lib/data.ts",
        "import { STATUS_CODES } from 'node:http'; export const slug = STATUS_CODES[200].toLowerCase();",
    );
    write(
        root,
        "src/pages/[slug].tsx",
        r#"import {slug} from '@lib/data';
export async function generateStaticParams() { return [{slug}]; }
export default function Page({params}) { return <p>{params.slug}</p>; }"#,
    );
    builder(root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|e| panic!("{:?}", e.diagnostics));
    assert!(root.join("dist/ok/index.html").exists());
}

#[test]
fn package_hooks_require_a_client_boundary() {
    let Some(dir) = site() else { return };
    let root = dir.path();
    let preact = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/node_modules/preact");
    std::os::unix::fs::symlink(preact, root.join("node_modules/preact")).unwrap();
    write(
        root,
        "node_modules/swr/package.json",
        r#"{"name":"swr","main":"index.js","peerDependencies":{"react":"*"}}"#,
    );
    write(
        root,
        "node_modules/swr/index.js",
        "import {useState} from 'react'; export default function useSWR(){return useState(1)}",
    );
    write(
        root,
        "src/pages/_layout.tsx",
        "export default async function Layout({children}) { return <main>{children}</main>; }",
    );
    write(
        root,
        "node_modules/@krate/three/package.json",
        r#"{"name":"@krate/three","exports":{".":"./index.tsx","./island":"./island.tsx"}}"#,
    );
    write(
        root,
        "node_modules/@krate/three/index.tsx",
        "@renderer\nexport function Canvas(){ return <canvas/>; }",
    );
    write(
        root,
        "node_modules/@krate/three/island.tsx",
        "export function Canvas(){ return <canvas data-island-renderer='yes'/>; }",
    );
    let page = "import useSWR from 'swr'; import {preload} from 'react-dom'; import {Canvas} from '@krate/three'; export default function Page() { const [x] = useSWR(); preload('/asset.wasm', {as:'fetch'}); return <p>{x}<Canvas/></p>; }";
    write(root, "src/pages/index.tsx", page);
    let failure = builder(root)
        .build(&BuildOptions::default())
        .err()
        .expect("unbound hook");
    assert!(
        failure
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "KR8011"),
        "{:?}",
        failure.diagnostics
    );
    write(
        root,
        "src/pages/index.tsx",
        &format!("'use client';\n{page}"),
    );
    builder(root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|e| panic!("{:?}", e.diagnostics));
}

#[test]
fn preact_island_renders_motion_elements() {
    let Some(dir) = site() else { return };
    let root = dir.path();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::os::unix::fs::symlink(
        repo.join("examples/node_modules/preact"),
        root.join("node_modules/preact"),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        repo.join("packages/motion"),
        root.join("node_modules/@krate/motion"),
    )
    .unwrap();
    // A hook package with a React peer puts the client boundary on Preact.
    write(
        root,
        "node_modules/labels/package.json",
        r#"{"name":"labels","main":"index.js","peerDependencies":{"react":"*"}}"#,
    );
    write(
        root,
        "node_modules/labels/index.js",
        "import {useState} from 'react'; export function useLabel(){return useState('Settings')[0]}",
    );
    write(
        root,
        "src/panel.tsx",
        r#"'use client';
import { motion, useMotionValue, useTransform } from '@krate/motion';
export default function Panel() {
    const count = useMotionValue(2);
    const doubled = useTransform(count, value => value * 2);
    const unsubscribe = doubled.on('change', () => {});
    unsubscribe();
    return <motion.div initial={{ opacity: 0 }} animate={{ opacity: 1 }}>{doubled.get()}</motion.div>;
}"#,
    );
    write(
        root,
        "src/pages/index.tsx",
        r#"import Panel from '../panel';
export const dynamic = 'force-static';
export default async function Page() { return <main><Panel/></main>; }"#,
    );
    // A regular synchronous page has a separate Preact prerender bundle.
    // A nested module should resolve implicit tags in that bundle too.
    write(
        root,
        "src/avatar.tsx",
        r#"export default function Avatar(){return <Image src="/avatar.png" alt="Profile" />}"#,
    );
    write(
        root,
        "src/badge.tsx",
        r#"'use client';
import { useLabel } from 'labels';
import Avatar from './avatar';
export default function Badge(){const label = useLabel(); return <div>{label}<Avatar /></div>}"#,
    );
    write(
        root,
        "src/pages/badge.tsx",
        "import Badge from '../badge'; export default function Page(){return <Badge />}",
    );
    let report = builder(root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|e| panic!("{:?}", e.diagnostics));
    let badge = std::fs::read_to_string(root.join("dist/badge/index.html")).unwrap();
    assert!(
        badge.contains("Settings<img") && badge.contains(r#"alt="Profile""#),
        "{badge} {:?}",
        report.diagnostics
    );
    let html = std::fs::read_to_string(root.join("dist/index.html")).unwrap();
    assert!(html.contains(">4</div>"), "{html} {:?}", report.diagnostics);
}

#[test]
fn extracted_server_layout_binds_only_implicit_head() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "button.tsx",
        "export default function Button(){return <button/>}",
    );
    let layout = root.join("_layout.tsx");
    let tiers = krate_bundler::TierAnalyzer::new(krate_frontend::Resolver::new(), vec![]);
    for (binding, implicit) in [("", true), ("function Head(){return null}", false)] {
        let source = format!(
            "import Button from './button'; {binding} export default function Layout() {{ return <><Head/><Button/></>; }}"
        );
        let extracted = krate_bundler::islands::extract_with(
            &layout.to_string_lossy(),
            &source,
            &tiers,
            &|_, _| true,
        );
        assert_eq!(extracted.islands.len(), 1);
        assert_eq!(
            extracted
                .code
                .unwrap()
                .contains("import { Head } from \"@krate/runtime/server\""),
            implicit
        );
    }
}

#[test]
fn params_can_import_data_containing_implicit_links() {
    let Some(dir) = site() else { return };
    let root = dir.path();
    write(
        root,
        "lib/topics.tsx",
        r#"export const topics = [{ slug: 'intro', body: <Link href="/">Home</Link> }];"#,
    );
    write(
        root,
        "src/pages/[topic].tsx",
        r#"import { topics } from '@lib/topics';
export const generateStaticParams = () => topics.map(t => ({topic:t.slug}));
export default function Topic({params}) { return <p>{params.topic}</p>; }"#,
    );
    builder(root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|e| panic!("{:?}", e.diagnostics));
    assert!(root.join("dist/intro/index.html").exists());
}

#[test]
fn not_found_defers_only_the_missing_generated_route() {
    let Some(dir) = site() else { return };
    let root = dir.path();
    write(
        root,
        "src/pages/[page].tsx",
        r#"import { notFound } from '@krate/runtime/server';
export function generateStaticParams() { return [{page:'1'},{page:'2'}]; }
export default async function Page({params}) { if(params.page === '2') notFound(); return <p>first</p>; }"#,
    );
    let report = builder(root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|e| panic!("{:?}", e.diagnostics));
    for (route, mode) in [("/1/", "ssg"), ("/2/", "ssr")] {
        assert!(
            report
                .routes
                .iter()
                .any(|r| r.path == route && r.mode == mode),
            "{:?}",
            report.routes
        );
    }
}

#[test]
fn client_boundary_keeps_lazy_components_and_reexports_in_preact() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "node_modules/ui/package.json",
        r#"{"name":"ui","main":"index.js","peerDependencies":{"react":"*"}}"#,
    );
    write(
        root,
        "node_modules/ui/index.js",
        "import {useState} from 'react'; export const useThing = () => useState(1);",
    );
    write(
        root,
        "widget.tsx",
        "import { useThing } from 'ui'; export default function Widget(){ const [x]=useThing(); return <b>{x}</b>; }",
    );
    write(
        root,
        "lazy.tsx",
        "'use client'; import { lazy } from 'react'; export const Lazy = lazy(() => import('./widget'));",
    );
    write(
        root,
        "barrel.tsx",
        "'use client'; export { default as Widget } from './widget';",
    );
    write(
        root,
        "captcha.tsx",
        "'use client'; import { lazy } from 'react'; export const Captcha = lazy(() => import('ui')); export function useCaptcha(){return null}",
    );
    let tiers = krate_bundler::TierAnalyzer::new(krate_frontend::Resolver::new(), vec![]);
    let extracted = krate_bundler::islands::extract(
        &root.join("page.tsx").to_string_lossy(),
        "import { Lazy } from './lazy'; import { Widget } from './barrel'; export default function Page(){return <><Lazy/><Widget/></>}",
        &tiers,
    );
    let local_hook = krate_bundler::islands::extract(
        &root.join("form.tsx").to_string_lossy(),
        "import {useCaptcha} from './captcha'; export default function Form(){useCaptcha(); return <form/>}",
        &tiers,
    );
    assert!(
        local_hook.diagnostics.is_empty(),
        "{:?}",
        local_hook.diagnostics
    );
    assert_eq!(extracted.islands.len(), 2);
    assert!(
        extracted
            .islands
            .iter()
            .all(|i| i.tier == krate_bundler::Tier::Preact)
    );
}

#[test]
fn awaited_props_and_shared_tsx_keep_their_render_context() {
    let Some(dir) = site() else { return };
    let root = dir.path();
    let preact = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/node_modules/preact");
    std::os::unix::fs::symlink(preact, root.join("node_modules/preact")).unwrap();
    write(
        root,
        "node_modules/ui/package.json",
        r#"{"name":"ui","main":"index.js","peerDependencies":{"react":"*"}}"#,
    );
    write(
        root,
        "node_modules/ui/index.js",
        "import { createElement } from 'react'; export function Badge({value}){ return createElement('b',null,value); }",
    );
    write(
        root,
        "src/shared.tsx",
        "import {Badge} from 'ui'; export function Shared({value}:{value:string}) {return <Badge value={value}/>;}",
    );
    write(
        root,
        "src/client.tsx",
        "'use client'; import {Badge} from 'ui'; import {Shared} from './shared'; export default function Client({value}){return <><Shared value={value}/><Badge value={value}/></>;}",
    );
    write(
        root,
        "src/pages/index.tsx",
        "import Client from '../client'; import {Shared} from '../shared'; export default async function Page(){return <><Shared value='one'/><Client value={await Promise.resolve('two')}/></>;}",
    );
    builder(root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|e| panic!("{:?}", e.diagnostics));
}

#[test]
fn dynamic_metadata_loads_workspace_sources_only_on_request() {
    let Some(dir) = site() else { return };
    let root = dir.path();
    write(
        root,
        "src/pages/index.tsx",
        "export default function Page(){return <main/>}",
    );
    write(
        root,
        "src/middleware.ts",
        "export function middleware(){return new Response('fallback')}",
    );
    write(
        root,
        "node_modules/data/package.json",
        r#"{"name":"data","exports":"./index.ts"}"#,
    );
    write(
        root,
        "node_modules/data/index.ts",
        "import 'server-only'; export {host} from './host';",
    );
    write(
        root,
        "node_modules/data/host.ts",
        "export const host: string = 'https://example.test';",
    );
    write(
        root,
        "src/pages/robots.ts",
        r#"import {host} from 'data';
export const dynamic = 'force-dynamic';
export default function robots(){if(!process.env.W4A_REQUEST) throw Error('early'); return {host,rules:{userAgent:'*',allow:'/'}};}"#,
    );
    write(
        root,
        "src/pages/sitemap.ts",
        r#"export const dynamic = 'force-dynamic';
export default async function sitemap(){return [{url:'https://example.test/home'}]}"#,
    );
    builder(root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|e| panic!("{:?}", e.diagnostics));
    let out = std::process::Command::new("node").current_dir(root.join("dist")).env("W4A_REQUEST","yes")
        .args(["--input-type=module", "-e", r#"
import fs from 'node:fs';
const manifest = JSON.parse(fs.readFileSync('.krate/manifest.json'));
const {middleware} = await import('./'+manifest.middleware);
for (const [path, expected] of [['robots.txt','https://example.test'],['sitemap.xml','https://example.test/home'],['other','fallback']]) {
  const res = await middleware(new Request('https://localhost/'+path));
  const body = await res.text();
  if (!body.includes(expected)) throw Error(body);
}"#]).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn async_prerender_islands_receive_each_generated_path() {
    let Some(dir) = site() else { return };
    let root = dir.path();
    let preact = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/node_modules/preact");
    std::os::unix::fs::symlink(preact, root.join("node_modules/preact")).unwrap();
    write(
        root,
        "src/pages/docs/[slug].tsx",
        r#"import Nav from '../../Nav';
import Badge from '../../Badge';
export function generateStaticParams() { return [{slug:'one'}, {slug:'two'}]; }
export default async function Page() { return <main><Nav/><Badge/></main>; }"#,
    );
    write(
        root,
        "src/Nav.tsx",
        r#"'use client';
import {usePathname, useParams} from '@krate/runtime';
export default function Nav() { return <a href={usePathname()}>{useParams().slug}</a>; }"#,
    );
    write(
        root,
        "node_modules/ui/package.json",
        r#"{"name":"ui","main":"index.js","peerDependencies":{"react":"*"}}"#,
    );
    write(
        root,
        "node_modules/ui/index.js",
        "import {useState} from 'react'; export const useThing = () => useState(1);",
    );
    write(
        root,
        "src/Badge.tsx",
        r#"'use client';
import {useThing} from 'ui';
import {usePathname} from '@krate/runtime';
export default function Badge() { useThing(); return <b>{usePathname()}</b>; }"#,
    );
    builder(root)
        .build(&BuildOptions::default())
        .unwrap_or_else(|e| panic!("{:?}", e.diagnostics));
    for slug in ["one", "two"] {
        let html =
            std::fs::read_to_string(root.join(format!("dist/docs/{slug}/index.html"))).unwrap();
        assert!(html.contains(&format!("<b>/docs/{slug}</b>")), "{html}");
        assert!(
            html.contains(&format!(r#"href="/docs/{slug}">{slug}</a>"#)),
            "{html}"
        );
    }
}
