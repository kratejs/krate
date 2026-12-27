//! Selecting, editing, the clipboard, dragging and list boxes without a script engine.
//! `krate-script/tools/scriptdiff/editing` compares the same with Chromium.

use krate_doc::editing::commands::ACTION;
use krate_doc::editing::transfer::{Allowed, Effect, Format, HTML, TEXT, URIS};
use krate_doc::editing::{field, sel, words};
use krate_doc::{Button, Doc, EditCommand, MOD_SHIFT, Options};
use std::cell::RefCell;
use std::rc::Rc;

const WORD: u32 = if cfg!(target_os = "macos") { krate_doc::MOD_ALT } else { ACTION };
const CSS: &str = "<style>body{margin:20px;font:16px/24px 'Liberation Sans',sans-serif}p{margin:0 0 12px}</style>";

fn page(body: &str) -> Doc {
    Doc::load(
        &format!("<!doctype html><html><head>{CSS}</head><body>{body}</body></html>"),
        &Options::new(env!("CARGO_MANIFEST_DIR"), "page.html"),
    )
}

fn focus(d: &mut Doc, selector: &str) {
    let node = d.select(selector).expect("an element");
    d.focus(node);
    d.inner_mut().settle_text_inputs();
}

fn keys(d: &mut Doc, list: &[&str]) {
    for key in list {
        let (mut mods, mut key) = (0, *key);
        while let Some((m, rest)) = key.split_once('+').filter(|(_, r)| !r.is_empty()) {
            mods |= match m {
                "C" => ACTION,
                "W" => WORD,
                "S" => MOD_SHIFT,
                _ => 0,
            };
            key = rest;
        }
        // macOS uses Command+Shift+Z for redo.
        if cfg!(target_os = "macos") && mods == ACTION && key == "y" {
            key = "z";
            mods |= MOD_SHIFT;
        }
        d.key_down(key, mods, false);
        d.key_up(key, mods);
        d.resolve();
    }
}

fn types(d: &mut Doc, text: &str) {
    for c in text.chars() {
        keys(d, &[&c.to_string()]);
    }
}

fn value(d: &Doc, selector: &str) -> String {
    d.value(d.select(selector).unwrap()).unwrap()
}

fn html(d: &Doc, selector: &str) -> String {
    let mut out = String::new();
    krate_doc::dom::inner_html(d.inner(), d.select(selector).unwrap(), &mut out);
    out.replace("&nbsp;", "~")
}

fn caret(d: &Doc, selector: &str) -> (usize, usize) {
    let s = field::selection(d.inner(), d.select(selector).unwrap()).unwrap();
    (s.anchor, s.focus)
}

/// A point on the character `n` of the first text in an element.
fn at(d: &mut Doc, selector: &str, n: usize) -> (f32, f32) {
    let node = d.select(selector).unwrap();
    let text = krate_doc::dom::children(d.inner(), node)[0];
    let place = |offset| blitz_dom::live::Place { node: text, offset };
    let mut out = Vec::new();
    krate_doc::editing::ranges::rects(d.inner_mut(), place(n), place(n + 1), &mut out);
    let [x, y, _, height] = out[0];
    (x as f32 + 1.0, (y + height / 2.0) as f32)
}

fn drag(d: &mut Doc, from: (f32, f32), to: (f32, f32)) {
    d.pointer_move(from.0, from.1, 0);
    d.pointer_down(from.0, from.1, Button::Main, 0);
    for i in 1..=6 {
        let t = i as f32 / 6.0;
        d.pointer_move(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t, 0);
    }
}

fn log(d: &mut Doc, names: &'static [&'static str]) -> Rc<RefCell<Vec<String>>> {
    let out: Rc<RefCell<Vec<String>>> = Rc::default();
    let document = d.document_node();
    for name in names {
        let out = out.clone();
        d.add_listener(document, name, true, move |ev, doc| {
            let id = krate_doc::dom::attribute(doc, ev.target, "id").unwrap_or_default();
            out.borrow_mut().push(format!("{name} {id}"));
        });
    }
    out
}

#[test]
fn pages_that_edit_nothing_keep_nothing() {
    let mut d = page("<p id=a>Some text</p><button id=b>b</button>");
    d.pointer_move(30.0, 30.0, 0);
    d.wheel(30.0, 30.0, 0.0, 10.0, false, false, 0);
    keys(&mut d, &["Tab", "x", "ArrowDown"]);
    assert!(d.inner().living().is_none());
}

