//! The TypeScript host: calls, streams, signals, timers and requests to the
//! SDK. Ported from `packages/native/hostjs`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::permission::PermissionTable;
use krate_native_proto::wire::{Frame, Payload, Value};
use krate_shell::jshost::{JsHost, Options};
use krate_shell::registry::{Caller, Ctx, Emitter, Export, OPEN, Registration, Registry};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

/// Far more than anything here takes, also on a busy machine.
const SOON: Duration = Duration::from_secs(120);

struct Rig {
    host: Arc<JsHost>,
    registry: Arc<Registry>,
    log: Arc<Mutex<Vec<String>>>,
}

fn json(text: &str) -> Payload {
    Payload::from_json(text.to_owned())
}

impl Rig {
    async fn new(source: &str) -> Self {
        Self::with(source, Vec::new(), true).await
    }

    async fn with(source: &str, native: Vec<Registration>, dev: bool) -> Self {
        let table: Arc<PermissionTable> = Arc::default();
        let registry = Arc::new(Registry::new(table.none()));
        registry.register("native", native).expect("fresh ids");
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let lines = log.clone();
        let options = Options {
            memory_mb: 64,
            watchdog: Duration::from_secs(5),
            dev,
            env: HashMap::from([("NODE_ENV".to_owned(), "test".to_owned())]),
            log: Arc::new(move |l| lines.lock().expect("lock").push(l.to_owned())),
        };
        let host = JsHost::start(
            options,
            Arc::downgrade(&registry),
            tokio::runtime::Handle::current(),
        )
        .expect("the VM starts");
        let rig = Self {
            host,
            registry,
            log,
        };
        rig.load(source).await.expect("the bundle loads");
        rig
    }

    async fn load(&self, source: &str) -> Result<(), String> {
        let list = self.host.load(source.into(), None, "host/host.js").await?;
        self.registry.register("hostjs", list)
    }

    async fn call(&self, id: &str, args: &str) -> HostResult<Payload> {
        self.call_with(id, json(args)).await
    }

    async fn call_with(&self, id: &str, args: Payload) -> HostResult<Payload> {
        let done = self.registry.invoke(Ctx::from_window("w1"), id, args);
        timeout(SOON, done).await.expect("an answer in time")
    }

    async fn ok(&self, id: &str, args: &str) -> String {
        let v = self
            .call(id, args)
            .await
            .unwrap_or_else(|e| panic!("{id}: {e}"));
        v.json().to_owned()
    }

    /// Asks until the answer is this one.
    async fn until(&self, id: &str, want: &str) {
        let end = Instant::now() + SOON;
        loop {
            let is = self.ok(id, "[]").await;
            if is == want {
                return;
            }
            assert!(Instant::now() < end, "{id} is {is}, never {want}");
            sleep(Duration::from_millis(5)).await;
        }
    }

    fn logged(&self, text: &str) -> bool {
        self.log
            .lock()
            .expect("lock")
            .iter()
            .any(|l| l.contains(text))
    }

    /// Runs a stream and collects up to `max` values, then stops reading.
    async fn stream(&self, id: &str, args: &str, max: usize) -> (Vec<String>, HostResult<()>) {
        let Ok(Some(Export::Stream(f))) = self.registry.find(id, Caller::Trusted) else {
            panic!("{id} is not a stream");
        };
        let (to, mut values) = Emitter::channel();
        let run = tokio::spawn(f(Ctx::default(), json(args), to));
        let mut got = Vec::new();
        while got.len() < max {
            match timeout(SOON, values.recv()).await.expect("a value in time") {
                Some(v) => got.push(v.json().to_owned()),
                None => break,
            }
        }
        drop(values);
        (
            got,
            timeout(SOON, run).await.expect("ended").expect("no panic"),
        )
    }

    fn signal(&self, id: &str) -> watch::Receiver<Option<Payload>> {
        match self.registry.find(id, Caller::Trusted) {
            Ok(Some(Export::Signal(f))) => f(),
            _ => panic!("{id} is not a signal"),
        }
    }
}

