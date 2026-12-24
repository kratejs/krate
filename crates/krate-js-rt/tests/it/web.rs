//! The scripts of `tests/pages`, compiled, on a document. What each prints is
//! what `krate-headless` prints for it on the script engine.

use krate_js_rt::doc_host::{DocHost, advance};
use krate_js_rt::dom::Late;
use krate_js_rt::heap::Running;
use krate_js_rt::rt::{FnInfo, FnKind, ModInfo};
use krate_js_rt::{Cx, V, Vm};
use std::path::Path;
use std::rc::Rc;

use krate_js_rt::fixtures as built;

thread_local! {
    /// What keeps a node outside of the document at the end of a run.
    static KEPT: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

fn run(name: &str) -> Vec<String> {
    run_with(name, false, false)
}

fn run_collecting(name: &str, stress: bool) -> Vec<String> {
    run_with(name, stress, false)
}

/// With `late`, parts of the platform run when the script asks for them.
fn run_with(name: &str, stress: bool, late: bool) -> Vec<String> {
    let (_, parts, script) = built::FIXTURES
        .iter()
        .find(|f| f.0 == name)
        .expect("a page of that name");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages");
    let mut options = krate_doc::Options::new(&dir, "page.html");
    options.viewport = (1280, 800);
    let doc = krate_doc::Doc::open(&options).expect("the page");
    let url = format!("{}/page.html", krate_doc::ORIGIN);
    let host = DocHost::new(doc, &url)
        .expect("an address")
        .files(&dir)
        .virtual_clock();
    let shared = host.shared();
    shared.stress.set(stress);
    let part = |n: &str| -> &ModInfo {
        let found = krate_js_rt::web_parts::ALL.iter().find(|p| p.0 == n);
        found.expect("a part").1
    };
    // What an edit says, to the script that asked for it.
    let running = Rc::new(Running::default());
    let (again, scripted) = (running.clone(), host.scripted());
    host.set_user_hook(Rc::new(move |e, _| {
        let (numbers, strings) = scripted.told(e, false);
        let strings: Vec<_> = strings.iter().map(|b| String::from_utf8_lossy(b)).collect();
        again
            .again(|cx| cx.told(e.name, &numbers, &strings))
            .unwrap_or(false)
    }));
    let mut vm = Vm::new();
    running.enter(&mut vm, |cx| {
        let waiting: &[Late] = if late {
            krate_js_rt::web_parts::LATE
        } else {
            &[]
        };
        cx.open_with(Box::new(host), &[], waiting);
        let waits = |m: &ModInfo| waiting.iter().any(|l| std::ptr::eq(l.module, m));
        let parts = parts.iter().map(|p| part(p)).filter(|m| !waits(m));
        for m in parts.chain([*script]) {
            if cx.run_module(m).is_err() {
                cx.report();
            }
            cx.run_jobs();
        }
        cx.loaded();
    });
    // The events of animations wait for one after another.
    let long = if name == "animation_events" { 2000.0 } else { 500.0 };
    advance(&mut vm, &shared, long);
    let lines = vm.enter(|cx| cx.console.take());
    KEPT.with(|k| k.replace(vm.path_to_detached()));
    lines
        .iter()
        .map(|l| {
            let level = ["log: ", "info: ", "warn: ", "error: ", "debug: "];
            level.iter().find_map(|p| l.strip_prefix(p)).unwrap_or(l)
        })
        .map(str::to_string)
        .collect()
}

#[track_caller]
fn check(name: &str) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages");
    let want = std::fs::read_to_string(dir.join(format!("{name}.out"))).expect("the output");
    assert_eq!(run(name).join("\n"), want.trim_end());
    let late = run_with(name, false, true).join("\n");
    assert_eq!(late, want.trim_end(), "with parts that run late");
}

#[test]
fn animations_of_scripts_are_those_of_the_engine() {
    check("animations");
}

#[test]
fn css_animations_and_transitions_tell_scripts() {
    check("animation_events");
}

