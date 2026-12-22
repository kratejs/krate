//! Krate runtime APIs at build time: router hooks read the page's route;
//! resources, reducers, external stores and deferred values render their
//! initial values (Go's routehooks.go and suspense.go).

use crate::common::*;
use krate_ir::html::{RenderOptions, render_page};
use krate_ir::{Module, ModuleSet, PageRoute, RouteParam, compile_page_routed};
use oxc_allocator::Allocator;

fn routed(src: &str, route: Option<PageRoute>) -> (String, bool) {
    let ctx = context();
    let alloc = Allocator::default();
    let mut set = ModuleSet::new();
    let i = set
        .add_entry(&alloc, "page.tsx", src, &ctx.tiers)
        .expect("parse");
    let ir = compile_page_routed(&ctx, &alloc, &set, i, &[], None, route).expect("compile");
    (
        render_page(&ir, RenderOptions::default()),
        ir.needs_client(),
    )
}

fn html(src: &str) -> String {
    render_source(&context(), "page.tsx", src, false).expect("compile")
}

const NAV: &str = r#"import { usePathname, useParams, useSearchParams, useSelectedLayoutSegments, useSelectedLayoutSegment, krateCurrentRoute, useRouter } from '@krate/runtime';
export default function Page() {
  const path = usePathname();
  const { slug } = useParams();
  const q = useSearchParams();
  const segs = useSelectedLayoutSegments();
  const first = useSelectedLayoutSegment();
  const below = useSelectedLayoutSegment(undefined, 2);
  const now = krateCurrentRoute();
  const router = useRouter();
  return <nav>
    <a class={path === '/docs/intro' ? 'on' : ''} href="/docs/intro">Intro</a>
    <span>{slug}|{String(q.get('x'))}|{segs.join(',')}|{first}|{String(below)}|{now.pathname}{now.search}|{typeof router.push}</span>
  </nav>;
}"#;

#[test]
fn router_hooks_read_the_page_route() {
    let route = PageRoute {
        pathname: "/docs/intro/".into(),
        params: vec![("slug".into(), RouteParam::One("intro".into()))],
    };
    let (out, _) = routed(NAV, Some(route));
    assert_eq!(
        out,
        "<nav><a class=\"on\" href=\"/docs/intro\">Intro</a><span>intro|null|docs,intro|docs|null|/docs/intro|function</span></nav>"
    );
}

#[test]
fn router_hooks_without_a_route_stay_with_the_browser() {
    // A dynamic route's template: nothing is guessed.
    let (out, client) = routed(NAV, None);
    assert!(!out.contains("class=\"on\""), "{out}");
    assert!(!out.contains("intro|"), "{out}");
    assert!(client);
}

#[test]
fn catch_all_params_are_lists() {
    let route = PageRoute {
        pathname: "/shop/a/b".into(),
        params: vec![(
            "path".into(),
            RouteParam::Many(vec!["a".into(), "b".into()]),
        )],
    };
    let (out, _) = routed(
        "import { useParams } from '@krate/runtime';\nexport default function P() { const p = useParams(); return <p>{p.path.join('/')}</p>; }",
        Some(route),
    );
    assert_eq!(out, "<p>a/b</p>");
}

#[test]
fn resources_render_their_loading_state() {
    // Go: user.loading is true, user.state "unresolved", the data unknown.
    let out = html(
        r#"import { createResource, createSignal } from '@krate/runtime';
export default function P() {
  const [id] = createSignal(1);
  const [user, { refetch }] = createResource(() => id(), async (n) => `user-${n}`);
  return <div><p>{user.loading ? 'Loading...' : user()}</p><p>State: {user.state}</p><button onClick={() => refetch()}>R</button></div>;
}"#,
    );
    assert_eq!(
        out,
        "<div><p>Loading...</p><p>State: unresolved</p><button>R</button></div>"
    );
}

/// A page with a child that reads a resource with `options`.
fn resource_with(options: &str, props: &str) -> String {
    html(&format!(
        r#"import {{ createResource }} from '@krate/runtime';
function User(props) {{
  const [user, {{ optimistic }}] = createResource(1, async (n) => n, {options});
  return <p>{{user.loading ? 'Loading...' : JSON.stringify(user())}}|{{user.state}}</p>;
}}
export default function P() {{ return <User {props} />; }}"#
    ))
}