async fn next(rx: &mut watch::Receiver<Option<Payload>>) -> String {
    let v = timeout(SOON, rx.wait_for(Option::is_some))
        .await
        .expect("in time")
        .expect("open")
        .clone();
    rx.mark_unchanged();
    v.expect("some").json().to_owned()
}

const CALLS: &str = r#"(function () {
  const H = __krateHost, sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  class Thing { x = 1 }
  H.register("host.add", (a, b) => a + b);
  H.register("host.later", async (a, b) => { await sleep(5); return a + b; });
  H.register("host.echo", (v) => v);
  H.register("host.reverse", (b) => b.slice().reverse());
  H.register("host.kinds", (v) => [v.data instanceof Uint8Array, v.when instanceof Date && v.when.getTime(),
    v.m instanceof Map && v.m.get("k"), v.s instanceof Set && v.s.has(2), Object.keys(v.esc).join()]);
  H.register("host.values", () => [new Date(0), new Map([["b", new Uint8Array([1, 2])]]), new Set([1, "x"]), { $b: 1 }, undefined]);
  H.register("host.fail", () => { throw Object.assign(new Error("no such task"), { code: "not_found", data: { id: 7 } }); });
  H.register("host.boom", function boom() { return null.field; });
  H.register("host.badFn", () => () => 1);
  H.register("host.badClass", () => ({ a: [new Thing()] }));
  H.register("host.badNumber", () => NaN);
  H.register("host.ctx", function () { return { window: this.window, aborted: this.signal.aborted, env: process.env.NODE_ENV }; });
  console.log("loaded", { a: 1 });
})()"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn calls_carry_every_kind_of_value() {
    let r = Rig::new(CALLS).await;
    assert_eq!(r.ok("host.add", "[2,40]").await, "42");
    assert_eq!(r.ok("host.later", "[1,2]").await, "3");
    let text = r#"[{"a":[1,"two",null,true,{"b":1.5}],"s":"h\u00e9 \"q\" \ud800","__proto__":1}]"#;
    assert_eq!(
        r.ok("host.echo", text).await,
        r#"{"a":[1,"two",null,true,{"b":1.5}],"s":"hé \"q\" \ud800","__proto__":1}"#
    );
    assert_eq!(
        r.ok("host.ctx", "[]").await,
        r#"{"window":"w1","aborted":false,"env":"test"}"#
    );

    let data: Vec<u8> = (0..1u32 << 20).map(|i| (i * 7 + (i >> 8)) as u8).collect();
    let args =
        Payload::from_value(&Value::Array(vec![Value::Bytes(data.clone().into())])).expect("args");
    let back = r
        .call_with("host.reverse", args)
        .await
        .expect("bytes")
        .to_value()
        .expect("value");
    let want: Vec<u8> = data.into_iter().rev().collect();
    assert!(back == Value::Bytes(want.into()), "1 MiB came back wrong");

    let kinds = Payload::from_value(&Value::Array(vec![Value::Object(vec![
        ("data".into(), Value::Bytes(Bytes::from_static(b"abc"))),
        (
            "when".into(),
            Value::Date(krate_native_proto::wire::Date(1234)),
        ),
        (
            "m".into(),
            Value::Map(vec![(Value::String("k".into()), Value::Int(5))]),
        ),
        ("s".into(), Value::Set(vec![Value::Int(1), Value::Int(2)])),
        (
            "esc".into(),
            Value::Object(vec![("$m".into(), Value::Int(1))]),
        ),
    ])]));
    let got = r
        .call_with("host.kinds", kinds.expect("args"))
        .await
        .expect("kinds");
    assert_eq!(got.json(), r#"[true,1234,5,true,"$m"]"#);
    let got = r.call("host.values", "[]").await.expect("values");
    assert_eq!(
        got.json(),
        r#"[{"$d":"1970-01-01T00:00:00.000Z"},{"$m":[["b",{"$b":0}]]},{"$s":[1,"x"]},{"$b$":{"$b":1}},null]"#
    );
    assert_eq!(got.blobs(), [Bytes::from_static(&[1, 2])]);
    assert!(r.logged(r#"[host] loaded {"a":1}"#));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn errors_name_the_place_in_the_source() {
    let r = Rig::new(CALLS).await;
    let e = r.call("host.fail", "[]").await.expect_err("fails");
    assert_eq!(
        (&*e.code, e.message.as_str()),
        ("not_found", "no such task")
    );
    assert_eq!(e.data, Some(serde_json::json!({"id": 7})));
    let e = r.call("host.boom", "[]").await.expect_err("fails");
    assert_eq!(e.code, "internal");
    assert!(e.message.contains("(at host/host.js:12:"), "{}", e.message);
    let lines = "(function () {\n  function inner(x) {\n    const y = 1;\n    return y + x.field;\n  }\n  __krateHost.register('e.boom', () => {\n    return inner(null);\n  });\n})()";
    let short = Rig::new(lines).await;
    let e = short.call("e.boom", "[]").await.expect_err("fails");
    let stack = e.data.expect("a stack")["stack"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        e.message.contains("(at host/host.js:4:16)"),
        "{}\n{stack}",
        e.message
    );
    assert!(
        stack.contains("host/host.js:7:12") && !stack.contains("krate:host"),
        "{stack}"
    );
    assert!(short.logged("krate host: "));
    for id in ["host.badFn", "host.badClass", "host.badNumber"] {
        assert_eq!(
            r.call(id, "[]").await.expect_err(id).code,
            "bad_result",
            "{id}"
        );
    }
}

/// Each shared wire vector goes through JavaScript and must come back byte
/// for byte.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn golden_vectors_survive_the_vm() {
    let r = Rig::new(CALLS).await;
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../packages/native/wire/testdata"
    );
    let mut n = 0;
    for entry in std::fs::read_dir(dir).expect("vectors") {
        let bin = entry.expect("entry").path();
        if bin.extension().is_none_or(|e| e != "bin") {
            continue;
        }
        let flags = std::fs::read_to_string(bin.with_extension("flags.json")).unwrap_or_default();
        if flags.replace(' ', "").contains("\"tsEncode\":false") {
            continue;
        }
        let data = Bytes::from(std::fs::read(&bin).expect("vector"));
        let value = Frame::parse(data.clone()).expect("frame").payload();
        let args = Payload::new(format!("[{}]", value.json()), value.blobs().to_vec());
        let back = r
            .call_with("host.echo", args)
            .await
            .expect("echo")
            .into_frame()
            .encode();
        assert_eq!(back, data, "{}", bin.display());
        n += 1;
    }
    assert!(n >= 30, "only {n} vectors");
}

