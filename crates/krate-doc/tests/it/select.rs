//! Selects and editing commands without a window: what a press, the keys
//! and a choice from the list do to the document, and what they ask of the
//! window.

use krate_doc::editing::commands::ACTION;
use krate_doc::{Button, Doc, EditCommand, Options, MOD_ALT};
use std::cell::RefCell;
use std::rc::Rc;

const PAGE: &str = r##"<!doctype html><html><head><style>
body { margin: 0; font: 16px/20px sans-serif }
select, input { display: block; margin: 0 }
#field { width: 300px; height: 24px; padding: 0; border: 0; font: 16px monospace }
</style></head><body>
<select id="fruit"><option value="a">Apple</option><option value="b" selected>Banana</option>
<option value="c" disabled>Cherry</option>
<optgroup label="Citrus"><option value="l">Lemon</option><option>Orange</option></optgroup>
<optgroup label="Gone" disabled><option value="x">Xigua</option></optgroup></select>
<select id="plain"><option disabled>Pick one</option><option>First</option><option>Second</option></select>
<select id="off" disabled><option>One</option></select>
<select id="list" size="3"><option>A</option><option>B</option></select>
<input id="field" value="hello world">
<p id="para"><a id="link" href="/about/">About <img id="pic" src="/pic.png" width="10" height="10"></a> text</p>
</body></html>"##;

fn doc() -> Doc {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (800, 600);
    opts.fonts.system = true;
    Doc::load(PAGE, &opts)
}

fn centre(doc: &Doc, selector: &str) -> (f32, f32) {
    let r = doc.rect(doc.select(selector).unwrap()).unwrap();
    ((r[0] + r[2] / 2.0) as f32, (r[1] + r[3] / 2.0) as f32)
}

fn press(doc: &mut Doc, selector: &str, button: Button) {
    let (x, y) = centre(doc, selector);
    doc.pointer_move(x, y, 0);
    doc.pointer_down(x, y, button, 0);
    doc.pointer_up(x, y, button, 0);
}

fn key(doc: &mut Doc, key: &str, mods: u32) {
    doc.key_down(key, mods, false);
    doc.key_up(key, mods);
}

#[test]
fn the_model_of_a_select() {
    let doc = doc();
    let fruit = doc.select("#fruit").unwrap();
    let model = doc.select_model(fruit).unwrap();
    let labels: Vec<&str> = model.options.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(
        labels,
        ["Apple", "Banana", "Cherry", "Lemon", "Orange", "Xigua"]
    );
    assert_eq!(model.selected_index(), Some(1));
    // A value is the attribute, or the text.
    assert_eq!(model.options[4].value, "Orange");
    assert_eq!(doc.value(fruit).as_deref(), Some("b"));
    // Disabled by itself, or by its group.
    let disabled: Vec<bool> = model.options.iter().map(|o| o.disabled).collect();
    assert_eq!(disabled, [false, false, true, false, false, true]);
    assert_eq!(model.groups.len(), 2);
    assert_eq!(model.options[3].group, Some(0));
    assert!(!model.is_list());
    // Without a selected attribute the first option that can be chosen
    // shows.
    let plain = doc.select("#plain").unwrap();
    assert_eq!(doc.select_model(plain).unwrap().selected_index(), Some(1));
    assert_eq!(doc.value(plain).as_deref(), Some("First"));
    // A list box selects nothing by itself.
    let list = doc.select("#list").unwrap();
    let model = doc.select_model(list).unwrap();
    assert!(model.is_list());
    assert_eq!(model.selected_index(), None);
}

#[test]
fn stepping_and_type_ahead() {
    let doc = doc();
    let model = doc.select_model(doc.select("#fruit").unwrap()).unwrap();
    assert_eq!(model.step(Some(1), true), Some(3));
    assert_eq!(model.step(Some(3), false), Some(1));
    assert_eq!(model.step(Some(4), true), None);
    assert_eq!(model.step(None, true), Some(0));
    assert_eq!(model.step(None, false), Some(4));
    assert_eq!(model.type_ahead(Some(1), "l", false), Some(3));
    assert_eq!(model.type_ahead(Some(1), "c", false), None);
    assert_eq!(model.type_ahead(Some(4), "a", false), Some(0));
    assert_eq!(model.type_ahead(None, "or", true), Some(4));
}

