//! Windows and their messages. Positions are those of the screen in its own
//! pixels; sizes are those of the client area in the pixels of a page.

use std::cell::{Cell, RefCell};
use std::ptr::null_mut;
use std::rc::Rc;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetMonitorInfoW,
    GetStockObject, HBRUSH, HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow, PAINTSTRUCT, ScreenToClient, UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::THBN_CLICKED;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::menus::Bar;
use super::desk::{self, Desk};
use super::{Win, callback, chrome, shortcut, wide};
use crate::chrome::Look;
use crate::chrome::frame::thumb_slot;
use crate::layout::{Axis, Rect};
use crate::toolkit::Client;
use crate::{Result, ViewRef, WindowCommand, WindowOptions, WindowRef, WindowState, winlook};
use krate_native_proto::chrome::Rgba;

/// Tells the message window that the queue has work.
pub const QUEUED: u32 = WM_APP + 1;

const CLASS: PCWSTR = w!("KrateNativeWindow");
const MESSAGE_CLASS: PCWSTR = w!("KrateNativeMessages");
/// The number of the icon in a release.
const ICON_RESOURCE: usize = 1;
/// A system without a scale has this many dots per inch.
const DPI: i32 = 96;

/// A window handle, which stays a number when its window is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hwnd(pub HWND);

/// What Windows does not remember of a window.
#[derive(Default)]
pub struct Extra {
    /// The style and place before full screen.
    before_full: Cell<Option<(isize, RECT)>>,
    on_top: Cell<bool>,
    pub bar: RefCell<Option<Bar>>,
    /// The view that had the keyboard last.
    pub focused: Cell<Option<ViewRef>>,
    pub look: RefCell<Look>,
    /// The system has dark apps.
    pub dark: Cell<bool>,
    pub taskbar: RefCell<chrome::Taskbar>,
}

impl Extra {
    /// The style, or in full screen the one that comes back.
    pub fn style(&self, w: Hwnd) -> isize {
        self.before_full.get().map_or_else(|| w.style(), |(s, _)| s)
    }

    pub fn restyle(&self, w: Hwnd, change: impl Fn(isize) -> isize) {
        if let Some((style, r)) = self.before_full.get() {
            self.before_full.set(Some((change(style), r)));
        } else {
            w.set_style(change(w.style()));
        }
        let keep = RECT::default();
        w.set_pos(keep, SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED);
    }

    fn custom(&self) -> bool {
        self.look.borrow().title_bar.is_custom()
    }
}

/// The icon of the app in both sizes: the one a release has among its
/// resources, or else the image beside the app. They stay as long as the class.
fn icons(instance: HINSTANCE, png: Option<&[u8]>) -> [HICON; 2] {
    [(SM_CXICON, SM_CYICON), (SM_CXSMICON, SM_CYSMICON)].map(|(x, y)| {
        // SAFETY: these only read, and the number is that of a resource.
        unsafe {
            let (x, y) = (GetSystemMetrics(x), GetSystemMetrics(y));
            let own = LoadImageW(
                Some(instance),
                PCWSTR(ICON_RESOURCE as *const u16),
                IMAGE_ICON,
                x,
                y,
                LR_DEFAULTCOLOR,
            );
            let own = own.ok().map(|h| HICON(h.0));
            own.or_else(|| super::icon(png?, x)).unwrap_or_default()
        }
    })
}

pub fn register_classes(png: Option<&[u8]>, procedure: WNDPROC) -> Result<()> {
    // SAFETY: the class structures are complete and are copied.
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let [large, small] = icons(instance, png);
        for (name, procedure) in [(CLASS, procedure), (MESSAGE_CLASS, Some(on_queue as _))] {
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: procedure,
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hIcon: large,
                hIconSm: small,
                lpszClassName: name,
                // No background: the window paints only where no view is, so
                // that resizing it does not flash.
                ..WNDCLASSEXW::default()
            };
            if RegisterClassExW(&raw const class) == 0 {
                return Err(windows::core::Error::from_thread().into());
            }
        }
    }
    Ok(())
}

/// Far from every screen, where a page is still drawn.
const NOWHERE: i32 = -20_000;

