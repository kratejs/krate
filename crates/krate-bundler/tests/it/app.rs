//! Building small apps: cross-module pages, layouts, CSS, determinism.

use crate::common::*;

#[test]
fn sibling_index_keeps_the_parent_template_on_a_nested_layout_title() {
    if !runtime_built() {
        return;
    }
    let root = project("layout-title-template");
    write(
        &root,
        "src/pages/_layout.tsx",
        "export const metadata = { title: { default: 'Home', template: '%s - Site' } }; export default function Root({children}) { return <main>{children}</main>; }",
    );
    write(
        &root,
        "src/pages/docs/_layout.tsx",
        "export const metadata = { title: 'Documentation' }; export default function Docs({children}) { return <section>{children}</section>; }",
    );
    write(
        &root,
        "src/pages/docs/index.tsx",
        "export default function Index() { return <p>Docs</p>; }",
    );
    write(
        &root,
        "src/pages/shop/_layout.tsx",
        "export const metadata = { title: { default: 'Shop', template: '%s - Shop' } }; export default function Shop({children}) { return <div>{children}</div>; }",
    );
    for name in ["index", "product"] {
        write(
            &root,
            &format!("src/pages/shop/{name}.tsx"),
            "export const metadata = { title: 'Sale' }; export default function Page() { return <p>Sale</p>; }",
        );
    }
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    for (path, title) in [
        ("docs/index.html", "Documentation - Site"),
        ("shop/index.html", "Sale - Site"),
        ("shop/product/index.html", "Sale - Shop"),
    ] {
        let html = read(&cfg.out_dir, path);
        assert!(html.contains(&format!("<title>{title}</title>")), "{html}");
    }
}

#[test]
fn cross_module_page_with_layout_and_css_module() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("cross-module");
    write(
        &root,
        "src/pages/_layout.tsx",
        "export default function Layout(children) { return <div class=\"layout\"><main>{children}</main></div>; }",
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { useState } from "react";
import styles from "./Card.module.css";
import "./global.css";
import { Title } from "../components/Title";
import { label } from "../lib/text";
export default function Home() {
  const [n, setN] = useState(1);
  return <section class={styles.card}><Title text={label(3)} /><button onClick={() => setN(n + 1)}>{n}</button></section>;
}"#,
    );
    write(&root, "src/pages/Card.module.css", ".card { color: red; }");
    write(&root, "src/pages/global.css", "body { margin: 0; }");
    write(
        &root,
        "src/components/Title.tsx",
        "export function Title({ text }: { text: string }) { return <h1>{text.toUpperCase()}</h1>; }",
    );
    write(
        &root,
        "src/lib/text.ts",
        "export const label = (n: number) => `${n} items`;",
    );
    let cfg = config(&root);
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    assert_eq!(out.pages.len(), 1);
    let html = read(&cfg.out_dir, "index.html");
    let body = root_html(&html);
    let class =
        krate_css::process_module("src/pages/Card.module.css", ".card { color: red; }").1["card"]
            .clone();
    assert_eq!(
        body,
        format!(
            "<div class=\"layout\"><main><section class=\"{class}\"><h1>3 ITEMS</h1><button>1</button></section></main></div>"
        )
    );
    // The stylesheet of the page: the module's scoped rules and the global.
    let page = &out.pages[0];
    assert_eq!(page.stylesheets.len(), 1);
    let css = read(&cfg.out_dir, &page.stylesheets[0]);
    assert!(css.contains(&class) && css.contains("margin"), "{css}");
    assert!(html.contains(&format!("href=\"/{}\"", page.stylesheets[0])));
    // No Preact or React on a page of source components.
    let js = all_js(&cfg.out_dir);
    assert!(!js.contains("preact") && !js.contains("__CLIENT_INTERNALS"));
    assert!(page.islands.is_empty() && page.island_scripts.is_empty());
}

