//! Webviews, and the answers to their requests for `https://app.localhost`.
//!
//! WebView2 lives in the apartment of the main thread. The handler runs on
//! the async runtime, and its answer goes back to the main thread.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use bytes::BytesMut;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use tokio::task::AbortHandle;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    ExecuteScriptCompletedHandler, FocusChangedEventHandler,
    LaunchingExternalUriSchemeEventHandler, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, ProcessFailedEventHandler,
    WebMessageReceivedEventHandler, WebResourceRequestedEventHandler,
    WindowCloseRequestedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HWND, RECT};
use windows::Win32::System::Com::IStream;
use windows::Win32::UI::Shell::{SHCreateMemStream, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONERROR, MB_SETFOREGROUND, MB_YESNO, MessageBoxW, SW_SHOWNORMAL,
};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, w};

use super::window::Hwnd;
use super::{Win, com, menus, wide};
use crate::layout::Rect;
use crate::main_only::MainOnly;
use crate::menu::PageCommand;
use crate::remote::Store;
use crate::stream::{Message, SHIM, Streams};
use crate::toolkit::{Core, Evaluated, Native};
use crate::{Error, Event, ORIGIN, Request, Response, Result, ViewRef, origin, wv2};

const MAX_BODY: usize = 256 << 20;
const MAX_DROPPED: u32 = 4096;

pub type ComResult<T> = windows::core::Result<T>;

/// One webview: its place in a window, and the page.
pub struct Webview {
    pub view: ViewRef,
    pub controller: ICoreWebView2Controller,
    pub page: ICoreWebView2,
    /// The answers that are still being made.
    requests: RefCell<Vec<AbortHandle>>,
    streams: RefCell<Streams>,
    visible: Cell<bool>,
    /// What is behind the window shows through.
    clear: Cell<bool>,
    /// The partition of a page of the web.
    pub store: Option<Rc<Store>>,
    /// The server wants a login. The page of its refusal ends to load too, but
    /// it is not what the user sees.
    pub login: Cell<bool>,
}

/// Reads a string property, which the caller of COM has to free.
pub fn text(get: impl FnOnce(*mut PWSTR) -> ComResult<()>) -> String {
    let mut out = PWSTR::null();
    match get(&raw mut out) {
        Ok(()) if !out.is_null() => take_pwstr(out),
        _ => String::new(),
    }
}

/// The folder of a runtime that is shipped with the app.
fn own_runtime() -> Option<HSTRING> {
    let dir = std::env::current_exe()
        .ok()?
        .with_file_name("WebView2Runtime");
    let there = dir.join("msedgewebview2.exe").is_file();
    there.then(|| HSTRING::from(dir.as_os_str()))
}

fn create_environment(core: &Rc<Core<Win>>, tuned: bool) -> ComResult<()> {
    let extra = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").ok();
    let o = &core.options;
    let arguments = wv2::browser_arguments(o.memory, &o.features, o.remote_port, extra.as_deref());
    let options: Option<ICoreWebView2EnvironmentOptions> = tuned.then(|| {
        let options = CoreWebView2EnvironmentOptions::default();
        // SAFETY: nobody else has the options yet.
        unsafe {
            options.set_additional_browser_arguments(arguments);
            options.set_are_browser_extensions_enabled(core.options.extensions);
        }
        options.into()
    });
    let done = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |result, environment| {
            com(|core| {
                let made = result.and_then(|()| {
                    environment.ok_or_else(|| windows::Win32::Foundation::E_POINTER.into())
                });
                match made {
                    Ok(environment) => {
                        core.native.environment.replace(Some(environment));
                        for (window, view) in core.native.waiting.take() {
                            if let Err(e) = core.native.request_webview(window, view) {
                                core.webview_ready(view, Err(e));
                            }
                        }
                    }
                    // Another process may use the same data with other
                    // switches, which the runtime refuses.
                    Err(e) if tuned => {
                        eprintln!("krate: WebView2 refused its options ({e}); trying without");
                        if let Err(e) = create_environment(core, false) {
                            fail(core, &e);
                        }
                    }
                    Err(e) => fail(core, &e),
                }
                Ok(())
            })
        },
    ));
    let own = own_runtime();
    let browser = own.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr()));
    let data = HSTRING::from(core.native.data().as_os_str());
    // SAFETY: the strings outlive the call, which copies them.
    unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            browser,
            PCWSTR(data.as_ptr()),
            options.as_ref(),
            &done,
        )
    }
}

