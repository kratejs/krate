//! Files dropped on a webview. The page keeps its own HTML drop events: the
//! handlers here only watch the drag signals of GTK and never stop one.

use std::ffi::{c_int, c_uint, c_void};
use std::path::PathBuf;

use super::ffi::{Ptr, text};
use super::window::View;
use super::{api, callback, connect};
use crate::clipboard::local_paths;
use crate::{Event, ViewRef};

/// What is known of the drag over a view. WebKit asks for the data of a drag
/// when it enters, so by the drop the list of files is usually here.
#[derive(Default)]
pub enum Drag {
    #[default]
    None,
    Listed {
        context: Ptr,
        paths: Vec<PathBuf>,
    },
    /// Dropped before the list came.
    Dropped {
        context: Ptr,
    },
}

/// # Safety
/// `data` is null or a live `GtkSelectionData`.
unsafe fn selected_paths(data: Ptr) -> Vec<PathBuf> {
    if data.is_null() {
        return Vec::new();
    }
    let mut uris = String::new();
    // SAFETY: the array is ours and ends with a null pointer.
    unsafe {
        let list = (api().gtk.gtk_selection_data_get_uris)(data);
        if list.is_null() {
            return Vec::new();
        }
        let mut at = list;
        while !(*at).is_null() {
            uris.push_str(&text(*at));
            uris.push('\n');
            at = at.add(1);
        }
        (api().glib.g_strfreev)(list);
    }
    local_paths(&uris)
}

pub fn watch(view: &View) {
    let id = view.id.0;
    for (signal, handler) in [
        ("drag-data-received", on_data as *const c_void),
        ("drag-drop", on_drop as *const c_void),
        ("drag-leave", on_leave as *const c_void),
    ] {
        connect(view.widget(), signal, handler, id);
    }
}

fn view_ref(id: Ptr) -> ViewRef {
    ViewRef(id as usize as u64)
}

unsafe extern "C" fn on_data(
    _: Ptr,
    context: Ptr,
    x: c_int,
    y: c_int,
    data: Ptr,
    _: c_uint,
    _: c_uint,
    id: Ptr,
) {
    callback((), |gtk| {
        // SAFETY: GTK passes the data of the drag.
        let paths = unsafe { selected_paths(data) };
        let Ok((_, view)) = gtk.view(view_ref(id)) else {
            return;
        };
        let dropped = matches!(&*view.drag.borrow(), Drag::Dropped { context: c } if *c == context);
        if dropped {
            view.drag.take();
            if !paths.is_empty() {
                let view = view.id;
                gtk.emit(Event::FilesDropped { view, paths, x, y });
            }
        } else if !paths.is_empty() {
            view.drag.replace(Drag::Listed { context, paths });
        }
    });
}

/// Returns 0, so that WebKit handles the drop as usual.
unsafe extern "C" fn on_drop(
    widget: Ptr,
    context: Ptr,
    x: c_int,
    y: c_int,
    time: c_uint,
    id: Ptr,
) -> c_int {
    callback(0, |gtk| {
        let Ok((_, view)) = gtk.view(view_ref(id)) else {
            return 0;
        };
        let known = view.drag.replace(Drag::Dropped { context });
        match known {
            Drag::Listed { context: c, paths } if c == context => {
                view.drag.take();
                let view = view.id;
                gtk.emit(Event::FilesDropped { view, paths, x, y });
            }
            // The answer comes as drag-data-received.
            // SAFETY: the widget and the drag are alive in this signal.
            _ => unsafe {
                let list = (api().gdk.gdk_atom_intern)(c"text/uri-list".as_ptr(), 0);
                (api().gtk.gtk_drag_get_data)(widget, context, list, time);
            },
        }
        0
    })
}

/// GTK also emits this just before a drop, so the list is forgotten once the
/// main loop comes back. A drop that waits for its list goes on waiting.
unsafe extern "C" fn on_leave(_: Ptr, context: Ptr, _: c_uint, id: Ptr) {
    callback((), |gtk| {
        let id = view_ref(id);
        let left = context as usize;
        gtk.handle.post(move |_| {
            callback((), |gtk| {
                let Ok((_, view)) = gtk.view(id) else { return };
                let listed = matches!(&*view.drag.borrow(), Drag::Listed { context, .. } if *context as usize == left);
                if listed {
                    view.drag.take();
                }
            });
        });
    });
}
