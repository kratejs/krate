//! The scripts of `tests/pages`, compiled, on a document. What each prints is
//! what `krate-headless` prints for it on the script engine.

use krate_js_rt::Vm;
use krate_js_rt::doc_host::{DocHost, advance};
use krate_js_rt::rt::ModInfo;
use std::path::Path;

mod built {
    use krate_js_rt::rt::ModInfo;
    include!(concat!(env!("OUT_DIR"), "/fixtures.rs"));
}

fn run(name: &str) -> Vec<String> {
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
    let part = |n: &str| -> &ModInfo {
        let found = krate_js_rt::web_parts::ALL.iter().find(|p| p.0 == n);
        found.expect("a part").1
    };
    let mut vm = Vm::new();
    vm.enter(|cx| {
        cx.open(Box::new(host), &[]);
        for m in parts.iter().map(|p| part(p)).chain([*script]) {
            if cx.run_module(m).is_err() {
                cx.report();
            }
            cx.run_jobs();
        }
        cx.loaded();
    });
    advance(&mut vm, &shared, 500.0);
    let lines = vm.enter(|cx| cx.console.take());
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
}

#[test]
fn tree_walkers_and_ranges() {
    check("walker");
}

#[test]
fn layout_observers_fire() {
    check("observers");
}

#[test]
fn mutation_observers_get_records() {
    check("mutation");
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
fn labels_are_left_from_inside_a_try() {
    check("jumps");
}

#[test]
fn numbers_and_text_are_written_as_browsers_do() {
    check("numbers");
}
