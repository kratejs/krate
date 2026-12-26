//! The menu bar, menus, lists and dialogs the renderer draws.

use std::sync::mpsc::channel;

use krate_doc::{Button, MOD_ALT, MOD_CTRL};
use krate_native_platform::clipboard::{Entry, TEXT};
use krate_native_platform::dialog::{FileDialog, MessageDialog};
use krate_native_platform::menu::{ContextMode, ContextOf, ContextPolicy, MenuItem};
use krate_native_renderer::window::{SurfaceEvent, SurfaceKind, WindowEvent};

use crate::paper::{Stage, play};

const MENU: &str = r#"[
    {"label": "&File", "submenu": [
        {"id": "open", "label": "&Open", "accelerator": "Ctrl+O"},
        {"id": "off", "label": "Off", "disabled": true},
        {"kind": 3},
        {"label": "More", "submenu": [{"id": "deep", "label": "Deep"}]}]},
    {"label": "&View", "submenu": [{"id": "wrap", "label": "Wrap", "kind": 1}]}]"#;

fn menu(json: &str) -> Vec<MenuItem> {
    serde_json::from_str(json).expect("a menu")
}

fn keys(s: &Stage, keys: &[&str]) {
    for key in keys {
        let on = s.kit.shown().first().expect("a menu").as_ref().id_of();
        s.app.surface(on, SurfaceEvent::Key((*key).into(), 0));
    }
}

trait IdOf {
    fn id_of(&self) -> u64;
}

impl IdOf for crate::paper::PaperSurface {
    fn id_of(&self) -> u64 {
        krate_native_renderer::window::Surface::id(self)
    }
}

