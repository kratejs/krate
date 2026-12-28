//! Go's island browser tests (packages/compiler/internal/build:
//! island_markers_test, islandcycle_test, islanddynamic_test,
//! island_pathname_browser_test, island_globals_browser_test), ported to
//! the Rust build: the same fixtures, served statically, checked for the
//! same behavior in the browser (`KRATE_BROWSER`, or Chromium under
//! `KRATE_REQUIRE_E2E=1`). Go's island markup (comments instead of host
//! elements) is not checked: the Rust build marks islands its own way.

use crate::react;

use std::path::Path;

use crate::common::*;
use krate_bundler::AppConfig;

/// A project with Preact, real React and fake-canvas (a react-reconciler
/// renderer) installed, and the runtime linked, built; None when the
/// browser checks do not run.
fn site(name: &str, files: &[(&str, &str)]) -> Option<(AppConfig, String, tempfile::TempDir)> {
    let browser = react::browser()?;
    assert!(
        runtime_built() && react::which("node"),
        "the runtime and Node are required"
    );
    let dir = browser_project(name);
    let root = dir.path();
    link_package(
        root,
        "preact",
        &krate_diag::paths::canonicalize(repo().join("examples/node_modules/preact")).unwrap(),
    );
    react::real_react(&root);
    link_package(root, "@krate/runtime", &repo().join("packages/runtime"));
    for (rel, text) in files {
        write(root, rel, text);
    }
    let cfg = config(root);
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    Some((cfg, browser, dir))
}

/// A step that waits until every island host on the page has mounted
/// (Go's waitHydrated).
const MOUNTED: &str = "[...document.querySelectorAll('krate-island')].every(h => h.__krateHandle)";

/// No page errors and no failed steps (hydration changes are allowed:
/// islands render in the browser).
fn assert_ok(r: &serde_json::Value) {
    for (path, v) in r.as_object().unwrap() {
        for key in ["errors", "failures"] {
            let empty = v[key].as_array().is_none_or(|a| a.is_empty());
            assert!(empty, "{path}: {key}: {}", v[key]);
        }
    }
}

fn js_files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "js") {
                out.push(std::fs::read_to_string(&p).unwrap());
            }
        }
    }
    out
}

const MARKER_PARTS: &str = r#""use client";
import { useState } from "react";
export function Card() {
  const [n, setN] = useState(0);
  return <section id="card" onClick={() => setN(n + 1)}>card {n}</section>;
}
export function Multi() {
  const [b, setB] = useState(false);
  return <><p id="a">a</p>{b ? <p id="b">b</p> : null}<button id="toggle-b" onClick={() => setB(!b)}>toggle</button></>;
}
export function Text() {
  const [n, setN] = useState(0);
  return <>{"text " + n}<button id="txt-btn" onClick={() => setN(n + 1)}>+</button></>;
}
export function Outer({ children }: { children: any }) {
  const [show, setShow] = useState(true);
  return <><button id="outer-toggle" onClick={() => setShow(!show)}>outer</button>{show ? <div id="wrap">{children}</div> : null}</>;
}
export function Inner() {
  const [n, setN] = useState(0);
  return <><button id="inner-a" onClick={() => setN(n + 1)}>{"inner " + n}</button>{n > 0 ? <i id="inner-extra">{"extra " + n}</i> : null}</>;
}"#;

fn markers_site(name: &str) -> Option<(AppConfig, String, tempfile::TempDir)> {
    site(
        name,
        &[
            ("src/components/parts.tsx", MARKER_PARTS),
            // As in Go: Server is async and declared in the page module; it
            // renders on the server, in the island's server children.
            (
                "src/pages/index.tsx",
                r#"import { Card, Multi, Text, Outer, Inner } from "../components/parts";
async function Server() { await Promise.resolve(); return <Inner />; }
export default async function Home() {
  await Promise.resolve();
  return <main>
    <div id="stack"><Card /><Multi /><span id="txt"><Text /></span><Outer><Server /></Outer><footer id="end">end</footer></div>
  </main>;
}"#,
            ),
        ],
    )
}

