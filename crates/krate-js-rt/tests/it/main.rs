//! The heap and objects of compiled page logic.

use krate_js_rt::object::{Ic, Kind};
use krate_js_rt::rt::{FnInfo, FnKind};
use krate_js_rt::{Cx, V, Vm};

#[cfg(feature = "doc")]
mod direct;
mod language;

fn code<'g>(cx: Cx<'g>, f: krate_js_rt::rt::Code, args: &[V<'g>]) -> V<'g> {
    f(cx, &[], V::Undef, args).expect("no exception")
}

/// A run goes by the shapes it saw, and as written for every other object.
#[test]
fn a_run_of_writes_follows_what_changes() {
    use krate_js_rt::rt::{ModInfo, NameList, Lit};
    use krate_js_rt::runs::{LAST, Run, Step, VALUE};
    static A: [Lit; 2] = [const { Lit::new() }; 2];
    static I: [Ic; 6] = [const { Ic::new() }; 6];
    static RUN: Run = Run {
        lits: &A,
        ics: &I,
        first: 0,
        // `this.x = this.y = v; that.x = this.y`
        steps: &[Step(0, 1, VALUE, 0), Step(0, 0, LAST, 0), Step(1, 0, 0, 1)],
    };
    static M: ModInfo = ModInfo {
        url: "/runs.js",
        id: std::sync::atomic::AtomicU32::new(0),
        vars: 0,
        shapes: 0,
        names: NameList { text: "xy", ends: &[1, 2] },
        lits: &A,
        exports: &[],
        deps: &[],
        hoist: |_| Ok(()),
        run: |_, _, _, _| Ok(V::Undef),
        direct: None,
    };
    static SETTER: FnInfo = FnInfo::new(
        "",
        |cx, _, _, args| {
            cx.set_global("heard", args[0]);
            Ok(V::Undef)
        },
        1,
        FnKind::Arrow,
    );
    let mut vm = Vm::new();
    vm.enter(|cx| {
        cx.set_global("proto", V::Obj(cx.object()));
        assert!(cx.run_module(&M).is_ok());
    });
    for round in 0..6 {
        vm.enter(|cx| {
            let m = cx.module(&M);
            let proto = cx.get_named(V::Obj(cx.global()), "proto").ok().unwrap();
            let class = cx.get_named(V::Obj(cx.global()), "Object").ok().unwrap();
            let a = cx.call_named(class, "create", &[proto]).ok().unwrap();
            let (a, b) = (a.obj().unwrap(), cx.object());
            if round == 4 {
                let own = proto.obj().unwrap();
                cx.define_acc(own, cx.atom("y"), None, Some(cx.func(&SETTER, &[])), 6);
            }
            let text = cx.str(&format!("the value of round {round}"));
            assert!(cx.run_steps(m, 0, &RUN, &[V::Obj(a), V::Obj(b)], &[krate_js_rt::slot::to_slot(text)]).is_ok());
            let get = |o, n: &str| cx.get_named(V::Obj(o), n).ok().unwrap();
            assert!(get(a, "x").strict_eq(text));
            assert_eq!(get(a, "y").strict_eq(text), round < 4);
            assert_eq!(get(b, "x").strict_eq(text), round < 4);
            if round >= 4 {
                assert!(get(cx.global(), "heard").strict_eq(text));
            }
        });
        // The shapes it remembers stay, and what it wrote is found.
        vm.collect();
    }
}

#[test]
fn cycles_are_freed_and_roots_are_kept() {
    let mut vm = Vm::new();
    vm.collect();
    let before = vm.enter(|cx| cx.pools.objs.len());
    for _ in 0..3 {
        vm.enter(|cx| {
            for i in 0..1000 {
                let (a, b) = (cx.object(), cx.object());
                cx.set_named(V::Obj(a), "b", V::Obj(b)).ok().unwrap();
                cx.set_named(V::Obj(b), "a", V::Obj(a)).ok().unwrap();
                if i == 0 {
                    cx.set_global("kept", V::Obj(a));
                }
            }
        });
        vm.collect();
        assert_eq!(vm.enter(|cx| cx.pools.objs.len()), before + 2);
    }
    vm.enter(|cx| {
        let a = cx.get_named(V::Obj(cx.global()), "kept").ok().unwrap();
        let b = cx.get_named(a, "b").ok().unwrap();
        assert!(cx.get_named(b, "a").ok().unwrap().strict_eq(a));
    });
}

#[test]
fn weak_maps_keep_values_as_long_as_keys() {
    let mut vm = Vm::new();
    vm.enter(|cx| {
        let class = cx.get_named(V::Obj(cx.global()), "WeakMap").ok().unwrap();
        let map = cx.construct(class, &[]).ok().unwrap();
        let (kept, lost) = (V::Obj(cx.object()), V::Obj(cx.object()));
        // The value of one key is the next key.
        let second = V::Obj(cx.object());
        for (k, v) in [
            (kept, second),
            (second, cx.str("end")),
            (lost, V::Obj(cx.object())),
        ] {
            cx.call_named(map, "set", &[k, v]).ok().unwrap();
        }
        cx.set_global("map", map);
        cx.set_global("key", kept);
    });
    for _ in 0..2 {
        vm.collect();
        vm.enter(|cx| {
            let g = V::Obj(cx.global());
            let (map, key) = (
                cx.get_named(g, "map").ok().unwrap(),
                cx.get_named(g, "key").ok().unwrap(),
            );
            let second = cx.call_named(map, "get", &[key]).ok().unwrap();
            let end = cx.call_named(map, "get", &[second]).ok().unwrap();
            assert_eq!(cx.show(end), "end");
            let V::Obj(o) = map else { panic!() };
            let Kind::Weak(w) = &o.kind else { panic!() };
            assert_eq!(w.borrow().len(), 2);
        });
    }
}

#[test]
fn precise_sums_round_once() {
    Vm::new().enter(|cx| {
        let math = cx.get_named(V::Obj(cx.global()), "Math").expect("Math");
        let sum = |values: &[f64]| {
            let input = cx.array(values.iter().copied().map(V::Num).collect());
            let value = cx.call_named(math, "sumPrecise", &[input]).expect("sum");
            cx.to_num(value).expect("number")
        };
        assert_eq!(sum(&[]).to_bits(), (-0.0_f64).to_bits());
        assert_eq!(sum(&[1e100, 1.0, -1e100]), 1.0);
        assert_eq!(sum(&[f64::MAX, f64::MAX, -f64::MAX]), f64::MAX);
        assert_eq!(sum(&[1.0, f64::EPSILON / 2.0]), 1.0);
        assert_eq!(sum(&[1.0, f64::EPSILON / 2.0, f64::from_bits(1)]), 1.0 + f64::EPSILON);
        assert!(sum(&[f64::INFINITY, f64::NEG_INFINITY]).is_nan());
    });
}

#[test]
fn caches_see_changes_of_prototypes() {
    static IC: Ic = Ic::new();
    let mut vm = Vm::new();
    vm.enter(|cx| {
        let proto = cx.object();
        let o = V::Obj(cx.alloc_with(proto, Kind::Plain));
        let a = cx.atom("late");
        let read = || cx.get(o, a, &IC).ok().unwrap();
        for _ in 0..3 {
            assert!(matches!(read(), V::Undef));
        }
        cx.set_named(V::Obj(proto), "late", V::Num(1.0))
            .ok()
            .unwrap();
        for _ in 0..3 {
            assert!(matches!(read(), V::Num(1.0)));
        }
        cx.set_named(o, "late", V::Num(2.0)).ok().unwrap();
        assert!(matches!(read(), V::Num(2.0)));
        let V::Obj(own) = o else { return };
        cx.delete(own, a).ok().unwrap();
        assert!(matches!(read(), V::Num(1.0)));
        cx.delete(proto, a).ok().unwrap();
        assert!(matches!(read(), V::Undef));
    });
}

#[test]
fn tables_keep_order_and_have_one_zero() {
    let mut t = krate_js_rt::object::Table::default();
    t.set(V::Num(-0.0), V::Bool(false));
    for i in 0..40 {
        t.set(V::Num(i as f64), V::Num(i as f64));
    }
    let (mut pos, mut last) = (0, 0);
    let mut seen = Vec::new();
    // An iteration goes on where it was while entries before it go away.
    while let Some((k, _)) = t.after(&mut pos, &mut last) {
        let V::Num(n) = k else { panic!() };
        assert!(n.is_sign_positive());
        seen.push(n as i32);
        t.delete(k);
    }
    assert_eq!(seen, (0..40).collect::<Vec<_>>());
    assert!(t.is_empty());
}

#[test]
fn jobs_run_in_order_and_errors_are_reported() {
    static LATER: FnInfo = FnInfo::new(
        "later",
        |cx, _, _, _| cx.type_error("from a job"),
        0,
        FnKind::Arrow,
    );
    let mut vm = Vm::new();
    vm.enter(|cx| {
        let f = cx.func(&LATER, &[]);
        let p = cx.promise_of(V::Num(1.0));
        cx.then(p, f, V::Undef);
        cx.run_jobs();
        assert_eq!(
            cx.console.take(),
            ["Uncaught (in promise) TypeError: from a job"]
        );
        let v = code(
            cx,
            |cx, _, _, a| cx.add_values(a[0], a[1]),
            &[V::Num(1.0), cx.str("x")],
        );
        assert_eq!(cx.show(v), "1x");
    });
}

#[cfg(feature = "doc")]
mod page {
    //! The DOM over a real document, driven as the renderer does it.

    use krate_js_rt::abi::{Host, outcome};
    use krate_js_rt::builtins::json_text;
    use krate_js_rt::doc_host::DocHost;
    use krate_js_rt::rt::{FnInfo, FnKind};
    use krate_js_rt::{Cx, V, Vm};

    fn page(html: &str, f: impl for<'g> FnOnce(Cx<'g>, V<'g>)) -> Vm {
        let doc = krate_doc::Doc::load(html, &krate_doc::Options::new(".", "index.html"));
        let host: Box<dyn Host> = Box::new(DocHost::new(doc, "http://localhost/a/").unwrap());
        let mut vm = Vm::new();
        vm.enter(|cx| {
            cx.open(host, &[]);
            let document = cx.get_named(V::Obj(cx.global()), "document").ok().unwrap();
            f(cx, document);
        });
        vm
    }

    fn by_id<'g>(cx: Cx<'g>, document: V<'g>, id: &str) -> V<'g> {
        cx.call_named(document, "getElementById", &[cx.str(id)])
            .ok()
            .unwrap()
    }

    #[test]
    fn events_go_down_and_up_and_can_be_prevented() {
        static LOG: FnInfo = FnInfo::new(
            "log",
            |cx, env, this, a| {
                fn part<'g>(cx: Cx<'g>, v: V<'g>, n: &str) -> String {
                    cx.get_named(v, n)
                        .ok()
                        .map(|v| cx.show(v))
                        .unwrap_or_default()
                }
                cx.log(format!(
                    "{} {} {}",
                    cx.show(env[0]),
                    part(cx, this, "id"),
                    part(cx, a[0], "clientX")
                ));
                if part(cx, this, "id") == "outer" {
                    cx.call_named(a[0], "preventDefault", &[])?;
                }
                Ok(V::Undef)
            },
            1,
            FnKind::Arrow,
        );
        page("<div id=outer><p id=inner>x</p></div>", |cx, document| {
            for (id, capture) in [("outer", true), ("outer", false), ("inner", false)] {
                let f = cx.func(&LOG, &[cx.str(if capture { "down" } else { "up" })]);
                let args = [cx.str("click"), f, V::Bool(capture)];
                cx.call_named(by_id(cx, document, id), "addEventListener", &args)
                    .ok()
                    .unwrap();
            }
            let inner = by_id(cx, document, "inner");
            let V::Obj(o) = inner else { panic!() };
            let krate_js_rt::object::Kind::Host(krate_js_rt::dom::HostKind::Node(n)) = &o.kind
            else {
                panic!()
            };
            assert_eq!(
                cx.user_event("click", *n, true, &[7.0, 8.0], ""),
                outcome::PREVENTED
            );
            assert_eq!(
                cx.console.take(),
                ["down outer 7", "up inner 7", "up outer 7"]
            );
            assert_eq!(cx.user_event("keydown", *n, true, &[], "a"), 0);
        });
    }

    #[test]
    fn user_events_preserve_document_modifiers() {
        use krate_doc::{MOD_ALT, MOD_CTRL, MOD_META, MOD_SHIFT};

        static LOG: FnInfo = FnInfo::new(
            "log",
            |cx, _, _, args| {
                let mut pressed = Vec::new();
                for key in ["shiftKey", "ctrlKey", "altKey", "metaKey"] {
                    if cx.get_named(args[0], key)?.truthy() {
                        pressed.push(key);
                    }
                }
                cx.log(pressed.join("+"));
                Ok(V::Undef)
            },
            1,
            FnKind::Arrow,
        );
        page("<button id=b>Press</button>", |cx, document| {
            let target = cx.dom.get().unwrap().host.element_by_id("b").unwrap();
            let log = cx.func(&LOG, &[]);
            for (event, text) in [("keydown", "t\u{1}KeyT"), ("click", ""), ("wheel", "")] {
                cx.call_named(document, "addEventListener", &[cx.str(event), log])
                    .ok()
                    .unwrap();
                for mods in [
                    0,
                    MOD_SHIFT,
                    MOD_CTRL,
                    MOD_ALT,
                    MOD_META,
                    MOD_CTRL | MOD_ALT,
                ] {
                    let data = [0.0, 0.0, 0.0, 0.0, f64::from(mods)];
                    cx.user_event(event, target, true, &data, text);
                }
                assert_eq!(
                    cx.console.take(),
                    [
                        "",
                        "shiftKey",
                        "ctrlKey",
                        "altKey",
                        "metaKey",
                        "ctrlKey+altKey"
                    ],
                    "{event}"
                );
            }
        });
    }

    #[test]
    fn detached_trees_live_as_long_as_an_object_of_them() {
        let mut vm = page(
            "<main id=m><ul id=l><li>1</li><li id=k>2</li></ul></main>",
            |cx, document| {
                let list = by_id(cx, document, "l");
                cx.set_global("kept", by_id(cx, document, "k"));
                cx.call_named(list, "remove", &[]).ok().unwrap();
            },
        );
        vm.collect();
        // The item is held, and with it the whole tree.
        vm.enter(|cx| {
            let kept = cx.get_named(V::Obj(cx.global()), "kept").ok().unwrap();
            let list = cx.get_named(kept, "parentNode").ok().unwrap();
            let html = cx.get_named(list, "outerHTML").ok().unwrap();
            assert_eq!(
                cx.show(html),
                "<ul id=\"l\"><li>1</li><li id=\"k\">2</li></ul>"
            );
            assert_eq!(cx.node_count().1, 1);
            cx.set_global("kept", V::Undef);
        });
        vm.collect();
        assert_eq!(vm.enter(|cx| cx.node_count().1), 0);
    }

    /// What listens to nodes in the document, in a template, in a tree that a
    /// script holds, and in one that nobody does.
    #[test]
    fn a_collection_of_what_is_new_drops_the_trees_that_nothing_uses() {
        static HEARD: FnInfo = FnInfo::new(
            "heard",
            |cx, env, _, _| {
                cx.log(cx.show(env[0]));
                Ok(V::Undef)
            },
            1,
            FnKind::Arrow,
        );
        fn listen<'g>(cx: Cx<'g>, to: V<'g>, says: &str) {
            let f = cx.func(&HEARD, &[cx.str(says)]);
            cx.call_named(to, "addEventListener", &[cx.str("click"), f]).ok().unwrap();
        }
        fn click<'g>(cx: Cx<'g>, on: V<'g>) {
            cx.call_named(on, "click", &[]).ok().unwrap();
        }
        fn global<'g>(cx: Cx<'g>, name: &str) -> V<'g> {
            cx.get_named(V::Obj(cx.global()), name).ok().unwrap()
        }
        fn child<'g>(cx: Cx<'g>, of: V<'g>) -> V<'g> {
            cx.get_named(of, "firstChild").ok().unwrap()
        }
        let mut vm = page(
            "<main id=m><p id=a>a</p><p id=b>b</p><p id=c>c</p><template id=t><i>t</i></template></main>",
            |cx, document| {
                cx.set_global("document", document);
                cx.set_global("held", by_id(cx, document, "a"));
            },
        );
        vm.collect();
        for round in 0..4 {
            vm.enter(|cx| {
                let document = global(cx, "document");
                // Listens in the document, and no script holds it.
                listen(cx, by_id(cx, document, "m"), "main hears");
                // Goes into the old tree that a script holds, and one more.
                let html = cx.str(&format!("<b>new {round}</b>"));
                let a = global(cx, "held");
                cx.set_named(a, "innerHTML", html).ok().unwrap();
                listen(cx, child(cx, a), &format!("b hears {round}"));
                if round == 1 {
                    cx.call_named(a, "remove", &[]).ok().unwrap();
                    cx.call_named(by_id(cx, document, "b"), "remove", &[]).ok().unwrap();
                }
                // Nobody holds these.
                let made = cx.call_named(document, "createElement", &[cx.str("div")]).ok().unwrap();
                listen(cx, made, "never");
                cx.set_named(made, "innerHTML", cx.str("<u>u</u>")).ok().unwrap();
                listen(cx, child(cx, made), "never");
                // What a template holds is outside, and stays.
                let content = cx.get_named(by_id(cx, document, "t"), "content").ok().unwrap();
                listen(cx, child(cx, content), "in a template");
            });
            vm.collect_new_checked();
            vm.enter(|cx| {
                (0..2000).for_each(|i| _ = cx.array(vec![cx.str(&format!("other text {i}")); 3]));
                // The one held, and what was in it, which was old already.
                assert_eq!(cx.node_count().1, if round == 0 { 0 } else { round + 1 }, "round {round}");
                cx.console.take();
                let document = global(cx, "document");
                click(cx, child(cx, global(cx, "held")));
                click(cx, by_id(cx, document, "m"));
                let content = cx.get_named(by_id(cx, document, "t"), "content").ok().unwrap();
                click(cx, child(cx, content));
                let said = cx.console.take().join(",");
                assert!(said.contains(&format!("b hears {round}")), "{said}");
                assert_eq!(said.matches("main hears").count(), if round == 0 { 2 } else { round + 1 }, "{said}");
                assert_eq!(said.matches("in a template").count(), round + 1, "{said}");
                assert!(!said.contains("never"));
            });
        }
        vm.enter(|cx| cx.set_global("held", V::Undef));
        vm.collect();
        assert_eq!(vm.enter(|cx| cx.node_count().1), 0);
    }

    #[test]
    fn the_renderer_tells_a_script_without_making_code() {
        static GOT: FnInfo = FnInfo::new(
            "changed",
            |cx, _, _, a| {
                let list = cx.array(a.to_vec());
                let text = json_text(cx, &[list])?;
                cx.log(cx.show(text));
                Ok(V::Undef)
            },
            2,
            FnKind::Arrow,
        );
        page("<p></p>", |cx, _| {
            assert!(!cx.tell("krate.user", "changed", "[]").ok().unwrap());
            let o = cx.object();
            cx.define(o, cx.atom("changed"), cx.func(&GOT, &[]), 7);
            let at = cx.symbol_for("krate.user".into());
            cx.define(cx.global(), at, V::Obj(o), 7);
            assert!(
                cx.tell("krate.user", "changed", "[12, {\"a\": [null]}]")
                    .ok()
                    .unwrap()
            );
            assert_eq!(cx.console.take(), ["[12,{\"a\":[null]}]"]);
        });
    }
}

