//! The layout of a window as GTK widgets: a `GtkPaned` for each split the
//! user can move, a `GtkBox` for each split with a fixed half.

use std::cell::Cell;
use std::ffi::{c_int, c_void};
use std::rc::Rc;

use super::ffi::{NULL, Ptr};
use super::window::{Webviews, Window};
use super::{Gtk, Owned, api, callback, connect, next};
use crate::layout::{Axis, Fixed, Layout, Pane, Rect, Split, divide};
use crate::{Error, Result, ViewRef};

const POLICY_NEVER: c_int = 2;
/// Allocations in which a ratio is applied. The width of the divider is only
/// known from the allocations of the halves, so it takes more than one.
const ROUNDS: u8 = 3;
/// Allocations without a size for the halves before they count anyway.
const MAX_SKIPPED: u8 = 16;

/// One movable split.
pub struct Paned {
    id: u64,
    widget: Ptr,
    path: String,
    first: Ptr,
    second: Ptr,
    split: Split<ViewRef>,
    pending: Cell<u8>,
    skipped: Cell<u8>,
    divider: Cell<i32>,
    /// Where the divider was put last.
    position: Cell<Option<i32>>,
}

/// `GdkRectangle`.
#[repr(C)]
struct Allocation {
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
}

/// The size a widget has, one pixel each way before it gets any.
pub fn allocated(widget: Ptr) -> (i32, i32) {
    let gtk = &api().gtk;
    // SAFETY: the caller passes a live widget.
    unsafe {
        (
            (gtk.gtk_widget_get_allocated_width)(widget),
            (gtk.gtk_widget_get_allocated_height)(widget),
        )
    }
}

impl Paned {
    /// The width of the divider: what the split needs more than its halves.
    fn measure(&self) -> i32 {
        let gtk = &api().gtk;
        let measure = match self.split.axis {
            Axis::Horizontal => gtk.gtk_widget_get_preferred_width,
            Axis::Vertical => gtk.gtk_widget_get_preferred_height,
        };
        let least = |widget| {
            let (mut least, mut natural) = (0, 0);
            // SAFETY: the widgets live as long as the paned.
            unsafe { measure(widget, &raw mut least, &raw mut natural) };
            least
        };
        (least(self.widget) - least(self.first) - least(self.second)).max(0)
    }

    /// The sizes of the halves along the split, once GTK gave them any. A
    /// widget that was never allocated reports one pixel.
    fn halves(&self) -> Option<(i32, i32)> {
        let size: fn(Ptr) -> i32 = match self.split.axis {
            Axis::Horizontal => |widget| allocated(widget).0,
            Axis::Vertical => |widget| allocated(widget).1,
        };
        let (first, second) = (size(self.first), size(self.second));
        (first > 1 && second > 1).then_some((first, second))
    }

    fn allocated(&self, width: i32, height: i32) {
        let pending = self.pending.get();
        let total = match self.split.axis {
            Axis::Horizontal => width,
            Axis::Vertical => height,
        };
        if pending == 0 || total <= 1 {
            return;
        }
        if let Some((first, second)) = self.halves() {
            let divider = total - first - second;
            if divider > 0 {
                self.divider.set(divider);
            }
            self.pending.set(pending - 1);
        } else {
            // Wayland often gives the halves no size in the first rounds.
            self.skipped.set(self.skipped.get().saturating_add(1));
            if self.skipped.get() > MAX_SKIPPED {
                self.pending.set(pending - 1);
            }
        }
        let divider = self.divider.get();
        let (a, b) = (
            self.split.first.min_size(divider),
            self.split.second.min_size(divider),
        );
        let (a, b) = match self.split.axis {
            Axis::Horizontal => (a.0, b.0),
            Axis::Vertical => (a.1, b.1),
        };
        let (first, _) = divide(total, divider, self.split.effective_ratio(), a, b);
        self.put(first);
    }

    /// Moves the divider. This makes GTK lay the panes out again, so not when
    /// it is there already.
    fn put(&self, position: i32) {
        if self.position.replace(Some(position)) != Some(position) {
            // SAFETY: the paned is in the window, so it is alive.
            unsafe { (api().gtk.gtk_paned_set_position)(self.widget, position) };
        }
    }
}

