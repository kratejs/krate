//! What runs the scripts of a page: the engine, or the compiled logic of the
//! app, chosen for each document from `app/logic.json`. [`Scripts`] has the
//! names of [`Embed`], which `page.rs` calls.

mod host;

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::time::Duration;

use krate_doc::{
    BaseDocument, Doc, DomEvent, Event, Hooked, ListenerId, NodeId, Payload, ScriptHook,
    window_node,
};
use krate_logic_abi::{ENTRY, Entry, Logic, RemoteLogic, Table, VERSION, outcome, serve_host};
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
];
/// Between animation frames of compiled pages.
const FRAME: Duration = Duration::from_millis(16);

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
    Engine,
}

/// The compiled code of an app. One for all views.
pub struct App {
    library: PathBuf,
    pages: HashMap<String, Runs>,
    fallbacks: RouteMatcher,
    /// Loaded at the first compiled page; `None` when it cannot be.
    entry: OnceCell<Option<Entry>>,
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
            // A page beside an engine runs on it until the renderer can do both.
            let compiled = runs.as_str() == Some("compiled");
            let runs = if compiled {
                Runs::Compiled
            } else {
                Runs::Engine
            };
            (page.clone(), runs)
        });
        let fallbacks = app.fallbacks.iter().map(|f| (f.0.as_str(), f.1.as_str()));
        Some(Rc::new(Self {
            library: app
                .library
                .clone()
                .unwrap_or_else(|| app.app_dir.join("logic").join(name)),
            pages: pages.collect(),
            fallbacks: RouteMatcher::new(fallbacks).unwrap_or_default(),
            entry: OnceCell::new(),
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
    }

    /// The function of the library that makes the logic of a document.
    #[allow(unsafe_code)]
    fn entry(&self) -> Option<Entry> {
        *self.entry.get_or_init(|| {
            let linked = LINKED.lock().unwrap_or_else(|e| e.into_inner());
            let name = self.library.file_name();
            if let Some((_, entry)) = linked.iter().find(|l| name == Some(l.0.as_ref())) {
                return Some(*entry);
            }
            let load = || -> Result<Entry, libloading::Error> {
                // SAFETY: the library of this app, which the build put there; it
                // only defines functions.
                let library = unsafe { libloading::Library::new(&self.library) }?;
                // SAFETY: the name is that of a function of this type.
                let entry = *unsafe { library.get::<Entry>(ENTRY.as_bytes()) }?;
                // Its code and its values live as long as the program.
                std::mem::forget(library);
                Ok(entry)
            };
            load()
                .map_err(|e| {
                    eprintln!(
                        "krate: the compiled pages of {}: {e}; they run on the engine",
                        self.library.display()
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
}

/// A script without `defer`, `async` or `type=module` runs before the first
/// picture in a browser.
fn has_blocking_script(doc: &Doc) -> bool {
    doc.select("script:not([type=module]):not([defer]):not([async]):not([type*=json]):not([type=importmap])")
        .is_some()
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
        }
    }

    pub fn running(&self) -> bool {
        self.page.is_some() || self.engine.running()
    }

    /// Whether an engine runs the scripts of the document.
    pub fn engine_running(&self) -> bool {
        self.engine.running()
    }

    pub fn loaded(&mut self, doc: &mut Doc, navigation: Option<&Navigation>) {
        self.page = None;
        let address = match navigation {
            Some(n) => n.url.clone(),
            None => doc.inner().base_url().to_string(),
        };
        let found = self.app.as_ref().and_then(|a| a.page(&address));
        match found {
            Some((page, Runs::Compiled)) if self.compile(doc, navigation, &page) => {}
            _ => self.engine.loaded(doc, navigation),
        }
    }

    /// False when the library cannot run the page.
    #[allow(unsafe_code)]
    fn compile(&mut self, doc: &mut Doc, navigation: Option<&Navigation>, page: &str) -> bool {
        let Some(app) = self.app.clone() else {
            return false;
        };
        let Some(entry) = app.entry() else {
            return false;
        };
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
        // The logic reads the document as it is made.
        // SAFETY: the table is never freed, and both sides have this version or
        // the answer is null.
        let logic = state.enter(doc, || unsafe { entry(VERSION, *table) });
        if logic.is_null() {
            eprintln!(
                "krate: the compiled pages were built for another version of the renderer; they run on the engine"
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
        let listeners = listen(doc, &state, &logic);
        self.page = Some(Compiled {
            logic,
            page: page.to_owned(),
            opened: false,
            listeners,
            idle: None,
        });
        if has_blocking_script(doc) {
            self.open(doc);
        }
        true
    }

    /// Runs the scripts of the page.
    fn open(&mut self, doc: &mut Doc) {
        let (Some(page), Some((state, _))) = (&mut self.page, &self.host) else {
            return;
        };
        if std::mem::replace(&mut page.opened, true) {
            return;
        }
        if !state.enter(doc, || page.logic.open(&page.page)) {
            eprintln!("krate: the compiled code has no page {}", page.page);
        }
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
        if let Some((state, _)) = &self.host {
            self.session.leave(state.document(), doc.viewport_scroll());
            state.enter(doc, || page.logic.unload());
            state.end();
        }
    }

    pub fn tick(&mut self, doc: &mut Doc) -> Tick {
        if self.page.is_none() {
            return self.engine.tick(doc);
        }
        self.open(doc);
        let (Some(page), Some((state, _))) = (&mut self.page, &self.host) else {
            return Tick::default();
        };
        for answer in state.take_answers() {
            state.enter(doc, || answer.deliver(&*page.logic));
        }
        for (url, data) in state.take_traversals() {
            state.enter(doc, || page.logic.traversed(&url, &data));
        }
        if state.scrolled_to(doc.viewport_scroll()) {
            state.enter(doc, || page.logic.scrolled());
        }
        let next = state.enter(doc, || page.logic.pump());
        let animated = state.enter(doc, || page.logic.frame());
        let mut tick = Tick {
            navigation: state.take_navigation(),
            again: (next >= 0.0).then(|| Duration::from_secs_f64(next / 1000.0)),
            frame: state.take_frame() || animated,
        };
        if animated {
            tick.again = Some(tick.again.map_or(FRAME, |a| a.min(FRAME)));
        }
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
            tick.navigation = tick.navigation.or(more.navigation);
            tick.again = match (tick.again, more.again) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            tick.frame |= more.frame;
        }
        tick
    }

    /// Before a paint. Compiled pages run their animation callbacks from
    /// [`Self::tick`].
    pub fn frame(&mut self, doc: &mut Doc) -> bool {
        match &mut self.page {
            Some(page) => page.idle.as_mut().is_some_and(|i| i.frame(doc)),
            None => self.engine.frame(doc),
        }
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
            }
            _ => self.engine.environment_changed(doc, resized),
        }
    }

    pub fn collect_garbage(&mut self, doc: &mut Doc) {
        match (&mut self.page, &self.host) {
            (Some(page), Some((state, _))) => {
                state.enter(doc, || page.logic.collect());
                if let Some(idle) = &mut page.idle {
                    idle.collect_garbage(doc);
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
        if page.idle.is_none() {
            let mut engine = Embed::with_session(true, Session::sharing(self.local.clone()));
            engine.set_host(self.net.clone());
            if !engine.loaded_only(doc, None, &[]) {
                return None;
            }
            // What the user does is for the compiled code and the document alone:
            // the engine hears only what its own evaluations dispatch.
            let hook = doc.script_hook().map(|hook| -> ScriptHook {
                Rc::new(move |event: &DomEvent, doc: &mut BaseDocument, prevented| {
                    if event.is_trusted() {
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

/// What the logic is told of one event.
fn data(name: &str, p: &Payload) -> [f64; 8] {
    let detail = match name {
        "click" | "mousedown" | "mouseup" => 1.0,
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

/// Registers the logic for the events of a document. Listeners see them all:
/// those of the user, and those an engine dispatches for a test.
fn listen(doc: &mut Doc, state: &Rc<State>, logic: &Rc<RemoteLogic>) -> Vec<ListenerId> {
    // What a text control held when it got the focus: it says `change` when it
    // loses it, or at Enter, with another value.
    let held: Rc<RefCell<Option<(NodeId, String)>>> = Rc::default();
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
                    if target == window_node() {
                        return;
                    }
                    let payload = event.payload();
                    let send = |doc: &mut BaseDocument, name: &str, cancelable, data: &[f64]| {
                        let text = if name == "change" { "" } else { &payload.text };
                        state.enter_base(doc, || {
                            logic.event(name, host::out(target), cancelable, data, text)
                        })
                    };
                    // The value changed since the focus came: `change` is due.
                    let changed = |doc: &BaseDocument| {
                        let mut held = held.borrow_mut();
                        let (node, before) = held.as_mut().filter(|h| h.0 == target)?;
                        let now = krate_doc::dom::value(doc, *node)?;
                        (now != *before).then(|| *before = now)
                    };
                    let data = data(name, &payload);
                    if name == "blur" && changed(doc).is_some() {
                        send(doc, "change", false, &data);
                    }
                    // An engine that clicks a box for a test toggles it before, and
                    // says `input` and `change` only to itself.
                    let toggled = name == "click"
                        && !event.trusted
                        && matches!(control(doc, target), Some(Control::Toggle));
                    if send(doc, name, event.cancelable, &data) & outcome::PREVENTED != 0 {
                        event.prevent_default();
                    } else if name == "keydown"
                        && payload.text == "Enter"
                        && krate_doc::dom::tag(doc, target) == "input"
                        && changed(doc).is_some()
                    {
                        send(doc, "change", false, &data);
                    }
                    if name == "keydown"
                        && payload.text == "Enter"
                        && !event.default_prevented()
                        && matches!(control(doc, target), Some(Control::Text))
                        && krate_doc::dom::tag(doc, target) == "input"
                    {
                        send(doc, "implicitsubmit", false, &data);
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
        assert_eq!(page("/c%20d"), Some(("c d.html".to_owned(), Runs::Engine)));
        assert_eq!(page("/none"), None);
    }
}