#[test]
fn builds_are_deterministic_across_thread_counts() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("determinism");
    for i in 0..6 {
        write(
            &root,
            &format!("src/pages/p{i}.tsx"),
            &format!(
                r#"import {{ useState }} from "react";
import {{ Shared }} from "../components/Shared";
export default function P() {{
  const [n, setN] = useState({i});
  return <main><Shared n={{n}} /><ul>{{[1, 2, 3].map((x) => <li key={{x}}>{{x * {i}}}</li>)}}</ul><button onClick={{() => setN(n + 1)}}>+</button></main>;
}}"#
            ),
        );
    }
    write(
        &root,
        "src/components/Shared.tsx",
        "export function Shared({ n }: { n: number }) { return <p>shared {n}</p>; }",
    );
    for (name, base) in [
        ("react", "packages/react-oracle"),
        ("react-dom", "packages/react-oracle"),
        ("preact", "examples"),
    ] {
        link_package(
            &root,
            name,
            &krate_diag::paths::canonicalize(repo().join(base).join("node_modules").join(name))
                .unwrap(),
        );
    }
    write(
        &root,
        "node_modules/mixed/package.json",
        r#"{"name":"mixed"}"#,
    );
    write(
        &root,
        "node_modules/mixed/utils.js",
        "export const label='plain'",
    );
    write(
        &root,
        "node_modules/mixed/Badge.js",
        r#"import {jsx} from 'react/jsx-runtime';
import {createContext,useContext} from 'react';
const Context=createContext('context');
export function Badge(){return jsx('b',{children:useContext(Context)})}"#,
    );
    write(
        &root,
        "node_modules/heavy/package.json",
        r#"{"name":"heavy","main":"index.js"}"#,
    );
    write(
        &root,
        "node_modules/heavy/index.js",
        "export {Badge as Heavy} from 'mixed/Badge.js'",
    );
    write(
        &root,
        "src/a.js",
        "import './b'; export {Heavy} from 'heavy'",
    );
    write(&root, "src/b.js", "export {Heavy} from './a'");
    write(
        &root,
        "src/pages/plain.tsx",
        "import {label} from 'mixed/utils.js'; export default function Plain(){return <p>{label}</p>}",
    );
    write(
        &root,
        "src/pages/mixed.tsx",
        "import {Badge} from 'mixed/Badge.js'; import {Heavy} from '../b'; export default function Mixed(){return <main><Badge/><Heavy/></main>}",
    );
    let snapshot = |threads: usize| {
        let mut cfg = config(&root);
        cfg.out_dir = root.join(format!("dist-{threads}"));
        assert!(!cfg.out_dir.exists());
        cfg.react_islands = vec!["heavy".into()];
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        let result = pool
            .install(|| build(&cfg))
            .unwrap_or_else(|e| panic!("{e:#?}"));
        let mixed = result.pages.iter().find(|p| p.route == "/mixed/").unwrap();
        assert_eq!(mixed.islands.get(&krate_bundler::Tier::Preact), Some(&1));
        assert_eq!(mixed.islands.get(&krate_bundler::Tier::React), Some(&1));
        assert!(read(&cfg.out_dir, "mixed/index.html").contains("<b>context</b>"));
        assert!(
            result
                .pages
                .iter()
                .find(|p| p.route == "/plain/")
                .unwrap()
                .islands
                .is_empty()
        );
        let mut files = Vec::new();
        let mut stack = vec![cfg.out_dir.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    files.push((
                        p.strip_prefix(&cfg.out_dir).unwrap().to_path_buf(),
                        std::fs::read(&p).unwrap(),
                    ));
                }
            }
        }
        files.sort();
        files
    };
    let first = snapshot(1);
    assert!(
        first
            .iter()
            .any(|(p, _)| p.components().any(|c| c.as_os_str() == "assets"))
    );
    for n in [2, 4, 8] {
        assert!(snapshot(n) == first, "output differs on {n} threads");
    }
}

/// Every file name, id and class name comes from the project's own paths: a
/// copy in another directory gives the same files.
#[test]
fn the_output_does_not_depend_on_the_directory() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let outputs: Vec<_> = ["copy-a", "copy-b/deeper than that/z"]
        .into_iter()
        .map(|name| {
            let root = project(name);
            link_package(&root, "preact", &krate_diag::paths::canonicalize(repo().join("examples/node_modules/preact")).unwrap());
            for (file, text) in [
                ("src/ui/box.module.css", ".box { color: red }"),
                ("src/ui/Count.tsx", "import { createSignal } from '@krate/runtime';\nimport s from './box.module.css';\nexport function Count() { const [n, set] = createSignal(0); return <button class={s.box} onClick={() => set(n() + 1)}>{n()}</button>; }\n"),
                ("src/ui/Isle.tsx", "'use client';\nimport { useState } from 'react';\nexport function Isle() { const [n, set] = useState(0); return <b onClick={() => set(n + 1)}>{n}</b>; }\n"),
                ("src/pages/_layout.tsx", "import { Count } from '../ui/Count';\nexport default function L({ children }) { return <div><Count/>{children}</div>; }\n"),
                ("src/pages/index.tsx", "import { createCSSToggle } from '@krate/runtime';\nexport default function P() { const open = createCSSToggle(false); return <main><button onClick={() => open.toggle()}>t</button><p showIf={open()}>x</p></main>; }\n"),
                ("src/pages/isle.tsx", "import { useId } from 'react';\nimport { Isle } from '../ui/Isle';\nexport default function P() { return <main id={useId()}><Isle/></main>; }\n"),
                ("src/pages/live.tsx", "import { Count } from '../ui/Count';\nimport { Isle } from '../ui/Isle';\nexport default async function P() { return <main><Count/><Isle/></main>; }\n"),
            ] {
                write(&root, file, text);
            }
            let mut cfg = config(&root);
            cfg.minify = true;
            build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
            let mut files = std::collections::BTreeMap::new();
            let mut dirs = vec![cfg.out_dir.clone()];
            while let Some(dir) = dirs.pop() {
                for e in std::fs::read_dir(&dir).unwrap().flatten() {
                    let path = e.path();
                    if e.file_name() == ".krate" {
                        continue;
                    }
                    if path.is_dir() {
                        dirs.push(path);
                    } else {
                        let rel = path.strip_prefix(&cfg.out_dir).unwrap().to_owned();
                        files.insert(rel, String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned());
                    }
                }
            }
            files
        })
        .collect();
    let names = |i: usize| outputs[i].keys().collect::<Vec<_>>();
    assert_eq!(names(0), names(1));
    for (name, text) in &outputs[0] {
        assert_eq!(text, &outputs[1][name], "{}", name.display());
    }
}

