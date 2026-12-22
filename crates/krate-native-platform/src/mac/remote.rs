//! Pages of the web in WKWebView.
//!
//! Such a webview has a configuration of its own: another data store and
//! process pool, no handler for the app's scheme and no script of the app.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{CString, c_char, c_void};
use std::rc::Rc;

use block2::{DynBlock, RcBlock};
use objc2::encode::{Encoding, RefEncode};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{
    AllocAnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, Message,
    define_class, msg_send, sel,
};
use objc2_foundation::{
    NSData, NSError, NSMutableArray, NSMutableURLRequest, NSObject, NSString, NSURL,
    NSURLAuthenticationChallenge, NSURLCredential, NSURLCredentialPersistence,
    NSURLProtectionSpace, NSURLRequest, NSURLSessionAuthChallengeDisposition as Disposition,
    NSUUID,
};
use objc2_web_kit::{
    WKContentRuleList, WKContentRuleListStore, WKNavigation, WKNavigationAction,
    WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationResponse,
    WKNavigationResponsePolicy, WKProcessPool, WKScriptMessage, WKScriptMessageHandler,
    WKSecurityOrigin, WKUIDelegate, WKUserContentController, WKUserScript,
    WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
};

use super::webview::{CANCELLED, STOPPED_BY_POLICY, Webview};
use super::{Mac, callback};
use crate::dialog::Answer;
use crate::main_only::MainOnly;
use crate::permission::mac::{DENY, SCREEN_DENY};
use crate::remote::{
    BadCertificate, Capabilities, Credentials, Level, LoginRequest, Page, Partition, Proxy, Rules,
    Store, data_store_id, judged, origin_of,
};
use crate::toolkit::{Core, Native};
use crate::{Error, Event, Options, Result, ViewRef};

const HANDLER: &str = "krateRemote";
const SEND: &str =
    "(function(){var h=window.webkit.messageHandlers.krateRemote;return h.postMessage.bind(h)})()";

/// `SecTrust` of the Security framework.
#[repr(C)]
struct Trust {
    _opaque: [u8; 0],
}

// SAFETY: the name is the one of the framework's headers.
unsafe impl RefEncode for Trust {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__SecTrust", &[]));
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecTrustEvaluateWithError(trust: *mut Trust, error: *mut *mut c_void) -> bool;
    fn SecTrustGetCertificateAtIndex(trust: *mut Trust, index: isize) -> *mut c_void;
    fn SecCertificateCopyData(certificate: *mut c_void) -> *mut NSData;
}

/// The engine's side of a partition.
struct Engine {
    store: Retained<WKWebsiteDataStore>,
    pool: Retained<WKProcessPool>,
}

/// What the app keeps for pages of the web.
#[derive(Default)]
pub struct Web {
    engines: RefCell<HashMap<Partition, Rc<Engine>>>,
    lists: RefCell<HashMap<Partition, Retained<WKContentRuleList>>>,
    /// The certificates the app has accepted, by partition and host.
    accepted: RefCell<HashSet<(Partition, String, Vec<u8>)>>,
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KrateRemoteDelegate"]
    #[ivars = ViewRef]
    pub struct RemoteDelegate;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for RemoteDelegate {}

