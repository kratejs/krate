//! Pages of the web in WebKitGTK.
//!
//! Each partition has a `WebKitWebContext` of its own. The app's scheme is
//! registered with another one, so no page here can load anything of the app,
//! and no view here is ever related to a view of the app. WebKitGTK does not
//! tell a frame's navigation from that of the page, so both obey the same
//! rules.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::ffi::{c_int, c_uint, c_void};
use std::fs::{DirBuilder, File};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::ffi::{NULL, Ptr, cstr, text};
use super::later::{failed, ready};
use super::window::View;
use super::{Gtk, Owned, api, app_dir, ask, callback, connect, connect_boxed};
use crate::dialog::Answer;
use crate::main_only::MainOnly;
use crate::remote::{
    BadCertificate, Capabilities, Credentials, Level, LoginRequest, Page, Partition, Proxy, Remote,
    RemoteEvent, Rules, Step, Store, judged,
};
use crate::site::SiteData;
use crate::{Error, Event, Result, ViewEventKind, ViewRef};

const NAVIGATION: c_int = 0;
const NEW_WINDOW: c_int = 1;

/// `WebKitLoadEvent`.
const COMMITTED: c_int = 2;
const FINISHED: c_int = 3;

/// `WebKitAuthenticationScheme`.
const CLIENT_CERTIFICATE: c_int = 7;
const SERVER_TRUST: c_int = 8;

/// `WEBKIT_USER_CONTENT_INJECT_TOP_FRAME` and
/// `WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START`.
const TOP_FRAME: c_int = 1;
const AT_START: c_int = 0;

const HANDLER: &str = "krateRemote";
const SEND: &str =
    "(function(){var h=window.webkit.messageHandlers.krateRemote;return h.postMessage.bind(h)})()";

/// Holds the partitions that end with the app.
const SHORT_LIVED: &str = "remote-tmp";

/// The engine's side of a partition.
struct Engine {
    context: Ptr,
    manager: Ptr,
}

/// A compiled `WebKitUserContentFilter`.
struct Filter(Ptr);

impl Drop for Filter {
    fn drop(&mut self) {
        // SAFETY: ours, and freed once.
        unsafe { (api().webkit.webkit_user_content_filter_unref)(self.0) };
    }
}

/// The directory of the partitions that are not kept. WebKit's own ephemeral
/// ones share what the user decided about certificates. A lock tells whether
/// the process of a directory still runs, also from another sandbox, where
/// numbers of processes say nothing.
struct Scratch {
    dir: PathBuf,
    _lock: File,
}

fn private_dir(dir: &Path) -> std::io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