#[test]
fn typing_is_undone_in_one_step_and_deleting_in_another() {
    let mut d = page("<input id=a value=x>");
    focus(&mut d, "#a");
    keys(&mut d, &["End"]);
    types(&mut d, "a b");
    keys(&mut d, &["Backspace", "Backspace"]);
    assert_eq!(value(&d, "#a"), "xa");
    keys(&mut d, &["C+z"]);
    assert_eq!((value(&d, "#a").as_str(), caret(&d, "#a")), ("xa b", (4, 4)));
    keys(&mut d, &["C+z"]);
    assert_eq!((value(&d, "#a").as_str(), caret(&d, "#a")), ("x", (1, 1)));
    keys(&mut d, &["C+z"]);
    assert_eq!(value(&d, "#a"), "x");
    keys(&mut d, &["C+S+z", "C+y"]);
    assert_eq!(value(&d, "#a"), "xa");
    // Moving the caret starts another step, and typing forgets what could be redone.
    keys(&mut d, &["Home"]);
    types(&mut d, "1");
    keys(&mut d, &["C+z"]);
    assert_eq!(value(&d, "#a"), "xa");
    types(&mut d, "2");
    keys(&mut d, &["C+y"]);
    assert_eq!(value(&d, "#a"), "2xa");
}

#[test]
fn one_history_for_all_fields() {
    let mut d = page("<input id=a><input id=b>");
    focus(&mut d, "#a");
    types(&mut d, "one");
    focus(&mut d, "#b");
    types(&mut d, "two");
    keys(&mut d, &["C+z", "C+z"]);
    assert_eq!((value(&d, "#a"), value(&d, "#b")), (String::new(), String::new()));
    assert_eq!(d.focused(), d.select("#a"), "it goes to where the edit was");
    assert!(d.edit_command(EditCommand::Redo, ""));
    assert_eq!(value(&d, "#a"), "one");
    assert_eq!(d.can_undo(), (true, true));
}

#[test]
fn a_selection_that_was_replaced_is_selected_again() {
    let mut d = page("<input id=a value='one two'>");
    focus(&mut d, "#a");
    keys(&mut d, &["Home", "W+S+ArrowRight"]);
    types(&mut d, "new");
    assert_eq!(value(&d, "#a"), "new two");
    keys(&mut d, &["C+z"]);
    assert_eq!((value(&d, "#a").as_str(), caret(&d, "#a")), ("one two", (0, 3)));
}

#[test]
fn a_value_set_by_a_script_puts_the_caret_at_its_end() {
    let mut d = page("<input id=a value=abc><textarea id=t>x</textarea>");
    focus(&mut d, "#a");
    keys(&mut d, &["Home"]);
    let a = d.select("#a").unwrap();
    d.set_value(a, "longer than that");
    // Before the text is laid out, and after.
    assert_eq!(caret(&d, "#a"), (16, 16));
    d.resolve();
    assert_eq!(caret(&d, "#a"), (16, 16));
    // Setting it twice and typing at once goes to the end of the last one.
    d.set_value(a, "one");
    d.set_value(a, "second");
    d.key_down("!", 0, false);
    assert_eq!((value(&d, "#a").as_str(), caret(&d, "#a")), ("second!", (7, 7)));
    // The same value leaves the caret and the selection alone.
    keys(&mut d, &["Home", "S+ArrowRight"]);
    d.set_value(a, "second!");
    d.resolve();
    assert_eq!(caret(&d, "#a"), (0, 1));
    // A selection is gone with the text it was in.
    d.set_value(a, "z");
    assert_eq!(caret(&d, "#a"), (1, 1));
    // What was typed before does not fit any more, and is not undone.
    keys(&mut d, &["C+z"]);
    assert_eq!(value(&d, "#a"), "z");
    // One that was never focused, and is not laid out in between.
    let t = d.select("#t").unwrap();
    d.set_value(t, "a\nb");
    assert_eq!(caret(&d, "#t"), (3, 3));
}

