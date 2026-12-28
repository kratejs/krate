//! The accessibility tree of a window on the bus of AT-SPI, through AccessKit.
//!
//! AccessKit has a thread that waits for an assistive technology on the session
//! bus. Until there is one, a window costs an entry in a list.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use accesskit::{
    ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, Node, NodeId, Rect, Role,
    TreeId, TreeInfo, TreeUpdate,
};
use accesskit_unix::Adapter;
use krate_native_platform::WindowRef;
use krate_native_platform::layout::Rect as Area;
use krate_native_renderer::window::{Access, WindowEvent};

use super::inbox::{Inbox, Told};

/// Hands what the thread of AccessKit hears to the main thread.
#[derive(Clone)]
struct Ear {
    inbox: Arc<Inbox>,
    window: WindowRef,
    /// The renderer knows that somebody listens and tells all of the tree next.
    /// What it says before belongs to a tree that is gone.
    ready: Arc<AtomicBool>,
}

impl Ear {
    fn hears(&self, event: WindowEvent) {
        self.inbox.tell(Told::Window(self.window, event));
    }
}

impl ActivationHandler for Ear {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.ready.store(false, Ordering::SeqCst);
        self.hears(WindowEvent::Access(true));
        None
    }
}

impl DeactivationHandler for Ear {
    fn deactivate_accessibility(&mut self) {
        self.ready.store(false, Ordering::SeqCst);
        self.hears(WindowEvent::Access(false));
    }
}

impl ActionHandler for Ear {
    fn do_action(&mut self, request: ActionRequest) {
        self.hears(WindowEvent::AccessAction(request));
    }
}

pub struct Speech {
    ear: Ear,
    adapter: RefCell<Adapter>,
}

/// A window with nothing in it, for the moment before the renderer has told it.
fn blank() -> TreeUpdate {
    TreeUpdate {
        nodes: vec![(NodeId(1), Node::new(Role::Window))],
        tree: Some(TreeInfo::new(NodeId(1))),
        tree_id: TreeId::ROOT,
        focus: NodeId(1),
    }
}

fn rect(r: Area) -> Rect {
    let [x, y, w, h] = [r.x, r.y, r.width, r.height].map(f64::from);
    Rect::new(x, y, x + w, y + h)
}

impl Speech {
    pub fn new(inbox: Arc<Inbox>, window: WindowRef) -> Self {
        let ear = Ear {
            inbox,
            window,
            ready: Arc::default(),
        };
        let adapter = Adapter::new(ear.clone(), ear.clone(), ear.clone());
        Self {
            ear,
            adapter: RefCell::new(adapter),
        }
    }

    /// The renderer is about to hear that somebody listens.
    pub fn told(&self) {
        self.ear.ready.store(true, Ordering::SeqCst);
    }

    pub fn listens(&self) -> bool {
        self.ear.ready.load(Ordering::SeqCst)
    }

    pub fn tell(&self, access: Access) {
        if !self.listens() {
            return;
        }
        let mut adapter = self.adapter.borrow_mut();
        // The answer to a listener that came this very moment has to be a whole
        // tree. The renderer tells its own when it hears of it.
        adapter.update_if_active(|| {
            if self.listens() {
                access.update
            } else {
                blank()
            }
        });
        adapter.update_window_focus_state(access.focused);
    }

    /// Where the window is on the screen.
    pub fn moved(&self, outer: Area, inner: Area) {
        if self.listens() {
            let mut adapter = self.adapter.borrow_mut();
            adapter.set_root_window_bounds(rect(outer), rect(inner));
        }
    }
}
