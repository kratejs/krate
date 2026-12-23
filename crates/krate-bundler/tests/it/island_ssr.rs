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
