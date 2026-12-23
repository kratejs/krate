use std::cell::{Cell, RefCell};
use std::ffi::{c_int, c_void};
use std::rc::Rc;

use super::chrome::{self, Press};
use super::drops::{self, Drag};
use super::ffi::{NULL, Ptr, cstr, text};
use super::page::{self, PageControls};
use super::panes::{Paned, allocated};
use super::{Gtk, Owned, api, ask, callback, connect, context, media, memory, next};
use crate::chrome::{Feature, Look, TitleBar};
use crate::layout::Layout;
use crate::menu::ContextPolicy;
use crate::origin;
use crate::remote::{Page, Policy};
use crate::restore::{PageState, clean_route};
use crate::settle::{self, Line, Pages, Shown, Told};
use crate::{
    AppHandle, Error, Event, ORIGIN, Options, Result, ViewEventKind, ViewOptions, ViewRef,
    WindowCommand, WindowEventKind, WindowOptions, WindowRef, WindowState,
};

const LOAD_FINISHED: c_int = 3;
const NAVIGATION: c_int = 0;
const NEW_WINDOW: c_int = 1;
const RESPONSE: c_int = 2;

/// Bits of `GdkWindowState`.
const ICONIFIED: c_int = 1 << 1;
const MAXIMIZED: c_int = 1 << 2;
const FULLSCREEN: c_int = 1 << 4;
const ABOVE: c_int = 1 << 5;
const FOCUSED: c_int = 1 << 7;

/// One view: a place in the window's layout, and the webview that fills it.
pub struct View {
    pub id: ViewRef,
    /// Null while the window has no webviews.
    widget: Cell<Ptr>,
    /// What the page was asked to show, or where it was when it was released.
    pub state: RefCell<PageState>,
    /// Runs when the page that comes back has loaded.
    scroll: RefCell<Option<String>>,
    /// Scripts for a page that is not there yet.
    pending: RefCell<Vec<String>>,
    pub drag: RefCell<Drag>,
    /// What a right click does, when it differs from the window.
    pub context: RefCell<Option<ContextPolicy>>,
    pub page: PageControls,
    /// Its first page has loaded.
    pub loaded: Cell<bool>,
    pub told: Rc<Told>,
    /// Set for a page of the web.
    pub remote: Option<Rc<Page>>,
}

/// Whether a window has its webviews.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Webviews {
    Live,
    /// Hidden, and waiting for its pages to tell where they are. The number
    /// is that of this release, because a window can be shown meanwhile.
    Leaving(u64),
    Gone,
}

pub struct Window {
    pub id: WindowRef,
    pub widget: Ptr,
    /// Holds the panes; a window that cannot be resized gets its size from
    /// this box.
    pub content: Ptr,
    /// The widget of the whole layout, null without webviews.
    pub root: Cell<Ptr>,
    /// The first one is the primary view. It lives as long as the window.
    pub views: RefCell<Vec<Rc<View>>>,
    pub layout: RefCell<Layout<ViewRef>>,
    pub panes: RefCell<Vec<Rc<Paned>>>,
    pub webviews: Cell<Webviews>,
    /// Who waits until its pages have their size.
    pub line: Rc<Line>,
    /// The menu bar, null without one, and the keys of its items.
    pub bar: Cell<Ptr>,
    pub(super) accelerators: RefCell<Option<Owned>>,
    pub context: RefCell<Option<ContextPolicy>>,
    /// The view that was right-clicked last.
    pub clicked: Cell<Option<ViewRef>>,
    pub look: RefCell<Look>,
    pub press: Cell<Option<Press>>,
    pub resizable: bool,
    prevent_close: Cell<bool>,
    /// The request; not every window manager acknowledges it.
    above: Cell<bool>,
}

impl View {
    fn new(id: ViewRef, widget: Ptr, remote: Option<Rc<Page>>) -> Self {
        Self {
            id,
            widget: Cell::new(widget),
            state: RefCell::default(),
            scroll: RefCell::default(),
            pending: RefCell::default(),
            drag: RefCell::default(),
            context: RefCell::default(),
            page: PageControls::default(),
            loaded: Cell::new(false),
            told: Rc::default(),
            remote,
        }
    }

