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
        ..Default::default()
    };
    let (out, _) = routed(NAV, Some(route));
    assert_eq!(
        out,
        "<nav><a class=\"on\" href=\"/docs/intro\">Intro</a><span>intro|null|docs,intro|docs|null|/docs/intro|function</span></nav>"
    );
}

/// Serves the generated helper as `./next-router`.
struct Helper;

impl krate_ir::SourceLoader for Helper {
    fn resolve(&self, _importer: &str, spec: &str) -> Option<String> {
        (spec == "./next-router").then(|| "/app/next-router.ts".to_owned())
    }

    fn load(&self, _path: &str) -> Option<String> {
        Some(include_str!("../../../krate-tools/src/migrate/assets/next-router.ts").to_owned())
    }
}

/// The Pages Router helper `krate migrate nextjs` generates renders in a
/// static page: the address, the route's params and an empty query, as the
/// Pages Router prerenders.
#[test]
fn the_generated_next_router_helper_renders_at_build_time() {
    let src = "import { useRouter, withRouter } from './next-router';
const Named = withRouter(({ router }: any) => <u>{router.pathname}</u>);
export default function Page() {
  const { query, asPath, isReady } = useRouter();
  const t = query.ticket?.toString();
  return <main><h1>{asPath}</h1><b>{query.slug}</b>{t ? <i>ticket</i> : <s>{String(isReady)}</s>}<Named /></main>;
}";
    let route = PageRoute {
        pathname: "/docs/intro/".into(),
        params: vec![("slug".into(), RouteParam::One("intro".into()))],
        ..Default::default()
    };
    let ctx = context();
    let alloc = Allocator::default();
    let mut set = ModuleSet::new();
    let i = set
        .add_entry(&alloc, "/app/page.tsx", src, &ctx.tiers)
        .expect("parse");
    set.load_imports(&alloc, &ctx.tiers, &Helper);
    let ir = compile_page_routed(&ctx, &alloc, &set, i, &[], None, Some(route)).expect("compile");
    assert_eq!(
        render_page(&ir, RenderOptions::default()),
        "<main><h1>/docs/intro</h1><b>intro</b><s>true</s><u>/docs/intro</u></main>"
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

/// What a fallback template may do with a placeholder: write it, not read it.
#[test]
fn a_template_tells_when_it_depends_on_a_param() {
    let examines = |slug: RouteParam, body: &str| {
        let ctx = context();
        let alloc = Allocator::default();
        let src = format!(
            "import {{ useParams }} from '@krate/runtime';\nconst posts = [{{ slug: 'a', title: 'A' }}];\nexport default function P() {{ const {{ slug }} = useParams(); {body} }}"
        );
        let mut set = ModuleSet::new();
        let entry = set.add_entry(&alloc, "page.tsx", &src, &ctx.tiers).unwrap();
        let route = PageRoute {
            pathname: "/p/__KRATE_PARAMURL_slug__/".into(),
            params: vec![("slug".into(), slug)],
            prerendered: true,
        };
        krate_ir::compile_page_routed(&ctx, &alloc, &set, entry, &[], None, Some(route))
            .unwrap()
            .examines_params
    };
    let mark = || RouteParam::One("__KRATE_PARAM_slug__".into());
    for body in [
        "return <p id={slug} title={'x ' + slug}>{slug} {`a ${slug}`} {String(slug)} {JSON.stringify({ slug })} {['a', slug].join('/')}</p>;",
        "if (!slug) return <p>none</p>; return <p>{slug}</p>;",
        "return slug === undefined || slug == null ? <p>none</p> : <a href={`/p/${slug}`}>{slug}</a>;",
        "const other = 'x'; return <p>{posts.find((p) => p.slug === 'a').title}{other.toUpperCase()}{slug}</p>;",
    ] {
        assert!(!examines(mark(), body), "{body}");
    }
    for body in [
        "return <p>{posts.find((p) => p.slug === slug)?.title ?? 'none'}</p>;",
        "return <p>{slug.toUpperCase()}</p>;",
        "return <p>{slug.length}</p>;",
        "return <p>{({ a: 1 })[slug]}</p>;",
        "return <p>{['a'].includes(slug) ? 1 : 2}</p>;",
        "return <p>{new Map([['a', 1]]).get(slug)}</p>;",
        "return <p>{Number(slug) + 1}</p>;",
        "return <p>{slug * 2}</p>;",
        "return <p>{/^a/.test(slug) ? 1 : 2}</p>;",
        "switch (slug) { case 'a': return <p>1</p>; default: return <p>2</p>; }",
        "return <p>{encodeURIComponent(slug)}</p>;",
        "return <p>{slug > 'm' ? 1 : 2}</p>;",
    ] {
        assert!(examines(mark(), body), "{body}");
    }
    // An optional catch-all may match nothing.
    let many = RouteParam::Many(vec!["__KRATE_PARAM_slug__".into()]);
    assert!(examines(
        many,
        "return slug.join('/') ? <p>1</p> : <p>2</p>;"
    ));
    // A page with its own params is not a template.
    assert!(!examines(
        RouteParam::One("a".into()),
        "return <p>{slug.toUpperCase()}</p>;"
    ));
}

#[test]
fn use_reads_a_plain_value_as_itself() {
    let out = html(
        "import { use } from 'react';\nfunction Item({ params }) { const { id } = use(params); return <b>{id}</b>; }\nexport default function P() { return <Item params={{ id: 'x' }} />; }",
    );
    assert_eq!(out, "<b>x</b>");
}

#[test]
fn catch_all_params_are_lists() {
    let route = PageRoute {
        pathname: "/shop/a/b".into(),
        params: vec![(
            "path".into(),
            RouteParam::Many(vec!["a".into(), "b".into()]),
        )],
        ..Default::default()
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

/// Outside `<Suspense>` a loading resource reads undefined, as in the
/// browser's first render, and what it leaves out is not reported.
#[test]
fn a_loading_resource_leaves_nothing_out() {
    let page = |setup: &str, markup: &str| {
        let src = format!(
            r#"import {{ createExternalStore, createMemo, createResource, createSignal }} from '@krate/runtime';
const load = async (n: number) => ({{ name: 'x' + n, tags: ['a'] }});
function useUser() {{ const [r] = createResource(1, load); const name = r().name; return {{ data: r(), name, pending: r.loading, error: r.error }}; }}
const upper = (s: string) => s.toUpperCase();
export default function P() {{ const [id] = createSignal(1); const [item] = createResource(() => id(), load); {setup} return <main>{markup}</main>; }}"#
        );
        let ctx = context();
        let alloc = Allocator::default();
        let module = Module::parse(&alloc, "page.tsx", &src, &ctx.tiers).expect("parse");
        let ir = krate_ir::compile_page(&ctx, &alloc, &module, &[]).expect("compile");
        let left = ir
            .left_out
            .iter()
            .map(|(_, s)| s.source_text(&src).to_owned());
        let attrs = ir.left_out_attrs.iter().map(|(_, _, name)| name.clone());
        let html = render_page(&ir, RenderOptions::default());
        let html = html.replace("<main>", "").replace("</main>", "");
        (html, left.chain(attrs).collect::<Vec<_>>())
    };
    for (setup, markup, want) in [
        ("", "{item() && !item.loading && <b>{item()!.name}</b>}", ""),
        (
            "",
            "{item() ? <b>{item()!.name}</b> : <i>wait</i>}",
            "<i>wait</i>",
        ),
        ("", "<b>{item()?.name ?? 'none'}</b>", "<b>none</b>"),
        ("", "<b title={item()!.name}>{item()!.name}</b>", "<b></b>"),
        ("", "{item()!.tags.map((t) => <b>{t}</b>)}", ""),
        (
            "const data = item();",
            "{data ? <b>{data.name}</b> : <i>wait</i>}",
            "<i>wait</i>",
        ),
        (
            "const name = item()!.name; const big = upper(name);",
            "{item.loading ? <i>wait</i> : <b>{name}</b>}<p>{big}</p>",
            "<i>wait</i><p></p>",
        ),
        (
            "const { name, tags: [first] } = item()!;",
            "{item.loading && <i>wait</i>}<b>{name}{first}</b>",
            "<i>wait</i><b></b>",
        ),
        (
            "const name = createMemo(() => item()?.name ?? '-');",
            "<b>{name()}</b>",
            "<b>-</b>",
        ),
        (
            "const { data, name, pending, error } = useUser();",
            "{pending && <i>wait</i>}{error && <b>e</b>}{data && <b>{data.name}</b>}<p>{name}</p>",
            "<i>wait</i><p></p>",
        ),
        (
            "if (!item()) return <i>early</i>;",
            "<b>{item()!.name}</b>",
            "<i>early</i>",
        ),
    ] {
        assert_eq!(
            page(setup, markup),
            (want.to_owned(), vec![]),
            "{setup} {markup}"
        );
    }
    // What the browser alone knows is reported beside it.
    let (html, left) = page(
        "const w = createExternalStore(() => () => {}, () => window.innerWidth);",
        "{item() && <b />}<p>{w()}</p>",
    );
    assert_eq!((html.as_str(), left), ("<p></p>", vec!["w()".to_owned()]));
}

/// A signal read while the page renders makes the page the browser's,
/// wherever the signal comes from; the HTML has its first value.
#[test]
fn signals_read_through_helpers_need_the_browser() {
    let page = |setup: &str, markup: &str| {
        routed(
            &format!(
                "import {{ createSignal, createMemo, untrack }} from '@krate/runtime';\nfunction shared(key, make) {{ const all = (globalThis.__s ||= {{}}); if (!(key in all)) all[key] = make(); return all[key]; }}\nconst [a, setA] = shared('a', () => createSignal('a0'));\nconst store = shared('b', () => {{ const [v, set] = createSignal('b0'); return {{ v, set }}; }});\nconst text = {{ get now() {{ return a() + ''; }} }};\nexport default function Page() {{ {setup} return <p>{markup}</p>; }}"
            ),
            None,
        )
    };
    for (markup, html) in [
        ("{a()}", "a0"),
        ("{store.v()}", "b0"),
        ("{text.now}", "a0"),
        ("{a() === 'a0' ? <b>on</b> : null}", "<b>on</b>"),
        ("{untrack(() => 'x') + a()}", "xa0"),
    ] {
        assert_eq!(
            page("", markup),
            (format!("<p>{html}</p>"), true),
            "{markup}"
        );
    }
    // Signals the page does not read cost it nothing.
    assert!(!page("", "x").1);
}
