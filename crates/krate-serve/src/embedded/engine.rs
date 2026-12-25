//! One engine: a thread that owns an Opon runtime. Others only send it
//! [`Job`]s, so nothing in here is shared or locked.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use bytes::Bytes;
use krate_webapi as web;
use opon::context::EvalOptions;
use opon::function::Opt;
use opon::loader::{ImportAttributes, Loader, Resolver};
use opon::module::Declared;
use opon::{
    ArrayBuffer, Context, Ctx, Exception, Function, Module, Object, Persistent, Runtime,
    TypedArray, Value,
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

use super::{Limits, Options, crypto, fetch};

const HOST: &str = "krate:host";
const CORE: &str = "krate:core";

/// Without work for so long, an engine cleans up.
const QUIET: Duration = Duration::from_secs(1);
/// How many timers run before queued jobs get a turn.
const TIMER_TURNS: u32 = 64;
/// The largest stack scripts may use. The thread has more.
const STACK: usize = 2 << 20;
/// Parts of a body that wait for the reader before the script does.
const DEPTH: usize = 8;

/// The scripts of the server's engines, loaded when a global of theirs is read
/// for the first time. `streams` and `crypto` go on where the shared ones stop.
struct Script {
    name: &'static str,
    requires: &'static [&'static str],
    globals: &'static [&'static str],
    sources: &'static [&'static str],
}

const OWN: &[Script] = &[
    Script {
        name: "streams",
        requires: &["events"],
        #[rustfmt::skip]
        globals: &["ReadableStream", "ReadableStreamDefaultReader", "WritableStream", "WritableStreamDefaultWriter", "TransformStream", "TextEncoderStream", "TextDecoderStream", "CountQueuingStrategy", "ByteLengthQueuingStrategy", "CompressionStream", "DecompressionStream"],
        sources: &[include_str!("js/streams.js")],
    },
    Script {
        name: "crypto",
        requires: &[],
        globals: &["CryptoKey", "crypto"],
        sources: &[include_str!("js/crypto.js")],
    },
    Script {
        name: "buffer",
        requires: &[],
        globals: &["Buffer"],
        sources: &[include_str!("js/buffer.js")],
    },
];

/// The body of a request.
pub(super) enum Incoming {
    None,
    Whole(Bytes),
    /// The script asks for each part.
    Parts(mpsc::UnboundedSender<()>),
}

pub(super) enum Outgoing {
    Whole(Bytes),
    Parts(mpsc::Receiver<std::io::Result<Bytes>>),
}

pub(super) struct Head {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Outgoing,
}

/// Counts a request of an engine for as long as it lives.
pub(super) struct Busy(Arc<AtomicUsize>);

