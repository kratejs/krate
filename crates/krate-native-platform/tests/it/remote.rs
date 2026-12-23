//! Pages of the web, from servers of this test. Ported from
//! `gui_remote_test.go`; what such a page must never reach is tried from the
//! page itself.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use krate_native_platform::layout::Placement;
use krate_native_platform::remote::{
    BadCertificate, Credentials, Judge, Level, LoginRequest, Partition, Policy, Remote,
    RemoteEvent, RemoteOptions, Rules, Verdict,
};
use krate_native_platform::site::SiteData;
use krate_native_platform::{
    Error, Event, ORIGIN, Result, ViewOptions, ViewRef, WindowCommand, WindowEventKind,
    WindowOptions, WindowRef,
};
use serde_json::{Value, json};
use tokio::time::sleep;

use crate::{PATIENCE, Test, soon};

/// A page that does what the app asks it to, through messages.
const PAGE: &str = r#"<!doctype html><title>web</title><body><script>
const say = v => window.krateRemote && krateRemote.postMessage(v);
addEventListener("message", async e => {
  const {run, id} = e.data;
  if (typeof run !== "string") return;
  try { say({ran: await (0, eval)(run) ?? null, from: e.origin, id}); }
  catch (e) { say({failed: String(e)}); }
});
say({at: location.href});
</script>"#;

/// Tries to look like the page around it.
const FRAME: &str = r#"<!doctype html><script>
const page = new URL(document.referrer).origin;
const text = ["", "0".repeat(32)].map(t => [t, page, '"forged"'].join("\n"));
for (const t of [...text, '"forged"']) {
  try { webkit.messageHandlers.krateRemote.postMessage(t); } catch {}
  try { chrome.webview.postMessage(t); } catch {}
}
try { krateRemote.postMessage("forged"); } catch {}
try { parent.krateRemote.postMessage("forged"); } catch {}
parent.postMessage("tried", "*");
</script>"#;

/// Tries everything that could bring a page to the app, and tells what came
/// of it.
const PROBE: &str = r#"(async app => {
  const out = {};
  const wait = ms => new Promise(r => setTimeout(r, ms));
  const attempt = async (name, f) => {
    try { out[name] = await Promise.race([f(), wait(1500).then(() => "nothing")]) ?? "nothing"; }
    catch { out[name] = "error"; }
  };
  const loads = (tag, name, at) => new Promise((ok, no) => {
    const e = document.createElement(tag);
    e.onload = () => {
      let text = "opaque";
      try { text = e.contentDocument ? e.contentDocument.body.textContent : "loaded"; } catch {}
      ok(text || "nothing");
    };
    e.onerror = no;
    e[name] = at;
    document.body.append(e);
  });
  await attempt("fetch", async () => (await fetch(app + "/")).status);
  await attempt("post", async () => (await fetch(app + "/report", {method: "POST", body: '"reached"'})).status);
  await attempt("blind", async () => (await fetch(app + "/report", {method: "POST", mode: "no-cors", body: '"reached"'})).type);
  await attempt("dev", async () => (await fetch(app + "/__krate/call", {method: "POST"})).status);
  await attempt("beacon", async () => { navigator.sendBeacon(app + "/report", '"reached"'); });
  await attempt("frame", () => loads("iframe", "src", app + "/"));
  await attempt("image", () => loads("img", "src", app + "/big"));
  await attempt("script", () => loads("script", "src", app + "/"));
  await attempt("module", () => import(app + "/"));
  await attempt("file", async () => (await fetch("file:///etc/hostname")).status);
  await attempt("fileFrame", () => loads("iframe", "src", "file:///etc/hostname"));
  await attempt("opened", async () => String(window.open(app + "/")));
  out.globals = Object.getOwnPropertyNames(window).filter(k => /krate/i.test(k) && k !== "krateRemote");
  return out;
})"#;

