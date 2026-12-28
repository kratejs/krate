//! One window.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use krate_doc::editing::transfer::Effect;
use krate_doc::{Button, CursorIcon, profile};
use krate_native_platform::backend::win32::{Hwnd, chrome};
use krate_native_platform::chrome::{ChromeState, Edge, Look, ThumbButton, TitleBar};
use krate_native_platform::layout::Rect;
use krate_native_platform::{Error, Result, WindowCommand, WindowOptions, WindowRef, WindowState};
use krate_native_renderer::window::{
    Access, DragSource, OsWindow, Scene, SurfaceEvent, WindowEvent, WindowSpec,
};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND, DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_CLOAKED,
    DwmDefWindowProc, DwmEnableBlurBehindWindow, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateRectRgn, CreateSolidBrush, DeleteObject, EndPaint, FillRect,
    GetDC, HDC, HGDIOBJ, PAINTSTRUCT, ReleaseDC, ScreenToClient,
};
use windows::Win32::System::SystemServices::{
    APPCOMMAND_BROWSER_BACKWARD, APPCOMMAND_BROWSER_FORWARD,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_F4,
    VK_SPACE,
};
use windows::Win32::UI::Shell::THBN_CLICKED;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

use super::access::Accessible;
use super::canvas::Canvas;
use super::hub::{self, Hub};
use super::ime::Composing;
use super::keyboard::{Keyboard, mods};
use super::math::{Next, Turn, Wheel, cover, grown, next_paint, point};
use super::{drops, math, touch};
use crate::blit::{DrawStats, Painter};

const BACK: u32 = APPCOMMAND_BROWSER_BACKWARD.0;
const FORWARD: u32 = APPCOMMAND_BROWSER_FORWARD.0;

pub struct WinWindow {
    pub w: Hwnd,
    hub: Rc<Hub>,
    offscreen: bool,
    canvas: RefCell<Option<Canvas>>,
    #[cfg(all(feature = "gpui", target_arch = "x86_64"))]
    gpui: Option<RefCell<Box<super::gpui::Picture>>>,
    trace: bool,
    painter: RefCell<Painter>,
    redraw: Cell<bool>,
    /// Its size changed: the picture has to be there before the frame is.
    urgent: Cell<bool>,
    /// The window does not show what was drawn last.
    blur_enabled: Cell<bool>,
    lost: Cell<bool>,
    painted: Cell<Option<(Instant, u64)>>,
    /// The content it was opened for, until it is shown.
    wanted: Cell<Option<(i32, i32)>>,
    /// The size of the content when it was told last.
    size: Cell<(i32, i32)>,
    least: Cell<(i32, i32)>,
    cursor: Cell<HCURSOR>,
    /// The pointer is in the window, and Windows tells when it leaves.
    inside: Cell<bool>,
    pointer: Cell<Option<(i32, i32)>>,
    /// The buttons that are down, as bits.
    buttons: Cell<u8>,
    wheels: RefCell<[Wheel; 2]>,
    keyboard: Keyboard,
    composing: Composing,
    accessible: Accessible,
    /// The caret of the system is this window's.
    caret: Cell<bool>,
    /// What the app said a drop would do, while something is dragged over.
    pub drag_effect: Cell<Effect>,
    /// What a page drags, until the loop of the system begins.
    outgoing: RefCell<Option<DragSource>>,
}

/// Begins the drag a page asked for.
const WM_DRAG: u32 = WM_APP + 0x51;

/// What the compositor knows about a window.
fn attribute<T: Default>(w: HWND, what: windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE) -> T {
    let mut value = T::default();
    // SAFETY: the value has the size given. Without an answer it stays empty.
    unsafe {
        let to = (&raw mut value).cast();
        let _ = DwmGetWindowAttribute(w, what, to, size_of::<T>() as u32);
    }
    value
}

/// A color of the renderer for GDI, which has the parts the other way round.
fn color_ref(color: u32) -> COLORREF {
    COLORREF(color.swap_bytes() >> 8)
}

