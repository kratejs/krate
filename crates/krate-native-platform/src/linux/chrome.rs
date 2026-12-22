//! Windows without a title bar, see-through windows, and moving and resizing
//! one from its page.

use std::ffi::{c_int, c_void};
use std::time::{Duration, Instant};

use super::ffi::{NULL, Ptr};
use super::window::{View, Window};
use super::{Gtk, Owned, api, callback, connect};
use crate::chrome::{ChromeChange, ChromeState, Edge, Feature, Look, TitleBar};
use crate::{Error, Result, ViewRef, WindowCommand};

const PRESS: c_int = 4;
/// A press is too old to move a window after this time.
const FRESH: Duration = Duration::from_secs(3);
/// `GDK_BUTTON1_MASK`.
const BUTTON1: c_int = 1 << 8;
/// `GTK_STYLE_PROVIDER_PRIORITY_USER`.
const USER_STYLE: u32 = 800;
const CLEAR_STYLE: &std::ffi::CStr =
    c"window, .background { background-color: rgba(0,0,0,0); background-image: none; }";

/// `GdkEventButton`.
#[repr(C)]
struct ButtonEvent {
    kind: c_int,
    window: Ptr,
    send_event: i8,
    time: u32,
    x: f64,
    y: f64,
    axes: Ptr,
    state: u32,
    button: u32,
    device: Ptr,
    x_root: f64,
    y_root: f64,
}

/// The last press on a view. GTK wants its button, place and time to move or
/// resize a window.
#[derive(Clone, Copy)]
pub struct Press {
    button: u32,
    x: f64,
    y: f64,
    time: u32,
    at: Instant,
}

pub fn watch(view: &View) {
    let handler = on_press as *const c_void;
    connect(view.widget(), "button-press-event", handler, view.id.0);
}

/// Only looks at the press; the page gets it as ever.
unsafe extern "C" fn on_press(_: Ptr, event: Ptr, id: Ptr) -> c_int {
    // SAFETY: GTK passes this event to button-press-event.
    let e = unsafe { &*event.cast::<ButtonEvent>() };
    if e.kind == PRESS {
        callback((), |gtk| {
            if let Ok((w, _)) = gtk.view(ViewRef(id as usize as u64)) {
                w.press.set(Some(Press {
                    button: e.button,
                    x: e.x_root,
                    y: e.y_root,
                    time: e.time,
                    at: Instant::now(),
                }));
            }
        });
    }
    0
}

/// The visual with transparency, null when the screen has none.
fn see_through(widget: Ptr) -> Ptr {
    // SAFETY: the widget is alive.
    unsafe {
        let screen = (api().gtk.gtk_widget_get_screen)(widget);
        if screen.is_null() {
            NULL
        } else {
            (api().gdk.gdk_screen_get_rgba_visual)(screen)
        }
    }
}

/// Lets a new window show what is behind it. It must not be shown yet. Tells
/// whether the screen can.
pub fn make_clear(widget: Ptr) -> bool {
    let visual = see_through(widget);
    if visual.is_null() {
        eprintln!("krate: the screen has no transparent windows");
        return false;
    }
    let gtk = &api().gtk;
    // SAFETY: the widget is alive; the style context takes its own reference
    // to the provider.
    unsafe {
        (gtk.gtk_widget_set_app_paintable)(widget, 1);
        (gtk.gtk_widget_set_visual)(widget, visual);
        if let Some(style) = Owned::new((gtk.gtk_css_provider_new)()) {
            let css = CLEAR_STYLE.as_ptr();
            (gtk.gtk_css_provider_load_from_data)(style.0, css, -1, std::ptr::null_mut());
            let context = (gtk.gtk_widget_get_style_context)(widget);
            (gtk.gtk_style_context_add_provider)(context, style.0, USER_STYLE);
        }
    }
    true
}

