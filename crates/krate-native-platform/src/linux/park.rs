//! Hidden windows without webviews. A window that is released keeps its place,
//! its layout and the state of its pages, and gives the memory of its webviews
//! back; showing it brings the pages back.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use super::ffi::NULL;
use super::window::{View, Webviews, Window};
use super::{Gtk, after, api, current, memory, next};
use crate::restore::{MEMORY_PRESSURE, PageState, READ_STATE};
use crate::settle;
use crate::{Error, Event, Result, ViewRef, WindowEventKind};

/// How long the pages have to tell their state. Nobody waits for it: the
/// window is hidden already.
const WAIT: Duration = Duration::from_secs(10);

/// The pages that have not answered yet, each with the route WebKit reports.
type Waiting = Rc<RefCell<HashMap<ViewRef, (Rc<View>, String)>>>;

fn settle(w: &Window, round: u64, waiting: &Waiting, id: ViewRef, answer: &str) {
    let Some((view, route)) = waiting.borrow_mut().remove(&id) else {
        return;
    };
    match &view.remote {
        Some(page) => page.commit(&route),
        None => drop(view.state.replace(PageState::parse(answer, &route))),
    }
    if waiting.borrow().is_empty() {
        current().released(w, round);
    }
}

impl Gtk {
    /// Hides the window and destroys its webviews once every page told where
    /// it is. A page that does not answer comes back on its route.
    pub fn release(&self, w: &Rc<Window>) {
        if w.webviews.get() != Webviews::Live {
            return;
        }
        let round = next(&self.next_round);
        w.webviews.set(Webviews::Leaving(round));
        settle::flush(self, &w.line);
        // SAFETY: the window is alive.
        unsafe { (api().gtk.gtk_widget_hide)(w.widget) };
        let views = w.live_views();
        let waiting: Waiting = Rc::new(RefCell::new(
            views
                .iter()
                .map(|v| (v.id, (v.clone(), v.route())))
                .collect(),
        ));
        for v in views {
            let (w, waiting, id) = (w.clone(), waiting.clone(), v.id);
            if v.remote.is_some() {
                // Nothing of the app runs there. Later, because the window
                // counts as released with the last answer.
                after(Duration::ZERO, move || settle(&w, round, &waiting, id, ""));
                continue;
            }
            v.ask(READ_STATE, move |answer| {
                settle(&w, round, &waiting, id, &answer);
            });
        }
        let w = w.clone();
        after(WAIT, move || {
            let late: Vec<ViewRef> = waiting.borrow().keys().copied().collect();
            for id in late {
                settle(&w, round, &waiting, id, "");
            }
        });
    }

    /// The end of a release, unless the window was shown or closed meanwhile.
    fn released(&self, w: &Window, round: u64) {
        if w.webviews.get() != Webviews::Leaving(round) || self.window(w.id).is_err() {
            return;
        }
        w.read_ratios();
        drop(w.panes.take());
        for v in w.views.borrow().iter() {
            v.set_widget(NULL);
        }
        let root = w.root.replace(NULL);
        w.webviews.set(Webviews::Gone);
        // SAFETY: the tree of panes with every webview; nothing points into
        // it any more.
        unsafe { (api().gtk.gtk_widget_destroy)(root) };
        self.emit(Event::Window {
            window: w.id,
            kind: WindowEventKind::Released,
        });
        memory::trim_soon();
    }

    /// Gives a released window its webviews back, or stops a release that
    /// still waits for the pages.
    pub fn revive(&self, w: &Window) -> Result<()> {
        match w.webviews.get() {
            Webviews::Live => return Ok(()),
            Webviews::Leaving(_) => {
                w.webviews.set(Webviews::Live);
                return Ok(());
            }
            Webviews::Gone => {}
        }
        let views = w.views.borrow().clone();
        for v in &views {
            // Set at once, so that the next one is related to it and shares
            // its web process.
            match self.new_webview(v.remote.as_deref()) {
                Ok(widget) => v.set_widget(widget),
                Err(e) => {
                    for v in w.live_views() {
                        let widget = v.widget();
                        v.set_widget(NULL);
                        // SAFETY: just created and in no container.
                        unsafe { (api().gtk.gtk_widget_destroy)(widget) };
                    }
                    return Err(Error::failed(format!("the pages cannot come back: {e}")));
                }
            }
        }
        w.webviews.set(Webviews::Live);
        for v in &views {
            self.set_up(v);
        }
        w.clear_views();
        self.apply_layout(w);
        self.emit(Event::Window {
            window: w.id,
            kind: WindowEventKind::Restored,
        });
        for v in &views {
            v.come_back();
        }
        Ok(())
    }

    /// Tells the pages of a window that it was hidden, and gives free memory
    /// back to the system.
    pub fn memory_pressure(&self, w: &Window) {
        for v in w.live_views().iter().filter(|v| v.remote.is_none()) {
            v.run(MEMORY_PRESSURE);
        }
        memory::trim_soon();
    }

    /// Whether closing `w` releases it instead: with `keep_alive` the last
    /// window with webviews stays, so that it can be shown again. No more than
    /// one window is kept, so a long-running app does not collect them.
    pub fn parks(&self, w: &Window) -> bool {
        self.options.keep_alive
            && w.webviews.get() == Webviews::Live
            && self.windows.borrow().values().all(|o| o.id == w.id)
    }
}
