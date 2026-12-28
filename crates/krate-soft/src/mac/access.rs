//! What VoiceOver and the like see of a window, through AccessKit.
//!
//! AppKit asks the view for its parts. Until somebody does, there is no tree; the
//! first question makes the renderer send one, and then what changes in it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use accesskit::{ActionHandler, ActionRequest, ActivationHandler, TreeUpdate};
use accesskit_macos::Adapter;
use krate_native_platform::WindowRef;
use krate_native_platform::backend::mac::soon;
use krate_native_renderer::window::{Access, WindowEvent};
use objc2::runtime::AnyObject;
use objc2_foundation::NSPoint;

use super::kit;
use super::view::Canvas;

/// Tells a window something once AppKit's question has its answer.
fn later(id: WindowRef, event: WindowEvent) {
    soon(move || kit((), |kit| kit.tell(id, event)));
}

/// Somebody asked for the tree.
struct Asked {
    id: WindowRef,
    told: Rc<Cell<bool>>,
}

impl ActivationHandler for Asked {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        if !self.told.replace(true) {
            later(self.id, WindowEvent::Access(true));
        }
        None
    }
}

struct Acts(WindowRef);

impl ActionHandler for Acts {
    fn do_action(&mut self, request: ActionRequest) {
        later(self.0, WindowEvent::AccessAction(request));
    }
}

pub struct Voice {
    adapter: RefCell<Adapter>,
    id: WindowRef,
    told: Rc<Cell<bool>>,
}

impl Voice {
    pub fn new(view: &Canvas, id: WindowRef) -> Self {
        let view: *const Canvas = view;
        // SAFETY: a live view, which the adapter only holds weakly.
        let adapter = unsafe { Adapter::new(view.cast_mut().cast(), false, Acts(id)) };
        Self {
            adapter: RefCell::new(adapter),
            id,
            told: Rc::default(),
        }
    }

    fn asked(&self) -> Asked {
        Asked {
            id: self.id,
            told: self.told.clone(),
        }
    }

    /// Answers a question of AppKit. The objects are autoreleased. There is no
    /// answer to one that comes while the tree changes.
    fn answer(
        &self,
        question: impl FnOnce(&mut Adapter, &mut Asked) -> *mut AnyObject,
    ) -> *mut AnyObject {
        let Ok(mut adapter) = self.adapter.try_borrow_mut() else {
            return std::ptr::null_mut();
        };
        question(&mut adapter, &mut self.asked())
    }

    pub fn children(&self) -> *mut AnyObject {
        self.answer(|adapter, asked| adapter.view_children(asked).cast())
    }

    pub fn focus(&self) -> *mut AnyObject {
        self.answer(|adapter, asked| adapter.focus(asked).cast())
    }

    pub fn hit_test(&self, at: NSPoint) -> *mut AnyObject {
        // AccessKit is built on an older version of the bindings.
        let at = objc2_foundation_old::NSPoint::new(at.x, at.y);
        self.answer(|adapter, asked| adapter.hit_test(at, asked).cast())
    }

    /// The renderer sends a tree, or what changed in it.
    pub fn update(&self, access: Access) {
        let Access { update, focused } = access;
        // AppKit asks again when it is told of a change, so nothing is borrowed
        // then.
        let changed = self.adapter.borrow_mut().update_if_active(|| update);
        if let Some(changed) = changed {
            changed.raise();
        }
        let moved = self.adapter.borrow_mut().update_view_focus_state(focused);
        if let Some(moved) = moved {
            moved.raise();
        }
    }
}
