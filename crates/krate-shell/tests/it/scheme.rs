//! The app origin as a page sees it. Ported from `packages/native/scheme`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use http::{Method, StatusCode};
use krate_native_platform::{Body, Handler, Request, Response};
use krate_native_proto::HostError;
use krate_native_proto::permission::PermissionTable;
use krate_native_proto::route::RouteMatcher;
use krate_native_proto::wire::{Frame, FrameBuffer, Payload, Value};
use krate_shell::registry::{Access, Ctx, Emitter, OPEN, Registration, Registry};
use krate_shell::scheme::{DEFAULT_CSP, DirAssets, Options, Server};
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::timeout;

/// Far more than anything here takes, also on a busy machine.
const SOON: Duration = Duration::from_secs(120);

fn registry(permissions: &[&str], list: Vec<Registration>) -> Arc<Registry> {
    let table: Arc<PermissionTable> = Arc::default();
    let r = Registry::new(table.parse(permissions).expect("permissions"));
    r.register("test", list).expect("fresh ids");
    Arc::new(r)
}

/// Stands in for the platform: `x-test-view` is the view a request really
/// came from, whatever `x-krate-window` says.
fn with_views(mut o: Options) -> Options {
    o.identify = Some(Box::new(|r| r.header("x-test-view").map(Into::into)));
    o
}

