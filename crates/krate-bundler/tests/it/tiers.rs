//! Runtime tier selection, the Rust counterparts of the Go suite's island
//! tests (internal/build/islands_bridge_test.go, realreact_test.go,
//! islandzod_test.go): a page of source components loads no Preact or
//! React, a compiled React package becomes a Preact island, a reconciler
//! library a real React island whose React chunk pages share, and zod is
//! tree shaken and shared by both kinds of island.
//!
//! The browser checks run with `KRATE_BROWSER=chromium` (under the shared
//! browser lock), like the other browser tests.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::common::*;
use krate_bundler::{AppConfig, Tier};

fn oracle(name: &str) -> PathBuf {
    krate_diag::paths::canonicalize(repo().join("packages/react-oracle/node_modules").join(name))
        .unwrap_or_else(|e| panic!("{name} is not installed (pnpm install): {e}"))
}

fn preact() -> PathBuf {
    krate_diag::paths::canonicalize(repo().join("examples/node_modules/preact"))
        .expect("preact in examples/node_modules (pnpm install)")
}

/// Go's setupIslandProject: Preact, and fake-lib, a compiled package built
/// against React (it imports react/jsx-runtime; its package.json does not
/// say so).
fn island_project(name: &str) -> (PathBuf, AppConfig) {
    let root = project(name);
    link_package(&root, "preact", &preact());
    write(
        &root,
        "node_modules/fake-lib/package.json",
        r#"{"name":"fake-lib","version":"1.0.0","main":"index.js"}"#,
    );
    write(
        &root,
        "node_modules/fake-lib/index.js",
        r#"import { jsx } from 'react/jsx-runtime';
import { useState } from 'react';
export function useThing() { return useState(1)[0]; }
export function Badge({ label }) { return jsx('span', { className: 'badge', children: label }); }
export function Counter() { const [n] = useState(7); return jsx('b', { className: 'counter', children: n }); }
"#,
    );
    let mut cfg = config(&root);
    cfg.minify = true;
    (root, cfg)
}

/// Go's realReactFixture: React, react-dom, react-reconciler and
/// fake-canvas, a renderer built on react-reconciler.
fn real_react(root: &Path, declare_reconciler: bool) {
    for n in ["react", "react-dom", "react-reconciler"] {
        link_package(root, n, &oracle(n));
    }
    let deps = if declare_reconciler {
        r#","dependencies":{"react-reconciler":"^0.33.0"}"#
    } else {
        ""
    };
    write(
        root,
        "node_modules/fake-canvas/package.json",
        &format!(
            r#"{{"name":"fake-canvas","version":"1.0.0","main":"index.js"{deps},"peerDependencies":{{"react":"^19.0.0"}}}}"#
        ),
    );
    write(root, "node_modules/fake-canvas/index.js", FAKE_CANVAS);
}

const FAKE_CANVAS: &str = r#"
import React from 'react';
import Reconciler from 'react-reconciler';
import { DefaultEventPriority } from 'react-reconciler/constants.js';
let priority = DefaultEventPriority;
const host = {
  supportsMutation: true, supportsPersistence: false, supportsHydration: false,
  isPrimaryRenderer: true, noTimeout: -1, scheduleTimeout: setTimeout, cancelTimeout: clearTimeout,
  supportsMicrotasks: true, scheduleMicrotask: queueMicrotask,
  createInstance(type, props) { return { type, props, children: [] }; },
  createTextInstance(text) { return { type: 'text', props: { text }, children: [] }; },
  appendInitialChild(p, c) { p.children.push(c); }, appendChild(p, c) { p.children.push(c); },
  appendChildToContainer(p, c) { p.children.push(c); },
  insertBefore(p, c, b) { p.children.splice(p.children.indexOf(b), 0, c); },
  insertInContainerBefore(p, c, b) { p.children.splice(p.children.indexOf(b), 0, c); },
  removeChild(p, c) { p.children.splice(p.children.indexOf(c), 1); },
  removeChildFromContainer(p, c) { p.children.splice(p.children.indexOf(c), 1); },
  clearContainer(p) { p.children = []; }, finalizeInitialChildren() { return false; },
  commitUpdate(i, t, o, n) { i.props = n; }, commitTextUpdate(i, o, n) { i.props = { text: n }; },
  shouldSetTextContent() { return false; }, getRootHostContext() { return {}; }, getChildHostContext(c) { return c; },
  getPublicInstance(i) { return i; }, prepareForCommit() { return null; }, resetAfterCommit(c) { c.draw(); },
  preparePortalMount() {}, detachDeletedInstance() {}, getInstanceFromNode() { return null; },
  beforeActiveInstanceBlur() {}, afterActiveInstanceBlur() {}, prepareScopeUpdate() {}, getInstanceFromScope() { return null; },
  setCurrentUpdatePriority(p) { priority = p; }, getCurrentUpdatePriority() { return priority; },
  resolveUpdatePriority() { return priority || DefaultEventPriority; },
  trackSchedulerEvent() {}, resolveEventType() { return null; }, resolveEventTimeStamp() { return -1.1; },
  shouldAttemptEagerTransition() { return false; }, requestPostPaintCallback() {},
  maySuspendCommit() { return false; }, maySuspendCommitOnUpdate() { return false; }, maySuspendCommitInSyncRender() { return false; },
  preloadInstance() { return true; }, startSuspendingCommit() {}, suspendInstance() {}, waitForCommitToBeReady() { return null; },
  NotPendingTransition: null, HostTransitionContext: React.createContext(null), resetFormInstance() {},
  bindToConsole(method, args) { return Function.prototype.bind.apply(console[method], [console].concat(args)); },
};
const reconciler = Reconciler(host);
export const Rect = 'rect';
export function Canvas({ id, width, height, children }) {
  const ref = React.useRef(null);
  const root = React.useRef(null);
  React.useEffect(() => {
    const ctx = ref.current.getContext('2d');
    const container = { children: [], draw() {
      ctx.clearRect(0, 0, width, height);
      for (const c of this.children) if (c.type === 'rect') { ctx.fillStyle = c.props.fill; ctx.fillRect(c.props.x, c.props.y, c.props.w, c.props.h); }
    } };
    root.current = reconciler.createContainer(container, 0, null, false, null, '', console.error, console.error, console.error, null);
    return () => reconciler.updateContainer(null, root.current, null, null);
  }, []);
  React.useEffect(() => { reconciler.updateContainer(children, root.current, null, null); });
  return React.createElement('canvas', { id, ref, width, height });
}
"#;

