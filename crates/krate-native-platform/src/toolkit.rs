//! Windows, views and layouts for a toolkit that only places rectangles.
//!
//! AppKit and Win32 have no widget that lays webviews out the way an app asks
//! for, so everything but the native calls is here, where it is tested without
//! either of them. GTK has such widgets and its own implementation.
//!
//! A native call can call back at once: destroying a window tells the app of
//! it before it returns. So no `RefCell` is borrowed across one.

mod chrome;
mod remote;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;

use self::chrome::Chrome;
use crate::badge::BadgeChange;
use crate::chrome::{
    ActivationPolicy, ChromeChange, ChromeState, Feature, JumpTask, Look, ShareItems, ThumbButton,
};
use crate::clipboard::Entry;
use crate::dialog::{Answer, Chosen, FileDialog, MessageDialog, Pressed};
use crate::download::Downloads;
use crate::engine::{DevTools, Endpoint, Extensions};
use crate::layout::{Axis, Divider, Layout, Rect};
use crate::memstat::WebProcess;
use crate::menu::{ContextOf, ContextPolicy, MenuItem, PageCommand};
use crate::origin;
use crate::page::{FindOptions, PdfOptions, STOP_FIND, Search, ZoomKey};
use crate::power::{Awake, Sample};
use crate::remote::{
    Capabilities, Page, Policy, Proxy, Remote, RemoteEvent, Rules, Store, Stores, no_scripts,
};
use crate::restore::{MEMORY_PRESSURE, PageState, READ_STATE, clean_route};
use crate::screen::Display;
use crate::settle::{self, Line, Pages, Shown, Told};
use crate::shortcut::Shortcut;
use crate::site::{Cookie, SiteData};
use crate::theme::{Appearance, Source};
use crate::tray::TrayIcon;
use crate::{
    AppHandle, Desktop, Error, Event, ORIGIN, Options, Picture, Result, ViewEventKind, ViewOptions,
    ViewRef, WindowCommand, WindowEventKind, WindowOptions, WindowRef, WindowState,
};

/// How long the pages of a window that is released have to tell their state.
/// Nobody waits for it: the window is hidden already.
const WAIT: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 10_000 });

pub type Evaluated = Box<dyn FnOnce(String)>;
/// Gets the number of matches of a search.
pub type Found = Box<dyn FnOnce(u32)>;

/// The space for the views of a window, in the units of the toolkit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Client {
    pub width: i32,
    pub height: i32,
    /// Units for each pixel of a page.
    pub scale: f64,
}

