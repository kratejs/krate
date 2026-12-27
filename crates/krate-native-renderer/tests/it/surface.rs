//! The DOM of compiled pages against the DOM of the script engine: the same
//! classes, members, kinds and prototype chains.

use std::collections::BTreeSet;
use std::path::Path;
use std::rc::Rc;

use krate_doc::control::Reply;
use krate_js_rt::doc_host::DocHost;
use krate_js_rt::fixtures::FIXTURES;
use krate_js_rt::{V, Vm, web_parts};
use krate_script::{Options, Page, Session};

const HTML: &str = "<!doctype html><title>t</title><body>";

fn pages() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../krate-js-rt/tests/pages"
    ))
}

fn engine(name: &str) -> Vec<String> {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&root).expect("a directory");
    let script = std::fs::read(pages().join(format!("{name}.js"))).expect("the script");
    std::fs::write(root.join("surface.js"), script).expect("written");
    let html = format!("{HTML}<script src=surface.js></script>");
    std::fs::write(root.join("index.html"), html).expect("written");
    let options = krate_doc::Options::new(&root, "index.html");
    let session = Rc::new(Session::new(None));
    let mut page =
        Page::open(options, Options::default(), session, true, None).expect("the page");
    let Reply::Ok(json) = page.exec("eval __surface") else {
        panic!("the script did not run");
    };
    let text: String = serde_json::from_str(&json).expect("text");
    text.lines().map(str::to_string).collect()
}

fn compiled(name: &str, parts: usize) -> Vec<String> {
    let (_, _, script) = FIXTURES.iter().find(|f| f.0 == name).expect("a script");
    let lines = on_page(parts, Some(script), |cx| cx.console.take());
    // The console says what kind a line is.
    let text = lines.join("\n");
    let text = text.strip_prefix("log: ").unwrap_or(&text);
    text.lines().map(str::to_string).collect()
}

/// Runs a script on an empty page with the first `parts` of the platform, and
/// then `f`.
fn on_page<T>(
    parts: usize,
    script: Option<&'static krate_js_rt::rt::ModInfo>,
    f: impl for<'g> FnOnce(krate_js_rt::Cx<'g>) -> T,
) -> T {
    let options = krate_doc::Options::new(pages(), "page.html");
    let doc = krate_doc::Doc::open(&options).expect("the page");
    let url = format!("{}/page.html", krate_doc::ORIGIN);
    let host = DocHost::new(doc, &url).expect("an address").virtual_clock();
    let mut vm = Vm::new();
    vm.enter(|cx| {
        cx.open(Box::new(host), &[]);
        let parts = web_parts::ALL.iter().take(parts);
        for m in parts.map(|p| p.1).chain(script) {
            if cx.run_module(m).is_err() {
                cx.report();
            }
            cx.run_jobs();
        }
        f(cx)
    })
}

/// Lines of `krate-native-logic/src/lacks.txt`: `engine <pattern>` is where
/// the two differ by design, `lacks <pattern>` is missing compiled (the build
/// keeps pages that read it on the engine), `compiled <pattern>` is only there
/// compiled. `refuses <pattern>` is on both sides, and the script engine takes
/// the page when it is called. A pattern is a line, or the start of one up to a
/// `*`.
fn expected() -> Vec<(bool, String)> {
    krate_native_logic::lacks::LIST
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("refuses "))
        .map(|l| {
            let (side, pattern) = l.split_once(' ').expect("a side and a pattern");
            assert!(["engine", "lacks", "compiled"].contains(&side), "{l}");
            (side != "compiled", pattern.to_string())
        })
        .collect()
}

