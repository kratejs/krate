//! What pages ask WebKit for, the switches of macOS and what can be captured.
//!
//! AVFoundation and CoreLocation are only loaded when an app asks about them.

use std::ffi::{CStr, c_void};
use std::time::Duration;

use block2::{DynBlock, RcBlock};
use bytes::Bytes;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{Encoding, RefEncode, msg_send, sel};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
use objc2_foundation::{NSArray, NSBundle, NSDictionary, NSNumber, NSObject, NSRect, NSString};
use objc2_foundation::{NSObjectProtocol, NSPoint, NSSize};
use objc2_web_kit::WKSecurityOrigin;

use super::Mac;
use crate::image::Image;
use crate::main_only::MainOnly;
use crate::permission::mac::{Row, of_capture, of_location, of_screen, origin, window};
use crate::permission::{Consent, Kind, Source, SourceKind, decide};
use crate::toolkit::Core;
use crate::{AppHandle, Error, Result, ViewRef};

/// How long the user may think about it.
const PATIENCE: Duration = Duration::from_secs(120);

/// Asks the app, and WebKit gets one of the two numbers.
pub fn asked(
    core: &Core<Mac>,
    view: ViewRef,
    from: &WKSecurityOrigin,
    kinds: Vec<Kind>,
    [yes, no]: [isize; 2],
    decision: &DynBlock<dyn Fn(isize)>,
) {
    // SAFETY: called on the main thread with a live origin.
    let origin = unsafe {
        let (protocol, host) = (from.protocol(), from.host());
        origin(&protocol.to_string(), &host.to_string(), from.port())
    };
    let handle = core.handle.clone();
    let held = MainOnly::new(decision.copy(), handle.clone());
    decide(&core.options, view, origin, kinds, move |allow| {
        handle.post(move |_| {
            if let Some(decision) = held.take() {
                decision.call((if allow { yes } else { no },));
            }
        });
    });
}

fn class(framework: &str, name: &CStr) -> Result<&'static AnyClass> {
    let path = format!("/System/Library/Frameworks/{framework}.framework");
    // SAFETY: a framework of the system, whose initializers ask nothing of
    // us.
    unsafe {
        if let Some(bundle) = NSBundle::bundleWithPath(&NSString::from_str(&path)) {
            let _: bool = msg_send![&*bundle, load];
        }
    }
    AnyClass::get(name).ok_or_else(|| Error::Unsupported(format!("{framework} on this macOS")))
}

fn devices() -> Result<&'static AnyClass> {
    class("AVFoundation", c"AVCaptureDevice")
}

/// `AVMediaTypeVideo` or `AVMediaTypeAudio`.
fn media_type(kind: Kind) -> Retained<NSString> {
    NSString::from_str(if kind == Kind::Microphone {
        "soun"
    } else {
        "vide"
    })
}

fn location_manager() -> Result<Retained<NSObject>> {
    let class = class("CoreLocation", c"CLLocationManager")?;
    // SAFETY: the initializer of NSObject.
    Ok(unsafe { msg_send![class, new] })
}

fn look(kind: Kind) -> Result<Consent> {
    // SAFETY: the methods have these types; that of the manager came with
    // macOS 11.
    Ok(unsafe {
        match kind {
            Kind::Screen => of_screen(CGPreflightScreenCaptureAccess()),
            Kind::Location => {
                let status: i32 = msg_send![&*location_manager()?, authorizationStatus];
                of_location(status)
            }
            _ => {
                let of = media_type(kind);
                let status: isize = msg_send![devices()?, authorizationStatusForMediaType: &*of];
                of_capture(status)
            }
        }
    })
}

pub async fn consent(kind: Kind) -> Result<Consent> {
    autoreleasepool(|_| look(kind))
}

thread_local! {
    /// The system asks for as long as the manager lives.
    static ASKING: std::cell::RefCell<Option<Retained<NSObject>>> = const { std::cell::RefCell::new(None) };
}