/// A window that is never shown and only gets messages. A top-level one,
/// because those of `HWND_MESSAGE` do not hear what the system tells all.
pub fn message_window() -> Result<Hwnd> {
    // SAFETY: the class is registered.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            MESSAGE_CLASS,
            None,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(GetModuleHandleW(None)?.into()),
            None,
        )?
    };
    Ok(Hwnd(window))
}

unsafe extern "system" fn on_queue(h: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        QUEUED => desk::callback((), |desk| desk.hears.woken()),
        WM_HOTKEY => shortcut::pressed(w.0),
        WM_RENDERFORMAT => desk::callback((), |desk| desk.keep_promise(w.0 as u32)),
        WM_RENDERALLFORMATS => desk::callback((), |desk| desk.keep_promises()),
        WM_DESTROYCLIPBOARD => desk::callback((), |desk| drop(desk.promised.take())),
        _ => {
            return super::system::message(message, w, l)
                // SAFETY: these are the arguments of the message.
                .unwrap_or_else(|| unsafe { DefWindowProcW(h, message, w, l) });
        }
    }
    LRESULT(0)
}

fn scale_up(n: i32, dpi: i32) -> i32 {
    (n.saturating_mul(dpi) + DPI / 2) / DPI
}

fn scale_down(n: i32, dpi: i32) -> i32 {
    (n.saturating_mul(DPI) + dpi / 2) / dpi
}

/// The signed halves of a mouse position.
fn point(l: LPARAM) -> (i32, i32) {
    let half = |shift: u32| i32::from((l.0 >> shift) as u16 as i16);
    (half(0), half(16))
}

impl Hwnd {
    pub fn key(self) -> isize {
        self.0.0 as isize
    }

    /// The number the app knows it by. The class has no other user of this
    /// slot.
    pub fn id(self) -> Option<WindowRef> {
        // SAFETY: reading a slot of a window is safe also when it is gone.
        let id = unsafe { GetWindowLongPtrW(self.0, GWLP_USERDATA) };
        (id != 0).then_some(WindowRef(id as u64))
    }

    pub fn dpi(self) -> i32 {
        // SAFETY: a window that is gone has no DPI.
        match unsafe { GetDpiForWindow(self.0) } {
            0 => DPI,
            dpi => dpi as i32,
        }
    }

    /// Pixels of the screen for pixels of a page.
    pub fn scale(self, n: i32) -> i32 {
        scale_up(n, self.dpi())
    }

    fn client_rect(self) -> RECT {
        let mut r = RECT::default();
        // SAFETY: a window that is gone leaves the rectangle empty.
        let _ = unsafe { GetClientRect(self.0, &raw mut r) };
        r
    }

    /// The outer edges on the screen.
    pub fn frame(self) -> Rect {
        let mut r = RECT::default();
        // SAFETY: the rectangle is written, or the window is gone.
        let _ = unsafe { GetWindowRect(self.0, &raw mut r) };
        Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
    }

    pub fn client(self) -> Client {
        let r = self.client_rect();
        Client {
            width: r.right,
            height: r.bottom,
            scale: f64::from(self.dpi()) / f64::from(DPI),
        }
    }

    pub fn destroy(self) {
        // SAFETY: called on the thread of the window.
        if let Err(e) = unsafe { DestroyWindow(self.0) } {
            eprintln!("krate: a window could not be destroyed: {e}");
        }
    }

    pub fn show_first(self) {
        // SAFETY: called on the thread of the window.
        unsafe {
            let style = GetWindowLongPtrW(self.0, GWL_EXSTYLE) as u32;
            if style & WS_EX_NOACTIVATE.0 != 0 {
                let _ = ShowWindow(self.0, SW_SHOWNOACTIVATE);
                return;
            }
            let _ = ShowWindow(self.0, SW_SHOW);
            let _ = SetForegroundWindow(self.0);
            let _ = UpdateWindow(self.0);
        }
    }

    pub fn repaint(self) {
        // SAFETY: called on the thread of the window.
        let _ = unsafe { InvalidateRect(Some(self.0), None, false) };
    }

    fn style(self) -> isize {
        // SAFETY: reading the style.
        unsafe { GetWindowLongPtrW(self.0, GWL_STYLE) }
    }

    fn set_style(self, style: isize) {
        // SAFETY: the style belongs to the window.
        unsafe { SetWindowLongPtrW(self.0, GWL_STYLE, style) };
    }

