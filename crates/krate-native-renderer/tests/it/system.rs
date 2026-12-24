//! A system that has menus, messages and key bindings of its own.

use std::sync::mpsc::channel;

use krate_doc::{Button, KeyPress, MOD_ALT, MOD_META, Swipe, SwipePhase, SwipeSource};
use krate_native_platform::clipboard::{Entry, TEXT};
use krate_native_platform::dialog::MessageDialog;
use krate_native_platform::menu::{MenuItem, PageCommand};
use krate_native_platform::{Event, WindowRef};
use krate_native_renderer::window::{Ime, WindowEvent};

use crate::paper::{Stage, play};

fn menu(json: &str) -> Vec<MenuItem> {
    serde_json::from_str(json).expect("a menu")
}

fn said(s: &Stage) -> String {
    s.kit.said.take().join("; ")
}

fn press(key: &str, code: &'static str, mods: u32, commands: Option<&[&str]>) -> KeyPress {
    KeyPress {
        key: key.into(),
        code,
        mods,
        commands: commands.map(|c| c.iter().map(|c| (*c).to_owned()).collect()),
        ..KeyPress::default()
    }
}

#[test]
fn the_system_shows_the_menus() {
    let page = "<input id=i value=text><select id=x style='position:absolute;left:40px;top:60px'>
        <optgroup label=A><option>One<option disabled>Two</optgroup><option selected>Three</select>";
    play(&[("/", page)], |s| {
        s.kit.system.set(true);
        let (w, v) = s.open("/");
        let bar = r#"[{"label": "&File", "submenu": [{"id": "open", "label": "&Open"}]}]"#;
        s.desktop(|d| d.set_app_menu(menu(bar))).expect("a bar");
        assert_eq!(said(s), "bar &File(&Open)");
        assert_eq!(
            s.query(v, "innerHeight").as_deref(),
            Ok("300"),
            "no bar inside"
        );

        let items = r#"[{"id": "a", "label": "A"}, {"kind": 3}, {"label": "B", "submenu": [{"id": "c", "label": "C"}]}]"#;
        s.desktop(move |d| d.popup_menu(w, menu(items), Some((20, 30))))
            .expect("a menu");
        s.until("the menu", || s.kit.picked.borrow().is_some());
        assert_eq!(said(s), "menu A,,B(C) at Some((20, 30))");
        s.kit.pick(1);
        s.hears(r#"Menu { id: "c", window: Some(WindowRef(1)), checked: false }"#);

        s.desktop(|d| d.write_clipboard(vec![Entry::new(TEXT, "new")]))
            .expect("written");
        let field = s.middle(v, "#i");
        s.click(w, field, Button::Main);
        s.click(w, field, Button::Secondary);
        s.until("the context menu", || s.kit.picked.borrow().is_some());
        let shown = said(s);
        assert!(
            shown.contains("-&Undo,-&Redo,,Cu&t,&Copy,&Paste,&Delete,,Select &All")
                || shown.contains("&Undo,&Redo,,Cu&t,&Copy,&Paste,&Delete,,Select &All"),
            "{shown}"
        );
        s.kit.pick(4);
        let value = s.query(v, "el('i').value").expect("a value");
        assert!(value.contains("new") && value.len() > 5, "{value}");

        s.click(w, s.middle(v, "#x"), Button::Main);
        s.until("the list", || s.kit.picked.borrow().is_some());
        assert_eq!(said(s), "list -A,One,-Two,*Three at 40,60");
        s.kit.pick(1);
        assert_eq!(s.query(v, "el('x').value").as_deref(), Ok("\"One\""));
        assert!(s.kit.shown().is_empty(), "nothing is drawn");
    });
}

#[test]
fn the_system_shows_the_messages() {
    play(&[("/", "<p>x</p>")], |s| {
        s.kit.system.set(true);
        let (w, v) = s.open("/");
        let (tx, rx) = channel();
        let dialog = MessageDialog {
            message: "Save?".into(),
            ..MessageDialog::default()
        };
        s.kit
            .presses
            .borrow_mut()
            .push_back((Some(1), String::new()));
        s.desktop(move |d| {
            d.message_dialog(
                Some(w),
                dialog,
                Box::new(move |p| tx.send(p).expect("heard")),
            )
        })
        .expect("a dialog");
        s.turn();
        assert_eq!(rx.try_recv(), Ok(Some(1)));
        assert_eq!(said(s), "message Save? true");

        for (js, answer, want) in [
            ("alert('a')", (None, ""), "null"),
            ("confirm('b')", (Some(0), ""), "true"),
            ("confirm('b')", (Some(1), ""), "false"),
            ("prompt('c', 'd')", (Some(0), "e"), "\"e\""),
            ("prompt('c')", (Some(1), "e"), "null"),
        ] {
            let answer = (answer.0, answer.1.to_owned());
            s.kit.presses.borrow_mut().push_back(answer);
            let js = format!("({js}) ?? null");
            assert_eq!(s.query(v, &js).as_deref(), Ok(want), "{js}");
        }
        let all = said(s);
        assert!(
            all.starts_with("ask a OK None; ask b OK|Cancel None"),
            "{all}"
        );
        assert!(all.contains("ask c OK|Cancel Some(\"d\")"), "{all}");
    });
}

#[test]
fn a_key_does_what_the_system_says() {
    let page = "<input id=i value='one two three'><div style='height:3000px'></div><script>
        globalThis.keys = []; onkeydown = e => { keys.push(e.key + ' ' + e.code + ' ' + e.metaKey); if (e.key == 'k') e.preventDefault() }</script>";
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        let text = |s: &Stage| s.query(v, "el('i').value").expect("a value");
        s.click(w, s.middle(v, "#i"), Button::Main);
        let send = |p: KeyPress| s.send(w, WindowEvent::Press(p));
        send(press(
            "ArrowUp",
            "ArrowUp",
            MOD_META,
            Some(&["moveToEndOfDocument:"]),
        ));
        send(press(
            "Backspace",
            "Backspace",
            MOD_ALT,
            Some(&["deleteWordBackward:"]),
        ));
        assert_eq!(text(s), "\"one two \"");
        // The key itself would have moved a word.
        send(press(
            "ArrowLeft",
            "ArrowLeft",
            MOD_META,
            Some(&["moveToLeftEndOfLine:"]),
        ));
        send(press("x", "KeyX", 0, None));
        assert_eq!(text(s), "\"xone two \"");
        // What is deleted to the end of the line can be put back.
        send(press("k", "KeyK", 0, Some(&["deleteToEndOfParagraph:"])));
        assert_eq!(text(s), "\"xone two \"", "the page prevented it");
        send(press("j", "KeyJ", 0, Some(&["deleteToEndOfParagraph:"])));
        assert_eq!(text(s), "\"x\"");
        send(press("y", "KeyY", 0, Some(&["yank:", "yank:"])));
        assert_eq!(text(s), "\"xone two one two \"");
        send(press(
            "Enter",
            "Enter",
            MOD_ALT,
            Some(&["insertNewlineIgnoringFieldEditor:"]),
        ));
        assert_eq!(text(s), "\"xone two one two \"", "it has one line");
        send(press("Tab", "Tab", 0, Some(&["insertTab:"])));
        s.query(v, "keys.length = 0").expect("empty");

        // The page hears it before the menus of the system do, and once.
        assert!(s.app.key_first(w, &press("k", "KeyK", MOD_META, None)));
        assert!(!s.app.key_first(w, &press("j", "KeyJ", MOD_META, None)));
        assert!(!s.app.key_first(WindowRef(99), &press("k", "KeyK", 0, None)));
        let keys = s.query(v, "keys");
        assert_eq!(keys.as_deref(), Ok(r#"["k KeyK true","j KeyJ true"]"#));
        let down = vec!["moveToEndOfDocument:".to_owned()];
        s.query(v, "document.activeElement.blur()")
            .expect("no focus");
        s.send(w, WindowEvent::Commands(down));
        let y: f64 = s
            .query(v, "scrollY")
            .expect("a place")
            .parse()
            .expect("one");
        assert!(y > 2000.0, "{y}");
    });
}

#[test]
fn an_input_method_knows_the_caret() {
    let page = "<div style='height:50px'></div><input id=i style='margin:0'>";
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        assert_eq!(s.windows()[0].caret.get(), None);
        s.click(w, s.middle(v, "#i"), Button::Main);
        s.turn();
        let [x, y, _, height] = s.windows()[0].caret.get().expect("a caret");
        assert!(
            x < 20.0 && (50.0..60.0).contains(&y) && height > 8.0,
            "{x} {y}"
        );
        let compose = |ime| s.send(w, WindowEvent::Ime(ime));
        compose(Ime::Preedit("\u{304b}".into(), Some((3, 3))));
        compose(Ime::Preedit("\u{304b}\u{3093}".into(), Some((0, 6))));
        compose(Ime::Commit("\u{6f22}".into()));
        let value = s.query(v, "el('i').value");
        assert_eq!(value.as_deref(), Ok("\"\u{6f22}\""));
        s.query(v, "el('i').blur()").expect("no focus");
        s.turn();
        assert_eq!(s.windows()[0].caret.get(), None);
    });
}

