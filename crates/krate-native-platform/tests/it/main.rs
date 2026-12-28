//! Real windows. Runs only with `KRATE_NATIVE_GUI=1`, because it needs a
//! display and the system webview. Ported from `platform/linux/gui_test.go`.
//!
//! Each scenario runs in a process of its own, so that one that fails or
//! hangs hides nothing about the others. `KRATE_NATIVE_TRACE=1` prints every
//! request and event; one that fails always tells what it saw last.

mod chrome;
mod contents;
mod cookies;
mod downloads;
mod everywhere;
mod input;
mod permissions;
mod remote;
mod system_ui;
mod views;

use std::collections::VecDeque;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::{Method, StatusCode};
use krate_native_platform::{
    App, AppHandle, Body, Event, Handler, ORIGIN, Options, Request, Response, ResponseFuture,
    ViewEventKind, ViewRef, WindowCommand, WindowEventKind, WindowOptions, WindowRef,
};
use krate_native_proto::manifest::Features;
use serde_json::Value;
use tokio::sync::{Notify, mpsc};
use tokio::time::timeout;

const PAGE: &str = r#"<!doctype html><html><head><meta charset="utf-8"><title>t</title></head><body>caf&eacute;<script>
(async () => {
  const rep = {errors: []};
  const step = async (name, fn) => { try { await fn(); } catch (e) { rep.errors.push(name + ": " + e); } };
  await step("echo", async () => {
    const data = new Uint8Array(3000000);
    for (let i = 0; i < data.length; i++) data[i] = (i * 31 + 7) & 255;
    const r = await fetch("/echo?q=1", {method: "POST", headers: {"x-test": "hello"}, body: data});
    const back = new Uint8Array(await r.arrayBuffer());
    rep.echo = r.status === 200 && back.length === data.length && back.every((v, i) => v === data[i]);
    rep.header = r.headers.get("x-echo-test");
  });
  await step("stream", async () => {
    const rd = (await fetch("/__krate/stream/chunks")).body.getReader();
    const dec = new TextDecoder();
    rep.reads = 0; rep.text = "";
    for (;;) {
      const {done, value} = await rd.read();
      if (done) break;
      rep.reads++;
      rep.text += dec.decode(value);
      await fetch("/read", {method: "POST"});
    }
  });
  await step("big", async () => {
    const b = new Uint8Array(await (await fetch("/big")).arrayBuffer());
    rep.big = b.length === 5 << 20 && b.every((v, i) => v === ((i * 7) >> 3 & 255));
  });
  await step("env", async () => {
    rep.origin = location.origin;
    rep.secure = isSecureContext && typeof crypto.subtle.digest === "function";
    rep.charset = document.characterSet;
    localStorage.setItem("k", "v");
    rep.local = localStorage.getItem("k");
    rep.ctype = (await fetch("/ctype")).headers.get("content-type");
    rep.missing = (await fetch("/nope")).status;
    rep.empty = (await fetch("/nocontent", {method: "POST"})).status;
  });
  await fetch("/report", {method: "POST", body: JSON.stringify(rep)});
})();
</script></body></html>"#;

/// Posts many bodies at once: WebKit crashes when a body stream is touched
/// off the main thread.
const STRESS: &str = r#"(async () => {
  const sizes = [0, 1, 17, 4096, 20000, 65536, 300000];
  let bad = 0;
  for (let round = 0; round < 6; round++) {
    await Promise.all(Array.from({length: 80}, async (_, i) => {
      const n = sizes[(i + round) % sizes.length];
      const data = new Uint8Array(n);
      for (let j = 0; j < n; j++) data[j] = (j * 7 + i) & 255;
      const back = new Uint8Array(await (await fetch("/echo", {method: "POST", body: data})).arrayBuffer());
      if (back.length !== n || back.some((v, j) => v !== data[j])) bad++;
    }));
  }
  fetch("/report", {method: "POST", body: JSON.stringify({bad})});
})()"#;

struct Site {
    reports: mpsc::UnboundedSender<(Option<ViewRef>, Value)>,
    aborted: mpsc::UnboundedSender<()>,
    chunk_read: Notify,
}

/// What happened lately, for a scenario that fails.
static SEEN: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
static STARTED: OnceLock<Instant> = OnceLock::new();

