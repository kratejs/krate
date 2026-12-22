//! Ported from `sdk/worker/supervisor_test.go`.

use std::sync::atomic::{AtomicU32, Ordering};

use krate_native_proto::permission::PermissionTable;
use tokio::sync::mpsc;

use super::*;
use crate::windows::Windows;

/// Processes that end when the test says so.
#[derive(Default)]
struct Fake {
    ends: Mutex<Vec<watch::Sender<Option<i32>>>>,
    /// Refuses this many starts.
    refuse: AtomicU32,
}

struct FakeProcess {
    pid: u32,
    end: watch::Receiver<Option<i32>>,
    ask: watch::Sender<Option<i32>>,
}

impl Runner for Arc<Fake> {
    type Process = FakeProcess;

    async fn start(&self, _: &Order) -> Result<FakeProcess, String> {
        let less = |n: u32| n.checked_sub(1);
        let refused = self
            .refuse
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, less);
        if refused.is_ok() {
            return Err("cannot start".into());
        }
        let (ask, end) = watch::channel(None);
        let mut ends = self.ends.lock().expect("alive");
        ends.push(ask.clone());
        Ok(FakeProcess {
            pid: 100 + ends.len() as u32,
            end,
            ask,
        })
    }
}

impl Process for FakeProcess {
    fn pid(&self) -> u32 {
        self.pid
    }

    async fn post(&self, _: Payload) -> HostResult<()> {
        Ok(())
    }

    async fn exited(&self) -> Exit {
        let mut end = self.end.clone();
        let code = end.wait_for(Option::is_some).await.ok().and_then(|c| *c);
        Exit {
            code: code.unwrap_or(-1),
        }
    }

    async fn stop(&self) {
        self.ask.send_replace(Some(0));
    }
}

struct Rig {
    workers: Arc<Workers<Arc<Fake>>>,
    fake: Arc<Fake>,
}

fn rig(policy: &str, max: i64) -> Rig {
    let table: Arc<PermissionTable> = Arc::default();
    let ports = Ports::new(Windows::new(table.none()));
    let spec = WorkerSpec {
        name: "job".into(),
        runtime: "exec".into(),
        entry: "bin/job".into(),
        restart: RestartPolicy {
            policy: policy.into(),
            max,
            backoff_ms: 0,
        },
        ..WorkerSpec::default()
    };
    let workers = Workers::new(&[spec], &ports);
    let fake = Arc::new(Fake::default());
    workers.run_with(fake.clone());
    Rig { workers, fake }
}

impl Rig {
    async fn start(&self) -> String {
        let start = self.workers.start("job", Vec::new(), BTreeMap::new());
        start.await.expect("it starts")
    }

    fn end(&self, n: usize, code: i32) {
        self.fake.ends.lock().expect("alive")[n].send_replace(Some(code));
    }

    fn follow(&self, id: &str) -> mpsc::Receiver<Payload> {
        let (out, values) = Emitter::channel();
        let (workers, id) = (self.workers.clone(), id.to_owned());
        tokio::spawn(async move { workers.follow(Some(id), out).await });
        values
    }
}

async fn next_event(events: &mut mpsc::Receiver<Payload>) -> String {
    let event = events.recv().await.expect("open");
    let event: serde_json::Value = serde_json::from_str(event.json()).expect("json");
    let mut text = event["kind"].as_str().expect("a kind").to_owned();
    for key in ["exitCode", "attempt", "delayMs", "data", "error"] {
        if let Some(v) = event.get(key) {
            text += &format!(" {key}={v}");
        }
    }
    text
}

