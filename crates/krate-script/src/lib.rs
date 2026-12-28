//! Page logic for the native renderer: a JavaScript engine (QuickJS) with a
//! DOM and web platform layer over a `krate-doc` document, so that the
//! hydration scripts and the runtime Krate emits run as they are.
//!
//! One `Script` belongs to one document and runs on the thread that owns
//! it. The embedder drives it: `run` starts the document's scripts, `pump`
//! runs the tasks that are due, `frame` runs animation callbacks. Input
//! reaches scripts through the document's own event dispatcher, which calls
//! into the engine before each default action.

#[cfg(target_os = "macos")]
mod allocation;
mod sampler;
mod embed;
mod host;
mod session;
mod loader;
mod editing;
mod natives;
pub mod page;
mod parse;

pub use embed::{console_json, Embed, Tick};
pub use host::{ConsoleEntry, DirHost, FetchRequest, FetchSink, Host, Level, LocalStore, Session};
pub use session::Go;
pub use page::Page;

use blitz_dom::BaseDocument;
use blitz_traits::events::{DomEvent, DomEventData};
use host::{FetchEvent, FetchQueue};
use krate_doc::{Dispatcher, Doc, Hooked, ScriptHook};
use rquickjs::function::Args;
use rquickjs::{Context, Ctx, Function, Object, Persistent, Runtime, Value};
use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct Options {
    pub user_agent: String,
    /// `Some(epoch in ms)`: the page's clock only moves when the embedder
    /// calls `Script::advance`, and `Date` starts at this time. For tests.
    pub virtual_time: Option<f64>,
    /// What `performance.now()` reads when a virtual clock starts.
    pub virtual_now: f64,
    /// Evaluated after the platform layer and before the page's scripts.
    pub init_script: Option<String>,
    /// The deferred and module scripts of a document are a task of `pump` and
    /// not of `run`, so that the embedder can draw the document before them.
    pub late_scripts: bool,
    /// The number of a document that is in the session history already: the
    /// engine runs beside compiled code, which entered it.
    pub join: Option<u64>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            user_agent: format!(
                "Mozilla/5.0 ({}) KrateNative/{} QuickJS",
                krate_doc::user_agent_platform(),
                env!("CARGO_PKG_VERSION")
            ),
            virtual_time: None,
            virtual_now: 0.0,
            init_script: None,
            late_scripts: false,
            join: None,
        }
    }
}

/// A navigation the page asked for: another document replaces this one.
#[derive(Clone, Debug, PartialEq)]
pub struct Navigation {
    pub url: String,
    /// The new document takes the place of the current history entry.
    pub replace: bool,
    /// A traversal to this entry of the session history.
    pub history_index: Option<usize>,
}

/// What the page has scheduled, for an embedder that wants to know when it
/// is idle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pending {
    /// Tasks that are ready.
    pub tasks: u32,
    /// Milliseconds until the next timer; negative when none is set.
    pub next_timer_ms: f64,
    pub frame_callbacks: u32,
    pub requests: u32,
    /// Scripts and modules of the document that have not finished loading.
    pub loading: u32,
    /// Layout observers that are connected.
    pub observers: u32,
}

/// Memory the engine reports.
#[derive(Clone, Copy, Debug, Default)]
pub struct HeapStats {
    pub malloc_bytes: i64,
    pub memory_used_bytes: i64,
    pub objects: i64,
    /// Node wrappers alive.
    pub wrappers: u32,
    /// Detached nodes the page still holds.
    pub detached_roots: u32,
}

struct Entries {
    ev: Persistent<Function<'static>>,
    user: Persistent<Function<'static>>,
    css: Persistent<Function<'static>>,
    pump: Persistent<Function<'static>>,
    frame: Persistent<Function<'static>>,
    pending: Persistent<Function<'static>>,
    fetch: Persistent<Function<'static>>,
    traverse: Persistent<Function<'static>>,
    env: Persistent<Function<'static>>,
    scrolled: Persistent<Function<'static>>,
    boot: Persistent<Function<'static>>,
    unload: Persistent<Function<'static>>,
    unhandled: Persistent<Function<'static>>,
    eval_start: Persistent<Function<'static>>,
    stats: Persistent<Function<'static>>,
}

pub(crate) struct Traverse {
    pub url: String,
    pub state: String,
    pub scroll: (f64, f64),
    pub restore: bool,
    /// Only the address and state changed: no event.
    pub silent: bool,
}

