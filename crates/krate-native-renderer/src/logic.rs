//! What runs the scripts of a page: the engine, or the compiled logic of the
//! app, chosen for each document from `app/logic.json`. [`Scripts`] has the
//! names of [`Embed`], which `page.rs` calls.

mod host;
mod library;

use library::Library;
pub use library::load;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use krate_doc::profile::mark;
use krate_doc::{
    BaseDocument, Doc, DomEvent, DomEventData, Event, Hooked, ListenerId, NodeId, Payload, ScriptHook, UserEvent,
    UserHook, UserKind, window_node,
};
use krate_logic_abi::{Entry, Logic, RemoteLogic, Table, VERSION, outcome, serve_host};
use krate_native_platform::backend::Renderer;
use krate_native_proto::route::RouteMatcher;

use crate::net::PageNet;
use crate::script::{Embed, Evaluation, LocalStore, Navigation, Session, Tick};
use host::State;

/// The format of `logic.json`.
const MANIFEST: u64 = 1;
/// The events of the user and the document that a page hears.
const EVENTS: &[&str] = &[
    "pointerdown",
    "pointerup",
    "pointermove",
    "pointercancel",
    "pointerenter",
    "pointerleave",
    "pointerover",
    "pointerout",
    "mousedown",
    "mouseup",
    "mousemove",
    "mouseenter",
    "mouseleave",
    "mouseover",
    "mouseout",
    "click",
    "dblclick",
    "contextmenu",
    "wheel",
    "keydown",
    "keyup",
    "keypress",
    "beforeinput",
    "input",
    "change",
    "focus",
    "blur",
    "focusin",
    "focusout",
    "scroll",
    "toggle",
    "close",
    "cancel",
    "compositionstart",
    "compositionupdate",
    "compositionend",
    "touchstart",
    "touchmove",
    "touchend",
    "touchcancel",
];
/// Logic that is linked into the program instead of loaded, by the name of its
/// library. For tests.
static LINKED: Mutex<Vec<(String, Entry)>> = Mutex::new(Vec::new());

/// An app whose `logic.json` names `library` is given `entry` in its place.
pub fn provide(library: &str, entry: Entry) {
    let mut linked = LINKED.lock().unwrap_or_else(|e| e.into_inner());
    linked.push((library.to_owned(), entry));
}

#[derive(Debug, Clone, PartialEq)]
pub enum Runs {
    Compiled,
    /// Compiled, with these scripts on an engine on the same document: those
    /// of other origins.
    Beside(Vec<String>),
    Engine,
}

/// The library of an app, loaded once by whichever thread is first.
struct Shared {
    path: PathBuf,
    /// Of the file, for a library that was unpacked from the program.
    hash: Option<String>,
    /// `None` when it cannot be loaded.
    loaded: OnceLock<Option<Library>>,
}

/// The compiled code of an app. One for all views.
pub struct App {
    library: Arc<Shared>,
    pages: HashMap<String, Runs>,
    fallbacks: RouteMatcher,
    /// Pages whose compiled code failed: they run on the engine from then on.
    faulted: RefCell<HashSet<String>>,
}

