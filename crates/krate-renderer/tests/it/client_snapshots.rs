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
    let source = include_str!("../../src/client/ids.js");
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

#[test]
fn nested_use_ids_keep_the_binding_site_and_ordinal() {
    let sites = |expr: &str| {
        let source = format!(
            "import {{useId as nextId}} from 'react'; export default function Field(){{const id={expr}; return <input id={{id}}/>}}"
        );
        let code = krate_renderer::client::compile_module("field.tsx", &source)
            .unwrap()
            .code;
        code.split("$$krateUseId(\"")
            .skip(1)
            .map(|s| s.split_once('"').unwrap().0.to_owned())
            .collect::<Vec<_>>()
    };
    let direct = sites("nextId()");
    assert_eq!(direct.len(), 1);
    let key = direct[0].strip_suffix(".0").unwrap();
    assert!(!key.is_empty());
    assert_eq!(
        sites("String(nextId()) + String(nextId())"),
        [format!("{key}.0"), format!("{key}.1")]
    );
}

#[test]
fn variable_refs_assign_the_binding() {
    let src = r#"import { onMount } from '@krate/runtime';
export function Box({ fwd }) {
  let el = null;
  const kept = { current: null };
  onMount(() => { if (el) el.setAttribute('data-mounted', 'yes'); });
  return <div><p ref={el}>a</p><p ref={kept}>b</p><p ref={fwd}>c</p></div>;
}"#;
    let m = krate_renderer::client::compile_module("box.tsx", src).expect("compile");
    // The let binding is assigned the element (or called when it holds a
    // function); objects and props are passed as they are.
    assert!(
        m.code.contains("typeof el === \"function\" ? el("),
        "{}",
        m.code
    );
    assert!(m.code.contains(": el = "), "{}", m.code);
    assert!(!m.code.contains("typeof kept"), "{}", m.code);
    assert!(!m.code.contains("typeof fwd"), "{}", m.code);
}

#[test]
fn context_method_reads_use_the_owner_lookup() {
    let src = r#"import { createContext } from '@krate/runtime';
const Mode = createContext('a');
export function View() {
  const m = Mode.useContext();
  const n = Mode.use();
  return <span>{m}{n}</span>;
}"#;
    let m = krate_renderer::client::compile_module("view.tsx", src).expect("compile");
    // Both reads go through the client's useContext (what <Mode.Provider>
    // provides to) and stay live.
    assert_eq!(m.code.matches("useContext(Mode)").count(), 2, "{}", m.code);
    assert!(!m.code.contains("Mode.useContext()"), "{}", m.code);
}

#[test]
fn typescript_enums_compile() {
    let src = "enum Color { Red, Green = 'g' }\nexport function C() { return <b>{Color.Red}{Color.Green}</b>; }";
    let m = krate_renderer::client::compile_module("c.tsx", src).expect("compile");
    assert!(m.code.contains("Color"), "{}", m.code);
}

#[test]
fn components_keep_their_source_names() {
    let src = "export function Bomb() { return <b>x</b>; }\nexport default function Page() { return <Bomb />; }\nfunction helper() { return 1; }";
    let m = krate_renderer::client::compile_module("p.tsx", src).expect("compile");
    assert!(m.code.contains("named(Bomb, \"Bomb\")"), "{}", m.code);
    assert!(m.code.contains("named(Page, \"Page\")"), "{}", m.code);
    assert!(!m.code.contains("\"helper\""), "{}", m.code);
}

/// Module-level signals and memos, declared in the module or imported, are
/// reactive reads wherever they render, and so is what an import gives
/// that is not shown to be fixed.
#[test]
fn module_level_signals_and_memos_render_reactively() {
    let source = "import { createSignal, createMemo } from '@krate/runtime';\nimport { shared, helper } from './store';\nconst [items, setItems] = createSignal<string[]>([], { persist: { key: 'items' } });\nconst count = createMemo(() => items().length);\nfunction Badge() { return <span>{count()} {items().length} {shared()} {helper()}</span>; }\nexport default function Page() { return <main><Badge /><button onClick={() => setItems([...items(), 'x'])}>add</button></main>; }\n";
    let reactive = ["shared".to_owned()].into_iter().collect();
    let compile = |inert: &[&str]| {
        let imports = krate_renderer::client::ImportFacts {
            reactive: std::collections::BTreeSet::clone(&reactive),
            inert: inert.iter().map(|n| ((*n).to_owned(), None)).collect(),
            ..Default::default()
        };
        krate_renderer::client::compile_module_full(Path::new(""), "page.tsx", source, &imports)
            .expect("compile")
    };
    assert!(compile(&[]).code.contains("() => helper()"));
    let m = compile(&["helper"]);
    assert!(m.code.contains("() => count()"), "{}", m.code);
    assert!(m.code.contains("() => items().length"), "{}", m.code);
    assert!(m.code.contains("() => shared()"), "{}", m.code);
    assert!(!m.code.contains("() => helper()"), "{}", m.code);
}