/// The state natives and entries share. Natives reach the document through
/// `doc`, a pointer that is only set while the engine runs on behalf of a
/// caller that holds the document exclusively.
pub(crate) struct Shared {
    doc: Cell<*mut BaseDocument>,
    depth: Cell<u32>,
    draining: Cell<bool>,
    raw_ctx: Cell<Option<NonNull<rquickjs::qjs::JSContext>>>,
    context: RefCell<Option<Context>>,
    entries: RefCell<Option<Entries>>,
    pub dispatcher: RefCell<Dispatcher>,
    pub net: Arc<krate_doc::DirProvider>,
    pub host: Rc<dyn Host>,
    pub session: Rc<Session>,
    pub options: Options,
    /// This document's number in the session history.
    pub doc_seq: u64,
    started: Instant,
    epoch_ms: f64,
    virtual_now: Cell<f64>,
    /// Viewport in CSS pixels, scale, dark scheme.
    pub viewport: Cell<(u32, u32)>,
    pub scale: Cell<f32>,
    pub dark: Cell<bool>,
    /// Animation clock of the document, in seconds.
    pub doc_time: Cell<f64>,
    /// Nodes that have a live wrapper.
    pub live: RefCell<krate_doc::ids::NodeSet>,
    /// Detached fragments and parsed documents that scripts made; template
    /// contents are not here, they die with their template.
    pub fragments: RefCell<krate_doc::ids::NodeSet>,
    /// Detached roots to look at when the engine is idle: dropped when no
    /// wrapper is left in their tree.
    pub candidates: RefCell<Vec<blitz_dom::NodeId>>,
    pub console: RefCell<Vec<ConsoleEntry>>,
    pub navigation: RefCell<Option<Navigation>>,
    pub traverse: RefCell<Option<Traverse>>,
    /// The entry the page's own `history.go` moved to, until the embedder
    /// takes it.
    pub traversed: RefCell<Option<(String, String)>>,
    pub scroll_manual: Cell<bool>,
    pub frame_wanted: Cell<bool>,
    pub fetch_queue: FetchQueue,
    pub fetch_aborted: RefCell<HashSet<u64>>,
    pub import_map: Rc<RefCell<loader::ImportMap>>,
    rejections: RefCell<Vec<(Persistent<Value<'static>>, Persistent<Value<'static>>)>>,
    rng: Cell<u64>,
    waker: Arc<AtomicBool>,
    last_scroll: Cell<(f64, f64)>,
    pub transfers: editing::Transfers,
    pub jobs_wait: Cell<bool>,
}

impl Shared {
    /// The document. Only valid while the engine runs.
    #[allow(clippy::mut_from_ref, unsafe_code)]
    pub(crate) fn doc(&self) -> &mut BaseDocument {
        let ptr = self.doc.get();
        assert!(
            !ptr.is_null(),
            "script native called outside a document scope"
        );
        // SAFETY: `enter` set the pointer from an exclusive borrow that
        // outlives the call, and natives run one at a time on this thread.
        unsafe { &mut *ptr }
    }

    pub(crate) fn has_doc(&self) -> bool {
        !self.doc.get().is_null()
    }

    /// A script changes something that shows and that neither style, layout
    /// nor a scroll offset tells of, such as the text of a field.
    pub(crate) fn redraw(&self) {
        self.doc().shell_provider.request_redraw();
    }

    /// Restyles and lays out what changed, as a script's layout read does.
    pub(crate) fn flush(&self) {
        let doc = self.doc();
        let work = doc.needs_resolve_at(self.doc_time.get());
        krate_doc::profile::count(|c| {
            c.flushes += 1;
            c.resolves += work as u64;
        });
        doc.resolve_for_script(self.doc_time.get());
    }

    pub(crate) fn now(&self) -> f64 {
        match self.options.virtual_time {
            Some(_) => self.virtual_now.get(),
            None => self.started.elapsed().as_secs_f64() * 1000.0,
        }
    }

    pub(crate) fn epoch(&self) -> f64 {
        self.epoch_ms
    }

    pub(crate) fn wake(&self) {
        if !self.waker.swap(true, Ordering::Relaxed) {
            self.host.wake();
        }
    }

    pub(crate) fn random(&self, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        // A page with a virtual clock is the same in every run.
        if self.options.virtual_time.is_none() && getrandom::fill(&mut out).is_ok() {
            return out;
        }
        let mut x = self.rng.get();
        for b in &mut out {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = (x >> 24) as u8;
        }
        self.rng.set(x);
        out
    }

    pub(crate) fn log(&self, level: Level, message: String, stack: String) {
        let (file, line) = first_frame(&stack);
        let entry = ConsoleEntry {
            level,
            message,
            stack,
            file,
            line,
        };
        self.host.console(&entry);
        self.console.borrow_mut().push(entry);
    }

