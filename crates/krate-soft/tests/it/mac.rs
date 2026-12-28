//! The windows on macOS, with events the system gets as from a hand.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use krate_doc::{Button, Doc, KeyPress, MOD_META};
use krate_native_platform::clipboard::{Entry, HTML, TEXT};
use krate_native_platform::dialog::{MessageDialog, Pressed};
use krate_native_platform::layout::Rect;
use krate_native_platform::menu::MenuItem;
use krate_native_platform::{
    Event, Handler, Options, Request, Response, ResponseFuture, WindowCommand, WindowRef,
};
use krate_native_renderer::window::*;
use krate_soft::Cpu;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, msg_send};
use objc2_app_kit::{NSApplication, NSScreen, NSView, NSWindow, NSWorkspace};
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, CGScrollEventUnit,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSPoint, NSString, ns_string};
use objc2_io_surface::{IOSurfaceLockOptions, IOSurfaceRef};

const WINDOW: WindowRef = WindowRef(7);
const OTHER: WindowRef = WindowRef(8);
const PATIENCE: Duration = Duration::from_secs(20);

fn hosted_intel() -> bool {
    cfg!(target_arch = "x86_64")
        && std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
        && std::env::var("KRATE_HOSTED_INTEL_MAC").as_deref() == Ok("true")
}

struct Nobody;

impl Handler for Nobody {
    fn handle(self: Arc<Self>, _: Request) -> ResponseFuture {
        Box::pin(async { Response::new(http::StatusCode::NOT_FOUND) })
    }
}

#[derive(Debug, PartialEq)]
enum Heard {
    Window(WindowRef, WindowEvent),
    /// A key the page is asked about before the menus.
    First(KeyPress),
    System(Event),
    Picked(usize),
    Pressed(Pressed),
}

type Job = Box<dyn FnOnce(&Recorder) + Send>;

/// The app: it writes down what it hears and draws one page.
struct Recorder {
    kit: Rc<dyn Toolkit>,
    window: RefCell<Option<Rc<dyn OsWindow>>>,
    other: RefCell<Option<Rc<dyn OsWindow>>>,
    page: Rc<krate_doc::tiles::Frame>,
    heard: Sender<Heard>,
    jobs: Receiver<Job>,
    drawn: Cell<u32>,
    observers: RefCell<Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>>,
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let center = NSNotificationCenter::defaultCenter();
        for token in self.observers.get_mut().drain(..) {
            // SAFETY: each token came from this center on this thread.
            unsafe { center.removeObserver((*token).as_ref()) };
        }
    }
}

impl Recorder {
    fn observe(&self, name: &NSString, event: &'static str, send: Sender<&'static str>) {
        let window = native(&self.window().state().title).expect("the open window");
        let center = NSNotificationCenter::defaultCenter();
        let block = block2::RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| {
            println!("  AppKit: {event}");
            let _ = send.send(event);
        });
        // SAFETY: observe just this NSWindow on its posting thread.
        // The block only holds a sender and a static string.
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(name),
                Some(&window),
                None,
                &block,
            )
        };
        self.observers.borrow_mut().push(token);
    }

    fn window(&self) -> Rc<dyn OsWindow> {
        self.window.borrow().clone().expect("a window")
    }
}

impl App for Recorder {
    fn turn(&self) -> Option<Instant> {
        while let Ok(job) = self.jobs.try_recv() {
            job(self);
        }
        None
    }

    fn window(&self, id: WindowRef, event: WindowEvent) {
        if event == WindowEvent::Paint {
            let window = if id == WINDOW {
                &self.window
            } else {
                &self.other
            };
            let window = window.borrow().clone();
            let Some(window) = window else { return };
            let (width, height) = window.size();
            window.present(&Scene {
                clear: false,
                empty: 0x00ff_0000,
                parts: vec![Part {
                    key: 1,
                    area: Rect::new(0, 0, width.cast_signed() / 2, height.cast_signed()),
                    frame: self.page.clone(),
                }],
            });
            self.drawn.set(self.drawn.get() + 1);
            return;
        }
        let _ = self.heard.send(Heard::Window(id, event));
    }

