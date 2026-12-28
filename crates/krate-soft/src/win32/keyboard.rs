//! Asks Windows what [`super::keys`] needs to name a key.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};

use krate_doc::{KeyPress, MOD_ALT, MOD_CTRL, MOD_META, MOD_SHIFT};
use krate_native_renderer::window::{Mods, WindowEvent};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetKeyboardLayout, GetKeyboardState, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW,
    ToUnicodeEx, VIRTUAL_KEY, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LWIN, VK_MENU, VK_RCONTROL,
    VK_RMENU, VK_RWIN, VK_SHIFT, VkKeyScanExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageTime, MSG, PEEK_MESSAGE_REMOVE_TYPE, PM_NOREMOVE, PM_REMOVE, PeekMessageW, WM_CHAR,
    WM_DEADCHAR, WM_KEYDOWN, WM_KEYFIRST, WM_KEYLAST, WM_KEYUP, WM_SYSCHAR, WM_SYSDEADCHAR,
    WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use super::keys::{Halves, Press, Stroke, location, place};

/// Leaves the state of the keyboard as it is, so that asking for the character of
/// a key swallows no accent. Since Windows 10 1607.
const KEEP_STATE: u32 = 4;

fn is_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: reads the state of a key.
    unsafe { GetKeyState(i32::from(key.0)) < 0 }
}

pub fn mods() -> Mods {
    [
        (is_down(VK_SHIFT), MOD_SHIFT),
        (is_down(VK_CONTROL), MOD_CTRL),
        (is_down(VK_MENU), MOD_ALT),
        (is_down(VK_LWIN) || is_down(VK_RWIN), MOD_META),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .map(|(_, bit)| bit)
    .sum()
}

fn scan_code(vk: u16) -> u16 {
    // SAFETY: only reads the current keyboard layout.
    unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC_EX) as u16 }
}

fn next_key(w: HWND, how: PEEK_MESSAGE_REMOVE_TYPE) -> Option<MSG> {
    let mut m = MSG::default();
    // SAFETY: the message is written when the answer is true.
    let found = unsafe { PeekMessageW(&raw mut m, Some(w), WM_KEYFIRST, WM_KEYLAST, how) };
    found.as_bool().then_some(m)
}

/// The keyboard of one window.
#[derive(Default)]
pub struct Keyboard {
    halves: RefCell<Halves>,
    /// The layout that was asked last whether it has AltGr.
    layout: Cell<(isize, bool)>,
}

impl Keyboard {
    /// Whether the right Alt chooses characters on the layout in use.
    fn has_alt_graph(&self) -> bool {
        // SAFETY: asks for the layout of this thread.
        let layout = unsafe { GetKeyboardLayout(0) };
        let key = layout.0 as isize;
        let (known, has) = self.layout.get();
        if known == key && key != 0 {
            return has;
        }
        let needs_both = |c: u16| {
            // SAFETY: only reads the layout.
            let found = unsafe { VkKeyScanExW(c, layout) };
            found != -1 && (found >> 8) & 6 == 6
        };
        let has = (0x20..0x250).chain([0x20ac]).any(needs_both);
        self.layout.set((key, has));
        has
    }

    /// Whether this is the left Ctrl that Windows makes up for AltGr. The right Alt
    /// comes with it.
    fn is_made_up(&self, w: HWND, vk: VIRTUAL_KEY, stroke: Stroke) -> bool {
        if vk != VK_CONTROL || stroke.extended || !self.has_alt_graph() {
            return false;
        }
        // SAFETY: the time of the message that is being handled.
        let now = unsafe { GetMessageTime() }.cast_unsigned();
        next_key(w, PM_NOREMOVE).is_some_and(|m| {
            let kinds = [WM_KEYDOWN, WM_SYSKEYDOWN, WM_KEYUP, WM_SYSKEYUP];
            kinds.contains(&m.message)
                && m.wParam.0 == usize::from(VK_MENU.0)
                && Stroke::new(m.lParam.0).extended
                && m.time == now
        })
    }

