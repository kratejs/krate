//! Rust host code: what the page sees of it, its build functions and its
//! program. These need cargo.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use krate_diag::Diagnostic;
use krate_native::app::Target;
use krate_native::go::Purpose;
use krate_native::host::{HostCode, Kind};
use krate_native::rusthost::{RustHost, cargo_version, connect};
use krate_native_proto::wire::{Date, Frame, FrameBuffer, Payload, Value};

use crate::common::{Files, places};
use crate::host::{app, built, overlay};

const TASKS: &str = include_str!("data/rust/tasks.rs");
const MODEL: &str = include_str!("data/rust/model.rs");
const TOKEN: &str = "ab12";

fn rust_app(all: &[(&str, &str)]) -> Option<Files> {
    if let Err(why) = cargo_version(Path::new(".")) {
        assert!(
            std::env::var_os("KRATE_REQUIRE_E2E").is_none(),
            "cargo is needed: {why}"
        );
        return None;
    }
    Some(app(all))
}

fn try_connect(f: &Files) -> Result<(HostCode, RustHost), Vec<Diagnostic>> {
    let project = f.project();
    let out = f.root().join(".krate/native");
    let mut code = built(f);
    let host = connect(&project, &mut code, &out, false)?.expect("Rust host code");
    code.finish(&project, &out)?;
    Ok((code, host))
}

fn connected(f: &Files) -> (HostCode, RustHost) {
    try_connect(f).unwrap_or_else(|e| panic!("{e:#?}"))
}

fn errors(f: &Files) -> Vec<Diagnostic> {
    match try_connect(f) {
        Ok(_) => panic!("no error"),
        Err(e) => e,
    }
}

/// Only so that an answer that never comes is a failure and not a job that
/// hangs.
const LIMIT: Option<Duration> = Some(Duration::from_secs(300));

/// The program while it runs. Dropping it closes its stdin, which ends it.
struct Running {
    program: Child,
    base: String,
}