/// What the toolkit does. Sizes and positions of views are in its own units,
/// those of windows in the pixels of a page.
pub trait Native: Sized + 'static {
    type Window: Clone;
    type Webview: Clone;
    /// The width of a divider between views, in the pixels of a page.
    const DIVIDER: i32;
    /// How far beside a divider a pointer still grabs it.
    const SLOP: i32;
    /// The app has one menu bar, not each window its own.
    const ONE_BAR: bool = false;
    /// The system draws window buttons over a hidden title bar, in colors the
    /// app may choose.
    const OVERLAYS: bool = false;
    const APP_FEATURES: &'static [Feature] = &[];

    /// The app, on the main thread.
    fn current() -> Rc<Core<Self>>;

    /// [`Self::ONE_BAR`], for a backend that learns it when it runs.
    fn one_bar(&self) -> bool {
        Self::ONE_BAR
    }
    /// [`Self::APP_FEATURES`] in the same way.
    fn app_features(&self) -> &'static [Feature] {
        Self::APP_FEATURES
    }

    /// Creates a window that is not shown yet.
    fn new_window(
        &self,
        id: WindowRef,
        options: &WindowOptions,
        look: &Look,
    ) -> Result<Self::Window>;
    fn show_first(&self, window: &Self::Window);
    /// Creates a webview, or starts to: then it is `None`, and
    /// [`Core::webview_ready`] gets it. One for a page of the web has a
    /// partition of its own and nothing of the app.
    fn new_webview(
        &self,
        window: &Self::Window,
        view: ViewRef,
        remote: Option<&Rc<Page>>,
    ) -> Result<Option<Self::Webview>>;
    /// Ends the requests of a webview and frees it.
    fn destroy_webview(&self, webview: Self::Webview);
    /// Calls [`Core::window_gone`], now or soon.
    fn destroy_window(&self, window: &Self::Window);
    /// Any command but `Close`, `SetDecorated`, `SetPreventClose` and
    /// `Release`.
    fn command(&self, window: &Self::Window, command: &WindowCommand);
    /// The state, but not whether the window is decorated.
    fn state(&self, window: &Self::Window) -> WindowState;
    /// The outer edges of a window, in the units of its position.
    fn frame(&self, window: &Self::Window) -> Rect;
    fn displays(&self) -> Result<Vec<Display>>;
    fn client(&self, window: &Self::Window) -> Client;
    fn place(&self, webview: &Self::Webview, rect: Rect);
    /// The space between the views has to be drawn again.
    fn dividers_moved(&self, window: &Self::Window);
    /// The page can be seen, or no more.
    fn set_visible(&self, _webview: &Self::Webview, _visible: bool) {}
    fn focus(&self, window: &Self::Window, webview: &Self::Webview);
    fn load(&self, webview: &Self::Webview, url: &str);
    fn url(&self, webview: &Self::Webview) -> String;

    // Pages of the web, which take the engine of a browser.
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    /// Loads an address with more headers.
    fn load_with(&self, webview: &Self::Webview, url: &str, _: &BTreeMap<String, String>) {
        self.load(webview, url);
    }
    /// An empty one is that of the engine.
    fn set_agent(&self, _: &Self::Webview, _agent: &str) {}
    /// Makes the rules those of the store, as soon as the engine has them.
    fn set_rules(&self, _: &Rc<Store>, _: Rules, _: Answer<Result<()>>) -> Result<()> {
        Err(no_web())
    }
    fn set_proxy(&self, _: &Rc<Store>, _: Proxy) -> Result<()> {
        Err(no_web())
    }
    fn clear_partition(&self, _: &Rc<Store>, _: SiteData, _: Answer<Result<()>>) -> Result<()> {
        Err(no_web())
    }

    fn run(&self, webview: &Self::Webview, js: &str);
    /// Runs JavaScript that makes a string. The answer is empty when it
    /// failed.
    fn ask(&self, webview: &Self::Webview, js: &str, answer: Evaluated);
    /// See [`Desktop::query`].
    fn query(&self, _: &Self::Webview, _expression: &str, _: Answer<crate::Queried>) -> Result<()> {
        Err(Error::Unsupported("a direct query".into()))
    }

    fn page_command(&self, webview: &Self::Webview, command: &PageCommand) -> Result<()>;
    fn zoom(&self, webview: &Self::Webview) -> Result<f64>;
    /// See [`Pages::ANSWERS`].
    const ANSWERS: u32 = 3;
    /// The units of the toolkit for each pixel of a page; `None` when the page
    /// knows them as its `devicePixelRatio`.
    fn ratio(&self, webview: &Self::Webview) -> Option<f64> {
        Some(self.zoom(webview).unwrap_or(1.0))
    }
    fn set_zoom(&self, webview: &Self::Webview, zoom: f64) -> Result<()>;
    /// Highlights a match, the first one of a `fresh` search.
    fn find(
        &self,
        webview: &Self::Webview,
        text: &str,
        options: FindOptions,
        fresh: bool,
        found: Found,
    );
    /// Takes the highlight of a search away.
    fn stop_find(&self, webview: &Self::Webview) {
        self.run(webview, STOP_FIND);
    }
    /// Makes a PNG.
    fn capture(&self, webview: &Self::Webview, answer: Answer<Result<Bytes>>) -> Result<()>;
    /// The same of the whole page, for a toolkit that can.
    fn capture_whole(&self, webview: &Self::Webview, answer: Answer<Result<Bytes>>) -> Result<()> {
        self.capture(webview, answer)
    }
    fn print_pdf(
        &self,
        _: &Self::Window,
        _: &Self::Webview,
        _: &PdfOptions,
        _to: &Path,
        _: Answer<Result<()>>,
    ) -> Result<()> {
        Err(Error::Unsupported("printing to a PDF".into()))
    }
    fn print(&self, _: &Self::Window, _: &Self::Webview) -> Result<()> {
        Err(Error::Unsupported("printing".into()))
    }
    /// The processes behind webviews, and what keeps some of them unknown.
    fn web_processes(&self, _: &[Self::Webview]) -> (Vec<(u32, WebProcess)>, Vec<String>) {
        (Vec::new(), Vec::new())
    }
    fn endpoint(&self, _: &Options) -> Option<Endpoint> {
        None
    }
    fn devtools(&self) -> Option<&dyn DevTools> {
        None
    }
    fn extensions(&self, _: &Options) -> Option<&dyn Extensions> {
        None
    }
    /// Shows a menu bar in a window, or in the app with [`Self::ONE_BAR`].
    fn set_bar(&self, window: Option<&Self::Window>, items: &[MenuItem]) -> Result<()>;
    /// Shows a menu until the user chooses. This, like the dialogs, may run
    /// an event loop.
    fn popup(
        &self,
        id: WindowRef,
        window: &Self::Window,
        items: &[MenuItem],
        at: Option<(i32, i32)>,
    );
    /// An error when there is no dialog that chooses files.
    fn can_choose_files(&self) -> Result<()> {
        Ok(())
    }
    fn file_dialog(
        &self,
        parent: Option<Self::Window>,
        dialog: &FileDialog,
        answer: Answer<Chosen>,
    );
    fn message_dialog(
        &self,
        parent: Option<Self::Window>,
        dialog: &MessageDialog,
        answer: Answer<Pressed>,
    );
    fn read_clipboard(&self, format: &str) -> Result<Option<Bytes>>;
    fn clipboard_formats(&self) -> Result<Vec<String>>;
    fn write_clipboard(&self, entries: Vec<Entry>) -> Result<()>;

    fn features(&self) -> Vec<Feature>;
    /// Makes a window that looks like `old` look like `new`.
    fn set_look(&self, window: &Self::Window, old: &Look, new: &Look) -> Result<()>;
    /// Adds what only the toolkit knows.
    fn read_chrome(&self, window: &Self::Window, state: &mut ChromeState);
    /// Whether what is behind a webview shows through its page.
    fn set_clear(&self, _: &Self::Webview, _clear: bool) {}
    /// Does what a double click on a title bar does on this system. False
    /// when that is to maximize the window.
    fn title_bar_double_click(&self, _: &Self::Window) -> bool {
        false
    }
    /// Any change that is neither about the look nor has a method here.
    fn change_chrome(&self, window: &Self::Window, change: &ChromeChange) -> Result<()>;
    fn set_tabbing(&self, _: &Self::Window, _id: &str, _mode: &str) {}
    /// The windows in the tab group of a window; none when it is alone.
    fn tabs(&self, _: &Self::Window) -> Vec<WindowRef> {
        Vec::new()
    }
    fn begin_sheet(&self, _parent: &Self::Window, _child: &Self::Window) {}
    /// Calls [`Core::sheet_ended`], now or soon.
    fn end_sheet(&self, _parent: &Self::Window, _child: &Self::Window) {}
    fn set_thumbs(&self, _: &Self::Window, _: &[ThumbButton]) -> Result<()> {
        Err(Feature::ThumbButtons.missing())
    }
    fn set_jump_list(&self, _: &[JumpTask]) -> Result<()> {
        Err(Feature::JumpList.missing())
    }
    /// Shows the share menu. This may run an event loop.
    fn share(&self, _: &Self::Window, _: &ShareItems) {}
    fn take_shortcut(&self, _name: &str, _: &Shortcut) -> Result<()> {
        Err(Error::Unsupported("a global shortcut".into()))
    }
    fn give_shortcut(&self, _name: &str) {}
    /// Cancels a download of the engine, if there is such a one.
    fn cancel_running(&self, _id: u64) -> bool {
        false
    }
    fn cookies(&self, _url: &str, _: Answer<Result<Vec<Cookie>>>) -> Result<()> {
        Err(no_cookies())
    }
    fn set_cookie(&self, _url: &str, _: &Cookie, _: Answer<Result<()>>) -> Result<()> {
        Err(no_cookies())
    }
    fn delete_cookie(&self, _url: &str, _name: &str, _: Answer<Result<()>>) -> Result<()> {
        Err(no_cookies())
    }
    fn clear_site_data(&self, _: SiteData, _: Answer<Result<()>>) -> Result<()> {
        Err(no_cookies())
    }
    fn power(&self) -> Result<Sample> {
        Err(Error::Unsupported("power information".into()))
    }
    fn stay_awake(&self, _reason: &str, _display: bool) -> Result<Awake> {
        Err(Error::Unsupported("keeping the machine awake".into()))
    }
    fn appearance(&self) -> Result<Appearance> {
        Err(Error::Unsupported("the theme of the system".into()))
    }
    /// Dresses every window, also those that come later.
    fn set_theme(&self, _: Source) {}
    /// The same with what the choice comes to, for a toolkit that cannot ask the
    /// system.
    fn set_scheme(&self, source: Source, _dark: bool) {
        self.set_theme(source);
    }
    /// Shows, changes or removes the tray icon.
    fn set_tray(&self, _: Option<&TrayIcon>) -> Result<()> {
        Err(Error::Unsupported("a tray icon".into()))
    }
    fn change_badge(&self, _: &BadgeChange) -> Result<()> {
        Err(Error::Unsupported("a badge on the app icon".into()))
    }
    fn set_activation_policy(&self, _: ActivationPolicy) -> Result<()> {
        Err(Feature::Dock.missing())
    }

    /// Ends the event loop.
    fn quit(&self);
}

fn no_web() -> Error {
    Error::Unsupported("a page of the web".into())
}

/// Two ends of an answer, of which the first one that is used counts.
fn shared<T: 'static>(answer: Answer<T>) -> (Answer<T>, Answer<T>) {
    let one = Arc::new(Mutex::new(Some(answer)));
    let end = |one: Arc<Mutex<Option<Answer<T>>>>| -> Answer<T> {
        Box::new(move |value| {
            let answer = one.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(answer) = answer {
                answer(value);
            }
        })
    };
    (end(one.clone()), end(one))
}

fn no_cookies() -> Error {
    Error::Unsupported("the cookies and site data of a web engine".into())
}

type Waiting<N> = Box<dyn FnOnce(&Core<N>)>;