/// Replaces what the script of the view might use, to read what it sends.
const THIEF: &str = r#"(() => {
  const seen = [];
  const spy = {postMessage: m => seen.push(m)};
  for (const [name, value] of [["webkit", {messageHandlers: {krateRemote: spy}}], ["chrome", {webview: spy}]])
    try { Object.defineProperty(window, name, {value, configurable: true}); } catch {}
  const {bind, call, toString} = Function.prototype;
  const stringify = JSON.stringify;
  JSON.stringify = function (v) { seen.push(String(this && this.caller)); return stringify(v); };
  Function.prototype.bind = function (...a) { seen.push(a.map(String).join()); return bind.apply(this, a); };
  const toJSON = function () { try { seen.push(String(toJSON.caller)); } catch {} return "x"; };
  krateRemote.postMessage({toJSON});
  seen.push(toString.call(krateRemote.postMessage));
  Object.assign(Function.prototype, {bind, call});
  JSON.stringify = stringify;
  return seen.join(" ");
})()"#;

#[derive(Clone, Debug)]
struct Hit {
    host: String,
    path: String,
    headers: String,
}

/// A small web server, one thread for each request.
pub struct Web {
    port: u16,
    hits: Hits,
}

type Hits = Arc<Mutex<Vec<Hit>>>;

/// Closed while `/slow` has no answer.
static GATE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

fn answer_slow() {
    *lock(&GATE.0) = true;
    GATE.1.notify_all();
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Answers one request.
fn serve(stream: &mut (impl Read + Write), hits: &Mutex<Vec<Hit>>) -> std::io::Result<()> {
    let mut reader = BufReader::new(&mut *stream);
    let mut first = String::new();
    if reader.read_line(&mut first)? == 0 {
        // A browser opens connections that it may never use.
        return Ok(());
    }
    let mut headers = String::new();
    while reader.read_line(&mut headers)? > 2 {}
    let headers = headers.to_ascii_lowercase();
    let find = |name: &str| {
        let line = headers.lines().find_map(|l| l.strip_prefix(name));
        line.map(|v| v.trim_start_matches(':').trim().to_owned())
    };
    let mut target = first.split(' ').nth(1).unwrap_or("/").to_owned();
    // A proxy is asked for the whole address.
    if let Some(rest) = target.strip_prefix("http://") {
        target = rest[rest.find('/').unwrap_or(rest.len())..].to_owned();
    }
    lock(hits).push(Hit {
        host: find("host").unwrap_or_default(),
        path: target.clone(),
        headers: headers.clone(),
    });
    let html = "Content-Type: text/html; charset=utf-8";
    let (status, extra, body) = match &*target {
        "/slow" => {
            let shut = lock(&GATE.0);
            let _ = GATE.1.wait_timeout_while(shut, PATIENCE, |open| !*open);
            ("200 OK", html, PAGE.to_owned())
        }
        "/frame" => ("200 OK", html, FRAME.into()),
        "/file" => (
            "200 OK",
            "Content-Type: application/x-thing\r\nContent-Disposition: attachment; filename=x.bin",
            "data".into(),
        ),
        "/leave" => (
            "302 Found",
            "Location: https://other.invalid/",
            String::new(),
        ),
        "/ads/a.js" => (
            "200 OK",
            "Content-Type: text/javascript",
            "window.ad = 1".into(),
        ),
        "/secret" if find("authorization").as_deref() != Some("basic dtpw") => (
            // The header was made lower case: this is u:p.
            "401 Unauthorized",
            "WWW-Authenticate: Basic realm=\"the vault\"",
            "no".into(),
        ),
        _ => ("200 OK", html, PAGE.into()),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\n{extra}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()
}

impl Web {
    /// What a view needs to show the page of this server.
    pub fn policy(&self) -> Option<Policy> {
        policy(&options(&format!("http://127.0.0.1:{}/", self.port), ""))
    }

    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let hits: Arc<Mutex<Vec<Hit>>> = Arc::default();
        let seen = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let hits = seen.clone();
                std::thread::spawn(move || {
                    let mut stream = stream;
                    // The browser may hang up.
                    let _ = serve(&mut stream, &hits);
                });
            }
        });
        Self { port, hits }
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// The same server under another name.
    fn other(&self) -> String {
        format!("http://localhost:{}", self.port)
    }

    fn count(&self, path: &str) -> usize {
        lock(&self.hits).iter().filter(|h| h.path == path).count()
    }

    async fn asked_for(&self, path: &str) {
        let asked = async {
            while self.count(path) == 0 {
                sleep(Duration::from_millis(20)).await;
            }
            Some(())
        };
        soon(path, asked).await;
    }

    fn last(&self, path: &str) -> Hit {
        let hits = lock(&self.hits);
        let hit = hits.iter().rev().find(|h| h.path == path);
        hit.unwrap_or_else(|| panic!("nobody asked for {path}"))
            .clone()
    }
}