const LOOP: &str = r#"(function () {
  const H = __krateHost, sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  H.register("loop.timers", () => new Promise((resolve) => {
    const out = [];
    setTimeout(() => out.push("t20"), 20); setTimeout(() => out.push("t5"), 5); setTimeout(() => out.push("t5b"), 5);
    const dead = setTimeout(() => out.push("dead"), 6); clearTimeout(dead);
    setTimeout(() => { out.push("t0"); Promise.resolve().then(() => out.push("t0-micro")); }, 0);
    setImmediate(() => out.push("imm"));
    setTimeout(() => resolve(out), 40);
  }));
  H.register("loop.micro", () => new Promise((resolve) => {
    const out = [];
    setTimeout(() => out.push("timeout"), 0);
    Promise.resolve().then(() => out.push("p1")).then(() => out.push("p3"));
    queueMicrotask(() => out.push("q"));
    (async () => { out.push("start"); await null; out.push("after"); })();
    out.push("sync");
    setTimeout(() => resolve(out), 10);
  }));
  H.register("loop.spin", () => { for (;;) {} });
  H.register("loop.deep", () => { const f = () => f() + 1; return f(); });
  let closed = 0, aborted = 0;
  H.register("st.count", async function* (n) { for (let i = 1; i <= n; i++) { await sleep(1); yield { i, data: new Uint8Array([i]) }; } }, "stream");
  H.register("st.forever", async function* () { try { for (let i = 0; ; i++) { await sleep(1); yield i; } } finally { closed++; } }, "stream");
  H.register("st.sync", function* () { yield "a"; yield "b"; }, "stream");
  H.register("st.fails", async function* () { yield 1; throw Object.assign(new Error("stream broke"), { code: "broken" }); }, "stream");
  H.register("st.wrong", () => 5, "stream");
  let waits = 0;
  H.register("c.wait", async function () { waits++; await new Promise((r) => this.signal.addEventListener("abort", () => { aborted++; r(); })); });
  H.register("c.seen", () => [closed, aborted]);
  H.register("c.waits", () => waits);
})()"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timers_and_microtasks_run_in_nodes_order() {
    let r = Rig::new(LOOP).await;
    assert_eq!(
        r.ok("loop.timers", "[]").await,
        r#"["t0","t0-micro","imm","t5","t5b","t20"]"#
    );
    assert_eq!(
        r.ok("loop.micro", "[]").await,
        r#"["start","sync","p1","q","after","p3","timeout"]"#
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runaway_code_fails_and_the_host_lives_on() {
    let r = Rig::new(LOOP).await;
    let e = r.call("loop.deep", "[]").await.expect_err("too deep");
    assert!(e.message.contains("stack"), "{e}");
    let e = r.call("loop.spin", "[]").await.expect_err("interrupted");
    assert!(e.message.contains("interrupted"), "{e}");
    assert_eq!(r.ok("c.seen", "[]").await, "[0,0]");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn streams_are_iterables() {
    let r = Rig::new(LOOP).await;
    let (got, end) = r.stream("st.count", "[2]", 9).await;
    assert_eq!(
        (got, end),
        (
            vec![
                r#"{"i":1,"data":{"$b":0}}"#.into(),
                r#"{"i":2,"data":{"$b":0}}"#.into()
            ],
            Ok(())
        )
    );
    let (got, end) = r.stream("st.sync", "[]", 9).await;
    assert_eq!((got, end), (vec!["\"a\"".into(), "\"b\"".into()], Ok(())));
    let (got, end) = r.stream("st.fails", "[]", 9).await;
    let e = end.expect_err("broke");
    assert_eq!(
        (got, &*e.code, e.message.as_str()),
        (vec!["1".into()], "broken", "stream broke")
    );
    assert_eq!(
        r.stream("st.wrong", "[]", 9)
            .await
            .1
            .expect_err("not iterable")
            .code,
        "bad_result"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_caller_that_leaves_cancels_the_javascript() {
    let r = Rig::new(LOOP).await;
    let (got, end) = r.stream("st.forever", "[]", 3).await;
    assert_eq!(got, ["0", "1", "2"]);
    assert_eq!(end.expect_err("the reader left").code, "canceled");
    let waiting = r
        .registry
        .invoke(Ctx::default(), "c.wait", Payload::no_args());
    // The caller leaves when the function waits, and not before it has begun.
    let begun = r.until("c.waits", "1");
    tokio::select! {
        done = waiting => panic!("it did not wait: {done:?}"),
        () = begun => {}
    }
    r.until("c.seen", "[1,1]").await;
}

const SIGNAL: &str = r#"
  const signal = (id, value) => { const subs = new Set(); const s = { get: () => value,
      set: (v) => { value = v; subs.forEach((f) => f(v)); }, subscribe: (f) => { subs.add(f); return () => subs.delete(f); } };
    s.count = () => subs.size; __krateHost.registerSignal(id, s); return s; };"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_bundle_takes_over_signals_and_drops_timers() {
    let bundle = |step: i32, more: &str| {
        format!(
            r#"(function () {{ {SIGNAL}
              const n = signal("s.n", 1);
              setInterval(() => n.set(n.get() + 1000), 30);
              __krateHost.register("s.add", () => {{ n.set(n.get() + {step}); return n.count(); }});
              {more} }})()"#
        )
    };
    let quiet = |s: String| s.replace("setInterval(() => n.set(n.get() + 1000), 30);", "");
    let r = Rig::new(&quiet(bundle(1, ""))).await;
    let mut n = r.signal("s.n");
    assert_eq!(next(&mut n).await, "1");
    assert_eq!(r.ok("s.add", "[]").await, "1");
    assert_eq!(next(&mut n).await, "2");

    let broken = bundle(5, "\nthrow new TypeError('bad bundle');");
    let e = r.load(&broken).await.expect_err("throws");
    assert!(
        e.contains("TypeError: bad bundle") && e.contains("host/host.js:"),
        "{e}"
    );
    let e = r
        .load("(function () { nope nope })()")
        .await
        .expect_err("syntax");
    assert!(e.contains("SyntaxError"), "{e}");
    r.ok("s.add", "[]").await;
    assert_eq!(next(&mut n).await, "3", "the old code runs on");

    r.load(&quiet(bundle(
        10,
        "__krateHost.register('s.extra', () => 'new');",
    )))
    .await
    .expect("loads");
    assert_eq!(next(&mut n).await, "3", "the value moved over");
    assert_eq!(r.ok("s.add", "[]").await, "1", "and so did the reader");
    assert_eq!(next(&mut n).await, "13");
    assert_eq!(r.ok("s.extra", "[]").await, "\"new\"");

    drop(n);
    r.load(&bundle(1, "")).await.expect("loads");
    r.load("(function () {})()").await.expect("loads");
    assert_eq!(
        r.registry.ids("s."),
        Vec::<String>::new(),
        "ids of the old code are gone"
    );
}