#[test]
fn asset_imports_get_content_hashed_urls() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("assets");
    write(
        &root,
        "src/pages/index.tsx",
        "import logo from './logo.png';\nexport default function Home() { return <img src={logo} alt=\"logo\" onClick={() => {}} />; }",
    );
    std::fs::write(
        root.join("src/pages/logo.png"),
        [0x89u8, b'P', b'N', b'G', 0, 1, 2, 255],
    )
    .unwrap();
    let cfg = config(&root);
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let url = krate_bundler::client::asset_url(
        &root.join("src/pages/logo.png").to_string_lossy(),
        &[0x89u8, b'P', b'N', b'G', 0, 1, 2, 255],
    );
    assert!(
        url.starts_with("/assets/logo-") && url.ends_with(".png"),
        "{url}"
    );
    let html = read(&cfg.out_dir, "index.html");
    assert_eq!(
        root_html(&html),
        format!("<img src=\"{url}\" alt=\"logo\"/>")
    );
    assert_eq!(
        std::fs::read(cfg.out_dir.join(url.trim_start_matches('/'))).unwrap(),
        [0x89u8, b'P', b'N', b'G', 0, 1, 2, 255]
    );
    // The client bundle refers to the same URL.
    let js = all_js(&cfg.out_dir);
    assert!(js.contains(&url));
    assert_eq!(out.pages.len(), 1);
}

#[test]
fn stylesheets_inline_imports_and_run_tailwind() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("tailwind-imports");
    write(
        &root,
        "src/pages/index.tsx",
        "import './app.css';\nexport default function P() { return <main class=\"mx-auto max-w-5xl p-4 b2 btn\">x</main>; }",
    );
    write(
        &root,
        "src/pages/app.css",
        "@import \"tailwindcss\";\n@import \"./b2.css\";\n@theme { --color-brandy: #ff6600; }\n.btn { @apply font-bold; }",
    );
    write(&root, "src/pages/b2.css", ".b2 { margin-left: 17px; }");
    let mut cfg = config(&root);
    cfg.tailwind = Some(std::sync::Arc::new(krate_css::TailwindProject::new(
        &root.to_string_lossy(),
        true,
        Default::default(),
    )));
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let page = &out.pages[0];
    // The shared Tailwind sheet first, then the page's own.
    assert_eq!(page.stylesheets.len(), 2, "{:?}", page.stylesheets);
    let squash = |s: String| s.split_whitespace().collect::<String>();
    let tw = squash(read(&cfg.out_dir, &page.stylesheets[0]));
    assert!(tw.contains(".max-w-5xl{max-width:64rem;}"), "{tw}");
    assert!(tw.contains(".mx-auto") && tw.contains(".p-4"), "{tw}");
    let own = squash(read(&cfg.out_dir, &page.stylesheets[1]));
    assert!(own.contains(".b2{margin-left:17px;}"), "{own}");
    assert!(own.contains("font-weight:700"), "{own}");
    for directive in ["@import", "@theme", "@apply", "tailwindcss"] {
        assert!(!own.contains(directive), "{own}");
    }
}

#[test]
fn missing_css_import_fails_the_build() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("css-import-missing");
    write(
        &root,
        "src/pages/index.tsx",
        "import './app.css';\nexport default function P() { return <main>x</main>; }",
    );
    write(
        &root,
        "src/pages/app.css",
        "@import \"./gone.css\";\n.a { color: red; }",
    );
    let errs = build(&config(&root)).expect_err("missing import");
    assert!(
        errs.iter().any(|d| d.code.as_str() == "KR7145"),
        "{errs:#?}"
    );
}

#[test]
fn css_scope_parts_in_other_components_are_lowered() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("css-scope-parts");
    write(
        &root,
        "src/components/tabs.tsx",
        r#"import { createScope, createCSSChoice, createCSSGroup } from '@krate/runtime';
const Ctx = createScope<string>();
export function Tabs(props: { defaultValue?: string; children?: any }) {
  const tab = createCSSChoice<string>('', { as: 'tabs' });
  return <Ctx.Provider value={tab}><div class="tabs">{props.children}</div></Ctx.Provider>;
}
export function Trigger(props: { value?: string; children?: any }) {
  const tab = Ctx.use();
  return <button class="trigger" type="button" {...tab.trigger(props.value)}>{props.children}</button>;
}
export function Panel(props: { value?: string; children?: any }) {
  const tab = Ctx.use();
  return <div class="panel" {...tab.panel(props.value)}>{props.children}</div>;
}
const DCtx = createScope<string>();
export function Dialog(props: { children?: any }) {
  const open = createCSSGroup<string>(null, { as: 'dialog' });
  return <DCtx.Provider value={open}><div class="dialog">{props.children}</div></DCtx.Provider>;
}
export function Open(props: { children?: any }) {
  const open = DCtx.use();
  return <button {...open.trigger()}>{props.children}</button>;
}
export function Content(props: { children?: any }) {
  const open = DCtx.use();
  return <div {...open.panel()}>{props.children}<button {...open.close()}>x</button></div>;
}
"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { Tabs, Trigger, Panel, Dialog, Open, Content } from '../components/tabs';
export default function P() {
  return <main>
    <Tabs defaultValue="b"><Trigger value="a">A</Trigger><Trigger value="b">B</Trigger><Panel value="a">PA</Panel><Panel value="b">PB</Panel></Tabs>
    <Dialog><Open>open</Open><Content>hello</Content></Dialog>
  </main>;
}"#,
    );
    let cfg = config(&root);
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "index.html");
    let body = root_html(&html);
    // Tabs: a radio per option (the default checked), labels, wrapped panels.
    assert!(!body.contains("data-krate-scope"), "{body}");
    assert_eq!(body.matches("type=\"radio\"").count(), 4, "{body}");
    assert!(
        body.contains("role=\"tab\"") && body.contains("role=\"tabpanel\""),
        "{body}"
    );
    let checked: Vec<&str> = body
        .split("<input")
        .filter(|i| i.contains("checked"))
        .collect();
    assert_eq!(checked.len(), 2, "{body}");
    assert!(checked.iter().any(|i| i.contains("value=\"b\"")), "{body}");
    // The dialog starts closed: its sentinel radio is the checked one.
    assert!(checked.iter().any(|i| i.contains("value=\"\"")), "{body}");
    assert!(
        body.contains("aria-modal=\"true\"") || body.contains("role=\"dialog\""),
        "{body}"
    );
    assert!(!body.contains("<button"), "{body}");
    // The stylesheet shows the checked option's panel.
    let page = &out.pages[0];
    let css = page
        .stylesheets
        .iter()
        .map(|s| read(&cfg.out_dir, s))
        .collect::<String>();
    assert!(css.contains(":has(") && css.contains("-p-b"), "{css}");
    // The keyboard and ARIA enhancer is on the page, outside the root.
    assert!(html.contains("data-krate-boot"), "{html}");
}

