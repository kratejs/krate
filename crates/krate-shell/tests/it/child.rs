//! Host code in other processes, and the SDK they call back. Ported from
//! `packages/native/gohost` and `shell/hostchildren_test.go`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use krate_native_platform::Handler;
use krate_native_proto::permission::PermissionTable;
use krate_native_proto::transport::PARENT_ENV;
use krate_native_proto::wire::{Payload, Value};
use krate_shell::child::{Child, Options, RunDir, Start, sdk_socket};
use krate_shell::registry::{Access, Caller, Ctx, Emitter, Export, Registration, Registry};
use krate_shell::scheme::{self, Server};
use tokio::sync::watch;
use tokio::time::timeout;

/// Far more than anything here takes, also on a busy machine.
const SOON: Duration = Duration::from_secs(120);

fn json(text: &str) -> Payload {
    Payload::from_json(text.to_owned())
}

struct Rig {
    child: Arc<Child>,
    registry: Arc<Registry>,
    dir: Arc<RunDir>,
    log: Arc<Mutex<Vec<String>>>,
}

impl Rig {
    fn new(any_line: bool) -> Self {
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let lines = log.clone();
        let dir = RunDir::create().expect("a private directory");
        let child = Child::new(
            Options {
                prefix: "[child] ".into(),
                ready_any_line: any_line,
                ready_timeout: SOON,
                log: Arc::new(move |l| lines.lock().expect("lock").push(l.to_owned())),
            },
            dir.clone(),
        );
        let table: Arc<PermissionTable> = Arc::default();
        let registry = Arc::new(Registry::new(table.none()));
        Self {
            child,
            registry,
            dir,
            log,
        }
    }

    fn export(&self, funcs: &[&str], streams: &[&str], signals: &[&str]) {
        let own = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let list = self
            .child
            .remote()
            .exports(&own(funcs), &own(streams), &own(signals));
        self.registry.register("child", list).expect("fresh ids");
    }

    async fn call(&self, id: &str, args: Payload) -> Result<Payload, String> {
        let done = self.registry.invoke(Ctx::from_window("w1"), id, args);
        timeout(SOON, done)
            .await
            .expect("in time")
            .map_err(|e| e.to_string())
    }

    async fn ok(&self, id: &str, args: &str) -> String {
        self.call(id, json(args))
            .await
            .unwrap_or_else(|e| panic!("{id}: {e}"))
            .json()
            .to_owned()
    }

    fn logged(&self, text: &str) -> bool {
        self.log
            .lock()
            .expect("lock")
            .iter()
            .any(|l| l.contains(text))
    }
}

async fn next(rx: &mut watch::Receiver<Option<Payload>>) -> String {
    timeout(SOON, rx.changed())
        .await
        .expect("a change in time")
        .expect("open");
    let v = rx.borrow_and_update().clone();
    v.map_or_else(|| "none".into(), |v| v.json().to_owned())
}

fn node(dir: &Path, script: &str) -> Start {
    run_by("node", dir, script)
}

fn run_by(program: &str, dir: &Path, script: &str) -> Start {
    let runtime = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../packages/native/hostchild/hostchild.mjs"
    );
    std::fs::copy(runtime, dir.join("hostchild.mjs")).expect("the child runtime");
    let entry = dir.join("host.mjs");
    let head = "import { start } from \"./hostchild.mjs\";\nconst h = globalThis.__krateHost;\n";
    std::fs::write(&entry, format!("{head}{script}\nstart();\n")).expect("script");
    Start {
        program: PathBuf::from(program),
        args: vec![entry.into()],
        ..Start::default()
    }
}

const V1: &str = r#"
console.log("loading host v1");
let level = 10; const subs = new Set();
h.registerSignal("n.level", { get: () => level, subscribe: (f) => { subs.add(f); return () => subs.delete(f); } });
h.register("n.bump", () => { level++; subs.forEach((f) => f(level)); return level; });
h.register("n.version", () => "v1");
h.register("n.add", (a, b) => a + b);
h.register("n.rev", (b) => b.slice().reverse());
h.register("n.fail", () => { throw Object.assign(new Error("no"), { code: "nope", data: { id: 1 } }); });
h.register("n.window", function () { return this.window; });
let stopped = 0;
h.register("n.count", async function* () { try { for (let i = 0; ; i++) yield i; } finally { stopped++; } }, "stream");
h.register("n.stopped", () => stopped);
h.register("n.exit", () => { setTimeout(() => process.exit(7), 5); });
"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_child_lives_and_is_replaced() {
    lives_and_is_replaced("node").await;
}

/// Not every machine has it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bun_child_lives_and_is_replaced() {
    if std::process::Command::new("bun")
        .arg("--version")
        .output()
        .is_ok()
    {
        lives_and_is_replaced("bun").await;
    }
}

