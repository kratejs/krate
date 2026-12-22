//! Menu bars and menus that pop up. The keys of a menu bar are matched by the
//! app: with the keyboard in a webview they go to the browser process, which
//! hands them back one by one.

use std::rc::Rc;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PWSTR;

use super::window::Hwnd;
use super::{Win, wide};
use crate::keys::Accelerator;
use crate::menu::{Commands, ItemKind, MenuItem};
use crate::toolkit::{Core, Native};
use crate::{Error, Result, WindowRef};

/// The number of the first item. Those of the system's own menus are above
/// 0xf000.
const FIRST: u32 = 0x100;
const MAX_ITEMS: u32 = 0xe000;

/// The menu bar of one window.
pub struct Bar {
    /// Destroyed with its window, or when another replaces it.
    menu: HMENU,
    commands: Commands,
    keys: Vec<(Accelerator, usize)>,
}

fn item_text(item: &MenuItem, keys: bool) -> String {
    let key = Accelerator::parse(&item.accelerator).filter(|_| keys);
    match key {
        Some(key) => format!("{}\t{}", item.label, key.text()),
        None => item.label.clone(),
    }
}

/// Adds the items to a menu. Their numbers are those of [`Commands`].
fn fill(menu: HMENU, items: &[MenuItem], keys: bool, next: &mut u32) -> Result<()> {
    for (position, item) in (0u32..).zip(items) {
        let text = wide(&item_text(item, keys));
        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_STATE | MIIM_ID,
            ..MENUITEMINFOW::default()
        };
        if item.kind == ItemKind::Separator {
            info.fType = MFT_SEPARATOR;
        } else {
            info.fMask |= MIIM_STRING;
            info.dwTypeData = PWSTR(text.as_ptr().cast_mut());
            if item.disabled {
                info.fState |= MFS_DISABLED;
            }
            if item.is_submenu() {
                // SAFETY: the menu is new and is handed over below.
                let sub = unsafe { CreatePopupMenu()? };
                info.fMask |= MIIM_SUBMENU;
                info.hSubMenu = sub;
                if let Err(e) = fill(sub, &item.submenu, keys, next) {
                    // SAFETY: nobody owns it yet.
                    let _ = unsafe { DestroyMenu(sub) };
                    return Err(e);
                }
            } else {
                if *next >= MAX_ITEMS {
                    return Err(Error::failed("the menu has too many items"));
                }
                info.wID = FIRST + *next;
                *next += 1;
                if item.kind == ItemKind::Radio {
                    info.fType |= MFT_RADIOCHECK;
                }
                if item.checked {
                    info.fState |= MFS_CHECKED;
                }
            }
        }
        // SAFETY: Windows copies the text, which outlives the call.
        unsafe { InsertMenuItemW(menu, position, true, &raw const info)? };
    }
    Ok(())
}

impl Win {
    /// Gives a window a menu bar; no items take it away.
    pub fn set_menu(&self, w: Hwnd, items: &[MenuItem]) -> Result<()> {
        let Some(extra) = self.extra(w) else {
            return Err(Error::Closed);
        };
        let bar = if items.is_empty() {
            None
        } else {
            // SAFETY: the menu is new.
            let menu = unsafe { CreateMenu()? };
            if let Err(e) = fill(menu, items, true, &mut 0) {
                // SAFETY: no window has it.
                let _ = unsafe { DestroyMenu(menu) };
                return Err(e);
            }
            Some(Bar {
                menu,
                commands: Commands::new(items),
                keys: Commands::keys(items),
            })
        };
        let menu = bar.as_ref().map(|b| b.menu);
        let old = extra.bar.replace(bar);
        // SAFETY: called on the thread of the window; the old menu belongs to
        // nobody once the window has the new one.
        unsafe {
            SetMenu(w.0, menu)?;
            if let Some(old) = old {
                let _ = DestroyMenu(old.menu);
            }
        }
        Ok(())
    }
}