/// The file name of a path of a URL.
fn decode(path: &str) -> String {
    let hex = |b: u8| (b as char).to_digit(16);
    let (bytes, mut out, mut i) = (path.as_bytes(), Vec::new(), 0);
    while i < bytes.len() {
        let pair = (bytes[i] == b'%')
            .then(|| Some(hex(*bytes.get(i + 1)?)? * 16 + hex(*bytes.get(i + 2)?)?))
            .flatten();
        match pair {
            Some(b) => (out.push(b as u8), i += 3),
            None => (out.push(bytes[i]), i += 1),
        };
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl App {
    /// What the app ships. `None` when it has no compiled code, or the engine is
    /// asked for with `KRATE_LOGIC=engine`.
    pub fn load(app: &Renderer) -> Option<Rc<Self>> {
        if std::env::var_os("KRATE_LOGIC").is_some_and(|v| v == "engine") {
            return None;
        }
        let manifest: serde_json::Value = serde_json::from_str(app.compiled.as_deref()?)
            .map_err(|e| eprintln!("krate: logic.json: {e}; pages run on the engine"))
            .ok()?;
        let name = manifest["library"].as_str().unwrap_or_default();
        if manifest["version"].as_u64() != Some(MANIFEST)
            || name.is_empty()
            || Path::new(name).file_name() != Some(name.as_ref())
        {
            eprintln!("krate: logic.json is of another version; pages run on the engine");
            return None;
        }
        let pages = manifest["pages"].as_object()?.iter().map(|(page, runs)| {
            let beside = runs["beside"].as_array().map(|scripts| {
                let names = scripts.iter().filter_map(|s| s.as_str());
                Runs::Beside(names.map(str::to_owned).collect())
            });
            let runs = match runs.as_str() {
                Some("compiled") => Runs::Compiled,
                _ => beside.unwrap_or(Runs::Engine),
            };
            (page.clone(), runs)
        });
        let fallbacks = app.fallbacks.iter().map(|f| (f.0.as_str(), f.1.as_str()));
        Some(Rc::new(Self {
            library: Arc::new(Shared {
                path: app
                    .library
                    .clone()
                    .unwrap_or_else(|| app.app_dir.join("logic").join(name)),
                hash: app.library_sha256.clone(),
                loaded: OnceLock::new(),
            }),
            pages: pages.collect(),
            fallbacks: RouteMatcher::new(fallbacks).unwrap_or_default(),
            faulted: RefCell::default(),
        }))
    }

    /// The page that an address of the app shows, and what it runs on, found as
    /// the server of the shell finds the file.
    pub fn page(&self, url: &str) -> Option<(String, Runs)> {
        let path = url.strip_prefix(krate_doc::ORIGIN)?;
        let path = path.split(['?', '#']).next()?;
        let name = decode(path.trim_start_matches('/'));
        let mut names = if name.is_empty() || name.ends_with('/') {
            vec![format!("{name}index.html")]
        } else {
            vec![
                name.clone(),
                format!("{name}/index.html"),
                format!("{name}.html"),
            ]
        };
        if let Some((file, _)) = self.fallbacks.find(path) {
            names.push(file.to_owned());
        }
        names.push("404.html".to_owned());
        names
            .into_iter()
            .find_map(|n| self.pages.get(&n).map(|r| (n, r.clone())))
            .map(|(n, runs)| {
                let failed = self.faulted.borrow().contains(&n);
                (n, if failed { Runs::Engine } else { runs })
            })
    }

    /// What loads the library and makes what the first document needs, for
    /// another thread while the window opens and the document is parsed. An app
    /// without a compiled page has none.
    pub fn prepare(&self) -> Option<impl FnOnce() + Send + use<>> {
        if self.pages.values().all(|runs| *runs == Runs::Engine) {
            return None;
        }
        let library = self.library.clone();
        Some(move || {
            if let Some(library) = library.get() {
                library.prepare();
            }
        })
    }
}

impl Shared {
    fn get(&self) -> Option<Library> {
        *self.loaded.get_or_init(|| {
            let linked = LINKED.lock().unwrap_or_else(|e| e.into_inner());
            let name = self.path.file_name();
            if let Some((_, entry)) = linked.iter().find(|l| name == Some(l.0.as_ref())) {
                return Some(Library::linked(*entry));
            }
            drop(linked);
            library::load(&self.path, self.hash.as_deref())
                .map_err(|e| {
                    eprintln!(
                        "krate: the compiled pages of {}: {e}; they run on the engine",
                        self.path.display()
                    );
                })
                .ok()
        })
    }
}

/// The document whose logic is compiled.
struct Compiled {
    logic: Rc<RemoteLogic>,
    page: String,
    opened: bool,
    listeners: Vec<ListenerId>,
    /// The engine that only answers what a test or a tool evaluates.
    idle: Option<Embed>,
    /// The code failed and the page was asked for again.
    failed: bool,
    /// The engine of the view runs scripts of the document too.
    beside: bool,
    /// Its number in the session history.
    number: u64,
    /// The address and state the engine beside was last told.
    engine_at: (String, String),
    /// When the document began and when its load event ended, in milliseconds
    /// of the system's clock.
    times: (f64, f64),
}

/// The system's clock in milliseconds.
fn clock() -> f64 {
    let since = std::time::SystemTime::UNIX_EPOCH.elapsed();
    since.map_or(0.0, |t| t.as_secs_f64() * 1000.0)
}

/// The scripts of a view's documents, one after another.
pub struct Scripts {
    engine: Embed,
    session: Rc<Session>,
    local: Rc<LocalStore>,
    app: Option<Rc<App>>,
    net: Rc<PageNet>,
    /// What compiled pages ask, and the table that serves it to them.
    host: Option<(Rc<State>, *const Table)>,
    page: Option<Compiled>,
    /// The navigation of the last tick takes the place of the shown document.
    reload: bool,
}

/// How many scripts of the page run before its first picture, counted as the
/// build orders them: those without `defer` and `type=module` come first, in
/// the order of the document, and the last one that also lacks `async` ends
/// what a browser would wait for.
fn before_first_picture(doc: &Doc) -> u32 {
    let base = doc.inner().base_url().to_string();
    let base = url::Url::parse(&base).ok();
    let scripts = doc.inner().query_selector_all("script").unwrap_or_default();
    let (mut order, mut first) = (0, 0);
    for node in scripts {
        let attribute = |name| krate_doc::dom::attribute(doc.inner(), node, name);
        let kind = attribute("type").unwrap_or_default();
        if !matches!(kind.as_str(), "" | "module" | "text/javascript")
            || kind == "module"
            || attribute("defer").is_some()
        {
            continue;
        }
        let src = attribute("src");
        let here = src.as_ref().is_some_and(|src| {
            let url = base.as_ref().and_then(|b| b.join(src).ok());
            url.is_some_and(|u| u.as_str().starts_with(krate_doc::ORIGIN))
        });
        let text = doc.inner().get_node(node).map(|n| n.text_content());
        let inline = src.is_none() && text.is_some_and(|t| !t.trim().is_empty());
        if here {
            order += 1;
            if attribute("async").is_none() {
                first = order;
            }
        }
        if inline {
            order += 1;
            first = order;
        }
    }
    first
}

impl Scripts {
    pub fn new(app: Option<Rc<App>>, net: Rc<PageNet>, local: Rc<LocalStore>) -> Self {
        let mut engine = Embed::with_session(true, Session::sharing(local.clone()));
        engine.set_host(net.clone());
        engine.set_late_scripts(true);
        let session = engine.session();
        Self {
            engine,
            session,
            local,
            app,
            net,
            host: None,
            page: None,
            reload: false,
        }
    }

    pub fn running(&self) -> bool {
        self.page.is_some() || self.engine.running()
    }

    /// Whether an engine runs the scripts of the document.
    pub fn engine_running(&self) -> bool {
        self.page.is_none() && self.engine.running()
    }

    pub fn loaded(&mut self, doc: &mut Doc, navigation: Option<&Navigation>) {
        self.page = None;
        let address = match navigation {
            Some(n) => n.url.clone(),
            None => doc.inner().base_url().to_string(),
        };
        let found = self.app.as_ref().and_then(|a| a.page(&address));
        match found {
            Some((page, Runs::Compiled)) if self.compile(doc, navigation, &page, &[]) => {}
            Some((page, Runs::Beside(scripts)))
                if self.compile(doc, navigation, &page, &scripts) => {}
            _ => self.engine.loaded(doc, navigation),
        }
    }

    /// False when the library cannot run the page.
    #[allow(unsafe_code)]
    fn compile(
        &mut self,
        doc: &mut Doc,
        navigation: Option<&Navigation>,
        page: &str,
        beside: &[String],
    ) -> bool {
        let Some(app) = self.app.clone() else {
            return false;
        };
        let began = clock();
        let Some(Library { entry, .. }) = app.library.get() else {
            return false;
        };
        mark("library here");
        let (state, table) = self.host.get_or_insert_with(|| {
            let state = Rc::new(State::new(
                self.net.clone(),
                self.session.clone(),
                app.clone(),
            ));
            (state.clone(), serve_host(Box::new(host::Bridge(state))))
        });
        let state = state.clone();
        if let Some(navigation) = navigation {
            doc.inner_mut().set_base_url(&navigation.url);
        }
        let url = doc.inner().base_url().to_string();
        let replace = navigation.is_some_and(|n| n.replace);
        let traverse = navigation.and_then(|n| n.history_index);
        state.begin(&url);
        let first = before_first_picture(doc);
        // The logic reads the document as it is made.
        // SAFETY: the table is never freed, and both sides have this version or
        // the answer is null.
        let logic = state.enter(doc, || unsafe { entry(VERSION, *table) });
        mark("runtime here");
        // SAFETY: a table of logic starts with its version.
        if logic.is_null() || unsafe { (*logic).version } != VERSION {
            eprintln!(
                "krate: the compiled pages were built for another version of the renderer, or cannot start; they run on the engine"
            );
            return false;
        }
        // SAFETY: the library made it for this version.
        let logic = Rc::new(unsafe { RemoteLogic::new(logic) });
        let (number, restore) = self.session.enter(&url, replace, traverse);
        state.number(number);
        if let Some((x, y)) = restore {
            doc.resolve();
            doc.scroll_viewport_to(x, y);
        }
        state.scrolled_to(doc.viewport_scroll());
        let held = state.held.clone();
        let listeners = listen(doc, &state, &logic, &held);
        doc.set_user_hook(Some(told(&state, &logic, held)));
        self.page = Some(Compiled {
            logic,
            page: page.to_owned(),
            opened: false,
            listeners,
            idle: None,
            failed: false,
            beside: false,
            number,
            engine_at: Default::default(),
            times: (began, began),
        });
        // The listeners of the logic are there first, so it hears every event
        // before the engine does, which learns whether the logic prevented it.
        // What blocks in the engine runs before what blocks in the logic.
        if !beside.is_empty() {
            self.start_beside(doc, beside);
        }
        if first > 0
            && let (Some(compiled), Some((state, _))) = (&self.page, &self.host)
        {
            state.enter(doc, || compiled.logic.open_first(&compiled.page, first));
            if compiled.logic.fault().is_some() {
                state.wake_view();
            }
        }
        true
    }

    /// Starts the engine for these scripts of a compiled document alone, in
    /// the history entry, storage and cookies the logic has.
    fn start_beside(&mut self, doc: &mut Doc, scripts: &[String]) {
        let Some(page) = &mut self.page else {
            return;
        };
        let base = url::Url::parse(&doc.inner().base_url().to_string()).ok();
        let names: Vec<String> = scripts
            .iter()
            .filter_map(|s| Some(base.as_ref()?.join(s).ok()?.to_string()))
            .collect();
        self.engine.set_join(Some(page.number));
        let told = doc.user_hook();
        page.beside = self.engine.loaded_only(doc, None, &names);
        heard_by_both(doc, told);
        page.engine_at = at(&self.session);
    }

    /// `Host::run_beside`: a script the logic put into the document.
    fn run_beside(&mut self, doc: &mut Doc, url: &str) {
        let Some(page) = &self.page else {
            return;
        };
        if let Some((text, module)) = krate_logic_abi::script_text(url) {
            if !page.beside {
                self.start_beside(doc, &[]);
            }
            let mut quoted = String::new();
            krate_doc::json_str(&text, &mut quoted);
            let module = if module { "s.type = 'module'; " } else { "" };
            // It runs as the element gets into the document, and leaves it as it was.
            let js = format!(
                "{{const s = document.createElement('script'); {module}s.textContent = {quoted}; document.head.appendChild(s); s.remove()}}"
            );
            if let Err(e) = self.engine.eval_detached(doc, &js) {
                eprintln!("krate: an inline script: {e}");
            }
            return;
        }
        let mut quoted = String::new();
        krate_doc::json_str(url, &mut quoted);
        if !page.beside {
            // The engine runs it from the document when it is there already.
            let there = doc.select(&format!("script[src={quoted}]")).is_some();
            self.start_beside(doc, &[url.to_owned()]);
            if there {
                return;
            }
        }
        let js = format!(
            "{{const s = document.createElement('script'); s.src = {quoted}; document.head.appendChild(s)}}"
        );
        if let Err(e) = self.engine.eval_detached(doc, &js) {
            eprintln!("krate: the script {url}: {e}");
        }
    }

    /// Runs the scripts of the page.
    fn open(&mut self, doc: &mut Doc) {
        let (Some(page), Some((state, _))) = (&mut self.page, &self.host) else {
            return;
        };
        if std::mem::replace(&mut page.opened, true) {
            return;
        }
        if !state.enter(doc, || page.logic.open(&page.page)) && page.logic.fault().is_none() {
            eprintln!("krate: the compiled code has no page {}", page.page);
        }
        page.times.1 = clock();
    }

    pub fn unloading(&mut self, doc: &mut Doc) {
        self.engine.unloading(doc);
        let Some(mut page) = self.page.take() else {
            return;
        };
        if let Some(idle) = &mut page.idle {
            idle.unloading(doc);
        }
        for id in page.listeners {
            doc.listeners().remove(id);
        }
        doc.set_user_hook(None);
        if let Some((state, _)) = &self.host {
            self.session.leave(state.document(), doc.viewport_scroll());
            if page.logic.fault().is_none() {
                state.enter(doc, || page.logic.unload());
            }
            if page.logic.revive().is_some() {
                // None of its code runs again.
                state.enter(doc, || page.logic.discard());
            }
            state.end();
        }
    }

    pub fn take_reload(&mut self) -> bool {
        std::mem::take(&mut self.reload)
    }

    /// Asks for the page of a document whose compiled code failed once more,
    /// which then runs on the engine. The document is left as any other is,
    /// when the new one is here.
    fn failed(&mut self) -> Option<Tick> {
        let page = self.page.as_mut()?;
        if page.failed {
            return Some(Tick::default());
        }
        let fault = page.logic.fault()?;
        page.failed = true;
        eprintln!(
            "krate: page {}: the compiled code failed in `{}`: {}; the page is loaded again on the script engine",
            page.page, fault.operation, fault.message
        );
        if let Some(app) = &self.app {
            app.faulted.borrow_mut().insert(page.page.clone());
        }
        let url = self.host.as_ref().map(|(state, _)| state.url())?;
        self.reload = true;
        Some(Tick {
            navigation: Some(Navigation {
                url,
                replace: true,
                history_index: None,
            }),
            ..Tick::default()
        })
    }

    pub fn tick(&mut self, doc: &mut Doc) -> Tick {
        if self.page.is_none() {
            return self.engine.tick(doc);
        }
        if let Some(tick) = self.failed() {
            return tick;
        }
        self.open(doc);
        let (Some(page), Some((state, _))) = (&mut self.page, &self.host) else {
            return Tick::default();
        };
        for answer in state.take_answers() {
            state.enter(doc, || answer.deliver(&*page.logic));
        }
        let traversals = state.take_traversals();
        for (url, data) in &traversals {
            state.enter(doc, || page.logic.traversed(url, data));
        }
        if page.beside {
            for (url, data) in traversals {
                self.engine.traversed(url, data);
                page.engine_at = at(&self.session);
            }
        }
        if state.scrolled_to(doc.viewport_scroll()) {
            state.enter(doc, || page.logic.scrolled());
        }
        let next = state.enter(doc, || page.logic.pump());
        let mut tick = Tick {
            navigation: state.take_navigation(),
            again: (next >= 0.0).then(|| Duration::from_secs_f64(next / 1000.0)),
            frame: state.take_frame(),
        };
        if let Some(tick) = self.failed() {
            return tick;
        }
        for url in self
            .host
            .as_ref()
            .map(|h| h.0.take_beside())
            .unwrap_or_default()
        {
            self.run_beside(doc, &url);
            // The element that asked for it hears of it.
            if let (Some(page), Some((state, _))) = (&self.page, &self.host) {
                let none = krate_logic_abi::Node(0);
                state.enter(doc, || {
                    page.logic.event("besideran", none, false, &[], &url)
                });
            }
        }
        let (Some(page), Some((state, _))) = (&mut self.page, &self.host) else {
            return tick;
        };
        if let Some(idle) = &mut page.idle {
            for message in state.take_errors() {
                let mut text = String::new();
                krate_doc::json_str(&message, &mut text);
                let js = format!("(globalThis.__krateErrs ||= []).push({text})");
                let _ = idle.eval_detached(doc, &js);
            }
            if let Some(url) = state.take_moved() {
                let mut text = String::new();
                krate_doc::json_str(&url, &mut text);
                let js = format!("history.replaceState(history.state, '', {text})");
                let _ = idle.eval_detached(doc, &js);
            }
            let more = idle.tick(doc);
            merge(&mut tick, more);
        }
        if page.beside {
            for message in state.take_errors() {
                let mut text = String::new();
                krate_doc::json_str(&message, &mut text);
                let js = format!("(globalThis.__krateErrs ||= []).push({text})");
                let _ = self.engine.eval_detached(doc, &js);
            }
            let now = at(&self.session);
            if now != page.engine_at {
                self.engine.moved(now.0.clone(), now.1.clone());
                page.engine_at = now;
            }
            let more = self.engine.tick(doc);
            merge(&mut tick, more);
            if let Some((url, data)) = self.engine.take_traversal() {
                state.follow(doc, &url);
                state.enter(doc, || page.logic.traversed(&url, &data));
                tick.again = Some(Duration::ZERO);
            } else if let Some(url) = self.session.url() {
                // `pushState` of the engine says nothing, to either.
                state.follow(doc, &url);
            }
        }
        tick
    }

    /// Before a paint: animation callbacks and layout observers. Returns
    /// whether a callback ran.
    /// Tells the scripts what CSS animations and transitions did. Whether
    /// there was any.
    pub fn hear_animations(&mut self, doc: &mut Doc) -> bool {
        let events = doc.take_animation_events();
        if events.is_empty() {
            return false;
        }
        if let (Some(page), Some((state, _))) = (&self.page, &self.host)
            && page.opened
        {
            for event in &events {
                let pseudo = ["", "::before", "::after"].iter().position(|p| *p == event.pseudo);
                let numbers = [
                    100.0,
                    event.target.as_u64() as f64,
                    3.0,
                    event.elapsed,
                    pseudo.unwrap_or(0) as f64,
                ];
                let strings = krate_logic_abi::pack(&[], &[event.name.as_bytes()]);
                state.enter(doc, || {
                    page.logic.user_event(event.kind.name(), &numbers, &strings)
                });
            }
        }
        if self.page.as_ref().is_none_or(|p| p.beside) {
            self.engine.css_events(doc, &events);
        }
        // The handlers may have set a timer, and changed what starts others.
        self.wake();
        true
    }

    pub fn wake(&self) {
        self.net.wake();
    }

    pub fn frame(&mut self, doc: &mut Doc) -> bool {
        let compiled = self.compiled_frame(doc);
        let engine = match &mut self.page {
            Some(page) if page.beside => self.engine.frame(doc),
            Some(page) => page.idle.as_mut().is_some_and(|i| i.frame(doc)),
            None => self.engine.frame(doc),
        };
        compiled || engine
    }

    fn compiled_frame(&mut self, doc: &mut Doc) -> bool {
        let (Some(page), Some((state, _))) = (&self.page, &self.host) else {
            return false;
        };
        if !page.opened {
            return false;
        }
        let before = state.ran.get();
        let ran = state.enter(doc, || page.logic.frame());
        if ran {
            // A callback may have set a timer or gone to another page.
            self.net.wake();
        } else {
            state.ran.set(before);
        }
        ran
    }

    pub fn environment_changed(&mut self, doc: &mut Doc, resized: bool) {
        match (&mut self.page, &self.host) {
            (Some(page), Some((state, _))) => {
                if page.opened {
                    state.enter(doc, || page.logic.environment_changed(resized));
                }
                if let Some(idle) = &mut page.idle {
                    idle.environment_changed(doc, resized);
                }
                if page.beside {
                    self.engine.environment_changed(doc, resized);
                }
            }
            _ => self.engine.environment_changed(doc, resized),
        }
    }

    /// Whether compiled scripts may have left something to clear up.
    pub fn wants_still(&self) -> bool {
        let opened = self.page.as_ref().is_some_and(|p| p.opened);
        opened && self.host.as_ref().is_some_and(|(state, _)| state.ran.get())
    }

    /// The page has shown nothing new for a moment.
    pub fn still(&mut self, doc: &mut Doc) {
        if self.wants_still()
            && let (Some(page), Some((state, _))) = (&mut self.page, &self.host)
        {
            state.enter(doc, || page.logic.still());
            state.ran.set(false);
        }
    }

    pub fn drawing(&mut self) {
        self.engine.drawing();
        if let Some(idle) = self.page.as_mut().and_then(|page| page.idle.as_mut()) {
            idle.drawing();
        }
    }

    pub fn collect_garbage(&mut self, doc: &mut Doc) {
        match (&mut self.page, &self.host) {
            (Some(page), Some((state, _))) => {
                state.enter(doc, || page.logic.collect());
                if let Some(idle) = &mut page.idle {
                    idle.collect_garbage(doc);
                }
                if page.beside {
                    self.engine.collect_garbage(doc);
                }
            }
            _ => self.engine.collect_garbage(doc),
        }
    }

    /// The engine that evaluates in a compiled page, started for the first ask.
    fn idle(&mut self, doc: &mut Doc) -> Option<&mut Embed> {
        self.page.as_ref()?;
        self.open(doc);
        let page = self.page.as_mut()?;
        if page.beside {
            return Some(&mut self.engine);
        }
        if page.idle.is_none() {
            let mut engine = Embed::with_session(true, Session::sharing(self.local.clone()));
            engine.set_host(self.net.clone());
            let told = doc.user_hook();
            let started = engine.loaded_only(doc, None, &[]);
            heard_by_both(doc, told);
            if !started {
                return None;
            }
            // Its clock and its entry for the navigation are those of the page,
            // not of this engine, which starts when it is first asked.
            if let Err(e) = engine.eval_detached(doc, &timing(page.times)) {
                eprintln!("krate: the times of the page: {e}");
            }
            // What the user does is for the compiled code and the document to act
            // on. The engine's listeners hear it, as those of a test or a tool
            // do, and are told that its default is prevented, so that the engine
            // does not act on it a second time.
            let hook = doc.script_hook().map(|hook| -> ScriptHook {
                Rc::new(move |event: &DomEvent, doc: &mut BaseDocument, prevented| {
                    if event.is_trusted() {
                        hook(event, doc, true);
                        Hooked::default()
                    } else {
                        hook(event, doc, prevented)
                    }
                })
            });
            doc.set_script_hook(hook);
            page.idle = Some(engine);
        }
        page.idle.as_mut()
    }

    pub fn start(&mut self, doc: &mut Doc, source: &str) -> Result<Evaluation, String> {
        if self.page.is_none() {
            return self.engine.start(doc, source);
        }
        match self.idle(doc) {
            Some(engine) => engine.start(doc, source),
            None => Err("this shell was built without the script engine".into()),
        }
    }

    pub fn value(&mut self, doc: &mut Doc, of: &Evaluation) -> Option<Result<String, String>> {
        match &mut self.page {
            Some(page) if page.beside => self.engine.value(doc, of),
            Some(page) => page.idle.as_mut()?.value(doc, of),
            None => self.engine.value(doc, of),
        }
    }

    /// Evaluates at once, for a page the engine runs.
    pub fn eval(&mut self, doc: &mut Doc, source: &str) -> Result<String, String> {
        self.engine.eval(doc, source)
    }

    pub fn eval_detached(&mut self, doc: &mut Doc, source: &str) -> Result<(), String> {
        if self.page.is_none() {
            return self.engine.eval_detached(doc, source);
        }
        match self.idle(doc) {
            Some(engine) => engine.eval_detached(doc, source),
            None => Err("this shell was built without the script engine".into()),
        }
    }

    /// Back or forward on a compiled page. False when an engine has to.
    pub fn go(&mut self, doc: &mut Doc, by: i32) -> bool {
        match (&self.page, &self.host) {
            (Some(_), Some((state, _))) => {
                state.enter(doc, || state.go(by));
                true
            }
            _ => false,
        }
    }

    /// Goes to a part of the compiled page that is shown.
    pub fn fragment(&mut self, doc: &mut Doc, url: &str) {
        if let (Some(_), Some((state, _))) = (&self.page, &self.host) {
            state.pushed(doc, url);
        }
    }
}

/// A script that gives an engine the times of the compiled page.
fn timing((began, loaded): (f64, f64)) -> String {
    let after = loaded - began;
    format!(
        "{{const p = performance, now = p.now, late = p.timeOrigin - {began};
p.timeOrigin = {began};
p.now = () => now() + late;
const entry = p.getEntriesByType('navigation')[0];
for (const name of ['domInteractive', 'domContentLoadedEventStart', 'domContentLoadedEventEnd',
  'domComplete', 'loadEventStart', 'loadEventEnd', 'duration'])
  Object.defineProperty(entry, name, {{ get: () => {after}, set() {{}}, enumerable: true, configurable: true }});}}"
    )
}

