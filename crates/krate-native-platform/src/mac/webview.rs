//! Webviews: their settings, the navigation lock and what pages ask for.

use std::rc::Rc;

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSDraggingInfo, NSEvent, NSMenu, NSModalResponseOK, NSPasteboardURLReadingFileURLsOnlyKey,
    NSResponder, NSSpellChecker, NSView,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSHTTPURLResponse, NSNumber, NSObject,
    NSObjectNSKeyValueCoding, NSObjectProtocol, NSPoint, NSRect, NSString, NSURL, NSURLRequest,
};
use objc2_web_kit::{
    WKAudiovisualMediaTypes, WKDownload, WKFrameInfo, WKNavigation, WKNavigationAction,
    WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationResponse,
    WKNavigationResponsePolicy, WKOpenPanelParameters, WKProcessPool, WKSecurityOrigin,
    WKUIDelegate, WKWebView, WKWebViewConfiguration,
};

use super::engine::Controller;
use super::scheme::SchemeHandler;
use super::window::native_rect;
use super::{Mac, callback, downloads, media};
use crate::download::is_attachment;
use crate::layout::Rect;
use crate::menu::{ContextClick, ContextMode, PageCommand};
use crate::permission::Kind;
use crate::permission::mac::{DENY, GRANT, SCREEN_DENY, SCREEN_PROMPT, capture_kinds};
use crate::toolkit::{Core, Evaluated, Native};
use crate::{Error, Event, Options, Result, ViewRef, hit, origin};
use krate_native_proto::manifest::MemoryProfile;

/// `NSURLErrorCancelled`, and the error of a navigation the lock stopped.
pub const CANCELLED: isize = -999;
pub const STOPPED_BY_POLICY: isize = 102;

define_class!(
    // SAFETY: the overrides call WKWebView's own methods.
    #[unsafe(super(WKWebView, NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KrateWebView"]
    #[ivars = ViewRef]
    /// A webview that tells of dropped files and of its context menu.
    pub struct Web;

    impl Web {
        #[unsafe(method(performDragOperation:))]
        fn perform_drag(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            // Read first: WebKit may empty the pasteboard. The page still
            // gets its own event.
            let paths = dropped(info);
            let p = self.from_window(info.draggingLocation());
            // SAFETY: the same method of the superclass.
            let taken: bool = unsafe { msg_send![super(self), performDragOperation: info] };
            if !paths.is_empty() {
                let (x, y) = (p.x as i32, p.y as i32);
                let view = *self.ivars();
                callback((), |core| {
                    // What is dropped on a page of the web is not for the app.
                    if core.page_of(view).is_none() {
                        core.emit(Event::FilesDropped { view, paths, x, y });
                    }
                });
            }
            taken
        }

        #[unsafe(method(willOpenMenu:withEvent:))]
        fn will_open_menu(&self, menu: &NSMenu, event: &NSEvent) {
            // SAFETY: the same method of the superclass.
            let () = unsafe { msg_send![super(self), willOpenMenu: menu, withEvent: event] };
            callback((), |core| {
                if core.page_of(*self.ivars()).is_none() {
                    on_menu(core, self, menu, event);
                }
            });
        }
    }
);

impl Web {
    /// A position in the view, from its top.
    fn from_window(&self, p: NSPoint) -> NSPoint {
        let mut p = self.convertPoint_fromView(p, None);
        if !self.isFlipped() {
            p.y = self.bounds().size.height - p.y;
        }
        p
    }
}