const WRAP: &str = "Array.from(document.querySelector('#wrap').querySelectorAll('[id]')).map(e => e.id + ':' + e.textContent).join(',')";

/// Go's TestBrowserIslandMarkers: islands with element, fragment and text
/// roots update in place among their server siblings, and an island in
/// another island's server children updates in place.
#[test]
fn islands_with_fragment_and_text_roots_update_in_place() {
    let Some((cfg, browser, _dir)) = markers_site("island-markers") else {
        return;
    };
    // Ids in document order under #stack at any depth (island hosts the
    // build adds have none), the nested island's own nodes aside.
    let order = "Array.from(document.querySelectorAll('#stack [id]')).map(e => e.id).filter(i => !['inner-a','inner-extra'].includes(i)).join(',')";
    let r = react::smoke(
        &cfg,
        &browser,
        serde_json::json!([{ "path": "/", "steps": [
            { "wait": "#inner-a" },
            { "until": MOUNTED },
            { "eval": order, "is": "card,a,toggle-b,txt,txt-btn,outer-toggle,wrap,end" },
            { "click": "#toggle-b" },
            { "eval": order, "is": "card,a,b,toggle-b,txt,txt-btn,outer-toggle,wrap,end" },
            { "click": "#toggle-b" },
            { "eval": order, "is": "card,a,toggle-b,txt,txt-btn,outer-toggle,wrap,end" },
            { "click": "#txt-btn" },
            { "text": "#txt", "is": "text 1+" },
            { "click": "#card" },
            { "text": "#card", "is": "card 1" },
            { "click": "#inner-a" },
            { "text": "#inner-extra", "is": "extra 1" },
            { "eval": WRAP, "is": "inner-a:inner 1,inner-extra:extra 1" },
            { "click": "#outer-toggle" },
            { "eval": "!document.querySelector('#wrap') && !document.querySelector('#inner-a')", "is": true },
            { "click": "#outer-toggle" },
            { "wait": "#inner-a" },
            { "eval": "document.querySelector('#stack').lastElementChild.id", "is": "end" },
        ]}]),
    );
    assert_ok(&r);
}

/// The rest of Go's TestBrowserIslandMarkers: an island in another
/// island's server children keeps its nodes and state when the outer
/// island hides and shows them again.
#[test]
fn a_nested_island_keeps_its_state_across_a_hide_and_show() {
    let Some((cfg, browser, _dir)) = markers_site("island-markers-keep") else {
        return;
    };
    let r = react::smoke(
        &cfg,
        &browser,
        serde_json::json!([{ "path": "/", "steps": [
            { "wait": "#inner-a" },
            { "until": MOUNTED },
            { "click": "#inner-a" },
            { "text": "#inner-extra", "is": "extra 1" },
            { "click": "#outer-toggle" },
            { "click": "#outer-toggle" },
            { "wait": "#inner-a" },
            { "until": MOUNTED },
            { "eval": WRAP, "is": "inner-a:inner 1,inner-extra:extra 1" },
            { "click": "#inner-a" },
            { "text": "#inner-extra", "is": "extra 2" },
        ]}]),
    );
    assert_ok(&r);
}

const COUNTLIB: &[(&str, &str)] = &[
    (
        "node_modules/countlib/package.json",
        r#"{"name":"countlib","version":"1.0.0","main":"index.js","peerDependencies":{"react":"^19.0.0"}}"#,
    ),
    (
        "node_modules/countlib/index.js",
        r#"import { useEffect, useState } from 'react';
export function useOnce(fn) {
  const [v, setV] = useState('0');
  useEffect(() => { setV(fn()); }, []);
  return v;
}
export function useAsync(fn) {
  const [v, setV] = useState('');
  useEffect(() => { fn().then(setV); }, []);
  return v;
}
"#,
    ),
    (
        "src/pages/index.tsx",
        r#"import Scene from '../components/Scene';
import Count from '../components/Count';
export default function Page() { return <main><h1>home</h1><Scene /><Count /></main>; }
"#,
    ),
];