fn note(what: String) {
    let line = format!(
        "  {:>6} ms {what}",
        STARTED.get_or_init(Instant::now).elapsed().as_millis()
    );
    if std::env::var_os("KRATE_NATIVE_TRACE").is_some() {
        println!("{line}");
    }
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    seen.push_back(line);
    if seen.len() > 60 {
        seen.pop_front();
    }
}

impl Handler for Site {
    fn handle(self: Arc<Self>, r: Request) -> ResponseFuture {
        // The stress sends hundreds of these.
        if r.path() != "/echo" {
            let view = r.view.map(|v| v.0);
            let (path, query) = (r.path(), r.query_param("").unwrap_or_default());
            note(format!("{} {path} {query} from view {view:?}", r.method));
        }
        Box::pin(async move {
            let html = "text/html; charset=utf-8";
            match r.path() {
                "/" => Response::full(StatusCode::OK, html, PAGE),
                "/blank" => {
                    Response::full(StatusCode::OK, html, "<!doctype html><title>blank</title>")
                }
                // Longer than its window, but not at once.
                "/grows" => {
                    let page = "<!doctype html><title>grows</title><body><script>\
                        setTimeout(() => document.body.style.height = '5000px', 200)</script>";
                    Response::full(StatusCode::OK, html, page)
                }
                "/echo" => {
                    let mut out =
                        Response::full(StatusCode::OK, "application/octet-stream", r.body.clone());
                    if let Some(v) = r.headers.get("x-test") {
                        out.headers.insert("x-echo-test", v.clone());
                    }
                    out
                }
                "/__krate/stream/chunks" => {
                    let (tx, rx) = mpsc::channel(1);
                    let site = self.clone();
                    tokio::spawn(async move {
                        for i in 0..5 {
                            if tx.send(Bytes::from(format!("chunk-{i};"))).await.is_err() {
                                return;
                            }
                            // The next chunk waits until the page has read
                            // this one, which a buffered body never lets it.
                            site.chunk_read.notified().await;
                        }
                    });
                    let mut out = Response::text(StatusCode::OK, "");
                    out.body = Body::Stream(rx);
                    out
                }
                "/read" => {
                    self.chunk_read.notify_one();
                    Response::new(StatusCode::NO_CONTENT)
                }
                "/__krate/stream/hang" => {
                    let (tx, rx) = mpsc::channel(1);
                    let site = self.clone();
                    tokio::spawn(async move {
                        let _ = tx.send(Bytes::from_static(b"first")).await;
                        let _ = site.reports.send((r.view, "hanging".into()));
                        tx.closed().await;
                        let _ = site.aborted.send(());
                    });
                    let mut out = Response::text(StatusCode::OK, "");
                    out.body = Body::Stream(rx);
                    out
                }
                "/big" => {
                    let data: Vec<u8> = (0..5usize << 20).map(|i| ((i * 7) >> 3) as u8).collect();
                    Response::full(StatusCode::OK, "application/octet-stream", data)
                }
                "/file" => downloads::file(),
                "/ctype" => Response::full(StatusCode::OK, "application/json", "{}"),
                "/nocontent" => Response::new(StatusCode::NO_CONTENT),
                "/report" if r.method == Method::POST => {
                    let v = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
                    let _ = self.reports.send((r.view, v));
                    Response::new(StatusCode::NO_CONTENT)
                }
                _ => Response::text(StatusCode::NOT_FOUND, "missing"),
            }
        })
    }
}

struct Test {
    app: AppHandle,
    events: mpsc::UnboundedReceiver<Event>,
    reports: mpsc::UnboundedReceiver<(Option<ViewRef>, Value)>,
    aborted: mpsc::UnboundedReceiver<()>,
}

/// How long anything may take before it counts as broken. Nothing here takes
/// that long by itself, so a slow machine only makes a test slower.
pub const PATIENCE: Duration = Duration::from_secs(120);

async fn soon<T>(what: &str, f: impl Future<Output = Option<T>>) -> T {
    note(format!("waiting for {what}"));
    timeout(PATIENCE, f)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
        .unwrap_or_else(|| panic!("{what}: the sender is gone"))
}

