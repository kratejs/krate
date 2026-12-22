//! Printing, finding text, zoom and pictures with WebKit.

use std::cell::OnceCell;
use std::ffi::c_void;
use std::path::Path;
use std::rc::Rc;

use block2::RcBlock;
use bytes::Bytes;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSPaperOrientation, NSPrintInfo,
    NSPrintJobSavingURL, NSPrintOperation, NSPrintSaveJob, NSView,
};
use objc2_foundation::{NSDictionary, NSError, NSObject, NSPoint, NSRect, NSSize, NSString, NSURL};
use objc2_web_kit::{WKFindConfiguration, WKFindResult, WKPreferences, WKSnapshotConfiguration};

use super::webview::Webview;
use super::window::MacWindow;
use super::{Mac, callback};
use crate::AppHandle;
use crate::dialog::Answer;
use crate::main_only::MainOnly;
use crate::page::{FindOptions, PdfOptions, ZoomKey, count_script};
use crate::toolkit::{Core, Found, Native};
use crate::{Error, Result};

/// Points in an inch.
const POINTS: f64 = 72.0;

/// Who waits for a print job, and the setting it changed.
struct Waiting {
    answer: Answer<Result<()>>,
    backgrounds: Option<(Retained<WKPreferences>, bool)>,
}

/// It goes to AppKit and comes back on the thread that printed.
struct Job {
    waiting: MainOnly<Waiting>,
    handle: AppHandle,
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KratePrintDelegate"]
    struct Delegate;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for Delegate {}

    impl Delegate {
        #[unsafe(method(printOperationDidRun:success:contextInfo:))]
        fn did_run(&self, _: &NSPrintOperation, printed: bool, waiting: *mut c_void) {
            // SAFETY: `print_file` made it, and AppKit calls this once.
            let Job { waiting, handle } = *unsafe { Box::from_raw(waiting.cast::<Job>()) };
            handle.post(move |_| {
                let Some(waiting) = waiting.take() else {
                    return;
                };
                if let Some((preferences, before)) = &waiting.backgrounds {
                    print_backgrounds(preferences, *before);
                }
                let failed = || Error::failed("the print operation failed");
                (waiting.answer)(printed.then_some(()).ok_or_else(failed));
            });
        }
    }
);

thread_local! {
    static DELEGATE: OnceCell<Retained<Delegate>> = const { OnceCell::new() };
}

fn delegate(mtm: MainThreadMarker) -> Retained<Delegate> {
    DELEGATE.with(|d| {
        // SAFETY: the initializer of NSObject.
        d.get_or_init(|| unsafe { msg_send![Delegate::alloc(mtm), init] })
            .clone()
    })
}

/// Whether pages print their backgrounds, which only a private setting says.
/// Returns what it was.
fn print_backgrounds(preferences: &WKPreferences, on: bool) -> Option<bool> {
    if !preferences.respondsToSelector(sel!(_setShouldPrintBackgrounds:)) {
        return None;
    }
    // SAFETY: the selector is there, and takes and gives a BOOL.
    unsafe {
        let before: bool = msg_send![preferences, _shouldPrintBackgrounds];
        let () = msg_send![preferences, _setShouldPrintBackgrounds: on];
        Some(before)
    }
}

fn png_of(image: &NSImage) -> Option<Bytes> {
    let rep = NSBitmapImageRep::imageRepWithData(&*image.TIFFRepresentation()?)?;
    let none = NSDictionary::new();
    // SAFETY: no properties are given.
    let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &none) };
    png.map(|d| Bytes::from(d.to_vec()))
}

fn rect(width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height))
}

impl Webview {
    pub fn zoom(&self) -> f64 {
        // SAFETY: called on the main thread, like everything here.
        unsafe { self.web.pageZoom() }
    }

    pub fn zoom_to(&self, zoom: f64) {
        // SAFETY: as above.
        unsafe { self.web.setPageZoom(zoom) };
    }

    /// WebKit says only whether there is a match, so a new search counts them
    /// in the text of the page.
    pub fn find(
        self: &Rc<Self>,
        mtm: MainThreadMarker,
        text: &str,
        o: FindOptions,
        fresh: bool,
        found: Found,
    ) {
        let (this, count) = (self.clone(), count_script(text, o.match_case));
        let found = std::cell::Cell::new(Some(found));
        let done = RcBlock::new(move |result: std::ptr::NonNull<WKFindResult>| {
            let Some(found) = found.take() else { return };
            // SAFETY: WebKit passes a live result.
            let any = unsafe { result.as_ref().matchFound() };
            if !any || !fresh {
                // One that goes on knows its number.
                callback((), |_| found(u32::from(any)));
                return;
            }
            // The engine may see one that the text does not show.
            let counted = move |n: String| found(n.parse().unwrap_or(1).max(1));
            this.run(&count, Some(Box::new(counted)));
        });
        // SAFETY: as above; WebKit copies the block.
        unsafe {
            let how = WKFindConfiguration::new(mtm);
            how.setBackwards(o.backward);
            how.setCaseSensitive(o.match_case);
            how.setWraps(!o.no_wrap);
            self.web.findString_withConfiguration_completionHandler(
                &NSString::from_str(text),
                Some(&how),
                &done,
            );
        }
    }