/// Go's realReactSceneFiles: a real-React island page (and a second one),
/// a reconciler tag used directly in a page, a Preact island page and a
/// page without islands.
fn scene_site(root: &Path) {
    write(
        root,
        "src/components/Scene.tsx",
        r#"import { useState } from 'react';
import { Canvas, Rect } from 'fake-canvas';
export default function Scene({ color }: { color: string }) {
  const [n, setN] = useState(1);
  return (
    <div>
      <button id="grow" onClick={() => setN(n + 1)}>grow {n}</button>
      <Canvas id="cv" width={60} height={20}><Rect x={n * 5} y={0} w={5} h={5} fill={color} /></Canvas>
    </div>
  );
}"#,
    );
    write(
        root,
        "src/pages/index.tsx",
        r#"import { createSignal } from '@krate/runtime';
import Scene from '../components/Scene';
export default function Page() {
  const [color, setColor] = createSignal('rgb(255, 0, 0)');
  return (
    <main>
      <h1>scene</h1>
      <button id="recolor" onClick={() => setColor('rgb(0, 0, 255)')}>recolor</button>
      <Scene client:fallback="Loading scene" color={color()} />
    </main>
  );
}"#,
    );
    write(
        root,
        "src/pages/second.tsx",
        r#"import Scene from '../components/Scene';
export default function Page() { return <main><Scene color="rgb(0, 255, 0)" /></main>; }"#,
    );
    write(
        root,
        "src/pages/direct.tsx",
        r#"import { Canvas, Rect } from 'fake-canvas';
export default function Page() { return <main><Canvas id="cv" width={20} height={20}><Rect x={0} y={0} w={5} h={5} fill="red" /></Canvas></main>; }"#,
    );
    write(
        root,
        "src/pages/badge.tsx",
        r#"import { Badge } from 'fake-lib';
export default function Page() { return <main><Badge label="plain" /></main>; }"#,
    );
    write(
        root,
        "src/pages/plain.tsx",
        "export default function Page() { return <main><h1>no islands</h1></main>; }",
    );
}

fn ready() -> bool {
    prerequisites(browser().is_some(), runtime_built(), which("node"))
}

fn prerequisites(required: bool, runtime: bool, node: bool) -> bool {
    if required {
        assert!(runtime, "packages/runtime is not built");
        assert!(node, "Node is required for SSR and browser tests");
    }
    if !runtime {
        eprintln!("skipped: packages/runtime is not built");
        return false;
    }
    true
}

#[test]
#[should_panic(expected = "packages/runtime is not built")]
fn required_browser_cannot_skip_missing_runtime() {
    prerequisites(true, false, true);
}

#[test]
#[should_panic(expected = "Node is required")]
fn required_browser_cannot_skip_missing_node() {
    prerequisites(true, true, false);
}

fn page<'o>(out: &'o krate_bundler::AppOutput, route: &str) -> &'o krate_bundler::BuiltPage {
    out.pages
        .iter()
        .find(|p| p.route == route)
        .unwrap_or_else(|| panic!("no page {route}"))
}

fn files_text(cfg: &AppConfig, files: &[String]) -> String {
    files
        .iter()
        .map(|f| read(&cfg.out_dir, f))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn source_page_loads_no_preact_or_react() {
    if !ready() {
        return;
    }
    let (root, cfg) = island_project("tier-source");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { useState, useEffect } from 'react';
export default function Page() {
  const [n, setN] = useState(0);
  useEffect(() => { document.title = 'n=' + n; }, [n]);
  return <main><button onClick={() => setN(n + 1)}>{n}</button></main>;
}"#,
    );
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let p = page(&out, "/");
    assert!(p.islands.is_empty() && p.island_scripts.is_empty());
    assert!(out.islands.is_none(), "no island bundle");
    let js = files_text(&cfg, &p.scripts);
    assert!(!js.contains("preact") && !js.contains("__CLIENT_INTERNALS"));
    let html = read(&cfg.out_dir, "index.html");
    assert!(!html.contains("krate-island"));
}

#[test]
fn compiled_react_package_is_a_preact_island() {
    if !ready() {
        return;
    }
    let (root, cfg) = island_project("tier-preact");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createSignal } from '@krate/runtime';