/// An item of the menu bar was clicked, or its key pressed.
fn clicked(core: &Core<Win>, w: Hwnd, id: WindowRef, number: usize) -> bool {
    let Some(extra) = core.native.extra(w) else {
        return false;
    };
    let clicked = extra
        .bar
        .borrow_mut()
        .as_mut()
        .and_then(|bar| Some((bar.menu, bar.commands.click(number)?)));
    let Some((menu, (item, checked, marks))) = clicked else {
        return false;
    };
    for (number, on) in marks {
        let state = if on { MF_CHECKED } else { MF_UNCHECKED };
        // SAFETY: the menu belongs to the window.
        unsafe { CheckMenuItem(menu, FIRST + number as u32, (MF_BYCOMMAND | state).0) };
    }
    core.menu_clicked(item, Some(id), checked);
    true
}

pub fn bar_clicked(core: &Core<Win>, w: Hwnd, id: WindowRef, command: u32) -> bool {
    let Some(number) = command.checked_sub(FIRST) else {
        return false;
    };
    clicked(core, w, id, number as usize)
}

fn is_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: reads the state of a key.
    unsafe { GetKeyState(i32::from(key.0)) < 0 }
}

/// Runs the item of the menu bar whose key was pressed. Tells whether there
/// is one.
pub fn key_pressed(core: &Core<Win>, w: Hwnd, id: WindowRef, key: u16) -> bool {
    let number = {
        let Some(extra) = core.native.extra(w) else {
            return false;
        };
        let bar = extra.bar.borrow();
        let held = (is_down(VK_CONTROL), is_down(VK_SHIFT), is_down(VK_MENU));
        let found = bar.iter().flat_map(|b| &b.keys).find(|(a, _)| {
            (a.command || a.control, a.shift, a.alt) == held && a.virtual_key() == Some(key)
        });
        match found {
            Some((_, number)) if !is_down(VK_LWIN) && !is_down(VK_RWIN) => *number,
            _ => return false,
        }
    };
    clicked(core, w, id, number)
}

/// Shows a menu and waits for the user.
pub fn popup(id: WindowRef, w: Hwnd, items: &[MenuItem], at: Option<(i32, i32)>) {
    let at = at.map(|(x, y)| {
        let scale = w.client().scale;
        let up = |n: i32| (f64::from(n) * scale).round() as i32;
        let mut p = POINT { x: up(x), y: up(y) };
        // SAFETY: the point is ours. A window that is gone changes nothing.
        let _ = unsafe { ClientToScreen(w.0, &raw mut p) };
        p
    });
    if let Some((item, checked)) = choose(w.0, items, at) {
        Win::current().menu_clicked(item, Some(id), checked);
    }
}

/// Shows a menu at a place on the screen, or at the pointer. The id and the
/// new state of what the user chose.
pub fn choose(w: HWND, items: &[MenuItem], at: Option<POINT>) -> Option<(String, bool)> {
    let mut p = at.unwrap_or_default();
    // SAFETY: the menu is destroyed at the end. TrackPopupMenuEx runs a
    // message loop, and nothing is borrowed here.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let chosen = fill(menu, items, false, &mut 0).map(|()| {
            if at.is_none() {
                let _ = GetCursorPos(&raw mut p);
            }
            // A menu closes when its window loses the foreground, so it needs
            // that first.
            let _ = SetForegroundWindow(w);
            let flags = (TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON).0;
            let chosen = TrackPopupMenuEx(menu, flags, p.x, p.y, w, None).0;
            // Or the next menu of the tray closes at once.
            let _ = PostMessageW(Some(w), WM_NULL, WPARAM(0), LPARAM(0));
            chosen
        });
        let _ = DestroyMenu(menu);
        let number = u32::try_from(chosen.ok()?).ok()?.checked_sub(FIRST)?;
        let (item, checked, _) = Commands::new(items).click(number as usize)?;
        Some((item, checked))
    }
}

/// The window of the app that holds a webview's keyboard.
pub fn key_from_webview(core: &Rc<Core<Win>>, parent: HWND, key: u16) -> bool {
    let w = Hwnd(parent);
    w.id().is_some_and(|id| key_pressed(core, w, id, key))
}