/// Go's TestBrowserIslandCycleShared: a Preact island and a real-React
/// island reach one import cycle; it ships once and both islands count on
/// the same module state (1 and 2), with the cycle run in a valid order.
#[test]
fn islands_of_both_kinds_share_one_import_cycle() {
    let mut files = COUNTLIB.to_vec();
    files.extend([
        (
            "src/lib/a.ts",
            r#"import { fromB, B } from './b';
let count = 0;
export function bump() { return ++count; }
export function fromA() { return 'cycle-a-mark'.slice(6, 7); }
export const A = 'A' + fromB();
export const both = () => A + '|' + B;
"#,
        ),
        (
            "src/lib/b.ts",
            r#"import { fromA } from './a';
export function fromB() { return 'cycle-b-mark'.slice(6, 7); }
export const B = 'B' + fromA();
"#,
        ),
        (
            "src/components/Scene.tsx",
            r#"'use client';
import { useEffect, useState } from 'react';
import { Canvas, Rect } from 'fake-canvas';
import { bump, both } from '../lib/a';
export default function Scene() {
  const [n, setN] = useState('0');
  useEffect(() => { setN(bump() + '|' + both()); }, []);
  return <div><Canvas id="cv" width={20} height={20}><Rect x={0} y={0} w={5} h={5} fill="red" /></Canvas><p id="real">{n}</p></div>;
}
"#,
        ),
        (
            "src/components/Count.tsx",
            r#"import { useOnce } from 'countlib';
import { bump, both } from '../lib/a';
export default function Count() {
  const n = useOnce(() => bump() + '|' + both());
  return <p id="preact">{n}</p>;
}
"#,
        ),
    ]);
    let Some((cfg, browser, _dir)) = site("island-cycle", &files) else {
        return;
    };
    let js = js_files(&cfg.out_dir);
    for mark in ["cycle-a-mark", "cycle-b-mark", "++count"] {
        let n = js.iter().filter(|t| t.contains(mark)).count();
        assert_eq!(n, 1, "{mark} ships in {n} files");
    }
    let both = "[document.querySelector('#real').textContent, document.querySelector('#preact').textContent].sort().join(' ')";
    let r = react::smoke(
        &cfg,
        &browser,
        serde_json::json!([{ "path": "/", "steps": [
            { "wait": "#cv" },
            { "until": MOUNTED },
            { "contains": "#real", "has": "|" },
            { "contains": "#preact", "has": "|" },
            { "eval": both, "is": "1|Ab|Ba 2|Ab|Ba" },
        ]}]),
    );
    assert_ok(&r);
}