    fn surface(&self, _: u64, _: SurfaceEvent) {}

    fn displays_changed(&self) {}

    fn system(&self, event: Event) {
        let _ = self.heard.send(Heard::System(event));
    }

    fn key_first(&self, _: WindowRef, key: &KeyPress) -> bool {
        let _ = self.heard.send(Heard::First(key.clone()));
        false
    }
}

/// Green, with a blue square in the corner that tells whether it is upside down.
fn page(scale: f32) -> krate_doc::tiles::Frame {
    let mut options = krate_doc::Options::new("", "a.html");
    options.viewport = (1000, 1000);
    options.scale = scale;
    let html = "<!doctype html><body style='margin:0;background:#00ff00'>
        <div style='width:40px;height:40px;background:#0000ff'></div>";
    let mut doc = Doc::load(html, &options);
    doc.resolve();
    doc.record()
}

fn main_scale() -> f32 {
    let mtm = MainThreadMarker::new().expect("the main thread");
    NSScreen::mainScreen(mtm).map_or(1.0, |s| s.backingScaleFactor() as f32)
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
    let ends = Cpu.start(&options).expect("the window server");
    let kit = ends.toolkit();
    let (heard, hears) = channel();
    let (ask, jobs) = channel();
    let wake = kit.waker();
    let app = Rc::new(Recorder {
        kit,
        window: RefCell::default(),
        other: RefCell::default(),
        page: Rc::new(page(main_scale())),
        heard: heard.clone(),
        jobs,
        drawn: Cell::new(0),
        observers: RefCell::default(),
    });
    // Like the platform dialog suite, budget separately for the first icon.
    // On hosted Intel Macs this can take over 15 minutes. Keep the loop free meanwhile.
    let (ready, icon) = channel();
    std::thread::spawn(move || {
        if icon.recv_timeout(Duration::from_secs(1500)).is_err() {
            println!("the system icon service did not answer");
            std::process::exit(3);
        }
        std::thread::sleep(Duration::from_secs(240));
        println!("the test hangs");
        std::process::exit(3);
    });
    let user = std::thread::spawn(move || {
        let user = User {
            ask,
            hears,
            heard,
            wake,
        };
        // The loop ends however the test does.
        let ends = Ends(&user);
        let begun = Instant::now();
        println!("--- waiting for the first alert icon");
        let icon = NSWorkspace::sharedWorkspace().iconForFile(ns_string!("/Applications"));
        println!(
            "  an icon of {} after {} ms",
            icon.size().width,
            begun.elapsed().as_millis()
        );
        ready.send(()).expect("the watchdog");
        user.plays();
        drop(ends);
    });
    ends.run(app).expect("the loop ran");
    if user.join().is_err() {
        std::process::exit(1);
    }
    println!("ok: windows, pictures, input, menus, messages and accessibility on macOS");
}

struct Ends<'a>(&'a User);

impl Drop for Ends<'_> {
    fn drop(&mut self) {
        let _ = self.0.ask.send(Box::new(|app| {
            app.window.take();
            app.other.take();
            app.kit.quit();
        }));
        (self.0.wake)();
    }
}

struct User {
    ask: Sender<Job>,
    hears: Receiver<Heard>,
    heard: Sender<Heard>,
    wake: Waker,
}

fn post_key(code: u16, down: bool, flags: CGEventFlags) {
    let event = CGEvent::new_keyboard_event(None, code, down);
    CGEvent::set_flags(event.as_deref(), flags);
    CGEvent::post(CGEventTapLocation::HIDEventTap, event.as_deref());
}

fn post_mouse(kind: CGEventType, button: CGMouseButton, (x, y): (f64, f64), flags: CGEventFlags) {
    let event = CGEvent::new_mouse_event(None, kind, CGPoint::new(x, y), button);
    CGEvent::set_flags(event.as_deref(), flags);
    CGEvent::post(CGEventTapLocation::HIDEventTap, event.as_deref());
}

