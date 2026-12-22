//! Downloads of WebKit: documents a page made and addresses a page names in a
//! link. Those of the app origin are fetched by [`crate::download`].

use std::cell::{Cell, RefCell};
use std::ffi::{c_int, c_void};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use super::ffi::{NULL, Ptr, Str, cstr, text};
use super::{Gtk, Owned, api, ask, callback, connect};
use crate::download::{Download, DownloadRequest, DownloadState, TELL_EVERY, find_name};
use crate::{Event, ViewRef, origin};

/// `WEBKIT_DOWNLOAD_ERROR_CANCELLED_BY_USER`.
const CANCELLED: c_int = 400;

/// `GError`.
#[repr(C)]
struct GError {
    domain: u32,
    code: c_int,
    message: Str,
}

/// A download of the engine that has not ended.
pub struct Running {
    object: Owned,
    now: RefCell<Download>,
    told: Cell<Option<Instant>>,
    failed: Cell<bool>,
}

impl Running {
    fn tell(&self, gtk: &Gtk, state: DownloadState, error: String) {
        let told = {
            let mut now = self.now.borrow_mut();
            // SAFETY: held by the reference.
            let received =
                unsafe { (api().webkit.webkit_download_get_received_data_length)(self.object.0) };
            (now.state, now.error, now.received) = (state, error, received);
            now.clone()
        };
        gtk.emit(Event::Download(told));
    }

    fn cancel(&self) {
        // SAFETY: held by the reference.
        unsafe { (api().webkit.webkit_download_cancel)(self.object.0) };
    }
}

pub fn watch(context: Ptr) {
    connect(context, "download-started", on_started as *const c_void, 0);
}

unsafe extern "C" fn on_started(_: Ptr, download: Ptr, _: Ptr) {
    callback((), |gtk| {
        let w = &api().webkit;
        // SAFETY: WebKit passes a live download and owns the strings.
        let (url, view) = unsafe {
            let request = (w.webkit_download_get_request)(download);
            let url = if request.is_null() {
                String::new()
            } else {
                text((w.webkit_uri_request_get_uri)(request))
            };
            (url, (w.webkit_download_get_web_view)(download))
        };
        let view = gtk.find_view(|v| !view.is_null() && v.widget() == view);
        let view = view.map(|(_, v)| v);
        if let (Some(v), Some(_)) = (&view, origin::route(&url)) {
            // Its failure has nobody who listens.
            // SAFETY: as above.
            unsafe { (w.webkit_download_cancel)(download) };
            gtk.fetch(v.id, v.widget(), url);
            return;
        }
        let id = gtk.downloads.next_id();
        let running = Rc::new(Running {
            // SAFETY: as above.
            object: unsafe { Owned::share(download) },
            now: RefCell::new(Download {
                id,
                view: view.map(|v| v.id),
                url,
                path: PathBuf::new(),
                state: DownloadState::Started,
                received: 0,
                total: None,
                error: String::new(),
            }),
            told: Cell::new(None),
            failed: Cell::new(false),
        });
        gtk.engine_downloads.borrow_mut().insert(id, running);
        for (signal, handler) in [
            ("decide-destination", on_decide as *const c_void),
            ("received-data", on_data as *const c_void),
            ("failed", on_failed as *const c_void),
            ("finished", on_finished as *const c_void),
        ] {
            connect(download, signal, handler, id);
        }
    });
}

fn find(gtk: &Gtk, id: Ptr) -> Option<Rc<Running>> {
    let id = id as usize as u64;
    gtk.engine_downloads.borrow().get(&id).cloned()
}

/// Says that the destination comes, which it does when the app has chosen.
unsafe extern "C" fn on_decide(download: Ptr, name: Str, id: Ptr) -> c_int {
    callback(0, |gtk| {
        let Some(running) = find(gtk, id) else {
            return 0;
        };
        let w = &api().webkit;
        // SAFETY: WebKit passes a live download and a string.
        let (name, total) = unsafe {
            let response = (w.webkit_download_get_response)(download);
            let total = if response.is_null() {
                0
            } else {
                (w.webkit_uri_response_get_content_length)(response)
            };
            (text(name), total)
        };
        let request = {
            let mut now = running.now.borrow_mut();
            now.total = (total > 0).then_some(total);
            DownloadRequest {
                id: now.id,
                view: now.view,
                url: now.url.clone(),
                name,
            }
        };
        let (handle, id) = (gtk.handle.clone(), id as usize as u64);
        gtk.downloads.place(request, move |place| {
            handle.post(move |_| {
                let gtk = super::current();
                let running = gtk.engine_downloads.borrow().get(&id).cloned();
                // It may have ended before the user chose.
                if let Some(running) = running {
                    gtk.go_on(&running, place);
                }
            });
        });
        1
    })
}