    pub fn widget(&self) -> Ptr {
        self.widget.get()
    }

    pub fn set_widget(&self, widget: Ptr) {
        self.loaded.set(false);
        self.told.forget();
        self.widget.set(widget);
    }

    fn open(&self, url: &str) {
        let widget = self.widget();
        if widget.is_null() {
            return;
        }
        let url = cstr(url);
        // SAFETY: the view is alive; WebKit copies the string.
        unsafe { (api().webkit.webkit_web_view_load_uri)(widget, url.as_ptr()) };
    }

    /// Shows a route of the app, or an address that was checked. A view
    /// without a webview shows it when it gets one.
    pub fn load(&self, path: &str) {
        if let Some(page) = &self.remote {
            if self.widget().is_null() {
                page.commit(path);
            }
            self.open(path);
            return;
        }
        let route = clean_route(path);
        self.open(&format!("{ORIGIN}{route}"));
        self.scroll.take();
        self.state.replace(PageState {
            route,
            ..PageState::default()
        });
    }

    /// Shows the first page, which for one of the web its policy names.
    fn start(&self, path: &str) {
        match &self.remote {
            Some(page) => self.load(&page.first()),
            None => self.load(path),
        }
    }

    /// Loads the page again that a release saved.
    pub fn come_back(&self) {
        if let Some(page) = &self.remote {
            self.open(&page.first());
            return;
        }
        let state = self.state.borrow().clone();
        self.scroll.replace(state.scroll_script());
        self.open(&format!("{ORIGIN}{}", state.route));
    }

    /// The route it shows, without the origin, or the address of a page of
    /// the web.
    pub fn route(&self) -> String {
        let widget = self.widget();
        let url = if widget.is_null() {
            String::new()
        } else {
            // SAFETY: the view is alive and owns the string.
            unsafe { text((api().webkit.webkit_web_view_get_uri)(widget)) }
        };
        if let Some(page) = &self.remote {
            return page.address(&url);
        }
        if let Some(route) = origin::route(&url) {
            return route.to_owned();
        }
        self.state.borrow().route.clone()
    }

    /// Runs JavaScript without waiting for it.
    pub fn run(&self, js: &str) {
        ask(self.widget(), js, None);
    }

    /// The same for the app. A new webview starts with an empty document, where
    /// a script would be lost, so it waits for the first page.
    pub fn run_in_page(&self, js: &str) {
        if self.loaded.get() {
            self.run(js);
        } else {
            self.pending.borrow_mut().push(js.to_owned());
        }
    }

    /// Runs JavaScript and hands what it evaluates to, as text, to `answer`;
    /// the empty string when it failed.
    pub fn ask(&self, js: &str, answer: impl FnOnce(String) + 'static) {
        ask(self.widget(), js, Some(Box::new(answer)));
    }
}

impl Window {
    pub fn live_views(&self) -> Vec<Rc<View>> {
        let views = self.views.borrow();
        views
            .iter()
            .filter(|v| !v.widget().is_null())
            .cloned()
            .collect()
    }

    fn resize(&self, width: i32, height: i32) {
        let (width, height) = (width.max(1), height.max(1));
        let gtk = &api().gtk;
        // SAFETY: the widgets are alive.
        unsafe {
            if !self.resizable {
                (gtk.gtk_widget_set_size_request)(self.content, width, height);
            }
            (gtk.gtk_window_resize)(self.widget, width, height);
        }
    }

    pub fn state(&self) -> WindowState {
        let gtk = &api().gtk;
        let w = self.widget;
        let (mut x, mut y, mut width, mut height) = (0, 0, 0, 0);
        // SAFETY: the window is alive; the strings are copied.
        let (title, visible, focused, flags) = unsafe {
            (gtk.gtk_window_get_position)(w, &raw mut x, &raw mut y);
            (gtk.gtk_window_get_size)(w, &raw mut width, &raw mut height);
            let surface = (gtk.gtk_widget_get_window)(w);
            (
                text((gtk.gtk_window_get_title)(w)),
                (gtk.gtk_widget_get_visible)(w) != 0,
                (gtk.gtk_window_is_active)(w) != 0,
                if surface.is_null() {
                    0
                } else {
                    (api().gdk.gdk_window_get_state)(surface)
                },
            )
        };
        WindowState {
            x,
            y,
            width,
            height,
            maximized: flags & MAXIMIZED != 0,
            minimized: flags & ICONIFIED != 0,
            fullscreen: flags & FULLSCREEN != 0,
            always_on_top: self.above.get() || flags & ABOVE != 0,
            decorated: !self.look.borrow().title_bar.is_custom(),
            visible,
            focused,
            title,
        }
    }
}