#[test]
fn tree_walkers_and_ranges() {
    check("walker");
}

#[test]
fn layout_observers_fire() {
    check("observers");
}

/// 41 elements were watched and are gone.
#[test]
fn observers_do_not_outlive_what_they_watch() {
    check("watchers");
    assert_eq!(KEPT.with(std::cell::RefCell::take), None);
}

/// Of what changed, in a box that scrolls, with thresholds, and in a hidden one.
#[test]
fn observers_ask_about_all_targets_at_once() {
    check("watching");
}

#[test]
fn mutation_observers_get_records() {
    check("mutation");
}

/// Without them the client router throws at every link.
#[test]
fn links_have_the_tokens_of_their_rel() {
    check("links");
}

#[test]
fn links_and_scripts_that_a_script_makes_load() {
    check("loads");
}

#[test]
fn a_page_hears_when_the_session_goes_back() {
    check("history");
}

#[test]
fn media_queries() {
    check("media");
}

#[test]
fn storage_and_addresses() {
    check("storage");
}

#[test]
fn requests_are_answered_with_streams() {
    check("net");
}

#[test]
fn forms_validate_and_submit() {
    check("forms");
}

#[test]
fn boxes_inline_style_classes_and_data() {
    check("layout");
}

#[test]
fn the_object_of_an_assignment_comes_first() {
    check("order");
}

#[test]
fn paths_are_measured_and_pictures_load() {
    check("svg");
}

/// Realms in one program, as windows are, number their modules alike.
#[test]
fn pages_with_other_modules_run_side_by_side() {
    for name in ["net", "forms", "net", "walker", "storage", "forms"] {
        check(name);
    }
}

#[test]
fn a_page_is_copied_as_the_docs_theme_does_it() {
    check("copy");
}

#[test]
fn ranges_the_selection_commands_and_their_events() {
    check("editing");
}

#[test]
fn popovers_open_and_close_by_script_and_by_their_buttons() {
    check("popover");
}

#[test]
fn what_is_hidden_from_above_has_no_box() {
    check("hidden");
}

#[test]
fn labels_are_left_from_inside_a_try() {
    check("jumps");
}

#[test]
fn numbers_and_text_are_written_as_browsers_do() {
    check("numbers");
}

/// What the renderer sends for keys: Escape closes a modal dialog, and after
/// an Enter in a field its form is submitted.
#[test]
fn escape_closes_a_dialog_and_enter_submits_a_form() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages");
    let mut options = krate_doc::Options::new(dir, "keys.html");
    options.viewport = (800, 600);
    let doc = krate_doc::Doc::open(&options).expect("a page");
    let host = DocHost::new(doc, "http://localhost/").expect("an address");
    let mut vm = Vm::new();
    vm.enter(|cx| {
        cx.open(Box::new(host), &[]);
        for (name, m) in krate_js_rt::web_parts::ALL {
            if ["web_events", "web_exception", "web_url", "web_forms"].contains(name) {
                cx.run_module(m).ok().expect("a part");
            }
        }
    });
    vm.enter(|cx| {
        let doc = cx.get_named(V::Obj(cx.global()), "document").ok().unwrap();
        let by = |id: &str| {
            cx.call_named(doc, "getElementById", &[cx.str(id)])
                .ok()
                .unwrap()
        };
        let dialog = by("d");
        cx.call_named(dialog, "showModal", &[]).ok().unwrap();
        listen(cx, "cancel", dialog);
        listen(cx, "close", dialog);
        listen(cx, "submit", by("f"));
        listen(cx, "submit", by("g"));
        let node = |id: &str| {
            let dom = cx.dom.get().expect("a document");
            dom.host.element_by_id(id).expect("a node")
        };
        let escaped = cx.user_event("keydown", node("in"), true, &[], "Escape");
        assert_eq!(escaped, krate_js_rt::abi::outcome::HANDLED);
        cx.user_event("implicitsubmit", node("q"), false, &[], "");
        cx.user_event("implicitsubmit", node("only"), false, &[], "");
        while cx.turn(false) == Some(0.0) {}
        assert_eq!(cx.console.take().join(" "), "cancel submit submit close");
    });
}