    /// Moves or resizes the window. Nothing else about it changes.
    fn set_pos(self, r: RECT, flags: SET_WINDOW_POS_FLAGS) {
        let flags = flags | SWP_NOZORDER | SWP_NOACTIVATE;
        let (width, height) = (r.right - r.left, r.bottom - r.top);
        // SAFETY: called on the thread of the window.
        let done = unsafe { SetWindowPos(self.0, None, r.left, r.top, width, height, flags) };
        if let Err(e) = done {
            eprintln!("krate: a window could not be moved: {e}");
        }
    }

    /// The size of the window around a client area, in the pixels of the
    /// screen.
    pub fn outer(self, custom: bool, width: i32, height: i32) -> (i32, i32) {
        // SAFETY: reading a menu handle.
        let menu = !unsafe { GetMenu(self.0) }.is_invalid();
        frame(self.style(), menu, custom, (width, height), self.dpi())
    }

    fn is(self, test: unsafe fn(HWND) -> windows::core::BOOL) -> bool {
        // SAFETY: the tests take any handle.
        unsafe { test(self.0) }.as_bool()
    }
}

/// The size of a window around a client area. A title bar of the app is part
/// of that area.
fn frame(
    style: isize,
    menu: bool,
    custom: bool,
    (width, height): (i32, i32),
    dpi: i32,
) -> (i32, i32) {
    let mut r = RECT {
        right: scale_up(width, dpi),
        bottom: scale_up(height, dpi),
        ..RECT::default()
    };
    let style = WINDOW_STYLE(style as u32);
    // SAFETY: the rectangle is changed in place. When this fails it stays as
    // it is, and the window is a little small.
    let _ = unsafe {
        AdjustWindowRectExForDpi(&raw mut r, style, menu, WINDOW_EX_STYLE(0), dpi as u32)
    };
    let top = if custom { 0 } else { r.top };
    (r.right - r.left, r.bottom - top)
}

unsafe fn is_zoomed(h: HWND) -> windows::core::BOOL {
    // SAFETY: takes any handle.
    unsafe { IsZoomed(h) }
}

unsafe fn is_iconic(h: HWND) -> windows::core::BOOL {
    // SAFETY: takes any handle.
    unsafe { IsIconic(h) }
}

unsafe fn is_visible(h: HWND) -> windows::core::BOOL {
    // SAFETY: takes any handle.
    unsafe { IsWindowVisible(h) }
}

impl Desk {
    pub fn create_window(&self, id: WindowRef, o: &WindowOptions, look: &Look) -> Result<Hwnd> {
        let mut style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN | WS_CLIPSIBLINGS;
        if !o.resizable {
            style &= !(WS_THICKFRAME | WS_MAXIMIZEBOX);
        }
        let custom = look.title_bar.is_custom();
        // SAFETY: asks for a number.
        let dpi = unsafe { GetDpiForSystem() } as i32;
        let (width, height) = frame(
            style.0 as isize,
            false,
            custom,
            (o.width.max(1), o.height.max(1)),
            dpi,
        );
        let (extra_style, at) = if o.offscreen {
            (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, NOWHERE)
        } else {
            (WINDOW_EX_STYLE(0), CW_USEDEFAULT)
        };
        // SAFETY: the class is registered; Windows copies the title.
        let window = unsafe {
            Hwnd(CreateWindowExW(
                extra_style,
                CLASS,
                &wide(&o.title),
                style,
                at,
                at,
                width,
                height,
                None,
                None,
                Some(GetModuleHandleW(None)?.into()),
                None,
            )?)
        };
        let extra = Extra::default();
        extra.look.replace(look.clone());
        self.extra.borrow_mut().insert(window.key(), Rc::new(extra));
        // From here on its messages reach the app.
        // SAFETY: the slot belongs to the class.
        unsafe { SetWindowLongPtrW(window.0, GWLP_USERDATA, id.0 as isize) };
        if window.dpi() != dpi {
            // It opened on a screen with another scale.
            let (right, bottom) = window.outer(custom, o.width.max(1), o.height.max(1));
            let r = RECT {
                right,
                bottom,
                ..RECT::default()
            };
            window.set_pos(r, SWP_NOMOVE);
        }
        self.follow_theme(window);
        // A plain window is left to Windows.
        if *look != Look::default()
            && let Err(e) = self.dress(window, look)
        {
            eprintln!("krate: a window lacks what was asked for: {e}");
        }
        Ok(window)
    }