#[test]
fn the_compiled_dom_has_the_shape_of_the_engines() {
    let engine: BTreeSet<String> = engine("surface").into_iter().collect();
    let compiled: BTreeSet<String> = compiled("surface", usize::MAX).into_iter().collect();
    assert!(engine.len() > 500, "{engine:?}");
    let expected = expected();
    let mut used = vec![false; expected.len()];
    let mut wrong = Vec::new();
    for l in krate_native_logic::lacks::LIST.lines().filter_map(|l| l.strip_prefix("refuses ")) {
        if !engine.contains(l) || !compiled.contains(l) {
            wrong.push(format!("not on both sides: {l}"));
        }
    }
    let sides = [(true, &engine, &compiled), (false, &compiled, &engine)];
    for (of_engine, this, other) in sides {
        for line in this.difference(other) {
            let found = expected.iter().position(|(side, pattern)| {
                *side == of_engine
                    && match pattern.strip_suffix('*') {
                        Some(start) => line.starts_with(start),
                        None => line == pattern,
                    }
            });
            match found {
                Some(i) => used[i] = true,
                None => wrong.push(format!(
                    "{} {line}",
                    if of_engine { "engine" } else { "compiled" }
                )),
            }
        }
    }
    for (i, (side, pattern)) in expected.iter().enumerate() {
        if !used[i] {
            let side = if *side { "engine" } else { "compiled" };
            wrong.push(format!("no longer differs: {side} {pattern}"));
        }
    }
    if let Some(out) = std::env::var_os("KRATE_SURFACE_OUT") {
        std::fs::write(out, wrong.join("\n")).expect("written");
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

/// The names of the members and globals in the lines of a walk.
fn names(lines: &[String]) -> BTreeSet<String> {
    let name = |l: &String| {
        let mut words = l.split(' ');
        let (of, name) = (words.next()?, words.next()?);
        (of != "class" && of != "tag" && of != "svg").then(|| name.to_string())
    };
    lines.iter().filter_map(name).collect()
}

/// The members in the lines of a walk, as interface and name.
fn members(lines: &[String]) -> BTreeSet<(String, String)> {
    let member = |l: &String| {
        let mut words = l.split(' ');
        let (of, name) = (words.next()?, words.next()?);
        (!matches!(of, "class" | "tag" | "svg" | "window")).then(|| (of.into(), name.into()))
    };
    lines.iter().filter_map(member).collect()
}

/// A part is in an app when its scripts name what it has. `provides.txt` of
/// `krate-native-logic` lists, for each part, the names no script has without
/// it that are hardly anybody's own, and in a `.members` line the other members
/// it gives some interface, which bring it when a script reads or writes them.
/// `KRATE_SURFACE_OUT` gets the new list.
#[test]
fn what_a_part_adds_brings_the_part() {
    let first = compiled("surface", 0);
    let (mut have, mut pairs) = (names(&first), members(&first));
    let mut list = String::new();
    for (at, (part, _)) in web_parts::ALL.iter().enumerate() {
        let walk = compiled("surface", at + 1);
        let now = names(&walk);
        let distinct = |n: &&String| {
            n.len() >= 6 && n.bytes().skip(1).any(|b| b.is_ascii_uppercase())
        };
        let new: Vec<&str> = now.difference(&have).filter(distinct).map(String::as_str).collect();
        let added = members(&walk);
        let others: BTreeSet<&str> = added
            .difference(&pairs)
            // What elements have from the start, or anything at all has for
            // the other classes, is there without the part.
            .filter(|(of, name)| {
                let element = of.starts_with("HTML") && of.ends_with("Element");
                let base = ["Element", "HTMLElement", "Node", "EventTarget"];
                if element {
                    !base.iter().any(|b| pairs.contains(&((*b).into(), name.clone())))
                } else {
                    !have.contains(name)
                }
            })
            .map(|p| p.1.as_str())
            .filter(|n| !new.contains(n))
            .filter(|n| n.starts_with(|c: char| c.is_ascii_alphabetic()))
            .collect();
        // Members of storage are only reached through `localStorage`, and those
        // of animations through what the triggers of their part give; their
        // names (`play`, `currentTime`) are those of media too.
        if *part != "web_storage" && *part != "web_animations" {
            if !new.is_empty() {
                list.push_str(&format!("{part} {}\n", new.join(" ")));
            }
            if !others.is_empty() {
                let others: Vec<&str> = others.into_iter().collect();
                list.push_str(&format!("{part}.members {}\n", others.join(" ")));
            }
        }
        have.extend(now);
        pairs.extend(added);
    }
    if let Some(out) = std::env::var_os("KRATE_SURFACE_OUT") {
        std::fs::write(Path::new(&out).with_extension("provides"), &list).expect("written");
    }
    let kept = krate_native_logic::web::PROVIDES;
    assert!(kept == list, "provides.txt is out of date");
}

/// A call the planner did not see is a fault, which names it: the renderer
/// loads the page on the script engine then (`logic.rs`).
#[test]
fn what_makes_a_shadow_tree_is_a_fault() {
    let calls: [(&str, fn(krate_js_rt::Cx<'_>) -> bool); 3] = [
        ("attachShadow", |cx| {
            let document = cx.get_named(V::Obj(cx.global()), "document").expect("there");
            let div = cx.call_named(document, "createElement", &[cx.str("div")]).expect("one");
            cx.call_named(div, "attachShadow", &[]).is_ok()
        }),
        ("customElements.define", |cx| {
            let registry = cx.get_named(V::Obj(cx.global()), "customElements").expect("there");
            cx.call_named(registry, "define", &[cx.str("a-b")]).is_ok()
        }),
        ("customElements.upgrade", |cx| {
            let registry = cx.get_named(V::Obj(cx.global()), "customElements").expect("there");
            cx.call_named(registry, "upgrade", &[]).is_ok()
        }),
    ];
    for (name, call) in calls {
        let run = || on_page(usize::MAX, None, call);
        let fault = std::panic::catch_unwind(run).expect_err("a fault");
        let message = krate_logic_abi::panic_message(&*fault);
        assert!(message.contains(name), "{message}");
    }
}

#[test]
fn a_page_does_the_same_with_the_dom_on_both() {
    let engine = engine("behaviour");
    assert!(engine.len() > 10, "{engine:?}");
    // Chromium delivers blur and focusout through the old ancestor on an
    // ordinary move, while moveBefore and invalid anchors keep focus.
    assert!(engine.ends_with(&[
        "before-move false 26 false 0".into(),
        "after-move false 0 false 0".into(),
        "before-move true 26 true 0".into(),
        "after-move true 0 false 1".into(),
        "invalid-move true 17 ".into(),
        "preserved true 0 ".into(),
        "ordinary-move false 0 blur-b,focusout-b".into(),
        "same-move false blur-a,focusout-a".into(),
    ]), "{engine:?}");
    assert_eq!(compiled("behaviour", usize::MAX), engine);
}