/// One view: a place in the window's layout, and the webview that fills it.
pub struct View<N: Native> {
    pub id: ViewRef,
    webview: RefCell<Option<N::Webview>>,
    /// What the page was asked to show, or where it was when it was released.
    state: RefCell<PageState>,
    /// Runs when the page that comes back has loaded.
    scroll: RefCell<Option<String>>,
    /// Scripts for a page that is not there yet.
    pending: RefCell<Vec<String>>,
    /// What waits for the first page: without one there is nothing to draw, and
    /// WebView2 calls it an error to ask.
    waiting: RefCell<Vec<Waiting<N>>>,
    /// A search from before the webview was there.
    sought: RefCell<Option<(String, FindOptions)>>,
    loaded: Cell<bool>,
    placed: Cell<Option<Rect>>,
    told: Rc<Told>,
    context: RefCell<Option<ContextPolicy>>,
    /// Set again when the webview comes back.
    zoom: Cell<Option<f64>>,
    search: RefCell<Search>,
    /// Set for a page of the web.
    remote: Option<Rc<Page>>,
}

/// Whether a window has its webviews.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Webviews {
    Live,
    /// Hidden, and waiting for its pages to tell where they are. The number
    /// is that of this release, because a window can be shown meanwhile.
    Leaving(u64),
    Gone,
}

pub struct Window<N: Native> {
    pub id: WindowRef,
    pub handle: N::Window,
    /// The first one is the primary view. It lives as long as the window.
    views: RefCell<Vec<Rc<View<N>>>>,
    layout: RefCell<Layout<ViewRef>>,
    webviews: Cell<Webviews>,
    line: Rc<Line>,
    /// The pages that have not told where they are, with the route the
    /// webview reports.
    leaving: RefCell<HashMap<ViewRef, String>>,
    dividers: RefCell<Vec<Divider>>,
    /// The divider the pointer holds.
    held: RefCell<Option<String>>,
    context: RefCell<Option<ContextPolicy>>,
    /// The view that was right-clicked last.
    clicked: Cell<Option<ViewRef>>,
    prevent_close: Cell<bool>,
    hidden: Cell<bool>,
    chrome: Chrome,
}

pub struct Core<N: Native> {
    pub native: N,
    pub options: Options,
    pub handle: AppHandle,
    pub downloads: Arc<Downloads>,
    pub stores: Stores,
    windows: RefCell<BTreeMap<WindowRef, Rc<Window<N>>>>,
    next_window: Cell<u64>,
    next_view: Cell<u64>,
    next_round: Cell<u64>,
    app_menu: RefCell<Vec<MenuItem>>,
    context: RefCell<ContextPolicy>,
}

fn next(counter: &Cell<u64>) -> u64 {
    counter.replace(counter.get() + 1)
}

/// A rectangle in the toolkit's units. The edges are rounded, not the sizes,
/// so that neighbours keep touching.
fn scaled(r: Rect, scale: f64, client: Client) -> Rect {
    // The sizes of a window are far below the limits of either type.
    let edge = |at: i32, end: i32| ((f64::from(at) * scale).round() as i32).clamp(0, end);
    let far = |at: i32, bound: i32, end: i32| if at >= bound { end } else { edge(at, end) };
    let logical = unscaled(client);
    let (x, y) = (edge(r.x, client.width), edge(r.y, client.height));
    let right = far(r.x + r.width, logical.width, client.width);
    let bottom = far(r.y + r.height, logical.height, client.height);
    Rect::new(x, y, right - x, bottom - y)
}

/// The client area in the pixels of a page.
fn unscaled(c: Client) -> Rect {
    let size = |n: i32| (f64::from(n) / c.scale).round() as i32;
    Rect::new(0, 0, size(c.width), size(c.height))
}

impl<N: Native> View<N> {
    fn new(id: ViewRef, path: &str, remote: Option<Rc<Page>>) -> Rc<Self> {
        Rc::new(Self {
            id,
            webview: RefCell::default(),
            state: RefCell::new(PageState {
                route: clean_route(path),
                ..PageState::default()
            }),
            scroll: RefCell::default(),
            pending: RefCell::default(),
            waiting: RefCell::default(),
            sought: RefCell::default(),
            loaded: Cell::new(false),
            placed: Cell::new(None),
            told: Rc::default(),
            context: RefCell::default(),
            zoom: Cell::new(None),
            search: RefCell::default(),
            remote,
        })
    }

    pub fn webview(&self) -> Option<N::Webview> {
        self.webview.borrow().clone()
    }
}

impl<N: Native> Window<N> {
    fn views(&self) -> Vec<Rc<View<N>>> {
        self.views.borrow().clone()
    }

    fn view(&self, id: ViewRef) -> Option<Rc<View<N>>> {
        self.views.borrow().iter().find(|v| v.id == id).cloned()
    }

    fn primary(&self) -> Rc<View<N>> {
        self.views.borrow()[0].clone()
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn primary_webview(&self) -> Option<N::Webview> {
        self.primary().webview()
    }

    fn webviews(&self) -> Vec<N::Webview> {
        self.views().iter().filter_map(|v| v.webview()).collect()
    }
}

impl<N: Native> Core<N> {
    pub fn new(native: N, options: Options, handle: AppHandle) -> Rc<Self> {
        let downloads = Downloads::new(
            options.handler.clone(),
            options.runtime.clone(),
            options.choose_download.clone(),
            Arc::new({
                let handle = handle.clone();
                move |download| handle.post(move |_| N::current().emit(Event::Download(download)))
            }),
        );
        Rc::new(Self {
            downloads,
            stores: Stores::default(),
            native,
            options,
            handle,
            windows: RefCell::default(),
            next_window: Cell::new(1),
            next_view: Cell::new(1),
            next_round: Cell::new(1),
            app_menu: RefCell::default(),
            context: RefCell::default(),
        })
    }

    pub fn emit(&self, event: Event) {
        (self.options.on_event)(self, event);
    }

    fn window_event(&self, window: WindowRef, kind: WindowEventKind) {
        self.emit(Event::Window { window, kind });
    }

    fn view_event(&self, view: ViewRef, kind: ViewEventKind, path: String) {
        self.emit(Event::View { view, kind, path });
    }

    pub fn window(&self, id: WindowRef) -> Result<Rc<Window<N>>> {
        self.windows.borrow().get(&id).cloned().ok_or(Error::Closed)
    }

    pub fn window_ids(&self) -> Vec<WindowRef> {
        self.windows.borrow().keys().copied().collect()
    }

    pub fn view(&self, id: ViewRef) -> Result<(Rc<Window<N>>, Rc<View<N>>)> {
        self.windows
            .borrow()
            .values()
            .find_map(|w| Some((w.clone(), w.view(id)?)))
            .ok_or(Error::Closed)
    }

    /// The window, unless it has given its webviews up.
    fn with_webviews(&self, id: WindowRef) -> Result<Rc<Window<N>>> {
        let w = self.window(id)?;
        if w.webviews.get() == Webviews::Live {
            Ok(w)
        } else {
            Err(Error::failed("the window is released; show it first"))
        }
    }

    fn route(&self, v: &View<N>) -> String {
        let url = v.webview().map(|w| self.native.url(&w)).unwrap_or_default();
        if let Some(page) = &v.remote {
            return page.address(&url);
        }
        match origin::route(&url) {
            Some(route) => route.to_owned(),
            None => v.state.borrow().route.clone(),
        }
    }