/// `const theme = () => settings().theme` outside of the component is read
/// again when the signal changes, imported or not, and through another helper.
#[test]
fn helpers_that_read_signals_are_reactive() {
    let src = r#"import { createSignal } from "@krate/runtime";
import { settings } from "./store";
const [count] = createSignal(0);
const theme = () => settings()?.theme ?? "light";
function label() { return theme() + count(); }
const fixed = () => "same";
export default function Page() {
  return <main data-theme={theme()} title={fixed()}><p>{label()}</p></main>;
}
"#;
    let imports = ["settings".to_owned()].into();
    let root = std::path::Path::new("");
    let m = krate_renderer::client::compile_module_with(root, "page.tsx", src, &imports)
        .unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(m.code.contains("() => theme()"), "{}", m.code);
    assert!(m.code.contains("() => label()"), "{}", m.code);
    assert!(!m.code.contains("() => fixed()"), "{}", m.code);
}

#[test]
fn signals_of_host_code_are_reactive() {
    let src = "export const Count = __krateSig(\"a.Count\");\nexport const Add = (a) => __call(\"a.Add\", [a]);\n";
    let e = krate_renderer::client::reactive_exports("tasks.go", src);
    assert_eq!(e.names.into_iter().collect::<Vec<_>>(), ["Count"]);
}

#[test]
fn reactive_exports_follow_declarations_and_lists() {
    let src = "import { createSignal, createMemo } from '@krate/runtime';\nimport { other } from './other';\nexport const [items, setItems] = createSignal([]);\nconst total = createMemo(() => items().length);\nexport { total as size, other };\nexport { deep } from './deep';\nexport * from './all';\nexport function plain() { return 1; }\n";
    let e = krate_renderer::client::reactive_exports("store.ts", src);
    assert_eq!(
        e.names.iter().map(String::as_str).collect::<Vec<_>>(),
        ["items", "size"]
    );
    assert_eq!(e.reexports.len(), 3, "{:?}", e.reexports);
}

/// An async (server) component in a module the client bundle reaches
/// stays a plain async function (it renders on the server only).
#[test]
fn an_async_component_compiles_with_its_awaits() {
    let src = r#"import { ShellFrame } from "./shell-frame";
export async function Frame({ children }: { children: any }) {
  await Promise.resolve();
  return <ShellFrame>{children}</ShellFrame>;
}
export const Late = async ({ n }: { n: number }) => { const v = await Promise.resolve(n); return <p>{v}</p>; };
"#;
    let m = krate_renderer::client::compile_module("frame.tsx", src)
        .unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(
        m.code.contains("export async function Frame("),
        "{}",
        m.code
    );
    assert!(!m.code.contains("named(Frame"), "{}", m.code);
}

/// Go's routerHooks: a runtime router hook's result is read through a
/// getter, so `params.get("q")` reads the current URL's query.
#[test]
fn router_hook_results_are_read_through_getters() {
    let src = r#"import { usePathname, useSearchParams, useSelectedLayoutSegment } from "@krate/runtime";
export function Filters() {
  const pathname = usePathname();
  const params = useSearchParams();
  const seg = useSelectedLayoutSegment("modal");
  return <p data-path={pathname}>{params.get("q") ?? ""}{seg}</p>;
}
"#;
    let m = krate_renderer::client::compile_module("filters.tsx", src)
        .unwrap_or_else(|e| panic!("{e:#?}"));
    assert!(m.code.contains("params().get(\"q\")"), "{}", m.code);
    assert!(
        m.code.contains("useSelectedLayoutSegment(\"modal\")"),
        "{}",
        m.code
    );
}

