//! What macOS knows about the machine.

use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSScreen,
    NSWorkspace, NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
    NSWorkspaceDidWakeNotification, NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNumber, NSRect, NSString, NSUserDefaults, ns_string,
};
use objc2_web_kit::WKWebView;

use super::{AppDelegate, callback};
use crate::layout::Rect;
use crate::memstat::WebProcess;
use crate::power::{Awake, PowerEvent, Sample};
use crate::screen::{Display, primary_first};
use crate::theme::{Appearance, Source};
use crate::{Error, Event, Result};

/// `kCGAnyInputEventType`.
const ANY_INPUT: u32 = u32::MAX;
/// `kCGEventSourceStateCombinedSessionState`.
const SESSION: i32 = 0;
/// `kIOPMAssertionLevelOn`.
const ON: u32 = 255;

// A CFString is an NSString.
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> *const c_void;
    fn IOPSGetProvidingPowerSourceType(info: *const c_void) -> *const NSString;
    fn IOPMAssertionCreateWithName(
        kind: &NSString,
        level: u32,
        name: &NSString,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, kind: u32) -> f64;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: *const c_void);
}

fn on_battery() -> bool {
    // SAFETY: the second call returns a constant of the system or null; the
    // first one an object that is this function's own.
    unsafe {
        let info = IOPSCopyPowerSourcesInfo();
        if info.is_null() {
            return false;
        }
        let source = IOPSGetProvidingPowerSourceType(info).as_ref();
        let battery = source.is_some_and(|s| s.to_string() == "Battery Power");
        CFRelease(info);
        battery
    }
}

pub fn power(locked: bool) -> Sample {
    // SAFETY: asks for a number.
    let idle = unsafe { CGEventSourceSecondsSinceLastEventType(SESSION, ANY_INPUT) };
    Sample {
        on_battery: on_battery(),
        idle: Some(idle),
        locked,
    }
}

/// What the user chose for the system, whatever the app has.
pub fn appearance() -> Appearance {
    let style =
        NSUserDefaults::standardUserDefaults().stringForKey(ns_string!("AppleInterfaceStyle"));
    Appearance {
        dark: style.is_some_and(|s| s.to_string() == "Dark"),
        high_contrast: NSWorkspace::sharedWorkspace().accessibilityDisplayShouldIncreaseContrast(),
    }
}

pub fn set_theme(app: &NSApplication, source: Source) {
    // SAFETY: constants of AppKit.
    let name = unsafe {
        match source {
            // The app then follows the system.
            Source::System => None,
            Source::Light => Some(NSAppearanceNameAqua),
            Source::Dark => Some(NSAppearanceNameDarkAqua),
        }
    };
    app.setAppearance(name.and_then(NSAppearance::appearanceNamed).as_deref());
}

pub fn theme_changed() {
    callback((), |core| {
        let handle = core.handle.clone();
        // The setting itself follows the notification a moment later.
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            handle.post(|_| callback((), |core| core.emit(Event::ThemeChanged)));
        });
    });
}

struct Assertion(u32);

impl Drop for Assertion {
    fn drop(&mut self) {
        // SAFETY: the number is one the system gave.
        unsafe { IOPMAssertionRelease(self.0) };
    }
}

pub fn stay_awake(reason: &str, display: bool) -> Result<Awake> {
    let reason = NSString::from_str(reason);
    let assert = |kind| {
        let mut id = 0;
        // SAFETY: the strings live during the call.
        let answer = unsafe { IOPMAssertionCreateWithName(kind, ON, &reason, &raw mut id) };
        if answer == 0 {
            return Ok(Assertion(id));
        }
        Err(Error::failed(format!(
            "macOS did not promise to stay awake (0x{answer:x})"
        )))
    };
    let mut all = vec![assert(ns_string!("PreventUserIdleSystemSleep"))?];
    if display {
        all.push(assert(ns_string!("PreventUserIdleDisplaySleep"))?);
    }
    Ok(Awake(Box::new(all)))
}

pub fn power_event(event: PowerEvent) {
    callback((), |core| {
        match event {
            PowerEvent::Lock => core.native.locked.set(true),
            PowerEvent::Unlock => core.native.locked.set(false),
            _ => {}
        }
        core.emit(Event::Power(event));
    });
}