fn listen<'g>(cx: Cx<'g>, name: &str, on: V<'g>) {
    let f = cx.func(&HEARD, &[cx.str(name)]);
    cx.call_named(on, "addEventListener", &[cx.str(name), f])
        .ok()
        .expect("added");
}

static HEARD: FnInfo = FnInfo::new(
    "",
    |cx, env, _, args| {
        cx.log(cx.show(env[0]));
        // A form is not sent away in a test; a dialog closes.
        if let Some(e) = args.first()
            && cx.show(env[0]) == "submit"
        {
            cx.call_named(*e, "preventDefault", &[])?;
        }
        Ok(V::Undef)
    },
    1,
    FnKind::Arrow,
);

#[test]
fn what_the_parts_keep_survives_a_collection_after_each_task() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages");
    for (name, ..) in built::FIXTURES {
        // The renderer's tests drive those without output.
        let Ok(want) = std::fs::read_to_string(dir.join(format!("{name}.out"))) else {
            continue;
        };
        assert_eq!(
            run_collecting(name, true).join("\n"),
            want.trim_end(),
            "{name}"
        );
    }
}

#[test]
fn what_nobody_caught_reaches_the_window() {
    check("errors");
}

#[test]
fn what_a_page_logs_reaches_the_host() {
    use krate_js_rt::page::{Page, Scripts, Site};
    use krate_logic_abi::Logic;
    let (_, _, script) = built::FIXTURES
        .iter()
        .find(|f| f.0 == "popover")
        .expect("a page");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages");
    let doc = krate_doc::Doc::open(&krate_doc::Options::new(&dir, "page.html")).expect("the page");
    let url = format!("{}/page.html", krate_doc::ORIGIN);
    let host = DocHost::new(doc, &url).expect("an address");
    let shared = host.shared();
    let parts = ["web_popover"].map(|n| {
        let found = krate_js_rt::web_parts::ALL.iter().find(|p| p.0 == n);
        found.expect("a part").1
    });
    let modules: &'static [&'static ModInfo] = Box::leak(Box::new([parts[0], *script]));
    let pages = Box::leak(Box::new([Scripts {
        page: "page.html",
        parts: &modules[..1],
        scripts: &modules[1..],
        blocking: 0,
    }]));
    let late = krate_js_rt::web_parts::LATE;
    let site = Site {
        modules,
        late,
        pages,
        inline: &[],
    };
    let page = Page::new(Box::new(host), Box::leak(Box::new(site)));
    assert!(page.open("page.html"));
    let logs = shared.logs.borrow();
    assert_eq!(
        logs.first(),
        Some(&(1, "auto auto manual null".to_string()))
    );
}

#[test]
fn elements_have_their_handler_properties() {
    check("handlers");
}

#[test]
fn what_controls_stand_on() {
    check("adjacent");
}

/// The engine beside the logic runs what the build has not seen, unless it
/// needs what only compiled code has.
#[test]
fn inline_scripts_the_build_has_not_seen_go_to_the_engine() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages");
    let doc = krate_doc::Doc::open(&krate_doc::Options::new(&dir, "page.html")).expect("the page");
    let host = DocHost::new(doc, &format!("{}/page.html", krate_doc::ORIGIN)).expect("an address");
    let shared = host.shared();
    Vm::new().enter(|cx| {
        cx.open(Box::new(host), &[]);
        let add = |text: &str| {
            let doc = cx.get_named(V::Obj(cx.global()), "document").ok().unwrap();
            let s = cx
                .call_named(doc, "createElement", &[cx.str("script")])
                .ok()
                .unwrap();
            cx.set_named(s, "textContent", cx.str(text)).ok().unwrap();
            let body = cx.get_named(doc, "body").ok().unwrap();
            cx.call_named(body, "appendChild", &[s]).ok().unwrap();
            cx.console.take().join("\n")
        };
        assert!(add("document.title = 'x'; const cart = 1").contains("runs on the script engine"));
        cx.set_global("cart", V::Num(1.0));
        // A name it declares, and a member of something else.
        assert!(add("var cart = 2; a.cart").contains("runs on the script engine"));
        let why = add("window.cart += 1; console.log(cart)");
        assert!(why.contains("it uses `cart`"), "{why}");
        assert_eq!(shared.beside.borrow().len(), 2);
    });
}