impl Scratch {
    fn new(root: &Path) -> std::io::Result<Self> {
        let mut last = None;
        // Another process may sweep the directory before it is locked.
        for _ in 0..8 {
            let mut random = [0u8; 8];
            getrandom::fill(&mut random).map_err(|e| std::io::Error::other(e.to_string()))?;
            let dir = root.join(format!("{:016x}", u64::from_ne_bytes(random)));
            private_dir(&dir)?;
            let file = dir.join("lock");
            let locked = File::create(&file).and_then(|lock| {
                rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
                Ok(lock)
            });
            match locked {
                Ok(_lock) if file.exists() => return Ok(Self { dir, _lock }),
                Ok(_) => {}
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap_or_else(|| std::io::Error::other("no private directory")))
    }

    /// Removes what processes left that are gone.
    fn sweep(root: &Path) {
        for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
            let dir = entry.path();
            let free = File::open(dir.join("lock")).map_or(true, |lock| {
                let how = rustix::fs::FlockOperation::NonBlockingLockExclusive;
                rustix::fs::flock(&lock, how).is_ok()
            });
            if free {
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // A process of WebKit may still write; the next start takes the rest.
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What the app keeps for pages of the web.
#[derive(Default)]
pub struct Web {
    pub stores: crate::remote::Stores,
    engines: RefCell<BTreeMap<Partition, Rc<Engine>>>,
    filters: RefCell<BTreeMap<Partition, Filter>>,
    /// The `WebKitUserContentFilterStore`.
    compiler: OnceCell<Owned>,
    certificates: RefCell<HashMap<(Partition, String), Owned>>,
    scratch: RefCell<Option<Scratch>>,
}

impl Web {
    pub fn clean_up(&self) {
        drop(self.scratch.take());
    }
}

/// Every page of the web in a view, by the number of the view.
fn page_of(gtk: &Gtk, id: Ptr) -> Option<(Rc<View>, Rc<Page>)> {
    let (_, view) = gtk.view(ViewRef(id as usize as u64)).ok()?;
    let page = view.remote.clone()?;
    Some((view, page))
}

fn uri(view: Ptr) -> String {
    // SAFETY: the view is alive and owns the string.
    unsafe { text((api().webkit.webkit_web_view_get_uri)(view)) }
}

/// Whether a request has these headers.
fn has_headers(request: Ptr, wanted: &BTreeMap<String, String>) -> bool {
    // SAFETY: the request is alive and owns its headers, which own the
    // strings. Only a request over HTTP has any.
    unsafe {
        let headers = (api().webkit.webkit_uri_request_get_http_headers)(request);
        !headers.is_null()
            && wanted.iter().all(|(name, value)| {
                let name = cstr(name);
                let get = api().soup.soup_message_headers_get_one;
                text(get(headers, name.as_ptr())) == *value
            })
    }
}

fn address_of(request: Ptr) -> (String, String) {
    if request.is_null() {
        return Default::default();
    }
    let w = &api().webkit;
    // SAFETY: the request is alive and owns the strings.
    unsafe {
        (
            text((w.webkit_uri_request_get_uri)(request)),
            text((w.webkit_uri_request_get_http_method)(request)),
        )
    }
}

fn load(view: Ptr, url: &str, headers: &BTreeMap<String, String>) {
    let w = &api().webkit;
    let url = cstr(url);
    // SAFETY: the view is alive; WebKit copies the strings and takes a
    // reference to the request.
    unsafe {
        if headers.is_empty() {
            (w.webkit_web_view_load_uri)(view, url.as_ptr());
            return;
        }
        let Some(request) = Owned::new((w.webkit_uri_request_new)(url.as_ptr())) else {
            return;
        };
        let all = (w.webkit_uri_request_get_http_headers)(request.0);
        if !all.is_null() {
            for (name, value) in headers {
                let (name, value) = (cstr(name), cstr(value));
                (api().soup.soup_message_headers_replace)(all, name.as_ptr(), value.as_ptr());
            }
        }
        (w.webkit_web_view_load_request)(view, request.0);
    }
}

impl Gtk {
    fn tell(&self, view: ViewRef, event: RemoteEvent) {
        self.emit(Event::Remote { view, event });
    }

    fn data_dir(&self) -> PathBuf {
        app_dir("XDG_DATA_HOME", ".local/share", &self.options.app_id)
    }

    /// Removes the short-lived partitions of runs that crashed.
    pub fn sweep_partitions(&self) {
        Scratch::sweep(&self.data_dir().join(SHORT_LIVED));
    }

    fn partition_dir(&self, p: &Partition) -> std::io::Result<PathBuf> {
        if p.persistent {
            return Ok(self.data_dir().join(format!("remote-{}", p.name)));
        }
        let mut scratch = self.web.scratch.borrow_mut();
        let dir = match &*scratch {
            Some(s) => s.dir.clone(),
            None => {
                let made = Scratch::new(&self.data_dir().join(SHORT_LIVED))?;
                scratch.insert(made).dir.clone()
            }
        };
        Ok(dir.join(&p.name))
    }

    /// The context of a partition, made when it is first needed.
    fn engine(&self, store: &Store) -> Result<Rc<Engine>> {
        let p = &store.partition;
        if let Some(engine) = self.web.engines.borrow().get(p) {
            return Ok(engine.clone());
        }
        let made = self.partition_dir(p).and_then(|dir| {
            private_dir(&dir.join("cache"))?;
            Ok(dir)
        });
        let dir = made.map_err(|e| Error::failed(format!("the partition {:?}: {e}", p.name)))?;
        let w = &api().webkit;
        let path = |p: &Path| cstr(&p.to_string_lossy());
        // SAFETY: the arguments are name and value pairs that end with a
        // null, and WebKit copies them. The context keeps the manager alive,
        // and itself lives as long as the app.
        let engine = unsafe {
            let manager = (w.webkit_website_data_manager_new)(
                c"base-data-directory".as_ptr(),
                path(&dir).as_ptr(),
                c"base-cache-directory".as_ptr(),
                path(&dir.join("cache")).as_ptr(),
                std::ptr::null::<u8>(),
            );
            let context = (w.webkit_web_context_new_with_website_data_manager)(manager);
            if context.is_null() {
                return Err(Error::failed("WebKit could not create a web context"));
            }
            if p.persistent {
                let cookies = (w.webkit_website_data_manager_get_cookie_manager)(manager);
                let file = path(&dir.join("cookies.sqlite"));
                (w.webkit_cookie_manager_set_persistent_storage)(cookies, file.as_ptr(), 1);
            }
            Rc::new(Engine { context, manager })
        };
        connect(
            engine.context,
            "download-started",
            on_download as *const c_void,
            0,
        );
        if let Some(proxy) = &*store.proxy.borrow() {
            apply_proxy(&engine, proxy);
        }
        let mut engines = self.web.engines.borrow_mut();
        engines.insert(p.clone(), engine.clone());
        Ok(engine)
    }

    pub fn new_remote_webview(&self, page: &Page) -> Result<Ptr> {
        let engine = self.engine(&page.store)?;
        // SAFETY: the context is alive.
        let widget = unsafe { (api().webkit.webkit_web_view_new_with_context)(engine.context) };
        if widget.is_null() {
            return Err(Error::failed("WebKit could not create a webview"));
        }
        Ok(widget)
    }

    /// Signals and scripts of a new webview for a page of the web: none of
    /// those of the app.
    pub fn set_up_remote(&self, view: &View, page: &Page) {
        let (widget, id) = (view.widget(), view.id.0);
        super::memory::apply_settings(&self.options, widget);
        self.apply_agent(widget, page);
        let w = &api().webkit;
        // SAFETY: the view is alive and owns its settings and its manager.
        let scripts = unsafe {
            let settings = (w.webkit_web_view_get_settings)(widget);
            // Such a window reaches the policy instead of failing silently.
            (w.webkit_settings_set_javascript_can_open_windows_automatically)(settings, 1);
            (w.webkit_web_view_get_user_content_manager)(widget)
        };
        for (signal, handler) in [
            ("decide-policy", on_policy as *const c_void),
            ("create", on_create as *const c_void),
            ("load-changed", on_load as *const c_void),
            ("permission-request", on_permission as *const c_void),
            ("authenticate", on_login as *const c_void),
            (
                "load-failed-with-tls-errors",
                on_certificate as *const c_void,
            ),
            ("resource-load-started", on_resource as *const c_void),
        ] {
            connect(widget, signal, handler, id);
        }
        if let Some(js) = page.script(SEND) {
            let name = cstr(HANDLER);
            let js = cstr(&js);
            let signal = c"script-message-received::krateRemote";
            // SAFETY: the manager is alive; WebKit copies the strings and
            // takes a reference to the script.
            unsafe {
                (w.webkit_user_content_manager_register_script_message_handler)(
                    scripts,
                    name.as_ptr(),
                );
                connect_boxed(scripts, signal, on_message as *const c_void, view.id);
                let null = std::ptr::null();
                let script =
                    (w.webkit_user_script_new)(js.as_ptr(), TOP_FRAME, AT_START, null, null);
                (w.webkit_user_content_manager_add_script)(scripts, script);
                (w.webkit_user_script_unref)(script);
            }
        }
        self.apply_filter(widget, page);
    }

    fn apply_agent(&self, widget: Ptr, page: &Page) {
        let agent = page.agent();
        let text = cstr(&agent);
        let text = if agent.is_empty() {
            std::ptr::null()
        } else {
            text.as_ptr()
        };
        // SAFETY: the view is alive; the string is copied, and null restores
        // the engine's own.
        unsafe {
            let settings = (api().webkit.webkit_web_view_get_settings)(widget);
            (api().webkit.webkit_settings_set_user_agent)(settings, text);
        }
    }

    fn apply_filter(&self, widget: Ptr, page: &Page) {
        let w = &api().webkit;
        let filters = self.web.filters.borrow();
        // SAFETY: the view is alive and owns its manager, which takes a
        // reference to the filter.
        unsafe {
            let manager = (w.webkit_web_view_get_user_content_manager)(widget);
            (w.webkit_user_content_manager_remove_all_filters)(manager);
            if let Some(filter) = filters.get(&page.store.partition) {
                (w.webkit_user_content_manager_add_filter)(manager, filter.0);
            }
        }
    }

    /// The live webviews of a partition.
    fn pages_in(&self, store: &Rc<Store>) -> Vec<(Ptr, Rc<Page>)> {
        let windows = self.windows.borrow();
        let views = windows.values().flat_map(|w| w.live_views());
        views
            .filter_map(|v| {
                let page = v.remote.clone()?;
                Rc::ptr_eq(&page.store, store).then(|| (v.widget(), page))
            })
            .collect()
    }

    /// The new rules count from now on, all at once.
    fn use_rules(&self, store: &Rc<Store>, rules: Rules, filter: Option<Filter>) {
        store.rules.replace(rules);
        let old = {
            let mut filters = self.web.filters.borrow_mut();
            match filter {
                Some(f) => filters.insert(store.partition.clone(), f),
                None => filters.remove(&store.partition),
            }
        };
        for (widget, page) in self.pages_in(store) {
            self.apply_filter(widget, &page);
        }
        drop(old);
    }

    fn compiler(&self) -> Result<Ptr> {
        if let Some(compiler) = self.web.compiler.get() {
            return Ok(compiler.0);
        }
        let dir = self.data_dir().join("remote-filters");
        private_dir(&dir).map_err(|e| Error::failed(format!("creating {}: {e}", dir.display())))?;
        let dir = cstr(&dir.to_string_lossy());
        // SAFETY: the path is copied.
        let made = unsafe { (api().webkit.webkit_user_content_filter_store_new)(dir.as_ptr()) };
        let made =
            Owned::new(made).ok_or_else(|| Error::failed("WebKit has no place for the rules"))?;
        Ok(self.web.compiler.get_or_init(|| made).0)
    }
}

fn apply_proxy(engine: &Engine, proxy: &Proxy) {
    const DEFAULT: c_int = 0;
    const NONE: c_int = 1;
    const CUSTOM: c_int = 2;
    let w = &api().webkit;
    let set = w.webkit_website_data_manager_set_network_proxy_settings;
    // SAFETY: the manager is alive. The strings and the list live until the
    // settings have copied them, and WebKit copies those too.
    unsafe {
        match proxy {
            Proxy::System => set(engine.manager, DEFAULT, NULL),
            Proxy::Direct => set(engine.manager, NONE, NULL),
            Proxy::Fixed { url, bypass } => {
                let url = cstr(url);
                let hosts: Vec<_> = bypass.iter().map(|h| cstr(h)).collect();
                let mut list: Vec<_> = hosts.iter().map(|h| h.as_ptr()).collect();
                list.push(std::ptr::null());
                let settings = (w.webkit_network_proxy_settings_new)(url.as_ptr(), list.as_ptr());
                set(engine.manager, CUSTOM, settings);
                (w.webkit_network_proxy_settings_free)(settings);
            }
        }
    }
}

impl Remote for Gtk {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            observe: Level::All,
            block: Level::All,
            redirect: Level::Navigation,
            request_headers: Level::Navigation,
            user_agent: true,
            proxy: true,
            certificate_errors: true,
            client_certificates: true,
            auth: true,
            in_memory: true,
        }
    }

    fn post(&self, view: ViewRef, to: &str, message: &str) -> Result<()> {
        let view = self.live_view(view)?;
        let page = view.remote.as_ref().ok_or(Error::Closed)?;
        ask(view.widget(), &page.delivery(to, message)?, None);
        Ok(())
    }

    fn set_rules(&self, p: &Partition, rules: Rules, answer: Answer<Result<()>>) -> Result<()> {
        let store = self.web.stores.get(p);
        let round = store.start_round();
        let Some(json) = rules.content_blocker() else {
            self.use_rules(&store, rules, None);
            answer(Ok(()));
            return Ok(());
        };
        let compiler = self.compiler()?;
        let kind = if p.persistent { "kept" } else { "short" };
        let id = cstr(&format!("rules-{kind}-{}", p.name));
        let (ready, done) = ready(move |compiler, result| {
            let mut error = NULL;
            // SAFETY: the arguments of the callback; the filter is ours.
            let filter = unsafe {
                (api().webkit.webkit_user_content_filter_store_save_finish)(
                    compiler,
                    result,
                    &raw mut error,
                )
            };
            if filter.is_null() {
                return answer(Err(failed("compiling the rules", error)));
            }
            let filter = Filter(filter);
            if store.is_last(round) {
                super::current().use_rules(&store, rules, Some(filter));
            }
            answer(Ok(()));
        });
        // SAFETY: the bytes and the id are copied; the callback is told once.
        unsafe {
            let bytes = (api().glib.g_bytes_new)(json.as_ptr().cast(), json.len());
            (api().webkit.webkit_user_content_filter_store_save)(
                compiler,
                id.as_ptr(),
                bytes,
                NULL,
                ready,
                done,
            );
            (api().glib.g_bytes_unref)(bytes);
        }
        Ok(())
    }

    fn set_user_agent(&self, p: &Partition, agent: &str) -> Result<()> {
        let store = self.web.stores.get(p);
        store.agent.replace(agent.to_owned());
        for (widget, page) in self.pages_in(&store) {
            self.apply_agent(widget, &page);
        }
        Ok(())
    }

    fn set_proxy(&self, p: &Partition, proxy: Proxy) -> Result<()> {
        let store = self.web.stores.get(p);
        if let Some(engine) = self.web.engines.borrow().get(p) {
            apply_proxy(engine, &proxy);
        }
        store.proxy.replace(Some(proxy));
        Ok(())
    }

    fn set_client_certificate(
        &self,
        p: &Partition,
        host: &str,
        certificate: &Path,
        key: &Path,
    ) -> Result<()> {
        let path = |p: &Path| cstr(&p.to_string_lossy());
        let mut error = NULL;
        // SAFETY: the paths are copied, and the certificate is ours.
        let made = unsafe {
            (api().gio.g_tls_certificate_new_from_files)(
                path(certificate).as_ptr(),
                path(key).as_ptr(),
                &raw mut error,
            )
        };
        let made =
            Owned::new(made).ok_or_else(|| failed("reading the client certificate", error))?;
        let mut all = self.web.certificates.borrow_mut();
        all.insert((p.clone(), host.to_ascii_lowercase()), made);
        Ok(())
    }

    fn clear_partition(
        &self,
        p: &Partition,
        what: SiteData,
        answer: Answer<Result<()>>,
    ) -> Result<()> {
        let engine = self.engine(&*self.web.stores.get(p))?;
        super::site::clear(engine.manager, what, answer);
        Ok(())
    }
}

/// Every navigation and every link that wants a window of its own.
unsafe extern "C" fn on_policy(widget: Ptr, decision: Ptr, kind: c_int, id: Ptr) -> c_int {
    if kind != NAVIGATION && kind != NEW_WINDOW {
        // A page WebKit cannot show becomes a download, which is cancelled.
        return 0;
    }
    let w = &api().webkit;
    // SAFETY: WebKit passes a navigation decision for these two kinds.
    let request = unsafe {
        let action = (w.webkit_navigation_policy_decision_get_navigation_action)(decision);
        if action.is_null() {
            NULL
        } else {
            (w.webkit_navigation_action_get_request)(action)
        }
    };
    // Whatever goes wrong, a panic too, stops the navigation.
    let go = callback(false, |gtk| {
        let Some((view, page)) = page_of(gtk, id) else {
            return false;
        };
        let (url, method) = address_of(request);
        // The text of a frame, in its own attribute; no page can go there.
        if url == "about:srcdoc" && kind == NAVIGATION {
            return true;
        }
        let has = |wanted: &BTreeMap<_, _>| !request.is_null() && has_headers(request, wanted);
        match page.step(&url, &method, kind == NEW_WINDOW, has) {
            Step::Go => true,
            Step::Stop(event) => {
                gtk.tell(view.id, event);
                false
            }
            Step::Load { told, url, headers } => {
                if let Some(event) = told {
                    gtk.tell(view.id, event);
                }
                load(widget, &url, &headers);
                false
            }
        }
    });
    if go {
        return 0;
    }
    // SAFETY: the decision is still open.
    unsafe { (w.webkit_policy_decision_ignore)(decision) };
    1
}

/// `window.open`. There is never a second webview: what the view may show, it
/// shows itself. The page gets null.
unsafe extern "C" fn on_create(_: Ptr, action: Ptr, id: Ptr) -> Ptr {
    callback((), |gtk| {
        let Some((view, page)) = page_of(gtk, id) else {
            return;
        };
        // SAFETY: WebKit passes a live action.
        let request = unsafe { (api().webkit.webkit_navigation_action_get_request)(action) };
        let (url, method) = address_of(request);
        match page.step(&url, &method, true, |_| true) {
            Step::Stop(event) => gtk.tell(view.id, event),
            Step::Go => {}
            Step::Load { told, url, headers } => {
                if let Some(event) = told {
                    gtk.tell(view.id, event);
                }
                let id = view.id;
                // Not from inside the signal.
                gtk.handle.post(move |_| {
                    if let Ok(view) = super::current().live_view(id) {
                        load(view.widget(), &url, &headers);
                    }
                });
            }
        }
    });
    NULL
}

unsafe extern "C" fn on_load(widget: Ptr, event: c_int, id: Ptr) {
    if event != COMMITTED && event != FINISHED {
        return;
    }
    callback((), |gtk| {
        let Some((view, page)) = page_of(gtk, id) else {
            return;
        };
        let url = uri(widget);
        if event == COMMITTED {
            page.commit(&url);
            return;
        }
        gtk.tell(view.id, RemoteEvent::Loaded { url: url.clone() });
        gtk.emit(Event::View {
            view: view.id,
            kind: ViewEventKind::Navigated,
            path: url,
        });
    });
}

unsafe extern "C" fn on_resource(_: Ptr, resource: Ptr, request: Ptr, id: Ptr) {
    callback((), |gtk| {
        let Some((view, page)) = page_of(gtk, id) else {
            return;
        };
        // SAFETY: WebKit passes a live resource, which owns the string.
        let url = unsafe { text((api().webkit.webkit_web_resource_get_uri)(resource)) };
        let method = address_of(request).1;
        gtk.tell(view.id, page.requested(url, method));
    });
}

unsafe extern "C" fn on_permission(_: Ptr, request: Ptr, _: Ptr) -> c_int {
    // SAFETY: WebKit passes a live request.
    unsafe { (api().webkit.webkit_permission_request_deny)(request) };
    1
}

unsafe extern "C" fn on_download(_: Ptr, download: Ptr, _: Ptr) {
    // SAFETY: WebKit passes a live download.
    unsafe { (api().webkit.webkit_download_cancel)(download) };
}

unsafe extern "C" fn on_message(_: Ptr, result: Ptr, view: Ptr) {
    // SAFETY: the connection owns the box of `set_up_remote`.
    let view = unsafe { *view.cast::<ViewRef>() };
    callback((), |gtk| {
        let Ok((_, v)) = gtk.view(view) else { return };
        let Some(page) = v.remote.clone() else {
            return;
        };
        // SAFETY: WebKit passes a live result, which owns the value; the
        // string is ours.
        let said = unsafe {
            let value = (api().webkit.webkit_javascript_result_get_js_value)(result);
            if value.is_null() {
                return;
            }
            let s = (api().jsc.jsc_value_to_string)(value);
            let said = text(s.cast());
            (api().glib.g_free)(s);
            said
        };
        match page.message(&said, &page.origin()) {
            Some(event) => gtk.tell(view, event),
            None => eprintln!("krate: a message of a page in view {view} was dropped"),
        }
    });
}

/// The bits of `GTlsCertificateFlags`.
fn problems(flags: c_uint) -> Vec<&'static str> {
    let names = [
        "untrusted",
        "mismatch",
        "notYetValid",
        "expired",
        "revoked",
        "insecure",
    ];
    let bits = names.iter().enumerate();
    let mut all: Vec<_> = bits
        .filter(|(bit, _)| flags & 1 << bit != 0)
        .map(|(_, name)| *name)
        .collect();
    if all.is_empty() {
        all.push("unknown");
    }
    all
}

/// Loads the page again when the app takes the certificate, for this host in
/// this partition.
unsafe extern "C" fn on_certificate(
    _: Ptr,
    address: super::ffi::Str,
    certificate: Ptr,
    flags: c_uint,
    id: Ptr,
) -> c_int {
    // SAFETY: WebKit passes a string.
    let address = unsafe { text(address) };
    callback(0, |gtk| {
        let Some((view, page)) = page_of(gtk, id) else {
            return 0;
        };
        let host = url::Url::parse(&address).ok();
        let Some(host) = host.and_then(|u| u.host_str().map(str::to_owned)) else {
            return 0;
        };
        let (view, partition) = (view.id, page.store.partition.clone());
        let question = (gtk.options.judge.certificate)(BadCertificate {
            view,
            url: address.clone(),
            host: host.clone(),
            errors: problems(flags),
        });
        // SAFETY: WebKit passes a live certificate.
        let held = MainOnly::new(unsafe { Owned::share(certificate) }, gtk.handle.clone());
        judged(
            &gtk.options,
            &gtk.handle,
            question,
            move |_, allow: bool| {
                let Some(certificate) = held.take().filter(|_| allow) else {
                    return;
                };
                let gtk = super::current();
                // The view may be gone, and its page too.
                let Ok(view) = gtk.live_view(view) else {
                    return;
                };
                let Ok(engine) = gtk.engine(&gtk.web.stores.get(&partition)) else {
                    return;
                };
                let host = cstr(&host);
                // SAFETY: the context is alive; the host is copied.
                unsafe {
                    (api()
                        .webkit
                        .webkit_web_context_allow_tls_certificate_for_host)(
                        engine.context,
                        certificate.0,
                        host.as_ptr(),
                    );
                }
                load(view.widget(), &address, &BTreeMap::new());
            },
        );
        1
    })
}

fn answer_login(request: &Owned, credential: Ptr) {
    let w = &api().webkit;
    // SAFETY: the request is held; the credential is ours and copied.
    unsafe {
        if credential.is_null() {
            (w.webkit_authentication_request_cancel)(request.0);
        } else {
            (w.webkit_authentication_request_authenticate)(request.0, credential);
            (w.webkit_credential_free)(credential);
        }
    }
}

unsafe extern "C" fn on_login(_: Ptr, request: Ptr, id: Ptr) -> c_int {
    callback(0, |gtk| {
        let Some((view, page)) = page_of(gtk, id) else {
            return 0;
        };
        let w = &api().webkit;
        // SAFETY: WebKit passes a live request, which owns the strings.
        let (scheme, host, port, realm, proxy, retry) = unsafe {
            (
                (w.webkit_authentication_request_get_scheme)(request),
                text((w.webkit_authentication_request_get_host)(request)).to_ascii_lowercase(),
                (w.webkit_authentication_request_get_port)(request),
                text((w.webkit_authentication_request_get_realm)(request)),
                (w.webkit_authentication_request_is_for_proxy)(request) != 0,
                (w.webkit_authentication_request_is_retry)(request) != 0,
            )
        };
        if scheme == SERVER_TRUST {
            return 0;
        }
        // SAFETY: as above.
        let held = unsafe { Owned::share(request) };
        if scheme == CLIENT_CERTIFICATE {
            let all = gtk.web.certificates.borrow();
            let own = all.get(&(page.store.partition.clone(), host));
            // SAFETY: the certificate is alive; the credential takes a
            // reference to it, and is not kept.
            let credential = own.map_or(NULL, |c| unsafe {
                (w.webkit_credential_new_for_certificate)(c.0, 0)
            });
            answer_login(&held, credential);
            return 1;
        }
        let scheme = match scheme {
            2 => "basic",
            3 => "digest",
            4 => "form",
            5 => "ntlm",
            6 => "negotiate",
            _ => "other",
        };
        let question = (gtk.options.judge.login)(LoginRequest {
            view: view.id,
            host: format!("{host}:{port}"),
            realm,
            scheme: scheme.into(),
            proxy,
            retry,
        });
        let held = MainOnly::new(held, gtk.handle.clone());
        let then = move |_: &dyn crate::Desktop, answer: Option<Credentials>| {
            let Some(request) = held.take() else { return };
            let credential = answer.map_or(NULL, |c| {
                let (user, password) = (cstr(&c.user), cstr(&c.password));
                // SAFETY: the strings are copied, and nothing is kept.
                unsafe { (w.webkit_credential_new)(user.as_ptr(), password.as_ptr(), 0) }
            });
            answer_login(&request, credential);
        };
        judged(&gtk.options, &gtk.handle, question, then);
        1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_lived_partitions_go_with_their_process() {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).expect("random");
        let name = format!("krate-scratch-{:x}", u64::from_ne_bytes(random));
        let root = std::env::temp_dir().join(name);
        let live = Scratch::new(&root).expect("a directory");
        let dead = Scratch::new(&root).expect("a directory");
        std::fs::create_dir(live.dir.join("shop")).expect("a partition");
        // A crash gives the lock up and leaves the directory.
        let left = dead.dir.clone();
        rustix::fs::flock(&dead._lock, rustix::fs::FlockOperation::Unlock).expect("unlocked");
        std::mem::forget(dead);
        std::fs::create_dir(root.join("0-old")).expect("one without a lock");
        Scratch::sweep(&root);
        assert!(
            live.dir.join("shop").is_dir(),
            "a running app keeps its own"
        );
        assert!(!left.exists() && !root.join("0-old").exists());
        let dir = live.dir.clone();
        drop(live);
        assert!(!dir.exists());
        std::fs::remove_dir(&root).expect("nothing is left");
    }

    #[test]
    fn problems_have_names() {
        assert_eq!(problems(1 | 8), ["untrusted", "expired"]);
        assert_eq!(problems(64), ["unknown"]);
        assert_eq!(problems(0), ["unknown"]);
    }
}