impl Busy {
    pub fn new(load: &Arc<AtomicUsize>) -> Busy {
        load.fetch_add(1, Ordering::SeqCst);
        Busy(load.clone())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(super) struct Call {
    pub id: u64,
    pub route: &'static str,
    /// The method and the headers, as JSON.
    pub head: String,
    pub body: Incoming,
    pub to: oneshot::Sender<Head>,
    pub busy: Busy,
}

pub(super) enum Job {
    Call(Call),
    /// A part of a request's body; `None` ends it.
    Part(u64, Result<Option<Bytes>, String>),
    /// There is room again for what a script sends.
    Room(u64),
    /// Nobody waits for the answer any more.
    Abort(u64),
    FetchHead(u64, Result<String, String>),
    FetchPart(u64, Result<Option<Bytes>, String>),
    Turn(u64),
    Close,
}

/// How an engine ended.
pub(super) enum End {
    /// Closed, or idle.
    Closed,
    /// A script ran for too long. These requests had not begun.
    Broken(Vec<Call>),
}

struct Open {
    to: Option<oneshot::Sender<Head>>,
    parts: Option<mpsc::Sender<std::io::Result<Bytes>>>,
    wanted: Option<mpsc::UnboundedSender<()>>,
    _busy: Busy,
}

struct Fetch {
    task: AbortHandle,
    wanted: mpsc::UnboundedSender<()>,
}

impl Drop for Fetch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The functions host.mjs gives the engine.
struct Entry {
    request: Persistent<Function<'static>>,
    event: Persistent<Function<'static>>,
    next: Persistent<Function<'static>>,
    run: Persistent<Function<'static>>,
    rejection: Persistent<Function<'static>>,
    rejections: Persistent<Function<'static>>,
}

struct State {
    options: Arc<Options>,
    jobs: Sender<Job>,
    open: RefCell<HashMap<u64, Open>>,
    fetches: RefCell<HashMap<u64, Fetch>>,
    loaded: RefCell<Vec<&'static str>>,
    take: RefCell<Vec<u8>>,
    turns: Cell<u64>,
    entry: RefCell<Option<Entry>>,
    /// Rejections nobody has handled yet.
    rejected: Cell<usize>,
    /// Its memory is used up: it takes no more requests.
    full: Cell<bool>,
}

pub(super) struct Engine {
    // The context goes before its runtime.
    context: Context,
    runtime: Runtime,
    state: Rc<State>,
    deadline: Rc<Cell<Option<Instant>>>,
    /// The deadline has stopped a script.
    stopped: Rc<Cell<bool>>,
}

type Js<T> = opon::Result<T>;
type Data<'a> = TypedArray<'a, u8>;

fn script(name: &str) -> EvalOptions {
    let mut o = EvalOptions::default();
    o.strict = false;
    o.filename = Some(name.into());
    o
}

fn throw<T>(ctx: &Ctx<'_>, message: &str) -> Js<T> {
    Err(Exception::throw_message(ctx, message))
}

/// Copies the bytes of a typed array.
#[allow(unsafe_code)]
fn bytes_of(array: &Data<'_>) -> Bytes {
    // SAFETY: the slice is copied before any JavaScript can run and detach or
    // resize the buffer.
    unsafe { array.as_bytes() }.map_or_else(Bytes::new, Bytes::copy_from_slice)
}

/// Text or bytes a script sends.
fn sent(value: &Value<'_>) -> Js<Bytes> {
    if let Some(s) = value.as_string() {
        return Ok(Bytes::from(s.to_string()?));
    }
    Ok(bytes_of(&Data::from_value(value.clone())?))
}

/// The message of an exception and where it is from.
fn caught(ctx: &Ctx<'_>) -> String {
    let thrown = ctx.catch();
    if let Some(e) = thrown.as_exception() {
        let message = e.message().unwrap_or_default();
        let stack = e.stack().unwrap_or_default();
        return format!("{message}\n{stack}");
    }
    thrown
        .get::<opon::Coerced<String>>()
        .map_or_else(|_| "a value that is not an error".into(), |c| c.0)
}

/// An array buffer for JavaScript, or an exception.
fn buffer<'js>(ctx: Ctx<'js>, data: Result<impl Into<Vec<u8>>, String>) -> Js<ArrayBuffer<'js>> {
    match data {
        Ok(data) => ArrayBuffer::new(ctx, data.into()),
        Err(e) => throw(&ctx, &e),
    }
}

/// Undefined for nothing.
fn maybe<'js>(ctx: Ctx<'js>, data: Option<Vec<u8>>) -> Js<Option<ArrayBuffer<'js>>> {
    data.map(|d| ArrayBuffer::new(ctx, d)).transpose()
}

/// Loads the bundles of the site, the built-in modules of `js/node.js` and the
/// engine's own scripts. Nothing else on the disk can be imported.
struct Modules(Arc<Options>);

/// `path` without its `.` and `..`, which nothing on the disk is asked about.
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::ParentDir => drop(out.pop()),
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// The file `name` stands for, if it is one of the site's server files.
fn bundle(options: &Options, name: &Path) -> Option<PathBuf> {
    let path = plain(name);
    (path.starts_with(&options.server_dir) && path != options.server_dir).then_some(path)
}

/// A module name without the version development puts on it.
fn file_of(name: &str) -> &str {
    name.rsplit_once("?v=").map_or(name, |(f, _)| f)
}

impl Resolver for Modules {
    fn resolve<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> Js<String> {
        let own = matches!(base, HOST | CORE);
        if own && name == CORE {
            return Ok(name.into());
        }
        if name.starts_with("node:") {
            return Ok(name.into());
        }
        let path = if own {
            Path::new(file_of(name)).to_path_buf()
        } else if name.starts_with("./") || name.starts_with("../") {
            Path::new(file_of(base))
                .parent()
                .unwrap_or(Path::new(""))
                .join(name)
        } else if ctx.eval::<bool, _>(format!(
            "!!globalThis[Symbol.for('krate.web')].builtin({})",
            serde_json::Value::from(name)
        ))? {
            return Ok(format!("node:{name}"));
        } else {
            return throw(
                ctx,
                &format!(
                    "[KR7160] Cannot import {name:?} on the embedded engine: it is not in the bundle. Add export const runtime = \"nodejs\" to the page or route that needs it"
                ),
            );
        };
        if bundle(&self.0, &path).is_none() {
            return throw(ctx, &format!("[KR7160] {name:?} is not a server bundle"));
        }
        if own {
            return Ok(name.into());
        }
        Ok(plain(&path).to_string_lossy().into_owned())
    }
}

impl Loader for Modules {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> Js<Module<'js, Declared>> {
        if name == CORE {
            return Module::declare(ctx.clone(), name, crate::sidecar::CORE);
        }
        if let Some(builtin) = name.strip_prefix("node:") {
            let source = builtin_source(ctx, builtin)?;
            return Module::declare(ctx.clone(), name, source);
        }
        match std::fs::read(file_of(name)) {
            Ok(source) => Module::declare(ctx.clone(), name, source),
            Err(e) => throw(ctx, &format!("reading {name}: {e}")),
        }
    }
}

