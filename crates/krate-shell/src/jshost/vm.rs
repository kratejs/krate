//! The VM thread. Nothing in here is shared: other threads only send
//! [`Job`]s.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use bytes::Bytes;
use krate_native_proto::HostError;
use krate_native_proto::wire::Payload;
use rquickjs::context::EvalOptions;
use rquickjs::function::Opt;
use rquickjs::{
    ArrayBuffer, Context, Ctx, Exception, Function, Object, Runtime, TypedArray, Value,
};
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use super::sourcemap::SourceMap;
use super::web::{self, FEATURES};
use super::{Job, Listing, Options, Outcome, STACK, Watched};
use crate::registry::{Caller, Ctx as CallCtx, Emitter, Export, Registry};

const HOST: &str = include_str!("../../js/host.js");

/// Script names. A stack frame says which script it is in, so frames of the
/// app's bundle can be told from the shell's own.
const BUNDLE: &str = "<host>";
const OWN: &str = "krate:";
const HOST_SCRIPT: &str = "krate:host";

/// Without a call for so long, the host is idle and cleans up.
const QUIET: Duration = Duration::from_secs(1);

/// Under steady work freed memory goes back this often.
const STEADY: Duration = Duration::from_secs(30);

/// How many timers run before queued jobs get a turn.
const TIMER_TURNS: u32 = 1 << 16;

pub(super) struct Shared {
    pub jobs: Sender<Job>,
    pub next: Arc<AtomicI64>,
    pub runtime: tokio::runtime::Handle,
    pub registry: Weak<Registry>,
}

/// Ends the task when it is dropped.
struct Task(AbortHandle);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

enum Target {
    Call(mpsc::UnboundedSender<Outcome>),
    Stream(mpsc::UnboundedSender<Outcome>),
    Signal(Watched),
    /// A request the host code made; the task answers it.
    Request(#[allow(dead_code)] Option<Task>),
}

/// One exchange with JavaScript code that is still open.
struct Sink {
    /// The blobs JavaScript may fetch by index.
    given: Vec<Bytes>,
    /// The blobs of the value on its way out.
    taken: Vec<Bytes>,
    target: Target,
}

impl Sink {
    fn new(target: Target) -> Self {
        Self {
            given: Vec::new(),
            taken: Vec::new(),
            target,
        }
    }
}

/// The bundle that is loaded, for mapping stacks.
#[derive(Default)]
struct Bundle {
    name: String,
    map: Option<SourceMap>,
}

struct State {
    shared: Shared,
    sinks: RefCell<HashMap<i64, Sink>>,
    bundle: RefCell<Bundle>,
    loaded: RefCell<HashSet<&'static str>>,
    /// Bytes that wait for `__go_take`.
    take: RefCell<Vec<u8>>,
    fetches: RefCell<HashMap<i64, Task>>,
    dev: bool,
    log: Arc<dyn Fn(&str) + Send + Sync>,
}

/// What to clean up.
#[derive(Debug, PartialEq, Eq)]
enum Clean {
    /// Cycles of the VM, then the heap.
    All,
    /// Only what is free already: the calls keep coming, and collecting takes
    /// longer the more the app holds.
    Heap,
}

/// When to clean up after work. An idle host has nothing due and sleeps.
#[derive(Default)]
struct Idle {
    /// The first work since the last time.
    since: Option<Instant>,
    /// The last call; timers alone do not count as one.
    call: Option<Instant>,
}

impl Idle {
    fn job(&mut self) {
        let now = Instant::now();
        self.call = Some(now);
        self.since.get_or_insert(now);
    }

    fn timer(&mut self) {
        self.since.get_or_insert_with(Instant::now);
    }

    fn at(&self) -> Option<Instant> {
        let steady = self.since? + STEADY;
        Some(self.call.map_or(steady, |c| steady.min(c + QUIET)))
    }

    fn wait(&self) -> Option<Duration> {
        self.at()
            .map(|at| at.saturating_duration_since(Instant::now()))
    }

