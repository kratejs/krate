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
