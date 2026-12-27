//! A view: a page, its place in a window, and the order in which things happen
//! to it.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use krate_doc::CursorIcon;
use krate_doc::tiles::Frame;
use krate_native_platform::layout::Rect;
use krate_native_platform::{ViewRef, WindowRef};

use crate::native::{self, core};
use crate::net::{PageNet, outside};
use crate::page::{Ask, Page};
use crate::popup;

/// How long the scripts of a new document wait for its first picture. A window
/// may not be drawn at all.
const FIRST_PICTURE: Duration = Duration::from_millis(100);

type Task = Box<dyn FnOnce(&mut Page)>;

pub struct View {
    pub id: ViewRef,
    pub window: WindowRef,
    /// The window shows through what its page does not paint.
    pub clear: Cell<bool>,
    pub net: Rc<PageNet>,
    page: RefCell<Page>,
    /// What waits for the page. It is busy while one of its scripts shows a
    /// dialog or while it waits for a style sheet, and the app goes on meanwhile.
    tasks: RefCell<VecDeque<Task>>,
    /// In the pixels of the device, below the menu bar of the window.
    pub area: Cell<Rect>,
    /// What was drawn last.
    frame: RefCell<Option<Rc<Frame>>>,
    url: RefCell<String>,
    pub zoom: Cell<f64>,
    pub cursor: Cell<CursorIcon>,
    /// When the scripts have more to do.
    pub due: Cell<Option<Instant>>,
    /// The document was not drawn yet. Its deferred scripts wait for that until
    /// then, as those of a page wait in a browser: what the build rendered shows
    /// before they are loaded.
    fresh: Cell<Option<Instant>>,
    gone: Cell<bool>,
}

/// A new document already gets its own trim. Changes of fragment or query
/// alone need not replace the contents of the page.
fn changed_route(old: &str, new: &str, asks: &[Ask]) -> bool {
    old != new
        && !old.is_empty()
        && old.split(['?', '#']).next() != new.split(['?', '#']).next()
        && !asks.iter().any(|ask| matches!(ask, Ask::Loaded(_)))
}

impl View {
    pub fn new(id: ViewRef, window: WindowRef, net: Rc<PageNet>, page: Page) -> Rc<Self> {
        Rc::new(Self {
            id,
            window,
            clear: Cell::default(),
            net,
            page: RefCell::new(page),
            tasks: RefCell::default(),
            area: Cell::default(),
            frame: RefCell::default(),
            url: RefCell::default(),
            zoom: Cell::new(1.0),
            cursor: Cell::new(CursorIcon::Default),
            due: Cell::default(),
            fresh: Cell::default(),
            gone: Cell::new(false),
        })
    }

    /// The address of the document, with the origin the app knows. Empty before
    /// there is one.
    pub fn url(&self) -> String {
        self.url.borrow().clone()
    }

    /// Does something with the page: now, or as soon as it is free.
    pub fn with(self: &Rc<Self>, task: impl FnOnce(&mut Page) + 'static) {
        if self.gone.get() {
            return;
        }
        self.tasks.borrow_mut().push_back(Box::new(task));
        self.settle();
    }

    /// Looks at the page now, unless it is busy. What it asks for because of that
    /// is done with the next task.
    pub fn now<R>(&self, look: impl FnOnce(&mut Page) -> R) -> Option<R> {
        self.page
            .try_borrow_mut()
            .ok()
            .map(|mut page| look(&mut page))
    }

    /// Runs what waits for the page, and does what the page asks for after each.
    /// Whoever has the page now does this when it is done.
    pub fn settle(self: &Rc<Self>) {
        loop {
            let (asks, more) = {
                let Ok(mut page) = self.page.try_borrow_mut() else {
                    return;
                };
                let task = self.tasks.borrow_mut().pop_front();
                let more = task.is_some();
                if let Some(task) = task {
                    task(&mut page);
                }
                let asks = page.take_asks();
                if let Some(url) = page.url() {
                    let old = self.url.replace(outside(&url));
                    if changed_route(&old, &self.url.borrow(), &asks)
                        && let Some(window) = core().and_then(|c| c.native.window(self.window))
                    {
                        native::watch_rest(&window);
                    }
                }
                (asks, more)
            };
            let quiet = asks.is_empty();
            for ask in asks {
                self.answer(ask);
            }
            if !more && quiet {
                return;
            }
        }
    }