/// Go's TestRendererDirectiveForms and TestRendererNoChildren: the
/// children of a renderer component are one scene thunk, its function
/// props are thunks (events stay functions), and without call-site children
/// there is no children prop.
#[test]
fn renderer_children_are_a_scene_thunk() {
    let src = r#"import { createSignal, Suspense } from "@krate/runtime";
export default function Scene() {
  const [n, setN] = createSignal(1);
  return <main>
    <Canvas mode="x" />
    <Canvas><mesh scale={n()} attach={(p) => p} onClick={() => setN(2)} /><Suspense fallback={null}><group /></Suspense>{n() > 1 && <ring />}</Canvas>
    <button onClick={() => setN(2)}>x</button>
  </main>;
}"#;
    let renderers = std::collections::BTreeSet::from(["Canvas".to_owned()]);
    let m = krate_renderer::client::compile_module_full(
        Path::new(""),
        "page.tsx",
        src,
        &krate_renderer::client::ImportFacts {
            renderers,
            ..Default::default()
        },
    )
    .expect("compile");
    let code = m.code.replace(['\n', '\t'], "");
    for want in [
        "$$el(Canvas, { mode: \"x\" })",
        "children: $$sceneChildren(() => [$$sceneH(\"mesh\", {",
        "scale: () => n()",
        "attach: () => (p) => p",
        "$$suspense(",
        "$$and(",
    ] {
        assert!(code.contains(want), "missing {want:?} in {code}");
    }
    assert!(!code.contains("onClick: () =>"), "an event is not a thunk: {code}");
    // Outside renderer children nothing changes.
    let plain = krate_renderer::client::compile_module("page.tsx", src).unwrap();
    assert!(!plain.code.contains("sceneChildren"), "{}", plain.code);
}

fn compiled(src: &str) -> String {
    krate_renderer::client::compile_module("page.tsx", src)
        .unwrap_or_else(|e| panic!("{e:#?}"))
        .code
        .replace(['\n', '\t'], "")
}

/// State is created once per mount, whatever its initial value reads: a
/// prop, a value computed on every render or other state.
#[test]
fn state_is_created_once_whatever_its_initial_value_reads() {
    let code = compiled(
        r#"import { createSignal, createReducer, createMemo, createResource, createDeferredValue } from "@krate/runtime";
import * as krate from "@krate/runtime";
export function C(props) {
  const size = props.size * 2;
  const [v, setV] = createSignal(props.start);
  const only = createSignal(size)[0];
  const [r, act] = createReducer((s, a) => s + a, props.start);
  const twice = createMemo(() => v() + props.start);
  const [d] = createResource(props.id, load);
  const later = createDeferredValue(() => props.start);
  const [n] = krate.createSignal(props.start);
  const cells = props.names.map((name) => createSignal(name));
  return <p title={twice()}>{v()}{only()}{r()}{d()}{d.loading ? 1 : 2}{later()}{n()}{cells[0][0]()}</p>;
}
const load = (id) => fetch(id);"#,
    );
    for want in [
        "const [v, setV] = createSignal(props.start);",
        "const only = createSignal(size())[0];",
        "const [r, act] = createReducer((s, a) => s + a, props.start);",
        "const twice = createMemo(() => v() + props.start);",
        "const [d] = createResource(() => $$init(props.id), load);",
        "const later = createDeferredValue(() => props.start);",
        "const [n] = krate.createSignal(props.start);",
        "const cells = props.names.map((name) => createSignal(name));",
        "() => d.loading",
    ] {
        assert!(code.contains(want), "missing {want:?} in {code}");
    }
}

/// A project function that creates state is called once too, wherever it is
/// declared, and so is a call in a part of the component that runs again.
#[test]
fn functions_that_create_state_are_called_once() {
    let src = r#"import { createSignal } from "@krate/runtime";
import { createCounter } from "./counter";
const createField = (start) => { const [v, set] = createSignal(start); return { v, set }; };
function createForm(props) { return { name: createField(props.name) }; }
const format = (n) => String(n);
export function C(props) {
  const form = createForm(props);
  const count = createCounter(props.start);
  const text = format(props.start);
  if (props.off) return null;
  return <p>{form.name.v()}{count.n()}{text}</p>;
}
export function useField(props) { return createField(props.name); }"#;
    let imported =
        std::collections::BTreeSet::from([krate_renderer::client::created_by("createCounter")]);
    let code =
        krate_renderer::client::compile_module_with(Path::new(""), "page.tsx", src, &imported)
            .expect("compile")
            .code;
    for want in [
        "const form = createForm(props);",
        "const count = createCounter(props.start);",
        "const text = $krateDerived(() => format(props.start)",
        "return createField(props().name);",
        "form.name.v()",
    ] {
        assert!(code.contains(want), "missing {want:?} in {code}");
    }
    let late = compiled(
        r#"import { createMemo, createSignal } from "@krate/runtime";
export function C(props) {
  if (!props.on) { console.log("off"); return null; }
  const first = props.start + 1;
  const [v, setV] = createSignal(first);
  const twice = createMemo(() => first * v());
  for (const n of props.names) createSignal(n);
  return <button onClick={() => setV("x")}>{twice()}</button>;
}"#,
    );
    for want in [
        "= $$keep();",
        "(() => createSignal(first));",
        "const twice = createMemo(() => first * v());",
        ") createSignal(n);",
    ] {
        assert!(late.contains(want), "missing {want:?} in {late}");
    }
}