    /// Runs `f` with the engine entered and `doc` as the document natives
    /// see. Nested calls (a native that dispatches an event) reuse the
    /// context; the outermost drains the job queue afterwards.
    fn enter<R>(
        self: &Rc<Self>,
        doc: &mut BaseDocument,
        f: impl FnOnce(&Ctx<'_>) -> R,
    ) -> Option<R> {
        let previous = self.doc.replace(doc as *mut BaseDocument);
        let depth = self.depth.get();
        self.depth.set(depth + 1);
        let in_edit = self.dispatcher.borrow().is_editing();
        let result = if depth == 0 {
            let context = self.context.borrow().clone();
            context.map(|context| {
                context.with(|ctx| {
                    let r = f(&ctx);
                    // What observes an edit runs after its `input` event.
                    if !self.jobs_wait.replace(false) {
                        self.checkpoint(&ctx);
                    }
                    r
                })
            })
        } else {
            self.raw_ctx.get().map(|raw| {
                // SAFETY: the context is alive (depth > 0 means a caller up
                // the stack holds it) and this is its thread.
                #[allow(unsafe_code)]
                let ctx = unsafe { Ctx::from_raw(raw) };
                f(&ctx)
            })
        };
        self.depth.set(depth);
        self.doc.set(previous);
        if depth == 0 {
            // An edit that goes on tells of the selection itself.
            if krate_doc::editing::watched(doc) && !in_edit {
                let dispatcher = self.dispatcher.borrow().clone();
                krate_doc::editing::note_selection(doc, &dispatcher, true);
            }
            self.collect(doc);
        }
        result
    }

    /// Runs the promise jobs that are ready, then reports rejections nobody
    /// handled.
    pub(crate) fn checkpoint(&self, ctx: &Ctx<'_>) {
        if self.draining.replace(true) {
            return;
        }
        loop {
            loop {
                match ctx.drain_jobs() {
                    Ok(()) => break,
                    Err(e) => {
                        let message = match e.into_value(ctx) {
                            Ok(v) => describe(ctx, &v),
                            Err(_) => ("job failed".to_string(), String::new()),
                        };
                        self.log(Level::Error, format!("Uncaught {}", message.0), message.1);
                    }
                }
            }
            let rejected = std::mem::take(&mut *self.rejections.borrow_mut());
            if rejected.is_empty() {
                break;
            }
            let unhandled = self.entries.borrow().as_ref().map(|e| e.unhandled.clone());
            for (_promise, reason) in rejected {
                let (Some(f), Ok(reason)) = (unhandled.clone(), reason.restore(ctx)) else {
                    continue;
                };
                if let Ok(f) = f.restore(ctx) {
                    let _ = f.call::<_, ()>((reason,));
                }
            }
        }
        self.draining.set(false);
    }

    /// Drops detached trees that no wrapper refers to any more.
    fn collect(&self, doc: &mut BaseDocument) {
        let candidates = std::mem::take(&mut *self.candidates.borrow_mut());
        if candidates.is_empty() {
            return;
        }
        let mut seen = HashSet::new();
        for id in candidates {
            if !seen.insert(id) {
                continue;
            }
            natives::drop_if_unreachable(self, doc, id);
        }
    }

    fn entry<'js>(
        &self,
        ctx: &Ctx<'js>,
        pick: impl FnOnce(&Entries) -> &Persistent<Function<'static>>,
    ) -> Option<Function<'js>> {
        let entries = self.entries.borrow();
        let f = pick(entries.as_ref()?).clone();
        f.restore(ctx).ok()
    }
}

/// `file:line` of the first frame of an engine stack trace.
fn first_frame(stack: &str) -> (String, u32) {
    for line in stack.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("at ") else {
            continue;
        };
        let location = match (rest.rfind('('), rest.rfind(')')) {
            (Some(a), Some(b)) if a < b => &rest[a + 1..b],
            _ => rest,
        };
        if location.starts_with("native") || location.starts_with("krate:") {
            continue;
        }
        let mut parts = location.rsplitn(3, ':');
        let (col, line_no, file) = (parts.next(), parts.next(), parts.next());
        if let (Some(_), Some(l), Some(f)) = (col, line_no, file) {
            if let Ok(l) = l.parse() {
                return (f.to_string(), l);
            }
        }
        let mut parts = location.rsplitn(2, ':');
        if let (Some(l), Some(f)) = (parts.next(), parts.next()) {
            if let Ok(l) = l.parse() {
                return (f.to_string(), l);
            }
        }
    }
    (String::new(), 0)
}

/// An exception value as message and stack.
pub(crate) fn describe<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> (String, String) {
    if let Some(obj) = value.as_object() {
        let name: Option<String> = obj.get("name").ok();
        let message: Option<String> = obj.get("message").ok();
        let stack: Option<String> = obj.get("stack").ok();
        if let Some(message) = message {
            let name = name.unwrap_or_else(|| "Error".to_string());
            return (format!("{name}: {message}"), stack.unwrap_or_default());
        }
    }
    let text = ctx
        .globals()
        .get::<_, Function>("String")
        .and_then(|f| f.call::<_, String>((value.clone(),)))
        .unwrap_or_else(|_| "exception".to_string());
    (text, String::new())
}

/// Takes the pending exception of a failed call.
pub(crate) fn caught(ctx: &Ctx<'_>, error: rquickjs::Error) -> (String, String) {
    if error.is_exception() {
        let value = ctx.catch();
        describe(ctx, &value)
    } else {
        (error.to_string(), String::new())
    }
}

/// A script that was started with [`Script::eval_start`]. It must be dropped
/// before the [`Script`].
pub struct Evaluation(Persistent<Object<'static>>);

/// The script engine of one document.
pub struct Script {
    sh: Rc<Shared>,
    runtime: Option<Runtime>,
    loading_threshold: bool,
    drawing_threshold: Option<(usize, usize)>,
    ran: bool,
}

#[cfg(any(test, prelude_from_source))]
include!("prelude.rs");

/// The platform layer as the build script compiled it.
#[cfg(any(test, not(prelude_from_source)))]
static PRELUDE_BYTECODE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/prelude.bin"));

#[cfg(any(test, not(prelude_from_source)))]
static ANIMATIONS_BYTECODE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/animations.bin"));

/// The function a script of the platform layer gives, from its bytecode.
/// `None` when this engine is not the one it was made for.
#[cfg(any(test, not(prelude_from_source)))]
fn compiled_function<'js>(ctx: &Ctx<'js>, bytecode: &[u8]) -> Option<Function<'js>> {
    use rquickjs::qjs;
    let raw = ctx.as_raw().as_ptr();
    // SAFETY: the bytecode is the output of the build script and never changed,
    // the version is a constant string, and the value of the script is ours.
    #[allow(unsafe_code)]
    let value = unsafe {
        let version = std::ffi::CStr::from_ptr(qjs::JS_GetVersion());
        if version.to_bytes() != env!("KRATE_PRELUDE_ENGINE").as_bytes() {
            return None;
        }
        let flags = qjs::JS_READ_OBJ_BYTECODE as _;
        let len = bytecode.len() as _;
        let script = qjs::JS_ReadObject(raw, bytecode.as_ptr(), len, flags);
        if qjs::JS_IsException(script) {
            // The format is another one.
            drop(ctx.catch());
            return None;
        }
        Value::from_raw(ctx.clone(), qjs::JS_EvalFunction(raw, script))
    };
    let function = value.into_function();
    if function.is_none() {
        drop(ctx.catch());
    }
    function
}

