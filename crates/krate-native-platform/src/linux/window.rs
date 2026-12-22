use std::cell::Cell;
use std::ffi::{c_int, c_void};
use std::rc::Rc;

use super::ffi::{NULL, Ptr, cstr, text};
use super::{Gtk, api, callback, connect, memory};
use crate::{Error, Event, ORIGIN, Result, ViewRef, WindowOptions, WindowRef};

const LOAD_FINISHED: c_int = 3;
const NAVIGATION: c_int = 0;
const NEW_WINDOW: c_int = 1;

/// One webview. The widget is alive while its window is in the table.
#[derive(Clone)]
pub struct View {
    pub id: ViewRef,
    pub widget: Ptr,
}

pub struct Window {
    pub id: WindowRef,
    pub widget: Ptr,
    /// Holds the webview; a window that cannot be resized gets its size from
    /// this box.
    content: Ptr,
    pub view: View,
    resizable: Cell<bool>,
}

impl View {
    pub fn load(&self, path: &str) {
        let slash = if path.starts_with('/') { "" } else { "/" };
        let url = cstr(&format!("{ORIGIN}{slash}{path}"));
        // SAFETY: the view is alive; WebKit copies the string.
        unsafe { (api().webkit.webkit_web_view_load_uri)(self.widget, url.as_ptr()) };
    }

    /// The route it shows, without the origin.
    fn route(&self) -> String {
        // SAFETY: the view is alive and owns the string.
        let url = unsafe { text((api().webkit.webkit_web_view_get_uri)(self.widget)) };
        url.strip_prefix(ORIGIN).unwrap_or_default().to_owned()
    }
}

impl Window {
    pub fn resize(&self, width: i32, height: i32) {
        let gtk = &api().gtk;
        // SAFETY: the widgets are alive.
        unsafe {
            if !self.resizable.get() {
                (gtk.gtk_widget_set_size_request)(self.content, width, height);
            }
            (gtk.gtk_window_resize)(self.widget, width, height);
        }
    }
}

fn next(counter: &Cell<u64>) -> u64 {
    counter.replace(counter.get() + 1)
}

impl Gtk {
    /// Creates a webview. All of them share one web process, so each is
    /// related to one that already runs.
    fn new_view(&self) -> Result<View> {
        let related = self.windows.borrow().values().next().map(|w| w.view.widget);
        let webkit = &api().webkit;
        // SAFETY: the context and the related view are alive.
        let widget = unsafe {
            match related {
                Some(v) => (webkit.webkit_web_view_new_with_related_view)(v),
                None => (webkit.webkit_web_view_new_with_context)(self.context),
            }
        };
        if widget.is_null() {
            return Err(Error::failed("WebKit could not create a webview"));
        }
        memory::apply_settings(&self.options, widget);
        let id = ViewRef(next(&self.next_view));
        connect(widget, "decide-policy", on_policy as *const c_void, id.0);
        connect(widget, "load-changed", on_load as *const c_void, id.0);
        connect(widget, "close", on_page_close as *const c_void, id.0);
        Ok(View { id, widget })
    }

    pub fn new_window(&self, o: WindowOptions) -> Result<(WindowRef, ViewRef)> {
        o.chrome.validate().map_err(Error::Failed)?;
        let view = self.new_view()?;
        let id = WindowRef(next(&self.next_window));
        let (width, height) = (o.width.max(1), o.height.max(1));
        let gtk = &api().gtk;
        // SAFETY: GTK is initialized; every pointer was just created. The
        // containers take over the floating references of their children.
        let (widget, content) = unsafe {
            let widget = (gtk.gtk_window_new)(0);
            (gtk.gtk_window_set_title)(widget, cstr(&o.title).as_ptr());
            (gtk.gtk_window_set_default_size)(widget, width, height);
            (gtk.gtk_window_set_resizable)(widget, c_int::from(o.resizable));
            let content = (gtk.gtk_box_new)(1, 0);
            (gtk.gtk_container_add)(widget, content);
            (gtk.gtk_box_pack_start)(content, view.widget, 1, 1, 0);
            if !o.resizable {
                (gtk.gtk_widget_set_size_request)(content, width, height);
            }
            (widget, content)
        };
        connect(widget, "destroy", on_destroy as *const c_void, id.0);
        let window = Rc::new(Window {
            id,
            widget,
            content,
            view: view.clone(),
            resizable: Cell::new(o.resizable),
        });
        self.windows.borrow_mut().insert(id, window);
        view.load(&o.path);
        // SAFETY: the window is alive.
        unsafe { (gtk.gtk_widget_show_all)(widget) };
        Ok((id, view.id))
    }
}