const BRIDGE: &str = r#"(function () {
  const H = __krateHost, caught = async (p) => { try { await p; return null; } catch (e) { return [e.code, e.message, e.data ?? null]; } };
  H.register("b.twice", (n) => n * 2);
  H.register("b.call", async (n) => [await H.call("go.double", [n]), await H.call("b.twice", [n])]);
  H.register("b.bytes", async () => Array.from(await H.call("go.reverse", [new Uint8Array([1, 2, 3])])));
  H.register("b.fails", async () => [await caught(H.call("go.fail")), (await caught(H.call("go.nope")))[0]]);
  H.register("b.stream", async () => { const got = []; for await (const v of H.stream("go.count", [])) { got.push(v); if (v === 3) break; } return got; });
  H.register("b.signal", async () => { const s = H.signal("go.sig"); while (s.get() === undefined) await new Promise((r) => setTimeout(r, 1)); const v = s.get(); s.close(); return v; });
})()"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_code_calls_the_sdk_without_a_permission() {
    let (source, _) = watch::channel(Some(json("\"hi\"")));
    let source = Arc::new(source);
    let (signal, ended) = (source.clone(), Arc::new(tokio::sync::Notify::new()));
    let done = ended.clone();
    let gated = krate_shell::registry::Access::Permission("fs".into());
    let native = vec![
        Registration::func(
            "go.double",
            gated.clone(),
            |ctx: Ctx, a: Payload| async move {
                assert!(ctx.window.is_empty());
                let (n,): (i64,) = a.decode().expect("a number");
                Ok(json(&(n * 2).to_string()))
            },
        ),
        Registration::func("go.reverse", OPEN, |_, a: Payload| async move {
            let mut b = a.blobs()[0].to_vec();
            b.reverse();
            Ok(Payload::bytes(b.into()))
        }),
        Registration::func("go.fail", OPEN, |_, _| async {
            Err(HostError::new("denied", "nope").with_data(serde_json::json!({"x": 1})))
        }),
        Registration::stream("go.count", gated, move |_, _, out: Emitter| {
            let done = done.clone();
            async move {
                for i in 1.. {
                    if out.send(json(&i.to_string())).await.is_err() {
                        done.notify_one();
                        break;
                    }
                    tokio::task::yield_now().await;
                }
                Ok(())
            }
        }),
        Registration::signal("go.sig", OPEN, move || signal.subscribe()),
    ];
    let r = Rig::with(BRIDGE, native, false).await;
    assert_eq!(r.ok("b.call", "[5]").await, "[10,10]");
    assert_eq!(r.ok("b.bytes", "[]").await, "[3,2,1]");
    assert_eq!(
        r.ok("b.fails", "[]").await,
        r#"[["denied","nope",{"x":1}],"not_found"]"#
    );
    assert_eq!(r.ok("b.stream", "[]").await, "[1,2,3]");
    assert_eq!(r.ok("b.signal", "[]").await, "\"hi\"");
    timeout(SOON, source.closed())
        .await
        .expect("close() ends the subscription");
    // Leaving the loop drops the producer, which either sees its reader go
    // or is dropped while it waits; both free the emitter.
    drop(ended);
}