#[test]
fn pages_without_client_work_ship_no_scripts() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("static-pages");
    write(
        &root,
        "src/pages/index.tsx",
        "import './site.css';\nconst items = ['a', 'b'];\nexport default function P() { return <main><h1>Static</h1><ul>{items.map((i) => <li key={i}>{i}</li>)}</ul><a href=\"/app/\">app</a></main>; }",
    );
    write(&root, "src/pages/site.css", ".x { color: red; }");
    write(
        &root,
        "src/pages/app.tsx",
        "import { createSignal } from '@krate/runtime';\nexport default function A() { const [n, setN] = createSignal(0); return <button onClick={() => setN(n() + 1)}>{n()}</button>; }",
    );
    write(
        &root,
        "src/pages/effect.tsx",
        "import { onMount } from '@krate/runtime';\nexport default function E() { onMount(() => { document.title = 'x'; }); return <p>e</p>; }",
    );
    let cfg = config(&root);
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let page = |route: &str| {
        out.pages
            .iter()
            .find(|p| p.route.trim_end_matches('/') == route.trim_end_matches('/'))
            .unwrap_or_else(|| {
                panic!(
                    "{route}: {:?}",
                    out.pages.iter().map(|p| &p.route).collect::<Vec<_>>()
                )
            })
    };
    // The static page: no script, no router, its stylesheet still linked.
    let html = read(&cfg.out_dir, "index.html");
    assert!(page("/").scripts.is_empty(), "{:?}", page("/").scripts);
    assert!(
        !html.contains("<script") && !html.contains("modulepreload"),
        "{html}"
    );
    let css: String = page("/")
        .stylesheets
        .iter()
        .map(|s| read(&cfg.out_dir, s))
        .collect();
    assert!(css.contains("color"), "{css}");
    // State with handlers, and effects, hydrate.
    assert!(!page("/app").scripts.is_empty());
    assert!(!page("/effect").scripts.is_empty());
}