#[test]
fn beforeinput_keeps_an_edit_out() {
    let mut d = page("<input id=a value=x><div id=e contenteditable><p>y</p></div>");
    let node = d.document_node();
    d.add_listener(node, "beforeinput", false, |ev, _| ev.prevent_default());
    focus(&mut d, "#a");
    types(&mut d, "no");
    keys(&mut d, &["Backspace"]);
    assert_eq!(value(&d, "#a"), "x");
    focus(&mut d, "#e");
    types(&mut d, "no");
    keys(&mut d, &["Enter", "Delete"]);
    assert_eq!(html(&d, "#e"), "<p>y</p>");
}

#[test]
fn the_pointer_selects_across_blocks() {
    let mut d = page("<p id=a>First words</p><p id=b>Second <b>bold</b> words</p>");
    let (from, to) = (at(&mut d, "#a", 6), at(&mut d, "#b", 3));
    drag(&mut d, from, to);
    d.pointer_up(to.0, to.1, Button::Main, 0);
    assert_eq!(d.selected_text(), "words\n\nSec");
    // By words, and by paragraphs.
    let p = at(&mut d, "#a", 7);
    d.pointer_move(p.0, p.1, 0);
    for count in 1..=3 {
        d.pointer_down(p.0, p.1, Button::Main, 0);
        d.pointer_up(p.0, p.1, Button::Main, 0);
        let want = ["", "words", "First words\n\n"][count - 1];
        assert_eq!(d.selected_text(), want, "{count}");
    }
    keys(&mut d, &["C+a"]);
    assert_eq!(d.selected_text(), "First words\n\nSecond bold words");
    keys(&mut d, &["C+c"]);
    let formats = d.take_effects().clipboard_formats.unwrap();
    assert_eq!(formats[0].text(), "First words\n\nSecond bold words");
    assert!(formats[1].text().contains("<b>bold</b>"), "{:?}", formats[1].text());
}

#[test]
fn what_cannot_be_selected_is_left_out() {
    let mut d = page("<p id=a>One</p><p id=b style='user-select:none'>Two</p><p id=c>Three</p>");
    let (from, to) = (at(&mut d, "#a", 1), at(&mut d, "#c", 2));
    drag(&mut d, from, to);
    d.pointer_up(to.0, to.1, Button::Main, 0);
    let text = d.selected_text();
    assert!(text.starts_with("ne\n") && text.ends_with("Th") && !text.contains("Two"), "{text:?}");
    let b = at(&mut d, "#b", 1);
    drag(&mut d, b, from);
    d.pointer_up(from.0, from.1, Button::Main, 0);
    assert_eq!(d.selected_text(), text, "a press there selects nothing");
}

#[test]
fn a_selection_moves_with_the_document() {
    let mut d = page("<p id=a>Some words</p><p id=b>More</p>");
    let (a, b) = (d.select("#a").unwrap(), d.select("#b").unwrap());
    let text = krate_doc::dom::children(d.inner(), a)[0];
    let place = |node, offset| blitz_dom::live::Place { node, offset };
    sel::set(d.inner_mut(), place(text, 5), place(b, 1));
    d.inner_mut().mutate().replace_text(text, 0, 4, "xx");
    d.resolve();
    assert_eq!(d.selected_text(), "words\n\nMore");
    d.remove(b);
    d.resolve();
    assert_eq!(d.selected_text(), "words\n\n".trim_end());
    d.set_text_content(a, "new");
    d.remove(a);
    d.resolve();
    assert_eq!(d.selected_text(), "");
}

#[test]
fn an_editor_is_edited_and_undone() {
    let mut d = page("<div id=e contenteditable><p>one two</p><p>three</p></div>");
    focus(&mut d, "#e");
    keys(&mut d, &["End"]);
    types(&mut d, " x ");
    assert_eq!(html(&d, "#e"), "<p>one two x~</p><p>three</p>");
    keys(&mut d, &["Enter"]);
    types(&mut d, "y");
    assert_eq!(html(&d, "#e"), "<p>one two x~</p><p>y</p><p>three</p>");
    keys(&mut d, &["Delete"]);
    assert_eq!(html(&d, "#e"), "<p>one two x~</p><p>ythree</p>");
    keys(&mut d, &["Home", "Backspace"]);
    assert_eq!(html(&d, "#e"), "<p>one two x ythree</p>");
    keys(&mut d, &["W+Backspace", "S+Enter"]);
    assert_eq!(html(&d, "#e"), "<p>one two~<br>ythree</p>");
    for _ in 0..12 {
        keys(&mut d, &["C+z"]);
    }
    assert_eq!(html(&d, "#e"), "<p>one two</p><p>three</p>");
    for _ in 0..12 {
        keys(&mut d, &["C+y"]);
    }
    assert_eq!(html(&d, "#e"), "<p>one two~<br>ythree</p>");
}