    pub fn capture(&self, mtm: MainThreadMarker, answer: Answer<Result<Bytes>>) {
        let answer = std::cell::Cell::new(Some(answer));
        let done = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
            let Some(answer) = answer.take() else { return };
            // SAFETY: WebKit passes an image or an error.
            let png = match unsafe { (image.as_ref(), error.as_ref()) } {
                (Some(image), _) => png_of(image)
                    .ok_or_else(|| Error::failed("the picture of the page cannot be a PNG")),
                (None, Some(e)) => Err(Error::failed(e.localizedDescription().to_string())),
                (None, None) => Err(Error::failed("WebKit made no picture of the page")),
            };
            callback((), |_| answer(png));
        });
        // SAFETY: as above.
        unsafe {
            let how = WKSnapshotConfiguration::new(mtm);
            self.web
                .takeSnapshotWithConfiguration_completionHandler(Some(&how), &done);
        }
    }

    pub fn print_dialog(&self, window: &MacWindow) {
        let none = std::ptr::null_mut();
        // SAFETY: as above; nobody is told of the end.
        unsafe {
            let job = self
                .web
                .printOperationWithPrintInfo(&NSPrintInfo::sharedPrintInfo());
            if let Some(view) = job.view() {
                view.setFrame(self.web.bounds());
            }
            job.runOperationModalForWindow_delegate_didRunSelector_contextInfo(
                &window.frame,
                None,
                None,
                none,
            );
        }
    }

    pub fn print_file(
        &self,
        mtm: MainThreadMarker,
        window: &MacWindow,
        o: &PdfOptions,
        to: &Path,
        answer: Answer<Result<()>>,
    ) {
        let (width, height) = o.sheet();
        let m = &o.margins;
        let info = NSPrintInfo::new();
        if o.landscape {
            info.setOrientation(NSPaperOrientation::Landscape);
        }
        info.setPaperSize(NSSize::new(width * POINTS, height * POINTS));
        info.setTopMargin(m.top * POINTS);
        info.setRightMargin(m.right * POINTS);
        info.setBottomMargin(m.bottom * POINTS);
        info.setLeftMargin(m.left * POINTS);
        info.setHorizontallyCentered(false);
        info.setVerticallyCentered(false);
        let url = NSURL::fileURLWithPath(&NSString::from_str(&to.to_string_lossy()));
        // SAFETY: as above. The key takes a URL, and the waiting box is freed
        // by the delegate, which is told once.
        unsafe {
            info.setJobDisposition(NSPrintSaveJob);
            let url: &AnyObject = &url;
            info.dictionary().insert(NSPrintJobSavingURL, url);
            let preferences = self.web.configuration().preferences();
            let before = print_backgrounds(&preferences, o.backgrounds);
            let job = self.web.printOperationWithPrintInfo(&info);
            job.setShowsPrintPanel(false);
            job.setShowsProgressPanel(false);
            // The page is laid out for the frame of this view, which is empty.
            if let Some(view) = job.view() {
                view.setFrame(rect(
                    (width - m.left - m.right) * POINTS,
                    (height - m.top - m.bottom) * POINTS,
                ));
            }
            let waiting = Waiting {
                answer,
                backgrounds: before.map(|b| (preferences, b)),
            };
            let handle = Mac::current().handle.clone();
            let waiting = Box::new(Job {
                waiting: MainOnly::new(waiting, handle.clone()),
                handle,
            });
            let delegate = delegate(mtm);
            let delegate: &AnyObject = &delegate;
            job.runOperationModalForWindow_delegate_didRunSelector_contextInfo(
                &window.frame,
                Some(delegate),
                Some(sel!(printOperationDidRun:success:contextInfo:)),
                Box::into_raw(waiting).cast(),
            );
        }
    }

    /// Whether what the keyboard goes to is in this webview.
    fn has_keyboard(&self, window: &MacWindow) -> bool {
        let first = window.frame.firstResponder();
        let first = first.as_deref().and_then(|f| f.downcast_ref::<NSView>());
        first.is_some_and(|f| f.isDescendantOf(&self.web))
    }
}

/// An item of the View menu, which is about the view that has the keyboard.
pub fn zoom_key(core: &Core<Mac>, key: ZoomKey) {
    if let Some(window) = core.native.key_window() {
        core.zoom_key(window, key, |w, v| v.has_keyboard(w));
    }
}