/// A module that exports what the object of a built-in has.
fn builtin_source(ctx: &Ctx<'_>, name: &str) -> Js<String> {
    let name = serde_json::Value::from(name);
    let find = format!(
        "(() => {{ const m = globalThis[Symbol.for('krate.web')].builtin({name}); return m ? Object.keys(m).join() : null; }})()"
    );
    let Some(names) = ctx.eval::<Option<String>, _>(find)? else {
        return Ok(format!(
            "throw new Error('[KR7160] node:' + {name} + ' is not available on the embedded engine. Add export const runtime = \"nodejs\" to the page or route that needs it');export default undefined;"
        ));
    };
    let names: Vec<&str> = names.split(',').filter(|n| !n.is_empty()).collect();
    Ok(format!(
        "const m = globalThis[Symbol.for('krate.web')].builtin({name});\nexport default m;\nexport const {{ {} }} = m;\n",
        names.join(", ")
    ))
}

impl Engine {
    pub fn new(options: Arc<Options>, jobs: Sender<Job>) -> Result<Engine, String> {
        let failed = |e: opon::Error| format!("starting the JavaScript engine: {e}");
        let runtime = Runtime::new().map_err(failed)?;
        runtime.set_memory_limit(options.limits.memory);
        runtime.set_max_stack_size(STACK);
        runtime.set_loader(Modules(options.clone()), Modules(options.clone()));
        let deadline: Rc<Cell<Option<Instant>>> = Rc::default();
        let stopped: Rc<Cell<bool>> = Rc::default();
        let (limit, stop) = (deadline.clone(), stopped.clone());
        runtime.set_interrupt_handler(Some(Box::new(move || {
            let over = limit.get().is_some_and(|at| Instant::now() > at);
            stop.set(stop.get() || over);
            over
        })));
        let context = Context::full(&runtime).map_err(failed)?;
        let state = Rc::new(State {
            options,
            jobs,
            open: RefCell::default(),
            fetches: RefCell::default(),
            loaded: RefCell::default(),
            take: RefCell::default(),
            turns: Cell::default(),
            entry: RefCell::default(),
            rejected: Cell::default(),
            full: Cell::default(),
        });
        let s = state.clone();
        runtime.set_host_promise_rejection_tracker(Some(Box::new(
            move |ctx, promise, reason, handled| {
                let f = s.entry.borrow().as_ref().map(|e| e.rejection.clone());
                if let Some(f) = f
                    && let Ok(f) = f.restore(&ctx)
                    && let Ok(n) = f.call::<_, usize>((promise, reason, handled))
                {
                    s.rejected.set(n);
                }
            },
        )));
        let engine = Engine {
            context,
            runtime,
            state,
            deadline,
            stopped,
        };
        engine
            .step(|ctx| engine.boot(ctx))
            .map_err(|e| format!("starting the JavaScript engine: {e}"))?;
        if engine.state.entry.borrow().is_none() {
            return Err("starting the JavaScript engine: its script did not end".into());
        }
        Ok(engine)
    }

