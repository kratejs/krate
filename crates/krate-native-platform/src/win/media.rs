//! What pages ask WebView2 for, the switches of Windows and what can be
//! captured.
//!
//! A page that wants the camera and the microphone asks twice, once for each.
//! Windows shows no question of its own to a program that is not a package, so
//! asking for its consent only reads the switch.

use std::path::Path;

use krate_native_proto::manifest::MemoryProfile;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS,
    COREWEBVIEW2_PERMISSION_STATE_ALLOW, COREWEBVIEW2_PERMISSION_STATE_DENY, ICoreWebView2,
    ICoreWebView2_27, ICoreWebView2PermissionRequestedEventArgs,
    ICoreWebView2PermissionRequestedEventArgs3, ICoreWebView2ScreenCaptureStartingEventArgs,
};
use webview2_com::{PermissionRequestedEventHandler, ScreenCaptureStartingEventHandler};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC, GetDIBits, GetMonitorInfoW,
    HDC, HMONITOR, MONITORINFO, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, Interface, PWSTR, Result as ComResult, w};

use super::webview::text;
use super::{Win, com, wide};
use crate::image::Image;
use crate::main_only::MainOnly;
use crate::permission::win::{Row, consent as combined, kind, origin, setting, window};
use crate::permission::{Consent, Kind, Source, SourceKind, decide};
use crate::toolkit::Core;
use crate::{AppHandle, ORIGIN, Result, ViewRef};

/// `PW_RENDERFULLCONTENT`: windows that draw with the graphics card too.
const FULL_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);
const MAX_WINDOWS: usize = 200;
const MAX_SIDE: i32 = 16384;

pub fn watch(page: &ICoreWebView2, view: ViewRef) -> ComResult<()> {
    let mut token = 0;
    let asks = move |_, args: Option<ICoreWebView2PermissionRequestedEventArgs>| {
        com(|core| args.map_or(Ok(()), |args| on_request(core, view, args)))
    };
    let asks = PermissionRequestedEventHandler::create(Box::new(asks));
    // SAFETY: called on the main thread; the token is not needed again.
    unsafe { page.add_PermissionRequested(&asks, &raw mut token)? };
    // With an older runtime only its own picker stands before the screen.
    let Ok(page) = page.cast::<ICoreWebView2_27>() else {
        return Ok(());
    };
    let captures = move |_, args: Option<ICoreWebView2ScreenCaptureStartingEventArgs>| {
        com(|core| args.map_or(Ok(()), |args| on_capture(core, view, args)))
    };
    let captures = ScreenCaptureStartingEventHandler::create(Box::new(captures));
    // SAFETY: as above.
    unsafe { page.add_ScreenCaptureStarting(&captures, &raw mut token) }
}

fn on_request(
    core: &Core<Win>,
    view: ViewRef,
    args: ICoreWebView2PermissionRequestedEventArgs,
) -> ComResult<()> {
    let mut wanted = COREWEBVIEW2_PERMISSION_KIND(0);
    // SAFETY: called on the main thread with live arguments.
    unsafe { args.PermissionKind(&raw mut wanted)? };
    if wanted == COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS {
        // The app decides on each download. A question of the browser would stand
        // in its window.
        // SAFETY: as above.
        return unsafe { args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW) };
    }
    let Some(kind) = kind(wanted.0) else {
        return Ok(());
    };
    let o = &core.options;
    if matches!(kind, Kind::Camera | Kind::Microphone)
        && o.memory != MemoryProfile::Performance
        && !o.features.webrtc
    {
        // SAFETY: as above.
        return unsafe { args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY) };
    }
    // SAFETY: as above.
    let (deferral, url) = unsafe { (args.GetDeferral()?, text(|p| args.Uri(p))) };
    let handle = core.handle.clone();
    let held = MainOnly::new((args, deferral), handle.clone());
    decide(o, view, origin(&url), vec![kind], move |allow| {
        handle.post(move |_| {
            let Some((args, deferral)) = held.take() else {
                return;
            };
            let state = if allow {
                COREWEBVIEW2_PERMISSION_STATE_ALLOW
            } else {
                COREWEBVIEW2_PERMISSION_STATE_DENY
            };
            // SAFETY: as above. The app remembers the answer, not WebView2.
            unsafe {
                let _ = args.SetState(state);
                if let Ok(args) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() {
                    let _ = args.SetSavesInProfile(false);
                }
                let _ = deferral.Complete();
            }
        });
    });
    Ok(())
}