fn dropped(info: &ProtocolObject<dyn NSDraggingInfo>) -> Vec<std::path::PathBuf> {
    // SAFETY: the options have the type the key asks for.
    let found = unsafe {
        let classes = NSArray::from_slice(&[<NSURL as objc2::ClassType>::class()]);
        let yes = NSNumber::new_bool(true);
        let yes: &AnyObject = &yes;
        let options = NSDictionary::from_slices(&[NSPasteboardURLReadingFileURLsOnlyKey], &[yes]);
        info.draggingPasteboard()
            .readObjectsForClasses_options(&classes, Some(&options))
    };
    let Some(found) = found else {
        return Vec::new();
    };
    let urls = found.iter().filter_map(|o| o.downcast::<NSURL>().ok());
    urls.filter_map(|u| Some(u.path()?.to_string().into()))
        .collect()
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KratePageDelegate"]
    #[ivars = ViewRef]
    pub struct PageDelegate;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for PageDelegate {}

    // SAFETY: the methods have the types of the protocol.
    unsafe impl WKNavigationDelegate for PageDelegate {
        /// WebKit does not say why.
        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn process_gone(&self, _: &WKWebView) {
            let view = *self.ivars();
            let reason = "crashed";
            callback((), |core| core.emit(Event::ViewCrashed { view, reason }));
        }

        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            _: &WKWebView,
            action: &WKNavigationAction,
            decision: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            // A panic must not let the navigation through.
            let policy = callback(WKNavigationActionPolicy::Cancel, |core| {
                on_action(core, *self.ivars(), action)
            });
            decision.call((policy,));
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(
            &self,
            _: &WKWebView,
            response: &WKNavigationResponse,
            decision: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
        ) {
            let policy = callback(WKNavigationResponsePolicy::Cancel, |core| {
                on_response(core, *self.ivars(), response)
            });
            decision.call((policy,));
        }

        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn action_downloads(&self, _: &WKWebView, _: &WKNavigationAction, d: &WKDownload) {
            callback((), |core| downloads::started(core, *self.ivars(), d));
        }

        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn response_downloads(&self, _: &WKWebView, _: &WKNavigationResponse, d: &WKDownload) {
            callback((), |core| downloads::started(core, *self.ivars(), d));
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
    }

    // SAFETY: the methods have the types of the protocol.
    unsafe impl WKUIDelegate for PageDelegate {
        #[unsafe(method(webViewDidClose:))]
        fn did_close(&self, _: &WKWebView) {
            callback((), |core| core.page_closed(*self.ivars()));
        }

        /// `<input type="file">` does nothing without this.
        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn open_panel(
            &self,
            _: &WKWebView,
            parameters: &WKOpenPanelParameters,
            _: &WKFrameInfo,
            chosen: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>,
        ) {
            let Some(panel) = super::dialogs::open_panel(self.mtm()) else {
                chosen.call((std::ptr::null_mut(),));
                return;
            };
            // SAFETY: called on the main thread, as the whole delegate.
            unsafe {
                panel.setAllowsMultipleSelection(parameters.allowsMultipleSelection());
                panel.setCanChooseDirectories(parameters.allowsDirectories());
            }
            if panel.runModal() == NSModalResponseOK {
                chosen.call((Retained::as_ptr(&panel.URLs()).cast_mut(),));
            } else {
                chosen.call((std::ptr::null_mut(),));
            }
        }
    }

    // WebKit asks for the screen, and older ones for the location, with
    // methods that are not in the protocol. All of them take the decision as
    // a number.
    impl PageDelegate {
        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn wants_capture(
            &self,
            _: &WKWebView,
            origin: &WKSecurityOrigin,
            _: &WKFrameInfo,
            capture: isize,
            decision: &DynBlock<dyn Fn(isize)>,
        ) {
            self.wants(origin, capture_kinds(capture), [GRANT, DENY], decision);
        }

        #[unsafe(method(_webView:requestDisplayCapturePermissionForOrigin:initiatedByFrame:withSystemAudio:decisionHandler:))]
        fn wants_screen(
            &self,
            _: &WKWebView,
            origin: &WKSecurityOrigin,
            _: &WKFrameInfo,
            _audio: bool,
            decision: &DynBlock<dyn Fn(isize)>,
        ) {
            let answers = [SCREEN_PROMPT, SCREEN_DENY];
            self.wants(origin, vec![Kind::Screen], answers, decision);
        }

        #[unsafe(method(webView:requestGeolocationPermissionForOrigin:initiatedByFrame:decisionHandler:))]
        fn wants_location(
            &self,
            _: &WKWebView,
            origin: &WKSecurityOrigin,
            _: &WKFrameInfo,
            decision: &DynBlock<dyn Fn(isize)>,
        ) {
            self.wants(origin, vec![Kind::Location], [GRANT, DENY], decision);
        }

        #[unsafe(method(_webView:requestGeolocationPermissionForOrigin:initiatedByFrame:decisionHandler:))]
        fn wants_location_early(
            &self,
            _: &WKWebView,
            origin: &WKSecurityOrigin,
            _: &WKFrameInfo,
            decision: &DynBlock<dyn Fn(isize)>,
        ) {
            self.wants(origin, vec![Kind::Location], [GRANT, DENY], decision);
        }
    }
);

impl PageDelegate {
    fn new(mtm: MainThreadMarker, view: ViewRef) -> Retained<Self> {
        // SAFETY: the initializer of NSObject.
        unsafe { msg_send![super(Self::alloc(mtm).set_ivars(view)), init] }
    }

    fn wants(
        &self,
        origin: &WKSecurityOrigin,
        kinds: Vec<Kind>,
        answers: [isize; 2],
        decision: &DynBlock<dyn Fn(isize)>,
    ) {
        let asked = callback(false, |core| {
            media::asked(core, *self.ivars(), origin, kinds, answers, decision);
            true
        });
        // WebKit insists on an answer.
        if !asked {
            decision.call((answers[1],));
        }
    }

    fn failed(&self, error: &NSError) {
        if [CANCELLED, STOPPED_BY_POLICY].contains(&error.code()) {
            return;
        }
        let message = error.localizedDescription();
        eprintln!(
            "krate: view {} could not load a page: {message}",
            self.ivars()
        );
        callback((), |core| core.page_loaded(*self.ivars()));
    }
}

/// A link to a file is a download, and every other navigation has to pass the
/// lock.
fn on_action(
    core: &Rc<Core<Mac>>,
    view: ViewRef,
    action: &WKNavigationAction,
) -> WKNavigationActionPolicy {
    // SAFETY: called on the main thread with a live action.
    if unsafe { action.shouldPerformDownload() } {
        // SAFETY: as above.
        let url = unsafe { action.request().URL().and_then(|u| u.absoluteString()) };
        let url = url.map(|u| u.to_string()).unwrap_or_default();
        if origin::route(&url).is_none() {
            return WKNavigationActionPolicy::Download;
        }
        downloads::fetch(core, view, url, true);
        return WKNavigationActionPolicy::Cancel;
    }
    if on_navigation(core, view, action) {
        WKNavigationActionPolicy::Allow
    } else {
        WKNavigationActionPolicy::Cancel
    }
}

/// A page that wants to be a file, or that WebKit cannot show, is a download.
fn on_response(
    core: &Rc<Core<Mac>>,
    view: ViewRef,
    response: &WKNavigationResponse,
) -> WKNavigationResponsePolicy {
    // SAFETY: called on the main thread with a live response.
    let (shown, response) = unsafe { (response.canShowMIMEType(), response.response()) };
    let attached = response
        .downcast_ref::<NSHTTPURLResponse>()
        .and_then(|r| r.valueForHTTPHeaderField(&NSString::from_str("Content-Disposition")))
        .is_some_and(|d| is_attachment(&d.to_string()));
    let url = response.URL().and_then(|u| u.absoluteString());
    let url = url.map(|u| u.to_string()).unwrap_or_default();
    let attached = attached || core.native.tasks.is_file(view, &url);
    if shown && !attached {
        return WKNavigationResponsePolicy::Allow;
    }
    if origin::route(&url).is_none() {
        return WKNavigationResponsePolicy::Download;
    }
    downloads::fetch(core, view, url, false);
    WKNavigationResponsePolicy::Cancel
}

/// The navigation lock: a page of the app stays on the app origin.
fn on_navigation(core: &Core<Mac>, view: ViewRef, action: &WKNavigationAction) -> bool {
    // SAFETY: called on the main thread with a live action.
    let (url, in_frame, opens) = unsafe {
        let url = action.request().URL().and_then(|u| u.absoluteString());
        let frame = action.targetFrame();
        (
            url.map(|u| u.to_string()).unwrap_or_default(),
            frame.as_ref().is_some_and(|f| !f.isMainFrame()),
            // Without a target it wants a new window, which there is none.
            frame.is_none(),
        )
    };
    let allowed = if in_frame {
        origin::allowed_in_frame(&url)
    } else {
        !opens && origin::allowed(&url)
    };
    if !allowed {
        core.navigation_blocked(view, url);
    }
    allowed
}

/// The pool in which all webviews share one web process, where WebKit still
/// has the switch.
#[allow(deprecated)]
pub fn process_pool(mtm: MainThreadMarker) -> Retained<WKProcessPool> {
    let with = sel!(_initWithConfiguration:);
    let single = sel!(setUsesSingleWebProcess:);
    let class = <WKProcessPool as objc2::ClassType>::class();
    let configuration = AnyClass::get(c"_WKProcessPoolConfiguration")
        .filter(|c| c.responds_to_instance(single) && class.responds_to_instance(with));
    // SAFETY: the selectors were looked up, and have these types since
    // macOS 10.13. The scheme is registered before any webview exists.
    unsafe {
        let pool = match configuration {
            Some(c) => {
                let c: Retained<AnyObject> = msg_send![c, new];
                let () = msg_send![&*c, setUsesSingleWebProcess: true];
                msg_send![WKProcessPool::alloc(mtm), _initWithConfiguration: &*c]
            }
            None => WKProcessPool::new(mtm),
        };
        let scheme = NSString::from_str("krate");
        // Without these the pages are no secure context and have no fetch.
        if pool.respondsToSelector(sel!(_registerURLSchemeAsSecure:)) {
            let () = msg_send![&*pool, _registerURLSchemeAsSecure: &*scheme];
        }
        if pool.respondsToSelector(sel!(_registerURLSchemeAsCORSEnabled:)) {
            let () = msg_send![&*pool, _registerURLSchemeAsCORSEnabled: &*scheme];
        }
        pool
    }
}

trait HasInstances {
    fn responds_to_instance(&self, sel: Sel) -> bool;
}

impl HasInstances for AnyClass {
    fn responds_to_instance(&self, sel: Sel) -> bool {
        self.instance_method(sel).is_some()
    }
}

pub struct Webview {
    pub view: ViewRef,
    pub web: Retained<Web>,
    /// WebKit does not hold on to it.
    _delegate: Retained<NSObject>,
}

/// Who hears of navigations and who of the page's other wishes, and the
/// object that is both.
type Delegates<'a> = (
    &'a ProtocolObject<dyn WKNavigationDelegate>,
    &'a ProtocolObject<dyn WKUIDelegate>,
    Retained<NSObject>,
);

