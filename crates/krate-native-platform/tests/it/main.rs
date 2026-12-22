//! Real windows. Runs only with `KRATE_NATIVE_GUI=1`, because it needs a
//! display and the system webview. Ported from `platform/linux/gui_test.go`.

mod system_ui;
mod views;

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::{Method, StatusCode};
use krate_native_platform::{
    App, AppHandle, Body, Event, Handler, ORIGIN, Options, Request, Response, ResponseFuture,
    ViewEventKind, ViewRef, WindowCommand, WindowEventKind, WindowOptions, WindowRef,
};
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
    const rd = (await fetch("/stream")).body.getReader();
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
    let app = App::new(Options {
        app_id: "dev.krate.guitest".into(),
        handler: Arc::new(Site {
            reports: reports_tx,
            aborted: aborted_tx,
            chunk_read: Notify::new(),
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
    };
    let handle = app.handle();
    let passed = Arc::new(AtomicBool::new(false));
    let done = passed.clone();
    runtime.spawn(async move {
        let run = tokio::spawn(async move {
            // Arguments choose scenarios by name.
            let only: Vec<String> = std::env::args().skip(1).collect();
            let mut ran = 0;
            macro_rules! run {
                ($($name:ident $(($arg:expr))?),* $(,)?) => {$(
                    let name = stringify!($name);
                    if only.is_empty() || only.iter().any(|o| o == name) {
                        let begun = Instant::now();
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
                release_and_restore,
                clipboard,
                dialogs,
                menus,
                context_menus,
            );
            assert!(ran > 0, "no scenario is called {only:?}");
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
    println!("test result: ok.");
}