    // SAFETY: the methods have the types of the protocol.
    unsafe impl WKNavigationDelegate for RemoteDelegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            _: &WKWebView,
            action: &WKNavigationAction,
            decision: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            // A panic must not let the navigation through.
            let go = callback(false, |core| on_navigation(core, *self.ivars(), action, false));
            decision.call((if go {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            },));
        }

        /// What cannot be shown would be a download.
        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(
            &self,
            _: &WKWebView,
            response: &WKNavigationResponse,
            decision: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
        ) {
            // SAFETY: called on the main thread with a live response.
            let shown = unsafe { response.canShowMIMEType() };
            decision.call((if shown {
                WKNavigationResponsePolicy::Allow
            } else {
                WKNavigationResponsePolicy::Cancel
            },));
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn did_commit(&self, web: &WKWebView, _: Option<&WKNavigation>) {
            // SAFETY: called on the main thread.
            let url = unsafe { web.URL() }.and_then(|u| u.absoluteString());
            let url = url.map(|u| u.to_string()).unwrap_or_default();
            callback((), |core| core.page_committed(*self.ivars(), &url));
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish(&self, _: &WKWebView, _: Option<&WKNavigation>) {
            callback((), |core| core.page_loaded(*self.ivars()));
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn did_fail(&self, _: &WKWebView, _: Option<&WKNavigation>, error: &NSError) {
            self.failed(error);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn did_fail_early(&self, _: &WKWebView, _: Option<&WKNavigation>, error: &NSError) {
            self.failed(error);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn process_gone(&self, _: &WKWebView) {
            let view = *self.ivars();
            let reason = "crashed";
            callback((), |core| core.emit(Event::ViewCrashed { view, reason }));
        }

        #[unsafe(method(webView:didReceiveAuthenticationChallenge:completionHandler:))]
        fn challenged(
            &self,
            _: &WKWebView,
            challenge: &NSURLAuthenticationChallenge,
            answer: &DynBlock<dyn Fn(Disposition, *mut NSURLCredential)>,
        ) {
            let handled = callback(false, |core| {
                on_challenge(core, *self.ivars(), challenge, answer);
                true
            });
            // WebKit insists on an answer.
            if !handled {
                let cancel = Disposition::CancelAuthenticationChallenge;
                answer.call((cancel, std::ptr::null_mut()));
            }
        }
    }

    // SAFETY: the method has the type of the protocol.
    unsafe impl WKScriptMessageHandler for RemoteDelegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn said(&self, _: &WKUserContentController, message: &WKScriptMessage) {
            // SAFETY: called on the main thread with a live message.
            let (body, frame) = unsafe { (message.body(), message.frameInfo()) };
            // SAFETY: as above.
            let (main, origin) = unsafe { (frame.isMainFrame(), frame.securityOrigin()) };
            let Some(text) = body.downcast_ref::<NSString>().filter(|_| main) else {
                return;
            };
            let (text, origin) = (text.to_string(), origin_text(&origin));
            callback((), |core| core.page_said(*self.ivars(), &text, &origin));
        }
    }

    // SAFETY: the method has the type of the protocol.
    unsafe impl WKUIDelegate for RemoteDelegate {
        #[unsafe(method(webViewDidClose:))]
        fn did_close(&self, _: &WKWebView) {
            callback((), |core| core.page_closed(*self.ivars()));
        }
    }

    // Methods whose types the protocol names by classes that are not needed
    // here, or that are not in it. Each takes its decision as a number.
    impl RemoteDelegate {
        /// `window.open`. There is never a second webview: what the view may
        /// show, it shows itself. The page gets null.
        #[unsafe(method(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn opens(
            &self,
            _: &WKWebView,
            _: &WKWebViewConfiguration,
            action: &WKNavigationAction,
            _: &AnyObject,
        ) -> *mut WKWebView {
            callback(false, |core| on_navigation(core, *self.ivars(), action, true));
            std::ptr::null_mut()
        }

        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn wants_capture(
            &self,
            _: &WKWebView,
            _: &WKSecurityOrigin,
            _: &AnyObject,
            _: isize,
            decision: &DynBlock<dyn Fn(isize)>,
        ) {
            decision.call((DENY,));
        }

        #[unsafe(method(_webView:requestDisplayCapturePermissionForOrigin:initiatedByFrame:withSystemAudio:decisionHandler:))]
        fn wants_screen(
            &self,
            _: &WKWebView,
            _: &WKSecurityOrigin,
            _: &AnyObject,
            _: bool,
            decision: &DynBlock<dyn Fn(isize)>,
        ) {
            decision.call((SCREEN_DENY,));
        }

        #[unsafe(method(webView:requestGeolocationPermissionForOrigin:initiatedByFrame:decisionHandler:))]
        fn wants_location(
            &self,
            _: &WKWebView,
            _: &WKSecurityOrigin,
            _: &AnyObject,
            decision: &DynBlock<dyn Fn(isize)>,
        ) {
            decision.call((DENY,));
        }

        #[unsafe(method(_webView:requestGeolocationPermissionForOrigin:initiatedByFrame:decisionHandler:))]
        fn wants_location_early(
            &self,
            _: &WKWebView,
            _: &WKSecurityOrigin,
            _: &AnyObject,
            decision: &DynBlock<dyn Fn(isize)>,
        ) {
            decision.call((DENY,));
        }
    }
);

impl RemoteDelegate {
    fn new(mtm: MainThreadMarker, view: ViewRef) -> Retained<Self> {
        // SAFETY: the initializer of NSObject.
        unsafe { msg_send![super(Self::alloc(mtm).set_ivars(view)), init] }
    }

    fn failed(&self, error: &NSError) {
        if [CANCELLED, STOPPED_BY_POLICY].contains(&error.code()) {
            return;
        }
        let (view, why) = (self.ivars(), error.localizedDescription());
        eprintln!("krate: view {view} could not load a page of the web: {why}");
        callback((), |core| core.page_loaded(*view));
    }
}

fn origin_text(origin: &WKSecurityOrigin) -> String {
    // SAFETY: called on the main thread.
    let (scheme, host, port) = unsafe {
        (
            origin.protocol().to_string(),
            origin.host().to_string(),
            origin.port(),
        )
    };
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host
    };
    // Zero is the default of the scheme.
    let port = if port > 0 {
        format!(":{port}")
    } else {
        String::new()
    };
    origin_of(&format!("{scheme}://{host}{port}"))
}

