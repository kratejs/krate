//! The monitors GDK knows, on X11 and Wayland.

use std::ffi::{c_int, c_void};

use super::ffi::{NULL, Ptr, text};
use super::{api, callback, connect};
use crate::layout::Rect;
use crate::screen::{Display, primary_first};
use crate::{Error, Event, Result};

/// `GdkRectangle`.
#[repr(C)]
#[derive(Default)]
struct Area {
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
}

fn area(monitor: Ptr, ask: unsafe extern "C" fn(Ptr, Ptr)) -> Rect {
    let mut a = Area::default();
    // SAFETY: the monitor is alive, and the rectangle is written.
    unsafe { ask(monitor, (&raw mut a).cast()) };
    Rect::new(a.x, a.y, a.width, a.height)
}

fn read(monitor: Ptr, number: c_int) -> Display {
    let gdk = &api().gdk;
    let bounds = area(monitor, gdk.gdk_monitor_get_geometry);
    let work = area(monitor, gdk.gdk_monitor_get_workarea);
    // SAFETY: the monitor is alive; the strings are copied.
    let (maker, model, scale, primary, rate) = unsafe {
        (
            text((gdk.gdk_monitor_get_manufacturer)(monitor)),
            text((gdk.gdk_monitor_get_model)(monitor)),
            (gdk.gdk_monitor_get_scale_factor)(monitor),
            (gdk.gdk_monitor_is_primary)(monitor) != 0,
            (gdk.gdk_monitor_get_refresh_rate)(monitor),
        )
    };
    let name = format!("{maker} {model}");
    Display {
        id: format!("m{number}"),
        name: match name.trim() {
            "" => format!("Display {}", number + 1),
            name => name.to_owned(),
        },
        scale: f64::from(scale.max(1)),
        primary,
        // GDK counts in thousandths.
        refresh_hz: f64::from(rate) / 1000.0,
        ..Display::placed(bounds, work)
    }
}

pub fn displays() -> Result<Vec<Display>> {
    let gdk = &api().gdk;
    let mut all = Vec::new();
    // SAFETY: GTK is initialized, so there is a display; it keeps the
    // monitors.
    unsafe {
        let display = (gdk.gdk_display_get_default)();
        for n in 0..(gdk.gdk_display_get_n_monitors)(display) {
            let monitor = (gdk.gdk_display_get_monitor)(display, n);
            if !monitor.is_null() {
                all.push(read(monitor, n));
            }
        }
    }
    if all.is_empty() {
        return Err(Error::failed("GDK knows no monitors"));
    }
    Ok(primary_first(all))
}

unsafe extern "C" fn on_change(_: Ptr, _: Ptr) {
    callback((), |gtk| gtk.emit(Event::DisplaysChanged));
}

/// Tells of monitors that come, go or change.
pub fn watch() {
    // SAFETY: GTK is initialized; the screen lives as long as its display.
    let screen = unsafe {
        let display = (api().gdk.gdk_display_get_default)();
        (api().gdk.gdk_display_get_default_screen)(display)
    };
    // GDK emits it for all of them, also on Wayland.
    if screen != NULL {
        connect(screen, "monitors-changed", on_change as *const c_void, 0);
    }
}
