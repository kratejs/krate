//! Downloads of WebView2, which also serves the app origin: that is an https
//! address to it like any other.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE,
    COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED, COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED,
    COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS, COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED,
    ICoreWebView2, ICoreWebView2_4, ICoreWebView2Deferral, ICoreWebView2DownloadOperation,
    ICoreWebView2DownloadStartingEventArgs,
};
use webview2_com::{
    BytesReceivedChangedEventHandler, DownloadStartingEventHandler, StateChangedEventHandler,
};
use windows::core::{HSTRING, Interface, Result as ComResult};

use super::webview::text;
use super::{Win, com};
use crate::download::{Download, DownloadRequest, DownloadState, TELL_EVERY};
use crate::main_only::MainOnly;
use crate::toolkit::{Core, Native};
use crate::{Event, ViewRef};

struct Running {
    operation: ICoreWebView2DownloadOperation,
    now: RefCell<Download>,
    told: Cell<Option<Instant>>,
    /// The app does not want it, or not any more.
    refused: Cell<bool>,
}

#[derive(Default)]
pub struct Table(RefCell<HashMap<u64, Rc<Running>>>);

impl Running {
    fn tell(&self, core: &Core<Win>, state: DownloadState, error: String) {
        let mut received = 0;
        // SAFETY: the number is written by the call.
        let _ = unsafe { self.operation.BytesReceived(&raw mut received) };
        let told = {
            let mut now = self.now.borrow_mut();
            (now.state, now.error) = (state, error);
            now.received = u64::try_from(received).unwrap_or(0);
            now.clone()
        };
        core.emit(Event::Download(told));
    }
}

/// An older runtime shows its own list of downloads.
pub fn watch(page: &ICoreWebView2, view: ViewRef) -> ComResult<()> {
    let Ok(page) = page.cast::<ICoreWebView2_4>() else {
        return Ok(());
    };
    let starting = move |_, args: Option<ICoreWebView2DownloadStartingEventArgs>| {
        com(|core| args.map_or(Ok(()), |args| on_starting(core, view, args)))
    };
    let starting = DownloadStartingEventHandler::create(Box::new(starting));
    let mut token = 0;
    // SAFETY: called on the main thread; the token is not needed again.
    unsafe { page.add_DownloadStarting(&starting, &raw mut token) }
}

fn on_starting(
    core: &Rc<Core<Win>>,
    view: ViewRef,
    args: ICoreWebView2DownloadStartingEventArgs,
) -> ComResult<()> {
    let mut total = 0;
    // SAFETY: called on the main thread with live arguments.
    let (operation, deferral) = unsafe {
        let operation = args.DownloadOperation()?;
        let _ = operation.TotalBytesToReceive(&raw mut total);
        // No list of the engine, and time for the user to choose.
        args.SetHandled(true)?;
        (operation, args.GetDeferral()?)
    };
    let id = core.downloads.next_id();
    // SAFETY: as above.
    let (url, path) = unsafe { (text(|p| operation.Uri(p)), text(|p| args.ResultFilePath(p))) };
    let name = path.rsplit(['\\', '/']).next().unwrap_or_default();
    let request = DownloadRequest {
        id,
        view: Some(view),
        url: url.clone(),
        name: name.to_owned(),
    };
    let running = Rc::new(Running {
        operation,
        now: RefCell::new(Download {
            id,
            view: Some(view),
            url,
            path: PathBuf::new(),
            state: DownloadState::Started,
            received: 0,
            total: u64::try_from(total).ok().filter(|t| *t > 0),
            error: String::new(),
        }),
        told: Cell::new(None),
        refused: Cell::new(false),
    });
    core.native.downloads.0.borrow_mut().insert(id, running);
    let handle = core.handle.clone();
    let held = MainOnly::new((args, deferral), handle.clone());
    core.downloads.place(request, move |place| {
        handle.post(move |_| {
            if let Some((args, deferral)) = held.take()
                && let Err(e) = go_on(&Win::current(), id, place, &args, &deferral)
            {
                eprintln!("krate: a download could not go on: {}", e.message());
            }
        });
    });
    Ok(())
}

/// Writes a download to its place, or cancels it.
fn go_on(
    core: &Core<Win>,
    id: u64,
    place: Option<PathBuf>,
    args: &ICoreWebView2DownloadStartingEventArgs,
    deferral: &ICoreWebView2Deferral,
) -> ComResult<()> {
    let running = core.native.downloads.0.borrow().get(&id).cloned();
    let Some(running) = running else {
        // SAFETY: called on the main thread.
        return unsafe { deferral.Complete() };
    };
    let place = place.filter(|p| p.is_absolute() && !running.refused.get());
    let Some(place) = place else {
        core.native.downloads.0.borrow_mut().remove(&id);
        running.tell(core, DownloadState::Cancelled, String::new());
        // SAFETY: as above.
        return unsafe { args.SetCancel(true).and_then(|()| deferral.Complete()) };
    };
    // SAFETY: as above; the path is copied.
    unsafe { args.SetResultFilePath(&HSTRING::from(place.as_os_str()))? };
    running.now.borrow_mut().path = place;
    listen(&running.operation, id)?;
    running.tell(core, DownloadState::Started, String::new());
    // SAFETY: as above.
    unsafe { deferral.Complete() }
}

fn listen(operation: &ICoreWebView2DownloadOperation, id: u64) -> ComResult<()> {
    let find = move |core: &Core<Win>| core.native.downloads.0.borrow().get(&id).cloned();
    let more = BytesReceivedChangedEventHandler::create(Box::new(move |_, _| {
        com(|core| {
            if let Some(running) = find(core)
                && running.told.get().is_none_or(|t| t.elapsed() >= TELL_EVERY)
            {
                running.told.set(Some(Instant::now()));
                running.tell(core, DownloadState::Progress, String::new());
            }
            Ok(())
        })
    }));
    let changed = StateChangedEventHandler::create(Box::new(move |_, _| {
        com(|core| {
            let Some(running) = find(core) else {
                return Ok(());
            };
            let mut state = COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS;
            let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE;
            // SAFETY: the values are written by the calls.
            unsafe {
                running.operation.State(&raw mut state)?;
                running.operation.InterruptReason(&raw mut reason)?;
            }
            let (state, error) = match state {
                COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => (DownloadState::Completed, String::new()),
                COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED
                    if running.refused.get()
                        || reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED =>
                {
                    (DownloadState::Cancelled, String::new())
                }
                COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => (
                    DownloadState::Failed,
                    format!("the download was interrupted (reason {})", reason.0),
                ),
                _ => return Ok(()),
            };
            core.native.downloads.0.borrow_mut().remove(&id);
            running.tell(core, state, error);
            Ok(())
        })
    }));
    let mut token = 0;
    // SAFETY: called on the main thread; the tokens are not needed again.
    unsafe {
        operation.add_BytesReceivedChanged(&more, &raw mut token)?;
        operation.add_StateChanged(&changed, &raw mut token)
    }
}

impl Win {
    pub fn cancel_running(&self, id: u64) -> bool {
        let running = self.downloads.0.borrow().get(&id).cloned();
        let Some(running) = running else {
            return false;
        };
        running.refused.set(true);
        // SAFETY: called on the main thread. One without a place yet is
        // canceled when it gets that.
        let _ = unsafe { running.operation.Cancel() };
        true
    }
}
