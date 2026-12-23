//! Pages and layouts that only name their component, and modules that use
//! the runtime through its namespace: in the published HTML and a browser.

use crate::client_state::run;
use serde_json::json;

const FILES: &[(&str, &str)] = &[
    (
        "src/screens/Shell.tsx",
        "import { createSignal } from '@krate/runtime';\nexport default function Shell({ children }: any) { const [n, set] = createSignal(0); return <div><button id=\"nav\" data-t=\"nav\" onClick={() => set(n() + 1)}>nav{n()}</button>{children}</div>; }\n",
    ),
    (
        "src/screens/Counter.tsx",
        "import { createSignal } from '@krate/runtime';\nexport function Counter({ params }: any) { const [n, set] = createSignal(1); return <button id=\"c\" data-t=\"c\" onClick={() => set(n() + 1)}>{params?.id ?? 'none'}{n()}</button>; }\nexport function generateStaticParams() { return [{ id: 'a' }, { id: 'b' }]; }\n",
    ),
    (
        "src/screens/Island.tsx",
        "'use client';\nimport { useState } from 'react';\nexport default function Island() { const [n, set] = useState(5); return <button id=\"c\" data-t=\"c\" onClick={() => set(n + 1)}>i{n}</button>; }\n",
    ),
    (
        "src/screens/Plain.tsx",
        "export default function Plain() { return <p data-t=\"c\">plain</p>; }\n",
    ),
    (
        "src/screens/index.ts",
        "export * from './Counter';\nexport { default as Plain } from './Plain';\n",
    ),
    (
        "src/pages/_layout.tsx",
        "export { default } from '../screens/Shell';\nexport const metadata = { title: { template: '%s | Site', default: 'Site' } };\n",
    ),
    (
        "src/pages/named.tsx",
        "export const metadata = { title: 'Named' };\nexport { Counter as default } from '../screens';\n",
    ),
    (
        "src/pages/island.tsx",
        "export { default } from '../screens/Island';\n",
    ),
    (
        "src/pages/plain.tsx",
        "import { Plain } from '../screens';\nexport default Plain;\n",
    ),
    (
        "src/pages/script.js",
        "export { default } from '../screens/Plain';\n",
    ),
    (
        "src/pages/p/[id].tsx",
        "export { Counter as default, generateStaticParams } from '../../screens/Counter';\n",
    ),
];

#[test]
fn pages_and_layouts_that_reexport_their_component() {
    let click = json!([["read"], ["click", "#c"], ["click", "#nav"], ["read"]]);
    let Some(r) = run(
        FILES,
        json!([
            ["/named/", click],
            ["/island/", click],
            ["/p/b/", click],
            ["/plain/", [["eval", "document.title"], ["read"]]],
            ["/script/", [["read"]]],
        ]),
    ) else {
        return;
    };
    for (page, before, after) in [
        ("/named/", "none1", "none2"),
        ("/island/", "i5", "i6"),
        ("/p/b/", "b1", "b2"),
    ] {
        let (first, last) = (
            json!({"nav": "nav0", "c": before}),
            json!({"nav": "nav1", "c": after}),
        );
        assert_eq!(r[page]["errors"], json!([]), "{page}: {r}");
        assert_eq!(r[page]["reads"], json!([first, first, last]), "{page}: {r}");
    }
    let plain = json!({"nav": "nav0", "c": "plain"});
    assert_eq!(r["/plain/"]["reads"], json!([plain, "Site", plain]), "{r}");
    assert_eq!(r["/script/"]["reads"], json!([plain, plain]), "{r}");
}

#[test]
fn the_runtime_through_its_namespace() {
    let Some(r) = run(
        &[(
            "src/pages/index.tsx",
            "import * as K from '@krate/runtime';\nimport * as kit from '@krate/runtime';\nexport default function Page() {\n  const [n, set] = K.createSignal(1);\n  const twice = K.createMemo(() => n() * 2);\n  const [log, note] = kit.createSignal('');\n  K.createEffect(() => { n(); note(typeof K['createRoot'] + K.untrack(n)); });\n  return <main><button id=\"b\" data-t=\"b\" onClick={() => kit.untrack(() => set(n() + 1))}>{twice()}</button><p data-t=\"l\">{log()}</p><kit.Fragment><b data-t=\"s\">{n() > 1 ? 'more' : 'one'}</b></kit.Fragment></main>;\n}\n",
        )],
        json!([["/", [["read"], ["click", "#b"], ["read"]]]]),
    ) else {
        return;
    };
    let reads = json!([
        {"b": "2", "l": "", "s": "one"},
        {"b": "2", "l": "function1", "s": "one"},
        {"b": "4", "l": "function2", "s": "more"}
    ]);
    assert_eq!(r["/"], json!({"reads": reads, "errors": []}));
}
