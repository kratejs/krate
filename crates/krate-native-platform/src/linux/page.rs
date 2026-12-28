//! Printing, finding text, zoom and pictures with WebKitGTK.

use std::cell::{Cell, RefCell};
use std::ffi::{c_int, c_uint, c_void};
use std::path::Path;
use std::rc::Rc;

use super::ffi::{Ptr, Str, cstr, text};
use super::snapshot::{self, Region};
use super::window::View;
use super::{Gtk, Owned, api, callback, connect, connect_boxed};
use crate::clipboard::file_uri;
use crate::dialog::Answer;
use crate::page::{FindOptions, PdfOptions, Search, ZoomKey};
use crate::{Error, Event, Picture, Result, ViewRef};

/// `GDK_CONTROL_MASK`, and the other keys that make it another shortcut: Alt,
/// Super and Meta.
const CONTROL: c_uint = 1 << 2;
const OTHERS: c_uint = 1 << 3 | 1 << 26 | 1 << 28;

/// Bits of `WebKitFindOptions`.
const ANY_CASE: u32 = 1;
const BACKWARDS: u32 = 1 << 3;
const WRAP: u32 = 1 << 4;

/// `GTK_UNIT_INCH`.
const INCH: c_int = 2;
const LANDSCAPE: c_int = 1;

/// What the page area keeps of one view.
#[derive(Default)]
pub struct PageControls {
    /// Set again when the webview comes back.
    zoom: Cell<Option<f64>>,
    search: RefCell<Search>,
    searched: Cell<bool>,
}

fn zoom_key(key: c_uint) -> Option<ZoomKey> {
    match key {
        // Plus, equals and the plus of the keypad.
        0x2b | 0x3d | 0xffab => Some(ZoomKey::In),
        // Minus, underscore and the minus of the keypad.
        0x2d | 0x5f | 0xffad => Some(ZoomKey::Out),
        // Zero, and that of the keypad with and without its lock.
        0x30 | 0xffb0 | 0xff9e => Some(ZoomKey::Reset),
        _ => None,
    }
}

/// Watches the zoom keys of a new webview, which starts with the zoom the view
/// had.
pub fn watch(view: &View) {
    connect(
        view.widget(),
        "key-press-event",
        on_key as *const c_void,
        view.id.0,
    );
    view.page.searched.set(false);
    if let Some(zoom) = view.page.zoom.get() {
        view.zoom_to(zoom);
    }
}

unsafe extern "C" fn on_key(_: Ptr, event: Ptr, view: Ptr) -> c_int {
    callback(0, |gtk| {
        let (mut state, mut key) = (0, 0);
        // SAFETY: GTK passes a live event; the calls write the numbers.
        unsafe {
            (api().gdk.gdk_event_get_state)(event, &raw mut state);
            (api().gdk.gdk_event_get_keyval)(event, &raw mut key);
        }
        if state & CONTROL == 0 || state & OTHERS != 0 {
            return 0;
        }
        let view = gtk.live_view(ViewRef(view as usize as u64));
        let (Some(key), Ok(view)) = (zoom_key(key), view) else {
            return 0;
        };
        view.zoom_to(key.from(view.zoom()));
        1
    })
}

impl View {
    pub fn zoom(&self) -> f64 {
        // SAFETY: the webview is alive.
        unsafe { (api().webkit.webkit_web_view_get_zoom_level)(self.widget()) }
    }

    fn zoom_to(&self, zoom: f64) {
        self.page.zoom.set(Some(zoom));
        // SAFETY: as above.
        unsafe { (api().webkit.webkit_web_view_set_zoom_level)(self.widget(), zoom) };
    }

    /// Its find controller. Made for the first search: one that is there when
    /// the page loads changes when that happens.
    fn finder(&self) -> Ptr {
        // SAFETY: the webview is alive and owns it.
        let finder = unsafe { (api().webkit.webkit_web_view_get_find_controller)(self.widget()) };
        if !self.page.searched.replace(true) {
            connect(finder, "found-text", on_found as *const c_void, self.id.0);
            connect(
                finder,
                "failed-to-find-text",
                on_not_found as *const c_void,
                self.id.0,
            );
        }
        finder
    }
}

