//! Compiled scripts, with the parts of the platform they name, in a window.

// A library of logic is entered through C functions.
#![allow(unsafe_code)]

use krate_js_rt::fixtures::FIXTURES;
use krate_js_rt::page::{Page, Scripts, Site};
use krate_js_rt::rt::ModInfo;
use krate_js_rt::web_parts;
use krate_logic_abi::{Entry, Host, RemoteHost, Table, VERSION, serve_logic};

use crate::logic::{app_of, press, text};
use crate::paper::play_in;

unsafe extern "C" fn user(version: u32, host: *const Table) -> *const Table {
    if version != VERSION {
        return std::ptr::null();
    }
    let (_, parts, script) = FIXTURES.iter().find(|f| f.0 == "user").expect("a script");
    // As the build does: parts that can wait run at their first use.
    let late = web_parts::LATE;
    let waits = |m: &ModInfo| late.iter().any(|l| std::ptr::eq(l.module, m));
    let mut modules: Vec<&'static ModInfo> = parts
        .iter()
        .filter_map(|p| web_parts::ALL.iter().find(|a| a.0 == *p).map(|a| a.1))
        .filter(|m| !waits(m))
        .collect();
    let first = modules.len();
    modules.push(*script);
    let modules: &'static [&'static ModInfo] = Box::leak(modules.into_boxed_slice());
    let pages = Box::leak(Box::new([Scripts {
        page: "index.html",
        parts: &modules[..first],
        scripts: &modules[first..],
        blocking: 0,
    }]));
    let site = Box::leak(Box::new(Site {
        modules,
        late,
        pages,
        inline: &[],
    }));
    // SAFETY: the renderer made the table and keeps it.
    let host: Box<dyn Host> = Box::new(unsafe { RemoteHost::new(host) });
    serve_logic(Box::new(Page::new(host, site)))
}

const PAGE: &str = r#"<style>#pop{top:150px}#editor{height:20px}</style>
<button id=open popovertarget=pop>open</button> <button id=away>away</button> <button id=pick>pick</button>
<div id=pop popover><button id=more popovertarget=inner>more</button><div id=inner popover>inner</div></div>
<input type=file id=one> <input type=file id=many multiple style="display:block;width:200px;height:30px">
<div id=editor contenteditable>ab</div>
<button id=fill>fill</button> <button id=into>into</button> <button id=prefill>prefill</button>
<input id=filled> <input id=typed> <input id=masked> <input id=again> <input id=undone> <input id=prefilled>
<button id=twice>twice</button><p id=changes></p><p id=presses></p>
<p id=toggles></p><p id=chosen></p><p id=records></p><p id=visibility></p>"#;

fn entry() -> Entry {
    user
}

#[test]
fn minimizing_and_restoring_reach_the_compiled_page() {
    use krate_native_renderer::window::WindowEvent;

    let dir = app_of("visibility", Some(entry()), r#""index.html":"compiled""#);
    play_in(dir, false, &[("/", PAGE)], |s| {
        let (w, v) = s.open("/");
        text(s, v, "visibility", "visible false;");
        let read = "document.getElementById('visibility').textContent";
        s.send(w, WindowEvent::Visible(false));
        s.send(w, WindowEvent::Visible(false));
        assert_eq!(
            s.query(v, read).as_deref(),
            Ok(r#""visible false;hidden true;""#)
        );
        s.send(w, WindowEvent::Visible(true));
        s.send(w, WindowEvent::Visible(true));
        assert_eq!(
            s.query(v, read).as_deref(),
            Ok(r#""visible false;hidden true;visible false;""#)
        );
        s.send(w, WindowEvent::Visible(false));
        s.desktop(move |d| d.navigate(v, "/?next")).expect("navigate");
        s.hears("Navigated v1 /?next");
        text(s, v, "visibility", "hidden true;");
        s.send(w, WindowEvent::Visible(true));
        text(s, v, "visibility", "hidden true;visible false;");
    });
}

#[test]
fn popovers_close_at_a_click_outside_and_at_escape() {
    let dir = app_of("popovers", Some(entry()), r#""index.html":"compiled""#);
    play_in(dir, false, &[("/", PAGE)], |s| {
        let (w, v) = s.open("/");
        press(s, w, v, "open");
        text(s, v, "toggles", "pop open;");
        press(s, w, v, "away");
        text(s, v, "toggles", "pop open;pop closed;");
        press(s, w, v, "open");
        text(s, v, "toggles", "pop open;pop closed;pop open;");
        s.key(w, "Escape", Default::default());
        text(s, v, "toggles", "pop open;pop closed;pop open;pop closed;");
    });
}

#[test]
fn files_that_are_chosen_or_dropped_reach_the_input() {
    let dir = app_of("files", Some(entry()), r#""index.html":"compiled""#);
    let files = dir.join("files");
    std::fs::create_dir_all(&files).expect("a directory");
    for (name, text) in [("a.txt", "first"), ("b.txt", "second")] {
        std::fs::write(files.join(name), text).expect("written");
    }
    play_in(dir, false, &[("/", PAGE)], move |s| {
        let (w, v) = s.open("/");
        // A button of the page clicks an input, which takes one file.
        let both = || vec![files.join("a.txt"), files.join("b.txt")];
        s.kit.chosen.replace(both());
        press(s, w, v, "pick");
        text(s, v, "chosen", "input one;one a.txt=first;");
        // And the input that the user clicks, which takes several.
        s.kit.chosen.replace(both());
        press(s, w, v, "many");
        text(
            s,
            v,
            "chosen",
            "input one;one a.txt=first;input many;many a.txt=first,b.txt=second;",
        );
        let (x, y) = s.middle(v, "#many");
        let uris = format!("file://{}\r\n", files.join("b.txt").display());
        s.drop_files(w, (x, y), &uris);
        text(
            s,
            v,
            "chosen",
            "input one;one a.txt=first;input many;many a.txt=first,b.txt=second;input many;many b.txt=second;",
        );
    });
}

#[test]
fn mutation_observers_hear_what_the_user_types() {
    let dir = app_of("typing", Some(entry()), r#""index.html":"compiled""#);
    play_in(dir, false, &[("/", PAGE)], |s| {
        let (w, v) = s.open("/");
        press(s, w, v, "editor");
        s.key(w, "End", Default::default());
        s.key(w, "c", Default::default());
        text(s, v, "records", "characterData #text abc;");
    });
}

/// `change` is measured from what a script set last, unless the user typed
/// since, as in Chromium.
#[test]
fn change_is_said_for_what_the_user_typed() {
    let dir = app_of("changes", Some(entry()), r#""index.html":"compiled""#);
    play_in(dir, false, &[("/", PAGE)], |s| {
        let (w, v) = s.open("/");
        let key = |key: &str| s.key(w, key, Default::default());
        press(s, w, v, "fill");
        press(s, w, v, "away");
        press(s, w, v, "into");
        key("x");
        press(s, w, v, "away");
        for id in ["masked", "again"] {
            press(s, w, v, id);
            key("a");
            press(s, w, v, "away");
        }
        press(s, w, v, "undone");
        key("a");
        key("Backspace");
        press(s, w, v, "away");
        press(s, w, v, "prefill");
        key("a");
        key("Backspace");
        press(s, w, v, "away");
        text(s, v, "changes", "typed x;masked Ma;again a;");
        // Presses in a row count up in `detail`.
        press(s, w, v, "twice");
        press(s, w, v, "twice");
        text(s, v, "presses", "1;2;");
    });
}