fn on_navigation(
    core: &Core<Mac>,
    view: ViewRef,
    action: &WKNavigationAction,
    popup: bool,
) -> bool {
    // SAFETY: called on the main thread with a live action.
    let (request, frame, file) = unsafe {
        (
            action.request(),
            action.targetFrame(),
            action.shouldPerformDownload(),
        )
    };
    if file {
        return false;
    }
    let url = request.URL().and_then(|u| u.absoluteString());
    let url = url.map(|u| u.to_string()).unwrap_or_default();
    // SAFETY: as above.
    if !popup && frame.as_ref().is_some_and(|f| unsafe { !f.isMainFrame() }) {
        return core.judge_frame(view, &url);
    }
    let method = request.HTTPMethod();
    let method = method.map(|m| m.to_string()).unwrap_or_default();
    let has = |wanted: &BTreeMap<String, String>| has_headers(&request, wanted);
    let go = core.judge(view, &url, &method, popup || frame.is_none(), has);
    // WebKit tells of nothing but navigations.
    if let Some(page) = core.page_of(view).filter(|_| go) {
        core.tell(view, page.requested(url, method));
    }
    go
}

fn has_headers(request: &NSURLRequest, wanted: &BTreeMap<String, String>) -> bool {
    wanted.iter().all(|(name, value)| {
        let has = request.valueForHTTPHeaderField(&NSString::from_str(name));
        has.is_some_and(|v| v.to_string() == *value)
    })
}

type Answered = RcBlock<dyn Fn(Disposition, *mut NSURLCredential)>;

fn finish(answer: &Answered, how: Disposition, with: Option<&NSURLCredential>) {
    let with = with.map_or(std::ptr::null_mut(), |c| std::ptr::from_ref(c).cast_mut());
    answer.call((how, with));
}

/// The certificate of a server, as its bytes.
///
/// # Safety
/// `trust` is a live trust object.
unsafe fn leaf(trust: *mut Trust) -> Vec<u8> {
    // SAFETY: the certificate belongs to the trust; the data is a copy of
    // ours, and CFData is NSData.
    unsafe {
        let certificate = SecTrustGetCertificateAtIndex(trust, 0);
        if certificate.is_null() {
            return Vec::new();
        }
        let data = Retained::from_raw(SecCertificateCopyData(certificate));
        data.map(|d| d.to_vec()).unwrap_or_default()
    }
}

