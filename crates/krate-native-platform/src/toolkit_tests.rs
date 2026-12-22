//! The core on a toolkit that only writes down what it is told.

use std::cell::OnceCell;
use std::sync::{Arc, Mutex};

use super::*;
use crate::layout::{Pane, Placement};
use crate::menu::ContextMode;
use crate::queue::Queue;
use crate::{Handler, Request, ResponseFuture};

struct Nobody;

impl Handler for Nobody {
    fn handle(self: Arc<Self>, _: Request) -> ResponseFuture {
        unreachable!("no page asks")
    }
}

/// A webview is its number, a window its id.
#[derive(Default)]
struct Fake {
    log: RefCell<Vec<String>>,
    next: Cell<u32>,
    /// Webviews are made later, as in WebView2.
    late: Cell<bool>,
    fails: Cell<bool>,
    waiting: RefCell<Vec<ViewRef>>,
    asked: RefCell<Vec<Evaluated>>,
    urls: RefCell<HashMap<u32, String>>,
    client: Cell<(i32, i32)>,
}

thread_local! {
    static CORE: OnceCell<Rc<Core<Fake>>> = const { OnceCell::new() };
    static EVENTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

impl Fake {
    fn note(&self, what: String) {
        self.log.borrow_mut().push(what);
    }

    fn make(&self) -> u32 {
        self.next.set(self.next.get() + 1);
        self.next.get()
    }
}

impl Native for Fake {
    type Window = u64;
    type Webview = u32;
    const DIVIDER: i32 = 10;
    const SLOP: i32 = 2;

    fn current() -> Rc<Core<Self>> {
        CORE.with(|c| c.get().expect("a test").clone())
    }

    fn new_window(&self, id: WindowRef, _: &WindowOptions) -> Result<u64> {
        Ok(id.0)
    }

    fn show_first(&self, _: &u64) {}

    fn new_webview(&self, _: &u64, view: ViewRef) -> Result<Option<u32>> {
        if self.fails.get() {
            return Err(Error::failed("no webview"));
        }
        if self.late.get() {
            self.waiting.borrow_mut().push(view);
            return Ok(None);
        }
        Ok(Some(self.make()))
    }

    fn destroy_webview(&self, webview: u32) {
        self.note(format!("free {webview}"));
    }

    fn destroy_window(&self, window: &u64) {
        // As WM_DESTROY, before the call returns.
        Self::current().window_gone(WindowRef(*window));
    }

    fn command(&self, window: &u64, command: &WindowCommand) {
        self.note(format!("{window} {command:?}"));
    }

    fn state(&self, _: &u64) -> WindowState {
        WindowState::default()
    }

    fn client(&self, _: &u64) -> Client {
        let (width, height) = self.client.get();
        Client {
            width,
            height,
            scale: 1.5,
        }
    }

    fn place(&self, webview: &u32, r: Rect) {
        self.note(format!(
            "place {webview} {} {} {} {}",
            r.x, r.y, r.width, r.height
        ));
    }

    fn dividers_moved(&self, _: &u64) {}

    fn focus(&self, _: &u64, webview: &u32) {
        self.note(format!("focus {webview}"));
    }

    fn load(&self, webview: &u32, url: &str) {
        self.note(format!(
            "load {webview} {}",
            origin::route(url).unwrap_or(url)
        ));
        self.urls.borrow_mut().insert(*webview, url.into());
    }

    fn url(&self, webview: &u32) -> String {
        self.urls.borrow().get(webview).cloned().unwrap_or_default()
    }

    fn run(&self, webview: &u32, js: &str) {
        self.note(format!("run {webview} {}", &js[..js.len().min(9)]));
    }

    fn ask(&self, _: &u32, _: &str, answer: Evaluated) {
        self.asked.borrow_mut().push(answer);
    }

    fn page_command(&self, webview: &u32, command: &PageCommand) -> Result<()> {
        self.note(format!("{command:?} {webview}"));
        Ok(())
    }

    fn set_bar(&self, window: Option<&u64>, items: &[MenuItem]) -> Result<()> {
        self.note(format!("bar {} {}", window.unwrap_or(&0), items.len()));
        Ok(())
    }

    fn popup(&self, _: WindowRef, _: &u64, _: &[MenuItem], at: Option<(i32, i32)>) {
        self.note(format!("popup {at:?}"));
    }

    fn file_dialog(&self, parent: Option<u64>, _: &FileDialog, answer: Answer<Chosen>) {
        self.note(format!("files {parent:?}"));
        answer(Vec::new());
    }

    fn message_dialog(&self, parent: Option<u64>, _: &MessageDialog, answer: Answer<Pressed>) {
        self.note(format!("message {parent:?}"));
        answer(None);
    }

    fn read_clipboard(&self, _: &str) -> Result<Option<Bytes>> {
        Ok(None)
    }

    fn clipboard_formats(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    fn write_clipboard(&self, _: Vec<Entry>) -> Result<()> {
        Ok(())
    }

    fn quit(&self) {
        self.note("quit".into());
    }
}

struct App {
    core: Rc<Core<Fake>>,
    queue: Arc<Queue>,
    _runtime: tokio::runtime::Runtime,
}

fn app(keep_alive: bool) -> App {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .expect("runtime");
    let queue = Arc::new(Queue::new(Box::new(|| ())));
    let options = Options {
        app_id: "dev.krate.fake".into(),
        handler: Arc::new(Nobody),
        runtime: runtime.handle().clone(),
        on_event: Box::new(|_, e| {
            let text = match e {
                Event::Window { window, kind } => format!("{kind:?} {}", window.0),
                Event::View { view, kind, path } => format!("{kind:?} v{view} {path}"),
                e => format!("{e:?}"),
            };
            EVENTS.with(|all| all.borrow_mut().push(text));
        }),
        debug: false,
        memory: Default::default(),
        features: Default::default(),
        keep_alive,
    };
    let native = Fake::default();
    native.client.set((900, 600));
    let core = Core::new(native, options, AppHandle::new(queue.clone()));
    CORE.with(|c| assert!(c.set(core.clone()).is_ok(), "each test has its own thread"));
    App {
        core,
        queue,
        _runtime: runtime,
    }
}

impl App {
    fn open(&self) -> (WindowRef, ViewRef) {
        let options = WindowOptions {
            path: "start".into(),
            ..WindowOptions::default()
        };
        self.core.open_window(options).expect("a window")
    }

    fn pump(&self) {
        self.queue.run(|job| job(&*self.core));
    }

    #[track_caller]
    fn did(&self, want: &[&str]) {
        assert_eq!(self.core.native.log.take(), want);
    }

    #[track_caller]
    fn told(&self, want: &[&str]) {
        assert_eq!(EVENTS.take(), want);
    }
}

fn on_the_right(beside: ViewRef) -> ViewOptions {
    ViewOptions {
        path: "/side".into(),
        beside,
        at: Placement {
            share: 0.25,
            ..Placement::default()
        },
    }
}

const STATE: &str = r#"{"r":"/moved?a=1","x":0,"y":70,"w":"w1"}"#;

#[test]
fn views_share_the_window() {
    let app = app(false);
    let (w, first) = app.open();
    app.did(&["place 1 0 0 900 600", "load 1 /start"]);
    let side = app.core.add_view(w, on_the_right(first)).expect("a view");
    // 600 by 400 pixels of a page: 443 and 147 next to a divider of 10. The
    // edges are rounded at a scale of 1.5, and the last one is the window's.
    app.did(&[
        "place 1 0 0 665 600",
        "place 2 680 0 220 600",
        "load 2 /side",
    ]);
    app.core.resized(w);
    app.did(&[]);
    let dividers = app.core.dividers(w);
    assert_eq!(dividers, [(Axis::Horizontal, Rect::new(665, 0, 15, 600))]);

    assert!(!app.core.grab_divider(w, 100, 100));
    assert!(!app.core.drag_divider(w, 100, 100));
    assert!(app.core.grab_divider(w, 670, 100));
    assert!(app.core.drag_divider(w, 450, 100));
    app.did(&["place 1 0 0 443 600", "place 2 458 0 442 600"]);
    assert!(app.core.drop_divider(w) && !app.core.drop_divider(w));
    let Ok(Layout::Split(split)) = app.core.layout(w) else {
        panic!("the window is split")
    };
    assert_eq!(split.ratio, 0.5);

    assert!(app.core.remove_view(first).is_err(), "the first view stays");
    assert!(app.core.set_layout(w, Layout::pane(first)).is_err());
    app.did(&[]);
    app.core.remove_view(side).expect("a view");
    app.did(&["free 2", "place 1 0 0 900 600"]);
    app.told(&["Removed v2 "]);
    assert_eq!(app.core.layout(w), Ok(Layout::Pane(Pane::new(first))));
    app.core.native.fails.set(true);
    assert!(app.core.add_view(w, on_the_right(first)).is_err());
    assert_eq!(app.core.layout(w), Ok(Layout::Pane(Pane::new(first))));
    assert!(app.core.open_window(WindowOptions::default()).is_err());
    app.told(&[]);
    assert_eq!(app.core.window_ids(), [w]);
}

#[test]
fn a_webview_may_come_late() {
    let app = app(false);
    app.core.native.late.set(true);
    let (w, view) = app.open();
    app.core.eval(view, "early()").expect("kept");
    app.core.navigate(view, "/other").expect("kept");
    app.did(&[]);
    assert_eq!(app.core.view_path(view).as_deref(), Ok("/other"));
    app.core.webview_ready(view, Ok(7));
    app.did(&["place 7 0 0 900 600", "load 7 /other"]);
    app.core.page_loaded(view);
    app.core.eval(view, "late()").expect("run");
    app.did(&["run 7 early()", "run 7 late()"]);
    app.told(&["Navigated v1 /other"]);
    // One too many, and one for a view that is gone.
    app.core.webview_ready(view, Ok(8));
    let side = app.core.add_view(w, on_the_right(view)).expect("a view");
    app.core.remove_view(side).expect("a view");
    app.core.webview_ready(side, Ok(9));
    app.did(&[
        "free 8",
        "place 7 0 0 665 600",
        "place 7 0 0 900 600",
        "free 9",
    ]);
    app.told(&["Removed v2 "]);
    // One that cannot be made takes its view, or its window, with it.
    let side = app.core.add_view(w, on_the_right(view)).expect("a view");
    app.core.webview_ready(side, Err(Error::failed("no")));
    app.told(&["Closed v3 "]);
    app.core.native.log.take();
    app.core.webview_ready(view, Err(Error::failed("no")));
    app.told(&["Closed v1 ", "Closed 1"]);
    app.did(&["free 7", "quit"]);
}

#[test]
fn closing_ends_the_app() {
    let app = app(false);
    let ((w1, v1), (w2, v2)) = (app.open(), app.open());
    app.core.native.log.take();
    app.core
        .control(w1, WindowCommand::SetPreventClose(true))
        .expect("a window");
    app.core.close_requested(w1);
    app.told(&["CloseRequested 1"]);
    app.core.page_closed(v1);
    app.told(&[]);
    app.pump();
    app.told(&["Closed v1 ", "Closed 1"]);
    app.did(&["free 1"]);
    assert_eq!(app.core.eval(v1, ""), Err(Error::Closed));
    let side = app.core.add_view(w2, on_the_right(v2)).expect("a view");
    app.core.page_closed(side);
    app.pump();
    app.told(&["Closed v3 "]);
    app.core.native.log.take();
    app.core.close_requested(w2);
    app.told(&["Closed v2 ", "Closed 2"]);
    app.did(&["free 2", "quit"]);
}

#[test]
fn the_last_window_of_an_app_that_stays_is_released() {
    let app = app(true);
    let (w, view) = app.open();
    app.core.native.log.take();
    app.core.close_requested(w);
    app.did(&["1 Hide"]);
    // Shown before the page answered.
    app.core.control(w, WindowCommand::Show).expect("a window");
    let late = app.core.native.asked.take();
    late.into_iter().for_each(|answer| answer(STATE.into()));
    app.did(&["1 Show"]);
    app.told(&[]);

    app.core
        .control(w, WindowCommand::Release)
        .expect("a window");
    let answers = app.core.native.asked.take();
    answers.into_iter().for_each(|answer| answer(STATE.into()));
    app.did(&["1 Hide", "free 1"]);
    app.told(&["Released 1"]);
    assert!(app.core.eval(view, "1").is_err());
    assert!(app.core.add_view(w, on_the_right(view)).is_err());
    let route = "/moved?a=1&__krate_win=w1";
    assert_eq!(app.core.view_path(view).as_deref(), Ok(route));
    app.core.control(w, WindowCommand::Focus).expect("a window");
    app.did(&[
        "place 2 0 0 900 600",
        "load 2 /moved?a=1&__krate_win=w1",
        "1 Focus",
    ]);
    app.told(&["Restored 1"]);
    app.core.page_loaded(view);
    app.did(&["run 2 (function"]);
    EVENTS.take();

    // A page that hangs holds nobody up for long.
    app.core
        .control(w, WindowCommand::Release)
        .expect("a window");
    std::thread::sleep(WAIT + Duration::from_millis(300));
    app.pump();
    app.told(&["Released 1"]);
    // A released window is closed for good.
    app.core.close_requested(w);
    app.told(&["Closed v1 ", "Closed 1"]);
    app.did(&["1 Hide", "free 2"]);
}

#[test]
fn a_hidden_page_is_told_once() {
    let app = app(true);
    let (w, _) = app.open();
    app.core.native.log.take();
    app.core.visible_changed(w, true);
    app.core.control(w, WindowCommand::Hide).expect("a window");
    app.core.visible_changed(w, false);
    app.did(&["1 Hide", "run 1 try{windo"]);
}

#[test]
fn menus_and_dialogs_find_their_window() {
    let app = app(true);
    let (w, view) = app.open();
    let side = app.core.add_view(w, on_the_right(view)).expect("a view");
    app.core.native.log.take();
    let policy = |mode| ContextPolicy {
        mode,
        items: Vec::new(),
    };
    let set = |of, mode| app.core.set_context_menu(of, policy(mode)).expect("set");
    set(ContextOf::App, ContextMode::None);
    assert_eq!(app.core.right_clicked(view).mode, ContextMode::None);
    set(ContextOf::Window(w), ContextMode::Custom);
    set(ContextOf::View(side), ContextMode::Extend);
    assert_eq!(app.core.right_clicked(view).mode, ContextMode::Custom);
    assert_eq!(app.core.right_clicked(side).mode, ContextMode::Extend);
    app.core.page_command(w, PageCommand::Copy).expect("done");
    app.did(&["Copy 2"]);
    assert!(app.core.page_command(w, PageCommand::Inspect).is_err());

    let items = vec![MenuItem::default()];
    app.core.set_app_menu(items.clone()).expect("a bar");
    app.open();
    app.did(&["bar 1 1", "bar 2 1", "place 3 0 0 900 600", "load 3 /start"]);
    assert!(app.core.popup_menu(w, Vec::new(), None).is_err());
    app.core.popup_menu(w, items, Some((1, 2))).expect("a menu");
    let answered = Arc::new(Mutex::new(None));
    let slot = answered.clone();
    let answer: Answer<Chosen> = Box::new(move |c| *slot.lock().expect("alive") = Some(c));
    let gone = Some(WindowRef(99));
    app.core
        .file_dialog(gone, FileDialog::default(), answer)
        .expect("asked");
    app.did(&[]);
    app.pump();
    app.did(&["popup Some((1, 2))", "files None"]);
    assert_eq!(*answered.lock().expect("alive"), Some(Vec::new()));
}