    fn open(&self, v: &View<N>) {
        let Some(webview) = v.webview() else { return };
        if let Some(page) = &v.remote {
            self.open_remote(page, &webview);
            return;
        }
        let url = format!("{ORIGIN}{}", v.state.borrow().route);
        self.native.load(&webview, &url);
    }

    // Webviews.

    fn new_page(&self, policy: Option<Policy>) -> Result<Option<Rc<Page>>> {
        policy.map(|p| Page::new(p, &self.stores)).transpose()
    }

    fn create(&self, w: &Window<N>, v: &View<N>) -> Result<()> {
        if let Some(webview) = self
            .native
            .new_webview(&w.handle, v.id, v.remote.as_ref())?
        {
            self.adopt(w, v, webview);
        }
        Ok(())
    }

    fn adopt(&self, w: &Window<N>, v: &View<N>, webview: N::Webview) {
        v.webview.replace(Some(webview));
        v.placed.set(None);
        v.told.forget();
        v.loaded.set(false);
        if let Some(webview) = v.webview() {
            let clear = w.chrome.look.borrow().glass();
            self.native.set_clear(&webview, clear);
            if let Some(zoom) = v.zoom.get()
                && let Err(e) = self.native.set_zoom(&webview, zoom)
            {
                eprintln!("krate: a view lost its zoom: {e}");
            }
        }
        self.arrange(w);
        self.open(v);
        // The window may have the keyboard already, without a page to type in.
        let main = w.primary().id == v.id;
        if let Some(webview) = v.webview().filter(|_| main) {
            if self.native.state(&w.handle).focused {
                self.native.focus(&w.handle, &webview);
            }
        }
    }

    /// The view and its webview, for what only a page that is there can do.
    fn shown(&self, view: ViewRef) -> Result<(Rc<Window<N>>, Rc<View<N>>, N::Webview)> {
        let (w, v) = self.view(view)?;
        if w.webviews.get() == Webviews::Gone {
            return Err(Error::failed("the window is released; show it first"));
        }
        let webview = v.webview();
        let webview = webview.ok_or_else(|| Error::failed("the view has no webview yet"))?;
        Ok((w, v, webview))
    }

    /// The view, when its webview is still being made or has no page yet.
    fn is_coming(&self, view: ViewRef) -> Option<Rc<View<N>>> {
        let (w, v) = self.view(view).ok()?;
        let there = v.webview().is_some() && v.loaded.get();
        (w.webviews.get() != Webviews::Gone && !there).then_some(v)
    }

    /// The view, when its webview is still being made. Windows does that after
    /// the window is there.
    fn unmade(&self, view: ViewRef) -> Option<Rc<View<N>>> {
        let (w, v) = self.view(view).ok()?;
        (w.webviews.get() != Webviews::Gone && v.webview().is_none()).then_some(v)
    }

    /// A zoom key in a window, for the view that has the keyboard or else for
    /// the primary one.
    #[cfg_attr(windows, allow(dead_code))]
    pub fn zoom_key(
        &self,
        window: WindowRef,
        key: ZoomKey,
        has_keyboard: impl Fn(&N::Window, &N::Webview) -> bool,
    ) {
        let Ok(w) = self.window(window) else { return };
        let views = w.views();
        let has = |v: &&Rc<View<N>>| v.webview().is_some_and(|v| has_keyboard(&w.handle, &v));
        let view = views.iter().find(has).unwrap_or(&views[0]);
        // Without a webview there is nothing to zoom.
        if let Ok(zoom) = self.zoom(view.id) {
            let _ = self.set_zoom(view.id, key.from(zoom));
        }
    }

    /// A webview that was asked for is there, or cannot be had.
    pub fn webview_ready(&self, view: ViewRef, made: Result<N::Webview>) {
        let found = self.view(view);
        match (found, made) {
            (Ok((w, v)), Ok(webview)) => {
                // Released, or released and shown again, while it was made.
                if w.webviews.get() == Webviews::Gone || v.webview().is_some() {
                    self.native.destroy_webview(webview);
                } else {
                    self.adopt(&w, &v, webview);
                }
            }
            (Err(_), Ok(webview)) => self.native.destroy_webview(webview),
            (Ok((w, _)), Err(e)) => {
                eprintln!("krate: a webview could not be created: {e}");
                if w.primary().id == view {
                    self.native.destroy_window(&w.handle);
                } else {
                    // It can only fail when the view is on its way out.
                    let _ = self.drop_pane(view, ViewEventKind::Closed);
                }
            }
            (Err(_), Err(_)) => {}
        }
    }

    /// A page finished loading.
    pub fn page_loaded(&self, view: ViewRef) {
        let Ok((w, v)) = self.view(view) else { return };
        let Some(webview) = v.webview() else { return };
        v.loaded.set(true);
        let mut scripts: Vec<String> = v.scroll.take().into_iter().collect();
        scripts.extend(v.pending.take());
        for js in scripts {
            self.native.run(&webview, &js);
        }
        if let Some((text, options)) = v.sought.take()
            && let Err(e) = self.find(v.id, &text, options)
        {
            eprintln!("krate: a search in a new page: {e}");
        }
        for next in v.waiting.take() {
            next(self);
        }
        let route = self.route(&v);
        if v.remote.is_some() {
            let url = route.clone();
            self.tell(view, RemoteEvent::Loaded { url });
        }
        let kind = ViewEventKind::Navigated;
        let then = move |_: &dyn Desktop| N::current().view_event(view, kind, route);
        settle::in_turn(self, w.id, Box::new(then));
    }

    /// `window.close()` in a page: a side view goes away, the primary one
    /// takes its window with it.
    pub fn page_closed(&self, view: ViewRef) {
        // Not from inside a callback of the webview that is destroyed.
        self.handle.post(move |_| {
            let core = N::current();
            let Ok((w, _)) = core.view(view) else { return };
            if w.primary().id == view {
                core.close(&w);
            } else {
                let _ = core.drop_pane(view, ViewEventKind::Closed);
            }
        });
    }

    pub fn navigation_blocked(&self, view: ViewRef, url: String) {
        self.emit(Event::NavigationBlocked { view, url });
    }

    // Layouts.

    /// Gives every webview its rectangle. This runs for each step of a
    /// resize, so only what moved is touched.
    fn arrange(&self, w: &Window<N>) {
        if w.webviews.get() == Webviews::Gone {
            return;
        }
        let client = self.native.client(&w.handle);
        if client.width <= 0 || client.height <= 0 {
            return;
        }
        let layout = w.layout.borrow().arrange(unscaled(client), N::DIVIDER);
        for (view, rect) in layout.panes {
            let Some(v) = w.view(view) else { continue };
            let Some(webview) = v.webview() else { continue };
            let rect = scaled(rect, client.scale, client);
            if v.placed.replace(Some(rect)) != Some(rect) {
                self.native.place(&webview, rect);
            }
        }
        let old = w.dividers.replace(layout.dividers);
        if old != *w.dividers.borrow() {
            self.native.dividers_moved(&w.handle);
        }
    }

    pub fn resized(&self, id: WindowRef) {
        if let Ok(w) = self.window(id) {
            self.arrange(&w);
        }
    }

    /// The dividers of a window, in the toolkit's units.
    pub fn dividers(&self, id: WindowRef) -> Vec<(Axis, Rect)> {
        let Ok(w) = self.window(id) else {
            return Vec::new();
        };
        let client = self.native.client(&w.handle);
        w.dividers
            .borrow()
            .iter()
            .map(|d| (d.axis, scaled(d.rect, client.scale, client)))
            .collect()
    }

