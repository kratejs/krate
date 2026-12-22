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
    (render_page(&ir, RenderOptions::default()), ir.needs_client())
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
    assert!(examines(many, "return slug.join('/') ? <p>1</p> : <p>2</p>;"));
    // A page with its own params is not a template.
    assert!(!examines(RouteParam::One("a".into()), "return <p>{slug.toUpperCase()}</p>;"));
}

#[test]
fn use_reads_a_plain_value_as_itself() {
    let out = html(
        "import { use } from 'react';\nfunction Item({ params }) { const { id } = use(params); return <b>{id}</b>; }\nexport default function P() { return <Item params={{ id: 'x' }} />; }",
    );
    assert_eq!(out, "<b>x</b>");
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