/// The animations of scripts, when a page first asks for them.
pub(crate) fn animations_module<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<Function<'js>> {
    #[cfg(not(prelude_from_source))]
    let found = compiled_function(ctx, ANIMATIONS_BYTECODE)
        .ok_or_else(|| rquickjs::Error::new_loading("the platform layer"));
    #[cfg(prelude_from_source)]
    let found = parsed_function(ctx, animations_source(), ANIMATIONS_NAME);
    found
}

/// The same from the source, for a target that cannot read what this machine
/// compiled.
#[cfg(any(test, prelude_from_source))]
fn parsed_function<'js>(
    ctx: &Ctx<'js>,
    source: String,
    name: &str,
) -> rquickjs::Result<Function<'js>> {
    let mut options = rquickjs::context::EvalOptions::default();
    options.strict = false;
    options.filename = Some(name.to_string());
    ctx.eval_with_options(source, options)
}

/// How large the heap is when the engine collects garbage first. The platform
/// layer takes 1.3 MB of it. Later collections come at 1.5 times what is left.
const FIRST_COLLECTION: usize = 3 << 20;

/// The same while a page loads: what it makes then it mostly keeps, so that a
/// collection looks at all of it and frees little. The first idle collection
/// goes back to the smaller one.
const LOADING_COLLECTION: usize = 24 << 20;

impl Script {
    /// Who the page asks for what it cannot do itself.
    pub fn host(&self) -> Rc<dyn Host> {
        self.sh.host.clone()
    }

    /// Creates the engine for `doc` and installs the platform layer. The
    /// document's own scripts start with `run`.
    ///
    /// `traverse` names the session history entry this document was loaded
    /// for (back and forward); otherwise a new entry is made, or the
    /// current one replaced.
    pub fn attach(
        doc: &mut Doc,
        host: Rc<dyn Host>,
        session: Rc<Session>,
        options: Options,
        replace: bool,
        traverse: Option<usize>,
    ) -> Result<Script, String> {
        #[cfg(target_os = "macos")]
        let runtime = Runtime::new_with_alloc(allocation::PageHeap);
        #[cfg(not(target_os = "macos"))]
        let runtime = Runtime::new();
        let runtime = runtime.map_err(|e| e.to_string())?;
        // Nothing of the platform layer is garbage: no collection while it starts.
        runtime.set_gc_threshold(usize::MAX);
        runtime.set_max_stack_size(4 * 1024 * 1024);
        let context = Context::full(&runtime).map_err(|e| e.to_string())?;
        let url = doc.inner().base_url().to_string();
        let (doc_seq, restore) = match options.join {
            Some(doc) => (doc, None),
            None => session.enter(&url, replace, traverse),
        };
        // A traversal shows the URL of its entry (it may carry a fragment).
        let waker = Arc::new(AtomicBool::new(false));
        let import_map = Rc::new(RefCell::new(loader::ImportMap::default()));
        let sh = Rc::new(Shared {
            doc: Cell::new(std::ptr::null_mut()),
            depth: Cell::new(0),
            draining: Cell::new(false),
            raw_ctx: Cell::new(None),
            context: RefCell::new(None),
            entries: RefCell::new(None),
            dispatcher: RefCell::new(Dispatcher::default()),
            net: doc.net(),
            host,
            session,
            epoch_ms: options
                .virtual_time
                .map(|t| t - options.virtual_now)
                .unwrap_or_else(|| {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs_f64() * 1000.0)
                        .unwrap_or(0.0)
                }),
            virtual_now: Cell::new(options.virtual_now),
            options,
            doc_seq,
            started: Instant::now(),
            viewport: Cell::new(doc.viewport()),
            scale: Cell::new(doc.scale()),
            dark: Cell::new(doc.scheme() == krate_doc::Scheme::Dark),
            doc_time: Cell::new(doc.time()),
            live: RefCell::default(),
            fragments: RefCell::default(),
            candidates: RefCell::default(),
            console: RefCell::default(),
            navigation: RefCell::new(None),
            traverse: RefCell::new(None),
            traversed: RefCell::new(None),
            scroll_manual: Cell::new(false),
            frame_wanted: Cell::new(false),
            fetch_queue: Arc::new(Mutex::new(VecDeque::new())),
            fetch_aborted: RefCell::default(),
            import_map: import_map.clone(),
            rejections: RefCell::default(),
            rng: Cell::new(0x9e37_79b9_7f4a_7c15),
            waker,
            last_scroll: Cell::new((0.0, 0.0)),
            transfers: editing::Transfers::default(),
            jobs_wait: Cell::new(false),
        });
        runtime.set_loader(
            loader::Resolver {
                map: import_map,
                base: url.clone(),
            },
            loader::Loader { net: doc.net() },
        );
        {
            let weak = Rc::downgrade(&sh);
            runtime.set_host_promise_rejection_tracker(Some(Box::new(
                move |ctx, promise, reason, handled| {
                    let Some(sh) = weak.upgrade() else {
                        return;
                    };
                    let mut list = sh.rejections.borrow_mut();
                    if handled {
                        list.retain(|(p, _)| {
                            p.clone()
                                .restore(&ctx)
                                .map(|p| p != promise)
                                .unwrap_or(true)
                        });
                    } else {
                        list.push((
                            Persistent::save(&ctx, promise),
                            Persistent::save(&ctx, reason),
                        ));
                    }
                },
            )));
        }
        *sh.context.borrow_mut() = Some(context.clone());