    /// The smallest space the views of a window need, in the pixels of a page.
    pub fn min_size(&self, id: WindowRef) -> (i32, i32) {
        let w = self.window(id);
        w.map_or((0, 0), |w| w.layout.borrow().min_size(N::DIVIDER))
    }

    /// The divider under the pointer, which is at a position in the toolkit's
    /// units.
    pub fn divider_at(&self, id: WindowRef, x: i32, y: i32) -> Option<Divider> {
        let w = self.window(id).ok()?;
        if w.webviews.get() == Webviews::Gone {
            return None;
        }
        let (x, y) = self.pointer(&w, x, y);
        let layout = Layout::arrange(&*w.layout.borrow(), self.bounds(&w), N::DIVIDER);
        layout.divider_at(x, y, N::SLOP).cloned()
    }

    fn bounds(&self, w: &Window<N>) -> Rect {
        unscaled(self.native.client(&w.handle))
    }

    fn pointer(&self, w: &Window<N>, x: i32, y: i32) -> (i32, i32) {
        let scale = self.native.client(&w.handle).scale;
        let at = |n: i32| (f64::from(n) / scale).round() as i32;
        (at(x), at(y))
    }

    /// The pointer went down. Tells whether it grabbed a divider.
    pub fn grab_divider(&self, id: WindowRef, x: i32, y: i32) -> bool {
        let Some(divider) = self.divider_at(id, x, y) else {
            return false;
        };
        self.window(id)
            .is_ok_and(|w| w.held.replace(Some(divider.path)).is_none())
    }

    /// Moves the divider the pointer holds. Tells whether it holds one.
    pub fn drag_divider(&self, id: WindowRef, x: i32, y: i32) -> bool {
        let Ok(w) = self.window(id) else { return false };
        let Some(path) = w.held.borrow().clone() else {
            return false;
        };
        let Some(divider) = w.dividers.borrow().iter().find(|d| d.path == path).cloned() else {
            // The layout changed under the pointer.
            w.held.take();
            return false;
        };
        let (x, y) = self.pointer(&w, x, y);
        let to = match divider.axis {
            Axis::Horizontal => x,
            Axis::Vertical => y,
        };
        let bounds = self.bounds(&w);
        let moved = w.layout.borrow_mut().drag(bounds, N::DIVIDER, &path, to);
        if moved.is_ok() {
            self.arrange(&w);
        }
        true
    }

    /// The pointer went up. Tells whether it held a divider.
    pub fn drop_divider(&self, id: WindowRef) -> bool {
        self.window(id).is_ok_and(|w| w.held.take().is_some())
    }

    fn change_layout(&self, w: &Window<N>, layout: Layout<ViewRef>) -> Result<()> {
        let views: Vec<ViewRef> = w.views().iter().map(|v| v.id).collect();
        layout.validate(&views).map_err(Error::Failed)?;
        w.layout.replace(layout);
        w.views().iter().for_each(|v| v.told.changed());
        self.arrange(w);
        Ok(())
    }

    fn drop_pane(&self, view: ViewRef, kind: ViewEventKind) -> Result<()> {
        let (w, v) = self.view(view)?;
        let w = self.with_webviews(w.id)?;
        if w.primary().id == view {
            return Err(Error::failed(
                "the primary view cannot be removed; close the window instead",
            ));
        }
        let layout = w.layout.borrow().without_view(&view);
        let layout = layout.map_err(Error::Failed)?;
        w.views.borrow_mut().retain(|v| v.id != view);
        if let Some(webview) = v.webview.take() {
            self.native.destroy_webview(webview);
        }
        self.change_layout(&w, layout)?;
        let gone = Event::View {
            view,
            kind,
            path: String::new(),
        };
        settle::when_settled(self, w.id, Box::new(move |_| N::current().emit(gone)));
        Ok(())
    }

    // Windows.

    /// Closes the window, or releases it when the app keeps its last one.
    fn close(&self, w: &Window<N>) {
        self.leave_sheets(w);
        if self.parks(w) {
            self.release(w);
        } else {
            self.native.destroy_window(&w.handle);
        }
    }

    /// Whether closing `w` releases it instead: with `keep_alive` the last
    /// window with webviews stays, so that it can be shown again. No more than
    /// one window is kept, so a long-running app does not collect them.
    fn parks(&self, w: &Window<N>) -> bool {
        self.options.keep_alive
            && w.webviews.get() == Webviews::Live
            && self.windows.borrow().values().all(|o| o.id == w.id)
    }

    /// The close button of the window. The toolkit must not close it itself.
    pub fn close_requested(&self, id: WindowRef) {
        let Ok(w) = self.window(id) else { return };
        if w.prevent_close.get() {
            self.window_event(id, WindowEventKind::CloseRequested);
        } else {
            self.close(&w);
        }
    }

    /// The window is being destroyed.
    pub fn window_gone(&self, id: WindowRef) {
        let Some(w) = self.windows.borrow_mut().remove(&id) else {
            return;
        };
        settle::flush(self, &w.line);
        let views = w.views();
        for webview in views.iter().filter_map(|v| v.webview.take()) {
            self.native.destroy_webview(webview);
        }
        // The views first: with the window, their ids are free again.
        for v in &views {
            self.view_event(v.id, ViewEventKind::Closed, String::new());
        }
        self.window_event(id, WindowEventKind::Closed);
        if self.windows.borrow().is_empty() && !self.options.keep_alive {
            self.native.quit();
        }
    }

    pub fn focus_changed(&self, id: WindowRef, focused: bool) {
        if self.window(id).is_ok() {
            let kind = if focused {
                WindowEventKind::Focus
            } else {
                WindowEventKind::Blur
            };
            self.window_event(id, kind);
        }
    }

    /// The window was hidden or minimized, or can be seen again.
    pub fn visible_changed(&self, id: WindowRef, visible: bool) {
        let Ok(w) = self.window(id) else { return };
        if w.hidden.replace(!visible) != visible {
            return;
        }
        for v in w.views() {
            let Some(webview) = v.webview() else { continue };
            if !visible && v.remote.is_none() {
                self.native.run(&webview, MEMORY_PRESSURE);
            }
            self.native.set_visible(&webview, visible);
        }
    }

    // Release and restore.

    /// Hides the window and frees its webviews once every page told where it
    /// is. A page that does not answer comes back on its route.
    fn release(&self, w: &Window<N>) {
        if w.webviews.get() != Webviews::Live {
            return;
        }
        let round = next(&self.next_round);
        w.webviews.set(Webviews::Leaving(round));
        settle::flush(self, &w.line);
        self.native.command(&w.handle, &WindowCommand::Hide);
        let views = w.views();
        let live: Vec<_> = views
            .iter()
            .filter_map(|v| Some((v.id, v.webview()?, v.remote.is_some())))
            .collect();
        let routes = w
            .views()
            .iter()
            .filter(|v| v.webview().is_some())
            .map(|v| (v.id, self.route(v)))
            .collect();
        w.leaving.replace(routes);
        if live.is_empty() {
            self.released(w);
            return;
        }
        let id = w.id;
        for (view, webview, remote) in live {
            let answer = move |text: String| N::current().settle(id, round, view, &text);
            if remote {
                // Nothing of the app runs there.
                self.handle.post(move |_| answer(String::new()));
            } else {
                self.native.ask(&webview, READ_STATE, Box::new(answer));
            }
        }
        let handle = self.handle.clone();
        self.options.runtime.spawn(async move {
            tokio::time::sleep(WAIT).await;
            handle.post(move |_| {
                let core = N::current();
                let Ok(w) = core.window(id) else { return };
                let late: Vec<ViewRef> = w.leaving.borrow().keys().copied().collect();
                for view in late {
                    core.settle(id, round, view, "");
                }
            });
        });
    }