import { Badge } from 'fake-lib';
export default function Page() {
  const [label, setLabel] = createSignal('hello');
  return (
    <div>
      <Badge {...{label: label()}} onClick={setLabel} />
      <button id="bye" onClick={() => setLabel('bye')}>x</button>
    </div>
  );
}"#,
    );
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let p = page(&out, "/");
    assert_eq!(p.islands.get(&Tier::Preact), Some(&1));
    assert!(!p.islands.contains_key(&Tier::React));
    // The page's own scripts bundle no Preact; the island's do.
    let modules = |b: &krate_bundler::BundleOutput, files: &[String]| -> Vec<String> {
        files
            .iter()
            .filter_map(|f| b.file(f))
            .flat_map(|f| f.modules.iter().cloned())
            .collect()
    };
    let page_modules = modules(&out.client, &p.scripts);
    assert!(
        !page_modules.iter().any(|m| m.contains("/preact/")),
        "the Krate chunks bundle no Preact: {page_modules:?}"
    );
    let island_modules = modules(out.islands.as_ref().unwrap(), &p.island_scripts);
    assert!(island_modules.iter().any(|m| m.contains("/preact/")));
    assert!(!island_modules.iter().any(|m| m.contains("/react-dom/")));
    // Server-rendered in place (when Node is available).
    let html = read(&cfg.out_dir, "index.html");
    assert!(html.contains("<krate-island"), "{html}");
    if which("node") {
        assert!(
            html.contains("data-ssr=\"\"><span class=\"badge\">hello</span></krate-island>"),
            "{html}"
        );
    }
    if let Some(b) = browser() {
        let r = smoke(
            &cfg,
            &b,
            serde_json::json!([{ "path": "/", "steps": [
                { "text": ".badge", "is": "hello" },
                { "click": "#bye" },
                { "text": ".badge", "is": "bye" },
                { "count": "[data-krate-island-error]", "is": 0 }
            ]}]),
        );
        assert_clean(&r);
    }
}

/// An island in a list row takes its props from the row, and one in a
/// condition from what the condition guards: when the row or the content goes,
/// its props are not read once more.
#[test]
fn an_island_that_goes_does_not_read_its_props_again() {
    if !ready() {
        return;
    }
    let (root, cfg) = island_project("tier-dropped");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createMemo, createSignal } from '@krate/runtime';
import { Badge } from 'fake-lib';
export default function Page() {
  const [n, setN] = createSignal(3);
  const [user, setUser] = createSignal<{ name: string } | null>({ name: 'ann' });
  const rows = createMemo(() => ['a', 'b', 'c'].slice(3 - n()));
  return (
    <main>
      <ul>{rows().map((r, i) => <li key={r}><Badge label={i > 0 ? rows()[i - 1].toUpperCase() + r : r} /></li>)}</ul>
      <p>{user() ? <Badge label={user()!.name} /> : null}</p>
      <button id="less" onClick={() => { setUser(null); setN(1); }}>less</button>
      <button id="more" onClick={() => { setUser({ name: 'bob' }); setN(3); }}>more</button>
    </main>
  );
}"#,
    );
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let Some(b) = browser() else {
        return;
    };
    let mut steps = vec![serde_json::json!({ "text": "ul", "is": "aAbBc" })];
    for _ in 0..2 {
        steps.extend([
            serde_json::json!({ "click": "#less" }),
            serde_json::json!({ "text": "ul", "is": "c" }),
            serde_json::json!({ "text": "p", "is": "" }),
            serde_json::json!({ "click": "#more" }),
            serde_json::json!({ "text": "ul", "is": "aAbBc" }),
            serde_json::json!({ "text": "p", "is": "bob" }),
        ]);
    }
    let r = smoke(
        &cfg,
        &b,
        serde_json::json!([{ "path": "/", "steps": steps }]),
    );
    assert_clean(&r);
}

/// Preact numbers useId() from P0-0 in every root: each island root takes
/// a mask of its own (the island and the use's ordinal) on the server and
/// while hydrating, so two islands never repeat an id and the ids survive
/// hydration.
#[test]
fn preact_islands_do_not_repeat_use_ids() {
    if !ready() {
        return;
    }
    let (root, cfg) = island_project("tier-preact-ids");
    write(
        &root,
        "node_modules/id-lib/package.json",
        r#"{"name":"id-lib","version":"1.0.0","main":"index.js"}"#,
    );
    write(
        &root,
        "node_modules/id-lib/index.js",
        r#"import { jsx, jsxs } from 'react/jsx-runtime';
import { useId } from 'react';
export function Field({ label }) {
  const id = useId();
  return jsxs('p', { children: [jsx('label', { htmlFor: id, children: label }), jsx('input', { id })] });
}
export function Other() { const id = useId(); return jsx('output', { id, children: 'o' }); }
"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { Field, Other } from 'id-lib';
export default function Page() {
  return (
    <main>
      <Field label="a" />
      <section><Other /></section>
      <Field label="b" />
    </main>
  );
}"#,
    );
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "index.html");
    let ids: Vec<&str> = html
        .split(" id=\"")
        .skip(1)
        .filter_map(|t| t.split('"').next())
        .filter(|id| *id != "root")
        .collect();
    if which("node") {
        assert_eq!(ids.len(), 3, "{html}");
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 3, "ids repeat: {ids:?}");
    }
    if let Some(b) = browser() {
        let r = smoke(
            &cfg,
            &b,
            serde_json::json!([{ "path": "/", "steps": [
                { "eval": "[...document.querySelectorAll('input,output')].map((e) => e.id).join(' ')", "is": ids.join(" ") },
                { "eval": "[...document.querySelectorAll('label')].every((l) => document.getElementById(l.htmlFor)?.tagName === 'INPUT')", "is": true },
                { "count": "[data-krate-island-error]", "is": 0 }
            ]}]),
        );
        assert_clean(&r);
    }
}

