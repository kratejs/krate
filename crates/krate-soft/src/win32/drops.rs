//! What is dragged over and dropped on a window, and what a page drags elsewhere.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};

use krate_doc::editing::transfer::{Allowed, Effect};
use krate_native_platform::backend::win32::drag;
use krate_native_renderer::window::{DragSource, WindowEvent};
use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HWND, POINT, POINTL, S_OK,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IDataObject};
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE, DoDragDrop,
    IDropSource, IDropSource_Impl, IDropTarget, IDropTarget_Impl, RegisterDragDrop, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::{CLSID_DragDropHelper, IDropTargetHelper};
use windows::core::{BOOL, HRESULT, Ref, Result, implement};

use super::{hub, keyboard};

#[implement(IDropTarget)]
struct Target {
    window: HWND,
    /// Draws the picture of what is dragged, as the file manager does.
    helper: Option<IDropTargetHelper>,
    /// What is over the window now.
    types: RefCell<Vec<String>>,
}

fn place(at: &POINTL) -> POINT {
    POINT { x: at.x, y: at.y }
}

fn allowed(mask: DROPEFFECT) -> Allowed {
    Allowed {
        copy: mask.contains(DROPEFFECT_COPY),
        link: mask.contains(DROPEFFECT_LINK),
        moves: mask.contains(DROPEFFECT_MOVE),
        unset: false,
    }
}

fn mask(allowed: Allowed) -> DROPEFFECT {
    let mut out = DROPEFFECT_NONE;
    for (on, bit) in [
        (allowed.copy, DROPEFFECT_COPY),
        (allowed.link, DROPEFFECT_LINK),
        (allowed.moves, DROPEFFECT_MOVE),
    ] {
        if on || allowed.unset {
            out |= bit;
        }
    }
    out
}

fn effect_of(effect: DROPEFFECT) -> Effect {
    if effect.contains(DROPEFFECT_MOVE) {
        Effect::Move
    } else if effect.contains(DROPEFFECT_COPY) {
        Effect::Copy
    } else if effect.contains(DROPEFFECT_LINK) {
        Effect::Link
    } else {
        Effect::None
    }
}

fn said(effect: Effect) -> DROPEFFECT {
    match effect {
        Effect::None => DROPEFFECT_NONE,
        Effect::Copy => DROPEFFECT_COPY,
        Effect::Link => DROPEFFECT_LINK,
        Effect::Move => DROPEFFECT_MOVE,
    }
}

impl Target_Impl {
    /// Tells the app and takes its answer, which the other program waits for.
    fn ask(&self, event: WindowEvent, mask: DROPEFFECT) -> DROPEFFECT {
        let window = self.window;
        hub::with(|hub| {
            let found = hub.window(window);
            if let Some(found) = &found {
                found.drag_effect.set(Effect::None);
            }
            hub.tell_now(window, event);
            said(found.map_or(Effect::None, |w| w.drag_effect.get())) & mask
        })
    }

    fn client(&self, at: &POINTL) -> (f64, f64) {
        let mut p = place(at);
        // SAFETY: the window is the one of this target.
        let _ = unsafe { ScreenToClient(self.window, &raw mut p) };
        (f64::from(p.x), f64::from(p.y))
    }

    fn over(&self, at: &POINTL, mask: DROPEFFECT) -> DROPEFFECT {
        let (x, y) = self.client(at);
        let event = WindowEvent::DragOver {
            x,
            y,
            mods: keyboard::mods(),
            types: self.types.borrow().clone(),
            allowed: allowed(mask),
        };
        self.ask(event, mask)
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<'_, IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        *self.types.borrow_mut() = data.as_ref().map(drag::types).unwrap_or_default();
        // SAFETY: the effect goes in as what is allowed and comes out as what
        // would happen.
        unsafe {
            *effect = self.over(at, *effect);
            if let Some(helper) = &self.helper {
                let _ = helper.DragEnter(self.window, data.as_ref(), &place(at), *effect);
            }
        }
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        // SAFETY: as above.
        unsafe {
            *effect = self.over(at, *effect);
            if let Some(helper) = &self.helper {
                let _ = helper.DragOver(&place(at), *effect);
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if let Some(helper) = &self.helper {
            // SAFETY: called on the thread of the window.
            let _ = unsafe { helper.DragLeave() };
        }
        let window = self.window;
        hub::with(|hub| hub.tell_now(window, WindowEvent::DragLeave));
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<'_, IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let (x, y) = self.client(at);
        let entries = data.as_ref().map(drag::entries).unwrap_or_default();
        let event = WindowEvent::DragDrop {
            x,
            y,
            mods: keyboard::mods(),
            data: entries,
        };
        // SAFETY: as above.
        unsafe {
            *effect = self.ask(event, *effect);
            if let Some(helper) = &self.helper {
                let _ = helper.Drop(data.as_ref(), &place(at), *effect);
            }
        }
        Ok(())
    }
}

/// Lets things be dropped on a window until [`refuse`].
pub fn accept(window: HWND) {
    // SAFETY: OLE runs on this thread, and the window belongs to it.
    let done = unsafe {
        let helper = CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok();
        let target: IDropTarget = Target {
            window,
            helper,
            types: RefCell::default(),
        }
        .into();
        RegisterDragDrop(window, &target)
    };
    if let Err(e) = done {
        eprintln!("krate: a window takes no drops: {e}");
    }
}

pub fn refuse(window: HWND) {
    // SAFETY: the window is still there.
    let _ = unsafe { RevokeDragDrop(window) };
}

/// Ends the drag with the button, or with Escape.
#[implement(IDropSource)]
struct Source {
    given_up: Cell<bool>,
}

impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() || self.given_up.get() {
            DRAGDROP_S_CANCEL
        } else if keys.0 & MK_LBUTTON.0 == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Drags what a page gave, in a loop of the system that returns when it is over.
pub fn run(source: DragSource) -> Effect {
    let data = match drag::object(&source.entries) {
        Ok(data) => data,
        Err(e) => {
            eprintln!("krate: nothing could be dragged: {e}");
            return Effect::None;
        }
    };
    let from: IDropSource = Source {
        given_up: Cell::new(false),
    }
    .into();
    let mut effect = DROPEFFECT_NONE;
    // SAFETY: OLE runs on this thread, and both objects live over the loop.
    let ended = unsafe { DoDragDrop(&data, &from, mask(source.allowed), &raw mut effect) };
    if ended == DRAGDROP_S_DROP {
        effect_of(effect)
    } else {
        Effect::None
    }
}
