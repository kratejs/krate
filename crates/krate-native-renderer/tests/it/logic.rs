//! Compiled pages in a window, driven by real input. The logic is written by
//! hand here, on the border that the generated library uses.

// A library of logic is entered through C functions.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::path::PathBuf;

use krate_logic_abi::{Entry, Host, Logic, Node, RemoteHost, Table, VERSION, outcome, serve_logic};
use krate_native_renderer::provide_logic;
use krate_doc::Button;

use crate::paper::{Stage, play_in};

/// What the scripts of the test pages would do, by the ids of their elements.
struct Scripted {
    host: RemoteHost,
    clicks: RefCell<u32>,
    heard: RefCell<String>,
    answer: RefCell<String>,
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
        if kind != "click" {
            return 0;
        }
        match name.as_str() {
            "count" => {
                let mut clicks = self.clicks.borrow_mut();
                *clicks += 1;
                self.say("out", &clicks.to_string());
            }
            "stop" => return outcome::PREVENTED,
            "get" => self.host.fetch(7, "POST", "/echo", "content-type: text/plain", Some(b"back")),
            "go" => self.host.navigate("/engine", false),
            "keep" => self.host.store(0, Some("k"), Some("stored")),
            "push" => {
                self.host.push_state(&format!("{}#x", self.host.url()), "1", false);
                self.say("out", &self.host.state().unwrap_or_default());
            }
            _ => {}
        }
        0
    }

    fn pump(&self) -> f64 {
        -1.0
    }

    fn frame(&self) -> bool {
        false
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
    }))
}

unsafe extern "C" fn other_version(_: u32, _: *const Table) -> *const Table {
    std::ptr::null()
}

/// An app directory whose pages all have compiled logic, except `engine.html`.
fn app(name: &str, linked: Option<Entry>) -> PathBuf {
    let library = format!("lib{name}.so");
    if let Some(entry) = linked {
        provide_logic(&library, entry);
    }
    let dir = std::env::temp_dir().join(format!("krate-compiled-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let manifest = format!(
        r#"{{"version":1,"library":"{library}","pages":{{"index.html":"compiled","engine.html":{{"engine":["x"]}}}}}}"#
    );
    std::fs::write(dir.join("logic.json"), manifest).expect("written");
    dir
}

/// A page whose own script says that an engine ran it.
const PAGE: &str = r#"<button id=count>count</button> <button id=get>get</button>
<button id=go>go</button> <button id=keep>keep</button> <button id=push>push</button>
<input type=checkbox id=box> <input id=text> <p id=out></p><p id=heard></p><p id=kept></p>
<script type=module>el("out").textContent = "engine"</script>"#;
const ENGINE: &str = r#"<p id=out></p><script>el("out").textContent = localStorage.getItem("k") || "none"</script>"#;

fn text(s: &Stage, v: krate_native_platform::ViewRef, id: &str, want: &str) {
    let js = format!("document.getElementById('{id}').textContent");
    let want = format!("{want:?}");
    let got = RefCell::new(String::new());
    let start = std::time::Instant::now();
    s.until(&format!("{id} is {want}"), || {
        got.replace(format!("{:?}", s.query(v, &js)));
        assert!(start.elapsed().as_secs() < 10, "{id} is {}, not {want}", got.borrow());
        s.query(v, &js).as_deref() == Ok(&*want)
    });
}

fn press(s: &Stage, w: krate_native_platform::WindowRef, v: krate_native_platform::ViewRef, id: &str) {
    let at = s.middle(v, &format!("#{id}"));
    s.click(w, at, Button::Main);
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
        s.query(v, "document.getElementById('count').click()").expect("a click");
        text(s, v, "out", "3");
        press(s, w, v, "count");
        text(s, v, "out", "4");

        press(s, w, v, "box");
        text(s, v, "heard", "input:box;change:box;");
        // And an engine's click, as a test makes it.
        s.query(v, "document.getElementById('box').click()").expect("a click");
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

        press(s, w, v, "get");
        text(s, v, "out", "7 200 back");
        assert!(s.ever("POST /echo v1 back"));

        press(s, w, v, "push");
        text(s, v, "out", "1");
        assert_eq!(s.query(v, "location.hash").as_deref(), Ok("\"#x\""));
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