    /// What is due, once.
    fn due(&mut self, now: Instant) -> Option<Clean> {
        if self.at()? > now {
            return None;
        }
        let quiet = self.call.is_none_or(|c| c + QUIET <= now);
        *self = Self::default();
        Some(if quiet { Clean::All } else { Clean::Heap })
    }
}

pub(super) struct Vm {
    // The context goes before its runtime.
    context: Context,
    runtime: Runtime,
    state: Rc<State>,
    deadline: Rc<Cell<Option<Instant>>>,
    watchdog: Duration,
}

type Js<T> = rquickjs::Result<T>;

fn script(name: &str) -> EvalOptions {
    let mut o = EvalOptions::default();
    o.strict = false;
    o.filename = Some(name.into());
    o
}

fn throw<T>(ctx: &Ctx, message: &str) -> Js<T> {
    Err(Exception::throw_message(ctx, message))
}

/// Copies the bytes of a typed array.
#[allow(unsafe_code)]
fn bytes_of(array: &TypedArray<u8>) -> Bytes {
    // SAFETY: the slice is copied before any JavaScript can run and detach or
    // resize the buffer.
    unsafe { array.as_bytes() }.map_or_else(Bytes::new, Bytes::copy_from_slice)
}

/// Text of an exception: its message and stack, or the thrown value.
fn caught(ctx: &Ctx) -> (String, String) {
    let thrown = ctx.catch();
    if let Some(e) = thrown.as_exception() {
        let name: String = e.get("name").unwrap_or_default();
        let message = e.message().unwrap_or_default();
        let text = if name.is_empty() || name == "Error" {
            message
        } else {
            format!("{name}: {message}")
        };
        return (text, e.stack().unwrap_or_default());
    }
    let text = thrown
        .get::<rquickjs::Coerced<String>>()
        .map_or_else(|_| "a value that is not an error".into(), |c| c.0);
    (text, String::new())
}

impl Vm {
    pub fn new(options: Options, shared: Shared) -> Result<Self, String> {
        let failed = |e: rquickjs::Error| format!("starting QuickJS: {e}");
        let runtime = Runtime::new().map_err(failed)?;
        runtime.set_memory_limit(options.memory_mb << 20);
        runtime.set_max_stack_size(STACK);
        let deadline: Rc<Cell<Option<Instant>>> = Rc::default();
        let limit = deadline.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || {
            limit.get().is_some_and(|at| Instant::now() > at)
        })));
        let context = Context::full(&runtime).map_err(failed)?;
        let vm = Self {
            context,
            runtime,
            state: Rc::new(State {
                shared,
                sinks: RefCell::default(),
                bundle: RefCell::default(),
                loaded: RefCell::default(),
                take: RefCell::default(),
                fetches: RefCell::default(),
                dev: options.dev,
                log: options.log,
            }),
            deadline,
            watchdog: options.watchdog,
        };
        vm.step(|ctx| {
            install(ctx, &vm.state)?;
            ctx.eval_with_options::<(), _>(web::CORE, script("krate:core"))?;
            let lazy: HashMap<_, _> = FEATURES
                .iter()
                .map(|f| (f.name, f.globals.to_vec()))
                .collect();
            let lazy = serde_json::to_string(&lazy).unwrap_or_default();
            ctx.eval_with_options::<(), _>(
                format!("globalThis[Symbol.for('krate.web')].lazy({lazy})"),
                script("krate:lazy"),
            )?;
            ctx.eval_with_options::<(), _>(HOST, script(HOST_SCRIPT))?;
            let env = serde_json::to_string(&options.env).unwrap_or_default();
            ctx.eval_with_options::<(), _>(
                format!("globalThis.process={{env:{env}}}"),
                script("krate:env"),
            )
        })
        .map_err(|(message, stack)| format!("starting the host runtime: {message}\n{stack}"))?;
        Ok(vm)
    }

    /// Runs one synchronous step and the microtasks it leaves.
    fn step<T>(&self, f: impl for<'js> FnOnce(&Ctx<'js>) -> Js<T>) -> Result<T, (String, String)> {
        self.deadline.set(Some(Instant::now() + self.watchdog));
        let result = self.context.with(|ctx| {
            let result = f(&ctx).map_err(|_| caught(&ctx));
            // A job that throws has nobody to tell; its promise is rejected.
            while ctx.drain_jobs().is_err() {}
            result
        });
        self.deadline.set(None);
        result
    }

    /// Calls one of the functions host.js defines.
    fn hook<'a, T>(
        &self,
        name: &str,
        call: impl FnOnce(&Function<'_>) -> Js<T> + 'a,
    ) -> Result<T, (String, String)> {
        self.step(|ctx| call(&ctx.globals().get::<_, Function>(name)?))
    }

    fn report(&self, what: &str, result: Result<(), (String, String)>) {
        if let Err((message, _)) = result {
            (self.state.log)(&format!("host: {what}: {message}"));
        }
    }

    /// Runs due timers and returns how long until the next one.
    fn timers(&self, idle: &mut Idle) -> Option<Duration> {
        for _ in 0..TIMER_TURNS {
            let ms: f64 = match self.hook("__krate_timers_next", |f| f.call(())) {
                Ok(ms) => ms,
                Err((message, _)) => {
                    (self.state.log)(&format!("host: timers: {message}"));
                    return None;
                }
            };
            if ms < 0.0 {
                return None;
            }
            if ms > 0.0 {
                return Some(Duration::from_secs_f64(ms / 1000.0));
            }
            idle.timer();
            let ran = self.hook("__krate_timers_run", |f| f.call::<_, Value>(()).map(drop));
            self.report("timers", ran);
        }
        Some(Duration::ZERO)
    }

    /// The loop of the VM thread.
    pub fn run(self, queue: &Receiver<Job>) {
        // Starting leaves garbage too.
        let mut idle = Idle::default();
        idle.job();
        loop {
            let timer = self.timers(&mut idle);
            let wait = [timer, idle.wait()].into_iter().flatten().min();
            let job = match wait {
                None => queue.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(wait) => queue.recv_timeout(wait),
            };
            match job {
                Ok(Job::Close) | Err(RecvTimeoutError::Disconnected) => return,
                // Nobody waits for the VM now.
                Err(RecvTimeoutError::Timeout) => match idle.due(Instant::now()) {
                    Some(Clean::All) => {
                        self.runtime.run_gc();
                        krate_native_platform::memstat::trim();
                    }
                    Some(Clean::Heap) => krate_native_platform::memstat::trim(),
                    None => {}
                },
                Ok(job) => {
                    self.handle(job);
                    idle.job();
                }
            }
        }
    }

    fn handle(&self, job: Job) {
        let state = &self.state;
        match job {
            Job::Load {
                source,
                map,
                name,
                done,
            } => drop(done.send(self.load(source, map, name))),
            Job::Invoke {
                call,
                id,
                args,
                window,
                stream,
                to,
            } => {
                let mut sink = Sink::new(if stream {
                    Target::Stream(to)
                } else {
                    Target::Call(to)
                });
                sink.given = args.blobs().to_vec();
                state.sinks.borrow_mut().insert(call, sink);
                let ran = self.hook("__kh_invoke", |f| {
                    f.call::<_, Value>((call, &*id, args.json(), &*window))
                        .map(drop)
                });
                self.fail_call(call, ran);
            }
            Job::Pull(call) => {
                let ran = self.hook("__kh_pull", |f| f.call::<_, Value>((call,)).map(drop));
                self.fail_call(call, ran);
            }
            Job::Cancel(call) => {
                state.sinks.borrow_mut().remove(&call);
                let ran = self.hook("__kh_cancel", |f| f.call::<_, Value>((call,)).map(drop));
                self.report("canceling a call", ran);
            }
            Job::Subscribe { call, id, to } => {
                let sink = Sink::new(Target::Signal(to));
                state.sinks.borrow_mut().insert(call, sink);
                let error = self
                    .hook("__kh_subscribe", |f| f.call::<_, String>((call, &*id)))
                    .unwrap_or_else(|(message, _)| message);
                if !error.is_empty() {
                    (state.log)(&format!("host: subscribing to the signal {id}: {error}"));
                    state.sinks.borrow_mut().remove(&call);
                }
            }
            Job::Unsubscribe(call) => {
                state.sinks.borrow_mut().remove(&call);
                let ran = self.hook("__kh_unsubscribe", |f| {
                    f.call::<_, Value>((call,)).map(drop)
                });
                self.report("unsubscribing", ran);
            }
            Job::Answer(call, outcome) => self.answer(call, outcome),
            Job::Fetched(id, result) => {
                if state.fetches.borrow_mut().remove(&id).is_none() {
                    return;
                }
                let (head, error) = match result {
                    Ok((head, body)) => {
                        *state.take.borrow_mut() = body;
                        (head, String::new())
                    }
                    Err(e) => (String::new(), e),
                };
                let ran = self.step(|ctx| {
                    let web: Object = ctx.eval("globalThis[Symbol.for('krate.web')]")?;
                    let done: Function = web.get("fetchDone")?;
                    done.call::<_, Value>((id, head, error)).map(drop)
                });
                state.take.borrow_mut().clear();
                self.report("delivering a response", ran);
            }
            Job::Close => {}
        }
    }

    /// Fails a call whose start threw outside the host code.
    fn fail_call(&self, call: i64, ran: Result<(), (String, String)>) {
        if let Err((message, _)) = ran {
            settle(
                &self.state,
                call,
                Outcome::Fail(HostError::internal(message)),
            );
        }
    }

    /// Hands an answer to the host code that asked for it.
    fn answer(&self, call: i64, outcome: Outcome) {
        let (kind, text, blobs) = match &outcome {
            Outcome::Value(v) => (0, v.json().to_owned(), v.blobs().to_vec()),
            Outcome::Fail(e) => {
                let mut info = serde_json::json!({"code": e.code, "message": e.message});
                if let Some(data) = &e.data {
                    info["data"] = data.clone();
                }
                (1, info.to_string(), Vec::new())
            }
            Outcome::End => (2, String::new(), Vec::new()),
        };
        match self.state.sinks.borrow_mut().get_mut(&call) {
            Some(sink) => sink.given = blobs,
            None => return,
        }
        let ran = self.hook("__kh_bdone", |f| {
            f.call::<_, Value>((call, kind, text)).map(drop)
        });
        if let Some(sink) = self.state.sinks.borrow_mut().get_mut(&call) {
            sink.given.clear();
        }
        self.report("delivering an answer", ran);
    }

    fn load(&self, source: String, map: Option<Vec<u8>>, name: String) -> Result<Listing, String> {
        let map = map.map(|m| SourceMap::parse(&m)).transpose()?;
        let end = |ok: bool| self.hook("__kh_load_end", |f| f.call::<_, Value>((ok,)).map(drop));
        let plain = |(message, _): (String, String)| message;
        self.hook("__kh_load_begin", |f| f.call::<_, Value>(()).map(drop))
            .map_err(plain)?;
        let before = self.state.bundle.replace(Bundle { name, map });
        let ran = self.step(|ctx| {
            ctx.eval_with_options::<Value, _>(source, script(BUNDLE))
                .map(drop)
        });
        if let Err((message, stack)) = ran {
            let stack = map_stack(&self.state.bundle.borrow(), &stack);
            // The old code goes on, so its positions count again.
            let failed = self.state.bundle.replace(before);
            self.report("restoring the old code", end(false));
            let mut text = format!("loading {}: {message}", failed.name);
            if !stack.is_empty() {
                text = format!("{text}\n{stack}");
            }
            return Err(text);
        }
        end(true).map_err(plain)?;
        let list: String = self.hook("__kh_list", |f| f.call(())).map_err(plain)?;
        serde_json::from_str(&list).map_err(|e| format!("reading the registry: {e}"))
    }
}