/// The address and state of the current history entry.
fn at(session: &Session) -> (String, String) {
    let url = session.url().unwrap_or_default();
    (url, session.state().unwrap_or_default())
}

fn merge(tick: &mut Tick, more: Tick) {
    tick.navigation = tick.navigation.take().or(more.navigation);
    tick.again = match (tick.again, more.again) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    tick.frame |= more.frame;
}

/// What the logic is told of one event.
/// The key of a keyboard event with its code after a U+0001, and whether it
/// repeats: the payload has the key alone.
fn key_of(data: &DomEventData, key: &str) -> Option<(String, bool)> {
    use DomEventData as D;
    let (D::KeyDown(e) | D::KeyUp(e) | D::KeyPress(e)) = data else {
        return None;
    };
    Some((format!("{key}\u{1}{}", e.code), e.is_auto_repeating))
}

fn data(name: &str, p: &Payload, clicks: u16) -> [f64; 8] {
    let detail = match name {
        // How many presses in a row this is, 0 after a drag.
        "click" | "mousedown" | "mouseup" => f64::from(clicks),
        "dblclick" => 2.0,
        _ => 0.0,
    };
    // The engine says how the content moves.
    let delta = |v: f32| if v == 0.0 { 0.0 } else { -f64::from(v) };
    [
        f64::from(p.x),
        f64::from(p.y),
        f64::from(p.button),
        f64::from(p.buttons),
        f64::from(p.mods),
        detail,
        delta(p.delta_x),
        delta(p.delta_y),
    ]
}