/// Go's TestBrowserIslandDynamicImportShared: both kinds of island import
/// the same module statically and through `import()`; the four calls count
/// 1 to 4 on one counter, and each module ships once.
#[test]
fn islands_share_modules_they_import_dynamically() {
    let run = r#"async () => {
  const first = next() + (BIG.length > 0 ? 0 : 1);
  const m = await import('../lib/lazy');
  return first + ',' + m.lazyNext();
}"#;
    let count = format!(
        r#"import {{ useAsync }} from 'countlib';
import {{ next }} from '../lib/counter';
import {{ BIG }} from '../lib/big';
const run = {run};
export default function Count() {{
  const v = useAsync(run);
  return <p id="preact">{{v}}</p>;
}}
"#
    );
    let scene = format!(
        r#"'use client';
import {{ useEffect, useState }} from 'react';
import {{ Canvas, Rect }} from 'fake-canvas';
import {{ next }} from '../lib/counter';
import {{ BIG }} from '../lib/big';
const run = {run};
export default function Scene() {{
  const [v, setV] = useState('');
  useEffect(() => {{ run().then(setV); }}, []);
  return <div><Canvas id="cv" width={{20}} height={{20}}><Rect x={{0}} y={{0}} w={{5}} h={{5}} fill="red" /></Canvas><p id="real">{{v}}</p></div>;
}}
"#
    );
    let big = format!(
        "export const BIG = 'big-module-mark:{}';\n",
        "0123456789".repeat(10000)
    );
    let mut files = COUNTLIB.to_vec();
    files.extend([
        (
            "src/lib/counter.ts",
            "let n = 0;\nexport const next = () => {\n  if (n < 0) throw new Error('lazy-counter-mark');\n  return ++n;\n};\n",
        ),
        ("src/lib/big.ts", big.as_str()),
        (
            "src/lib/lazy.ts",
            "import { next } from './counter';\nimport { BIG } from './big';\nexport const lazyNext = () => {\n  if (!BIG) throw new Error('lazy-module-mark');\n  return next();\n};\n",
        ),
        ("src/components/Count.tsx", count.as_str()),
        ("src/components/Scene.tsx", scene.as_str()),
    ]);
    let Some((cfg, browser, _dir)) = site("island-dynamic", &files) else {
        return;
    };
    let js = js_files(&cfg.out_dir);
    // lazy.ts's own check folds away (BIG is a known non-empty string);
    // the shared modules ship once.
    for mark in ["lazy-counter-mark", "big-module-mark"] {
        let n = js.iter().filter(|t| t.contains(mark)).count();
        assert_eq!(n, 1, "{mark} ships in {n} files");
    }
    let calls = "[document.querySelector('#real').textContent, document.querySelector('#preact').textContent].join(',').split(',').map(Number).sort().join(',')";
    let r = react::smoke(
        &cfg,
        &browser,
        serde_json::json!([{ "path": "/", "steps": [
            { "wait": "#cv" },
            { "until": MOUNTED },
            { "contains": "#real", "has": "," },
            { "contains": "#preact", "has": "," },
            { "eval": calls, "is": "1,2,3,4" },
        ]}]),
    );
    assert_ok(&r);
}

const ICONS: &[(&str, &str)] = &[
    (
        "node_modules/fake-icons/package.json",
        r#"{"name":"fake-icons","version":"1.0.0","main":"index.js","peerDependencies":{"react":"^19.0.0"}}"#,
    ),
    (
        "node_modules/fake-icons/index.js",
        "import * as React from 'react';\nexport function HomeIcon(props) { return React.createElement('svg', Object.assign({ viewBox: '0 0 4 4' }, props)); }\n",
    ),
];

/// Go's TestReactPackageIslandPathnameBrowser: a layout's client nav that
/// imports a React package (a Preact island) reads usePathname() of the
/// page it is on, on the server and in the browser, and renders once.
#[test]
fn a_preact_island_reads_the_pathname_of_its_page() {
    let mut files = ICONS.to_vec();
    files.extend([
        (
            "src/ui/Nav.tsx",
            r#"'use client';
import { usePathname } from '@krate/runtime';
import { HomeIcon } from 'fake-icons';
const links = ['/dash', '/dash/b'];
export default function Nav() {
  const pathname = usePathname();
  return <nav><HomeIcon className="icon" /><span id="pn">{pathname}</span>
    {links.map((href) => <a key={href} href={href} className={pathname === href ? 'active' : 'idle'}>{href}</a>)}</nav>;
}
"#,
        ),
        (
            "src/pages/dash/_layout.tsx",
            "import Nav from '../../ui/Nav';\nexport default function Layout({ children }: { children: any }) { return <div><Nav />{children}</div>; }\n",
        ),
        (
            "src/pages/dash/index.tsx",
            "export default function Home() { return <p>home</p>; }",
        ),
        (
            "src/pages/dash/b.tsx",
            "export default function B() { return <p>b</p>; }",
        ),
    ]);
    let Some((cfg, browser, _dir)) = site("island-pathname", &files) else {
        return;
    };
    let pages: Vec<serde_json::Value> = ["/dash", "/dash/b"]
        .iter()
        .map(|p| {
            serde_json::json!({ "path": format!("{p}/"), "steps": [
                { "wait": "#pn" },
            { "until": MOUNTED },
                { "text": "#pn", "is": p },
                { "eval": "[...document.querySelectorAll('nav a.active')].map(a => a.getAttribute('href'))", "is": [p] },
                { "count": "nav", "is": 1 },
                { "count": "nav svg", "is": 1 },
            ]})
        })
        .collect();
    let r = react::smoke(&cfg, &browser, serde_json::Value::Array(pages));
    assert_ok(&r);
}