#[test]
fn reconciler_library_is_a_real_react_island() {
    if !ready() {
        return;
    }
    let (root, cfg) = island_project("tier-react");
    real_react(&root, true);
    scene_site(&root);
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code.as_str().starts_with("KR8")),
        "{:#?}",
        out.diagnostics
    );
    let index = page(&out, "/");
    assert_eq!(index.islands.get(&Tier::React), Some(&1));
    let html = read(&cfg.out_dir, "index.html");
    assert!(
        html.contains("<krate-island") && html.contains("Loading scene"),
        "{html}"
    );
    // Real React and the reconciler are bundled; no Preact library code in a
    // React island's scripts (context-keys.js mentions the `'preact'` world
    // label for cross-island context lookup, so check for Preact's runtime).
    let react_js = files_text(&cfg, &index.island_scripts);
    for want in [
        "__CLIENT_INTERNALS_DO_NOT_USE_OR_WARN_USERS_THEY_CANNOT_UPGRADE",
        "createContainer",
    ] {
        assert!(react_js.contains(want), "missing {want}");
    }
    for forbid in [
        "preact/compat",
        "preact/hooks",
        "toChildArray",
        "mountPreact",
    ] {
        assert!(
            !react_js.contains(forbid),
            "a real-React island loads no Preact ({forbid} found)"
        );
    }
    // Pages with React islands share the React chunk.
    let second = page(&out, "/second/");
    let direct = page(&out, "/direct/");
    let shared: Vec<&String> = index
        .island_scripts
        .iter()
        .filter(|f| second.island_scripts.contains(f) && direct.island_scripts.contains(f))
        .collect();
    assert!(
        shared
            .iter()
            .any(|f| read(&cfg.out_dir, f).contains("__CLIENT_INTERNALS")),
        "one React chunk for all pages: {:?} / {:?}",
        index.island_scripts,
        second.island_scripts
    );
    assert_ne!(
        index.island_scripts[0], second.island_scripts[0],
        "own entries"
    );
    // A Preact island elsewhere keeps the alias; pages without React
    // islands load none of React.
    let badge = page(&out, "/badge/");
    assert_eq!(badge.islands.get(&Tier::Preact), Some(&1));
    let badge_js = files_text(&cfg, &badge.island_scripts);
    assert!(!badge_js.contains("__CLIENT_INTERNALS"));
    for p in [badge, page(&out, "/plain/")] {
        for f in p.scripts.iter().chain(&p.island_scripts) {
            assert!(
                !index.island_scripts.contains(f) || badge.island_scripts.contains(f),
                "{} loads a React chunk ({f})",
                p.route
            );
            assert!(!read(&cfg.out_dir, f).contains("__CLIENT_INTERNALS"));
        }
    }
    if let Some(b) = browser() {
        let r = smoke(
            &cfg,
            &b,
            serde_json::json!([
                { "path": "/", "steps": [
                    { "wait": "#cv" },
                    { "text": "#grow", "is": "grow 1" },
                    { "click": "#grow" },
                    { "text": "#grow", "is": "grow 2" },
                    { "click": "#recolor" },
                    { "until": "Array.from(document.getElementById('cv').getContext('2d').getImageData(10, 1, 1, 1).data).join() === '0,0,255,255'" }
                ]},
                { "path": "/direct/", "steps": [{ "wait": "#cv" }] },
                { "path": "/badge/", "steps": [{ "text": ".badge", "is": "plain" }] }
            ]),
        );
        assert_clean(&r);
    }
}

#[test]
fn react_islands_config_runs_a_package_on_real_react() {
    if !ready() {
        return;
    }
    let (root, mut cfg) = island_project("tier-config");
    real_react(&root, false);
    scene_site(&root);
    cfg.react_islands = vec!["fake-canvas".into()];
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let index = page(&out, "/");
    assert_eq!(index.islands.get(&Tier::React), Some(&1));
    assert!(files_text(&cfg, &index.island_scripts).contains("__CLIENT_INTERNALS"));
}