/// The credential that takes a certificate as it is.
fn trusting(space: &NSURLProtectionSpace) -> Option<Retained<NSURLCredential>> {
    // SAFETY: the methods have these types, and the credential holds on to
    // the trust.
    unsafe {
        let trust: *mut Trust = msg_send![space, serverTrust];
        (!trust.is_null()).then(|| msg_send![NSURLCredential::class(), credentialForTrust: trust])
    }
}

/// WebKit hands out a stand-in that passes every message on to the real
/// challenge, and has none of its methods. The checks of a debug build look for
/// them.
fn real(challenge: &NSURLAuthenticationChallenge) -> Retained<NSURLAuthenticationChallenge> {
    // SAFETY: every object has this method. What takes the messages of a
    // challenge is one.
    let behind: Option<Retained<NSURLAuthenticationChallenge>> =
        unsafe { msg_send![challenge, forwardingTargetForSelector: sel!(protectionSpace)] };
    behind.unwrap_or_else(|| challenge.retain())
}

fn on_challenge(
    core: &Core<Mac>,
    view: ViewRef,
    challenge: &NSURLAuthenticationChallenge,
    answer: &DynBlock<dyn Fn(Disposition, *mut NSURLCredential)>,
) {
    let answer: Answered = answer.copy();
    let Some(page) = core.page_of(view) else {
        finish(&answer, Disposition::CancelAuthenticationChallenge, None);
        return;
    };
    let challenge = real(challenge);
    let space = challenge.protectionSpace();
    let host = space.host().to_string().to_ascii_lowercase();
    let port = space.port();
    let method = space.authenticationMethod().to_string();
    let method = method.trim_start_matches("NSURLAuthenticationMethod");
    if method == "ServerTrust" {
        // SAFETY: the method has this type; the trust lives as long as the
        // space, and nobody asks for the reason.
        let (fine, certificate) = unsafe {
            let trust: *mut Trust = msg_send![&*space, serverTrust];
            if trust.is_null() || SecTrustEvaluateWithError(trust, std::ptr::null_mut()) {
                (true, Vec::new())
            } else {
                (false, leaf(trust))
            }
        };
        if fine {
            finish(&answer, Disposition::PerformDefaultHandling, None);
            return;
        }
        let key = (page.store.partition.clone(), host.clone(), certificate);
        if core.native.web.accepted.borrow().contains(&key) {
            let with = trusting(&space);
            finish(&answer, Disposition::UseCredential, with.as_deref());
            return;
        }
        let question = (core.options.judge.certificate)(BadCertificate {
            view,
            url: format!("https://{host}:{port}/"),
            host,
            // The system does not say more.
            errors: vec!["untrusted"],
        });
        let held = MainOnly::new((answer, space), core.handle.clone());
        judged(
            &core.options,
            &core.handle,
            question,
            move |_, allow: bool| {
                let Some((answer, space)) = held.take() else {
                    return;
                };
                if allow && !key.2.is_empty() {
                    Mac::current().native.web.accepted.borrow_mut().insert(key);
                    let with = trusting(&space);
                    finish(&answer, Disposition::UseCredential, with.as_deref());
                } else {
                    finish(&answer, Disposition::CancelAuthenticationChallenge, None);
                }
            },
        );
        return;
    }
    let scheme = match method {
        "HTTPBasic" => "basic",
        "HTTPDigest" => "digest",
        "NTLM" => "ntlm",
        "Negotiate" => "negotiate",
        // A certificate of the client: the system shows none by itself.
        _ => {
            finish(&answer, Disposition::PerformDefaultHandling, None);
            return;
        }
    };
    let question = (core.options.judge.login)(LoginRequest {
        view,
        host: format!("{host}:{port}"),
        realm: space.realm().map(|r| r.to_string()).unwrap_or_default(),
        scheme: scheme.into(),
        proxy: space.isProxy(),
        retry: challenge.previousFailureCount() > 0,
    });
    let held = MainOnly::new(answer, core.handle.clone());
    let then = move |_: &dyn crate::Desktop, given: Option<Credentials>| {
        let Some(answer) = held.take() else { return };
        let Some(c) = given else {
            finish(&answer, Disposition::CancelAuthenticationChallenge, None);
            return;
        };
        let with = NSURLCredential::credentialWithUser_password_persistence(
            &NSString::from_str(&c.user),
            &NSString::from_str(&c.password),
            NSURLCredentialPersistence::None,
        );
        finish(&answer, Disposition::UseCredential, Some(&with));
    };
    judged(&core.options, &core.handle, question, then);
}