async fn lives_and_is_replaced(program: &str) {
    let r = Rig::new(true);
    let tmp = tempfile::tempdir().expect("temp dir");
    let start = run_by(program, tmp.path(), V1);
    r.child.start(&start).await.expect("starts");
    assert!(r.logged("[child] loading host v1"));
    let [funcs, streams, signals] = r.child.remote().list().await.expect("a list");
    assert!(
        funcs.contains(&"n.add".to_owned()) && signals == ["n.level"] && streams == ["n.count"]
    );
    r.export(
        &[
            "n.version",
            "n.add",
            "n.rev",
            "n.fail",
            "n.window",
            "n.bump",
            "n.stopped",
            "n.nope",
            "n.exit",
        ],
        &["n.count"],
        &["n.level"],
    );

    assert_eq!(r.ok("n.add", "[20,22]").await, "42");
    assert_eq!(r.ok("n.window", "[]").await, "\"w1\"");
    let args =
        Payload::from_value(&Value::Array(vec![Value::Bytes((&b"abc"[..]).into())])).expect("args");
    let rev = r.call("n.rev", args).await.expect("bytes");
    assert_eq!(rev.blobs()[0], &b"cba"[..]);
    assert_eq!(
        r.call("n.fail", json("[]")).await.expect_err("fails"),
        "nope: no"
    );
    assert!(
        r.call("n.nope", json("[]"))
            .await
            .expect_err("unknown")
            .starts_with("not_found")
    );

    // Leaving a stream ends the generator in the child.
    let Ok(Some(Export::Stream(f))) = r.registry.find("n.count", Caller::Trusted) else {
        panic!("a stream")
    };
    let (to, mut values) = Emitter::channel();
    let run = tokio::spawn(f(Ctx::default(), json("[]"), to));
    for want in ["0", "1", "2"] {
        assert_eq!(values.recv().await.expect("a value").json(), want);
    }
    drop(values);
    assert!(
        timeout(SOON, run)
            .await
            .expect("ended")
            .expect("no panic")
            .is_err()
    );
    let end = Instant::now() + SOON;
    while r.ok("n.stopped", "[]").await != "1" {
        assert!(Instant::now() < end, "the generator still runs");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let Ok(Some(Export::Signal(f))) = r.registry.find("n.level", Caller::Trusted) else {
        panic!("a signal")
    };
    let mut level = f();
    assert_eq!(next(&mut level).await, "10");
    r.ok("n.bump", "[]").await;
    assert_eq!(next(&mut level).await, "11");

    // A new process: the watcher stays and sees the new value.
    let old = r.child.pid().await;
    r.child
        .start(&run_by(
            program,
            tmp.path(),
            &V1.replace("\"v1\"", "\"v2\"")
                .replace("level = 10", "level = 500"),
        ))
        .await
        .expect("restarts");
    assert_ne!(r.child.pid().await, old);
    assert_eq!(next(&mut level).await, "500");
    assert_eq!(r.ok("n.version", "[]").await, "\"v2\"");

    let _ = r.call("n.exit", json("[]")).await;
    assert_eq!(
        timeout(SOON, r.child.exited())
            .await
            .expect("ended")
            .map(|e| e.code),
        Some(7)
    );
    r.child.stop().await;
    assert!(
        r.call("n.version", json("[]"))
            .await
            .expect_err("stopped")
            .starts_with("unavailable")
    );

    let path = r.dir.path().to_owned();
    drop(r);
    assert!(!path.exists(), "the socket directory is left behind");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_child_that_fails_says_why() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let r = Rig::new(true);
    let e = r
        .child
        .start(&node(
            tmp.path(),
            "console.error('no database'); process.exit(3);",
        ))
        .await
        .expect_err("exits");
    assert!(
        e.contains("before it was ready (exit code 3)") && e.contains("no database"),
        "{e}"
    );
    let missing = Start {
        program: "/no/such/program".into(),
        ..Start::default()
    };
    assert!(
        r.child
            .start(&missing)
            .await
            .expect_err("missing")
            .contains("/no/such/program")
    );
}

/// A child reaches the SDK over the private address, without permission
/// checks: it is the app's own code.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_child_calls_the_sdk() {
    let r = Rig::new(true);
    let secret = Registration::func(
        "krate/os.x",
        Access::Permission("fs".into()),
        |_, a: Payload| async move { Ok(json(&format!("[{},\"sdk\"]", a.json()))) },
    );
    r.registry.register("sdk", [secret]).expect("fresh");
    let mut o = scheme::Options::new(r.registry.clone());
    o.trusted = true;
    let handler: Arc<dyn Handler> = Server::new(o);
    let sdk = sdk_socket(&r.dir, handler).await.expect("listens");
    let tmp = tempfile::tempdir().expect("temp dir");
    let mut start = node(
        tmp.path(),
        r#"h.register("n.sdk", async (v) => h.call("krate/os.x", [v]));"#,
    );
    start
        .env
        .push((PARENT_ENV.into(), OsString::from(sdk.endpoint.to_string())));
    r.child.start(&start).await.expect("starts");
    r.export(&["n.sdk"], &[], &[]);
    assert_eq!(r.ok("n.sdk", "[7]").await, "[[7],\"sdk\"]");
}

/// A real Go host program. `KRATE_TEST_GOHOST` names one built from
/// `gohosttest.ChildSource`; building it here would start a second compiler.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_go_child_speaks_the_same_protocol() {
    let Some(program) = std::env::var_os("KRATE_TEST_GOHOST") else {
        eprintln!("skipped: KRATE_TEST_GOHOST names no Go host program");
        return;
    };
    let r = Rig::new(false);
    let start = Start {
        program: program.into(),
        ..Start::default()
    };
    r.child.start(&start).await.expect("starts");
    r.export(
        &["t.Version", "t.Add", "t.Rev", "t.Bump"],
        &["t.Stream"],
        &["t.Count"],
    );
    assert_eq!(r.ok("t.Add", "[20,22]").await, "42");
    let args =
        Payload::from_value(&Value::Array(vec![Value::Bytes((&b"abc"[..]).into())])).expect("args");
    assert_eq!(
        r.call("t.Rev", args).await.expect("bytes").blobs()[0],
        &b"cba"[..]
    );
    let Ok(Some(Export::Signal(f))) = r.registry.find("t.Count", Caller::Trusted) else {
        panic!("a signal")
    };
    let mut count = f();
    assert_eq!(next(&mut count).await, "10");
    r.ok("t.Bump", "[]").await;
    assert_eq!(next(&mut count).await, "11");
    r.child.start(&start).await.expect("restarts");
    assert_eq!(next(&mut count).await, "10", "the new process's value");
    r.child.stop().await;
}
