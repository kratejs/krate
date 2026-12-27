//! Compiled pages in a window, driven by real input. The logic is written by
//! hand here, on the border that the generated library uses.

// A library of logic is entered through C functions.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::Mutex;

use krate_doc::Button;
use krate_logic_abi::{Entry, Host, Logic, Node, RemoteHost, Table, VERSION, outcome, serve_logic};
use krate_native_renderer::{load_logic, provide_logic};

use crate::paper::{Stage, play_in};

/// What the scripts of the test pages would do, by the ids of their elements.
struct Scripted {
    host: RemoteHost,
    clicks: RefCell<u32>,
    heard: RefCell<String>,
    answer: RefCell<String>,
    /// Animation callbacks that are left, and whether one set a timer.
    frames: Cell<u32>,
    timer: Cell<bool>,
}

impl Scripted {
    fn by_id(&self, id: &str) -> Option<Node> {
        self.host.element_by_id(id)
    }

    fn say(&self, id: &str, text: &str) {
        if let Some(node) = self.by_id(id) {
            for child in self.host.children(node) {
                self.host.remove(child);
                self.host.drop_tree(child);
            }
            self.host.set_text(node, text);
        }
    }
}

impl Logic for Scripted {
    fn open(&self, page: &str) -> bool {
        heard_in(page, "open".into());
        if page == "broken.html" {
            panic!("the test breaks at the start");
        }
        if page == "clipboard.html" {
            self.host.set_clipboard("fixture");
            let text = self.host.clipboard();
            let formats = self.host.editing("clipFormats", &[], &krate_logic_abi::pack(&[], &[]));
            let (status, names) = krate_logic_abi::unpack(&formats);
            let request = krate_logic_abi::pack(&[], &[b"text/plain"]);
            let data = self.host.editing("clipReadFormat", &[], &request);
            let denied = text.is_none()
                && status == [0.0]
                && names.is_empty()
                && krate_logic_abi::unpack(&data).1.is_empty();
            self.say("out", if denied { "denied" } else { "unexpected access" });
            return true;
        }
        self.say("out", &format!("opened {page}"));
        let kept = self.host.storage(0);
        if let Some(value) = kept.chunks(2).find(|p| p[0] == "k") {
            self.say("kept", &value[1]);
        }
        true
    }

    fn event(&self, kind: &str, target: Node, _: bool, _: &[f64], _: &str) -> u32 {
        let name = self.host.attribute(target, "id").unwrap_or_default();
        if matches!(kind, "input" | "change") {
            let mut heard = self.heard.borrow_mut();
            heard.push_str(&format!("{kind}:{name};"));
            let text = heard.clone();
            drop(heard);
            self.say("heard", &text);
        }
        if kind == "keyup" && name == "moving" {
            let row = self.by_id("row").unwrap();
            let to = self.by_id("destination").unwrap();
            self.host.insert(to, row, None);
            // A compiled moveBefore silently restores focus on older hosts.
            if self.host.active().is_none() {
                self.host.focus(target);
            }
            self.say("out", "moved");
        }
        if kind != "click" {
            return 0;
        }
        match name.as_str() {
            "boom" => panic!("the test breaks"),
            "count" => {
                let mut clicks = self.clicks.borrow_mut();
                *clicks += 1;
                self.say("out", &clicks.to_string());
            }
            "soon" => heard_in("early.html", "click".into()),
            "animate" => {
                self.frames.set(15);
                self.host.request_frame();
            }
            "stop" => return outcome::PREVENTED,
            "sent" => {
                self.say("out", "sent");
                return outcome::HANDLED;
            }
            "get" => self.host.fetch(
                7,
                "POST",
                "/echo",
                "content-type: text/plain",
                Some(b"back"),
            ),
            "go" => self.host.navigate("/engine", false),
            "keep" => self.host.store(0, Some("k"), Some("stored")),
            "push" => {
                self.host
                    .push_state(&format!("{}#x", self.host.url()), "1", false);
                self.say("out", &self.host.state().unwrap_or_default());
            }
            _ => {}
        }
        0
    }