/// A fragment is empty and without a parent once it was put in: nothing else
/// would ever free it.
#[test]
fn fragments_are_freed_after_they_were_put_in() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages");
    let doc = krate_doc::Doc::open(&krate_doc::Options::new(&dir, "page.html")).expect("the page");
    let host = DocHost::new(doc, &format!("{}/page.html", krate_doc::ORIGIN)).expect("an address");
    let mut vm = Vm::new();
    vm.enter(|cx| {
        cx.open(Box::new(host), &[]);
        let doc = cx.get_named(V::Obj(cx.global()), "document").ok().unwrap();
        let body = cx.get_named(doc, "body").ok().unwrap();
        for _ in 0..50 {
            let f = cx
                .call_named(doc, "createDocumentFragment", &[])
                .ok()
                .unwrap();
            cx.call_named(f, "append", &[cx.str("text")]).ok().unwrap();
            cx.call_named(body, "appendChild", &[f]).ok().unwrap();
        }
    });
    assert!(vm.enter(|cx| cx.node_count().1) >= 50);
    vm.collect();
    assert_eq!(vm.enter(|cx| cx.node_count().1), 0);
}

/// What a script puts in the place of a name stays when the part runs after.
#[test]
fn names_of_a_part_that_waits_can_be_replaced() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages");
    let doc = krate_doc::Doc::open(&krate_doc::Options::new(dir, "page.html")).expect("the page");
    let host = DocHost::new(doc, "http://localhost/").expect("an address");
    let ran = |cx: Cx<'_>, name: &str| {
        let m = krate_js_rt::web_parts::ALL.iter().find(|p| p.0 == name);
        cx.module(m.expect("a part").1).state.get() != 0
    };
    let mut vm = Vm::new();
    vm.enter(|cx| {
        let modules: Vec<_> = krate_js_rt::web_parts::ALL.iter().map(|p| p.1).collect();
        cx.open_with(Box::new(host), &modules, krate_js_rt::web_parts::LATE);
        let g = V::Obj(cx.global());
        let get = |name: &str| cx.get_named(g, name).ok().expect("a value");
        assert!(!ran(cx, "web_net"));
        // By definition, which asks nobody, before the part runs.
        let own = V::Obj(cx.object());
        cx.define(cx.global(), cx.atom("fetch"), own, 7);
        cx.delete(cx.global(), cx.atom("atob")).ok().expect("gone");
        assert!(!ran(cx, "web_net"));
        assert!(get("Headers").obj().is_some_and(|o| o.func().is_some()));
        assert!(ran(cx, "web_net"));
        assert!(get("fetch").strict_eq(own));
        assert!(matches!(get("atob"), V::Undef));
        // By assignment.
        assert!(!ran(cx, "web_storage"));
        cx.set_named(g, "Storage", own).ok().expect("set");
        assert!(get("Storage").strict_eq(own));
        assert!(get("localStorage").obj().is_some());
    });
}

