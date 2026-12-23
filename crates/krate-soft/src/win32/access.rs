//! UI Automation, through the adapter of AccessKit.
//!
//! The first question about the window makes the renderer send its tree. Until that
//! is there the adapter answers with an empty window.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use accesskit::{ActionHandler, ActionRequest, ActivationHandler, TreeUpdate};
use accesskit_windows::Adapter;
use krate_native_renderer::window::{Access, WindowEvent};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::OBJID_CLIENT;

use super::hub::wake_up;

/// What UI Automation asks for, on any thread.
type Asked = Arc<Mutex<VecDeque<ActionRequest>>>;

struct Asks(Asked);

impl ActionHandler for Asks {
    fn do_action(&mut self, request: ActionRequest) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.push_back(request);
        drop(all);
        wake_up();
    }
}

/// The tree comes later.
struct Later;

impl ActivationHandler for Later {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        None
    }
}

pub struct Accessible {
    adapter: RefCell<Adapter>,
    waiting: RefCell<VecDeque<Access>>,
    asked: Asked,
    listens: Cell<bool>,
}

impl Accessible {
    /// Before the window is asked for the first time: the adapter has to start UI
    /// Automation outside of such a question.
    pub fn new(w: HWND) -> Self {
        let asked = Asked::default();
        Self {
            adapter: RefCell::new(Adapter::new(w, false, Asks(asked.clone()))),
            waiting: RefCell::default(),
            asked,
            listens: Cell::new(false),
        }
    }

    /// `WM_GETOBJECT`. True with the answer when somebody listens from now on.
    pub fn question(&self, wp: WPARAM, lp: LPARAM) -> Option<(LRESULT, bool)> {
        // The numbers of other parts of a window are for Windows itself.
        let part = lp.0 as i32;
        if part < 0
            && part != OBJID_CLIENT.0
            && part != windows::Win32::UI::Accessibility::UiaRootObjectId
        {
            return None;
        }
        // The adapter may be at work when its own call asks the window again.
        let answer = {
            let mut adapter = self.adapter.try_borrow_mut().ok()?;
            adapter.handle_wm_getobject(wp, lp, &mut Later)?
        };
        // This calls UI Automation, which may ask again.
        let answer = answer.into();
        Some((answer, !self.listens.replace(true)))
    }

    /// The tree or what changed in it.
    pub fn update(&self, access: Access) {
        // Each one builds on the one before, so that none may be lost: what comes
        // while the adapter is at work follows with the next.
        self.waiting.borrow_mut().push_back(access);
        loop {
            let events = {
                let Ok(mut adapter) = self.adapter.try_borrow_mut() else {
                    return;
                };
                let Some(next) = self.waiting.borrow_mut().pop_front() else {
                    return;
                };
                let Access { update, focused } = next;
                let first = adapter.update_if_active(|| update);
                [first, adapter.update_window_focus_state(focused)]
            };
            // These call UI Automation too.
            for events in events.into_iter().flatten() {
                events.raise();
            }
        }
    }

    /// What was asked for since the last time.
    pub fn take_asked(&self) -> Vec<WindowEvent> {
        let mut all = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        all.drain(..).map(WindowEvent::AccessAction).collect()
    }
}
