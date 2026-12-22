//! Global shortcuts through `RegisterHotKey`. The presses go to the message
//! window.

use std::cell::RefCell;
use std::sync::atomic::Ordering;

use windows::Win32::Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, HWND};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
};

use super::{MESSAGES, Win, callback};
use crate::hotkey::{HotKeys, windows_key};
use crate::shortcut::Shortcut;
use crate::{Error, Event, Result};

#[derive(Default)]
pub struct Keys(RefCell<HotKeys<()>>);

fn window() -> Option<HWND> {
    Some(HWND(MESSAGES.load(Ordering::Acquire) as *mut _))
}

impl Win {
    pub fn add_shortcut(&self, name: &str, keys: &Shortcut) -> Result<()> {
        let key = windows_key(&keys.key)
            .ok_or_else(|| Error::failed(format!("unknown shortcut key {:?}", keys.key)))?;
        // Keys that stay down count once.
        let mut modifiers = MOD_NOREPEAT;
        for (on, m) in [
            (keys.control, MOD_CONTROL),
            (keys.alt, MOD_ALT),
            (keys.shift, MOD_SHIFT),
            (keys.meta, MOD_WIN),
        ] {
            if on {
                modifiers |= m;
            }
        }
        let mut all = self.shortcuts.0.borrow_mut();
        let number = all.next();
        // SAFETY: called on the thread of the window.
        let done = unsafe { RegisterHotKey(window(), number as i32, modifiers, key.into()) };
        done.map_err(|e| {
            if e.code() == ERROR_HOTKEY_ALREADY_REGISTERED.to_hresult() {
                Error::failed(format!(
                    "the shortcut {keys} is taken, by another app or by Windows"
                ))
            } else {
                let why = Error::from(e);
                Error::failed(format!("registering the shortcut {keys}: {why}"))
            }
        })?;
        all.add(number, name, ());
        Ok(())
    }

    pub fn drop_shortcut(&self, name: &str) {
        let gone = self.shortcuts.0.borrow_mut().remove(name);
        release(gone);
    }

    pub fn drop_all_shortcuts(&self) {
        let gone = self.shortcuts.0.borrow_mut().clear();
        release(gone);
    }
}

fn release(keys: impl IntoIterator<Item = (u32, ())>) {
    for (number, ()) in keys {
        // SAFETY: called on the thread of the window.
        let _ = unsafe { UnregisterHotKey(window(), number as i32) };
    }
}

/// The message window got `WM_HOTKEY`.
pub fn pressed(number: usize) {
    callback((), |core| {
        let number = u32::try_from(number).unwrap_or(0);
        let name = core.native.shortcuts.0.borrow().name(number);
        if let Some(id) = name {
            core.emit(Event::Shortcut { id });
        }
    });
}