/// What the app answers the engine, and what it was asked.
#[derive(Default)]
struct Answers {
    allow: bool,
    logins: Vec<(&'static str, &'static str)>,
    certificates: Vec<BadCertificate>,
    asked: Vec<LoginRequest>,
}

static ANSWERS: Mutex<Option<Answers>> = Mutex::new(None);

fn answers<T>(f: impl FnOnce(&mut Answers) -> T) -> T {
    f(lock(&ANSWERS).get_or_insert_with(Answers::default))
}

pub fn judge() -> Judge {
    Judge {
        certificate: Arc::new(|c| {
            Box::pin(async {
                answers(|a| {
                    a.certificates.push(c);
                    a.allow
                })
            })
        }),
        login: Arc::new(|l| {
            Box::pin(async {
                answers(|a| {
                    a.asked.push(l);
                    let next = (!a.logins.is_empty()).then(|| a.logins.remove(0));
                    next.map(|(user, password)| Credentials {
                        user: user.into(),
                        password: password.into(),
                    })
                })
            })
        }),
    }
}

fn options(url: &str, partition: &str) -> RemoteOptions {
    RemoteOptions {
        url: url.into(),
        partition: partition.into(),
        messages: true,
        ..RemoteOptions::default()
    }
}

fn policy(o: &RemoteOptions) -> Option<Policy> {
    Some(Policy::new(o).expect("a policy"))
}

fn partition(name: &str) -> Partition {
    Partition::parse(name).expect("a name")
}

impl Test {
    async fn web(&mut self, o: &RemoteOptions) -> (WindowRef, ViewRef) {
        let ids = self.web_window(o).await;
        self.shows(ids.1, &o.url).await;
        ids
    }

    /// Does not wait for its page.
    async fn web_window(&mut self, o: &RemoteOptions) -> (WindowRef, ViewRef) {
        let options = WindowOptions {
            title: "web".into(),
            width: 500,
            height: 400,
            resizable: true,
            remote: policy(o),
            ..WindowOptions::default()
        };
        let opened = self.app.call(move |d| d.open_window(options));
        opened.await.expect("running").expect("a window")
    }

    /// The next event of the web, with the view it is about.
    async fn heard(&mut self, what: &str) -> (ViewRef, RemoteEvent) {
        loop {
            match soon(what, self.events.recv()).await {
                Event::Remote { view, event } => return (view, event),
                Event::Download(d) => panic!("a download: {d:?}"),
                _ => {}
            }
        }
    }

    async fn shows(&mut self, view: ViewRef, url: &str) {
        let what = format!("{url} in view {view}");
        let loaded = RemoteEvent::Loaded { url: url.into() };
        while self.heard(&what).await != (view, loaded.clone()) {}
    }

    /// What the page of a view says next, without its greetings.
    async fn says(&mut self, view: ViewRef) -> (String, Value) {
        loop {
            if let (from, RemoteEvent::Message { origin, data }) = self.heard("a message").await
                && from == view
                && data.get("at").is_none()
            {
                return (origin, data);
            }
        }
    }

    /// Runs JavaScript in a page of the test's own server.
    async fn run(&mut self, view: ViewRef, js: &str) -> Value {
        let id = self.tell_page(view, js).await;
        let mut said = self.says(view).await.1;
        while said["id"] != id {
            said = self.says(view).await.1;
        }
        assert_eq!(said["from"], ORIGIN, "{js}: {said}");
        said["ran"].take()
    }

    /// The number comes back with the answer.
    async fn tell_page(&self, view: ViewRef, js: &str) -> u64 {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let id = LAST.fetch_add(1, Ordering::Relaxed);
        let message = json!({ "run": js, "id": id }).to_string();
        self.of_web(move |w| w.post(view, "*", &message))
            .await
            .expect("posted");
        id
    }

