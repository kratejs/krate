//! The pointer, the keys, drops, and moving a window.

use krate_doc::{Button, CursorIcon, MOD_CTRL};
use krate_native_platform::ViewOptions;
use krate_native_platform::chrome::{ChromeChange, Edge};
use krate_native_platform::layout::{Layout, Placement};
use krate_native_renderer::window::WindowEvent;

use crate::paper::{Stage, play};

#[test]
fn a_page_hears_the_pointer_and_the_keys() {
    let page = r#"<button id=b style="cursor:pointer">+</button><input id=i><script>
        let n = 0; const b = el('b'); b.onclick = () => { b.textContent = ++n }</script><div style='height:3000px'>"#;
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        let button = s.middle(v, "#b");
        s.click(w, button, Button::Main);
        s.click(w, button, Button::Main);
        assert_eq!(s.query(v, "el('b').textContent").as_deref(), Ok("\"2\""));
        assert_eq!(s.windows()[0].cursor.get(), CursorIcon::Pointer);
        let asked = |s: &Stage| s.windows()[0].log.borrow().iter().any(|l| l == "text input");
        assert!(!asked(s), "no text field had the focus yet");
        s.click(w, s.middle(v, "#i"), Button::Main);
        s.until("a caret", || asked(s));
        for key in ["h", "i"] {
            s.key(w, key, 0);
        }
        assert_eq!(s.query(v, "el('i').value").as_deref(), Ok("\"hi\""));
        s.send(
            w,
            WindowEvent::Wheel {
                dx: 0.0,
                dy: 120.0,
                lines: false,
                mods: 0,
            },
        );
        assert_eq!(s.query(v, "scrollY").as_deref(), Ok("120"));
        // Two steps in a view 300 pixels high, as far as GTK scrolls.
        let steps = WindowEvent::Wheel {
            dx: 0.0,
            dy: 2.0,
            lines: true,
            mods: 0,
        };
        s.send(w, steps);
        let moved = || {
            let moved = s.query(v, "scrollY - 120").expect("a number");
            moved.parse::<f64>().expect("a number")
        };
        s.until("the end of the scroll", || moved() >= 89.0);
        assert!(moved() <= 90.0);
        s.key(w, "+", MOD_CTRL);
        s.turn();
        assert_eq!(s.desktop(move |d| d.zoom(v)), Ok(1.1));
        s.key(w, "0", MOD_CTRL);
        s.turn();
        assert_eq!(s.desktop(move |d| d.zoom(v)), Ok(1.0));
    });
}

#[test]
fn a_double_click_selects_once_and_replacing_the_word_commits_once() {
    let page = r#"<input id=f value=word><input id=g><script>
        globalThis.events = [];
        const f = el('f');
        for (const type of ['select', 'input', 'change', 'blur'])
            f.addEventListener(type, () => events.push(type + ':' + f.value));
    </script>"#;
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        let field = s.middle(v, "#f");
        s.click(w, field, Button::Main);
        s.click(w, field, Button::Main);
        s.until("the queued select event", || {
            s.query(v, "events.length > 0").as_deref() == Ok("true")
        });
        assert_eq!(
            s.query(v, "[f.selectionStart, f.selectionEnd]").as_deref(),
            Ok("[0,4]")
        );
        s.key(w, "b", 0);
        s.click(w, s.middle(v, "#g"), Button::Main);
        assert_eq!(
            s.query(v, "events").as_deref(),
            Ok(r#"["select:word","input:b","change:b","blur:b"]"#)
        );
    });
}

#[test]
fn a_divider_is_dragged_and_each_view_has_its_input() {
    let page = "<body style='height:100%' onclick='globalThis.at = [event.clientX, event.clientY]'><div style='height:300px'>x</div>";
    play(&[("/", page)], |s| {
        let (w, first) = s.open("/");
        let options = ViewOptions {
            path: "/".into(),
            beside: first,
            at: Placement::default(),
            remote: None,
        };
        let side = s.desktop(move |d| d.add_view(w, options)).expect("a view");
        s.hears("Navigated v2 /");
        s.click(w, (213.0, 20.0), Button::Main);
        assert_eq!(s.query(side, "globalThis.at").as_deref(), Ok("[10,20]"));
        assert_eq!(s.query(first, "globalThis.at").as_deref(), Ok("null"));

        let mods = 0;
        let button = Button::Main;
        let go = |x: f64| s.send(w, WindowEvent::Move { x, y: 50.0, mods });
        go(200.0);
        assert_eq!(s.windows()[0].cursor.get(), CursorIcon::ColResize);
        s.send(w, WindowEvent::Down { button, mods });
        go(100.0);
        s.send(w, WindowEvent::Up { button, mods });
        let layout = s.desktop(move |d| d.layout(w)).expect("a layout");
        assert!(matches!(layout, Layout::Split { .. }), "{layout:?}");
        let width: i32 = s
            .query(first, "innerWidth")
            .expect("a width")
            .parse()
            .expect("a number");
        assert!((95..=100).contains(&width), "{width}");
    });
}

