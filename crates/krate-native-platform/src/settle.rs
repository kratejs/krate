//! When a change of the layout is done.
//!
//! A webview has its new size at once, and its page later: the size goes to
//! another process, and WebKit even holds it back while the page has not
//! confirmed the one before. So a change is done when every page of the app
//! that can be seen has told the size its view has. Whoever wants to know
//! waits in line, and so do the events that say a view is there or gone.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Duration;

use crate::{AppHandle, Desktop, Options, ViewRef, WindowRef};

/// A page that hangs holds nobody up for longer than this. Tests of the sizes
/// give a slow machine more, in milliseconds.
fn limit() -> Duration {
    static LIMIT: OnceLock<Duration> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        let set = std::env::var("KRATE_NATIVE_SETTLE_MS").ok();
        let set = set.and_then(|ms| ms.parse().ok());
        Duration::from_millis(set.unwrap_or(1000))
    })
}

const MEASURE: &str = "innerWidth+' '+innerHeight+' '+devicePixelRatio";

pub type Then = Box<dyn FnOnce(&dyn Desktop)>;

/// What a page is known to have been told of its size.
#[derive(Default)]
pub struct Told {
    /// The size of the webview that the page has confirmed.
    size: Cell<Option<(i32, i32)>>,
    /// Counts the changes, so that an answer from before one does not count.
    changes: Cell<u64>,
    question: Cell<Question>,
}

impl Told {
    /// The view may get another size. That it comes back to the one the page
    /// has confirmed says nothing: the page may still be on its way there.
    pub fn changed(&self) {
        self.size.set(None);
        self.changes.set(self.changes.get() + 1);
    }

    /// The view has another webview now.
    pub fn forget(&self) {
        self.changed();
        self.question.set(Question::None);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Question {
    #[default]
    None,
    Open,
    /// Not answered in time. Nobody waits for this page until it answers.
    Late,
}

/// A view with a page of the app.
pub struct Shown {
    pub view: ViewRef,
    pub told: Rc<Told>,
    /// The size of the webview, in the units of the toolkit.
    pub size: (i32, i32),
    /// These units for each pixel of the page; `None` is its
    /// `devicePixelRatio`.
    pub ratio: Option<f64>,
}

/// Those who wait for the pages of a window.
#[derive(Default)]
pub struct Line {
    waiting: RefCell<VecDeque<Then>>,
    /// Grows with each time that all of them were let go.
    round: Cell<u64>,
    /// The round that has its time limit.
    limited: Cell<Option<u64>>,
}

/// A toolkit whose pages can be asked.
pub trait Pages: Desktop + Sized + 'static {
    /// The answers of a page after which it has its size, whatever it says.
    /// WebKit sends the last size once the one before is confirmed, which is
    /// no later than the first answer.
    const ANSWERS: u32;

    fn current() -> Rc<Self>;
    fn app(&self) -> (&AppHandle, &Options);
    fn line(&self, window: WindowRef) -> Option<Rc<Line>>;
    /// The loaded pages of the app in a window that can be seen.
    fn shown(&self, window: WindowRef) -> Vec<Shown>;
    fn measure(&self, view: ViewRef, js: &str, answer: Box<dyn FnOnce(String)>);
}

/// Runs `then` once every page of the window has its size, which may be now.
/// All that wait for a window run in the order they came.
pub fn when_settled<P: Pages>(app: &P, window: WindowRef, then: Then) {
    let Some(line) = app.line(window) else {
        then(app);
        return;
    };
    line.waiting.borrow_mut().push_back(then);
    check(app, window, &line);
    let round = line.round.get();
    if !line.waiting.borrow().is_empty() && line.limited.replace(Some(round)) != Some(round) {
        let (handle, options) = app.app();
        let handle = handle.clone();
        options.runtime.spawn(async move {
            tokio::time::sleep(limit()).await;
            handle.post(move |_| give_up(&*P::current(), window, round));
        });
    }
}

/// Runs `then` behind those that wait already, without a question of its own.
pub fn in_turn<P: Pages>(app: &P, window: WindowRef, then: Then) {
    match app.line(window) {
        Some(line) if !line.waiting.borrow().is_empty() => {
            line.waiting.borrow_mut().push_back(then)
        }
        _ => then(app),
    }
}

/// Runs all that wait by now. One of them may bring another, which waits for
/// its own change.
pub fn flush<P: Pages>(app: &P, line: &Line) {
    line.round.set(line.round.get() + 1);
    let count = line.waiting.borrow().len();
    for _ in 0..count {
        // Not borrowed while it runs.
        let next = line.waiting.borrow_mut().pop_front();
        let Some(then) = next else { return };
        then(app);
    }
}

fn check<P: Pages>(app: &P, window: WindowRef, line: &Line) {
    if line.waiting.borrow().is_empty() {
        return;
    }
    let mut settled = true;
    for page in app.shown(window) {
        if page.told.size.get() == Some(page.size) {
            continue;
        }
        match page.told.question.get() {
            Question::Late => {}
            Question::Open => settled = false,
            Question::None => {
                settled = false;
                ask(app, window, &page, 1);
            }
        }
    }
    if settled {
        flush(app, line);
    }
}

fn ask<P: Pages>(app: &P, window: WindowRef, page: &Shown, count: u32) {
    let (view, told, size) = (page.view, page.told.clone(), page.size);
    let changes = told.changes.get();
    told.question.set(Question::Open);
    let answer = Box::new(move |text: String| {
        told.question.set(Question::None);
        let app = P::current();
        let Some(line) = app.line(window) else { return };
        if let Some(page) = app.shown(window).into_iter().find(|p| p.view == view) {
            // It may have changed while the page answered.
            let same = page.size == size && told.changes.get() == changes;
            let count = if same { count } else { 0 };
            if same && (is_right(&page, &text) || count >= P::ANSWERS) {
                told.size.set(Some(page.size));
            } else if !line.waiting.borrow().is_empty() {
                ask(&*app, window, &page, count + 1);
                return;
            }
        }
        check(&*app, window, &line);
    });
    app.measure(view, MEASURE, answer);
}

fn is_right(page: &Shown, answer: &str) -> bool {
    let mut parts = answer.split(' ').map(|n| n.parse::<f64>().ok());
    let mut next = || parts.next().flatten();
    let (Some(width), Some(height), Some(dots)) = (next(), next(), next()) else {
        // A page that is just being replaced. The next one starts with the
        // size of its webview.
        return true;
    };
    let ratio = page.ratio.unwrap_or(dots);
    // Pages count in whole pixels.
    let same = |told: f64, size: i32| (told - f64::from(size) / ratio).abs() < 1.0;
    same(width, page.size.0) && same(height, page.size.1)
}

fn give_up<P: Pages>(app: &P, window: WindowRef, round: u64) {
    let Some(line) = app.line(window) else { return };
    if line.round.get() != round {
        return;
    }
    for page in app.shown(window) {
        if page.told.question.get() == Question::Open {
            page.told.question.set(Question::Late);
        }
    }
    flush(app, &line);
}