#[test]
fn resources_render_their_initial_data() {
    let ready = |v: &str| format!("<p>{v}|ready</p>");
    assert_eq!(
        resource_with("{ initialData: 'server' }", ""),
        ready("&quot;server&quot;"),
    );
    // Empty values are data.
    for v in ["null", "0", "\"\"", "false"] {
        assert_eq!(
            resource_with(&format!("{{ initialData: {v} }}"), ""),
            ready(&v.replace('"', "&quot;")),
            "{v}"
        );
    }
    // From props, also through an options variable.
    assert_eq!(
        resource_with(
            "{ key: 'u', initialData: props.user.id }",
            "user={{ id: 7 }}"
        ),
        ready("7")
    );
    assert_eq!(
        resource_with("props.options", "options={{ initialData: 7 }}"),
        ready("7")
    );
}

#[test]
fn resources_without_known_initial_data_render_the_loading_state() {
    let loading = "<p>Loading...|unresolved</p>";
    for options in [
        "{}",
        "{ key: 'u' }",
        "{ initialData: undefined }",
        "{ initialData: props.missing }",
        "undefined",
        "null",
        // Data only the browser has.
        "{ initialData: createResource(2, async (n) => n)[0]() }",
    ] {
        assert_eq!(resource_with(options, ""), loading, "{options}");
    }
    // Options that need the browser leave the component to it.
    let out = resource_with("{ initialData: window.__user }", "");
    assert!(!out.contains("ready"), "{out}");
}

/// Reading the data of a loading resource suspends the boundary around the
/// read, and only that one; asking whether it loads does not.
#[test]
fn a_loading_resource_shows_the_fallback() {
    let page = |markup: &str| {
        html(&format!(
            r#"import {{ createResource, Suspense }} from '@krate/runtime';
function Slow({{ data }}) {{ const [r] = createResource(1, async (n) => n, data); return <b>{{r()}}</b>; }}
function Careful() {{ const [r] = createResource(1, async (n) => n); return <b>{{r.loading ? 'busy' : r()}}</b>; }}
export default function P() {{ const [own] = createResource(1, async (n) => n); return <main>{markup}</main>; }}"#
        ))
    };
    for (markup, want) in [
        (
            "<Suspense fallback={<i>wait</i>}><Slow /></Suspense>",
            "<i>wait</i>",
        ),
        (
            "<Suspense fallback={<i>wait</i>}><p>{own()}</p></Suspense>",
            "<i>wait</i>",
        ),
        (
            "<Suspense fallback='outer'><p>text</p><Suspense fallback='inner'><Slow /></Suspense></Suspense>",
            "<p>text</p>inner",
        ),
        (
            "{own()}<Suspense fallback='wait'><p>text</p></Suspense>",
            "<p>text</p>",
        ),
        (
            "<Suspense fallback='wait'><Careful /></Suspense>",
            "<b>busy</b>",
        ),
        (
            "<Suspense fallback='wait'><Slow data={{ initialData: 7 }} /></Suspense>",
            "<b>7</b>",
        ),
    ] {
        assert_eq!(page(markup), format!("<main>{want}</main>"), "{markup}");
    }
}

#[test]
fn reducers_stores_and_deferred_values_start_from_their_initial_value() {
    let out = html(
        r#"import { createReducer, createExternalStore, createDeferredValue, createMemoDeps, createCallbackDeps, createEffectEvent, untrack } from '@krate/runtime';
const sub = () => () => {};
export default function P() {
  const [count] = createReducer((s: number, a: number) => s + a, 2, (n: number) => n * 10);
  const online = createExternalStore(sub, () => 'client', () => 'server');
  const plain = createExternalStore(sub, () => 'snap');
  const deferred = createDeferredValue(() => 'now', 'before');
  const memo = createMemoDeps(() => 'memo', () => [1]);
  const cb = createCallbackDeps(() => 'cb', () => [1]);
  const ev = createEffectEvent(() => 'ev');
  return <p>{count()}|{online()}|{plain()}|{deferred()}|{memo()}|{cb()()}|{ev()}|{untrack(() => 'u')}</p>;
}"#,
    );
    assert_eq!(out, "<p>20|server|snap|before|memo|cb|ev|u</p>");
}

#[test]
fn a_store_that_needs_the_browser_is_left_to_it() {
    let ctx = context();
    let alloc = Allocator::default();
    let src = "import { createExternalStore } from '@krate/runtime';\nexport default function P() { const w = createExternalStore(() => () => {}, () => window.innerWidth); return <p>{w()}</p>; }";
    let module = Module::parse(&alloc, "page.tsx", src, &ctx.tiers).expect("parse");
    let ir = krate_ir::compile_page(&ctx, &alloc, &module, &[]).expect("compile");
    assert!(ir.needs_client());
    assert_eq!(render_page(&ir, RenderOptions::default()), "<p></p>");
}
