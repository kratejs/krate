use std::path::PathBuf;
use std::time::{Duration, Instant};

use krate_doc::editing::transfer::{Allowed, Effect};
use krate_doc::{Button, Doc, MOD_CTRL};
use krate_native_platform::WindowCommand;
use krate_native_platform::clipboard::{Entry, HTML, TEXT, uri_list};
use krate_native_platform::layout::Rect;
use krate_native_renderer::window::*;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::*;
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::stage::{self, Heard, Line, PATIENCE, WINDOW};

pub fn run() {
    stage::run(|line| User::new(line).plays());
    println!("ok: windows, input, surfaces, clipboard and drops on X11");
}

/// Another client of the display.
struct User {
    line: Line,
    conn: RustConnection,
    root: Window,
    window: Window,
}

impl std::ops::Deref for User {
    type Target = Line;

    fn deref(&self) -> &Line {
        &self.line
    }
}

impl User {
    fn new(line: Line) -> Self {
        let (conn, screen) = x11rb::connect(None).expect("a display");
        let root = conn.setup().roots[screen].root;
        let window = conn.generate_id().expect("an id");
        let (kind, how) = (WindowClass::INPUT_ONLY, CreateWindowAux::new());
        conn.create_window(0, window, root, -9, -9, 1, 1, 0, kind, 0, &how)
            .expect("a window");
        Self {
            line,
            conn,
            root,
            window,
        }
    }

    fn atom(&self, name: &str) -> Atom {
        let asked = self.conn.intern_atom(false, name.as_bytes());
        asked.expect("asked").reply().expect("an atom").atom
    }

    fn fake(&self, kind: u8, detail: u8, x: i32, y: i32) {
        let (x, y) = (x as i16, y as i16);
        self.conn
            .xtest_fake_input(kind, detail, 0, self.root, x, y, 0)
            .expect("sent");
        self.conn.sync().expect("done");
    }

    fn point(&self, x: i32, y: i32) {
        self.fake(MOTION_NOTIFY_EVENT, 0, x, y);
    }

    fn click(&self) {
        self.fake(BUTTON_PRESS_EVENT, 1, 0, 0);
        self.fake(BUTTON_RELEASE_EVENT, 1, 0, 0);
    }

    /// The code of the key that makes a symbol.
    fn code(&self, symbol: u32) -> u8 {
        let (low, high) = (self.conn.setup().min_keycode, self.conn.setup().max_keycode);
        let all = self.conn.get_keyboard_mapping(low, high - low + 1);
        let all = all.expect("asked").reply().expect("the keys");
        let at = all
            .keysyms
            .iter()
            .position(|s| *s == symbol)
            .expect("a key");
        low + (at / usize::from(all.keysyms_per_keycode)) as u8
    }

    fn press(&self, symbols: &[u32]) {
        let codes: Vec<u8> = symbols.iter().map(|s| self.code(*s)).collect();
        for code in &codes {
            self.fake(KEY_PRESS_EVENT, *code, 0, 0);
        }
        for code in codes.iter().rev() {
            self.fake(KEY_RELEASE_EVENT, *code, 0, 0);
        }
    }

    fn color(&self, x: i32, y: i32) -> u32 {
        let format = ImageFormat::Z_PIXMAP;
        let (x, y) = (x as i16, y as i16);
        let asked = self.conn.get_image(format, self.root, x, y, 1, 1, u32::MAX);
        let data = asked.expect("asked").reply().expect("a pixel").data;
        u32::from_le_bytes([data[0], data[1], data[2], 0])
    }

    fn plays(&self) {
        let xid = self.opens();
        self.points_and_types(xid);
        self.uses_a_menu();
        self.shares_the_clipboard();
        self.drops_files(xid);
        self.takes_a_drag(xid);
        self.drags_out();
        self.controls_the_window();
    }

    fn origin(&self) -> (i32, i32) {
        self.on_app(|app| {
            let window = app.window.borrow().clone().expect("a window");
            window.origin().expect("a place")
        })
    }

