//! Pages of the web in WebView2.
//!
//! Such a webview has a browser profile of its own. The app's address is
//! answered by a handler that only the webviews of the app have, and none of
//! their scripts is here. That address is `https://app.localhost`, which is
//! this machine to the browser, so requests for it are refused as well.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    BasicAuthenticationRequestedEventHandler, ClearBrowsingDataCompletedHandler,
    ContentLoadingEventHandler, DownloadStartingEventHandler,
    LaunchingExternalUriSchemeEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, PermissionRequestedEventHandler,
    ServerCertificateErrorDetectedEventHandler, WebMessageReceivedEventHandler,
    WebResourceRequestedEventHandler,
};
use windows::Win32::Foundation::{ERROR_SHARING_VIOLATION, HWND};
use windows::core::{Interface, h};

use super::webview::{ComResult, Webview, text};
use super::window::Hwnd;
use super::{Win, com, wide};
use crate::dialog::Answer;
use crate::main_only::MainOnly;
use crate::remote::{
    BadCertificate, Capabilities, Credentials, Level, LoginRequest, Page, Partition, RemoteEvent,
    Store, is_app_address, judged, origin_of, profile_name,
};
use crate::site::SiteData;
use crate::toolkit::{Core, Native};
use crate::{Error, Result, ViewRef, wv2};

const SEND: &str = "(function(){var w=window.chrome.webview;return w.postMessage.bind(w)})()";

pub fn capabilities() -> Capabilities {
    Capabilities {
        observe: Level::All,
        block: Level::All,
        redirect: Level::All,
        request_headers: Level::All,
        user_agent: true,
        // A switch of the whole browser process, which the app shares.
        proxy: false,
        certificate_errors: true,
        // Those come from the store of Windows.
        client_certificates: false,
        auth: true,
        in_memory: true,
    }
}

/// How long after its last webview a profile may still be written.
const END_WITHIN: Duration = Duration::from_secs(10);
const LOOK_EVERY: Duration = Duration::from_millis(20);

/// The kept partitions whose last webview was closed: when, and the file with
/// their cookies. WebView2 ends the profile then. It writes the cookies of the
/// last moment while a new webview of the same partition may read the file
/// already, and tells nobody when it is done.
#[derive(Default)]
pub struct Ending(RefCell<BTreeMap<Partition, (Instant, PathBuf)>>);

/// A webview is about to be closed.
pub fn closing(core: &Core<Win>, webview: &Webview) {
    let Some(store) = webview.store.as_ref().filter(|s| s.partition.persistent) else {
        return;
    };
    if !core.webviews_in(store).is_empty() {
        return;
    }
    // SAFETY: called on the main thread, with a webview that is still open.
    let dir = text(|p| unsafe {
        let page = webview.page.cast::<ICoreWebView2_13>()?;
        page.Profile()?.ProfilePath(p)
    });
    if !dir.is_empty() {
        let cookies = Path::new(&dir).join("Network").join("Cookies");
        let mut ending = core.native.ending.0.borrow_mut();
        ending.insert(store.partition.clone(), (Instant::now(), cookies));
    }
}

/// Whether the profile of a partition is still being written. The webview is
/// asked for again when it is not.
pub fn wait_for_profile(core: &Core<Win>, window: Hwnd, view: ViewRef, store: &Rc<Store>) -> bool {
    let live = !core.webviews_in(store).is_empty();
    {
        let mut ending = core.native.ending.0.borrow_mut();
        let Some((since, cookies)) = ending.get(&store.partition) else {
            return false;
        };
        let busy = !live && is_open(cookies);
        let late = since.elapsed() > END_WITHIN;
        if !busy || late {
            if busy {
                let name = &store.partition.name;
                eprintln!("krate: the profile of the partition {name:?} does not end");
            }
            ending.remove(&store.partition);
            return false;
        }
    }
    let handle = core.handle.clone();
    let window = window.key();
    core.options.runtime.spawn(async move {
        tokio::time::sleep(LOOK_EVERY).await;
        handle.post(move |_| {
            let core = Win::current();
            // The view may be gone, or have been shown again twice.
            let Ok((_, v)) = core.view(view) else { return };
            if v.webview().is_some() {
                return;
            }
            let window = Hwnd(HWND(window as *mut _));
            if let Err(e) = core.native.request_webview(window, view) {
                core.webview_ready(view, Err(e));
            }
        });
    });
    true
}

/// Whether anybody has a file open. The browser keeps the one with the cookies
/// open until the last of them is written.
fn is_open(file: &Path) -> bool {
    let alone = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(file);
    let busy = ERROR_SHARING_VIOLATION.0 as i32;
    alone.is_err_and(|e| e.raw_os_error() == Some(busy))
}