    fn boot(&self, ctx: &Ctx<'_>) -> Js<()> {
        let state = &self.state;
        install_frames(ctx);
        install_web(ctx, state)?;
        ctx.eval_with_options::<(), _>(web::CORE, script("krate:core.js"))?;
        let mut lazy = serde_json::Map::new();
        for f in web::FEATURES {
            lazy.insert(f.name.into(), f.globals.into());
        }
        for f in OWN {
            lazy.insert(f.name.into(), f.globals.into());
        }
        let k: Object = ctx.eval("globalThis[Symbol.for('krate.web')]")?;
        k.set("native", natives(ctx, state)?)?;
        k.set("server", host_natives(ctx, state)?)?;
        let env: serde_json::Map<_, _> = state
            .options
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone().into()))
            .collect();
        let env = serde_json::Value::Object(env).to_string();
        ctx.eval_with_options::<(), _>(
            format!(
                "globalThis[Symbol.for('krate.web')].lazy({});globalThis.process={{env:{env}}};",
                serde_json::Value::Object(lazy)
            ),
            script("krate:boot.js"),
        )?;
        for (name, source) in [
            ("krate:context.js", include_str!("js/context.js")),
            // `path` and `url` of the build's engine.
            (
                "krate:path.js",
                include_str!("../../../krate-jseval/js/node.js"),
            ),
            ("krate:node.js", include_str!("js/node.js")),
        ] {
            ctx.eval_with_options::<(), _>(source, script(name))?;
        }
        let host = Module::declare(ctx.clone(), HOST, include_str!("js/host.mjs"))?;
        let (_, done) = host.eval()?;
        done.finish::<()>()
    }

    /// Runs one synchronous step and the microtasks it leaves.
    fn step<T>(&self, f: impl for<'js> FnOnce(&Ctx<'js>) -> Js<T>) -> Result<T, String> {
        self.deadline
            .set(Some(Instant::now() + self.state.options.limits.step));
        let result = self.context.with(|ctx| {
            // The last job leaves its async context behind, of whichever
            // request that was.
            forget_context(&ctx);
            let result = f(&ctx).map_err(|_| caught(&ctx));
            // A job that throws has nobody to tell; its promise is rejected.
            while !self.stopped.get() && ctx.drain_jobs().is_err() {}
            if self.state.rejected.replace(0) > 0 && !self.stopped.get() {
                let f = self
                    .state
                    .entry
                    .borrow()
                    .as_ref()
                    .map(|e| e.rejections.clone());
                if let Some(Ok(f)) = f.map(|f| f.restore(&ctx)) {
                    let _ = f.call::<_, ()>(());
                }
            }
            result
        });
        self.deadline.set(None);
        result
    }

    /// Calls a function of host.mjs.
    fn call(
        &self,
        which: impl Fn(&Entry) -> &Persistent<Function<'static>>,
        args: impl for<'js> FnOnce(&Ctx<'js>, &Function<'js>) -> Js<()>,
    ) {
        let f = self.state.entry.borrow().as_ref().map(|e| which(e).clone());
        let Some(f) = f else { return };
        if let Err(e) = self.step(|ctx| args(ctx, &f.restore(ctx)?))
            && !self.stopped.get()
        {
            self.log(&format!("[krate] {e}"));
        }
    }

    fn log(&self, line: &str) {
        (self.state.options.log)(line, true);
    }

    /// Tells the script what has come for a request or a fetch.
    fn event(&self, kind: &str, id: u64, data: Result<Option<Bytes>, String>) {
        self.call(
            |e| &e.event,
            |ctx, f| {
                let (data, error) = match data {
                    Ok(Some(b)) => (Some(ArrayBuffer::new(ctx.clone(), b.to_vec())?), None),
                    Ok(None) => (None, None),
                    Err(e) => (None, Some(e)),
                };
                f.call((kind, id, data, error))
            },
        );
    }

    /// Runs due timers and returns how long until the next one.
    fn timers(&self) -> Option<Duration> {
        let next = |ms: &Cell<f64>| {
            self.call(
                |e| &e.next,
                |_, f| {
                    ms.set(f.call(())?);
                    Ok(())
                },
            );
        };
        for _ in 0..TIMER_TURNS {
            let ms = Cell::new(-1.0);
            next(&ms);
            match ms.get() {
                ms if ms < 0.0 => return None,
                ms if ms > 0.0 => return Some(Duration::from_secs_f64(ms / 1000.0)),
                _ => {}
            }
            self.call(|e| &e.run, |_, f| f.call::<_, Value>(()).map(drop));
            if self.stopped.get() {
                return None;
            }
        }
        Some(Duration::ZERO)
    }

    /// The loop of the thread. `full` is set when the engine is to get no more
    /// requests, and `leave` asks whether an idle one may end.
    pub fn run(self, queue: &Receiver<Job>, full: &AtomicBool, leave: impl Fn() -> bool) -> End {
        let mut worked = Instant::now();
        let mut clean = false;
        loop {
            let timer = self.timers();
            if self.stopped.get() {
                return self.broken(queue);
            }
            if self.state.full.get() || self.crowded() {
                if !full.swap(true, Ordering::SeqCst) {
                    self.context
                        .with(|ctx| relieve(&ctx, &self.state.options.limits));
                    self.log(&format!(
                        "[krate] an engine has used up its {} MB of memory; it is replaced",
                        self.state.options.limits.memory >> 20
                    ));
                }
                if self.state.open.borrow().is_empty() && self.state.fetches.borrow().is_empty() {
                    // Requests that came before nobody sent any more.
                    let left = calls(queue);
                    return End::Broken(left);
                }
            }
            let leaves = self.state.options.limits.idle;
            let quiet = if clean { leaves } else { QUIET.min(leaves) };
            let idle = (worked + quiet).saturating_duration_since(Instant::now());
            let job = match timer {
                Some(t) => queue.recv_timeout(t.min(idle.max(Duration::from_millis(1)))),
                None if clean && self.state.options.limits.engines == 1 => {
                    // Nothing is due: it sleeps.
                    queue.recv().map_err(|_| RecvTimeoutError::Disconnected)
                }
                None => queue.recv_timeout(idle),
            };
            match job {
                Ok(Job::Close) | Err(RecvTimeoutError::Disconnected) => return End::Closed,
                Err(RecvTimeoutError::Timeout) => {
                    let now = Instant::now();
                    if !clean && worked + quiet <= now {
                        self.runtime.run_gc();
                        trim();
                        clean = true;
                    } else if clean && worked + leaves <= now {
                        let busy = !self.state.fetches.borrow().is_empty();
                        if timer.is_none() && !busy && leave() {
                            return End::Closed;
                        }
                        worked = now;
                    }
                }
                Ok(job) => {
                    self.handle(job);
                    (worked, clean) = (Instant::now(), false);
                    if self.stopped.get() {
                        return self.broken(queue);
                    }
                }
            }
        }
    }

    /// Whether what the scripts hold leaves too little room for the next
    /// request.
    #[allow(unsafe_code)]
    fn crowded(&self) -> bool {
        let limit = self.state.options.limits.memory / 10 * 9;
        // SAFETY: only a number is read, and nothing is kept.
        let used = || {
            self.context
                .with(|ctx| unsafe { ctx.raw_runtime() }.memory_used())
        };
        if used() < limit {
            return false;
        }
        self.runtime.run_gc();
        used() >= limit
    }

    /// Ends a stopped engine: what it was doing fails, what waited goes on.
    fn broken(self, queue: &Receiver<Job>) -> End {
        self.log(&format!(
            "[krate] a script ran for more than {:?} without a pause; its engine is replaced",
            self.state.options.limits.step
        ));
        for (_, open) in self.state.open.borrow_mut().drain() {
            if let Some(parts) = open.parts {
                let _ = parts.try_send(Err(std::io::Error::other("the script was stopped")));
            }
        }
        End::Broken(calls(queue))
    }

    fn handle(&self, job: Job) {
        let state = &self.state;
        match job {
            Job::Call(c) => {
                if c.to.is_closed() {
                    return;
                }
                let (wanted, body) = match c.body {
                    Incoming::None => (None, None),
                    Incoming::Whole(b) => (None, Some(b)),
                    Incoming::Parts(wanted) => (Some(wanted), None),
                };
                let parts = wanted.is_some();
                state.open.borrow_mut().insert(
                    c.id,
                    Open {
                        to: Some(c.to),
                        parts: None,
                        wanted,
                        _busy: c.busy,
                    },
                );
                self.call(
                    |e| &e.request,
                    |ctx, f| {
                        if parts {
                            return f.call::<_, Value>((c.id, c.route, c.head, true)).map(drop);
                        }
                        let body = body
                            .map(|b| ArrayBuffer::new(ctx.clone(), b.to_vec()))
                            .transpose()?;
                        f.call::<_, Value>((c.id, c.route, c.head, body)).map(drop)
                    },
                );
            }
            Job::Part(id, part) => self.event("chunk", id, part),
            Job::Room(id) => self.event("drain", id, Ok(None)),
            Job::Abort(id) => {
                let known = state.open.borrow_mut().remove(&id).is_some();
                if known {
                    self.event("abort", id, Ok(None));
                }
            }
            Job::FetchHead(id, head) => {
                if !state.fetches.borrow().contains_key(&id) {
                    return;
                }
                if head.is_err() {
                    state.fetches.borrow_mut().remove(&id);
                }
                self.call(
                    |e| &e.event,
                    |_, f| {
                        let (head, error) = match head {
                            Ok(h) => (Some(h), None),
                            Err(e) => (None, Some(e)),
                        };
                        f.call(("fetch", id, head, error))
                    },
                );
            }
            Job::FetchPart(id, part) => {
                if !state.fetches.borrow().contains_key(&id) {
                    return;
                }
                if !matches!(part, Ok(Some(_))) {
                    state.fetches.borrow_mut().remove(&id);
                }
                self.event("fetched", id, part);
            }
            Job::Turn(id) => self.event("turn", id, Ok(None)),
            Job::Close => {}
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Handles go before the runtime they are of.
        self.state.entry.borrow_mut().take();
        self.state.fetches.borrow_mut().clear();
        self.runtime.set_host_promise_rejection_tracker(None);
    }
}