fn configure(
    mtm: MainThreadMarker,
    o: &Options,
    pool: &WKProcessPool,
    extensions: Option<&Controller>,
    view: ViewRef,
) -> Retained<WKWebViewConfiguration> {
    // SAFETY: everything is called on the main thread. The private setters
    // take one BOOL and are only sent where they exist.
    unsafe {
        let config = WKWebViewConfiguration::new(mtm);
        #[allow(deprecated)]
        config.setProcessPool(pool);
        if let Some(extensions) = extensions {
            extensions.attach(&config);
        }
        let handler = SchemeHandler::new(mtm, view);
        config.setURLSchemeHandler_forURLScheme(
            Some(ProtocolObject::from_ref(&*handler)),
            &NSString::from_str("krate"),
        );
        tune(o, &config);
        config
    }
}

/// The settings that pages of the app and of the web share.
pub fn tune(o: &Options, config: &WKWebViewConfiguration) {
    // SAFETY: as above.
    unsafe {
        let preferences = config.preferences();
        if o.debug {
            let yes = NSNumber::new_bool(true);
            let key = NSString::from_str("developerExtrasEnabled");
            preferences.setValue_forKey(Some(&yes), &key);
        }
        let mock = std::env::var_os("KRATE_NATIVE_MOCK_CAPTURE").is_some_and(|v| !v.is_empty());
        if mock && preferences.respondsToSelector(sel!(_setMockCaptureDevicesEnabled:)) {
            let () = msg_send![&*preferences, _setMockCaptureDevicesEnabled: true];
        }
        if o.memory == MemoryProfile::Performance {
            return;
        }
        preferences.setJavaScriptCanOpenWindowsAutomatically(false);
        if !o.features.media {
            config.setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::All);
        }
        macro_rules! switch_off {
            ($unused:expr, $($selector:tt)*) => {
                if $unused && preferences.respondsToSelector(sel!($($selector)*)) {
                    let () = msg_send![&*preferences, $($selector)* false];
                }
            };
        }
        switch_off!(!o.features.webgl, _setWebGLEnabled:);
        switch_off!(!o.features.webaudio, _setWebAudioEnabled:);
        switch_off!(!o.features.webrtc && !mock, _setMediaDevicesEnabled:);
        switch_off!(true, _setUsesPageCache:);
    }
}

