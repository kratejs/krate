//! Files of other programs that are dropped on a window.
#![allow(unsafe_code)]

use std::cell::Cell;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use krate_native_renderer::window::WindowEvent;
use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL,
};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
    RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{CLSID_DragDropHelper, DragQueryFileW, HDROP, IDropTargetHelper};
use windows::core::{Ref, Result, implement};

use super::hub;

const FILES: FORMATETC = FORMATETC {
    cfFormat: CF_HDROP.0,
    ptd: std::ptr::null_mut(),
    dwAspect: DVASPECT_CONTENT.0,
    lindex: -1,
    tymed: TYMED_HGLOBAL.0 as u32,
};

#[implement(IDropTarget)]
struct Target {
    window: HWND,
    /// Draws the picture of what is dragged, as the file manager does.
    helper: Option<IDropTargetHelper>,
    takes: Cell<bool>,
}

fn paths(data: &IDataObject) -> Vec<PathBuf> {
    // SAFETY: the medium is that of the format and is released once; the buffers
    // have the lengths that are asked for.
    unsafe {
        let files = FILES;
        let Ok(mut medium) = data.GetData(&raw const files) else {
            return Vec::new();
        };
        let drop = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        let path = |i| {
            let length = DragQueryFileW(drop, i, None) as usize;
            let mut text = vec![0u16; length + 1];
            let length = DragQueryFileW(drop, i, Some(&mut text)) as usize;
            std::ffi::OsString::from_wide(&text[..length]).into()
        };
        let all = (0..count).map(path).collect();
        ReleaseStgMedium(&raw mut medium);
        all
    }
}

fn place(at: &POINTL) -> POINT {
    POINT { x: at.x, y: at.y }
}

impl Target_Impl {
    fn effect(&self, allowed: DROPEFFECT) -> DROPEFFECT {
        if self.takes.get() && allowed.contains(DROPEFFECT_COPY) {
            DROPEFFECT_COPY
        } else {
            DROPEFFECT_NONE
        }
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
        // SAFETY: the effect goes in as what is allowed and comes out as what
        // would happen.
        unsafe {
            let files = FILES;
            let has = |d: &IDataObject| d.QueryGetData(&raw const files).is_ok();
            self.takes.set(data.as_ref().is_some_and(has));
            *effect = self.effect(*effect);
            if let Some(helper) = &self.helper {
                let _ = helper.DragEnter(self.window, data.as_ref(), &place(at), *effect);
            }
        }
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        // SAFETY: as above.
        unsafe {
            *effect = self.effect(*effect);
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
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<'_, IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let mut p = place(at);
        // SAFETY: as above.
        unsafe {
            *effect = self.effect(*effect);
            if let Some(helper) = &self.helper {
                let _ = helper.Drop(data.as_ref(), &p, *effect);
            }
            let _ = ScreenToClient(self.window, &raw mut p);
        }
        let paths = data.as_ref().map(paths).unwrap_or_default();
        if !paths.is_empty() {
            let at = Some((f64::from(p.x), f64::from(p.y)));
            // The other program waits for the answer, so the page hears of it later.
            hub::with(|hub| hub.tell_later(self.window, WindowEvent::Drop { paths, at }));
        }
        Ok(())
    }
}

/// Lets files be dropped on a window until [`refuse`].
pub fn accept(window: HWND) {
    // SAFETY: OLE runs on this thread, and the window belongs to it.
    let done = unsafe {
        let helper = CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok();
        let target: IDropTarget = Target {
            window,
            helper,
            takes: Cell::new(false),
        }
        .into();
        RegisterDragDrop(window, &target)
    };
    if let Err(e) = done {
        eprintln!("krate: a window takes no files: {e}");
    }
}

pub fn refuse(window: HWND) {
    // SAFETY: the window is still there.
    let _ = unsafe { RevokeDragDrop(window) };
}