/// The requests that wait in a queue.
pub(super) fn calls(queue: &Receiver<Job>) -> Vec<Call> {
    let jobs = std::iter::from_fn(|| queue.try_recv().ok());
    jobs.filter_map(|j| match j {
        Job::Call(c) => Some(c),
        _ => None,
    })
    .collect()
}

/// Gives freed memory back to the system: glibc keeps it.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[allow(unsafe_code)]
fn trim() {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    // SAFETY: malloc_trim takes no pointers and is thread safe.
    unsafe {
        malloc_trim(0);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn trim() {}

/// Gives an engine that is full some room, to end what it has begun.
#[allow(unsafe_code)]
fn relieve(ctx: &Ctx<'_>, limits: &Limits) {
    // SAFETY: only a number is set, and nothing is kept.
    unsafe { ctx.raw_runtime() }.set_memory_limit(limits.memory / 4 * 5);
}

#[allow(unsafe_code)]
fn forget_context(ctx: &Ctx<'_>) {
    // SAFETY: a constant is stored, and nothing is kept.
    unsafe { ctx.raw_runtime() }.continuation = opon::vm::Value::UNDEFINED;
}

/// The async context (`js/context.js`): the engine hands its slot on with every
/// promise.
#[allow(unsafe_code)]
fn install_frames(ctx: &Ctx<'_>) {
    // SAFETY: nothing else of the crate is used while the reference is, and no
    // value is kept.
    let rt = unsafe { ctx.raw_runtime() };
    let global = rt.realm.global;
    rt.define_methods(
        global,
        &[
            ("__krate_frame", 0, |rt, _| Ok(rt.continuation)),
            ("__krate_set_frame", 1, |rt, args| {
                rt.continuation = args.get(0);
                Ok(opon::vm::Value::UNDEFINED)
            }),
        ],
    );
}

/// Evaluates a feature and those it needs.
fn load_feature(ctx: &Ctx<'_>, state: &State, name: &str) -> Result<(), String> {
    let shared = web::FEATURES.iter().find(|f| f.name == name);
    let own = OWN.iter().find(|f| f.name == name);
    let name = match (shared, own) {
        (Some(f), _) => f.name,
        (_, Some(f)) => f.name,
        _ => return Err(format!("unknown web API feature {name:?}")),
    };
    if state.loaded.borrow().contains(&name) {
        return Ok(());
    }
    state.loaded.borrow_mut().push(name);
    let run = || {
        let requires = shared.map_or(&[][..], |f| f.requires).iter();
        for needed in requires.chain(own.map_or(&[][..], |f| f.requires)) {
            load_feature(ctx, state, needed)?;
        }
        let sources = shared.map(|f| f.source).into_iter();
        for source in sources.chain(own.into_iter().flat_map(|f| f.sources.iter().copied())) {
            ctx.eval_with_options::<(), _>(source, script(&format!("krate:{name}.js")))
                .map_err(|_| caught(ctx))?;
        }
        Ok(())
    };
    run().inspect_err(|_| state.loaded.borrow_mut().retain(|n| *n != name))
}

macro_rules! define {
    ($on:expr, $ctx:expr, $name:literal, $f:expr) => {
        $on.set($name, Function::new($ctx.clone(), $f)?)?
    };
}

/// The functions behind the shared Web API modules.
fn install_web<'js>(ctx: &Ctx<'js>, state: &Rc<State>) -> Js<()> {
    let g = ctx.globals();
    // Bytes cross as array buffers, not as base64 text.
    g.set("__krate_bin", true)?;
    let s = state.clone();
    define!(
        g,
        ctx,
        "__krate_load_feature",
        move |ctx: Ctx<'js>, name: String| {
            load_feature(&ctx, &s, &name).err().unwrap_or_default()
        }
    );
    for (name, error) in [
        ("console_log", false),
        ("console_warn", true),
        ("console_error", true),
    ] {
        let s = state.clone();
        let print = move |text: String| {
            for line in text.split('\n') {
                (s.options.log)(line, error);
            }
        };
        g.set(name, Function::new(ctx.clone(), print)?)?;
    }
    define!(
        g,
        ctx,
        "__go_url_parse",
        |url: String, base: Opt<String>| {
            web::parse_url(&url, base.0.as_deref().unwrap_or_default())
        }
    );
    define!(g, ctx, "__go_random", |ctx: Ctx<'js>, n: usize| buffer(
        ctx,
        web::random(n)
    ));
    define!(g, ctx, "__go_digest", digest);
    define!(g, ctx, "__go_hmac", mac);
    define!(g, ctx, "__go_pbkdf2", pbkdf2);
    let s = state.clone();
    define!(g, ctx, "__go_take", move |ctx: Ctx<'js>| {
        buffer(ctx, Ok(std::mem::take(&mut *s.take.borrow_mut())))
    });
    let s = state.clone();
    define!(
        g,
        ctx,
        "__go_parse_multipart",
        move |kind: String, body: Data<'js>| {
            let (list, data) = web::parse_multipart(&kind, &bytes_of(&body));
            *s.take.borrow_mut() = data;
            list
        }
    );
    Ok(())
}