#[test]
fn links_carry_router_attributes_base_path_and_loading_ui() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("links");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createSignal } from '@krate/runtime';
export default function P() {
  const [n, setN] = createSignal(0);
  return <nav><Link href="/" id="home">H</Link><Link href="/b/" replace scroll={false} prefetch={false} id="b">B</Link><Link href="https://example.org/" id="ext">E</Link><button onClick={() => setN(n() + 1)}>{n()}</button></nav>;
}"#,
    );
    write(
        &root,
        "src/pages/b.tsx",
        "export default function B() { return <p>b</p>; }",
    );
    write(
        &root,
        "src/pages/loading.tsx",
        "export default function L() { return <p class=\"spin\">Loading</p>; }",
    );
    let mut cfg = config(&root);
    cfg.base_path = "/sub".into();
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "index.html");
    assert!(html.contains(r#"<a href="/sub/" data-krate-link="" data-prefetch="" id="home" aria-current="page" data-krate-active="exact">"#), "{html}");
    assert!(html.contains(r#"<a href="/sub/b/" data-krate-link="" data-krate-replace="" data-krate-scroll="false" id="b">"#), "{html}");
    assert!(
        html.contains(r#"<a href="https://example.org/" data-krate-external="" id="ext">"#),
        "{html}"
    );
    // loading.tsx, outside the root, for the router.
    assert!(
        html.contains(r#"<template data-krate-loading><p class="spin">Loading</p></template>"#),
        "{html}"
    );
    assert!(!root_html(&html).contains("data-krate-loading"), "{html}");
}

#[test]
fn slot_renders_its_child_with_merged_props() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("slot");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { Slot, createSignal } from '@krate/runtime';
function Trigger(props: { asChild?: boolean; children?: any }) {
  if (props.asChild) return <Slot class="t" data-trigger="yes" id="ignored">{props.children}</Slot>;
  return <span data-trigger="yes">{props.children}</span>;
}
export default function P() {
  const [n, setN] = createSignal(0);
  return <main><Slot class="wrapper"><section><Trigger asChild><button id="real" class="b" onClick={() => setN(n() + 1)}>{n()}</button></Trigger></section></Slot></main>;
}"#,
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "index.html");
    let body = root_html(&html);
    assert!(body.contains(r#"<section class="wrapper">"#), "{body}");
    // The child's own id wins; the classes are joined, the Slot's first.
    assert!(
        body.contains(r#"<button id="real" class="t b" data-trigger="yes">0</button>"#),
        "{body}"
    );
    // The browser renders it through the client's Slot.
    let js = all_js(&cfg.out_dir);
    assert!(
        js.contains("defaultPrevented"),
        "client Slot helper missing"
    );
}

#[test]
fn go_warnings_reach_the_build() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("go-warnings");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createSignal } from '@krate/runtime';
export default function P() {
  const [items, set] = createSignal([1]);
  return <main id="a" id="b">
    <Head><title>{globalThis.unknownTitle()}</title></Head>
    <ul onClick={() => set([2])}>{items().map((i) => <li>{i}</li>)}</ul>
  </main>;
}"#,
    );
    let out = build(&config(&root)).unwrap_or_else(|e| panic!("{e:#?}"));
    let codes: Vec<&str> = out.diagnostics.iter().map(|d| d.code.as_str()).collect();
    for code in ["KR8359", "KR6001", "KR8353"] {
        assert!(
            codes.contains(&code),
            "{code} missing: {:#?}",
            out.diagnostics
        );
    }
    assert!(out.diagnostics.iter().all(|d| d.is_warning()));
}

#[test]
fn client_pages_cannot_import_runtime_components() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("composition");
    write(
        &root,
        "src/components/Clock.runtime.tsx",
        "export default function Clock() { return <time>now</time>; }",
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import Clock from '../components/Clock.runtime';\nexport default function P() { return <main><Clock /></main>; }",
    );
    write(
        &root,
        "src/pages/server.tsx",
        "// @server\nimport Clock from '../components/Clock.runtime';\nexport default function S() { return <main><Clock /></main>; }",
    );
    // The page is left out with the error; the @server page builds.
    let out = build(&config(&root)).unwrap_or_else(|e| panic!("{e:#?}"));
    let rule: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("composition rule violation"))
        .collect();
    assert_eq!(rule.len(), 1, "{:#?}", out.diagnostics);
    assert!(
        rule[0]
            .file
            .replace('\\', "/")
            .ends_with("src/pages/index.tsx")
            && rule[0].line == 1
            && !rule[0].is_warning(),
        "{rule:#?}"
    );
    let routes: Vec<&str> = out.pages.iter().map(|p| p.route.as_str()).collect();
    assert_eq!(routes, ["/server/"]);
}

/// The CSS of every stylesheet a built page links, concatenated.
fn linked_css(out_dir: &std::path::Path, html: &str) -> String {
    let mut css = String::new();
    for part in html.split("<link").skip(1) {
        let tag = &part[..part.find('>').unwrap_or(part.len())];
        if !tag.contains("stylesheet") {
            continue;
        }
        if let Some(at) = tag.find("href=\"") {
            let href = &tag[at + 6..];
            let href = &href[..href.find('"').unwrap()];
            css.push_str(&read(out_dir, href.trim_start_matches('/')));
        }
    }
    css
}

#[test]
fn hydrated_page_keeps_css_from_inlined_layout_helpers() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("layout-helper-css");
    write(
        &root,
        "src/fonts.css",
        ".display { --display-font: sans-serif }",
    );
    write(
        &root,
        "src/fonts.ts",
        "import './fonts.css'; export const display = 'display';",
    );
    write(
        &root,
        "src/pages/_layout.tsx",
        "import {display} from '../fonts'; export default function Layout({children}) { return <main className='display'>{children}</main>; }",
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import {useState} from 'react'; export default function Page(){ const [n,setN]=useState(0); return <button onClick={() => setN(n+1)}>{n}</button> }",
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "index.html");
    assert!(html.contains("<script"), "{html}");
    let css = linked_css(&cfg.out_dir, &html);
    assert_eq!(css.matches("--display-font").count(), 1, "{css}");
}

/// Importing components from a barrel keeps only the ones the page uses:
/// a page that renders static components ships no script, and only their
/// stylesheets (not those of the components it imports but never uses).
#[test]
fn barrel_imports_keep_only_used_components() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("barrel-used-components");
    write(
        &root,
        "package.json",
        r#"{"name":"barrel-fixture","private":true,"type":"module"}"#,
    );
    link_package(
        &root,
        "@krate/components",
        &repo().join("packages/components"),
    );
    link_package(
        &root,
        "@krate/primitives",
        &repo().join("packages/primitives"),
    );
    link_package(&root, "@krate/runtime", &repo().join("packages/runtime"));
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { Card, Badge, Dialog, Tabs, Toggle, Toast, Select, Slider } from "@krate/components";
export default function Gallery() {
  return <main><Card title="Static">Body</Card><Badge>New</Badge></main>;
}"#,
    );
    write(
        &root,
        "src/pages/unstyled.tsx",
        r#"import { Checkbox, CommandDialog, Tooltip } from "@krate/primitives";
export default function Page() { return <Checkbox>Accept</Checkbox>; }"#,
    );
    write(
        &root,
        "src/pages/styled.tsx",
        r#"import { Checkbox } from "@krate/components";
export default function Page() { return <Checkbox>Accept</Checkbox>; }"#,
    );
    let cfg = config(&root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "index.html");
    assert!(
        !html.contains("<script"),
        "a static page ships no script: {html}"
    );
    assert!(!html.contains("modulepreload"), "{html}");
    let css = linked_css(&cfg.out_dir, &html);
    assert!(css.contains(".krate-card"), "the card's stylesheet ships");
    assert!(css.contains(".krate-badge"), "the badge's stylesheet ships");
    for unused in [
        ".krate-dialog",
        ".krate-tabs",
        ".krate-toggle",
        ".krate-slider",
        "krc-h",
    ] {
        assert!(!css.contains(unused), "{unused} is imported but not used");
    }
    let plain = read(&cfg.out_dir, "unstyled/index.html");
    let styled = read(&cfg.out_dir, "styled/index.html");
    for page in [&plain, &styled] {
        assert!(page.contains("krate-checkbox-input"));
        assert!(!page.contains("<script"));
    }
    let plain_css = linked_css(&cfg.out_dir, &plain);
    assert!(!plain_css.contains(".krate-tooltip"));
    assert!(!plain_css.contains(".krate-checkbox-input"));
    assert!(linked_css(&cfg.out_dir, &styled).contains(".krate-checkbox-input"));
}

