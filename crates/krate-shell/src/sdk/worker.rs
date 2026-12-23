//! Background processes of the app, which are declared in `app.json` and
//! started by name.
//!
//! Each instance has a task that starts its process again when it ends, as
//! far as the policy of the worker goes.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::{Payload, Value};
use krate_native_proto::worker::{RestartPolicy, WorkerSpec, validate_env};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};
use tokio::time::Instant;

use super::port::{Ports, WORKER};
use super::{encode, func, stream};
use crate::child::Exit;
use crate::registry::{Emitter, Registration};
use crate::shell::log;

/// What a worker serves to get its messages.
pub const MESSAGE: &str = "__worker.message";

const DEFAULT_RESTARTS: i64 = 5;
const DEFAULT_BACKOFF: Duration = Duration::from_millis(200);
const MAX_BACKOFF: Duration = Duration::from_secs(10);
/// A process that ran this long starts the count of restarts again.
const STABLE: Duration = Duration::from_secs(30);

/// A listener this far behind loses the oldest events.
const QUEUE: usize = 512;
/// Events of an instance kept for the first who asks about it: a page opens
/// its stream after the start has returned, and the worker may be quicker.
const KEEP: usize = 256;
const KEEP_BYTES: usize = 4 << 20;

/// One start of a worker.
#[derive(Debug, Clone)]
pub struct Order {
    pub id: String,
    pub spec: WorkerSpec,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

impl Order {
    /// The name permissions and ports know it by.
    pub fn owner(&self) -> String {
        format!("{WORKER}{}", self.id)
    }
}

/// A process that runs. Dropping it frees what it had.
pub trait Process: Send + Sync + 'static {
    fn pid(&self) -> u32;
    /// Hands it a message, as the arguments of [`MESSAGE`].
    fn post(&self, args: Payload) -> impl Future<Output = HostResult<()>> + Send;
    /// Resolves when it has ended, also when that was long ago.
    fn exited(&self) -> impl Future<Output = Exit> + Send;
    /// Asks it to exit, and ends it if it does not.
    fn stop(&self) -> impl Future<Output = ()> + Send;
}

pub trait Runner: Send + Sync + 'static {
    type Process: Process;
    /// Returns when the process is ready for messages.
    fn start(&self, order: &Order) -> impl Future<Output = Result<Self::Process, String>> + Send;
}

/// What to do about a process that ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Stopped,
    /// It ended too often.
    Failed,
    Again {
        after: Duration,
        /// How many restarts in a row this makes.
        streak: i64,
    },
}

