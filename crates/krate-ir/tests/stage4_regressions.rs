//! Regressions in build-time rendering, checked against React's output.

mod common;

use common::*;

fn html(src: &str) -> String {
    render_source(&context(), "page.tsx", src, false).expect("compile")
}

#[test]
fn jsx_expressions_run_once_at_creation() {
    // React: <div>1<p>1</p><p>1</p></div>
    let out = html(
        "export default function Page(){ let x=0; const a=<p>{++x}</p>; return <div>{x}{a}{a}</div>; }",
    );
    assert_eq!(out, "<div>1<p>1</p><p>1</p></div>");
}

#[test]
fn render_phase_update_is_not_rendered_stale() {
    // React renders again with n = 1: <p>1</p>. The build must not show the
    // invalidated <p>0</p>.
    let out = html(
        "import { useState } from 'react';\nexport default function Page(){ const [n,setN]=useState(0); if(!n) setN(1); return <p>{n}</p>; }",
    );
    assert!(!out.contains("<p>0</p>"), "stale render: {out}");
}

#[test]
fn use_optimistic_keeps_a_function_state() {
    // React: <p>function</p> (useOptimistic has no lazy initializer).
    let out = html(
        "import { useOptimistic } from 'react';\nexport default function Page(){ const [v] = useOptimistic(() => 5); return <p>{typeof v}</p>; }",
    );
    assert_eq!(out, "<p>function</p>");
}

#[test]
fn sync_external_store_needs_a_server_snapshot() {
    // React's server render fails without getServerSnapshot; the build must
    // not invent the client snapshot's value.
    let out = html(
        "import { useSyncExternalStore } from 'react';\nexport default function Page(){ const v = useSyncExternalStore(() => () => {}, () => 42); return <p>{v}</p>; }",
    );
    assert!(!out.contains("42"), "client snapshot rendered: {out}");
}

#[test]
fn component_returning_a_local_binding() {
    // React: <p>ok</p>
    let out = html("export default function Page(){ const el = <p>ok</p>; return el; }");
    assert_eq!(out, "<p>ok</p>");
}

#[test]
fn child_flattening_is_bounded() {
    // 2^40 leaves: the build gives up instead of visiting them.
    let started = std::time::Instant::now();
    let out = html(
        "export default function Page(){ let a='x'; for (let i=0;i<40;i++) a=[a,a]; return <p>{a}</p>; }",
    );
    assert!(
        started.elapsed().as_secs() < 20,
        "took {:?}",
        started.elapsed()
    );
    assert!(out.len() < 100_000_000);
}