/// A helper that returns markup renders again with what it reads.
#[test]
fn a_render_helper_is_not_state() {
    let code = compiled(
        r#"import { createSignal } from "@krate/runtime";
function row(label) { const [v] = createSignal(1); return <p>{label}{v()}</p>; }
export function C(props) { const r = row(props.label); return <div>{r}</div>; }"#,
    );
    assert!(code.contains("$krateDerived(() => row(props.label)"), "{code}");
}

#[test]
fn state_creating_exports_are_found() {
    let src = "import { createSignal } from '@krate/runtime';\nimport { inner } from './inner';\nexport const createA = (v) => createSignal(v);\nfunction b(v) { return { a: createA(v) }; }\nexport { b as createB };\nexport function createC(v) { return inner(v); }\nexport function plain(v) { return () => createA(v); }\nexport function useIt(v) { return createSignal(v); }\n";
    let e = krate_renderer::client::reactive_exports("a.ts", src);
    assert_eq!(
        e.names.iter().map(String::as_str).collect::<Vec<_>>(),
        ["createA()", "createB()"]
    );
    assert_eq!(
        e.calls,
        [("createC".to_owned(), "./inner".to_owned(), "inner".to_owned())]
    );
}

/// A hook call is lowered wherever it stands: returned, in a larger
/// expression, or after a check that throws.
#[test]
fn hook_calls_inside_expressions_are_lifted() {
    let code = compiled(
        r#"import { createContext, useContext, useEffect, useReducer, useRef, useState } from "react";
import { usePathname } from "@krate/runtime";
const Ctx = createContext(null);
export const useCart = () => useContext(Ctx);
export function useSafe() { const c = useContext(Ctx) ?? useCart(); if (!c) throw new Error("x"); const [n] = useState(c.n); return { c, n }; }
export const useBox = () => useRef(0);
export const useOnce = (f) => useEffect(f, []);
export const useBoth = () => [useReducer((s) => s, 1), useState(2)[0]];
export function C() { const here = usePathname() === "/x"; return <p title={useCart().name}>{here ? 1 : 2}</p>; }"#,
    );
    for want in [
        "const $hook",
        "= $$useContext(Ctx);",
        "const $h",
        "return $krateDerived($hook",
        "if (!c()) throw new Error(\"x\");",
        "$createSignal($$init(c().n), $krateHookState)",
        "{ current: 0 }",
        "$createEffectDeps(",
        "() === \"/x\"",
        "().name",
    ] {
        assert!(code.contains(want), "missing {want:?} in {code}");
    }
    for bad in [" useContext(", " useState(", " useReducer(", " useRef(", " useEffect("] {
        assert!(!code.contains(bad), "{bad:?} is left in {code}");
    }
}

/// Children that change arrive as a region: a test of them tests what it
/// renders. Children that are only placed are passed on as they are.
#[test]
fn a_test_of_the_children_tests_their_value() {
    let code = compiled(
        r#"export function A(p) { return <p>{p.children || <b/>}{!p.children && <i/>}{typeof p.children === "string"}</p>; }
export function B({ children }) { return <p>{children}</p>; }"#,
    );
    for want in [
        "$$or(() => $$kids(p.children),",
        "!$$kids(p.children)",
        "typeof $$kids(p.children) === \"string\"",
        "$$dyn(() => $props",
    ] {
        assert!(code.contains(want), "missing {want:?} in {code}");
    }
}

#[test]
fn a_quoted_prop_is_read_by_its_quoted_name() {
    let code = compiled(
        r#"export function A(props) { const { "aria-label": label, "x-y": { z = 1, ...r } = {}, ...rest } = props; return <p aria-label={label} title={z} {...rest}>{r.a}</p>; }"#,
    );
    for want in [
        "props[\"aria-label\"]",
        "$$dflt(props[\"x-y\"], () => ({}))",
        "[\"aria-label\", \"x-y\"]",
    ] {
        assert!(code.contains(want), "missing {want:?} in {code}");
    }
}