#[test]
fn reconciler_pulled_into_a_preact_island_names_react_islands() {
    if !ready() {
        return;
    }
    let (root, cfg) = island_project("tier-wrapped");
    real_react(&root, true);
    write(
        &root,
        "node_modules/wrap-canvas/package.json",
        r#"{"name":"wrap-canvas","version":"1.0.0","main":"index.js","peerDependencies":{"react":"^19.0.0"}}"#,
    );
    write(
        &root,
        "node_modules/wrap-canvas/index.js",
        "import { Canvas } from 'fake-canvas';\nimport { createElement } from 'react';\nexport function Wrapped(props) { return createElement(Canvas, props); }\n",
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import { Wrapped } from 'wrap-canvas';\nexport default function Page() { return <main><Wrapped id=\"cv\" width={20} height={20} /></main>; }",
    );
    let err = build(&cfg).expect_err("a reconciler on Preact must fail");
    assert!(
        err.iter().any(|d| d.hint.contains("react: { islands:")),
        "{err:#?}"
    );
}

/// Go's zodIslandProject.
fn zod_project(name: &str, both: bool) -> (PathBuf, AppConfig) {
    let (root, cfg) = island_project(name);
    link_package(&root, "zod", &oracle("zod"));
    real_react(&root, true);
    write(
        &root,
        "node_modules/countlib/package.json",
        r#"{"name":"countlib","version":"1.0.0","main":"index.js","peerDependencies":{"react":"^19.0.0"}}"#,
    );
    write(
        &root,
        "node_modules/countlib/index.js",
        "import { useEffect, useState } from 'react';\nexport function useOnce(fn) {\n  const [v, setV] = useState('0');\n  useEffect(() => { setV(fn()); }, []);\n  return v;\n}\n",
    );
    write(
        &root,
        "src/components/Name.tsx",
        "import { useOnce } from 'countlib';\nimport { z } from 'zod';\nconst name = z.string().min(2);\nexport default function Name() {\n  const v = useOnce(() => name.parse('ok') + '|' + name.safeParse(7).success);\n  return <p id=\"preact\">{v}</p>;\n}\n",
    );
    let mut page = "import Name from '../components/Name';\nexport default function Page() { return <main><h1>home</h1><Name /></main>; }\n".to_owned();
    if both {
        write(
            &root,
            "src/components/Scene.tsx",
            "'use client';\nimport { useEffect, useState } from 'react';\nimport { Canvas, Rect } from 'fake-canvas';\nimport { z } from 'zod';\nexport default function Scene() {\n  const [v, setV] = useState('0');\n  useEffect(() => { setV(z.string().parse('ok') + '|' + z.string().safeParse(7).success); }, []);\n  return (\n    <div>\n      <Canvas id=\"cv\" width={20} height={20}><Rect x={0} y={0} w={5} h={5} fill=\"red\" /></Canvas>\n      <p id=\"real\">{v}</p>\n    </div>\n  );\n}\n",
        );
        page = "import Name from '../components/Name';\nimport Scene from '../components/Scene';\nexport default function Page() { return <main><h1>home</h1><Name /><Scene /></main>; }\n".to_owned();
    }
    write(&root, "src/pages/index.tsx", &page);
    (root, cfg)
}

#[test]
fn island_zod_is_tree_shaken_and_shared() {
    if !ready() {
        return;
    }
    for both in [false, true] {
        let (_root, cfg) = zod_project(if both { "zod-both" } else { "zod-one" }, both);
        let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
        let islands = out.islands.as_ref().expect("island bundle");
        let mut holders = Vec::new();
        for f in &islands.files {
            let text = String::from_utf8_lossy(&f.contents);
            for locale in ["hodnota", "elementos"] {
                assert!(!text.contains(locale), "{} ships a zod locale", f.path);
            }
            if text.contains("$ZodString") {
                let gz = gzip_len(&f.contents);
                assert!(gz < 40 * 1024, "{} holds zod: {gz} bytes gzipped", f.path);
                holders.push(f.path.clone());
            }
        }
        assert!(!holders.is_empty(), "no chunk holds zod");
        if both {
            assert_eq!(
                holders.len(),
                1,
                "zod once, shared by both kinds: {holders:?}"
            );
            let p = page(&out, "/");
            assert_eq!(p.islands.get(&Tier::Preact), Some(&1));
            assert_eq!(p.islands.get(&Tier::React), Some(&1));
            if let Some(b) = browser() {
                let r = smoke(
                    &cfg,
                    &b,
                    serde_json::json!([{ "path": "/", "steps": [
                        { "wait": "#cv" },
                        { "text": "#real", "is": "ok|false" },
                        { "text": "#preact", "is": "ok|false" }
                    ]}]),
                );
                assert_clean(&r);
            }
        }
    }
}

fn gzip_len(bytes: &[u8]) -> usize {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(bytes).unwrap();
    e.finish().unwrap().len()
}

fn which(cmd: &str) -> bool {
    std::process::Command::new(cmd)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// The browser to run the checks in, from KRATE_BROWSER.
fn browser() -> Option<String> {
    std::env::var("KRATE_BROWSER")
        .ok()
        .map(|b| b.trim().to_lowercase())
        .filter(|b| !b.is_empty())
        .or_else(|| {
            (std::env::var("KRATE_REQUIRE_E2E").as_deref() == Ok("1"))
                .then(|| "chromium".to_owned())
        })
}

/// Runs scripts/smoke.mjs on the built app.
fn smoke(cfg: &AppConfig, browser: &str, pages: serde_json::Value) -> serde_json::Value {
    let dir = cfg.root.join(".smoke");
    std::fs::create_dir_all(&dir).unwrap();
    let plan = dir.join("plan.json");
    let out = dir.join("out.json");
    std::fs::write(
        &plan,
        serde_json::json!({ "root": cfg.out_dir, "browser": browser, "pages": pages }).to_string(),
    )
    .unwrap();
    let status = std::process::Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/smoke.mjs"))
        .arg(&plan)
        .arg(&out)
        .status()
        .expect("node");
    assert!(status.success(), "smoke.mjs failed");
    serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap()
}

fn assert_clean(r: &serde_json::Value) {
    for (path, v) in r.as_object().unwrap() {
        for key in ["errors", "failures", "created", "removed", "attrs"] {
            let empty = v
                .get(key)
                .and_then(|x| x.as_array())
                .is_none_or(|a| a.is_empty());
            assert!(empty, "{path}: {key}: {}", v[key]);
        }
    }
}

#[test]
fn deferred_islands_wait_for_their_trigger() {
    let Some(browser) = browser() else { return };
    assert!(ready());
    let (root, cfg) = island_project("tier-delay");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { Badge } from 'fake-lib';
import { useState } from 'react';
export default function Page() {
  const [label, set] = useState('before');
  return <main>
    <button id="update" onClick={() => set('after')}>change</button>
    <div id="idle"><Badge client:idle label={label} /></div>
    <div style={{height: 4000}} />
    <div id="visible"><Badge client:visible label={label} /></div>
  </main>;
}"#,
    );
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let result = smoke(
        &cfg,
        &browser,
        serde_json::json!([{"path":"/","holdIdle":true,"steps":[
            {"click":"#update"},
            {"text":"#idle .badge","is":"before"},
            {"text":"#visible .badge","is":"before"},
            {"eval":"window.releaseIdle()","is":true},
            {"text":"#idle .badge","is":"after"},
            {"text":"#visible .badge","is":"before"},
            {"eval":"document.querySelector('#visible').scrollIntoView(), true","is":true},
            {"text":"#visible .badge","is":"after"}
        ]}]),
    );
    assert_clean(&result);
}
#[test]
fn direct_package_hook_reports_the_imported_name() {
    let (root, cfg) = island_project("tier-hook");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { useThing as read } from 'fake-lib';
export default function Page() { const n = read(); return <p>{n}</p>; }"#,
    );
    let diagnostics = match build(&cfg) {
        Ok(out) => out.diagnostics,
        Err(errors) => errors,
    };
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code.as_str() == "KR8011" && d.message.contains("useThing")),
        "{diagnostics:?}"
    );
}