fn found(view: Ptr, total: u32) {
    callback((), |gtk| {
        if let Ok((_, view)) = gtk.view(ViewRef(view as usize as u64)) {
            let event = view.page.search.borrow_mut().found(view.id, total);
            gtk.emit(Event::Find(event));
        }
    });
}

unsafe extern "C" fn on_found(_: Ptr, total: c_uint, view: Ptr) {
    found(view, total);
}

unsafe extern "C" fn on_not_found(_: Ptr, view: Ptr) {
    found(view, 0);
}

/// A print job that runs, and who waits for it.
struct Job {
    answer: Cell<Option<Answer<Result<()>>>>,
    /// The settings of the webview, and whether it printed backgrounds before.
    settings: Owned,
    backgrounds: c_int,
}

impl Job {
    fn end(&self, end: Result<()>) {
        let Some(answer) = self.answer.take() else {
            return;
        };
        let w = &api().webkit;
        // SAFETY: held by the reference.
        unsafe {
            (w.webkit_settings_set_print_backgrounds)(self.settings.0, self.backgrounds);
        }
        callback((), |_| answer(end));
    }
}

unsafe extern "C" fn on_printed(_: Ptr, job: *const Rc<Job>) {
    // SAFETY: the connection owns it.
    unsafe { &*job }.end(Ok(()));
}

unsafe extern "C" fn on_not_printed(_: Ptr, error: Ptr, job: *const Rc<Job>) {
    // SAFETY: a live GError, whose message follows two numbers.
    let mut why = unsafe { text(error.cast::<u8>().add(8).cast::<Str>().read()) };
    if why.contains("Printer not found") {
        why += " (GTK needs its file print backend, libprintbackend-file, to print to a PDF)";
    }
    // SAFETY: as above.
    unsafe { &*job }.end(Err(Error::failed(format!("printing failed: {why}"))));
}

/// The settings of GTK that write a PDF file.
fn to_file(path: &Path) -> Option<Owned> {
    let g = &api().gtk;
    // SAFETY: the strings are copied.
    unsafe {
        let settings = Owned::new((g.gtk_print_settings_new)())?;
        for (key, value) in [
            (c"printer", "Print to File"),
            (c"output-file-format", "pdf"),
            (c"output-uri", &file_uri(path)),
        ] {
            (g.gtk_print_settings_set)(settings.0, key.as_ptr(), cstr(value).as_ptr());
        }
        Some(settings)
    }
}

fn page_setup(o: &PdfOptions) -> Option<Owned> {
    let g = &api().gtk;
    // SAFETY: the setup copies the paper.
    unsafe {
        let setup = Owned::new((g.gtk_page_setup_new)())?;
        let name = c"krate".as_ptr();
        let paper = (g.gtk_paper_size_new_custom)(name, name, o.width, o.height, INCH);
        (g.gtk_page_setup_set_paper_size)(setup.0, paper);
        (g.gtk_paper_size_free)(paper);
        if o.landscape {
            (g.gtk_page_setup_set_orientation)(setup.0, LANDSCAPE);
        }
        let m = &o.margins;
        (g.gtk_page_setup_set_top_margin)(setup.0, m.top, INCH);
        (g.gtk_page_setup_set_right_margin)(setup.0, m.right, INCH);
        (g.gtk_page_setup_set_bottom_margin)(setup.0, m.bottom, INCH);
        (g.gtk_page_setup_set_left_margin)(setup.0, m.left, INCH);
        Some(setup)
    }
}

impl Gtk {
    pub fn page_zoom(&self, view: ViewRef) -> Result<f64> {
        Ok(self.live_view(view)?.zoom())
    }

    pub fn zoom_page(&self, view: ViewRef, zoom: f64) -> Result<()> {
        self.live_view(view)?.zoom_to(zoom);
        Ok(())
    }