        // The hook the document calls for every DOM event.
        let hook: ScriptHook = {
            let sh = sh.clone();
            Rc::new(
                move |event: &DomEvent, doc: &mut BaseDocument, prevented: bool| {
                    natives::on_event(&sh, event, doc, prevented)
                },
            )
        };
        doc.set_script_hook(Some(hook));
        let user: krate_doc::UserHook = {
            let sh = sh.clone();
            Rc::new(move |event, doc| editing::on_user(&sh, event, doc))
        };
        doc.set_user_hook(Some(user));
        *sh.dispatcher.borrow_mut() = doc.dispatcher();

        let mut script = Script {
            sh: sh.clone(),
            runtime: Some(runtime),
            loading_threshold: true,
            drawing_threshold: None,
            ran: false,
        };
        let init = sh.options.init_script.clone();
        let result = script.with(doc, |ctx| -> Result<(), String> {
            sh.raw_ctx.set(Some(ctx.as_raw()));
            sampler::tell(ctx.as_raw().as_ptr().cast());
            let fail = |e: rquickjs::Error| {
                let (message, stack) = caught(ctx, e);
                format!("{message}\n{stack}")
            };
            let natives = natives::install(ctx, &sh).map_err(fail)?;
            #[cfg(not(prelude_from_source))]
            let prelude = compiled_function(ctx, PRELUDE_BYTECODE)
                .ok_or("the platform layer is for another engine")?;
            #[cfg(prelude_from_source)]
            let prelude = parsed_function(ctx, prelude_source(), PRELUDE_NAME).map_err(fail)?;
            let api: Object = prelude.call((natives,)).map_err(fail)?;
            let get = |name: &str| -> Result<Persistent<Function<'static>>, String> {
                let f: Function = api.get(name).map_err(fail)?;
                Ok(Persistent::save(ctx, f))
            };
            *sh.entries.borrow_mut() = Some(Entries {
                ev: get("ev")?,
                user: get("user")?,
                css: get("css")?,
                pump: get("pump")?,
                frame: get("frame")?,
                pending: get("pending")?,
                fetch: get("fetch")?,
                traverse: get("traverse")?,
                env: get("env")?,
                scrolled: get("scrolled")?,
                boot: get("boot")?,
                unload: get("unload")?,
                unhandled: get("unhandled")?,
                eval_start: get("evalStart")?,
                stats: get("stats")?,
            });
            if let Some(init) = init {
                let mut options = rquickjs::context::EvalOptions::default();
                options.strict = false;
                options.filename = Some("krate:init".to_string());
                ctx.eval_with_options::<(), _>(init, options)
                    .map_err(fail)?;
            }
            Ok(())
        });
        match result {
            Some(Ok(())) => {}
            Some(Err(e)) => return Err(e),
            None => return Err("no script context".to_string()),
        }
        if let Some(runtime) = &script.runtime {
            runtime.set_gc_threshold(LOADING_COLLECTION);
        }
        if let Some((x, y)) = restore {
            if !script.sh.scroll_manual.get() {
                doc.resolve();
                doc.scroll_viewport_to(x, y);
            }
        }
        script.sh.last_scroll.set(doc.viewport_scroll());
        Ok(script)
    }

    fn sync(&self, doc: &Doc) {
        self.sh.viewport.set(doc.viewport());
        self.sh.scale.set(doc.scale());
        self.sh.dark.set(doc.scheme() == krate_doc::Scheme::Dark);
        self.sh.doc_time.set(doc.time());
    }

    fn with<R>(&mut self, doc: &mut Doc, f: impl FnOnce(&Ctx<'_>) -> R) -> Option<R> {
        self.sync(doc);
        *self.sh.dispatcher.borrow_mut() = doc.dispatcher();
        let sh = self.sh.clone();
        sh.enter(doc.inner_mut(), f)
    }

    fn call0(&mut self, doc: &mut Doc, pick: fn(&Entries) -> &Persistent<Function<'static>>) {
        let sh = self.sh.clone();
        self.with(doc, |ctx| {
            if let Some(f) = sh.entry(ctx, pick) {
                if let Err(e) = f.call::<_, Value>(()) {
                    let (message, stack) = caught(ctx, e);
                    sh.log(Level::Error, format!("Uncaught {message}"), stack);
                }
            }
        });
    }

    /// Runs the document's scripts in the order the HTML standard gives
    /// them. Deferred, module and async scripts and the `load` event
    /// follow from `pump`.
    pub fn run(&mut self, doc: &mut Doc) {
        if self.ran {
            return;
        }
        self.ran = true;
        self.call0(doc, |e| &e.boot);
    }

    /// Moves a virtual clock forward. No effect with a real clock.
    pub fn advance(&mut self, ms: f64) {
        self.sh
            .virtual_now
            .set(self.sh.virtual_now.get() + ms.max(0.0));
    }

    /// The page's clock in milliseconds since it was loaded.
    pub fn now(&self) -> f64 {
        self.sh.now()
    }

    /// Runs every task that is ready: answers to requests, queued tasks,
    /// timers that are due. The job queue is drained after each. Returns
    /// what is left.
    pub fn pump(&mut self, doc: &mut Doc) -> Pending {
        self.sh.waker.store(false, Ordering::Relaxed);
        // A task may schedule another; a bound keeps a page that never
        // rests from holding the window.
        for _ in 0..10_000 {
            if self.sh.navigation.borrow().is_some() {
                break;
            }
            // Answers first: they are tasks queued before any timer set
            // from now on.
            let event = self
                .sh
                .fetch_queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pop_front();
            if let Some((id, event)) = event {
                self.deliver(doc, id, event);
                natives::focus_fixup(&self.sh, doc.inner_mut());
                continue;
            }
            let traverse = self.sh.traverse.borrow_mut().take();
            if let Some(t) = traverse {
                let sh = self.sh.clone();
                // An embedder that moved the history has scrolled already.
                let restore = !sh.scroll_manual.get() && t.restore;
                let restore = if t.silent { 2 } else { restore as i32 };
                self.with(doc, |ctx| {
                    if let Some(f) = sh.entry(ctx, |e| &e.traverse) {
                        let _ = f.call::<_, Value>((
                            t.url,
                            t.state,
                            t.scroll.0,
                            t.scroll.1,
                            restore,
                        ));
                    }
                });
                continue;
            }
            let sh = self.sh.clone();
            let delay = self
                .with(doc, |ctx| {
                    sh.entry(ctx, |e| &e.pump)
                        .and_then(|f| f.call::<_, f64>(()).ok())
                })
                .flatten()
                .unwrap_or(-1.0);
            self.scroll_check(doc);
            // Each task ends in a chance to render, where a browser takes
            // the focus from an element that can no longer hold it.
            natives::focus_fixup(&self.sh, doc.inner_mut());
            let more = !self
                .sh
                .fetch_queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
                || self.sh.traverse.borrow().is_some();
            if delay != 0.0 && !more {
                break;
            }
        }
        self.sync(doc);
        natives::focus_fixup(&self.sh, doc.inner_mut());
        self.pending(doc)
    }

    /// Dispatches `scroll` when the viewport moved since the last look.
    fn scroll_check(&mut self, doc: &mut Doc) {
        let now = doc.viewport_scroll();
        if now != self.sh.last_scroll.get() {
            self.sh.last_scroll.set(now);
            self.call0(doc, |e| &e.scrolled);
        }
    }

    fn deliver(&mut self, doc: &mut Doc, id: u64, event: FetchEvent) {
        if self.sh.fetch_aborted.borrow().contains(&id) {
            if matches!(event, FetchEvent::End | FetchEvent::Error(_)) {
                self.sh.fetch_aborted.borrow_mut().remove(&id);
            }
            return;
        }
        let sh = self.sh.clone();
        let mut held = None;
        self.with(doc, |ctx| {
            let Some(f) = sh.entry(ctx, |e| &e.fetch) else {
                return;
            };
            let mut args = Args::new(ctx.clone(), 5);
            let pushed = (|| -> rquickjs::Result<()> {
                args.push_arg(id as f64)?;
                match event {
                    FetchEvent::Head(status, text, headers) => {
                        args.push_arg(0)?;
                        args.push_arg(status as i32)?;
                        args.push_arg(text)?;
                        let flat: Vec<String> =
                            headers.into_iter().flat_map(|(k, v)| [k, v]).collect();
                        args.push_arg(flat)?;
                    }
                    FetchEvent::Chunk(bytes, producer) => {
                        held = producer;
                        args.push_arg(1)?;
                        args.push_arg(rquickjs::TypedArray::<u8>::new(ctx.clone(), bytes)?)?;
                    }
                    FetchEvent::End => args.push_arg(2)?,
                    FetchEvent::Error(message) => {
                        args.push_arg(3)?;
                        args.push_arg(message)?;
                    }
                }
                Ok(())
            })();
            if pushed.is_ok() {
                if let Err(e) = f.call_arg::<Value>(args) {
                    let (message, stack) = caught(ctx, e);
                    sh.log(Level::Error, format!("Uncaught {message}"), stack);
                }
            }
        });
        // The page has the chunk: whoever makes the next one may go on.
        drop(held);
    }

    /// Tells the listeners what CSS animations and transitions did.
    pub fn css_events(&mut self, doc: &mut Doc, events: &[krate_doc::AnimationEventRecord]) {
        for event in events {
            if doc.inner().get_node(event.target).is_none() {
                continue;
            }
            let sh = self.sh.clone();
            self.with(doc, |ctx| {
                let f = sh.entry(ctx, |e| &e.css)?;
                let id = natives::num(event.target);
                let kind = event.kind.name();
                f.call::<_, ()>((id, kind, event.name.as_str(), event.elapsed, event.pseudo))
                    .ok()
            });
            natives::focus_fixup(&self.sh, doc.inner_mut());
        }
    }

    /// One animation frame: `requestAnimationFrame` callbacks, then the
    /// resize and intersection observers. Returns whether a callback ran.
    pub fn frame(&mut self, doc: &mut Doc) -> bool {
        self.sh.frame_wanted.set(false);
        let sh = self.sh.clone();
        let ran = self
            .with(doc, |ctx| {
                sh.entry(ctx, |e| &e.frame)
                    .and_then(|f| f.call::<_, bool>(()).ok())
            })
            .flatten()
            .unwrap_or(false);
        self.scroll_check(doc);
        natives::focus_fixup(&self.sh, doc.inner_mut());
        ran
    }

    /// Whether the page asked for a frame since the last one.
    pub fn frame_wanted(&self) -> bool {
        self.sh.frame_wanted.get()
    }

    pub fn pending(&mut self, doc: &mut Doc) -> Pending {
        let sh = self.sh.clone();
        let v = self
            .with(doc, |ctx| {
                sh.entry(ctx, |e| &e.pending)
                    .and_then(|f| f.call::<_, Vec<f64>>(()).ok())
            })
            .flatten()
            .unwrap_or_default();
        let at = |i: usize| v.get(i).copied().unwrap_or(0.0);
        let queued = self
            .sh
            .fetch_queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len() as u32;
        Pending {
            tasks: at(0) as u32 + queued + self.sh.traverse.borrow().is_some() as u32,
            next_timer_ms: if v.is_empty() { -1.0 } else { at(1) },
            frame_callbacks: at(2) as u32,
            requests: at(3) as u32,
            observers: at(4) as u32,
            loading: at(5) as u32,
        }
    }

    /// The viewport or the colour scheme of the document changed.
    pub fn environment_changed(&mut self, doc: &mut Doc, resized: bool) {
        let sh = self.sh.clone();
        self.with(doc, |ctx| {
            if let Some(f) = sh.entry(ctx, |e| &e.env) {
                let _ = f.call::<_, Value>((resized,));
            }
        });
    }

    /// Evaluates a script in the page and returns its value as JSON. A
    /// promise is awaited: `step` is called to let time pass until it
    /// settles or returns false.
    pub fn eval(
        &mut self,
        doc: &mut Doc,
        source: &str,
        mut step: impl FnMut(&mut Script, &mut Doc) -> bool,
    ) -> Result<String, String> {
        let started = self.eval_start(doc, source)?;
        loop {
            if let Some(value) = self.eval_value(doc, &started) {
                return value;
            }
            if !step(self, doc) {
                // The last step may have been the one that settled it.
                return self
                    .eval_value(doc, &started)
                    .unwrap_or_else(|| Err("the promise did not settle".to_string()));
            }
        }
    }

    /// Evaluates a script. [`Self::eval_value`] has its value once it is
    /// settled.
    pub fn eval_start(&mut self, doc: &mut Doc, source: &str) -> Result<Evaluation, String> {
        let sh = self.sh.clone();
        self.with(doc, |ctx| {
            let f = sh.entry(ctx, |e| &e.eval_start).ok_or("the page is gone")?;
            let o: Object = f.call((source,)).map_err(|e| caught(ctx, e).0)?;
            Ok(Evaluation(Persistent::save(ctx, o)))
        })
        .ok_or("no script context")?
    }

    /// The value of a script as JSON, or what it threw. `None` while a promise
    /// it made is pending.
    pub fn eval_value(&mut self, doc: &mut Doc, of: &Evaluation) -> Option<Result<String, String>> {
        let of = of.0.clone();
        let state = self
            .with(doc, |ctx| -> Option<(bool, bool, String)> {
                let o = of.restore(ctx).ok()?;
                Some((o.get("done").ok()?, o.get("ok").ok()?, o.get("json").ok()?))
            })
            .flatten();
        match state {
            Some((false, ..)) => None,
            Some((true, true, json)) => Some(Ok(json)),
            Some((true, false, error)) => Some(Err(error)),
            None => Some(Err("no script context".to_string())),
        }
    }

    /// Console output since the last call.
    pub fn take_console(&mut self) -> Vec<ConsoleEntry> {
        std::mem::take(&mut *self.sh.console.borrow_mut())
    }

    /// The navigation the page asked for, once.
    /// The session history of this document was moved by the embedder's
    /// code: `popstate` follows in a task.
    pub fn traversed(&mut self, url: String, state: String) {
        self.arrive(url, state, false);
    }

    /// The embedder's code did a `pushState` or `replaceState`: `location` and
    /// `history.state` follow in a task.
    pub fn moved(&mut self, url: String, state: String) {
        self.arrive(url, state, true);
    }

    fn arrive(&mut self, url: String, state: String, silent: bool) {
        // A traversal that waits says the same, and more.
        if silent && self.sh.traverse.borrow().is_some() {
            return;
        }
        *self.sh.traverse.borrow_mut() = Some(Traverse {
            url,
            state,
            scroll: (0.0, 0.0),
            restore: false,
            silent,
        });
    }

    /// The URL and state the page's scripts moved the history to, once.
    pub fn take_traversal(&mut self) -> Option<(String, String)> {
        self.sh.traversed.borrow_mut().take()
    }

    pub fn take_navigation(&mut self) -> Option<Navigation> {
        self.sh.navigation.borrow_mut().take()
    }

    /// Tells the page it is about to be replaced (`pagehide`) and records
    /// where it was scrolled.
    pub fn unload(&mut self, doc: &mut Doc) {
        {
            let mut h = self.sh.session.history.borrow_mut();
            let at = h.index;
            if let Some(e) = h.entries.get_mut(at) {
                if e.doc == self.sh.doc_seq {
                    e.scroll = doc.viewport_scroll();
                }
            }
        }
        self.call0(doc, |e| &e.unload);
    }

    /// Runs the engine's garbage collector and drops the detached trees it
    /// frees.
    pub fn collect_garbage(&mut self, doc: &mut Doc) {
        for _ in 0..3 {
            self.collect_once(doc);
        }
        self.reset_gc_threshold();
    }

    fn gc_threshold(&self) -> Option<usize> {
        use rquickjs::qjs;
        Some(self.sh.context.borrow().as_ref()?.with(|ctx| {
            // SAFETY: the runtime belongs to this live context on its own thread.
            #[allow(unsafe_code)]
            unsafe {
                qjs::JS_GetGCThreshold(qjs::JS_GetRuntime(ctx.as_raw().as_ptr())) as usize
            }
        }))
    }

    // A full pass over a large live graph can take several frames. Once per
    // drawing period, allow up to a quarter more before automatic collection.
    // Keep the normal limit for small pages and never disable collection.
    fn drawing(&mut self) {
        if self.loading_threshold || self.drawing_threshold.is_some() {
            return;
        }
        let Some(idle) = self.gc_threshold() else { return };
        if idle < 3 * LOADING_COLLECTION {
            return;
        }
        let active = idle.saturating_add((idle / 4).min(64 << 20));
        if let Some(rt) = &self.runtime {
            rt.set_gc_threshold(active);
            self.drawing_threshold = Some((idle, active));
        }
    }

    /// Keep the viewer's single pass. Only measure the heap once per document,
    /// then leave subsequent threshold adjustments to QuickJS.
    fn collect_idle(&mut self, doc: &mut Doc) {
        self.collect_once(doc);
        if self.loading_threshold {
            self.reset_gc_threshold();
        } else if let Some((idle, active)) = self.drawing_threshold.take() {
            // Automatic collection can already have chosen a new limit.
            if self.gc_threshold() == Some(active) {
                if let Some(rt) = &self.runtime {
                    rt.set_gc_threshold(idle);
                }
            }
        }
    }

    fn reset_gc_threshold(&mut self) {
        self.loading_threshold = false;
        self.drawing_threshold = None;
        if let Some(rt) = &self.runtime {
            let left = usize::try_from(rt.memory_usage().malloc_size).unwrap_or(0);
            rt.set_gc_threshold(FIRST_COLLECTION.max(left + left / 2));
        }
    }

    fn collect_once(&mut self, doc: &mut Doc) {
        if let Some(rt) = &self.runtime {
            rt.run_gc();
        }
        // Finalizers run as jobs; they name the trees to look at.
        self.with(doc, |_| {});
    }

    pub fn heap(&mut self, doc: &mut Doc) -> HeapStats {
        let mut stats = HeapStats::default();
        if let Some(rt) = &self.runtime {
            let m = rt.memory_usage();
            stats.malloc_bytes = m.malloc_size;
            stats.memory_used_bytes = m.memory_used_size;
            stats.objects = m.obj_count;
        }
        let sh = self.sh.clone();
        let v = self
            .with(doc, |ctx| {
                sh.entry(ctx, |e| &e.stats)
                    .and_then(|f| f.call::<_, Vec<f64>>(()).ok())
            })
            .flatten()
            .unwrap_or_default();
        stats.wrappers = v.first().copied().unwrap_or(0.0) as u32;
        stats.detached_roots = natives::detached_roots(&self.sh, doc.inner()) as u32;
        stats
    }

    /// Whether the host may hand out a wake-up: set when a task was
    /// scheduled from another thread since the last `pump`.
    pub fn woken(&self) -> bool {
        self.sh.waker.load(Ordering::Relaxed)
    }

    /// Detaches from the document. The engine and everything the page
    /// allocated in it are freed when the `Script` is dropped.
    pub fn detach(&mut self, doc: &mut Doc) {
        doc.set_script_hook(None);
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        // Persistent values must go before the runtime does, and the
        // context holds the natives, which hold `Shared`: break the cycle.
        self.sh.entries.borrow_mut().take();
        self.sh.rejections.borrow_mut().clear();
        self.sh.raw_ctx.set(None);
        *self.sh.dispatcher.borrow_mut() = Dispatcher::default();
        if let Some(rt) = &self.runtime {
            rt.set_host_promise_rejection_tracker(None);
        }
        self.sh.context.borrow_mut().take();
        self.runtime.take();
    }
}

