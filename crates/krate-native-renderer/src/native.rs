//! The renderer as a toolkit of `krate_native_platform`: what the app asks of
//! windows and pages, on top of whatever shows the windows.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use krate_doc::editing::transfer::Format;
use krate_doc::{KeyPress, Scheme};
use krate_native_platform::backend::{Client, Core, Evaluated, Found, Native, Queue};
use krate_native_platform::badge::BadgeChange;
use krate_native_platform::chrome::{
    ActivationPolicy, ChromeChange, ChromeState, Feature, JumpTask, Look, ShareItems, ThumbButton,
};
use krate_native_platform::clipboard::{Entry, FILES, HTML, PNG, TEXT, decode_text};
use krate_native_platform::dialog::{Answer, Chosen, FileDialog, MessageDialog, Pressed};
use krate_native_platform::layout::Rect;
use krate_native_platform::menu::{MenuItem, PageCommand};
use krate_native_platform::page::FindOptions;
use krate_native_platform::permission::{Kind, decide};
use krate_native_platform::power::{Awake, Sample};
use krate_native_platform::remote::Page as RemotePage;
use krate_native_platform::screen::Display;
use krate_native_platform::shortcut::Shortcut;
use krate_native_platform::site::{Cookie, SiteData};
use krate_native_platform::theme::{Appearance, Source};
use krate_native_platform::tray::TrayIcon;
use krate_native_platform::{
    AppHandle, Error, Event, Handler, ORIGIN, Options, Queried, Result, ViewRef, WindowCommand,
    WindowOptions, WindowRef, WindowState,
};
use tokio::runtime::Handle;

use crate::input::Win;
use crate::net::{Loaded, PageNet, Server, outside};
use crate::page::Page;
use crate::logic::{self, Scripts};
use crate::script::LocalStore;
use crate::view::View;
use crate::window::{App, SurfaceEvent, Toolkit, WindowEvent, WindowSpec};
use crate::{dialog, popup};

/// How long the main thread waits for a part of a document.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long it does nothing else meanwhile.
const STEP: Duration = Duration::from_millis(2);
/// How long after a document came its memory is looked at.
const REST: Duration = Duration::from_secs(2);
/// After this long, leave an active window to its usual idle cleanup.
const TRIM_HANDOFF: Duration = Duration::from_secs(10);
/// How long a window shows the same before it counts as at rest.
const STILL: Duration = Duration::from_secs(3);
/// How long it does before its scripts clear up.
const PAUSE: Duration = Duration::from_millis(200);

thread_local! {
    static CORE: RefCell<Option<Rc<Core<Renderer>>>> = const { RefCell::new(None) };
}

/// The app, on the main thread while it runs.
pub fn core() -> Option<Rc<Core<Renderer>>> {
    CORE.with(|c| c.borrow().clone())
}

pub struct Renderer {
    pub toolkit: Rc<dyn Toolkit>,
    queue: Arc<Queue>,
    handler: Arc<dyn Handler>,
    runtime: Handle,
    debug: bool,
    icon: Option<Vec<u8>>,
    jar: crate::cookies::Jar,
    local: Rc<LocalStore>,
    /// The compiled code of the app's pages.
    logic: Option<Rc<logic::App>>,
    windows: RefCell<BTreeMap<WindowRef, Rc<Win>>>,
    views: RefCell<BTreeMap<ViewRef, Rc<View>>>,
    pub dark: Cell<bool>,
    pub ended: Cell<bool>,
}

impl Renderer {
    /// Makes the app of this process.
    pub fn start(
        toolkit: Rc<dyn Toolkit>,
        options: Options,
        storage: Option<std::path::PathBuf>,
        logic: Option<Rc<logic::App>>,
    ) -> Result<Rc<Core<Self>>> {
        let waker = toolkit.waker();
        let queue = Arc::new(Queue::new(Box::new(move || waker())));
        let handle = AppHandle::new(queue.clone());
        let renderer = Self {
            toolkit,
            queue,
            handler: options.handler.clone(),
            runtime: options.runtime.clone(),
            debug: options.debug,
            icon: options.icon.clone(),
            jar: crate::cookies::Jar::new(storage.as_deref()),
            local: Rc::new(LocalStore::new(storage)),
            logic,
            windows: RefCell::default(),
            views: RefCell::default(),
            dark: Cell::new(false),
            ended: Cell::new(false),
        };
        let core = Core::new(renderer, options, handle);
        CORE.with(|c| {
            let mut c = c.borrow_mut();
            if c.is_some() {
                return Err(Error::failed("only one app runs in a process"));
            }
            *c = Some(core.clone());
            Ok(core)
        })
    }