fn next(policy: &RestartPolicy, failed: bool, ran: Duration, streak: i64) -> Next {
    let again = match policy.policy.as_str() {
        "always" => true,
        "onFailure" => failed,
        _ => false,
    };
    if !again {
        return Next::Stopped;
    }
    let streak = if ran >= STABLE { 0 } else { streak };
    let max = match policy.max {
        0 => DEFAULT_RESTARTS,
        max => max,
    };
    if streak >= max {
        return Next::Failed;
    }
    let first = match u64::try_from(policy.backoff_ms) {
        Ok(ms) if ms > 0 => Duration::from_millis(ms),
        _ => DEFAULT_BACKOFF,
    };
    let doubled = u32::try_from(streak).ok().and_then(|n| 2u32.checked_pow(n));
    let after = first.saturating_mul(doubled.unwrap_or(u32::MAX));
    Next::Again {
        after: after.min(MAX_BACKOFF),
        streak: streak + 1,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum State {
    Starting,
    Running,
    Restarting,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Info {
    id: String,
    name: String,
    state: State,
    /// 0 when no process runs.
    pid: u32,
    restarts: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    #[serde(skip_serializing_if = "String::is_empty")]
    error: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum EventKind {
    Started,
    Exit,
    Crash,
    Restarting,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    kind: EventKind,
    id: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    #[serde(skip_serializing_if = "String::is_empty")]
    error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    attempt: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delay_ms: Option<u64>,
}

/// The events nobody has asked for yet.
#[derive(Default)]
struct Backlog {
    events: VecDeque<Payload>,
    bytes: usize,
}

fn size(event: &Payload) -> usize {
    event.json().len() + event.blobs().iter().map(|b| b.len()).sum::<usize>()
}

impl Backlog {
    fn add(&mut self, event: Payload) {
        self.bytes += size(&event);
        self.events.push_back(event);
        while self.events.len() > KEEP || (self.bytes > KEEP_BYTES && self.events.len() > 1) {
            let old = self.events.pop_front();
            self.bytes -= old.as_ref().map_or(0, size);
        }
    }
}

struct Instance<P> {
    info: Info,
    process: Option<Arc<P>>,
    /// `None` once somebody has asked for the events.
    backlog: Option<Backlog>,
    stop: watch::Sender<bool>,
    /// Closed when it has ended for good.
    ended: watch::Receiver<()>,
}

/// Waits for the wish to stop, which also comes when nobody can wish any more.
async fn asked(stopping: &mut watch::Receiver<bool>) {
    let _ = stopping.wait_for(|s| *s).await;
}

struct Table<P> {
    last: u64,
    /// By the number in their id. Those that ended stay in the list.
    all: BTreeMap<u64, Instance<P>>,
}

pub struct Workers<R: Runner> {
    specs: BTreeMap<String, WorkerSpec>,
    ports: Arc<Ports>,
    runner: OnceLock<R>,
    table: Mutex<Table<R::Process>>,
    /// Of the instance with this number.
    events: broadcast::Sender<(u64, Payload)>,
}

fn number(id: &str) -> Option<u64> {
    id.strip_prefix('w')?.parse().ok()
}

fn missing(id: &str) -> HostError {
    HostError::not_found(format!("no worker instance {id:?}"))
}

impl<R: Runner> Workers<R> {
    pub fn new(specs: &[WorkerSpec], ports: &Arc<Ports>) -> Arc<Self> {
        Arc::new(Self {
            specs: specs.iter().map(|s| (s.name.clone(), s.clone())).collect(),
            ports: ports.clone(),
            runner: OnceLock::new(),
            table: Mutex::new(Table {
                last: 0,
                all: BTreeMap::new(),
            }),
            events: broadcast::channel(QUEUE).0,
        })
    }

    /// What starts the processes. Workers are part of the SDK, which exists
    /// before whatever runs programs.
    pub fn run_with(&self, runner: R) {
        // A process has one app.
        let _ = self.runner.set(runner);
    }

    pub fn declared(&self) -> bool {
        !self.specs.is_empty()
    }

    fn table(&self) -> MutexGuard<'_, Table<R::Process>> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts what the app wants from the beginning.
    pub fn autostart(self: &Arc<Self>) {
        for spec in self.specs.values().filter(|s| s.autostart) {
            let (workers, name) = (self.clone(), spec.name.clone());
            // The runner has logged a failure.
            tokio::spawn(async move {
                let _ = workers.start(&name, Vec::new(), BTreeMap::new()).await;
            });
        }
    }

    /// Tells an event to all who listen, in the order things happened.
    fn tell(&self, n: u64, event: Payload) {
        let mut table = self.table();
        if let Some(i) = table.all.get_mut(&n)
            && let Some(backlog) = &mut i.backlog
        {
            backlog.add(event.clone());
        }
        // Nobody listening is fine.
        let _ = self.events.send((n, event));
    }

    fn happened(&self, n: u64, order: &Order, kind: EventKind, change: impl FnOnce(&mut Event)) {
        let mut event = Event {
            kind,
            id: order.id.clone(),
            name: order.spec.name.clone(),
            pid: None,
            exit_code: None,
            error: String::new(),
            attempt: None,
            delay_ms: None,
        };
        change(&mut event);
        if let Ok(event) = Payload::encode(&event) {
            self.tell(n, event);
        }
    }

    fn change(&self, n: u64, f: impl FnOnce(&mut Instance<R::Process>)) {
        if let Some(i) = self.table().all.get_mut(&n) {
            f(i);
        }
    }

    async fn launch(&self, order: &Order) -> Result<R::Process, String> {
        let runner = self.runner.get().ok_or("the app is still starting")?;
        let started = runner.start(order).await;
        if let Err(e) = &started {
            log(format_args!(
                "the {} worker failed to start: {e}",
                order.spec.name
            ));
        }
        started
    }

    /// Starts an instance and returns its id when it is ready.
    async fn start(
        self: &Arc<Self>,
        name: &str,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    ) -> HostResult<String> {
        let spec = self.specs.get(name).ok_or_else(|| {
            HostError::not_found(format!(
                "no worker {name:?} is declared (declare it in native.workers)"
            ))
        })?;
        validate_env(&env).map_err(|e| HostError::bad_args(format!("worker {name:?}: {e}")))?;
        let (stop, stopping) = watch::channel(false);
        let (end, ended) = watch::channel(());
        let (n, order) = {
            let mut table = self.table();
            table.last += 1;
            let n = table.last;
            let id = format!("w{n}");
            let instance = Instance {
                info: Info {
                    id: id.clone(),
                    name: name.to_owned(),
                    state: State::Starting,
                    pid: 0,
                    restarts: 0,
                    exit_code: None,
                    error: String::new(),
                },
                process: None,
                backlog: Some(Backlog::default()),
                stop,
                ended,
            };
            table.all.insert(n, instance);
            let order = Order {
                id,
                spec: spec.clone(),
                args,
                env,
            };
            (n, order)
        };
        self.ports.admit_worker(&order.owner());
        // A task of its own: a page that goes away does not leave a process
        // that nobody looks after.
        let (workers, id) = (self.clone(), order.id.clone());
        let started = tokio::spawn(async move {
            match workers.launch(&order).await {
                Ok(process) => {
                    let process = Arc::new(process);
                    workers.running(n, &order, &process);
                    tokio::spawn(async move {
                        workers.look_after(n, &order, process, stopping).await;
                        drop(end);
                    });
                    Ok(())
                }
                Err(e) => {
                    workers.table().all.remove(&n);
                    workers.ports.drop_owner(&order.owner());
                    Err(e)
                }
            }
        });
        match started.await {
            Ok(Ok(())) => Ok(id),
            Ok(Err(e)) => Err(HostError::new(
                "start_failed",
                format!("worker {name:?}: {e}"),
            )),
            Err(e) => Err(HostError::internal(e.to_string())),
        }
    }

    fn running(&self, n: u64, order: &Order, process: &Arc<R::Process>) {
        let pid = process.pid();
        self.change(n, |i| {
            i.process = Some(process.clone());
            (i.info.state, i.info.pid) = (State::Running, pid);
        });
        self.happened(n, order, EventKind::Started, |e| e.pid = Some(pid));
    }

    /// Follows an instance until it has ended for good.
    async fn look_after(
        &self,
        n: u64,
        order: &Order,
        mut process: Arc<R::Process>,
        mut stopping: watch::Receiver<bool>,
    ) {
        let mut streak = 0;
        'process: loop {
            let started = Instant::now();
            let exit = tokio::select! {
                exit = process.exited() => exit,
                () = asked(&mut stopping) => {
                    process.stop().await;
                    process.exited().await
                }
            };
            let (pid, code) = (process.pid(), exit.code);
            drop(process);
            self.change(n, |i| {
                i.process = None;
                (i.info.pid, i.info.exit_code) = (0, Some(code));
            });
            let requested = *stopping.borrow();
            let failed = !requested && code != 0;
            let kind = if failed {
                EventKind::Crash
            } else {
                EventKind::Exit
            };
            self.happened(n, order, kind, |e| {
                (e.pid, e.exit_code) = (Some(pid), Some(code));
            });
            let mut then = if requested {
                Next::Stopped
            } else {
                next(&order.spec.restart, failed, started.elapsed(), streak)
            };
            let mut error = String::new();
            // Until a process runs again.
            loop {
                let (state, kind) = match then {
                    Next::Again { after, streak: s } => {
                        streak = s;
                        let mut attempt = 0;
                        self.change(n, |i| {
                            i.info.state = State::Restarting;
                            i.info.restarts += 1;
                            attempt = i.info.restarts;
                        });
                        self.happened(n, order, EventKind::Restarting, |e| {
                            (e.attempt, e.error) = (Some(attempt), std::mem::take(&mut error));
                            e.delay_ms = u64::try_from(after.as_millis()).ok();
                        });
                        let stopped = tokio::time::timeout(after, asked(&mut stopping));
                        if stopped.await.is_err() {
                            match self.launch(order).await {
                                Ok(p) => {
                                    process = Arc::new(p);
                                    self.running(n, order, &process);
                                    continue 'process;
                                }
                                Err(e) => {
                                    self.change(n, |i| i.info.error.clone_from(&e));
                                    error = e;
                                    then = next(&order.spec.restart, true, Duration::ZERO, streak);
                                    if then == Next::Stopped {
                                        then = Next::Failed;
                                    }
                                    continue;
                                }
                            }
                        }
                        (State::Stopped, EventKind::Stopped)
                    }
                    Next::Stopped => (State::Stopped, EventKind::Stopped),
                    Next::Failed => (State::Failed, EventKind::Failed),
                };
                self.change(n, |i| i.info.state = state);
                self.happened(n, order, kind, |e| {
                    (e.exit_code, e.error) = (Some(code), error);
                });
                self.ports.drop_owner(&order.owner());
                return;
            }
        }
    }

    /// Stops an instance and waits for its end.
    async fn stop(&self, id: &str) -> HostResult<()> {
        let mut ended = {
            let table = self.table();
            let instance = number(id).and_then(|n| table.all.get(&n));
            let instance = instance.ok_or_else(|| missing(id))?;
            instance.stop.send_replace(true);
            instance.ended.clone()
        };
        // Its task drops the other end.
        while ended.changed().await.is_ok() {}
        Ok(())
    }

    pub async fn stop_all(&self) {
        let all: Vec<_> = {
            let table = self.table();
            let all = table.all.values();
            all.map(|i| {
                i.stop.send_replace(true);
                i.ended.clone()
            })
            .collect()
        };
        for mut ended in all {
            while ended.changed().await.is_ok() {}
        }
    }

    async fn post(&self, id: &str, message: Value) -> HostResult<()> {
        let args = Payload::from_value(&Value::Array(vec![message]))
            .map_err(|e| HostError::bad_args(format!("krate/worker.post: {e}")))?;
        let process = {
            let table = self.table();
            let instance = number(id).and_then(|n| table.all.get(&n));
            let instance = instance.ok_or_else(|| missing(id))?;
            instance.process.clone().ok_or_else(|| {
                let state = encode(&instance.info.state)
                    .map(|s| s.json().trim_matches('"').to_owned())
                    .unwrap_or_default();
                HostError::new("not_running", format!("worker {id} is {state}"))
            })?
        };
        process.post(args).await
    }

    /// Tells a message of a worker.
    fn said(&self, id: &str, message: Value) -> HostResult<()> {
        let n = number(id).ok_or_else(|| missing(id))?;
        let name = {
            let table = self.table();
            let instance = table.all.get(&n).ok_or_else(|| missing(id))?;
            instance.info.name.clone()
        };
        let text = |s: &str| Value::String(s.to_owned());
        let event = Value::Object(vec![
            ("kind".into(), text("message")),
            ("id".into(), text(id)),
            ("name".into(), text(&name)),
            ("data".into(), message),
        ]);
        let event = Payload::from_value(&event)
            .map_err(|e| HostError::bad_args(format!("krate/worker.emit: {e}")))?;
        self.tell(n, event);
        Ok(())
    }

    /// The events of one instance, or of all without an id.
    async fn follow(&self, id: Option<String>, out: Emitter) -> HostResult<()> {
        let only = id.filter(|id| !id.is_empty()).map(|id| number(&id));
        let (kept, mut live) = {
            // Under the lock, so that no event comes twice or not at all.
            let mut table = self.table();
            let instance = only.flatten().and_then(|n| table.all.get_mut(&n));
            let kept = instance.and_then(|i| i.backlog.take());
            (kept.unwrap_or_default().events, self.events.subscribe())
        };
        for event in kept {
            out.send(event).await?;
        }
        loop {
            match live.recv().await {
                Ok((n, event)) if only.is_none_or(|only| only == Some(n)) => {
                    out.send(event).await?
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            }
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct StartOptions {
    args: Option<Vec<String>>,
    env: Option<HashMap<String, String>>,
}

pub fn area<R: Runner>(workers: &Arc<Workers<R>>) -> Vec<Registration> {
    let [specs, start, stop, list, post, emit, events] = [(); 7].map(|()| workers.clone());
    fn some<R: Runner>(workers: &Workers<R>) -> HostResult<()> {
        if workers.declared() {
            return Ok(());
        }
        Err(HostError::unsupported(
            "this app declares no workers (native.workers)",
        ))
    }
    vec![
        func("krate/worker.specs", move |_, args| {
            let workers = specs.clone();
            async move {
                args.done()?;
                encode(&workers.specs.values().collect::<Vec<_>>())
            }
        }),
        func("krate/worker.start", move |_, mut args| {
            let workers = start.clone();
            async move {
                let name: String = args.required("name")?;
                let o: StartOptions = args.optional("options")?.unwrap_or_default();
                args.done()?;
                some(&workers)?;
                let env = o.env.into_iter().flatten().collect();
                let id = workers.start(&name, o.args.unwrap_or_default(), env);
                encode(&id.await?)
            }
        }),
        func("krate/worker.stop", move |_, mut args| {
            let workers = stop.clone();
            async move {
                let id: String = args.required("id")?;
                args.done()?;
                some(&workers)?;
                workers.stop(&id).await?;
                Ok(Payload::null())
            }
        }),
        func("krate/worker.list", move |_, args| {
            let workers = list.clone();
            async move {
                args.done()?;
                let table = workers.table();
                encode(&table.all.values().map(|i| &i.info).collect::<Vec<_>>())
            }
        }),
        func("krate/worker.post", move |_, mut args| {
            let workers = post.clone();
            async move {
                let id: String = args.required("id")?;
                let message = args.value("data")?;
                args.done()?;
                some(&workers)?;
                workers.post(&id, message).await?;
                Ok(Payload::null())
            }
        }),
        func("krate/worker.emit", move |ctx, mut args| {
            let workers = emit.clone();
            async move {
                let id = ctx.window.strip_prefix(WORKER).ok_or_else(|| {
                    HostError::new("not_a_worker", "worker.emit is for worker processes")
                })?;
                let message = args.value("data")?;
                args.done()?;
                workers.said(id, message)?;
                Ok(Payload::null())
            }
        }),
        stream("krate/worker.events", move |_, mut args, out| {
            let workers = events.clone();
            async move {
                let id: Option<String> = args.optional("id")?;
                args.done()?;
                if !workers.declared() {
                    return Ok(());
                }
                workers.follow(id, out).await
            }
        }),
    ]
}

#[cfg(test)]
mod tests;