fn has_class_method(class: &AnyClass, sel: objc2::runtime::Sel) -> bool {
    class.class_method(sel).is_some()
}

/// Whether a partition can have its own proxy, which came with macOS 14.
fn has_proxies() -> bool {
    let set = sel!(setProxyConfigurations:);
    WKWebsiteDataStore::class().instance_method(set).is_some()
}

pub fn capabilities() -> Capabilities {
    Capabilities {
        observe: Level::Navigation,
        block: Level::All,
        redirect: Level::Navigation,
        request_headers: Level::Navigation,
        user_agent: true,
        proxy: has_proxies(),
        certificate_errors: true,
        // One needs an identity in the keychain.
        client_certificates: false,
        auth: true,
        in_memory: true,
    }
}

/// Functions of the Network framework that came with macOS 14.
struct Network {
    endpoint: unsafe extern "C" fn(*const c_char, *const c_char) -> *mut AnyObject,
    http: unsafe extern "C" fn(*mut AnyObject, *mut AnyObject) -> *mut AnyObject,
    socks: unsafe extern "C" fn(*mut AnyObject) -> *mut AnyObject,
    exclude: unsafe extern "C" fn(*mut AnyObject, *const c_char),
}

impl Network {
    fn load() -> Option<Self> {
        // SAFETY: the library stays loaded, and the functions have the types
        // of its headers.
        unsafe {
            let library = libc::dlopen(c"/usr/lib/libnetwork.dylib".as_ptr(), libc::RTLD_NOW);
            if library.is_null() {
                return None;
            }
            let find = |name: &std::ffi::CStr| {
                let f = libc::dlsym(library, name.as_ptr());
                (!f.is_null()).then_some(f)
            };
            Some(Self {
                endpoint: std::mem::transmute(find(c"nw_endpoint_create_host")?),
                http: std::mem::transmute(find(c"nw_proxy_config_create_http_connect")?),
                socks: std::mem::transmute(find(c"nw_proxy_config_create_socksv5")?),
                exclude: std::mem::transmute(find(c"nw_proxy_config_add_excluded_domain")?),
            })
        }
    }

    fn proxy(&self, url: &str, bypass: &[String]) -> Option<Retained<AnyObject>> {
        let url = url::Url::parse(url).ok()?;
        let host = CString::new(url.host_str()?.trim_matches(['[', ']'])).ok()?;
        let socks = url.scheme() == "socks5";
        let default = if socks { 1080 } else { 80 };
        let port = CString::new(url.port_or_known_default().unwrap_or(default).to_string()).ok()?;
        // SAFETY: the objects are ours, and the strings are copied.
        unsafe {
            let endpoint = Retained::from_raw((self.endpoint)(host.as_ptr(), port.as_ptr()))?;
            let endpoint = Retained::as_ptr(&endpoint).cast_mut();
            let made = if socks {
                (self.socks)(endpoint)
            } else {
                (self.http)(endpoint, std::ptr::null_mut())
            };
            let made = Retained::from_raw(made)?;
            for host in bypass {
                if let Ok(host) = CString::new(host.as_str()) {
                    (self.exclude)(Retained::as_ptr(&made).cast_mut(), host.as_ptr());
                }
            }
            Some(made)
        }
    }
}