    /// The characters a key writes with these modifiers. A dead key writes its
    /// accent.
    fn plain(vk: VIRTUAL_KEY, scan: u16) -> String {
        let mut state = [0u8; 256];
        let mut out = [0u16; 8];
        // SAFETY: the buffers have the lengths the functions take.
        let n = unsafe {
            let _ = GetKeyboardState(&mut state);
            for key in [
                VK_CONTROL,
                VK_LCONTROL,
                VK_RCONTROL,
                VK_MENU,
                VK_LMENU,
                VK_RMENU,
            ] {
                state[usize::from(key.0)] = 0;
            }
            let layout = Some(GetKeyboardLayout(0));
            let vk = u32::from(vk.0);
            ToUnicodeEx(vk, scan.into(), &state, &mut out, KEEP_STATE, layout)
        };
        let n = (n.unsigned_abs() as usize).min(out.len());
        String::from_utf16_lossy(&out[..n])
    }

    /// `WM_KEYDOWN` and `WM_SYSKEYDOWN`. The characters of the key are already in
    /// the queue, because the loop translates a message before it hands it out;
    /// they are taken here unless they have to `stay` for Windows.
    pub fn down(&self, w: HWND, wp: WPARAM, lp: LPARAM, stay: bool) -> Option<KeyPress> {
        let vk = VIRTUAL_KEY(wp.0 as u16);
        let stroke = Stroke::for_key(vk.0, lp.0, scan_code)?;
        if self.is_made_up(w, vk, stroke) {
            return None;
        }
        let (mut units, mut dead) = (Vec::new(), false);
        while let Some(m) = next_key(w, PM_NOREMOVE).filter(|_| !stay) {
            match m.message {
                WM_CHAR | WM_SYSCHAR => units.push(m.wParam.0 as u16),
                WM_DEADCHAR | WM_SYSDEADCHAR => dead = true,
                _ => break,
            }
            next_key(w, PM_REMOVE);
        }
        let mods = mods();
        let written = self.halves.borrow_mut().join(&units);
        let press = Press {
            vk: vk.0,
            mods,
            written: &written,
            dead,
            plain: &Self::plain(vk, stroke.scan),
            alt_graph: vk == VK_MENU && stroke.extended && self.has_alt_graph(),
        };
        Some(told(press.name()?, stroke, stroke.repeat))
    }

    pub fn up(&self, w: HWND, wp: WPARAM, lp: LPARAM) -> Option<KeyPress> {
        let vk = VIRTUAL_KEY(wp.0 as u16);
        let stroke = Stroke::for_key(vk.0, lp.0, scan_code)?;
        if self.is_made_up(w, vk, stroke) {
            return None;
        }
        let press = Press {
            vk: vk.0,
            mods: mods(),
            plain: &Self::plain(vk, stroke.scan),
            alt_graph: vk == VK_MENU && stroke.extended && self.has_alt_graph(),
            ..Press::default()
        };
        Some(told(press.name()?, stroke, false))
    }

    /// `WM_CHAR` from a Unicode packet, another program or an input method.
    pub fn written(&self, unit: u16) -> Vec<WindowEvent> {
        let text = self.halves.borrow_mut().join(&[unit]);
        if text.is_empty() || text.chars().any(char::is_control) {
            return Vec::new();
        }
        let press = KeyPress {
            key: text,
            ..KeyPress::default()
        };
        vec![
            WindowEvent::Press(press.clone()),
            WindowEvent::Release(press),
        ]
    }
}

fn told((key, mods): (String, Mods), stroke: Stroke, repeat: bool) -> KeyPress {
    let code = place(stroke.scan, stroke.extended).unwrap_or_default();
    KeyPress {
        key,
        code,
        location: location(code),
        mods,
        repeat,
        commands: None,
    }
}