/// Starts the browser process. Its environment comes through the message
/// loop.
pub fn start_environment(core: &Rc<Core<Win>>) -> Result<()> {
    let data = core.native.data();
    std::fs::create_dir_all(data)
        .map_err(|e| Error::failed(format!("creating {}: {e}", data.display())))?;
    let started = create_environment(core, true).or_else(|_| create_environment(core, false));
    started.map_err(|e| failure(core, &e))
}

fn fail(core: &Core<Win>, e: &windows::core::Error) {
    let error = failure(core, e);
    core.native.failed.replace(Some(error));
    core.native.quit();
}

/// Tells the user, who sees no console, that there is no webview.
fn failure(core: &Core<Win>, e: &windows::core::Error) -> Error {
    let missing = e.code() == ERROR_FILE_NOT_FOUND.to_hresult();
    // Tests have nobody who could press the button.
    if std::env::var_os("KRATE_NATIVE_GUI").is_none() {
        let app = &core.options.app_id;
        let text = wide(&wv2::failure_text(app, missing, &e.to_string()));
        // SAFETY: the strings outlive the calls.
        unsafe {
            let flags = MB_YESNO | MB_ICONERROR | MB_SETFOREGROUND;
            if MessageBoxW(None, &text, &wide(app), flags) == IDYES {
                let page = wide(wv2::DOWNLOAD_PAGE);
                ShellExecuteW(None, w!("open"), &page, None, None, SW_SHOWNORMAL);
            }
        }
    }
    Error::failed(if missing {
        format!(
            "the WebView2 Runtime is not installed; get it from {}",
            wv2::DOWNLOAD_PAGE
        )
    } else {
        format!("the WebView2 Runtime could not be started: {e}")
    })
}

impl Win {
    /// Asks for a webview; [`Core::webview_ready`] gets it.
    pub fn request_webview(&self, window: Hwnd, view: ViewRef) -> Result<()> {
        let Some(environment) = self.environment.borrow().clone() else {
            self.waiting.borrow_mut().push((window, view));
            return Ok(());
        };
        let done = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |result, controller| {
                com(|core| {
                    let made = result
                        .and_then(|()| {
                            controller.ok_or_else(|| windows::Win32::Foundation::E_POINTER.into())
                        })
                        .and_then(|c| set_up(core, c, view));
                    core.webview_ready(view, made.map_err(Error::from));
                    Ok(())
                })
            },
        ));
        if let Some(page) = Self::current().page_of(view) {
            if super::remote::wait_for_profile(&Self::current(), window, view, &page.store) {
                return Ok(());
            }
            return super::remote::request(&environment, window, &page, &done);
        }
        // SAFETY: called on the thread of the window.
        unsafe { environment.CreateCoreWebView2Controller(window.0, &done)? };
        Ok(())
    }
}

/// The parent of a controller.
fn parent(controller: &ICoreWebView2Controller) -> HWND {
    let mut window = HWND::default();
    // SAFETY: the handle is written before it is read.
    let _ = unsafe { controller.ParentWindow(&raw mut window) };
    window
}