/// WebKit has no word for going direct when the system has a proxy, so that
/// is the same as the setting of the system.
fn apply_proxy(engine: &Engine, proxy: &Proxy) -> Result<()> {
    if !has_proxies() {
        return Err(Error::Unsupported(
            "the proxy of a partition before macOS 14".into(),
        ));
    }
    let all = NSMutableArray::<AnyObject>::new();
    if let Proxy::Fixed { url, bypass } = proxy {
        let made = Network::load().and_then(|n| n.proxy(url, bypass));
        let made = made.ok_or_else(|| Error::failed(format!("macOS takes no proxy {url:?}")))?;
        all.addObject(&made);
    }
    // SAFETY: the method was looked up and takes an array of these.
    let () = unsafe { msg_send![&*engine.store, setProxyConfigurations: &*all] };
    Ok(())
}

/// Through text, because the binding for bytes describes its argument in a way
/// the class does not, and the check of a debug build ends the program there.
fn uuid(bytes: [u8; 16]) -> Retained<NSUUID> {
    let mut text = String::with_capacity(36);
    for (n, b) in bytes.iter().enumerate() {
        if matches!(n, 4 | 6 | 8 | 10) {
            text.push('-');
        }
        text.push_str(&format!("{b:02X}"));
    }
    NSUUID::initWithUUIDString(NSUUID::alloc(), &NSString::from_str(&text))
        .expect("16 bytes make an id")
}

impl Mac {
    fn engine(&self, store: &Store) -> Result<Rc<Engine>> {
        let p = &store.partition;
        if let Some(engine) = self.web.engines.borrow().get(p) {
            return Ok(engine.clone());
        }
        let class = WKWebsiteDataStore::class();
        let named = has_class_method(class, sel!(dataStoreForIdentifier:));
        // SAFETY: called on the main thread; the method was looked up.
        let data = unsafe {
            if p.persistent && named {
                let id = uuid(data_store_id(&p.name));
                WKWebsiteDataStore::dataStoreForIdentifier(&id, self.mtm)
            } else if p.persistent && p.name != "default" {
                return Err(Error::Unsupported(
                    "a partition that is kept, before macOS 14 (a name without persist: works)"
                        .into(),
                ));
            } else {
                // Rather in memory than in the store of the app.
                WKWebsiteDataStore::nonPersistentDataStore(self.mtm)
            }
        };
        let engine = Rc::new(Engine {
            store: data,
            // SAFETY: called on the main thread.
            pool: unsafe { WKProcessPool::new(self.mtm) },
        });
        if let Some(proxy) = &*store.proxy.borrow() {
            // A page must not go around the proxy it was given.
            apply_proxy(&engine, proxy)?;
        }
        let mut engines = self.web.engines.borrow_mut();
        engines.insert(p.clone(), engine.clone());
        Ok(engine)
    }