#[test]
fn a_press_asks_for_the_list() {
    let mut doc = doc();
    let fruit = doc.select("#fruit").unwrap();
    press(&mut doc, "#fruit", Button::Main);
    let effects = doc.take_effects();
    assert_eq!(effects.select_popup, Some(fruit));
    assert_eq!(doc.focused(), Some(fruit));
    // Not a disabled select, not a list box, not with the secondary button.
    for (selector, button) in [
        ("#off", Button::Main),
        ("#list", Button::Main),
        ("#fruit", Button::Secondary),
    ] {
        press(&mut doc, selector, button);
        assert_eq!(doc.take_effects().select_popup, None, "{selector}");
    }
}

#[test]
fn a_choice_changes_the_select_and_says_so() {
    let mut doc = doc();
    let fruit = doc.select("#fruit").unwrap();
    let heard = Rc::new(RefCell::new(Vec::new()));
    for name in ["input", "change"] {
        let heard = heard.clone();
        doc.add_listener(fruit, name, false, move |event, _| {
            heard
                .borrow_mut()
                .push(format!("{}:{}", event.name, event.payload().text));
        });
    }
    assert!(doc.select_choose(fruit, 3));
    assert_eq!(doc.value(fruit).as_deref(), Some("l"));
    let effects = doc.take_effects();
    assert_eq!(effects.select_changed, vec![fruit]);
    assert!(effects.redraw);
    doc.emit_select_events(fruit);
    assert_eq!(*heard.borrow(), ["input:l", "change:l"]);
    // The same choice again changes nothing.
    assert!(!doc.select_choose(fruit, 3));
    assert!(doc.take_effects().select_changed.is_empty());
    // The closed control shows the label of the choice.
    doc.resolve();
    let model = doc.select_model(fruit).unwrap();
    assert_eq!(model.selected_index(), Some(3));
}

#[test]
fn keys_on_a_closed_select() {
    let mut doc = doc();
    let fruit = doc.select("#fruit").unwrap();
    doc.focus(fruit);
    doc.take_effects();
    let value = |doc: &Doc| doc.value(fruit).unwrap();
    key(&mut doc, "ArrowDown", 0);
    assert_eq!(value(&doc), "l", "skips the disabled option");
    key(&mut doc, "ArrowDown", 0);
    assert_eq!(value(&doc), "Orange");
    key(&mut doc, "ArrowDown", 0);
    assert_eq!(value(&doc), "Orange", "stays at the last one");
    key(&mut doc, "Home", 0);
    assert_eq!(value(&doc), "a");
    key(&mut doc, "End", 0);
    assert_eq!(value(&doc), "Orange");
    key(&mut doc, "ArrowUp", 0);
    assert_eq!(value(&doc), "l");
    key(&mut doc, "b", 0);
    assert_eq!(value(&doc), "b", "type-ahead");
    let effects = doc.take_effects();
    assert_eq!(effects.select_changed, vec![fruit]);
    assert_eq!(
        effects.select_popup, None,
        "the arrows do not open the list"
    );
    // The label is not edited.
    key(&mut doc, "z", 0);
    assert_eq!(value(&doc), "b");
    // These open it.
    for (name, mods) in [("ArrowDown", MOD_ALT), ("F4", 0), (" ", 0), ("Enter", 0)] {
        key(&mut doc, name, mods);
        assert_eq!(doc.take_effects().select_popup, Some(fruit), "{name}");
        assert_eq!(value(&doc), "b");
    }
    // A listener that prevents the key keeps the choice.
    doc.add_listener(fruit, "keydown", false, |event, _| event.prevent_default());
    key(&mut doc, "ArrowDown", 0);
    assert_eq!(value(&doc), "b");
}