enum Control {
    /// A checkbox or radio button.
    Toggle,
    Text,
}

fn control(doc: &BaseDocument, node: NodeId) -> Option<Control> {
    match &*krate_doc::dom::tag(doc, node) {
        "textarea" => Some(Control::Text),
        "input" => match krate_doc::dom::attribute(doc, node, "type").as_deref() {
            Some("checkbox" | "radio") => Some(Control::Toggle),
            Some("button" | "submit" | "reset" | "file" | "image" | "hidden") => None,
            _ => Some(Control::Text),
        },
        _ => None,
    }
}

/// What the text control with the focus held when it got it: it says `change`
/// when it loses it, or at Enter, with another value.
type Held = Rc<RefCell<Option<(NodeId, String)>>>;

/// Whether `node`, which has the focus, has another value than it had: then
/// `change` is due, once.
fn changed(held: &Held, doc: &BaseDocument, node: NodeId) -> bool {
    let mut held = held.borrow_mut();
    let Some((id, before)) = held.as_mut().filter(|h| h.0 == node) else {
        return false;
    };
    let now = krate_doc::dom::value(doc, *id);
    let new = now.filter(|now| now != before);
    new.map(|now| *before = now).is_some()
}

/// After an engine started on a compiled page: the events of editing stay the
/// compiled code's, and the listeners of the engine hear them too.
fn heard_by_both(doc: &mut Doc, compiled: Option<UserHook>) {
    let engine = doc
        .user_hook()
        .filter(|e| compiled.as_ref().is_none_or(|c| !std::rc::Rc::ptr_eq(c, e)));
    let (Some(compiled), Some(engine)) = (compiled.clone(), engine) else {
        doc.set_user_hook(compiled);
        return;
    };
    doc.set_user_hook(Some(Rc::new(
        move |event: &UserEvent<'_>, doc: &mut BaseDocument| {
            let prevented = compiled(event, doc);
            // The compiled code submits the form.
            if matches!(event.kind, UserKind::Submit) {
                return prevented;
            }
            engine(event, doc) || prevented
        },
    )));
}