    /// The loop has ended. Pages end while their requests can still be told.
    pub fn stop() {
        let Some(core) = core() else { return };
        core.native.ended.set(true);
        core.native.queue.stop();
        popup::close_all();
        dialog::close_all();
        for (_, view) in core.native.views.take() {
            view.close();
        }
        core.native.windows.take();
        CORE.with(|c| c.borrow_mut().take());
    }

    pub fn window(&self, id: WindowRef) -> Option<Rc<Win>> {
        self.windows.borrow().get(&id).cloned()
    }

    pub fn any_window(&self) -> Option<Rc<Win>> {
        self.windows.borrow().values().next().cloned()
    }

    fn all_windows(&self) -> Vec<Rc<Win>> {
        self.windows.borrow().values().cloned().collect()
    }

    fn all_views(&self) -> Vec<Rc<View>> {
        self.views.borrow().values().cloned().collect()
    }

    /// Reads the settings of the system for motion and contrast again.
    pub fn follow_preferences(&self) {
        let contrast = self.toolkit.appearance().is_ok_and(|a| a.high_contrast);
        if !krate_doc::set_preferences(self.toolkit.reduced_motion(), contrast) {
            return;
        }
        for view in self.all_views() {
            view.with(|p| p.preferences_changed());
        }
    }

    pub fn scheme(&self) -> Scheme {
        if self.dark.get() {
            Scheme::Dark
        } else {
            Scheme::Light
        }
    }

    /// The window is gone, by the app or by the system.
    pub fn forget_window(&self, id: WindowRef) {
        if self.windows.borrow_mut().remove(&id).is_none() {
            return;
        }
        popup::dismiss_in(id);
        dialog::window_closed(id);
        Self::current().window_gone(id);
    }
}

/// Runs the jobs of the main thread that wait.
pub fn run_jobs(core: &Rc<Core<Renderer>>) {
    core.native.queue.run(|job| job(&**core));
}