const NET: &str = r#"(function () {
  const H = __krateHost;
  H.register("n.echo", async (u) => { const r = await fetch(u + "/echo", { method: "POST", body: "hello", headers: { "x-test": "1" } });
    return [r.status, r.ok, await r.text(), r.headers.get("x-reply"), r.redirected]; });
  H.register("n.bytes", async (u) => new Uint8Array(await (await fetch(u + "/bytes")).arrayBuffer()));
  H.register("n.moved", async (u) => { const r = await fetch(u + "/moved"); return [r.redirected, r.url.endsWith("/bytes")]; });
  H.register("n.manual", async (u) => (await fetch(u + "/moved", { redirect: "manual" })).status);
  H.register("n.missing", async (u) => (await fetch(u + "/nope")).status);
  H.register("n.refused", async () => { try { await fetch("http://127.0.0.1:1/"); return "?"; } catch (e) { return e.name; } });
  H.register("n.abort", async (u) => { const ac = new AbortController(); const p = fetch(u + "/hang", { signal: ac.signal });
    setTimeout(() => ac.abort(), 10); try { await p; return "?"; } catch (e) { return e.name; } });
  H.register("n.web", async () => [new URL("../x?a=1#h", "https://é.example:8080/a/b/").href, btoa("hi"), structuredClone({ a: [1] }).a[0],
    new TextDecoder().decode(new TextEncoder().encode("ü")), Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", new Uint8Array()))).slice(0, 2), crypto.randomUUID().length]);
})()"#;