/// CSS signal scope classes are short and numbered across the app, as in
/// Go (`krc0`, `krc1`, ...), not long names from module hashes: in the
/// HTML, the stylesheets and the client code alike, and the same in every
/// build.
#[test]
fn css_scope_classes_are_numbered_across_the_app() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("css-scope-names");
    write(
        &root,
        "src/components/tabs.tsx",
        r#"import { createScope, createCSSChoice } from '@krate/runtime';
const Ctx = createScope<string>();
export function Tabs(props: { children?: any }) {
  const tab = createCSSChoice<string>('a', { as: 'tabs' });
  return <Ctx.Provider value={tab}><div class="tabs">{props.children}</div></Ctx.Provider>;
}
export function Trigger(props: { value?: string; children?: any }) {
  const tab = Ctx.use();
  return <button type="button" {...tab.trigger(props.value)}>{props.children}</button>;
}
export function Panel(props: { value?: string; children?: any }) {
  const tab = Ctx.use();
  return <div {...tab.panel(props.value)}>{props.children}</div>;
}
"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createCSSToggle, createSignal } from '@krate/runtime';
import { Tabs, Trigger, Panel } from '../components/tabs';
function Count() {
  const [n, setN] = createSignal(0);
  return <button onClick={() => setN(n() + 1)}>{n()}</button>;
}
function More() {
  const [on, setOn] = createCSSToggle(false);
  return <div><button onClick={() => setOn(!on())}>more</button><p showIf={on()}>shown</p></div>;
}
export default function P() {
  return <main><More /><Count /><Tabs><Trigger value="a">A</Trigger><Trigger value="b">B</Trigger><Panel value="a">PA</Panel><Panel value="b">PB</Panel></Tabs></main>;
}"#,
    );
    write(
        &root,
        "src/pages/other.tsx",
        r#"import { Tabs, Trigger, Panel } from '../components/tabs';
export default function O() {
  return <main><Tabs><Trigger value="a">A</Trigger><Panel value="a">PA</Panel></Tabs></main>;
}"#,
    );
    let cfg = config(&root);
    let dist = || {
        let mut files = Vec::new();
        let mut stack = vec![cfg.out_dir.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p
                    .extension()
                    .is_some_and(|x| x == "html" || x == "js" || x == "css")
                {
                    files.push((p.clone(), std::fs::read_to_string(&p).unwrap()));
                }
            }
        }
        files.sort();
        files
    };
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let first = dist();
    let long = |t: &str| {
        t.match_indices("krc").any(|(i, _)| {
            let h = &t.as_bytes()[i + 3..(i + 11).min(t.len())];
            h.len() == 8
                && h.iter()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
    };
    for (p, text) in &first {
        assert!(!long(text), "{}: {text}", p.display());
    }
    let index = read(&cfg.out_dir, "index.html");
    let other = read(&cfg.out_dir, "other/index.html");
    // The toggle and the tabs of the first page, then the second page's
    // tabs (a scope per page that renders it).
    assert!(
        index.contains("class=\"krc0\"") || index.contains("krc0 "),
        "{index}"
    );
    assert!(index.contains("krc1-r-a"), "{index}");
    let css = linked_css(&cfg.out_dir, &index) + &linked_css(&cfg.out_dir, &other);
    assert!(css.contains(".krc0") && css.contains(".krc1"), "{css}");
    assert!(other.contains("krc1-r-a"), "{other}");
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    assert_eq!(dist(), first, "a second build writes the same files");
}

/// A page that attaches no ref, binds no form control and persists no
/// signal ships the runtime without them (refs.js, the form half of
/// events.js, storage.js); a page that uses them keeps them.
#[test]
fn a_counter_ships_the_runtime_without_refs_forms_or_persistence() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let counter = r#"import { createSignal } from '@krate/runtime';
export default function P() {
  const [n, setN] = createSignal(0);
  return <main><p id="n">{n()}</p><button onClick={() => setN(n() + 1)}>+</button></main>;
}"#;
    let marks = [
        ("refs", "function commitRefs("),
        ("forms", "function radioGroup("),
        ("persist", "createSignal persist requires a key"),
    ];
    let shipped = |name: &str, page: &str| {
        let root = project(name);
        write(&root, "src/pages/index.tsx", page);
        let mut cfg = config(&root);
        cfg.direct = false;
        build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
        let js = all_js(&cfg.out_dir);
        assert!(js.contains("function krateOn("), "the event system stays");
        marks
            .iter()
            .filter(|(_, m)| js.contains(m))
            .map(|(k, _)| *k)
            .collect::<Vec<_>>()
    };
    assert_eq!(shipped("lean-counter", counter), Vec::<&str>::new());
    // Comments and strings that name the features change nothing.
    let wordy = counter.replace(
        "return <main>",
        "// a ref, the value, checked, persist it, onChange, useRef\n  const note = 'value ref checked persist onChange defaultValue';\n  return <main title={note}>",
    );
    assert_eq!(shipped("lean-wordy", &wordy), Vec::<&str>::new());
    let with_ref = counter.replace("<p id=\"n\">", "<p id=\"n\" ref={(e) => console.log(e)}>");
    assert_eq!(shipped("lean-ref", &with_ref), ["refs"]);
    let with_field = counter.replace(
        "<button",
        "<input value={String(n())} onInput={(e) => setN(Number(e.currentTarget.value))} /><button",
    );
    assert_eq!(shipped("lean-field", &with_field), ["forms"]);
    let with_persist = counter.replace("createSignal(0)", "createSignal(0, { persist: 'n' })");
    assert_eq!(shipped("lean-persist", &with_persist), ["persist"]);

    // A package that reaches refs or a controlled field only through
    // props it builds at run time (a computed key, a spread, props from a
    // variable), or signal options from a variable, gets the full module
    // instead of a stand-in that throws.
    let kit = |name: &str, body: &str| {
        let root = project(name);
        write(
            &root,
            "node_modules/kit/package.json",
            r#"{"name":"kit","version":"1.0.0","type":"module","main":"index.js"}"#,
        );
        write(&root, "node_modules/kit/index.js", body);
        link_package(&root, "@krate/runtime", &repo().join("packages/runtime"));
        write(
            &root,
            "src/pages/index.tsx",
            r#"import { createSignal } from '@krate/runtime';
import { Field } from 'kit';
export default function P() {
  const [n, setN] = createSignal(0);
  return <main><button onClick={() => setN(n() + 1)}>{n()}</button><Field v="x" /></main>;
}"#,
        );
        let cfg = config(&root);
        build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
        let js = all_js(&cfg.out_dir);
        marks
            .iter()
            .filter(|(_, m)| js.contains(m))
            .map(|(k, _)| *k)
            .collect::<Vec<_>>()
    };
    let computed = "import { h } from '@krate/runtime';\nconst k = 'val' + 'ue';\nexport function Field(p) { return h('input', { [k]: p.v, id: 'f' }); }\n";
    assert!(kit("lean-kit-computed", computed).contains(&"forms"));
    let spread = "import { h } from '@krate/runtime';\nexport function Field(p) { const attrs = Object.assign({}, p); return h('input', attrs); }\n";
    let got = kit("lean-kit-spread", spread);
    assert!(got.contains(&"forms") && got.contains(&"refs"), "{got:?}");
    let opts = "import { h, createSignal } from '@krate/runtime';\nconst o = JSON.parse('{\"pers\" : 1}');\nexport function Field(p) { const [v] = createSignal(p.v, o); return h('b', null, v()); }\n";
    assert!(kit("lean-kit-options", opts).contains(&"persist"));
}

