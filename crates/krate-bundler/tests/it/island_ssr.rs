//! Build-time rendering of Preact islands in Node: the result channel is
//! not stdout, an island that throws is reported, a timer left running
//! does not hold the build, event handlers are stubbed and other function
//! props keep the island out of the server render.

use std::path::PathBuf;

use crate::common::*;

fn preact() -> PathBuf {
    krate_diag::paths::canonicalize(repo().join("examples/node_modules/preact"))
        .expect("preact in examples/node_modules (pnpm install)")
}

fn has_node() -> bool {
    std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

#[test]
fn island_render_protocol() {
    if !runtime_built() || !has_node() {
        eprintln!("skipped: needs the built runtime and node");
        return;
    }
    let root = project("island-ssr");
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
export function Formatter({ format, value }) { useState(0); return jsx('span', { className: 'fmt', children: format(value) }); }
export function Noisy({ label }) { useState(0); process.stdout.write('{"not": "json'); console.log('more noise'); return jsx('i', { children: label }); }
export function Throws({ label }) { useState(0); throw new Error('boom-' + label); }
export function Timer({ label }) { useState(0); setInterval(() => {}, 1000); return jsx('u', { children: label }); }
export function Press({ onClick, label }) { useState(0); return jsx('button', { onClick, children: label }); }
"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { Formatter, Noisy, Throws, Timer, Press } from 'fake-lib';
export default function Page() {
  return (
    <main>
      <Formatter format={(n) => '$' + n} value={5} />
      <Noisy label="noisy" />
      <Throws label="x" />
      <Timer label="timer" />
      <Press onClick={() => {}} label="press" />
    </main>
  );
}
"#,
    );
    let out = build(&config(&root)).expect("build");
    // A timer left running that held the build would end at the limit.
    let late = |d: &krate_diag::Diagnostic| d.message.contains("did not finish");
    assert!(!out.diagnostics.iter().any(late), "{:?}", out.diagnostics);
    let html = read(&root, "dist/index.html");
    // Package output on stdout does not corrupt the results.
    assert!(html.contains("<i>noisy</i>"), "{html}");
    assert!(html.contains("<u>timer</u>"), "{html}");
    // The event handler is stubbed: the button renders.
    assert!(html.contains(">press</button>"), "{html}");
    // The formatter decides the markup: never rendered with a stub.
    assert!(!html.contains("<span class=\"fmt\"></span>"), "{html}");
    assert!(!html.contains("class=\"fmt\""), "{html}");
    // The island that threw is reported with its error.
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.message.contains("threw on the server (boom-x)")),
        "{:?}",
        out.diagnostics
    );
}

/// React 19's useActionState (react) and useFormStatus (react-dom), which
/// preact/compat lacks, work in Preact islands on the server and in the
/// browser bundle, with a plain function as the action.
#[test]
fn react_19_form_hooks_in_preact_islands() {
    if !runtime_built() || !has_node() {
        eprintln!("skipped: needs the built runtime and node");
        return;
    }
    let root = project("island-form-hooks");
    link_package(&root, "preact", &preact());
    write(
        &root,
        "node_modules/form-lib/package.json",
        r#"{"name":"form-lib","version":"1.0.0","main":"index.js"}"#,
    );
    write(
        &root,
        "node_modules/form-lib/index.js",
        r#"import { createElement as h, useActionState } from 'react';
import { useFormStatus } from 'react-dom';
function Submit() { const { pending } = useFormStatus(); return h('button', { type: 'submit', disabled: pending }, pending ? 'Saving' : 'Save'); }
async function add(prev, data) { return prev + Number(data.get('n') || 1); }
export function Counter({ start }) {
  const [count, action, pending] = useActionState(add, start);
  return h('form', { action }, h('output', null, 'count ' + count), pending ? h('i', null, 'busy') : null, h(Submit));
}
"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import { Counter } from 'form-lib';\nexport default function Page() { return <main><Counter start={3} /></main>; }\n",
    );
    let out = build(&config(&root)).expect("build");
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.message.contains("not exported")),
        "{:?}",
        out.diagnostics
    );
    let html = read(&root, "dist/index.html");
    assert!(html.contains("<output>count 3</output>"), "{html}");
    assert!(html.contains(">Save</button>"), "{html}");
}