#[test]
fn an_input_method_reads_and_replaces_the_text_about_the_caret() {
    let page = "<input id=i value='caf' style='margin:0'><div id=e contenteditable>one two</div>\
<input id=p type=password value=x>";
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        let told = || s.windows()[0].around.borrow().clone();
        let replace = |range, text: &str| {
            s.send(w, WindowEvent::Ime(Ime::Select(range)));
            s.send(w, WindowEvent::Ime(Ime::Commit(text.into())));
            s.turn();
        };
        s.query(v, "(el('i').focus(), el('i').setSelectionRange(3, 3))")
            .expect("focus");
        s.turn();
        let around = told().expect("a field");
        assert_eq!((around.text.as_str(), around.selected), ("caf", 3..3));
        // An accent takes the place of the letter before the caret.
        replace(2..3, "\u{e9}");
        assert_eq!(s.query(v, "el('i').value").as_deref(), Ok("\"ca\u{e9}\""));
        assert_eq!(told().expect("told again").selected, 4..4);
        s.query(v, "(getSelection().collapse(el('e').firstChild, 7), el('e').focus())")
            .expect("focus");
        s.turn();
        let around = told().expect("editable text");
        assert_eq!((around.text.trim_end(), around.selected), ("one two", 7..7));
        replace(4..7, "2");
        let text = s.query(v, "el('e').textContent");
        assert_eq!(text.as_deref(), Ok("\"one 2\""));
        s.query(v, "el('p').focus()").expect("focus");
        s.turn();
        assert_eq!(told(), None, "a password is read by nothing");
    });
}

