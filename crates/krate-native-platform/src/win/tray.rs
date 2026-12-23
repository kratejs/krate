//! The icon in the notification area.

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NIN_SELECT, NINF_KEY, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONDATAW_0,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::desk::{Desk, callback};
use super::{icon, menus};
use crate::menu::MenuItem;
use crate::tray::{TrayEvent, TrayEventKind, TrayIcon};
use crate::winlook::copy_text;
use crate::{Error, Event, Result};

const CLASS: PCWSTR = w!("KrateTray");
/// What the icon sends its window.
const CLICKED: u32 = WM_APP + 2;
const ID: u32 = 1;

/// A window of its own that is never shown: a message-only window does not
/// hear that the taskbar was restarted, and a menu needs a window that can
/// come to the front.
struct Shown {
    window: HWND,
    data: NOTIFYICONDATAW,
    /// The app made the image, and destroys it.
    owned: bool,
    menu: Vec<MenuItem>,
}

#[derive(Default)]
pub struct Tray {
    shown: RefCell<Option<Shown>>,
    /// The message Explorer sends every window when it has a new taskbar.
    taskbar: Cell<u32>,
}

impl Drop for Shown {
    fn drop(&mut self) {
        // SAFETY: the icon, its image and the window belong to this value.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &raw const self.data);
            if self.owned {
                let _ = DestroyIcon(self.data.hIcon);
            }
            let _ = DestroyWindow(self.window);
        }
    }
}

fn new_window() -> Result<HWND> {
    // SAFETY: the names are constants and the procedure has the type of the
    // class. Registering a class again fails, which is fine.
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            lpszClassName: CLASS,
            ..WNDCLASSEXW::default()
        };
        RegisterClassExW(&raw const class);
        Ok(CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            None,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )?)
    }
}

fn add(data: &NOTIFYICONDATAW) -> bool {
    // SAFETY: the data has its size in it and is only read.
    unsafe {
        let added = Shell_NotifyIconW(NIM_ADD, data).as_bool();
        // Without the version the clicks come in another form.
        added && Shell_NotifyIconW(NIM_SETVERSION, data).as_bool()
    }
}

/// The image, and whether the app has to destroy it.
fn image(png: &[u8]) -> Result<(HICON, bool)> {
    if png.is_empty() {
        // SAFETY: an icon of the system.
        return Ok((unsafe { LoadIconW(None, IDI_APPLICATION)? }, false));
    }
    // SAFETY: asks for a number.
    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) };
    let made = icon(png, size.max(16));
    made.map(|i| (i, true))
        .ok_or_else(|| Error::failed("the icon is not a valid PNG"))
}

fn data(window: HWND, image: HICON, tip: &str) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: CLICKED,
        hIcon: image,
        Anonymous: NOTIFYICONDATAW_0 {
            uVersion: NOTIFYICON_VERSION_4,
        },
        ..NOTIFYICONDATAW::default()
    };
    copy_text(&mut data.szTip, tip);
    data
}

impl Desk {
    pub fn show_tray(&self, icon: Option<&TrayIcon>) -> Result<()> {
        // Out of the cell while Windows is asked, which may send messages.
        let old = self.tray.shown.take();
        let Some(icon) = icon else {
            return Ok(());
        };
        let (shown, done) = match old {
            Some(old) => self.change(old, icon),
            None => self
                .add(icon)
                .map_or_else(|e| (None, Err(e)), |s| (Some(s), Ok(()))),
        };
        self.tray.shown.replace(shown);
        done
    }

    fn add(&self, icon: &TrayIcon) -> Result<Shown> {
        let (image, owned) = image(&icon.png)?;
        let window = new_window()?;
        let shown = Shown {
            window,
            data: data(window, image, icon.labels().1),
            owned,
            menu: icon.menu.clone(),
        };
        // SAFETY: the name is a constant. An elevated app hears of Explorer,
        // which is not, only when it allows the message.
        unsafe {
            let message = RegisterWindowMessageW(w!("TaskbarCreated"));
            self.tray.taskbar.set(message);
            let _ = ChangeWindowMessageFilterEx(window, message, MSGFLT_ALLOW, None);
        }
        if add(&shown.data) {
            Ok(shown)
        } else {
            Err(refused())
        }
    }

    /// The icon stays as it is when the change fails.
    fn change(&self, mut shown: Shown, icon: &TrayIcon) -> (Option<Shown>, Result<()>) {
        let (image, owned) = match image(&icon.png) {
            Ok(made) => made,
            Err(e) => return (Some(shown), Err(e)),
        };
        let new = data(shown.window, image, icon.labels().1);
        // SAFETY: the data has its size in it and is only read. The image
        // that is not used any more is destroyed if it is the app's.
        unsafe {
            if !Shell_NotifyIconW(NIM_MODIFY, &raw const new).as_bool() {
                if owned {
                    let _ = DestroyIcon(image);
                }
                return (Some(shown), Err(refused()));
            }
            if shown.owned {
                let _ = DestroyIcon(shown.data.hIcon);
            }
        }
        (shown.data, shown.owned) = (new, owned);
        shown.menu.clone_from(&icon.menu);
        (Some(shown), Ok(()))
    }
}

fn refused() -> Error {
    Error::failed("Windows did not take the tray icon (is the taskbar running?)")
}

unsafe extern "system" fn on_message(h: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = callback(false, |desk| {
        if message == CLICKED {
            clicked(desk, h, wp, lp);
        } else if message != 0 && message == desk.tray.taskbar.get() {
            let data = desk.tray.shown.borrow().as_ref().map(|s| s.data);
            if !data.is_none_or(|d| add(&d)) {
                eprintln!("krate: the new taskbar did not take the tray icon");
            }
        } else {
            return false;
        }
        true
    });
    if handled {
        return LRESULT(0);
    }
    // SAFETY: these are the arguments of the message.
    unsafe { DefWindowProcW(h, message, wp, lp) }
}

fn clicked(desk: &Desk, h: HWND, wp: WPARAM, lp: LPARAM) {
    let half = |n: usize, shift: u32| (n >> shift) as u16;
    // A click comes as this message and as those of the mouse, which are left
    // out.
    let kind = match u32::from(half(lp.0 as usize, 0)) {
        NIN_SELECT => TrayEventKind::Click,
        m if m == NIN_SELECT | NINF_KEY => TrayEventKind::Click,
        WM_LBUTTONDBLCLK => TrayEventKind::DoubleClick,
        WM_CONTEXTMENU => TrayEventKind::RightClick,
        _ => return,
    };
    desk.hears.event(Event::Tray(kind.into()));
    if kind != TrayEventKind::RightClick {
        return;
    }
    let menu = desk
        .tray
        .shown
        .borrow()
        .as_ref()
        .map(|s| s.menu.clone());
    let Some(menu) = menu.filter(|m| !m.is_empty()) else {
        return;
    };
    let at = POINT {
        x: i32::from(half(wp.0, 0) as i16),
        y: i32::from(half(wp.0, 16) as i16),
    };
    desk.hears.modal(true);
    let chosen = menus::choose(h, &menu, Some(at));
    desk.hears.modal(false);
    if let Some((id, _)) = chosen
        && !id.is_empty()
    {
        desk.hears.event(Event::Tray(TrayEvent::menu(id)));
    }
}