unsafe extern "C" fn on_allocate(_: Ptr, allocation: Ptr, id: Ptr) {
    if allocation.is_null() {
        return;
    }
    // SAFETY: GTK passes a GdkRectangle to size-allocate.
    let (width, height) = unsafe {
        let a = &*allocation.cast::<Allocation>();
        (a.width, a.height)
    };
    callback((), |gtk| {
        let id = id as usize as u64;
        let windows: Vec<Rc<Window>> = gtk.windows.borrow().values().cloned().collect();
        let paned = windows
            .iter()
            .find_map(|w| w.panes.borrow().iter().find(|p| p.id == id).cloned());
        if let Some(paned) = paned {
            paned.allocated(width, height);
        }
    });
}

fn min_size(widget: Ptr, pane: &Pane<ViewRef>) {
    // SAFETY: the caller passes a live widget.
    unsafe { (api().gtk.gtk_widget_set_size_request)(widget, pane.min_width, pane.min_height) };
}

impl Window {
    /// Copies the positions of the dividers into the layout.
    pub fn read_ratios(&self) {
        if self.webviews.get() == Webviews::Gone {
            return;
        }
        let mut layout = self.layout.borrow_mut();
        for p in self.panes.borrow().iter() {
            if let Some((first, second)) = p.halves().filter(|_| p.pending.get() == 0) {
                let ratio = f64::from(first) / f64::from(first + second);
                // The path is that of a split of this layout.
                let _ = layout.set_ratio(&p.path, ratio);
            }
        }
    }

    /// Puts every divider where it belongs before GTK lays the panes out for
    /// the first time. Otherwise that would give the halves some other size,
    /// and a page would be told that one first.
    fn place_dividers(&self, (width, height): (i32, i32)) {
        let panes = self.panes.borrow().clone();
        let Some(divider) = panes.first().map(|p| p.measure()) else {
            return;
        };
        if width <= 1 || height <= 1 {
            return;
        }
        let bounds = Rect::new(0, 0, width, height);
        let layout = self.layout.borrow().arrange(bounds, divider);
        for d in layout.dividers {
            let Some(p) = panes.iter().find(|p| p.path == d.path) else {
                continue;
            };
            p.divider.set(divider);
            p.pending.set(1);
            p.put(d.first);
        }
    }

    /// Runs the resize passes now. On Wayland GTK waits for the compositor
    /// before it runs them, and until then the panes have no size to read.
    fn settle(&self) {
        let gtk = &api().gtk;
        // SAFETY: the window is alive.
        if unsafe { (gtk.gtk_widget_get_visible)(self.widget) } == 0 {
            return;
        }
        for _ in 0..6 {
            // SAFETY: as above. Allocation handlers run in this call, so
            // nothing is borrowed here.
            unsafe { (gtk.gtk_container_check_resize)(self.widget) };
            if self.panes.borrow().iter().all(|p| p.pending.get() == 0) {
                return;
            }
        }
    }
}

impl Gtk {
    /// Builds the widgets for the window's layout. Every webview is taken out
    /// of its container, the old panes are destroyed, and the new tree goes
    /// into the window. A webview that is in no pane any more is destroyed
    /// with the old tree.
    pub fn apply_layout(&self, w: &Window) {
        let gtk = &api().gtk;
        let live: Vec<Ptr> = w.live_views().iter().map(|v| v.widget()).collect();
        // Keeps them alive while no container has them.
        // SAFETY: these are widgets of an open window.
        let held: Vec<Owned> = live.iter().map(|p| unsafe { Owned::share(*p) }).collect();
        // The new tree gets the space of the old one.
        let root = w.root.get();
        let space = if root.is_null() {
            (0, 0)
        } else {
            allocated(root)
        };
        for view in &live {
            // SAFETY: as above.
            unsafe {
                let parent = (gtk.gtk_widget_get_parent)(*view);
                if !parent.is_null() {
                    (gtk.gtk_container_remove)(parent, *view);
                }
            }
        }
        drop(w.panes.take());
        let old = w.root.replace(NULL);
        if !old.is_null() && !live.contains(&old) {
            // SAFETY: the root is only replaced here, so it is still there.
            unsafe { (gtk.gtk_widget_destroy)(old) };
        }
        let layout = w.layout.borrow().clone();
        let mut panes = Vec::new();
        let root = self.build(w, &layout, String::new(), &mut panes);
        w.root.set(root);
        w.panes.replace(panes);
        // SAFETY: both were just created or are alive.
        unsafe {
            (gtk.gtk_box_pack_start)(w.content, root, 1, 1, 0);
            (gtk.gtk_widget_show_all)(root);
        }
        drop(held);
        w.place_dividers(space);
        w.settle();
    }

