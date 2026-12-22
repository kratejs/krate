//! The real binary, driven as the CLI drives it: commands on stdin, replies
//! on stdout. Ported from `packages/native/cmd/krate-shell/main_test.go`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(30);

struct Shell {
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

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Shell {
    fn start(args: &[&str], app: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_krate-shell"))
            .args(args)
            .arg(app)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the shell starts");
        let lines = read_lines(child.stdout.take().expect("piped"));
        let errors = read_lines(child.stderr.take().expect("piped"));
        Self {
            stdin: child.stdin.take(),
            child,
            lines,
            errors,
        }
    }

    fn line(&self) -> String {
        self.lines.recv_timeout(WAIT).expect("a line on stdout")
    }

    fn send(&mut self, command: &str) -> String {
        let stdin = self.stdin.as_mut().expect("open");
        writeln!(stdin, "{command}")
            .and_then(|()| stdin.flush())
            .expect("written");
        self.line()
    }

    /// Waits for a line on stderr that holds `text`.
    fn logs(&self, text: &str) {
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

    fn exits(mut self) {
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

fn app(manifest: &str) -> tempfile::TempDir {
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

fn get(url: &str, headers: &str) -> String {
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