    fn set_fullscreen(&self, w: Hwnd, on: bool) {
        let Some(extra) = self.extra(w) else { return };
        match (on, extra.before_full.get()) {
            (true, None) => {
                let mut r = RECT::default();
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..MONITORINFO::default()
                };
                // SAFETY: the structures have the right size.
                let known = unsafe {
                    let _ = GetWindowRect(w.0, &raw mut r);
                    let monitor = MonitorFromWindow(w.0, MONITOR_DEFAULTTONEAREST);
                    GetMonitorInfoW(monitor, &raw mut info).as_bool()
                };
                if !known {
                    return;
                }
                extra.before_full.set(Some((w.style(), r)));
                w.set_style(w.style() & !(WS_OVERLAPPEDWINDOW.0 as isize));
                w.set_pos(info.rcMonitor, SWP_FRAMECHANGED);
            }
            (false, Some((style, r))) => {
                extra.before_full.set(None);
                w.set_style(style | (w.style() & WS_VISIBLE.0 as isize));
                w.set_pos(r, SWP_FRAMECHANGED);
            }
            _ => {}
        }
    }

    pub fn window_command(&self, w: Hwnd, command: &WindowCommand) {
        use WindowCommand as C;
        let keep = RECT::default();
        let show = |how: SHOW_WINDOW_CMD| {
            // SAFETY: called on the thread of the window.
            let _ = unsafe { ShowWindow(w.0, how) };
        };
        match command {
            C::SetTitle(title) => {
                // SAFETY: Windows copies the title.
                let _ = unsafe { SetWindowTextW(w.0, &wide(title)) };
            }
            C::SetSize(width, height) => {
                let custom = self.extra(w).is_some_and(|e| e.custom());
                let (right, bottom) = w.outer(custom, (*width).max(1), (*height).max(1));
                w.set_pos(
                    RECT {
                        right,
                        bottom,
                        ..keep
                    },
                    SWP_NOMOVE,
                );
            }
            C::SetPosition(x, y) => {
                let r = RECT {
                    left: *x,
                    top: *y,
                    right: *x,
                    bottom: *y,
                };
                w.set_pos(r, SWP_NOSIZE);
            }
            C::SetAlwaysOnTop(on) => {
                if let Some(extra) = self.extra(w) {
                    extra.on_top.set(*on);
                }
                let after = if *on { HWND_TOPMOST } else { HWND_NOTOPMOST };
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
                // SAFETY: called on the thread of the window.
                let _ = unsafe { SetWindowPos(w.0, Some(after), 0, 0, 0, 0, flags) };
            }
            C::SetFullscreen(on) => self.set_fullscreen(w, *on),
            C::Minimize => show(SW_MINIMIZE),
            C::Maximize => show(SW_MAXIMIZE),
            C::Restore => {
                self.set_fullscreen(w, false);
                // A window that was minimized from maximized needs two steps.
                for _ in 0..2 {
                    if w.is(is_iconic) || w.is(is_zoomed) {
                        show(SW_RESTORE);
                    }
                }
            }
            C::Focus | C::Show => {
                show(if w.is(is_iconic) { SW_RESTORE } else { SW_SHOW });
                // SAFETY: called on the thread of the window. Windows may
                // refuse and flash the button in the taskbar instead.
                let _ = unsafe { SetForegroundWindow(w.0) };
            }
            C::Hide => show(SW_HIDE),
            C::Close | C::SetDecorated(_) | C::SetPreventClose(_) | C::Release => {}
        }
    }

    pub fn window_state(&self, w: Hwnd) -> WindowState {
        let extra = self.extra(w);
        let minimized = w.is(is_iconic);
        let mut r = RECT::default();
        let mut text = [0u16; 512];
        // SAFETY: the buffers have the lengths given.
        let (length, focused) = unsafe {
            let _ = GetWindowRect(w.0, &raw mut r);
            (GetWindowTextW(w.0, &mut text), GetForegroundWindow() == w.0)
        };
        let dpi = w.dpi();
        let client = w.client_rect();
        let (mut width, mut height) = (client.right, client.bottom);
        if minimized {
            // It is parked outside the screen without a client area; tell
            // where it comes back.
            let mut place = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..WINDOWPLACEMENT::default()
            };
            // SAFETY: the structure has its length.
            if unsafe { GetWindowPlacement(w.0, &raw mut place) }.is_ok() {
                r = place.rcNormalPosition;
                let custom = extra.as_ref().is_some_and(|e| e.custom());
                let (frame_width, frame_height) = w.outer(custom, 0, 0);
                width = (r.right - r.left - frame_width).max(0);
                height = (r.bottom - r.top - frame_height).max(0);
            }
        }
        WindowState {
            x: r.left,
            y: r.top,
            width: scale_down(width, dpi),
            height: scale_down(height, dpi),
            maximized: w.is(is_zoomed),
            minimized,
            fullscreen: extra
                .as_ref()
                .is_some_and(|e| e.before_full.get().is_some()),
            always_on_top: extra.is_some_and(|e| e.on_top.get()),
            // The core knows.
            decorated: true,
            visible: w.is(is_visible),
            focused,
            title: String::from_utf16_lossy(&text[..length.max(0) as usize]),
        }
    }
}

