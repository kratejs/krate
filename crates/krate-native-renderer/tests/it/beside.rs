//! A compiled page with a script of another origin, which the engine runs
//! beside the logic on the same document.

#![allow(unsafe_code)]

use std::cell::RefCell;

use krate_logic_abi::{Entry, Host, Logic, Node, RemoteHost, Table, VERSION, outcome, serve_logic};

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

    fn event(&self, kind: &str, target: Node, _: bool, _: &[f64], _: &str) -> u32 {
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
        self.say(&format!(
            "moved {} {state};",
            url.rsplit('/').next().unwrap_or_default()
        ));
    }
    fn unload(&self) {}
    fn discard(&self) {}
    fn collect(&self) {}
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