#[cfg(all(feature = "doc", feature = "web-parts"))]
mod web;

/// Compiled code calls its own functions directly, so nothing counts them.
#[test]
fn endless_direct_recursion_throws() {
    fn forever<'g>(cx: Cx<'g>, env: &[V<'g>], this: V<'g>, args: &[V<'g>]) -> krate_js_rt::R<'g> {
        cx.check_stack()?;
        // A frame of the size that generated code has.
        let frame = std::hint::black_box([args.len() as u64; 32]);
        let r = forever(cx, env, this, args);
        std::hint::black_box(frame);
        r
    }
    let mut vm = Vm::new();
    for _ in 0..2 {
        vm.enter(|cx| {
            assert!(forever(cx, &[], V::Undef, &[]).is_err());
            let name = cx.get_named(cx.caught(), "name").ok().unwrap();
            assert_eq!(cx.show(name), "RangeError");
        });
    }
}

fn say<'g>(_: Cx<'g>, _: &[V<'g>], _: V<'g>, _: &[V<'g>]) -> krate_js_rt::R<'g> {
    Ok(V::Num(1.0))
}

#[test]
fn a_function_with_a_prototype_is_not_taken_for_one_without() {
    static ARROW: FnInfo = FnInfo::new("arrow", say, 0, FnKind::Arrow);
    static PLAIN: FnInfo = FnInfo::new("plain", say, 0, FnKind::Function);
    let mut vm = Vm::new();
    vm.enter(|cx| {
        let ic = Ic::new();
        let a = cx.names.prototype;
        // Both have the shape of functions without properties.
        for _ in 0..3 {
            let (arrow, plain) = (cx.func(&ARROW, &[]), cx.func(&PLAIN, &[]));
            assert!(cx.get(arrow, a, &ic).ok().unwrap().nullish());
            assert!(cx.get_atom(arrow, a).ok().unwrap().nullish());
            let p = cx.get(plain, a, &ic).ok().unwrap();
            assert!(p.obj().is_some());
            assert!(cx.get_atom(plain, a).ok().unwrap().strict_eq(p));
        }
    });
}

#[test]
fn one_place_reads_all_kinds_of_values() {
    let mut vm = Vm::new();
    vm.enter(|cx| {
        let ic = Ic::new();
        let a = cx.atom("tell");
        let own = cx.object();
        cx.define(own, a, V::Num(7.0), 7);
        let heir = cx.object();
        cx.set_proto(heir, Some(own));
        let all = [
            (V::Obj(own), 7.0),
            (V::Obj(heir), 7.0),
            (cx.str("text"), 1.0),
            (V::Num(3.0), 2.0),
            (V::Bool(true), 3.0),
        ];
        for (name, x) in [("String", 1.0), ("Number", 2.0), ("Boolean", 3.0)] {
            let class = cx.get_named(V::Obj(cx.global()), name).ok().unwrap();
            let proto = cx.get_atom(class, cx.names.prototype).ok().unwrap();
            cx.set_atom(proto, a, V::Num(x)).ok().unwrap();
        }
        for _ in 0..3 {
            for (v, x) in all {
                let got = cx.get(v, a, &ic).ok().unwrap();
                assert!(got.strict_eq(V::Num(x)), "{} {x}", cx.show(got));
            }
        }
        // A property that comes in between is seen by the same place.
        cx.define(heir, a, V::Num(8.0), 7);
        assert!(cx.get(V::Obj(heir), a, &ic).ok().unwrap().strict_eq(V::Num(8.0)));
        assert!(cx.get(V::Undef, a, &ic).is_err());
        let list = cx.array(vec![V::Null; 5]);
        for v in [list, cx.str("abcde")] {
            let n = cx.get(v, cx.names.length, &ic).ok().unwrap();
            assert!(n.strict_eq(V::Num(5.0)));
        }
    });
}

#[test]
fn objects_follow_the_number_of_their_shape() {
    let mut vm = Vm::new();
    vm.enter(|cx| {
        let ic = Ic::new();
        // More properties than objects share a shape for.
        let o = cx.object();
        let names: Vec<_> = (0..60).map(|i| cx.atom(&format!("n{i}"))).collect();
        for (i, n) in names.iter().enumerate() {
            cx.set(V::Obj(o), *n, V::Num(i as f64), &ic).ok().unwrap();
        }
        let ics: Vec<Ic> = names.iter().map(|_| Ic::new()).collect();
        let read = |skip: usize| {
            for (i, n) in names.iter().enumerate().filter(|(i, _)| *i != skip) {
                let v = cx.get(V::Obj(o), *n, &ics[i]).ok().unwrap();
                assert!(v.strict_eq(V::Num(i as f64)), "n{i} is {}", cx.show(v));
            }
        };
        read(99);
        read(99);
        assert!(cx.delete(o, names[4]).ok().unwrap());
        read(4);
        assert!(cx.get(V::Obj(o), names[4], &ics[4]).ok().unwrap().nullish());
        cx.set(V::Obj(o), names[4], V::Num(4.0), &ics[4]).ok().unwrap();
        read(99);
    });
}

#[test]
fn copies_and_constructors_keep_objects_apart() {
    let mut vm = Vm::new();
    for _ in 0..3 {
        vm.enter(|cx| {
            let names: Vec<_> = (0..6).map(|i| cx.atom(&format!("p{i}"))).collect();
            // A place has one name.
            let places: Vec<_> = names.iter().map(|_| Ic::new()).collect();
            let ic = &places[0];
            let made: Vec<_> = (0..3)
                .map(|k| {
                    let o = V::Obj(cx.object());
                    for (i, n) in names.iter().enumerate() {
                        cx.set(o, *n, V::Num((k * 10 + i) as f64), &places[i]).ok().unwrap();
                    }
                    o
                })
                .collect();
            let copy = V::Obj(cx.object());
            cx.copy_props(copy, made[1], &[]).ok().unwrap();
            cx.set_atom(copy, names[5], V::Num(-1.0)).ok().unwrap();
            cx.set_atom(made[1], names[4], V::Num(-2.0)).ok().unwrap();
            let read = |o| -> Vec<f64> {
                let one = |n: &_| cx.to_num(cx.get_atom(o, *n).ok().unwrap()).ok().unwrap();
                names.iter().map(one).collect()
            };
            assert_eq!(read(copy), [10.0, 11.0, 12.0, 13.0, 14.0, -1.0]);
            assert_eq!(read(made[1]), [10.0, 11.0, 12.0, 13.0, -2.0, 15.0]);
            assert_eq!(read(made[2]), [20.0, 21.0, 22.0, 23.0, 24.0, 25.0]);
            // A closed object takes nothing new, whatever is known of its shape.
            let closed = cx.object();
            closed.fix();
            assert!(cx.set(V::Obj(closed), names[0], V::Null, ic).is_err());
            // A setter further up is asked, also when others got a property.
            static SET: FnInfo = FnInfo::new("p0", |cx, _, this, args| {
                cx.set_named(this, "seen", args[0])?;
                Ok(V::Undef)
            }, 1, FnKind::Arrow);
            let proto = cx.object();
            let child = || {
                let o = cx.object();
                cx.set_proto(o, Some(proto));
                o
            };
            cx.set(V::Obj(child()), names[0], V::Num(1.0), ic).ok().unwrap();
            cx.define_acc(proto, names[0], None, Some(cx.func(&SET, &[])), 7);
            let o = child();
            cx.set(V::Obj(o), names[0], V::Num(3.0), ic).ok().unwrap();
            let seen = cx.get_named(V::Obj(o), "seen").ok().unwrap();
            assert!(seen.strict_eq(V::Num(3.0)));
        });
        // Remembered shapes are not kept over a collection.
        vm.collect();
    }
}

#[test]
fn texts_that_grow_are_texts_like_others() {
    let mut vm = Vm::new();
    vm.enter(|cx| {
        let mut s = cx.str("start ");
        let mut kept = Vec::new();
        let mut want = String::from("start ");
        for i in 0..300 {
            let piece = if i == 200 { "\u{e9}".to_string() } else { format!("<{i}>") };
            s = cx.plus(&[s, cx.str(&piece)]).ok().unwrap();
            want.push_str(&piece);
            if i % 50 == 0 {
                kept.push((s, want.clone()));
                // Two texts go on from the same one.
                let other = cx.plus(&[s, V::Num(i as f64), cx.str("!")]).ok().unwrap();
                assert_eq!(cx.show(other), format!("{want}{i}!"));
            }
        }
        assert_eq!(cx.show(s), want);
        for (s, want) in kept {
            assert_eq!(cx.show(s), want);
            assert!(s.strict_eq(cx.str(&want)));
        }
        let twice = cx.plus(&[s, s]).ok().unwrap();
        assert_eq!(cx.show(twice), want.repeat(2));
    });
    vm.collect();
}

#[test]
fn text_methods_look_at_the_edges() {
    let mut vm = Vm::new();
    vm.enter(|cx| {
        fn ask<'g>(cx: Cx<'g>, s: &str, f: &str, args: &[V<'g>]) -> String {
            cx.show(cx.call_named(cx.str(s), f, args).ok().unwrap())
        }
        let n = |x: f64| V::Num(x);
        assert_eq!(ask(cx, "abc", "charCodeAt", &[n(-1.0)]), "NaN");
        assert_eq!(ask(cx, "abc", "charCodeAt", &[n(-0.5)]), "97");
        assert_eq!(ask(cx, "abc", "charCodeAt", &[n(f64::NAN)]), "97");
        assert_eq!(ask(cx, "abc", "charCodeAt", &[n(3.0)]), "NaN");
        assert_eq!(ask(cx, "abc", "charAt", &[n(-1.0)]), "");
        assert_eq!(ask(cx, "abc", "charAt", &[n(2.9)]), "c");
        for (s, x, at, want) in [
            ("abc", "b", 1.0, "true"),
            ("abc", "", 9.0, "true"),
            ("abc", "c", 9.0, "false"),
            ("abc", "abcd", 0.0, "false"),
            ("\u{e9}t\u{e9}", "t", 1.0, "true"),
            ("\u{e9}t\u{e9}", "t\u{e9}", 1.0, "true"),
            ("abc", "\u{e9}", 0.0, "false"),
        ] {
            assert_eq!(ask(cx, s, "startsWith", &[cx.str(x), n(at)]), want, "{s} {x} {at}");
        }
        for (s, x, want) in [("abc", "bc", "true"), ("abc", "xabc", "false"), ("\u{e9}a", "a", "true"), ("a", "", "true")] {
            assert_eq!(ask(cx, s, "endsWith", &[cx.str(x)]), want, "{s} {x}");
        }
    });
}

#[test]
fn remainders_are_those_of_the_language() {
    use krate_js_rt::ops::{rem, to_int32};
    for (a, b, want) in [(7.0, 3.0, 1.0), (-7.0, 3.0, -1.0), (7.0, -3.0, 1.0), (7.5, 2.0, 1.5), (3e10, 7.0, 3e10 % 7.0), (5.0, 5.0, 0.0)] {
        assert_eq!(rem(a, b), want);
    }
    assert!(rem(-4.0, 2.0).is_sign_negative() && rem(-0.0, 2.0).is_sign_negative());
    assert!(rem(0.0, 2.0) == 0.0 && !rem(0.0, 2.0).is_sign_negative());
    assert!(rem(1.0, 0.0).is_nan() && rem(f64::NAN, 1.0).is_nan());
    assert_eq!(rem(1.0, f64::INFINITY), 1.0);
    for (n, want) in [(1.9, 1), (-1.9, -1), (2147483648.0, i32::MIN), (4294967297.0, 1), (-2147483649.0, i32::MAX), (f64::NAN, 0), (f64::INFINITY, 0), (-0.0, 0), (1e300, 0)] {
        assert_eq!(to_int32(n), want, "{n}");
    }
}

#[test]
fn writes_by_a_name_that_is_a_value() {
    let mut vm = Vm::new();
    vm.enter(|cx| {
        // The names of objects used as tables, which are read in between.
        let keys: Vec<_> = (0..5).map(|i| cx.atom_value(cx.atom(&format!("k{i}")))).collect();
        for round in 0..4 {
            let o = V::Obj(cx.object());
            for (i, k) in keys.iter().enumerate() {
                cx.set_index(o, *k, V::Num(i as f64)).ok().unwrap();
                assert!(cx.index(o, *k).ok().unwrap().strict_eq(V::Num(i as f64)));
                cx.set_index(o, *k, V::Num((i + round) as f64)).ok().unwrap();
            }
            for (i, k) in keys.iter().enumerate() {
                assert!(cx.index(o, *k).ok().unwrap().strict_eq(V::Num((i + round) as f64)));
            }
        }
        // One that may not be written stays, and says so.
        let o = cx.object();
        let a = cx.atom("k0");
        cx.define(o, a, V::Num(1.0), 2);
        for _ in 0..3 {
            assert!(cx.index(V::Obj(o), keys[0]).ok().unwrap().strict_eq(V::Num(1.0)));
            assert!(cx.set_index(V::Obj(o), keys[0], V::Num(2.0)).is_err());
        }
    });
}

#[test]
fn a_text_has_its_own_length_and_places() {
    let mut vm = Vm::new();
    vm.enter(|cx| {
        let class = cx.get_named(V::Obj(cx.global()), "String").ok().unwrap();
        let proto = cx.get_atom(class, cx.names.prototype).ok().unwrap();
        let key = |name: &str| cx.atom_value(cx.atom(name));
        let text = cx.str("abc");
        for _ in 0..3 {
            // What the prototype answers is remembered for it, not for texts.
            for name in ["length", "0", "7"] {
                cx.index(proto, key(name)).ok().unwrap();
            }
            for (name, want) in [("length", "3"), ("0", "a"), ("7", "undefined")] {
                assert_eq!(cx.show(cx.index(text, key(name)).ok().unwrap()), want, "{name}");
                let got = cx.get(text, cx.atom(name), &Ic::new()).ok().unwrap();
                assert_eq!(cx.show(got), want, "{name}");
            }
        }
    });
}

/// Everything old that gets something new: the collection of what is new has to
/// find it there. `check` puts one text into each and reads them all.
#[test]
fn what_is_new_lives_in_what_is_old() {
    let mut vm = Vm::new();
    let run = |vm: &mut Vm, js: &dyn for<'g> Fn(Cx<'g>, V<'g>)| {
        vm.enter(|cx| {
            let all = cx.get_named(V::Obj(cx.global()), "all").ok().unwrap();
            js(cx, all);
        });
    };
    fn get<'g>(cx: Cx<'g>, v: V<'g>, n: &str) -> String {
        cx.show(cx.get_named(v, n).ok().unwrap())
    }
    fn new<'g>(cx: Cx<'g>, class: &str) -> V<'g> {
        let c = cx.get_named(V::Obj(cx.global()), class).ok().unwrap();
        cx.construct(c, &[]).ok().unwrap()
    }
    vm.enter(|cx| {
        let all = V::Obj(cx.object());
        cx.set_global("all", all);
        for (name, v) in [
            ("plain", V::Obj(cx.object())),
            ("grown", V::Obj(cx.object())),
            ("table", V::Obj(cx.object())),
            ("empty", cx.array(Vec::new())),
            ("few", cx.array_of(&[V::Null, V::Null])),
            ("many", cx.array(vec![V::Null; 100])),
            ("map", new(cx, "Map")),
            ("set", new(cx, "Set")),
            ("weak", new(cx, "WeakMap")),
            ("cell", cx.func(&READ, &[cx.var(V::Null)])),
        ] {
            cx.set_named(all, name, v).ok().unwrap();
        }
        let table = cx.get_named(all, "table").ok().unwrap();
        for i in 0..if cfg!(miri) { 71 } else { 100 } {
            cx.set_named(table, &format!("p{i}"), V::Null).ok().unwrap();
        }
    });
    vm.collect();
    for round in 0..if cfg!(miri) { 2 } else { 5 } {
        run(&mut vm, &|cx, all| {
            let fresh = |of: &str| cx.str(&format!("a text of {of} made in round {round}"));
            let at = |n: &str| cx.get_named(all, n).ok().unwrap();
            let inner = V::Obj(cx.object());
            cx.set_named(inner, "deep", fresh("deep")).ok().unwrap();
            cx.set_named(at("plain"), "x", inner).ok().unwrap();
            let name = format!("made{round}");
            cx.set_named(at("grown"), &name, fresh("grown")).ok().unwrap();
            cx.set_named(at("table"), "p70", fresh("table")).ok().unwrap();
            cx.call_named(at("empty"), "push", &[fresh("empty")]).ok().unwrap();
            cx.set_index(at("few"), V::Num(1.0), fresh("few")).ok().unwrap();
            cx.set_index(at("many"), V::Num(99.0), fresh("many")).ok().unwrap();
            cx.call_named(at("map"), "set", &[V::Num(1.0), fresh("map")]).ok().unwrap();
            cx.call_named(at("set"), "add", &[fresh("set")]).ok().unwrap();
            cx.call_named(at("weak"), "set", &[at("plain"), fresh("weak")]).ok().unwrap();
            cx.call(at("cell"), V::Undef, &[fresh("cell")]).ok().unwrap();
        });
        vm.collect_new_checked();
        // What was freed is used again before anything is read.
        vm.enter(|cx| {
            let n = if cfg!(miri) { 60 } else { 3000 };
            (0..n).for_each(|i| _ = cx.array(vec![cx.str(&format!("other {i}")); 3]));
        });
        run(&mut vm, &|cx, all| {
            let text = |of: &str| format!("a text of {of} made in round {round}");
            let at = |n: &str| cx.get_named(all, n).ok().unwrap();
            let inner = cx.get_named(at("plain"), "x").ok().unwrap();
            assert_eq!(get(cx, inner, "deep"), text("deep"));
            assert_eq!(get(cx, at("grown"), &format!("made{round}")), text("grown"));
            assert_eq!(get(cx, at("table"), "p70"), text("table"));
            assert_eq!(get(cx, at("empty"), &round.to_string()), text("empty"));
            assert_eq!((get(cx, at("few"), "1"), get(cx, at("many"), "99")), (text("few"), text("many")));
            let read = |n: &str, k| cx.show(cx.call_named(at(n), "get", &[k]).ok().unwrap());
            assert_eq!(read("map", V::Num(1.0)), text("map"));
            assert_eq!(read("weak", at("plain")), text("weak"));
            let has = cx.call_named(at("set"), "has", &[cx.str(&text("set"))]);
            assert!(has.is_ok_and(V::truthy));
            assert_eq!(cx.show(cx.call(at("cell"), V::Undef, &[]).ok().unwrap()), text("cell"));
        });
        if round == 3 {
            vm.collect();
        }
    }
}