/// Tells the logic the events of editing, the clipboard, dragging and the
/// selection, which the document has for scripts alone.
fn told(state: &Rc<State>, logic: &Rc<RemoteLogic>, held: Held) -> UserHook {
    let (state, logic) = (state.clone(), logic.clone());
    Rc::new(move |event: &UserEvent<'_>, doc: &mut BaseDocument| {
        let (numbers, strings) = state.scripted().told(event, false);
        let strings: Vec<&[u8]> = strings.iter().map(Vec::as_slice).collect();
        let strings = krate_logic_abi::pack(&[], &strings);
        let prevented = state.enter_base(doc, || {
            logic.user_event(event.name, &numbers, &strings)
        });
        // At Enter a field says `change` after `keypress` and `beforeinput`.
        let enter = matches!(event.kind, UserKind::Input { input_type, .. } if input_type == "insertLineBreak");
        if enter
            && event.name == "beforeinput"
            && krate_doc::dom::tag(doc, event.target) == "input"
            && changed(&held, doc, event.target)
        {
            let target = host::out(event.target);
            state.enter_base(doc, || logic.event("change", target, false, &[0.0; 8], ""));
            if logic.fault().is_some() {
                state.wake_view();
            }
        }
        prevented
    })
}

/// Registers the logic for the events of a document. Listeners see them all:
/// those of the user, and those an engine dispatches for a test.
fn listen(
    doc: &mut Doc,
    state: &Rc<State>,
    logic: &Rc<RemoteLogic>,
    held: &Held,
) -> Vec<ListenerId> {
    EVENTS
        .iter()
        .map(|name| {
            let (state, logic) = (state.clone(), logic.clone());
            let held = held.clone();
            doc.listeners().add(
                window_node(),
                name,
                true,
                move |event: &mut Event<'_>, doc: &mut BaseDocument| {
                    let (name, target) = (event.name, event.target);
                    // What the edit itself tells goes to the user hook.
                    if target == window_node() || event.token == krate_doc::TOLD {
                        return;
                    }
                    let payload = event.payload();
                    let key = key_of(event.data, &payload.text);
                    let send = |doc: &mut BaseDocument, name: &str, cancelable, data: &[f64]| {
                        let text = match (name, &key) {
                            ("change", _) => "",
                            (_, Some((text, _))) => text,
                            _ => &payload.text,
                        };
                        let outcome = state.enter_base(doc, || {
                            logic.event(name, host::out(target), cancelable, data, text)
                        });
                        if logic.fault().is_some() {
                            state.wake_view();
                        }
                        outcome
                    };
                    let mut data = data(name, &payload, doc.click_count());
                    if matches!(name, "focus" | "blur" | "focusin" | "focusout") {
                        // A focus event has no position; it says its other node here.
                        let other = krate_doc::related_target();
                        data[0] = other.map_or(0.0, |n| host::out(n).0 as f64);
                    }
                    if key.as_ref().is_some_and(|k| k.1) {
                        // Above the four modifiers: the key repeats.
                        data[4] += 16.0;
                    }
                    if name == "blur" && changed(&held, doc, target) {
                        send(doc, "change", false, &data);
                    }
                    // A test that fills a field says `change` itself: not again
                    // when the field is left.
                    if name == "change" {
                        changed(&held, doc, target);
                    }
                    // An engine that clicks a box for a test toggles it before, and
                    // says `input` and `change` only to itself.
                    let toggled = name == "click"
                        && !event.trusted
                        && matches!(control(doc, target), Some(Control::Toggle));
                    // What the logic did itself, such as submitting a form, the
                    // document does not do again.
                    let done = outcome::PREVENTED | outcome::HANDLED;
                    if send(doc, name, event.cancelable, &data) & done != 0 {
                        event.prevent_default();
                    }
                    if toggled && !event.default_prevented() {
                        send(doc, "input", false, &data);
                        send(doc, "change", false, &data);
                    }
                    match name {
                        "focus" if matches!(control(doc, target), Some(Control::Text)) => {
                            let value = krate_doc::dom::value(doc, target).unwrap_or_default();
                            held.replace(Some((target, value)));
                        }
                        // The engine toggles the box itself and only says `input`.
                        "input"
                            if event.trusted
                                && matches!(control(doc, target), Some(Control::Toggle)) =>
                        {
                            send(doc, "change", false, &data);
                        }
                        _ => {}
                    }
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_up_to_the_last_blocking_one_come_first() {
        let count = |body: &str| {
            let options = krate_doc::Options::new("", "a/index.html");
            before_first_picture(&Doc::load(body, &options))
        };
        assert_eq!(count("<p>no script</p>"), 0);
        assert_eq!(count("<script type=module src=a.js></script>"), 0);
        assert_eq!(
            count("<script defer src=a.js></script><script async src=b.js></script>"),
            0
        );
        assert_eq!(
            count(
                "<script async src=a.js></script><script src=b.js></script>\
                 <script async src=c.js></script><script type=module>1</script>"
            ),
            2
        );
        // Data and scripts of other origins are not of the build's order.
        assert_eq!(
            count(
                "<script type=application/json>1</script><script src=https://x.test/a.js></script>\
                 <script>1</script>"
            ),
            1
        );
    }

    #[test]
    fn pages_are_found_as_the_server_finds_files() {
        let manifest = r#"{"version":1,"library":"liba.so","pages":{
            "index.html":"compiled","a/index.html":"compiled","b.html":{"engine":["x"]},
            "t/[id]/index.html":"compiled","c d.html":{"beside":["https://x"]}}}"#;
        let app = Renderer {
            compiled: Some(manifest.to_owned()),
            fallbacks: vec![("/t/[id]".to_owned(), "t/[id]/index.html".to_owned())],
            ..Renderer::default()
        };
        let loaded = App::load(&app).expect("an app");
        let page = |path: &str| loaded.page(&format!("{}{path}", krate_doc::ORIGIN));
        let compiled = |name: &str| Some((name.to_owned(), Runs::Compiled));
        assert_eq!(page("/"), compiled("index.html"));
        assert_eq!(page("/a?x=1#y"), compiled("a/index.html"));
        assert_eq!(page("/a/"), compiled("a/index.html"));
        assert_eq!(page("/t/7"), compiled("t/[id]/index.html"));
        assert_eq!(page("/b"), Some(("b.html".to_owned(), Runs::Engine)));
        let beside = Runs::Beside(vec!["https://x".to_owned()]);
        assert_eq!(page("/c%20d"), Some(("c d.html".to_owned(), beside)));
        assert_eq!(page("/none"), None);
    }
}