async fn send(
    s: &Arc<Server>,
    method: Method,
    target: &str,
    headers: &[(&'static str, &str)],
    body: Bytes,
) -> Response {
    let mut r = Request::new(method, target);
    r.body = body;
    for (k, v) in headers {
        r.headers.insert(*k, v.parse().expect("header"));
    }
    s.clone().handle(r).await
}

fn request(json: &str) -> Bytes {
    Frame::from_json(json.to_owned()).encode()
}

async fn call(s: &Arc<Server>, window: &str, json: &str) -> Frames {
    let r = send(
        s,
        Method::POST,
        "/__krate/call",
        &[("x-krate-window", window)],
        request(json),
    )
    .await;
    assert_eq!(r.status, 200, "per-call failures are not HTTP errors");
    assert_eq!(r.content_type(), "application/x-krate-frames");
    Frames::new(r)
}

struct Frames {
    body: Body,
    buffer: FrameBuffer,
}

impl Frames {
    fn new(r: Response) -> Self {
        Self {
            body: r.body,
            buffer: FrameBuffer::default(),
        }
    }

    async fn next(&mut self) -> Option<Value> {
        loop {
            if let Some(f) = self.buffer.next().expect("a valid frame") {
                return Some(f.payload().to_value().expect("a valid value"));
            }
            match timeout(SOON, self.body.chunk())
                .await
                .expect("a frame in time")
            {
                Some(c) => self.buffer.push(c),
                None => return None,
            }
        }
    }

    async fn json(&mut self) -> String {
        let v = self.next().await.expect("another frame");
        Payload::from_value(&v).expect("encodes").json().to_owned()
    }
}

fn answers(id: &str, json: &'static str) -> Registration {
    Registration::func(
        id,
        OPEN,
        move |_, _| async move { Ok(Payload::from_json(json)) },
    )
}

fn error_code(v: &Value) -> Option<&str> {
    v.get("err")?.get("code")?.as_str()
}

#[tokio::test]
async fn a_fast_result_does_not_wait_for_a_slow_one() {
    let release = Arc::new(Notify::new());
    let gate = release.clone();
    let slow = Registration::func("m.Slow", OPEN, move |_, _| {
        let gate = gate.clone();
        async move {
            gate.notified().await;
            Ok(Payload::from_json("\"slow\""))
        }
    });
    let s = Server::new(Options::new(registry(
        &[],
        vec![slow, answers("m.Fast", "\"fast\"")],
    )));
    let mut f = call(
        &s,
        "w1",
        r#"{"calls":[{"id":1,"fn":"m.Slow"},{"id":2,"fn":"m.Fast","args":[]}]}"#,
    )
    .await;
    assert_eq!(f.json().await, r#"{"id":2,"ok":"fast"}"#);
    release.notify_one();
    assert_eq!(f.json().await, r#"{"id":1,"ok":"slow"}"#);
    assert_eq!(f.next().await, None, "a clean end after the last result");
}

#[tokio::test]
async fn errors_reach_the_page_with_code_and_data() {
    let list = || {
        vec![
            Registration::func("m.Coded", OPEN, |_, _| async {
                Err(HostError::not_found("no such task").with_data(serde_json::json!({"id": 7})))
            }),
            Registration::func("m.Panic", OPEN, |_, _| async { panic!("boom") }),
            Registration::func("m.LatePanic", OPEN, |_, _| async {
                tokio::task::yield_now().await;
                panic!("boom {}", 2)
            }),
            Registration::func("m.Gated", Access::Permission("fs".into()), |_, _| async {
                Ok(Payload::null())
            }),
            Registration::func("m.Host", Access::HostOnly, |_, _| async {
                Ok(Payload::null())
            }),
        ]
    };
    for dev in [false, true] {
        let mut o = Options::new(registry(&["kv"], list()));
        o.dev = dev;
        let s = Server::new(o);
        for (name, code, message, data) in [
            ("m.Coded", "not_found", "no such task", r#"{"id":7}"#),
            (
                "m.Panic",
                "panic",
                if dev {
                    "panic: boom"
                } else {
                    "panic in host function"
                },
                "null",
            ),
            (
                "m.LatePanic",
                "panic",
                if dev {
                    "panic: boom 2"
                } else {
                    "panic in host function"
                },
                "null",
            ),
            ("m.Missing", "not_found", "\"m.Missing\"", "null"),
            ("m.Host", "not_found", "\"m.Host\"", "null"),
            (
                "m.Gated",
                "permission_denied",
                "\"fs\"",
                r#"{"permission":"fs"}"#,
            ),
        ] {
            let mut f = call(
                &s,
                "",
                &format!(r#"{{"calls":[{{"id":9,"fn":"{name}"}}]}}"#),
            )
            .await;
            let v = f.next().await.expect("a result");
            assert_eq!(error_code(&v), Some(code), "{name}");
            let e = v.get("err").expect("err");
            let text = e.get("message").and_then(Value::as_str).expect("message");
            assert!(text.contains(message), "{name}: {text}");
            assert_eq!(
                text.contains("stack backtrace"),
                dev && code == "panic",
                "{name}: {text}"
            );
            let got = Payload::from_value(e.get("data").expect("data")).expect("encodes");
            assert_eq!(got.json(), data, "{name}");
        }
    }
}

#[tokio::test]
async fn malformed_requests_are_refused_as_a_whole() {
    let s = Server::new(Options::new(registry(&[], vec![answers("m.A", "1")])));
    for body in [
        Bytes::from_static(b"nope"),
        request("[]"),
        request(r#"{"calls":[{"id":1}]}"#),
        request(r#"{"calls":[{"id":1,"fn":"m.A"},{"id":1,"fn":"m.A"}]}"#),
        request(r#"{"calls":[]} x"#),
    ] {
        let r = send(&s, Method::POST, "/__krate/call", &[], body).await;
        assert_eq!(r.status, 400);
        let v = Frames::new(r).next().await.expect("a frame");
        assert_eq!(
            v.get("error").and_then(|e| e.get("code")),
            Some(&Value::String("bad_request".into()))
        );
    }
    for (method, path, status) in [
        (Method::GET, "/__krate/call", 405),
        (Method::POST, "/__krate/signals?names=a", 405),
        (Method::GET, "/__krate/hmr", 404),
        (Method::GET, "/__krate/signals", 400),
        (Method::GET, "/__krate/stream/s99", 404),
    ] {
        assert_eq!(
            send(&s, method, path, &[], Bytes::new()).await.status,
            status,
            "{path}"
        );
    }
}

/// Counts drops, to see that canceled work really ends.
struct Dropped(Arc<Notify>);
impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

fn hangs(id: &str, dropped: &Arc<Notify>) -> Registration {
    let dropped = dropped.clone();
    Registration::func(id, OPEN, move |_, _| {
        let guard = Dropped(dropped.clone());
        async move {
            let _guard = guard;
            std::future::pending::<()>().await;
            Ok(Payload::null())
        }
    })
}

#[tokio::test]
async fn cancel_ends_only_the_callers_own_call() {
    let dropped = Arc::new(Notify::new());
    let s = Server::new(Options::new(registry(&[], vec![hangs("m.Hang", &dropped)])));
    let mut f = call(&s, "w1", r#"{"calls":[{"id":5,"fn":"m.Hang"}]}"#).await;
    let cancel = |window: &'static str| {
        let s = s.clone();
        async move {
            send(
                &s,
                Method::POST,
                "/__krate/cancel",
                &[("x-krate-window", window)],
                request(r#"{"ids":[5]}"#),
            )
            .await
            .status
        }
    };
    assert_eq!(cancel("w2").await, 204);
    assert!(
        timeout(Duration::from_millis(50), dropped.notified())
            .await
            .is_err(),
        "another window canceled it"
    );
    assert_eq!(cancel("w1").await, 204);
    timeout(SOON, dropped.notified())
        .await
        .expect("the call ended");
    assert_eq!(
        error_code(&f.next().await.expect("a result")),
        Some("canceled")
    );
}

#[tokio::test]
async fn dropping_the_response_cancels_calls_streams_and_signals() {
    let dropped = Arc::new(Notify::new());
    let ended = dropped.clone();
    let stream = Registration::stream("m.Ticks", OPEN, move |_, _, out: Emitter| {
        let guard = Dropped(ended.clone());
        async move {
            let _guard = guard;
            out.send(Payload::from_json("1")).await?;
            std::future::pending().await
        }
    });
    let (level, _) = watch::channel(Some(Payload::from_json("7")));
    let level = Arc::new(level);
    let source = level.clone();
    let signal = Registration::signal("m.Level", OPEN, move || source.subscribe());
    let s = Server::new(Options::new(registry(
        &[],
        vec![hangs("m.Hang", &dropped), stream, signal],
    )));

    drop(call(&s, "w", r#"{"calls":[{"id":1,"fn":"m.Hang"}]}"#).await);
    timeout(SOON, dropped.notified())
        .await
        .expect("the call ended");

    let id = open(&s, "m.Ticks").await;
    let mut f = Frames::new(
        send(
            &s,
            Method::GET,
            &format!("/__krate/stream/{id}"),
            &[],
            Bytes::new(),
        )
        .await,
    );
    assert_eq!(f.json().await, r#"{"v":1}"#);
    drop(f);
    timeout(SOON, dropped.notified())
        .await
        .expect("the producer ended");

    let mut f = Frames::new(
        send(
            &s,
            Method::GET,
            "/__krate/signals?names=m.Level",
            &[],
            Bytes::new(),
        )
        .await,
    );
    assert_eq!(f.json().await, r#"{"sig":"m.Level","v":7}"#);
    assert_eq!(level.receiver_count(), 1);
    drop(f);
    timeout(SOON, level.closed())
        .await
        .expect("the subscription ended");
}

async fn open(s: &Arc<Server>, name: &str) -> String {
    let v = call(
        s,
        "w",
        &format!(r#"{{"calls":[{{"id":1,"fn":"{name}","args":[3]}}]}}"#),
    )
    .await
    .next()
    .await;
    let v = v.expect("a result");
    v.get("stream")
        .and_then(Value::as_str)
        .expect("a stream id")
        .to_owned()
}

#[tokio::test]
async fn a_stream_sends_its_values_and_ends_once() {
    let count = Registration::stream(
        "m.Count",
        OPEN,
        |_, args: Payload, out: Emitter| async move {
            let (n,): (i64,) = args
                .decode()
                .map_err(|e| HostError::bad_args(e.to_string()))?;
            for i in 1..=n {
                out.send(Payload::from_json(i.to_string())).await?;
            }
            Ok(())
        },
    );
    let fails = Registration::stream("m.Fails", OPEN, |_, _, out: Emitter| async move {
        out.send(Payload::from_json("1")).await?;
        Err(HostError::new("late", "gave up"))
    });
    // A clone of the emitter that outlives the producer.
    let kept: Arc<Mutex<Option<Emitter>>> = Arc::default();
    let keep = kept.clone();
    let leaks = Registration::stream("m.Leaks", OPEN, move |_, _, out: Emitter| {
        let keep = keep.clone();
        async move {
            *keep.lock().expect("lock") = Some(out.clone());
            out.send(Payload::from_json("1")).await
        }
    });
    let s = Server::new(Options::new(registry(&[], vec![count, fails, leaks])));
    let id = open(&s, "m.Count").await;
    let path = format!("/__krate/stream/{id}");
    let mut f = Frames::new(send(&s, Method::GET, &path, &[], Bytes::new()).await);
    for want in [r#"{"v":1}"#, r#"{"v":2}"#, r#"{"v":3}"#, r#"{"end":true}"#] {
        assert_eq!(f.json().await, want);
    }
    assert_eq!(f.next().await, None);
    assert_eq!(
        send(&s, Method::GET, &path, &[], Bytes::new()).await.status,
        404,
        "ids are single use"
    );

    for (name, last) in [("m.Fails", "err"), ("m.Leaks", "end")] {
        let id = open(&s, name).await;
        let mut f = Frames::new(
            send(
                &s,
                Method::GET,
                &format!("/__krate/stream/{id}"),
                &[],
                Bytes::new(),
            )
            .await,
        );
        assert_eq!(f.json().await, r#"{"v":1}"#, "{name}");
        assert!(
            f.next().await.expect("the last frame").get(last).is_some(),
            "{name}"
        );
        assert_eq!(f.next().await, None, "{name}");
    }
}

#[tokio::test(start_paused = true)]
async fn an_unopened_stream_expires() {
    let started = Arc::new(AtomicUsize::new(0));
    let n = started.clone();
    let stream = Registration::stream("m.S", OPEN, move |_, _, _| {
        n.fetch_add(1, Ordering::SeqCst);
        async { Ok(()) }
    });
    let s = Server::new(Options::new(registry(&[], vec![stream])));
    let id = open(&s, "m.S").await;
    tokio::time::sleep(Duration::from_secs(31)).await;
    assert_eq!(
        send(
            &s,
            Method::GET,
            &format!("/__krate/stream/{id}"),
            &[],
            Bytes::new()
        )
        .await
        .status,
        404
    );
    assert_eq!(
        started.load(Ordering::SeqCst),
        0,
        "the producer must not run before the page opens it"
    );
}

/// Stream ids are a counter, so a view with a narrower scope could otherwise
/// open a stream first and read what its producer, running with the opener's
/// permissions, sends.
#[tokio::test]
async fn a_stream_cannot_be_opened_by_another_view() {
    let secret = Registration::stream("m.Secret", OPEN, |ctx: Ctx, _, out: Emitter| async move {
        out.send(Payload::encode(&format!("for {}", ctx.window)).expect("encodes"))
            .await
    });
    let s = Server::new(with_views(Options::new(registry(&[], vec![secret]))));
    let r = send(
        &s,
        Method::POST,
        "/__krate/call",
        &[("x-test-view", "wide")],
        request(r#"{"calls":[{"id":1,"fn":"m.Secret"}]}"#),
    )
    .await;
    let v = Frames::new(r).next().await.expect("a result");
    let path = format!(
        "/__krate/stream/{}",
        v.get("stream").and_then(Value::as_str).expect("id")
    );
    for headers in [
        &[("x-test-view", "narrow")][..],
        &[("x-test-view", "narrow"), ("x-krate-window", "wide")],
        &[("x-krate-window", "wide")],
    ] {
        assert_eq!(
            send(&s, Method::GET, &path, headers, Bytes::new())
                .await
                .status,
            404,
            "{headers:?}"
        );
    }
    let r = send(
        &s,
        Method::GET,
        &path,
        &[("x-test-view", "wide")],
        Bytes::new(),
    )
    .await;
    assert_eq!(r.status, 200, "the opener can still read it");
    assert_eq!(Frames::new(r).json().await, r#"{"v":"for wide"}"#);
}

/// The permission check gets the view the platform reported, not the header
/// the page set.
#[tokio::test]
async fn gates_see_the_native_identity() {
    let (level, _) = watch::channel(Some(Payload::from_json("7")));
    let list = vec![
        Registration::signal("p.Level", Access::Permission("fs".into()), move || {
            level.subscribe()
        }),
        Registration::func("p.Read", Access::Permission("fs".into()), |_, _| async {
            Ok(Payload::null())
        }),
    ];
    let reg = registry(&["fs", "kv"], list);
    reg.permissions()
        .scope("narrow", &["kv"])
        .expect("a subset");
    let s = Server::new(with_views(Options::new(reg)));
    for forged in ["", "wide"] {
        let headers = [("x-test-view", "narrow"), ("x-krate-window", forged)];
        let r = send(
            &s,
            Method::GET,
            "/__krate/signals?names=p.Level",
            &headers,
            Bytes::new(),
        )
        .await;
        assert_eq!(
            error_code(&Frames::new(r).next().await.expect("a frame")),
            Some("permission_denied")
        );
        let r = send(
            &s,
            Method::POST,
            "/__krate/call",
            &headers,
            request(r#"{"calls":[{"id":1,"fn":"p.Read"}]}"#),
        )
        .await;
        assert_eq!(
            error_code(&Frames::new(r).next().await.expect("a frame")),
            Some("permission_denied")
        );
    }
    let r = send(
        &s,
        Method::GET,
        "/__krate/signals?names=p.Level",
        &[("x-test-view", "wide")],
        Bytes::new(),
    )
    .await;
    assert_eq!(Frames::new(r).json().await, r#"{"sig":"p.Level","v":7}"#);
}

#[tokio::test]
async fn the_private_socket_reaches_host_only_ids_without_permissions() {
    let list = vec![
        Registration::func("p.Read", Access::Permission("fs".into()), |_, _| async {
            Ok(Payload::from_json("1"))
        }),
        Registration::func("p.Host", Access::HostOnly, |_, _| async {
            Ok(Payload::from_json("2"))
        }),
    ];
    let reg = registry(&["kv"], list);
    let invoked = reg
        .invoke(Ctx::default(), "p.Read", Payload::no_args())
        .await
        .expect("trusted");
    assert_eq!(invoked.json(), "1");
    let mut o = Options::new(reg);
    o.trusted = true;
    let s = Server::new(o);
    let mut f = call(&s, "", r#"{"calls":[{"id":1,"fn":"p.Read"}]}"#).await;
    assert_eq!(f.json().await, r#"{"id":1,"ok":1}"#);
    let mut f = call(&s, "", r#"{"calls":[{"id":1,"fn":"p.Host"}]}"#).await;
    assert_eq!(f.json().await, r#"{"id":1,"ok":2}"#);
}

#[tokio::test]
async fn signals_send_the_current_value_and_every_change() {
    let (count, _) = watch::channel(Some(Payload::from_json("1")));
    let (title, _) = watch::channel(None);
    let (count, title) = (Arc::new(count), Arc::new(title));
    let (c, t) = (count.clone(), title.clone());
    let list = vec![
        Registration::signal("m.Count", OPEN, move || c.subscribe()),
        Registration::signal("m.Title", OPEN, move || t.subscribe()),
    ];
    let s = Server::new(Options::new(registry(&[], list)));
    let r = send(
        &s,
        Method::GET,
        "/__krate/signals?names=m.Count,m.Missing,m.Title,m.Count",
        &[],
        Bytes::new(),
    )
    .await;
    let mut f = Frames::new(r);
    let first = f.next().await.expect("a frame");
    assert_eq!(
        first.get("sig"),
        Some(&Value::String("m.Missing".into())),
        "unknown names come first"
    );
    assert_eq!(error_code(&first), Some("not_found"));
    assert_eq!(f.json().await, r#"{"sig":"m.Count","v":1}"#);
    // A signal without a value yet sends nothing until it has one.
    title.send_replace(Some(Payload::from_json("\"hello\"")));
    assert_eq!(f.json().await, r#"{"sig":"m.Title","v":"hello"}"#);
    count.send_replace(Some(Payload::from_json("2")));
    assert_eq!(f.json().await, r#"{"sig":"m.Count","v":2}"#);
}

/// Some webviews hold back the end of a burst. One empty frame follows when
/// the stream goes quiet, and an idle stream sends nothing.
#[tokio::test(start_paused = true)]
async fn an_empty_frame_follows_a_burst_of_signals() {
    let (level, _) = watch::channel(Some(Payload::from_json("1")));
    let level = Arc::new(level);
    let source = level.clone();
    let reg = registry(
        &[],
        vec![Registration::signal("m.Level", OPEN, move || {
            source.subscribe()
        })],
    );
    let s = Server::new(Options::new(reg));
    let mut r = Request::new(Method::GET, "/__krate/signals?names=m.Level");
    r.quiet_flush = Some(Duration::from_secs(1));
    let response = s.clone().handle(r).await;
    let (tx, mut seen) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut body = response.body;
        while let Some(c) = body.chunk().await {
            tx.send(Frame::parse(c).expect("one frame").json().to_owned())
                .expect("open");
        }
    });
    // The burst lasts longer than the delay, but each gap is shorter.
    for v in ["2", "3"] {
        tokio::time::sleep(Duration::from_millis(750)).await;
        level.send_replace(Some(Payload::from_json(v)));
    }
    tokio::time::sleep(Duration::from_secs(10)).await;
    level.send_replace(Some(Payload::from_json("4")));
    tokio::time::sleep(Duration::from_millis(10)).await;
    let mut got = Vec::new();
    while let Ok(f) = seen.try_recv() {
        got.push(f);
    }
    let v = |n: i32| format!(r#"{{"sig":"m.Level","v":{n}}}"#);
    assert_eq!(got, [v(1), v(2), v(3), "{}".into(), v(4)]);
}

fn site() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    for (name, data) in [
        ("dist/index.html", "<h1>home</h1>"),
        ("dist/about/index.html", "about"),
        ("dist/docs.html", "docs"),
        ("dist/assets/app.js", "console.log(1)"),
        ("dist/assets/mod.wasm", "\0asm"),
        ("dist/assets/blob.unknownext", "zz"),
        ("dist/404.html", "custom 404"),
        ("dist/tasks/[id]/index.html", "task shell"),
        ("dist/caf\u{e9} #1.txt", "name"),
        ("dist/empty/keep", "k"),
        ("secret.txt", "secret"),
    ] {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(path, data).expect("file");
    }
    dir
}

fn site_server(dir: &tempfile::TempDir, fallback: &str) -> Arc<Server> {
    let mut o = Options::new(registry(&[], vec![]));
    o.assets = Some(Arc::new(DirAssets::new(dir.path().join("dist"))));
    o.fallbacks = RouteMatcher::new([
        ("/tasks/[id]", "tasks/[id]/index.html"),
        ("/away/[x]", fallback),
    ])
    .expect("routes");
    Server::new(o)
}

#[tokio::test]
async fn static_files_and_fallbacks() {
    let dir = site();
    let s = site_server(&dir, "../secret.txt");
    let html = "text/html; charset=utf-8";
    for (path, status, body, ctype) in [
        ("/", 200, "<h1>home</h1>", html),
        ("/index.html?x=1", 200, "<h1>home</h1>", html),
        ("/about", 200, "about", html),
        ("/about//", 200, "about", html),
        ("/docs", 200, "docs", html),
        (
            "/assets/app.js",
            200,
            "console.log(1)",
            "text/javascript; charset=utf-8",
        ),
        ("/assets/mod.wasm", 200, "\0asm", "application/wasm"),
        (
            "/assets/blob.unknownext",
            200,
            "zz",
            "application/octet-stream",
        ),
        ("/tasks/123", 200, "task shell", html),
        (
            "/caf%C3%A9%20%231.txt",
            200,
            "name",
            "text/plain; charset=utf-8",
        ),
        ("/missing", 404, "custom 404", html),
        ("/empty", 404, "custom 404", html),
        // A fallback that points outside is no way out either.
        ("/away/x", 404, "custom 404", html),
    ] {
        let r = send(&s, Method::GET, path, &[], Bytes::new()).await;
        assert_eq!(
            (r.status.as_u16(), r.content_type()),
            (status, ctype),
            "{path}"
        );
        let h = |n: &str| {
            r.headers
                .get(n)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned()
        };
        assert_eq!(h("cache-control"), "no-cache", "{path}");
        assert_eq!(h("content-length"), body.len().to_string(), "{path}");
        assert_eq!(h("x-content-type-options"), "nosniff");
        assert_eq!(h("content-security-policy"), DEFAULT_CSP);
        assert_eq!(r.body.collect().await, body.as_bytes(), "{path}");
    }
    let r = send(&s, Method::HEAD, "/about", &[], Bytes::new()).await;
    assert_eq!(r.headers["content-length"], "5");
    assert!(r.body.collect().await.is_empty());
    assert_eq!(
        send(&s, Method::POST, "/about", &[], Bytes::new())
            .await
            .status,
        StatusCode::METHOD_NOT_ALLOWED
    );
}

#[tokio::test]
async fn static_paths_cannot_leave_the_site() {
    let dir = site();
    let s = site_server(&dir, "index.html");
    for path in [
        "/../secret.txt",
        "/assets/../../secret.txt",
        "/%2e%2e/secret.txt",
        "/assets/..%2f..%2fsecret.txt",
        "/..",
        "/assets/..",
        "/assets\\..\\..\\secret.txt",
        "/%5c..%5csecret.txt",
        "/a%00b",
        "/%",
        "/%ff",
        "secret.txt",
    ] {
        let r = send(&s, Method::GET, path, &[], Bytes::new()).await;
        assert_eq!(r.status, 400, "{path}");
        assert!(!r.body.collect().await.starts_with(b"secret"), "{path}");
    }
}

#[tokio::test]
async fn a_large_file_is_streamed_whole() {
    let dir = site();
    let data: Vec<u8> = (0..3_000_000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    std::fs::write(dir.path().join("dist/big.bin"), &data).expect("file");
    let s = site_server(&dir, "index.html");
    let r = send(&s, Method::GET, "/big.bin", &[], Bytes::new()).await;
    assert!(matches!(r.body, Body::Stream(_)));
    assert_eq!(r.headers["content-length"], data.len().to_string().as_str());
    assert!(r.body.collect().await == data, "the bytes differ");
}

#[test]
fn an_owner_replaces_only_its_own_ids() {
    let reg = registry(&[], vec![answers("a.X", "1"), answers("a.Y", "1")]);
    assert!(
        reg.register("other", [answers("a.X", "2")]).is_err(),
        "taken by another owner"
    );
    assert!(
        reg.register("other", [answers("b.X", "2"), answers("b.X", "3")])
            .is_err(),
        "twice in one list"
    );
    assert_eq!(
        reg.ids(""),
        ["a.X", "a.Y"],
        "a refused list changes nothing"
    );
    reg.register("test", [answers("a.X", "2")])
        .expect("its own ids");
    reg.register("other", [answers("a.Y", "2")])
        .expect("a.Y is free now");
    assert_eq!(reg.ids("a."), ["a.X", "a.Y"]);
}