impl Pages for Gtk {
    const ANSWERS: u32 = 3;

    fn current() -> Rc<Self> {
        super::current()
    }

    fn app(&self) -> (&AppHandle, &Options) {
        (&self.handle, &self.options)
    }

    fn line(&self, window: WindowRef) -> Option<Rc<Line>> {
        Some(self.window(window).ok()?.line.clone())
    }

    fn shown(&self, window: WindowRef) -> Vec<Shown> {
        let gtk = &api().gtk;
        let Ok(w) = self.with_webviews(window) else {
            return Vec::new();
        };
        // SAFETY: the window is alive.
        if unsafe { (gtk.gtk_widget_get_visible)(w.widget) } == 0 {
            return Vec::new();
        }
        let pages = w.live_views().into_iter();
        let pages = pages.filter(|v| v.remote.is_none() && v.loaded.get());
        let shown = pages.map(|v| Shown {
            view: v.id,
            told: v.told.clone(),
            size: allocated(v.widget()),
            ratio: Some(v.zoom()),
        });
        shown.collect()
    }

    fn measure(&self, view: ViewRef, js: &str, answer: Box<dyn FnOnce(String)>) {
        if let Ok(view) = self.live_view(view) {
            view.ask(js, answer);
        }
    }
}

impl Gtk {
    /// Creates a webview. All of the app share one web process, so each is
    /// related to one that already runs. A page of the web has nothing to do
    /// with them.
    pub fn new_webview(&self, remote: Option<&Page>) -> Result<Ptr> {
        if let Some(page) = remote {
            return self.new_remote_webview(page);
        }
        let of_app = |v: &&Rc<View>| v.remote.is_none();
        let related = {
            let windows = self.windows.borrow();
            let view = |w: &Rc<Window>| w.live_views().iter().find(of_app).map(|v| v.widget());
            windows.values().find_map(view)
        };
        let webkit = &api().webkit;
        // SAFETY: the context and the related view are alive.
        let widget = unsafe {
            match related {
                Some(v) => (webkit.webkit_web_view_new_with_related_view)(v),
                None => (webkit.webkit_web_view_new_with_context)(self.context),
            }
        };
        if widget.is_null() {
            return Err(Error::failed("WebKit could not create a webview"));
        }
        Ok(widget)
    }

    /// Settings and signals of a new webview.
    pub fn set_up(&self, view: &View) {
        let (widget, id) = (view.widget(), view.id.0);
        connect(widget, "close", on_page_close as *const c_void, id);
        let gone = on_process_gone as *const c_void;
        connect(widget, "web-process-terminated", gone, id);
        page::watch(view);
        if let Some(page) = &view.remote {
            self.set_up_remote(view, page);
            return;
        }
        memory::apply_settings(&self.options, widget);
        connect(widget, "decide-policy", on_policy as *const c_void, id);
        connect(widget, "load-changed", on_load as *const c_void, id);
        drops::watch(view);
        context::watch(view);
        chrome::watch(view);
        media::watch(view);
    }

    fn new_view(&self, remote: Option<Policy>) -> Result<Rc<View>> {
        let remote = remote.map(|p| Page::new(p, &self.web.stores)).transpose()?;
        let widget = self.new_webview(remote.as_deref())?;
        let view = View::new(ViewRef(next(&self.next_view)), widget, remote);
        self.set_up(&view);
        Ok(Rc::new(view))
    }

