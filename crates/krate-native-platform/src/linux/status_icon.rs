//! The tray of older desktops, through `GtkStatusIcon`. GTK deprecates it and
//! still has it. It exists on X11 only.

use std::ffi::{c_int, c_uint, c_void};

use super::ffi::{NULL, Ptr, StatusIcons, X11, cstr};
use super::{Gtk, Owned, api, callback, clipboard, connect, menus};
use crate::tray::{TrayEvent, TrayEventKind, TrayIcon};
use crate::{Error, Event, Result};

/// `GdkEventButton.button`.
const BUTTON: usize = 52;
const MIDDLE: u32 = 2;

struct Library {
    icons: StatusIcons,
    x11: X11,
}

fn library() -> Option<&'static Library> {
    static LOADED: std::sync::OnceLock<Option<Library>> = std::sync::OnceLock::new();
    let load = || {
        Some(Library {
            icons: StatusIcons::load().ok()?,
            x11: X11::load().ok()?,
        })
    };
    LOADED.get_or_init(load).as_ref()
}

/// Whether GTK talks to an X server.
fn on_x11() -> bool {
    let set = |name| std::env::var(name).is_ok_and(|v| !v.is_empty());
    match std::env::var("GDK_BACKEND") {
        Ok(b) if b.starts_with("wayland") => false,
        Ok(b) if b.starts_with("x11") => set("DISPLAY"),
        _ => !set("WAYLAND_DISPLAY") && set("DISPLAY"),
    }
}

/// Whether a tray runs on the screen: it owns a selection.
pub fn has_tray() -> bool {
    let Some(x) = library().map(|l| &l.x11).filter(|_| on_x11()) else {
        return false;
    };
    // SAFETY: the connection is opened and closed here.
    unsafe {
        let display = (x.XOpenDisplay)(std::ptr::null());
        if display.is_null() {
            return false;
        }
        let name = format!("_NET_SYSTEM_TRAY_S{}", (x.XDefaultScreen)(display));
        let atom = (x.XInternAtom)(display, cstr(&name).as_ptr(), 1);
        let owned = atom != 0 && (x.XGetSelectionOwner)(display, atom) != 0;
        (x.XCloseDisplay)(display);
        owned
    }
}

/// The icon and its menu.
pub struct StatusIcon {
    icon: Owned,
    /// Held by a reference of its own, which a menu without a widget needs.
    menu: Option<Owned>,
}

impl StatusIcon {
    fn drop_menu(&mut self) {
        if let Some(menu) = self.menu.take() {
            // SAFETY: held by the reference.
            unsafe { (api().gtk.gtk_widget_destroy)(menu.0) };
        }
    }
}

fn told(kind: TrayEventKind) {
    callback((), |gtk| gtk.emit(Event::Tray(kind.into())));
}

unsafe extern "C" fn on_activate(_: Ptr, _: Ptr) {
    told(TrayEventKind::Click);
}

unsafe extern "C" fn on_button(_: Ptr, event: Ptr, _: Ptr) -> c_int {
    // SAFETY: the event of a button is a GdkEventButton.
    let button = unsafe { event.cast::<u8>().add(BUTTON).cast::<u32>().read() };
    if button == MIDDLE {
        told(TrayEventKind::MiddleClick);
    }
    0
}

unsafe extern "C" fn on_popup(icon: Ptr, button: c_uint, time: c_uint, _: Ptr) {
    told(TrayEventKind::RightClick);
    let Some(l) = library() else { return };
    callback((), |gtk| {
        let menu = gtk
            .status_icon
            .borrow()
            .as_ref()
            .and_then(|s| Some(s.menu.as_ref()?.0));
        if let Some(menu) = menu {
            // SAFETY: both are alive; GTK calls the function that finds the
            // place with the icon.
            unsafe {
                let place = l.icons.gtk_status_icon_position_menu as *const c_void;
                (l.icons.gtk_menu_popup)(menu, NULL, NULL, place, icon, button, time);
            }
        }
    });
}

impl Gtk {
    pub fn show_status_icon(&self, icon: Option<TrayIcon>) -> Result<()> {
        let Some(icon) = icon else {
            if let Some(mut old) = self.status_icon.take() {
                old.drop_menu();
                if let Some(l) = library() {
                    // SAFETY: held by the reference.
                    unsafe { (l.icons.gtk_status_icon_set_visible)(old.icon.0, 0) };
                }
            }
            return Ok(());
        };
        let Some(l) = library() else {
            return Err(Error::Unsupported("a tray icon with this GTK".into()));
        };
        let image = if icon.png.is_empty() {
            None
        } else {
            Some(clipboard::pixbuf(&icon.png)?)
        };
        let (title, tip) = icon.labels();
        let old = self.status_icon.take();
        // SAFETY: GTK is initialized and copies the texts; the icon holds its
        // own reference to the image.
        unsafe {
            let mut shown = match old {
                Some(old) => {
                    if let Some(image) = &image {
                        (l.icons.gtk_status_icon_set_from_pixbuf)(old.icon.0, image.0);
                    }
                    old
                }
                None => {
                    let made = match &image {
                        Some(image) => (l.icons.gtk_status_icon_new_from_pixbuf)(image.0),
                        None => {
                            (l.icons.gtk_status_icon_new_from_icon_name)(c"image-missing".as_ptr())
                        }
                    };
                    let icon =
                        Owned::new(made).ok_or_else(|| Error::failed("GTK made no tray icon"))?;
                    connect(icon.0, "activate", on_activate as *const c_void, 0);
                    connect(icon.0, "popup-menu", on_popup as *const c_void, 0);
                    connect(icon.0, "button-press-event", on_button as *const c_void, 0);
                    StatusIcon { icon, menu: None }
                }
            };
            (l.icons.gtk_status_icon_set_tooltip_text)(shown.icon.0, cstr(tip).as_ptr());
            (l.icons.gtk_status_icon_set_title)(shown.icon.0, cstr(title).as_ptr());
            (l.icons.gtk_status_icon_set_visible)(shown.icon.0, 1);
            shown.drop_menu();
            if !icon.menu.is_empty() {
                shown.menu = Some(menus::for_tray(&icon.menu));
            }
            self.status_icon.replace(Some(shown));
        }
        Ok(())
    }
}

/// A click on an item of the menu.
pub fn chosen(gtk: &Gtk, id: &str) {
    if !id.is_empty() {
        gtk.emit(Event::Tray(TrayEvent::menu(id)));
    }
}