#[test]
fn an_editor_deletes_across_elements_and_keeps_a_line() {
    let mut d = page("<div id=e contenteditable><p>o<b>ne</b></p><ul><li>two</li><li>three</li></ul></div>");
    focus(&mut d, "#e");
    keys(&mut d, &["ArrowRight", "ArrowRight", "S+ArrowDown", "S+ArrowDown", "S+Home", "Delete"]);
    assert_eq!(html(&d, "#e"), "<p>o<b>n</b>three</p>");
    keys(&mut d, &["C+a", "Delete"]);
    assert_eq!(html(&d, "#e"), "<p><br></p>");
    types(&mut d, "z");
    assert_eq!(html(&d, "#e"), "<p>z</p>");
}

#[test]
fn bold_goes_on_and_off() {
    let mut d = page("<div id=e contenteditable><p>one two</p></div>");
    focus(&mut d, "#e");
    keys(&mut d, &["W+S+ArrowRight", "C+b"]);
    assert_eq!(html(&d, "#e"), "<p><b>one</b> two</p>");
    keys(&mut d, &["C+b"]);
    assert_eq!(html(&d, "#e"), "<p>one two</p>");
    keys(&mut d, &["End", "C+i"]);
    types(&mut d, "x");
    keys(&mut d, &["C+i"]);
    types(&mut d, "y");
    assert_eq!(html(&d, "#e"), "<p>one two<i>x</i>y</p>");
}

#[test]
fn html_comes_in_without_what_runs() {
    let mut d = page("<div id=e contenteditable><p>ab</p></div>");
    focus(&mut d, "#e");
    keys(&mut d, &["ArrowRight", "C+v"]);
    assert!(d.take_effects().clipboard_read);
    let html_in = "<html><body><!--StartFragment--><b onclick='x()'>c</b><script>1</script><a href='javascript:y'>d</a><!--EndFragment--></body></html>";
    d.paste_formats(vec![Format::new(HTML, html_in), Format::new(TEXT, "cd")], false);
    assert_eq!(html(&d, "#e"), "<p>a<b>c</b><a>d</a>b</p>");
    keys(&mut d, &["C+z"]);
    assert_eq!(html(&d, "#e"), "<p>ab</p>");
    d.paste_formats(vec![Format::new(HTML, html_in), Format::new(TEXT, "c\nd")], true);
    assert_eq!(html(&d, "#e"), "<p>ac</p><p>db</p>");
}

#[test]
fn a_list_box_is_chosen_from_by_pointer_and_key() {
    let options = |n: usize| (0..n).map(|i| format!("<option id=o{i} value={i}>Item {i}</option>")).collect::<String>();
    let mut d = page(&format!("<select id=s multiple size=4>{}</select>", options(9)));
    let told = log(&mut d, &["input", "change"]);
    let s = d.select("#s").unwrap();
    let chosen = |d: &Doc| -> Vec<usize> {
        let m = d.select_model(s).unwrap();
        (0..m.options.len()).filter(|i| m.options[*i].selected).collect()
    };
    let r = d.rect(s).unwrap();
    assert!((r[3] - 70.0).abs() < 0.6, "four rows: {r:?}");
    let click = |d: &mut Doc, i: usize, mods: u32| {
        let r = d.rect(d.select(&format!("#o{i}")).unwrap()).unwrap();
        let (x, y) = ((r[0] + 5.0) as f32, (r[1] + r[3] / 2.0) as f32);
        d.pointer_move(x, y, mods);
        d.pointer_down(x, y, Button::Main, mods);
        d.pointer_up(x, y, Button::Main, mods);
        d.resolve();
    };
    click(&mut d, 1, 0);
    click(&mut d, 3, MOD_SHIFT);
    assert_eq!(chosen(&d), [1, 2, 3]);
    click(&mut d, 2, ACTION);
    assert_eq!(chosen(&d), [1, 3]);
    assert_eq!(told.borrow().len(), 6);
    keys(&mut d, &["ArrowDown", "S+ArrowDown"]);
    assert_eq!(chosen(&d), [3, 4]);
    keys(&mut d, &["End"]);
    assert_eq!(chosen(&d), [8]);
    assert!(d.scroll_offset(s).1 > 50.0, "the last one is shown");
    keys(&mut d, &["C+a"]);
    assert_eq!(chosen(&d).len(), 9);
}