/// Answers a few fixed paths. A connection to `/hang` stays open.
fn server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            std::thread::spawn(move || {
                let mut input = BufReader::new(stream.try_clone().expect("clone"));
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") && input.read_line(&mut head).is_ok_and(|n| n > 0)
                {
                }
                let len = head
                    .to_lowercase()
                    .split("content-length: ")
                    .nth(1)
                    .and_then(|s| s.lines().next()?.parse().ok());
                let mut body = vec![0; len.unwrap_or(0)];
                input.read_exact(&mut body).expect("body");
                let (status, extra, body) = match head.split(' ').nth(1).unwrap_or_default() {
                    "/echo" if head.to_lowercase().contains("x-test: 1") => {
                        ("200 OK", "X-Reply: yes\r\n", body)
                    }
                    "/bytes" => ("200 OK", "", vec![0, 255, 7]),
                    "/moved" => ("302 Found", "Location: /bytes\r\n", Vec::new()),
                    // Until the other side hangs up.
                    "/hang" => return drop(input.read(&mut [0])),
                    _ => ("404 Not Found", "", Vec::new()),
                };
                let mut stream = stream;
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n{extra}\r\n",
                    body.len()
                );
                let _ = stream.write_all(&body);
            });
        }
    });
    url
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fetch_and_the_web_apis() {
    let r = Rig::new(NET).await;
    let args = format!("[{:?}]", server());
    assert_eq!(
        r.ok("n.echo", &args).await,
        r#"[200,true,"hello","yes",false]"#
    );
    let bytes = r.call("n.bytes", &args).await.expect("bytes");
    assert_eq!(bytes.blobs(), [Bytes::from_static(&[0, 255, 7])]);
    assert_eq!(r.ok("n.moved", &args).await, "[true,true]");
    assert_eq!(r.ok("n.manual", &args).await, "302");
    assert_eq!(r.ok("n.missing", &args).await, "404");
    assert_eq!(r.ok("n.refused", "[]").await, "\"TypeError\"");
    assert_eq!(r.ok("n.abort", &args).await, "\"AbortError\"");
    assert_eq!(
        r.ok("n.web", "[]").await,
        r#"["https://xn--9ca.example:8080/a/x?a=1#h","aGk=",1,"ü",[227,176],36]"#
    );
}