    fn answer(self: &Rc<Self>, ask: Ask) {
        let Some(core) = core() else { return };
        let window = core.native.window(self.window);
        match ask {
            Ask::Redraw => {
                if let Some(w) = window {
                    w.os.redraw();
                }
            }
            Ask::Cursor(icon) => {
                self.cursor.set(icon);
                if let Some(w) = window {
                    w.show_cursor();
                }
            }
            Ask::Loaded(document) => {
                self.fresh.set(Some(Instant::now() + FIRST_PICTURE));
                native::trim_soon(self.id, document);
                core.page_loaded(self.id);
            }
            Ask::Load(number, url) => native::load(self, number, url),
            Ask::Leave(url) => core.navigation_blocked(self.id, url),
            Ask::Recompose => {
                if let Some(w) = window {
                    w.recompose();
                }
            }
            Ask::Close => core.page_closed(self.id),
            Ask::Select(select) => popup::open_select(self, select),
            Ask::Date(input) => popup::open_date(self, input),
            Ask::Files(input, multiple) => popup::open_files(self, input, multiple),
            Ask::Context(target, x, y) => popup::open_context(self, target, x, y),
            Ask::Drag(dragged) => {
                if let Some(w) = window {
                    w.start_drag(self.id, *dragged);
                }
            }
            Ask::DragOver => {
                if let Some(w) = window {
                    w.stop_drag();
                }
            }
            Ask::Zoom(key) => core.zoom_key(self.window, key, |_, v| v.id == self.id),
        }
    }

    /// Runs the scripts when they have something to do.
    pub fn tick(self: &Rc<Self>, now: Instant) {
        if let Some(until) = self.fresh.get() {
            if now < until {
                self.due.set(Some(until));
                return;
            }
            self.fresh.set(None);
        }
        let due = self.due.get().is_some_and(|due| due <= now);
        if !self.net.take_woken() && !due {
            return;
        }
        self.due.set(None);
        let view = Rc::downgrade(self);
        self.with(move |page| {
            let again = page.tick().map(|after| Instant::now() + after);
            if page.unpictured()
                && let Some(window) = view.upgrade().and_then(|v| core()?.native.window(v.window))
            {
                let state = window.os.state();
                if !state.visible || state.minimized {
                    page.hear_unseen();
                }
            }
            if let Some(view) = view.upgrade() {
                view.due.set(again);
            }
        });
    }

    /// What to draw. A page that is busy shows what it did before.
    pub fn frame(self: &Rc<Self>) -> Option<Rc<Frame>> {
        if let Ok(mut page) = self.page.try_borrow_mut()
            && let Some(frame) = page.frame()
        {
            self.frame.replace(Some(Rc::new(frame)));
        }
        self.settle();
        if self.fresh.take().is_some() {
            // The scripts are due once this picture is shown.
            self.due.set(Some(Instant::now()));
            if let Some(core) = core() {
                core.native.toolkit.waker()();
            }
        }
        self.frame.borrow().clone()
    }

    /// Ends the page. When it is busy that comes after what it does.
    pub fn close(self: &Rc<Self>) {
        self.net.cancel_all();
        self.with(Page::leave);
        self.gone.set(true);
    }
}

#[test]
fn only_new_paths_in_the_same_document_request_idle_cleanup() {
    let page = "https://app.test/notes";
    let next = "https://app.test/review";
    assert!(!changed_route("", page, &[]));
    assert!(!changed_route(page, page, &[]));
    assert!(!changed_route(page, "https://app.test/notes#more", &[]));
    assert!(!changed_route(page, "https://app.test/notes?q=a#more", &[]));
    assert!(!changed_route(page, next, &[Ask::Redraw, Ask::Loaded(2)]));
    assert!(changed_route(page, next, &[Ask::Redraw]));
    assert!(changed_route(next, page, &[]));
}