#[test]
fn a_provider_part_is_a_context_by_what_its_object_is() {
    let src = r#"import { createContext } from "react";
import { Shared } from "./shared";
import { Lib } from "lib";
const Ctx = createContext(1);
function A(p) { return <p>{p.children}</p>; }
A.Provider = A;
export function C() { return <div><Ctx.Provider value={1}><i/></Ctx.Provider><Shared.Provider value={2}><i/></Shared.Provider><A.Provider><i/></A.Provider><Lib.Provider value={3}><i/></Lib.Provider></div>; }"#;
    let imported =
        std::collections::BTreeSet::from([krate_renderer::client::context_named("Shared")]);
    let code =
        krate_renderer::client::compile_module_with(Path::new(""), "page.tsx", src, &imported)
            .expect("compile")
            .code;
    for want in [
        "$$provide(Ctx,",
        "$$provide(Shared,",
        "$$el(A.Provider,",
        "$$provider(Lib,",
    ] {
        assert!(code.contains(want), "missing {want:?} in {code}");
    }
    let e = krate_renderer::client::reactive_exports(
        "shared.ts",
        "import { createContext } from 'react';\nexport const Shared = createContext(0);\n",
    );
    assert!(e.names.contains("<Shared>"), "{:?}", e.names);
}

/// What a function the compiler cannot see through gives is kept when it
/// was made there, and a creating call in markup runs once.
#[test]
fn unknown_values_are_read_again_and_state_is_made_once() {
    let src = r#"import { createSignal, createMemo } from "@krate/runtime";
import { shared, format, View } from "./other";
const [a] = shared("a", () => createSignal(0));
const make = () => createSignal(1);
const LIST = [{ label: "x" }];
export default function Page(props: { b?: string }) {
  const text = format(1);
  let copy = a();
  var size = props.b || "m";
  const row = LIST[0];
  const model = new View();
  return <main {...shared("attrs", () => ({}))} title={text} class={size}>
    {copy}{row.label}{LIST.length}{make()[0]()}{model.name}<View item={format(2)} fixed={LIST} />
  </main>;
}
"#;
    let code = krate_renderer::client::compile_module("page.tsx", src)
        .expect("compile")
        .code;
    for want in [
        "const text = $$now(() => format(1));",
        "title: () => text()",
        "let copy = $$now(() => a());",
        "() => copy()",
        "class: () => size()",
        "const model = new View();",
        "() => model.name",
        "$$liveProps($$now(() => shared(",
        "return $$nowProp(this, \"item\", () => format(2));",
        "fixed: LIST",
    ] {
        assert!(code.contains(want), "missing {want} in\n{code}");
    }
    for never in ["() => row.label", "() => LIST.length", "() => make()"] {
        assert!(!code.contains(never), "{never} in\n{code}");
    }
}

/// A variable that a loop reassigns is read where the markup is made.
#[test]
fn variables_of_loops_are_not_read_later() {
    let src = r#"import { useState } from "react";
import { store } from "./store";
function split(text: string) {
  const out = [];
  let at = 0, token;
  while ((token = /x/.exec(text.slice(at)))) { out.push(<b title={token[0]}>{token[0]}</b>); at += token.index; }
  return out;
}
export default function Page() {
  const rows = [];
  for (let i = 0; i < 2; i++) rows.push(<i title={store.name(i)}>{store.label(i)}</i>);
  return <main>{rows}{split("axb")}</main>;
}
"#;
    let code = krate_renderer::client::compile_module("page.tsx", src)
        .expect("compile")
        .code;
    for want in [
        "{ title: token[0] }, token[0]",
        "title: ((i) => () => store.name(i))(i)",
        "$$dyn(((i) => () => store.label(i))(i))",
    ] {
        assert!(code.contains(want), "missing {want} in\n{code}");
    }
}

/// A field owns its edits when its value is a `var` or `let` computed once;
/// what else such a variable is in follows it.
#[test]
fn a_variable_is_the_first_value_of_a_field() {
    let src = r#"import { store } from "./store";
export default function Code(props: { value?: string }) {
  var first = (props.value || "").split("");
  return <p title={first.join()}><input value={first[0] || ""} /><input value={store.v()} /><input value={props.value} /></p>;
}
"#;
    let code = krate_renderer::client::compile_module("code.tsx", src)
        .expect("compile")
        .code;
    for want in [
        "title: () => first().join()",
        "value: $untrack(() => first()[0] || \"\")",
        "value: () => store.v()",
        "value: () => props.value",
    ] {
        assert!(code.contains(want), "missing {want} in\n{code}");
    }
}