fn native_rect(r: Rect) -> RECT {
    RECT {
        left: r.x,
        top: r.y,
        right: r.x + r.width,
        bottom: r.y + r.height,
    }
}

/// Paints what no view covers: the background, and a thin line in the middle
/// of every divider. Black is what shows a material or the desktop.
fn paint(w: Hwnd, extra: &Extra, dividers: &[(Axis, Rect)]) {
    let mut ps = PAINTSTRUCT::default();
    let (background, line) = winlook::window_colors(extra.dark.get());
    let brush = |c: Rgba| {
        // SAFETY: the brush is deleted below.
        unsafe { CreateSolidBrush(windows::Win32::Foundation::COLORREF(winlook::color_ref(c))) }
    };
    let (background, thin_line) = (brush(background), brush(line));
    let glass = extra.look.borrow().glass();
    // SAFETY: called for WM_PAINT; the brushes live until its end.
    unsafe {
        let dc = BeginPaint(w.0, &raw mut ps);
        let under = if glass {
            HBRUSH(GetStockObject(BLACK_BRUSH).0)
        } else {
            background
        };
        FillRect(dc, &raw const ps.rcPaint, under);
        for (axis, r) in dividers {
            let thin = scale_up(1, w.dpi()).max(1);
            let line = match axis {
                Axis::Horizontal => Rect::new(r.x + (r.width - thin) / 2, r.y, thin, r.height),
                Axis::Vertical => Rect::new(r.x, r.y + (r.height - thin) / 2, r.width, thin),
            };
            FillRect(dc, &native_rect(line), thin_line);
        }
        let _ = EndPaint(w.0, &raw const ps);
        for brush in [background, thin_line] {
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
    }
}

/// Shows the pointer that moves a divider. Tells whether there is one.
fn divider_cursor(core: &crate::toolkit::Core<Win>, w: Hwnd, id: WindowRef) -> bool {
    let mut p = POINT::default();
    // SAFETY: the point is changed in place.
    unsafe {
        if GetCursorPos(&raw mut p).is_err() || !ScreenToClient(w.0, &raw mut p).as_bool() {
            return false;
        }
    }
    let Some(divider) = core.divider_at(id, p.x, p.y) else {
        return false;
    };
    let name = match divider.axis {
        Axis::Horizontal => IDC_SIZEWE,
        Axis::Vertical => IDC_SIZENS,
    };
    // SAFETY: loads a cursor of the system, which is shared.
    unsafe {
        let Ok(cursor) = LoadCursorW(None, name) else {
            return false;
        };
        SetCursor(Some(cursor));
    }
    true
}

pub unsafe extern "system" fn on_message(h: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let w = Hwnd(h);
    // A window has no number while it is being created.
    let answer = w
        .id()
        .and_then(|id| callback(None, |core| handle(core, w, id, message, wp, lp)));
    // SAFETY: these are the arguments of the message.
    answer.unwrap_or_else(|| unsafe { DefWindowProcW(h, message, wp, lp) })
}

/// Handles a message of a window of the app. `None` leaves it to Windows.
fn handle(
    core: &Rc<crate::toolkit::Core<Win>>,
    w: Hwnd,
    id: WindowRef,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> Option<LRESULT> {
    let done = Some(LRESULT(0));
    let low = (wp.0 & 0xffff) as u32;
    match message {
        WM_CLOSE => {
            core.close_requested(id);
            return done;
        }
        WM_DESTROY => {
            core.window_gone(id);
            core.native.forget(w);
            // SAFETY: nothing after this belongs to the app any more.
            unsafe { SetWindowLongPtrW(w.0, GWLP_USERDATA, 0) };
        }
        WM_SIZE => {
            if wp.0 as u32 == SIZE_MINIMIZED {
                core.visible_changed(id, false);
            } else {
                if w.is(is_visible) {
                    core.visible_changed(id, true);
                }
                core.resized(id);
            }
        }
        WM_MOVE => {
            for webview in core.webviews(id) {
                webview.moved();
            }
        }
        WM_DPICHANGED => {
            // SAFETY: the message carries a rectangle.
            let r = unsafe { *(lp.0 as *const RECT) };
            w.set_pos(r, SET_WINDOW_POS_FLAGS(0));
            // The size may be the same, but not the scale.
            core.resized(id);
            if let Some(extra) = core.native.extra(w) {
                let look = extra.look.borrow().clone();
                w.extend_frame(&look);
            }
            return done;
        }
        WM_ACTIVATE => {
            let minimized = wp.0 >> 16 != 0;
            if low == WA_INACTIVE || !minimized {
                core.focus_changed(id, low != WA_INACTIVE);
            }
        }
        WM_SETFOCUS => {
            let last = core.native.extra(w).and_then(|e| e.focused.get());
            if let Some(webview) = core.webview_for_focus(id, last) {
                webview.focus();
            }
            return done;
        }
        WM_ERASEBKGND => return Some(LRESULT(1)),
        WM_NCCALCSIZE => return chrome::calculate(w, &*core.native.extra(w)?, wp, lp),
        WM_NCHITTEST => {
            let (x, y) = point(lp);
            return chrome::hit(w, &*core.native.extra(w)?, x, y);
        }
        // From a button of the taskbar thumbnail.
        WM_COMMAND if (wp.0 >> 16) as u32 == THBN_CLICKED => {
            if let Some(slot) = thumb_slot(low) {
                core.thumb_clicked(id, slot);
            }
            return done;
        }
        m if m == core.native.taskbar_created => {
            if let Some(extra) = core.native.extra(w) {
                chrome::taskbar_ready(w, &extra, &core.native.badge);
            }
            return done;
        }
        WM_PAINT => {
            if let Some(extra) = core.native.extra(w) {
                paint(w, &extra, &core.dividers(id));
                return done;
            }
        }
        WM_LBUTTONDOWN => {
            let (x, y) = point(lp);
            if core.grab_divider(id, x, y) {
                // SAFETY: the window gets the pointer until it goes up.
                unsafe { SetCapture(w.0) };
                return done;
            }
        }
        WM_MOUSEMOVE => {
            let (x, y) = point(lp);
            if core.drag_divider(id, x, y) {
                // The line moves in the same frame as the views.
                // SAFETY: called on the thread of the window.
                let _ = unsafe { UpdateWindow(w.0) };
                return done;
            }
        }
        WM_LBUTTONUP => {
            if core.drop_divider(id) {
                // SAFETY: the window has the pointer.
                let _ = unsafe { ReleaseCapture() };
                return done;
            }
        }
        WM_CAPTURECHANGED => drop(core.drop_divider(id)),
        WM_SETCURSOR => {
            if (lp.0 & 0xffff) as u32 == HTCLIENT && divider_cursor(core, w, id) {
                return Some(LRESULT(1));
            }
        }
        // From a menu; a control would send its own window along.
        WM_COMMAND if lp.0 == 0 => {
            if super::menus::bar_clicked(core, w, id, low) {
                return done;
            }
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if super::menus::key_pressed(core, w, id, wp.0 as u16) {
                return done;
            }
        }
        _ => {}
    }
    None
}

/// No window, for calls that take an owner.
pub fn owner(w: Option<Hwnd>) -> HWND {
    w.map_or(HWND(null_mut()), |w| w.0)
}
