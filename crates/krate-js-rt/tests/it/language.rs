//! Corners of the language that the runtime keeps.

use krate_js_rt::builtins::json_parse;
use krate_js_rt::rt::{FnInfo, FnKind};
use krate_js_rt::{Cx, R, V, Vm};

fn name_of<'g>(cx: Cx<'g>, r: R<'g>) -> String {
    match r {
        Ok(_) => "returned".into(),
        Err(_) => {
            let e = cx.caught();
            let n = cx.get_named(e, "name").ok().unwrap();
            cx.show(n)
        }
    }
}

#[test]
fn endless_recursion_is_a_range_error() {
    static AGAIN: FnInfo = FnInfo::new(
        "again",
        |cx, _, this, _| {
            // Room for a frame of generated code.
            let frame = std::hint::black_box([V::Undef; 64]);
            let f = cx.get_named(V::Obj(cx.global()), "again")?;
            cx.call(f, this, &frame[..1])
        },
        0,
        FnKind::Arrow,
    );
    // The default stack of a thread, smaller than the one of a test run.
    std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(|| {
            let mut vm = Vm::new();
            vm.enter(|cx| {
                let f = cx.func(&AGAIN, &[]);
                cx.set_global("again", f);
                for _ in 0..3 {
                    let r = cx.call(f, V::Undef, &[]);
                    assert_eq!(name_of(cx, r), "RangeError");
                }
                let deep = "[".repeat(1_000_000);
                let r = json_parse(cx, &deep);
                assert_eq!(name_of(cx, r), "RangeError");
                let mut list = cx.array(Vec::new());
                for _ in 0..100_000 {
                    list = cx.array(vec![list]);
                }
                for method in ["toString", "flat"] {
                    let r = cx.call_named(list, method, &[V::Num(1e9)]);
                    assert_eq!(name_of(cx, r), "RangeError", "{method}");
                }
            });
        })
        .expect("a thread")
        .join()
        .expect("no overflow of the thread");
}

#[test]
fn an_array_inside_itself_joins_as_nothing() {
    let mut vm = Vm::new();
    vm.enter(|cx| {
        let a = cx.array(vec![V::Num(1.0), V::Num(2.0)]);
        cx.call_named(a, "push", &[a]).ok().unwrap();
        let s = cx.call_named(a, "join", &[]).ok().unwrap();
        assert_eq!(cx.show(s), "1,2,");
    });
}

#[test]
fn a_variable_without_a_value_yet_is_an_error() {
    let mut vm = Vm::new();
    vm.enter(|cx| {
        let r = cx.ready(V::Empty);
        assert_eq!(name_of(cx, r), "ReferenceError");
        assert!(matches!(cx.ready(V::Null), Ok(V::Null)));
    });
}

#[test]
fn weak_references_and_registries_change_with_collections() {
    static CLEANUP: FnInfo = FnInfo::new(
        "cleanup",
        |cx, _, _, args| {
            let line = cx.show(args[0]);
            cx.log(line);
            Ok(V::Undef)
        },
        1,
        FnKind::Arrow,
    );
    let mut vm = Vm::new();
    vm.enter(|cx| {
        let g = V::Obj(cx.global());
        let weak = cx.get_named(g, "WeakRef").ok().unwrap();
        let registry = cx.get_named(g, "FinalizationRegistry").ok().unwrap();
        let (kept, lost) = (V::Obj(cx.object()), V::Obj(cx.object()));
        let r = cx.construct(registry, &[cx.func(&CLEANUP, &[])]).ok().unwrap();
        for (name, target) in [("kept", kept), ("lost", lost)] {
            let w = cx.construct(weak, &[target]).ok().unwrap();
            cx.set_global(name, w);
            cx.call_named(r, "register", &[target, cx.str(name)])
                .ok()
                .unwrap();
        }
        cx.set_global("registry", r);
        cx.set_global("target", kept);
    });
    vm.collect();
    vm.enter(|cx| {
        let g = V::Obj(cx.global());
        for (name, alive) in [("kept", true), ("lost", false)] {
            let w = cx.get_named(g, name).ok().unwrap();
            let v = cx.call_named(w, "deref", &[]).ok().unwrap();
            assert_eq!(v.obj().is_some(), alive, "{name}");
        }
        cx.run_jobs();
        assert_eq!(cx.console.take(), ["lost"]);
    });
}

#[test]
fn a_weak_map_keeps_a_value_that_is_not_an_object() {
    let mut vm = Vm::new();
    vm.enter(|cx| {
        let class = cx.get_named(V::Obj(cx.global()), "WeakMap").ok().unwrap();
        let map = cx.construct(class, &[]).ok().unwrap();
        let key = V::Obj(cx.object());
        cx.call_named(map, "set", &[key, cx.bigint("12345678901234567890")])
            .ok()
            .unwrap();
        cx.set_global("map", map);
        cx.set_global("key", key);
    });
    vm.collect();
    vm.enter(|cx| {
        let g = V::Obj(cx.global());
        let map = cx.get_named(g, "map").ok().unwrap();
        let key = cx.get_named(g, "key").ok().unwrap();
        let v = cx.call_named(map, "get", &[key]).ok().unwrap();
        assert_eq!(cx.show(v), "12345678901234567890");
    });
}

#[test]
fn names_made_while_running_are_freed() {
    let mut vm = Vm::new();
    vm.enter(|cx| {
        let o = cx.object();
        cx.set_global("kept", V::Obj(o));
        cx.set_index(V::Obj(o), cx.str("stays-here"), V::Num(1.0))
            .ok()
            .unwrap();
    });
    vm.collect();
    let before = vm.enter(|cx| cx.made_names());
    vm.enter(|cx| {
        for i in 0..1000 {
            let o = V::Obj(cx.object());
            let key = cx.str(&format!("gone-{i}"));
            cx.set_index(o, key, V::Num(f64::from(i))).ok().unwrap();
            let v = cx.index(o, key).ok().unwrap();
            assert!(matches!(v, V::Num(n) if n == f64::from(i)));
        }
        assert!(cx.made_names() >= before + 1000);
    });
    vm.collect();
    vm.enter(|cx| {
        assert_eq!(cx.made_names(), before);
        let o = cx.get_named(V::Obj(cx.global()), "kept").ok().unwrap();
        // The name the runtime asks for is the one the object has.
        for key in [cx.str("stays-here"), cx.str("stays-here")] {
            assert!(matches!(cx.index(o, key), Ok(V::Num(n)) if n == 1.0));
        }
        let by_name = cx.get_named(o, "stays-here").ok().unwrap();
        assert!(matches!(by_name, V::Num(n) if n == 1.0));
    });
}