unsafe extern "C" fn on_data(_: Ptr, _: u64, id: Ptr) {
    callback((), |gtk| {
        let Some(running) = find(gtk, id) else { return };
        let early = running.now.borrow().path.as_os_str().is_empty();
        let recent = running.told.get().is_some_and(|t| t.elapsed() < TELL_EVERY);
        if !early && !recent {
            running.told.set(Some(Instant::now()));
            running.tell(gtk, DownloadState::Progress, String::new());
        }
    });
}

unsafe extern "C" fn on_failed(_: Ptr, error: Ptr, id: Ptr) {
    callback((), |gtk| {
        let Some(running) = find(gtk, id) else { return };
        // SAFETY: WebKit passes an error that lives, or none.
        let (code, message) = unsafe {
            error
                .cast::<GError>()
                .as_ref()
                .map_or((0, String::new()), |e| (e.code, text(e.message)))
        };
        running.failed.set(true);
        if code == CANCELLED {
            running.tell(gtk, DownloadState::Cancelled, String::new());
        } else {
            running.tell(gtk, DownloadState::Failed, message);
        }
    });
}

/// Comes after a failure too.
unsafe extern "C" fn on_finished(_: Ptr, id: Ptr) {
    callback((), |gtk| {
        let id = id as usize as u64;
        let ended = gtk.engine_downloads.borrow_mut().remove(&id);
        if let Some(running) = ended.filter(|r| !r.failed.get()) {
            running.tell(gtk, DownloadState::Completed, String::new());
        }
    });
}

impl Gtk {
    /// Writes a download to its place, or cancels it.
    fn go_on(&self, running: &Running, place: Option<PathBuf>) {
        let Some(place) = place.filter(|p| p.is_absolute()) else {
            running.cancel();
            return;
        };
        let w = &api().webkit;
        let to = cstr(&place.to_string_lossy());
        running.now.borrow_mut().path = place;
        // SAFETY: the download is held by its reference; WebKit copies the
        // path. The app has asked whether the file may be replaced.
        unsafe {
            (w.webkit_download_set_allow_overwrite)(running.object.0, 1);
            (w.webkit_download_set_destination)(running.object.0, to.as_ptr());
        }
        running.tell(self, DownloadState::Started, String::new());
    }

    /// Fetches a file of the app origin, by the name its link gives it.
    fn fetch(&self, view: ViewRef, widget: Ptr, url: String) {
        let js = find_name(&url);
        let downloads = self.downloads.clone();
        let named = move |name: String| {
            if let Some(target) = origin::route(&url).map(str::to_owned) {
                downloads.start(view, url, &target, name);
            }
        };
        if widget == NULL {
            named(String::new());
        } else {
            ask(widget, &js, Some(Box::new(named)));
        }
    }

    pub fn stop_download(&self, id: u64) -> bool {
        if self.downloads.cancel(id) {
            return true;
        }
        let running = self.engine_downloads.borrow().get(&id).cloned();
        match running.filter(|r| !r.failed.get()) {
            Some(running) => {
                running.cancel();
                true
            }
            None => false,
        }
    }

    /// Turns a page that wants to be a file, or that WebKit cannot show, into
    /// a download. Whether it was one.
    pub fn download_response(&self, view: ViewRef, decision: Ptr) -> bool {
        let w = &api().webkit;
        // SAFETY: WebKit passes a decision about a response, which owns the
        // rest.
        let (url, file) = unsafe {
            let request = (w.webkit_response_policy_decision_get_request)(decision);
            let response = (w.webkit_response_policy_decision_get_response)(decision);
            if request.is_null() || response.is_null() {
                return false;
            }
            let named = !(w.webkit_uri_response_get_suggested_filename)(response).is_null();
            let shown = (w.webkit_response_policy_decision_is_mime_type_supported)(decision) != 0;
            (
                text((w.webkit_uri_request_get_uri)(request)),
                named || !shown,
            )
        };
        let Some(target) = origin::route(&url).map(str::to_owned).filter(|_| file) else {
            return false;
        };
        // SAFETY: the decision is still open.
        unsafe { (w.webkit_policy_decision_ignore)(decision) };
        self.downloads.start(view, url, &target, String::new());
        true
    }
}