#[test]
fn a_drag_tells_its_events_in_order() {
    let mut d = page(
        "<style>div{width:100px;height:40px}</style><div id=s draggable=true>s</div><div id=t>t</div><input id=f value=ab>",
    );
    let names: &[&str] = &["dragstart", "pointercancel", "dragenter", "dragleave", "drop", "dragend", "click", "mouseup"];
    let told = log(&mut d, names);
    let t = d.select("#t").unwrap();
    d.add_listener(t, "dragover", false, |ev, _| ev.prevent_default());
    drag(&mut d, (60.0, 40.0), (60.0, 80.0));
    assert!(d.dragging() && d.take_effects().drag);
    assert!(d.drag_out().unwrap().image.is_some());
    d.pointer_up(60.0, 80.0, Button::Main, 0);
    let want = ["dragstart s", "pointercancel s", "dragenter s", "dragenter t", "dragleave s", "drop t", "dragend s"];
    assert_eq!(*told.borrow(), want);
    // Escape ends one, and the release after it is no click.
    told.borrow_mut().clear();
    drag(&mut d, (60.0, 40.0), (60.0, 80.0));
    keys(&mut d, &["Escape"]);
    assert!(!d.dragging());
    d.pointer_up(60.0, 80.0, Button::Main, 0);
    assert!(!told.borrow().iter().any(|e| e.starts_with("drop") || e.starts_with("click")), "{told:?}");
}

#[test]
fn text_is_dragged_from_a_field_to_another_place() {
    let mut d = page("<p id=p>some words</p><input id=f value=ab>");
    let p = d.select("#p").unwrap();
    let text = krate_doc::dom::children(d.inner(), p)[0];
    let place = |offset| blitz_dom::live::Place { node: text, offset };
    sel::set(d.inner_mut(), place(0), place(4));
    let from = at(&mut d, "#p", 2);
    let r = d.rect(d.select("#f").unwrap()).unwrap();
    let to = ((r[0] + r[2] - 10.0) as f32, (r[1] + r[3] / 2.0) as f32);
    drag(&mut d, from, to);
    d.pointer_up(to.0, to.1, Button::Main, 0);
    assert_eq!((value(&d, "#f").as_str(), caret(&d, "#f")), ("absome", (2, 6)));
    assert_eq!(html(&d, "#p"), "some words", "it stays where it cannot be edited");
    keys(&mut d, &["C+z"]);
    assert_eq!((value(&d, "#f").as_str(), caret(&d, "#f")), ("ab", (0, 0)));
}

#[test]
fn dropping_rich_text_into_its_own_selection_releases_the_drop_point() {
    let mut d = page("<div id=e contenteditable><p id=p>some words</p></div>");
    focus(&mut d, "#e");
    let p = d.select("#p").unwrap();
    let node = krate_doc::dom::children(d.inner(), p)[0];
    let point = |offset| blitz_dom::live::Place { node, offset };
    sel::set(d.inner_mut(), point(0), point(4));
    let from = at(&mut d, "#p", 1);
    let to = at(&mut d, "#p", 3);
    let places = d.inner().living().unwrap().places.len();
    for _ in 0..3 {
        drag(&mut d, from, to);
        assert!(d.dragging());
        d.pointer_up(to.0, to.1, Button::Main, 0);
        assert!(!d.dragging());
        assert_eq!(d.inner().living().unwrap().places.len(), places);
        assert_eq!(html(&d, "#p"), "some words");
        assert_eq!(d.selected_text(), "some");
        assert_eq!(d.can_undo(), (false, false));
    }
}

#[test]
fn files_of_another_program_are_dropped() {
    let mut d = page("<div id=t style='width:200px;height:100px'>t</div>");
    let t = d.select("#t").unwrap();
    d.add_listener(t, "dragover", false, |ev, _| ev.prevent_default());
    let told = log(&mut d, &["dragenter", "drop"]);
    d.drag_enter(&[URIS.into()], Allowed::default());
    assert_eq!(d.drag_over(50.0, 50.0, 0), Effect::None, "it was only entered");
    assert_eq!(d.drag_over(50.0, 51.0, 0), Effect::Copy);
    let list = vec![Format::new(URIS, "file:///tmp/a%20b.txt\r\n")];
    assert_eq!(d.drag_drop(50.0, 51.0, 0, Some(list)), Effect::Copy);
    assert_eq!(*told.borrow(), ["dragenter t", "drop t"]);
    assert!(!d.dragging());
}