    fn opens(&self) -> Window {
        let xid = self.on_app(|app| {
            let spec = WindowSpec {
                title: "Soft",
                width: 300,
                height: 200,
                resizable: true,
                decorated: true,
                offscreen: false,
                icon: None,
            };
            let window = app.kit.open(WINDOW, &spec).expect("a window");
            app.window.replace(Some(window.clone()));
            window.show();
            window.handle()
        });
        self.hears("the window", |h| {
            *h == Heard::Window(WindowEvent::Visible(true))
        });
        self.hears("the focus", |h| {
            *h == Heard::Window(WindowEvent::Focus(true))
        });
        std::thread::sleep(Duration::from_millis(300));
        let (x, y) = self.origin();
        // The page is on the left, and nothing on the right.
        assert_eq!(self.color(x + 20, y + 20), 0x00_ff00);
        assert_eq!(self.color(x + 280, y + 180), 0xff_0000);
        let drawn = self.on_app(|app| app.drawn.get());
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(self.on_app(|app| app.drawn.get()), drawn, "it rests");
        u32::try_from(xid).expect("an id of X")
    }

    fn points_and_types(&self, _: Window) {
        let (ox, oy) = self.origin();
        self.point(ox + 40, oy + 50);
        let at = |x, y| WindowEvent::Move { x, y, mods: 0 };
        self.hears("the pointer", |h| *h == Heard::Window(at(40.0, 50.0)));
        self.click();
        for event in [
            WindowEvent::Down {
                button: Button::Main,
                mods: 0,
            },
            WindowEvent::Up {
                button: Button::Main,
                mods: 0,
            },
        ] {
            let want = Heard::Window(event);
            self.hears("the button", |h| *h == want);
        }
        self.fake(BUTTON_PRESS_EVENT, 5, 0, 0);
        self.fake(BUTTON_RELEASE_EVENT, 5, 0, 0);
        self.hears(
            "the wheel",
            |h| matches!(h, Heard::Window(WindowEvent::Wheel { dy, .. }) if (*dy - 1.0).abs() < 1e-6),
        );
        // Control and a letter, and a key with a name.
        for (symbols, name, held) in [
            (&[0xffe3, 0x6b][..], "k", MOD_CTRL),
            (&[0xff54][..], "ArrowDown", 0),
        ] {
            self.press(symbols);
            self.hears(name, |h| {
                let wheel = matches!(h, Heard::Window(WindowEvent::Wheel { .. }));
                assert!(!wheel, "one step came twice");
                matches!(h, Heard::Window(WindowEvent::KeyDown { key, mods, repeat: false })
                    if key == name && *mods == held)
            });
        }
    }

    /// A surface has the pointer and the keys wherever they are, and the window
    /// does not take that for a change of the focus.
    fn uses_a_menu(&self) {
        let (ox, oy) = self.origin();
        let grabbed = self.on_app(move |app| {
            let window = app.window.borrow().clone().expect("a window");
            let at = Rect::new(ox + 60, oy + 60, 80, 40);
            let kind = SurfaceKind::Menu;
            let surface = app.kit.surface(kind, Some(&*window), at, "");
            let surface = surface.expect("a surface");
            let mut options = krate_doc::Options::new("", "menu.html");
            options.viewport = (80, 40);
            let html = "<body style='margin:0;background:#0000ff'>";
            surface.put(&Doc::load(html, &options).render_viewport());
            assert_eq!(surface.origin(), Some((ox + 60, oy + 60)));
            let grabbed = surface.grab();
            app.surface.replace(Some(surface));
            grabbed
        });
        assert!(grabbed);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(self.color(ox + 70, oy + 70), 0x00_00ff);
        self.point(ox + 5, oy + 5);
        let want = Heard::Surface(SurfaceEvent::Move(ox + 5, oy + 5));
        self.hears("the pointer beside the menu", |h| *h == want);
        self.press(&[0xff0d]);
        let want = Heard::Surface(SurfaceEvent::Key("Enter".into(), 0));
        self.hears("a key in the menu", |h| *h == want);
        self.on_app(|app| {
            let surface = app.surface.take().expect("the menu");
            surface.ungrab();
        });
        self.press(&[0x61]);
        let mut focus = false;
        self.hears("a key after the menu", |h| {
            focus |= matches!(h, Heard::Window(WindowEvent::Focus(_)));
            matches!(h, Heard::Window(WindowEvent::KeyDown { key, .. }) if key == "a")
        });
        assert!(!focus, "a grab is no change of the focus");
    }