fn digest<'js>(ctx: Ctx<'js>, name: String, data: Data<'js>) -> Js<ArrayBuffer<'js>> {
    buffer(ctx, web::hash(&name, &bytes_of(&data)))
}

fn mac<'js>(ctx: Ctx<'js>, name: String, key: Data<'js>, data: Data<'js>) -> Js<ArrayBuffer<'js>> {
    buffer(ctx, web::sign(&name, &bytes_of(&key), &bytes_of(&data)))
}

fn pbkdf2<'js>(
    ctx: Ctx<'js>,
    name: String,
    password: Data<'js>,
    salt: Data<'js>,
    rounds: u32,
    n: usize,
) -> Js<ArrayBuffer<'js>> {
    let (password, salt) = (bytes_of(&password), bytes_of(&salt));
    buffer(ctx, web::derive(&name, &password, &salt, rounds, n))
}

/// What the crypto and Node modules use.
fn natives<'js>(ctx: &Ctx<'js>, state: &Rc<State>) -> Js<Object<'js>> {
    let o = Object::new(ctx.clone())?;
    define!(o, ctx, "digest", digest);
    define!(o, ctx, "hmac", mac);
    define!(o, ctx, "pbkdf2", pbkdf2);
    define!(
        o,
        ctx,
        "aesGcm",
        |ctx: Ctx<'js>,
         seal: bool,
         key: Data<'js>,
         iv: Data<'js>,
         aad: Data<'js>,
         data: Data<'js>| {
            let (key, iv, aad) = (bytes_of(&key), bytes_of(&iv), bytes_of(&aad));
            maybe(
                ctx,
                crypto::aes_gcm(seal, &key, &iv, &aad, &bytes_of(&data)),
            )
        }
    );
    define!(o, ctx, "hkdf", |ctx: Ctx<'js>,
                             hash: String,
                             key: Data<'js>,
                             salt: Data<'js>,
                             info: Data<'js>,
                             n: usize| {
        let (key, salt, info) = (bytes_of(&key), bytes_of(&salt), bytes_of(&info));
        let out = crypto::hkdf(&hash, &key, &salt, &info, n);
        buffer(
            ctx,
            out.ok_or_else(|| "hkdf: invalid length or hash".into()),
        )
    });
    define!(
        o,
        ctx,
        "verify",
        |scheme: String, key: Data<'js>, data: Data<'js>, sig: Data<'js>| {
            crypto::verify(&scheme, &bytes_of(&key), &bytes_of(&data), &bytes_of(&sig))
        }
    );
    define!(
        o,
        ctx,
        "sign",
        |ctx: Ctx<'js>, scheme: String, key: Data<'js>, public: Data<'js>, data: Data<'js>| {
            let (key, public) = (bytes_of(&key), bytes_of(&public));
            maybe(ctx, crypto::sign(&scheme, &key, &public, &bytes_of(&data)))
        }
    );
    define!(o, ctx, "edPublic", |ctx: Ctx<'js>, seed: Data<'js>| {
        buffer(
            ctx,
            crypto::ed25519_public(&bytes_of(&seed)).ok_or_else(|| "invalid Ed25519 key".into()),
        )
    });
    define!(o, ctx, "spki", |ctx: Ctx<'js>, der: Data<'js>| {
        buffer(
            ctx,
            crypto::spki(&bytes_of(&der)).ok_or_else(|| "invalid SubjectPublicKeyInfo".into()),
        )
    });
    define!(
        o,
        ctx,
        "rsaPublic",
        |ctx: Ctx<'js>, n: Data<'js>, e: Data<'js>| {
            buffer(ctx, Ok(crypto::rsa_public(&bytes_of(&n), &bytes_of(&e))))
        }
    );
    o.set("pid", std::process::id())?;
    o.set(
        "platform",
        match std::env::consts::OS {
            "macos" => "darwin",
            "windows" => "win32",
            os => os,
        },
    )?;
    o.set(
        "arch",
        match std::env::consts::ARCH {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            arch => arch,
        },
    )?;
    o.set("cwd", state.options.cwd.to_string_lossy().into_owned())?;
    Ok(o)
}