/// Gives what it captured, after putting an argument there.
static READ: FnInfo = FnInfo::new(
    "",
    |_, env, _, args| {
        let V::Cell(c) = env[0] else { return Ok(V::Undef) };
        args.first().inspect(|v| c.v.set(**v));
        Ok(c.v.get())
    },
    1,
    FnKind::Arrow,
);

#[test]
fn a_collection_of_what_is_new_leaves_the_old() {
    let mut vm = Vm::new();
    vm.collect();
    let count = |vm: &mut Vm| vm.enter(|cx| (cx.pools.objs.len(), cx.pools.strs.len()));
    let before = count(&mut vm);
    let make = |vm: &mut Vm| {
        vm.enter(|cx| {
            let o = V::Obj(cx.object());
            cx.set_named(o, "text", cx.str("a text that is long enough")).ok().unwrap();
            cx.set_global("held", o);
            (0..if cfg!(miri) { 30 } else { 500 }).for_each(|_| _ = cx.array_of(&[cx.str("gone soon after it was made"), o]));
        });
    };
    make(&mut vm);
    vm.collect_new_checked();
    let one = count(&mut vm);
    assert_eq!((one.0, one.1 - before.1), (before.0 + 1, 1));
    // The one before died, but it was old already.
    make(&mut vm);
    vm.collect_new_checked();
    assert_eq!(count(&mut vm).0, before.0 + 2);
    vm.collect();
    assert_eq!(count(&mut vm), one);
}