/// Go's CSS signal errors fail the build for the components a page
/// renders (an unrendered broken component builds), and a scope part
/// rendered with no scope above it is an error instead of a plain element.
#[test]
fn css_signal_errors_fail_rendered_components() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("css-signal-errors");
    write(
        &root,
        "src/components/bad.tsx",
        r#"import { createCSSToggle } from '@krate/runtime';
export const Bad = () => {
  const [on, set] = createCSSToggle(false);
  const x = on();
  return <div><button onClick={() => set(!on())}>t</button><p showIf={on()}>{x}</p></div>;
};
export function Unused() {
  const [on, set] = createCSSToggle(false);
  const x = on();
  return <div><button onClick={() => set(!on())}>t</button><p showIf={on()}>{x}</p></div>;
}"#,
    );
    write(
        &root,
        "src/components/tabs.tsx",
        r#"import { createScope, createCSSChoice } from '@krate/runtime';
const Ctx = createScope<string>();
export function Tabs(props: { children?: any }) {
  const tab = createCSSChoice<string>('a', { as: 'tabs' });
  return <Ctx.Provider value={tab}><div>{props.children}</div></Ctx.Provider>;
}
export function Trigger(props: { value?: string; children?: any }) {
  const tab = Ctx.use();
  return (
    <button
      type="button"
      {...tab.trigger(props.value)}
    >
      {props.children}
    </button>
  );
}"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { Bad } from '../components/bad';
export default function P() { return <main><Bad /></main>; }"#,
    );
    write(
        &root,
        "src/pages/unbound.tsx",
        r#"import { Trigger } from '../components/tabs';
export default function U() { return <main><Trigger value="a">A</Trigger></main>; }"#,
    );
    write(
        &root,
        "src/pages/ok.tsx",
        r#"import { Unused } from '../components/bad';
import { Tabs, Trigger } from '../components/tabs';
export default function O() { return <main><Tabs><Trigger value="a">A</Trigger></Tabs></main>; }"#,
    );
    // Pages with errors are left out; the CLI fails on the errors.
    let out = build(&config(&root)).expect("the other pages build");
    let errs: Vec<_> = out.diagnostics.iter().filter(|d| !d.is_warning()).collect();
    assert_eq!(errs.len(), 2, "{errs:#?}");
    let bad = errs
        .iter()
        .find(|d| d.file.ends_with("bad.tsx"))
        .expect("bad");
    assert_eq!((bad.line, bad.col), (5, 3));
    assert!(
        bad.message.starts_with("createCSS* in Bad:5: the state is assigned to a variable")
            && bad.message.ends_with("Replace it with createSignal to use client JS, or restructure so the state is only read in showIf panels and written by onClick triggers."),
        "{}",
        bad.message
    );
    let unbound = errs
        .iter()
        .find(|d| d.file.ends_with("tabs.tsx"))
        .expect("unbound");
    assert_eq!(unbound.line, 10, "{unbound:#?}");
    assert_eq!(
        unbound.message,
        "CSS scope helper spread at line 10 is not bound to a scope handle: is there a `<Ctx.Provider value={scope}>` above it, or is the handle passed as a prop?"
    );
    // The page whose rendered components compile builds.
    let routes: Vec<_> = out.pages.iter().map(|p| p.route.as_str()).collect();
    assert_eq!(routes, ["/ok/"]);
}