/// Delivers what JavaScript settled.
fn settle(state: &State, call: i64, outcome: Outcome) {
    let mut sinks = state.sinks.borrow_mut();
    let Some(sink) = sinks.get(&call) else { return };
    match &sink.target {
        Target::Signal(to) => match outcome {
            Outcome::Value(v) => drop(to.send_replace(Some(v))),
            Outcome::Fail(e) => (state.log)(&format!("host: a signal value was dropped: {e}")),
            Outcome::End => {}
        },
        Target::Call(to) | Target::Stream(to) => {
            let more = matches!(
                (&sink.target, &outcome),
                (Target::Stream(_), Outcome::Value(_))
            );
            let _ = to.send(outcome);
            if !more {
                sinks.remove(&call);
            }
        }
        Target::Request(_) => {}
    }
}

/// Puts source positions into the frames of the bundle and drops those of
/// host.js.
fn map_stack(bundle: &Bundle, stack: &str) -> String {
    let mut out = Vec::new();
    for line in stack.trim_end().lines() {
        if line.contains(HOST_SCRIPT) {
            continue;
        }
        let Some((before, after)) = line.split_once(&format!("{BUNDLE}:")) else {
            out.push(line.to_owned());
            continue;
        };
        let position = after.trim_end_matches(')');
        let close = &after[position.len()..];
        let mut numbers = position.split(':').map(|n| n.parse::<usize>().unwrap_or(1));
        let (row, column) = (numbers.next().unwrap_or(1), numbers.next().unwrap_or(1));
        let place = match bundle.map.as_ref().and_then(|m| m.find(row, column)) {
            Some((file, row, column)) => format!("{file}:{row}:{column}"),
            None => format!("{}:{row}:{column}", bundle.name),
        };
        out.push(format!("{before}{place}{close}"));
    }
    out.join("\n")
}