#[tokio::test(start_paused = true)]
async fn a_crash_starts_it_again() {
    let r = rig("onFailure", 2);
    let id = r.start().await;
    let mut events = r.follow(&id);
    assert_eq!(next_event(&mut events).await, "started", "from before");
    r.workers.said(&id, Value::Int(7)).expect("told");
    assert_eq!(next_event(&mut events).await, "message data=7");
    r.end(0, 2);
    assert_eq!(next_event(&mut events).await, "crash exitCode=2");
    let again = next_event(&mut events).await;
    assert_eq!(again, "restarting attempt=1 delayMs=200");
    assert_eq!(next_event(&mut events).await, "started");
    {
        let table = r.workers.table();
        let info = &table.all[&1].info;
        assert_eq!((info.state, info.pid), (State::Running, 102));
        assert_eq!((info.restarts, info.exit_code), (1, Some(2)));
    }
    // A start that fails counts too.
    r.fake.refuse.store(1, Ordering::Relaxed);
    r.end(1, 3);
    assert_eq!(next_event(&mut events).await, "crash exitCode=3");
    let again = next_event(&mut events).await;
    assert_eq!(again, "restarting attempt=2 delayMs=400");
    let failed = next_event(&mut events).await;
    assert_eq!(failed, "failed exitCode=3 error=\"cannot start\"");
    let message = r.workers.post(&id, Value::Null).await;
    let e = message.expect_err("gone");
    assert_eq!(
        (&*e.code, &*e.message),
        ("not_running", "worker w1 is failed")
    );
    r.workers.stop(&id).await.expect("stopped already");
}

#[tokio::test(start_paused = true)]
async fn a_stopped_worker_stays_so() {
    let r = rig("always", 0);
    let (first, second) = (r.start().await, r.start().await);
    r.workers.stop(&first).await.expect("stopped");
    let mut events = r.follow(&first);
    for want in ["started", "exit exitCode=0", "stopped exitCode=0"] {
        assert_eq!(next_event(&mut events).await, want);
    }
    // Also between two processes.
    r.end(1, 0);
    let mut events = r.follow(&second);
    for want in ["started", "exit exitCode=0"] {
        assert_eq!(next_event(&mut events).await, want);
    }
    r.workers.stop_all().await;
    assert_eq!(r.fake.ends.lock().expect("alive").len(), 2);
    assert_eq!(r.workers.table().all[&2].info.state, State::Stopped);
    let gone = r.workers.stop("w9").await.expect_err("none");
    assert_eq!(gone.code, "not_found");
}

#[tokio::test]
async fn a_start_that_fails_leaves_nothing() {
    let r = rig("always", 0);
    r.fake.refuse.store(1, Ordering::Relaxed);
    let start = |name: &'static str, env: BTreeMap<String, String>| {
        let workers = r.workers.clone();
        async move { workers.start(name, Vec::new(), env).await }
    };
    let e = start("job", BTreeMap::new()).await.expect_err("refused");
    assert_eq!(e.code, "start_failed");
    let e = start("other", BTreeMap::new()).await.expect_err("unknown");
    assert_eq!(e.code, "not_found");
    let env = BTreeMap::from([("NODE_OPTIONS".into(), "--require=/x.js".into())]);
    let e = start("job", env).await.expect_err("dangerous");
    assert_eq!(e.code, "bad_args");
    assert!(r.workers.table().all.is_empty());
    assert!(r.fake.ends.lock().expect("alive").is_empty());
}

#[test]
fn when_to_start_again() {
    let policy = |policy: &str, max, backoff_ms| RestartPolicy {
        policy: policy.into(),
        max,
        backoff_ms,
    };
    let short = Duration::from_secs(1);
    let again = |ms, streak| Next::Again {
        after: Duration::from_millis(ms),
        streak,
    };
    for (p, failed, ran, streak, want) in [
        (policy("", 0, 0), true, short, 0, Next::Stopped),
        (policy("onFailure", 0, 0), false, short, 0, Next::Stopped),
        (policy("onFailure", 0, 0), true, short, 4, again(3200, 5)),
        (policy("onFailure", 0, 0), true, short, 5, Next::Failed),
        (policy("always", 0, 0), false, STABLE, 5, again(200, 1)),
        (policy("always", 99, 1), false, short, 3, again(8, 4)),
        (policy("always", 99, 1), false, short, 60, again(10_000, 61)),
    ] {
        assert_eq!(next(&p, failed, ran, streak), want, "{p:?} {streak}");
    }
}

#[test]
fn the_backlog_keeps_the_newest() {
    let mut backlog = Backlog::default();
    for n in 0..KEEP + 3 {
        backlog.add(Payload::encode(&n).expect("a number"));
    }
    assert_eq!(backlog.events.len(), KEEP);
    assert_eq!(backlog.events[0].json(), "3");
    backlog.add(Payload::bytes(vec![0; KEEP_BYTES].into()));
    assert_eq!(backlog.events.len(), 1);
}
