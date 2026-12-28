//! The real binary, driven as the CLI drives it: commands on stdin, replies
//! on stdout. Ported from `packages/native/cmd/krate-shell/main_test.go`.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// Far more than anything here takes, also on a busy machine.
pub const WAIT: Duration = Duration::from_secs(120);

pub struct Shell {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    errors: Receiver<String>,
}

fn read_lines(from: impl Read + Send + 'static) -> Receiver<String> {
    let (tx, lines) = channel();
    let from = BufReader::new(from);
    // Keeps reading when nobody listens, so the shell never blocks.
    std::thread::spawn(move || {
        from.lines()
            .map_while(Result::ok)
            .for_each(|l| drop(tx.send(l)));
    });
    lines
}

/// Starts a program that was just written. Another test that starts one at that
/// moment may still hold the file.
pub fn unless_busy<T>(mut start: impl FnMut() -> std::io::Result<T>) -> T {
    let end = Instant::now() + WAIT;
    loop {
        match start() {
            Err(e) if e.kind() == ErrorKind::ExecutableFileBusy && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(20));
            }
            started => return started.expect("the program starts"),
        }
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Shell {
    fn start(args: &[&str], app: &Path) -> Self {
        Self::start_with(args, app, &[])
    }

    fn start_with(args: &[&str], app: &Path, env: &[(&str, &Path)]) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_krate-shell"));
        Self::spawn(command.envs(env.iter().copied()).args(args).arg(app))
    }

    pub fn spawn(command: &mut Command) -> Self {
        // A page that is slow to take its size is no error here.
        command.env("KRATE_NATIVE_SETTLE_MS", "60000");
        command.stdin(Stdio::piped());
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = unless_busy(|| command.spawn());
        let lines = read_lines(child.stdout.take().expect("piped"));
        let errors = read_lines(child.stderr.take().expect("piped"));
        Self {
            stdin: child.stdin.take(),
            child,
            lines,
            errors,
        }
    }

    pub fn line(&self) -> String {
        self.lines.recv_timeout(WAIT).expect("a line on stdout")
    }

    pub fn send(&mut self, command: &str) -> String {
        let stdin = self.stdin.as_mut().expect("open");
        writeln!(stdin, "{command}")
            .and_then(|()| stdin.flush())
            .expect("written");
        self.line()
    }

    /// Waits for a line on stderr that holds `text`.
    pub fn logs(&self, text: &str) {
        loop {
            let line = self
                .errors
                .recv_timeout(WAIT)
                .unwrap_or_else(|_| panic!("no {text:?} on stderr"));
            if line.contains(text) {
                return;
            }
        }
    }

    pub fn exits(mut self) {
        let end = Instant::now() + WAIT;
        while Instant::now() < end {
            if let Some(status) = self.child.try_wait().expect("waited") {
                assert!(status.success(), "{status}");
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the shell did not exit");
    }
}

pub fn app(manifest: &str) -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix("app \u{e9} #1 ")
        .tempdir()
        .expect("temp dir");
    std::fs::create_dir(dir.path().join("dist")).expect("dist");
    let page =
        "<!doctype html><html><head><title>bin ok</title></head><body><p id=x>hi</p></body></html>";
    std::fs::write(dir.path().join("dist/index.html"), page).expect("page");
    std::fs::write(dir.path().join("app.json"), manifest).expect("manifest");
    dir
}

pub fn get(url: &str, headers: &str) -> String {
    let rest = url.strip_prefix("http://").expect("http");
    let (host, path) = rest.split_at(rest.find('/').expect("a path"));
    let mut s = TcpStream::connect(host).expect("connects");
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{headers}\r\n"
    )
    .expect("sent");
    let mut out = String::new();
    s.read_to_string(&mut out).expect("read");
    out
}