#[test]
fn router_preserves_layout_island_through_navigation_and_back() {
    let Some(browser) = browser() else { return };
    assert!(ready());
    let (root, cfg) = island_project("tier-navigation");
    write(
        &root,
        "node_modules/fake-lib/index.js",
        r#"import { jsx } from 'react/jsx-runtime';
import { useState } from 'react';
export function Counter() {
  const [n,set] = useState(0);
  return jsx('button', { id: 'keep', onClick: () => set(n+1), children: n });
}"#,
    );
    write(
        &root,
        "src/pages/_layout.tsx",
        r#"import { Counter } from 'fake-lib';
export default function Layout(children) {return <main><Counter />{children}</main>}"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"export default function Page(){return <a id="next" href="/other/">next</a>}"#,
    );
    write(
        &root,
        "src/pages/other.tsx",
        r#"export default function Page(){return <p id="other">other</p>}"#,
    );
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let result = smoke(
        &cfg,
        &browser,
        serde_json::json!([{"path":"/","steps":[
            {"click":"#keep"},{"text":"#keep","is":"1"},
            {"eval":"window.first = document.getElementById('keep'), true","is":true},
            {"click":"#next"},{"wait":"#other"},
            {"eval":"window.first === document.getElementById('keep')","is":true},
            {"text":"#keep","is":"1"},
            {"eval":"history.back(), true","is":true},{"wait":"#next"},
            {"click":"#keep"},{"text":"#keep","is":"2"}
        ]}]),
    );
    assert_clean(&result);
}

fn check_orders(name: &str, files: &[(&str, &str)], cases: [(&str, Tier); 2]) {
    let root = project(name);
    for &(path, source) in files {
        write(&root, path, source);
    }
    for threads in [1, 4] {
        for first in 0..2 {
            let analyzer =
                krate_bundler::tiers::TierAnalyzer::new(krate_frontend::Resolver::new(), vec![]);
            std::thread::scope(|scope| {
                for i in 0..threads {
                    let check = &analyzer;
                    let root = &root;
                    scope.spawn(move || {
                        for j in 0..2 {
                            let (path, want) = cases[(first + i + j) % 2];
                            assert_eq!(
                                check.tier_of_target(root.join(path).to_str().unwrap()),
                                want,
                                "{path}"
                            );
                        }
                    });
                }
            });
        }
    }
}

#[test]
fn motion_hooks_require_both_a_client_boundary_and_an_island_adapter() {
    let root = project("motion-tiers");
    write(
        &root,
        "node_modules/@krate/motion/package.json",
        r#"{"name":"@krate/motion","exports":{".":"./index.ts","./island":"./island.ts"}}"#,
    );
    write(&root, "node_modules/@krate/motion/index.ts", "export {}");
    for (file, source) in [
        (
            "client.ts",
            "'use client'; import {useTransform as map} from '@krate/motion'",
        ),
        (
            "element.ts",
            "'use client'; import {motion} from '@krate/motion'",
        ),
        ("native.ts", "import {useTransform} from '@krate/motion'"),
        (
            "engine.ts",
            "'use client'; import {animate, type useTransform} from '@krate/motion'",
        ),
    ] {
        write(&root, file, source);
    }
    for expected in [Tier::Krate, Tier::Preact] {
        if expected == Tier::Preact {
            write(&root, "node_modules/@krate/motion/island.ts", "export {}");
        }
        let analyzer =
            krate_bundler::tiers::TierAnalyzer::new(krate_frontend::Resolver::new(), vec![]);
        let tier = |file: &str| analyzer.tier_of_target(root.join(file).to_str().unwrap());
        assert_eq!(tier("client.ts"), expected);
        assert_eq!(tier("element.ts"), expected);
        assert_eq!(tier("native.ts"), Tier::Krate);
        assert_eq!(tier("engine.ts"), Tier::Krate);
    }
}