/// Go's TestIslandLinkNavigatesClientSideBrowser: a `<Link>` rendered by
/// a Preact island navigates without loading a new document.
#[test]
fn a_link_in_a_preact_island_navigates_client_side() {
    let mut files = ICONS.to_vec();
    files.extend([
        (
            "src/components/Go.tsx",
            r#"'use client';
import { Link } from '@krate/runtime';
import { HomeIcon } from 'fake-icons';
export default function Go() { return <p><HomeIcon /><Link id="go" href="/two/">two</Link></p>; }
"#,
        ),
        (
            "src/pages/index.tsx",
            "import Go from '../components/Go';\nexport default function Home() { return <main><h1>one</h1><Go /></main>; }\n",
        ),
        (
            "src/pages/two.tsx",
            "export default function Two() { return <main><h1>two</h1></main>; }\n",
        ),
    ]);
    let Some((cfg, browser, _dir)) = site("island-link", &files) else {
        return;
    };
    let r = react::smoke(
        &cfg,
        &browser,
        serde_json::json!([{ "path": "/", "steps": [
            { "wait": "#go" },
            { "until": MOUNTED },
            { "eval": "document.querySelector('#go').hasAttribute('data-krate-link')", "is": true },
            { "eval": "(window.__mark = 1)", "is": 1 },
            { "click": "#go" },
            { "text": "h1", "is": "two" },
            { "eval": "location.pathname.replace(/\\/$/, '')", "is": "/two" },
            { "eval": "window.__mark === 1", "is": true },
        ]}]),
    );
    assert_ok(&r);
}

/// Go's TestIslandDOMImageConstructorBrowser: a Preact island that renders
/// `<Image>` and calls `new Image()` reaches the DOM constructor.
#[test]
fn a_preact_island_reaches_the_image_constructor() {
    let mut files = ICONS.to_vec();
    files.extend([
        (
            "src/ui/Probe.tsx",
            r#"'use client';
import { useEffect, useState } from 'react';
import { HomeIcon } from 'fake-icons';
export default function Probe() {
  const [made, setMade] = useState('waiting');
  useEffect(() => {
    const img = new Image();
    setMade(img instanceof HTMLImageElement ? 'constructor ok' : 'constructor wrong');
  }, []);
  return <p><HomeIcon /><span id="msg">{made}</span><Image src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" alt="pic" width={10} height={10} /></p>;
}
"#,
        ),
        (
            "src/pages/index.tsx",
            "import Probe from '../ui/Probe';\nexport default function Home() { return <main><Probe /></main>; }\n",
        ),
    ]);
    let Some((cfg, browser, _dir)) = site("island-image-ctor", &files) else {
        return;
    };
    let r = react::smoke(
        &cfg,
        &browser,
        serde_json::json!([{ "path": "/", "steps": [
            { "wait": "#msg" },
            { "until": MOUNTED },
            { "until": "document.querySelector('#msg').textContent !== 'waiting'" },
            { "text": "#msg", "is": "constructor ok" },
            { "count": "img", "is": 1 },
        ]}]),
    );
    assert_ok(&r);
}