    // What typing says comes this way, with the target among the numbers.
    fn user_event(&self, name: &str, numbers: &[f64], _: &[u8]) -> bool {
        let target = Node(numbers.get(1).copied().unwrap_or(0.0) as u64);
        self.event(name, target, false, &[], "");
        false
    }

    fn pump(&self) -> f64 {
        if self.timer.take() {
            heard_in("frames.html", "due".into());
        }
        -1.0
    }

    fn frame(&self) -> bool {
        let Some(left) = self.frames.get().checked_sub(1) else {
            return false;
        };
        self.frames.set(left);
        self.timer.set(true);
        heard_in("frames.html", "frame".into());
        if left > 0 {
            self.host.request_frame();
        }
        true
    }

    fn environment_changed(&self, _: bool) {}
    fn scrolled(&self) {}

    fn answer(&self, id: u32, part: u32, status: u32, _: &str, bytes: &[u8]) {
        let mut answer = self.answer.borrow_mut();
        match part {
            0 => answer.push_str(&format!("{id} {status} ")),
            1 => answer.push_str(&String::from_utf8_lossy(bytes)),
            _ => {
                let text = answer.clone();
                drop(answer);
                self.say("out", &text);
            }
        }
    }

    fn traversed(&self, _: &str, _: &str) {}
    fn unload(&self) {}
    fn collect(&self) {}

    fn open_first(&self, page: &str, count: u32) -> bool {
        heard_in(page, format!("first {count}"));
        true
    }

    fn discard(&self) {
        heard_in("discarded", "once".into());
    }

    fn still(&self) {
        let url = self.host.url();
        heard_in(url.rsplit('/').next().unwrap_or_default(), "still".into());
    }
}

/// What the logic was asked, by page.
static ASKED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

fn heard_in(page: &str, what: String) {
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    asked.push((page.to_owned(), what));
}

fn asked(page: &str) -> Vec<String> {
    let asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    let of = asked.iter().filter(|a| a.0 == page);
    of.map(|a| a.1.clone()).collect()
}

unsafe extern "C" fn entry(version: u32, host: *const Table) -> *const Table {
    if version != VERSION {
        return std::ptr::null();
    }
    // SAFETY: the renderer made the table and keeps it.
    let host = unsafe { RemoteHost::new(host) };
    // The runtime asks for the document while it is made.
    let _ = host.document();
    serve_logic(Box::new(Scripted {
        host,
        clicks: RefCell::new(0),
        heard: RefCell::default(),
        answer: RefCell::default(),
        frames: Cell::default(),
        timer: Cell::default(),
    }))
}

unsafe extern "C" fn other_version(_: u32, _: *const Table) -> *const Table {
    std::ptr::null()
}

/// An app directory whose pages all have compiled logic, except `engine.html`.
fn app(name: &str, linked: Option<Entry>) -> PathBuf {
    app_of(
        name,
        linked,
        r#""index.html":"compiled","broken.html":"compiled","order.html":"compiled","pause.html":"compiled","engine.html":{"engine":["x"]}"#,
    )
}

