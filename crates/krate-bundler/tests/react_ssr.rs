//! Server-rendered real React islands: react-dom/server renders the
//! islands it can at build time and the browser hydrates that markup with
//! hydrateRoot. A plain React package listed in `react.islands` renders
//! with its props, useId (one identifierPrefix per island root) and
//! context; a reconciler canvas, props only known in the browser and an
//! island that throws stay client-only with their reason.
//!
//! The browser checks run with `KRATE_BROWSER=chromium` (under the shared
//! browser lock), like the other browser tests.

mod common;
#[path = "common/react.rs"]
mod react;

use std::path::PathBuf;

use common::*;
use krate_bundler::AppConfig;
use krate_bundler::react_ssr::ClientOnlyReason;
use react::*;

/// A React component library, listed in `react.islands`.
const PLAIN_UI: &str = r#"
import { createContext, createElement as h, useContext, useId, useState } from 'react';
const Theme = createContext('light');
export function ThemeProvider({ value, children }) { return h(Theme.Provider, { value }, children); }
export function ThemedLabel() { return h('em', { className: 'theme' }, useContext(Theme)); }
function Later() { const id = useId(); return h('output', { id, className: 'later' }, id); }
export function Field({ label }) {
  const id = useId();
  const [n, setN] = useState(0);
  return h('div', { className: 'field' },
    h('label', { htmlFor: id }, label),
    h('input', { id, readOnly: true, value: String(n) }),
    h('button', { className: 'inc', onClick: () => setN(n + 1) }, 'add ', n),
    n > 0 ? h(Later) : null);
}
export function Greeting({ name, onClick }) { return h('button', { className: 'greet', onClick }, 'Hello ', name); }
export function BrowserOnly() { return h('i', null, window.innerWidth); }
export function Formatted({ format }) { return h('span', { className: 'fmt' }, format(1)); }
export function Mismatch() { return h('b', { className: 'mismatch' }, typeof window === 'undefined' ? 'server' : 'client'); }
"#;

fn project_with_islands(name: &str) -> (PathBuf, AppConfig) {
    let root = project(name);
    real_react(&root);
    write(
        &root,
        "node_modules/plain-ui/package.json",
        r#"{"name":"plain-ui","version":"1.0.0","main":"index.js","peerDependencies":{"react":"^19.0.0"}}"#,
    );
    write(&root, "node_modules/plain-ui/index.js", PLAIN_UI);
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createSignal } from '@krate/runtime';
import { BrowserOnly, Field, Formatted, Greeting, ThemeProvider, ThemedLabel } from 'plain-ui';
export default function Page() {
  const [name, setName] = createSignal('Ada');
  return (
    <main>
      <button id="rename" onClick={() => setName('Grace')}>rename</button>
      <Greeting name={name()} onClick={() => setName('pressed')} />
      <Field label="First" />
      <Field label="Second" />
      <ThemeProvider value="dark"><ThemedLabel /></ThemeProvider>
      <BrowserOnly client:fallback="later" />
      <Formatted format={(n: number) => '#' + n} client:fallback="fmt" />
    </main>
  );
}"#,
    );
    write(
        &root,
        "src/pages/second.tsx",
        r#"import { Greeting } from 'plain-ui';
export default function Page() { return <main><Greeting name="Bob" /></main>; }"#,
    );
    write(
        &root,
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
        &root,
        "src/pages/scene.tsx",
        r#"import Scene from '../components/Scene';
export default function Page() { return <main><Scene client:fallback="Loading scene" color="rgb(255, 0, 0)" /></main>; }"#,
    );
    write(
        &root,
        "src/pages/mismatch.tsx",
        r#"import { Mismatch } from 'plain-ui';
export default function Page() { return <main><Mismatch /></main>; }"#,
    );
    let mut cfg = config(&root);
    cfg.react_islands = vec!["plain-ui".into()];
    (root, cfg)
}

fn ready() -> bool {
    let runtime = runtime_built();
    let node = which("node");
    if browser().is_some() {
        assert!(
            runtime && node,
            "browser tests need the built runtime and node"
        );
    }
    if !runtime || !node {
        eprintln!("skipped: needs the built runtime and node");
    }
    runtime && node
}