/// Settings and events of a new webview. The handlers know the view by its
/// number: a reference to the webview would be a cycle that never ends.
fn set_up(
    core: &Rc<Core<Win>>,
    controller: ICoreWebView2Controller,
    view: ViewRef,
) -> ComResult<Rc<Webview>> {
    let mut token = 0;
    let token = &raw mut token;
    // SAFETY: everything is called on the main thread, and the token is a
    // number that nothing here needs again.
    unsafe {
        let page = controller.CoreWebView2()?;
        let settings = page.Settings()?;
        settings.SetAreDevToolsEnabled(core.options.debug)?;
        let remote = core.page_of(view);
        match &remote {
            Some(remote) => super::remote::watch(&page, view, remote)?,
            None => watch_own(core, &page, &settings, view)?,
        }

        let loaded = move |_, args: Option<ICoreWebView2NavigationCompletedEventArgs>| {
            com(|core| {
                let mut status = COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN;
                if let Some(args) = args {
                    args.WebErrorStatus(&raw mut status)?;
                }
                let webview = core.view(view).ok().and_then(|(_, v)| v.webview());
                let refused = webview.is_some_and(|w| w.login.take())
                    && status
                        == COREWEBVIEW2_WEB_ERROR_STATUS_VALID_AUTHENTICATION_CREDENTIALS_REQUIRED;
                // One that was stopped left the page as it was.
                if status != COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED && !refused {
                    core.page_loaded(view);
                }
                Ok(())
            })
        };
        let loaded = NavigationCompletedEventHandler::create(Box::new(loaded));
        page.add_NavigationCompleted(&loaded, token)?;
        let closed = move |_, _| {
            com(|core| {
                core.page_closed(view);
                Ok(())
            })
        };
        let closed = WindowCloseRequestedEventHandler::create(Box::new(closed));
        page.add_WindowCloseRequested(&closed, token)?;
        let failed = move |_, args: Option<ICoreWebView2ProcessFailedEventArgs>| {
            com(|core| {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(-1);
                if let Some(args) = args {
                    args.ProcessFailedKind(&raw mut kind)?;
                }
                // WebView2 replaces the other processes by itself.
                let reason = match kind {
                    COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
                    | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                    | COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED => "crashed",
                    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => "unresponsive",
                    _ => return Ok(()),
                };
                core.emit(Event::ViewCrashed { view, reason });
                Ok(())
            })
        };
        let failed = ProcessFailedEventHandler::create(Box::new(failed));
        page.add_ProcessFailed(&failed, token)?;

        let key =
            move |controller: Option<ICoreWebView2Controller>,
                  args: Option<ICoreWebView2AcceleratorKeyPressedEventArgs>| {
                com(|core| {
                    let (Some(controller), Some(args)) = (controller, args) else {
                        return Ok(());
                    };
                    let mut kind = COREWEBVIEW2_KEY_EVENT_KIND(-1);
                    let mut code = 0;
                    args.KeyEventKind(&raw mut kind)?;
                    args.VirtualKey(&raw mut code)?;
                    let down = [
                        COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
                        COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
                    ];
                    if down.contains(&kind)
                        && menus::key_from_webview(core, parent(&controller), code as u16)
                    {
                        args.SetHandled(true)?;
                    }
                    Ok(())
                })
            };
        let key = AcceleratorKeyPressedEventHandler::create(Box::new(key));
        controller.add_AcceleratorKeyPressed(&key, token)?;
        let focused = move |controller: Option<ICoreWebView2Controller>, _| {
            com(|core| {
                let window = controller.as_ref().map(|c| Hwnd(parent(c)));
                if let Some(extra) = window.and_then(|w| core.native.extra(w)) {
                    extra.focused.set(Some(view));
                }
                Ok(())
            })
        };
        let focused = FocusChangedEventHandler::create(Box::new(focused));
        controller.add_GotFocus(&focused, token)?;
        controller.SetIsVisible(true)?;

        let webview = Webview {
            view,
            controller,
            page,
            requests: RefCell::default(),
            streams: RefCell::default(),
            visible: Cell::new(true),
            clear: Cell::new(false),
            store: remote.map(|r| r.store.clone()),
            login: Cell::new(false),
        };
        webview.set_memory_target(true, &core.options);
        Ok(Rc::new(webview))
    }
}