#[test]
fn a_swipe_keeps_its_axis_and_a_pinch_scrolls_nothing() {
    let page = "<div style='width:3000px;height:3000px'></div><script>
        globalThis.told = []; onwheel = e => told.push([e.ctrlKey, e.deltaY < 0])</script>";
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        let at = WindowEvent::Move {
            x: 50.0,
            y: 50.0,
            mods: 0,
        };
        s.send(w, at);
        let swipe = |dx, dy, source, phase| {
            let swipe = Swipe {
                dx,
                dy,
                source,
                phase,
            };
            s.send(w, WindowEvent::Swipe(swipe, 0));
        };
        use SwipePhase as P;
        use SwipeSource as S;
        swipe(1.0, 30.0, S::Fingers, P::Began);
        swipe(4.0, 50.0, S::Fingers, P::Moved);
        swipe(0.0, 0.0, S::Fingers, P::Ended);
        swipe(3.0, 20.0, S::Momentum, P::Began);
        swipe(0.0, 0.0, S::Momentum, P::Ended);
        assert_eq!(s.query(v, "[scrollX, scrollY]").as_deref(), Ok("[0,100]"));
        s.query(v, "told.length = 0").expect("empty");
        s.send(w, WindowEvent::Pinch(0.1, 0));
        s.send(w, WindowEvent::Pinch(-0.1, 0));
        let told = s.query(v, "told");
        assert_eq!(told.as_deref(), Ok("[[true,true],[true,false]]"));
        assert_eq!(s.query(v, "scrollY").as_deref(), Ok("100"));
    });
}

#[test]
fn a_menu_edits_what_has_the_keyboard() {
    play(&[("/", "<input id=i value=text>")], |s| {
        let (w, v) = s.open("/");
        s.click(w, s.middle(v, "#i"), Button::Main);
        s.send(w, WindowEvent::Edit(PageCommand::SelectAll));
        s.send(w, WindowEvent::Edit(PageCommand::Cut));
        assert_eq!(s.query(v, "el('i').value").as_deref(), Ok("\"\""));
        s.send(w, WindowEvent::Edit(PageCommand::Paste));
        assert_eq!(s.query(v, "el('i').value").as_deref(), Ok("\"text\""));
        s.send(
            w,
            WindowEvent::Zoom(krate_native_platform::page::ZoomKey::In),
        );
        assert_eq!(s.desktop(move |d| d.zoom(v)), Ok(1.1));
        s.app.system(Event::ThemeChanged);
        s.hears("ThemeChanged");
    });
}

/// `--doctor` names the libraries of the window that cannot be loaded.
#[cfg(target_os = "linux")]
#[test]
fn a_library_that_is_not_there_is_named() {
    let (found, missing) =
        krate_native_platform::backend::libraries(&["libc.so.6", "libkrate-none.so.9"]);
    assert_eq!(missing, ["libkrate-none.so.9"]);
    assert!(found.iter().any(|p| p.contains("libc.so.6")), "{found:?}");
}
