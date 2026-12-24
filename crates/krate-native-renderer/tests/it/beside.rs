//! A compiled page with a script of another origin, which the engine runs
//! beside the logic on the same document.

#![allow(unsafe_code)]

use std::cell::RefCell;

use krate_logic_abi::{
    Entry, Host, Logic, Node, RemoteHost, Table, VERSION, outcome, script_text, script_url,
    serve_logic,
};

use crate::logic::{app_of, press, text};
use crate::paper::play_in;

/// The logic of the page: it says what it hears, and whether the script of the
/// other origin, which runs after it, had stopped the event.
struct Page {
    host: RemoteHost,
    heard: RefCell<String>,
}

impl Page {
    fn say(&self, what: &str) {
        let mut heard = self.heard.borrow_mut();
        heard.push_str(what);
        if let Some(node) = self.host.element_by_id("logic") {
            self.host.set_text(node, &heard);
        }
    }
}

impl Logic for Page {
    fn open(&self, _: &str) -> bool {
        self.host.store(0, Some("from-logic"), Some("L"));
        self.host.set_cookie("logic=1");
        true
    }

    fn open_first(&self, _: &str, _: u32) -> bool {
        true
    }

    fn event(&self, kind: &str, target: Node, _: bool, _: &[f64], text: &str) -> u32 {
        // What the engine ran for the logic, by its address.
        if kind == "besideran" {
            let (what, _) = script_text(text).expect("an inline script");
            self.say(&format!("ran {} bytes;", what.len()));
        }
        if kind != "click" {
            return 0;
        }
        match self
            .host
            .attribute(target, "id")
            .unwrap_or_default()
            .as_str()
        {
            "ours" => {
                self.say("ours;");
                outcome::PREVENTED
            }
            "theirs" => {
                self.say("theirs;");
                0
            }
            "manual" | "auto" => {
                self.host.flush();
                let url = format!("{}two", self.host.url());
                self.host.push_state(&url, "null", false);
                self.host.scroll_to(0.0, 300.0);
                let id = self.host.attribute(target, "id");
                self.host
                    .scroll_restoration(id.as_deref() == Some("manual"));
                self.host.history_go(-1);
                0
            }
            "inline" => {
                self.host.run_beside(&script_url(INLINE, false));
                0
            }
            "push" => {
                // The runtime gives the whole address.
                let url = format!("{}beside?from=logic", self.host.url());
                self.host.push_state(&url, "{\"a\":1}", false);
                0
            }
            "read" => {
                let storage = self.host.storage(0);
                let theirs = storage.chunks(2).find(|p| p[0] == "from-engine");
                self.say(&format!(
                    "{} {} {};",
                    theirs.map_or("-", |p| &p[1]),
                    self.host.cookies(),
                    self.host.url().rsplit('/').next().unwrap_or_default(),
                ));
                0
            }
            _ => 0,
        }
    }

    fn pump(&self) -> f64 {
        -1.0
    }

    fn frame(&self) -> bool {
        false
    }

    fn environment_changed(&self, _: bool) {}
    fn scrolled(&self) {}
    fn traversed(&self, url: &str, state: &str) {
        if self.host.element_by_id("tall").is_some() {
            return self.say(&format!("at {};", self.host.viewport()[3]));
        }
        self.say(&format!(
            "moved {} {state};",
            url.rsplit('/').next().unwrap_or_default()
        ));
    }
    fn unload(&self) {}
    fn discard(&self) {}
    fn collect(&self) {}
    fn still(&self) {}
}

unsafe extern "C" fn entry(version: u32, host: *const Table) -> *const Table {
    if version != VERSION {
        return std::ptr::null();
    }
    // SAFETY: the renderer made the table and keeps it.
    let host = unsafe { RemoteHost::new(host) };
    serve_logic(Box::new(Page {
        host,
        heard: RefCell::default(),
    }))
}

/// What a script of another origin does, served by the app's own test server
/// under a name that is in the page's list only.
const FOREIGN: &str = r##"
const say = (what) => document.getElementById("engine").textContent += what;
localStorage.setItem("from-engine", "E");
document.cookie = "engine=2";
for (const id of ["ours", "theirs"]) {
    document.getElementById(id).addEventListener("click", (event) => {
        say(id + (event.defaultPrevented ? " stopped;" : " free;"));
    });
}
document.getElementById("forth").addEventListener("click", () => {
    say(location.search + " " + JSON.stringify(history.state) + ";");
    history.pushState(2, "", "/beside?from=engine");
});
document.getElementById("back").addEventListener("click", () => history.back());
addEventListener("popstate", (event) => say("popped " + JSON.stringify(event.state) + ";"));
// The engine's preventDefault counts for what the document does itself.
document.getElementById("held").addEventListener("click", (event) => event.preventDefault());
say("there;");
"##;

