//! Menus, lists and dialogs: pictures of the renderer in windows of their own.
//!
//! A menu never takes the keyboard from the window it belongs to. While one is open
//! it has the pointer of all windows of the app, the window hands it its keys, and
//! a press in another program takes the focus from the window, which ends the menu.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use krate_doc::{Image, KeyPress};
use krate_native_platform::backend::win32::Hwnd;
use krate_native_platform::layout::Rect;
use krate_native_platform::{Error, Result};
use krate_native_renderer::window::{Surface, SurfaceEvent, SurfaceKind, WindowEvent};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUNDSMALL,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, GetDC, PAINTSTRUCT, ReleaseDC};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetCapture, ReleaseCapture, SetCapture, SetFocus,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use super::canvas::Canvas;
use super::hub::{self, Hub};
use super::keyboard::Keyboard;
use super::math::{Wheel, point};
use super::window::origin;

const MENU_CLASS: PCWSTR = w!("KrateNativeMenu");
const DIALOG_CLASS: PCWSTR = w!("KrateNativeDialog");

pub fn register_classes() -> Result<()> {
    for (name, style) in [
        (MENU_CLASS, CS_DROPSHADOW),
        (DIALOG_CLASS, WNDCLASS_STYLES(0)),
    ] {
        // SAFETY: the structure is complete and is copied.
        unsafe {
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style,
                lpfnWndProc: Some(on_message),
                hInstance: GetModuleHandleW(None)?.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: name,
                ..WNDCLASSEXW::default()
            };
            if RegisterClassExW(&raw const class) == 0 {
                return Err(windows::core::Error::from_thread().into());
            }
        }
    }
    Ok(())
}

pub struct Shown {
    id: u64,
    w: HWND,
    kind: SurfaceKind,
    /// The window that takes no input meanwhile.
    owner: Option<HWND>,
    hub: Rc<Hub>,
    canvas: RefCell<Canvas>,
    visible: Cell<bool>,
    wheel: RefCell<Wheel>,
    keyboard: Keyboard,
}

thread_local! {
    static NEXT: Cell<u64> = const { Cell::new(1) };
}

/// The styles of a kind.
fn styles(kind: SurfaceKind) -> (WINDOW_STYLE, WINDOW_EX_STYLE, PCWSTR) {
    match kind {
        SurfaceKind::Dialog => (
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            WS_EX_DLGMODALFRAME,
            DIALOG_CLASS,
        ),
        SurfaceKind::Menu | SurfaceKind::List => (
            WS_POPUP,
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            MENU_CLASS,
        ),
        // Never in the way: see `WM_NCHITTEST`.
        SurfaceKind::Tip => (
            WS_POPUP,
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            MENU_CLASS,
        ),
    }
}

/// Opens a surface whose content is at a place on the screen. It is seen with its
/// first picture.
pub fn open(
    hub: &Rc<Hub>,
    kind: SurfaceKind,
    owner: Option<HWND>,
    at: Rect,
    title: &str,
) -> Result<Rc<Shown>> {
    let (style, extra, class) = styles(kind);
    let dialog = kind == SurfaceKind::Dialog;
    let mut r = RECT {
        left: at.x,
        top: at.y,
        right: at.x + at.width,
        bottom: at.y + at.height,
    };
    let dpi = owner.map_or(96, |w| Hwnd(w).dpi().unsigned_abs());
    // SAFETY: the rectangle is changed in place; Windows copies the title.
    let w = unsafe {
        if dialog {
            AdjustWindowRectExForDpi(&raw mut r, style, false, extra, dpi)?;
        }
        let title = HSTRING::from(title.replace('\0', ""));
        CreateWindowExW(
            extra,
            class,
            &title,
            style,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            owner,
            None,
            Some(GetModuleHandleW(None)?.into()),
            None,
        )?
    };
    let id = NEXT.with(|n| n.replace(n.get() + 1));
    let canvas = Canvas::new().inspect_err(|_| {
        // SAFETY: the window belongs to nobody yet.
        let _ = unsafe { DestroyWindow(w) };
    })?;
    let shown = Rc::new(Shown {
        id,
        w,
        kind,
        owner: owner.filter(|_| dialog),
        hub: hub.clone(),
        canvas: RefCell::new(canvas),
        visible: Cell::new(false),
        wheel: RefCell::default(),
        keyboard: Keyboard::default(),
    });
    // Older systems have no such attributes.
    if dialog {
        let dark = hub.desk().is_dark();
        let _ = Hwnd(w).attribute(DWMWA_USE_IMMERSIVE_DARK_MODE, &i32::from(dark));
    } else {
        let _ = Hwnd(w).attribute(DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_ROUNDSMALL.0);
    }
    let entry = Rc::downgrade(&shown);
    hub.surfaces.borrow_mut().insert(w.0 as isize, entry);
    if let Some(owner) = shown.owner {
        // SAFETY: called on the thread of the window.
        let _ = unsafe { EnableWindow(owner, false) };
    }
    Ok(shown)
}

