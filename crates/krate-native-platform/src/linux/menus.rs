//! Menu bars and menus that pop up. Every item owns what its click means, so
//! a menu that is destroyed leaves nothing behind.

use std::ffi::{c_int, c_uint, c_void};
use std::rc::Rc;

use super::ffi::{NULL, Ptr, cstr};
use super::window::{Webviews, Window};
use super::{Gtk, Owned, api, callback, connect, connect_boxed, status_icon};
use crate::menu::{ItemKind, MenuItem, label};
use crate::{Error, Event, Result, WindowRef};

const NORTH_WEST: c_int = 1;
/// `GTK_ACCEL_VISIBLE`.
const VISIBLE: c_int = 1;

/// What a click on an item means.
struct Target {
    id: String,
    /// `None` for the menu of the tray.
    window: Option<WindowRef>,
    /// A check or radio item.
    toggles: bool,
}

/// `GdkRectangle`.
#[repr(C)]
struct Rectangle {
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
}

/// `CmdOrCtrl+Shift+S` as GTK writes it: `<Control><Shift>s`.
fn accelerator(s: &str) -> String {
    let mut parts: Vec<&str> = s.split('+').collect();
    let key = parts.pop().unwrap_or_default();
    let mut out = String::new();
    for m in parts {
        out.push_str(match m.to_ascii_lowercase().as_str() {
            "cmdorctrl" | "ctrl" | "control" | "cmd" | "command" => "<Control>",
            "shift" => "<Shift>",
            "alt" | "option" => "<Alt>",
            "super" | "meta" | "win" => "<Super>",
            _ => "",
        });
    }
    let lower = key.to_lowercase();
    out.push_str(match lower.as_str() {
        "plus" => "plus",
        "space" => "space",
        "esc" | "escape" => "Escape",
        "enter" | "return" => "Return",
        "tab" => "Tab",
        "backspace" => "BackSpace",
        "delete" => "Delete",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        one if one.chars().count() == 1 => one,
        _ => key,
    });
    out
}

unsafe extern "C" fn on_activate(item: Ptr, target: Ptr) {
    // SAFETY: the item owns the box; see connect_boxed.
    let target = unsafe { &*target.cast::<Target>() };
    callback((), |gtk| {
        if target.window.is_none() {
            return status_icon::chosen(gtk, &target.id);
        }
        // SAFETY: a toggling item is a GtkCheckMenuItem.
        let checked =
            target.toggles && unsafe { (api().gtk.gtk_check_menu_item_get_active)(item) } != 0;
        gtk.emit(Event::Menu {
            id: target.id.clone(),
            window: target.window,
            checked,
        });
    });
}

/// Fills a menu or a menu bar. `accelerators` is null for menus that pop up:
/// their keys are not active, so they are not shown either.
fn fill(shell: Ptr, items: &[MenuItem], window: Option<WindowRef>, accelerators: Ptr) {
    let gtk = &api().gtk;
    let mut clicks = Vec::new();
    let mut group = NULL;
    for item in items {
        let text = cstr(&label(&item.label, Some(('_', "__"))));
        let mut toggles = false;
        // SAFETY: GTK is initialized and copies the labels; the shell takes
        // the items over.
        unsafe {
            let w = match item.kind {
                ItemKind::Separator => {
                    (gtk.gtk_menu_shell_append)(shell, (gtk.gtk_separator_menu_item_new)());
                    group = NULL;
                    continue;
                }
                ItemKind::Check => {
                    toggles = true;
                    (gtk.gtk_check_menu_item_new_with_mnemonic)(text.as_ptr())
                }
                ItemKind::Radio => {
                    toggles = true;
                    (gtk.gtk_radio_menu_item_new_with_mnemonic)(group, text.as_ptr())
                }
                ItemKind::Normal | ItemKind::Submenu => {
                    (gtk.gtk_menu_item_new_with_mnemonic)(text.as_ptr())
                }
            };
            group = if item.kind == ItemKind::Radio {
                (gtk.gtk_radio_menu_item_get_group)(w)
            } else {
                NULL
            };
            if toggles {
                (gtk.gtk_check_menu_item_set_active)(w, c_int::from(item.checked));
            }
            if item.is_submenu() {
                let menu = (gtk.gtk_menu_new)();
                fill(menu, &item.submenu, window, accelerators);
                (gtk.gtk_menu_item_set_submenu)(w, menu);
            } else {
                clicks.push((w, item, toggles));
            }
            (gtk.gtk_widget_set_sensitive)(w, c_int::from(!item.disabled));
            if !item.accelerator.is_empty() && !accelerators.is_null() {
                let (mut key, mut mods): (c_uint, c_uint) = (0, 0);
                let name = cstr(&accelerator(&item.accelerator));
                (gtk.gtk_accelerator_parse)(name.as_ptr(), &raw mut key, &raw mut mods);
                if key != 0 {
                    let signal = c"activate".as_ptr();
                    (gtk.gtk_widget_add_accelerator)(w, signal, accelerators, key, mods, VISIBLE);
                }
            }
            (gtk.gtk_menu_shell_append)(shell, w);
        }
    }
    // After all are in place: setting one radio item changes another, which
    // is not a click.
    for (w, item, toggles) in clicks {
        let target = Target {
            id: item.id.clone(),
            window,
            toggles,
        };
        connect_boxed(w, c"activate", on_activate as *const c_void, target);
    }
}