/// Asks for a webview in the profile of a partition.
pub fn request(
    environment: &ICoreWebView2Environment,
    window: Hwnd,
    page: &Page,
    done: &ICoreWebView2CreateCoreWebView2ControllerCompletedHandler,
) -> Result<()> {
    let environment = environment
        .cast::<ICoreWebView2Environment10>()
        .map_err(|_| Error::Unsupported("a page of the web in this WebView2 runtime".into()))?;
    let partition = &page.store.partition;
    // SAFETY: called on the thread of the window; the name is copied.
    unsafe {
        let options = environment.CreateCoreWebView2ControllerOptions()?;
        options.SetProfileName(&wide(&profile_name(partition)))?;
        options.SetIsInPrivateModeEnabled(!partition.persistent)?;
        environment.CreateCoreWebView2ControllerWithOptions(window.0, &options, done)?;
    }
    Ok(())
}

pub fn set_agent(page: &ICoreWebView2, agent: &str) -> ComResult<()> {
    // SAFETY: called on the main thread; the string is copied, and an empty
    // one stands for the engine's own.
    unsafe {
        let settings = page.Settings()?.cast::<ICoreWebView2Settings2>()?;
        settings.SetUserAgent(&wide(agent))
    }
}

/// The events of a new webview for a page of the web: none of those of the
/// app.
pub fn watch(page: &ICoreWebView2, view: ViewRef, remote: &Page) -> ComResult<()> {
    let mut token = 0;
    let token = &raw mut token;
    // SAFETY: everything is called on the main thread, and the token is a
    // number that nothing here needs again.
    unsafe {
        set_agent(page, &remote.agent())?;
        let starting = move |_, args: Option<ICoreWebView2NavigationStartingEventArgs>| {
            com(|core| args.map_or(Ok(()), |a| on_navigation(core, view, &a)))
        };
        let starting = NavigationStartingEventHandler::create(Box::new(starting));
        page.add_NavigationStarting(&starting, token)?;
        let framed = move |_, args: Option<ICoreWebView2NavigationStartingEventArgs>| {
            com(|core| {
                let Some(args) = args else { return Ok(()) };
                if !core.judge_frame(view, &text(|p| args.Uri(p))) {
                    args.SetCancel(true)?;
                }
                Ok(())
            })
        };
        let framed = NavigationStartingEventHandler::create(Box::new(framed));
        page.add_FrameNavigationStarting(&framed, token)?;
        // There is never a second webview: what the view may show, it shows
        // itself. The page gets null.
        let opened = move |_, args: Option<ICoreWebView2NewWindowRequestedEventArgs>| {
            com(|core| {
                let Some(args) = args else { return Ok(()) };
                args.SetHandled(true)?;
                core.judge(view, &text(|p| args.Uri(p)), "GET", true, |_| true);
                Ok(())
            })
        };
        let opened = NewWindowRequestedEventHandler::create(Box::new(opened));
        page.add_NewWindowRequested(&opened, token)?;
        // The document that starts to load is the one that runs.
        let committed = move |page: Option<ICoreWebView2>, _| {
            com(|core| {
                let url = page.map(|page| text(|p| page.Source(p)));
                core.page_committed(view, &url.unwrap_or_default());
                Ok(())
            })
        };
        let committed = ContentLoadingEventHandler::create(Box::new(committed));
        page.add_ContentLoading(&committed, token)?;

        let requested = move |_, args: Option<ICoreWebView2WebResourceRequestedEventArgs>| {
            com(|core| args.map_or(Ok(()), |a| on_request(core, view, &a)))
        };
        let requested = WebResourceRequestedEventHandler::create(Box::new(requested));
        page.add_WebResourceRequested(&requested, token)?;
        page.AddWebResourceRequestedFilter(h!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;

        let wanted = |_, args: Option<ICoreWebView2PermissionRequestedEventArgs>| {
            com(|_| args.map_or(Ok(()), |a| a.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)))
        };
        let wanted = PermissionRequestedEventHandler::create(Box::new(wanted));
        page.add_PermissionRequested(&wanted, token)?;
        if let Ok(page) = page.cast::<ICoreWebView2_4>() {
            let started = |_, args: Option<ICoreWebView2DownloadStartingEventArgs>| {
                com(|_| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetCancel(true)?;
                    args.SetHandled(true)
                })
            };
            let started = DownloadStartingEventHandler::create(Box::new(started));
            page.add_DownloadStarting(&started, token)?;
        }
        if let Ok(page) = page.cast::<ICoreWebView2_18>() {
            // The policy has judged the address when the navigation started.
            let launching = |_, args: Option<ICoreWebView2LaunchingExternalUriSchemeEventArgs>| {
                com(|_| args.map_or(Ok(()), |a| a.SetCancel(true)))
            };
            let launching = LaunchingExternalUriSchemeEventHandler::create(Box::new(launching));
            page.add_LaunchingExternalUriScheme(&launching, token)?;
        }
        if let Ok(page) = page.cast::<ICoreWebView2_14>() {
            let bad =
                move |_, args: Option<ICoreWebView2ServerCertificateErrorDetectedEventArgs>| {
                    com(|core| args.map_or(Ok(()), |a| on_certificate(core, view, a)))
                };
            let bad = ServerCertificateErrorDetectedEventHandler::create(Box::new(bad));
            page.add_ServerCertificateErrorDetected(&bad, token)?;
        }
        if let Ok(page) = page.cast::<ICoreWebView2_10>() {
            let asked =
                move |_, args: Option<ICoreWebView2BasicAuthenticationRequestedEventArgs>| {
                    com(|core| args.map_or(Ok(()), |a| on_login(core, view, a)))
                };
            let asked = BasicAuthenticationRequestedEventHandler::create(Box::new(asked));
            page.add_BasicAuthenticationRequested(&asked, token)?;
        }
        if let Some(js) = remote.script(SEND) {
            page.AddScriptToExecuteOnDocumentCreated(&wide(&js), None)?;
            let said = move |_, args: Option<ICoreWebView2WebMessageReceivedEventArgs>| {
                com(|core| {
                    let Some(args) = args else { return Ok(()) };
                    let origin = origin_of(&text(|p| args.Source(p)));
                    let said = text(|p| args.TryGetWebMessageAsString(p));
                    core.page_said(view, &said, &origin);
                    Ok(())
                })
            };
            let said = WebMessageReceivedEventHandler::create(Box::new(said));
            page.add_WebMessageReceived(&said, token)?;
        }
    }
    Ok(())
}