impl Webview {
    pub fn new(
        mtm: MainThreadMarker,
        o: &Options,
        pool: &WKProcessPool,
        extensions: Option<&Controller>,
        view: ViewRef,
    ) -> Self {
        let config = configure(mtm, o, pool, extensions, view);
        let delegate = PageDelegate::new(mtm, view);
        let navigation = ProtocolObject::from_ref(&*delegate);
        let ui = ProtocolObject::from_ref(&*delegate);
        let keep = delegate.clone().into_super();
        Self::with(mtm, o, &config, view, (navigation, ui, keep))
    }

    pub fn with(
        mtm: MainThreadMarker,
        o: &Options,
        config: &WKWebViewConfiguration,
        view: ViewRef,
        (navigation, ui, keep): Delegates<'_>,
    ) -> Self {
        let web = Web::alloc(mtm).set_ivars(view);
        // SAFETY: the designated initializer; the delegates outlive the view.
        let web: Retained<Web> = unsafe {
            let web: Retained<Web> =
                msg_send![super(web), initWithFrame: NSRect::ZERO, configuration: config];
            web.setNavigationDelegate(Some(navigation));
            web.setUIDelegate(Some(ui));
            // New in macOS 13.3.
            if o.debug && web.respondsToSelector(sel!(setInspectable:)) {
                web.setInspectable(true);
            }
            web
        };
        Self {
            view,
            web,
            _delegate: keep,
        }
    }