fn rests(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn native(title: &str) -> Option<Retained<NSWindow>> {
    let mtm = MainThreadMarker::new().expect("the main thread");
    let windows = NSApplication::sharedApplication(mtm).windows();
    windows.iter().find(|w| w.title().to_string() == title)
}

fn content(title: &str) -> Retained<NSView> {
    let window = native(title).expect("the window");
    window.contentView().expect("its view")
}

/// The size of the picture a window shows, and its pixels at some places.
fn picture(title: &str, at: &[(usize, usize)]) -> Option<((usize, usize), Vec<u32>)> {
    let around = content(title).layer().expect("a layer");
    // SAFETY: the sublayers are only read.
    let layer = unsafe { around.sublayers() }?.firstObject()?;
    let contents: Retained<AnyObject> = unsafe { layer.contents() }?;
    // SAFETY: the contents are a surface, which is what the window shows.
    unsafe {
        let surface = &*Retained::as_ptr(&contents).cast::<IOSurfaceRef>();
        surface.lock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
        let start = surface.base_address().as_ptr().cast::<u32>();
        let stride = surface.bytes_per_row() / 4;
        let read = |(x, y): &(usize, usize)| *start.add(y * stride + x);
        let pixels = at.iter().map(read).collect();
        surface.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
        Some(((surface.width(), surface.height()), pixels))
    }
}

impl User {
    fn on_app<T: Send + 'static>(&self, job: impl FnOnce(&Recorder) -> T + Send + 'static) -> T {
        let (tx, rx) = channel();
        let job: Job = Box::new(move |app| drop(tx.send(job(app))));
        self.ask.send(job).expect("the app runs");
        (self.wake)();
        rx.recv_timeout(PATIENCE)
            .inspect_err(|_| {
                // The test driver's backtrace cannot show what stopped AppKit.
                // Sample just this test process before the watchdog takes it down.
                if let Some(dir) = std::env::var_os("KRATE_SHOTS") {
                    let _ = std::process::Command::new("/usr/bin/sample")
                        .arg(std::process::id().to_string())
                        .args(["1", "-file"])
                        .arg(std::path::PathBuf::from(dir).join("app-sample.txt"))
                        .status();
                }
            })
            .expect("the app answers")
    }

    /// Lets the app do what runs a loop of its own, and does not wait for it.
    fn starts(&self, job: impl FnOnce(&Recorder) + Send + 'static) {
        self.ask.send(Box::new(job)).expect("the app runs");
        (self.wake)();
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
        let about = self.on_app(|_| {
            let mtm = MainThreadMarker::new().expect("the main thread");
            let app = NSApplication::sharedApplication(mtm);
            let key = app.keyWindow().map(|w| w.title().to_string());
            format!("active {}, keyboard in {key:?}", app.isActive())
        });
        panic!("the app did not hear {what} ({about}), but {all:?}");
    }

    /// The same of the first window.
    fn tells(&self, what: &str, wanted: impl Fn(&WindowEvent) -> bool) {
        self.hears(
            what,
            |h| matches!(h, Heard::Window(id, e) if *id == WINDOW && wanted(e)),
        );
    }

    fn until(&self, what: &str, done: impl Fn() -> bool) {
        let end = Instant::now() + PATIENCE;
        while !done() {
            assert!(Instant::now() < end, "never: {what}");
            rests(20);
        }
    }

    fn plays(&self) {
        for (name, scene) in [
            ("opens", Self::opens as fn(&Self)),
            ("resizes", Self::resizes),
            ("points", Self::points),
            ("types", Self::types),
            ("composes", Self::composes),
            ("uses menus", Self::uses_menus),
            ("answers a message", Self::answers),
            ("copies", Self::copies),
            ("reads aloud", Self::reads_aloud),
            ("has two windows", Self::has_two),
            ("controls the window", Self::controls),
            ("full screen", Self::full_screen),
        ] {
            println!("--- {name}");
            scene(self);
        }
    }

    fn open(&self, id: WindowRef, title: &'static str) {
        self.on_app(move |app| {
            let spec = WindowSpec {
                title,
                width: 300,
                height: 200,
                resizable: true,
                decorated: true,
                offscreen: false,
                icon: None,
            };
            let window = app.kit.open(id, &spec).expect("a window");
            let slot = if id == WINDOW {
                &app.window
            } else {
                &app.other
            };
            slot.replace(Some(window.clone()));
            window.show();
        });
    }

    fn scale(&self) -> f64 {
        self.on_app(|app| app.window().scale())
    }

    /// A place in the window, on the screen in points from its top.
    fn place(&self, x: f64, y: f64) -> (f64, f64) {
        self.on_app(move |_| {
            let content = content("Soft");
            let window = content.window().expect("a window");
            let at = content.convertPoint_toView(NSPoint::new(x, y), None);
            let at = window.convertPointToScreen(at);
            let screens = NSScreen::screens(window.mtm());
            let height = screens.firstObject().expect("a screen").frame().size.height;
            (at.x, height - at.y)
        })
    }

    fn opens(&self) {
        self.open(WINDOW, "Soft");
        self.tells("the focus", |e| *e == WindowEvent::Focus(true));
        self.until("drawn", || self.on_app(|app| app.drawn.get()) > 0);
        let s = self.scale() as usize;
        let ((width, height), pixels) = self.on_app(move |_| {
            let at = [(5 * s, 5 * s), (5 * s, 100 * s), (290 * s, 190 * s)];
            picture("Soft", &at).expect("a picture")
        });
        assert_eq!((width, height), (300 * s, 200 * s));
        assert_eq!(pixels, [0xff00_00ff, 0xff00_ff00, 0xffff_0000]);
        self.looks_right();
        rests(300);
        let drawn = self.on_app(|app| app.drawn.get());
        rests(400);
        assert_eq!(self.on_app(|app| app.drawn.get()), drawn, "it rests");
        // Asked for all the time, it is drawn as often as the display shows it.
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_secs(1) {
            self.on_app(|app| app.window().redraw());
            rests(2);
        }
        let more = self.on_app(|app| app.drawn.get()) - drawn;
        println!("  {more} pictures in a second");
        assert!((20..=250).contains(&more), "{more}");
    }

    /// What is on the screen, where the machine lets a program take a picture.
    fn looks_right(&self) {
        rests(500);
        let (x, y) = self.place(0.0, 0.0);
        let dir = std::env::var("KRATE_SHOTS").unwrap_or_else(|_| "target/shots".into());
        let _ = std::fs::create_dir_all(&dir);
        let file = format!("{dir}/soft.png");
        let area = format!("-R{x},{y},300,200");
        let taken = std::process::Command::new("/usr/sbin/screencapture")
            .args(["-x", &area, &file])
            .status();
        let image = std::fs::File::open(&file).ok().map(std::io::BufReader::new);
        let Some(mut reader) = image.and_then(|f| png::Decoder::new(f).read_info().ok()) else {
            println!("  no picture of the screen: {taken:?}");
            return;
        };
        let mut data = vec![0; reader.output_buffer_size().expect("a size")];
        let info = reader.next_frame(&mut data).expect("an image");
        let (width, channels) = (info.width as usize, info.color_type.samples());
        let s = width / 300;
        let bytes = channels
            * if info.bit_depth == png::BitDepth::Sixteen {
                2
            } else {
                1
            };
        let strongest = |x: usize, y: usize| {
            let at = y * s * info.line_size + x * s * bytes;
            let step = bytes / channels;
            let px = [data[at], data[at + step], data[at + 2 * step]];
            println!("  the screen has {px:?} at {x},{y}");
            (0..3).max_by_key(|c| px[*c]).expect("three")
        };
        let seen = [strongest(20, 20), strongest(20, 100), strongest(250, 100)];
        assert_eq!(
            seen,
            [2, 1, 0],
            "blue in the corner, green, and red on the right"
        );
    }

    /// The new picture is there when the frame changes, in the same turn.
    fn resizes(&self) {
        // The first change consumes any outstanding redraw from opens(). The
        // second must update the surface with no display tick between them.
        let sizes = [(340, 220), (420, 260)];
        let frames = self.on_app(move |app| {
            let window = app.window();
            sizes.map(|(width, height)| {
                window.command(&WindowCommand::SetSize(width, height));
                let shown = picture("Soft", &[]).expect("a picture").0;
                (window.size(), shown)
            })
        });
        let s = self.scale();
        let pixels = |points: i32| (f64::from(points) * s) as u32;
        for ((width, height), (size, shown)) in sizes.into_iter().zip(frames) {
            assert_eq!(size, (pixels(width), pixels(height)));
            assert_eq!(shown, (size.0 as usize, size.1 as usize));
            self.tells("the size", |e| *e == WindowEvent::Resized);
        }
        let least = self.on_app(|app| {
            app.window().set_min_size(210, 110);
            let size = content("Soft").window().expect("a window").contentMinSize();
            (size.width, size.height)
        });
        assert_eq!(least, (210.0, 110.0));
    }

    fn points(&self) {
        let s = self.scale();
        let none = CGEventFlags::empty();
        let (left, right) = (CGMouseButton::Left, CGMouseButton::Right);
        let at = self.place(40.0, 50.0);
        post_mouse(CGEventType::MouseMoved, left, at, none);
        self.tells("the pointer", |e| {
            matches!(e, WindowEvent::Move { x, y, mods: 0 }
                if (x - 40.0 * s).abs() < 2.0 && (y - 50.0 * s).abs() < 2.0)
        });
        let control = CGEventFlags::MaskControl;
        for (down, up, by, flags, want) in [
            (
                CGEventType::LeftMouseDown,
                CGEventType::LeftMouseUp,
                left,
                none,
                Button::Main,
            ),
            (
                CGEventType::RightMouseDown,
                CGEventType::RightMouseUp,
                right,
                none,
                Button::Secondary,
            ),
            (
                CGEventType::LeftMouseDown,
                CGEventType::LeftMouseUp,
                left,
                control,
                Button::Secondary,
            ),
        ] {
            post_mouse(down, by, at, flags);
            rests(50);
            post_mouse(up, by, at, none);
            self.tells(
                "a press",
                |e| matches!(e, WindowEvent::Down { button, .. } if *button == want),
            );
            self.tells(
                "its end",
                |e| matches!(e, WindowEvent::Up { button, .. } if *button == want),
            );
            // Not a double click.
            rests(600);
        }
        let wheel = CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Line, 1, -3, 0, 0);
        CGEvent::post(CGEventTapLocation::HIDEventTap, wheel.as_deref());
        drop(wheel);
        self.tells(
            "the wheel",
            |e| matches!(e, WindowEvent::Swipe(s, _) if s.dy > 0.0),
        );
    }

    fn key(&self, code: u16, flags: CGEventFlags) {
        post_key(code, true, flags);
        rests(30);
        post_key(code, false, flags);
        rests(80);
    }

    fn types(&self) {
        let none = CGEventFlags::empty();
        let command = CGEventFlags::MaskCommand;
        self.key(40, none);
        self.tells(
            "k",
            |e| matches!(e, WindowEvent::Press(p) if p.key == "k" && p.code == "KeyK"),
        );
        self.key(125, none);
        self.tells("an arrow", |e| {
            matches!(e, WindowEvent::Press(p) if p.key == "ArrowDown"
                && p.commands.as_deref() == Some(&["moveDown:".to_owned()]))
        });
        // The page is asked first, and then nothing is told twice.
        self.key(40, command);
        self.hears(
            "the key for the menus",
            |h| matches!(h, Heard::First(p) if p.key == "k" && p.mods == MOD_META),
        );
        self.key(126, command);
        self.tells("the start of the page", |e| {
            *e == WindowEvent::Commands(vec!["moveToBeginningOfDocument:".into()])
        });
    }

    fn composes(&self) {
        self.on_app(|app| app.window().text_input(Some([20.0, 30.0, 1.0, 18.0])));
        let (none, option) = (CGEventFlags::empty(), CGEventFlags::MaskAlternate);
        self.key(0, none);
        self.tells(
            "a letter",
            |e| matches!(e, WindowEvent::Press(p) if p.key == "a" && p.commands.is_none()),
        );
        self.key(123, option);
        self.tells("a word", |e| {
            matches!(e, WindowEvent::Press(p)
                if p.commands.as_deref() == Some(&["moveWordLeft:".to_owned()]))
        });
        // Option and e is an accent on the American keyboard of the runners.
        self.key(14, option);
        self.tells(
            "an accent",
            |e| matches!(e, WindowEvent::Ime(Ime::Preedit(text, _)) if !text.is_empty()),
        );
        self.key(14, none);
        self.tells("its letter", |e| {
            *e == WindowEvent::Ime(Ime::Commit("\u{e9}".into()))
        });
        self.on_app(|app| app.window().text_input(None));
    }

    fn uses_menus(&self) {
        let menu = |json: &str| -> Vec<MenuItem> { serde_json::from_str(json).expect("a menu") };
        let bar = menu(
            r#"[{"label": "Own", "submenu": [{"id": "go", "label": "Go", "accelerator": "Cmd+Shift+J"}]}]"#,
        );
        self.on_app(move |app| app.kit.menus().expect("menus").set_bar(&bar))
            .expect("a bar");
        self.key(38, CGEventFlags::MaskCommand | CGEventFlags::MaskShift);
        self.hears("the item", |h| {
            matches!(h, Heard::System(Event::Menu { id, window: Some(WINDOW), .. }) if id == "go")
        });
        let items = menu(r#"[{"label": "A"}, {"kind": 3}, {"label": "B"}]"#);
        let heard = self.heard.clone();
        let (closed, returned) = channel();
        self.starts(move |app| {
            let picked = move |n, _| drop(heard.send(Heard::Picked(n)));
            let menus = app.kit.menus().expect("menus");
            menus.popup(&*app.window(), &items, Some((30, 30)), Box::new(picked));
            let _ = closed.send(());
        });
        rests(800);
        // The app goes on while the menu is open.
        let drawn = self.on_app(|app| {
            app.window().redraw();
            app.drawn.get()
        });
        self.until("drawn behind the menu", || {
            self.on_app(|app| app.drawn.get()) > drawn
        });
        for code in [125, 125, 36] {
            self.key(code, CGEventFlags::empty());
        }
        self.hears("the choice", |h| *h == Heard::Picked(1));
        // The choice is sent from inside the tracking loop. Do not start
        // a sheet while that loop can still process the next app turn.
        returned.recv_timeout(PATIENCE).expect("the popup closed");
    }

    /// A message hangs on its window, which goes on.
    fn answers(&self) {
        // With no visible parent AppKit would open a blocking modal alert.
        self.until("a visible sheet parent", || {
            self.on_app(|_| {
                let window = native("Soft").expect("the window");
                window.isVisible() && !window.isMiniaturized() && window.isKeyWindow()
            })
        });
        let heard = self.heard.clone();
        self.on_app(move |app| {
            let dialog = MessageDialog {
                message: "Save?".into(),
                buttons: vec!["No".into(), "Yes".into()],
                default: 1,
                ..MessageDialog::default()
            };
            let answer = Box::new(move |p| drop(heard.send(Heard::Pressed(p))));
            let window = app.window();
            let dialogs = app.kit.dialogs().expect("dialogs");
            println!("  presenting the sheet");
            dialogs.message(Some(&*window), &dialog, answer);
            println!("  returned from the sheet request");
        });
        self.until("a sheet with the keyboard", || {
            self.on_app(|_| {
                content("Soft")
                    .window()
                    .and_then(|w| w.attachedSheet())
                    .is_some_and(|sheet| sheet.isVisible() && sheet.isKeyWindow())
            })
        });
        self.key(36, CGEventFlags::empty());
        self.hears("the answer", |h| *h == Heard::Pressed(Some(1)));
        self.until("the sheet is gone", || {
            self.on_app(|_| {
                content("Soft")
                    .window()
                    .is_some_and(|w| w.attachedSheet().is_none())
            })
        });
    }

    fn copies(&self) {
        let entries = vec![Entry::new(TEXT, "gr\u{fc}n"), Entry::new(HTML, "<b>x</b>")];
        self.on_app(|app| app.kit.write_clipboard(entries))
            .expect("written");
        let read = std::process::Command::new("/usr/bin/pbpaste")
            .env("LANG", "en_US.UTF-8")
            .output()
            .expect("pbpaste");
        assert_eq!(String::from_utf8_lossy(&read.stdout), "gr\u{fc}n");
        let formats = self.on_app(|app| app.kit.clipboard_formats());
        assert_eq!(formats.expect("formats"), [TEXT, HTML]);
    }

    fn reads_aloud(&self) {
        use accesskit::{Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
        // SAFETY: the method gives an array or null.
        let children = |view: &NSView| -> Option<usize> {
            let all: Option<Retained<objc2_foundation::NSArray<AnyObject>>> =
                unsafe { msg_send![view, accessibilityChildren] };
            all.map(|a| a.len())
        };
        self.on_app(move |_| children(&content("Soft")));
        self.tells("that somebody listens", |e| *e == WindowEvent::Access(true));
        let (count, label) = self.on_app(move |app| {
            let mut root = Node::new(Role::Window);
            root.set_children([NodeId(2)]);
            let mut button = Node::new(Role::Button);
            button.set_label("Press me");
            button.set_bounds(accesskit::Rect::new(0.0, 0.0, 40.0, 40.0));
            let update = TreeUpdate {
                nodes: vec![(NodeId(1), root), (NodeId(2), button)],
                tree: Some(TreeInfo::new(NodeId(1))),
                tree_id: TreeId::ROOT,
                focus: NodeId(2),
            };
            app.window().access(Access {
                update,
                focused: true,
            });
            let view = content("Soft");
            // SAFETY: the element with the focus has a label.
            let label: Option<Retained<objc2_foundation::NSString>> = unsafe {
                let focus: Option<Retained<AnyObject>> =
                    msg_send![&*view, accessibilityFocusedUIElement];
                focus.and_then(|f| {
                    let title: Option<Retained<_>> = msg_send![&*f, accessibilityTitle];
                    title.or_else(|| msg_send![&*f, accessibilityLabel])
                })
            };
            (children(&view), label.map(|l| l.to_string()))
        });
        assert_eq!((count, label.as_deref()), (Some(1), Some("Press me")));
    }

    fn has_two(&self) {
        self.open(OTHER, "Other");
        // Waiting for one notification first could discard the other.
        let (mut lost, mut gained) = (false, false);
        self.hears("the focus moving to the other window", |h| {
            lost |= matches!(h, Heard::Window(WINDOW, WindowEvent::Focus(false)));
            gained |= matches!(h, Heard::Window(OTHER, WindowEvent::Focus(true)));
            lost && gained
        });
        self.on_app(|app| drop(app.other.take()));
        self.until("the other one is gone", || {
            self.on_app(|_| native("Other").is_none())
        });
        self.tells("the focus again", |e| *e == WindowEvent::Focus(true));
    }

    fn controls(&self) {
        let tell = |command: WindowCommand| {
            self.on_app(move |app| app.window().command(&command));
        };
        let state = || self.on_app(|app| app.window().state());
        tell(WindowCommand::SetPosition(120, 90));
        self.until("moved", || (state().x, state().y) == (120, 90));
        let displays = self.on_app(|app| app.kit.displays()).expect("displays");
        assert!(displays[0].primary && displays[0].width > 0, "{displays:?}");
        tell(WindowCommand::Maximize);
        self.until("maximized", || state().maximized);
        tell(WindowCommand::Restore);
        self.until("restored", || !state().maximized && state().width == 420);
        // Check redraw after orderOut separately. Ordering the window back
        // in does not make it key, so refocus before asking the Dock to act.
        tell(WindowCommand::Hide);
        self.until("hidden", || !state().visible);
        self.hidden_redraw();
        tell(WindowCommand::Show);
        self.until("shown", || state().visible);
        tell(WindowCommand::Focus);
        self.until("active before minimizing", || {
            self.on_app(|app| {
                let mtm = MainThreadMarker::new().expect("the main thread");
                NSApplication::sharedApplication(mtm).isActive() && app.window().state().focused
            })
        });

        let minimized = self.on_app(|app| {
            let (send, events) = channel();
            app.observe(
                ns_string!("NSWindowWillMiniaturizeNotification"),
                "will minimize",
                send.clone(),
            );
            app.observe(
                ns_string!("NSWindowDidMiniaturizeNotification"),
                "did minimize",
                send,
            );
            app.window().command(&WindowCommand::Minimize);
            events
        });
        assert_eq!(minimized.recv_timeout(PATIENCE), Ok("will minimize"));
        self.until("minimized", || state().minimized);
        // Even if the Dock never finishes the animation, require both
        // visibility events, a redraw while minimized and an actual restore.
        let visibility = |expected: bool| {
            self.tells("a change in visibility", |event| {
                let WindowEvent::Visible(visible) = event else {
                    return false;
                };
                assert_eq!(*visible, expected);
                true
            });
            println!("  renderer visible: {expected}");
        };
        visibility(false);
        let done = minimized.recv_timeout(Duration::from_secs(40));
        if done == Err(RecvTimeoutError::Timeout) && hosted_intel() && state().minimized {
            println!("incomplete: hosted Intel Dock did not finish minimizing after 40s");
        } else {
            assert_eq!(done, Ok("did minimize"));
        }
        self.hidden_redraw();
        assert!(state().minimized);
        tell(WindowCommand::Restore);
        self.until("back", || state().visible && !state().minimized);
        visibility(true);
        tell(WindowCommand::SetTitle("Weich \u{fc}".into()));
        self.until("renamed", || state().title == "Weich \u{fc}");
        // The key for closing is that of the menu every app has.
        tell(WindowCommand::Focus);
        self.until("focused after restore", || state().focused);
        rests(300);
        self.key(13, CGEventFlags::MaskCommand);
        self.tells("that it is to be closed", |e| {
            *e == WindowEvent::CloseRequested
        });
    }

    fn hidden_redraw(&self) {
        // Its page may wait for a frame.
        let drawn = self.on_app(|app| {
            app.window().redraw();
            app.drawn.get()
        });
        self.until("drawn while nobody looks", || {
            self.on_app(|app| app.drawn.get()) > drawn
        });
    }

    // CloseRequested leaves the window open. Test full screen last because a
    // window in the middle of entering a Space cannot accept other commands.
    fn full_screen(&self) {
        let (send, events) = channel();
        self.on_app(move |app| {
            for (name, event) in [
                (
                    ns_string!("NSWindowWillEnterFullScreenNotification"),
                    "will enter",
                ),
                (
                    ns_string!("NSWindowDidEnterFullScreenNotification"),
                    "did enter",
                ),
                (
                    ns_string!("NSWindowDidExitFullScreenNotification"),
                    "did exit",
                ),
            ] {
                app.observe(name, event, send.clone());
            }
            app.window().command(&WindowCommand::SetFullscreen(true));
        });
        let full = || self.on_app(|app| app.window().state().fullscreen);
        assert_eq!(events.recv_timeout(PATIENCE), Ok("will enter"));
        self.until("full", full);
        // The style bit changes before AppKit finishes moving the window.
        // As in the platform suite, allow 40 seconds for the transition.
        let entered = events.recv_timeout(Duration::from_secs(40));
        if entered == Err(RecvTimeoutError::Timeout) && hosted_intel() && full() {
            println!(
                "skipped: full screen exit, hosted Intel Mac did not finish entering after 40s"
            );
            return;
        }
        assert_eq!(entered, Ok("did enter"));
        assert!(full());
        self.on_app(|app| app.window().command(&WindowCommand::SetFullscreen(false)));
        assert_eq!(events.recv_timeout(PATIENCE), Ok("did exit"));
        self.until("not full", || !full());
    }
}