const PAGE: &str = r##"<button id=ours>ours</button> <button id=theirs>theirs</button>
<button id=push>push</button> <button id=forth>forth</button> <button id=back>back</button>
<button id=read>read</button> <input type=checkbox id=held> <p id=logic></p><p id=engine></p>
<script src="/foreign.js"></script><script type=module src="/own.js"></script>"##;

/// A script the build has not seen, as a page makes one from fetched HTML.
const INLINE: &str = "globalThis.times = (globalThis.times || 0) + 1;
document.getElementById('engine').textContent += `inline ${times} \u{e9};`;";

#[test]
fn an_inline_script_the_build_has_not_seen_runs_on_the_engine() {
    let dir = app_of("inline", Some(entry as Entry), r#""index.html":"compiled""#);
    let page = "<button id=inline>inline</button> <p id=logic></p><p id=engine></p>\
        <script>document.getElementById('engine').textContent = 'ran twice'</script>";
    play_in(dir, false, &[("/", page)], |s| {
        let (w, v) = s.open("/");
        // The engine starts for it, and leaves the scripts of the page alone.
        press(s, w, v, "inline");
        text(s, v, "engine", "inline 1 \u{e9};");
        press(s, w, v, "inline");
        text(s, v, "engine", "inline 1 \u{e9};inline 2 \u{e9};");
        let ran = format!("ran {0} bytes;ran {0} bytes;", INLINE.len());
        text(s, v, "logic", &ran);
    });
}

/// A router keeps the place of the entry it leaves, so the page may not have
/// moved when it hears of the way back.
#[test]
fn a_page_that_scrolls_itself_is_not_scrolled_on_the_way_back() {
    let page = "<div id=top style='position: fixed; top: 0'><button id=manual>m</button> <button id=auto>a</button></div>\
        <p id=logic></p><div id=tall style='height: 4000px'></div>";
    for (id, at) in [("manual", "at 300;"), ("auto", "at 0;")] {
        let dir = app_of("back", Some(entry as Entry), r#""index.html":"compiled""#);
        play_in(dir, false, &[("/", page)], |s| {
            let (w, v) = s.open("/");
            press(s, w, v, id);
            text(s, v, "logic", at);
        });
    }
}

#[test]
fn a_script_of_another_origin_runs_beside_compiled_code() {
    let dir = app_of(
        "beside",
        Some(entry as Entry),
        r#""index.html":{"beside":["/foreign.js"]}"#,
    );
    let own = r#"document.getElementById("engine").textContent = "the page's own script ran";"#;
    let pages = [("/", PAGE), ("/foreign.js", FOREIGN), ("/own.js", own)];
    play_in(dir, false, &pages, |s| {
        let (w, v) = s.open("/");
        text(s, v, "engine", "there;");
        press(s, w, v, "ours");
        press(s, w, v, "theirs");
        // The logic heard each first, and the engine was told what it did.
        text(s, v, "engine", "there;ours stopped;theirs free;");
        text(s, v, "logic", "ours;theirs;");

        press(s, w, v, "held");
        press(s, w, v, "read");
        text(s, v, "logic", "ours;theirs;E engine=2; logic=1 ;");
        let held = "document.getElementById('held').checked";
        assert_eq!(s.query(v, held).as_deref(), Ok("false"));

        press(s, w, v, "push");
        press(s, w, v, "forth");
        text(
            s,
            v,
            "engine",
            "there;ours stopped;theirs free;?from=logic {\"a\":1};",
        );
        // The engine goes back: both hear it, and the logic has its address.
        press(s, w, v, "back");
        text(
            s,
            v,
            "engine",
            "there;ours stopped;theirs free;?from=logic {\"a\":1};popped {\"a\":1};",
        );
        press(s, w, v, "read");
        text(
            s,
            v,
            "logic",
            "ours;theirs;E engine=2; logic=1 ;moved beside?from=logic {\"a\":1};E engine=2; logic=1 beside?from=logic;",
        );
    });
}