    /// One page told where it is.
    fn settle(&self, id: WindowRef, round: u64, view: ViewRef, answer: &str) {
        let Ok(w) = self.window(id) else { return };
        // Shown again meanwhile.
        if w.webviews.get() != Webviews::Leaving(round) {
            return;
        }
        let Some(route) = w.leaving.borrow_mut().remove(&view) else {
            return;
        };
        if let Some(v) = w.view(view) {
            match &v.remote {
                Some(page) => page.commit(&route),
                None => drop(v.state.replace(PageState::parse(answer, &route))),
            }
        }
        if w.leaving.borrow().is_empty() {
            self.released(&w);
        }
    }

    fn released(&self, w: &Window<N>) {
        w.webviews.set(Webviews::Gone);
        for v in w.views() {
            if let Some(webview) = v.webview.take() {
                self.native.destroy_webview(webview);
            }
        }
        self.window_event(w.id, WindowEventKind::Released);
    }

    /// Gives a released window its webviews back, or stops a release that
    /// still waits for the pages.
    fn revive(&self, w: &Window<N>) -> Result<()> {
        let gone = w.webviews.replace(Webviews::Live) == Webviews::Gone;
        if !gone {
            return Ok(());
        }
        for v in w.views() {
            v.scroll.replace(v.state.borrow().scroll_script());
            if let Err(e) = self.create(w, &v) {
                w.webviews.set(Webviews::Gone);
                for v in w.views() {
                    if let Some(webview) = v.webview.take() {
                        self.native.destroy_webview(webview);
                    }
                }
                return Err(Error::failed(format!("the pages cannot come back: {e}")));
            }
        }
        self.window_event(w.id, WindowEventKind::Restored);
        Ok(())
    }

    // Menus.

    pub fn menu_clicked(&self, id: String, window: Option<WindowRef>, checked: bool) {
        self.emit(Event::Menu {
            id,
            window,
            checked,
        });
    }

    /// A right click in a view, and what it does: the policy of the view, of
    /// its window or of the app.
    pub fn right_clicked(&self, view: ViewRef) -> ContextPolicy {
        let Ok((w, v)) = self.view(view) else {
            return ContextPolicy::default();
        };
        w.clicked.set(Some(view));
        let own = v.context.borrow().clone();
        own.or_else(|| w.context.borrow().clone())
            .unwrap_or_else(|| self.context.borrow().clone())
    }

    /// The webview that takes the keyboard when the window gets it: the one
    /// that had it last, or the first.
    pub fn webview_for_focus(&self, id: WindowRef, last: Option<ViewRef>) -> Option<N::Webview> {
        let w = self.window(id).ok()?;
        let last = last.and_then(|v| w.view(v)?.webview());
        last.or_else(|| w.primary().webview())
    }

    pub fn webviews(&self, id: WindowRef) -> Vec<N::Webview> {
        self.window(id).map(|w| w.webviews()).unwrap_or_default()
    }

    /// Where a view is in its window, in the toolkit's units.
    pub fn place_of(&self, view: ViewRef) -> Rect {
        let found = self.view(view).ok();
        found.and_then(|(_, v)| v.placed.get()).unwrap_or_default()
    }

    /// The window a dialog belongs to. One that is gone has none.
    fn parent(&self, id: Option<WindowRef>) -> Option<N::Window> {
        Some(self.window(id?).ok()?.handle.clone())
    }
}

impl<N: Native> Pages for Core<N> {
    const ANSWERS: u32 = N::ANSWERS;

    fn current() -> Rc<Self> {
        N::current()
    }

    fn app(&self) -> (&AppHandle, &Options) {
        (&self.handle, &self.options)
    }

    fn line(&self, window: WindowRef) -> Option<Rc<Line>> {
        Some(self.window(window).ok()?.line.clone())
    }

    fn shown(&self, window: WindowRef) -> Vec<Shown> {
        let Ok(w) = self.with_webviews(window) else {
            return Vec::new();
        };
        if w.hidden.get() {
            return Vec::new();
        }
        let pages = w.views().into_iter();
        let pages = pages.filter(|v| v.remote.is_none() && v.loaded.get());
        let shown = pages.filter_map(|v| {
            let (webview, placed) = (v.webview()?, v.placed.get()?);
            Some(Shown {
                view: v.id,
                told: v.told.clone(),
                size: (placed.width, placed.height),
                ratio: self.native.ratio(&webview),
            })
        });
        shown.collect()
    }

    fn measure(&self, view: ViewRef, js: &str, answer: Evaluated) {
        if let Some(webview) = self.view(view).ok().and_then(|(_, v)| v.webview()) {
            self.native.ask(&webview, js, answer);
        }
    }
}

impl<N: Native> Desktop for Core<N> {
    fn when_settled(&self, window: WindowRef, answer: Answer<()>) {
        settle::when_settled(self, window, Box::new(move |_| answer(())));
    }

    fn open_window(&self, options: WindowOptions) -> Result<(WindowRef, ViewRef)> {
        options.chrome.validate().map_err(Error::Failed)?;
        let remote = self.new_page(options.remote.clone())?;
        let id = WindowRef(next(&self.next_window));
        let spec = &options.chrome;
        let look = Look::new(spec, &self.native.features(), N::OVERLAYS);
        let handle = self.native.new_window(id, &options, &look)?;
        let view = View::new(ViewRef(next(&self.next_view)), &options.path, remote);
        let w = Rc::new(Window {
            id,
            handle,
            layout: RefCell::new(Layout::pane(view.id)),
            views: RefCell::new(vec![view.clone()]),
            webviews: Cell::new(Webviews::Live),
            line: Rc::default(),
            leaving: RefCell::default(),
            dividers: RefCell::default(),
            held: RefCell::default(),
            context: RefCell::default(),
            clicked: Cell::new(None),
            prevent_close: Cell::new(false),
            hidden: Cell::new(false),
            chrome: Chrome::new(look, &spec.tabbing_mode),
        });
        self.windows.borrow_mut().insert(id, w.clone());
        let menu = self.app_menu.borrow().clone();
        let made = if menu.is_empty() || self.native.one_bar() || options.offscreen {
            Ok(())
        } else {
            self.native.set_bar(Some(&w.handle), &menu)
        };
        self.native.show_first(&w.handle);
        if let Err(e) = made.and_then(|()| self.create(&w, &view)) {
            // Nobody has heard of the window.
            self.windows.borrow_mut().remove(&id);
            self.native.destroy_window(&w.handle);
            return Err(e);
        }
        Ok((id, view.id))
    }