#[test]
fn words_end_where_chromium_ends_them() {
    let text = "one two  three, four";
    assert_eq!(words::next_word(text, 0), 3);
    assert_eq!(words::next_word(text, 3), 7);
    assert_eq!(words::previous_word(text, 14), 9);
    assert_eq!(words::segment(text, 5, false), (4, 7));
    assert_eq!(words::segment(text, 7, false), (7, 9));
    let family = "a\u{1f468}\u{200d}\u{1f469}";
    assert_eq!(words::backspace(family, family.len()), 1);
    assert_eq!(words::backspace("e\u{301}", 3), 1, "the mark goes before the letter");
}

#[test]
fn right_to_left_text_is_walked_through() {
    let mut d = page("<div id=e contenteditable dir=rtl>\u{5d0}\u{5d1} cd</div>");
    focus(&mut d, "#e");
    keys(&mut d, &["ArrowLeft"]);
    let offset = |d: &Doc| sel::selection(d.inner()).unwrap().1.offset;
    assert_eq!(offset(&d), 1);
    keys(&mut d, &["ArrowLeft", "ArrowLeft", "ArrowRight"]);
    assert_eq!(offset(&d), 2);
    keys(&mut d, &["End"]);
    assert_eq!(offset(&d), 5);
}

#[test]
fn numbers_and_sliders_step() {
    let mut d = page("<input id=n type=number value=5 step=2 min=1 max=8><input id=r type=range max=50 step=5 value=20>");
    focus(&mut d, "#n");
    keys(&mut d, &["ArrowUp", "ArrowUp"]);
    assert_eq!(value(&d, "#n"), "7");
    types(&mut d, "a");
    assert_eq!(value(&d, "#n"), "7", "letters are no numbers");
    focus(&mut d, "#r");
    keys(&mut d, &["ArrowRight"]);
    assert_eq!(value(&d, "#r"), "25");
    keys(&mut d, &["End", "ArrowRight"]);
    assert_eq!(value(&d, "#r"), "50");
}

#[test]
fn what_is_typed_after_a_line_break_ends_its_step() {
    let mut d = page("<textarea id=t></textarea>");
    focus(&mut d, "#t");
    types(&mut d, "ab");
    keys(&mut d, &["Enter"]);
    types(&mut d, "cdef");
    keys(&mut d, &["C+z"]);
    assert_eq!(value(&d, "#t"), "ab\nc");
    keys(&mut d, &["C+z"]);
    assert_eq!(value(&d, "#t"), "");
}

#[test]
fn everything_is_selected_around_a_table() {
    let mut d = page("<table><tr><td>one</td><td>two</td></tr></table>");
    keys(&mut d, &["C+a"]);
    let body = d.select("body").expect("body");
    let (a, f) = sel::selection(d.inner()).expect("a selection");
    assert_eq!((a.node, a.offset, f.node, f.offset), (body, 0, body, 1));
    assert_eq!(d.selected_text(), "one\ttwo");
}

#[test]
fn nothing_is_hit_in_what_is_cut_off() {
    let mut d = page("<div id=box style='height:40px;overflow:auto'><p>a</p><p id=hidden>b</p><p>c</p></div>");
    d.resolve();
    let inside = d.select("#box").expect("box");
    let mut at = d.inner().hit(30.0, 70.0).map(|h| h.node_id);
    while let Some(id) = at {
        assert_ne!(id, inside, "what the box hides was hit");
        at = d.inner().get_node(id).and_then(|n| n.parent);
    }
}

#[test]
fn text_typed_before_more_text_in_a_new_line_is_a_step_of_its_own() {
    let mut d = page("<textarea id=t>ab</textarea>");
    focus(&mut d, "#t");
    keys(&mut d, &["C+Home", "ArrowRight", "Enter"]);
    types(&mut d, "y");
    keys(&mut d, &["C+z"]);
    assert_eq!(value(&d, "#t"), "a\nb");
}