/// The menu of the tray icon, which the icon destroys.
pub fn for_tray(items: &[MenuItem]) -> Owned {
    let gtk = &api().gtk;
    // SAFETY: GTK is initialized. The window of the menu holds it until it is
    // destroyed.
    unsafe {
        let menu = (gtk.gtk_menu_new)();
        fill(menu, items, None, NULL);
        (gtk.gtk_widget_show_all)(menu);
        Owned::share(menu)
    }
}

/// The menu is done: its item was clicked, or it was dismissed. It is
/// destroyed once GTK is through with it.
unsafe extern "C" fn on_done(menu: Ptr, _: Ptr) {
    callback((), |gtk| {
        // SAFETY: the menu is alive in its signal.
        let menu = super::MainOnly::new(unsafe { Owned::share(menu) }, gtk.handle.clone());
        gtk.handle.post(move |_| {
            if let Some(menu) = menu.take() {
                // SAFETY: held by the reference.
                unsafe { (api().gtk.gtk_widget_destroy)(menu.0) };
            }
        });
    });
}

impl Gtk {
    /// Gives a window the app's menu bar, or takes it away.
    pub fn install_bar(&self, w: &Window) {
        let gtk = &api().gtk;
        let old = w.bar.replace(NULL);
        // SAFETY: the window is alive, and so is its bar.
        unsafe {
            if !old.is_null() {
                (gtk.gtk_widget_destroy)(old);
            }
            if let Some(group) = w.accelerators.take() {
                (gtk.gtk_window_remove_accel_group)(w.widget, group.0);
            }
        }
        let items = self.app_menu.borrow().clone();
        if items.is_empty() {
            return;
        }
        // SAFETY: as above; the box takes the bar over.
        unsafe {
            let Some(group) = Owned::new((gtk.gtk_accel_group_new)()) else {
                return;
            };
            (gtk.gtk_window_add_accel_group)(w.widget, group.0);
            let bar = (gtk.gtk_menu_bar_new)();
            fill(bar, &items, Some(w.id), group.0);
            (gtk.gtk_box_pack_start)(w.content, bar, 0, 0, 0);
            (gtk.gtk_box_reorder_child)(w.content, bar, 0);
            (gtk.gtk_widget_show_all)(bar);
            w.accelerators.replace(Some(group));
            w.bar.set(bar);
        }
    }

    pub fn change_app_menu(&self, items: Vec<MenuItem>) {
        self.app_menu.replace(items);
        let windows: Vec<Rc<Window>> = self.windows.borrow().values().cloned().collect();
        for w in windows {
            self.install_bar(&w);
        }
    }

    pub fn popup(
        &self,
        window: WindowRef,
        items: &[MenuItem],
        at: Option<(i32, i32)>,
    ) -> Result<()> {
        let w = self.window(window)?;
        if items.is_empty() {
            return Err(Error::failed("the menu is empty"));
        }
        let gtk = &api().gtk;
        let gdk = &api().gdk;
        // SAFETY: the window is alive. The menu belongs to the widget it is
        // attached to until on_done destroys it.
        unsafe {
            let surface = (gtk.gtk_widget_get_window)(w.widget);
            if surface.is_null() || w.webviews.get() == Webviews::Gone {
                return Err(Error::failed("the window for the menu is not shown"));
            }
            let (x, y) = at.unwrap_or_else(|| {
                let (mut x, mut y, mut mods) = (0, 0, 0);
                let seat = (gdk.gdk_display_get_default_seat)((gdk.gdk_display_get_default)());
                let pointer = (gdk.gdk_seat_get_pointer)(seat);
                if !pointer.is_null() {
                    (gdk.gdk_window_get_device_position)(
                        surface,
                        pointer,
                        &raw mut x,
                        &raw mut y,
                        &raw mut mods,
                    );
                }
                (x, y)
            });
            let menu = (gtk.gtk_menu_new)();
            fill(menu, items, Some(window), NULL);
            (gtk.gtk_widget_show_all)(menu);
            (gtk.gtk_menu_attach_to_widget)(menu, w.content, None);
            connect(menu, "selection-done", on_done as *const c_void, 0);
            let rect = Rectangle {
                x,
                y,
                width: 1,
                height: 1,
            };
            (gtk.gtk_menu_popup_at_rect)(
                menu,
                surface,
                (&raw const rect).cast(),
                NORTH_WEST,
                NORTH_WEST,
                NULL,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::accelerator;

    #[test]
    fn accelerators_are_written_as_gtk_does() {
        for (ours, gtk) in [
            ("CmdOrCtrl+Shift+S", "<Control><Shift>s"),
            ("Alt+F4", "<Alt>F4"),
            ("Ctrl+Plus", "<Control>plus"),
            ("Super+Enter", "<Super>Return"),
            ("Esc", "Escape"),
        ] {
            assert_eq!(accelerator(ours), gtk);
        }
    }
}