/// What the build could not render on a static page is reported with
/// Go's codes (KR8352, KR8320, KR8321); a component that hydrates is
/// rendered again in the browser, so its gaps are not.
#[test]
fn unrendered_content_is_reported() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    let root = project("ir-notes");
    write(
        &root,
        "src/components/card.tsx",
        r#"export function Card() {
  const v = (globalThis as any).nope();
  return <p>card {v}</p>;
}"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createSignal } from '@krate/runtime';
import { Card } from '../components/card';
const Dyn = (props: { as: any }) => { const T = props.as; return <T>dyn</T>; };
const ns: any = {};
function Live() {
  const [n, setN] = createSignal(0);
  const T = (globalThis as any).tag;
  return <button onClick={() => setN(n() + 1)}><T />{n()}</button>;
}
export default function P() {
  return <main><Card /><Dyn as={(globalThis as any).tag} /><ns.Missing /><Live /></main>;
}"#,
    );
    let out = build(&config(&root)).expect("builds");
    let got: Vec<String> = out
        .diagnostics
        .iter()
        .filter(|d| d.code.as_str().starts_with("KR83"))
        .map(|d| {
            let file = std::path::Path::new(&d.file)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            format!("{} {file}:{}:{} {}", d.code, d.line, d.col, d.message)
        })
        .collect();
    assert_eq!(
        got,
        [
            "KR8320 index.tsx:3:66 <T> is an element type held in a variable the build cannot resolve to one tag",
            "KR8352 index.tsx:11:16 cannot evaluate <Card> at build time: call of unknown function (in its render); the page has only the part the build could render",
            "KR8321 index.tsx:11:60 <ns.Missing> does not resolve to a component",
        ],
        "{:#?}",
        out.diagnostics
    );
    assert!(out.diagnostics.iter().all(|d| d.is_warning()));
}

/// The head preloads the page's entry and its first modules; the boot script
/// adds the links of the others after the first paint.
#[test]
fn many_module_preloads_wait_for_the_first_paint() {
    if !runtime_built() {
        eprintln!("skipped: the runtime is not built");
        return;
    }
    let root = project("many-preloads");
    // Each module is shared by its own set of pages, so each is a chunk.
    let pages = 5;
    let modules: Vec<u32> = (1..1 << pages).collect();
    for i in &modules {
        write(
            &root,
            &format!("src/M{i}.tsx"),
            &format!(
                "import {{ createSignal }} from '@krate/runtime';\nexport default function M{i}() {{ const [n, setN] = createSignal({i}); return <button onClick={{() => setN(n() + 1)}}>{{n()}}</button>; }}"
            ),
        );
    }
    let page = |of: Vec<&u32>| {
        let imports: String = of
            .iter()
            .map(|i| format!("import M{i} from '../M{i}';\n"))
            .collect();
        let tags: String = of.iter().map(|i| format!("<M{i} />")).collect();
        format!("{imports}export default function P() {{ return <main>{tags}</main>; }}")
    };
    write(
        &root,
        "src/pages/index.tsx",
        &page(modules.iter().collect()),
    );
    for p in 0..pages {
        let of = modules.iter().filter(|i| *i >> p & 1 == 1).collect();
        write(&root, &format!("src/pages/p{p}.tsx"), &page(of));
    }
    write(&root, "src/pages/one.tsx", &page(vec![&1]));
    let mut cfg = config(&root);
    cfg.base_path = "/docs".into();
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));

    let html = read(&cfg.out_dir, "index.html");
    let (head, body) = html.split_once("</head>").unwrap();
    let (_, rest) = body
        .split_once("<template data-krate-preload>")
        .unwrap_or_else(|| panic!("{body}"));
    let (rest, after) = rest.split_once("</template>").unwrap();
    assert!(
        after.trim_start().starts_with("<script type=\"module\""),
        "the boot script reads the template: {after}"
    );
    let links = |html: &str| -> Vec<String> {
        html.split("<link rel=\"modulepreload\" href=\"")
            .skip(1)
            .map(|l| l[..l.find('"').unwrap()].to_owned())
            .collect()
    };
    let entry = after.split("data-krate-page=\"").nth(1).unwrap();
    let entry = &entry[..entry.find('"').unwrap()];
    let (first, rest) = (links(head), links(rest));
    assert_eq!(first.len(), 6, "{head}");
    assert!(first.iter().any(|l| l == entry), "{head}");
    // Together they are what the page loads besides the boot script.
    let scripts = &out.pages.iter().find(|p| p.route == "/").unwrap().scripts;
    let all: Vec<String> = first.into_iter().chain(rest).collect();
    let want: Vec<String> = scripts[1..].iter().map(|s| format!("/docs/{s}")).collect();
    assert_eq!(all, want);

    let small = read(&cfg.out_dir, "one/index.html");
    assert!(!small.contains("data-krate-preload"), "{small}");
    assert!(small.contains("modulepreload"), "{small}");
}
