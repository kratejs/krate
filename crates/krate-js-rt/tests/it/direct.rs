//! Ports of the runtime (`krate_js_rt::direct`) against what the functions
//! they replace give, on a small document. That whole pages do the same is
//! compared with the script engine outside of the tests.

use krate_js_rt::direct::{
    Core, DirectInfo, Var, adopt, classes, effect_of, elements, list, render, signals, spread,
};
use krate_js_rt::doc_host::DocHost;
use krate_js_rt::object::Kind;
use krate_js_rt::rt::{Code, FnInfo, FnKind, ModInfo, Module, NameList, P};
use krate_js_rt::{Cx, V, Vm};
use std::path::Path;

/// What stands for the compiled functions a port calls.
static STUBS: &[(&str, Code)] = &[
    ("class-helpers#twMerge", |cx, _, _, args| {
        // Counts how often it is asked.
        let n = cx.get_named(V::Obj(cx.global()), "merges")?;
        let n = if let V::Num(n) = n { n } else { 0.0 };
        cx.set_global("merges", V::Num(n + 1.0));
        Ok(cx.str(&format!("<{}>", cx.to_string(args[0])?)))
    }),
    ("client#isSuspend", |_, _, _, _| Ok(V::Bool(false))),
];

static MOD: ModInfo = ModInfo {
    url: "/runtime.js",
    id: std::sync::atomic::AtomicU32::new(0),
    vars: 0,
    shapes: 0,
    names: NameList {
        text: "",
        ends: &[],
    },
    lits: &[],
    exports: &[],
    deps: &[],
    hoist: |_| Ok(()),
    run: |_, _, _, _| Ok(V::Undef),
    direct: Some(&DirectInfo {
        vars: &[],
        fns: STUBS,
    }),
};

fn on_page(f: impl for<'g> FnOnce(Cx<'g>, &'g Module<'g>)) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages");
    let doc = krate_doc::Doc::open(&krate_doc::Options::new(&dir, "page.html")).expect("the page");
    let url = format!("{}/page.html", krate_doc::ORIGIN);
    let host = DocHost::new(doc, &url).expect("an address");
    Vm::new().enter(|cx| {
        cx.open(Box::new(host), &[]);
        cx.register(&MOD);
        f(cx, cx.module(&MOD));
    });
}

fn text<'g>(cx: Cx<'g>, v: V<'g>) -> String {
    let Ok(s) = cx.to_string(v) else {
        panic!("a text")
    };
    s
}