    pub fn close(&self) {
        // SAFETY: called on the main thread.
        unsafe {
            self.web.stopLoading();
            self.web.setNavigationDelegate(None);
            self.web.setUIDelegate(None);
        }
        self.web.removeFromSuperview();
    }

    pub fn place(&self, r: Rect) {
        self.web.setFrame(native_rect(r));
    }

    pub fn load(&self, url: &str) {
        let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else {
            eprintln!("krate: {url:?} is no address");
            return;
        };
        // SAFETY: called on the main thread.
        unsafe { self.web.loadRequest(&NSURLRequest::requestWithURL(&url)) };
    }

    pub fn url(&self) -> String {
        // SAFETY: called on the main thread.
        let url = unsafe { self.web.URL() };
        let text = url.and_then(|u| u.absoluteString());
        text.map(|u| u.to_string()).unwrap_or_default()
    }

    pub fn run(&self, js: &str, answer: Option<Evaluated>) {
        let answer = answer.map(|answer| {
            let answer = std::cell::Cell::new(Some(answer));
            RcBlock::new(move |value: *mut AnyObject, _: *mut NSError| {
                // SAFETY: WebKit passes an object or null.
                let value = unsafe { value.as_ref() };
                let text = value.and_then(|v| v.downcast_ref::<NSString>());
                let text = text.map(|t| t.to_string()).unwrap_or_default();
                if let Some(answer) = answer.take() {
                    callback((), |_| answer(text));
                }
            })
        });
        // SAFETY: called on the main thread; WebKit copies the block.
        unsafe {
            self.web
                .evaluateJavaScript_completionHandler(&NSString::from_str(js), answer.as_deref());
        }
    }