#[test]
fn a_distributed_directory_runs_only_its_own_production_app() {
    let dir = tempfile::tempdir().expect("a distribution");
    let exe = dir
        .path()
        .join(format!("Log{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_krate-shell"), &exe).expect("the shell");
    let own = dir.path().join("app");
    std::fs::create_dir(&own).expect("app");
    let manifest = r#"{"appId":"dev.krate.log","productName":"Log","version":"1.2.3"}"#;
    std::fs::write(own.join("app.json"), manifest).expect("manifest");
    let other = app(r#"{"appId":"dev.krate.other","productName":"Other","debug":true}"#);
    let other = other.path().to_str().expect("utf-8");
    // Even on a regression, --version stops before opening a window.
    let run =
        |args: &[&str]| unless_busy(|| Command::new(&exe).arg("--version").args(args).output());
    for (args, reason) in [
        (&["--dev"][..], "--dev is not available"),
        (
            &["--pages", "http://127.0.0.1:3000/"],
            "--pages needs --dev",
        ),
        (&[other], "not another app directory"),
    ] {
        let out = run(args);
        let error = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {error}");
        assert!(
            error.contains(reason) && out.stdout.is_empty(),
            "{args:?}: {error}"
        );
    }
    let out = run(&[own.to_str().expect("utf-8")]);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Log 1.2.3");
}

#[test]
fn browser_mode_and_the_control_channel() {
    let app = app(r#"{"appId":"dev.krate.bin","hostjs":{"bundle":"host.js"}}"#);
    let bundle = |js: &str| std::fs::write(app.path().join("host.js"), js).expect("bundle");
    bundle("console.log('host booted', process.env.NODE_ENV)");
    let mut shell = Shell::start(&["--browser", "--dev"], app.path());
    let line = shell.line();
    shell.logs("[host] host booted development");
    let url = line.strip_prefix("url ").expect("the url line").to_owned();
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    assert_eq!(shell.line(), "ready");

    let (base, _) = url.split_once('?').expect("a token");
    assert!(get(base, "").starts_with("HTTP/1.1 403"), "no token");
    let first = get(&url, "");
    assert!(first.starts_with("HTTP/1.1 302"), "{first}");
    let cookie = first
        .lines()
        .find_map(|l| l.strip_prefix("set-cookie: "))
        .expect("a cookie");
    let cookie = cookie.split(';').next().expect("a value");
    let page = get(base, &format!("Cookie: {cookie}\r\n"));
    assert!(
        page.starts_with("HTTP/1.1 200") && page.contains("<p id=x>hi</p>"),
        "{page}"
    );
    assert!(page.contains("__KRATE_WINDOW__") && page.contains("__krateDriverErrs"));

    for (command, want) in [
        ("reload-hostjs", "ok"),
        ("restart-gohost", "ok"),
        ("eval 1", "error browser mode has no native windows"),
        ("query-in main 1", "error no view \"main\" (open views: )"),
        ("views", "ok []"),
        ("query @json nope", "error @json needs a JSON string"),
        ("hmr {\"type\":\"reload\"}", "ok"),
        ("hmr nope", "error hmr message is not JSON"),
        ("nonsense x", "error unknown command \"nonsense\""),
    ] {
        let got = shell.send(command);
        assert!(got.starts_with(want), "{command}: {got}");
    }
    bundle("throw new Error('bad bundle')");
    let broken = shell.send("reload-hostjs");
    assert!(
        broken.starts_with("error loading host.js: bad bundle"),
        "{broken}"
    );
    assert_eq!(shell.send("quit"), "ok");
    shell.exits();
}

/// A worker on Node: messages both ways, and what it may not call.
#[test]
fn workers_run_beside_the_app() {
    workers("node");
}

/// Not every machine has it.
#[test]
fn workers_run_in_bun() {
    if Command::new("bun").arg("--version").output().is_ok() {
        workers("bun");
    }
}

fn workers(runtime: &str) {
    let manifest = r#"{"appId":"dev.krate.worker","hostjs":{"bundle":"host.js"},"permissions":["worker"],
            "workers":[{"name":"job","runtime":"RUNTIME","entry":"job.mjs","args":["one"]}]}"#;
    let app = app(&manifest.replace("RUNTIME", runtime));
    let runtime = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../packages/native/hostchild/hostchild.mjs"
    );
    std::fs::copy(runtime, app.path().join("hostchild.mjs")).expect("the child runtime");
    let job = r#"import { start } from "./hostchild.mjs";
const h = globalThis.__krateHost;
h.register("__worker.message", async (m) => {
  console.log("got", m.n, process.argv.at(-1), process.env.JOB_MODE, process.env.KRATE_WORKER_ID);
  await h.call("krate/os.info", []).catch((e) => console.log("os.info:", e.code));
  await h.call("krate/worker.emit", [m.n + 1]);
  if (m.n === 2) process.exit(3);
});
start();
"#;
    std::fs::write(app.path().join("job.mjs"), job).expect("the worker");
    // Waits while it loads, which must not hold the worker up.
    let host = r#"const call = globalThis.__krateHost.call;
(async () => {
  const id = await call("krate/worker.start", ["job", {args: ["two"], env: {JOB_MODE: "fast"}}]);
  await call("krate/worker.post", [id, {n: 1}]);
  await call("krate/worker.post", [id, {n: 2}]).catch((e) => console.log("post failed"));
  for (;;) {
    const [w] = await call("krate/worker.list", []);
    if (w.state === "stopped") { console.log("list", w.id, w.name, w.pid, w.exitCode); break; }
    await new Promise((r) => setTimeout(r, 50));
  }
})().catch((e) => console.log("failed: " + e));
"#;
    std::fs::write(app.path().join("host.js"), host).expect("bundle");
    let mut shell = Shell::start(&["--browser", "--dev"], app.path());
    shell.logs("[worker job] got 1 two fast w1");
    shell.logs("[worker job] os.info: permission_denied");
    shell.logs("[worker job] got 2 two fast w1");
    shell.logs("[host] post failed");
    shell.logs("[host] list w1 job 0 3");
    shell.line();
    assert_eq!(shell.line(), "ready");
    assert_eq!(shell.send("quit"), "ok");
    shell.exits();
}

