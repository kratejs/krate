//! The heap and objects of compiled page logic.

use krate_js_rt::object::{Ic, Kind};
use krate_js_rt::rt::{FnInfo, FnKind};
use krate_js_rt::{Cx, V, Vm};

fn code<'g>(cx: Cx<'g>, f: krate_js_rt::rt::Code, args: &[V<'g>]) -> V<'g> {
    f(cx, &[], V::Undef, args).ok().expect("no exception")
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