fn on_navigation(
    core: &Core<Win>,
    view: ViewRef,
    args: &ICoreWebView2NavigationStartingEventArgs,
) -> ComResult<()> {
    // SAFETY: the arguments live as long as the event. The headers of the
    // rules are set where every request comes by.
    unsafe {
        if !core.judge(view, &text(|p| args.Uri(p)), "GET", false, |_| true) {
            args.SetCancel(true)?;
        }
    }
    Ok(())
}

/// Every request of the page: here all of the rules can be followed.
fn on_request(
    core: &Core<Win>,
    view: ViewRef,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
) -> ComResult<()> {
    let refuse = || -> ComResult<()> {
        let environment = core.native.environment.borrow().clone();
        let environment = environment.ok_or(windows::Win32::Foundation::E_ABORT)?;
        // SAFETY: called on the main thread; the strings are copied.
        unsafe {
            let nothing = None::<&windows::Win32::System::Com::IStream>;
            let refused =
                environment.CreateWebResourceResponse(nothing, 403, h!("Blocked"), h!(""))?;
            args.SetResponse(&refused)
        }
    };
    let Some(page) = core.page_of(view) else {
        return refuse();
    };
    // SAFETY: called on the main thread with live arguments.
    unsafe {
        let request = args.Request()?;
        let (url, method) = (text(|p| request.Uri(p)), text(|p| request.Method(p)));
        if is_app_address(&url) {
            return refuse();
        }
        let effect = page.store.rules.borrow().effect(&url);
        let mut action = "";
        if effect.block {
            refuse()?;
            action = "block";
        } else {
            let mut kind = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
            args.ResourceContext(&raw mut kind)?;
            // A document was redirected when its navigation started.
            let document = kind == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT;
            if let Some(to) = effect.redirect.filter(|to| !document && *to != url) {
                request.SetUri(&wide(&to))?;
                action = "redirect";
            }
            if !effect.headers.is_empty() {
                let headers = request.Headers()?;
                for (name, value) in &effect.headers {
                    headers.SetHeader(&wide(name), &wide(value))?;
                }
                if action.is_empty() {
                    action = "headers";
                }
            }
        }
        core.tell(
            view,
            RemoteEvent::Request {
                url,
                method,
                action,
            },
        );
    }
    Ok(())
}