    pub fn new_window(&self, o: WindowOptions) -> Result<(WindowRef, ViewRef)> {
        o.chrome.validate().map_err(Error::Failed)?;
        let view = self.new_view(o.remote)?;
        let id = WindowRef(next(&self.next_window));
        let mut look = Look::new(&o.chrome, &[Feature::Transparent], false);
        let (width, height) = (o.width.max(1), o.height.max(1));
        let gtk = &api().gtk;
        // SAFETY: GTK is initialized; every pointer was just created. The
        // containers take over the floating references of their children.
        let (widget, content) = unsafe {
            // One that is not on any screen still draws.
            let widget = if o.offscreen {
                (gtk.gtk_offscreen_window_new)()
            } else {
                (gtk.gtk_window_new)(0)
            };
            (gtk.gtk_window_set_title)(widget, cstr(&o.title).as_ptr());
            (gtk.gtk_window_set_default_size)(widget, width, height);
            (gtk.gtk_window_set_resizable)(widget, c_int::from(o.resizable));
            if look.title_bar.is_custom() {
                (gtk.gtk_window_set_decorated)(widget, 0);
            }
            look.transparent = look.transparent && chrome::make_clear(widget);
            let content = (gtk.gtk_box_new)(1, 0);
            (gtk.gtk_container_add)(widget, content);
            if !o.resizable {
                (gtk.gtk_widget_set_size_request)(content, width, height);
            }
            (widget, content)
        };
        for (signal, handler) in [
            ("destroy", on_destroy as *const c_void),
            ("delete-event", on_delete as *const c_void),
            ("window-state-event", on_state as *const c_void),
        ] {
            connect(widget, signal, handler, id.0);
        }
        let window = Rc::new(Window {
            id,
            widget,
            content,
            root: Cell::new(NULL),
            layout: RefCell::new(Layout::pane(view.id)),
            views: RefCell::new(vec![view.clone()]),
            panes: RefCell::default(),
            webviews: Cell::new(Webviews::Live),
            line: Rc::default(),
            bar: Cell::new(NULL),
            accelerators: RefCell::default(),
            context: RefCell::default(),
            clicked: Cell::new(None),
            look: RefCell::new(look),
            press: Cell::new(None),
            resizable: o.resizable,
            prevent_close: Cell::new(false),
            above: Cell::new(false),
        });
        self.windows.borrow_mut().insert(id, window.clone());
        if !o.offscreen {
            self.install_bar(&window);
        }
        self.apply_layout(&window);
        window.clear_views();
        view.start(&o.path);
        // SAFETY: the window is alive.
        unsafe { (gtk.gtk_widget_show_all)(widget) };
        Ok((id, view.id))
    }

    /// The window, unless it has given its webviews up.
    fn with_webviews(&self, window: WindowRef) -> Result<Rc<Window>> {
        let w = self.window(window)?;
        if w.webviews.get() == Webviews::Live {
            Ok(w)
        } else {
            Err(Error::failed("the window is released; show it first"))
        }
    }

    pub fn new_pane(&self, window: WindowRef, o: ViewOptions) -> Result<ViewRef> {
        let w = self.with_webviews(window)?;
        w.read_ratios();
        // The layout first: it may refuse, and nothing exists yet.
        let id = ViewRef(self.next_view.get());
        let layout = w.layout.borrow().with_view(&o.beside, id, o.at);
        let layout = layout.map_err(Error::Failed)?;
        let view = self.new_view(o.remote)?;
        w.views.borrow_mut().push(view.clone());
        w.clear_views();
        self.change_layout(&w, layout)?;
        view.start(&o.path);
        Ok(view.id)
    }

    pub fn drop_pane(&self, view: ViewRef, kind: ViewEventKind) -> Result<()> {
        let (w, v) = self.view(view)?;
        let w = self.with_webviews(w.id)?;
        if w.views.borrow()[0].id == view {
            return Err(Error::failed(
                "the primary view cannot be removed; close the window instead",
            ));
        }
        w.read_ratios();
        let layout = w.layout.borrow().without_view(&view);
        let layout = layout.map_err(Error::Failed)?;
        w.views.borrow_mut().retain(|v| v.id != view);
        // The webview goes with the old panes.
        v.set_widget(NULL);
        self.change_layout(&w, layout)?;
        let gone = Event::View {
            view,
            kind,
            path: String::new(),
        };
        settle::when_settled(self, w.id, Box::new(move |_| super::current().emit(gone)));
        Ok(())
    }

