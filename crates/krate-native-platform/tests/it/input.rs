//! Keys and clicks for the scenarios, sent the way the system would send them
//! to the program in front, and a look at its windows for the log.

use krate_native_platform::AppHandle;

#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(windows)]
pub use windows_input::*;

/// How many constraints of the system hold the views of all windows.
#[cfg(not(target_os = "macos"))]
pub async fn constraints(_: &AppHandle) -> usize {
    0
}

/// Whether the system has said that a window fills the screen.
#[derive(Clone, Default)]
pub struct Entered(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Entered {
    /// Waits for it on macOS. The other systems do not animate the change.
    pub async fn within(&self, limit: std::time::Duration) -> bool {
        let done =
            || !cfg!(target_os = "macos") || self.0.load(std::sync::atomic::Ordering::SeqCst);
        let end = std::time::Instant::now() + limit;
        while !done() && std::time::Instant::now() < end {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        done()
    }
}

/// Waits until the submenu of an open menu is there too. Only macOS opens it
/// while the next keys are taken.
#[cfg(not(target_os = "macos"))]
pub async fn submenu_opens(_: &AppHandle) {}

/// Prints when the system says that full screen begins and ends.
#[cfg(not(target_os = "macos"))]
pub async fn tell_full_screen(_: &AppHandle) -> Entered {
    Entered::default()
}

/// Whether the system has file dialogs.
#[cfg(not(target_os = "macos"))]
pub async fn has_panels(_: &AppHandle) -> bool {
    true
}

/// Waits until the system has given this program an icon, which an alert needs.
#[cfg(not(target_os = "macos"))]
pub async fn first_icon() {}

/// Asks the system for an icon, which takes long the first time.
#[cfg(not(target_os = "macos"))]
pub fn ask_for_icon() -> f64 {
    0.0
}

/// The keys of the scenarios are named as in X11. A chord such as
/// `ctrl+shift+k` has its modifiers first.
#[cfg(not(target_os = "linux"))]
fn chord(name: &str) -> (Vec<&str>, &str) {
    let mut parts: Vec<&str> = name.split('+').collect();
    let key = parts.pop().expect("a key");
    (parts, key)
}

#[cfg(not(target_os = "linux"))]
const APPEAR: std::time::Duration = crate::PATIENCE;

#[cfg(target_os = "linux")]
mod linux {
    use std::path::Path;
    use std::time::Duration;

    use tokio::process::Command;
    use tokio::time::sleep;

    use super::AppHandle;

    async fn xdotool(args: &[&str]) -> bool {
        let run = Command::new("xdotool")
            .args(args)
            .kill_on_drop(true)
            .output();
        match tokio::time::timeout(crate::PATIENCE, run).await {
            Ok(Ok(out)) => out.status.success(),
            _ => false,
        }
    }

    pub async fn wait_for(_: &AppHandle, title: &str) {
        let args = ["search", "--sync", "--onlyvisible", "--name", title];
        let found = xdotool(&[&args[..], &["windowfocus", "--sync"]].concat()).await;
        assert!(found, "no window {title:?}");
        // The dialog is mapped before it takes keys.
        sleep(Duration::from_millis(400)).await;
    }

    pub async fn keys(_: &AppHandle, keys: &[&str]) {
        for key in keys {
            assert!(xdotool(&["key", "--clearmodifiers", key]).await, "{key}");
            sleep(Duration::from_millis(80)).await;
        }
    }

    /// Chooses a file in an open dialog. A slash starts typing a path.
    pub async fn choose(app: &AppHandle, file: &Path) {
        keys(app, &["slash", "ctrl+a"]).await;
        let file = file.to_string_lossy();
        assert!(xdotool(&["type", "--delay", "15", &file]).await);
        sleep(Duration::from_millis(300)).await;
        keys(app, &["Return"]).await;
    }

    pub async fn right_click(_: &AppHandle, title: &str, x: i32, y: i32) {
        // The window has no decoration of its own size here, so the click
        // goes to a place in the window.
        let (x, y) = (x.to_string(), y.to_string());
        let args = ["search", "--sync", "--onlyvisible", "--name", title];
        let click = ["mousemove", "--window", "%1", &x, &y, "click", "3"];
        assert!(xdotool(&[&args[..], &click].concat()).await, "no click");
    }

    /// Clicks at a place on the screen.
    pub async fn click_at(x: i32, y: i32, button: &str) {
        let (x, y) = (x.to_string(), y.to_string());
        let args = ["mousemove", &x, &y, "click", button];
        assert!(xdotool(&args).await, "no click");
        sleep(Duration::from_millis(300)).await;
    }

    /// Presses the left button at a place in a window, and keeps it down.
    pub async fn press(_: &AppHandle, title: &str, x: i32, y: i32) {
        let (x, y) = (x.to_string(), y.to_string());
        let args = ["search", "--sync", "--onlyvisible", "--name", title];
        let press = ["mousemove", "--window", "%1", &x, &y, "mousedown", "1"];
        assert!(xdotool(&[&args[..], &press].concat()).await, "no press");
    }

    /// Moves the pointer in small steps, as a hand does.
    pub async fn drag(_: &AppHandle, x: i32, y: i32) {
        for _ in 0..10 {
            let (x, y) = ((x / 10).to_string(), (y / 10).to_string());
            assert!(xdotool(&["mousemove_relative", "--", &x, &y]).await);
            sleep(Duration::from_millis(30)).await;
        }
    }

    pub async fn release(_: &AppHandle) {
        assert!(xdotool(&["mouseup", "1"]).await);
    }

    /// Waits until a menu is open and takes the keys.
    pub async fn menu_opens(_: &AppHandle) -> bool {
        let end = std::time::Instant::now() + crate::PATIENCE;
        while !menu_is_open().await {
            assert!(std::time::Instant::now() < end, "no menu opens");
            sleep(Duration::from_millis(30)).await;
        }
        true
    }

    /// A menu is a window with a class right on the screen. The window manager
    /// has put the others into frames of its own.
    async fn menu_is_open() -> bool {
        let args = ["search", "--maxdepth", "1", "--onlyvisible", "--class", "."];
        xdotool(&args).await
    }

    pub async fn describe(_: &AppHandle) -> String {
        let run = Command::new("xdotool")
            .args(["getactivewindow", "getwindowname"])
            .output();
        let name = run.await.map(|o| o.stdout).unwrap_or_default();
        format!("active window: {}", String::from_utf8_lossy(&name).trim())
    }
}

#[cfg(windows)]
mod windows_input {
    use std::path::Path;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use tokio::time::sleep;
    use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::BOOL;

    use super::{APPEAR, AppHandle, chord};

    static MAIN: AtomicU32 = AtomicU32::new(0);

    /// Remembers the thread of the windows.
    pub fn start() {
        // SAFETY: asks for a number.
        MAIN.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
    }

    fn text(read: impl FnOnce(&mut [u16]) -> i32) -> String {
        let mut buffer = [0u16; 512];
        let length = read(&mut buffer).max(0) as usize;
        String::from_utf16_lossy(&buffer[..length])
    }

    fn title(w: HWND) -> String {
        // SAFETY: the buffer has its length.
        text(|b| unsafe { GetWindowTextW(w, b) })
    }

    fn class(w: HWND) -> String {
        // SAFETY: the buffer has its length.
        text(|b| unsafe { GetClassNameW(w, b) })
    }

    fn windows() -> Vec<isize> {
        unsafe extern "system" fn add(w: HWND, all: LPARAM) -> BOOL {
            // SAFETY: the vector below, which outlives the call.
            unsafe { (*(all.0 as *mut Vec<isize>)).push(w.0 as isize) };
            BOOL(1)
        }
        let mut all: Vec<isize> = Vec::new();
        // SAFETY: as above.
        let _ = unsafe {
            EnumThreadWindows(
                MAIN.load(Ordering::SeqCst),
                Some(add),
                LPARAM(&raw mut all as isize),
            )
        };
        all
    }

    fn find(wanted: &str) -> Option<isize> {
        windows().into_iter().find(|w| {
            let w = HWND(*w as *mut _);
            // SAFETY: takes any handle.
            title(w) == wanted && unsafe { IsWindowVisible(w) }.as_bool()
        })
    }

    /// Windows lets a program come to the front only when it had the last
    /// input, and the console of the test stays there otherwise.
    fn step_forward(w: isize) -> bool {
        let w = HWND(w as *mut _);
        // SAFETY: all of these take any handle.
        unsafe {
            let front = GetForegroundWindow();
            if front == w {
                return true;
            }
            send(&[key(VK_MENU, false), key(VK_MENU, true)]);
            if !SetForegroundWindow(w).as_bool() {
                let _ = ShowWindowAsync(front, SW_SHOWMINNOACTIVE);
            }
            false
        }
    }

    async fn to_front(w: isize) -> bool {
        for _ in 0..100 {
            if step_forward(w) {
                return true;
            }
            sleep(Duration::from_millis(100)).await;
        }
        false
    }

    pub async fn wait_for(_: &AppHandle, title: &str) {
        let end = Instant::now() + APPEAR;
        loop {
            if let Some(w) = find(title) {
                let front = to_front(w).await;
                println!("  window {title:?} is there, in front: {front}");
                break;
            }
            assert!(Instant::now() < end, "no window {title:?}");
            sleep(Duration::from_millis(50)).await;
        }
        sleep(Duration::from_millis(400)).await;
    }

    fn code(name: &str) -> VIRTUAL_KEY {
        match name {
            "ctrl" => VK_CONTROL,
            "shift" => VK_SHIFT,
            "alt" => VK_MENU,
            "Return" => VK_RETURN,
            "Escape" => VK_ESCAPE,
            "Down" => VK_DOWN,
            "Up" => VK_UP,
            "Right" => VK_RIGHT,
            one if one.len() == 1 => VIRTUAL_KEY(one.to_ascii_uppercase().as_bytes()[0].into()),
            other => panic!("no key {other}"),
        }
    }

    fn send(input: &[INPUT]) {
        // SAFETY: the structures are complete.
        let sent = unsafe { SendInput(input, size_of::<INPUT>() as i32) };
        if sent as usize != input.len() {
            println!("  only {sent} of {} inputs were taken", input.len());
        }
    }

    fn key(key: VIRTUAL_KEY, up: bool) -> INPUT {
        let flags = if up {
            KEYEVENTF_KEYUP
        } else {
            KEYBD_EVENT_FLAGS(0)
        };
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    dwFlags: flags,
                    ..KEYBDINPUT::default()
                },
            },
        }
    }

    pub async fn keys(_: &AppHandle, keys: &[&str]) {
        for name in keys {
            let (held, last) = chord(name);
            let all: Vec<VIRTUAL_KEY> = held.into_iter().chain([last]).map(code).collect();
            let down = all.iter().map(|k| key(*k, false));
            let up = all.iter().rev().map(|k| key(*k, true));
            send(&down.chain(up).collect::<Vec<_>>());
            sleep(Duration::from_millis(120)).await;
        }
    }

    /// Chooses a file in an open dialog, whose field for the name has the
    /// keyboard.
    pub async fn choose(app: &AppHandle, file: &Path) {
        for unit in file.to_string_lossy().encode_utf16() {
            for up in [KEYBD_EVENT_FLAGS(0), KEYEVENTF_KEYUP] {
                send(&[INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wScan: unit,
                            dwFlags: KEYEVENTF_UNICODE | up,
                            ..KEYBDINPUT::default()
                        },
                    },
                }]);
            }
        }
        sleep(Duration::from_millis(500)).await;
        keys(app, &["Return"]).await;
    }

    pub async fn right_click(_: &AppHandle, title: &str, x: i32, y: i32) {
        point_at(title, x, y).await;
        for flags in [MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP] {
            send(&[mouse(flags, 0, 0)]);
            sleep(Duration::from_millis(50)).await;
        }
    }

    /// Puts the pointer on a place in a window, which must not be covered.
    async fn point_at(title: &str, x: i32, y: i32) {
        let w = find(title).expect("the window");
        if !to_front(w).await {
            println!("  window {title:?} does not come to the front");
        }
        move_to(HWND(w as *mut _), x, y);
        sleep(Duration::from_millis(100)).await;
    }

    fn move_to(w: HWND, x: i32, y: i32) {
        let mut p = POINT { x, y };
        // SAFETY: the point is changed in place.
        unsafe {
            let _ = ClientToScreen(w, &raw mut p);
            SetCursorPos(p.x, p.y).expect("the pointer moves");
        }
    }

    fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    dwFlags: flags,
                    ..MOUSEINPUT::default()
                },
            },
        }
    }

    /// Presses the left button at a place in a window, and keeps it down.
    pub async fn press(_: &AppHandle, title: &str, x: i32, y: i32) {
        point_at(title, x, y).await;
        send(&[mouse(MOUSEEVENTF_LEFTDOWN, 0, 0)]);
    }

    /// Moves the pointer in small steps, as a hand does.
    pub async fn drag(_: &AppHandle, x: i32, y: i32) {
        let mut p = POINT::default();
        // SAFETY: the point is written.
        unsafe { GetCursorPos(&raw mut p) }.expect("the pointer");
        for n in 1..=10 {
            // SAFETY: takes any place.
            let _ = unsafe { SetCursorPos(p.x + x * n / 10, p.y + y * n / 10) };
            sleep(Duration::from_millis(30)).await;
        }
    }

    pub async fn release(_: &AppHandle) {
        send(&[mouse(MOUSEEVENTF_LEFTUP, 0, 0)]);
    }

    fn state() -> GUITHREADINFO {
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..GUITHREADINFO::default()
        };
        // SAFETY: the structure has its size.
        let _ = unsafe { GetGUIThreadInfo(MAIN.load(Ordering::SeqCst), &raw mut info) };
        info
    }

    /// Waits until a menu is open and takes the keys. The menu of WebView2 is
    /// in another process, so nobody insists on it.
    pub async fn menu_opens(_: &AppHandle) -> bool {
        let end = Instant::now() + Duration::from_secs(3);
        while !state().flags.contains(GUI_INMENUMODE) && Instant::now() < end {
            sleep(Duration::from_millis(30)).await;
        }
        sleep(Duration::from_millis(400)).await;
        true
    }

    pub async fn describe(_: &AppHandle) -> String {
        let mut out = String::new();
        // SAFETY: the questions take any handle, and the structures have
        // their size.
        unsafe {
            for w in windows() {
                let w = HWND(w as *mut _);
                let mut r = RECT::default();
                let _ = GetWindowRect(w, &raw mut r);
                out.push_str(&format!(
                    "window {:?} class {} visible {} enabled {} at {},{} to {},{}\n",
                    title(w),
                    class(w),
                    IsWindowVisible(w).as_bool(),
                    IsWindowEnabled(w).as_bool(),
                    r.left,
                    r.top,
                    r.right,
                    r.bottom
                ));
            }
            let info = state();
            let front = GetForegroundWindow();
            out.push_str(&format!(
                "in front: {:?} class {}; keyboard: class {}; menu open: {}",
                title(front),
                class(front),
                class(info.hwndFocus),
                info.flags.contains(GUI_INMENUMODE)
            ));
        }
        out
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{MainThreadMarker, MainThreadOnly, msg_send};
    use objc2_app_kit::{NSApplication, NSView, NSWindow, NSWorkspace};
    use objc2_core_foundation::CGPoint;
    use objc2_core_graphics::{
        CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton,
        CGPreflightPostEventAccess,
    };
    use objc2_foundation::{
        NSArray, NSNotification, NSNotificationCenter, NSNumber, NSPoint, NSString, ns_string,
    };
    use tokio::time::sleep;

    use super::{APPEAR, AppHandle, chord};

    fn app() -> Retained<NSApplication> {
        let mtm = MainThreadMarker::new().expect("the main thread");
        NSApplication::sharedApplication(mtm)
    }

    fn find(title: &str) -> Option<Retained<NSWindow>> {
        let windows = app().windows();
        let mut found = windows.iter().filter(|w| w.isVisible());
        found.find(|w| w.title().to_string() == title)
    }

    pub async fn wait_for(handle: &AppHandle, title: &str) {
        let end = Instant::now() + APPEAR;
        loop {
            let wanted = title.to_owned();
            // An open panel belongs to another process and may show no
            // title, so a dialog is enough.
            let there = handle.call(move |_| {
                let modal = app().modalWindow().is_some();
                find(&wanted).is_some() || (modal && wanted.starts_with("krate-"))
            });
            if there.await.expect("running") {
                break;
            }
            assert!(Instant::now() < end, "no window {title:?}");
            sleep(Duration::from_millis(50)).await;
        }
        println!("  window {title:?} is there");
        sleep(Duration::from_millis(600)).await;
    }

    /// The numbers of the keys of an American keyboard.
    fn code(name: &str) -> u16 {
        match name {
            "Return" => 36,
            "Escape" => 53,
            "Down" => 125,
            "Up" => 126,
            "Right" => 124,
            "k" => 40,
            "w" => 13,
            "q" => 12,
            "l" => 37,
            "=" => 24,
            "-" => 27,
            "0" => 29,
            other => panic!("no key {other}"),
        }
    }

    // Not in the functions that wait: an event must stay on its thread.
    fn post_key(code: u16, down: bool, flags: CGEventFlags) {
        let event = CGEvent::new_keyboard_event(None, code, down);
        CGEvent::set_flags(event.as_deref(), flags);
        CGEvent::post(CGEventTapLocation::HIDEventTap, event.as_deref());
    }

    fn post_mouse(kind: CGEventType, button: CGMouseButton, x: f64, y: f64) {
        let p = CGPoint::new(x, y);
        let event = CGEvent::new_mouse_event(None, kind, p, button);
        CGEvent::post(CGEventTapLocation::HIDEventTap, event.as_deref());
    }

    pub async fn keys(_: &AppHandle, keys: &[&str]) {
        for name in keys {
            let (held, last) = chord(name);
            let mut flags = CGEventFlags::empty();
            for m in held {
                flags |= match m {
                    "cmd" => CGEventFlags::MaskCommand,
                    "ctrl" => CGEventFlags::MaskControl,
                    "shift" => CGEventFlags::MaskShift,
                    _ => CGEventFlags::MaskAlternate,
                };
            }
            for down in [true, false] {
                post_key(code(last), down, flags);
                sleep(Duration::from_millis(30)).await;
            }
            sleep(Duration::from_millis(120)).await;
        }
    }

    /// Presses a button of the panel that is open. Keys do not reach it: it
    /// belongs to another process.
    pub async fn panel(handle: &AppHandle, ok: bool) {
        let done = handle.call(move |_| {
            let Some(panel) = app().modalWindow() else {
                return false;
            };
            let nobody: Option<&NSWindow> = None;
            // SAFETY: both are actions of NSSavePanel.
            unsafe {
                if ok {
                    let () = msg_send![&*panel, ok: nobody];
                } else {
                    let () = msg_send![&*panel, cancel: nobody];
                }
            }
            true
        });
        assert!(done.await.expect("running"), "no panel is open");
    }

    pub async fn choose(_: &AppHandle, _: &Path) {
        unreachable!("an open panel takes no keys of this process")
    }

    /// A place in a window, on the screen.
    async fn on_screen(handle: &AppHandle, title: &str, x: i32, y: i32) -> (f64, f64) {
        let title = title.to_owned();
        let at = handle.call(move |_| {
            let window = find(&title)?;
            let content = window.contentView()?;
            let p = NSPoint::new(x.into(), y.into());
            let p = window.convertPointToScreen(content.convertPoint_toView(p, None));
            // The system counts from the top of the main screen.
            let screens = objc2_app_kit::NSScreen::screens(window.mtm());
            let height = screens.firstObject()?.frame().size.height;
            Some((p.x, height - p.y))
        });
        at.await.expect("running").expect("the window")
    }

    pub async fn right_click(handle: &AppHandle, title: &str, x: i32, y: i32) {
        let (x, y) = on_screen(handle, title, x, y).await;
        for kind in [
            CGEventType::MouseMoved,
            CGEventType::RightMouseDown,
            CGEventType::RightMouseUp,
        ] {
            post_mouse(kind, CGMouseButton::Right, x, y);
            sleep(Duration::from_millis(80)).await;
        }
    }

    /// Where the pointer is while the left button is down.
    static HELD: std::sync::Mutex<(f64, f64)> = std::sync::Mutex::new((0.0, 0.0));

    /// Presses the left button at a place in a window, and keeps it down.
    pub async fn press(handle: &AppHandle, title: &str, x: i32, y: i32) {
        let (x, y) = on_screen(handle, title, x, y).await;
        *HELD.lock().expect("alive") = (x, y);
        for kind in [CGEventType::MouseMoved, CGEventType::LeftMouseDown] {
            post_mouse(kind, CGMouseButton::Left, x, y);
            sleep(Duration::from_millis(80)).await;
        }
    }

    /// Moves the pointer in small steps, as a hand does.
    pub async fn drag(_: &AppHandle, x: i32, y: i32) {
        for _ in 0..10 {
            let (x, y) = {
                let mut held = HELD.lock().expect("alive");
                held.0 += f64::from(x) / 10.0;
                held.1 += f64::from(y) / 10.0;
                *held
            };
            post_mouse(CGEventType::LeftMouseDragged, CGMouseButton::Left, x, y);
            sleep(Duration::from_millis(30)).await;
        }
    }

    pub async fn release(_: &AppHandle) {
        let (x, y) = *HELD.lock().expect("alive");
        post_mouse(CGEventType::LeftMouseUp, CGMouseButton::Left, x, y);
    }

    /// Waits until a menu is open and takes the keys. Says whether there is one:
    /// macOS closes it when the window loses the keyboard for a moment.
    pub async fn menu_opens(_: &AppHandle) -> bool {
        menus_open(1).await
    }

    /// Waits until the submenu of an open menu is there too.
    pub async fn submenu_opens(_: &AppHandle) {
        menus_open(2).await;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGWindowListCopyWindowInfo(options: u32, relative: u32) -> *mut NSArray<AnyObject>;
    }

    /// How many menus of this program are on the screen. Each is a window of
    /// its own, in the layer of the menus.
    fn open_menus() -> usize {
        const ON_SCREEN: u32 = 1;
        const MENU_LAYER: i64 = 101;
        // SAFETY: gives a new array of dictionaries, or nothing.
        let rows = unsafe { Retained::from_raw(CGWindowListCopyWindowInfo(ON_SCREEN, 0)) };
        let number = |row: &AnyObject, key: &NSString| -> Option<i64> {
            // SAFETY: a dictionary whose keys are strings.
            let value: Option<Retained<AnyObject>> = unsafe { msg_send![row, objectForKey: key] };
            Some(value?.downcast_ref::<NSNumber>()?.as_i64())
        };
        let own = i64::from(std::process::id());
        let menu = |row: &Retained<AnyObject>| {
            number(row, ns_string!("kCGWindowOwnerPID")) == Some(own)
                && number(row, ns_string!("kCGWindowLayer")) == Some(MENU_LAYER)
        };
        rows.iter()
            .flat_map(|rows| rows.iter())
            .filter(menu)
            .count()
    }

    /// Nothing tells when a menu has opened, so its window is looked for. The
    /// limit is no error: the keys that come next find out.
    async fn menus_open(wanted: usize) -> bool {
        let end = Instant::now() + Duration::from_secs(30);
        while open_menus() < wanted {
            if Instant::now() > end {
                println!("  {} menus are open, not {wanted}", open_menus());
                return false;
            }
            sleep(Duration::from_millis(50)).await;
        }
        // It is on the screen a moment before it takes keys.
        sleep(Duration::from_millis(500)).await;
        open_menus() >= wanted
    }

    /// How many constraints hold the views of all windows.
    pub async fn constraints(handle: &AppHandle) -> usize {
        fn below(view: &NSView) -> usize {
            let own = view.constraints().len();
            own + view.subviews().iter().map(|v| below(&v)).sum::<usize>()
        }
        let count = handle.call(|_| {
            let windows = app().windows();
            let views = windows.iter().filter_map(|w| w.contentView());
            views.map(|v| below(&v)).sum()
        });
        count.await.expect("running")
    }

    /// Tells once what the main thread does when it does not answer.
    pub async fn watch(handle: AppHandle) {
        loop {
            let answer = handle.call(|_| ());
            match tokio::time::timeout(Duration::from_secs(8), answer).await {
                Ok(Ok(())) => sleep(Duration::from_secs(1)).await,
                Ok(Err(_)) => return,
                Err(_) => break,
            }
        }
        let id = std::process::id().to_string();
        let sample = tokio::process::Command::new("/usr/bin/sample")
            .args([&id, "2", "-mayDie"])
            .output();
        let text = sample.await.map(|o| o.stdout).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        println!("--- the main thread is busy");
        // Only the first branch, whose end says what it waits for.
        let frames = text.lines().skip_while(|l| !l.starts_with("Call graph"));
        let frames = frames.skip(2).map(|l| {
            let plain = l.trim_start_matches([' ', '+', '!', ':', '|']);
            (l.len() - plain.len(), plain)
        });
        let mut depth = 0;
        let mut branch = Vec::new();
        for (at, frame) in frames {
            if at <= depth || frame.is_empty() {
                break;
            }
            depth = at;
            branch.push(frame.chars().take(130).collect::<String>());
        }
        for frame in branch.iter().skip(branch.len().saturating_sub(45)) {
            println!("  {frame}");
        }
    }

    pub async fn has_panels(handle: &AppHandle) -> bool {
        let asked = handle.call(|_| {
            // SAFETY: the method takes nothing and gives a panel or null.
            let panel: *mut objc2::runtime::AnyObject =
                unsafe { objc2::msg_send![objc2::class!(NSOpenPanel), openPanel] };
            !panel.is_null()
        });
        asked.await.expect("running")
    }

    pub fn ask_for_icon() -> f64 {
        let icon = NSWorkspace::sharedWorkspace().iconForFile(ns_string!("/Applications"));
        icon.size().width
    }

    pub async fn first_icon() {
        let begun = Instant::now();
        let asked = tokio::task::spawn_blocking(ask_for_icon);
        let width = asked.await.expect("an icon");
        println!(
            "  an icon of {width} after {} ms",
            begun.elapsed().as_millis()
        );
    }

    pub async fn tell_full_screen(handle: &AppHandle) -> super::Entered {
        let begun = Instant::now();
        let entered = super::Entered::default();
        let seen = entered.clone();
        let watched = handle.call(move |_| {
            let names = [
                ns_string!("NSWindowWillEnterFullScreenNotification"),
                ns_string!("NSWindowDidEnterFullScreenNotification"),
                ns_string!("NSWindowWillExitFullScreenNotification"),
                ns_string!("NSWindowDidExitFullScreenNotification"),
            ];
            for name in names {
                let seen = seen.clone();
                let told = block2::RcBlock::new(move |n: std::ptr::NonNull<NSNotification>| {
                    // SAFETY: the center gives a live notification.
                    let name = unsafe { n.as_ref() }.name();
                    println!("  {name} after {} ms", begun.elapsed().as_millis());
                    if name.to_string().contains("DidEnter") {
                        seen.0.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                });
                let center = NSNotificationCenter::defaultCenter();
                // SAFETY: the block has the type of the method, and only the
                // main thread changes windows.
                let kept = unsafe {
                    center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &told)
                };
                // It listens as long as the program runs.
                std::mem::forget(kept);
            }
        });
        watched.await.expect("running");
        entered
    }

    pub async fn describe(handle: &AppHandle) -> String {
        let seen = handle.call(|_| {
            let app = app();
            let mut out = format!(
                "active {}, may post events {}, dialog {}\n",
                app.isActive(),
                CGPreflightPostEventAccess(),
                app.modalWindow().is_some()
            );
            for w in app.windows() {
                let f = w.frame();
                out.push_str(&format!(
                    "window {:?} visible {} keyboard {} at {},{} size {}x{}\n",
                    w.title().to_string(),
                    w.isVisible(),
                    w.isKeyWindow(),
                    f.origin.x,
                    f.origin.y,
                    f.size.width,
                    f.size.height
                ));
            }
            out
        });
        seen.await.unwrap_or_else(|e| e.to_string())
    }
}