#[test]
fn the_secondary_button_asks_for_a_context_menu() {
    let mut doc = doc();
    let field = doc.select("#field").unwrap();
    press(&mut doc, "#field", Button::Main);
    key(&mut doc, "a", ACTION);
    doc.take_effects();
    press(&mut doc, "#field", Button::Secondary);
    let effects = doc.take_effects();
    let (target, x, y) = effects.context_menu.expect("a context menu request");
    assert_eq!(target, field);
    assert_eq!((x, y), centre(&doc, "#field"));
    // The press kept the selection and the focus.
    let state = doc.edit_state_at(field);
    assert!(state.editable && state.field_selection && state.field_text);
    assert_eq!(state.selection, "hello world");
    // Outside the field its selection does not count.
    let para = doc.select("#para").unwrap();
    assert!(!doc.edit_state_at(para).editable);
    // A listener can keep the menu away.
    doc.add_listener(field, "contextmenu", false, |event, _| {
        event.prevent_default()
    });
    press(&mut doc, "#field", Button::Secondary);
    assert_eq!(doc.take_effects().context_menu, None);
}

#[test]
fn links_and_images_under_a_context_menu() {
    let doc = doc();
    let link = doc.select("#link").unwrap();
    let pic = doc.select("#pic").unwrap();
    let para = doc.select("#para").unwrap();
    assert_eq!(
        doc.link_of(pic).as_deref(),
        Some("https://app.localhost/about/")
    );
    assert_eq!(doc.link_of(link), doc.link_of(pic));
    assert_eq!(doc.link_of(para), None);
    assert_eq!(
        doc.image_of(pic).as_deref(),
        Some("https://app.localhost/pic.png")
    );
    assert_eq!(doc.image_of(link), None);
}

#[test]
fn editing_commands() {
    let mut doc = doc();
    let field = doc.select("#field").unwrap();
    let inputs = Rc::new(RefCell::new(Vec::new()));
    {
        let inputs = inputs.clone();
        doc.add_listener(field, "input", false, move |event, _| {
            inputs.borrow_mut().push(event.payload().text);
        });
    }
    // Nothing applies without a focused field or a selection.
    assert!(!doc.edit_command(EditCommand::Copy, ""));
    assert!(!doc.edit_command(EditCommand::Cut, ""));
    // Everything in the page can be selected and copied.
    assert!(doc.edit_command(EditCommand::SelectAll, ""));
    assert!(doc.edit_command(EditCommand::Copy, ""));
    assert!(doc.take_effects().clipboard_write.is_some_and(|t| !t.is_empty()));
    press(&mut doc, "#field", Button::Main);
    doc.take_effects();
    assert!(!doc.edit_command(EditCommand::Copy, ""), "no selection yet");
    assert!(doc.edit_command(EditCommand::SelectAll, ""));
    assert!(doc.edit_command(EditCommand::Copy, ""));
    assert_eq!(
        doc.take_effects().clipboard_write.as_deref(),
        Some("hello world")
    );
    assert_eq!(doc.value(field).as_deref(), Some("hello world"));
    assert!(doc.edit_command(EditCommand::Cut, ""));
    assert_eq!(
        doc.take_effects().clipboard_write.as_deref(),
        Some("hello world")
    );
    assert_eq!(doc.value(field).as_deref(), Some(""));
    assert_eq!(*inputs.borrow(), [""]);
    // Paste asks the window for the clipboard.
    assert!(doc.edit_command(EditCommand::Paste, ""));
    assert!(doc.take_effects().clipboard_read);
    doc.paste("pasted");
    assert_eq!(doc.value(field).as_deref(), Some("pasted"));
    assert!(doc.edit_command(EditCommand::InsertText, " text"));
    assert_eq!(doc.value(field).as_deref(), Some("pasted text"));
    doc.edit_command(EditCommand::SelectAll, "");
    assert!(doc.edit_command(EditCommand::Delete, ""));
    assert_eq!(doc.value(field).as_deref(), Some(""));
    assert_eq!(
        doc.take_effects().clipboard_write,
        None,
        "delete copies nothing"
    );
}
