use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use krate_doc::{Button, Doc, MOD_CTRL};
use krate_native_platform::clipboard::{Entry, HTML, TEXT, uri_list};
use krate_native_platform::layout::Rect;
use krate_native_platform::{
    Handler, Options, Request, Response, ResponseFuture, WindowCommand, WindowRef,
};
use krate_native_renderer::window::*;
use krate_soft::Cpu;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::*;
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

const WINDOW: WindowRef = WindowRef(7);
const PATIENCE: Duration = Duration::from_secs(10);

struct Nobody;

impl Handler for Nobody {
    fn handle(self: Arc<Self>, _: Request) -> ResponseFuture {
        Box::pin(async { Response::new(http::StatusCode::NOT_FOUND) })
    }
}

#[derive(Debug, PartialEq)]
enum Heard {
    Window(WindowEvent),
    Surface(SurfaceEvent),
}

/// What the user asks the app to do, on the main thread.
type Job = Box<dyn FnOnce(&Recorder) + Send>;

/// The app: it writes down what it hears and draws one page.
struct Recorder {
    kit: Rc<dyn Toolkit>,
    window: RefCell<Option<Rc<dyn OsWindow>>>,
    surface: RefCell<Option<Rc<dyn Surface>>>,
    frame: Rc<krate_doc::tiles::Frame>,
    heard: Sender<Heard>,
    jobs: Receiver<Job>,
    drawn: Cell<u32>,
}

impl App for Recorder {
    fn turn(&self) -> Option<Instant> {
        while let Ok(job) = self.jobs.try_recv() {
            job(self);
        }
        None
    }

    fn window(&self, window: WindowRef, event: WindowEvent) {
        assert_eq!(window, WINDOW);
        if event == WindowEvent::Paint {
            let window = self.window.borrow().clone().expect("a window");
            let (width, height) = window.size();
            window.present(&Scene {
                empty: 0x00ff_0000,
                parts: vec![Part {
                    key: 1,
                    area: Rect::new(0, 0, width.cast_signed() / 2, height.cast_signed()),
                    frame: self.frame.clone(),
                }],
            });
            self.drawn.set(self.drawn.get() + 1);
        }
        let _ = self.heard.send(Heard::Window(event));
    }

    fn surface(&self, _: u64, event: SurfaceEvent) {
        let _ = self.heard.send(Heard::Surface(event));
    }

    fn displays_changed(&self) {}
}

fn green_page() -> krate_doc::tiles::Frame {
    let mut options = krate_doc::Options::new("", "a.html");
    options.viewport = (150, 200);
    let html = "<!doctype html><body style='margin:0;background:#00ff00'>";
    let mut doc = Doc::load(html, &options);
    doc.resolve();
    doc.record()
}

pub fn run() {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let options = Options {
        app_id: "dev.krate.soft".into(),
        handler: Arc::new(Nobody),
        runtime: runtime.handle().clone(),
        on_event: Box::new(|_, _| ()),
        choose_download: Arc::new(|_| Box::pin(async { None })),
        decide_permission: Arc::new(|_| Box::pin(async { false })),
        judge: Default::default(),
        debug: false,
        memory: Default::default(),
        features: Default::default(),
        remote_port: None,
        icon: None,
        extensions: false,
        keep_alive: false,
        agent: false,
        renderer: Default::default(),
    };
    assert!(Cpu.probe().available, "{:?}", Cpu.probe());
    let ends = Cpu.start(&options).expect("a display");
    let kit = ends.toolkit();
    let (heard, hears) = channel();
    let (ask, jobs) = channel();
    let wake = kit.waker();
    let app = Rc::new(Recorder {
        kit,
        window: RefCell::default(),
        surface: RefCell::default(),
        frame: Rc::new(green_page()),
        heard,
        jobs,
        drawn: Cell::new(0),
    });
    let user = std::thread::spawn(move || {
        let user = User::new(ask, hears, wake);
        // The loop ends however the test does.
        let ends = Ends(&user);
        user.plays();
        drop(ends);
    });
    ends.run(app).expect("the loop ran");
    if user.join().is_err() {
        std::process::exit(1);
    }
    println!("ok: windows, input, surfaces, clipboard and drops on X11");
}

struct Ends<'a>(&'a User);

impl Drop for Ends<'_> {
    fn drop(&mut self) {
        let _ = self.0.ask.send(Box::new(|app| {
            app.surface.take();
            app.window.take();
            app.kit.quit();
        }));
        (self.0.wake)();
    }
}

/// Another client of the display.
struct User {
    ask: Sender<Job>,
    hears: Receiver<Heard>,
    wake: Waker,
    conn: RustConnection,
    root: Window,
    window: Window,
}

impl User {
    fn new(ask: Sender<Job>, hears: Receiver<Heard>, wake: Waker) -> Self {
        let (conn, screen) = x11rb::connect(None).expect("a display");
        let root = conn.setup().roots[screen].root;
        let window = conn.generate_id().expect("an id");
        let (kind, how) = (WindowClass::INPUT_ONLY, CreateWindowAux::new());
        conn.create_window(0, window, root, -9, -9, 1, 1, 0, kind, 0, &how)
            .expect("a window");
        Self {
            ask,
            hears,
            wake,
            conn,
            root,
            window,
        }
    }

    fn on_app<T: Send + 'static>(&self, job: impl FnOnce(&Recorder) -> T + Send + 'static) -> T {
        let (tx, rx) = channel();
        let job: Job = Box::new(move |app| drop(tx.send(job(app))));
        self.ask.send(job).expect("the app runs");
        (self.wake)();
        rx.recv_timeout(PATIENCE).expect("the app answers")
    }

    fn hears(&self, what: &str, mut wanted: impl FnMut(&Heard) -> bool) -> Heard {
        let end = Instant::now() + PATIENCE;
        let mut all = Vec::new();
        while let Ok(heard) = self
            .hears
            .recv_timeout(end.saturating_duration_since(Instant::now()))
        {
            if wanted(&heard) {
                return heard;
            }
            all.push(heard);
        }
        panic!("the app did not hear {what}, but {all:?}");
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