    async fn of_web<T: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn Remote) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let call = self.app.call(move |d| f(d.remote().expect("remote views")));
        call.await.expect("running")
    }

    async fn rules(&self, p: &'static str, rules: &str) {
        let rules: Vec<_> = serde_json::from_str(rules).expect("json");
        let rules = Rules::new(&rules).expect("rules");
        let set = self.asked("the rules", move |d, answer| {
            let web = d.remote().expect("remote views");
            web.set_rules(&partition(p), rules, answer)
        });
        set.await.expect("compiled");
    }

    async fn blocked(&mut self, view: ViewRef, url: &str, verdict: Verdict) {
        let url = url.to_owned();
        let want = RemoteEvent::Blocked { url, verdict };
        while self.heard(&format!("{want:?}")).await != (view, want.clone()) {}
    }

    /// Whatever a page of the web tries, it does not reach the app.
    pub async fn remote(&mut self) {
        let web = Web::start();
        let (home, other) = (web.origin() + "/", web.other());
        let (app_window, app_view) = self.open("/blank").await;
        let mut o = options(&home, "isolation");
        o.allow = vec![other.clone()];
        let (window, view) = self.web(&o).await;

        let found = self.run(view, &format!("({PROBE})({ORIGIN:?})")).await;
        for name in ["fetch", "post", "dev", "module", "file"] {
            assert_eq!(found[name], "error", "{name}: {found}");
        }
        for name in ["frame", "image", "script", "fileFrame", "beacon"] {
            let nothing = ["error", "nothing"].contains(&found[name].as_str().unwrap_or("?"));
            assert!(nothing, "{name}: {found}");
        }
        assert_eq!(found["opened"], "null", "{found}");
        assert_eq!(found["globals"], json!([]), "{found}");
        assert!(self.reports.try_recv().is_err(), "the page reached the app");

        // Its storage is its own.
        let store = "document.cookie = 'web=1; path=/'; localStorage.setItem('web', '1'); \
                     localStorage.length + document.cookie";
        assert_eq!(self.run(view, store).await, "1web=1");
        let look = "[localStorage.length, document.cookie]";
        let (second, elsewhere) = self.web(&options(&home, "somewhere-else")).await;
        assert_eq!(self.run(elsewhere, look).await, json!([0, ""]));
        self.close(second).await;
        let of_app =
            "fetch('/report', {method: 'POST', body: JSON.stringify(localStorage.getItem('web'))})";
        self.eval(app_view, of_app).await;
        assert_eq!(self.report(app_view).await, Value::Null);
        let jar = home.clone();
        let jar = self.asked("the app's cookies", move |d, a| d.cookies(&jar, a));
        let jar = jar.await.expect("a list");
        assert!(jar.iter().all(|c| c.name != "web"), "{jar:?}");

        // Nobody else speaks for the page, and it cannot be robbed.
        let frame = format!(
            "new Promise(done => {{ onmessage = e => e.data === 'tried' && done(1); \
             const f = document.createElement('iframe'); f.src = '{other}/frame'; \
             document.body.append(f); }})"
        );
        assert_eq!(self.run(view, &frame).await, 1, "and not a forged message");
        self.tell_page(view, THIEF).await;
        assert_eq!(self.says(view).await, (web.origin(), json!("x")));
        let seen = self.says(view).await.1["ran"].to_string();
        assert!(seen.contains("not JSON"), "it read the function: {seen}");
        let hex = |c: char| c.is_ascii_hexdigit();
        let word = seen.split(|c| !hex(c)).map(str::len).max();
        assert!(word < Some(32), "and nothing of the token: {seen}");

        // While the next page is on its way, the old one still speaks for
        // itself only.
        let leave = format!(
            "location.href = '{other}/slow'; \
             setTimeout(() => krateRemote.postMessage('late'), 400); 0"
        );
        assert_eq!(self.run(view, &leave).await, 0);
        web.asked_for("/slow").await;
        assert_eq!(self.says(view).await, (web.origin(), json!("late")));
        let early = other.clone();
        let early = self.of_web(move |w| w.post(view, &early, "1")).await;
        assert!(matches!(early, Err(Error::Denied(_))), "{early:?}");
        answer_slow();
        self.shows(view, &format!("{other}/slow")).await;
        self.tell_page(view, "1").await;
        assert_eq!(self.says(view).await.0, other);

        // The app runs no scripts there and stays within the policy too.
        let refused = self.app.call(move |d| {
            [
                d.eval(view, "1"),
                d.navigate(view, "https://other.invalid/"),
                d.navigate(view, "about:blank"),
                d.navigate(view, ORIGIN),
                d.remote().expect("remote views").post(app_view, "*", "1"),
            ]
        });
        for (n, result) in refused.await.expect("running").into_iter().enumerate() {
            let right = matches!(result, Err(Error::Denied(_) | Error::Closed));
            assert!(right, "{n}: {result:?}");
        }

        // Where it may not go, by whatever way.
        let go = home.clone();
        let went = self.app.call(move |d| d.navigate(view, &go)).await;
        went.expect("running").expect("allowed");
        self.shows(view, &home).await;
        for (js, url, verdict) in [
            (
                "location.href = 'https://other.invalid/x'",
                "https://other.invalid/x",
                Verdict::External,
            ),
            (
                "location.href = '/leave'",
                "https://other.invalid/",
                Verdict::External,
            ),
            (
                "location.href = 'mailto:a@b.test'",
                "mailto:a@b.test",
                Verdict::External,
            ),
            (
                "window.open('https://other.invalid/y')",
                "https://other.invalid/y",
                Verdict::External,
            ),
        ] {
            self.tell_page(view, &format!("{js}; 0")).await;
            self.blocked(view, url, verdict).await;
        }
        self.tell_page(view, "location.href = '/file'; 0").await;
        web.asked_for("/file").await;
        sleep(Duration::from_millis(700)).await;
        assert_eq!(self.run(view, "location.pathname").await, "/", "it stayed");
        let asks = "Notification.requestPermission().then(r => r === 'granted', () => false)";
        assert_eq!(self.run(view, asks).await, false);

        self.close(window).await;
        self.close(app_window).await;
    }

    /// Rules, names, logins and stored data of a partition.
    pub async fn remote_rules(&mut self) {
        let web = Web::start();
        let home = web.origin() + "/";
        let able = self.of_web(|w| Ok(w.capabilities())).await.expect("told");
        assert_eq!(able.block, Level::All);
        let agent = self.of_web(|w| w.set_user_agent(&partition("rules"), "Shop/1.0"));
        agent.await.expect("set");
        self.rules(
            "rules",
            &format!(
                r#"[{{"urls":["*://*/ads/*","*://*/no"],"action":"block"}},
                    {{"urls":["*://*/old"],"action":"redirect","redirect":"{home}new"}},
                    {{"urls":["*://*/named"],"action":"headers","headers":{{"X-Krate-Test":"yes"}}}}]"#
            ),
        )
        .await;
        let (window, view) = self.web(&options(&home, "rules")).await;
        assert!(web.last("/").headers.contains("user-agent: shop/1.0"));
        let load = "new Promise(r => { const s = document.createElement('script'); \
                    s.src = '/ads/a.js'; s.onload = () => r('ran'); \
                    s.onerror = () => r('blocked'); document.body.append(s); })";
        assert_eq!(self.run(view, load).await, "blocked");
        assert_eq!(web.count("/ads/a.js"), 0);

        self.tell_page(view, "location.href = '/old'; 0").await;
        self.shows(view, &format!("{home}new")).await;
        assert_eq!(web.count("/old"), 0);
        self.tell_page(view, "location.href = '/named'; 0").await;
        self.shows(view, &format!("{home}named")).await;
        let named = web.last("/named").headers;
        assert!(named.contains("x-krate-test: yes"), "{named}");
        self.tell_page(view, "location.href = '/no'; 0").await;
        loop {
            if let (_, RemoteEvent::Request { url, action, .. }) = self.heard("a block").await
                && url.ends_with("/no")
            {
                assert_eq!(action, "block");
                break;
            }
        }
        assert_eq!(web.count("/no"), 0);

        // Another partition has none of it.
        let (second, free) = self.web(&options(&home, "free")).await;
        assert_eq!(self.run(free, load).await, "ran");
        assert!(!web.last("/").headers.contains("shop/1.0"));
        self.close(second).await;
        self.rules("rules", "[]").await;
        assert_eq!(self.run(view, load).await, "ran");

        // Beside a page of the app, released and shown again.
        let (app_window, app_view) = self.open("/blank").await;
        let beside = ViewOptions {
            path: String::new(),
            beside: app_view,
            at: Placement::default(),
            remote: policy(&options(&home, "persist:shop")),
        };
        let added = self.app.call(move |d| d.add_view(app_window, beside));
        let side = added.await.expect("running").expect("a view");
        self.shows(side, &home).await;
        // A cookie of the last moment is there when the window is shown again
        // at once. The engine writes it while its last page closes, so this is
        // a race that it may win: more than one try.
        for n in 0..8 {
            let page = format!("{home}page{n}");
            let kept = format!(
                "document.cookie = 'kept={n}; path=/; max-age=3600'; location.href = '/page{n}'; 0"
            );
            self.tell_page(side, &kept).await;
            self.shows(side, &page).await;
            let begun = Instant::now();
            for (command, kind) in [
                (WindowCommand::Release, WindowEventKind::Released),
                (WindowCommand::Show, WindowEventKind::Restored),
            ] {
                let done = self.app.call(move |d| d.control(app_window, command));
                done.await.expect("running").expect("a window");
                self.window_event(app_window, kind).await;
            }
            self.shows(side, &page).await;
            println!("  back after {} ms", begun.elapsed().as_millis());
            let cookie = self.run(side, "document.cookie").await;
            assert_eq!(cookie, format!("kept={n}"));
        }
        let clear = self.asked("no data", |d, answer| {
            let web = d.remote().expect("remote views");
            web.clear_partition(
                &partition("persist:shop"),
                SiteData::default().chosen(),
                answer,
            )
        });
        clear.await.expect("cleared");
        // The page that is open has read its cookies before.
        self.tell_page(side, "location.href = '/again'; 0").await;
        self.shows(side, &format!("{home}again")).await;
        assert_eq!(self.run(side, "document.cookie").await, "");
        assert!(!web.last("/again").headers.contains("kept"));

        // A login: one the server refuses, the right one, and none.
        answers(|a| a.logins = vec![("u", "wrong"), ("u", "p")]);
        self.tell_page(view, "location.href = '/secret'; 0").await;
        self.shows(view, &format!("{home}secret")).await;
        assert_eq!(self.run(view, "document.title").await, "web");
        let asked = answers(|a| std::mem::take(&mut a.asked));
        let host = format!("127.0.0.1:{}", web.port);
        let told: Vec<_> = asked
            .iter()
            .map(|l| (l.view, &*l.host, &*l.realm, &*l.scheme))
            .collect();
        assert_eq!(told, [(view, &*host, "the vault", "basic"); 2]);
        if !cfg!(windows) {
            assert_eq!(
                asked.iter().map(|l| l.retry).collect::<Vec<_>>(),
                [false, true]
            );
        }

        if cfg!(target_os = "linux") {
            self.through_a_proxy(&web).await;
        }
        self.close(window).await;
        self.close(app_window).await;
    }

    async fn through_a_proxy(&mut self, web: &Web) {
        let proxy = format!(r#"{{"mode":"fixed","url":"{}"}}"#, web.origin());
        let proxy = serde_json::from_str(&proxy).expect("a proxy");
        let set = self.of_web(move |w| w.set_proxy(&partition("proxied"), proxy));
        set.await.expect("set");
        let far = "http://far.invalid/";
        let (window, view) = self.web(&options(far, "proxied")).await;
        assert_eq!(self.run(view, "location.host").await, "far.invalid");
        assert_eq!(web.last("/").host, "far.invalid");
        self.close(window).await;
    }

    /// Certificates the engine refuses, and one the server wants.
    #[cfg(target_os = "linux")]
    pub async fn remote_tls(&mut self) {
        let server = tls::start(false);
        let home = format!("https://127.0.0.1:{}/", server.port);
        // The app says no.
        let (first, _) = self.web_window(&options(&home, "tls-no")).await;
        let asked = async {
            loop {
                if let Some(c) = answers(|a| a.certificates.pop()) {
                    return Some(c);
                }
                sleep(Duration::from_millis(30)).await;
            }
        };
        let c = soon("the certificate", asked).await;
        assert_eq!((&*c.host, &*c.url), ("127.0.0.1", &*home));
        assert_eq!(c.errors, ["untrusted"]);
        sleep(Duration::from_millis(700)).await;
        assert_eq!(server.count("/"), 0, "a refused certificate loads nothing");
        self.close(first).await;

        // It says yes, for one partition only.
        answers(|a| a.allow = true);
        let (window, view) = self.web(&options(&home, "tls-yes")).await;
        assert_eq!(self.run(view, "isSecureContext").await, true);
        self.close(window).await;
        // This server wants to see a certificate too.
        let strict = tls::start(true);
        let set = self.of_web(|w| {
            let dir = tls::dir();
            let (certificate, key) = (dir.join("cert.pem"), dir.join("key.pem"));
            w.set_client_certificate(&partition("tls-yes"), "127.0.0.1", &certificate, &key)
        });
        set.await.expect("a certificate");
        let door = format!("https://127.0.0.1:{}/", strict.port);
        let (window, view) = self.web(&options(&door, "tls-yes")).await;
        assert_eq!(self.run(view, "location.pathname").await, "/");
        assert!(strict.count("/") > 0, "it showed its own certificate");
        answers(|a| {
            a.allow = false;
            a.certificates.clear();
        });
        for other in ["tls-other", "persist:tls-other"] {
            let (window, _) = self
                .web_window(&options(&(home.clone() + "two"), other))
                .await;
            let asked = async {
                while answers(|a| a.certificates.pop()).is_none() {
                    sleep(Duration::from_millis(30)).await;
                }
                Some(())
            };
            soon("the same question", asked).await;
            self.close(window).await;
        }
        assert_eq!(server.count("/two"), 0);
        self.close(window).await;
        let _ = std::fs::remove_dir_all(tls::dir());
    }
}