impl Window {
    /// Takes the background away that the webviews paint under their pages.
    pub fn clear_views(&self) {
        if !self.look.borrow().glass() {
            return;
        }
        let nothing = [0f64; 4];
        for v in self.live_views() {
            // SAFETY: the view is alive; the color is a GdkRGBA.
            unsafe {
                (api().webkit.webkit_web_view_set_background_color)(
                    v.widget(),
                    nothing.as_ptr().cast(),
                );
            }
        }
    }

    pub fn features(&self) -> Vec<Feature> {
        let mut all = vec![Feature::TitleBar, Feature::Drag, Feature::Resize];
        if !see_through(self.widget).is_null() {
            all.push(Feature::Transparent);
        }
        all
    }

    pub fn chrome_state(&self) -> ChromeState {
        ChromeState {
            resizable: self.resizable,
            page_edges: true,
            ..self.look.borrow().state(self.features())
        }
    }

    pub fn set_title_bar(&self, bar: TitleBar) {
        self.look.borrow_mut().title_bar = bar;
        let on = c_int::from(!bar.is_custom());
        // SAFETY: the window is alive.
        unsafe { (api().gtk.gtk_window_set_decorated)(self.widget, on) };
    }

    /// The press that is going on. None when the button is up again: the
    /// window would stick to the pointer. An error when there was none.
    fn pressed(&self) -> Result<Option<Press>> {
        let press = self.press.get().filter(|p| p.at.elapsed() < FRESH);
        let press =
            press.ok_or_else(|| Error::failed("no pointer button was pressed in the page"))?;
        let gdk = &api().gdk;
        let (mut x, mut y, mut held) = (0, 0, 0);
        // SAFETY: the window is alive; the numbers are written.
        unsafe {
            let surface = (api().gtk.gtk_widget_get_window)(self.widget);
            let seat = (gdk.gdk_display_get_default_seat)((gdk.gdk_display_get_default)());
            let pointer = (gdk.gdk_seat_get_pointer)(seat);
            if !surface.is_null() && !pointer.is_null() {
                (gdk.gdk_window_get_device_position)(
                    surface,
                    pointer,
                    &raw mut x,
                    &raw mut y,
                    &raw mut held,
                );
            }
        }
        let button = press.button.clamp(1, 5);
        Ok((held & (BUTTON1 << (button - 1)) != 0).then_some(press))
    }

    /// Hands the pointer to the window manager.
    fn grab(&self, edge: Option<Edge>) -> Result<()> {
        let Some(p) = self.pressed()? else {
            return Ok(());
        };
        let gtk = &api().gtk;
        let (button, x, y) = (p.button.cast_signed(), p.x as c_int, p.y as c_int);
        // SAFETY: the window is alive.
        unsafe {
            match edge {
                None => (gtk.gtk_window_begin_move_drag)(self.widget, button, x, y, p.time),
                // The edges have the numbers of GdkWindowEdge.
                Some(edge) => {
                    let edge = edge as c_int;
                    (gtk.gtk_window_begin_resize_drag)(self.widget, edge, button, x, y, p.time);
                }
            }
        }
        Ok(())
    }
}

impl Gtk {
    pub fn change_window_chrome(&self, w: &Window, change: ChromeChange) -> Result<()> {
        use ChromeChange as C;
        let features = w.features();
        let look: Option<Result<Look>> = w.look.borrow().with(&change, &features, false);
        if let Some(look) = look {
            let bar = look?.title_bar;
            if bar != w.look.borrow().title_bar {
                w.set_title_bar(bar);
            }
            return Ok(());
        }
        match change {
            C::StartDrag => w.grab(None),
            C::StartResize(edge) => w.grab(Some(edge)),
            C::ToggleMaximize | C::DoubleClick => {
                let command = if w.state().maximized {
                    WindowCommand::Restore
                } else {
                    WindowCommand::Maximize
                };
                self.command(w.id, command)
            }
            other => Err(other.feature().missing()),
        }
    }
}