unsafe extern "C" fn on_destroy(_: Ptr, id: Ptr) {
    callback((), |gtk| {
        let id = WindowRef(id as usize as u64);
        let Some(window) = gtk.windows.borrow_mut().remove(&id) else {
            return;
        };
        drop(window);
        gtk.emit(Event::WindowClosed(id));
        if gtk.windows.borrow().is_empty() && !gtk.options.keep_alive {
            crate::Desktop::quit(&**gtk);
        }
    });
}

/// `window.close()` in a page.
unsafe extern "C" fn on_page_close(_: Ptr, id: Ptr) {
    callback((), |gtk| {
        if let Ok((window, _)) = gtk.view(ViewRef(id as usize as u64)) {
            let _ = crate::Desktop::close_window(&**gtk, window.id);
        }
    });
}

unsafe extern "C" fn on_load(_: Ptr, event: c_int, id: Ptr) {
    if event != LOAD_FINISHED {
        return;
    }
    callback((), |gtk| {
        if let Ok((window, view)) = gtk.view(ViewRef(id as usize as u64)) {
            gtk.emit(Event::Loaded {
                window: window.id,
                view: view.id,
                path: view.route(),
            });
        }
    });
}

/// The navigation lock: a page of the app stays on the app origin.
unsafe extern "C" fn on_policy(_: Ptr, decision: Ptr, kind: c_int, id: Ptr) -> c_int {
    if kind != NAVIGATION && kind != NEW_WINDOW {
        return 0;
    }
    // A panic here must not let the navigation through.
    callback(1, |gtk| {
        let webkit = &api().webkit;
        // SAFETY: WebKit passes a navigation decision for these two kinds.
        let url = unsafe {
            let action = (webkit.webkit_navigation_policy_decision_get_navigation_action)(decision);
            let request = if action.is_null() {
                NULL
            } else {
                (webkit.webkit_navigation_action_get_request)(action)
            };
            if request.is_null() {
                String::new()
            } else {
                text((webkit.webkit_uri_request_get_uri)(request))
            }
        };
        if kind == NAVIGATION && allowed(&url) {
            return 0;
        }
        // SAFETY: the decision is still open.
        unsafe { (webkit.webkit_policy_decision_ignore)(decision) };
        gtk.emit(Event::NavigationBlocked {
            view: ViewRef(id as usize as u64),
            url,
        });
        1
    })
}

/// Whether an app page may load `url`: the app origin itself, documents the
/// page made, and the blank page.
fn allowed(url: &str) -> bool {
    let on_origin = |url: &str| {
        url.strip_prefix(ORIGIN)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
    };
    url == "about:blank" || on_origin(url) || url.strip_prefix("blob:").is_some_and(on_origin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_app_origin_loads() {
        for good in [
            "krate://app",
            "krate://app/",
            "krate://app/tasks?x=1#y",
            "about:blank",
            "blob:krate://app/123",
        ] {
            assert!(allowed(good), "{good}");
        }
        for bad in [
            "",
            "https://example.com/",
            "krate://application/",
            "krate://app.evil/",
            "krate://app:80/",
            "krate://app@evil/",
            "krate://other/",
            "blob:https://example.com/1",
            "about:srcdoc",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,x",
        ] {
            assert!(!allowed(bad), "{bad}");
        }
    }
}