/// Lets the delegate, which lives as long as the app, hear of the machine.
pub fn watch(delegate: &AppDelegate) {
    let delegate: &AnyObject = delegate.as_ref();
    let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
    let everybody = NSDistributedNotificationCenter::defaultCenter();
    // SAFETY: the delegate has these methods, each of which takes a
    // notification.
    unsafe {
        for (name, method) in [
            (NSWorkspaceWillSleepNotification, sel!(krateSleep:)),
            (NSWorkspaceDidWakeNotification, sel!(krateWake:)),
            (
                NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
                sel!(krateTheme:),
            ),
        ] {
            workspace.addObserver_selector_name_object(delegate, method, Some(name), None);
        }
        for (name, method) in [
            (
                ns_string!("AppleInterfaceThemeChangedNotification"),
                sel!(krateTheme:),
            ),
            (ns_string!("com.apple.screenIsLocked"), sel!(krateLock:)),
            (ns_string!("com.apple.screenIsUnlocked"), sel!(krateUnlock:)),
        ] {
            everybody.addObserver_selector_name_object(delegate, method, Some(name), None);
        }
    }
}

fn read(screen: &NSScreen, number: usize, main_height: f64) -> Display {
    // AppKit counts from the bottom of the main screen.
    let rect = |r: NSRect| {
        let y = main_height - r.origin.y - r.size.height;
        let round = |n: f64| n.round() as i32;
        Rect::new(
            round(r.origin.x),
            round(y),
            round(r.size.width),
            round(r.size.height),
        )
    };
    let about = screen.deviceDescription();
    let id = about.objectForKey(ns_string!("NSScreenNumber"));
    let id = id.and_then(|n| n.downcast::<NSNumber>().ok());
    let name = screen.localizedName().to_string();
    Display {
        id: id.map_or_else(|| format!("m{number}"), |n| format!("d{}", n.as_u32())),
        name: if name.is_empty() {
            format!("Display {}", number + 1)
        } else {
            name
        },
        scale: screen.backingScaleFactor(),
        // The one with the menu bar.
        primary: number == 0,
        refresh_hz: screen.maximumFramesPerSecond() as f64,
        ..Display::placed(rect(screen.frame()), rect(screen.visibleFrame()))
    }
}

pub fn displays(mtm: MainThreadMarker) -> Result<Vec<Display>> {
    let screens = NSScreen::screens(mtm);
    let height = super::window::main_height(mtm);
    let all: Vec<Display> = screens
        .iter()
        .enumerate()
        .map(|(n, s)| read(&s, n, height))
        .collect();
    if all.is_empty() {
        return Err(Error::failed("macOS knows no screens"));
    }
    Ok(primary_first(all))
}

/// The number of a process that an object of WebKit tells under a private
/// name.
fn process_of(object: &AnyObject, name: Sel) -> Option<u32> {
    // SAFETY: the method, where there is one, takes nothing and returns a
    // pid_t.
    let pid: i32 = unsafe {
        let has: bool = msg_send![object, respondsToSelector: name];
        if !has {
            return None;
        }
        objc2::runtime::MessageReceiver::send_message(object, name, ())
    };
    u32::try_from(pid).ok().filter(|p| *p > 0)
}

pub fn web_processes<'a>(
    webviews: impl Iterator<Item = &'a WKWebView>,
) -> (Vec<(u32, WebProcess)>, Vec<String>) {
    let mut all = Vec::new();
    let mut unknown = false;
    for webview in webviews {
        // SAFETY: called on the main thread.
        let configuration = unsafe { webview.configuration() };
        // SAFETY: as above. Older systems have it at the pool.
        let owners: [Retained<AnyObject>; 2] = unsafe {
            [
                Retained::cast_unchecked(configuration.websiteDataStore()),
                Retained::cast_unchecked(configuration.processPool()),
            ]
        };
        let network = sel!(_networkProcessIdentifier);
        let found = [
            (
                process_of(webview, sel!(_webProcessIdentifier)),
                WebProcess::Web,
            ),
            (
                process_of(webview, sel!(_gpuProcessIdentifier)),
                WebProcess::Gpu,
            ),
            (
                owners.iter().find_map(|o| process_of(o, network)),
                WebProcess::Network,
            ),
        ];
        unknown |= found.iter().any(|(pid, _)| pid.is_none());
        for (pid, kind) in found {
            all.extend(pid.map(|p| (p, kind)));
        }
    }
    let note = "this macOS does not tell all processes of WebKit";
    (all, unknown.then(|| note.to_owned()).into_iter().collect())
}