    fn build(
        &self,
        w: &Window,
        node: &Layout<ViewRef>,
        path: String,
        panes: &mut Vec<Rc<Paned>>,
    ) -> Ptr {
        let gtk = &api().gtk;
        let split = match node {
            Layout::Pane(p) => {
                let view = w.live_views().into_iter().find(|v| v.id == p.view);
                if let Some(v) = view {
                    // A fixed split replaces this below.
                    min_size(v.widget(), p);
                    return v.widget();
                }
                // The layout is validated, so this does not happen; an empty
                // box keeps the tree whole.
                // SAFETY: GTK is initialized.
                return unsafe { (gtk.gtk_box_new)(0, 0) };
            }
            Layout::Split(s) => s,
        };
        let first = self.build(w, &split.first, format!("{path}0"), panes);
        let second = self.build(w, &split.second, format!("{path}1"), panes);
        let orientation = match split.axis {
            Axis::Horizontal => 0,
            Axis::Vertical => 1,
        };
        if let Some(fixed) = split.fixed_half() {
            return build_fixed(split, fixed, orientation, first, second);
        }
        // SAFETY: GTK is initialized, and the halves were just built. Neither
        // shrinks below its size request; both grow with the window.
        let widget = unsafe {
            let widget = (gtk.gtk_paned_new)(orientation);
            (gtk.gtk_paned_pack1)(widget, first, 1, 0);
            (gtk.gtk_paned_pack2)(widget, second, 1, 0);
            widget
        };
        let id = next(&self.next_pane);
        panes.push(Rc::new(Paned {
            id,
            widget,
            path,
            first,
            second,
            split: (**split).clone(),
            pending: Cell::new(ROUNDS),
            skipped: Cell::new(0),
            divider: Cell::new(0),
            position: Cell::new(None),
        }));
        connect(widget, "size-allocate", on_allocate as *const c_void, id);
        widget
    }

    pub fn change_layout(&self, w: &Window, layout: Layout<ViewRef>) -> Result<()> {
        let views: Vec<ViewRef> = w.views.borrow().iter().map(|v| v.id).collect();
        layout.validate(&views).map_err(Error::Failed)?;
        w.layout.replace(layout);
        w.views.borrow().iter().for_each(|v| v.told.changed());
        self.apply_layout(w);
        Ok(())
    }
}

/// A split with a fixed half has no divider, so it is a plain box in which the
/// other half takes the rest. A box gives its child the natural size, which
/// for a webview is that of its page; a scrolled window without scroll bars
/// around it has exactly the requested size instead.
fn build_fixed(
    split: &Split<ViewRef>,
    fixed: Fixed,
    orientation: c_int,
    first: Ptr,
    second: Ptr,
) -> Ptr {
    let gtk = &api().gtk;
    let (size, half, pane) = match fixed {
        Fixed::First(size) => (size, first, &split.first),
        Fixed::Second(size) => (size, second, &split.second),
    };
    // Along the split the size, across it the minimum of the pane.
    let across = pane.min_size(0);
    let (width, height) = match split.axis {
        Axis::Horizontal => (size, across.1),
        Axis::Vertical => (across.0, size),
    };
    // SAFETY: GTK is initialized, and the halves were just built.
    unsafe {
        let holder = (gtk.gtk_scrolled_window_new)(NULL, NULL);
        (gtk.gtk_scrolled_window_set_policy)(holder, POLICY_NEVER, POLICY_NEVER);
        (gtk.gtk_container_add)(holder, half);
        (gtk.gtk_widget_set_size_request)(holder, width, height);
        let row = (gtk.gtk_box_new)(orientation, 0);
        let is_first = matches!(fixed, Fixed::First(_));
        let (first, second) = if is_first {
            (holder, second)
        } else {
            (first, holder)
        };
        (gtk.gtk_box_pack_start)(row, first, c_int::from(!is_first), 1, 0);
        (gtk.gtk_box_pack_start)(row, second, c_int::from(is_first), 1, 0);
        row
    }
}