pub async fn ask_consent(app: &AppHandle, kind: Kind) -> Result<Consent> {
    match kind {
        // The user answers in the settings, and the app has to start again.
        // SAFETY: may be called on any thread.
        Kind::Screen => drop(unsafe { CGRequestScreenCaptureAccess() }),
        Kind::Location => {
            app.call(|_| {
                let manager = location_manager()?;
                // SAFETY: it takes nothing and is there since macOS 10.15.
                let () = unsafe { msg_send![&*manager, requestWhenInUseAuthorization] };
                ASKING.set(Some(manager));
                Ok::<_, Error>(())
            })
            .await??;
            let answered = async {
                while look(kind) == Ok(Consent::NotDetermined) {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            };
            let _ = tokio::time::timeout(PATIENCE, answered).await;
        }
        _ => {
            let answered = {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let tx = std::sync::Mutex::new(Some(tx));
                let done = RcBlock::new(move |_: Bool| {
                    let tx = tx.lock().ok().and_then(|mut tx| tx.take());
                    let _ = tx.map(|tx| tx.send(()));
                });
                let of = media_type(kind);
                // SAFETY: the types of the method, which copies the block.
                let () = unsafe {
                    msg_send![
                        devices()?,
                        requestAccessForMediaType: &*of,
                        completionHandler: &*done
                    ]
                };
                rx
            };
            let _ = tokio::time::timeout(PATIENCE, answered).await;
        }
    }
    consent(kind).await
}

/// `CGImage`, only ever behind a pointer.
#[repr(C)]
struct CGImage([u8; 0]);

// SAFETY: the name Objective-C has for the type.
unsafe impl RefEncode for CGImage {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

type Picture = *mut CGImage;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayPixelsWide(display: u32) -> usize;
    fn CGDisplayPixelsHigh(display: u32) -> usize;
    fn CGWindowListCopyWindowInfo(options: u32, relative: u32) -> *mut NSArray<AnyObject>;
    fn CGImageRelease(picture: Picture);
}

unsafe extern "C" {
    fn dlsym(library: *mut c_void, name: *const std::ffi::c_char) -> *mut c_void;
}

type OfDisplay = unsafe extern "C" fn(u32) -> Picture;
type OfWindow = unsafe extern "C" fn(NSRect, u32, u32, u32) -> Picture;

/// A function that newer SDKs no longer name.
fn old(name: &CStr) -> Option<*mut c_void> {
    /// `RTLD_DEFAULT`: everything the process has loaded.
    const ANYWHERE: *mut c_void = -2isize as *mut c_void;
    // SAFETY: the name is a C string.
    let found = unsafe { dlsym(ANYWHERE, name.as_ptr()) };
    (!found.is_null()).then_some(found)
}

/// Takes a picture over and makes a PNG of it.
fn png(picture: Picture, width: u32) -> Option<Bytes> {
    if picture.is_null() {
        return None;
    }
    // SAFETY: the picture is ours, and the bitmap holds on to it.
    let rep: Option<Retained<NSBitmapImageRep>> = unsafe {
        let class = <NSBitmapImageRep as objc2::ClassType>::class();
        let new: objc2::rc::Allocated<NSBitmapImageRep> = msg_send![class, alloc];
        let rep = msg_send![new, initWithCGImage: picture];
        CGImageRelease(picture);
        rep
    };
    // SAFETY: no properties are given.
    let data = unsafe {
        rep?.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    let image = Image::decode(&data.to_vec(), u32::MAX).ok()?;
    image.shrink(width).encode().ok().map(Bytes::from)
}

fn screens(thumbnail: u32) -> Vec<Source> {
    let mut displays = [0u32; 16];
    let mut count = 0;
    // SAFETY: there is room for as many as it is told.
    let failed = unsafe { CGGetActiveDisplayList(16, displays.as_mut_ptr(), &raw mut count) };
    if failed != 0 {
        return Vec::new();
    }
    // SAFETY: the type of the function.
    let shoot = old(c"CGDisplayCreateImage")
        .filter(|_| thumbnail > 0)
        .map(|f| unsafe { std::mem::transmute::<*mut c_void, OfDisplay>(f) });
    let size = |n: usize| i32::try_from(n).unwrap_or(i32::MAX);
    let known = displays.iter().take(count as usize).enumerate();
    known
        .map(|(n, &id)| Source {
            id: format!("screen:{id}"),
            kind: SourceKind::Screen,
            name: format!("Display {}", n + 1),
            app: String::new(),
            // SAFETY: a display that is gone has no size.
            width: size(unsafe { CGDisplayPixelsWide(id) }),
            // SAFETY: as above.
            height: size(unsafe { CGDisplayPixelsHigh(id) }),
            // SAFETY: as above.
            thumbnail: shoot.and_then(|f| png(unsafe { f(id) }, thumbnail)),
        })
        .collect()
}

fn entry(row: &NSObject, key: &str) -> Option<Retained<AnyObject>> {
    if !row.respondsToSelector(sel!(objectForKey:)) {
        return None;
    }
    // SAFETY: a dictionary, whose keys are strings.
    unsafe { msg_send![row, objectForKey: &*NSString::from_str(key)] }
}

fn number(row: &NSObject, key: &str) -> f64 {
    let n = entry(row, key).and_then(|v| v.downcast::<NSNumber>().ok());
    n.map_or(0.0, |n| n.doubleValue())
}

fn words(row: &NSObject, key: &str) -> String {
    let s = entry(row, key).and_then(|v| v.downcast::<NSString>().ok());
    s.map(|s| s.to_string()).unwrap_or_default()
}

/// Names and pictures of other programs' windows need the switch for
/// recording the screen.
fn windows(thumbnail: u32) -> Vec<Source> {
    // On the screen, without the desktop.
    const LISTED: u32 = 1 | 16;
    const ONE_WINDOW: u32 = 8;
    const WITHOUT_SHADOW: u32 = 1;
    // SAFETY: the list is ours; its rows are dictionaries.
    let rows = unsafe { Retained::from_raw(CGWindowListCopyWindowInfo(LISTED, 0)) };
    // SAFETY: the type of the function.
    let shoot = old(c"CGWindowListCreateImage")
        .filter(|_| thumbnail > 0)
        .map(|f| unsafe { std::mem::transmute::<*mut c_void, OfWindow>(f) });
    // CGRectNull: the bounds of the window itself.
    let own = NSRect::new(NSPoint::new(f64::INFINITY, f64::INFINITY), NSSize::ZERO);
    let mut out = Vec::new();
    for row in rows.iter().flat_map(|r| r.iter()) {
        let Ok(row) = row.downcast::<NSObject>() else {
            continue;
        };
        let bounds = entry(&row, "kCGWindowBounds").and_then(|b| b.downcast::<NSObject>().ok());
        let side = |key| bounds.as_ref().map_or(0.0, |b| number(b, key));
        let id = number(&row, "kCGWindowNumber") as u32;
        let found = window(Row {
            number: id,
            layer: number(&row, "kCGWindowLayer") as i64,
            name: words(&row, "kCGWindowName"),
            owner: words(&row, "kCGWindowOwnerName"),
            width: side("Width"),
            height: side("Height"),
        });
        out.extend(found.map(|source| {
            Source {
                // SAFETY: a window that is gone has no picture.
                thumbnail: shoot.and_then(|f| {
                    png(unsafe { f(own, ONE_WINDOW, id, WITHOUT_SHADOW) }, thumbnail)
                }),
                ..source
            }
        }));
    }
    out
}

pub fn sources(thumbnail: u32) -> Result<Vec<Source>> {
    Ok(autoreleasepool(|_| {
        let mut all = screens(thumbnail);
        all.extend(windows(thumbnail));
        all
    }))
}
