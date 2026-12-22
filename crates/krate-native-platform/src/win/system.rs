//! What Windows tells every program about the machine.

use windows::Win32::Foundation::{LPARAM, LRESULT, RECT, TRUE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW,
    HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{MONITORINFOF_PRIMARY, WM_DISPLAYCHANGE};
use windows::core::{BOOL, PCWSTR};

use super::callback;
use crate::layout::Rect;
use crate::screen::{Display, primary_first};
use crate::{Error, Event, Result};

fn rect(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

unsafe extern "system" fn collect(m: HMONITOR, _: HDC, _: *mut RECT, all: LPARAM) -> BOOL {
    // SAFETY: `displays` passes its list, which nothing else uses meanwhile.
    unsafe { (*(all.0 as *mut Vec<HMONITOR>)).push(m) };
    TRUE
}

/// `None` for one that is gone.
fn read(monitor: HMONITOR) -> Option<Display> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..DEVMODEW::default()
    };
    let (mut dpi, mut same) = (96, 96);
    // SAFETY: the structures have the sizes they say; the name ends with 0.
    let known = unsafe {
        if !GetMonitorInfoW(monitor, (&raw mut info).cast()).as_bool() {
            return None;
        }
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut same);
        let device = PCWSTR(info.szDevice.as_ptr());
        EnumDisplaySettingsW(device, ENUM_CURRENT_SETTINGS, &raw mut mode).as_bool()
    };
    let end = info.szDevice.iter().position(|c| *c == 0);
    let device = String::from_utf16_lossy(&info.szDevice[..end.unwrap_or(info.szDevice.len())]);
    let i = info.monitorInfo;
    Some(Display {
        id: device.trim_start_matches(r"\\.\").to_owned(),
        name: device,
        scale: f64::from(dpi) / 96.0,
        primary: i.dwFlags & MONITORINFOF_PRIMARY != 0,
        refresh_hz: if known {
            f64::from(mode.dmDisplayFrequency)
        } else {
            0.0
        },
        ..Display::placed(rect(i.rcMonitor), rect(i.rcWork))
    })
}

pub fn displays() -> Result<Vec<Display>> {
    let mut found: Vec<HMONITOR> = Vec::new();
    let to = LPARAM((&raw mut found) as isize);
    // SAFETY: the callback only runs during the call, while the list lives.
    unsafe { EnumDisplayMonitors(None, None, Some(collect), to) }.ok()?;
    let all: Vec<Display> = found.into_iter().filter_map(read).collect();
    if all.is_empty() {
        return Err(Error::failed("Windows knows no monitors"));
    }
    Ok(primary_first(all))
}

/// A message to all windows, which the message window gets too. `None` leaves
/// it to Windows.
pub fn message(message: u32, _: WPARAM, _: LPARAM) -> Option<LRESULT> {
    match message {
        WM_DISPLAYCHANGE => callback((), |core| core.emit(Event::DisplaysChanged)),
        _ => return None,
    }
    Some(LRESULT(0))
}
