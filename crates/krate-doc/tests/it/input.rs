//! Input without a window: events go through the listeners, then the
//! default actions change the document.

use krate_doc::{Button, CursorIcon, Doc, Options, Phase, MOD_CTRL, MOD_SHIFT};
use std::cell::RefCell;
use std::rc::Rc;

const PAGE: &str = r##"<!doctype html><html><head><style>
body { margin: 0; font: 16px/20px sans-serif }
#btn { display: block; width: 100px; height: 30px; cursor: pointer; border: 0; padding: 0 }
#btn:hover { width: 200px }
#btn:active { height: 40px }
#btn:focus-visible { outline: 3px solid red }
.panel { display: none; height: 30px }
.tabs:has(#t2:checked) .panel { display: block }
#lab { display: block; width: 100px; height: 20px }
#field { display: block; width: 300px; height: 24px; padding: 0; border: 0; font: 16px monospace }
#scroller { height: 100px; width: 200px; overflow: auto }
#scroller > div { height: 500px }
#tall { height: 3000px }
a { display: block; height: 20px }
</style></head><body>
<button id="btn">Go</button>
<div class="tabs" id="tabs"><input type="checkbox" id="t2" style="display:block;width:20px;height:20px;margin:0">
<label id="lab" for="t2">toggle</label><div class="panel" id="panel">panel</div></div>
<input id="field" value="abc">
<a id="link" href="/about/">About</a>
<a id="frag" href="#tall">Down</a>
<div id="outer"><div id="scroller"><div>inner</div></div></div>
<span id="late" tabindex="2">two</span><span id="early" tabindex="1">one</span>
<p id="para" style="margin: 0; font: 16px monospace">select me</p>
<div id="tall"></div>
</body></html>"##;

fn doc() -> Doc {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (800, 600);
    opts.fonts.system = true;
    Doc::load(PAGE, &opts)
}

fn rect(doc: &Doc, sel: &str) -> [f64; 4] {
    doc.rect(doc.select(sel).unwrap()).unwrap()
}

fn centre(doc: &Doc, sel: &str) -> (f32, f32) {
    let r = rect(doc, sel);
    let (sx, sy) = doc.viewport_scroll();
    (
        (r[0] + r[2] / 2.0 - sx) as f32,
        (r[1] + r[3] / 2.0 - sy) as f32,
    )
}

#[test]
fn hover_active_and_cursor() {
    let mut d = doc();
    assert_eq!(rect(&d, "#btn")[2..], [100.0, 30.0]);
    d.pointer_move(10.0, 10.0, 0);
    d.resolve();
    assert_eq!(rect(&d, "#btn")[2], 200.0, ":hover applies");
    let effects = d.take_effects();
    assert_eq!(effects.cursor, Some(CursorIcon::Pointer));
    assert!(effects.redraw);

    d.pointer_down(10.0, 10.0, Button::Main, 0);
    d.resolve();
    assert_eq!(rect(&d, "#btn")[3], 40.0, ":active applies");
    d.pointer_up(10.0, 10.0, Button::Main, 0);
    d.resolve();
    assert_eq!(rect(&d, "#btn")[3], 30.0);

    d.pointer_move(700.0, 500.0, 0);
    d.resolve();
    assert_eq!(rect(&d, "#btn")[2], 100.0, ":hover ends");
    assert_eq!(d.take_effects().cursor, Some(CursorIcon::Default));
}

#[test]
fn listeners_capture_target_bubble() {
    let mut d = doc();
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let btn = d.select("#btn").unwrap();
    let body = d.select("body").unwrap();
    let document = d.document_node();
    for (node, name, capture) in [
        (document, "document", true),
        (body, "body", true),
        (btn, "btn", false),
        (body, "body", false),
        (document, "document", false),
    ] {
        let log = log.clone();
        d.add_listener(node, "click", capture, move |ev, _| {
            let phase = match ev.phase {
                Phase::Capture => "capture",
                Phase::Target => "target",
                Phase::Bubble => "bubble",
            };
            log.borrow_mut().push(format!("{name}:{phase}"));
        });
    }
    d.click_at(10.0, 10.0);
    assert_eq!(
        *log.borrow(),
        [
            "document:capture",
            "body:capture",
            "btn:target",
            "body:bubble",
            "document:bubble"
        ]
    );

    // Stopping at the body keeps the event from the document.
    log.borrow_mut().clear();
    let stop = d.add_listener(body, "click", false, |ev, _| ev.stop_propagation());
    d.click_at(10.0, 10.0);
    assert_eq!(log.borrow().last().unwrap(), "body:bubble");
    assert!(d.remove_listener(stop));
    assert_eq!(d.listeners().len(), 5);
}

#[test]
fn label_toggles_checkbox_and_prevent_default_stops_it() {
    let mut d = doc();
    let t2 = d.select("#t2").unwrap();
    assert_eq!(rect(&d, "#panel")[3], 0.0);
    let (x, y) = centre(&d, "#lab");
    d.click_at(x, y);
    d.resolve();
    assert_eq!(d.checked(t2), Some(true));
    assert_eq!(
        rect(&d, "#panel")[3],
        30.0,
        ":has(:checked) shows the panel"
    );

    let lab = d.select("#lab").unwrap();
    let id = d.add_listener(lab, "click", false, |ev, _| ev.prevent_default());
    d.click_at(x, y);
    d.resolve();
    assert_eq!(d.checked(t2), Some(true), "prevented click changes nothing");
    d.remove_listener(id);
    d.click_at(x, y);
    d.resolve();
    assert_eq!(d.checked(t2), Some(false));
    assert_eq!(rect(&d, "#panel")[3], 0.0);
}

#[test]
fn tab_order_follows_tabindex() {
    let mut d = doc();
    let names = |d: &Doc| -> Vec<String> {
        d.tab_order()
            .into_iter()
            .map(|id| d.attribute(id, "id").unwrap_or_default())
            .collect()
    };
    assert_eq!(
        names(&d),
        ["early", "late", "btn", "t2", "field", "link", "frag"]
    );
    let mut seen = Vec::new();
    for _ in 0..3 {
        d.key_down("Tab", 0, false);
        d.key_up("Tab", 0);
        seen.push(d.attribute(d.focused().unwrap(), "id").unwrap());
    }
    assert_eq!(seen, ["early", "late", "btn"]);
    d.key_down("Tab", MOD_SHIFT, false);
    assert_eq!(d.attribute(d.focused().unwrap(), "id").unwrap(), "late");

    // A listener that prevents the default keeps the focus where it is.
    let document = d.document_node();
    d.add_listener(document, "keydown", false, |ev, _| ev.prevent_default());
    assert!(d.key_down("Tab", 0, false));
    assert_eq!(d.attribute(d.focused().unwrap(), "id").unwrap(), "late");
}

#[test]
fn focus_visible_only_from_keyboard() {
    let mut d = doc();
    let btn = d.select("#btn").unwrap();
    d.pointer_move(10.0, 10.0, 0);
    d.pointer_down(10.0, 10.0, Button::Main, 0);
    d.pointer_up(10.0, 10.0, Button::Main, 0);
    d.resolve();
    assert_eq!(d.focused(), Some(btn), "a press focuses a button");
    assert_eq!(d.style(btn, "outline-style"), "none", "no ring for a click");

    d.blur();
    for _ in 0..3 {
        d.key_down("Tab", 0, false);
    }
    d.resolve();
    assert_eq!(d.focused(), Some(btn));
    assert_eq!(d.style(btn, "outline-style"), "solid", "ring for Tab");
}

#[test]
fn typing_selection_and_clipboard() {
    let mut d = doc();
    let field = d.select("#field").unwrap();
    let (x, y) = centre(&d, "#field");
    d.click_at(x, y);
    assert_eq!(d.focused(), Some(field));
    assert!(d.focus_takes_text());
    assert_eq!(d.take_effects().ime_enabled, Some(true));

    let inputs: Rc<RefCell<Vec<String>>> = Rc::default();
    let log = inputs.clone();
    d.add_listener(field, "input", false, move |ev, _| {
        log.borrow_mut().push(ev.payload().text);
    });

    d.key_down("End", 0, false);
    for key in ["d", "e"] {
        d.key_down(key, 0, false);
        d.key_up(key, 0);
    }
    assert_eq!(d.value(field).as_deref(), Some("abcde"));
    assert_eq!(*inputs.borrow(), ["abcd", "abcde"]);

    d.key_down("Backspace", 0, false);
    assert_eq!(d.value(field).as_deref(), Some("abcd"));

    // Select the last two characters with the keyboard and cut them.
    d.key_down("ArrowLeft", MOD_SHIFT, false);
    d.key_down("ArrowLeft", MOD_SHIFT, false);
    d.key_down("x", MOD_CTRL, false);
    assert_eq!(d.value(field).as_deref(), Some("ab"));
    assert_eq!(d.take_effects().clipboard_write.as_deref(), Some("cd"));

    // Paste: the field asks, the window answers.
    d.key_down("v", MOD_CTRL, false);
    assert!(d.take_effects().clipboard_read);
    d.paste("XY");
    assert_eq!(d.value(field).as_deref(), Some("abXY"));

    // Select all and copy.
    d.key_down("a", MOD_CTRL, false);
    d.key_down("c", MOD_CTRL, false);
    assert_eq!(d.take_effects().clipboard_write.as_deref(), Some("abXY"));
    assert_eq!(d.value(field).as_deref(), Some("abXY"));

    // Text from an input method replaces the selection.
    d.compose("ni", Some((2, 2)));
    d.compose("", None);
    d.insert_text("\u{4f60}");
    assert_eq!(d.value(field).as_deref(), Some("\u{4f60}"));

    d.set_value(field, "set");
    assert_eq!(d.value(field).as_deref(), Some("set"));
}

#[test]
fn mouse_selects_in_a_field() {
    let mut d = doc();
    let field = d.select("#field").unwrap();
    let r = rect(&d, "#field");
    let y = (r[1] + r[3] / 2.0) as f32;
    // Monospace at 16px: drag from the start past the end.
    d.pointer_move(r[0] as f32 + 1.0, y, 0);
    d.pointer_down(r[0] as f32 + 1.0, y, Button::Main, 0);
    d.pointer_move(r[0] as f32 + 200.0, y, 0);
    d.pointer_up(r[0] as f32 + 200.0, y, Button::Main, 0);
    d.key_down("c", MOD_CTRL, false);
    assert_eq!(d.take_effects().clipboard_write.as_deref(), Some("abc"));
    assert_eq!(d.focused(), Some(field));
}

#[test]
fn mouse_selects_text_in_content() {
    let mut d = doc();
    let r = rect(&d, "#para");
    let y = (r[1] + r[3] / 2.0) as f32;
    d.pointer_move(r[0] as f32 + 1.0, y, 0);
    d.pointer_down(r[0] as f32 + 1.0, y, Button::Main, 0);
    d.pointer_move(r[0] as f32 + 300.0, y, 0);
    d.pointer_up(r[0] as f32 + 300.0, y, Button::Main, 0);
    assert!(d.take_effects().redraw, "the selection is painted");
    d.key_down("c", MOD_CTRL, false);
    assert_eq!(
        d.take_effects().clipboard_write.as_deref(),
        Some("select me")
    );
    // A click elsewhere drops the selection.
    d.click_at(700.0, 500.0);
    d.key_down("c", MOD_CTRL, false);
    assert_eq!(d.take_effects().clipboard_write, None);
}

/// Steps of a wheel move the page over a few frames, and one that comes
/// meanwhile adds to them.
#[test]
fn steps_of_a_wheel_are_animated() {
    let mut d = doc();
    d.inner_mut().set_smooth_wheel(true);
    let mut now = 1.0;
    let mut frame = |d: &mut Doc| {
        now += 1.0 / 60.0;
        d.set_time(now);
        d.resolve();
        // It rounds the offset to pixels.
        d.record();
        d.viewport_scroll().1
    };
    d.wheel(700.0, 300.0, 0.0, 90.0, false, false, 0);
    let first = frame(&mut d);
    assert!(first > 5.0 && first < 60.0, "{first}");
    assert!(d.animating() && frame(&mut d) > first);
    d.wheel(700.0, 300.0, 0.0, 90.0, false, false, 0);
    let mut last = 0.0;
    let mut frames = 0;
    while d.animating() {
        let y = frame(&mut d);
        assert!(y >= last, "{y} after {last}");
        last = y;
        frames += 1;
        assert!(frames < 40, "it does not end");
    }
    assert_eq!(last, 180.0);

    // At its end the container leaves the wheel to the page.
    let scroller = d.select("#scroller").unwrap();
    d.scroll_viewport_to(0.0, 0.0);
    d.resolve();
    d.scroll_to(scroller, 0.0, 390.0);
    let (x, y) = centre(&d, "#scroller");
    for (inner, outer) in [(400.0, 0.0), (400.0, 60.0)] {
        d.wheel(x, y, 0.0, 60.0, false, false, 0);
        while d.animating() {
            frame(&mut d);
        }
        assert_eq!((d.scroll_offset(scroller).1, d.viewport_scroll().1), (inner, outer));
    }

    // A script that scrolls ends it.
    d.wheel(700.0, 300.0, 0.0, 90.0, false, false, 0);
    frame(&mut d);
    d.scroll_viewport_to(0.0, 10.0);
    assert_eq!((frame(&mut d), d.animating()), (10.0, false));
}

#[test]
fn wheel_scrolls_nested_container_then_chains() {
    let mut d = doc();
    let scroller = d.select("#scroller").unwrap();
    let (x, y) = centre(&d, "#scroller");
    d.wheel(x, y, 0.0, 150.0, false, false, 0);
    d.resolve();
    assert_eq!(d.scroll_offset(scroller).1, 150.0);
    assert_eq!(d.viewport_scroll().1, 0.0, "the container takes it all");

    // 400 is the end of the container; the rest goes to the viewport.
    d.wheel(x, y, 0.0, 300.0, false, false, 0);
    d.resolve();
    assert_eq!(d.scroll_offset(scroller).1, 400.0);
    assert_eq!(
        d.viewport_scroll().1,
        50.0,
        "the rest chains to the viewport"
    );

    // Outside the container only the viewport moves.
    let place = rect(&d, "#scroller");
    d.wheel(700.0, 300.0, 0.0, 100.0, false, false, 0);
    assert_eq!(d.scroll_offset(scroller).1, 400.0);
    // The box of a container is not where its content is scrolled to.
    d.scroll_to(scroller, 0.0, 0.0);
    d.resolve();
    assert_eq!(rect(&d, "#scroller"), place);
    d.scroll_to(scroller, 0.0, 400.0);
    assert_eq!(d.viewport_scroll().1, 150.0);

    // A listener can keep the page from scrolling.
    let document = d.document_node();
    d.add_listener(document, "wheel", false, |ev, _| ev.prevent_default());
    d.wheel(700.0, 300.0, 0.0, 100.0, false, false, 0);
    assert_eq!(d.viewport_scroll().1, 150.0);
}

#[test]
fn links_navigate_unless_prevented() {
    let mut d = doc();
    let (x, y) = centre(&d, "#link");
    d.click_at(x, y);
    let effects = d.take_effects();
    assert_eq!(effects.navigate.len(), 1);
    assert_eq!(
        krate_doc::page_of_url(&effects.navigate[0]).as_deref(),
        Some("about/index.html")
    );

    // A fragment link scrolls the page instead.
    let (x, y) = centre(&d, "#frag");
    d.click_at(x, y);
    assert!(d.take_effects().navigate.is_empty());
    assert!(d.viewport_scroll().1 > 0.0);
    d.scroll_viewport_to(0.0, 0.0);

    let link = d.select("#link").unwrap();
    d.add_listener(link, "click", false, |ev, _| ev.prevent_default());
    let (x, y) = centre(&d, "#link");
    d.click_at(x, y);
    assert!(d.take_effects().navigate.is_empty());

    // Enter on a focused link is a click.
    d.listeners().clear();
    d.focus(link);
    d.key_down("Enter", 0, false);
    assert_eq!(d.take_effects().navigate.len(), 1);
}

#[test]
fn control_protocol() {
    use krate_doc::control::{exec, parse_key, words};
    assert_eq!(words(r#"a "b c"  d"#), ["a", "b c", "d"]);
    assert_eq!(parse_key("shift+Tab"), (MOD_SHIFT, "Tab".to_string()));
    assert_eq!(parse_key("ctrl+a"), (MOD_CTRL, "a".to_string()));
    let mut d = doc();
    let mut run = |line: &str| exec(&mut d, line).line();
    assert_eq!(run("rect #btn"), "ok 0 0 100 30");
    assert_eq!(run("move #btn"), "ok");
    assert_eq!(run("rect #btn"), "ok 0 0 200 30");
    assert_eq!(run("hovered"), "ok button#btn");
    assert_eq!(run("click #field"), "ok");
    assert_eq!(run("key End"), "ok");
    assert_eq!(run("type  x y"), "ok");
    assert_eq!(run("value #field"), "ok \"abc x y\"");
    assert_eq!(run("style #tabs:has(#t2) .panel display"), "ok \"none\"");
    assert_eq!(run("rect a[href=\"/about/\"]"), run("rect #link"));
    assert_eq!(run("click #lab"), "ok");
    assert_eq!(run("checked #t2"), "ok true");
    assert_eq!(run("text #panel"), "ok \"panel\"");
    assert_eq!(run("scroll 0 120 700 300"), "ok");
    assert_eq!(run("scrollpos"), "ok 0 120");
    assert_eq!(run("key Tab"), "ok");
    assert!(run("nonsense").starts_with("err"));
    assert!(run("rect #missing").starts_with("err"));
}

#[test]
fn keys_without_a_focus_go_to_the_body() {
    let mut d = doc();
    let heard: Rc<RefCell<Vec<String>>> = Rc::default();
    let root = d.inner().root_element().id;
    for name in ["keydown", "keyup"] {
        let heard = heard.clone();
        d.add_listener(root, name, false, move |e, doc| {
            let tag = krate_doc::dom::tag(doc, e.target);
            heard.borrow_mut().push(format!("{} {tag}", e.name));
        });
    }
    d.key_down("x", 0, false);
    d.key_up("x", 0);
    let link = d.select("#link").unwrap();
    d.focus(link);
    d.key_down("x", 0, false);
    assert_eq!(*heard.borrow(), ["keydown body", "keyup body", "keydown a"]);
}

#[test]
fn a_pointer_that_is_taken_away_is_cancelled() {
    let mut d = doc();
    let heard: Rc<RefCell<Vec<(&str, u32)>>> = Rc::default();
    let button = d.select("#btn").unwrap();
    for name in ["pointerdown", "pointerup", "pointercancel", "click"] {
        let heard = heard.clone();
        d.add_listener(button, name, false, move |e, _| {
            heard.borrow_mut().push((e.name, e.payload().buttons));
        });
    }
    let (x, y) = centre(&d, "#btn");
    d.pointer_cancel();
    d.pointer_move(x, y, 0);
    d.pointer_down(x, y, Button::Main, 0);
    d.pointer_cancel();
    d.pointer_cancel();
    assert_eq!(*heard.borrow(), [("pointerdown", 1), ("pointercancel", 0)]);
    d.resolve();
    assert_eq!(rect(&d, "#btn")[3], 30.0, "it is not pressed any more");
}

#[test]
fn a_finger_taps_pans_and_holds() {
    use krate_doc::{Contact, ContactPhase as P};
    let html = "<body style='margin:0;height:2000px'><button id=i style='display:block;height:40px'>b</button>\
<div id=still style='height:100px;touch-action:none'></div>";
    let mut doc = krate_doc::Doc::load(html, &krate_doc::Options::new("", "index.html"));
    doc.resolve();
    let finger = |phase| Contact {
        id: 0,
        pen: false,
        phase,
        pressure: 0.5,
        tilt: (0, 0),
        primary: true,
    };
    let drag = |doc: &mut krate_doc::Doc, from: f32| {
        doc.contact(50.0, from, &finger(P::Down), 0);
        for step in 1..5 {
            doc.contact(50.0, from - 10.0 * step as f32, &finger(P::Move), 0);
        }
        doc.contact(50.0, from - 40.0, &finger(P::Cancel), 0);
        doc.resolve();
        doc.viewport_scroll().1
    };
    assert_eq!(drag(&mut doc, 120.0), 0.0, "touch-action: none");
    // A tap focuses, but not before the finger is up. (The engine focuses a text
    // field as soon as a finger touches it.)
    doc.contact(20.0, 10.0, &finger(P::Down), 0);
    assert_eq!(doc.focused(), None);
    doc.contact(20.0, 10.0, &finger(P::Up), 0);
    assert_eq!(doc.focused(), doc.select("#i"));
    assert!(drag(&mut doc, 300.0) > 10.0, "a finger pans");
    // One that moved away does not ask for a menu.
    assert!(!doc.long_press(&finger(P::Down)));
    doc.contact(20.0, 200.0, &finger(P::Down), 0);
    assert!(doc.long_press(&finger(P::Down)));
    assert!(doc.take_effects().context_menu.is_some());
    assert_eq!(krate_doc::pointer_code(), 0.0);
}
