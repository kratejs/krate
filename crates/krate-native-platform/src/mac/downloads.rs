//! Downloads of WebKit: documents a page made and addresses a page names in a
//! link. Those of the app origin are fetched by [`crate::download`].

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_foundation::{
    NSError, NSObject, NSObjectProtocol, NSProgressReporting, NSString, NSURL, NSURLResponse,
};
use objc2_web_kit::{WKDownload, WKDownloadDelegate};

use super::{Mac, callback};
use crate::download::{Download, DownloadRequest, DownloadState, find_name};
use crate::main_only::MainOnly;
use crate::toolkit::{Core, Native};
use crate::{Event, ViewRef, origin};

/// `NSURLErrorCancelled`.
const CANCELLED: isize = -999;
/// WebKit does not tell of progress, so it is looked at.
const LOOK_EVERY: Duration = Duration::from_millis(150);

struct Running {
    object: Retained<WKDownload>,
    now: RefCell<Download>,
}

impl Running {
    fn tell(&self, core: &Core<Mac>, state: DownloadState, error: String) {
        let received = self.object.progress().completedUnitCount();
        let told = {
            let mut now = self.now.borrow_mut();
            (now.state, now.error) = (state, error);
            now.received = u64::try_from(received).unwrap_or(0);
            if state == DownloadState::Completed {
                now.received = now.total.unwrap_or(now.received);
            }
            now.clone()
        };
        core.emit(Event::Download(told));
    }
}

#[derive(Default)]
pub struct Table {
    all: RefCell<Vec<Rc<Running>>>,
    delegate: RefCell<Option<Retained<Delegate>>>,
    looking: Cell<bool>,
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KrateDownloadDelegate"]
    pub struct Delegate;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the methods have the types of the protocol.
    unsafe impl WKDownloadDelegate for Delegate {
        #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
        fn decide(
            &self,
            download: &WKDownload,
            response: &NSURLResponse,
            name: &NSString,
            done: &DynBlock<dyn Fn(*mut NSURL)>,
        ) {
            // WebKit ends the program when nobody calls the block.
            let asked = callback(false, |core| {
                on_decide(core, download, response, name, done)
            });
            if !asked {
                done.call((std::ptr::null_mut(),));
            }
        }

        #[unsafe(method(downloadDidFinish:))]
        fn did_finish(&self, download: &WKDownload) {
            callback((), |core| {
                if let Some(running) = core.native.downloads.take(download) {
                    running.tell(core, DownloadState::Completed, String::new());
                }
            });
        }

        #[unsafe(method(download:didFailWithError:resumeData:))]
        fn did_fail(
            &self,
            download: &WKDownload,
            error: &NSError,
            _: Option<&objc2_foundation::NSData>,
        ) {
            callback((), |core| {
                let Some(running) = core.native.downloads.take(download) else {
                    return;
                };
                if error.code() == CANCELLED {
                    running.tell(core, DownloadState::Cancelled, String::new());
                } else {
                    let why = error.localizedDescription().to_string();
                    running.tell(core, DownloadState::Failed, why);
                }
            });
        }
    }
);

impl Table {
    fn find(&self, wanted: impl Fn(&Running) -> bool) -> Option<Rc<Running>> {
        self.all.borrow().iter().find(|r| wanted(r)).cloned()
    }

    fn take(&self, download: &WKDownload) -> Option<Rc<Running>> {
        let mut all = self.all.borrow_mut();
        let at = all.iter().position(|r| is(r, download))?;
        Some(all.swap_remove(at))
    }

    /// Forgets a download, so that what WebKit still tells of it is not heard.
    fn refuse(&self, id: u64) -> Option<Rc<Running>> {
        let mut all = self.all.borrow_mut();
        let at = all.iter().position(|r| r.now.borrow().id == id)?;
        Some(all.swap_remove(at))
    }

    fn delegate(&self, mtm: MainThreadMarker) -> Retained<Delegate> {
        let mut delegate = self.delegate.borrow_mut();
        delegate
            .get_or_insert_with(|| {
                // SAFETY: the initializer of NSObject.
                unsafe { msg_send![Delegate::alloc(mtm), init] }
            })
            .clone()
    }
}

fn is(running: &Running, download: &WKDownload) -> bool {
    std::ptr::eq(&raw const *running.object, download)
}