impl Test {
    /// Everything that can be told about the app from the outside.
    async fn describe(app: &AppHandle) {
        println!("--- what happened last");
        for line in SEEN.lock().unwrap_or_else(PoisonError::into_inner).iter() {
            println!("{line}");
        }
        println!("--- the windows");
        let limit = Duration::from_secs(5);
        match timeout(limit, input::describe(app)).await {
            Ok(text) => println!("{text}"),
            Err(_) => println!("the main thread does not answer"),
        }
        let states = app.call(|d| {
            for n in 1..20 {
                if let Ok(state) = d.window_state(WindowRef(n)) {
                    println!("window {n}: {state:?}");
                }
                if let Ok(path) = d.view_path(ViewRef(n)) {
                    let js = "fetch('/told?=' + encodeURIComponent(JSON.stringify([location.href, document.readyState, document.visibilityState, innerWidth, innerHeight, document.hasFocus()])))";
                    let asked = d.eval(ViewRef(n), js);
                    println!("view {n}: at {path}, asked it for more: {asked:?}");
                }
            }
        });
        if timeout(limit, states).await.is_ok() {
            // The pages answer with a request, which is in the notes.
            tokio::time::sleep(Duration::from_secs(1)).await;
            for line in SEEN.lock().unwrap_or_else(PoisonError::into_inner).iter() {
                if line.contains("/told") {
                    println!("{line}");
                }
            }
        }
    }

    async fn open(&mut self, path: &str) -> (WindowRef, ViewRef) {
        self.open_with(path, WindowOptions::default()).await
    }

    async fn open_with(&mut self, path: &str, options: WindowOptions) -> (WindowRef, ViewRef) {
        let options = WindowOptions {
            title: format!("test {path}"),
            width: 640,
            height: 480,
            resizable: true,
            path: path.into(),
            ..options
        };
        let ids = self
            .app
            .call(move |d| d.open_window(options))
            .await
            .expect("running")
            .expect("a window");
        self.loaded(ids.1, path).await;
        ids
    }

    async fn loaded(&mut self, view: ViewRef, path: &str) {
        self.wait(&Event::View {
            view,
            kind: ViewEventKind::Navigated,
            path: path.into(),
        })
        .await;
    }

    async fn wait(&mut self, want: &Event) {
        loop {
            let got = soon(&format!("{want:?}"), self.events.recv()).await;
            if got == *want {
                return;
            }
        }
    }

    async fn eval(&self, view: ViewRef, js: &str) {
        let js = js.to_owned();
        self.app
            .call(move |d| d.eval(view, &js))
            .await
            .expect("running")
            .expect("a live view");
    }

    async fn close(&mut self, window: WindowRef) {
        // This app stays without a window, so closing the last one releases
        // it, and closing it again closes it.
        self.app
            .call(move |d| {
                d.control(window, WindowCommand::Close)?;
                let _ = d.control(window, WindowCommand::Close);
                krate_native_platform::Result::Ok(())
            })
            .await
            .expect("running")
            .expect("a live window");
        self.closed(window).await;
    }

    async fn closed(&mut self, window: WindowRef) {
        let kind = WindowEventKind::Closed;
        self.wait(&Event::Window { window, kind }).await;
    }

    async fn report(&mut self, from: ViewRef) -> Value {
        let (view, report) = soon("a report", self.reports.recv()).await;
        assert_eq!(view, Some(from), "the request names the view that sent it");
        report
    }