/// A page inside a package's provider in a layout hydrates in place: the
/// nodes the browser painted stay, the page's own state and events work, its
/// islands share the provider's state, and the provider keeps that state
/// when the router changes the page.
#[test]
fn a_page_inside_a_package_provider_hydrates_in_place() {
    let files = [
        (
            "node_modules/box-lib/package.json",
            r#"{"name":"box-lib","version":"1.0.0","type":"module","main":"index.js"}"#,
        ),
        (
            "node_modules/box-lib/index.js",
            r#"import { createContext, createElement as h, useContext, useState } from 'react';
const Box = createContext(null);
export function BoxProvider({ children }) { const [n, setN] = useState(1); return h(Box.Provider, { value: { n, add: () => setN(n + 1) } }, h('div', { id: 'box' }, h('b', { id: 'n' }, n), children)); }
const Outer = createContext(0);
export function OuterProvider({ children }) { return h(Outer.Provider, { value: 1 }, children); }
export function useBox() { return useContext(Box); }
"#,
        ),
        (
            "src/parts/add.tsx",
            "'use client';\nimport { useBox } from 'box-lib';\nexport function Add() { const { n, add } = useBox(); return <button id=\"add\" onClick={add}>add to {n}</button>; }\n",
        ),
        (
            "src/pages/_layout.tsx",
            "import { BoxProvider, OuterProvider } from 'box-lib';\nimport { Head } from '@krate/runtime';\nexport default function App({ children }: any) { return <OuterProvider><Head><html lang=\"en\" /></Head><BoxProvider>{children}<footer id=\"foot\">foot</footer></BoxProvider></OuterProvider>; }\n",
        ),
        (
            "src/pages/index.tsx",
            "import { useState } from 'react';\nimport { Link } from '@krate/runtime';\nimport { Add } from '../parts/add';\nexport default function Home() { const [c, setC] = useState(0); return <main><h1 id=\"h1\">one</h1><button id=\"own\" onClick={() => setC(c + 1)}>own {c}</button>{c > 1 ? <i id=\"more\">more</i> : null}<Add /><Link id=\"go\" href=\"/two/\">two</Link><script dangerouslySetInnerHTML={{ __html: \"window.__painted = ['h1', 'own', 'add', 'foot'].map(i => document.getElementById(i)); window.__moved = []; new MutationObserver(l => l.forEach(m => m.removedNodes.forEach(n => { if (window.__painted.some(e => e && n.contains(e))) window.__moved.push(n.localName); }))).observe(document, { childList: true, subtree: true })\" }} /></main>; }\n",
        ),
        (
            "src/pages/two.tsx",
            "import { Add } from '../parts/add';\nexport default function Two() { return <main><h1 id=\"h1\">two</h1><Add /></main>; }\n",
        ),
    ];
    let Some((cfg, browser, _dir)) = site("island-provider-page", &files) else {
        return;
    };
    let html = std::fs::read_to_string(cfg.root.join("dist/index.html")).unwrap();
    assert!(html.contains("<h1 id=\"h1\">one</h1>"), "{html}");
    let r = react::smoke(
        &cfg,
        &browser,
        serde_json::json!([{ "path": "/", "steps": [
            { "wait": "#add" },
            { "until": MOUNTED },
            { "eval": "window.__painted.slice(0, 3).every(e => e && e.isConnected && e === document.getElementById(e.id))", "is": true },
            // A node that leaves and comes back starts its animations again.
            { "eval": "window.__moved.join()", "is": "" },
            { "eval": "document.querySelector('#box').innerHTML.includes('krate-slot:')", "is": false },
            { "click": "#own" },
            { "click": "#own" },
            { "text": "#own", "is": "own 2" },
            { "text": "#more", "is": "more" },
            { "eval": "[...document.querySelector('main').children].map(e => e.id).filter(Boolean).join()", "is": "h1,own,more,go" },
            { "click": "#add" },
            { "text": "#n", "is": "2" },
            { "text": "#add", "is": "add to 2" },
            { "click": "#go" },
            { "text": "h1", "is": "two" },
            { "until": MOUNTED },
            { "text": "#add", "is": "add to 2" },
            { "click": "#add" },
            { "text": "#n", "is": "3" },
            { "eval": "[...document.querySelector('#box').children].map(e => e.id || e.localName).join()", "is": "n,main,foot" },
        ]}]),
    );
    assert_ok(&r);
}