/// Where the first frame of the app's own code is.
fn first_place(stack: &str) -> Option<&str> {
    stack
        .lines()
        .filter(|l| !l.contains(OWN) && !l.contains("(native)"))
        .find_map(|l| {
            let place = l.trim().trim_start_matches("at ").trim_end_matches(')');
            let place = place.rsplit(['(', ' ']).next()?;
            place.contains(':').then_some(place)
        })
}

/// Makes the error a page sees from what host.js reports.
fn error_from(state: &State, json: &str) -> HostError {
    #[derive(Deserialize)]
    #[serde(default)]
    struct Info {
        code: String,
        message: String,
        stack: String,
        data: Option<serde_json::Value>,
    }
    impl Default for Info {
        fn default() -> Self {
            Self {
                code: "internal".into(),
                message: String::new(),
                stack: String::new(),
                data: None,
            }
        }
    }
    let info: Info = serde_json::from_str(json).unwrap_or_else(|_| Info {
        message: format!("undecodable error from host code: {json}"),
        ..Info::default()
    });
    let stack = map_stack(&state.bundle.borrow(), &info.stack);
    let unexpected = info.code == "internal";
    let mut e = HostError::new(info.code, info.message);
    if unexpected {
        if let Some(place) = first_place(&stack) {
            e.message = format!("{} (at {place})", e.message);
        }
        (state.log)(&format!("krate host: {}\n{stack}", e.message));
    }
    e.data = info.data.or_else(|| {
        ((unexpected || state.dev) && !stack.is_empty())
            .then(|| serde_json::json!({ "stack": stack }))
    });
    e
}