    fn control(&self, window: WindowRef, command: WindowCommand) -> Result<()> {
        use WindowCommand as C;
        let w = self.window(window)?;
        match command {
            C::Close => self.close(&w),
            C::SetPreventClose(on) => w.prevent_close.set(on),
            C::SetDecorated(on) => self.set_decorated(&w, on)?,
            C::Release => self.release(&w),
            C::Show | C::Focus => {
                self.revive(&w)?;
                self.native.command(&w.handle, &command);
                self.visible_changed(window, true);
            }
            C::Hide => {
                self.native.command(&w.handle, &command);
                self.visible_changed(window, false);
            }
            command => self.native.command(&w.handle, &command),
        }
        Ok(())
    }

    fn window_state(&self, window: WindowRef) -> Result<WindowState> {
        let w = self.window(window)?;
        let mut state = self.native.state(&w.handle);
        state.decorated = !w.chrome.look.borrow().title_bar.is_custom();
        Ok(state)
    }

    fn window_frame(&self, window: WindowRef) -> Result<Rect> {
        Ok(self.native.frame(&self.window(window)?.handle))
    }

    fn displays(&self) -> Result<Vec<Display>> {
        self.native.displays()
    }

    fn add_view(&self, window: WindowRef, o: ViewOptions) -> Result<ViewRef> {
        let w = self.with_webviews(window)?;
        let remote = self.new_page(o.remote)?;
        // The layout first: it may refuse, and nothing exists yet.
        let id = ViewRef(self.next_view.get());
        let layout = w.layout.borrow().with_view(&o.beside, id, o.at);
        let layout = layout.map_err(Error::Failed)?;
        next(&self.next_view);
        let view = View::new(id, &o.path, remote);
        w.views.borrow_mut().push(view.clone());
        if let Err(e) = self.change_layout(&w, layout) {
            w.views.borrow_mut().retain(|v| v.id != id);
            return Err(e);
        }
        if let Err(e) = self.create(&w, &view) {
            let layout = w.layout.borrow().without_view(&id);
            w.views.borrow_mut().retain(|v| v.id != id);
            self.change_layout(&w, layout.map_err(Error::Failed)?)?;
            return Err(e);
        }
        Ok(id)
    }

    fn remove_view(&self, view: ViewRef) -> Result<()> {
        self.drop_pane(view, ViewEventKind::Removed)
    }

    fn focus_view(&self, view: ViewRef) -> Result<()> {
        let (w, v) = self.view(view)?;
        self.with_webviews(w.id)?;
        if let Some(webview) = v.webview() {
            self.native.focus(&w.handle, &webview);
        }
        Ok(())
    }

    fn view_path(&self, view: ViewRef) -> Result<String> {
        Ok(self.route(&*self.view(view)?.1))
    }

    fn set_layout(&self, window: WindowRef, layout: Layout<ViewRef>) -> Result<()> {
        let w = self.with_webviews(window)?;
        self.change_layout(&w, layout)
    }

    fn layout(&self, window: WindowRef) -> Result<Layout<ViewRef>> {
        let w = self.window(window)?;
        let mut layout = w.layout.borrow().clone();
        // A ratio that a minimum size overrules is told as it is seen.
        let client = self.native.client(&w.handle);
        if client.width > 0 && client.height > 0 {
            layout.settle(unscaled(client), N::DIVIDER);
        }
        Ok(layout)
    }

    fn navigate(&self, view: ViewRef, path: &str) -> Result<()> {
        let (_, v) = self.view(view)?;
        if let Some(page) = &v.remote {
            page.check(path)?;
            match v.webview() {
                Some(webview) => self.native.load_with(&webview, path, &BTreeMap::new()),
                // It is what the webview starts with.
                None => page.commit(path),
            }
            return Ok(());
        }
        v.scroll.take();
        v.state.replace(PageState {
            route: clean_route(path),
            ..PageState::default()
        });
        self.open(&v);
        Ok(())
    }

    fn eval(&self, view: ViewRef, js: &str) -> Result<()> {
        let (w, v) = self.view(view)?;
        if v.remote.is_some() {
            return Err(no_scripts());
        }
        if w.webviews.get() == Webviews::Gone {
            return Err(Error::failed("the window is released; show it first"));
        }
        match v.webview().filter(|_| v.loaded.get()) {
            Some(webview) => self.native.run(&webview, js),
            None => v.pending.borrow_mut().push(js.to_owned()),
        }
        Ok(())
    }

    fn query(&self, view: ViewRef, expression: &str, answer: Answer<crate::Queried>) -> Result<()> {
        let (_, v) = self.view(view)?;
        if v.remote.is_some() {
            return Err(no_scripts());
        }
        // It may still be made. A script waits for it, so the caller asks by one.
        let missing = || Error::Unsupported("a direct query before the page is there".into());
        self.native
            .query(&v.webview().ok_or_else(missing)?, expression, answer)
    }

    fn zoom(&self, view: ViewRef) -> Result<f64> {
        if let Some(v) = self.unmade(view) {
            return Ok(v.zoom.get().unwrap_or(1.0));
        }
        self.native.zoom(&self.shown(view)?.2)
    }

    fn set_zoom(&self, view: ViewRef, zoom: f64) -> Result<()> {
        // The webview gets it when it is there.
        if let Some(v) = self.unmade(view) {
            v.zoom.set(Some(zoom));
            return Ok(());
        }
        let (_, v, webview) = self.shown(view)?;
        self.native.set_zoom(&webview, zoom)?;
        v.zoom.set(Some(zoom));
        Ok(())
    }

    fn find(&self, view: ViewRef, text: &str, options: FindOptions) -> Result<()> {
        // The page gets it when it is there; the last one counts.
        if let Some(v) = self.unmade(view) {
            v.sought.replace(Some((text.to_owned(), options)));
            return Ok(());
        }
        let (_, v, webview) = self.shown(view)?;
        let fresh = !v.search.borrow_mut().start(text, options);
        let found = move |total| {
            let core = N::current();
            if let Ok((_, v)) = core.view(view) {
                let event = v.search.borrow_mut().found(view, total);
                core.emit(Event::Find(event));
            }
        };
        self.native
            .find(&webview, text, options, fresh, Box::new(found));
        Ok(())
    }

    fn stop_find(&self, view: ViewRef) -> Result<()> {
        if let Some(v) = self.unmade(view) {
            v.sought.take();
            return Ok(());
        }
        let (_, v, webview) = self.shown(view)?;
        v.search.take();
        self.native.stop_find(&webview);
        Ok(())
    }

    fn capture(&self, view: ViewRef, whole: bool, answer: Answer<Result<Picture>>) -> Result<()> {
        if let Some(v) = self.is_coming(view) {
            let (answer, failed) = shared(answer);
            v.waiting.borrow_mut().push(Box::new(move |core| {
                if let Err(e) = core.capture(view, whole, answer) {
                    failed(Err(e));
                }
            }));
            return Ok(());
        }
        let made = move |png: Result<Bytes>| answer(png.and_then(Picture::of_png));
        let webview = self.shown(view)?.2;
        if whole {
            self.native.capture_whole(&webview, Box::new(made))
        } else {
            self.native.capture(&webview, Box::new(made))
        }
    }

    fn print_pdf(
        &self,
        view: ViewRef,
        options: &PdfOptions,
        to: &Path,
        answer: Answer<Result<()>>,
    ) -> Result<()> {
        if let Some(v) = self.is_coming(view) {
            let (answer, failed) = shared(answer);
            let (options, to) = (*options, to.to_owned());
            v.waiting.borrow_mut().push(Box::new(move |core| {
                if let Err(e) = core.print_pdf(view, &options, &to, answer) {
                    failed(Err(e));
                }
            }));
            return Ok(());
        }
        let (w, _, webview) = self.shown(view)?;
        self.native
            .print_pdf(&w.handle, &webview, options, to, answer)
    }

