//! A page as a screen reader gets it: the renderer in a process of its own, on a
//! private bus with the registry of AT-SPI, and this process as the reader.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use krate_native_platform::backend::Backend;
use krate_native_platform::dialog::MessageDialog;
use krate_native_platform::menu::MenuItem;
use krate_native_platform::{Handler, Options, Request, Response, ResponseFuture, WindowOptions};
use krate_native_renderer::Renderer;
use krate_soft::Cpu;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

pub const APP: &str = "speech-app";
const ID: &str = "dev.krate.speech";
const PATIENCE: Duration = Duration::from_secs(20);

const PAGE: &str = r#"<!doctype html><html lang=en><meta charset=utf-8><title>Spoken</title>
<style>body{margin:0;font:16px/20px sans-serif}</style>
<nav aria-label=Site><a href="/two" aria-current=page>Two</a></nav>
<main><h1>Hello</h1><h3 id=h3>Deep</h3>
<button id=b aria-describedby=d onclick="document.getElementById('live').textContent='Saved'">Save</button><span id=d>Keeps it</span>
<p id=p style="width:150px">The quick brown fox jumps over it</p>
<label>Name <input id=i value="one two"></label>
<input type=checkbox aria-label=Agree id=c>
<input type=range aria-label=Loud value=30 id=r>
<button id=e aria-expanded=false aria-haspopup=menu>Opens</button>
<ul><li>first<li>second</ul>
<table><tr><th>A<th>B<tr><td>1<td>2</table>
<div id=live role=status></div>
<div style="height:2000px"></div><button id=far>Far</button></main>
<script>const c=document.getElementById('c');c.onchange=()=>{document.title='checked '+c.checked};
const i=document.getElementById('i');i.oninput=(e)=>{document.title='typed '+i.value};</script>"#;

struct Site;

impl Handler for Site {
    fn handle(self: Arc<Self>, request: Request) -> ResponseFuture {
        let text = match request.path() {
            "/two" => "<!doctype html><title>Second</title><h1>Two</h1>".into(),
            "/say" => {
                println!("{}", String::from_utf8_lossy(&request.body));
                String::new()
            }
            // Another page, for tries by hand.
            _ => match std::env::var("KRATE_SPEECH_PAGE") {
                Ok(path) => std::fs::read_to_string(path).expect("a page"),
                Err(_) => PAGE.to_owned(),
            },
        };
        let status = http::StatusCode::OK;
        Box::pin(async move { Response::full(status, "text/html", text) })
    }
}

/// The app, which does what it reads from its standard input.
pub fn app() {
    static RENDERER: Renderer = Renderer { windows: &[&Cpu] };
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let options = Options {
        app_id: ID.into(),
        handler: Arc::new(Site),
        runtime: runtime.handle().clone(),
        on_event: Box::new(|_, e| println!("{e:?}")),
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
    let ends = RENDERER.start(options).expect("a display");
    let handle = ends.handle();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            handle.post(move |d| match &*line {
                "open" => {
                    let menu: Vec<MenuItem> = serde_json::from_str(
                        r#"[{"label":"&File","submenu":[{"id":"open","label":"&Open"},{"id":"wrap","label":"Wrap","kind":1,"checked":true}]}]"#,
                    )
                    .expect("a menu");
                    d.set_app_menu(menu).expect("a bar");
                    let options = WindowOptions {
                        title: "Spoken window".into(),
                        width: 600,
                        height: 400,
                        resizable: true,
                        path: "/".into(),
                        ..WindowOptions::default()
                    };
                    d.open_window(options).expect("a window");
                }
                "ask" => {
                    let dialog = MessageDialog {
                        title: "Question".into(),
                        message: "Really?".into(),
                        buttons: vec!["No".into(), "Yes".into()],
                        ..MessageDialog::default()
                    };
                    let answered = |pressed| println!("pressed {pressed:?}");
                    d.message_dialog(None, dialog, Box::new(answered)).expect("a dialog");
                }
                _ => d.quit(),
            });
        }
    });
    ends.run().expect("the loop ran");
}