    pub fn new_layout(&self, window: WindowRef, layout: Layout<ViewRef>) -> Result<()> {
        let w = self.with_webviews(window)?;
        self.change_layout(&w, layout)
    }

    /// Closes the window, or releases it when the app keeps its last one.
    fn close(&self, w: &Rc<Window>) {
        if self.parks(w) {
            self.release(w);
        } else {
            // SAFETY: the window is in the table, so its widget is alive.
            unsafe { (api().gtk.gtk_widget_destroy)(w.widget) };
        }
    }

    pub fn command(&self, window: WindowRef, command: WindowCommand) -> Result<()> {
        use WindowCommand as C;
        let w = self.window(window)?;
        let gtk = &api().gtk;
        if matches!(command, C::Show | C::Focus) {
            self.revive(&w)?;
        }
        // SAFETY: the window is in the table, so its widget is alive; GTK
        // copies the strings.
        unsafe {
            match command {
                C::Close => self.close(&w),
                C::SetTitle(title) => {
                    (gtk.gtk_window_set_title)(w.widget, cstr(&title).as_ptr());
                }
                C::SetSize(width, height) => w.resize(width, height),
                // Wayland ignores positions.
                C::SetPosition(x, y) => (gtk.gtk_window_move)(w.widget, x, y),
                C::SetAlwaysOnTop(on) => {
                    w.above.set(on);
                    (gtk.gtk_window_set_keep_above)(w.widget, c_int::from(on));
                }
                C::SetFullscreen(true) => (gtk.gtk_window_fullscreen)(w.widget),
                C::SetFullscreen(false) => (gtk.gtk_window_unfullscreen)(w.widget),
                C::SetDecorated(on) => {
                    w.set_title_bar(if on { TitleBar::Native } else { TitleBar::None })
                }
                C::SetPreventClose(on) => w.prevent_close.set(on),
                C::Minimize => (gtk.gtk_window_iconify)(w.widget),
                C::Maximize => (gtk.gtk_window_maximize)(w.widget),
                C::Restore => {
                    (gtk.gtk_window_deiconify)(w.widget);
                    (gtk.gtk_window_unfullscreen)(w.widget);
                    (gtk.gtk_window_unmaximize)(w.widget);
                }
                C::Focus => (gtk.gtk_window_present)(w.widget),
                C::Show => (gtk.gtk_widget_show)(w.widget),
                C::Hide => {
                    (gtk.gtk_widget_hide)(w.widget);
                    self.memory_pressure(&w);
                }
                C::Release => self.release(&w),
            }
        }
        Ok(())
    }

    /// Tells that a view shows its page, behind what is still to be told of
    /// the window.
    pub fn navigated(&self, w: &Window, view: &View) {
        let event = Event::View {
            view: view.id,
            kind: ViewEventKind::Navigated,
            path: view.route(),
        };
        settle::in_turn(self, w.id, Box::new(move |_| super::current().emit(event)));
    }

    fn window_event(&self, window: WindowRef, kind: WindowEventKind) {
        self.emit(Event::Window { window, kind });
    }
}

fn window_ref(id: Ptr) -> WindowRef {
    WindowRef(id as usize as u64)
}

unsafe extern "C" fn on_destroy(_: Ptr, id: Ptr) {
    callback((), |gtk| {
        let id = window_ref(id);
        let Some(window) = gtk.windows.borrow_mut().remove(&id) else {
            return;
        };
        drop(window.panes.take());
        for v in window.views.borrow().iter() {
            v.set_widget(NULL);
        }
        settle::flush(&**gtk, &window.line);
        // The views first: with the window, their ids are free again.
        for v in window.views.borrow().iter() {
            gtk.emit(Event::View {
                view: v.id,
                kind: ViewEventKind::Closed,
                path: String::new(),
            });
        }
        gtk.window_event(id, WindowEventKind::Closed);
        if !gtk.windows.borrow().is_empty() {
            memory::trim_soon();
        } else if !gtk.options.keep_alive {
            crate::Desktop::quit(&**gtk);
        }
    });
}

/// The close button. Returning 1 keeps the window.
unsafe extern "C" fn on_delete(_: Ptr, _: Ptr, id: Ptr) -> c_int {
    callback(0, |gtk| {
        let Ok(w) = gtk.window(window_ref(id)) else {
            return 0;
        };
        if w.prevent_close.get() {
            gtk.window_event(w.id, WindowEventKind::CloseRequested);
            return 1;
        }
        gtk.close(&w);
        1
    })
}

