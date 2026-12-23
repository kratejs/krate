//! Title bars, backdrops, moving a window from its page, and the taskbar.

use std::mem::ManuallyDrop;

use krate_native_proto::chrome::{BACKDROPS, parse_color, value_of};
use windows::Win32::Foundation::{ERROR_SUCCESS, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_TEXT_COLOR,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_Title;
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW,
    ITaskbarList3, SHStrDupW, SetCurrentProcessExplicitAppUserModelID, ShellLink, THB_FLAGS,
    THB_ICON, THB_TOOLTIP, THBF_DISABLED, THBF_DISMISSONCLICK, THBF_ENABLED, THBF_HIDDEN,
    THUMBBUTTON, TaskbarList,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, w};

use super::badge::Shown;
use super::window::{Extra, Hwnd};
use super::desk::Desk;
use super::wide;
use crate::chrome::{
    ChromeState, Edge, Feature, JumpTask, Look, MAX_THUMB_BUTTONS, ThumbButton, TitleBar, frame,
};
use crate::theme::{Appearance, Source};
use crate::{Error, Result, winlook};

/// The build number of Windows.
fn build() -> u32 {
    let mut v = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure has the size it says.
    let _ = unsafe { windows::Wdk::System::SystemServices::RtlGetVersion(&raw mut v) };
    v.dwBuildNumber
}

/// Whether the user has dark apps.
pub fn system_is_dark() -> bool {
    let (mut light, mut size) = (1u32, 4u32);
    // SAFETY: the value is written into a number of the given size.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast()),
            Some(&raw mut size),
        )
    };
    read == ERROR_SUCCESS && light == 0
}

/// Whether the app was installed as a package, which gives it an identity.
pub fn packaged() -> bool {
    let mut length = 0;
    // SAFETY: only asks for the length. The error is that there is no
    // package; with one the buffer is too small.
    let answer = unsafe { GetCurrentPackageFullName(&raw mut length, None) };
    answer != windows::Win32::Foundation::APPMODEL_ERROR_NO_PACKAGE
}

/// Gives the process the name its jump list belongs to. An app from a package
/// has one already.
pub fn name_process(app_id: &str) {
    if !packaged() {
        let id = wide(&winlook::user_model_id(app_id));
        // SAFETY: the string is copied.
        let _ = unsafe { SetCurrentProcessExplicitAppUserModelID(&id) };
    }
}

/// The styles of a window with this title bar. One without buttons has no
/// menu of the system either, because that is where the buttons come from.
/// The caption stays in every case: it brings the shadow and the animations,
/// and [`calculate`] gives its space to the page.
pub fn styled(style: isize, bar: TitleBar) -> isize {
    let style = style | WS_CAPTION.0 as isize;
    if bar == TitleBar::None {
        style & !(WS_SYSMENU.0 as isize)
    } else {
        style | WS_SYSMENU.0 as isize
    }
}

impl Hwnd {
    pub fn attribute<T>(self, name: DWMWINDOWATTRIBUTE, value: &T) -> windows::core::Result<()> {
        // SAFETY: the value has the size given.
        unsafe {
            let value: *const T = value;
            DwmSetWindowAttribute(self.0, name, value.cast(), size_of::<T>() as u32)
        }
    }