/// Processes that end with the test.
struct Procs(Vec<Child>, PathBuf);

impl Drop for Procs {
    fn drop(&mut self) {
        for child in self.0.iter_mut().rev() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

fn first_line(child: &mut Child) -> String {
    let mut line = String::new();
    let out = child.stdout.take().expect("its output");
    BufReader::new(out).read_line(&mut line).expect("a line");
    line.trim().to_owned()
}

/// `org.a11y.Bus` on the session bus, where a screen reader says that it runs.
struct Status(Arc<AtomicBool>);

#[zbus::interface(name = "org.a11y.Status")]
impl Status {
    #[zbus(property)]
    fn is_enabled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Place(String, OwnedObjectPath);

struct Reader {
    runtime: tokio::runtime::Runtime,
    bus: zbus::Connection,
    events: Arc<Mutex<Vec<String>>>,
}

const ACC: &str = "org.a11y.atspi.Accessible";
const TEXT: &str = "org.a11y.atspi.Text";

impl Reader {
    fn call<B, R>(&self, at: &Place, interface: &str, member: &str, body: &B) -> Option<R>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
        R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
    {
        let sent = self
            .bus
            .call_method(Some(&*at.0), &at.1, Some(interface), member, body);
        let reply = self.runtime.block_on(sent).ok()?;
        reply.body().deserialize().ok()
    }

    fn property<T: TryFrom<OwnedValue>>(&self, at: &Place, of: &str, name: &str) -> Option<T> {
        let body = (of, name);
        let got: OwnedValue = self.call(at, "org.freedesktop.DBus.Properties", "Get", &body)?;
        T::try_from(got).ok()
    }

    fn name(&self, at: &Place) -> String {
        self.property(at, ACC, "Name").unwrap_or_default()
    }

    fn role(&self, at: &Place) -> String {
        let role: Option<u32> = self.call(at, ACC, "GetRole", &());
        let role = role.and_then(|r| atspi_name(r).map(str::to_owned).or(Some(r.to_string())));
        role.unwrap_or_default()
    }

    fn children(&self, at: &Place) -> Vec<Place> {
        let all: Option<Vec<(String, OwnedObjectPath)>> = self.call(at, ACC, "GetChildren", &());
        all.unwrap_or_default()
            .into_iter()
            .map(|(a, b)| Place(a, b))
            .collect()
    }

    fn attributes(&self, at: &Place) -> HashMap<String, String> {
        self.call(at, ACC, "GetAttributes", &()).unwrap_or_default()
    }

    fn state(&self, at: &Place, bit: u32) -> bool {
        let words: Vec<u32> = self.call(at, ACC, "GetState", &()).unwrap_or_default();
        words
            .get(bit as usize / 32)
            .is_some_and(|w| w & (1 << (bit % 32)) != 0)
    }

    fn app(&self) -> Option<Place> {
        let path = OwnedObjectPath::try_from("/org/a11y/atspi/accessible/root").expect("a path");
        let desktop = Place("org.a11y.atspi.Registry".into(), path);
        let apps = self.children(&desktop);
        apps.into_iter().find(|a| self.name(a) == ID)
    }

    fn find(&self, role: &str, name: &str) -> Option<Place> {
        let mut stack = vec![self.app()?];
        while let Some(at) = stack.pop() {
            if self.role(&at) == role && self.name(&at) == name {
                return Some(at);
            }
            stack.extend(self.children(&at));
        }
        None
    }

    fn dump(&self) -> String {
        let mut out = String::new();
        let mut stack: Vec<_> = self.app().into_iter().map(|a| (0, a)).collect();
        while let Some((depth, at)) = stack.pop() {
            let line = format!(
                "{}{} {:?}\n",
                "  ".repeat(depth),
                self.role(&at),
                self.name(&at)
            );
            out.push_str(&line);
            stack.extend(self.children(&at).into_iter().rev().map(|c| (depth + 1, c)));
        }
        out
    }

    #[track_caller]
    fn waits<T>(&self, what: &str, look: impl Fn() -> Option<T>) -> T {
        let end = Instant::now() + PATIENCE;
        while Instant::now() < end {
            if let Some(found) = look() {
                return found;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!(
            "never: {what}\n{}\n{:#?}",
            self.dump(),
            self.events.lock().expect("events")
        );
    }

    #[track_caller]
    fn sees(&self, role: &str, name: &str) -> Place {
        self.waits(&format!("{role} {name}"), || self.find(role, name))
    }

    #[track_caller]
    fn hears(&self, what: &str) {
        self.waits(what, || {
            let mut events = self.events.lock().expect("events");
            let at = events.iter().position(|e| e.contains(what))?;
            events.drain(..=at);
            Some(())
        });
    }

    fn press(&self, at: &Place) {
        let done: Option<bool> = self.call(at, "org.a11y.atspi.Action", "DoAction", &0i32);
        assert_eq!(done, Some(true), "{at:?}");
    }

    fn text(&self, at: &Place) -> String {
        self.call(at, TEXT, "GetText", &(0i32, -1i32))
            .unwrap_or_default()
    }

    /// The word, line or character at a place in a text: 0 character, 1 word,
    /// 3 line.
    fn piece(&self, at: &Place, offset: i32, unit: u32) -> (String, i32, i32) {
        self.call(at, TEXT, "GetStringAtOffset", &(offset, unit))
            .expect("a piece")
    }
}

/// The roles of AT-SPI that the test names.
fn atspi_name(role: u32) -> Option<&'static str> {
    Some(match role {
        2 => "alert",
        7 => "check box",
        8 => "check menu item",
        16 => "dialog",
        23 => "frame",
        29 => "label",
        31 => "list",
        32 => "list item",
        33 => "menu",
        34 => "menu bar",
        35 => "menu item",
        43 => "button",
        51 => "slider",
        54 => "status bar",
        55 => "table",
        56 => "table cell",
        73 => "paragraph",
        79 => "entry",
        83 => "heading",
        88 => "link",
        95 => "document web",
        110 => "landmark",
        116 => "static",
        _ => return None,
    })
}

const EXPANDABLE: u32 = 9;
const FOCUSED: u32 = 12;
const CHECKED: u32 = 4;
const HAS_POPUP: u32 = 42;

pub fn run() {
    let registry = std::env::var("KRATE_ATSPI_REGISTRYD").unwrap_or_default();
    let known = [&*registry, "/usr/libexec/at-spi2-registryd"];
    let Some(registry) = known
        .into_iter()
        .find(|p| std::path::Path::new(p).is_file())
    else {
        println!("skipped: no at-spi2-registryd (package at-spi2-core, or KRATE_ATSPI_REGISTRYD)");
        return;
    };
    let dir = std::env::temp_dir().join(format!("krate-speech-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let conf = dir.join("bus.conf");
    let text = format!(
        "<busconfig><type>session</type><listen>unix:path={}/bus</listen><auth>EXTERNAL</auth>\
         <policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/>\
         <allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>",
        dir.display()
    );
    std::fs::write(&conf, text).expect("written");
    let mut procs = Procs(Vec::new(), dir);
    let mut daemon = Command::new("dbus-daemon")
        .arg(format!("--config-file={}", conf.display()))
        .args(["--nofork", "--print-address=1"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("dbus-daemon");
    let address = first_line(&mut daemon);
    procs.0.push(daemon);
    let on_bus = |program: &str| {
        let mut c = Command::new(program);
        c.env("AT_SPI_BUS_ADDRESS", &address);
        c.env("DBUS_SESSION_BUS_ADDRESS", &address);
        c.stdout(Stdio::piped());
        c
    };
    let mut started = on_bus(registry)
        .arg("--use-gnome-session")
        .spawn()
        .expect("a registry");
    assert!(first_line(&mut started).contains("running"));
    procs.0.push(started);

    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let listening = Arc::new(AtomicBool::new(false));
    let events: Arc<Mutex<Vec<String>>> = Arc::default();
    let bus = runtime.block_on(async {
        let status = Status(listening.clone());
        zbus::connection::Builder::address(&*address)?
            .name("org.a11y.Bus")?
            .serve_at("/org/a11y/bus", status)?
            .build()
            .await
    });
    let bus = bus.expect("a connection");
    listen(&runtime, &bus, events.clone());
    let reader = Reader {
        runtime,
        bus,
        events,
    };

    let me = std::env::current_exe().expect("this program");
    let mut app = on_bus(&me.to_string_lossy())
        .arg(APP)
        // The compose table of Xlib and no input method.
        .env("XMODIFIERS", "@im=none")
        .env("LC_ALL", "en_US.UTF-8")
        .stdin(Stdio::piped())
        .spawn()
        .expect("the app");
    let mut orders = app.stdin.take().expect("its input");
    let output = BufReader::new(app.stdout.take().expect("its output"));
    procs.0.push(app);
    let said: Arc<Mutex<Vec<String>>> = Arc::default();
    let lines = said.clone();
    std::thread::spawn(move || {
        for line in output.lines().map_while(Result::ok) {
            lines.lock().expect("lines").push(line);
        }
    });
    let mut order = |what: &str| {
        use std::io::Write;
        writeln!(orders, "{what}").expect("told");
    };
    let says = |what: &str| {
        let found = |lines: &Vec<String>| lines.iter().any(|l| l.contains(what));
        reader.waits(what, || found(&said.lock().expect("lines")).then_some(()));
    };
    order("open");
    says("Navigated");
    std::thread::sleep(Duration::from_millis(500));
    assert!(reader.app().is_none(), "nobody listens yet");

    // A screen reader starts while the window is open.
    let enable = |on: bool| {
        listening.store(on, Ordering::SeqCst);
        reader.runtime.block_on(async {
            let server = reader.bus.object_server();
            let status = server
                .interface::<_, Status>("/org/a11y/bus")
                .await
                .expect("status");
            let status_ref = status.get().await;
            let emitter = status.signal_emitter();
            status_ref.is_enabled_changed(emitter).await.expect("told");
        });
    };
    enable(true);
    plays(&reader, &mut order, &says);

    // And ends again.
    enable(false);
    order("quit");
    println!("ok: a page, a menu and a dialog on the bus of AT-SPI");
}

fn listen(
    runtime: &tokio::runtime::Runtime,
    bus: &zbus::Connection,
    events: Arc<Mutex<Vec<String>>>,
) {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .path_namespace("/org/a11y/atspi/accessible")
        .expect("a rule")
        .build();
    let stream = runtime.block_on(zbus::MessageStream::for_match_rule(rule, bus, Some(4096)));
    let mut stream = stream.expect("the events");
    runtime.spawn(async move {
        use std::future::poll_fn;
        use std::pin::Pin;
        loop {
            let next = poll_fn(|cx| {
                zbus::export::futures_core::Stream::poll_next(Pin::new(&mut stream), cx)
            });
            let Some(Ok(message)) = next.await else {
                return;
            };
            let header = message.header();
            let (Some(member), Some(path)) = (header.member(), header.path()) else {
                continue;
            };
            let body = message.body();
            use zbus::zvariant::Value;
            type Event<'a> = (&'a str, i32, i32, Value<'a>, HashMap<&'a str, Value<'a>>);
            if let Ok((detail, a, b, data, _)) = body.deserialize::<Event<'_>>() {
                let line = format!("{member}:{detail} {a} {b} {data:?} {path}");
                events.lock().expect("events").push(line);
            }
        }
    });
}

const DEAD_ACUTE: u32 = 0xfe51;

/// The keyboard of the user.
struct Keys(x11rb::rust_connection::RustConnection);

impl Keys {
    fn new() -> Self {
        Self(x11rb::connect(None).expect("a display").0)
    }

    /// Presses the key of a symbol. One that no key has gets one.
    fn press(&self, symbol: u32) {
        use x11rb::protocol::xproto::{ConnectionExt as _, KEY_PRESS_EVENT, KEY_RELEASE_EVENT};
        use x11rb::protocol::xtest::ConnectionExt as _;
        use x11rb::wrapper::ConnectionExt as _;
        let conn = &self.0;
        let setup = x11rb::connection::Connection::setup(conn);
        let (low, high) = (setup.min_keycode, setup.max_keycode);
        let map = conn
            .get_keyboard_mapping(low, high - low + 1)
            .expect("asked");
        let map = map.reply().expect("the keys");
        let each = usize::from(map.keysyms_per_keycode);
        let find = |wanted: &dyn Fn(&[u32]) -> bool| {
            let at = map.keysyms.chunks(each).position(wanted);
            at.map(|at| low + at as u8)
        };
        let code = find(&|key| key[0] == symbol).unwrap_or_else(|| {
            let free = find(&|key| key.iter().all(|s| *s == 0)).expect("a free key");
            let new = vec![symbol; each];
            conn.change_keyboard_mapping(1, free, map.keysyms_per_keycode, &new)
                .expect("changed");
            conn.sync().expect("done");
            std::thread::sleep(Duration::from_millis(300));
            free
        });
        for kind in [KEY_PRESS_EVENT, KEY_RELEASE_EVENT] {
            conn.xtest_fake_input(kind, code, 0, x11rb::NONE, 0, 0, 0)
                .expect("sent");
        }
        conn.sync().expect("done");
    }
}

fn plays(r: &Reader, order: &mut dyn FnMut(&str), says: &dyn Fn(&str)) {
    // What is there.
    r.sees("frame", "Spoken window");
    r.sees("document web", "Spoken");
    let level = |name: &str| r.attributes(&r.sees("heading", name)).remove("level");
    assert_eq!(level("Hello").as_deref(), Some("1"));
    assert_eq!(level("Deep").as_deref(), Some("3"));
    let nav = r.sees("landmark", "Site");
    assert_eq!(
        r.attributes(&nav).get("xml-roles").map(String::as_str),
        Some("navigation")
    );
    let here = r.sees("link", "Two");
    assert_eq!(
        r.attributes(&here).get("current").map(String::as_str),
        Some("page")
    );
    let save = r.sees("button", "Save");
    assert_eq!(
        r.property::<String>(&save, ACC, "Description").as_deref(),
        Some("Keeps it")
    );
    let relations: Vec<(u32, Vec<(String, OwnedObjectPath)>)> = r
        .call(&save, ACC, "GetRelationSet", &())
        .unwrap_or_default();
    assert!(!relations.is_empty(), "described by");
    let opens = r.sees("button", "Opens");
    assert!(r.state(&opens, EXPANDABLE) && r.state(&opens, HAS_POPUP));
    r.sees("list item", "");
    r.sees("menu item", "File");

    // Where it is on the screen: inside of the window.
    let extents = |at: &Place| -> (i32, i32, i32, i32) {
        r.call(at, "org.a11y.atspi.Component", "GetExtents", &0u32)
            .expect("a place")
    };
    let (fx, fy, fw, fh) = extents(&r.sees("frame", "Spoken window"));
    let (x, y, w, h) = extents(&save);
    assert!(w > 20 && h > 10 && x >= fx && y > fy && x + w <= fx + fw && y + h <= fy + fh);

    // Text by character, word and line.
    let words = "The quick brown fox jumps over it";
    let p = r.waits("the text", || {
        let mut stack = vec![r.app()?];
        while let Some(at) = stack.pop() {
            if r.text(&at) == words {
                return Some(at);
            }
            stack.extend(r.children(&at));
        }
        None
    });
    assert_eq!(r.piece(&p, 5, 0).0, "u");
    assert_eq!(r.piece(&p, 5, 1), ("quick ".into(), 4, 10));
    let line = r.piece(&p, 5, 3);
    assert!(line.1 == 0 && words.starts_with(&line.0) && line.0.len() < words.len());
    let next = r.piece(&p, line.2, 3);
    assert_eq!(next.1, line.2);
    let glyph: (i32, i32, i32, i32) = r
        .call(&p, TEXT, "GetCharacterExtents", &(5i32, 0u32))
        .expect("a place");
    assert!(glyph.2 > 0 && glyph.0 > x - 600);

    // A press reaches the page, which says so in a live region.
    r.press(&save);
    r.hears("Announcement: 1 0");
    r.sees("status bar", "");

    // A field: focus, caret, selection, new text.
    let field = r.sees("entry", "Name");
    let component = "org.a11y.atspi.Component";
    let _: Option<bool> = r.call(&field, component, "GrabFocus", &());
    r.waits("the focus", || r.state(&field, FOCUSED).then_some(()));
    let _: Option<bool> = r.call(&field, TEXT, "SetCaretOffset", &3i32);
    r.hears("TextCaretMoved: 3 0");
    assert_eq!(r.property::<i32>(&field, TEXT, "CaretOffset"), Some(3));
    let _: Option<bool> = r.call(&field, TEXT, "SetSelection", &(0i32, 4i32, 7i32));
    r.waits("the selection", || {
        let at: (i32, i32) = r.call(&field, TEXT, "GetSelection", &0i32)?;
        (at == (4, 7)).then_some(())
    });
    let edit = "org.a11y.atspi.EditableText";
    let _: Option<bool> = r.call(&field, edit, "SetTextContents", &"new");
    r.hears("TextChanged:insert");
    assert_eq!(r.text(&field), "new");
    r.sees("document web", "typed new");

    // A box, a slider, and something far down.
    let agree = r.sees("check box", "Agree");
    r.press(&agree);
    r.waits("the check", || r.state(&agree, CHECKED).then_some(()));
    r.sees("document web", "checked true");
    let loud = r.sees("slider", "Loud");
    let value = "org.a11y.atspi.Value";
    assert_eq!(r.property::<f64>(&loud, value, "CurrentValue"), Some(30.0));
    let far = r.sees("button", "Far");
    assert!(extents(&far).1 > fy + fh);
    let _: Option<bool> = r.call(&far, component, "ScrollTo", &6u32);
    r.waits("the scroll", || (extents(&far).1 < fy + fh).then_some(()));

    // The menu bar, a menu and its items.
    r.press(&r.sees("menu item", "File"));
    let wrap = r.sees("check menu item", "Wrap");
    assert!(r.state(&wrap, CHECKED));
    r.waits("the first item", || {
        r.state(&r.find("menu item", "Open")?, FOCUSED)
            .then_some(())
    });
    r.press(&r.sees("menu item", "Open"));
    says("id: \"open\"");
    r.waits("the menu to go", || {
        r.find("menu item", "Open").is_none().then_some(())
    });

    // A dialog of the app.
    order("ask");
    r.sees("alert", "Question");
    r.waits("the button", || {
        r.state(&r.find("button", "No")?, FOCUSED).then_some(())
    });
    r.press(&r.sees("button", "Yes"));
    says("pressed Some(1)");
    r.waits("the dialog to go", || {
        r.find("alert", "Question").is_none().then_some(())
    });

    // An accent is shown while it waits for its letter.
    let _: Option<bool> = r.call(&field, component, "GrabFocus", &());
    r.waits("the focus", || r.state(&field, FOCUSED).then_some(()));
    let _: Option<bool> = r.call(&field, edit, "SetTextContents", &"caf");
    r.waits("the text", || (r.text(&field) == "caf").then_some(()));
    let keys = Keys::new();
    // The second one as well as the first.
    for (letter, before, after) in [
        ('e', "caf", "caf\u{e9}"),
        ('a', "caf\u{e9}", "caf\u{e9}\u{e1}"),
    ] {
        keys.press(DEAD_ACUTE);
        r.waits("the accent", || {
            (r.text(&field) == format!("{before}\u{b4}")).then_some(())
        });
        keys.press(u32::from(letter));
        r.waits("the letter", || (r.text(&field) == after).then_some(()));
    }

    // Another page.
    r.press(&r.sees("link", "Two"));
    r.sees("heading", "Two");
}