/// WebView2 shows its own picker once the app allows it.
fn on_capture(
    core: &Core<Win>,
    view: ViewRef,
    args: ICoreWebView2ScreenCaptureStartingEventArgs,
) -> ComResult<()> {
    // SAFETY: called on the main thread with live arguments.
    let deferral = unsafe { args.GetDeferral()? };
    let handle = core.handle.clone();
    let held = MainOnly::new((args, deferral), handle.clone());
    let kinds = vec![Kind::Screen];
    decide(&core.options, view, ORIGIN.into(), kinds, move |allow| {
        handle.post(move |_| {
            let Some((args, deferral)) = held.take() else {
                return;
            };
            // SAFETY: as above.
            unsafe {
                if !allow {
                    let _ = args.SetCancel(true);
                }
                let _ = deferral.Complete();
            }
        });
    });
    Ok(())
}

fn value(root: HKEY, key: &str) -> String {
    let mut buffer = [0u16; 32];
    let mut size = size_of_val(&buffer) as u32;
    // SAFETY: the text is written into a buffer of the given size.
    let read = unsafe {
        RegGetValueW(
            root,
            &wide(key),
            w!("Value"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&raw mut size),
        )
    };
    if read != ERROR_SUCCESS {
        return String::new();
    }
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

pub async fn consent(kind: Kind) -> Result<Consent> {
    const STORE: &str =
        r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore";
    let Some(name) = setting(kind) else {
        return Err(crate::Error::failed(format!(
            "Windows has no privacy switch for {kind}"
        )));
    };
    let key = format!(r"{STORE}\{name}");
    Ok(combined(&[
        value(HKEY_LOCAL_MACHINE, &key),
        value(HKEY_CURRENT_USER, &key),
        value(HKEY_CURRENT_USER, &format!(r"{key}\NonPackaged")),
    ]))
}

pub async fn ask_consent(_: &AppHandle, kind: Kind) -> Result<Consent> {
    consent(kind).await
}

/// Collects what an enumeration finds.
unsafe extern "system" fn add_monitor(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    all: LPARAM,
) -> BOOL {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..MONITORINFO::default()
    };
    // SAFETY: `screens` passes its list, which nothing else uses meanwhile.
    unsafe {
        if GetMonitorInfoW(monitor, &raw mut info).as_bool() {
            (*(all.0 as *mut Vec<RECT>)).push(info.rcMonitor);
        }
    }
    true.into()
}

unsafe extern "system" fn add_window(window: HWND, all: LPARAM) -> BOOL {
    // SAFETY: as above.
    let all = unsafe { &mut *(all.0 as *mut Vec<HWND>) };
    all.push(window);
    (all.len() < MAX_WINDOWS).into()
}

/// The name of the program a window belongs to.
fn program(window: HWND) -> String {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: the buffer has the length given, and the handle is closed.
    let read = unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(window, Some(&raw mut id));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else {
            return String::new();
        };
        let name = PWSTR(path.as_mut_ptr());
        let read = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, name, &raw mut length);
        let _ = CloseHandle(process);
        read
    };
    if read.is_err() {
        return String::new();
    }
    let path = String::from_utf16_lossy(&path[..length as usize]);
    let name = Path::new(&path).file_stem().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