    pub fn new_remote_webview(
        &self,
        o: &Options,
        view: ViewRef,
        page: &Page,
    ) -> Result<Rc<Webview>> {
        let engine = self.engine(&page.store)?;
        let delegate = RemoteDelegate::new(self.mtm, view);
        // SAFETY: called on the main thread. The controller holds on to the
        // delegate, which only knows the number of the view.
        let config = unsafe {
            let config = WKWebViewConfiguration::new(self.mtm);
            config.setProcessPool(&engine.pool);
            config.setWebsiteDataStore(&engine.store);
            let scripts = config.userContentController();
            if let Some(js) = page.script(SEND) {
                scripts.addScriptMessageHandler_name(
                    ProtocolObject::from_ref(&*delegate),
                    &NSString::from_str(HANDLER),
                );
                let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                    WKUserScript::alloc(self.mtm),
                    &NSString::from_str(&js),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    true,
                );
                scripts.addUserScript(&script);
            }
            if let Some(list) = self.web.lists.borrow().get(&page.store.partition) {
                scripts.addContentRuleList(list);
            }
            super::webview::tune(o, &config);
            // Such a window reaches the policy instead of failing silently.
            config
                .preferences()
                .setJavaScriptCanOpenWindowsAutomatically(true);
            config
        };
        let navigation = ProtocolObject::from_ref(&*delegate);
        let ui = ProtocolObject::from_ref(&*delegate);
        let keep = delegate.clone().into_super();
        let webview = Webview::with(self.mtm, o, &config, view, (navigation, ui, keep));
        webview.set_agent(&page.agent());
        Ok(Rc::new(webview))
    }

    pub fn compile_rules(
        &self,
        store: &Rc<Store>,
        rules: Rules,
        answer: Answer<Result<()>>,
    ) -> Result<()> {
        let round = store.start_round();
        let Some(json) = rules.content_blocker() else {
            use_rules(store, rules, None);
            answer(Ok(()));
            return Ok(());
        };
        let kind = if store.partition.persistent { "p" } else { "m" };
        let id = format!("krate-rules-{kind}:{}", store.partition.name);
        // SAFETY: called on the main thread.
        let compiler = unsafe { WKContentRuleListStore::defaultStore(self.mtm) };
        let compiler =
            compiler.ok_or_else(|| Error::failed("WebKit has no place for the rules"))?;
        let left = std::cell::Cell::new(Some((store.clone(), rules, answer)));
        let done = RcBlock::new(move |list: *mut WKContentRuleList, error: *mut NSError| {
            let Some((store, rules, answer)) = left.take() else {
                return;
            };
            // SAFETY: WebKit passes live objects or null.
            let (list, error) = unsafe { (Retained::retain(list), error.as_ref()) };
            callback((), |_| {
                let Some(list) = list else {
                    let why = error.map(|e| e.localizedDescription().to_string());
                    let why = why.unwrap_or_default();
                    return answer(Err(Error::failed(format!("compiling the rules: {why}"))));
                };
                if store.is_last(round) {
                    use_rules(&store, rules, Some(list));
                }
                answer(Ok(()));
            });
        });
        // SAFETY: as above; WebKit copies the block.
        unsafe {
            compiler.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                Some(&NSString::from_str(&id)),
                Some(&NSString::from_str(&json)),
                Some(&done),
            );
        }
        Ok(())
    }

    pub fn use_proxy(&self, store: &Rc<Store>, proxy: Proxy) -> Result<()> {
        if !has_proxies() {
            return Err(Error::Unsupported(
                "the proxy of a partition before macOS 14".into(),
            ));
        }
        let engine = self.engine(store)?;
        apply_proxy(&engine, &proxy)?;
        store.proxy.replace(Some(proxy));
        Ok(())
    }

    /// The data store of a partition, for the code of the app's own.
    pub fn store_of(&self, store: &Store) -> Result<Retained<WKWebsiteDataStore>> {
        Ok(self.engine(store)?.store.clone())
    }
}

/// The new rules count from now on, all at once.
fn use_rules(store: &Rc<Store>, rules: Rules, list: Option<Retained<WKContentRuleList>>) {
    let core = Mac::current();
    store.rules.replace(rules);
    for (webview, _) in core.webviews_in(store) {
        // SAFETY: called on the main thread.
        unsafe {
            let scripts = webview.web.configuration().userContentController();
            scripts.removeAllContentRuleLists();
            if let Some(list) = &list {
                scripts.addContentRuleList(list);
            }
        }
    }
    let mut lists = core.native.web.lists.borrow_mut();
    match list {
        Some(list) => drop(lists.insert(store.partition.clone(), list)),
        None => drop(lists.remove(&store.partition)),
    }
}

impl Webview {
    pub fn set_agent(&self, agent: &str) {
        let agent = (!agent.is_empty()).then(|| NSString::from_str(agent));
        // SAFETY: called on the main thread. Without one WebKit has its own.
        unsafe { self.web.setCustomUserAgent(agent.as_deref()) };
    }

    pub fn load_with(&self, url: &str, headers: &BTreeMap<String, String>) {
        let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else {
            eprintln!("krate: {url:?} is no address");
            return;
        };
        let request = NSMutableURLRequest::requestWithURL(&url);
        for (name, value) in headers {
            let (name, value) = (NSString::from_str(name), NSString::from_str(value));
            request.setValue_forHTTPHeaderField(Some(&value), &name);
        }
        // SAFETY: called on the main thread.
        unsafe { self.web.loadRequest(&request) };
    }
}