/// What only host.mjs uses.
fn host_natives<'js>(ctx: &Ctx<'js>, state: &Rc<State>) -> Js<Object<'js>> {
    let o = Object::new(ctx.clone())?;
    o.set("hot", state.options.hot)?;
    o.set("secret", state.options.secret.clone())?;
    let s = state.clone();
    define!(
        o,
        ctx,
        "ready",
        move |request: Function<'js>,
              event: Function<'js>,
              next: Function<'js>,
              run: Function<'js>,
              rejection: Function<'js>,
              rejections: Function<'js>| {
            let ctx = request.ctx().clone();
            let keep = |f| Persistent::save(&ctx, f);
            *s.entry.borrow_mut() = Some(Entry {
                request: keep(request),
                event: keep(event),
                next: keep(next),
                run: keep(run),
                rejection: keep(rejection),
                rejections: keep(rejections),
            });
        }
    );
    define!(o, ctx, "version", |file: String| {
        let at = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        at.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0.0, |d| d.as_nanos() as f64)
    });
    let s = state.clone();
    define!(o, ctx, "inside", move |dir: String,
                                    file: String|
          -> Option<String> {
        let path = bundle(&s.options, &Path::new(&dir).join(file))?;
        path.starts_with(&dir)
            .then(|| path.to_string_lossy().into_owned())
    });
    // The manifest of the server actions, its version on the first line; empty
    // when it is still `known`, null when there is none.
    let s = state.clone();
    define!(o, ctx, "manifest", move |dir: String,
                                      known: String|
          -> Option<String> {
        let file = bundle(&s.options, &Path::new(&dir).join("manifest.json"))?;
        let at = std::fs::metadata(&file).ok()?.modified().ok()?;
        let version = format!("{at:?}");
        if version == known {
            return Some(String::new());
        }
        Some(format!(
            "{version}\n{}",
            std::fs::read_to_string(&file).ok()?
        ))
    });
    let s = state.clone();
    define!(o, ctx, "respond", move |id: u64,
                                     status: u16,
                                     headers: String,
                                     body: Value<'js>|
          -> Js<()> {
        let body = sent(&body)?;
        let open = s.open.borrow_mut().remove(&id);
        if let Some(to) = open.and_then(|o| o.to) {
            let headers = serde_json::from_str(&headers).unwrap_or_default();
            let body = Outgoing::Whole(body);
            let _ = to.send(Head {
                status,
                headers,
                body,
            });
        }
        Ok(())
    });
    let s = state.clone();
    define!(
        o,
        ctx,
        "open",
        move |id: u64, status: u16, headers: String| {
            let mut open = s.open.borrow_mut();
            let Some(open) = open.get_mut(&id) else {
                return;
            };
            if let Some(to) = open.to.take() {
                let (parts, body) = mpsc::channel(DEPTH);
                open.parts = Some(parts);
                let _ = to.send(Head {
                    status,
                    headers: serde_json::from_str(&headers).unwrap_or_default(),
                    body: Outgoing::Parts(body),
                });
            }
        }
    );
    let s = state.clone();
    define!(o, ctx, "write", move |id: u64,
                                   data: Value<'js>|
          -> Js<bool> {
        let data = sent(&data)?;
        let parts = s.open.borrow().get(&id).and_then(|o| o.parts.clone());
        let Some(parts) = parts.filter(|_| !data.is_empty()) else {
            return Ok(true);
        };
        Ok(match parts.try_send(Ok(data)) {
            Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => true,
            // The reader is slow: the script goes on when it took this.
            Err(mpsc::error::TrySendError::Full(data)) => {
                let jobs = s.jobs.clone();
                s.options.runtime.spawn(async move {
                    let _ = parts.send(data).await;
                    let _ = jobs.send(Job::Room(id));
                });
                false
            }
        })
    });
    let s = state.clone();
    define!(o, ctx, "end", move |id: u64, error: String| {
        let open = s.open.borrow_mut().remove(&id);
        if let Some(parts) = open.and_then(|o| o.parts)
            && !error.is_empty()
        {
            s.options.runtime.spawn(async move {
                let _ = parts.send(Err(std::io::Error::other(error))).await;
            });
        }
    });
    let s = state.clone();
    define!(o, ctx, "pull", move |id: u64| {
        if let Some(w) = s.open.borrow().get(&id).and_then(|o| o.wanted.as_ref()) {
            let _ = w.send(());
        }
    });
    let s = state.clone();
    define!(o, ctx, "failed", move |ctx: Ctx<'js>, message: String| {
        if message.contains("out of memory") {
            s.full.set(true);
            relieve(&ctx, &s.options.limits);
        }
    });
    let s = state.clone();
    define!(o, ctx, "lost", move |id: u64| {
        let gone = s.open.borrow_mut().remove(&id);
        drop(gone);
    });
    let s = state.clone();
    define!(o, ctx, "turn", move || {
        let id = s.turns.get() + 1;
        s.turns.set(id);
        let _ = s.jobs.send(Job::Turn(id));
        id
    });
    let s = state.clone();
    define!(
        o,
        ctx,
        "fetch",
        move |id: u64, payload: String, body: Data<'js>| {
            let (wanted, asked) = mpsc::unbounded_channel();
            let (head, part) = (s.jobs.clone(), s.jobs.clone());
            let task = s.options.runtime.spawn(fetch::run(
                payload,
                bytes_of(&body),
                asked,
                move |h| drop(head.send(Job::FetchHead(id, h))),
                move |p| drop(part.send(Job::FetchPart(id, p))),
            ));
            let task = task.abort_handle();
            s.fetches.borrow_mut().insert(id, Fetch { task, wanted });
        }
    );
    let s = state.clone();
    define!(o, ctx, "fetchPull", move |id: u64| {
        if let Some(f) = s.fetches.borrow().get(&id) {
            let _ = f.wanted.send(());
        }
    });
    let s = state.clone();
    define!(o, ctx, "fetchCancel", move |id: u64| {
        let gone = s.fetches.borrow_mut().remove(&id);
        drop(gone);
    });
    Ok(o)
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            engines: std::thread::available_parallelism().map_or(1, |n| n.get().min(8)),
            memory: 256 << 20,
            step: Duration::from_secs(10),
            idle: Duration::from_secs(30),
        }
    }
}

/// The size of an engine's thread stack.
pub(super) const THREAD_STACK: usize = STACK + (1 << 20);