/// The host of the island whose server markup (or fallback) contains
/// `marker`: its start tag and content.
fn host<'h>(html: &'h str, marker: &str) -> (&'h str, &'h str) {
    let at = html
        .find(marker)
        .unwrap_or_else(|| panic!("{marker} not in {html}"));
    let start = html[..at].rfind("<krate-island").expect("host");
    let open_end = start + html[start..].find('>').unwrap() + 1;
    let close = open_end + html[open_end..].find("</krate-island>").unwrap();
    (&html[start..open_end], &html[open_end..close])
}

fn attr<'h>(tag: &'h str, name: &str) -> Option<&'h str> {
    let key = format!(" {name}=\"");
    let at = tag.find(&key)? + key.len();
    Some(&tag[at..at + tag[at..].find('"')?])
}

#[test]
fn react_islands_render_on_the_server_where_react_can() {
    if !ready() {
        return;
    }
    let (_root, cfg) = project_with_islands("react-ssr");
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    let html = read(&cfg.out_dir, "index.html");

    // Props, with the event handler stubbed and the signal's build-time
    // value.
    let (tag, inner) = host(&html, "class=\"greet\"");
    assert_eq!(attr(tag, "data-ssr"), Some(""), "{tag}");
    assert_eq!(inner, "<button class=\"greet\">Hello <!-- -->Ada</button>");

    // useId: each island root has its own identifierPrefix, written on the
    // host, and the label points at the input.
    let mut ids = Vec::new();
    for label in ["First", "Second"] {
        let (tag, inner) = host(&html, &format!(">{label}</label>"));
        let prefix = attr(tag, "data-id-prefix").expect("prefix");
        let for_id = attr(inner, "for").expect("for");
        assert!(for_id.contains(prefix), "{for_id} lacks {prefix}");
        assert!(
            inner.contains(&format!("<input id=\"{for_id}\"")),
            "{inner}"
        );
        assert!(attr(tag, "data-ssr").is_some(), "{tag}");
        ids.push(for_id.to_owned());
    }
    assert_ne!(ids[0], ids[1], "two roots, two ids");

    // Context provided and read inside the island.
    let (tag, inner) = host(&html, "class=\"theme\"");
    assert_eq!(inner, "<em class=\"theme\">dark</em>");
    assert!(attr(tag, "data-ssr").is_some());

    // Client-only islands keep their fallback, with a reason.
    let reasons: Vec<(&str, &ClientOnlyReason)> = out
        .client_only_islands
        .iter()
        .map(|c| (c.route.as_str(), &c.reason))
        .collect();
    let (tag, inner) = host(&html, ">later<");
    assert!(
        attr(tag, "data-ssr").is_none() && inner == "later",
        "{tag}{inner}"
    );
    assert!(
        reasons.iter().any(|(r, why)| *r == "/"
            && matches!(why, ClientOnlyReason::Threw(m) if m.contains("window is not defined"))),
        "{reasons:?}"
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code.as_str() == "KR8008" && d.message.contains("window is not defined")),
        "{:#?}",
        out.diagnostics
    );
    let (tag, inner) = host(&html, ">fmt<");
    assert!(attr(tag, "data-ssr").is_none() && inner == "fmt", "{tag}");
    assert!(
        reasons.contains(&("/", &ClientOnlyReason::RuntimeProps)),
        "{reasons:?}"
    );
    assert!(
        !html.contains("class=\"fmt\""),
        "never rendered with a stub"
    );

    // A reconciler canvas is client-rendered, without a warning.
    let scene = read(&cfg.out_dir, "scene/index.html");
    let (tag, inner) = host(&scene, "Loading scene");
    assert!(attr(tag, "data-ssr").is_none() && inner == "Loading scene");
    assert!(
        reasons.contains(&(
            "/scene/",
            &ClientOnlyReason::Reconciler("fake-canvas".into())
        )),
        "{reasons:?}"
    );
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.file.as_str().contains("Scene")),
        "{:#?}",
        out.diagnostics
    );

    // Deterministic: a second build writes the same pages.
    let mut again = cfg.clone();
    again.out_dir = cfg.root.join("dist-again");
    build(&again).unwrap_or_else(|e| panic!("{e:#?}"));
    for page in ["index.html", "second/index.html", "scene/index.html"] {
        assert_eq!(
            read(&cfg.out_dir, page),
            read(&again.out_dir, page),
            "{page}"
        );
    }
}