/// A write that nobody noted, as a mistake in the runtime would do it.
#[test]
#[should_panic(expected = "in use would be freed")]
fn a_write_that_is_not_noted_is_found() {
    let mut vm = Vm::new();
    vm.enter(|cx| cx.set_global("held", cx.array_of(&[V::Null, V::Null])));
    vm.collect();
    vm.enter(|cx| {
        let held = cx.get_named(V::Obj(cx.global()), "held").ok().unwrap();
        let items = held.obj().and_then(|o| o.array()).unwrap();
        items.borrow()[0].set(cx.str("a text that is only here"));
    });
    vm.collect_new_checked();
}

/// What is too little to collect between two tasks goes when nobody waits.
#[test]
fn a_moment_of_rest_is_used_for_less() {
    let mut vm = Vm::new();
    let count = |vm: &mut Vm| vm.enter(|cx| cx.pools.objs.len());
    let make = |vm: &mut Vm, n: usize| vm.enter(|cx| (0..n).for_each(|_| _ = cx.object()));
    let start = count(&mut vm);
    make(&mut vm, 50_000);
    vm.still();
    assert_eq!(count(&mut vm), start + 50_000, "the page just came");
    vm.collect();
    let before = count(&mut vm);
    make(&mut vm, 100);
    vm.still();
    assert_eq!(count(&mut vm), before + 100, "not worth it");
    make(&mut vm, 25_000);
    vm.tidy();
    assert_eq!(count(&mut vm), before + 25_100, "not while the page works");
    vm.still();
    assert_eq!(count(&mut vm), before);
}