impl Running {
    fn start(program: &Path) -> Self {
        let mut program = Command::new(program)
            .env("KRATE_GOHOST_SOCKET", "tcp:127.0.0.1:0")
            .env("KRATE_GOHOST_TOKEN", TOKEN)
            .env("KRATE_DEV", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the program starts");
        let mut line = String::new();
        let out = program.stdout.take().expect("its output");
        BufReader::new(out).read_line(&mut line).expect("a line");
        let at = line.trim().strip_prefix("ready tcp:").expect("ready");
        Self {
            base: format!("http://{at}/__krate"),
            program,
        }
    }

    fn get(&self, path: &str) -> Frames {
        let r = ureq::get(format!("{}{path}", self.base))
            .config()
            .timeout_global(LIMIT)
            .build()
            .header("x-krate-token", TOKEN)
            .call()
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        Frames::of(r)
    }

    fn post(&self, name: &str, args: &Value) -> Frames {
        let call = Value::Object(vec![
            ("id".into(), Value::Int(1)),
            ("fn".into(), Value::String(format!("src/lib/tasks.{name}"))),
            ("args".into(), args.clone()),
        ]);
        let calls = Value::Object(vec![("calls".into(), Value::Array(vec![call]))]);
        let body = Payload::from_value(&calls).expect("a call").into_frame();
        let r = ureq::post(format!("{}/call", self.base))
            .config()
            .timeout_global(LIMIT)
            .build()
            .header("x-krate-token", TOKEN)
            .header("x-krate-window", "main")
            .send(&body.encode()[..])
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        Frames::of(r)
    }

    /// What a call answers: its key (`ok`, `err` or `stream`) and the value.
    fn call(&self, name: &str, args: Vec<Value>) -> (String, Value) {
        let frame = self.post(name, &Value::Array(args)).next();
        let mut all = frame.expect("an answer").members().expect("an object");
        let (key, value) = all.remove(1);
        (key, value.to_value().expect("a value"))
    }

    fn ok(&self, name: &str, args: Vec<Value>) -> Value {
        match self.call(name, args) {
            (key, value) if key == "ok" => value,
            other => panic!("{name}: {other:?}"),
        }
    }

    /// The code and the message of the error.
    fn err(&self, name: &str, args: Vec<Value>) -> (String, String) {
        let (key, value) = self.call(name, args);
        assert_eq!(key, "err", "{name}: {value:?}");
        let text = |k| {
            value
                .get(k)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        (text("code"), text("message"))
    }

    fn stream(&self, name: &str, args: Vec<Value>) -> Frames {
        match self.call(name, args) {
            (key, Value::String(id)) if key == "stream" => self.get(&format!("/stream/{id}")),
            other => panic!("{name}: {other:?}"),
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        drop(self.program.stdin.take());
        let _ = self.program.wait();
    }
}

struct Frames {
    from: Box<dyn Read>,
    buffer: FrameBuffer,
}

impl Frames {
    fn of(r: ureq::http::Response<ureq::Body>) -> Self {
        Self {
            from: Box::new(r.into_body().into_reader()),
            buffer: FrameBuffer::default(),
        }
    }

    fn next(&mut self) -> Option<Frame> {
        loop {
            if let Some(frame) = self.buffer.next().expect("a frame") {
                return Some(frame);
            }
            let mut chunk = vec![0; 4096];
            let n = self.from.read(&mut chunk).expect("more");
            if n == 0 {
                return None;
            }
            chunk.truncate(n);
            self.buffer.push(chunk.into());
        }
    }

    fn json(&mut self) -> String {
        self.next().map_or("end".into(), |f| f.json().to_owned())
    }
}

const PAGE: &str = "import { list, add, echo, find, delete as remove, read, reverse, later, sizes, window as who } from '../lib/tasks.rs';
import { crash, crash_blocking, forever, numbers, endless, fails, refused, COUNT, TITLES } from '../lib/tasks.rs';
export default () => <p onClick={() => [list, add, echo, find, remove, read, reverse, later, sizes, who, crash, crash_blocking, forever, numbers, endless, fails, refused]}>{COUNT()}{TITLES()}</p>;
";

#[test]
fn a_rust_file_that_the_ui_imports() {
    let Some(f) = rust_app(&[
        ("src/lib/tasks.rs", TASKS),
        ("src/lib/model.rs", MODEL),
        ("src/pages/index.tsx", PAGE),
    ]) else {
        return;
    };
    let (code, host) = connected(&f);
    assert!(code.warnings.is_empty(), "{:#?}", code.warnings);
    let [tasks] = &host.modules[..] else {
        panic!("{:#?}", host.modules)
    };
    assert_eq!(tasks.id, "src/lib/tasks");
    assert_eq!(host.ids(Kind::Stream).len(), 4);
    assert_eq!(
        host.ids(Kind::Signal),
        ["src/lib/tasks.COUNT", "src/lib/tasks.TITLES"]
    );
    let types = std::fs::read_to_string(&tasks.dts).expect("written");
    let golden = include_str!("data/rust/tasks.rs.d.ts.golden").replace("\r\n", "\n");
    assert_eq!(types, golden);
    let stub = overlay(&f, &code, "src/lib/tasks.rs");
    for want in [
        "} from \"../../.krate/native/app.js\";",
        "export const add = (a0, a1, opts) => __krateCall(\"src/lib/tasks.add\", [a0, a1], opts);",
        "const delete_ = (a0, opts) => __krateCall(\"src/lib/tasks.delete\", [a0], opts);\nexport { delete_ as delete };",
        "export const COUNT = __krateSig(\"src/lib/tasks.COUNT\");",
        "export const numbers = (a0, opts) => __krateStream(",
    ] {
        assert!(stub.contains(want), "missing {want}:\n{stub}");
    }

    let program = f.root().join("app/rusthost/krate-rusthost");
    host.compile(&program, &Target::default(), Purpose::Develop)
        .unwrap_or_else(|e| panic!("{}", krate_diag::format_diagnostics(&e)));
    let run = Running::start(&program);
    calls(&run);
    streams_and_signals(&run);
}

fn text(s: &str) -> Value {
    Value::String(s.into())
}

fn calls(run: &Running) {
    let list = run.ok("list", vec![]);
    let Value::Array(tasks) = list else {
        panic!("{list:?}")
    };
    let task = &tasks[0];
    assert_eq!(task.get("createdAt"), Some(&Value::Date(Date(1500))));
    // Bytes are bytes also when there are none.
    assert_eq!(task.get("icon"), Some(&Value::Bytes(Default::default())));
    assert_eq!(task.get("tags"), None);
    assert_eq!(task.get("note"), Some(&Value::Null));
    // What came out goes in again.
    assert_eq!(run.ok("echo", vec![task.clone()]), *task);

    let added = run.ok("add", vec![text("two")]);
    assert_eq!(added.get("title"), Some(&text("two")));
    let (_, e) = run.call("add", vec![text("")]);
    assert_eq!(e.get("code"), Some(&text("empty")));
    let field = Value::Object(vec![("field".into(), text("title"))]);
    assert_eq!(e.get("data"), Some(&field));
    let is = |(code, message): (String, String), want: (&str, &str)| {
        assert!(
            code == want.0 && message.contains(want.1),
            "{code}: {message}"
        );
    };
    is(
        run.err("delete", vec![Value::Int(3)]),
        ("internal", "no task 3"),
    );
    is(run.err("read", vec![]), ("internal", "os error"));
    is(run.err("add", vec![]), ("bad_args", "missing title"));
    is(run.err("add", vec![Value::Int(1)]), ("bad_args", "title: "));
    is(run.err("list", vec![Value::Null]), ("bad_args", "too many"));
    is(run.err("nothing", vec![]), ("not_found", "nothing"));
    is(run.err("crash", vec![]), ("panic", "on purpose"));
    is(run.err("crash_blocking", vec![]), ("panic", "tasks.rs"));
    let data = Value::Bytes(vec![1, 2, 3].into());
    assert_eq!(
        run.ok("reverse", vec![data]),
        Value::Bytes(vec![3, 2, 1].into())
    );
    let later = run.ok("later", vec![Value::Date(Date(1000)), Value::Int(5)]);
    assert_eq!(later, Value::Date(Date(1005)));
    assert_eq!(run.ok("window", vec![]), text("main"));
    let sizes = Payload::from_value(&run.ok("sizes", vec![])).expect("sizes");
    assert_eq!(sizes.json(), "{\"7\":[0.5,true]}");
}

fn streams_and_signals(run: &Running) {
    let mut numbers = run.stream("numbers", vec![Value::Int(2)]);
    let all = [numbers.json(), numbers.json(), numbers.json()];
    assert_eq!(all, ["{\"v\":0}", "{\"v\":1}", "{\"end\":true}"]);
    let mut fails = run.stream("fails", vec![]);
    assert_eq!(fails.json(), "{\"v\":1}");
    assert!(fails.json().contains("\"code\":\"cut\""));
    assert_eq!(run.err("refused", vec![]).0, "closed");

    let mut signals = run.get("/signals?names=src/lib/tasks.COUNT,src%2Flib/tasks.TITLES");
    let mut first = [signals.json(), signals.json()];
    first.sort();
    assert_eq!(
        first,
        [
            "{\"sig\":\"src/lib/tasks.COUNT\",\"v\":2}",
            "{\"sig\":\"src/lib/tasks.TITLES\",\"v\":[\"a\"]}"
        ]
    );
    // The reader leaves, and the code of the stream ends. It says so in COUNT.
    let mut endless = run.stream("endless", vec![]);
    assert_eq!(endless.json(), "{\"v\":{\"$b\":0}}");
    drop(endless);
    assert_eq!(
        signals.json(),
        "{\"sig\":\"src/lib/tasks.COUNT\",\"v\":101}"
    );
    // The same for a call.
    let body = "{\"calls\":[{\"id\":7,\"fn\":\"src/lib/tasks.forever\"}]}";
    let frame = Frame::from_json(body).encode();
    let request = format!(
        "POST /__krate/call HTTP/1.1\r\nhost: a\r\nx-krate-token: {TOKEN}\r\ncontent-length: {}\r\n\r\n",
        frame.len()
    );
    let at = run.base.trim_start_matches("http://");
    let mut io =
        std::net::TcpStream::connect(at.split('/').next().expect("an address")).expect("connected");
    io.set_read_timeout(LIMIT).expect("a limit");
    std::io::Write::write_all(&mut io, &[request.as_bytes(), &frame[..]].concat()).expect("sent");
    // The head of the answer may come before the call runs, and a call that has
    // not begun has nothing to end.
    let mut head = [0; 15];
    io.read_exact(&mut head).expect("an answer");
    assert_eq!(&head, b"HTTP/1.1 200 OK");
    assert_eq!(signals.json(), "{\"sig\":\"src/lib/tasks.COUNT\",\"v\":50}");
    drop(io);
    assert_eq!(
        signals.json(),
        "{\"sig\":\"src/lib/tasks.COUNT\",\"v\":102}"
    );
    let without = ureq::get(format!("{}/signals?names=a", run.base)).call();
    assert!(matches!(without, Err(ureq::Error::StatusCode(401))));
}

#[test]
fn mistakes_in_rust_host_code() {
    let page = |names: &str| {
        format!(
            "import {{ {names} }} from '../lib/a.rs';\nexport default () => <p onClick={{() => [{names}]}} />;\n"
        )
    };
    let lib = "use krate::prelude::*;

pub fn works() -> u32 { 1 }
fn hidden() {}
pub fn borrows(name: &str) {}
pub fn any<T: Serialize>(of: T) {}
pub const MAX: u32 = 1;
pub static PLAIN: u32 = 1;
pub fn odd() -> Opaque { Opaque }
pub struct Opaque;
";
    let Some(f) = rust_app(&[
        ("src/lib/a.rs", lib),
        (
            "src/pages/index.tsx",
            &page("works, hidden, borrows, any, MAX, PLAIN, nothing"),
        ),
    ]) else {
        return;
    };
    let mut found = places(&errors(&f));
    found.sort();
    assert_eq!(
        found,
        [
            "KR7260 src/lib/a.rs:4",
            "KR7260 src/lib/a.rs:7",
            "KR7260 src/lib/a.rs:8",
            "KR7260 src/pages/index.tsx:1",
            "KR7261 src/lib/a.rs:5",
            "KR7261 src/lib/a.rs:6",
        ]
    );
    // A type that cannot be told is a warning, and its place is where it is used.
    f.write("src/pages/index.tsx", page("odd"));
    let (code, host) = connected(&f);
    assert_eq!(places(&code.warnings), ["KR7262 src/lib/a.rs:9"]);
    let types = std::fs::read_to_string(&host.modules[0].dts).expect("written");
    assert!(types.contains("function odd(opts?: CallOptions): Promise<unknown>;"));
    // Rustc says that it is no value for the page, at the function.
    let to = f.root().join("host");
    let compile = |host: &RustHost| host.compile(&to, &Target::default(), Purpose::Develop);
    let e = compile(&host).expect_err("not a value");
    assert_eq!(places(&e)[0], "KR7263 src/lib/a.rs:9", "{e:#?}");
    assert!(e[0].hint.contains("Serialize"), "{e:#?}");

    f.write("src/pages/index.tsx", page("works"));
    f.write("src/lib/a.rs", "pub fn works() -> u32 {\n    nothing\n}\n");
    let e = compile(&connected(&f).1).expect_err("an error");
    assert_eq!(places_of(&e), ["KR7263 src/lib/a.rs:2"], "{e:#?}");
    f.write("src/lib/a.rs", "pub fn works( {}\n");
    assert_eq!(places(&errors(&f)), ["KR7265 src/lib/a.rs:1"]);
    f.write("src/lib/a.rs", "mod b;\npub fn works() {}\n");
    assert_eq!(places(&errors(&f)), ["KR7265 src/lib/a.rs:1"]);

    f.write(
        "src/pages/index.tsx",
        "import * as a from '../lib/a.rs';\nexport default () => <p>{a.works}</p>;\n",
    );
    assert_eq!(places(&errors(&f)), ["KR7260 src/pages/index.tsx:1"]);
}

/// Without the check for a hint: not every error of rustc has one.
fn places_of(all: &[Diagnostic]) -> Vec<String> {
    let place = |d: &Diagnostic| format!("{} {}:{}", d.code.as_str(), d.file, d.line);
    all.iter().map(place).collect()
}

#[test]
fn rust_functions_that_run_while_the_app_is_built() {
    let lib = "use krate::prelude::*;

#[derive(Serialize)]
pub struct Post { title: String, size: usize }

// krate:build
pub fn load(name: String, n: usize) -> Result<Post> {
    println!(\"loading\");
    if n > 9 {
        return Err(Error::new(\"many\", \"too many\"));
    }
    Ok(Post { title: name, size: n })
}

pub fn later() -> u32 { 1 }
";
    let page = |call: &str| {
        format!(
            "import {{ load, later }} from '../lib/a.rs';\nconst post = {call};\nexport default () => <p onClick={{later}}>{{post.title}}</p>;\n"
        )
    };
    let Some(f) = rust_app(&[
        ("src/lib/a.rs", lib),
        ("src/pages/index.tsx", &page("load(\"one\", 2)")),
    ]) else {
        return;
    };
    let (code, host) = connected(&f);
    assert_eq!(host.modules[0].build, ["load"]);
    assert_eq!(host.served(), ["src/lib/a.later"]);
    let index = overlay(&f, &code, "src/pages/index.tsx");
    let want = "const post = ({\"title\":\"one\",\"size\":2});";
    assert!(index.contains(want), "{index}");
    f.write("src/pages/index.tsx", page("load(\"one\", 10)"));
    let e = errors(&f);
    assert_eq!(places(&e), ["KR7242 src/pages/index.tsx:2"]);
    assert!(e[0].message.contains("too many"), "{e:#?}");
}