#[test]
fn server_rendered_react_islands_hydrate_in_place() {
    let Some(browser) = browser() else { return };
    assert!(ready());
    let (_root, cfg) = project_with_islands("react-ssr-browser");
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    // One React chunk, shared by the pages with React islands.
    let page = |route: &str| out.pages.iter().find(|p| p.route == route).unwrap();
    let react_chunk = page("/")
        .island_scripts
        .iter()
        .find(|f| read(&cfg.out_dir, f).contains("__CLIENT_INTERNALS"))
        .expect("React chunk")
        .clone();
    for route in ["/second/", "/scene/"] {
        assert!(page(route).island_scripts.contains(&react_chunk), "{route}");
    }
    // Waits until React owns every server-rendered host's nodes, then
    // checks that they are the nodes the server sent.
    let hydrated = r#"(async () => {
      const hosts = () => Array.from(document.querySelectorAll('krate-island[data-ssr]'));
      const owned = (e) => Object.keys(e).some((k) => k.startsWith('__reactFiber$'));
      for (let i = 0; i < 100 && !hosts().every((h) => h.firstElementChild && owned(h.firstElementChild)); i++)
        await new Promise((r) => setTimeout(r, 30));
      const nodes = hosts().flatMap((h) => Array.from(h.querySelectorAll('*')));
      return [hosts().length, nodes.length > 0 && nodes.every((e) => e.__kServer === 1 && owned(e))];
    })()"#;
    let r = smoke(
        &cfg,
        &browser,
        serde_json::json!([
            { "path": "/", "steps": [
                { "eval": hydrated, "is": [4, true] },
                { "eval": "window.greet = document.querySelector('.greet'), document.querySelector('.field label').htmlFor === document.querySelector('.field input').id", "is": true },
                { "text": ".theme", "is": "dark" },
                { "click": "#rename" },
                { "text": ".greet", "is": "Hello Grace" },
                { "eval": "window.greet === document.querySelector('.greet')", "is": true },
                { "click": ".greet" },
                { "text": ".greet", "is": "Hello pressed" },
                { "click": ".field .inc" },
                { "text": ".field .inc", "is": "add 1" },
                { "eval": "document.querySelector('.field input').value", "is": "1" },
                { "eval": "(() => { const ids = Array.from(document.querySelectorAll('[id]'), (e) => e.id); return new Set(ids).size === ids.length && !!document.querySelector('.later').id; })()", "is": true },
                { "text": "i", "is": "1280" },
                { "text": ".fmt", "is": "#1" },
                { "count": "[data-krate-island-error]", "is": 0 }
            ]},
            { "path": "/second/", "steps": [
                { "eval": hydrated, "is": [1, true] },
                { "text": ".greet", "is": "Hello Bob" }
            ]},
            { "path": "/scene/", "steps": [
                { "wait": "#cv" },
                { "click": "#grow" },
                { "text": "#grow", "is": "grow 2" }
            ]}
        ]),
    );
    assert_clean(&r);
    for route in ["/", "/second/"] {
        let requests = r[route]["requests"].as_array().unwrap();
        assert!(
            requests
                .iter()
                .any(|u| u.as_str() == Some(&format!("/{react_chunk}"))),
            "{route} loads the shared React chunk: {requests:?}"
        );
    }

    // The control: markup that differs on the client is reported, so a
    // clean run above means React adopted every node.
    let r = smoke(
        &cfg,
        &browser,
        serde_json::json!([{ "path": "/mismatch/", "steps": [{ "text": ".mismatch", "is": "client" }] }]),
    );
    let errors = r["/mismatch/"]["errors"].as_array().unwrap();
    assert!(!errors.is_empty(), "a hydration mismatch is reported: {r}");
}