fn describe(window: HWND) -> Row {
    let mut r = RECT::default();
    let mut cloaked = 0u32;
    let mut title = [0u16; 512];
    // SAFETY: the values have the sizes given. A window that is gone leaves
    // them as they are.
    unsafe {
        let _ = GetWindowRect(window, &raw mut r);
        let to = (&raw mut cloaked).cast();
        let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, to, 4);
        let length = GetWindowTextW(window, &mut title);
        let style = GetWindowLongW(window, GWL_EXSTYLE) as u32;
        Row {
            handle: window.0 as usize,
            title: String::from_utf16_lossy(&title[..usize::try_from(length).unwrap_or(0)]),
            app: program(window),
            width: r.right - r.left,
            height: r.bottom - r.top,
            visible: IsWindowVisible(window).as_bool(),
            cloaked: cloaked != 0,
            tool: style & WS_EX_TOOLWINDOW.0 != 0,
        }
    }
}

/// Lets `paint` fill a bitmap of this size, and makes a PNG of it.
fn picture(
    width: i32,
    height: i32,
    to: u32,
    paint: impl FnOnce(HDC, HDC) -> bool,
) -> Option<bytes::Bytes> {
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return None;
    }
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    // Rows from the top, 32 bits for each pixel.
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..BITMAPINFOHEADER::default()
        },
        ..BITMAPINFO::default()
    };
    // SAFETY: everything that is made here is given back here, and the
    // pixels have room for the picture.
    let read = unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let before = SelectObject(memory, bitmap.into());
        let painted = paint(memory, screen);
        // The bitmap must not be selected while it is read.
        SelectObject(memory, before);
        let rows = if painted {
            let to = Some(pixels.as_mut_ptr().cast());
            GetDIBits(
                memory,
                bitmap,
                0,
                height as u32,
                to,
                &raw mut info,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        rows
    };
    if read == 0 {
        return None;
    }
    let row = width as usize * 4;
    let image = Image::from_cairo(&pixels, width as usize, row, true);
    image.shrink(to).encode().ok().map(Into::into)
}

fn screens(thumbnail: u32) -> Vec<Source> {
    let mut all: Vec<RECT> = Vec::new();
    // SAFETY: the list outlives the call.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(add_monitor),
            LPARAM((&raw mut all) as isize),
        );
    }
    let sources = all.iter().enumerate().map(|(n, r)| {
        let (width, height) = (r.right - r.left, r.bottom - r.top);
        let shoot = |memory, screen| {
            let how = SRCCOPY | CAPTUREBLT;
            // SAFETY: both contexts are live.
            unsafe {
                BitBlt(
                    memory,
                    0,
                    0,
                    width,
                    height,
                    Some(screen),
                    r.left,
                    r.top,
                    how,
                )
            }
            .is_ok()
        };
        Source {
            id: format!("screen:{}", n + 1),
            kind: SourceKind::Screen,
            name: format!("Screen {}", n + 1),
            app: String::new(),
            width,
            height,
            thumbnail: (thumbnail > 0)
                .then(|| picture(width, height, thumbnail, shoot))
                .flatten(),
        }
    });
    sources.collect()
}

pub fn sources(thumbnail: u32) -> Result<Vec<Source>> {
    let mut found: Vec<HWND> = Vec::new();
    // SAFETY: the list outlives the call, which says that it failed when it
    // was stopped.
    unsafe {
        let _ = EnumWindows(Some(add_window), LPARAM((&raw mut found) as isize));
    }
    let mut all = screens(thumbnail);
    for handle in found {
        let Some(mut source) = window(describe(handle)) else {
            continue;
        };
        if thumbnail > 0 {
            // SAFETY: the context is live. A window that is gone paints
            // nothing.
            let paint = |memory, _| unsafe { PrintWindow(handle, memory, FULL_CONTENT) }.as_bool();
            source.thumbnail = picture(source.width, source.height, thumbnail, paint);
        }
        all.push(source);
    }
    Ok(all)
}