/// Waits on the main thread for something that another thread makes, which may
/// need this one to do it.
pub fn wait_for<T>(answer: &Receiver<T>) -> Option<T> {
    let started = Instant::now();
    loop {
        match answer.recv_timeout(STEP) {
            Ok(value) => return Some(value),
            Err(RecvTimeoutError::Disconnected) => return None,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let core = core()?;
        if core.native.ended.get() || started.elapsed() > PATIENCE {
            return None;
        }
        run_jobs(&core);
    }
}

/// Loads a document for a view. It starts after the job that is running, so that
/// the shell knows the view when its request comes.
pub fn load(view: &View, number: u64, url: String) {
    let (id, server) = (view.id, view.net.server().clone());
    let Some(core) = core() else { return };
    core.handle.post(move |_| {
        let Some(core) = crate::native::core() else {
            return;
        };
        let handle = core.handle.clone();
        core.native.runtime.spawn(async move {
            let loaded = server.load(url, "text/html,*/*;q=0.8").await;
            handle.post(move |_| {
                let Some(core) = crate::native::core() else {
                    return;
                };
                let Some(view) = core.native.view(id) else {
                    return;
                };
                match loaded {
                    // The page that asked for it stays.
                    Some(Loaded {
                        attachment: Some(named),
                        url,
                        body,
                        ..
                    }) => {
                        core.downloads.attached(id, outside(&url), named, body);
                        view.with(move |p| p.stays(number));
                    }
                    loaded => view.with(move |p| p.arrived(number, loaded)),
                }
            });
        });
    });
}

/// How many ordinary pictures warrant cleanup even without a route change.
const MANY: u32 = 30;

pub fn rest_soon(window: &Win) {
    let pictures = window.pictures.get();
    if pictures >= MANY {
        watch_rest(window);
        // Only once, and only for pages that are free to enter now.
        if pictures == MANY && window.watched.get() {
            for view in window.views.borrow().iter() {
                view.now(|page| page.drawing());
            }
        }
    }
}

/// A long scroll or even a single change of route can leave tiles and detached
/// trees behind. Share one watch and wait until drawing stops in either case.
pub fn watch_rest(window: &Win) {
    if window.watched.replace(true) {
        return;
    }
    let Some(core) = core() else { return };
    let (runtime, handle) = (core.native.runtime.clone(), core.handle.clone());
    let id = window.id;
    core.native.runtime.spawn(async move {
        tokio::time::sleep(STILL).await;
        handle.post(move |_| {
            let Some(window) = crate::native::core().and_then(|c| c.native.window(id)) else {
                return;
            };
            if !window.watched.replace(false) {
                return;
            }
            if window.drawn.get().is_some_and(|at| at.elapsed() < STILL) {
                return watch_rest(&window);
            }
            let views = window.views.borrow().clone();
            if !rest_views(&views, || {
                window.pictures.set(0);
                window.os.rest();
            }) {
                return watch_rest(&window);
            }
            runtime.spawn_blocking(krate_native_platform::memstat::trim);
        });
    });
}

/// A dialog can run this job while its page is busy. Retry at idle instead
/// of queuing a collection to run just as the script resumes.
pub(crate) fn rest_views(views: &[Rc<View>], rest: impl FnOnce()) -> bool {
    if views.iter().any(|view| view.now(|_| ()).is_none()) {
        return false;
    }
    rest();
    for view in views {
        view.with(|page| page.collect_garbage());
    }
    true
}

/// Tells compiled scripts that ran for it once a window has shown nothing new for
/// a moment: they clear up then, and not in the next interaction.
pub fn still_soon(window: &Win) {
    let views = || window.views.borrow().clone();
    let ran = |v: &Rc<View>| v.now(|p| p.wants_still()).unwrap_or(true);
    if window.paused.get() || !views().iter().any(ran) {
        return;
    }
    let shown = window.drawn.get().map_or(PAUSE, |at| at.elapsed());
    let Some(core) = core() else { return };
    window.paused.set(true);
    let (handle, id) = (core.handle.clone(), window.id);
    core.native.runtime.spawn(async move {
        tokio::time::sleep(PAUSE.saturating_sub(shown)).await;
        handle.post(move |_| {
            let Some(window) = crate::native::core().and_then(|c| c.native.window(id)) else {
                return;
            };
            window.paused.set(false);
            if window.drawn.get().is_some_and(|at| at.elapsed() < PAUSE) {
                return still_soon(&window);
            }
            for view in window.views.borrow().clone() {
                view.with(|page| page.still());
            }
        });
    });
}

#[derive(Debug, PartialEq)]
enum Trim {
    Now,
    Wait(Duration),
    AtRest,
}

/// A full collection can stop a scroll for several frames. After sustained
/// drawing, rest_soon already watches the window and collects all its pages
/// when it stops. Leave the work to it only if that watch is actually armed.
fn initial_trim(age: Duration, since_draw: Option<Duration>, watched: bool) -> Trim {
    let wait = PAUSE.saturating_sub(since_draw.unwrap_or(PAUSE));
    if wait.is_zero() {
        Trim::Now
    } else if age < TRIM_HANDOFF {
        Trim::Wait(wait.min(TRIM_HANDOFF - age))
    } else if watched {
        Trim::AtRest
    } else {
        Trim::Now
    }
}

/// Gives back the memory that loading a document took and does not need any more.
pub fn trim_soon(view: ViewRef, document: u64) {
    trim_after(view, document, Instant::now(), REST);
}

fn trim_after(id: ViewRef, document: u64, loaded: Instant, delay: Duration) {
    let Some(core) = core() else { return };
    let (runtime, handle) = (core.native.runtime.clone(), core.handle.clone());
    core.native.runtime.spawn(async move {
        tokio::time::sleep(delay).await;
        handle.post(move |_| {
            let Some(view) = crate::native::core().and_then(|c| c.native.view(id)) else {
                return;
            };
            let window = view.window;
            view.with(move |page| {
                if page.document() != document {
                    return;
                }
                if let Some(window) = crate::native::core().and_then(|c| c.native.window(window)) {
                    let quiet = window.drawn.get().map(|at| at.elapsed());
                    match initial_trim(loaded.elapsed(), quiet, window.watched.get()) {
                        Trim::Now => window.os.rest(),
                        Trim::Wait(wait) => return trim_after(id, document, loaded, wait),
                        Trim::AtRest => return,
                    }
                }
                page.collect_garbage();
                runtime.spawn_blocking(krate_native_platform::memstat::trim);
            });
        });
    });
}

pub fn read_text() -> Option<String> {
    let found = core()?.native.toolkit.read_clipboard(TEXT).ok()??;
    Some(decode_text(&found))
}

pub fn write_text(text: &str) {
    if let Some(core) = core()
        && let Err(e) = core
            .native
            .toolkit
            .write_clipboard(vec![Entry::new(TEXT, text.to_owned())])
    {
        eprintln!("krate: the clipboard: {e}");
    }
}

/// The formats on the clipboard that a page can do something with.
pub fn formats() -> Vec<String> {
    let all = core().and_then(|c| c.native.toolkit.clipboard_formats().ok());
    let mut all = all.unwrap_or_default();
    all.retain(|f| f.contains('/') && !f.contains(';'));
    all
}

pub fn read_format(name: &str) -> Option<Format> {
    let data = core()?.native.toolkit.read_clipboard(name).ok()??;
    let data = if name.starts_with("text/") {
        decode_text(&data).into_bytes()
    } else {
        data.into()
    };
    Some(Format::new(name, data))
}

/// What the user pastes. Pictures come only where there is nothing to read, because
/// reading them all takes time.
pub fn read_all() -> Vec<Format> {
    let mut names = formats();
    let words = names.iter().any(|n| n == TEXT || n == HTML);
    names.retain(|n| {
        let picture = n.starts_with("image/");
        n == TEXT || n == HTML || n == FILES || n.starts_with("web ") || n == PNG && !words || !picture && n.starts_with("application/x-")
    });
    names.iter().filter_map(|n| read_format(n)).collect()
}

pub fn write_formats(formats: Vec<Format>) {
    let entry = |f: Format| Entry::new(f.name, f.data);
    if let Some(core) = core()
        && let Err(e) = core.native.toolkit.write_clipboard(formats.into_iter().map(entry).collect())
    {
        eprintln!("krate: the clipboard: {e}");
    }
}

/// Whether the scripts of a page may read the clipboard without the user pasting: what
/// the app says to `clipboardRead`. The page waits for the answer, and the app goes on.
pub fn may_read(view: ViewRef) -> bool {
    let Some(core) = core() else { return false };
    let (tell, answer) = std::sync::mpsc::channel();
    let kinds = vec![Kind::ClipboardRead];
    decide(&core.options, view, ORIGIN.into(), kinds, move |may| {
        let _ = tell.send(may);
    });
    loop {
        match answer.recv_timeout(Duration::ZERO) {
            Ok(may) => return may,
            Err(RecvTimeoutError::Disconnected) => return false,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if core.native.ended.get() {
            return false;
        }
        core.native.toolkit.wait(&Events, STEP);
        run_jobs(&core);
    }
}

fn png_of(image: &krate_doc::Image) -> Result<Bytes> {
    let failed = |e: png::EncodingError| Error::failed(format!("making a picture: {e}"));
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(failed)?;
    writer.write_image_data(&image.rgba).map_err(failed)?;
    writer.finish().map_err(failed)?;
    Ok(out.into())
}

impl Renderer {
    pub(crate) fn view(&self, id: ViewRef) -> Option<Rc<View>> {
        self.views.borrow().get(&id).cloned()
    }

    fn take_picture(&self, view: &Rc<View>, whole: bool, answer: Answer<Result<Bytes>>) {
        let (runtime, handle) = (self.runtime.clone(), Self::current().handle.clone());
        view.with(move |page| {
            let Some(image) = page.picture(whole) else {
                answer(Err(Error::failed("the view has no page")));
                return;
            };
            runtime.spawn_blocking(move || {
                let png = png_of(&image);
                handle.post(move |_| answer(png));
            });
        });
    }
}

impl Native for Renderer {
    type Window = Rc<Win>;
    type Webview = Rc<View>;
    const DIVIDER: i32 = 6;
    const SLOP: i32 = 2;
    const OVERLAYS: bool = cfg!(windows);

    fn current() -> Rc<Core<Self>> {
        core().expect("the app runs")
    }

    fn new_window(&self, id: WindowRef, o: &WindowOptions, look: &Look) -> Result<Rc<Win>> {
        self.follow_preferences();
        let or = |size: i32, usual: i32| if size > 0 { size } else { usual };
        let spec = WindowSpec {
            title: &o.title,
            width: or(o.width, 1280),
            height: or(o.height, 800),
            resizable: o.resizable,
            decorated: !look.title_bar.is_custom(),
            offscreen: o.offscreen,
            icon: self.icon.as_deref(),
        };
        let os = self.toolkit.open(id, &spec)?;
        // It is not shown yet.
        let plain = Look {
            title_bar: look.title_bar,
            ..Look::default()
        };
        if *look != plain {
            os.set_look(&plain, look)?;
        }
        let tabbing = (&o.chrome.tabbing_identifier, &o.chrome.tabbing_mode);
        if !tabbing.0.is_empty() || !tabbing.1.is_empty() {
            os.set_tabbing(tabbing.0, tabbing.1);
        }
        let window = Win::new(id, os, o.offscreen, o.resizable);
        window.title.replace(o.title.clone());
        self.windows.borrow_mut().insert(id, window.clone());
        Ok(window)
    }

    fn show_first(&self, window: &Rc<Win>) {
        if !window.offscreen {
            window.os.show();
        }
    }

    fn new_webview(
        &self,
        window: &Rc<Win>,
        id: ViewRef,
        remote: Option<&Rc<RemotePage>>,
    ) -> Result<Option<Rc<View>>> {
        if remote.is_some() {
            return Err(Error::Unsupported("a page of the web".into()));
        }
        let server = Server {
            view: id,
            handler: self.handler.clone(),
            runtime: self.runtime.clone(),
        };
        let net = Rc::new(PageNet::new(server, self.toolkit.waker(), self.debug));
        let scale = window.os.scale() as f32;
        let scripts = Scripts::new(self.logic.clone(), net.clone(), self.local.clone());
        let page = Page::new(net.clone(), scripts, self.scheme(), scale);
        let view = View::new(id, window.id, net, page);
        self.views.borrow_mut().insert(id, view.clone());
        window.add(view.clone());
        Ok(Some(view))
    }

    fn destroy_webview(&self, view: Rc<View>) {
        popup::dismiss_of(view.id);
        self.views.borrow_mut().remove(&view.id);
        if let Some(window) = self.window(view.window) {
            window.remove(view.id);
        }
        view.close();
    }

    fn destroy_window(&self, window: &Rc<Win>) {
        self.forget_window(window.id);
    }

    fn command(&self, window: &Rc<Win>, command: &WindowCommand) {
        if matches!(command, WindowCommand::Hide | WindowCommand::Minimize) {
            popup::dismiss_in(window.id);
        }
        if let WindowCommand::SetTitle(title) = command {
            window.title.replace(title.clone());
        }
        window.os.command(command);
    }

    fn state(&self, window: &Rc<Win>) -> WindowState {
        window.os.state()
    }

    fn frame(&self, window: &Rc<Win>) -> Rect {
        window.os.outer()
    }

    fn displays(&self) -> Result<Vec<Display>> {
        self.toolkit.displays()
    }

    fn client(&self, window: &Rc<Win>) -> Client {
        window.client()
    }

    fn place(&self, view: &Rc<View>, rect: Rect) {
        view.area.set(rect);
        let Some(window) = self.window(view.window) else {
            return;
        };
        let scale = window.os.scale();
        let size = |n: i32| (f64::from(n) / scale).round().max(1.0) as u32;
        let (width, height) = (size(rect.width), size(rect.height));
        view.with(move |p| p.set_viewport(width, height, scale as f32));
        window.os.redraw();
    }

    fn dividers_moved(&self, window: &Rc<Win>) {
        window.tell_min_size();
        window.os.redraw();
    }

    fn focus(&self, window: &Rc<Win>, view: &Rc<View>) {
        window.focus.set(Some(view.id));
    }

    fn set_visible(&self, view: &Rc<View>, visible: bool) {
        view.with(move |p| p.set_visible(visible));
    }

    fn load(&self, view: &Rc<View>, url: &str) {
        let url = url.to_owned();
        view.with(move |p| p.navigate(&url));
    }

    fn url(&self, view: &Rc<View>) -> String {
        view.url()
    }

    fn run(&self, view: &Rc<View>, js: &str) {
        let js = js.to_owned();
        view.with(move |p| p.run(&js));
    }

    fn ask(&self, view: &Rc<View>, js: &str, answer: Evaluated) {
        if cfg!(not(feature = "script")) {
            answer(String::new());
            return;
        }
        let js = js.to_owned();
        view.with(move |p| p.text_of(&js, answer));
    }

    fn query(&self, view: &Rc<View>, expression: &str, answer: Answer<Queried>) -> Result<()> {
        if view.url().is_empty() {
            // The shell asks by a script then, which waits for the page.
            return Err(Error::Unsupported(
                "a direct query before the page is there".into(),
            ));
        }
        let expression = expression.to_owned();
        view.with(move |p| p.query(&expression, answer));
        Ok(())
    }

    fn page_command(&self, view: &Rc<View>, command: &PageCommand) -> Result<()> {
        Page::can_do(command)?;
        let command = command.clone();
        view.with(move |p| p.command(&command));
        Ok(())
    }

    fn zoom(&self, view: &Rc<View>) -> Result<f64> {
        Ok(view.zoom.get())
    }

    fn set_zoom(&self, view: &Rc<View>, zoom: f64) -> Result<()> {
        view.zoom.set(zoom);
        view.with(move |p| p.set_zoom(zoom));
        Ok(())
    }

    fn find(&self, view: &Rc<View>, text: &str, o: FindOptions, fresh: bool, found: Found) {
        let text = text.to_owned();
        let options = krate_doc::FindOptions {
            backward: o.backward,
            match_case: o.match_case,
            no_wrap: o.no_wrap,
            continue_search: !fresh,
        };
        let handle = Self::current().handle.clone();
        view.with(move |p| {
            let matches = p.find(&text, options);
            // The core keeps its own search borrowed until this returns.
            let found = krate_native_platform::backend::MainOnly::new(found, handle.clone());
            handle.post(move |_| {
                if let Some(found) = found.take() {
                    found(matches);
                }
            });
        });
    }

    fn stop_find(&self, view: &Rc<View>) {
        view.with(Page::stop_find);
    }

    fn capture(&self, view: &Rc<View>, answer: Answer<Result<Bytes>>) -> Result<()> {
        self.take_picture(view, false, answer);
        Ok(())
    }

    fn capture_whole(&self, view: &Rc<View>, answer: Answer<Result<Bytes>>) -> Result<()> {
        self.take_picture(view, true, answer);
        Ok(())
    }

    fn one_bar(&self) -> bool {
        self.toolkit.menus().is_some()
    }

    fn app_features(&self) -> &'static [Feature] {
        self.toolkit.app_features()
    }

    fn set_bar(&self, window: Option<&Rc<Win>>, items: &[MenuItem]) -> Result<()> {
        if let Some(menus) = self.toolkit.menus() {
            return menus.set_bar(items);
        }
        if let Some(window) = window.filter(|w| !w.offscreen) {
            popup::set_bar(window, crate::menu::items(items));
        }
        Ok(())
    }

    fn popup(&self, _: WindowRef, window: &Rc<Win>, items: &[MenuItem], at: Option<(i32, i32)>) {
        popup::open_menu(window, crate::menu::items(items), at);
    }

    fn can_choose_files(&self) -> Result<()> {
        self.toolkit.can_choose_files()
    }

    fn file_dialog(&self, parent: Option<Rc<Win>>, d: &FileDialog, answer: Answer<Chosen>) {
        let parent = parent.as_ref().map(|w| &*w.os);
        let handle = Self::current().handle.clone();
        // It comes from whatever thread the dialog has.
        let answer = Box::new(move |chosen| handle.post(move |_| answer(chosen)));
        self.toolkit.choose_files(parent, d, answer);
    }

    fn message_dialog(
        &self,
        parent: Option<Rc<Win>>,
        dialog: &MessageDialog,
        answer: Answer<Pressed>,
    ) {
        dialog::show(parent, dialog, answer);
    }

    fn read_clipboard(&self, format: &str) -> Result<Option<Bytes>> {
        self.toolkit.read_clipboard(format)
    }

    fn clipboard_formats(&self) -> Result<Vec<String>> {
        self.toolkit.clipboard_formats()
    }

    fn write_clipboard(&self, entries: Vec<Entry>) -> Result<()> {
        self.toolkit.write_clipboard(entries)
    }

    fn features(&self) -> Vec<Feature> {
        self.toolkit.features()
    }

    fn set_clear(&self, view: &Rc<View>, clear: bool) {
        view.clear.set(clear);
        view.with(move |p| {
            p.set_clear(clear);
        });
        if let Some(core) = core()
            && let Some(window) = core.native.window(view.window)
        {
            window.os.redraw();
        }
    }

    fn set_look(&self, window: &Rc<Win>, old: &Look, new: &Look) -> Result<()> {
        if old.glass() != new.glass() {
            for view in window.views.borrow().clone() {
                self.set_clear(&view, new.glass());
            }
        }
        window.os.set_look(old, new)
    }

    fn read_chrome(&self, window: &Rc<Win>, state: &mut ChromeState) {
        state.resizable = window.resizable;
        state.page_edges = self.toolkit.features().contains(&Feature::Resize);
        window.os.read_chrome(state);
    }

    fn change_chrome(&self, window: &Rc<Win>, change: &ChromeChange) -> Result<()> {
        let edge = match change {
            ChromeChange::StartDrag => None,
            ChromeChange::StartResize(edge) => Some(*edge),
            other => return window.os.change_chrome(other),
        };
        if edge.is_none() && window.carry() {
            return Ok(());
        }
        match window.take_press()? {
            Some(()) => window.os.drag(edge),
            None => Ok(()),
        }
    }

    fn title_bar_double_click(&self, window: &Rc<Win>) -> bool {
        window.os.title_bar_double_click()
    }

    fn set_tabbing(&self, window: &Rc<Win>, id: &str, mode: &str) {
        window.os.set_tabbing(id, mode);
    }

    fn tabs(&self, window: &Rc<Win>) -> Vec<WindowRef> {
        window.os.tabs()
    }

    fn begin_sheet(&self, parent: &Rc<Win>, child: &Rc<Win>) {
        parent.os.begin_sheet(child.id);
    }

    fn end_sheet(&self, parent: &Rc<Win>, child: &Rc<Win>) {
        parent.os.end_sheet(child.id);
    }

    fn share(&self, window: &Rc<Win>, items: &ShareItems) {
        window.os.share(items);
    }

    fn take_shortcut(&self, name: &str, keys: &Shortcut) -> Result<()> {
        self.toolkit.take_shortcut(name, keys)
    }

    fn give_shortcut(&self, name: &str) {
        self.toolkit.give_shortcut(name);
    }

    fn cookies(&self, url: &str, answer: Answer<Result<Vec<Cookie>>>) -> Result<()> {
        answer(self.jar.list(url));
        Ok(())
    }

    fn set_cookie(&self, url: &str, cookie: &Cookie, answer: Answer<Result<()>>) -> Result<()> {
        answer(self.jar.set(url, cookie));
        Ok(())
    }

    fn delete_cookie(&self, url: &str, name: &str, answer: Answer<Result<()>>) -> Result<()> {
        answer(self.jar.delete(url, name));
        Ok(())
    }

    fn clear_site_data(&self, what: SiteData, answer: Answer<Result<()>>) -> Result<()> {
        if what.storage {
            self.local.clear();
        }
        answer(if what.cookies { self.jar.clear() } else { Ok(()) });
        Ok(())
    }

    fn power(&self) -> Result<Sample> {
        self.toolkit.power()
    }

    fn stay_awake(&self, reason: &str, display: bool) -> Result<Awake> {
        self.toolkit.stay_awake(reason, display)
    }

    fn appearance(&self) -> Result<Appearance> {
        self.toolkit.appearance()
    }

    fn set_tray(&self, icon: Option<&TrayIcon>) -> Result<()> {
        self.toolkit.set_tray(icon)
    }

    fn set_thumbs(&self, window: &Rc<Win>, buttons: &[ThumbButton]) -> Result<()> {
        window.os.set_thumbs(buttons)
    }

    fn set_jump_list(&self, tasks: &[JumpTask]) -> Result<()> {
        self.toolkit.set_jump_list(tasks)
    }

    fn change_badge(&self, change: &BadgeChange) -> Result<()> {
        self.toolkit.change_badge(change)
    }

    fn set_activation_policy(&self, policy: ActivationPolicy) -> Result<()> {
        self.toolkit.set_activation_policy(policy)
    }

    fn set_scheme(&self, source: Source, dark: bool) {
        self.toolkit.set_theme(source, dark);
        self.follow_preferences();
        if self.dark.replace(dark) == dark {
            return;
        }
        let scheme = self.scheme();
        for view in self.all_views() {
            view.with(move |p| p.set_scheme(scheme));
        }
        let windows: Vec<_> = self.windows.borrow().values().cloned().collect();
        for window in windows {
            popup::recolor_bar(&window);
            window.os.redraw();
        }
    }

    fn quit(&self) {
        self.ended.set(true);
        self.toolkit.quit();
    }
}

/// Hands the events of the window layer on.
pub struct Events;

impl App for Events {
    fn turn(&self) -> Option<Instant> {
        let core = core()?;
        run_jobs(&core);
        let mut next = popup::tick();
        let now = Instant::now();
        for view in core.native.all_views() {
            view.tick(now);
            next = match (next, view.due.get()) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        for window in core.native.all_windows() {
            next = [next, window.speak(), window.tip_tick(now), window.contact_tick(now)]
                .into_iter()
                .flatten()
                .min();
        }
        next
    }

    fn window(&self, window: WindowRef, event: WindowEvent) {
        if let Some(window) = core().and_then(|c| c.native.window(window)) {
            window.event(event);
        }
    }

    fn surface(&self, surface: u64, event: SurfaceEvent) {
        if event == SurfaceEvent::Paint
            && let Some(core) = core()
        {
            for window in core.native.all_windows() {
                window.tip_paint(surface);
            }
        }
        if !dialog::surface_event(surface, &event) {
            popup::surface_event(surface, &event);
        }
    }

    fn displays_changed(&self) {
        self.system(Event::DisplaysChanged);
    }

    fn system(&self, event: Event) {
        if let Some(core) = core() {
            core.emit(event);
        }
    }

    fn key_first(&self, window: WindowRef, key: &KeyPress) -> bool {
        let window = core().and_then(|c| c.native.window(window));
        window.is_some_and(|w| w.key_first(key))
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, PAUSE, REST, TRIM_HANDOFF, Trim, initial_trim};

    #[test]
    fn initial_trim_waits_only_for_the_remaining_pause() {
        let frame = Duration::from_millis(16);
        let left = Duration::from_millis(5);
        for watched in [false, true] {
            assert_eq!(
                initial_trim(REST, Some(frame), watched),
                Trim::Wait(PAUSE - frame)
            );
            assert_eq!(
                initial_trim(TRIM_HANDOFF - left, Some(frame), watched),
                Trim::Wait(left)
            );
            assert_eq!(initial_trim(REST, Some(PAUSE), watched), Trim::Now);
            assert_eq!(initial_trim(REST, None, watched), Trim::Now);
        }
    }

    #[test]
    fn only_an_active_watched_window_can_take_over_the_trim() {
        for age in [TRIM_HANDOFF, TRIM_HANDOFF + REST] {
            let recent = Some(Duration::from_millis(16));
            assert_eq!(initial_trim(age, recent, true), Trim::AtRest);
            assert_eq!(initial_trim(age, recent, false), Trim::Now);
            assert_eq!(initial_trim(age, Some(PAUSE), true), Trim::Now);
            assert_eq!(initial_trim(age, None, true), Trim::Now);
        }
    }
}