fn object<'g>(cx: Cx<'g>, all: &[(&str, V<'g>)]) -> V<'g> {
    let o = cx.object();
    for (name, v) in all {
        cx.define(o, cx.atom(name), *v, 7);
    }
    V::Obj(o)
}

fn keys<'g>(cx: Cx<'g>, v: V<'g>) -> String {
    let V::Obj(o) = v else { panic!("an object") };
    let keys = cx.enum_keys(o).ok().expect("names");
    let keys: Vec<_> = keys.into_iter().map(|a| cx.atom_name(a)).collect();
    keys.join(" ")
}

#[test]
fn a_spread_reads_its_parts_when_it_is_read() {
    on_page(|cx, m| {
        let first = object(cx, &[("a", V::Num(1.0)), ("b", V::Num(2.0))]);
        let second = object(cx, &[("b", V::Num(3.0)), ("c", V::Num(4.0))]);
        let v = spread::spread(cx, m, V::Undef, &[first, V::Null, second])
            .ok()
            .unwrap();
        assert_eq!(keys(cx, v), "a b c");
        let get = |v, n| text(cx, cx.get_named(v, n).ok().unwrap());
        assert_eq!(get(v, "b"), "3");
        // Written later, seen now; and nothing comes from the prototype.
        cx.set_named(first, "d", V::Num(5.0)).ok().unwrap();
        assert_eq!(
            (get(v, "d"), get(v, "toString")),
            ("5".into(), "undefined".into())
        );
        let V::Obj(o) = v else { panic!() };
        assert!(!cx.has(o, cx.atom("toString")).ok().unwrap());
        assert!(cx.has(o, cx.atom("a")).ok().unwrap());

        let omit = cx.array(vec![cx.str("b"), cx.str("d")]);
        let rest = spread::rest(cx, m, V::Undef, &[v, omit]).ok().unwrap();
        assert_eq!(
            (keys(cx, rest), get(rest, "b")),
            ("a c".into(), "undefined".into())
        );
        // A copy of it has values, as one of a `Proxy` with getters.
        let V::Obj(o) = rest else { panic!() };
        let own = cx.own(o, cx.atom("c")).ok().unwrap().expect("a property");
        assert!(own.flags() & krate_js_rt::object::ACC != 0);
        assert!(cx.own(o, cx.atom("b")).ok().unwrap().is_none());
    });
}

#[test]
fn a_text_of_classes_is_merged_once() {
    on_page(|cx, m| {
        let on = object(cx, &[("on", V::Bool(true)), ("off", V::Num(0.0))]);
        let list = cx.array(vec![cx.str("b"), V::Null, on, V::Num(3.0)]);
        let args = [cx.str("a"), list, V::Bool(false), cx.str("")];
        let all = classes::clsx(cx, m, V::Undef, &args).ok().unwrap();
        assert_eq!(text(cx, all), "a b on 3");
        for _ in 0..3 {
            let v = classes::merge(cx, m, &args).expect("known").ok().unwrap();
            assert_eq!(text(cx, v), "<a b on 3>");
        }
        let n = cx.get_named(V::Obj(cx.global()), "merges").ok().unwrap();
        assert_eq!(text(cx, n), "1");
    });
}

#[test]
fn a_description_takes_the_nodes_that_are_there() {
    on_page(|cx, m| {
        let doc = cx.get_named(V::Obj(cx.global()), "document").ok().unwrap();
        let el = cx
            .call_named(doc, "createElement", &[cx.str("div")])
            .ok()
            .unwrap();
        let html =
            "<!--x--><p class=\"old\" onclick=\"x\">some text</p><b>bold</b><i>left over</i>";
        cx.set_named(el, "innerHTML", cx.str(html)).ok().unwrap();
        let get = |v, n| cx.get_named(v, n).ok().unwrap();
        let p = get(get(el, "firstElementChild"), "firstChild");

        let build = |tag: &str, props, child| {
            let args = [cx.str(tag), props, child];
            render::h(cx, m, V::Undef, &args).ok().unwrap()
        };
        // Inside `withVNodes`, `h` describes.
        let c = Core::new(cx, m);
        let tags = Kind::Set(Box::default());
        c.s(Var::SvgTags, V::Obj(cx.alloc(P::Set, tags)));
        c.add(Var::VnodeDepth, 1.0);
        let style = object(cx, &[("marginTop", V::Num(4.0)), ("opacity", V::Num(0.5))]);
        let props = object(cx, &[("class", cx.str("new")), ("style", style)]);
        let first = build("p", props, cx.str("some"));
        let list = cx.array(vec![first, build("u", V::Null, V::Num(1.0))]);
        c.add(Var::VnodeDepth, -1.0);

        let cursor = object(
            cx,
            &[
                ("parent", el),
                ("next", get(el, "firstChild")),
                ("end", V::Null),
            ],
        );
        adopt::adopt_value(cx, m, V::Undef, &[list, cursor])
            .ok()
            .unwrap();
        adopt::remove_rest(cx, m, V::Undef, &[cursor, V::Null])
            .ok()
            .unwrap();
        assert_eq!(
            text(cx, get(el, "innerHTML")),
            "<!--x--><p class=\"new\" style=\"margin-top: 4px; opacity: 0.5;\">some</p><u>1</u>"
        );
        // The text that was there still is.
        let now = get(get(el, "firstElementChild"), "firstChild");
        assert!(now.strict_eq(p));
    });
}

#[test]
fn a_style_that_is_gone_is_taken_away() {
    on_page(|cx, m| {
        let doc = cx.get_named(V::Obj(cx.global()), "document").ok().unwrap();
        let el = cx
            .call_named(doc, "createElement", &[cx.str("div")])
            .ok()
            .unwrap();
        for style in [
            object(cx, &[("color", cx.str("red")), ("--n", V::Num(3.0))]),
            object(
                cx,
                &[("WebkitBoxFlex", V::Num(2.0)), ("width", V::Num(0.0))],
            ),
        ] {
            elements::apply_style(cx, m, V::Undef, &[el, style])
                .ok()
                .unwrap();
        }
        let left = cx
            .call_named(el, "getAttribute", &[cx.str("style")])
            .ok()
            .unwrap();
        let left = text(cx, left);
        assert!(!left.contains("color") && !left.contains("--n"), "{left}");
        assert!(left.contains("width: 0"), "{left}");
    });
}

#[test]
fn a_component_ends_with_what_it_shows() {
    on_page(|cx, m| {
        let c = Core::new(cx, m);
        let owner = render::child_owner(c, None);
        c.s(Var::CurrentOwner, owner);
        let inner = render::child_owner(c, None);
        c.s(Var::CurrentOwner, inner);
        let e = signals::new_effect(c, signals::Body::Nothing).ok().unwrap();
        c.s(Var::CurrentOwner, V::Null);
        let state = effect_of(e).expect("an effect");
        assert!(!state.disposed.get());
        render::unmount(cx, m, V::Undef, &[owner]).ok().unwrap();
        // With the components in it, and their effects.
        let gone = |o| cx.get_named(o, "disposed").ok().unwrap().truthy();
        assert!(gone(owner) && gone(inner) && state.disposed.get());
    });
}

static ITSELF: FnInfo = FnInfo::new("", |_, _, _, args| Ok(args[0]), 1, FnKind::Arrow);

/// The compiled code gives a row of the server that is one element no markers:
/// it is its own start and end.
#[test]
fn rows_that_are_one_element_move_and_go() {
    // Many rows are removed in another way than a few.
    for count in [3, 12] {
        on_page(|cx, m| {
            let get = |v, n| cx.get_named(v, n).ok().unwrap();
            let doc = get(V::Obj(cx.global()), "document");
            let el = cx
                .call_named(doc, "createElement", &[cx.str("ul")])
                .ok()
                .unwrap();
            let html: String = (0..count).map(|i| format!("<li>{i}</li>")).collect();
            let html = format!("<!--k:1;1-->{html}<!--/k:1;1-->");
            cx.set_named(el, "innerHTML", cx.str(&html)).ok().unwrap();
            let start = get(el, "firstChild");
            let mut at = start;
            let row = |i: i32| {
                at = get(at, "nextSibling");
                let i = V::Num(f64::from(i));
                object(
                    cx,
                    &[
                        ("key", cx.str(&format!("${}", text(cx, i)))),
                        ("item", i),
                        ("index", i),
                        ("start", at),
                        ("end", at),
                        ("setItem", V::Null),
                        ("setIndex", V::Null),
                        ("live", V::Bool(true)),
                    ],
                )
            };
            let rows: Vec<_> = (0..count).map(row).collect();
            let state = object(
                cx,
                &[
                    ("start", start),
                    ("end", get(el, "lastChild")),
                    ("rows", cx.array(rows)),
                    ("keyFn", cx.func(&ITSELF, &[])),
                    ("render", V::Null),
                    ("accessor", V::Bool(true)),
                    ("usesIndex", V::Bool(false)),
                ],
            );
            let show = |items: &[i32]| {
                let items = items.iter().map(|i| V::Num(f64::from(*i))).collect();
                list::update(cx, m, V::Undef, &[state, cx.array(items)])
                    .ok()
                    .unwrap();
                let html: String = text(cx, get(el, "innerHTML"));
                html.replace("<!--k:1;1-->", "[")
                    .replace("<!--/k:1;1-->", "]")
            };
            assert_eq!(show(&[2, 0]), "[<li>2</li><li>0</li>]");
            assert_eq!(show(&[0, 2]), "[<li>0</li><li>2</li>]");
            assert_eq!(show(&[]), "[]");
        });
    }
}
