//! The app of these tests, and how another thread that plays the user reaches it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use krate_doc::Doc;
use krate_native_platform::layout::Rect;
use krate_native_platform::{Handler, Options, Request, Response, ResponseFuture, WindowRef};
use krate_native_renderer::window::*;
use krate_soft::Cpu;

pub const WINDOW: WindowRef = WindowRef(7);
pub const PATIENCE: Duration = Duration::from_secs(10);

struct Nobody;

impl Handler for Nobody {
    fn handle(self: Arc<Self>, _: Request) -> ResponseFuture {
        Box::pin(async { Response::new(http::StatusCode::NOT_FOUND) })
    }
}

#[derive(Debug, PartialEq)]
pub enum Heard {
    Window(WindowEvent),
    Surface(SurfaceEvent),
}

/// What the user asks the app to do, on the main thread.
pub type Job = Box<dyn FnOnce(&Recorder) + Send>;

/// The app: it writes down what it hears and draws one page.
pub struct Recorder {
    pub kit: Rc<dyn Toolkit>,
    pub window: RefCell<Option<Rc<dyn OsWindow>>>,
    pub surface: RefCell<Option<Rc<dyn Surface>>>,
    frame: Rc<krate_doc::tiles::Frame>,
    heard: Sender<Heard>,
    jobs: Receiver<Job>,
    pub drawn: Cell<u32>,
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
        // OLE needs a synchronous answer before returning to the source.
        // X11 exercises its separate, asynchronous answers in x11.rs.
        #[cfg(windows)]
        if super::win32::accepts_files(&event) {
            self.window
                .borrow()
                .as_ref()
                .expect("a window")
                .drag_answer(krate_doc::editing::transfer::Effect::Copy);
        }
        if event == WindowEvent::Paint {
            let window = self.window.borrow().clone().expect("a window");
            let (width, height) = window.size();
            window.present(&Scene {
                clear: false,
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
    // The scene clips this page to the left half. Cover the 420 × 260
    // resize as well as the original 300 × 200 window.
    options.viewport = (210, 260);
    let html = "<!doctype html><body style='margin:0;background:#00ff00'>";
    let mut doc = Doc::load(html, &options);
    doc.resolve();
    doc.record()
}

/// The way to the app.
pub struct Line {
    ask: Sender<Job>,
    hears: Receiver<Heard>,
    wake: Waker,
}

impl Line {
    pub fn on_app<T: Send + 'static>(
        &self,
        job: impl FnOnce(&Recorder) -> T + Send + 'static,
    ) -> T {
        let (tx, rx) = channel();
        let job: Job = Box::new(move |app| drop(tx.send(job(app))));
        self.ask.send(job).expect("the app runs");
        (self.wake)();
        rx.recv_timeout(PATIENCE).expect("the app answers")
    }

    pub fn hears(&self, what: &str, mut wanted: impl FnMut(&Heard) -> bool) -> Heard {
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
}

/// The loop ends however the test does.
impl Drop for Line {
    fn drop(&mut self) {
        let _ = self.ask.send(Box::new(|app| {
            app.surface.take();
            app.window.take();
            app.kit.quit();
        }));
        (self.wake)();
    }
}

/// Runs the app here and the user on another thread.
pub fn run(user: impl FnOnce(Line) + Send + 'static) {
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
    let system: &dyn WindowSystem = &Cpu;
    #[cfg(all(feature = "gpui", windows, target_arch = "x86_64"))]
    let system: &dyn WindowSystem = if std::env::args().any(|arg| arg == "gpui") {
        &krate_soft::Gpui
    } else {
        system
    };
    assert!(system.probe().available, "{:?}", system.probe());
    let ends = system.start(&options).expect("a display");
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
    let line = Line { ask, hears, wake };
    let user = std::thread::spawn(move || user(line));
    let recorder = Rc::downgrade(&app);
    ends.run(app).expect("the loop ran");
    assert!(
        recorder.upgrade().is_none(),
        "loop retained the app after quit"
    );
    if user.join().is_err() {
        std::process::exit(1);
    }
}