fn fill(to: HDC, parts: &[Rect], color: u32) {
    // SAFETY: the brush is this function's own.
    unsafe {
        let brush = CreateSolidBrush(color_ref(color));
        for r in parts {
            let r = RECT {
                left: r.x,
                top: r.y,
                right: r.x + r.width,
                bottom: r.y + r.height,
            };
            FillRect(to, &raw const r, brush);
        }
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

pub fn origin(w: HWND) -> Option<(i32, i32)> {
    let mut p = POINT::default();
    // SAFETY: the point is changed in place, or the window is gone.
    let known = unsafe { ClientToScreen(w, &raw mut p) }.as_bool();
    known.then_some((p.x, p.y))
}

fn system_cursor(icon: CursorIcon) -> PCWSTR {
    use CursorIcon as C;
    match icon {
        C::Pointer | C::Grab | C::Grabbing => IDC_HAND,
        C::Text | C::VerticalText => IDC_IBEAM,
        C::Help | C::ContextMenu => IDC_HELP,
        C::Progress => IDC_APPSTARTING,
        C::Wait => IDC_WAIT,
        C::Crosshair | C::Cell | C::ZoomIn | C::ZoomOut => IDC_CROSS,
        C::NoDrop | C::NotAllowed => IDC_NO,
        C::Move | C::AllScroll | C::AllResize => IDC_SIZEALL,
        C::EResize | C::WResize | C::EwResize | C::ColResize => IDC_SIZEWE,
        C::NResize | C::SResize | C::NsResize | C::RowResize => IDC_SIZENS,
        C::NeResize | C::SwResize | C::NeswResize => IDC_SIZENESW,
        C::NwResize | C::SeResize | C::NwseResize => IDC_SIZENWSE,
        _ => IDC_ARROW,
    }
}

fn cursor(icon: CursorIcon) -> HCURSOR {
    // SAFETY: a cursor of the system, which is shared.
    unsafe { LoadCursorW(None, system_cursor(icon)) }.unwrap_or_default()
}

/// What the user chose for one step of a wheel.
fn wheel_setting(what: SYSTEM_PARAMETERS_INFO_ACTION) -> u32 {
    let mut lines = 3u32;
    let to = Some((&raw mut lines).cast());
    // SAFETY: the number is written, or stays what is usual.
    let _ = unsafe { SystemParametersInfoW(what, 0, to, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    lines
}

impl WinWindow {
    pub fn open(
        hub: &Rc<Hub>,
        id: WindowRef,
        spec: &WindowSpec<'_>,
        _graphics: &super::kit::Graphics,
    ) -> Result<Rc<Self>> {
        let options = WindowOptions {
            title: spec.title.to_owned(),
            width: spec.width,
            height: spec.height,
            resizable: spec.resizable,
            offscreen: spec.offscreen,
            ..WindowOptions::default()
        };
        let look = Look {
            title_bar: if spec.decorated {
                TitleBar::Native
            } else {
                TitleBar::None
            },
            ..Look::default()
        };
        let w = hub.desk().create_window(id, &options, &look)?;
        #[cfg(all(feature = "gpui", target_arch = "x86_64"))]
        let gpui = match _graphics {
            super::kit::Graphics::Gpui(session) if !spec.offscreen => {
                match super::gpui::Picture::new(session, w.0) {
                    Ok(picture) => Some(RefCell::new(Box::new(picture))),
                    Err(error) => {
                        w.destroy();
                        hub.desk().forget(w);
                        return Err(error);
                    }
                }
            }
            _ => None,
        };
        let client = w.client();
        let window = Rc::new(Self {
            w,
            hub: hub.clone(),
            offscreen: spec.offscreen,
            canvas: RefCell::default(),
            #[cfg(all(feature = "gpui", target_arch = "x86_64"))]
            gpui,
            trace: std::env::var_os("KRATE_PRESENT_TRACE").as_deref() == Some("1".as_ref()),
            painter: RefCell::default(),
            redraw: Cell::new(true),
            urgent: Cell::new(false),
            blur_enabled: Cell::new(false),
            lost: Cell::new(true),
            painted: Cell::default(),
            wanted: Cell::new(Some((spec.width, spec.height))),
            size: Cell::new((client.width, client.height)),
            least: Cell::default(),
            cursor: Cell::new(cursor(CursorIcon::Default)),
            inside: Cell::new(false),
            pointer: Cell::default(),
            buttons: Cell::default(),
            wheels: RefCell::default(),
            keyboard: Keyboard::default(),
            composing: Composing::new(w.0),
            accessible: Accessible::new(w.0),
            caret: Cell::default(),
            drag_effect: Cell::default(),
            outgoing: RefCell::default(),
        });
        let entry = (id, Rc::downgrade(&window));
        hub.windows.borrow_mut().insert(w.key(), entry);
        if !spec.offscreen {
            drops::accept(w.0);
        }
        Ok(window)
    }

    /// Whether somebody can see it.
    fn seen(&self) -> bool {
        // SAFETY: only asks.
        let shown = unsafe { IsWindowVisible(self.w.0).as_bool() && !IsIconic(self.w.0).as_bool() };
        // On another virtual desktop.
        shown && !self.offscreen && attribute::<u32>(self.w.0, DWMWA_CLOAKED) == 0
    }

    pub fn wants_paint(&self, frame: Duration, ticks: u64) -> Option<Next> {
        if !self.redraw.get() {
            return None;
        }
        let last = self.painted.get();
        // The display took a picture since.
        let ticked = last.is_none_or(|(_, tick)| tick != ticks);
        let next = next_paint(last.map(|(at, _)| at), Instant::now(), frame, self.seen());
        Some(match next {
            Next::Frame if ticked => Next::Now,
            _ if self.urgent.get() => Next::Now,
            next => next,
        })
    }

    pub fn painted(&self, ticks: u64) {
        self.redraw.set(false);
        self.urgent.set(false);
        self.painted.set(Some((Instant::now(), ticks)));
    }

    fn is_custom(&self) -> bool {
        let extra = self.hub.desk().extra(self.w);
        extra.is_some_and(|e| e.look.borrow().title_bar.is_custom())
    }

    /// The upper rows that lie over the frame of the system, and the place of the
    /// buttons it draws there.
    fn frame_inside(&self) -> (i32, Option<Rect>) {
        let Some(extra) = self.hub.desk().extra(self.w) else {
            return (0, None);
        };
        let look = extra.look.borrow();
        if !look.title_bar.is_custom() {
            return (0, None);
        }
        let Some(overlay) = &look.overlay else {
            return (1, None);
        };
        let rows = self.w.scale(i32::try_from(overlay.height).unwrap_or(0));
        let r: RECT = attribute(self.w.0, DWMWA_CAPTION_BUTTON_BOUNDS);
        // They are told from the corner of the window.
        let outer = self.w.frame();
        let (x, y) = origin(self.w.0).unwrap_or((outer.x, outer.y));
        let (dx, dy) = (outer.x - x, outer.y - y);
        let hole = Rect::new(r.left + dx, r.top + dy, r.right - r.left, r.bottom - r.top);
        let shown = hole.width > 0 && hole.height > 0;
        (rows.max(1), shown.then_some(hole))
    }

    fn background(&self) -> u32 {
        // What the last picture has in its lower right corner goes on there.
        let canvas = self.canvas.borrow_mut().as_mut().and_then(|canvas| {
            let last = canvas.pixels().last().copied();
            last.map(|px| px & 0x00ff_ffff)
        });
        let dark = || {
            let extra = self.hub.desk().extra(self.w);
            extra.is_some_and(|e| e.dark.get())
        };
        // As the renderer has it before the first page.
        canvas.unwrap_or_else(|| if dark() { 0x001e_1e1e } else { 0x00ff_ffff })
    }

    /// `WM_PAINT`: a part has to come back, or nothing was drawn yet.
    fn paint_again(&self) {
        let mut ps = PAINTSTRUCT::default();
        let client = self.w.client();
        // SAFETY: called for WM_PAINT.
        let dc = unsafe { BeginPaint(self.w.0, &raw mut ps) };
        #[cfg(all(feature = "gpui", target_arch = "x86_64"))]
        if let Some(gpui) = &self.gpui {
            // DirectComposition keeps the front buffer. Acknowledge damage
            // without forcing a full re-upload when this size is already shown.
            // SAFETY: paired with BeginPaint above.
            let _ = unsafe { EndPaint(self.w.0, &raw const ps) };
            let size = (client.width.unsigned_abs(), client.height.unsigned_abs());
            let kept = gpui
                .try_borrow()
                .is_ok_and(|picture| picture.has_presented(size) && !self.lost.get());
            if !kept {
                self.lost.set(true);
                self.redraw.set(true);
                self.hub.nudge();
            }
            return;
        }
        let r = ps.rcPaint;
        let part = Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
        let size = (client.width.unsigned_abs(), client.height.unsigned_abs());
        let kept = {
            let canvas = self.canvas.borrow();
            let same = |c: &&Canvas| c.size() == size && !self.lost.get();
            let kept = canvas.as_ref().filter(same);
            if let Some(canvas) = kept {
                canvas.show(dc, &[part]);
            }
            kept.is_some()
        };
        if !kept {
            fill(dc, &[part], self.background());
        }
        // SAFETY: as above.
        let _ = unsafe { EndPaint(self.w.0, &raw const ps) };
        if !kept {
            self.lost.set(true);
            self.redraw.set(true);
            self.hub.nudge();
        }
    }

    fn resized(&self) {
        let client = self.w.client();
        let size = (client.width, client.height);
        let old = self.size.replace(size);
        if old.0 == 0 || old.1 == 0 {
            self.lost.set(true);
        }
        let new = grown(old, size);
        if !new.is_empty() && self.canvas.borrow().is_some() {
            // Until the page is laid out the new parts look like its edge.
            let color = self.background();
            // SAFETY: the context goes back at once.
            unsafe {
                let dc = GetDC(Some(self.w.0));
                fill(dc, &new, color);
                ReleaseDC(Some(self.w.0), dc);
            }
        }
        self.redraw.set(true);
        self.urgent.set(true);
        self.hub.tell_now(self.w.0, WindowEvent::Resized);
    }

    fn tell(&self, event: WindowEvent) {
        self.hub.tell(self.w.0, event);
    }

    fn moved(&self, at: (i32, i32)) {
        if !self.inside.replace(true) {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.w.0,
                dwHoverTime: 0,
            };
            // SAFETY: the structure has the size it says.
            let _ = unsafe { TrackMouseEvent(&raw mut track) };
        }
        // Windows also tells of a pointer that stands still.
        if self.pointer.replace(Some(at)) != Some(at) {
            let (x, y) = (f64::from(at.0), f64::from(at.1));
            self.tell(WindowEvent::Move { x, y, mods: mods() });
        }
    }

    fn button(&self, button: Button, down: bool, at: (i32, i32)) {
        self.moved(at);
        let bit = match button {
            Button::Main => 1,
            Button::Secondary => 2,
            Button::Auxiliary => 4,
        };
        let before = self.buttons.get();
        let now = if down { before | bit } else { before & !bit };
        self.buttons.set(now);
        // SAFETY: called on the thread of the window.
        unsafe {
            if before == 0 && now != 0 {
                SetCapture(self.w.0);
            } else if before != 0 && now == 0 && GetCapture() == self.w.0 {
                let _ = ReleaseCapture();
            }
        }
        let mods = mods();
        if down {
            self.tell(WindowEvent::Down { button, mods });
        } else if before & bit != 0 {
            self.tell(WindowEvent::Up { button, mods });
        }
    }

    fn wheel(&self, delta: i32, across: bool, screen: (i32, i32)) {
        if let Some(surface) = self.hub.grabbing() {
            if !across {
                surface.wheel(delta, screen);
            }
            return;
        }
        let mut at = POINT {
            x: screen.0,
            y: screen.1,
        };
        // SAFETY: the point is changed in place.
        let _ = unsafe { ScreenToClient(self.w.0, &raw mut at) };
        self.moved((at.x, at.y));
        let client = self.w.client();
        let (what, length) = if across {
            (SPI_GETWHEELSCROLLCHARS, client.width)
        } else {
            (SPI_GETWHEELSCROLLLINES, client.height)
        };
        let setting = wheel_setting(what);
        let turn = self.wheels.borrow_mut()[usize::from(across)].turn(
            delta,
            setting,
            f64::from(length),
            client.scale,
            Instant::now(),
        );
        let (by, lines) = match turn {
            Turn::Steps(n) => (n, true),
            Turn::Pixels(n) => (n, false),
        };
        // A wheel turned away from the user shows what is above, one turned to the
        // right what is on the right.
        let (dx, dy) = if across { (by, 0.0) } else { (0.0, -by) };
        self.tell(WindowEvent::Wheel {
            dx,
            dy,
            lines,
            mods: mods(),
        });
    }

    /// A finger or a pen. `None` for what is the mouse's: Windows then makes
    /// its messages of it.
    fn pointer_message(&self, message: u32, wp: WPARAM) -> Option<LRESULT> {
        let id = (wp.0 & 0xffff) as u32;
        let (contact, screen) = touch::read(id, message)?;
        // A menu that is open takes the mouse, which Windows makes of the contact.
        if self.hub.grabbing().is_some() {
            return None;
        }
        let mut at = POINT {
            x: screen.0,
            y: screen.1,
        };
        // SAFETY: the point is changed in place.
        let _ = unsafe { ScreenToClient(self.w.0, &raw mut at) };
        self.tell(WindowEvent::Contact {
            x: f64::from(at.x),
            y: f64::from(at.y),
            contact,
            mods: mods(),
        });
        Some(LRESULT(0))
    }

    /// What an assistive technology asked for goes to the page.
    pub fn tell_asked(&self) {
        for event in self.accessible.take_asked() {
            self.hub.note(self.w.0, event);
        }
    }

    fn keys(&self, events: impl IntoIterator<Item = WindowEvent>) {
        for event in events {
            let Some(surface) = self.hub.grabbing() else {
                self.tell(event);
                continue;
            };
            if let WindowEvent::Press(press) = event {
                surface.tell(SurfaceEvent::Key(press.key, press.mods));
            }
        }
    }

    /// Handles a message. `None` leaves it to Windows.
    fn handle(&self, message: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let done = Some(LRESULT(0));
        let w = self.w;
        let low = (wp.0 & 0xffff) as u32;
        let high = (wp.0 >> 16) as u16;
        match message {
            WM_DRAG => {
                let source = self.outgoing.borrow_mut().take();
                if let Some(source) = source {
                    self.drag_out(source);
                }
                return done;
            }
            WM_CLOSE => {
                self.tell(WindowEvent::CloseRequested);
                return done;
            }
            WM_SHOWWINDOW => {
                // SAFETY: only asks.
                let small = unsafe { IsIconic(w.0) }.as_bool();
                self.tell(WindowEvent::Visible(wp.0 != 0 && !small));
            }
            WM_SIZE if wp.0 as u32 == SIZE_MINIMIZED => self.tell(WindowEvent::Visible(false)),
            WM_SIZE => {
                // SAFETY: only asks.
                if unsafe { IsWindowVisible(w.0) }.as_bool() {
                    self.tell(WindowEvent::Visible(true));
                }
                self.resized();
            }
            WM_DPICHANGED => {
                // SAFETY: the message carries a rectangle.
                unsafe {
                    let r = *(lp.0 as *const RECT);
                    let (width, height) = (r.right - r.left, r.bottom - r.top);
                    let how = SWP_NOZORDER | SWP_NOACTIVATE;
                    let _ = SetWindowPos(w.0, None, r.left, r.top, width, height, how);
                }
                if let Some(extra) = self.hub.desk().extra(w) {
                    let look = extra.look.borrow().clone();
                    w.extend_frame(&look);
                }
                // The size may be the same, but not the scale.
                self.lost.set(true);
                self.resized();
                return done;
            }
            WM_GETMINMAXINFO => {
                let (width, height) = self.least.get();
                if (width, height) != (0, 0) {
                    let (width, height) = w.outer(self.is_custom(), width, height);
                    // SAFETY: the message carries the structure.
                    let info = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
                    let least = &mut info.ptMinTrackSize;
                    (least.x, least.y) = (least.x.max(width), least.y.max(height));
                    return done;
                }
            }
            WM_ACTIVATE => {
                let minimized = high != 0;
                if low == WA_INACTIVE || !minimized {
                    self.tell(WindowEvent::Focus(low != WA_INACTIVE));
                }
            }
            WM_ERASEBKGND => return Some(LRESULT(1)),
            WM_PAINT => {
                self.paint_again();
                return done;
            }
            WM_NCCALCSIZE => {
                let extra = self.hub.desk().extra(w)?;
                return chrome::calculate(w, &extra, wp, lp);
            }
            WM_NCHITTEST => {
                let extra = self.hub.desk().extra(w)?;
                let (x, y) = point(lp.0);
                return chrome::hit(w, &extra, x, y);
            }
            WM_SETCURSOR if (lp.0 & 0xffff) as u32 == HTCLIENT => {
                // SAFETY: a shared cursor.
                unsafe { SetCursor(Some(self.cursor.get())) };
                return Some(LRESULT(1));
            }
            WM_MOUSEMOVE => {
                self.moved(point(lp.0));
                return done;
            }
            WM_MOUSELEAVE => {
                self.inside.set(false);
                self.pointer.set(None);
                self.tell(WindowEvent::Leave);
                return done;
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP => {
                self.button(Button::Main, message == WM_LBUTTONDOWN, point(lp.0));
                return done;
            }
            WM_RBUTTONDOWN | WM_RBUTTONUP => {
                self.button(Button::Secondary, message == WM_RBUTTONDOWN, point(lp.0));
                return done;
            }
            WM_MBUTTONDOWN | WM_MBUTTONUP => {
                self.button(Button::Auxiliary, message == WM_MBUTTONDOWN, point(lp.0));
                return done;
            }
            // Handled ones become no WM_APPCOMMAND.
            WM_XBUTTONDOWN | WM_XBUTTONUP => {
                if message == WM_XBUTTONDOWN {
                    self.moved(point(lp.0));
                    self.tell(WindowEvent::History(if high == XBUTTON1 { -1 } else { 1 }));
                }
                return Some(LRESULT(1));
            }
            // The keys of a keyboard for the same.
            WM_APPCOMMAND => match (lp.0 >> 16) as u32 & 0xfff {
                BACK => {
                    self.tell(WindowEvent::History(-1));
                    return Some(LRESULT(1));
                }
                FORWARD => {
                    self.tell(WindowEvent::History(1));
                    return Some(LRESULT(1));
                }
                _ => {}
            },
            WM_CAPTURECHANGED if lp.0 != w.key() => {
                if self.buttons.replace(0) != 0 {
                    self.tell(WindowEvent::PressLost);
                }
                return done;
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let delta = i32::from(high.cast_signed());
                self.wheel(delta, message == WM_MOUSEHWHEEL, point(lp.0));
                return done;
            }
            WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP | WM_POINTERCAPTURECHANGED => {
                return self.pointer_message(message, wp);
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let system = message == WM_SYSKEYDOWN;
                let vk = wp.0 as u16;
                // The menu of the window, and closing it. All other keys with Alt
                // belong to the page and its menu bar; Windows would beep.
                let space = system && vk == VK_SPACE.0;
                let press = self.keyboard.down(w.0, wp, lp, space);
                self.keys(press.map(WindowEvent::Press));
                let theirs = space || (system && vk == VK_F4.0);
                return if theirs { None } else { done };
            }
            WM_KEYUP | WM_SYSKEYUP => {
                let press = self.keyboard.up(w.0, wp, lp);
                self.keys(press.map(WindowEvent::Release));
                // Alt alone would open the menu of the window.
                return done;
            }
            WM_CHAR => {
                self.keys(self.keyboard.written(wp.0 as u16));
                return done;
            }
            WM_ENTERMENULOOP | WM_ENTERSIZEMOVE => self.hub.set_modal(true),
            WM_EXITMENULOOP | WM_EXITSIZEMOVE => self.hub.set_modal(false),
            WM_IME_REQUEST
            | WM_IME_SETCONTEXT..=WM_IME_COMPOSITIONFULL
            | WM_IME_STARTCOMPOSITION..=WM_IME_COMPOSITION => {
                let (answer, said) = self.composing.handle(w.0, message, wp, lp)?;
                self.keys(said.into_iter().map(WindowEvent::Ime));
                return Some(answer);
            }
            WM_GETOBJECT => {
                let (answer, new) = self.accessible.question(wp, lp)?;
                if new {
                    self.hub.tell_later(w.0, WindowEvent::Access(true));
                }
                return Some(answer);
            }
            // Loops of Windows begin in these: moving, sizing, a press on a button
            // of the frame, the menu of the window.
            WM_NCLBUTTONDOWN | WM_SYSCOMMAND => {
                self.hub.set_modal(true);
                // SAFETY: these are the arguments of the message.
                let answer = unsafe { DefWindowProcW(w.0, message, wp, lp) };
                self.hub.set_modal(false);
                return Some(answer);
            }
            WM_COMMAND if u32::from(high) == THBN_CLICKED => {
                if let Some(slot) = chrome::thumb_slot(low) {
                    self.tell(WindowEvent::Thumb(slot));
                }
                return done;
            }
            m if m == self.hub.desk().taskbar_created => {
                self.hub.desk().taskbar_ready(w);
                return done;
            }
            _ => {}
        }
        None
    }
}

/// The procedure of the windows of the app.
pub unsafe extern "system" fn on_message(h: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let answer = hub::with(|hub| {
        let Some(window) = hub.window(h) else {
            // While it opens, and on its way out.
            return None;
        };
        if message == WM_NCDESTROY {
            // Not by the renderer, which has no reference left when it does it.
            window.tell(WindowEvent::Gone);
            return None;
        }
        // The system draws the buttons over a hidden title bar and knows them.
        if window.frame_has_buttons() {
            let mut answer = LRESULT(0);
            // SAFETY: these are the arguments of the message.
            let theirs = unsafe { DwmDefWindowProc(h, message, wp, lp, &raw mut answer) };
            if theirs.as_bool() {
                return Some(answer);
            }
        }
        window.handle(message, wp, lp)
    });
    // SAFETY: these are the arguments of the message.
    answer.unwrap_or_else(|| unsafe { DefWindowProcW(h, message, wp, lp) })
}

impl WinWindow {
    fn frame_has_buttons(&self) -> bool {
        let extra = self.hub.desk().extra(self.w);
        extra.is_some_and(|e| e.look.borrow().overlay.is_some())
    }

    /// Whether a button of the mouse is down in the window.
    pub fn is_pressed(&self) -> bool {
        self.buttons.get() != 0
    }

    fn draw(&self, scene: &Scene) -> Result<()> {
        let (width, height) = self.size();
        // Hidden ones are drawn too, seldom: they are whole when they come back.
        if width == 0 || height == 0 || self.offscreen {
            return Ok(());
        }
        #[cfg(all(feature = "gpui", target_arch = "x86_64"))]
        if let Some(gpui) = &self.gpui {
            let mut picture = gpui.borrow_mut();
            if picture.is_rested()
                && !self.lost.get()
                && self.painter.borrow().is_same(scene, (width, height))
            {
                return Ok(());
            }
            let other = picture.prepare((width, height))?;
            let lost = self.lost.replace(false) || other;
            let (damage, draw_stats) =
                self.paint(scene, &mut picture.pixels, (width, height), lost);
            if !damage.is_empty() {
                let start = self.trace.then(Instant::now);
                let present_stats = picture.present(&damage, scene.clear, self.trace)?;
                if let Some(start) = start {
                    eprintln!(
                        "krate: presented window=gpui submit_us={} upload_us={} draw_us={} page_us={} blit_us={} rasters={} patches={} tiles_uploaded={} tiles_total={} upload_bytes={} damage_rects={} damage_px={} lost={}",
                        start.elapsed().as_micros(),
                        present_stats.upload_us,
                        present_stats.draw_us,
                        draw_stats.page_us,
                        draw_stats.blit_us,
                        draw_stats.rasters,
                        draw_stats.patches,
                        present_stats.tiles_uploaded,
                        present_stats.tiles_total,
                        present_stats.upload_bytes,
                        damage.len(),
                        math::damage_pixels(&damage),
                        u8::from(lost),
                    );
                }
            }
            return Ok(());
        }
        let mut canvas = self.canvas.borrow_mut();
        let canvas = match &mut *canvas {
            Some(canvas) => canvas,
            none => none.insert(Canvas::new()?),
        };
        let other = canvas.resize((width, height))?;
        let lost = self.lost.replace(false) || other;
        let (damage, draw_stats) = self.paint(scene, canvas.pixels(), (width, height), lost);
        if damage.is_empty() {
            return Ok(());
        }
        let start = self.trace.then(Instant::now);
        let _span = profile::logged(profile::Phase::Present);
        // SAFETY: the context goes back at once.
        unsafe {
            let dc = GetDC(Some(self.w.0));
            if dc.is_invalid() {
                self.lost.set(true);
                return Err(Error::failed("Windows gave no context to draw with"));
            }
            canvas.show(dc, &damage);
            ReleaseDC(Some(self.w.0), dc);
        }
        if let Some(start) = start {
            eprintln!(
                "krate: presented window=cpu submit_us={} page_us={} blit_us={} rasters={} patches={} damage_rects={} damage_px={} lost={}",
                start.elapsed().as_micros(),
                draw_stats.page_us,
                draw_stats.blit_us,
                draw_stats.rasters,
                draw_stats.patches,
                damage.len(),
                math::damage_pixels(&damage),
                u8::from(lost),
            );
        }
        Ok(())
    }

    fn paint(
        &self,
        scene: &Scene,
        pixels: &mut [u32],
        size: (u32, u32),
        lost: bool,
    ) -> (Vec<Rect>, DrawStats) {
        let (damage, mut stats) = self
            .painter
            .borrow_mut()
            .draw_traced(scene, pixels, size, lost, self.trace);
        if !damage.is_empty() {
            let cover_start = self.trace.then(Instant::now);
            let (rows, hole) = self.frame_inside();
            if rows > 0 {
                let (width, height) = size;
                let whole = Rect::new(0, 0, width.cast_signed(), height.cast_signed());
                let hole = hole.map(|h| math::cut(h, whole));
                cover(pixels, width.cast_signed(), &damage, rows, hole);
            }
            if let Some(start) = cover_start {
                stats.blit_us += start.elapsed().as_micros();
            }
        }
        (damage, stats)
    }
}

impl Drop for WinWindow {
    fn drop(&mut self) {
        let w = self.w;
        self.hub.windows.borrow_mut().remove(&w.key());
        #[cfg(all(feature = "gpui", target_arch = "x86_64"))]
        drop(self.gpui.take());
        if !self.offscreen {
            drops::refuse(w.0);
        }
        // SAFETY: only asks.
        if unsafe { IsWindow(Some(w.0)) }.as_bool() {
            w.destroy();
        }
        self.hub.desk().forget(w);
    }
}

impl WinWindow {
    /// Lets what is behind the window show where its pixels are not opaque. A
    /// backdrop does that itself. The empty region blurs nothing.
    fn see_through(&self, on: bool) {
        // Opaque windows start with blur disabled. Only undo a successful enable.
        if on == self.blur_enabled.get() {
            return;
        }
        // SAFETY: the region is this function's own; the window copies it.
        unsafe {
            let mut how = DWM_BLURBEHIND {
                dwFlags: DWM_BB_ENABLE,
                fEnable: on.into(),
                ..Default::default()
            };
            if on {
                how.hRgnBlur = CreateRectRgn(0, 0, -1, -1);
                if how.hRgnBlur.0.is_null() {
                    eprintln!("krate: could not allocate the window blur region");
                    return;
                }
                how.dwFlags |= DWM_BB_BLURREGION;
            }
            if let Err(e) = DwmEnableBlurBehindWindow(self.w.0, &raw const how) {
                eprintln!("krate: a window does not show through: {e}");
            } else {
                self.blur_enabled.set(on);
            }
            if on {
                let _ = DeleteObject(HGDIOBJ(how.hRgnBlur.0));
            }
        }
    }

    /// Magnifiers and other helpers follow the caret of the system. It is never
    /// shown: the page draws its own.
    fn system_caret(&self, caret: Option<[f64; 4]>) {
        // SAFETY: called on the thread of the window; a caret without a bitmap.
        unsafe {
            match caret {
                Some([x, y, width, height]) => {
                    let (width, height) = (width.max(1.0) as i32, height.max(1.0) as i32);
                    if CreateCaret(self.w.0, None, width, height).is_ok() {
                        self.caret.set(true);
                        let _ = SetCaretPos(x as i32, y as i32);
                    }
                }
                None if self.caret.replace(false) => {
                    let _ = DestroyCaret();
                }
                None => {}
            }
        }
    }

    /// The loop of OLE takes the pointer until the button is up again.
    fn drag_out(&self, source: DragSource) {
        // The press is the drag's now: losing the pointer to it ends none.
        self.buttons.set(0);
        // SAFETY: called on the thread of the window.
        unsafe {
            let _ = ReleaseCapture();
        }
        self.hub.set_modal(true);
        let effect = drops::run(source);
        self.hub.set_modal(false);
        self.tell(WindowEvent::DragDone(effect));
    }
}

impl OsWindow for WinWindow {
    fn start_drag(&self, source: DragSource) -> bool {
        *self.outgoing.borrow_mut() = Some(source);
        // Not from here: the app is running now, and has to hear what the loop tells.
        // SAFETY: the window is there.
        unsafe { PostMessageW(Some(self.w.0), WM_DRAG, WPARAM(0), LPARAM(0)) }.is_ok()
    }

    fn drag_answer(&self, effect: Effect) {
        self.drag_effect.set(effect);
    }

    fn handle(&self) -> u64 {
        self.w.key().cast_unsigned() as u64
    }

    fn size(&self) -> (u32, u32) {
        let client = self.w.client();
        (client.width.unsigned_abs(), client.height.unsigned_abs())
    }

    fn scale(&self) -> f64 {
        self.w.client().scale
    }

    fn show(&self) {
        self.lost.set(true);
        self.redraw();
        if self.wanted.take().is_some() {
            self.w.show_first();
        } else {
            self.command(&WindowCommand::Show);
        }
    }

    fn command(&self, command: &WindowCommand) {
        if matches!(command, WindowCommand::Show | WindowCommand::Focus) {
            self.wanted.take();
            self.lost.set(true);
            self.redraw();
        }
        self.hub.desk().window_command(self.w, command);
    }

    fn set_decorated(&self, on: bool) {
        let bar = |on| Look {
            title_bar: if on { TitleBar::Native } else { TitleBar::None },
            ..Look::default()
        };
        if let Err(e) = self.set_look(&bar(!on), &bar(on)) {
            eprintln!("krate: a window keeps its frame: {e}");
        }
    }

    fn set_look(&self, _: &Look, new: &Look) -> Result<()> {
        let dressed = self.hub.desk().dress(self.w, new);
        if self.wanted.get().is_none() {
            dressed?;
        } else if let Err(e) = dressed {
            // It still opens.
            eprintln!("krate: a window lacks what was asked for: {e}");
        }
        // A title bar of the app is part of the content that was asked for.
        if let Some((width, height)) = self.wanted.get() {
            let size = WindowCommand::SetSize(width, height);
            self.hub.desk().window_command(self.w, &size);
        }
        self.see_through(new.transparent && new.backdrop.is_none());
        self.lost.set(true);
        self.redraw();
        Ok(())
    }

    fn read_chrome(&self, state: &mut ChromeState) {
        self.hub.desk().read_window_chrome(self.w, state);
        // The frame has them, also without a title bar.
        state.page_edges = false;
    }

    fn set_thumbs(&self, buttons: &[ThumbButton]) -> Result<()> {
        self.hub.desk().thumbnail(self.w, buttons)
    }

    fn set_min_size(&self, width: i32, height: i32) {
        self.least.set((width, height));
    }

    fn state(&self) -> WindowState {
        self.hub.desk().window_state(self.w)
    }

    fn outer(&self) -> Rect {
        self.w.frame()
    }

    fn origin(&self) -> Option<(i32, i32)> {
        origin(self.w.0)
    }

    fn set_cursor(&self, icon: CursorIcon) {
        let cursor = cursor(icon);
        if self.cursor.replace(cursor) != cursor && self.inside.get() {
            // SAFETY: a shared cursor. Windows asks again when the pointer moves.
            unsafe { SetCursor(Some(cursor)) };
        }
    }

    fn text_around(&self, around: Option<&krate_doc::Around>) {
        self.composing.set_around(around);
    }

    fn text_input(&self, caret: Option<[f64; 4]>) {
        self.composing.set_caret(self.w.0, caret);
        self.system_caret(caret);
    }

    fn access(&self, access: Access) {
        self.accessible.update(access);
    }

    fn rest(&self) {
        self.painter.borrow_mut().rest();
        #[cfg(all(feature = "gpui", target_arch = "x86_64"))]
        if let Some(gpui) = &self.gpui {
            gpui.borrow_mut().rest();
        }
    }

    fn redraw(&self) {
        self.redraw.set(true);
    }

    fn present(&self, scene: &Scene) {
        if let Err(e) = self.draw(scene) {
            eprintln!("krate: a window could not be drawn: {e}");
            #[cfg(all(feature = "gpui", target_arch = "x86_64"))]
            if self.gpui.is_some() {
                self.hub.failure.set(Some(e));
                self.hub.ended.set(true);
                hub::wake_up();
            }
        }
        profile::log_frame();
    }

    fn move_by(&self, dx: i32, dy: i32) -> bool {
        let mut at = windows::Win32::Foundation::RECT::default();
        // SAFETY: the window is there, and the rectangle is written by the call.
        unsafe {
            if IsZoomed(self.w.0).as_bool() || GetWindowRect(self.w.0, &raw mut at).is_err() {
                return false;
            }
            let how = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            SetWindowPos(self.w.0, None, at.left + dx, at.top + dy, 0, 0, how).is_ok()
        }
    }

    fn drag(&self, edge: Option<Edge>) -> Result<()> {
        self.w.grab(edge);
        Ok(())
    }
}