/// `GdkEventWindowState`.
#[repr(C)]
struct StateEvent {
    kind: c_int,
    window: Ptr,
    send_event: i8,
    changed: c_int,
    now: c_int,
}

unsafe extern "C" fn on_state(_: Ptr, event: Ptr, id: Ptr) -> c_int {
    if event.is_null() {
        return 0;
    }
    // SAFETY: GTK passes this event to window-state-event.
    let (changed, now) = unsafe {
        let e = &*event.cast::<StateEvent>();
        (e.changed, e.now)
    };
    callback((), |gtk| {
        let Ok(w) = gtk.window(window_ref(id)) else {
            return;
        };
        if changed & now & ICONIFIED != 0 {
            gtk.memory_pressure(&w);
        }
        if changed & FOCUSED != 0 {
            let kind = if now & FOCUSED != 0 {
                WindowEventKind::Focus
            } else {
                WindowEventKind::Blur
            };
            gtk.window_event(w.id, kind);
        }
    });
    0
}

/// `window.close()` in a page: a side view goes away, the primary one takes
/// its window with it.
unsafe extern "C" fn on_process_gone(_: Ptr, reason: c_int, id: Ptr) {
    let view = ViewRef(id as usize as u64);
    // WebKitWebProcessTerminationReason. The last one is a wish of the app.
    let reason = match reason {
        0 => "crashed",
        1 => "out-of-memory",
        2 => "killed",
        _ => "unknown",
    };
    callback((), |gtk| gtk.emit(Event::ViewCrashed { view, reason }));
}

unsafe extern "C" fn on_page_close(_: Ptr, id: Ptr) {
    callback((), |gtk| {
        let id = ViewRef(id as usize as u64);
        // Not from inside the signal of the webview that is destroyed.
        gtk.handle.post(move |_| {
            let gtk = super::current();
            let Ok((w, _)) = gtk.view(id) else { return };
            let primary = w.views.borrow()[0].id == id;
            if primary {
                gtk.close(&w);
            } else {
                // It can only fail when the view is on its way out already.
                let _ = gtk.drop_pane(id, ViewEventKind::Closed);
            }
        });
    });
}

unsafe extern "C" fn on_load(_: Ptr, event: c_int, id: Ptr) {
    if event != LOAD_FINISHED {
        return;
    }
    callback((), |gtk| {
        if let Ok((w, view)) = gtk.view(ViewRef(id as usize as u64)) {
            view.loaded.set(true);
            let scroll = view.scroll.take().into_iter();
            for js in scroll.chain(view.pending.take()) {
                view.run(&js);
            }
            gtk.navigated(&w, &view);
        }
    });
}

/// The navigation lock: a page of the app stays on the app origin.
unsafe extern "C" fn on_policy(_: Ptr, decision: Ptr, kind: c_int, id: Ptr) -> c_int {
    if kind == RESPONSE {
        return callback(0, |gtk| {
            c_int::from(gtk.download_response(ViewRef(id as usize as u64), decision))
        });
    }
    if kind != NAVIGATION && kind != NEW_WINDOW {
        return 0;
    }
    // A panic here must not let the navigation through.
    callback(1, |gtk| {
        let webkit = &api().webkit;
        // SAFETY: WebKit passes a navigation decision for these two kinds.
        let url = unsafe {
            let action = (webkit.webkit_navigation_policy_decision_get_navigation_action)(decision);
            let request = if action.is_null() {
                NULL
            } else {
                (webkit.webkit_navigation_action_get_request)(action)
            };
            if request.is_null() {
                String::new()
            } else {
                text((webkit.webkit_uri_request_get_uri)(request))
            }
        };
        if kind == NAVIGATION && origin::allowed(&url) {
            return 0;
        }
        // SAFETY: the decision is still open.
        unsafe { (webkit.webkit_policy_decision_ignore)(decision) };
        gtk.emit(Event::NavigationBlocked {
            view: ViewRef(id as usize as u64),
            url,
        });
        1
    })
}