/// The events of a webview for pages of the app: its requests, the navigation
/// lock and the bridge.
fn watch_own(
    core: &Rc<Core<Win>>,
    page: &ICoreWebView2,
    settings: &ICoreWebView2Settings,
    view: ViewRef,
) -> ComResult<()> {
    let mut token = 0;
    let token = &raw mut token;
    // SAFETY: as in set_up.
    unsafe {
        // An older runtime leaves the regions to the script of the shell.
        let regions = settings
            .cast::<ICoreWebView2Settings9>()
            .and_then(|s| s.SetIsNonClientRegionSupportEnabled(true));
        core.native.regions.set(regions.is_ok());

        let requested = move |_, args: Option<ICoreWebView2WebResourceRequestedEventArgs>| {
            com(|core| args.map_or(Ok(()), |args| on_request(core, view, args)))
        };
        let requested = WebResourceRequestedEventHandler::create(Box::new(requested));
        page.add_WebResourceRequested(&requested, token)?;
        page.AddWebResourceRequestedFilter(
            &wide(&format!("{ORIGIN}/*")),
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
        )?;

        let starting = move |_, args: Option<ICoreWebView2NavigationStartingEventArgs>| {
            com(|core| args.map_or(Ok(()), |a| on_navigation(core, view, &a, origin::allowed)))
        };
        let starting = NavigationStartingEventHandler::create(Box::new(starting));
        page.add_NavigationStarting(&starting, token)?;
        let framed = move |_, args: Option<ICoreWebView2NavigationStartingEventArgs>| {
            com(|core| {
                args.map_or(Ok(()), |a| {
                    on_navigation(core, view, &a, origin::allowed_in_frame)
                })
            })
        };
        let framed = NavigationStartingEventHandler::create(Box::new(framed));
        page.add_FrameNavigationStarting(&framed, token)?;
        // Without a handler this opens a window that may go anywhere.
        let opened = move |_, args: Option<ICoreWebView2NewWindowRequestedEventArgs>| {
            com(|core| {
                let Some(args) = args else { return Ok(()) };
                args.SetHandled(true)?;
                core.navigation_blocked(view, text(|p| args.Uri(p)));
                Ok(())
            })
        };
        let opened = NewWindowRequestedEventHandler::create(Box::new(opened));
        page.add_NewWindowRequested(&opened, token)?;
        if let Ok(page) = page.cast::<ICoreWebView2_18>() {
            // Another program must not start because a page says so.
            let launching = move |_, args: Option<_>| {
                com(|core| {
                    let args: Option<ICoreWebView2LaunchingExternalUriSchemeEventArgs> = args;
                    let Some(args) = args else { return Ok(()) };
                    args.SetCancel(true)?;
                    core.navigation_blocked(view, text(|p| args.Uri(p)));
                    Ok(())
                })
            };
            let launching = LaunchingExternalUriSchemeEventHandler::create(Box::new(launching));
            page.add_LaunchingExternalUriScheme(&launching, token)?;
        }

        super::downloads::watch(page, view)?;
        super::media::watch(page, view)?;

        let said = move |_, args: Option<ICoreWebView2WebMessageReceivedEventArgs>| {
            com(|core| {
                if let Some(args) = args {
                    on_message(core, view, &args);
                }
                Ok(())
            })
        };
        let said = WebMessageReceivedEventHandler::create(Box::new(said));
        page.add_WebMessageReceived(&said, token)?;
        page.AddScriptToExecuteOnDocumentCreated(&wide(SHIM), None)?;

        super::context::watch(page, view)
    }
}

/// The navigation lock: a page of the app stays on the app origin.
fn on_navigation(
    core: &Core<Win>,
    view: ViewRef,
    args: &ICoreWebView2NavigationStartingEventArgs,
    allowed: fn(&str) -> bool,
) -> ComResult<()> {
    // SAFETY: the arguments live as long as the event.
    let url = text(|p| unsafe { args.Uri(p) });
    if !allowed(&url) {
        // SAFETY: as above.
        unsafe { args.SetCancel(true)? };
        core.navigation_blocked(view, url);
    }
    Ok(())
}