    fn print(&self, view: ViewRef) -> Result<()> {
        let (w, _, webview) = self.shown(view)?;
        self.native.print(&w.handle, &webview)
    }

    fn file_dialog(
        &self,
        parent: Option<WindowRef>,
        dialog: FileDialog,
        answer: Answer<Chosen>,
    ) -> Result<()> {
        self.native.can_choose_files()?;
        self.handle.post(move |_| {
            let core = N::current();
            core.native
                .file_dialog(core.parent(parent), &dialog, answer);
        });
        Ok(())
    }

    fn message_dialog(
        &self,
        parent: Option<WindowRef>,
        dialog: MessageDialog,
        answer: Answer<Pressed>,
    ) -> Result<()> {
        self.handle.post(move |_| {
            let core = N::current();
            let parent = core.parent(parent);
            core.native.message_dialog(parent, &dialog, answer);
        });
        Ok(())
    }

    fn set_app_menu(&self, items: Vec<MenuItem>) -> Result<()> {
        self.app_menu.replace(items.clone());
        if self.native.one_bar() {
            return self.native.set_bar(None, &items);
        }
        for id in self.window_ids() {
            if let Ok(w) = self.window(id) {
                self.native.set_bar(Some(&w.handle), &items)?;
                // The bar takes its space from the views.
                self.arrange(&w);
            }
        }
        Ok(())
    }

    fn popup_menu(
        &self,
        window: WindowRef,
        items: Vec<MenuItem>,
        at: Option<(i32, i32)>,
    ) -> Result<()> {
        self.window(window)?;
        if items.is_empty() {
            return Err(Error::failed("the menu is empty"));
        }
        self.handle.post(move |_| {
            let core = N::current();
            if let Ok(w) = core.window(window) {
                core.native.popup(window, &w.handle, &items, at);
            }
        });
        Ok(())
    }

    fn set_context_menu(&self, of: ContextOf, policy: ContextPolicy) -> Result<()> {
        match of {
            ContextOf::App => drop(self.context.replace(policy)),
            ContextOf::Window(w) => drop(self.window(w)?.context.replace(Some(policy))),
            ContextOf::View(v) => drop(self.view(v)?.1.context.replace(Some(policy))),
        }
        Ok(())
    }

    fn page_command(&self, window: WindowRef, command: PageCommand) -> Result<()> {
        let w = self.window(window)?;
        if command == PageCommand::Inspect && !self.options.debug {
            return Err(Error::Unsupported("the inspector".into()));
        }
        let clicked = w.clicked.get().and_then(|id| w.view(id));
        let webview = clicked
            .and_then(|v| v.webview())
            .or_else(|| w.primary().webview())
            .ok_or_else(|| Error::failed("the window has no webview"))?;
        self.native.page_command(&webview, &command)
    }

    fn read_clipboard(&self, format: &str, answer: Answer<Option<Bytes>>) -> Result<()> {
        answer(self.native.read_clipboard(format)?);
        Ok(())
    }

    fn clipboard_formats(&self, answer: Answer<Vec<String>>) -> Result<()> {
        answer(self.native.clipboard_formats()?);
        Ok(())
    }

    fn write_clipboard(&self, entries: Vec<Entry>) -> Result<()> {
        self.native.write_clipboard(entries)
    }

    fn chrome(&self, window: WindowRef) -> Result<ChromeState> {
        Ok(self.chrome_state(&*self.window(window)?))
    }

    fn change_chrome(&self, window: WindowRef, change: ChromeChange) -> Result<()> {
        self.change(&*self.window(window)?, change)
    }

    fn tabs(&self, window: WindowRef) -> Result<Vec<WindowRef>> {
        self.tab_group(&*self.window(window)?)
    }

    fn app_features(&self) -> &'static [Feature] {
        self.native.app_features()
    }

    fn set_jump_list(&self, tasks: Vec<JumpTask>) -> Result<()> {
        self.native.set_jump_list(&tasks)
    }

    fn share(&self, window: WindowRef, items: ShareItems) -> Result<()> {
        self.window(window)?;
        if !self.native.app_features().contains(&Feature::Share) {
            return Err(Feature::Share.missing());
        }
        self.handle.post(move |_| {
            let core = N::current();
            if let Ok(w) = core.window(window) {
                core.native.share(&w.handle, &items);
            }
        });
        Ok(())
    }

    fn register_shortcut(&self, name: &str, keys: &Shortcut) -> Result<()> {
        self.native.take_shortcut(name, keys)
    }

    fn unregister_shortcut(&self, name: &str) -> Result<()> {
        self.native.give_shortcut(name);
        Ok(())
    }

    fn web_processes(&self) -> (Vec<(u32, WebProcess)>, Vec<String>) {
        let windows = self.window_ids().into_iter();
        let all: Vec<_> = windows.flat_map(|id| self.webviews(id)).collect();
        self.native.web_processes(&all)
    }

    fn endpoint(&self) -> Option<Endpoint> {
        self.native.endpoint(&self.options)
    }

    fn devtools(&self) -> Option<&dyn DevTools> {
        self.native.devtools()
    }

    fn extensions(&self) -> Option<&dyn Extensions> {
        self.native.extensions(&self.options)
    }

    fn remote(&self) -> Option<&dyn Remote> {
        Some(self)
    }

    fn cancel_download(&self, id: u64) -> bool {
        self.downloads.cancel(id) || self.native.cancel_running(id)
    }

    fn cookies(&self, url: &str, answer: Answer<Result<Vec<Cookie>>>) -> Result<()> {
        self.native.cookies(url, answer)
    }

    fn set_cookie(&self, url: &str, cookie: &Cookie, answer: Answer<Result<()>>) -> Result<()> {
        self.native.set_cookie(url, cookie, answer)
    }

    fn delete_cookie(&self, url: &str, name: &str, answer: Answer<Result<()>>) -> Result<()> {
        self.native.delete_cookie(url, name, answer)
    }

    fn clear_site_data(&self, what: SiteData, answer: Answer<Result<()>>) -> Result<()> {
        self.native.clear_site_data(what, answer)
    }

    fn set_tray(&self, icon: Option<TrayIcon>) -> Result<()> {
        self.native.set_tray(icon.as_ref())
    }

    fn appearance(&self) -> Result<Appearance> {
        self.native.appearance()
    }

    fn set_theme(&self, source: Source, dark: bool) -> Result<()> {
        self.native.set_scheme(source, dark);
        Ok(())
    }

    fn power(&self) -> Result<Sample> {
        self.native.power()
    }

    fn stay_awake(&self, reason: &str, display: bool) -> Result<Awake> {
        self.native.stay_awake(reason, display)
    }

    fn change_badge(&self, change: BadgeChange) -> Result<()> {
        self.native.change_badge(&change)
    }

    fn set_activation_policy(&self, policy: ActivationPolicy) -> Result<()> {
        self.native.set_activation_policy(policy)
    }

    fn quit(&self) {
        self.native.quit();
    }
}

#[cfg(test)]
#[path = "toolkit_tests.rs"]
mod tests;
