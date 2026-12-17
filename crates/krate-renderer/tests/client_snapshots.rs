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