/// A component of the page module rendered inside a package island cannot
/// run in the island's Preact tree: as in Go, that is a KR8007 warning and
/// the page still builds (the island renders in the browser only).
#[test]
fn same_file_component_inside_an_island_warns() {
    if !runtime_built() || !has_node() {
        eprintln!("skipped: needs the built runtime and node");
        return;
    }
    let root = project("island-local-child");
    link_package(&root, "preact", &preact());
    write(
        &root,
        "node_modules/frame-lib/package.json",
        r#"{"name":"frame-lib","version":"1.0.0","main":"index.js"}"#,
    );
    write(
        &root,
        "node_modules/frame-lib/index.js",
        "import { createElement as h, useState } from 'react';\nexport function Frame({ children }) { useState(0); return h('div', { className: 'frame' }, children); }\n",
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import { Frame } from 'frame-lib';\nfunction Label(props: { text: string }) { return <em>{props.text}</em>; }\nexport default function Page() { return <main><Frame><Label text=\"inside\" /></Frame><p>after</p></main>; }\n",
    );
    let out = build(&config(&root)).expect("the page builds");
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code.0 == "KR8007" && d.is_warning()),
        "{:?}",
        out.diagnostics
    );
    assert!(read(&root, "dist/index.html").contains("<p>after</p>"));
}

/// A package with a context provider, a hook that reads it and a counter.
const BOX: &[(&str, &str)] = &[
    (
        "node_modules/box-lib/package.json",
        r#"{"name":"box-lib","version":"1.0.0","type":"module","main":"index.js"}"#,
    ),
    (
        "node_modules/box-lib/index.js",
        r#"import { createContext, createElement as h, useContext, useState } from 'react';
const Box = createContext('nothing');
export function BoxProvider({ value, children }) { const [v] = useState(value); return h(Box.Provider, { value: v }, h('div', { className: 'box' }, children)); }
export function useBox() { return useContext(Box); }
"#,
    ),
    (
        "src/parts/shown.tsx",
        "'use client';\nimport { useBox } from 'box-lib';\nexport function Shown() { return <p>box: {useBox()}</p>; }\n",
    ),
];

fn box_site(name: &str, files: &[(&str, &str)]) -> Option<(PathBuf, krate_bundler::AppOutput)> {
    if !runtime_built() || !has_node() {
        eprintln!("skipped: needs the built runtime and node");
        return None;
    }
    let root = project(name);
    link_package(&root, "preact", &preact());
    for (rel, text) in BOX.iter().chain(files) {
        write(&root, rel, text);
    }
    let out = build(&config(&root)).expect("build");
    Some((root, out))
}

/// What a migrated Pages Router `_app` is: a layout with a package's
/// provider around the page. The page's markup and head are in the HTML,
/// inside the provider's own markup, and its islands render under the
/// provider's context.
#[test]
fn a_page_inside_a_package_provider_is_prerendered() {
    let page = "import { Shown } from '../parts/shown';\nexport default function Home() { return <main><Head><title>Box home</title></Head><h1>Hello page</h1><Shown /></main>; }\n";
    let kinds = [
        (
            "children",
            "export default function App({ children }: any) { return <BoxProvider value=\"from layout\">{children}<footer>foot</footer></BoxProvider>; }\n",
        ),
        (
            "props",
            "export default function App(props: any) { return <BoxProvider value=\"from layout\">{props.children}<footer>foot</footer></BoxProvider>; }\n",
        ),
    ];
    for (name, layout) in kinds {
        let layout = format!("import {{ BoxProvider }} from 'box-lib';\n{layout}");
        let files = [
            ("src/pages/_layout.tsx", layout.as_str()),
            ("src/pages/index.tsx", page),
        ];
        let Some((root, out)) = box_site(&format!("island-provider-{name}"), &files) else {
            return;
        };
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
        let html = read(&root, "dist/index.html");
        assert!(html.contains("<title>Box home</title>"), "{html}");
        let open = html.find("<div class=\"box\">").expect("the provider");
        let main = html.find("<main><h1>Hello page</h1>").expect("the page");
        let foot = html.find("<footer>foot</footer></div>").expect("the rest");
        assert!(open < main && main < foot, "{html}");
        assert!(html.contains("<p>box: from layout</p>"), "{html}");
        // The build's own marks are gone.
        assert!(!html.contains("krate:slot"), "{html}");
        assert!(!html.contains("<krate-slot"), "{html}");
    }
}

