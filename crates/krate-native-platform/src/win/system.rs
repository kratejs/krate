//! What Windows tells every program about the machine.

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Foundation::{E_ACCESSDENIED, WAIT_OBJECT_0};
use windows::Win32::Foundation::{LPARAM, LRESULT, RECT, TRUE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW,
    HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, POWER_REQUEST_TYPE, PowerCreateRequest, PowerRequestDisplayRequired,
    PowerRequestSystemRequired, PowerSetRequest, SYSTEM_POWER_STATUS,
};
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
use windows::Win32::System::Threading::{
    OpenProcess, POWER_REQUEST_CONTEXT_SIMPLE_STRING, PROCESS_SYNCHRONIZE, REASON_CONTEXT,
    REASON_CONTEXT_0, WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    MONITORINFOF_PRIMARY, NONCLIENTMETRICSW, SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SPI_GETNONCLIENTMETRICS,
    SPI_SETHIGHCONTRAST,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW, WM_DISPLAYCHANGE,
    WM_POWERBROADCAST, WM_SETTINGCHANGE, WM_WTSSESSION_CHANGE,
};
use windows::core::{BOOL, PCWSTR, PWSTR};

use super::desk::{Desk, callback};
use super::wide;
use crate::layout::Rect;
use crate::power::{Awake, PowerEvent, Sample, messages};
use crate::screen::{Display, primary_first};
use crate::theme::Appearance;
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

/// Keeps the machine awake while the process has it open.
struct Request(HANDLE);

// SAFETY: any thread may use and close the handle.
unsafe impl Send for Request {}
// SAFETY: it is only closed, by its owner.
unsafe impl Sync for Request {}

impl Drop for Request {
    fn drop(&mut self) {
        // SAFETY: the handle is this value's own. Closing it ends what was
        // asked with it.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub fn stay_awake(reason: &str, display: bool) -> Result<Awake> {
    // Windows shows it in `powercfg /requests`.
    let reason = wide(reason);
    let context = REASON_CONTEXT {
        Version: POWER_REQUEST_CONTEXT_VERSION,
        Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
        Reason: REASON_CONTEXT_0 {
            SimpleReasonString: PWSTR(reason.as_ptr().cast_mut()),
        },
    };
    let set = |handle, what: POWER_REQUEST_TYPE| {
        // SAFETY: the handle is open.
        unsafe { PowerSetRequest(handle, what) }
    };
    // SAFETY: the reason lives during the call, which copies it.
    let request = Request(unsafe { PowerCreateRequest(&raw const context) }?);
    set(request.0, PowerRequestSystemRequired)?;
    if display {
        set(request.0, PowerRequestDisplayRequired)?;
    }
    Ok(Awake(Box::new(request)))
}

pub fn appearance() -> Appearance {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..HIGHCONTRASTW::default()
    };
    // SAFETY: the structure has the size it says and is written.
    let known = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some((&raw mut contrast).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    Appearance {
        dark: super::chrome::system_is_dark(),
        high_contrast: known.is_ok() && contrast.dwFlags.contains(HCF_HIGHCONTRASTON),
    }
}

/// Whether the animations in windows are off, which is how Windows asks for less
/// motion and what browsers go by.
pub fn reduced_motion() -> bool {
    let mut on = BOOL(1);
    // SAFETY: the number is written, or stays.
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    !on.as_bool()
}

/// The font of messages, which depends on the language of Windows.
pub fn ui_font() -> Option<String> {
    let mut all = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..NONCLIENTMETRICSW::default()
    };
    // SAFETY: the structure has the size it says and is written.
    unsafe {
        SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            all.cbSize,
            Some((&raw mut all).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .ok()?;
    let name = &all.lfMessageFont.lfFaceName;
    let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
    Some(String::from_utf16_lossy(&name[..end])).filter(|n| !n.is_empty())
}

/// Whether a `WM_SETTINGCHANGE` is about colors.
fn is_about_colors(w: WPARAM, l: LPARAM) -> bool {
    if w.0 == SPI_SETHIGHCONTRAST.0 as usize {
        return true;
    }
    // SAFETY: the message carries the name of what changed, or nothing.
    let what = (l.0 != 0).then(|| unsafe { PCWSTR(l.0 as *const u16).to_string() });
    matches!(what, Some(Ok(name)) if name == "ImmersiveColorSet")
}

/// Whether a process still runs. One that nobody may ask about does.
pub fn is_running(pid: u32) -> bool {
    // SAFETY: the handle is this function's own.
    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(process) => {
                let ended = WaitForSingleObject(process, 0) == WAIT_OBJECT_0;
                let _ = CloseHandle(process);
                !ended
            }
            Err(e) => e.code() == E_ACCESSDENIED,
        }
    }
}

/// Asks to hear of the screen lock.
pub fn watch(window: HWND) {
    // SAFETY: the window is this process' own.
    if let Err(e) = unsafe { WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) } {
        eprintln!("krate: the screen lock is not told: {e}");
    }
}

impl Desk {
    pub fn read_power(&self) -> Sample {
        let mut status = SYSTEM_POWER_STATUS::default();
        let mut input = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            ..LASTINPUTINFO::default()
        };
        // SAFETY: the structures are written; the second has its size.
        let (known, idle) = unsafe {
            let known = GetSystemPowerStatus(&raw mut status).is_ok();
            let idle = GetLastInputInfo(&raw mut input)
                .as_bool()
                .then(|| messages::idle(GetTickCount(), input.dwTime));
            (known, idle)
        };
        Sample {
            on_battery: known && status.ACLineStatus == 0,
            idle,
            locked: self.locked.get(),
        }
    }
}

/// A message to all windows, which the message window gets too. `None` leaves
/// it to Windows.
pub fn message(message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    match message {
        WM_DISPLAYCHANGE => callback((), |desk| desk.hears.event(Event::DisplaysChanged)),
        WM_SETTINGCHANGE => callback((), |desk| {
            if is_about_colors(w, l) {
                desk.dress_all();
                desk.hears.event(Event::ThemeChanged);
            }
        }),
        WM_POWERBROADCAST => {
            callback((), |desk| {
                let asleep = &desk.asleep;
                if let Some(event) = messages::broadcast(w.0, asleep.get()) {
                    asleep.set(event == PowerEvent::Suspend);
                    desk.hears.event(Event::Power(event));
                }
            });
            // Windows may do what it asks about.
            return Some(LRESULT(1));
        }
        WM_WTSSESSION_CHANGE => callback((), |desk| {
            if let Some(event) = messages::session(w.0) {
                desk.locked.set(event == PowerEvent::Lock);
                desk.hears.event(Event::Power(event));
            }
        }),
        _ => return None,
    }
    Some(LRESULT(0))
}
