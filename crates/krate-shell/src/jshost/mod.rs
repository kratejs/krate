//! Runs the TypeScript host code of an app, bundled by the build, in one
//! QuickJS VM that lives as long as the app.
//!
//! A thread of its own owns the VM. Everybody else sends it messages: calls,
//! timers that are due and finished requests all arrive in one queue, so the
//! VM needs no lock and a slow request never holds up another call. A caller
//! that goes away drops its future, and that aborts the JavaScript call.

mod sourcemap;
mod vm;
pub(crate) mod web;

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Weak, mpsc as std_mpsc};
use std::time::Duration;

use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;
use tokio::sync::{mpsc, oneshot, watch};

use crate::registry::{Ctx, Emitter, OPEN, Registration, Registry};

pub struct Options {
    pub memory_mb: usize,
    /// Bounds one synchronous step, so that an endless loop cannot freeze the
    /// app for ever. Waiting for a promise does not count.
    pub watchdog: Duration,
    /// Puts the stack in errors that carry no data of their own.
    pub dev: bool,
    /// Becomes `process.env`.
    pub env: HashMap<String, String>,
    /// Receives console output and errors nobody caught.
    pub log: Arc<dyn Fn(&str) + Send + Sync>,
}

/// The largest stack the VM may use. Its thread has a little more.
const STACK: usize = 2 << 20;

/// What a call, a stream or a request of the host code brought.
enum Outcome {
    Value(Payload),
    Fail(HostError),
    End,
}

/// What a bundle registered.
#[derive(Debug, Default, serde::Deserialize)]
struct Listing {
    funcs: Vec<String>,
    streams: Vec<String>,
    signals: Vec<String>,
}

type Watched = watch::Sender<Option<Payload>>;

enum Job {
    Load {
        source: String,
        map: Option<Vec<u8>>,
        name: String,
        done: oneshot::Sender<Result<Listing, String>>,
    },
    Invoke {
        call: i64,
        id: Arc<str>,
        args: Payload,
        window: Arc<str>,
        stream: bool,
        to: mpsc::UnboundedSender<Outcome>,
    },
    /// Asks a stream for its next value.
    Pull(i64),
    Cancel(i64),
    Subscribe {
        call: i64,
        id: Arc<str>,
        to: Watched,
    },
    Unsubscribe(i64),
    /// An answer to a request the host code made through `__krateHost`.
    Answer(i64, Outcome),
    Fetched(i64, Result<(String, Vec<u8>), String>),
    CollectGarbage,
    Close,
}

/// The running host. Dropping it ends the VM.
pub struct JsHost {
    jobs: Sender<Job>,
    next: Arc<AtomicI64>,
    runtime: tokio::runtime::Handle,
}

fn closed() -> HostError {
    HostError::internal("the host code is not running")
}

/// Cancels a call unless it was disarmed.
struct Running<'a> {
    host: &'a JsHost,
    call: i64,
    armed: bool,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.host.jobs.send(Job::Cancel(self.call));
        }
    }
}

impl JsHost {
    /// Starts the VM. `registry` answers the host code's own calls to the
    /// SDK, which no permission gates.
    pub fn start(
        options: Options,
        registry: Weak<Registry>,
        runtime: tokio::runtime::Handle,
    ) -> Result<Arc<Self>, String> {
        let (jobs, queue) = std_mpsc::channel();
        let next = Arc::new(AtomicI64::new(1));
        let (ready_tx, ready) = std_mpsc::channel();
        let shared = vm::Shared {
            jobs: jobs.clone(),
            next: next.clone(),
            runtime: runtime.clone(),
            registry,
        };
        std::thread::Builder::new()
            .name("krate-js-host".into())
            .stack_size(STACK + (512 << 10))
            .spawn(move || match vm::Vm::new(options, shared) {
                Ok(vm) => {
                    let _ = ready_tx.send(Ok(()));
                    vm.run(&queue);
                }
                Err(e) => drop(ready_tx.send(Err(e))),
            })
            .map_err(|e| format!("starting the host thread: {e}"))?;
        ready
            .recv()
            .unwrap_or_else(|_| Err("the host thread ended".into()))?;
        Ok(Arc::new(Self {
            jobs,
            next,
            runtime,
        }))
    }