fn on_message(core: &Core<Win>, view: ViewRef, args: &ICoreWebView2WebMessageReceivedEventArgs) {
    // SAFETY: the arguments live as long as the event.
    let (source, message) = unsafe {
        (
            text(|p| args.Source(p)),
            text(|p| args.TryGetWebMessageAsString(p)),
        )
    };
    let Ok((_, v)) = core.view(view) else { return };
    let Some(webview) = v.webview() else { return };
    if !origin::allowed(&source) {
        return;
    }
    match Message::parse(&message) {
        Some(Message::Open { id, path, headers }) => {
            let handle = core.handle.clone();
            let post = move |text: String| {
                handle.post(move |_| {
                    let found = Win::current().view(view).ok();
                    if let Some(webview) = found.and_then(|(_, v)| v.webview()) {
                        // SAFETY: called on the main thread. It fails when
                        // the page is gone.
                        let _ = unsafe { webview.page.PostWebMessageAsString(&wide(&text)) };
                    }
                });
            };
            let o = &core.options;
            let open = (id, path.as_str(), headers.as_slice());
            let mut streams = webview.streams.borrow_mut();
            streams.open(&o.runtime, &o.handler, view, open, post);
        }
        Some(Message::Cancel { id }) => webview.streams.borrow_mut().cancel(id),
        Some(Message::More { id, n }) => webview.streams.borrow_mut().more(id, n),
        Some(Message::Drop { x, y }) => {
            let paths = dropped(args);
            if !paths.is_empty() {
                core.emit(Event::FilesDropped { view, paths, x, y });
            }
        }
        None => {}
    }
}

/// The paths of the files that came with a message. One that a script made
/// has none.
fn dropped(args: &ICoreWebView2WebMessageReceivedEventArgs) -> Vec<std::path::PathBuf> {
    // SAFETY: the arguments live as long as the event.
    unsafe {
        let Ok(objects) = args
            .cast::<ICoreWebView2WebMessageReceivedEventArgs2>()
            .and_then(|a| a.AdditionalObjects())
        else {
            return Vec::new();
        };
        let mut count = 0;
        let _ = objects.Count(&raw mut count);
        (0..count.min(MAX_DROPPED))
            .filter_map(|i| {
                objects
                    .GetValueAtIndex(i)
                    .ok()?
                    .cast::<ICoreWebView2File>()
                    .ok()
            })
            .map(|f| text(|p| f.Path(p)))
            .filter(|p| !p.is_empty())
            .map(Into::into)
            .collect()
    }
}

fn read_headers(request: &ICoreWebView2WebResourceRequest) -> ComResult<HeaderMap> {
    let mut map = HeaderMap::new();
    // SAFETY: the values are written before they are read, and the strings
    // are freed by take_pwstr.
    unsafe {
        let list = request.Headers()?.GetIterator()?;
        let mut more = windows::core::BOOL(0);
        list.HasCurrentHeader(&raw mut more)?;
        while more.as_bool() {
            let (mut name, mut value) = (PWSTR::null(), PWSTR::null());
            list.GetCurrentHeader(&raw mut name, &raw mut value)?;
            let (name, value) = (take_pwstr(name), take_pwstr(value));
            if let (Ok(n), Ok(v)) = (name.parse::<HeaderName>(), HeaderValue::from_str(&value)) {
                map.append(n, v);
            }
            list.MoveNext(&raw mut more)?;
        }
    }
    Ok(map)
}

/// The body, or `None` when it is too large.
fn read_body(stream: &IStream) -> Option<BytesMut> {
    let mut body = BytesMut::new();
    let mut chunk = vec![0u8; 256 << 10];
    loop {
        let mut n = 0u32;
        // SAFETY: the buffer has the length given.
        let result = unsafe {
            let length = chunk.len() as u32;
            stream.Read(chunk.as_mut_ptr().cast(), length, Some(&raw mut n))
        };
        body.extend_from_slice(&chunk[..n as usize]);
        if body.len() > MAX_BODY {
            return None;
        }
        // The end is S_FALSE, which is no error.
        if n == 0 || result.is_err() {
            return Some(body);
        }
    }
}

struct Pending {
    args: ICoreWebView2WebResourceRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
}