    /// Asks a page until an expression has this value.
    async fn until_page(&mut self, view: ViewRef, js: &str, want: impl Into<Value>) {
        let want = want.into();
        let ask = format!("fetch('/report', {{method: 'POST', body: JSON.stringify({js})}})");
        let end = Instant::now() + PATIENCE;
        loop {
            self.eval(view, &ask).await;
            let is = self.report(view).await;
            if is == want {
                return;
            }
            assert!(Instant::now() < end, "{js} is {is}, never {want}");
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    async fn page(&mut self, started: Instant) {
        let (window, view) = self.open("/").await;
        println!(
            "  first load event after {} ms",
            started.elapsed().as_millis()
        );
        let r = self.report(view).await;
        assert_eq!(r["errors"], serde_json::json!([]), "{r}");
        for (key, want) in [
            ("echo", Value::Bool(true)),
            ("header", "hello".into()),
            ("text", "chunk-0;chunk-1;chunk-2;chunk-3;chunk-4;".into()),
            ("big", true.into()),
            ("origin", ORIGIN.into()),
            ("secure", true.into()),
            ("charset", "UTF-8".into()),
            ("local", "v".into()),
            ("ctype", "application/json".into()),
            ("missing", 404.into()),
            ("empty", 204.into()),
        ] {
            assert_eq!(r[key], want, "{key}: {r}");
        }
        assert_eq!(r["reads"], 5, "each chunk came by itself");
        self.close(window).await;
    }

    async fn navigation_lock(&mut self) {
        let (window, view) = self.open("/blank").await;
        for url in ["https://example.invalid/away", "krate://other/x"] {
            self.eval(view, &format!("location.href = {url:?}")).await;
            self.wait(&Event::NavigationBlocked {
                view,
                url: url.into(),
            })
            .await;
        }
        self.eval(
            view,
            "fetch('/report', {method: 'POST', body: JSON.stringify(location.href)})",
        )
        .await;
        assert_eq!(self.report(view).await, format!("{ORIGIN}/blank"));
        self.close(window).await;
    }

    async fn abort(&mut self) {
        let (window, view) = self.open("/blank").await;
        self.eval(
            view,
            "window.ac = new AbortController(); fetch('/__krate/stream/hang', {signal: ac.signal}).then(r => r.body.getReader().read()).catch(() => {})",
        )
        .await;
        assert_eq!(self.report(view).await, "hanging");
        assert!(self.aborted.try_recv().is_err(), "ended too early");
        self.eval(view, "ac.abort()").await;
        soon("the canceled response", self.aborted.recv()).await;
        self.close(window).await;
    }

    async fn two_windows(&mut self) {
        let (w1, v1) = self.open("/blank").await;
        let (w2, v2) = self.open("/blank").await;
        assert!(w1 != w2 && v1 != v2);
        for view in [v2, v1] {
            self.eval(view, "fetch('/report', {method: 'POST', body: '1'})")
                .await;
            assert_eq!(self.report(view).await, 1);
        }
        self.eval(v1, "window.close()").await;
        self.closed(w1).await;
        let gone = self
            .app
            .call(move |d| d.control(w1, WindowCommand::Show))
            .await
            .expect("running");
        assert!(gone.is_err(), "a closed window takes no commands");
        self.close(w2).await;
    }

    async fn stress(&mut self) {
        let (window, view) = self.open("/blank").await;
        self.eval(view, STRESS).await;
        assert_eq!(self.report(view).await["bad"], 0);
        self.close(window).await;
    }
}

/// The time a scenario has. On the runners of macOS in CI the icon service takes
/// more than five minutes at times, and a program waits for it with its first
/// alert.
fn limit(scenario: &str) -> Duration {
    let long = cfg!(target_os = "macos") && scenario == "dialogs";
    Duration::from_secs(if long { 900 } else { 600 })
}

const SCENARIOS: &[&str] = &[
    "page",
    "navigation_lock",
    "abort",
    "two_windows",
    "stress",
    "controls",
    "views",
    "sizes_at_the_answer",
    "release_and_restore",
    "clipboard",
    "dialogs",
    "menus",
    "context_menus",
    "chrome",
    "tray",
    "shortcuts",
    "downloads",
    "cookies",
    "contents",
    "permissions",
    "remote",
    "remote_rules",
    #[cfg(target_os = "linux")]
    "remote_tls",
];

/// Runs every scenario in a process of its own.
fn run_all() -> ! {
    let program = std::env::current_exe().expect("this program");
    let mut failed = Vec::new();
    let mut scenarios = SCENARIOS.to_vec();
    if cfg!(target_os = "macos") {
        // The icon service starts while the others run.
        std::thread::spawn(input::ask_for_icon);
        scenarios.sort_by_key(|name| *name == "dialogs");
    }
    for name in scenarios {
        println!("--- scenario {name}");
        let mut child = std::process::Command::new(&program)
            .arg(name)
            .spawn()
            .expect("the scenario starts");
        // Longer than its own limits: this is for a main thread that hangs
        // before or after the scenario.
        let end = Instant::now() + limit(name) + Duration::from_secs(150);
        let status = loop {
            match child.try_wait().expect("waited") {
                Some(status) => break status.to_string(),
                None if Instant::now() > end => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break "killed: it hung".into();
                }
                None => std::thread::sleep(Duration::from_millis(50)),
            }
        };
        if !status.ends_with(": 0") {
            println!("test {name} ... FAILED ({status})");
            failed.push(name);
        }
    }
    if failed.is_empty() {
        println!("test result: ok. {} scenarios", SCENARIOS.len());
        std::process::exit(0);
    }
    println!("test result: FAILED. {}", failed.join(", "));
    std::process::exit(1);
}

fn main() {
    // Arguments choose scenarios by name.
    // Cargo may forward libtest options even though this binary owns its main thread.
    let mut only = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--list" => {
                for name in SCENARIOS {
                    println!("{name}: test");
                }
                return;
            }
            "--nocapture" | "--no-capture" | "--exact" | "--show-output" | "--quiet" | "-q" => {}
            "--test-threads" => {
                args.next().expect("--test-threads requires a count");
            }
            option if option.starts_with("--test-threads=") => {}
            name if SCENARIOS.contains(&name) => only.push(arg),
            _ => panic!("unknown scenario or option {arg:?}, use --list"),
        }
    }
    if std::env::var("KRATE_NATIVE_GUI").as_deref() != Ok("1") {
        println!("test result: ok. skipped: set KRATE_NATIVE_GUI=1 to open real windows");
        return;
    }
    if only.is_empty() {
        run_all();
    }
    let permissions = only.iter().any(|o| o == "permissions");
    let own_limit = limit(&only[0]);
    // SAFETY: there is no second thread yet.
    unsafe { std::env::set_var("KRATE_NATIVE_SETTLE_MS", "60000") };
    if permissions {
        permissions::made_up_devices();
    }
    #[cfg(windows)]
    input::start();
    let started = *STARTED.get_or_init(Instant::now);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime");
    let (event_tx, events) = mpsc::unbounded_channel();
    let (reports_tx, reports) = mpsc::unbounded_channel();
    let (aborted_tx, aborted) = mpsc::unbounded_channel();
    let app = App::new(Options {
        app_id: "dev.krate.guitest".into(),
        handler: Arc::new(Site {
            reports: reports_tx,
            aborted: aborted_tx,
            chunk_read: Notify::new(),
        }),
        runtime: runtime.handle().clone(),
        on_event: Box::new(move |_, e| {
            note(format!("{e:?}"));
            drop(event_tx.send(e));
        }),
        choose_download: downloads::chooser(),
        decide_permission: permissions::decider(),
        judge: remote::judge(),
        debug: true,
        memory: Default::default(),
        features: Features {
            webrtc: permissions,
            ..Features::default()
        },
        remote_port: None,
        icon: Some(include_bytes!("data/icon.png").to_vec()),
        extensions: false,
        keep_alive: true,
        agent: false,
        renderer: Default::default(),
    })
    .expect("the app starts");
    let mut test = Test {
        app: app.handle(),
        events,
        reports,
        aborted,
    };
    let handle = app.handle();
    let passed = Arc::new(AtomicBool::new(false));
    let done = passed.clone();
    let told = app.handle();
    #[cfg(target_os = "macos")]
    runtime.spawn(input::watch(app.handle()));
    runtime.spawn(async move {
        let run = tokio::spawn(async move {
            let mut ran = 0;
            macro_rules! run {
                ($($name:ident $(($arg:expr))?),* $(,)?) => {$(
                    let name = stringify!($name);
                    if only.iter().any(|o| o == name) {
                        let begun = Instant::now();
                        note(format!("scenario {name}"));
                        test.$name($($arg)?).await;
                        println!("test {name} ({} ms) ... ok", begun.elapsed().as_millis());
                        ran += 1;
                    }
                )*};
            }
            run!(
                page(started),
                navigation_lock,
                abort,
                two_windows,
                stress,
                controls,
                views,
                sizes_at_the_answer,
                release_and_restore,
                clipboard,
                dialogs,
                menus,
                context_menus,
                chrome,
                tray,
                shortcuts,
                downloads,
                cookies,
                contents,
                permissions,
                remote,
                remote_rules,
            );
            #[cfg(target_os = "linux")]
            run!(remote_tls);
            assert!(ran > 0, "no scenario is called {only:?}");
        });
        let ok = matches!(timeout(own_limit, run).await, Ok(Ok(())));
        if !ok {
            Test::describe(&told).await;
        }
        done.store(ok, Ordering::SeqCst);
        note("quitting".into());
        handle.quit();
        // A loop that does not end, or a webview that does not close.
        tokio::time::sleep(PATIENCE).await;
        println!("the app does not quit");
        std::process::exit(3);
    });
    let handle = app.handle();
    app.run(|_| {}).expect("the loop runs");
    let after = runtime.block_on(handle.call(|_| ()));
    assert!(after.is_err(), "a call after the loop ended must not hang");
    if !passed.load(Ordering::SeqCst) {
        println!("test result: FAILED");
        std::process::exit(1);
    }
    println!("test result: ok.");
}