impl Shown {
    pub fn tell(&self, event: SurfaceEvent) {
        self.hub.tell_surface(self.id, event);
    }

    /// A wheel turned somewhere on the screen.
    pub fn wheel(&self, delta: i32, (x, y): (i32, i32)) {
        let steps = self.wheel.borrow_mut().whole(delta);
        if steps != 0 {
            self.tell(SurfaceEvent::Wheel(x, y, -steps));
        }
    }

    /// Where a position in the window is on the screen.
    fn on_screen(&self, lp: LPARAM) -> (i32, i32) {
        let ((x, y), (ox, oy)) = (point(lp.0), origin(self.w).unwrap_or_default());
        (x + ox, y + oy)
    }

    fn handle(&self, message: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let done = Some(LRESULT(0));
        let button = |down: bool, n: u8| {
            let (x, y) = self.on_screen(lp);
            self.tell(if down {
                SurfaceEvent::Down(x, y, n)
            } else {
                SurfaceEvent::Up(x, y, n)
            });
            done
        };
        let key = |press: KeyPress| self.tell(SurfaceEvent::Key(press.key, press.mods));
        match message {
            WM_CLOSE => {
                self.tell(SurfaceEvent::Close);
                done
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            // What is under a tooltip gets the pointer.
            WM_NCHITTEST if self.kind == SurfaceKind::Tip => {
                Some(LRESULT(HTTRANSPARENT as isize))
            }
            WM_PAINT => {
                self.paint();
                done
            }
            WM_MOUSEACTIVATE if self.kind != SurfaceKind::Dialog => {
                Some(LRESULT(MA_NOACTIVATE as isize))
            }
            WM_MOUSEMOVE => {
                let (x, y) = self.on_screen(lp);
                self.tell(SurfaceEvent::Move(x, y));
                done
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP => button(message == WM_LBUTTONDOWN, 1),
            WM_MBUTTONDOWN | WM_MBUTTONUP => button(message == WM_MBUTTONDOWN, 2),
            WM_RBUTTONDOWN | WM_RBUTTONUP => button(message == WM_RBUTTONDOWN, 3),
            WM_MOUSEWHEEL => {
                let delta = i32::from(((wp.0 >> 16) as u16).cast_signed());
                self.wheel(delta, point(lp.0));
                done
            }
            WM_KEYDOWN => {
                self.keyboard.down(self.w, wp, lp, false).map(key);
                done
            }
            WM_CHAR => {
                for event in self.keyboard.written(wp.0 as u16) {
                    if let WindowEvent::Press(press) = event {
                        key(press);
                    }
                }
                done
            }
            WM_NCLBUTTONDOWN | WM_SYSCOMMAND => {
                self.hub.set_modal(true);
                // SAFETY: these are the arguments of the message.
                let answer = unsafe { DefWindowProcW(self.w, message, wp, lp) };
                self.hub.set_modal(false);
                Some(answer)
            }
            _ => None,
        }
    }

    fn whole(&self) -> Rect {
        let (width, height) = self.canvas.borrow().size();
        Rect::new(0, 0, width.cast_signed(), height.cast_signed())
    }

    fn paint(&self) {
        let mut ps = PAINTSTRUCT::default();
        // SAFETY: called for WM_PAINT.
        unsafe {
            let dc = BeginPaint(self.w, &raw mut ps);
            self.canvas.borrow().show(dc, &[self.whole()]);
            let _ = EndPaint(self.w, &raw const ps);
        }
    }

    fn draw(&self, image: &Image) -> Result<()> {
        if image.width == 0 || image.height == 0 {
            return Err(Error::failed("the picture is empty"));
        }
        {
            let mut canvas = self.canvas.borrow_mut();
            canvas.resize((image.width, image.height))?;
            let from = image.rgba.as_chunks::<4>().0;
            for (to, [r, g, b, _]) in canvas.pixels().iter_mut().zip(from) {
                *to = u32::from_be_bytes([0xff, *r, *g, *b]);
            }
        }
        if !self.visible.replace(true) {
            // WM_PAINT shows the picture.
            let how = if self.kind == SurfaceKind::Dialog {
                SW_SHOW
            } else {
                SW_SHOWNOACTIVATE
            };
            // SAFETY: called on the thread of the window.
            let _ = unsafe { ShowWindow(self.w, how) };
        }
        // SAFETY: the context goes back at once.
        unsafe {
            let dc = GetDC(Some(self.w));
            self.canvas.borrow().show(dc, &[self.whole()]);
            ReleaseDC(Some(self.w), dc);
        }
        Ok(())
    }
}

impl Surface for Shown {
    fn id(&self) -> u64 {
        self.id
    }

    fn put(&self, image: &Image) {
        if let Err(e) = self.draw(image) {
            eprintln!("krate: a menu or dialog could not be drawn: {e}");
        }
    }

    fn origin(&self) -> Option<(i32, i32)> {
        origin(self.w)
    }

    fn grab(&self) -> bool {
        // The window has to hear when the button goes up.
        let windows = self.hub.windows.borrow();
        let mut all = windows.values().filter_map(|(_, w)| w.upgrade());
        if all.any(|w| w.is_pressed()) {
            return false;
        }
        drop(windows);
        self.hub.grab.set(Some(self.w.0 as isize));
        // SAFETY: called on the thread of the window.
        unsafe { SetCapture(self.w) };
        true
    }

    fn ungrab(&self) {
        if self.hub.grab.get() == Some(self.w.0 as isize) {
            self.hub.grab.set(None);
        }
        // SAFETY: called on the thread of the window.
        unsafe {
            if GetCapture() == self.w {
                let _ = ReleaseCapture();
            }
        }
    }

    fn focus(&self) {
        if self.kind == SurfaceKind::Dialog {
            // SAFETY: called on the thread of the window.
            unsafe {
                let _ = SetForegroundWindow(self.w);
                let _ = SetFocus(Some(self.w));
            }
        }
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        self.ungrab();
        self.hub.surfaces.borrow_mut().remove(&(self.w.0 as isize));
        // The owner first: Windows would bring another program to the front if it
        // took no input when the dialog goes.
        if let Some(owner) = self.owner {
            let more = self.hub.surfaces.borrow();
            let more = more.values().filter_map(std::rc::Weak::upgrade);
            if !{ more }.any(|s| s.owner == Some(owner)) {
                // SAFETY: called on the thread of the window.
                let _ = unsafe { EnableWindow(owner, true) };
            }
        }
        // SAFETY: the window belongs to this value.
        let _ = unsafe { DestroyWindow(self.w) };
    }
}

unsafe extern "system" fn on_message(h: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let answer = hub::with(|hub| hub.surface(h)?.handle(message, wp, lp));
    // SAFETY: these are the arguments of the message.
    answer.unwrap_or_else(|| unsafe { DefWindowProcW(h, message, wp, lp) })
}
