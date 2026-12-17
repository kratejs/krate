//! Snapshots of the client JS generated for small components: the
//! protocol the runtime sees (signals, bindings, regions, lists, hooks,
//! classes, context, Suspense and actions).

use std::path::Path;

const CASES: &[&str] = &[
    "counter",
    "list",
    "cond",
    "context",
    "effects",
    "class",
    "suspense",
    "actions",
    "refs",
    "custom_hook",
];

#[test]
fn client_snapshots() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/client");
    for name in CASES {
        let path = dir.join(format!("{name}.tsx"));
        let src = std::fs::read_to_string(&path).expect("case");
        let m =
            krate_renderer::client::compile_module(&format!("{name}.tsx"), &src).expect("compile");
        let diags: Vec<String> = m
            .diagnostics
            .iter()
            .map(|d| format!("{} {}", d.code.as_str(), d.message))
            .collect();
        insta::assert_snapshot!(
            *name,
            format!(
                "runtime: {:?}\nclient: {:?}\ndiagnostics: {diags:?}\n\n{}",
                m.runtime, m.client, m.code
            )
        );
    }
}

#[test]
fn hydration_entry_imports_the_page() {
    let e = krate_renderer::client::hydration_entry("./page.tsx");
    assert_eq!(
        e.code,
        "import $Page from \"./page.tsx\";\nimport { hydrateRoot as $$hydrateRoot } from \"krate:client\";\n$$hydrateRoot($Page, {}, \"root\");\n"
    );
}

#[test]
fn static_rows_do_not_pull_in_the_keyed_reconciler() {
    let source = "export default function Page(){const items=Array.from({length:100},(_,i)=>i);return <ul>{items.map(i=><li>Item {i}</li>)}</ul>}";
    let module = krate_renderer::client::compile_module("page.tsx", source).unwrap();
    assert!(!module.client.contains("list"), "{}", module.code);
    assert!(module.code.contains(".map("));
}

#[test]
fn id_sites_are_independent_across_partial_and_nested_hydration() {
    let source = include_str!("../src/client/ids.js");
    let test = r#"
        import assert from "node:assert/strict";
        krateHydrateIds(["skipped:a", "row:b", "row:c", "tail:d"], () => {
          assert.equal(krateUseId("row"), "b");
          assert.match(krateUseId("client"), /^_r_/);
          krateHydrateIds(["row:nested"], () => assert.equal(krateUseId("row"), "nested"));
          assert.equal(krateUseId("tail"), "d");
          assert.equal(krateUseId("row"), "c");
        });
        assert.match(krateUseId("skipped"), /^_r_/);
    "#;
    let status = std::process::Command::new("node")
        .args(["--input-type=module", "-e", &format!("{source}\n{test}")])
        .status()
        .expect("node");
    assert!(status.success());
}

#[test]
fn hook_keys_are_relative_to_the_project() {
    let compile = |root: &str, file: &str| {
        let path = format!("{root}/{file}");
        krate_renderer::client::compile_module_in(Path::new(root), &path,
            "import {useId} from 'react'; export default function Layout(){const id=useId(); return <div id={id}/>}")
            .unwrap().code
    };
    let outer = compile("/one", "pages/_layout.tsx");
    assert_eq!(outer, compile("/other/src/project", "pages/_layout.tsx"));
    assert_ne!(outer, compile("/one", "pages/docs/_layout.tsx"));
}