pub(crate) fn event_name(data: &DomEventData) -> &'static str {
    data.name()
}

/// The result of the script side for one event, as the document wants it.
pub(crate) fn hooked(bits: i32) -> Hooked {
    Hooked {
        prevented: bits & 1 != 0,
        handled: bits & 2 != 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_platform_layer_is_compiled_ahead() {
        let runtime = Runtime::new().unwrap();
        runtime.set_max_stack_size(4 * 1024 * 1024);
        let context = Context::full(&runtime).unwrap();
        context.with(|ctx| {
            let ahead = compiled_function(&ctx, PRELUDE_BYTECODE).expect("bytecode for this engine");
            let parsed = parsed_function(&ctx, prelude_source(), PRELUDE_NAME).expect("a script");
            for f in [ahead, parsed] {
                assert_eq!(f.get::<_, i32>("length").unwrap(), 1);
                // It fails at the first native, in a line of the source.
                let error = f.call::<_, Value>((rquickjs::Undefined,)).unwrap_err();
                let (_, stack) = caught(&ctx, error);
                assert!(stack.contains("krate:prelude:"), "{stack}");
            }
            // And the part that waits.
            compiled_function(&ctx, ANIMATIONS_BYTECODE).expect("bytecode for this engine");
            parsed_function(&ctx, animations_source(), ANIMATIONS_NAME).expect("a script");
        });
    }
}