fn on_certificate(
    core: &Core<Win>,
    view: ViewRef,
    args: ICoreWebView2ServerCertificateErrorDetectedEventArgs,
) -> ComResult<()> {
    let mut status = COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN;
    // SAFETY: called on the main thread; the deferral keeps the arguments
    // valid until it completes.
    let (url, deferral) = unsafe {
        // For whatever goes wrong from here on.
        args.SetAction(COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_CANCEL)?;
        args.ErrorStatus(&raw mut status)?;
        (text(|p| args.RequestUri(p)), args.GetDeferral()?)
    };
    let host = url::Url::parse(&url).ok();
    let host = host.and_then(|u| u.host_str().map(str::to_owned));
    let question = (core.options.judge.certificate)(BadCertificate {
        view,
        url,
        host: host.unwrap_or_default(),
        errors: vec![wv2::certificate_problem(status.0)],
    });
    let held = MainOnly::new((args, deferral), core.handle.clone());
    judged(
        &core.options,
        &core.handle,
        question,
        move |_, allow: bool| {
            let Some((args, deferral)) = held.take() else {
                return;
            };
            // SAFETY: as above. It fails when the page is gone.
            unsafe {
                if allow {
                    let action = COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_ALWAYS_ALLOW;
                    let _ = args.SetAction(action);
                }
                let _ = deferral.Complete();
            }
        },
    );
    Ok(())
}

fn on_login(
    core: &Core<Win>,
    view: ViewRef,
    args: ICoreWebView2BasicAuthenticationRequestedEventArgs,
) -> ComResult<()> {
    // SAFETY: called on the main thread; the deferral keeps the arguments
    // valid until it completes.
    let (url, challenge, deferral) = unsafe {
        (
            text(|p| args.Uri(p)),
            text(|p| args.Challenge(p)),
            args.GetDeferral()?,
        )
    };
    let host = url::Url::parse(&url).ok().and_then(|u| {
        let port = u.port_or_known_default()?;
        Some(format!("{}:{port}", u.host_str()?))
    });
    if let Some(webview) = core.view(view).ok().and_then(|(_, v)| v.webview()) {
        webview.login.set(true);
    }
    let (scheme, realm) = wv2::challenge(&challenge);
    let question = (core.options.judge.login)(LoginRequest {
        view,
        host: host.unwrap_or_default(),
        realm,
        scheme,
        // The runtime does not tell either.
        proxy: false,
        retry: false,
    });
    let held = MainOnly::new((args, deferral), core.handle.clone());
    let then = move |_: &dyn crate::Desktop, given: Option<Credentials>| {
        let Some((args, deferral)) = held.take() else {
            return;
        };
        // SAFETY: as above; the strings are copied. It fails when the page is
        // gone.
        let _ = unsafe {
            let answered = match given {
                Some(c) => args.Response().and_then(|r| {
                    r.SetUserName(&wide(&c.user))?;
                    r.SetPassword(&wide(&c.password))
                }),
                None => args.SetCancel(true),
            };
            answered.and(deferral.Complete())
        };
    };
    judged(&core.options, &core.handle, question, then);
    Ok(())
}

/// WebView2 empties a profile through one of its webviews.
pub fn clear(store: &Rc<Store>, what: SiteData, answer: Answer<Result<()>>) -> Result<()> {
    let open = Win::current().webviews_in(store);
    let (webview, _) = open.first().ok_or_else(|| {
        Error::failed("open a view of the partition first: WebView2 needs one to remove its data")
    })?;
    let mut kinds = COREWEBVIEW2_BROWSING_DATA_KINDS(0);
    for (wanted, bits) in [
        (what.cookies, COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES),
        (what.cache, COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE),
        (
            what.storage,
            COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_DOM_STORAGE,
        ),
        (
            what.storage,
            COREWEBVIEW2_BROWSING_DATA_KINDS_SERVICE_WORKERS,
        ),
    ] {
        if wanted {
            kinds.0 |= bits.0;
        }
    }
    let old = |_| Error::Unsupported("removing the data of a partition in this WebView2".into());
    let page: ICoreWebView2_13 = webview.page.cast().map_err(old)?;
    // SAFETY: called on the main thread.
    let profile = unsafe { page.Profile()? };
    let profile: ICoreWebView2Profile2 = profile.cast().map_err(old)?;
    let done = ClearBrowsingDataCompletedHandler::create(Box::new(move |status| {
        answer(status.map_err(Error::from));
        Ok(())
    }));
    // SAFETY: as above.
    unsafe { profile.ClearBrowsingData(kinds, &done)? };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_open_until_its_last_user_closes_it() {
        let file = std::env::temp_dir().join(format!("krate-open-{}", std::process::id()));
        assert!(!is_open(&file), "there is none");
        let mut all = std::fs::OpenOptions::new();
        let writer = all.write(true).create(true).truncate(false).open(&file);
        let reader = std::fs::File::open(&file).expect("a second user");
        assert!(is_open(&file));
        drop(writer.expect("a file"));
        assert!(is_open(&file));
        drop(reader);
        assert!(!is_open(&file));
        std::fs::remove_file(&file).expect("removed");
    }
}