/// WebKit has made a download of a navigation.
pub fn started(core: &Core<Mac>, view: ViewRef, download: &WKDownload) {
    let native = &core.native;
    let delegate = native.downloads.delegate(native.mtm);
    // SAFETY: called on the main thread; the delegate lives as long as the
    // app.
    let url = unsafe {
        download.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        let request = download.originalRequest();
        request.and_then(|r| r.URL()?.absoluteString())
    };
    let running = Running {
        object: retained(download),
        now: RefCell::new(Download {
            id: core.downloads.next_id(),
            view: Some(view),
            url: url.map(|u| u.to_string()).unwrap_or_default(),
            path: PathBuf::new(),
            state: DownloadState::Started,
            received: 0,
            total: None,
            error: String::new(),
        }),
    };
    native.downloads.all.borrow_mut().push(Rc::new(running));
}

fn retained(download: &WKDownload) -> Retained<WKDownload> {
    use objc2::Message;
    download.retain()
}

fn on_decide(
    core: &Core<Mac>,
    download: &WKDownload,
    response: &NSURLResponse,
    name: &NSString,
    done: &DynBlock<dyn Fn(*mut NSURL)>,
) -> bool {
    let Some(running) = core.native.downloads.find(|r| is(r, download)) else {
        return false;
    };
    let request = {
        let mut now = running.now.borrow_mut();
        let total = u64::try_from(response.expectedContentLength()).ok();
        now.total = total.filter(|t| *t > 0);
        DownloadRequest {
            id: now.id,
            view: now.view,
            url: now.url.clone(),
            name: name.to_string(),
        }
    };
    let (handle, id) = (core.handle.clone(), request.id);
    let done = MainOnly::new(done.copy(), handle.clone());
    core.downloads.place(request, move |place| {
        handle.post(move |_| {
            let Some(done) = done.take() else { return };
            let core = Mac::current();
            let running = core.native.downloads.find(|r| r.now.borrow().id == id);
            let place = place.filter(|p| p.is_absolute());
            let (Some(running), Some(place)) = (running, place) else {
                // WebKit tells that a file was canceled, but not a blob.
                let refused = core.native.downloads.refuse(id);
                done.call((std::ptr::null_mut(),));
                if let Some(running) = refused {
                    running.tell(&core, DownloadState::Cancelled, String::new());
                }
                return;
            };
            let url = file_url(&place);
            running.now.borrow_mut().path = place;
            done.call((Retained::as_ptr(&url).cast_mut(),));
            running.tell(&core, DownloadState::Started, String::new());
            look(&core);
        });
    });
    true
}

fn file_url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

/// Tells the progress of what is written, until nothing is.
fn look(core: &Core<Mac>) {
    if core.native.downloads.looking.replace(true) {
        return;
    }
    let handle = core.handle.clone();
    core.options.runtime.spawn(async move {
        loop {
            tokio::time::sleep(LOOK_EVERY).await;
            let more = handle.call(|_| {
                let core = Mac::current();
                let all = core.native.downloads.all.borrow().clone();
                for running in &all {
                    if !running.now.borrow().path.as_os_str().is_empty() {
                        running.tell(&core, DownloadState::Progress, String::new());
                    }
                }
                core.native.downloads.looking.set(!all.is_empty());
                !all.is_empty()
            });
            if !more.await.unwrap_or(false) {
                return;
            }
        }
    });
}

/// Fetches a file of the app origin. A link gives it a name; a page that turned
/// out to be a file has none.
pub fn fetch(core: &Rc<Core<Mac>>, view: ViewRef, url: String, linked: bool) {
    let Some(target) = origin::route(&url).map(str::to_owned) else {
        return;
    };
    let downloads = core.downloads.clone();
    let js = find_name(&url);
    let named = move |name: String| downloads.start(view, url, &target, name);
    match core
        .view(view)
        .ok()
        .and_then(|(_, v)| v.webview())
        .filter(|_| linked)
    {
        Some(webview) => webview.run(&js, Some(Box::new(named))),
        None => named(String::new()),
    }
}

impl Mac {
    pub fn cancel_running(&self, id: u64) -> bool {
        let Some(running) = self.downloads.find(|r| r.now.borrow().id == id) else {
            return false;
        };
        // SAFETY: called on the main thread. The delegate hears of it.
        unsafe { running.object.cancel(None) };
        true
    }
}
