//! A system that draws no menus, tells the places of keys, and shows only the
//! messages of the app: Windows.

use krate_doc::{Button, KeyPress, MOD_ALT, MOD_CTRL};
use krate_native_platform::ViewOptions;
use krate_native_platform::dialog::MessageDialog;
use krate_native_platform::layout::Placement;
use krate_native_platform::menu::MenuItem;
use krate_native_renderer::window::{SurfaceEvent, WindowEvent};

use crate::paper::play;

fn press(key: &str, code: &'static str, location: u32, mods: u32) -> WindowEvent {
    WindowEvent::Press(KeyPress {
        key: key.into(),
        code,
        location,
        mods,
        ..KeyPress::default()
    })
}

#[test]
fn keys_have_a_place_and_the_menu_bar_comes_first() {
    let page = "<p>x</p><script>globalThis.keys = [];
        onkeydown = e => { keys.push(e.key + e.code + e.location) }</script>";
    play(&[("/", page), ("/two", "<p>two</p>")], |s| {
        let (w, v) = s.open("/");
        let bar = r#"[{"label": "&File", "submenu": [{"id": "open", "label": "Open", "accelerator": "Ctrl+O"}]}]"#;
        let bar: Vec<MenuItem> = serde_json::from_str(bar).expect("a menu");
        s.desktop(|d| d.set_app_menu(bar)).expect("a bar");
        s.send(w, press("o", "KeyO", 0, MOD_CTRL));
        s.hears(r#"Menu { id: "open""#);
        s.send(w, press("Shift", "ShiftRight", 2, 0));
        s.send(w, press("7", "Numpad7", 3, 0));
        let heard = s.query(v, "globalThis.keys.join()");
        assert_eq!(heard.as_deref(), Ok(r#""ShiftShiftRight2,7Numpad73""#));

        s.query(v, "history.pushState(null, '', '/two')")
            .expect("run");
        s.send(w, press("ArrowLeft", "ArrowLeft", 0, MOD_ALT));
        // Option+Left moves by a word on macOS. It must leave history alone.
        if cfg!(target_os = "macos") {
            assert_eq!(
                s.query(v, "globalThis.keys.at(-1)").as_deref(),
                Ok("\"ArrowLeftArrowLeft0\"")
            );
            assert_eq!(s.query(v, "location.pathname").as_deref(), Ok("\"/two\""));
            return;
        }
        s.until("the page before", || {
            s.query(v, "location.pathname").as_deref() == Ok("\"/\"")
        });
    });
}

#[test]
fn a_press_the_system_took_is_over() {
    let page = "<body style='height:100%' onclick='globalThis.clicked = 1'>x";
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        let (button, mods) = (Button::Main, 0);
        let (x, y) = s.middle(v, "body");
        s.send(w, WindowEvent::Move { x, y, mods });
        s.send(w, WindowEvent::Down { button, mods });
        s.send(w, WindowEvent::PressLost);
        s.send(w, WindowEvent::Up { button, mods });
        assert_eq!(s.query(v, "globalThis.clicked").as_deref(), Ok("null"));

        let at = Placement {
            min_width: 120,
            min_height: 50,
            ..Placement::default()
        };
        let options = ViewOptions {
            path: "/".into(),
            beside: v,
            at,
            remote: None,
        };
        s.desktop(move |d| d.add_view(w, options)).expect("a view");
        s.hears("Navigated v2 /");
        // A divider that is held is let go, and the pointer moves alone.
        let y = 50.0;
        s.send(w, WindowEvent::Move { x: 200.0, y, mods });
        s.send(w, WindowEvent::Down { button, mods });
        s.send(w, WindowEvent::PressLost);
        s.send(w, WindowEvent::Move { x: 100.0, y, mods });
        assert_eq!(s.query(v, "innerWidth").as_deref(), Ok("197"));
        let (width, height) = s.windows()[0].least.get();
        assert!(width >= 126 && height == 50, "{width} {height}");
    });
}

#[test]
fn messages_of_the_app_are_the_systems_and_those_of_a_page_are_drawn() {
    play(&[("/", "<p>x</p>")], |s| {
        s.kit.messages.set(true);
        let (_, v) = s.open("/");
        s.kit
            .presses
            .borrow_mut()
            .push_back((Some(1), String::new()));
        let dialog = MessageDialog {
            message: "Save?".into(),
            ..MessageDialog::default()
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let answer = Box::new(move |pressed| tx.send(pressed).expect("heard"));
        s.desktop(move |d| d.message_dialog(None, dialog, answer))
            .expect("a dialog");
        s.until("an answer", || rx.try_recv().is_ok_and(|p| p == Some(1)));
        assert!(s.kit.said.take().join(";").contains("Save?"));

        let key = SurfaceEvent::Key("Enter".into(), 0);
        s.kit.replies.borrow_mut().push_back(key);
        assert_eq!(s.query(v, "confirm('sure?')").as_deref(), Ok("true"));
        assert!(s.kit.said.take().is_empty(), "the system was not asked");
    });
}
