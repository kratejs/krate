//! The badge and the progress on the buttons in the taskbar.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{
    ITaskbarList3, TBPF_ERROR, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, FLASHW_ALL, FLASHW_STOP, FLASHW_TIMERNOFG, FLASHWINFO, FlashWindowEx, HICON,
};
use windows::core::HSTRING;

use super::window::{Extra, Hwnd};
use super::desk::Desk;
use super::wide;
use crate::badge::{BadgeChange, Progress, ProgressState, overlay};
use crate::{Error, Result};

/// The steps of a whole progress.
const STEPS: f64 = 1000.0;
const SIZE: u32 = 32;

/// What the buttons of all windows show, also of those that come later.
#[derive(Default)]
pub struct Shown {
    text: RefCell<HSTRING>,
    icon: Cell<Option<HICON>>,
    progress: Cell<Progress>,
}

impl Shown {
    pub fn nothing(&self) -> bool {
        self.icon.get().is_none() && self.progress.get().state == ProgressState::None
    }

    pub fn mark(&self, list: &ITaskbarList3, w: Hwnd) -> windows::core::Result<()> {
        let progress = self.progress.get();
        let state = match progress.state {
            ProgressState::None => TBPF_NOPROGRESS,
            ProgressState::Normal => TBPF_NORMAL,
            ProgressState::Indeterminate => TBPF_INDETERMINATE,
            ProgressState::Error => TBPF_ERROR,
            ProgressState::Paused => TBPF_PAUSED,
        };
        // SAFETY: the taskbar copies the icon and the text, which a screen
        // reader says.
        unsafe {
            list.SetProgressState(w.0, state)?;
            if progress.has_value() {
                let done = (progress.value * STEPS).round() as u64;
                list.SetProgressValue(w.0, done, STEPS as u64)?;
            }
            list.SetOverlayIcon(
                w.0,
                self.icon.get().unwrap_or_default(),
                &*self.text.borrow(),
            )
        }
    }

    fn set_icon(&self, icon: Option<HICON>) {
        if let Some(old) = self.icon.replace(icon) {
            // SAFETY: the icon was made here, and the taskbar has copies.
            let _ = unsafe { DestroyIcon(old) };
        }
    }
}

impl Desk {
    pub fn change_taskbar(&self, change: &BadgeChange) -> Result<()> {
        match change {
            BadgeChange::Text(text) => {
                let icon = if text.is_empty() {
                    None
                } else {
                    let png = overlay::picture(text, SIZE).encode();
                    let icon = super::icon(&png.map_err(Error::Failed)?, SIZE as i32);
                    Some(icon.ok_or_else(|| Error::failed("Windows did not take the badge"))?)
                };
                self.badge.set_icon(icon);
                self.badge.text.replace(wide(text));
            }
            BadgeChange::Progress(progress) => self.badge.progress.set(*progress),
            BadgeChange::Urgent(on) => {
                self.flash(*on);
                return Ok(());
            }
        }
        for (w, extra) in self.windows() {
            extra.taskbar.borrow_mut().mark(w, &self.badge)?;
        }
        Ok(())
    }

    /// Lets the buttons blink until the user comes to the window.
    fn flash(&self, on: bool) {
        for (w, _) in self.windows() {
            let info = FLASHWINFO {
                cbSize: size_of::<FLASHWINFO>() as u32,
                hwnd: w.0,
                dwFlags: if on {
                    FLASHW_ALL | FLASHW_TIMERNOFG
                } else {
                    FLASHW_STOP
                },
                ..FLASHWINFO::default()
            };
            // SAFETY: the structure has the size it says.
            let _ = unsafe { FlashWindowEx(&raw const info) };
        }
    }

    /// The windows, in a list of its own because Windows may call back.
    pub fn windows(&self) -> Vec<(Hwnd, Rc<Extra>)> {
        let all = self.extra.borrow();
        all.iter()
            .map(|(key, extra)| (Hwnd(HWND(*key as *mut _)), extra.clone()))
            .collect()
    }
}