#[test]
fn the_bar_takes_its_space_and_its_keys() {
    play(&[("/", "<p>x</p>")], |s| {
        let (w, v) = s.open("/");
        s.desktop(|d| d.set_app_menu(menu(MENU))).expect("a bar");
        let left: i32 = s
            .query(v, "innerHeight")
            .expect("a height")
            .parse()
            .expect("one");
        assert!((260..290).contains(&left), "{left}");

        s.key(w, "o", MOD_CTRL);
        s.hears(r#"Menu { id: "open", window: Some(WindowRef(1)), checked: false }"#);
        s.key(w, "v", MOD_ALT);
        assert_eq!(s.kit.shown().len(), 1);
        keys(s, &["Enter"]);
        s.hears(r#"id: "wrap", window: Some(WindowRef(1)), checked: true"#);
        assert!(s.kit.shown().is_empty());
        // The mark stays.
        s.key(w, "v", MOD_ALT);
        keys(s, &["Enter"]);
        s.hears(r#"id: "wrap", window: Some(WindowRef(1)), checked: false"#);

        // The pointer opens a menu, whose place is under the bar.
        s.click(w, (12.0, 8.0), Button::Main);
        let shown = s.kit.shown();
        assert_eq!((shown.len(), shown[0].at.x), (1, 100));
        assert_eq!(shown[0].at.y, 100 + 300 - left);
        drop(shown);
        // Disabled items and separators are passed over, and a submenu opens.
        keys(s, &["ArrowDown", "ArrowDown", "ArrowRight"]);
        assert_eq!(s.kit.shown().len(), 2);
        keys(s, &["Enter"]);
        s.hears(r#"id: "deep""#);

        s.key(w, "F10", 0);
        keys(s, &["ArrowRight", "Enter"]);
        s.hears(r#"id: "wrap""#);

        s.desktop(|d| d.set_app_menu(Vec::new())).expect("no bar");
        assert_eq!(s.query(v, "innerHeight").as_deref(), Ok("300"));
    });
}

#[test]
fn a_menu_of_the_app_is_clicked_or_dismissed() {
    play(&[("/", "<p>x</p>")], |s| {
        let (w, _) = s.open("/");
        let open = || {
            let items = menu(r#"[{"id": "a", "label": "A"}, {"id": "b", "label": "B"}]"#);
            s.desktop(move |d| d.popup_menu(w, items, Some((20, 30))))
                .expect("a menu");
            s.until("the menu", || !s.kit.shown().is_empty());
            s.kit.shown().remove(0)
        };
        let shown = open();
        assert_eq!((shown.at.x, shown.at.y), (120, 130));
        let (x, y) = (shown.at.x + 20, shown.at.y + shown.at.height - 10);
        for event in [
            SurfaceEvent::Move(x, y),
            SurfaceEvent::Down(x, y, 1),
            SurfaceEvent::Up(x, y, 1),
        ] {
            s.app.surface(shown.id_of(), event);
        }
        drop(shown);
        s.hears(r#"Menu { id: "b""#);
        assert!(s.kit.shown().is_empty());

        let shown = open();
        s.app.surface(shown.id_of(), SurfaceEvent::Down(5, 5, 1));
        drop(shown);
        assert!(s.kit.shown().is_empty(), "a press beside it");
        open();
        s.send(w, krate_native_renderer::window::WindowEvent::Focus(false));
        assert!(s.kit.shown().is_empty(), "the window lost the focus");
        let empty = s.desktop(move |d| d.popup_menu(w, Vec::new(), None));
        assert!(empty.is_err());
    });
}

#[test]
fn a_right_click_follows_the_policy() {
    let page = "<input id=i value=text><p><a id=a href='/two'>link</a></p>";
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        let (field, link) = (s.middle(v, "#i"), s.middle(v, "#a"));
        s.desktop(|d| d.write_clipboard(vec![Entry::new(TEXT, "new")]))
            .expect("written");
        s.click(w, field, Button::Main);
        s.click(w, field, Button::Secondary);
        s.until("the menu", || !s.kit.shown().is_empty());
        // Cut, Copy and Delete have nothing to do.
        keys(s, &["ArrowDown", "Enter"]);
        let value = s.query(v, "el('i').value").expect("a value");
        assert!(value.contains("new") && value.len() > 5, "{value}");

        // On a link there is nothing of its own to show.
        s.click(w, link, Button::Secondary);
        s.turn();
        assert!(s.kit.shown().is_empty());

        let policy = |mode, items: &str| ContextPolicy {
            mode,
            items: menu(items),
        };
        let custom = policy(ContextMode::Custom, "[]");
        s.desktop(move |d| d.set_context_menu(ContextOf::View(v), custom))
            .expect("set");
        s.click(w, link, Button::Secondary);
        s.hears(r#"kinds: ["page", "link"]"#);

        let more = policy(ContextMode::Extend, r#"[{"id": "mine", "label": "Mine"}]"#);
        s.desktop(move |d| d.set_context_menu(ContextOf::View(v), more))
            .expect("set");
        s.click(w, link, Button::Secondary);
        s.until("the menu", || !s.kit.shown().is_empty());
        keys(s, &["m"]);
        keys(s, &["Enter"]);
        s.hears(r#"id: "mine""#);
    });
}

#[test]
fn a_right_click_and_a_long_press_offer_editing_on_a_field() {
    use krate_doc::{Contact, ContactPhase};
    let page = "<body style='margin:0;height:1400px'><input id=field value='from outside' \
        style='position:absolute;left:20px;top:20px;width:240px;height:30px'>\
        <script>window.targets = []; addEventListener('contextmenu', e => targets.push(e.target.id))</script>";
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        for touch in [false, true] {
            for (x, y, field) in [(300.0, 200.0, false), (60.0, 35.0, true)] {
                if field && !touch {
                    s.click(w, (x, y), Button::Main);
                }
                s.query(v, "targets.length = 0").expect("reset");
                let finger = |phase| {
                    let contact = Contact {
                        id: 1,
                        pen: false,
                        phase,
                        pressure: 0.5,
                        tilt: (0, 0),
                        primary: true,
                    };
                    let event = WindowEvent::Contact {
                        x,
                        y,
                        contact,
                        mods: 0,
                    };
                    s.send(w, event);
                };
                if touch {
                    finger(ContactPhase::Down);
                    s.until("long press", || {
                        s.query(v, "targets.length").as_deref() == Ok("1")
                    });
                    finger(ContactPhase::Up);
                } else {
                    s.click(w, (x, y), Button::Secondary);
                }
                let target = if field { r#"["field"]"# } else { r#"[""]"# };
                assert_eq!(s.query(v, "targets").as_deref(), Ok(target));
                if field {
                    s.until("edit menu", || !s.kit.shown().is_empty());
                    assert_eq!(s.kit.shown()[0].kind, SurfaceKind::Menu);
                    keys(s, &["Escape"]);
                }
                assert!(s.kit.shown().is_empty(), "touch={touch} field={field}");
            }
        }
    });
}

#[test]
fn a_select_shows_its_list() {
    let page = "<select id=x><option>One<option disabled>Two<option>Three</select><script>
        globalThis.told = []; const x = el('x'); x.oninput = () => told.push('input'); x.onchange = () => told.push(x.value)</script>";
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        s.click(w, s.middle(v, "#x"), Button::Main);
        s.until("the list", || !s.kit.shown().is_empty());
        assert_eq!(s.kit.shown()[0].kind, SurfaceKind::List);
        keys(s, &["ArrowDown", "Enter"]);
        s.until("the choice", || {
            s.query(v, "told").as_deref() == Ok(r#"["input","Three"]"#)
        });
    });
}

#[test]
fn a_message_blocks_its_window_until_it_is_answered() {
    let page = "<button id=b onclick='this.textContent = 1'>0</button>";
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        let (tx, rx) = channel();
        let dialog = MessageDialog {
            message: "Save <it>?".into(),
            buttons: vec!["No".into(), "Yes".into()],
            default: 1,
            ..MessageDialog::default()
        };
        let ask = |tx: std::sync::mpsc::Sender<_>| {
            let dialog = dialog.clone();
            s.desktop(move |d| {
                d.message_dialog(
                    Some(w),
                    dialog,
                    Box::new(move |p| tx.send(p).expect("heard")),
                )
            })
            .expect("a dialog");
            s.until("the dialog", || !s.kit.shown().is_empty());
        };
        let button = s.middle(v, "#b");
        ask(tx.clone());
        s.click(w, button, Button::Main);
        keys(s, &["Enter"]);
        assert_eq!(rx.try_recv(), Ok(Some(1)));
        assert_eq!(s.query(v, "el('b').textContent").as_deref(), Ok("\"0\""));
        ask(tx);
        s.app.surface(s.kit.shown()[0].id_of(), SurfaceEvent::Close);
        assert_eq!(rx.try_recv(), Ok(None));
        s.click(w, button, Button::Main);
        assert_eq!(s.query(v, "el('b').textContent").as_deref(), Ok("\"1\""));

        let (tx, rx) = channel();
        let files = FileDialog {
            dir: "/somewhere".into(),
            ..FileDialog::default()
        };
        s.desktop(move |d| d.file_dialog(None, files, Box::new(move |c| drop(tx.send(c)))))
            .expect("a dialog");
        s.turn();
        assert_eq!(rx.try_recv(), Ok(vec!["/somewhere".into()]));
    });
}

#[test]
fn a_title_shows_as_a_tooltip() {
    let page = "<body style='margin:0'><div title='Ab <1>' style='height:50px'><b>x</b></div>\
<div title='' style='height:50px'>y</div>";
    play(&[("/", page)], |s| {
        let (w, _) = s.open("/");
        let over = |x: f64, y: f64| {
            s.send(w, WindowEvent::Move { x, y, mods: 0 });
        };
        let tips = || {
            let all = s.kit.shown();
            all.iter().filter(|p| p.kind == SurfaceKind::Tip).count()
        };
        // The child has the title of its parent.
        over(5.0, 10.0);
        assert_eq!(tips(), 0, "not at once");
        s.until("the tooltip", || tips() == 1);
        // A press puts it away, and it stays away until something else is under
        // the pointer.
        s.click(w, (5.0, 10.0), Button::Main);
        assert_eq!(tips(), 0);
        over(6.0, 10.0);
        std::thread::sleep(std::time::Duration::from_millis(600));
        s.turn();
        assert_eq!(tips(), 0);
        over(5.0, 60.0);
        over(5.0, 10.0);
        s.until("the tooltip again", || tips() == 1);
        over(5.0, 60.0);
        assert_eq!(tips(), 0, "an empty title has none");
    });
}

#[test]
fn a_date_field_opens_its_picker_and_takes_the_day_chosen() {
    let page = "<input id=d type=date value=2026-03-07><script>window.told = []; \
                document.getElementById('d').addEventListener('change', (e) => told.push(e.target.value))</script>";
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        s.key(w, "Tab", 0);
        s.key(w, "ArrowDown", krate_doc::MOD_ALT);
        s.until("the picker", || !s.kit.shown().is_empty());
        keys(s, &["ArrowRight", "ArrowDown", "Enter"]);
        assert!(s.kit.shown().is_empty());
        let told = s.query(v, "told.join()");
        assert_eq!(told.as_deref(), Ok("\"2026-03-15\""));
        // `showPicker` of a script, and Escape.
        s.query(v, "document.getElementById('d').showPicker()").expect("asked");
        s.until("the picker", || !s.kit.shown().is_empty());
        keys(s, &["Escape"]);
        assert!(s.kit.shown().is_empty());
    });
}