#[test]
fn a_page_at_rest_keeps_no_empty_chunks() {
    let mut vm = Vm::new();
    vm.rest();
    let before = vm.enter(|cx| cx.pools.objs.capacity());
    let work = |vm: &mut Vm| vm.enter(|cx| (0..20_000).for_each(|_| _ = cx.object()));
    work(&mut vm);
    vm.collect();
    assert!(vm.enter(|cx| cx.pools.objs.capacity()) > before + 5000);
    vm.rest();
    assert!(vm.enter(|cx| cx.pools.objs.capacity()) <= before + 512);
    work(&mut vm);
}

#[test]
fn a_realm_moves_to_the_thread_of_its_document() {
    let made = std::thread::spawn(|| {
        let mut vm = Vm::new();
        vm.enter(|cx| cx.set_global("made", V::Obj(cx.object())));
        krate_js_rt::heap::Unopened::new(vm)
    });
    let mut vm = made.join().expect("a realm").take();
    vm.collect();
    vm.enter(|cx| {
        let made = cx.get_named(V::Obj(cx.global()), "made").ok().unwrap();
        cx.set_named(made, "x", cx.str("y")).ok().unwrap();
        // The limit of the stack is the one of this thread.
        assert!(cx.check_stack().is_ok());
    });
    vm.collect();
    vm.enter(|cx| {
        let made = cx.get_named(V::Obj(cx.global()), "made").ok().unwrap();
        let x = cx.get_named(made, "x").ok().unwrap();
        assert_eq!(cx.show(x), "y");
    });
}