/// Plain values take a short way through the engine. They have to come out as
/// the others do, and what is wrong inside of one still gets its place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plain_values_and_others_are_written_alike() {
    let r = Rig::new(
        r#"(function () {
  const on = (id, f) => __krateHost.register("p." + id, f);
  on("plain", () => ({ a: [1, , undefined, "x"], gone: undefined, n: Object.assign(Object.create(null), { z: -0 }) }));
  on("dollar", () => [{ $b: 1 }, { $m$: 2 }, { $other: 3 }, { $b: 1, c: undefined }, { $b: 1, d: 2 }]);
  on("mixed", () => ({ list: [{ at: new Date(0) }], more: { $s: [1] } }));
  on("same", () => { const o = { a: 1 }; return [o, o]; });
  on("circle", () => { const o = { a: [] }; o.a.push(o); return o; });
  on("inside", () => ({ a: [0, { b: () => 1 }] }));
  on("big", () => [{ n: 1n }]);
  on("own", () => [{ a: 1, toJSON() { return "no"; } }]);
  on("echo", (v) => v);
})()"#,
    )
    .await;
    for (id, want) in [
        ("p.plain", r#"{"a":[1,null,null,"x"],"n":{"z":0}}"#),
        (
            "p.dollar",
            r#"[{"$b$":{"$b":1}},{"$m$":{"$m$":2}},{"$other":3},{"$b$":{"$b":1}},{"$b":1,"d":2}]"#,
        ),
        (
            "p.mixed",
            r#"{"list":[{"at":{"$d":"1970-01-01T00:00:00.000Z"}}],"more":{"$s$":{"$s":[1]}}}"#,
        ),
        ("p.same", r#"[{"a":1},{"a":1}]"#),
    ] {
        assert_eq!(r.ok(id, "[]").await, want, "{id}");
    }
    for (id, place) in [
        ("p.circle", "at .a[0]: a circular structure"),
        ("p.inside", "at .a[1].b: a function"),
        ("p.big", "at [0].n: bigint"),
        ("p.own", "at [0].toJSON: a function"),
    ] {
        let e = r.call(id, "[]").await.expect_err("refused");
        assert_eq!(e.code, "bad_result");
        assert!(e.message.contains(place), "{id}: {}", e.message);
    }
    let tags = r#"[{"a":{"$s":[1]},"b":{"$s$":{"$s":2}}}]"#;
    assert_eq!(r.ok("p.echo", tags).await, tags[1..tags.len() - 1]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_host_drops_its_cycles() {
    let rig = Rig::new(
        "let seen;
         __krateHost.register('m.make', () => { const a = {}; a.self = a; seen = new WeakRef(a); return 1; });
         __krateHost.register('m.gone', () => seen.deref() === undefined);",
    )
    .await;
    rig.call("m.make", "[]").await.expect("a value");
    assert_eq!(
        rig.call("m.gone", "[]").await.expect("a value").json(),
        "false"
    );
    // Each question makes it busy again, so it has more time after each.
    for n in 1..=8 {
        sleep(Duration::from_millis(1500) * n).await;
        if rig.ok("m.gone", "[]").await == "true" {
            return;
        }
    }
    panic!("the cycle is still there");
}
