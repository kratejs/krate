//! A window system on paper.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::{Rc, Weak};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::StatusCode;
use krate_doc::tiles::{TileCache, compose};
use krate_doc::{Button, CursorIcon, Image};
use krate_native_platform::backend::Backend;
use krate_native_platform::chrome::{Edge, Feature};
use krate_native_platform::clipboard::Entry;
use krate_native_platform::dialog::{Answer, Chosen, FileDialog, MessageDialog, Pressed};
use krate_native_platform::layout::Rect;
use krate_native_platform::menu::{ListEntry, MenuItem};
use krate_native_platform::screen::Display;
use krate_native_platform::{
    AppHandle, Desktop, Event, Handler, Options, Queried, Request, Response, ResponseFuture,
    Result, ViewRef, WindowCommand, WindowOptions, WindowRef, WindowState, probe,
};
use krate_native_renderer::Renderer;
use krate_native_renderer::window::*;

type Log = Arc<Mutex<Vec<String>>>;
type Test = Box<dyn FnOnce(&Stage) + Send>;

/// Longer than anything here takes on a busy machine.
const PATIENCE: Duration = Duration::from_secs(20);

pub struct Pages(pub HashMap<&'static str, String>, pub Log);

impl Handler for Pages {
    fn handle(self: Arc<Self>, r: Request) -> ResponseFuture {
        Box::pin(async move {
            let view = r.view.map_or(0, |v| v.0);
            let path = r.path().to_owned();
            let body = String::from_utf8_lossy(&r.body).into_owned();
            let line = format!("{} {path} v{view} {body}", r.method);
            self.1.lock().expect("log").push(line.trim_end().into());
            match &*path {
                "/echo" => Response::full(StatusCode::OK, "text/plain", body),
                "/moved" => Response::new(StatusCode::FOUND).header(
                    http::header::LOCATION,
                    http::HeaderValue::from_static("/two"),
                ),
                "/page.md" => Response::full(StatusCode::OK, "text/markdown", "# Copied page"),
                // Comes well after whatever asked for it.
                "/late.md" => {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    Response::full(StatusCode::OK, "text/markdown", "# Late")
                }
                // A stream that never ends by itself.
                "/ticks" => {
                    let (tx, rx) = tokio::sync::mpsc::channel(1);
                    let log = self.1.clone();
                    tokio::spawn(async move {
                        while tx.send(Bytes::from_static(b"tick;")).await.is_ok() {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                        log.lock().expect("log").push("ticks ended".into());
                    });
                    let mut r = Response::new(StatusCode::OK);
                    r.body = krate_native_platform::Body::Stream(rx);
                    r
                }
                path => match self.0.get(path) {
                    Some(text) => {
                        let kind = if path.ends_with(".css") {
                            "text/css"
                        } else if path.ends_with(".js") {
                            "text/javascript"
                        } else {
                            "text/html"
                        };
                        Response::full(StatusCode::OK, kind, text.clone())
                    }
                    None => Response::text(StatusCode::NOT_FOUND, "<h1>missing</h1>"),
                },
            }
        })
    }
}

pub struct PaperWindow {
    pub id: WindowRef,
    pub size: Cell<(u32, u32)>,
    redraw: Cell<bool>,
    pub cursor: Cell<CursorIcon>,
    pub picture: RefCell<Vec<u8>>,
    /// How often another picture came.
    pub pictures: Cell<usize>,
    /// How often it was told that it is at rest.
    pub rests: Cell<usize>,
    last: RefCell<Vec<Rc<krate_doc::tiles::Frame>>>,
    pub log: RefCell<Vec<String>>,
    /// Where the text field that has the focus has its caret.
    pub caret: Cell<Option<[f64; 4]>>,
    /// The text about it.
    pub around: RefCell<Option<krate_doc::Around>>,
    /// The smallest content the user can give it.
    pub least: Cell<(i32, i32)>,
    /// What a screen reader would see.
    pub tree: RefCell<Option<accesskit_consumer::Tree>>,
    pub updates: Cell<usize>,
    /// Optional copy of each update for replay through a platform adapter.
    pub access_log: RefCell<Option<Vec<Access>>>,
    /// What had the focus after each of them.
    pub focuses: RefCell<Vec<String>>,
}

impl OsWindow for PaperWindow {
    fn handle(&self) -> u64 {
        self.id.0
    }
    fn size(&self) -> (u32, u32) {
        self.size.get()
    }
    fn scale(&self) -> f64 {
        1.0
    }
    fn show(&self) {
        self.log.borrow_mut().push("show".into());
    }
    fn command(&self, command: &WindowCommand) {
        self.log.borrow_mut().push(format!("{command:?}"));
    }
    fn set_decorated(&self, on: bool) {
        self.log.borrow_mut().push(format!("decorated {on}"));
    }
    fn state(&self) -> WindowState {
        WindowState::default()
    }
    fn outer(&self) -> Rect {
        Rect::new(100, 100, 400, 300)
    }
    /// The content of every window is at this place on the screen.
    fn origin(&self) -> Option<(i32, i32)> {
        Some((100, 100))
    }
    fn set_cursor(&self, icon: CursorIcon) {
        self.cursor.set(icon);
    }
    fn text_around(&self, around: Option<&krate_doc::Around>) {
        self.around.replace(around.cloned());
    }
    fn text_input(&self, caret: Option<[f64; 4]>) {
        let line = if caret.is_some() {
            "text input"
        } else {
            "no text input"
        };
        self.log.borrow_mut().push(line.into());
        self.caret.set(caret);
    }
    fn access(&self, access: Access) {
        if let Some(log) = self.access_log.borrow_mut().as_mut() {
            log.push(access.clone());
        }
        self.updates.set(self.updates.get() + 1);
        let mut tree = self.tree.borrow_mut();
        match &mut *tree {
            None => {
                *tree = Some(accesskit_consumer::Tree::new(access.update, access.focused));
            }
            Some(tree) => {
                tree.update_and_process_changes(access.update, &mut Nobody);
                tree.update_host_focus_state_and_process_changes(access.focused, &mut Nobody);
            }
        }
        if let Some(focus) = tree.as_ref().and_then(|t| t.state().focus()) {
            let name = focus.label().unwrap_or_default();
            self.focuses
                .borrow_mut()
                .push(format!("{:?} {name}", focus.role()));
        }
    }
    fn rest(&self) {
        self.rests.set(self.rests.get() + 1);
    }

    fn redraw(&self) {
        self.redraw.set(true);
    }
    fn present(&self, scene: &Scene) {
        let frames: Vec<_> = scene.parts.iter().map(|p| p.frame.clone()).collect();
        let last = self.last.replace(frames.clone());
        let same = last.iter().zip(&frames).all(|(a, b)| Rc::ptr_eq(a, b));
        if !same || last.len() != frames.len() {
            self.pictures.set(self.pictures.get() + 1);
        }
        let (width, height) = self.size.get();
        let mut out = vec![0u8; (width * height * 4) as usize];
        let empty = scene.empty.to_be_bytes();
        for px in out.as_chunks_mut::<4>().0 {
            *px = [empty[1], empty[2], empty[3], 255];
        }
        for part in &scene.parts {
            let a = part.area;
            let (w, h) = (a.width as usize, a.height as usize);
            let tiles = TileCache::new().page(&part.frame);
            let part = compose(&tiles, w as u32, h as u32);
            for (row, line) in part.chunks(w * 4).enumerate() {
                let at = ((a.y as usize + row) * width as usize + a.x as usize) * 4;
                out[at..at + line.len()].copy_from_slice(line);
            }
        }
        self.picture.replace(out);
    }
    fn set_min_size(&self, width: i32, height: i32) {
        self.least.set((width, height));
    }
    fn move_by(&self, dx: i32, dy: i32) -> bool {
        if (dx, dy) != (0, 0) {
            self.log.borrow_mut().push(format!("move {dx} {dy}"));
        }
        true
    }
    fn drag(&self, edge: Option<Edge>) -> Result<()> {
        self.log.borrow_mut().push(format!("drag {edge:?}"));
        Ok(())
    }
}

/// AccessKit checks a tree itself: what is wrong in an update panics.
struct Nobody;

impl accesskit_consumer::TreeChangeHandler for Nobody {
    fn node_added(&mut self, _: &accesskit_consumer::NodeRef) {}
    fn node_updated(&mut self, _: &accesskit_consumer::NodeRef, _: &accesskit_consumer::NodeRef) {}
    fn focus_moved(
        &mut self,
        _: Option<&accesskit_consumer::NodeRef>,
        _: Option<&accesskit_consumer::NodeRef>,
    ) {
    }
    fn node_removed(&mut self, _: &accesskit_consumer::NodeRef) {}
}

pub struct PaperSurface {
    id: u64,
    pub kind: SurfaceKind,
    pub at: Rect,
}

impl Surface for PaperSurface {
    fn id(&self) -> u64 {
        self.id
    }
    fn put(&self, image: &Image) {
        assert_eq!(image.width.cast_signed(), self.at.width);
    }
    fn origin(&self) -> Option<(i32, i32)> {
        Some((self.at.x, self.at.y))
    }
    fn grab(&self) -> bool {
        true
    }
    fn ungrab(&self) {}
    fn focus(&self) {}
}

#[derive(Default)]
pub struct Kit {
    windows: RefCell<Vec<Weak<PaperWindow>>>,
    surfaces: RefCell<Vec<Weak<PaperSurface>>>,
    next: Cell<u64>,
    clipboard: RefCell<Vec<Entry>>,
    /// What the user does once a dialog holds the page up.
    pub replies: RefCell<VecDeque<SurfaceEvent>>,
    /// Draws nothing, as a window that nobody can see.
    pub still: Cell<bool>,
    /// Shows menus and messages itself, as macOS does.
    pub system: Cell<bool>,
    /// Shows messages of the app itself but not those of a page, as Windows does.
    pub messages: Cell<bool>,
    /// What it showed.
    pub said: RefCell<Vec<String>>,
    /// Waits for the choice in the menu that is open.
    pub picked: RefCell<Option<Picked>>,
    /// What the user answers to a message.
    pub presses: RefCell<VecDeque<(Pressed, String)>>,
    /// What the user chooses in the next file dialog.
    pub chosen: RefCell<Vec<std::path::PathBuf>>,
    ended: Cell<bool>,
}

impl Toolkit for Kit {
    fn waker(&self) -> Waker {
        // The stage looks all the time.
        Arc::new(|| ())
    }
    fn open(&self, id: WindowRef, spec: &WindowSpec<'_>) -> Result<Rc<dyn OsWindow>> {
        let window = Rc::new(PaperWindow {
            id,
            size: Cell::new((spec.width as u32, spec.height as u32)),
            redraw: Cell::new(true),
            cursor: Cell::new(CursorIcon::Default),
            picture: RefCell::default(),
            pictures: Cell::default(),
            rests: Cell::default(),
            last: RefCell::default(),
            around: RefCell::default(),
            log: RefCell::default(),
            caret: Cell::default(),
            least: Cell::default(),
            tree: RefCell::default(),
            updates: Cell::default(),
            access_log: RefCell::default(),
            focuses: RefCell::default(),
        });
        self.windows.borrow_mut().push(Rc::downgrade(&window));
        Ok(window)
    }
    fn surface(
        &self,
        kind: SurfaceKind,
        _: Option<&dyn OsWindow>,
        at: Rect,
        _: &str,
    ) -> Option<Rc<dyn Surface>> {
        self.next.set(self.next.get() + 1);
        let id = self.next.get();
        let surface = Rc::new(PaperSurface { id, kind, at });
        self.surfaces.borrow_mut().push(Rc::downgrade(&surface));
        Some(surface)
    }
    fn wait(&self, app: &dyn App, _: Duration) {
        let event = self.replies.borrow_mut().pop_front();
        let on = self.shown().last().map(|s| s.id);
        match (event, on) {
            (Some(event), Some(on)) => app.surface(on, event),
            _ => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    fn displays(&self) -> Result<Vec<Display>> {
        Ok(vec![Display::placed(
            self.work_area(0, 0),
            self.work_area(0, 0),
        )])
    }
    fn work_area(&self, _: i32, _: i32) -> Rect {
        Rect::new(0, 0, 1000, 800)
    }
    fn pointer(&self) -> Option<(i32, i32)> {
        Some((300, 200))
    }
    fn features(&self) -> Vec<Feature> {
        vec![Feature::TitleBar, Feature::Drag, Feature::Resize]
    }
    fn read_clipboard(&self, format: &str) -> Result<Option<Bytes>> {
        let all = self.clipboard.borrow();
        let found = all.iter().find(|e| e.format == format);
        Ok(found.map(|e| e.data.clone()))
    }
    fn clipboard_formats(&self) -> Result<Vec<String>> {
        let all = self.clipboard.borrow();
        Ok(all.iter().map(|e| e.format.clone()).collect())
    }
    fn write_clipboard(&self, entries: Vec<Entry>) -> Result<()> {
        self.clipboard.replace(entries);
        Ok(())
    }
    fn can_choose_files(&self) -> Result<()> {
        Ok(())
    }
    fn choose_files(&self, _: Option<&dyn OsWindow>, d: &FileDialog, answer: Answer<Chosen>) {
        let chosen = std::mem::take(&mut *self.chosen.borrow_mut());
        if chosen.is_empty() {
            answer(vec![d.dir.clone().into()]);
        } else {
            answer(chosen);
        }
    }
    fn menus(&self) -> Option<&dyn SystemMenus> {
        self.system.get().then_some(self as _)
    }
    fn dialogs(&self) -> Option<&dyn SystemDialogs> {
        (self.system.get() || self.messages.get()).then_some(self as _)
    }
    fn quit(&self) {
        self.ended.set(true);
    }
}

fn labels(items: &[MenuItem]) -> String {
    let all: Vec<String> = items
        .iter()
        .map(|i| match i.is_submenu() {
            true => format!("{}({})", i.label, labels(&i.submenu)),
            false => i.label.clone(),
        })
        .collect();
    all.join(",")
}

impl Kit {
    fn say(&self, what: String) {
        self.said.borrow_mut().push(what);
    }

    /// The user chooses in the menu that is open.
    pub fn pick(&self, number: usize) {
        let picked = self.picked.take().expect("a menu");
        picked(number, false);
    }

    fn press(&self) -> (Pressed, String) {
        self.presses.borrow_mut().pop_front().expect("an answer")
    }
}

impl SystemMenus for Kit {
    fn set_bar(&self, items: &[MenuItem]) -> Result<()> {
        self.say(format!("bar {}", labels(items)));
        Ok(())
    }
    fn popup(&self, _: &dyn OsWindow, items: &[MenuItem], at: Option<(i32, i32)>, picked: Picked) {
        self.say(format!("menu {} at {at:?}", labels(items)));
        self.picked.replace(Some(picked));
    }
    fn list(&self, _: &dyn OsWindow, entries: &[ListEntry], over: Rect, picked: Picked) {
        let mark = |e: &ListEntry| match (e.disabled, e.selected) {
            (true, _) => format!("-{}", e.label),
            (_, true) => format!("*{}", e.label),
            _ => e.label.clone(),
        };
        let all: Vec<String> = entries.iter().map(mark).collect();
        self.say(format!("list {} at {},{}", all.join(","), over.x, over.y));
        self.picked.replace(Some(picked));
    }
}

impl SystemDialogs for Kit {
    fn asks(&self) -> bool {
        self.system.get()
    }
    fn message(&self, over: Option<&dyn OsWindow>, d: &MessageDialog, answer: Answer<Pressed>) {
        self.say(format!("message {} {}", d.message, over.is_some()));
        answer(self.press().0);
    }
    fn ask(&self, d: &MessageDialog, text: Option<&str>) -> (Pressed, String) {
        self.say(format!("ask {} {} {text:?}", d.message, d.buttons.join("|")));
        self.press()
    }
}

impl Kit {
    /// The surfaces that are open, the last one on top.
    pub fn shown(&self) -> Vec<Rc<PaperSurface>> {
        let all = self.surfaces.borrow();
        all.iter().filter_map(Weak::upgrade).collect()
    }
}

struct Paper(Mutex<Option<(Test, Log)>>);

impl WindowSystem for Paper {
    fn name(&self) -> &'static str {
        "cpu"
    }
    fn probe(&self) -> probe::Display {
        probe::Display::default()
    }
    fn start(&self, _: &Options) -> Result<Box<dyn Loop>> {
        let (test, log) = self.0.lock().expect("paper").take().expect("one start");
        Ok(Box::new(PaperLoop {
            kit: Rc::default(),
            test,
            log,
        }))
    }
}

struct PaperLoop {
    kit: Rc<Kit>,
    test: Test,
    log: Log,
}

thread_local! {
    static HANDLE: RefCell<Option<AppHandle>> = const { RefCell::new(None) };
}

impl Loop for PaperLoop {
    fn toolkit(&self) -> Rc<dyn Toolkit> {
        self.kit.clone()
    }
    fn run(self: Box<Self>, app: Rc<dyn App>) -> Result<()> {
        let stage = Stage {
            app,
            kit: self.kit,
            log: self.log,
            heard: Cell::new(0),
            handle: HANDLE.with(|h| h.borrow().clone()).expect("a handle"),
        };
        (self.test)(&stage);
        Ok(())
    }
}

/// The running app, as a test sees it.
pub struct Stage {
    pub app: Rc<dyn App>,
    pub kit: Rc<Kit>,
    /// The requests and the events, in their order.
    log: Log,
    heard: Cell<usize>,
    pub handle: AppHandle,
}

impl Stage {
    pub fn turn(&self) {
        self.app.turn();
        for window in self.windows() {
            if !self.kit.still.get() && window.redraw.replace(false) {
                self.app.window(window.id, WindowEvent::Paint);
            }
        }
    }

    #[track_caller]
    pub fn until(&self, what: &str, done: impl Fn() -> bool) {
        let started = Instant::now();
        while !done() {
            self.turn();
            assert!(
                started.elapsed() < PATIENCE,
                "never: {what}\n{:#?}",
                self.log.lock().expect("log")
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn windows(&self) -> Vec<Rc<PaperWindow>> {
        let all = self.kit.windows.borrow();
        all.iter().filter_map(Weak::upgrade).collect()
    }

    /// Does something on the main thread, between events.
    #[track_caller]
    pub fn desktop<T: Send + 'static>(
        &self,
        job: impl FnOnce(&dyn Desktop) -> T + Send + 'static,
    ) -> T {
        let (tx, rx) = channel();
        self.handle.post(move |d| drop(tx.send(job(d))));
        let got = Cell::new(None);
        self.until("a job", || {
            if let Ok(value) = rx.try_recv() {
                got.set(Some(value));
                return true;
            }
            false
        });
        got.take().expect("a value")
    }

    /// Whether the app heard this since [`Self::hears`] found something.
    pub fn logged(&self, line: &str) -> bool {
        let log = self.log.lock().expect("log");
        log[self.heard.get()..].iter().any(|l| l.contains(line))
    }

    /// Whether the app heard this at any time.
    pub fn ever(&self, line: &str) -> bool {
        let log = self.log.lock().expect("log");
        log.iter().any(|l| l.contains(line))
    }

    #[track_caller]
    pub fn hears(&self, line: &str) {
        self.until(line, || self.logged(line));
        self.heard.set(self.log.lock().expect("log").len());
    }

    /// Opens a window of 400 by 300 and waits for its page.
    #[track_caller]
    pub fn open(&self, path: &str) -> (WindowRef, ViewRef) {
        let options = WindowOptions {
            width: 400,
            height: 300,
            resizable: true,
            path: path.into(),
            ..WindowOptions::default()
        };
        let opened = self.desktop(move |d| d.open_window(options)).expect("open");
        self.hears(&format!("Navigated v{}", opened.1));
        opened
    }

    #[track_caller]
    pub fn query(&self, view: ViewRef, js: &str) -> Queried {
        let (tx, rx) = channel();
        let js = js.to_owned();
        self.desktop(move |d| d.query(view, &js, Box::new(move |v| drop(tx.send(v)))))
            .expect("a query");
        let got = RefCell::new(None);
        self.until("an answer", || {
            if let Ok(value) = rx.try_recv() {
                got.replace(Some(value));
            }
            got.borrow().is_some()
        });
        got.take().expect("an answer")
    }

    /// The middle of an element, in pixels of its view.
    #[track_caller]
    pub fn middle(&self, view: ViewRef, selector: &str) -> (f64, f64) {
        let js = format!(
            "(() => {{ const r = document.querySelector({selector:?}).getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; }})()"
        );
        let found = self.query(view, &js).expect("an element");
        serde_json::from_str(&found).expect("a place")
    }

    /// Another program drops these files at a place in the window.
    pub fn drop_files(&self, window: WindowRef, (x, y): (f64, f64), uris: &str) {
        let mods = 0;
        let kind = "text/uri-list";
        self.send(
            window,
            WindowEvent::DragOver {
                x,
                y,
                mods,
                types: vec![kind.to_owned()],
                allowed: Default::default(),
            },
        );
        self.send(
            window,
            WindowEvent::DragDrop {
                x,
                y,
                mods,
                data: vec![Entry {
                    format: kind.to_owned(),
                    data: Bytes::from(uris.to_owned()),
                }],
            },
        );
    }

    pub fn send(&self, window: WindowRef, event: WindowEvent) {
        self.app.window(window, event);
    }

    /// A press at a place in the window.
    pub fn click(&self, window: WindowRef, (x, y): (f64, f64), button: Button) {
        let mods = 0;
        self.send(window, WindowEvent::Move { x, y, mods });
        self.send(window, WindowEvent::Down { button, mods });
        self.send(window, WindowEvent::Up { button, mods });
    }

    pub fn key(&self, window: WindowRef, key: &str, mods: Mods) {
        let key = key.to_owned();
        let down = WindowEvent::KeyDown {
            key: key.clone(),
            mods,
            repeat: false,
        };
        self.send(window, down);
        self.send(window, WindowEvent::KeyUp { key, mods });
    }

    /// The color of a window at a place.
    pub fn color(&self, window: WindowRef, x: usize, y: usize) -> [u8; 3] {
        let all = self.windows();
        let w = all.iter().find(|w| w.id == window).expect("a window");
        let at = (y * w.size.get().0 as usize + x) * 4;
        let picture = w.picture.borrow();
        picture
            .get(at..at + 3)
            .map_or([0; 3], |p| [p[0], p[1], p[2]])
    }
}

/// Runs a test in an app with these pages.
pub fn play(pages: &[(&'static str, &str)], test: impl FnOnce(&Stage) + Send + 'static) {
    play_with(false, pages, test);
}

pub fn play_with(
    keep_alive: bool,
    pages: &[(&'static str, &str)],
    test: impl FnOnce(&Stage) + Send + 'static,
) {
    play_in(Default::default(), keep_alive, pages, test);
}

/// The same, for an app whose files are in `app_dir`.
pub fn play_in(
    app_dir: std::path::PathBuf,
    keep_alive: bool,
    pages: &[(&'static str, &str)],
    test: impl FnOnce(&Stage) + Send + 'static,
) {
    let head = "<!doctype html><meta charset=utf-8><style>body{margin:0;font:16px/20px sans-serif}</style><script>globalThis.el = id => document.getElementById(id)</script>";
    play_under(head, app_dir, keep_alive, false, pages, test);
}

/// The same, with `head` before the text of every page.
pub fn play_under(
    head: &str,
    app_dir: std::path::PathBuf,
    keep_alive: bool,
    allow_paper_clipboard: bool,
    pages: &[(&'static str, &str)],
    test: impl FnOnce(&Stage) + Send + 'static,
) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a runtime");
    let log = Log::default();
    let pages = pages.iter().map(|(path, text)| {
        let text = if path.ends_with(".css") || path.ends_with(".js") {
            (*text).to_owned()
        } else {
            format!("{head}{text}")
        };
        (*path, text)
    });
    let pages = Pages(pages.collect(), log.clone());
    let events = log.clone();
    let options = Options {
        app_id: String::new(),
        handler: Arc::new(pages),
        runtime: runtime.handle().clone(),
        on_event: Box::new(move |_, e| {
            let text = match e {
                Event::View { view, kind, path } => format!("{kind:?} v{view} {path}"),
                Event::Window { window, kind } => format!("{kind:?} w{}", window.0),
                e => format!("{e:?}"),
            };
            events.lock().expect("log").push(text);
        }),
        choose_download: Arc::new(|_| Box::pin(async { None })),
        decide_permission: Arc::new(move |request| {
            let allow = allow_paper_clipboard
                && request.kinds == [krate_native_platform::permission::Kind::ClipboardRead];
            Box::pin(async move { allow })
        }),
        judge: Default::default(),
        debug: true,
        memory: Default::default(),
        features: Default::default(),
        remote_port: None,
        icon: None,
        extensions: false,
        keep_alive,
        agent: false,
        renderer: krate_native_platform::backend::Renderer {
            compiled: std::fs::read_to_string(app_dir.join("logic.json")).ok(),
            app_dir,
            ..Default::default()
        },
    };
    // They live as long as the program, as those of a shell do.
    let paper: &'static Paper = Box::leak(Box::new(Paper(Mutex::new(Some((Box::new(test), log))))));
    let windows: &'static [&'static dyn WindowSystem] =
        Box::leak(Box::new([paper as &'static dyn WindowSystem]));
    let app = Renderer { windows }.start(options).expect("an app");
    HANDLE.with(|h| h.replace(Some(app.handle())));
    app.run().expect("the loop ran");
}