    pub fn command(&self, command: &PageCommand) -> Result<()> {
        let action = match command {
            PageCommand::Undo => sel!(undo:),
            PageCommand::Redo => sel!(redo:),
            PageCommand::Cut => sel!(cut:),
            PageCommand::Copy => sel!(copy:),
            PageCommand::Paste => sel!(paste:),
            PageCommand::SelectAll => sel!(selectAll:),
            PageCommand::Delete => sel!(delete:),
            PageCommand::Replace(word) => {
                let word = serde_json::Value::from(word.as_str());
                self.run(
                    &format!("document.execCommand('insertText',false,{word});0"),
                    None,
                );
                return Ok(());
            }
            PageCommand::Inspect => return self.inspect(),
            PageCommand::Learn => return self.learn(),
        };
        if !self.web.respondsToSelector(action) {
            return Err(Error::Unsupported("the command".into()));
        }
        // SAFETY: the actions of the responder chain take the sender.
        let _: Option<Retained<AnyObject>> = unsafe {
            let nobody: Option<&AnyObject> = None;
            let () = objc2::runtime::MessageReceiver::send_message(&*self.web, action, (nobody,));
            None
        };
        Ok(())
    }

    fn inspect(&self) -> Result<()> {
        // SAFETY: both are private and only used where they exist.
        unsafe {
            if self.web.respondsToSelector(sel!(_inspector)) {
                let inspector: Option<Retained<NSObject>> = msg_send![&*self.web, _inspector];
                if let Some(i) = inspector.filter(|i| i.respondsToSelector(sel!(show))) {
                    let () = msg_send![&*i, show];
                    return Ok(());
                }
            }
        }
        Err(Error::Unsupported("the inspector".into()))
    }

    /// Learns the word that is selected, which a right click on a misspelled
    /// one does.
    fn learn(&self) -> Result<()> {
        self.run(
            "String(getSelection()).trim()",
            Some(Box::new(|word| {
                if !word.is_empty() {
                    NSSpellChecker::sharedSpellChecker().learnWord(&NSString::from_str(&word));
                }
            })),
        );
        Ok(())
    }
}

/// A right click. The menu holds WebKit's own items already.
fn on_menu(core: &std::rc::Rc<Core<Mac>>, web: &Web, menu: &NSMenu, event: &NSEvent) {
    let view = *web.ivars();
    let policy = core.right_clicked(view);
    match policy.mode {
        ContextMode::Default => {}
        ContextMode::None => menu.removeAllItems(),
        ContextMode::Extend => {
            let window = core.view(view).ok().map(|(w, _)| w.id);
            core.native
                .menus
                .extend(web.mtm(), menu, &policy.items, window);
        }
        ContextMode::Custom => {
            let mut click = ContextClick {
                kinds: vec!["page"],
                inspectable: core.options.debug,
                ..ContextClick::default()
            };
            // The words WebKit offers are items of its menu.
            for item in menu.itemArray() {
                // SAFETY: every menu item has the property since macOS 10.12.
                let id: Option<Retained<NSString>> = unsafe { msg_send![&*item, identifier] };
                match id.map(|i| i.to_string()).as_deref() {
                    Some("WKMenuItemIdentifierSpellingGuess") => {
                        click.suggestions.push(item.title().to_string());
                    }
                    Some(
                        "WKMenuItemIdentifierLearnSpelling" | "WKMenuItemIdentifierNoGuessesFound",
                    ) => click.kinds.push("editable"),
                    _ => {}
                }
            }
            menu.removeAllItems();
            // The event of the menu tells no place in newer versions of macOS.
            let at = web.window().and_then(|w| core.native.press.place_in(&w));
            let p = web.from_window(at.unwrap_or_else(|| event.locationInWindow()));
            let place = core.place_of(view);
            (click.x, click.y) = (p.x as i32, p.y as i32);
            (click.window_x, click.window_y) = (click.x + place.x, click.y + place.y);
            let js = hit::script(click.x, click.y);
            let answer: Evaluated = Box::new(move |answer| {
                hit::add(&mut click, &answer);
                if !click.suggestions.is_empty() {
                    click.misspelled.clone_from(&click.selection_text);
                }
                Mac::current().emit(Event::ContextMenu { view, click });
            });
            if let Some(webview) = core.view(view).ok().and_then(|(_, v)| v.webview()) {
                webview.run(&js, Some(answer));
            }
        }
    }
}
