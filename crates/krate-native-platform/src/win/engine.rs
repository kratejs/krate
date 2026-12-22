//! The DevTools protocol and extensions of WebView2.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;

use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_PROCESS_KIND, COREWEBVIEW2_PROCESS_KIND_GPU, COREWEBVIEW2_PROCESS_KIND_RENDERER,
    ICoreWebView2_13, ICoreWebView2BrowserExtension, ICoreWebView2BrowserExtensionList,
    ICoreWebView2DevToolsProtocolEventReceivedEventArgs,
    ICoreWebView2DevToolsProtocolEventReceiver, ICoreWebView2Environment8, ICoreWebView2Profile7,
};
use webview2_com::{
    BrowserExtensionRemoveCompletedHandler, CallDevToolsProtocolMethodCompletedHandler,
    DevToolsProtocolEventReceivedEventHandler, ProfileAddBrowserExtensionCompletedHandler,
    ProfileGetBrowserExtensionsCompletedHandler,
};
use windows::core::{BOOL, HSTRING, Interface, Result as ComResult};

use super::webview::{Webview, text};
use super::{Win, com, wide};
use crate::dialog::Answer;
use crate::engine::{DevTools, Extension, Extensions};
use crate::memstat::WebProcess;
use crate::toolkit::Native;
use crate::{Error, Result, ViewRef};

/// The events of the protocol somebody waits for.
#[derive(Default)]
pub struct Watches {
    last: Cell<u64>,
    all: RefCell<HashMap<u64, (ICoreWebView2DevToolsProtocolEventReceiver, i64)>>,
}

/// The webview of a view, once it has one.
fn webview(view: ViewRef) -> Result<std::rc::Rc<Webview>> {
    let (_, view) = Win::current().view(view)?;
    let opening = || Error::failed("the window has no webview now");
    view.webview().ok_or_else(opening)
}

impl Win {
    pub fn processes(&self) -> Result<Vec<(u32, WebProcess)>> {
        let environment = self.environment.borrow().clone();
        let environment = environment.ok_or_else(|| Error::failed("WebView2 has not started"))?;
        let mut all = Vec::new();
        // SAFETY: called on the thread of the environment; the numbers are
        // written.
        unsafe {
            let list = environment
                .cast::<ICoreWebView2Environment8>()?
                .GetProcessInfos()?;
            let mut count = 0;
            list.Count(&raw mut count)?;
            for n in 0..count {
                let info = list.GetValueAtIndex(n)?;
                let (mut pid, mut kind) = (0, COREWEBVIEW2_PROCESS_KIND::default());
                info.ProcessId(&raw mut pid)?;
                info.Kind(&raw mut kind)?;
                let kind = match kind {
                    COREWEBVIEW2_PROCESS_KIND_RENDERER => WebProcess::Web,
                    COREWEBVIEW2_PROCESS_KIND_GPU => WebProcess::Gpu,
                    _ => WebProcess::Other,
                };
                all.push((pid.cast_unsigned(), kind));
            }
        }
        Ok(all)
    }
}

impl DevTools for Win {
    fn call(
        &self,
        view: ViewRef,
        method: &str,
        params: &str,
        answer: Answer<Result<String>>,
    ) -> Result<()> {
        let name = method.to_owned();
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
            move |status: ComResult<()>, result: String| {
                com(|_| {
                    let failed = |e| Error::failed(format!("{name}: {}", Error::from(e)));
                    answer(status.map(|()| result).map_err(failed));
                    Ok(())
                })
            },
        ));
        let page = webview(view)?.page.clone();
        // SAFETY: called on the main thread; the strings are copied.
        unsafe { page.CallDevToolsProtocolMethod(&wide(method), &wide(params), &done)? };
        Ok(())
    }

    fn watch(&self, view: ViewRef, event: &str, tell: Box<dyn Fn(String)>) -> Result<u64> {
        let came = move |_, args: Option<ICoreWebView2DevToolsProtocolEventReceivedEventArgs>| {
            com(|_| {
                if let Some(args) = args {
                    // SAFETY: the arguments live as long as the event.
                    tell(text(|p| unsafe { args.ParameterObjectAsJson(p) }));
                }
                Ok(())
            })
        };
        let came = DevToolsProtocolEventReceivedEventHandler::create(Box::new(came));
        let page = webview(view)?.page.clone();
        let mut token = 0;
        // SAFETY: called on the main thread; the token is written.
        let receiver = unsafe {
            let receiver = page.GetDevToolsProtocolEventReceiver(&wide(event))?;
            receiver.add_DevToolsProtocolEventReceived(&came, &raw mut token)?;
            receiver
        };
        let id = self.watches.last.get() + 1;
        self.watches.last.set(id);
        self.watches.all.borrow_mut().insert(id, (receiver, token));
        Ok(id)
    }

    fn unwatch(&self, watch: u64) {
        let ended = self.watches.all.borrow_mut().remove(&watch);
        if let Some((receiver, token)) = ended {
            // SAFETY: called on the main thread. It fails when the page is
            // gone.
            let _ = unsafe { receiver.remove_DevToolsProtocolEventReceived(token) };
        }
    }
}