/// Evaluates a Web API module and those it needs.
fn load_feature(ctx: &Ctx, state: &State, name: &str) -> Result<(), String> {
    let feature = FEATURES
        .iter()
        .find(|f| f.name == name)
        .ok_or_else(|| format!("unknown web API feature {name:?}"))?;
    if !state.loaded.borrow_mut().insert(feature.name) {
        return Ok(());
    }
    let run = || {
        for needed in feature.requires {
            load_feature(ctx, state, needed)?;
        }
        ctx.eval_with_options::<(), _>(feature.source, script(&format!("{OWN}{name}")))
            .map_err(|_| caught(ctx).0)
    };
    run().inspect_err(|_| {
        state.loaded.borrow_mut().remove(feature.name);
    })
}

/// Defines the functions the scripts call.
fn install<'js>(ctx: &Ctx<'js>, state: &Rc<State>) -> Js<()> {
    let g = ctx.globals();
    macro_rules! define {
        ($name:literal, $f:expr) => {
            g.set($name, Function::new(ctx.clone(), $f)?)?
        };
    }
    // Bytes cross as array buffers, not as base64 text.
    g.set("__krate_bin", true)?;

    let s = state.clone();
    define!(
        "__krate_load_feature",
        move |ctx: Ctx<'js>, name: String| {
            load_feature(&ctx, &s, &name).err().unwrap_or_default()
        }
    );
    for (name, label) in [
        ("console_log", ""),
        ("console_warn", "WARN: "),
        ("console_error", "ERROR: "),
    ] {
        let s = state.clone();
        let print = move |line: String| (s.log)(&format!("[host] {label}{line}"));
        g.set(name, Function::new(ctx.clone(), print)?)?;
    }
    let started = Instant::now();
    define!("__krateClock", move || started.elapsed().as_secs_f64()
        * 1000.0);

    install_web(ctx, state)?;

    // Values in and out of calls.
    let s = state.clone();
    define!("__kh_blob", move |ctx: Ctx<'js>, call: i64, i: usize| {
        let blob = s
            .sinks
            .borrow()
            .get(&call)
            .and_then(|sink| sink.given.get(i).cloned());
        buffer(
            ctx,
            blob.ok_or_else(|| format!("no blob {i} for call {call}")),
        )
    });
    let s = state.clone();
    define!(
        "__kh_out_blob",
        move |call: i64, data: TypedArray<'js, u8>| {
            if let Some(sink) = s.sinks.borrow_mut().get_mut(&call) {
                sink.taken.push(bytes_of(&data));
            }
            // host() takes undefined for a failure.
            ""
        }
    );
    let s = state.clone();
    define!("__kh_settle", move |call: i64, kind: i32, text: String| {
        let outcome = match kind {
            0 => {
                let taken = s
                    .sinks
                    .borrow_mut()
                    .get_mut(&call)
                    .map(|sink| std::mem::take(&mut sink.taken));
                Outcome::Value(Payload::new(text, taken.unwrap_or_default()))
            }
            1 => Outcome::Fail(error_from(&s, &text)),
            _ => Outcome::End,
        };
        settle(&s, call, outcome);
    });

    // Requests of the host code to the SDK.
    let s = state.clone();
    define!("__kh_bnew", move || {
        let call = s.shared.next.fetch_add(1, Ordering::Relaxed);
        s.sinks
            .borrow_mut()
            .insert(call, Sink::new(Target::Request(None)));
        call
    });
    let s = state.clone();
    define!("__kh_bfree", move |call: i64| {
        let gone = s.sinks.borrow_mut().remove(&call);
        drop(gone);
    });
    let s = state.clone();
    define!("__kh_bcall", move |call: i64,
                                op: i32,
                                id: String,
                                json: String| {
        if op == 3 {
            let gone = s.sinks.borrow_mut().remove(&call);
            drop(gone);
            return;
        }
        if let Some(sink) = s.sinks.borrow_mut().get_mut(&call) {
            let args = Payload::new(json, std::mem::take(&mut sink.taken));
            let work = request(s.shared.registry.clone(), op, id, args, {
                let jobs = s.shared.jobs.clone();
                move |outcome| drop(jobs.send(Job::Answer(call, outcome)))
            });
            let task = s.shared.runtime.spawn(work);
            sink.target = Target::Request(Some(Task(task.abort_handle())));
        }
    });
    Ok(())
}

