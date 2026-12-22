//! Real windows. Runs only with `KRATE_NATIVE_GUI=1`, because it needs a
//! display and the system webview. Ported from `platform/linux/gui_test.go`.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use http::{Method, StatusCode};
use krate_native_platform::{
    App, AppHandle, Body, Event, Handler, ORIGIN, Options, Request, Response, ResponseFuture,
    ViewRef, WindowOptions, WindowRef,
};
use serde_json::Value;
use tokio::sync::{Mutex, mpsc};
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
    const rd = (await fetch("/stream")).body.getReader();
    const dec = new TextDecoder();
    rep.arrivals = []; rep.text = "";
    for (;;) {
      const {done, value} = await rd.read();
      if (done) break;
      rep.arrivals.push(Date.now());
      rep.text += dec.decode(value);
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
    stream_ended: Arc<Mutex<u128>>,
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

impl Handler for Site {
    fn handle(self: Arc<Self>, r: Request) -> ResponseFuture {
        Box::pin(async move {
            let html = "text/html; charset=utf-8";
            match r.path() {
                "/" => Response::full(StatusCode::OK, html, PAGE),
                "/blank" => {
                    Response::full(StatusCode::OK, html, "<!doctype html><title>blank</title>")
                }
                "/echo" => {
                    let mut out =
                        Response::full(StatusCode::OK, "application/octet-stream", r.body.clone());
                    if let Some(v) = r.headers.get("x-test") {
                        out.headers.insert("x-echo-test", v.clone());
                    }
                    out
                }
                "/stream" => {
                    let (tx, rx) = mpsc::channel(1);
                    let ended = self.stream_ended.clone();
                    tokio::spawn(async move {
                        for i in 0..5 {
                            *ended.lock().await = now_ms();
                            if tx.send(Bytes::from(format!("chunk-{i};"))).await.is_err() {
                                return;
                            }
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    });
                    let mut out = Response::text(StatusCode::OK, "");
                    out.body = Body::Stream(rx);
                    out
                }
                "/hang" => {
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
    stream_ended: Arc<Mutex<u128>>,
}

async fn soon<T>(what: &str, f: impl Future<Output = Option<T>>) -> T {
    timeout(Duration::from_secs(20), f)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
        .unwrap_or_else(|| panic!("{what}: the sender is gone"))
}

impl Test {
    async fn open(&mut self, path: &str) -> (WindowRef, ViewRef) {
        let options = WindowOptions {
            title: format!("test {path}"),
            width: 640,
            height: 480,
            resizable: true,
            path: path.into(),
            ..WindowOptions::default()
        };
        let ids = self
            .app
            .call(move |d| d.open_window(options))
            .await
            .expect("running")
            .expect("a window");
        let (window, view) = ids;
        let want = Event::Loaded {
            window,
            view,
            path: path.into(),
        };
        self.wait(&want).await;
        ids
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
        self.app
            .call(move |d| d.close_window(window))
            .await
            .expect("running")
            .expect("a live window");
        self.wait(&Event::WindowClosed(window)).await;
    }

    async fn report(&mut self, from: ViewRef) -> Value {
        let (view, report) = soon("a report", self.reports.recv()).await;
        assert_eq!(view, Some(from), "the request names the view that sent it");
        report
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
        let arrivals: Vec<u64> = r["arrivals"]
            .as_array()
            .expect("times")
            .iter()
            .filter_map(Value::as_u64)
            .collect();
        assert!(
            arrivals.len() >= 3,
            "the stream came in {} reads",
            arrivals.len()
        );
        let last_write = *self.stream_ended.lock().await;
        assert!(
            u128::from(arrivals[0]) < last_write,
            "the first chunk waited for the last one"
        );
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
            "window.ac = new AbortController(); fetch('/hang', {signal: ac.signal}).then(r => r.body.getReader().read()).catch(() => {})",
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
        self.app
            .call(move |d| d.set_title(w1, "new \0title").and(d.set_size(w1, 500, 400)))
            .await
            .expect("running")
            .expect("alive");
        self.close(w1).await;
        let gone = self
            .app
            .call(move |d| d.set_title(w1, "x"))
            .await
            .expect("running");
        assert!(gone.is_err(), "a closed window takes no title");
        self.eval(v2, "window.close()").await;
        self.wait(&Event::WindowClosed(w2)).await;
    }

    async fn stress(&mut self) {
        let (window, view) = self.open("/blank").await;
        self.eval(view, STRESS).await;
        assert_eq!(self.report(view).await["bad"], 0);
        self.close(window).await;
    }
}

fn main() {
    if std::env::var("KRATE_NATIVE_GUI").as_deref() != Ok("1") {
        println!("test result: ok. skipped: set KRATE_NATIVE_GUI=1 to open real windows");
        return;
    }
    let started = Instant::now();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime");
    let (event_tx, events) = mpsc::unbounded_channel();
    let (reports_tx, reports) = mpsc::unbounded_channel();
    let (aborted_tx, aborted) = mpsc::unbounded_channel();
    let stream_ended = Arc::new(Mutex::new(0));
    let app = App::new(Options {
        app_id: "dev.krate.guitest".into(),
        handler: Arc::new(Site {
            reports: reports_tx,
            aborted: aborted_tx,
            stream_ended: stream_ended.clone(),
        }),
        runtime: runtime.handle().clone(),
        on_event: Box::new(move |_, e| drop(event_tx.send(e))),
        debug: true,
        memory: Default::default(),
        features: Default::default(),
        keep_alive: true,
    })
    .expect("the app starts");
    let mut test = Test {
        app: app.handle(),
        events,
        reports,
        aborted,
        stream_ended,
    };
    let handle = app.handle();
    let passed = Arc::new(AtomicBool::new(false));
    let done = passed.clone();
    runtime.spawn(async move {
        let run = tokio::spawn(async move {
            test.page(started).await;
            println!("test page ... ok");
            test.navigation_lock().await;
            println!("test navigation_lock ... ok");
            test.abort().await;
            println!("test abort ... ok");
            test.two_windows().await;
            println!("test two_windows ... ok");
            test.stress().await;
            println!("test stress ... ok");
        });
        done.store(run.await.is_ok(), Ordering::SeqCst);
        handle.quit();
    });
    let handle = app.handle();
    app.run(|_| {}).expect("the loop runs");
    let after = runtime.block_on(handle.call(|_| ()));
    assert!(after.is_err(), "a call after the loop ended must not hang");
    if !passed.load(Ordering::SeqCst) {
        println!("test result: FAILED");
        std::process::exit(1);
    }
    println!("test result: ok. 5 passed");
}