    /// The thickness of the edge that resizes a window.
    fn border(self) -> i32 {
        let dpi = self.dpi() as u32;
        // SAFETY: asks for numbers.
        unsafe {
            GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi)
                + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
        }
    }

    /// Lets the system draw the shadow, and the material behind the page.
    pub fn extend_frame(self, look: &Look) {
        let all = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let top = |height| MARGINS {
            cyTopHeight: height,
            ..MARGINS::default()
        };
        let margins = match (&look.overlay, look.title_bar) {
            _ if look.backdrop.is_some() => all,
            (Some(o), _) => top(self.scale(o.height as i32).max(1)),
            (None, bar) if bar.is_custom() => top(1),
            _ if look.transparent => all,
            _ => MARGINS::default(),
        };
        // SAFETY: called on the thread of the window.
        let _ = unsafe { DwmExtendFrameIntoClientArea(self.0, &raw const margins) };
    }

    fn color_caption(self, look: &Look) {
        let color = |text: Option<&String>| {
            let text = text.map(String::as_str).unwrap_or_default();
            parse_color(text).map_or(DWMWA_COLOR_DEFAULT, winlook::color_ref)
        };
        let o = look.overlay.as_ref();
        let _ = self.attribute(DWMWA_CAPTION_COLOR, &color(o.map(|o| &o.color)));
        let _ = self.attribute(DWMWA_TEXT_COLOR, &color(o.map(|o| &o.symbol_color)));
    }

    /// Starts what a press on the frame starts, while the button is down.
    pub fn grab(self, edge: Option<Edge>) {
        // SAFETY: called on the thread of the window, which has no pointer
        // of its own at hand.
        unsafe {
            // The state is that of the real button, whatever hand it is for.
            let button = if GetSystemMetrics(SM_SWAPBUTTON) == 0 {
                VK_LBUTTON
            } else {
                VK_RBUTTON
            };
            if GetAsyncKeyState(i32::from(button.0)) >= 0 {
                return;
            }
            let mut p = POINT::default();
            let _ = GetCursorPos(&raw mut p);
            let _ = ReleaseCapture();
            let at = (p.x as u32 & 0xffff) | (p.y as u32 & 0xffff) << 16;
            let part = WPARAM(edge.map_or(HTCAPTION, hit_code) as usize);
            let _ = PostMessageW(Some(self.0), WM_NCLBUTTONDOWN, part, LPARAM(at as isize));
        }
    }
}

/// The button in the taskbar thumbnail that a `WM_COMMAND` is from.
pub fn thumb_slot(id: u32) -> Option<usize> {
    frame::thumb_slot(id)
}

fn hit_code(edge: Edge) -> u32 {
    match edge {
        Edge::TopLeft => HTTOPLEFT,
        Edge::Top => HTTOP,
        Edge::TopRight => HTTOPRIGHT,
        Edge::Left => HTLEFT,
        Edge::Right => HTRIGHT,
        Edge::BottomLeft => HTBOTTOMLEFT,
        Edge::Bottom => HTBOTTOM,
        Edge::BottomRight => HTBOTTOMRIGHT,
    }
}