fn on_request(
    core: &Rc<Core<Win>>,
    view: ViewRef,
    args: ICoreWebView2WebResourceRequestedEventArgs,
) -> ComResult<()> {
    // SAFETY: called on the main thread; the deferral keeps the arguments
    // valid until it completes.
    let (url, method, headers, body, deferral) = unsafe {
        let request = args.Request()?;
        (
            text(|p| request.Uri(p)),
            text(|p| request.Method(p)),
            read_headers(&request)?,
            // A request without a body has no stream.
            request.Content().ok(),
            args.GetDeferral()?,
        )
    };
    let pending = Pending { args, deferral };
    let Some(target) = origin::route(&url) else {
        let refused = Response::text(StatusCode::BAD_REQUEST, "bad request\n");
        respond(
            core,
            &pending,
            refused.status,
            &refused.headers,
            b"bad request\n",
        );
        return Ok(());
    };
    let method = Method::from_bytes(method.as_bytes()).unwrap_or(Method::GET);
    let head = method == Method::HEAD;
    let mut r = Request::new(method, target);
    r.headers = headers;
    r.view = Some(view);
    if let Some(stream) = body {
        let Some(body) = read_body(&stream) else {
            let headers = HeaderMap::new();
            respond(core, &pending, StatusCode::PAYLOAD_TOO_LARGE, &headers, &[]);
            return Ok(());
        };
        r.body = body.freeze();
    }
    let handle = core.handle.clone();
    let pending = MainOnly::new(pending, handle.clone());
    let answer = Arc::clone(&core.options.handler).handle(r);
    let task = core.options.runtime.spawn(async move {
        // When the handler panics or the webview goes away, the deferral is
        // dropped and the request stays without an answer.
        let Response {
            status,
            headers,
            body,
        } = answer.await;
        // The webview wants all of it at once; what does not end comes
        // through messages (see crate::stream).
        let body = if head {
            Vec::new()
        } else {
            body.collect().await
        };
        handle.post(move |_| {
            if let Some(pending) = pending.take() {
                respond(&Win::current(), &pending, status, &headers, &body);
            }
        });
    });
    let webview = core.view(view).ok().and_then(|(_, v)| v.webview());
    if let Some(webview) = webview {
        let mut requests = webview.requests.borrow_mut();
        requests.retain(|t| !t.is_finished());
        requests.push(task.abort_handle());
    }
    Ok(())
}

fn respond(core: &Core<Win>, p: &Pending, status: StatusCode, headers: &HeaderMap, body: &[u8]) {
    let environment = core.native.environment.borrow().clone();
    // SAFETY: called on the main thread. The stream has a copy of the body.
    let answered = unsafe {
        let content = if body.is_empty() {
            None
        } else {
            SHCreateMemStream(Some(body))
        };
        environment
            .ok_or_else(|| windows::Win32::Foundation::E_ABORT.into())
            .and_then(|e| {
                e.CreateWebResourceResponse(
                    content.as_ref(),
                    i32::from(status.as_u16()),
                    &wide(wv2::reason(status)),
                    &wide(&wv2::header_text(headers)),
                )
            })
            .and_then(|r| p.args.SetResponse(&r))
            .and_then(|()| p.deferral.Complete())
    };
    if let Err(e) = answered {
        // Also when the page went away in the meantime.
        eprintln!("krate: a request could not be answered: {e}");
    }
}

impl Webview {
    fn log<T>(&self, what: &str, result: ComResult<T>) {
        if let Err(e) = result {
            eprintln!("krate: view {}: {what} failed: {e}", self.view);
        }
    }

    pub fn close(&self) {
        for task in self.requests.take() {
            task.abort();
        }
        drop(self.streams.take());
        // SAFETY: called on the main thread, once: the owner gave it up.
        self.log("closing", unsafe { self.controller.Close() });
    }

    pub fn place(&self, r: Rect) {
        let bounds = RECT {
            left: r.x,
            top: r.y,
            right: r.x + r.width,
            bottom: r.y + r.height,
        };
        // SAFETY: called on the main thread.
        self.log("placing", unsafe { self.controller.SetBounds(bounds) });
    }

    /// The window moved: menus and other surfaces of the page follow.
    pub fn moved(&self) {
        // SAFETY: called on the main thread.
        let _ = unsafe { self.controller.NotifyParentWindowPositionChanged() };
    }