#[test]
fn the_shell_quits_with_the_process_that_drives_it() {
    let app = app(r#"{"appId":"dev.krate.bin"}"#);
    let mut shell = Shell::start(&["--browser", "--dev"], app.path());
    shell.line();
    assert_eq!(shell.line(), "ready");
    drop(shell.stdin.take());
    shell.exits();
}

#[test]
fn a_broken_app_is_an_error() {
    let app = app(r#"{"appId":"dev.krate.bin","assets":"nope"}"#);
    let out = Command::new(env!("CARGO_BIN_EXE_krate-shell"))
        .arg("--browser")
        .arg(app.path())
        .output()
        .expect("runs");
    let text = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.code() == Some(1) && text.contains("\"nope\""),
        "{text}"
    );
}

/// A built site in a real window. Needs a display and the system webview.
#[test]
fn a_window_shows_the_app() {
    if std::env::var("KRATE_NATIVE_GUI").as_deref() != Ok("1") {
        eprintln!("skipped: set KRATE_NATIVE_GUI=1 to open real windows");
        return;
    }
    let app = app(r#"{"appId":"dev.krate.bin","permissions":["kv"],"window":{"permissions":[]}}"#);
    let started = Instant::now();
    let mut shell = Shell::start(&["--dev"], app.path());
    assert_eq!(shell.line(), "ready");
    assert_eq!(
        shell.send("views"),
        r#"ok [{"id":"main","window":"main","primary":true}]"#
    );
    assert_eq!(
        shell.send("query document.title + ' ' + document.querySelector('#x').textContent"),
        "ok \"bin ok hi\""
    );
    eprintln!(
        "first answer from the page after {} ms",
        started.elapsed().as_millis()
    );
    assert_eq!(
        shell.send("query-in main globalThis.__KRATE_WINDOW__"),
        "ok \"main\"",
        "a scoped window knows its id"
    );
    assert_eq!(
        shell.send(r#"query-in main @json "(() => {\n return [1, null]\n})()""#),
        "ok [1,null]"
    );
    let error = shell.send("query-in main nope.x");
    assert!(error.starts_with("error ReferenceError"), "{error}");
    assert_eq!(shell.send("eval document.title = 'changed'"), "ok");
    assert_eq!(shell.send("query document.title"), "ok \"changed\"");
    assert_eq!(shell.send("quit"), "ok");
    shell.exits();
}

/// Calls the SDK from a page the way the page's own client does.
const CALL: &str = r#"window.call = async (fn, ...args) => {
  const json = new TextEncoder().encode(JSON.stringify({ calls: [{ id: 1, fn, args }] }));
  const body = new Uint8Array(json.length + 6);
  new DataView(body.buffer).setUint32(0, json.length);
  body.set(json, 4);
  const back = await (await fetch("/__krate/call", { method: "POST", body })).arrayBuffer();
  const n = new DataView(back).getUint32(0);
  const r = JSON.parse(new TextDecoder().decode(new Uint8Array(back, 4, n)));
  return r.err ? r.err.code + ": " + r.err.message : r.stream ?? r.ok;
};"#;

/// An app that draws its own title bar. Ported from
/// `native_e2e_chrome_test.go`.
#[test]
fn a_page_draws_the_title_bar() {
    if std::env::var("KRATE_NATIVE_GUI").as_deref() != Ok("1") {
        eprintln!("skipped: set KRATE_NATIVE_GUI=1 to open real windows");
        return;
    }
    let app = app(
        r#"{"appId":"dev.krate.bin","permissions":["window","app"],"window":{"chrome":{"titleBar":"none"}}}"#,
    );
    let mut shell = Shell::start(&["--dev"], app.path());
    assert_eq!(shell.line(), "ready");
    let mut ask = |js: &str| {
        let js = serde_json::to_string(&format!("(async () => {{ {CALL} return {js} }})()"));
        shell.send(&format!("query-in main @json {}", js.expect("a string")))
    };
    let regions = r#"(() => {
      document.body.innerHTML = '<header data-krate-drag><i id=a></i><button id=b></button><p data-krate-drag=false id=c></p></header>';
      return ['a', 'b', 'c'].map(id => __krateChrome.regionOf(document.getElementById(id)));
    })()"#;
    assert_eq!(ask(regions), r#"ok ["drag","no-drag","no-drag"]"#);
    let info = "(({titleBar, decorated, resizable}) => [titleBar, decorated, resizable])(await (await fetch('/__krate/chrome')).json())";
    assert_eq!(ask(info), r#"ok ["none",false,true]"#);
    let status = |body: &str| {
        format!("(await fetch('/__krate/chrome', {{ method: 'POST', body: '{body}' }})).status")
    };
    assert_eq!(
        ask(&status(r#"{"op":"resize","edge":"nowhere"}"#)),
        "ok 400"
    );
    assert_ne!(ask(&status(r#"{"op":"drag"}"#)), "ok 404");
    for (js, want) in [
        (
            "await call('krate/chrome.setTitleBar', '', 'native')",
            "null",
        ),
        (
            "(await call('krate/chrome.state', 'main')).titleBar",
            r#""native""#,
        ),
        (
            "await call('krate/chrome.setTitleBar', '', 'round')",
            r#""bad_args: titleBar must be native, hidden or none, got \"round\"""#,
        ),
        (
            "await call('krate/app.supports', 'chrome:titleBar')",
            "true",
        ),
        (
            "await call('krate/app.supports', 'chrome:nothing')",
            "false",
        ),
        ("await call('krate/app.supports', 'chrome')", "true"),
    ] {
        assert_eq!(ask(js), format!("ok {want}"), "{js}");
    }
    let list = ask("await call('krate/chrome.setJumpList', [{ title: 'New', args: ['--new'] }])");
    let supported = ask("await call('krate/app.supports', 'chrome:jumpList')");
    assert_eq!(supported, format!("ok {}", cfg!(windows)));
    assert_eq!(list == "ok null", cfg!(windows), "{list}");
    if !cfg!(windows) {
        assert!(list.starts_with("ok \"unsupported: "), "{list}");
    }
    assert_eq!(shell.send("quit"), "ok");
    shell.exits();
}

/// Pages open and drive windows through the SDK.
#[test]
fn pages_manage_windows_and_views() {
    if std::env::var("KRATE_NATIVE_GUI").as_deref() != Ok("1") {
        eprintln!("skipped: set KRATE_NATIVE_GUI=1 to open real windows");
        return;
    }
    let app = app(
        r#"{"appId":"dev.krate.bin","permissions":["kv","window","dialog","menu","clipboard","clipboard:read"]}"#,
    );
    let mut shell = Shell::start(&["--dev"], app.path());
    assert_eq!(shell.line(), "ready");
    let mut ask = |command: &str, js: &str| {
        let js = serde_json::to_string(js).expect("a string");
        shell.send(&format!("{command} @json {js}"))
    };
    let with_call = |js: &str| format!("(async () => {{ {CALL} return {js} }})()");
    let opened = ask(
        "query",
        &with_call(
            "await call('krate/window.open', { title: 'second', width: 500, height: 300, permissions: ['kv'] })",
        ),
    );
    assert_eq!(opened, r#"ok "w1""#);
    let refused = ask("query-in w1", &with_call("await call('krate/window.list')"));
    assert!(refused.starts_with("ok \"permission"), "{refused}");
    let in_main = |js: &str| with_call(js);
    for (js, want) in [
        ("await call('krate/window.list')", r#"["main","w1"]"#),
        (
            "await call('krate/window.addView', '', { id: 'side', side: 'left', size: 0.25 })",
            r#""side""#,
        ),
        (
            "(await call('krate/window.views', 'main')).map(v => [v.id, v.window, v.primary])",
            r#"[["main","main",true],["side","main",false]]"#,
        ),
        (
            "(await call('krate/window.layout', 'main')).first.view",
            r#""side""#,
        ),
        (
            "await call('krate/window.addView', '', { id: 'w1' })",
            r#""already_exists: the id \"w1\" is already in use by a window or view""#,
        ),
        (
            "await call('krate/window.setLayout', 'main', { view: 'main' })",
            r#""bad_args: setLayout: layout: view side is missing from the layout""#,
        ),
        (
            "(await call('krate/window.setTitle', 'w1', 'renamed'), (await call('krate/window.state', 'w1')).title)",
            r#""renamed""#,
        ),
        ("await call('krate/window.removeView', 'side')", "null"),
        // The page has its size as soon as it has the answer.
        (
            "await (async () => {
                const wide = innerWidth;
                await call('krate/window.addView', '', { id: 'near', size: 0.5 });
                const half = innerWidth <= wide * 0.55;
                await call('krate/window.removeView', 'near');
                return [half, innerWidth === wide];
            })()",
            "[true,true]",
        ),
        (
            "await call('krate/window.close', 'w9')",
            r#""not_found: no window \"w9\"""#,
        ),
        (
            "(await call('krate/clipboard.writeText', 'copied'), await call('krate/clipboard.readText'))",
            r#""copied""#,
        ),
        (
            "await call('krate/menu.setApp', [{ label: 'File', submenu: [{ id: 'q', label: 'Quit' }] }])",
            "null",
        ),
        ("await call('krate/window.close', 'w1')", "null"),
    ] {
        // Sizes are a matter of time, so one try says little. Each is a query of
        // its own, because the shell waits for one no longer than 45 seconds.
        let tries = if js.contains("innerWidth") { 20 } else { 1 };
        for n in 0..tries {
            let answer = ask("query-in main", &in_main(js));
            assert_eq!(answer, format!("ok {want}"), "{js}, try {n}");
        }
    }
    assert_eq!(
        shell.send("views"),
        r#"ok [{"id":"main","window":"main","primary":true}]"#
    );
    assert_eq!(shell.send(r#"emit menu {"id":"q"}"#), "ok");
    assert!(shell.send("emit menu {}").starts_with("error menu event"));
    let click = r#"emit tray {"kind":"menu","id":"q"}"#;
    assert_eq!(shell.send(click), "ok");
    let none = shell.send(r#"emit shortcut {"accelerator":"Ctrl+K"}"#);
    assert!(none.contains("none is registered"), "{none}");
    let bad = shell.send(r#"emit tray {"kind":"wink"}"#);
    assert!(bad.starts_with("error tray event"), "{bad}");
    assert_eq!(shell.send("quit"), "ok");
    shell.exits();
}

/// A page of the web has no permission and no part in the dev tools, whatever
/// the app may do.
#[test]
fn a_page_of_the_web_stays_outside() {
    if std::env::var("KRATE_NATIVE_GUI").as_deref() != Ok("1") {
        return;
    }
    let site = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = format!("http://{}/", site.local_addr().expect("an address"));
    std::thread::spawn(move || {
        for mut stream in site.incoming().flatten() {
            // A browser opens connections that it may never use.
            std::thread::spawn(move || {
                let mut head = [0; 2048];
                let _ = stream.read(&mut head);
                let page = "<!doctype html><title>web</title><script>krateRemote.postMessage({at: 1})</script>";
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                    page.len()
                );
            });
        }
    });
    let app = app(
        r#"{"appId":"dev.krate.remote","permissions":["window","remote","kv","app"],
            "window":{"title":"t","width":600,"height":400}}"#,
    );
    let mut shell = Shell::start(&["--dev"], app.path());
    assert_eq!(shell.line(), "ready");
    // Waits for the page, which would lose what comes before it.
    assert_eq!(shell.send("query document.title"), "ok \"bin ok\"");
    assert_eq!(
        shell.send(&format!("eval {}", CALL.replace('\n', " "))),
        "ok"
    );
    let mut call = |id: &str, args: &str| {
        let js = format!("call({id:?}, {args}).catch(String)");
        shell.send(&format!("query {js}"))
    };
    let view = format!(r#"{{url: {address:?}, id: "pane", messages: true}}"#);
    let opened = call("krate/remote.addView", &format!(r#""", {view}"#));
    assert_eq!(opened, r#"ok "pane""#);
    let views = call("krate/window.views", r#""""#);
    assert!(views.contains(r#""id":"pane""#), "{views}");
    for (id, args, code) in [
        (
            "krate/window.postMessage",
            r#""pane", 1"#,
            "permission_denied",
        ),
        (
            "krate/window.navigateView",
            r#""pane", "https://other.invalid/""#,
            "permission_denied",
        ),
        ("krate/remote.post", r#""main", "*", 1"#, "not_found"),
    ] {
        let reply = call(id, args);
        assert!(reply.contains(code), "{id}: {reply}");
    }
    // Queries go to the pages of the app only, or none would answer in time.
    let reply = shell.send("query-in pane 1");
    assert!(reply.starts_with("error"), "{reply}");
    assert_eq!(shell.send("query 1"), "ok 1");
    assert_eq!(shell.send("quit"), "ok");
    shell.exits();
}

/// A second launch hands its files over and stops; the first copy keeps them.
#[test]
fn a_second_launch_goes_to_the_running_copy() {
    if std::env::var("KRATE_NATIVE_GUI").as_deref() != Ok("1") {
        eprintln!("skipped: set KRATE_NATIVE_GUI=1 to open real windows");
        return;
    }
    let id = format!("dev.krate.single{}", std::process::id());
    let app = app(&format!(
        r#"{{"appId":"{id}","singleInstance":true,"permissions":["app","fs"]}}"#
    ));
    let file = app.path().join("opened.txt");
    std::fs::write(&file, "from outside").expect("a file");
    let mut first = Shell::start(&["--dev"], app.path());
    assert_eq!(first.line(), "ready");
    let second = Command::new(env!("CARGO_BIN_EXE_krate-shell"))
        .args(["--dev".as_ref(), app.path().as_os_str(), file.as_os_str()])
        .stdin(Stdio::piped())
        .output()
        .expect("the second launch");
    let text = String::from_utf8_lossy(&second.stderr);
    assert!(second.status.success(), "{text}");
    assert!(second.stdout.is_empty(), "it opened a window of its own");
    let name = serde_json::to_string(&file.to_string_lossy()).expect("a string");
    for (js, want) in [
        (
            "await call('krate/app.openedFiles')".to_owned(),
            format!("[{name}]"),
        ),
        // Handed over by the user, so the app may read it.
        (
            format!("await call('krate/fs.readText', {name})"),
            "\"from outside\"".to_owned(),
        ),
        (
            "await call('krate/app.supports', 'window:release')".to_owned(),
            "true".to_owned(),
        ),
    ] {
        let js = serde_json::to_string(&format!("(async () => {{ {CALL} return {js} }})()"));
        let js = js.expect("a string");
        assert_eq!(
            first.send(&format!("query @json {js}")),
            format!("ok {want}")
        );
    }
    assert_eq!(first.send("quit"), "ok");
    first.exits();
}

/// Windows runs the program again for a click on a notification: the running
/// copy takes the click, and without one it waits for the page.
#[cfg(windows)]
#[test]
fn a_click_on_a_notification_reaches_the_page() {
    use krate_native_proto::toast::{Click, scheme};
    if std::env::var("KRATE_NATIVE_GUI").as_deref() != Ok("1") {
        eprintln!("skipped: set KRATE_NATIVE_GUI=1 to open real windows");
        return;
    }
    let id = format!("dev.krate.toast{}", std::process::id());
    let app = app(&format!(
        r#"{{"appId":"{id}","permissions":["app","notify"]}}"#
    ));
    let start = |note: &str, action: &str| {
        let click = Click {
            id: note.into(),
            action: action.into(),
        };
        let mut command = Command::new(env!("CARGO_BIN_EXE_krate-shell"));
        command
            .args(["--dev".as_ref(), app.path().as_os_str()])
            .arg(click.uri(&scheme(&id)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    };
    let mut child = start("mail 1", "").spawn().expect("the shell starts");
    let mut shell = Shell {
        stdin: child.stdin.take(),
        lines: read_lines(child.stdout.take().expect("piped")),
        errors: read_lines(child.stderr.take().expect("piped")),
        child,
    };
    assert_eq!(shell.line(), "ready");
    let mut ask = |js: &str| {
        let js = serde_json::to_string(&format!("(async () => {{ {CALL} return {js} }})()"));
        shell.send(&format!("query-in main @json {}", js.expect("a string")))
    };
    // `call` gives no stream back, so this asks for one itself.
    let listen = r#"await (async () => {
      const json = new TextEncoder().encode('{"calls":[{"id":1,"fn":"krate/notify.events","args":[]}]}');
      const body = new Uint8Array(json.length + 6);
      new DataView(body.buffer).setUint32(0, json.length);
      body.set(json, 4);
      const text = await (await fetch('/__krate/call', { method: 'POST', body })).text();
      const id = /"stream":"(\w+)"/.exec(text)[1];
      const reader = (await fetch('/__krate/stream/' + id)).body.getReader();
      window.heard = '';
      (async () => {
        for (;;) {
          const { value, done } = await reader.read();
          if (done) return;
          window.heard += new TextDecoder().decode(value);
        }
      })();
      return 1;
    })()"#;
    assert_eq!(ask(listen), "ok 1");
    let hears = |text: &str| {
        format!(
            "await (async () => {{ for (let i = 0; i < 800 && !heard.includes('{text}'); i++) \
             await new Promise(r => setTimeout(r, 50)); return heard.includes('{text}'); }})()"
        )
    };
    let first = r#""id":"mail 1","action":"","closed":false"#;
    assert_eq!(ask(&hears(first)), "ok true", "the click that started it");
    let second = start("mail 2", "open").output().expect("the second launch");
    assert!(second.status.success());
    assert!(second.stdout.is_empty(), "it opened a window of its own");
    let other = r#""id":"mail 2","action":"open","closed":false"#;
    assert_eq!(ask(&hears(other)), "ok true", "handed over");

    assert_eq!(ask("await call('krate/app.supports', 'notify')"), "ok true");
    let send = "await call('krate/notify.send', { id: 'a', title: 'T', actions: [{ id: 'x' }] })";
    let sent = ask(send);
    eprintln!("sending a notification: {sent}");
    // The settings of the machine may forbid it.
    assert!(sent == "ok null" || sent.contains("turned off"), "{sent}");
    assert_eq!(ask("await call('krate/notify.close', 'a')"), "ok null");
    assert_eq!(shell.send("quit"), "ok");
    shell.exits();
}

/// What a signal leaves behind becomes a report when the app runs again.
#[cfg(target_os = "linux")]
#[test]
fn a_shell_that_is_killed_by_a_fault_leaves_a_report() {
    use krate_shell::reports::Reports;
    use krate_shell::sdk::dirs::AppInfo;

    let app = app(r#"{"appId":"dev.krate.faulttest","productName":"Fault"}"#);
    let state = tempfile::tempdir().expect("temp dir");
    let env = [("XDG_STATE_HOME", state.path())];
    let dir = state.path().join("dev.krate.faulttest/log/crashes");
    let start = || {
        let shell = Shell::start_with(&["--dev", "--browser"], app.path(), &env);
        assert!(shell.line().starts_with("url "));
        assert_eq!(shell.line(), "ready");
        shell
    };
    let logs = || std::fs::read_dir(&dir).expect("the directory").count();

    let mut shell = start();
    assert_eq!(logs(), 1, "the place for its last words");
    assert_eq!(shell.send("quit"), "ok");
    shell.exits();
    assert_eq!(logs(), 0, "nothing was wrong");

    for (signal, name) in [("SEGV", "SIGSEGV"), ("ABRT", "SIGABRT")] {
        let mut shell = start();
        let pid = shell.child.id().to_string();
        let sent = Command::new("kill").args(["-s", signal, &pid]).status();
        assert!(sent.expect("kill runs").success());
        // Twice for a signal that no instruction sends again.
        let end = Instant::now() + WAIT;
        let status = loop {
            if let Some(status) = shell.child.try_wait().expect("waited") {
                break status;
            }
            assert!(Instant::now() < end, "it survived {name}");
            std::thread::sleep(Duration::from_millis(50));
            let _ = Command::new("kill").args(["-s", signal, &pid]).status();
        };
        assert_eq!(status.code(), None, "a signal ends it: {status}");
        let info = AppInfo {
            id: "dev.krate.faulttest".into(),
            ..AppInfo::default()
        };
        let (_, new) = Reports::new(dir.clone(), &info).list();
        assert_eq!(new.len(), 1, "{name}");
        assert_eq!(new[0].kind, "fatal");
        assert!(new[0].reason.starts_with(name), "{}", new[0].reason);
    }
}

/// An installed app that updates itself, from its feed to the first start of
/// the new version. What the parts do is tested in `krate-native-update`.
#[cfg(target_os = "linux")]
mod updates {
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use krate_native_update::{Artifact, Feed, Key, this_target};

    use super::*;

    /// A program that tells that it was started.
    const TELLS: &str = "#!/bin/sh\necho \"$0 $*\" > \"$(dirname \"$0\")/started\"\n";

    struct Installed {
        id: &'static str,
        dir: tempfile::TempDir,
        key: Key,
    }

    impl Installed {
        fn new(id: &'static str, url: &str, version: &str) -> Self {
            let dir = tempfile::Builder::new().prefix("inst \u{e9} ").tempdir();
            let dir = dir.expect("temp dir");
            let key = Key::generate().expect("a key");
            let at = dir.path().join("acme");
            std::fs::create_dir_all(at.join("app/dist")).expect("directories");
            std::fs::copy(env!("CARGO_BIN_EXE_krate-shell"), at.join("acme")).expect("copied");
            let page = "<!doctype html><title>installed</title>";
            std::fs::write(at.join("app/dist/index.html"), page).expect("page");
            let manifest = serde_json::json!({
                "appId": id, "version": version, "debug": true,
                "permissions": ["updater"], "singleInstance": true,
                "updater": {"url": url, "publicKey": key.public()},
            });
            let manifest = manifest.to_string();
            std::fs::write(at.join("app/app.json"), manifest).expect("manifest");
            Self { id, dir, key }
        }

        fn at(&self, path: &str) -> PathBuf {
            self.dir.path().join("acme").join(path)
        }

        fn command(&self) -> Command {
            let mut command = Command::new(self.at("acme"));
            for (name, dir) in [("XDG_DATA_HOME", "data"), ("XDG_CACHE_HOME", "cache")] {
                command.env(name, self.dir.path().join(dir));
            }
            command.env("KRATE_UPDATER_ALLOW_HTTP", "1");
            command.env("KRATE_UPDATER_HEALTH_GRACE_MS", "0");
            command
        }

        /// The start of the app once version 1.1.0 was installed over it.
        fn updated(&self, starts: u32) {
            let kept = self.at(".krate-prev");
            std::fs::create_dir(&kept).expect("a directory");
            script(&kept.join("acme"));
            let state = serde_json::json!({
                "phase": "pending", "from": "1.0.0", "to": "1.1.0", "starts": starts,
                "prev": {"kind": "tree", "target": self.dir.path().join("acme"), "exe": self.at("acme"), "dir": kept,
                         "placed": ["acme"], "trashed": ["acme"]},
            });
            let dir = self.dir.path().join("data").join(self.id).join("updater");
            std::fs::create_dir_all(&dir).expect("a directory");
            std::fs::write(dir.join("state.json"), state.to_string()).expect("written");
        }

        fn state(&self) -> String {
            let dir = self.dir.path().join("data").join(self.id);
            std::fs::read_to_string(dir.join("updater/state.json")).expect("a state")
        }
    }

    fn script(path: &Path) {
        std::fs::write(path, TELLS).expect("written");
        std::fs::set_permissions(path, PermissionsExt::from_mode(0o755)).expect("a program");
    }

    fn until(what: &str, done: impl Fn() -> bool) {
        let end = Instant::now() + WAIT;
        while !done() {
            assert!(Instant::now() < end, "never {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Answers each path with its file.
    fn serve(listener: std::net::TcpListener, files: Vec<(&'static str, Vec<u8>)>) {
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut head = [0; 2048];
                let n = stream.read(&mut head).unwrap_or(0);
                let head = String::from_utf8_lossy(&head[..n]).into_owned();
                let path = head.split(' ').nth(1).unwrap_or_default();
                let file = files.iter().find(|(p, _)| *p == path);
                let (status, body) =
                    file.map_or(("404 Not Found", &[][..]), |(_, b)| ("200 OK", b));
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(body);
            }
        });
    }

    #[test]
    fn a_page_updates_the_app() {
        if std::env::var("KRATE_NATIVE_GUI").as_deref() != Ok("1") {
            return;
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let url = format!("http://{}/feed", listener.local_addr().expect("an address"));
        let app = Installed::new("dev.krate.updates1", &url, "1.0.0");
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (name, body) in [("acme", TELLS), ("app/app.json", "{}")] {
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o755);
            header.set_size(body.len() as u64);
            tar.append_data(&mut header, name, body.as_bytes())
                .expect("an entry");
        }
        let file = tar.into_inner().and_then(|gz| gz.finish()).expect("a file");
        let target = this_target();
        let of = Artifact {
            app_id: app.id,
            target: &target,
            version: "1.1.0",
        };
        let feed = Feed {
            version: "1.1.0".into(),
            notes: "news".into(),
            url: "a.tar.gz".into(),
            signature: app.key.sign(&of, &*file).expect("signed"),
            size: file.len() as u64,
            ..Feed::default()
        };
        let feed = serde_json::to_vec(&feed).expect("json");
        serve(listener, vec![("/feed", feed), ("/a.tar.gz", file)]);

        let mut shell = Shell::spawn(app.command().arg("--dev"));
        assert_eq!(shell.line(), "ready");
        let mut ask = |js: &str| {
            let js = format!("(async () => {{ {CALL} return {js} }})()");
            let js = serde_json::to_string(&js).expect("a string");
            shell.send(&format!("query @json {js}"))
        };
        assert!(ask("await call('krate/updater.apply')").contains("no_update"));
        let offer = ask("await call('krate/updater.check')");
        assert!(
            offer.contains(r#""version":"1.1.0","notes":"news""#),
            "{offer}"
        );
        assert!(ask("await call('krate/updater.apply')").contains("not_downloaded"));
        let load =
            "await (await fetch('/__krate/stream/' + await call('krate/updater.download'))).text()";
        let told = ask(load);
        assert!(told.contains("done") && !told.contains("err"), "{told}");
        assert_eq!(ask("await call('krate/updater.apply')"), "ok null");
        assert_eq!(ask("await call('krate/updater.relaunch')"), "ok null");
        shell.exits();
        // The new program, and not the old one that ran and was moved.
        until("started", || app.at("started").exists());
        let started = std::fs::read_to_string(app.at("started")).expect("told");
        assert_eq!(
            started.trim(),
            format!("{} --dev", app.at("acme").display())
        );
        assert!(app.state().contains(r#""phase": "pending""#));
        assert!(app.at(".krate-prev/acme").exists());
    }

    #[test]
    fn a_new_version_shows_that_it_starts() {
        if std::env::var("KRATE_NATIVE_GUI").as_deref() != Ok("1") {
            return;
        }
        let app = Installed::new("dev.krate.updates2", "https://updates.invalid/", "1.1.0");
        app.updated(0);
        let shell = Shell::spawn(&mut app.command());
        assert_eq!(shell.line(), "ready");
        until("confirmed", || !app.at(".krate-prev").exists());
        assert!(!app.state().contains("pending"), "{}", app.state());
        drop(shell);
    }

    /// Needs no window: the old version is back before there would be one.
    #[test]
    fn a_version_that_crashed_is_undone() {
        let app = Installed::new("dev.krate.updates3", "https://updates.invalid/", "1.1.0");
        app.updated(1);
        let shell = Shell::spawn(&mut app.command());
        shell.logs("1.0.0 is back");
        shell.exits();
        until("started", || app.at("started").exists());
        assert_eq!(
            std::fs::read(app.at("acme")).expect("a file"),
            TELLS.as_bytes()
        );
        assert!(!app.at(".krate-prev").exists() && !app.at(".krate-failed").exists());
        let state = app.state();
        assert!(
            state.contains("rolled_back") && state.contains(r#""failed": "1.1.0""#),
            "{state}"
        );
    }
}

/// Go host code uses the SDK over a socket. `KRATE_TEST_GOHOST` names the
/// program of `tests/gohost`.
#[test]
fn a_go_host_takes_a_picture() {
    let gui = std::env::var("KRATE_NATIVE_GUI").as_deref() == Ok("1");
    let (true, Some(program)) = (gui, std::env::var_os("KRATE_TEST_GOHOST")) else {
        eprintln!("skipped: needs KRATE_NATIVE_GUI=1 and a Go host in KRATE_TEST_GOHOST");
        return;
    };
    let app = app(
        r#"{"appId":"dev.krate.gohost","gohost":{"binary":"gohost.exe","funcs":["t.Picture"],"streams":[],"signals":[]}}"#,
    );
    std::fs::copy(program, app.path().join("gohost.exe")).expect("the host");
    let page = "<!doctype html><title>blue</title><body style='margin:0;height:100vh;background:#0000ff'></body>";
    std::fs::write(app.path().join("dist/index.html"), page).expect("the page");
    let mut shell = Shell::start(&["--dev"], app.path());
    assert_eq!(shell.line(), "ready");
    let js = format!("(async () => {{ {CALL} return await call('t.Picture') }})()");
    let js = serde_json::to_string(&js).expect("a string");
    assert_eq!(
        shell.send(&format!("query @json {js}")),
        "ok \"png true 0 0 3\""
    );
    assert_eq!(shell.send("quit"), "ok");
    shell.exits();
}