/// Answers one request of the host code. `reply` never blocks.
async fn request(
    registry: Weak<Registry>,
    op: i32,
    id: String,
    args: Payload,
    reply: impl Fn(Outcome) + Send + Sync,
) {
    let fail = |e| reply(Outcome::Fail(e));
    let Some(registry) = registry.upgrade() else {
        return fail(HostError::new("unavailable", "the app is quitting"));
    };
    if op == 0 {
        return match registry.invoke(CallCtx::default(), &id, args).await {
            Ok(v) => reply(Outcome::Value(v)),
            Err(e) => fail(e),
        };
    }
    match registry.find(&id, Caller::Trusted) {
        Ok(Some(Export::Stream(f))) if op == 1 => {
            let (to, mut values) = Emitter::channel();
            let producer = crate::scheme::guard(f(CallCtx::default(), args, to));
            let forward = async {
                while let Some(v) = values.recv().await {
                    reply(Outcome::Value(v));
                }
            };
            let (ended, ()) = tokio::join!(producer, forward);
            match ended {
                Ok(Ok(())) => reply(Outcome::End),
                Ok(Err(e)) => fail(e),
                Err(p) => fail(p.into_error(true)),
            }
        }
        Ok(Some(Export::Signal(f))) if op == 2 => {
            let mut values = f();
            loop {
                let value = values.borrow_and_update().clone();
                if let Some(v) = value {
                    reply(Outcome::Value(v));
                }
                if values.changed().await.is_err() {
                    return;
                }
            }
        }
        Ok(_) => {
            let kind = if op == 1 { "stream" } else { "signal" };
            fail(HostError::not_found(format!("no such {kind} {id:?}")));
        }
        Err(e) => fail(e),
    }
}