#[test]
fn files_go_to_the_view_under_them() {
    play(&[("/", "<p>x</p>")], |s| {
        let (w, _) = s.open("/");
        let path = std::env::temp_dir().join("a b.txt");
        let paths = vec![path.clone(), "relative".into()];
        let at = Some((30.0, 40.0));
        s.send(w, WindowEvent::Drop { paths, at });
        s.hears(&format!(
            "FilesDropped {{ view: ViewRef(1), paths: [{path:?}], x: 30, y: 40 }}"
        ));
    });
}

#[test]
fn a_window_moves_only_under_a_press() {
    play(&[("/", "<p>x</p>")], |s| {
        let (w, _) = s.open("/");
        let ask = |change: ChromeChange| s.desktop(move |d| d.change_chrome(w, change));
        let e = ask(ChromeChange::StartDrag).expect_err("no press");
        assert!(e.to_string().contains("no pointer button"), "{e}");
        let press = || {
            let mods = 0;
            let button = Button::Main;
            s.send(
                w,
                WindowEvent::Move {
                    x: 9.0,
                    y: 9.0,
                    mods,
                },
            );
            s.send(w, WindowEvent::Down { button, mods });
        };
        let log = || s.windows()[0].log.take().join(", ");
        log();
        press();
        ask(ChromeChange::StartDrag).expect("dragged");
        press();
        ask(ChromeChange::StartResize(Edge::Left)).expect("resized");
        s.click(w, (9.0, 9.0), Button::Main);
        ask(ChromeChange::StartDrag).expect("too late, and no error");
        assert_eq!(log(), "drag None, drag Some(Left)");
        let e = ask(ChromeChange::Backdrop("mica".into())).expect_err("no such thing");
        assert!(e.to_string().contains("not supported"), "{e}");
    });
}

#[test]
fn a_finger_that_rests_asks_for_the_context_menu() {
    use krate_doc::{Contact, ContactPhase};
    let page = "<body style='margin:0'><button style='height:200px;width:200px' \
onpointerdown='window.seen = event.pointerType + \" \" + event.pressure' \
oncontextmenu='window.menu = 1; return false'>b</button>";
    play(&[("/", page)], |s| {
        let (w, v) = s.open("/");
        let contact = |phase| Contact {
            id: 0,
            pen: false,
            phase,
            pressure: 0.25,
            tilt: (0, 0),
            primary: true,
        };
        let send = |phase| {
            let (x, y, mods) = (20.0, 20.0, 0);
            let contact = contact(phase);
            s.send(w, WindowEvent::Contact { x, y, contact, mods });
        };
        send(ContactPhase::Down);
        assert_eq!(s.query(v, "seen").as_deref(), Ok("\"touch 0.25\""));
        s.until("a long press", || s.query(v, "window.menu").as_deref() == Ok("1"));
        send(ContactPhase::Up);
    });
}

#[test]
fn a_finger_on_a_drag_region_carries_the_window() {
    use krate_doc::{Contact, ContactPhase};
    play(&[("/", "<p>x</p>")], |s| {
        let (w, _) = s.open("/");
        let send = |phase, x, y| {
            let contact = Contact {
                id: 7,
                pen: false,
                phase,
                pressure: 0.5,
                tilt: (0, 0),
                primary: true,
            };
            s.send(w, WindowEvent::Contact { x, y, contact, mods: 0 });
        };
        let ask = |change: ChromeChange| s.desktop(move |d| d.change_chrome(w, change));
        s.windows()[0].log.take();
        send(ContactPhase::Down, 20.0, 20.0);
        ask(ChromeChange::StartDrag).expect("carried");
        send(ContactPhase::Move, 30.0, 25.0);
        send(ContactPhase::Up, 30.0, 25.0);
        send(ContactPhase::Move, 90.0, 90.0);
        assert_eq!(s.windows()[0].log.take().join(", "), "move 10 5");
    });
}