/// A provider that needs a value the build does not know leaves the page to
/// the browser, and the build says so.
#[test]
fn a_page_the_provider_keeps_from_the_html_warns() {
    let files = [
        (
            "src/pages/_layout.tsx",
            "import { BoxProvider } from 'box-lib';\nexport default function App({ children }: any) { const now = Math.random(); return <BoxProvider value={'v'}>{children}<i>{now}</i></BoxProvider>; }\n",
        ),
        (
            "src/pages/index.tsx",
            "export default function Home() { return <h1>Hello page</h1>; }\n",
        ),
    ];
    let Some((root, out)) = box_site("island-provider-warns", &files) else {
        return;
    };
    assert!(!read(&root, "dist/index.html").contains("Hello page"));
    let said = |d: &krate_diag::Diagnostic| {
        d.code == krate_diag::Code::from("KR8008")
            && d.message.contains("<BoxProvider>")
            && d.message.contains("`now`")
    };
    assert!(out.diagnostics.iter().any(said), "{:?}", out.diagnostics);
}

/// An island whose module imports stylesheets renders with its class names,
/// and does not take the other islands of the site out of the HTML.
#[test]
fn islands_with_stylesheets_are_prerendered() {
    let files = [
        ("src/parts/button.module.css", ".big { font-size: 40px }\n"),
        ("src/parts/plain.css", "button { color: red }\n"),
        (
            "src/parts/button.tsx",
            "'use client';\nimport { useBox } from 'box-lib';\nimport styles from './button.module.css';\nimport './plain.css';\nexport function Button() { return <button className={styles.big}>{useBox()}</button>; }\n",
        ),
        (
            "src/pages/index.tsx",
            "import { Button } from '../parts/button';\nimport { Shown } from '../parts/shown';\nexport default function Home() { return <main><Button /><Shown /></main>; }\n",
        ),
    ];
    let Some((root, out)) = box_site("island-css", &files) else {
        return;
    };
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    let html = read(&root, "dist/index.html");
    assert!(html.contains("<button class=\"big_"), "{html}");
    assert!(html.contains(">nothing</button>"), "{html}");
    assert!(html.contains("<p>box: nothing</p>"), "{html}");
}

/// A client component of the project whose own imports need Preact is one
/// island, in the HTML as in the browser: its state, the context it provides
/// and the client components in it render at build time.
#[test]
fn a_client_component_over_package_components_is_one_island() {
    let files = [
        (
            "src/parts/conf.ts",
            "import { createContext, useContext } from 'react';\nexport const Conf = createContext<any>(null);\nexport function useConf() { const v = useContext(Conf); if (!v) throw new Error('no conf'); return v; }\n",
        ),
        (
            "src/parts/shell.tsx",
            "'use client';\nimport { BoxProvider } from 'box-lib';\nexport default function Shell({ children }: any) { return <BoxProvider value=\"s\">{children}</BoxProvider>; }\n",
        ),
        (
            "src/parts/form.tsx",
            "'use client';\nimport { useConf } from './conf';\nexport default function Form() { const { user } = useConf(); return <b>user {user}</b>; }\n",
        ),
        (
            "src/parts/panel.tsx",
            "'use client';\nimport { useState } from 'react';\nimport { Conf } from './conf';\nimport Shell from './shell';\nimport Form from './form';\nexport default function Panel({ user }: any) { const [u, set] = useState(user); return <Conf.Provider value={{ user: u, set }}><Shell><Form /></Shell></Conf.Provider>; }\n",
        ),
        (
            "src/pages/index.tsx",
            "import Panel from '../parts/panel';\nexport default function Home() { return <main><Panel user=\"ann\" /></main>; }\n",
        ),
    ];
    let Some((root, out)) = box_site("island-client-component", &files) else {
        return;
    };
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    let html = read(&root, "dist/index.html");
    assert!(html.contains("<b>user ann</b>"), "{html}");
    assert_eq!(html.matches("<krate-island").count(), 1, "{html}");
    // The browser looks for the same island.
    let (_, rest) = html.split_once("data-island=\"").expect("an island");
    let (id, _) = rest.split_once('"').unwrap();
    let own = &out.pages[0].scripts;
    assert!(
        own.iter()
            .any(|f| read(&root, &format!("dist/{f}")).contains(id)),
        "{own:?} {id}"
    );
}