    /// Reads a selection as another program does.
    fn reads(&self, selection: &str, target: &str) -> Vec<u8> {
        let (selection, target) = (self.atom(selection), self.atom(target));
        let property = self.atom("TEST");
        let watch = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        self.conn
            .change_window_attributes(self.window, &watch)
            .expect("asked");
        self.conn
            .convert_selection(self.window, selection, target, property, 0u32)
            .expect("asked");
        self.conn.flush().expect("sent");
        let take = || {
            let any = AtomEnum::ANY;
            let got = self
                .conn
                .get_property(true, self.window, property, any, 0, 1 << 24);
            got.expect("asked").reply().expect("the data")
        };
        self.waits(
            "the clipboard",
            |e| matches!(e, Event::SelectionNotify(n) if n.property == property),
        );
        let first = take();
        if first.type_ != self.atom("INCR") {
            return first.value;
        }
        let mut all = Vec::new();
        loop {
            self.waits("a part", |e| {
                matches!(e, Event::PropertyNotify(n)
                    if n.atom == property && n.state == Property::NEW_VALUE)
            });
            let part = take().value;
            if part.is_empty() {
                return all;
            }
            all.extend(part);
        }
    }

    fn waits(&self, what: &str, wanted: impl Fn(&Event) -> bool) -> Event {
        let end = Instant::now() + PATIENCE;
        while Instant::now() < end {
            match self.conn.poll_for_event().expect("connected") {
                Some(Event::SelectionRequest(e)) => self.gives(&e),
                Some(event) if wanted(&event) => return event,
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        panic!("no {what}");
    }

    fn shares_the_clipboard(&self) {
        let large: Vec<u8> = (0..700_000u32).map(|n| n as u8).collect();
        let entries = vec![
            Entry::new(TEXT, "gr\u{fc}n"),
            Entry::new(HTML, "<b>x</b>"),
            Entry::new("application/x-large", large.clone()),
        ];
        self.on_app(|app| app.kit.write_clipboard(entries))
            .expect("written");
        assert_eq!(
            self.reads("CLIPBOARD", "UTF8_STRING"),
            "gr\u{fc}n".as_bytes()
        );
        assert_eq!(self.reads("CLIPBOARD", HTML), b"<b>x</b>");
        assert!(self.reads("CLIPBOARD", "application/x-large") == large);
        let own = self.on_app(|app| app.kit.clipboard_formats());
        assert_eq!(own.expect("formats"), [TEXT, HTML, "application/x-large"]);
        self.on_app(|app| app.kit.write_clipboard(Vec::new()))
            .expect("emptied");
        let empty = self.on_app(|app| app.kit.read_clipboard(TEXT));
        assert_eq!(empty, Ok(None));
    }

    /// Answers for the files this client drags.
    fn gives(&self, e: &SelectionRequestEvent) {
        let list = uri_list(&dragged());
        let replace = PropMode::REPLACE;
        self.conn
            .change_property8(replace, e.requestor, e.property, e.target, list.as_bytes())
            .expect("given");
        let notify = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: e.time,
            requestor: e.requestor,
            selection: e.selection,
            target: e.target,
            property: e.property,
        };
        let none = EventMask::NO_EVENT;
        self.conn
            .send_event(false, e.requestor, none, notify)
            .expect("told");
        self.conn.flush().expect("sent");
    }

    fn message(&self, to: Window, name: &str, data: [u32; 5]) {
        let event = ClientMessageEvent::new(32, to, self.atom(name), data);
        let none = EventMask::NO_EVENT;
        self.conn.send_event(false, to, none, event).expect("told");
        self.conn.flush().expect("sent");
    }

    fn drops_files(&self, xid: Window) {
        let (ox, oy) = self.origin();
        let (x, y) = (ox + 120, oy + 90);
        self.point(x, y);
        let selection = self.atom("XdndSelection");
        self.conn
            .set_selection_owner(self.window, selection, 0u32)
            .expect("taken");
        let (list, copy) = (self.atom("text/uri-list"), self.atom("XdndActionCopy"));
        let place = (x.cast_unsigned() << 16) | y.cast_unsigned();
        self.message(xid, "XdndEnter", [self.window, 5 << 24, list, 0, 0]);
        self.message(xid, "XdndPosition", [self.window, 0, place, 0, copy]);
        let is = |name: &str| {
            let atom = self.atom(name);
            move |e: &Event| matches!(e, Event::ClientMessage(m) if m.type_ == atom)
        };
        let Event::ClientMessage(status) = self.waits("a status", is("XdndStatus")) else {
            unreachable!()
        };
        assert_eq!(status.data.as_data32()[1] & 1, 1, "it takes the files");
        self.message(xid, "XdndDrop", [self.window, 0, 0, 0, 0]);
        self.waits("the end", is("XdndFinished"));
        let heard = self.hears("the drop", |h| {
            matches!(h, Heard::Window(WindowEvent::Drop { .. }))
        });
        let want = WindowEvent::Drop {
            paths: dragged(),
            at: Some((120.0, 90.0)),
        };
        assert_eq!(heard, Heard::Window(want));
    }

    fn property(&self, window: Window, name: &str) -> Vec<u32> {
        let asked = self
            .conn
            .get_property(false, window, self.atom(name), AtomEnum::ANY, 0, 64);
        let reply = asked.expect("asked").reply().expect("a property");
        reply.value32().map(Iterator::collect).unwrap_or_default()
    }

    fn xdnd(&self, what: &str, name: &str) -> [u32; 5] {
        let atom = self.atom(name);
        let is = |e: &Event| matches!(e, Event::ClientMessage(m) if m.type_ == atom);
        let Event::ClientMessage(m) = self.waits(what, is) else {
            unreachable!()
        };
        m.data.as_data32()
    }

    /// Sends a message about a window to its proxy, as programs do.
    fn to_proxy(&self, xid: Window, name: &str, data: [u32; 5]) {
        let proxy = self.property(xid, "XdndProxy")[0];
        assert_eq!(self.property(proxy, "XdndProxy"), [proxy], "it is there");
        let event = ClientMessageEvent::new(32, xid, self.atom(name), data);
        let none = EventMask::NO_EVENT;
        self.conn
            .send_event(false, proxy, none, event)
            .expect("told");
        self.conn.flush().expect("sent");
    }

    /// The page hears where something is that another program drags, and the program what
    /// a drop would do.
    fn takes_a_drag(&self, xid: Window) {
        let (ox, oy) = self.origin();
        let (x, y) = (ox + 60, oy + 70);
        let selection = self.atom("XdndSelection");
        self.conn
            .set_selection_owner(self.window, selection, 0u32)
            .expect("taken");
        let list = self.atom("text/uri-list");
        let moves = self.atom("XdndActionMove");
        let place = (x.cast_unsigned() << 16) | y.cast_unsigned();
        self.to_proxy(xid, "XdndEnter", [self.window, 5 << 24, list, 0, 0]);
        for effect in [Effect::None, Effect::Move] {
            let position = [self.window, 0, place, 0, moves];
            self.to_proxy(xid, "XdndPosition", position);
            self.hears("the drag", |h| {
                matches!(h, Heard::Window(WindowEvent::DragOver { x, y, types, allowed, .. })
                    if (*x, *y) == (60.0, 70.0) && types == &["text/uri-list"] && allowed.moves && allowed.copy)
            });
            self.answers(effect);
            let status = self.xdnd("a status", "XdndStatus");
            assert_eq!(status[0], xid);
            assert_eq!(status[1] & 1 == 1, effect != Effect::None);
            assert_eq!(status[4] == moves, effect == Effect::Move);
        }
        self.to_proxy(xid, "XdndDrop", [self.window, 0, 0, 0, 0]);
        // The files are read from this program, so it has to answer meanwhile.
        // As long as the program itself waits for them: a busy machine asks late.
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if let Some(Event::SelectionRequest(e)) = self.conn.poll_for_event().expect("connected") {
                self.gives(&e);
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let heard = self.hears("the drop", |h| {
            matches!(h, Heard::Window(WindowEvent::DragDrop { .. }))
        });
        let Heard::Window(WindowEvent::DragDrop { data, .. }) = heard else {
            unreachable!()
        };
        assert_eq!(data, [Entry::new("text/uri-list", uri_list(&dragged()))]);
        self.answers(Effect::Move);
        let done = self.xdnd("the end", "XdndFinished");
        assert_eq!((done[1] & 1, done[2]), (1, moves));
    }

    fn answers(&self, effect: Effect) {
        self.on_app(move |app| {
            let window = app.window.borrow().clone().expect("a window");
            window.drag_answer(effect);
        });
    }

    /// What a page drags goes to another program.
    fn drags_out(&self) {
        let (ox, oy) = self.origin();
        // The window of the other program, beside ours.
        let other = self.conn.generate_id().expect("an id");
        let how = CreateWindowAux::new().override_redirect(1).background_pixel(0x00ff_ff00);
        let (x, y) = (ox + 330, oy);
        let both = WindowClass::INPUT_OUTPUT;
        self.conn
            .create_window(0, other, self.root, x as i16, y as i16, 100, 100, 0, both, 0, &how)
            .expect("a window");
        let aware = self.atom("XdndAware");
        self.conn
            .change_property32(PropMode::REPLACE, other, aware, AtomEnum::ATOM, &[5])
            .expect("aware");
        self.conn.map_window(other).expect("shown");
        self.conn.sync().expect("done");
        self.point(ox + 20, oy + 20);
        self.fake(BUTTON_PRESS_EVENT, 1, 0, 0);
        self.hears("the press", |h| {
            matches!(h, Heard::Window(WindowEvent::Down { .. }))
        });
        self.on_app(|app| {
            let window = app.window.borrow().clone().expect("a window");
            let started = window.start_drag(DragSource {
                entries: vec![Entry::new(TEXT, "gr\u{fc}n"), Entry::new(HTML, "<b>x</b>")],
                allowed: Allowed::default(),
                image: None,
                hot: (0, 0),
            });
            assert!(started);
        });
        self.point(ox + 40, oy + 20);
        let inside = WindowEvent::Move { x: 40.0, y: 20.0, mods: 0 };
        self.hears("a move in the window", |h| *h == Heard::Window(inside.clone()));
        self.point(x + 10, y + 20);
        let source = self.xdnd("the drag", "XdndEnter")[0];
        let outside = WindowEvent::Move { x: -1.0, y: -1.0, mods: 0 };
        self.hears("that it is outside", |h| *h == Heard::Window(outside.clone()));
        let types = self.property(source, "XdndTypeList");
        assert!(types.contains(&self.atom("UTF8_STRING")) && types.contains(&self.atom(HTML)));
        let position = self.xdnd("its place", "XdndPosition");
        let copy = self.atom("XdndActionCopy");
        assert_eq!(position[2] >> 16, (x + 10).cast_unsigned());
        assert_eq!(position[4], copy);
        self.message_about(source, "XdndStatus", [other, 1, 0, 0, copy]);
        std::thread::sleep(Duration::from_millis(50));
        self.fake(BUTTON_RELEASE_EVENT, 1, 0, 0);
        // The release asks once more.
        let position = self.xdnd("its place again", "XdndPosition");
        assert_eq!(position[0], source);
        self.message_about(source, "XdndStatus", [other, 1, 0, 0, copy]);
        self.xdnd("the drop", "XdndDrop");
        assert_eq!(self.reads("XdndSelection", "UTF8_STRING"), "gr\u{fc}n".as_bytes());
        self.message_about(source, "XdndFinished", [other, 1, copy, 0, 0]);
        self.hears("what became of it", |h| {
            assert!(!matches!(h, Heard::Window(WindowEvent::Up { .. })), "the page has the release");
            *h == Heard::Window(WindowEvent::DragDone(Effect::Copy))
        });
        self.conn.destroy_window(other).expect("closed");
        self.conn.sync().expect("done");
    }

    fn message_about(&self, to: Window, name: &str, data: [u32; 5]) {
        self.message(to, name, data);
    }

    fn controls_the_window(&self) {
        let tell = |command: WindowCommand| {
            self.on_app(move |app| {
                let window = app.window.borrow().clone().expect("a window");
                window.command(&command);
            });
        };
        let state = || {
            self.on_app(|app| {
                let window = app.window.borrow().clone().expect("a window");
                window.state()
            })
        };
        let until = |what: &str, done: &dyn Fn() -> bool| {
            let end = Instant::now() + PATIENCE;
            while !done() {
                assert!(Instant::now() < end, "never {what}: {:?}", state());
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        tell(WindowCommand::SetTitle("Weich \u{fc}".into()));
        until("renamed", &|| state().title == "Weich \u{fc}");
        tell(WindowCommand::SetSize(420, 260));
        until("sized", &|| (state().width, state().height) == (420, 260));
        tell(WindowCommand::Maximize);
        until("maximized", &|| state().maximized);
        tell(WindowCommand::Restore);
        until("restored", &|| !state().maximized && state().width == 420);
        tell(WindowCommand::Minimize);
        until("minimized", &|| state().minimized);
        self.hears("that it is hidden", |h| {
            *h == Heard::Window(WindowEvent::Visible(false))
        });
        tell(WindowCommand::Restore);
        until("back", &|| state().visible && !state().minimized);
        tell(WindowCommand::Hide);
        until("hidden", &|| !state().visible);
        tell(WindowCommand::Show);
        until("shown", &|| state().visible);
        let displays = self.on_app(|app| app.kit.displays()).expect("displays");
        assert!(displays[0].primary && displays[0].width > 0, "{displays:?}");
    }
}

/// The files that are dragged. `winit` only tells of those that are there: the
/// program itself and its directory.
fn dragged() -> Vec<PathBuf> {
    let program = std::env::current_exe().expect("this program");
    let program = program.canonicalize().expect("it is there");
    let dir = program.parent().expect("a directory").to_owned();
    vec![program, dir]
}