/// The profile, which all webviews of the app share.
fn profile() -> Result<ICoreWebView2Profile7> {
    let core = Win::current();
    let live = |w| core.window(w).ok()?.primary_webview();
    let webview = core.window_ids().into_iter().find_map(live);
    let webview = webview.ok_or_else(|| Error::failed("no window is open"))?;
    let old = |_| Error::Unsupported("an extension in this WebView2 runtime".into());
    let page: ICoreWebView2_13 = webview.page.cast().map_err(old)?;
    // SAFETY: called on the main thread.
    unsafe { page.Profile()? }.cast().map_err(old)
}

fn describe(extension: &ICoreWebView2BrowserExtension) -> Extension {
    let mut enabled = BOOL::default();
    // SAFETY: called on the main thread; the value is written.
    unsafe {
        let _ = extension.IsEnabled(&raw mut enabled);
        Extension {
            id: text(|p| extension.Id(p)),
            name: text(|p| extension.Name(p)),
            enabled: enabled.as_bool(),
        }
    }
}

fn read(list: &ICoreWebView2BrowserExtensionList) -> ComResult<Vec<ICoreWebView2BrowserExtension>> {
    let mut count = 0;
    // SAFETY: called on the main thread; the count is written.
    unsafe {
        list.Count(&raw mut count)?;
        (0..count).map(|i| list.GetValueAtIndex(i)).collect()
    }
}

/// Hands the loaded extensions to `then`.
fn all(then: impl FnOnce(Result<Vec<ICoreWebView2BrowserExtension>>) + 'static) -> Result<()> {
    let done = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(
        move |status: ComResult<()>, list: Option<ICoreWebView2BrowserExtensionList>| {
            com(|_| {
                let found = status.and_then(|()| list.as_ref().map_or(Ok(Vec::new()), read));
                then(found.map_err(Error::from));
                Ok(())
            })
        },
    ));
    // SAFETY: called on the main thread.
    unsafe { profile()?.GetBrowserExtensions(&done)? };
    Ok(())
}

impl Extensions for Win {
    fn load(&self, dir: &Path, answer: Answer<Result<Extension>>) -> Result<()> {
        let done = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(
            move |status: ComResult<()>, extension: Option<ICoreWebView2BrowserExtension>| {
                com(|_| {
                    let none = || Error::failed("WebView2 loaded no extension");
                    let loaded = status.map_err(Error::from);
                    answer(loaded.and_then(|()| extension.as_ref().map(describe).ok_or_else(none)));
                    Ok(())
                })
            },
        ));
        // SAFETY: called on the main thread; the path is copied.
        unsafe { profile()?.AddBrowserExtension(&HSTRING::from(dir.as_os_str()), &done)? };
        Ok(())
    }

    fn list(&self, answer: Answer<Result<Vec<Extension>>>) -> Result<()> {
        all(move |found| answer(found.map(|l| l.iter().map(describe).collect())))
    }

    fn remove(&self, id: &str, answer: Answer<Result<bool>>) -> Result<()> {
        let id = id.to_owned();
        all(move |found| {
            let found = found.map(|l| l.into_iter().find(|e| describe(e).id == id));
            let extension = match found {
                Ok(Some(extension)) => extension,
                Ok(None) => return answer(Ok(false)),
                Err(e) => return answer(Err(e)),
            };
            let done = BrowserExtensionRemoveCompletedHandler::create(Box::new(
                move |status: ComResult<()>| {
                    com(|_| {
                        answer(status.map(|()| true).map_err(Error::from));
                        Ok(())
                    })
                },
            ));
            // SAFETY: called on the main thread. An answer that never comes
            // is given up by whoever asked.
            let _ = unsafe { extension.Remove(&done) };
        })
    }
}