#[test]
fn package_subpaths_are_independent() {
    check_orders(
        "subpaths",
        &[
            ("node_modules/pkg/package.json", r#"{"name":"pkg"}"#),
            ("node_modules/pkg/utils.js", "export const x=1"),
            ("node_modules/pkg/Button.js", "import 'react/jsx-runtime'"),
            ("node_modules/pkg/index.js", "export * from './Button.js'"),
        ],
        [
            ("node_modules/pkg/utils.js", Tier::Krate),
            ("node_modules/pkg/index.js", Tier::Preact),
        ],
    );
}

#[test]
fn cycle_propagates_react_in_either_order() {
    check_orders(
        "tier-cycle",
        &[
            ("a.js", "import './b.js'; import '@react-three/fiber'"),
            ("b.js", "import './a.js'"),
            (
                "node_modules/@react-three/fiber/package.json",
                r#"{"name":"@react-three/fiber","main":"index.js"}"#,
            ),
            ("node_modules/@react-three/fiber/index.js", "export {}"),
        ],
        [("a.js", Tier::React), ("b.js", Tier::React)],
    );
}

#[test]
fn island_import_liveness_and_attribute_order() {
    let (root, _) = island_project("tier-extract");
    let path = root.join("page.tsx");
    let tiers = krate_bundler::TierAnalyzer::new(krate_frontend::Resolver::new(), vec![]);
    let extract = |src| krate_bundler::islands::extract(path.to_str().unwrap(), src, &tiers);
    let result = extract(
        "import 'fake-lib';import {Badge, DEFAULT_LABEL} from 'fake-lib'; export default () => <Badge label={DEFAULT_LABEL}/>",
    );
    let page = result.code.unwrap();
    assert!(
        page.contains("import 'fake-lib'")
            && page.contains("DEFAULT_LABEL")
            && !page.contains("Badge")
            && page.matches("DEFAULT_LABEL").count() == 2,
        "{page}"
    );
    let result = extract(
        "import {Widget, Icon} from 'fake-lib'; export default () => <Widget a={first()} icon={<Icon b={second()}/>} {...last()} />",
    );
    let island = &result.islands[0].source;
    assert!(
        island.find("first()").unwrap() < island.find("second()").unwrap()
            && island.find("second()").unwrap() < island.find("last()").unwrap(),
        "{island}"
    );
}

#[test]
fn history_cancels_stale_fetch_and_restores_scroll_and_focus() {
    let Some(browser) = browser() else { return };
    assert!(ready());
    let (root, cfg) = island_project("tier-history");
    write(
        &root,
        "src/pages/index.tsx",
        // A counter on each page: the router ships with a page entry (a
        // page without client work loads no JS, as in Go).
        r#"import { createSignal } from '@krate/runtime';
export default function Page(){const [n,setN]=createSignal(0);return <main><a id="next" style="position:fixed;top:0" href="/other/">next</a><button type="button" onClick={()=>setN(n()+1)}>{n()}</button><div style="height:3000px">a</div></main>}"#,
    );
    write(
        &root,
        "src/pages/other.tsx",
        r#"import { createSignal } from '@krate/runtime';
export default function Page(){const [n,setN]=createSignal(0);return <main><h1 id="other">other</h1><a href="/other/#end" id="jump">jump</a><button type="button" onClick={()=>setN(n()+1)}>{n()}</button><div style="height:3000px">b</div><p id="end" tabIndex={-1}>end</p></main>}"#,
    );
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let result = smoke(
        &cfg,
        &browser,
        serde_json::json!([{"path":"/","steps":[
            {"eval":"scrollTo(0,420),scrollY","is":420},
            {"click":"#next"},{"wait":"#other"},
            {"eval":"[scrollY,document.activeElement.localName]","is":[0,"main"]},
            {"eval":"scrollTo(0,720),scrollY","is":720},
            {"eval":r#"(async () => {
          const original = window.fetch;
          const started = new Promise(resolve => {
            window.fetch = async url => {
              const response = await original(url);
              await new Promise(release => { window.release = release; resolve(); });
              return response;
            };
          });
          history.back();
          await started;
          window.fetch = original;
          await new Promise(resolve => {
            addEventListener('popstate',resolve,{once:true});
            history.forward();
          });
          window.release();
          await new Promise(resolve => setTimeout(resolve,150));
          return [location.pathname,!!document.querySelector('#other'),scrollY];
        })()"#,"is":["/other/",true,720]},
            {"eval":"history.back(),true","is":true},{"wait":"#next"},
            {"eval":"scrollY","is":420},
            {"eval":"history.forward(),true","is":true},{"wait":"#other"},
            {"eval":"scrollY","is":720},
            {"eval":"document.querySelector('#jump').click(),location.hash","is":"#end"},
            {"eval":"document.activeElement.id","is":"end"},
            {"eval":"document.getElementById('end').getBoundingClientRect().bottom<=innerHeight","is":true},
            {"eval":"history.back(),true","is":true},
            {"eval":"new Promise(resolve=>setTimeout(()=>resolve(scrollY),100))","is":720},
            {"eval":"sessionStorage.entry = history.state.krateEntry, true","is":true},
            {"reload":true},
            {"eval":"String(history.state.krateEntry) === sessionStorage.entry","is":true},
            {"eval":"new Promise(resolve => { addEventListener('popstate', () => resolve(history.state.krateEntry > Number(sessionStorage.entry)), { once: true }); history.forward(); })","is":true},
            {"eval":"sessionStorage.entry = history.state.krateEntry, document.querySelector('#jump').click(), history.state.krateEntry > Number(sessionStorage.entry)","is":true}
        ]}]),
    );
    assert_clean(&result);
}

#[test]
fn mixed_island_props_keep_spread_precedence_in_chromium() {
    let Some(browser) = browser() else { return };
    assert!(ready());
    let (root, cfg) = island_project("tier-props");
    write(
        &root,
        "node_modules/fake-lib/index.js",
        r#"import {jsx} from 'react/jsx-runtime';
export const DEFAULT_LABEL='label';
export function Badge({label}) {return jsx('span',{id:'badge',children:label});}
export function Widget({icon}) {return jsx('span',{id:'widget',children:icon});}
export function Icon(){return jsx('b',{children:'icon'});}"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import {Badge,DEFAULT_LABEL,Widget,Icon} from 'fake-lib';
export default function Page(){
    const overrides={icon:'spread'};
    return <main><Badge label={DEFAULT_LABEL}/><Widget icon={<Icon/>} {...overrides}/></main>;
}"#,
    );
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let result = smoke(
        &cfg,
        &browser,
        serde_json::json!([{"path":"/","steps":[
            {"text":"#badge","is":"label"},{"text":"#widget","is":"spread"}
        ]}]),
    );
    assert_clean(&result);
}

#[test]
fn adjacent_island_tiers_keep_server_nodes_and_receive_signal_updates() {
    let Some(browser) = browser() else { return };
    assert!(ready());
    let (root, cfg) = island_project("tier-adoption");
    real_react(&root, true);
    scene_site(&root);
    write(
        &root,
        "src/pages/index.tsx",
        r#"import {createSignal} from '@krate/runtime';
import {Badge} from 'fake-lib';
import Scene from '../components/Scene';
export default function Page(){
    const [label, setLabel] = createSignal('red');
    return <main>
        <button id="change" onClick={() => setLabel('blue')}>{label()}</button>
        <Badge label={label()} />
        <Scene color={label()} />
        <output>{label()}</output>
    </main>;
}"#,
    );
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let result = smoke(
        &cfg,
        &browser,
        serde_json::json!([{"path":"/","steps":[
            {"wait":"#cv"},
            {"eval":"['#change','.badge','krate-island','output'].every(s => document.querySelector(s).__kServer === 1)","is":true},
            {"text":".badge","is":"red"},
            {"click":"#change"},
            {"text":".badge","is":"blue"},
            {"text":"output","is":"blue"},
            {"until":"Array.from(document.querySelector('#cv').getContext('2d').getImageData(6,1,1,1).data).join() === '0,0,255,255'"}
        ]}]),
    );
    assert_clean(&result);
}