    pub fn find_text(&self, view: ViewRef, text: &str, o: FindOptions) -> Result<()> {
        let view = self.live_view(view)?;
        let (w, finder) = (&api().webkit, view.finder());
        let goes_on = view.page.search.borrow_mut().start(text, o);
        // SAFETY: the webview owns the controller; the text is copied.
        unsafe {
            match (goes_on, o.backward) {
                (true, true) => (w.webkit_find_controller_search_previous)(finder),
                (true, false) => (w.webkit_find_controller_search_next)(finder),
                (false, _) => {
                    let mut how = 0;
                    for (bit, on) in [
                        (ANY_CASE, !o.match_case),
                        (BACKWARDS, o.backward),
                        (WRAP, !o.no_wrap),
                    ] {
                        how |= if on { bit } else { 0 };
                    }
                    (w.webkit_find_controller_search)(finder, cstr(text).as_ptr(), how, u32::MAX);
                }
            }
        }
        Ok(())
    }

    pub fn end_find(&self, view: ViewRef) -> Result<()> {
        let view = self.live_view(view)?;
        view.page.search.take();
        // SAFETY: as above.
        unsafe { (api().webkit.webkit_find_controller_search_finish)(view.finder()) };
        Ok(())
    }

    pub fn capture_page(
        &self,
        view: ViewRef,
        whole: bool,
        answer: Answer<Result<Picture>>,
    ) -> Result<()> {
        let view = self.live_view(view)?;
        let region = if whole {
            Region::Whole
        } else {
            Region::Visible
        };
        snapshot::take(view.widget(), region, move |picture| {
            answer(picture.map(Picture::of_pixels));
        });
        Ok(())
    }

    pub fn print_file(
        &self,
        view: ViewRef,
        o: &PdfOptions,
        to: &Path,
        answer: Answer<Result<()>>,
    ) -> Result<()> {
        let view = self.live_view(view)?;
        let failed = || Error::failed("GTK could not set the printing up");
        let (settings, setup) = (
            to_file(to).ok_or_else(failed)?,
            page_setup(o).ok_or_else(failed)?,
        );
        let w = &api().webkit;
        // SAFETY: the webview is alive and owns its settings. The operation
        // holds what it is given, and itself while it runs.
        unsafe {
            let job = Owned::new((w.webkit_print_operation_new)(view.widget()));
            let job = job.ok_or_else(failed)?;
            (w.webkit_print_operation_set_print_settings)(job.0, settings.0);
            (w.webkit_print_operation_set_page_setup)(job.0, setup.0);
            let of_view = Owned::share((w.webkit_web_view_get_settings)(view.widget()));
            let backgrounds = (w.webkit_settings_get_print_backgrounds)(of_view.0);
            (w.webkit_settings_set_print_backgrounds)(of_view.0, c_int::from(o.backgrounds));
            let waiting = Rc::new(Job {
                answer: Cell::new(Some(answer)),
                settings: of_view,
                backgrounds,
            });
            connect_boxed(
                job.0,
                c"finished",
                on_printed as *const c_void,
                waiting.clone(),
            );
            connect_boxed(job.0, c"failed", on_not_printed as *const c_void, waiting);
            (w.webkit_print_operation_print)(job.0);
        }
        Ok(())
    }

    /// Shows the print dialog. It runs a loop of its own until it is closed,
    /// so it waits for its turn in the queue.
    pub fn show_print_dialog(&self, view: ViewRef) -> Result<()> {
        self.live_view(view)?;
        self.handle.post(move |_| {
            let gtk = super::current();
            let Ok((window, view)) = gtk.view(view) else {
                return;
            };
            if view.widget().is_null() {
                return;
            }
            let w = &api().webkit;
            // SAFETY: the window and the webview are alive.
            unsafe {
                let job = Owned::new((w.webkit_print_operation_new)(view.widget()));
                if let Some(job) = job {
                    (w.webkit_print_operation_run_dialog)(job.0, window.widget);
                }
            }
        });
        Ok(())
    }
}
