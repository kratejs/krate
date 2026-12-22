//! What macOS knows about the machine.

use objc2::MainThreadMarker;
use objc2_app_kit::NSScreen;
use objc2_foundation::{NSNumber, NSRect, ns_string};

use crate::layout::Rect;
use crate::screen::{Display, primary_first};
use crate::{Error, Result};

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