/// The same with the pages of its `logic.json` given.
pub fn app_of(name: &str, linked: Option<Entry>, pages: &str) -> PathBuf {
    let library = format!("lib{name}.so");
    if let Some(entry) = linked {
        provide_logic(&library, entry);
    }
    let dir = std::env::temp_dir().join(format!("krate-compiled-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let manifest = format!(r#"{{"version":1,"library":"{library}","pages":{{{pages}}}}}"#);
    std::fs::write(dir.join("logic.json"), manifest).expect("written");
    dir
}

/// A page whose own script says that an engine ran it.
const PAGE: &str = r#"<button id=count>count</button> <button id=get>get</button>
<button id=go>go</button> <button id=boom>boom</button> <button id=keep>keep</button> <button id=push>push</button>
<input type=checkbox id=box> <input id=text> <form action=/engine><button id=sent>sent</button></form><p id=out></p><p id=heard></p><p id=kept></p>
<script type=module>el("out").textContent = "engine"</script>"#;
const ENGINE: &str =
    r#"<p id=out></p><script>el("out").textContent = localStorage.getItem("k") || "none"</script>"#;

pub fn text(s: &Stage, v: krate_native_platform::ViewRef, id: &str, want: &str) {
    let js = format!("document.getElementById('{id}').textContent");
    let want = format!("{want:?}");
    let got = RefCell::new(String::new());
    let start = std::time::Instant::now();
    s.until(&format!("{id} is {want}"), || {
        got.replace(format!("{:?}", s.query(v, &js)));
        assert!(
            start.elapsed().as_secs() < 10,
            "{id} is {}, not {want}",
            got.borrow()
        );
        s.query(v, &js).as_deref() == Ok(&*want)
    });
}

pub fn press(
    s: &Stage,
    w: krate_native_platform::WindowRef,
    v: krate_native_platform::ViewRef,
    id: &str,
) {
    let at = s.middle(v, &format!("#{id}"));
    s.click(w, at, Button::Main);
}

#[test]
fn compiled_clipboard_reads_respect_the_permission_decision() {
    let dir = app_of("clipboard", Some(entry), r#""clipboard.html":"compiled""#);
    play_in(dir, false, &[("/clipboard", PAGE)], |s| {
        let (_, v) = s.open("/clipboard");
        text(s, v, "out", "denied");
    });
}

#[test]
fn moving_a_focused_row_preserves_the_uncommitted_edit() {
    let dir = app("row-move", Some(entry));
    let page = "<div id=row><input id=moving></div><div id=destination></div>\
                <button id=next>Next</button><p id=out></p><p id=heard></p>";
    play_in(dir, false, &[("/", page)], |s| {
        let (w, v) = s.open("/");
        press(s, w, v, "moving");
        s.key(w, "x", Default::default());
        text(s, v, "out", "moved");
        text(s, v, "heard", "input:moving;");
        assert_eq!(
            s.query(v, "document.activeElement.parentNode.parentNode.id").as_deref(),
            Ok("\"destination\"")
        );
        s.key(w, "Tab", Default::default());
        text(s, v, "heard", "input:moving;change:moving;");
    });
}

#[test]
fn leaving_the_compiled_document_by_tab_commits_the_edit_once() {
    let dir = app("tab-out", Some(entry));
    let page = "<button id=first>First</button><textarea id=last></textarea><p id=heard></p>";
    play_in(dir, false, &[("/", page)], |s| {
        let (w, v) = s.open("/");
        press(s, w, v, "last");
        s.key(w, "x", Default::default());
        text(s, v, "heard", "input:last;");
        s.key(w, "Tab", 0);
        text(s, v, "heard", "input:last;change:last;");
        assert_eq!(s.query(v, "document.activeElement.localName").as_deref(), Ok("\"body\""));
        s.key(w, "Tab", krate_doc::MOD_SHIFT);
        assert_eq!(s.query(v, "document.activeElement.id").as_deref(), Ok("\"last\""));
        s.key(w, "Tab", 0);
        assert_eq!(s.query(v, "document.activeElement.localName").as_deref(), Ok("\"body\""));
        text(s, v, "heard", "input:last;change:last;");
    });
}

#[test]
fn a_compiled_page_takes_real_input() {
    let dir = app("input", Some(entry));
    play_in(dir, false, &[("/", PAGE), ("/engine", ENGINE)], |s| {
        let (w, v) = s.open("/");
        // The logic ran, and the module of the page did not.
        text(s, v, "out", "opened index.html");
        press(s, w, v, "count");
        press(s, w, v, "count");
        text(s, v, "out", "2");
        // An engine that answers the query hears nothing twice.
        s.query(v, "document.getElementById('count').click()")
            .expect("a click");
        text(s, v, "out", "3");
        press(s, w, v, "count");
        text(s, v, "out", "4");

        press(s, w, v, "box");
        text(s, v, "heard", "input:box;change:box;");
        // And an engine's click, as a test makes it.
        s.query(v, "document.getElementById('box').click()")
            .expect("a click");
        text(s, v, "heard", "input:box;change:box;input:box;change:box;");
        press(s, w, v, "text");
        s.key(w, "a", Default::default());
        press(s, w, v, "count");
        text(
            s,
            v,
            "heard",
            "input:box;change:box;input:box;change:box;input:text;change:text;",
        );

        // What the logic did itself the renderer does not do again.
        press(s, w, v, "sent");
        text(s, v, "out", "sent");
        press(s, w, v, "get");
        text(s, v, "out", "7 200 back");
        assert!(s.ever("POST /echo v1 back"));

        press(s, w, v, "push");
        text(s, v, "out", "1");
        assert_eq!(s.query(v, "location.hash").as_deref(), Ok("\"#x\""));
    });
}

/// What `krate native test` does to fill a field, and what a tool that
/// listens in the page hears of the user.
#[test]
fn a_test_fills_a_compiled_page_and_hears_the_user_there() {
    let dir = app("fill", Some(entry));
    play_in(dir, false, &[("/", PAGE)], |s| {
        let (w, v) = s.open("/");
        text(s, v, "out", "opened index.html");
        let fill = "(() => { const el = document.getElementById('text'); el.focus(); el.value = 'filled'; \
             el.dispatchEvent(new InputEvent('input', {bubbles: true})); \
             el.dispatchEvent(new Event('change', {bubbles: true})); })()";
        s.query(v, fill).expect("filled");
        text(s, v, "heard", "input:text;change:text;");
        // Leaving the field is no second change.
        press(s, w, v, "count");
        text(s, v, "out", "1");
        text(s, v, "heard", "input:text;change:text;");

        let watch = "(() => { globalThis.seen = 0; document.getElementById('text')\
             .addEventListener('input', () => seen++); })()";
        s.query(v, watch).expect("watching");
        press(s, w, v, "text");
        s.key(w, "a", Default::default());
        text(s, v, "heard", "input:text;change:text;input:text;");
        assert_eq!(s.query(v, "seen").as_deref(), Ok("1"));
        // And the engine did nothing with the click on its own.
        press(s, w, v, "box");
        assert_eq!(
            s.query(v, "document.getElementById('box').checked")
                .as_deref(),
            Ok("true")
        );
    });
}

#[test]
fn a_compiled_page_leads_to_one_on_the_engine_with_the_same_storage() {
    let dir = app("leave", Some(entry));
    play_in(dir, false, &[("/", PAGE), ("/engine", ENGINE)], |s| {
        let (w, v) = s.open("/");
        text(s, v, "out", "opened index.html");
        press(s, w, v, "keep");
        press(s, w, v, "go");
        s.hears("Navigated v1 /engine");
        text(s, v, "out", "stored");
        // And back: a new document with compiled logic.
        s.query(v, "history.back()").expect("back");
        text(s, v, "out", "opened index.html");
        text(s, v, "kept", "stored");
    });
}

#[test]
fn a_library_that_is_missing_or_of_another_version_leaves_the_page_to_the_engine() {
    for (name, linked) in [("gone", None), ("old", Some(other_version as Entry))] {
        let dir = app(name, linked);
        play_in(dir, false, &[("/", PAGE)], |s| {
            let (_, v) = s.open("/");
            text(s, v, "out", "engine");
        });
    }
}

#[test]
fn a_fault_in_a_compiled_page_leaves_it_to_the_engine() {
    let dir = app("fault", Some(entry));
    play_in(dir, false, &[("/", PAGE), ("/engine", ENGINE)], |s| {
        let (w, v) = s.open("/");
        text(s, v, "out", "opened index.html");
        press(s, w, v, "boom");
        // The page is loaded again and its own script runs.
        text(s, v, "out", "engine");
        assert!(!asked("discarded").is_empty());
        press(s, w, v, "boom");
        // And it stays on the engine, also after another page.
        s.query(v, "location.href = '/engine'").expect("left");
        text(s, v, "out", "none");
        s.query(v, "history.back()").expect("back");
        text(s, v, "out", "engine");
    });
}

#[test]
fn a_fault_while_a_page_starts_loads_it_once_more() {
    let dir = app("start", Some(entry));
    let pages = [("/broken", PAGE), ("/engine", ENGINE)];
    play_in(dir, false, &pages, |s| {
        let (_, v) = s.open("/broken");
        text(s, v, "out", "engine");
        s.query(v, "location.reload()").expect("again");
        text(s, v, "out", "engine");
        // The blocking scripts and then the rest, one time.
        assert_eq!(asked("broken.html"), ["first 1", "open"]);
    });
}

#[test]
fn only_the_blocking_scripts_run_before_the_first_picture() {
    let dir = app("order", Some(entry));
    let page = r#"<p id=out></p><p id=heard></p><script>1</script>
<script type=module>2</script>"#;
    play_in(dir, false, &[("/order", page)], |s| {
        let (_, v) = s.open("/order");
        text(s, v, "out", "opened order.html");
        // The test's own helper is a blocking script before the page's.
        assert_eq!(asked("order.html"), ["first 2", "open"]);
    });
}

#[test]
fn compiled_scripts_hear_once_that_the_page_stands_still() {
    let dir = app("pause", Some(entry));
    play_in(dir, false, &[("/pause", PAGE)], |s| {
        let (w, v) = s.open("/pause");
        text(s, v, "out", "opened pause.html");
        let times = || asked("pause").len();
        let pass = |ms: u128| {
            let start = std::time::Instant::now();
            s.until("some time", || start.elapsed().as_millis() > ms);
        };
        s.until("the first pause", || times() > 0);
        pass(500);
        let before = times();
        let at = s.middle(v, "#count");
        pass(500);
        assert_eq!(times(), before, "nothing ran and nothing was shown");
        s.click(w, at, Button::Main);
        s.until("the pause after the click", || times() > before);
        pass(500);
        assert_eq!(times(), before + 1);
        text(s, v, "out", "1");
    });
}

/// A timer without a delay that an animation callback sets is due right after
/// the frame, and the next callback comes with the next picture.
#[test]
fn a_timer_of_an_animation_callback_does_not_wait() {
    let pages = r#""frames.html":"compiled""#;
    let dir = app_of("frames", Some(entry), pages);
    let page = "<button id=animate>go</button><p id=out></p>";
    play_in(dir, false, &[("/frames", page)], |s| {
        let (w, v) = s.open("/frames");
        text(s, v, "out", "opened frames.html");
        press(s, w, v, "animate");
        let waits = || asked("frames.html").iter().filter(|t| *t == "due").count();
        let start = std::time::Instant::now();
        while waits() < 15 {
            assert!(start.elapsed().as_secs() < 10, "{:?}", asked("frames.html"));
            s.turn();
            heard_in("frames.html", "turn".into());
        }
        let heard = asked("frames.html").join(" ");
        assert_eq!(heard.matches("frame turn due").count(), 15, "{heard}");
    });
}

/// A library that says in a file that it was entered, and on which thread, and
/// takes no version.
fn marking_library(dir: &std::path::Path) -> (PathBuf, PathBuf) {
    let (source, library, mark) = (
        dir.join("lib.rs"),
        dir.join("marking.bin"),
        dir.join("entered"),
    );
    let code = format!(
        "fn mark(what: &str) {{\nuse std::io::Write;\n\
         let file = std::fs::OpenOptions::new().append(true).create(true).open({mark:?});\n\
         let line = format!(\"{{what}} {{:?}}\\n\", std::thread::current().id());\n\
         file.unwrap().write_all(line.as_bytes()).unwrap();\n}}\n\
         #[unsafe(no_mangle)]\npub extern \"C\" fn krate_logic_ahead(_: u32) {{ mark(\"ahead\") }}\n\
         #[unsafe(no_mangle)]\npub extern \"C\" fn krate_logic_entry(_: u32, _: *const u8) -> *const u8 {{\n\
         mark(\"entry\");\nstd::ptr::null()\n}}\n"
    );
    std::fs::write(&source, code).expect("written");
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let built = std::process::Command::new(rustc)
        .args([
            "--edition=2024",
            "--crate-type=cdylib",
            "-Cstrip=debuginfo",
            "-o",
        ])
        .args([&library, &source])
        .status()
        .expect("rustc");
    assert!(built.success());
    (library, mark)
}

#[test]
fn a_cut_off_library_is_not_loaded() {
    let work = app("cut", None);
    let (library, mark) = marking_library(&work);
    let whole = std::fs::read(&library).expect("the library");
    std::fs::create_dir_all(work.join("logic")).expect("a directory");
    let at = work.join("logic").join("libcut.so");
    // Short of its last bytes, and most of it.
    for length in [whole.len() - 1, whole.len() / 2, 100, 0] {
        std::fs::write(&at, &whole[..length]).expect("written");
        let refused = load_logic(&at, None).expect_err("refused");
        assert!(!refused.is_empty());
    }
    // A file that is loaded stays mapped: it is not written again.
    let at = work.join("logic").join("whole.so");
    std::fs::write(&at, &whole).expect("written");
    let other = "0".repeat(64);
    let refused = load_logic(&at, Some(&other)).expect_err("another file");
    assert_eq!(refused, "the file is not the one in the program");
    assert!(!mark.exists());
    load_logic(&at, Some(&krate_native_embed::sha256(&whole))).expect("loaded");
    let at = work.join("logic").join("libcut.so");
    std::fs::write(&at, &whole[..whole.len() / 2]).expect("cut");
    let dir = work.clone();
    play_in(dir, false, &[("/", PAGE)], |s| {
        let (_, v) = s.open("/");
        text(s, v, "out", "engine");
    });
    assert!(!mark.exists());
}

#[test]
fn a_library_prepares_while_the_window_opens() {
    let work = app("ahead", None);
    let (library, mark) = marking_library(&work);
    std::fs::create_dir_all(work.join("logic")).expect("a directory");
    std::fs::copy(&library, work.join("logic").join("libahead.so")).expect("copied");
    play_in(work, false, &[("/", PAGE)], move |s| {
        let (_, v) = s.open("/");
        // It has no logic for this version.
        text(s, v, "out", "engine");
        let said = || std::fs::read_to_string(&mark).unwrap_or_default();
        s.until("the library prepared", || {
            let log = said();
            log.ends_with('\n') && log.lines().count() >= 2
        });
        let said = said();
        let of = |what: &str| -> Vec<&str> {
            said.lines().filter_map(|l| l.strip_prefix(what)).collect()
        };
        let (ahead, entry) = (of("ahead "), of("entry "));
        assert_eq!((ahead.len(), entry.len()), (1, 1), "{said}");
        assert_ne!(ahead, entry, "not on the thread of the window");
    });
}

#[test]
fn a_query_learns_the_times_of_the_page_not_of_the_engine_it_starts() {
    let work = app_of("times", Some(entry), r#""times.html":"compiled""#);
    play_in(work, false, &[("/times", PAGE)], |s| {
        let (_, v) = s.open("/times");
        s.until("the page opened", || {
            asked("times.html").contains(&"open".to_owned())
        });
        let wait = std::time::Instant::now();
        s.until("half a second later", || wait.elapsed().as_millis() > 500);
        let js = "(() => { const n = performance.getEntriesByType('navigation')[0]; \
                  return n.loadEventEnd > 0 && performance.now() - n.loadEventEnd > 450; })()";
        assert_eq!(s.query(v, js).as_deref(), Ok("true"));
        let js = "Date.now() - performance.timeOrigin - performance.now()";
        let off: f64 = s.query(v, js).expect("a number").parse().expect("a number");
        assert!(off.abs() < 50.0, "{off}");
    });
}

#[test]
fn a_click_before_the_first_picture_finds_the_scripts() {
    let work = app_of("early", Some(entry), r#""early.html":"compiled""#);
    let page = r#"<style>body{margin:0} button{width:300px;height:200px}</style>
<button id=soon>x</button><p id=out></p><p id=heard></p><script type=module>1</script>"#;
    play_in(work, false, &[("/early", page)], |s| {
        s.kit.still.set(true);
        let options = krate_native_platform::WindowOptions {
            width: 400,
            height: 300,
            path: "/early".into(),
            ..Default::default()
        };
        let (w, _) = s.desktop(move |d| d.open_window(options)).expect("open");
        // The first press that finds the document comes long before a picture.
        s.until("a click", || {
            s.click(w, (50.0, 50.0), Button::Main);
            asked("early.html").contains(&"click".to_owned())
        });
        // The test's own helper blocks, so the logic is asked for that first.
        assert_eq!(asked("early.html")[..3], ["first 1", "open", "click"]);
    });
}