    fn send(&self, job: Job) -> HostResult<()> {
        self.jobs.send(job).map_err(|_| closed())
    }

    fn id(&self) -> i64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    /// Evaluates a bundle and returns what it registered. A later bundle
    /// replaces the one before it: running calls finish with the old code,
    /// timers stop, and a signal that is still there keeps its value and its
    /// readers. A bundle that throws changes nothing.
    pub async fn load(
        self: &Arc<Self>,
        source: String,
        map: Option<Vec<u8>>,
        name: &str,
    ) -> Result<Vec<Registration>, String> {
        let (done, loaded) = oneshot::channel();
        let job = Job::Load {
            source,
            map,
            name: name.into(),
            done,
        };
        self.send(job).map_err(|e| e.message)?;
        let list = loaded
            .await
            .unwrap_or_else(|_| Err("the host code is not running".into()))?;
        let mut out = Vec::new();
        for id in list.funcs {
            let (host, name): (_, Arc<str>) = (self.clone(), id.as_str().into());
            out.push(Registration::func(id, OPEN, move |ctx, args| {
                let (host, name) = (host.clone(), name.clone());
                async move { host.call(name, ctx, args).await }
            }));
        }
        for id in list.streams {
            let (host, name): (_, Arc<str>) = (self.clone(), id.as_str().into());
            out.push(Registration::stream(id, OPEN, move |ctx, args, to| {
                let (host, name) = (host.clone(), name.clone());
                async move { host.stream(name, ctx, args, to).await }
            }));
        }
        for id in list.signals {
            let (host, name): (_, Arc<str>) = (self.clone(), id.as_str().into());
            out.push(Registration::signal(id, OPEN, move || {
                host.subscribe(name.clone())
            }));
        }
        Ok(out)
    }

    fn invoke(
        &self,
        id: Arc<str>,
        ctx: Ctx,
        args: Payload,
        stream: bool,
    ) -> HostResult<(Running<'_>, mpsc::UnboundedReceiver<Outcome>)> {
        let (to, outcomes) = mpsc::unbounded_channel();
        let call = self.id();
        self.send(Job::Invoke {
            call,
            id,
            args,
            window: ctx.window,
            stream,
            to,
        })?;
        let running = Running {
            host: self,
            call,
            armed: true,
        };
        Ok((running, outcomes))
    }

    async fn call(&self, id: Arc<str>, ctx: Ctx, args: Payload) -> HostResult<Payload> {
        let (mut running, mut outcomes) = self.invoke(id, ctx, args, false)?;
        let outcome = outcomes.recv().await;
        running.armed = false;
        match outcome {
            Some(Outcome::Value(v)) => Ok(v),
            Some(Outcome::Fail(e)) => Err(e),
            Some(Outcome::End) | None => Err(closed()),
        }
    }

    async fn stream(&self, id: Arc<str>, ctx: Ctx, args: Payload, to: Emitter) -> HostResult<()> {
        // However it ends, the iterator gets its return() call.
        let (running, mut outcomes) = self.invoke(id, ctx, args, true)?;
        loop {
            self.send(Job::Pull(running.call))?;
            match outcomes.recv().await {
                Some(Outcome::Value(v)) => to.send(v).await?,
                Some(Outcome::End) => return Ok(()),
                Some(Outcome::Fail(e)) => return Err(e),
                None => return Err(closed()),
            }
        }
    }

    fn subscribe(&self, id: Arc<str>) -> watch::Receiver<Option<Payload>> {
        let (to, values) = watch::channel(None);
        let call = self.id();
        let gone = to.clone();
        if self.send(Job::Subscribe { call, id, to }).is_ok() {
            let jobs = self.jobs.clone();
            self.runtime.spawn(async move {
                gone.closed().await;
                let _ = jobs.send(Job::Unsubscribe(call));
            });
        }
        values
    }

    /// Frees what the VM no longer uses. For when the app goes idle.
    pub fn collect_garbage(&self) {
        let _ = self.send(Job::CollectGarbage);
    }

    /// Ends the VM; calls that still run fail.
    pub fn close(&self) {
        let _ = self.send(Job::Close);
    }
}

impl Drop for JsHost {
    fn drop(&mut self) {
        self.close();
    }
}