    fn set_memory_target(&self, visible: bool, o: &crate::Options) {
        use krate_native_proto::manifest::MemoryProfile;
        // An older runtime does not have it.
        let Ok(page) = self.page.cast::<ICoreWebView2_19>() else {
            return;
        };
        let level = if visible && o.memory != MemoryProfile::Minimal {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        };
        // SAFETY: called on the main thread.
        let set = unsafe { page.SetMemoryUsageTargetLevel(level) };
        self.log("setting the memory target", set);
    }

    pub fn set_visible(&self, visible: bool) {
        if self.visible.replace(visible) == visible {
            return;
        }
        self.set_memory_target(visible, &Win::current().options);
        // SAFETY: called on the main thread.
        let set = unsafe { self.controller.SetIsVisible(visible) };
        self.log("showing", set);
    }

    pub fn set_clear(&self, clear: bool) {
        self.clear.set(clear);
        self.repaint_under();
    }

    /// The color under the page, which follows the theme of the window.
    pub fn repaint_under(&self) {
        let extra = Win::current().native.extra(Hwnd(parent(&self.controller)));
        let dark = extra.is_some_and(|e| e.dark.get());
        let c = crate::winlook::page_background(dark, self.clear.get());
        let color = COREWEBVIEW2_COLOR {
            A: c.a,
            R: c.r,
            G: c.g,
            B: c.b,
        };
        // An older runtime stays white.
        if let Ok(controller) = self.controller.cast::<ICoreWebView2Controller2>() {
            // SAFETY: called on the main thread.
            let set = unsafe { controller.SetDefaultBackgroundColor(color) };
            self.log("setting the background", set);
        }
    }

    pub fn focus(&self) {
        let reason = COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC;
        // SAFETY: called on the main thread. A window that is not shown yet
        // cannot have the keyboard.
        let _ = unsafe { self.controller.MoveFocus(reason) };
    }

    pub fn load(&self, url: &str) {
        // SAFETY: called on the main thread; the string is copied.
        self.log("loading", unsafe { self.page.Navigate(&wide(url)) });
    }

    pub fn url(&self) -> String {
        // SAFETY: called on the main thread.
        text(|p| unsafe { self.page.Source(p) })
    }

    pub fn run(&self, js: &str, answer: Option<Evaluated>) {
        let answer = answer.map(|answer| {
            let mut answer = Some(answer);
            ExecuteScriptCompletedHandler::create(Box::new(move |result, value: String| {
                com(|_| {
                    // The value is JSON: a string in quotes.
                    let text = result.ok().and_then(|()| serde_json::from_str(&value).ok());
                    if let Some(answer) = answer.take() {
                        answer(text.unwrap_or_default());
                    }
                    Ok(())
                })
            }))
        });
        // SAFETY: called on the main thread; the script is copied.
        let started = unsafe { self.page.ExecuteScript(&wide(js), answer.as_ref()) };
        self.log("running a script", started);
    }

    pub fn command(&self, command: &PageCommand) -> Result<()> {
        // The commands of the engine's own menu, on the element that has the
        // focus.
        let name = match command {
            PageCommand::Undo => "undo",
            PageCommand::Redo => "redo",
            PageCommand::Cut => "cut",
            PageCommand::Copy => "copy",
            PageCommand::Paste => "paste",
            PageCommand::SelectAll => "selectAll",
            PageCommand::Delete => "delete",
            PageCommand::Replace(word) => {
                let text = serde_json::json!({ "text": word });
                return self.devtools(w!("Input.insertText"), &text);
            }
            PageCommand::Inspect => {
                // SAFETY: called on the main thread.
                unsafe { self.page.OpenDevToolsWindow()? };
                return Ok(());
            }
            PageCommand::Learn => return Err(Error::Unsupported("the dictionary".into())),
        };
        let key = serde_json::json!({ "type": "rawKeyDown", "commands": [name] });
        self.devtools(w!("Input.dispatchKeyEvent"), &key)
    }

    fn devtools(&self, method: PCWSTR, parameters: &serde_json::Value) -> Result<()> {
        let parameters = wide(&parameters.to_string());
        // SAFETY: called on the main thread; the strings are copied.
        unsafe {
            self.page
                .CallDevToolsProtocolMethod(method, &parameters, None)?;
        }
        Ok(())
    }
}