#[test]
fn recovered_boundary_retries_children_in_the_browser() {
    if !ready() {
        return;
    }
    let root = project("retry-boundary");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import {Component} from 'react';
class Boundary extends Component {
  state = {failed: false};
  static getDerivedStateFromError(error) {return {failed:error.message}}
  render() {return this.state.failed ? <b>{this.state.failed}</b> : this.props.children}
}
function Child(){if(typeof window === 'undefined') throw new Error('private build message'); return <strong>ready</strong>}
export default function Page(){return <main><Boundary><Child/></Boundary><i>after</i></main>}"#,
    );
    let cfg = config(&root);
    build(&cfg).unwrap();
    let html = read(&root, "dist/index.html");
    assert!(html.contains("<b>Server render failed</b>"), "{html}");
    assert!(
        !html.contains("private") && !html.contains("build%20message"),
        "{html}"
    );
    if let Some(browser) = browser() {
        let result = smoke(
            &cfg,
            &browser,
            serde_json::json!([{"path":"/","steps":[
                {"text":"main strong","is":"ready"}, {"text":"main i","is":"after"},
                {"eval":"document.querySelector('main i').__kServer", "is":1}
            ]}]),
        );
        assert_eq!(
            result["/"]["created"],
            serde_json::json!(["<strong>"]),
            "{result}"
        );
        assert_eq!(
            result["/"]["removed"],
            serde_json::json!(["<b>"]),
            "{result}"
        );
        for key in ["errors", "failures", "attrs"] {
            assert_eq!(result["/"][key], serde_json::json!([]), "{result}");
        }
    }
}

#[test]
fn metadata_respects_noscript_itemprop_link_rules_and_svg_parents() {
    if !ready() {
        return;
    }
    let root = project("inline-metadata");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import {useState} from 'react';
function Tip(){return <title>Diagram</title>}
export default function Page(){
  const [n,set] = useState(0);
  return <main><title>Document</title>
    <noscript><meta httpEquiv="refresh" content="999"/></noscript>
    <meta itemProp="name" content="Item"/>
    <link id="missing" rel="author"/>
    <link id="handler" rel="author" href="/author" onLoad={()=>{}}/>
    <link id="style" rel="stylesheet" href="data:text/css,body%7B%7D"/>
    <link id="valid" rel="author" href="/author"/>
    <svg><Tip/></svg><button onClick={()=>set(n+1)}>{n}</button>
  </main>
}"#,
    );
    let cfg = config(&root);
    build(&cfg).unwrap();
    let html = read(&root, "dist/index.html");
    let (head, body) = html.split_once("</head>").unwrap();
    assert!(
        head.contains("id=\"valid\"") && !head.contains("refresh") && !head.contains("Diagram"),
        "{html}"
    );
    for expected in [
        "<noscript><meta",
        "Item",
        "id=\"missing\"",
        "id=\"handler\"",
        "id=\"style\"",
        "<svg><title>Diagram</title>",
    ] {
        assert!(body.contains(expected), "{expected}: {html}");
    }
    if let Some(browser) = browser() {
        let result = smoke(
            &cfg,
            &browser,
            serde_json::json!([{"path":"/","steps":[
                {"click":"button"},{"text":"button","is":"1"},
                {"eval":"document.title","is":"Document"},
                {"eval":"document.querySelector('main svg title')?.namespaceURI","is":"http://www.w3.org/2000/svg"},
                {"eval":"document.querySelectorAll('main link,main meta[itemprop]').length","is":4}
            ]}]),
        );
        assert_clean(&result);
    }
}

#[test]
fn static_field_and_inherited_error_boundaries_catch_browser_errors() {
    if !ready() {
        return;
    }
    let root = project("inherited-boundary");
    write(
        &root,
        "src/pages/index.tsx",
        r#"import {Component} from 'react';
class Base extends Component {
  state = {failed:false};
  static getDerivedStateFromError = () => ({failed:true});
  render(){return this.state.failed ? <b>caught</b> : this.props.children}
}
class Derived extends Base {}
function Child(){throw new Error('test failure')}
export default function Page(){return <main><Base><Child/></Base><Derived><Child/></Derived></main>}"#,
    );
    let cfg = config(&root);
    build(&cfg).unwrap();
    let html = read(&root, "dist/index.html");
    assert_eq!(html.matches("<b>caught</b>").count(), 2, "{html}");
    if let Some(browser) = browser() {
        let result = smoke(
            &cfg,
            &browser,
            serde_json::json!([{"path":"/","steps":[
                {"eval":"Array.from(document.querySelectorAll('main b'), x => x.textContent)","is":["caught","caught"]}
            ]}]),
        );
        assert_eq!(result["/"]["failures"], serde_json::json!([]), "{result}");
        let messages = result["/"]["errors"].as_array().unwrap();
        assert_eq!(messages.len(), 4, "{result}");
        assert_eq!(result["/"]["created"], serde_json::json!([]), "{result}");
        assert_eq!(result["/"]["removed"], serde_json::json!([]), "{result}");
        for (pair, name) in messages.as_chunks::<2>().0.iter().zip(["Base", "Derived"]) {
            assert!(
                pair[0]
                    .as_str()
                    .unwrap()
                    .starts_with("console: Error: test failure"),
                "{result}"
            );
            assert!(
                pair[1]
                    .as_str()
                    .unwrap()
                    .ends_with(&format!("boundary you provided, {name}.")),
                "{result}"
            );
        }
    }
}
