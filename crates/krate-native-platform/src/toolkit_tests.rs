//! The core on a toolkit that only writes down what it is told.

use std::cell::OnceCell;
use std::sync::{Arc, Mutex};

use super::*;
use crate::layout::{Pane, Placement};
use crate::menu::ContextMode;
use crate::page::ZoomKey;
use crate::queue::Queue;
use crate::site::{Cookie, SiteData};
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
    clear: Cell<bool>,
    zoomed: RefCell<HashMap<u32, f64>>,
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

    fn take_shortcut(&self, _: &str, _: &crate::shortcut::Shortcut) -> Result<()> {
        Ok(())
    }

    fn give_shortcut(&self, _: &str) {}

    fn cancel_running(&self, _: u64) -> bool {
        false
    }

    fn cookies(&self, url: &str, answer: Answer<Result<Vec<Cookie>>>) -> Result<()> {
        answer(Ok(Vec::new()));
        let _ = url;
        Ok(())
    }

    fn set_cookie(&self, url: &str, cookie: &Cookie, answer: Answer<Result<()>>) -> Result<()> {
        let _ = (url, cookie);
        answer(Ok(()));
        Ok(())
    }

    fn delete_cookie(&self, url: &str, name: &str, answer: Answer<Result<()>>) -> Result<()> {
        let _ = (url, name);
        answer(Ok(()));
        Ok(())
    }

    fn clear_site_data(&self, what: SiteData, answer: Answer<Result<()>>) -> Result<()> {
        let _ = what;
        answer(Ok(()));
        Ok(())
    }

    fn set_tray(&self, _: Option<&crate::tray::TrayIcon>) -> Result<()> {
        Ok(())
    }

    fn current() -> Rc<Core<Self>> {
        CORE.with(|c| c.get().expect("a test").clone())
    }

    fn new_window(&self, id: WindowRef, _: &WindowOptions, look: &Look) -> Result<u64> {
        if look.title_bar.is_custom() {
            self.note(format!("bar {:?}", look.title_bar));
        }
        Ok(id.0)
    }

    fn frame(&self, _: &u64) -> Rect {
        Rect::new(10, 20, 300, 200)
    }

    fn displays(&self) -> Result<Vec<crate::screen::Display>> {
        Ok(Vec::new())
    }

    fn show_first(&self, _: &u64) {}

    fn new_webview(&self, _: &u64, view: ViewRef, _: Option<&Rc<Page>>) -> Result<Option<u32>> {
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

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    fn load_with(&self, webview: &u32, url: &str, headers: &BTreeMap<String, String>) {
        self.note(format!("load {webview} {url} {}", headers.len()));
        self.urls.borrow_mut().insert(*webview, url.into());
    }

    fn set_agent(&self, webview: &u32, agent: &str) {
        self.note(format!("agent {webview} {agent}"));
    }

    fn set_rules(&self, store: &Rc<Store>, rules: Rules, answer: Answer<Result<()>>) -> Result<()> {
        store.rules.replace(rules);
        answer(Ok(()));
        Ok(())
    }

    fn set_proxy(&self, _: &Rc<Store>, _: Proxy) -> Result<()> {
        Ok(())
    }

    fn clear_partition(
        &self,
        _: &Rc<Store>,
        _: SiteData,
        answer: Answer<Result<()>>,
    ) -> Result<()> {
        answer(Ok(()));
        Ok(())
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

    fn zoom(&self, webview: &u32) -> Result<f64> {
        let zoomed = self.zoomed.borrow();
        Ok(zoomed.get(webview).copied().unwrap_or(1.0))
    }

    fn set_zoom(&self, webview: &u32, zoom: f64) -> Result<()> {
        self.zoomed.borrow_mut().insert(*webview, zoom);
        Ok(())
    }

    fn find(&self, webview: &u32, text: &str, _: FindOptions, fresh: bool, found: Found) {
        self.note(format!("find {text} {webview} {fresh}"));
        found(3);
    }

    fn capture(&self, webview: &u32, answer: Answer<Result<Bytes>>) -> Result<()> {
        answer(Ok(Bytes::from(webview.to_string())));
        Ok(())
    }

    fn print_pdf(
        &self,
        window: &u64,
        webview: &u32,
        _: &PdfOptions,
        _: &Path,
        answer: Answer<Result<()>>,
    ) -> Result<()> {
        self.note(format!("print {webview} on {window}"));
        answer(Ok(()));
        Ok(())
    }

    fn print(&self, window: &u64, webview: &u32) -> Result<()> {
        self.note(format!("ask to print {webview} on {window}"));
        Ok(())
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

    fn features(&self) -> Vec<Feature> {
        use Feature as F;
        vec![
            F::TitleBar,
            F::Backdrop,
            F::Drag,
            F::Sheets,
            F::Tabs,
            F::ThumbButtons,
        ]
    }

    fn set_look(&self, window: &u64, old: &Look, new: &Look) -> Result<()> {
        if new.backdrop.as_deref() == Some("acrylic") {
            return Err(Error::failed("no acrylic"));
        }
        let (old, new) = (old.title_bar, new.title_bar);
        self.note(format!("{window} from {old:?} to {new:?}"));
        Ok(())
    }

    fn read_chrome(&self, _: &u64, state: &mut ChromeState) {
        state.resizable = true;
    }

    fn set_clear(&self, webview: &u32, clear: bool) {
        // Only what differs from a plain window.
        if clear || self.clear.get() {
            self.note(format!("clear {webview} {clear}"));
        }
        self.clear.set(clear);
    }

    fn change_chrome(&self, window: &u64, change: &ChromeChange) -> Result<()> {
        self.note(format!("{window} {change:?}"));
        Ok(())
    }

    fn begin_sheet(&self, parent: &u64, child: &u64) {
        self.note(format!("sheet {child} on {parent}"));
    }

    fn end_sheet(&self, parent: &u64, child: &u64) {
        self.note(format!("end sheet {child} on {parent}"));
    }

    fn set_thumbs(&self, _: &u64, buttons: &[ThumbButton]) -> Result<()> {
        self.note(format!("thumbs {}", buttons.len()));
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
        choose_download: Arc::new(|_| Box::pin(async { None })),
        decide_permission: Arc::new(|_| Box::pin(async { false })),
        judge: Default::default(),
        debug: false,
        memory: Default::default(),
        features: Default::default(),
        remote_port: None,
        icon: None,
        extensions: false,
        keep_alive,
        agent: false,
        renderer: Default::default(),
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

    /// Runs what a timer brings, as soon as it is there.
    fn pump_until_told(&self) {
        let end = std::time::Instant::now() + Duration::from_secs(60);
        while EVENTS.with_borrow(Vec::is_empty) {
            assert!(std::time::Instant::now() < end, "nothing was told");
            std::thread::sleep(Duration::from_millis(5));
            self.pump();
        }
    }

    /// Every page that was asked tells this size.
    fn measures(&self, size: &str) {
        let asked = self.core.native.asked.take();
        asked.into_iter().for_each(|answer| answer(size.into()));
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
        remote: None,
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
    let asked = app.core.query(view, "1", Box::new(|_| ()));
    assert!(matches!(asked, Err(Error::Unsupported(_))), "{asked:?}");
    app.core.navigate(view, "/other").expect("kept");
    app.did(&[]);
    assert_eq!(app.core.view_path(view).as_deref(), Ok("/other"));
    // So may a picture.
    let (told, drawn) = std::sync::mpsc::channel();
    let answer = Box::new(move |p: Result<Picture>| told.send(p.is_ok()).expect("a listener"));
    app.core.capture(view, false, answer).expect("asked");
    assert!(drawn.try_recv().is_err());
    // A zoom is kept for it, and a search waits for the page.
    assert_eq!(app.core.zoom(view), Ok(1.0));
    app.core.set_zoom(view, 1.5).expect("kept");
    assert_eq!(app.core.zoom(view), Ok(1.5));
    let options = FindOptions::default();
    app.core.find(view, "first", options).expect("kept");
    app.core.stop_find(view).expect("dropped");
    app.core.find(view, "second", options).expect("kept");
    app.core.find(view, "word", options).expect("kept");
    app.core.webview_ready(view, Ok(7));
    assert_eq!(app.core.native.zoomed.borrow().get(&7), Some(&1.5));
    app.core.set_zoom(view, 1.0).expect("a webview");
    app.did(&["place 7 0 0 900 600", "load 7 /other"]);
    assert!(drawn.try_recv().is_err());
    app.core.page_loaded(view);
    assert!(drawn.try_recv().is_ok());
    app.core.eval(view, "late()").expect("run");
    app.did(&["run 7 early()", "find word 7 true", "run 7 late()"]);
    let found = format!(
        "Find(FindEvent {{ view: {view:?}, text: \"word\", matches: 3, active: 1, last: true }})"
    );
    app.told(&[&found, "Navigated v1 /other"]);
    // One too many, and one for a view that is gone.
    app.core.webview_ready(view, Ok(8));
    let side = app.core.add_view(w, on_the_right(view)).expect("a view");
    app.core.remove_view(side).expect("a view");
    app.core.webview_ready(side, Ok(9));
    app.told(&[]);
    app.measures("900 600 1");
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
    app.told(&[]);
    app.measures("900 600 1");
    app.told(&["Closed v3 "]);
    app.core.native.log.take();
    app.core.webview_ready(view, Err(Error::failed("no")));
    app.told(&["Closed v1 ", "Closed 1"]);
    app.did(&["free 7", "quit"]);
}

#[test]
fn a_change_is_done_when_the_pages_have_their_size() {
    let app = app(true);
    let (w, first) = app.open();
    app.core.page_loaded(first);
    let wait = |name: &'static str| {
        let answer = Box::new(move |()| EVENTS.with(|all| all.borrow_mut().push(name.into())));
        app.core.when_settled(w, answer);
    };
    wait("opened");
    app.told(&["Navigated v1 /start"]);
    // The fake knows no scale: a page has the units of the toolkit.
    app.measures("900 600 1");
    app.told(&["opened"]);
    wait("nothing changed");
    app.told(&["nothing changed"]);

    let side = app.core.add_view(w, on_the_right(first)).expect("a view");
    wait("added");
    // The new page is in the line too, once it is there.
    app.core.page_loaded(side);
    app.measures("900 600 1");
    app.told(&[]);
    app.measures("665 600 1");
    app.told(&[]);
    // Its own question.
    app.measures("220 600 1");
    app.told(&["added", "Navigated v2 /side"]);

    // What was asked before the next change does not count.
    app.core
        .set_layout(
            w,
            Layout::split(
                Axis::Horizontal,
                0.5,
                Layout::pane(first),
                Layout::pane(side),
            ),
        )
        .expect("valid");
    wait("moved");
    app.core.remove_view(side).expect("a view");
    app.measures("443 600 1");
    app.told(&[]);
    app.measures("900 600 1");
    app.told(&["moved", "Removed v2 "]);

    // There and back again: the page may still be on its way there.
    let side = app.core.add_view(w, on_the_right(first)).expect("a view");
    wait("there");
    app.core.remove_view(side).expect("a view");
    wait("back");
    app.measures("900 600 1");
    app.told(&[]);
    app.measures("900 600 1");
    app.told(&["there", "Removed v3 ", "back"]);

    // An odd page is believed in the end, and one that hangs is left behind.
    app.core.set_zoom(first, 2.0).expect("a page");
    app.core.add_view(w, on_the_right(first)).expect("a view");
    wait("odd");
    for _ in 0..<Core<Fake> as Pages>::ANSWERS {
        app.told(&[]);
        app.measures("1 1 1");
    }
    app.told(&["odd"]);
    let layout = app.core.layout(w).expect("a layout");
    let moved = match layout {
        Layout::Split(s) => Layout::split(s.axis, 0.5, s.first, s.second),
        pane => pane,
    };
    app.core.set_layout(w, moved).expect("valid");
    wait("hangs");
    app.told(&[]);
    app.pump_until_told();
    app.told(&["hangs"]);
    app.core
        .control(w, WindowCommand::Release)
        .expect("a window");
    wait("released");
    app.told(&["released"]);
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
    app.told(&[]);
    app.pump_until_told();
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

#[test]
fn the_look_of_a_window() {
    let app = app(false);
    let options = WindowOptions {
        chrome: krate_native_proto::manifest::ChromeSpec {
            title_bar: "none".into(),
            vibrancy: "menu".into(),
            ..Default::default()
        },
        ..WindowOptions::default()
    };
    let (w, view) = app.core.open_window(options).expect("a window");
    app.did(&["bar None", "place 1 0 0 900 600", "load 1 /"]);
    let state = app.core.chrome(w).expect("a window");
    assert!(state.resizable && !state.transparent, "{state:?}");
    let decorated = || app.core.window_state(w).expect("a window").decorated;
    assert!(!decorated());
    let change = |c| app.core.change_chrome(w, c);
    app.core
        .control(w, WindowCommand::SetDecorated(true))
        .expect("a window");
    assert!(decorated());
    app.did(&["1 from None to Native"]);

    change(ChromeChange::Backdrop("mica".into())).expect("a backdrop");
    app.did(&["1 from Native to Native", "clear 1 true"]);
    app.core.add_view(w, on_the_right(view)).expect("a view");
    app.did(&[
        "place 1 0 0 665 600",
        "clear 2 true",
        "place 2 680 0 220 600",
        "load 2 /side",
    ]);
    // What fails leaves the window as it was.
    assert!(change(ChromeChange::Backdrop("acrylic".into())).is_err());
    assert_eq!(app.core.chrome(w).expect("a window").backdrop, "mica");
    let missing = change(ChromeChange::DocumentEdited(true));
    assert!(matches!(missing, Err(Error::Unsupported(_))));
    app.did(&[]);
    change(ChromeChange::StartDrag).expect("dragged");
    change(ChromeChange::DoubleClick).expect("maximized");
    app.did(&["1 StartDrag", "1 Maximize"]);
}

#[test]
fn sheets_end_with_their_windows() {
    let app = app(true);
    let ((a, _), (b, _), (c, _)) = (app.open(), app.open(), app.open());
    app.core.native.log.take();
    let sheet = |on, child| app.core.change_chrome(on, ChromeChange::AttachSheet(child));
    assert!(sheet(a, a).is_err() && sheet(a, WindowRef(9)).is_err());
    sheet(a, b).expect("a sheet");
    assert!(sheet(c, b).is_err() && sheet(a, c).is_err());
    assert!(app.core.chrome(b).expect("a window").sheet);
    app.core
        .change_chrome(b, ChromeChange::EndSheet)
        .expect("ended");
    app.did(&["sheet 2 on 1", "end sheet 2 on 1"]);
    app.told(&[]);
    app.core.sheet_ended(a);
    app.core.sheet_ended(a);
    app.told(&["Chrome { window: WindowRef(1), kind: SheetEnded, id: \"\" }"]);
    assert!(!app.core.chrome(b).expect("a window").sheet);
    app.core.native.log.take();
    // Both the sheet and its parent may close.
    for (parent, child, closes) in [(a, b, b), (a, c, a)] {
        sheet(parent, child).expect("a sheet");
        app.core.close_requested(closes);
        let told = EVENTS.take();
        assert!(told[0].contains("SheetEnded"), "{told:?}");
    }
    assert!(!app.core.chrome(c).expect("a window").sheet);
}

#[test]
fn thumbnail_buttons_tell_their_id() {
    let app = app(false);
    let (w, _) = app.open();
    app.core.native.log.take();
    let button = |id: &str| ThumbButton {
        id: id.into(),
        ..ThumbButton::default()
    };
    let set = |list| app.core.change_chrome(w, ChromeChange::ThumbButtons(list));
    assert!(set(vec![button("a"), button("a")]).is_err());
    set(vec![button("a"), button("b")]).expect("set");
    app.did(&["thumbs 2"]);
    app.core.thumb_clicked(w, 1);
    app.core.thumb_clicked(w, 2);
    app.told(&["Chrome { window: WindowRef(1), kind: ThumbClick, id: \"b\" }"]);
    assert_eq!(app.core.chrome(w).expect("a window").thumb_buttons, 2);
    assert_eq!(app.core.tabs(w), Ok(vec![w]));
}

#[test]
fn what_a_page_can_be_asked_for() {
    let app = app(true);
    let (w, first) = app.open();
    let side = app.core.add_view(w, on_the_right(first)).expect("a view");
    app.core.native.log.take();
    app.core
        .zoom_key(w, ZoomKey::In, |_, webview| *webview == 2);
    assert_eq!(
        (app.core.zoom(first), app.core.zoom(side)),
        (Ok(1.0), Ok(1.1))
    );
    app.core.zoom_key(w, ZoomKey::Out, |_, _| false);
    assert_eq!(app.core.zoom(first), Ok(0.9), "the primary one");

    let next = FindOptions {
        go_on: true,
        ..FindOptions::default()
    };
    for options in [next, next] {
        app.core.find(side, "a", options).expect("a view");
    }
    app.core.stop_find(side).expect("a view");
    app.core.find(side, "a", next).expect("a view");
    let (tx, rx) = std::sync::mpsc::channel();
    let end = Box::new(move |end| tx.send(end).expect("open"));
    let pdf = PdfOptions::default();
    app.core.page_loaded(side);
    app.core
        .print_pdf(side, &pdf, Path::new("/x.pdf"), end)
        .expect("a view");
    assert_eq!(rx.recv(), Ok(Ok(())));
    app.core.print(first).expect("a view");
    app.did(&[
        "find a 2 true",
        "find a 2 false",
        "run 2 try { get",
        "find a 2 true",
        "print 2 on 1",
        "ask to print 1 on 1",
    ]);
    let found = |active| {
        format!(
            "Find(FindEvent {{ view: {side:?}, text: \"a\", matches: 3, active: {active}, last: true }})"
        )
    };
    let mut events = EVENTS.take();
    assert_eq!(events.pop().as_deref(), Some("Navigated v2 /side"));
    assert_eq!(events, [found(1), found(2), found(1)]);

    app.core
        .control(w, WindowCommand::Release)
        .expect("a window");
    let answers = app.core.native.asked.take();
    answers.into_iter().for_each(|answer| answer(STATE.into()));
    assert!(app.core.zoom(side).is_err() && app.core.set_zoom(side, 2.0).is_err());
    assert!(app.core.find(side, "a", next).is_err() && app.core.print(side).is_err());
    app.core.control(w, WindowCommand::Show).expect("a window");
    let zooms = (app.core.zoom(first), app.core.zoom(side));
    assert_eq!(zooms, (Ok(0.9), Ok(1.1)), "the new webviews have it too");
}

/// Pages of the web hear nothing of the app, and stay what they are.
#[test]
fn a_page_of_the_web() {
    use crate::remote::{Policy, RemoteOptions, Verdict};
    let app = app(false);
    let policy = |url: &str| {
        let o = RemoteOptions {
            url: url.into(),
            messages: true,
            ..RemoteOptions::default()
        };
        Some(Policy::new(&o).expect("a policy"))
    };
    let (w, first) = app.open();
    app.did(&["place 1 0 0 900 600", "load 1 /start"]);
    let beside = ViewOptions {
        remote: policy("https://a.test/x"),
        ..on_the_right(first)
    };
    let side = app.core.add_view(w, beside).expect("a view");
    app.did(&[
        "place 1 0 0 665 600",
        "place 2 680 0 220 600",
        "load 2 https://a.test/x 0",
    ]);
    assert_eq!(app.core.own_webview(), Some(1));
    assert!(matches!(app.core.eval(side, "1"), Err(Error::Denied(_))));
    app.core.page_committed(side, "https://a.test/x");
    app.core.page_loaded(side);
    app.told(&[
        &format!("Remote {{ view: {side:?}, event: Loaded {{ url: \"https://a.test/x\" }} }}"),
        "Navigated v2 https://a.test/x",
    ]);
    let refused = app.core.navigate(side, "https://b.test/");
    assert!(matches!(refused, Err(Error::Denied(_))), "{refused:?}");
    app.core
        .navigate(side, "https://a.test/y")
        .expect("allowed");
    app.did(&["load 2 https://a.test/y 0"]);
    app.core.page_committed(side, "https://a.test/y");

    // Frames may show what the page made, and never open the browser.
    let web = &app.core;
    assert!(web.judge_frame(side, "about:srcdoc") && web.judge_frame(side, "https://a.test/f"));
    assert!(!web.judge_frame(side, "https://b.test/"));
    app.told(&[&format!(
        "Remote {{ view: {side:?}, event: Blocked {{ url: \"https://b.test/\", verdict: {:?} }} }}",
        Verdict::Block
    )]);
    assert!(
        !web.judge(first, "https://a.test/", "GET", false, |_| true),
        "no such page"
    );
    assert!(!web.judge(side, "https://a.test/pop", "GET", true, |_| true));
    app.did(&[]);
    app.pump();
    app.did(&["load 2 https://a.test/pop 0"]);
    app.core.page_committed(side, "https://a.test/pop");

    // Released, it is not asked for its state, and comes back where it was.
    let state = |on| app.core.visible_changed(w, on);
    state(false);
    app.did(&["run 1 try{windo"]);
    state(true);
    app.core
        .control(w, WindowCommand::Release)
        .expect("a window");
    assert_eq!(app.core.native.asked.borrow().len(), 1);
    let ask = app.core.native.asked.take().pop().expect("the app's page");
    ask(STATE.into());
    app.pump();
    app.did(&["1 Hide", "free 1", "free 2"]);
    app.core.control(w, WindowCommand::Show).expect("a window");
    let log = app.core.native.log.take();
    let loads: Vec<_> = log.iter().filter(|l| l.starts_with("load")).collect();
    assert_eq!(
        loads,
        [
            "load 3 /moved?a=1&__krate_win=w1",
            "load 4 https://a.test/pop 0"
        ]
    );
}