/// An array buffer for JavaScript, or an exception.
fn buffer<'js>(ctx: Ctx<'js>, data: Result<impl Into<Vec<u8>>, String>) -> Js<ArrayBuffer<'js>> {
    match data {
        Ok(data) => ArrayBuffer::new(ctx, data.into()),
        Err(e) => throw(&ctx, &e),
    }
}

/// The functions behind the Web API modules.
fn install_web<'js>(ctx: &Ctx<'js>, state: &Rc<State>) -> Js<()> {
    type Data<'a> = TypedArray<'a, u8>;
    let g = ctx.globals();
    macro_rules! define {
        ($name:literal, $f:expr) => {
            g.set($name, Function::new(ctx.clone(), $f)?)?
        };
    }
    define!("__go_url_parse", |url: String, base: Opt<String>| {
        web::parse_url(&url, base.0.as_deref().unwrap_or_default())
    });
    define!("__go_random", |ctx: Ctx<'js>, n: usize| buffer(
        ctx,
        web::random(n)
    ));
    define!("__go_digest", |ctx: Ctx<'js>,
                            name: String,
                            data: Data<'js>| {
        buffer(ctx, web::hash(&name, &bytes_of(&data)))
    });
    define!("__go_hmac", |ctx: Ctx<'js>,
                          name: String,
                          key: Data<'js>,
                          data: Data<'js>| {
        buffer(ctx, web::sign(&name, &bytes_of(&key), &bytes_of(&data)))
    });
    define!("__go_pbkdf2", |ctx: Ctx<'js>,
                            name: String,
                            password: Data<'js>,
                            salt: Data<'js>,
                            rounds: u32,
                            n: usize| {
        let (password, salt) = (bytes_of(&password), bytes_of(&salt));
        buffer(ctx, web::derive(&name, &password, &salt, rounds, n))
    });
    let s = state.clone();
    define!("__go_take", move |ctx: Ctx<'js>| {
        buffer(ctx, Ok(std::mem::take(&mut *s.take.borrow_mut())))
    });
    let s = state.clone();
    define!(
        "__go_parse_multipart",
        move |kind: String, body: Data<'js>| {
            let (list, data) = web::parse_multipart(&kind, &bytes_of(&body));
            *s.take.borrow_mut() = data;
            list
        }
    );
    let s = state.clone();
    define!(
        "__go_fetch_async",
        move |id: i64, payload: String, body: Data<'js>| {
            let (jobs, body) = (s.shared.jobs.clone(), bytes_of(&body).to_vec());
            let task = s.shared.runtime.spawn(async move {
                // The request itself cannot be interrupted; its answer is
                // dropped when the script gave up on it.
                let done = tokio::task::spawn_blocking(move || web::fetch(&payload, body));
                let result = done.await.unwrap_or_else(|e| Err(e.to_string()));
                let _ = jobs.send(Job::Fetched(id, result));
            });
            s.fetches.borrow_mut().insert(id, Task(task.abort_handle()));
            ""
        }
    );
    let s = state.clone();
    define!("__go_fetch_cancel", move |id: i64| {
        let gone = s.fetches.borrow_mut().remove(&id);
        drop(gone);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaning_waits_for_a_quiet_host() {
        let mut idle = Idle::default();
        let never = idle.due(Instant::now() + STEADY * 9);
        assert_eq!((idle.wait(), never), (None, None));
        idle.job();
        let now = idle.call.expect("a call");
        assert_eq!(idle.due(now), None);
        assert_eq!(idle.due(now + QUIET * 2), Some(Clean::All));
        assert_eq!(idle.wait(), None, "one time is enough");
        // Timers do not keep a host awake, and clean up less often.
        idle.timer();
        assert_eq!(idle.due(now + QUIET * 2), None);
        assert_eq!(idle.due(now + STEADY * 2), Some(Clean::All));
        // Work that never stops.
        idle = Idle {
            since: Some(now),
            call: Some(now + STEADY),
        };
        assert_eq!(idle.due(now + STEADY), Some(Clean::Heap));
    }
}