#[test]
fn string_handlers_never_reach_custom_element_html() {
    let out = html(
        r#"export default function Page(){return <my-box onclick="unsafe()" {...{ONload:"unsafe()",on1:"ok"}}/>}"#,
    );
    assert_eq!(out, r#"<my-box on1="ok"></my-box>"#);
}

#[test]
fn compound_component_properties_keep_function_identity() {
    let out = html(
        r#"
        function Tabs({children}) { return <section>{children}</section> }
        function Tab({value}) { return <button value={value}>{value}</button> }
        Tabs.Trigger = Tab;
        export default function Page() {
            return <Tabs><Tabs.Trigger value="one" /></Tabs>
        }
    "#,
    );
    assert_eq!(
        out,
        r#"<section><button value="one">one</button></section>"#
    );
}

#[test]
fn runtime_class_variants_merge_overrides() {
    let out = html(
        r#"
        import { cva, cn } from '@krate/runtime';
        const style = cva('p-2', {variants:{size:{sm:'text-sm'}}, defaultVariants:{size:'sm'}});
        export default function Page(){return <button className={cn(style(), 'p-4')}>Go</button>}
    "#,
    );
    assert_eq!(out, r#"<button class="text-sm p-4">Go</button>"#);
}

#[test]
fn literal_rows_survive_unrelated_module_writes() {
    let out = html(
        r#"
        const items = ['one','two'];
        const result = [];
        for (const item of items) result.push(item);
        export default function Page(){return <ul>{items.map(x => <li key={x}>{x}</li>)}</ul>}
    "#,
    );
    assert_eq!(out, "<ul><li>one</li><li>two</li></ul>");
}

#[test]
fn map_callback_can_mutate_the_original_array() {
    let out = html(
        r#"
        const items = ['old'];
        items.map((x, i, a) => a[i] = 'new');
        export default function Page(){return <ul>{items.map(x => <li>{x}</li>)}</ul>}
    "#,
    );
    assert!(!out.contains("old"), "{out}");
}

#[test]
fn react_factories_and_clones_keep_created_children() {
    let out = html(
        r#"
        import { Children, cloneElement } from 'react';
        import { jsx } from 'react/jsx-runtime';
        export default function Page(){
            const child = <em className="old">one</em>;
            return <div>{Children.map([child], c => cloneElement(c, {className:"new"}))}
                {jsx("span", {children:"two"})}{Children.count([null,[child]])}</div>
        }
    "#,
    );
    assert_eq!(
        out,
        r#"<div><em class="new">one</em><span>two</span>2</div>"#
    );
}

#[test]
fn use_suspends_at_the_nearest_boundary() {
    let out = html(
        r#"
        import { Suspense, use } from "react";
        function Message({source}) { const text = use(source); return <p>{text}</p> }
        export default function Page(){return <Suspense fallback="outer">
            <Message source={{status:"fulfilled",value:"ready",then(){}}}/>
            <Suspense fallback={<i>waiting</i>}><Message source={{status:"pending",then(){}}}/></Suspense>
        </Suspense>}
    "#,
    );
    assert_eq!(out, "<p>ready</p><i>waiting</i>");
}

#[test]
fn descendant_error_renders_boundary_state() {
    let out = html(
        r#"
        import { Component } from "react";
        class Boundary extends Component {
            state = {message: ""};
            static getDerivedStateFromError(e) { return {message: e.message} }
            render() { return this.state.message ? <b>{this.state.message}</b> : this.props.children }
        }
        function Broken(){throw new Error("failed: <x>")}
        export default function Page(){return <Boundary><Broken/></Boundary>}
    "#,
    );
    assert_eq!(out, "<b>Server render failed</b>");
}

/// Calling a module function gives a new value, not the function: passing
/// that value to another function must not make the function unknown
/// (a docs theme's search hotkey rendered empty).
#[test]
fn call_result_does_not_alias_the_function() {
    let out = html(
        r#"
function resolve(h) { return h === undefined ? "mod+k" : h; }
function label(h) { return h.toUpperCase(); }
export default function P() {
  const k = resolve("x");
  const shown = label(k);
  return <p data-k={k}>{shown}</p>;
}
"#,
    );
    assert_eq!(out, r#"<p data-k="x">X</p>"#);
}

#[test]
fn children_helpers_flatten_arrays_and_accept_a_single_element() {
    let out = html(
        r#"import {Children} from 'react';
        export default function Page(){
            const child = <b>one</b>;
            const items = Children.toArray([false, [child, null], "two"]);
            const mapped = Children.map(items, c => [c, [c]]);
            return <div>{Children.only(child)}{items.length}:{mapped.length}{mapped}</div>
        }"#,
    );
    assert_eq!(out, "<div><b>one</b>2:4<b>one</b><b>one</b>twotwo</div>");
}

#[test]
fn cloned_props_can_replace_or_clear_children() {
    let out = html(
        r#"import {cloneElement} from 'react';
        export default function Page(){
            const child = <b>old</b>;
            return <div>{cloneElement(child, {children:"new"})}{cloneElement(child, {children:null})}{child}</div>
        }"#,
    );
    assert_eq!(out, "<div><b>new</b><b></b><b>old</b></div>");
}

#[test]
fn unknown_context_does_not_suspend() {
    let out = html(
        r#"import {Suspense, use} from 'react';
        function Reader(){const text = use({}); return <i>{text}</i>}
        export default function Page(){return <Suspense fallback="waiting"><Reader/></Suspense>}"#,
    );
    assert!(!out.contains("waiting"), "{out}");
}

#[test]
fn id_sites_distinguish_layout_paths_and_skip_only_ambiguous_instances() {
    use krate_ir::{Module, compile_page};
    use oxc_allocator::Allocator;
    let ctx = context();
    let alloc = Allocator::default();
    let parse = |path, src| Module::parse(&alloc, path, src, &ctx.tiers).unwrap();
    let layout = "import {useId} from 'react'; export default function Layout({children}) {const id=useId(); return <div id={id}>{children}</div>}";
    let outer = parse("/app/src/pages/_layout.tsx", layout);
    let inner = parse("/app/src/pages/docs/_layout.tsx", layout);
    let page = parse(
        "src/pages/docs/index.tsx",
        r#"import {useId} from 'react';
function Field(){const id=useId(); return <input id={id}/>}
function Other(){const id=useId(); return <span id={id}/>}
export default function Page(){return <main>{unknown && <Field/>}<Field/><Other/></main>}"#,
    );
    let ir = compile_page(&ctx, &alloc, &page, &[&outer, &inner]).unwrap();
    assert!(ir.unresolved > 0);
    let ids = ir.ids().unwrap();
    assert_eq!(ids.len(), 3, "{ids:?}");
    assert_ne!(
        ids[0].split_once(':').unwrap().0,
        ids[1].split_once(':').unwrap().0
    );
}

#[test]
fn lazy_imports_do_not_invalidate_initial_data() {
    use krate_ir::{ModuleSet, SourceLoader, compile_page_in};
    use oxc_allocator::Allocator;
    struct Loader;
    impl SourceLoader for Loader {
        fn resolve(&self, _: &str, spec: &str) -> Option<String> {
            Some(format!("{spec}.ts"))
        }
        fn load(&self, path: &str) -> Option<String> {
            Some(
                match path {
                    "./data.ts" => "export const rows = [{id:'a'}];",
                    "./lazy.ts" => "import {rows} from './data'; rows.push({id:'b'});",
                    _ => return None,
                }
                .into(),
            )
        }
    }
    let ctx = context();
    let alloc = Allocator::default();
    let mut set = ModuleSet::new();
    let src = "import {rows} from './data'; export default function Page(){return <button onClick={()=>import('./lazy')}>{rows.length}</button>}";
    let page = set.add_entry(&alloc, "page.tsx", src, &ctx.tiers).unwrap();
    set.load_imports(&alloc, &ctx.tiers, &Loader);
    assert_eq!(set.modules().len(), 3);
    let ir = compile_page_in(&ctx, &alloc, &set, page, &[]).unwrap();
    let out = krate_ir::html::render_page(&ir, Default::default());
    assert!(out.contains(">1</button>"), "{out}");
}

#[test]
fn a_declined_body_does_not_render_stale_locals() {
    // JavaScript: <p>2</p>. `new A()` runs now (A is only instantiated);
    // when anything in the body declines, a return that reads its locals is
    // left to the browser instead of shown with the values before.
    let src = "class A {}\nfunction counter(){ let n = 0; return { inc: () => ++n, get value(){ return n; } }; }\nexport default function Page(){ const c = counter(); c.inc(); c.inc(); new A(); return <p>{c.value}</p>; }";
    assert_eq!(html(src), "<p>2</p>");
    let declined = html(
        "function counter(){ let n = 0; return { inc: () => ++n, get value(){ return n; } }; }\nexport default function Page(){ const c = counter(); c.inc(); c.inc(); globalThis.unknownCall(); return <p>{c.value}</p>; }",
    );
    assert!(!declined.contains("<p>0</p>"), "stale render: {declined}");
}

#[test]
fn use_id_is_the_same_wherever_its_binding_is_read() {
    // The CSS scope lowering's shape: the scope's token is a useId binding
    // read by parts behind conditionals. Every radio of a choice shares one
    // name, and each label's `for` is its radio's id.
    let out = html(
        r#"import { __krateCssScope as $scope, createCSSChoice, createCSSRange } from "@krate/runtime";
import { useId as $id } from "react";
function Demo() {
  const t = $id();
  const c = $scope(createCSSChoice("a", ["a", "b"]), {"k":"choice","c":"krcx","as":"","kz":"","tr":"","it":"","pr":"","hp":"","se":false,"m":false,"nr":false,"i":"a"}, t, undefined, undefined);
  const level = createCSSRange(1, { min: 0, max: 3, step: 1 });
  return <div {...c.$root()}><section>
    <>{c.$radio("a") && <input {...c.$radio("a")} />}<label {...c.$label("a")}>A</label></>
    <>{c.$radio("b") && <input {...c.$radio("b")} />}<label {...c.$label("b")}>B</label></>
  </section><p>Level {level.current()}</p></div>;
}
export default function Page() { return <main><Demo /></main>; }"#,
    );
    let attr = |tag: &str, name: &str| -> Vec<String> {
        out.split(&format!("<{tag} "))
            .skip(1)
            .filter_map(|t| {
                let t = &t[..t.find('>')?];
                let v = t
                    .split(&format!(" {name}=\""))
                    .nth(1)
                    .or_else(|| t.strip_prefix(&format!("{name}=\"")))?;
                Some(v[..v.find('"')?].to_owned())
            })
            .collect()
    };
    let ids = attr("input", "id");
    let names = attr("input", "name");
    let fors = attr("label", "for");
    assert_eq!(ids.len(), 2, "{out}");
    assert_eq!(fors, ids, "{out}");
    assert!(names.iter().all(|n| *n == names[0]), "{out}");
}