/// `WM_NCCALCSIZE`: the space of the caption belongs to the page.
pub fn calculate(w: Hwnd, extra: &Extra, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if wp.0 == 0 || !extra.look.borrow().title_bar.is_custom() {
        return None;
    }
    // SAFETY: with this wParam the message carries the structure, whose first
    // rectangle goes in as the window and comes out as the client area.
    unsafe {
        let client = &raw mut (*(lp.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0];
        let window = *client;
        let answer = DefWindowProcW(w.0, WM_NCCALCSIZE, wp, lp);
        let maximized = IsZoomed(w.0).as_bool();
        (*client).top = frame::client_top(window.top, window.bottom, (*client).bottom, maximized);
        Some(answer)
    }
}

/// `WM_NCHITTEST`: the edges, now that the system does not find the upper one.
pub fn hit(w: Hwnd, extra: &Extra, x: i32, y: i32) -> Option<LRESULT> {
    if !extra.look.borrow().title_bar.is_custom() {
        return None;
    }
    let mut r = RECT::default();
    // SAFETY: the rectangle is written.
    let fixed = unsafe {
        let _ = GetWindowRect(w.0, &raw mut r);
        IsZoomed(w.0).as_bool() || GetWindowLongPtrW(w.0, GWL_STYLE) & WS_THICKFRAME.0 as isize == 0
    };
    let border = if fixed { 0 } else { w.border() };
    let size = (r.right - r.left, r.bottom - r.top);
    let edge = frame::edge_at(size, (x - r.left, y - r.top), border);
    Some(LRESULT(edge.map_or(HTCLIENT, hit_code) as isize))
}

/// The button of a window in the taskbar, with those in its thumbnail.
#[derive(Default)]
pub struct Taskbar {
    list: Option<ITaskbarList3>,
    /// Explorer has made the button of the window.
    ready: bool,
    /// The slots can be added once and never be taken away.
    added: bool,
    buttons: Vec<ThumbButton>,
    icons: Vec<HICON>,
}

impl Taskbar {
    fn free_icons(&mut self) {
        for icon in self.icons.drain(..) {
            // SAFETY: the icon was made here, and the taskbar has a copy.
            let _ = unsafe { DestroyIcon(icon) };
        }
    }

    fn list(&mut self) -> windows::core::Result<ITaskbarList3> {
        if let Some(list) = &self.list {
            return Ok(list.clone());
        }
        // SAFETY: COM runs on this thread.
        let list: ITaskbarList3 = unsafe {
            let list: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
            list.HrInit()?;
            list
        };
        Ok(self.list.insert(list).clone())
    }

    /// Shows the badge and the progress of the app on the button, once there
    /// is one.
    pub fn mark(&mut self, w: Hwnd, shown: &Shown) -> windows::core::Result<()> {
        if !self.ready {
            return Ok(());
        }
        shown.mark(&self.list()?, w)
    }

    /// Tells the taskbar about the buttons, once it knows the window.
    fn apply(&mut self, w: Hwnd) -> windows::core::Result<()> {
        if !self.ready || (self.buttons.is_empty() && !self.added) {
            return Ok(());
        }
        let list = self.list()?;
        self.free_icons();
        let mut slots = [THUMBBUTTON::default(); MAX_THUMB_BUTTONS];
        for (n, slot) in slots.iter_mut().enumerate() {
            slot.iId = n as u32 + 1;
            slot.dwMask = THB_FLAGS;
            let Some(b) = self.buttons.get(n) else {
                slot.dwFlags = THBF_HIDDEN | THBF_DISABLED;
                continue;
            };
            slot.dwMask |= THB_TOOLTIP;
            // The last unit stays 0.
            let name = b.name().encode_utf16().take(slot.szTip.len() - 1);
            slot.szTip.iter_mut().zip(name).for_each(|(to, c)| *to = c);
            if let Some(icon) = super::icon(&b.icon, w.scale(16)) {
                self.icons.push(icon);
                slot.dwMask |= THB_ICON;
                slot.hIcon = icon;
            }
            slot.dwFlags = match (b.hidden, b.disabled) {
                (true, _) => THBF_HIDDEN,
                (_, true) => THBF_DISABLED,
                _ => THBF_ENABLED,
            };
            if b.dismiss_on_click {
                slot.dwFlags |= THBF_DISMISSONCLICK;
            }
        }
        // SAFETY: the taskbar copies the structures.
        unsafe {
            if self.added {
                list.ThumbBarUpdateButtons(w.0, &slots)?;
            } else {
                list.ThumbBarAddButtons(w.0, &slots)?;
            }
        }
        self.added = true;
        Ok(())
    }
}

impl Drop for Taskbar {
    fn drop(&mut self) {
        self.free_icons();
    }
}

/// `TaskbarButtonCreated`. It comes again when Explorer starts again, which
/// has forgotten the buttons then.
pub(super) fn taskbar_ready(w: Hwnd, extra: &Extra, shown: &Shown) {
    let mut bar = extra.taskbar.borrow_mut();
    bar.ready = true;
    bar.added = false;
    if let Err(e) = bar.apply(w) {
        eprintln!("krate: the buttons of the taskbar thumbnail: {e}");
    }
    if !shown.nothing()
        && let Err(e) = bar.mark(w, shown)
    {
        eprintln!("krate: the badge in the taskbar: {e}");
    }
}

impl Desk {
    /// [`taskbar_ready`] with what the app shows there.
    pub fn taskbar_ready(&self, w: Hwnd) {
        if let Some(extra) = self.extra(w) {
            taskbar_ready(w, &extra, &self.badge);
        }
    }

    /// Whether the windows are dark now.
    pub fn is_dark(&self) -> bool {
        self.theme.get().is_dark(Appearance {
            dark: system_is_dark(),
            high_contrast: false,
        })
    }

    pub fn chrome_features(&self) -> Vec<Feature> {
        let mut all = vec![
            Feature::TitleBar,
            Feature::Transparent,
            Feature::Drag,
            Feature::Resize,
            Feature::ThumbButtons,
        ];
        if winlook::has_backdrops(build()) {
            all.push(Feature::Backdrop);
        }
        all
    }

    /// Makes a window look as it should, old styles or not.
    pub fn dress(&self, w: Hwnd, look: &Look) -> Result<()> {
        let Some(extra) = self.extra(w) else {
            return Err(Error::Closed);
        };
        let build = build();
        if winlook::has_backdrops(build) {
            let name = look.backdrop.as_deref().unwrap_or("none");
            let kind = value_of(&BACKDROPS, name).unwrap_or(1);
            w.attribute(DWMWA_SYSTEMBACKDROP_TYPE, &kind)?;
        }
        extra.look.replace(look.clone());
        extra.restyle(w, |style| styled(style, look.title_bar));
        w.extend_frame(look);
        if winlook::has_caption_colors(build) {
            w.color_caption(look);
        }
        w.repaint();
        Ok(())
    }

    /// The theme the app chose, for all its windows.
    pub fn follow(&self, source: Source) {
        self.theme.set(source);
        self.dress_all();
    }

    /// Gives every window the theme again.
    pub fn dress_all(&self) {
        for (w, _) in self.windows() {
            self.follow_theme(w);
        }
    }

    /// Follows the theme of the app, or the light or dark apps of the system.
    pub fn follow_theme(&self, w: Hwnd) {
        let Some(extra) = self.extra(w) else { return };
        let dark = self.is_dark();
        extra.dark.set(dark);
        // Older than Windows 10 20H1 it has another number, and no effect.
        let _ = w.attribute(DWMWA_USE_IMMERSIVE_DARK_MODE, &i32::from(dark));
        w.repaint();
    }

    pub fn read_window_chrome(&self, w: Hwnd, state: &mut ChromeState) {
        let extra = self.extra(w);
        let style = extra.map_or(0, |e| e.style(w));
        state.resizable = style & WS_THICKFRAME.0 as isize != 0;
    }

    pub fn thumbnail(&self, w: Hwnd, buttons: &[ThumbButton]) -> Result<()> {
        let extra = self.extra(w).ok_or(Error::Closed)?;
        let mut bar = extra.taskbar.borrow_mut();
        bar.buttons = buttons.to_vec();
        Ok(bar.apply(w)?)
    }

    pub fn jump_list(&self, tasks: &[JumpTask]) -> Result<()> {
        let id = wide(&winlook::user_model_id(&self.app_id));
        // SAFETY: COM runs on this thread, and every string is copied.
        unsafe {
            let list: ICustomDestinationList =
                CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
            if tasks.is_empty() {
                return Ok(list.DeleteList(&id)?);
            }
            list.SetAppID(&id)?;
            let mut slots = 0;
            // The items the user removed; tasks cannot be removed.
            let _: IObjectArray = list.BeginList(&raw mut slots)?;
            let filled = fill(&list, tasks);
            if filled.is_err() {
                let _ = list.AbortList();
            }
            Ok(filled?)
        }
    }
}

fn fill(list: &ICustomDestinationList, tasks: &[JumpTask]) -> windows::core::Result<()> {
    // SAFETY: COM runs on this thread.
    unsafe {
        let all: IObjectCollection =
            CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
        for task in tasks {
            all.AddObject(&link(task)?)?;
        }
        list.AddUserTasks(&all.cast::<IObjectArray>()?)?;
        list.CommitList()
    }
}

/// A link that starts this program with the arguments of a task.
fn link(task: &JumpTask) -> windows::core::Result<IShellLinkW> {
    let program = std::env::current_exe().map_err(windows::core::Error::from)?;
    let program = windows::core::HSTRING::from(program.as_os_str());
    // SAFETY: COM runs on this thread, and every string is copied. The title
    // belongs to the variant, which frees it.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&program)?;
        link.SetArguments(&wide(&task.command_line()))?;
        link.SetDescription(&wide(&task.description))?;
        if task.icon_path.is_empty() {
            link.SetIconLocation(&program, 0)?;
        } else {
            link.SetIconLocation(&wide(&task.icon_path), task.icon_index)?;
        }
        let mut title = PROPVARIANT::default();
        let inner: &mut ManuallyDrop<_> = &mut title.Anonymous.Anonymous;
        inner.vt = VT_LPWSTR;
        inner.Anonymous.pwszVal = SHStrDupW(&wide(&task.title))?;
        let store: IPropertyStore = link.cast()?;
        store.SetValue(&PKEY_Title, &raw const title)?;
        store.Commit()?;
        Ok(link)
    }
}