/// The renderer counts the scripts of the document it shows, which may have
/// some of the shell: only those the build knows to block run early.
#[test]
fn deferred_scripts_never_run_with_the_blocking_ones() {
    use krate_js_rt::abi::Logic;
    use krate_js_rt::page::{Page, Scripts, Site};
    use krate_js_rt::rt::NameList;
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
    static RAN: AtomicU32 = AtomicU32::new(0);
    macro_rules! script {
        ($name:ident, $url:literal, $bit:literal) => {
            static $name: ModInfo = ModInfo {
                url: $url,
                id: AtomicU32::new(0),
                vars: 0,
                shapes: 0,
                names: NameList { text: "", ends: &[] },
                lits: &[],
                exports: &[],
                deps: &[],
                hoist: |_| Ok(()),
                run: |_, _, _, _| {
                    RAN.fetch_add($bit, SeqCst);
                    Ok(V::Undef)
                },
                direct: None,
            };
        };
    }
    script!(BLOCKS, "/early-blocks.js", 1);
    script!(DEFERRED, "/early-deferred.js", 16);
    static SITE: Site = Site {
        modules: &[&BLOCKS, &DEFERRED],
        late: &[],
        pages: &[Scripts {
            page: "index.html",
            parts: &[],
            scripts: &[&BLOCKS, &DEFERRED],
            blocking: 1,
        }],
        inline: &[],
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages");
    let doc = krate_doc::Doc::open(&krate_doc::Options::new(dir, "page.html")).expect("the page");
    let host = DocHost::new(doc, "http://localhost/").expect("an address");
    let page = Page::new(Box::new(host), &SITE);
    assert!(page.open_first("index.html", 2));
    assert_eq!(RAN.load(SeqCst), 1);
    assert!(page.open("index.html"));
    assert_eq!(RAN.load(SeqCst), 17);
}

/// A module is made known when it runs, so a script may have used its names
/// before: as properties and as the names of events.
#[test]
fn names_made_before_a_module_came_are_those_of_its_code() {
    use krate_js_rt::rt::{Lit, NameList};
    static LITS: [Lit; 1] = [Lit::new()];
    static LATER: ModInfo = ModInfo {
        url: "/later.js",
        id: std::sync::atomic::AtomicU32::new(0),
        vars: 0,
        shapes: 0,
        names: NameList {
            text: "nameOfLater",
            ends: &[11],
        },
        lits: &LITS,
        exports: &[],
        deps: &[],
        hoist: |_| Ok(()),
        run: |_, _, _, _| Ok(V::Undef),
        direct: None,
    };
    static HEARD: FnInfo = FnInfo::new(
        "heard",
        |cx, _, _, _| cx.set_named(V::Obj(cx.global()), "heard", V::Bool(true)).map(|()| V::Undef),
        0,
        FnKind::Arrow,
    );
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages");
    let doc = krate_doc::Doc::open(&krate_doc::Options::new(dir, "page.html")).expect("the page");
    let host = DocHost::new(doc, "http://localhost/").expect("an address");
    let mut vm = Vm::new();
    vm.enter(|cx| {
        cx.open(Box::new(host), &[]);
        let g = V::Obj(cx.global());
        let o = V::Obj(cx.object());
        cx.set_index(o, cx.str("nameOfLater"), V::Num(7.0)).ok().expect("set");
        assert_eq!(cx.made_names(), 1);
        let document = cx.get_named(g, "document").ok().expect("the document");
        let args = [cx.str("nameOfLater"), cx.func(&HEARD, &[])];
        cx.call_named(document, "addEventListener", &args).ok().expect("listens");
        let class = cx.get_named(g, "Event").ok().expect("the class");
        let event = cx.construct(class, &args[..1]).ok().expect("an event");

        cx.run_module(&LATER).ok().expect("runs");
        assert_eq!(cx.made_names(), 0);
        assert!(matches!(cx.get_atom(o, LITS[0].a()), Ok(V::Num(n)) if n == 7.0));
        let again = cx.construct(class, &args[..1]).ok().expect("an event");
        for event in [event, again] {
            cx.set_named(g, "heard", V::Undef).ok().expect("set");
            cx.call_named(document, "dispatchEvent", &[event]).ok().expect("sent");
            assert!(cx.get_named(g, "heard").ok().expect("a value").truthy());
        }
    });
}

#[test]
fn the_parts_of_an_expression_are_evaluated_in_order() {
    check("evaluation");
}
