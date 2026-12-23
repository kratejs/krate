//! What other threads have for the main thread.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use krate_native_platform::WindowRef;
use krate_native_renderer::window::{SurfaceEvent, WindowEvent};
use winit::event_loop::EventLoopProxy;

#[derive(Debug)]
pub enum Told {
    Window(WindowRef, WindowEvent),
    Surface(u64, SurfaceEvent),
    Displays,
}

#[derive(Default)]
struct Waiting {
    events: VecDeque<Told>,
    woken: bool,
}

pub struct Inbox {
    waiting: Mutex<Waiting>,
    changed: Condvar,
    proxy: Mutex<EventLoopProxy<()>>,
}

impl Inbox {
    pub fn new(proxy: EventLoopProxy<()>) -> Self {
        Self {
            waiting: Mutex::default(),
            changed: Condvar::new(),
            proxy: Mutex::new(proxy),
        }
    }

    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wakes both the loop and [`Self::surface_events`], whichever runs.
    pub fn wake(&self) {
        self.waiting().woken = true;
        self.changed.notify_all();
        let proxy = self.proxy.lock().unwrap_or_else(PoisonError::into_inner);
        // The loop has ended when this fails.
        let _ = proxy.send_event(());
    }

    pub fn tell(&self, told: Told) {
        self.waiting().events.push_back(told);
        self.wake();
    }

    pub fn next(&self) -> Option<Told> {
        self.waiting().events.pop_front()
    }

    /// The input of surfaces alone, and what assistive technologies want of them.
    /// Waits for some, for a wake-up or for the end of `limit`. The rest stays for
    /// the loop.
    pub fn urgent(&self, limit: Duration) -> Vec<Told> {
        use WindowEvent::{Access, AccessAction};
        let input = |t: &Told| {
            matches!(
                t,
                Told::Surface(..) | Told::Window(_, Access(_) | AccessAction(_))
            )
        };
        let quiet = |w: &mut Waiting| !w.woken && !w.events.iter().any(&input);
        let waited = self
            .changed
            .wait_timeout_while(self.waiting(), limit, quiet);
        let mut waiting = waited.unwrap_or_else(PoisonError::into_inner).0;
        waiting.woken = false;
        let mut found = Vec::new();
        let mut rest = VecDeque::new();
        for told in waiting.events.drain(..) {
            if input(&told) {
                found.push(told);
            } else {
                rest.push_back(told);
            }
        }
        waiting.events = rest;
        found
    }
}