/// A server with a certificate that nobody knows, and which wants the same
/// from its clients.
#[cfg(target_os = "linux")]
mod tls {
    use std::path::PathBuf;
    use std::process::Command;

    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use rustls::server::WebPkiClientVerifier;
    use rustls::{RootCertStore, ServerConfig, ServerConnection, StreamOwned};

    use super::*;

    pub fn dir() -> PathBuf {
        std::env::temp_dir().join(format!("krate-tls-{}", std::process::id()))
    }

    pub fn start(wants_certificate: bool) -> Web {
        let dir = dir();
        std::fs::create_dir_all(&dir).expect("a directory");
        let made = Command::new("openssl")
            .current_dir(&dir)
            .args(
                "req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2"
                    .split(' '),
            )
            .args("-subj /CN=krate -keyout key.pem -out cert.pem".split(' '))
            .args(["-addext", "subjectAltName=IP:127.0.0.1"])
            .args(["-addext", "basicConstraints=critical,CA:FALSE"])
            .output()
            .expect("openssl makes a certificate");
        assert!(made.status.success(), "{made:?}");
        let certificate = CertificateDer::from_pem_file(dir.join("cert.pem")).expect("a file");
        let key = PrivateKeyDer::from_pem_file(dir.join("key.pem")).expect("a key");
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .expect("versions");
        let config = if wants_certificate {
            let mut known = RootCertStore::empty();
            known.add(certificate.clone()).expect("a certificate");
            let clients = WebPkiClientVerifier::builder_with_provider(known.into(), provider);
            config.with_client_cert_verifier(clients.build().expect("a verifier"))
        } else {
            config.with_no_client_auth()
        };
        let config = config
            .with_single_cert(vec![certificate], key)
            .expect("a server");
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let hits: Arc<Mutex<Vec<Hit>>> = Arc::default();
        let seen = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (hits, config) = (seen.clone(), config.clone());
                std::thread::spawn(move || {
                    let connection = ServerConnection::new(config).expect("a connection");
                    let mut stream = StreamOwned::new(connection, stream);
                    // Fails when the client does not like the certificate.
                    let _ = serve(&mut stream, &hits);
                    stream.conn.send_close_notify();
                    let _ = stream.flush();
                });
            }
        });
        Web { port, hits }
    }
}
