//! The runner of the editing comparison for compiled pages (see
//! `krate-script/tools/scriptdiff/editing/run.mjs`): one page in the renderer
//! with its compiled scripts, on a window system on paper, driven by the
//! lines `krate-headless` reads. With `--app <dir>` the logic is what `dir` has
//! (`logic.json` and the library of a build), and `query JS` and `click SEL`
//! work too.

// A library of logic is entered through C functions.
#![allow(unsafe_code)]

#[allow(dead_code)]
#[path = "../tests/it/paper.rs"]
mod paper;

use std::cell::{Cell, RefCell};
use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

use krate_doc::Button;
use krate_doc::control::parse_key;
use krate_js_rt::V;
use krate_js_rt::editing_scripts::{RECORDER, SCRIPTS};
use krate_js_rt::page::{Page, Scripts, Site};
use krate_js_rt::rt::ModInfo;
use krate_js_rt::web_parts;
use krate_logic_abi::{Host, Logic, Node, RemoteHost, Table, VERSION, outcome, serve_logic};
use krate_native_platform::{Desktop, ViewRef, WindowOptions, WindowRef};
use krate_native_renderer::provide_logic;
use krate_native_renderer::window::WindowEvent;

/// A key that no keyboard has: it carries the number of a text to evaluate.
const ASK: &str = "KrateText:";

thread_local! {
    /// The page script of the document that is opened.
    static SCENARIO: RefCell<String> = RefCell::default();
    /// What the last text said.
    static ANSWER: RefCell<Option<Result<String, String>>> = RefCell::default();
}

/// The compiled page, which also evaluates the texts built into it.
struct Harness(Page);

impl Harness {
    /// Takes what `__run` left of a text.
    fn listen(&self) {
        let said = self.0.with(|cx| {
            let window = V::Obj(cx.global());
            let said = cx.get_named(window, "__answer").ok()?;
            if said.nullish() {
                return None;
            }
            cx.set_atom(window, cx.atom("__answer"), V::Undef).ok()?;
            cx.to_string(said).ok()
        });
        let Some(said) = said else { return };
        let answer = match said.strip_prefix("@@") {
            Some(json) => Ok(json.to_owned()),
            None => Err(said),
        };
        ANSWER.with(|slot| *slot.borrow_mut() = Some(answer));
    }
}

impl Logic for Harness {
    fn open(&self, page: &str) -> bool {
        let opened = self.0.open(page);
        self.listen();
        opened
    }
    fn run(&self, url: &str) -> bool {
        self.0.run(url)
    }
    fn event(&self, kind: &str, target: Node, cancelable: bool, data: &[f64], text: &str) -> u32 {
        // A key has its code after it.
        if let Some(n) = text.strip_prefix(ASK).and_then(|t| t.split('\u{1}').next()) {
            if kind == "keydown" {
                self.0.with(|cx| {
                    let window = V::Obj(cx.global());
                    let text = format!("t{n}");
                    let ran = cx.get_named(window, "__texts");
                    if ran.and_then(|t| cx.call_named(t, &text, &[])).is_err() {
                        cx.report();
                    }
                    cx.run_jobs();
                });
                self.listen();
                // No window asks for the tasks a text queued.
                self.pump();
            }
            return outcome::PREVENTED;
        }
        self.0.event(kind, target, cancelable, data, text)
    }
    fn user_event(&self, name: &str, numbers: &[f64], strings: &[u8]) -> bool {
        self.0.user_event(name, numbers, strings)
    }
    fn pump(&self) -> f64 {
        let next = self.0.pump();
        self.listen();
        next
    }
    fn frame(&self) -> bool {
        self.0.frame()
    }
    fn environment_changed(&self, resized: bool) {
        self.0.environment_changed(resized);
    }
    fn scrolled(&self) {
        self.0.scrolled();
    }
    fn answer(&self, id: u32, part: u32, status: u32, text: &str, bytes: &[u8]) {
        self.0.answer(id, part, status, text, bytes);
    }
    fn traversed(&self, url: &str, state: &str) {
        self.0.traversed(url, state);
    }
    fn tell(&self, object: &str, method: &str, arguments: &str) -> bool {
        self.0.tell(object, method, arguments)
    }
    fn unload(&self) {
        self.0.unload();
    }
    fn collect(&self) {
        self.0.collect();
    }
    fn still(&self) {
        self.0.still();
    }
    fn heap(&self) -> Vec<f64> {
        self.0.heap()
    }
    fn open_first(&self, page: &str, count: u32) -> bool {
        let opened = self.0.open_first(page, count);
        self.listen();
        opened
    }
    fn discard(&self) {
        self.0.discard();
    }
}

fn site() -> Option<&'static Site> {
    let name = SCENARIO.with(|s| s.borrow().clone());
    let (_, parts, script) = SCRIPTS.iter().find(|s| s.0 == name)?;
    // As the build does: parts that can wait run at their first use.
    let late = web_parts::LATE;
    let waits = |m: &ModInfo| late.iter().any(|l| std::ptr::eq(l.module, m));
    let mut modules: Vec<&'static ModInfo> = parts
        .iter()
        .filter_map(|p| web_parts::ALL.iter().find(|a| a.0 == *p).map(|a| a.1))
        .filter(|m| !waits(m))
        .collect();
    let first = modules.len();
    modules.push(RECORDER?);
    modules.push(*script);
    let modules: &'static [&'static ModInfo] = Box::leak(modules.into_boxed_slice());
    let page: &'static str = Box::leak(format!("{name}.html").into_boxed_str());
    let pages = Box::leak(Box::new([Scripts {
        page,
        parts: &modules[..first],
        scripts: &modules[first..],
        blocking: 0,
    }]));
    Some(Box::leak(Box::new(Site {
        modules,
        late,
        pages,
        inline: &[],
    })))
}

unsafe extern "C" fn entry(version: u32, host: *const Table) -> *const Table {
    if version != VERSION {
        return std::ptr::null();
    }
    let Some(site) = site() else {
        return std::ptr::null();
    };
    // SAFETY: the renderer made the table and keeps it.
    let host: Box<dyn Host> = Box::new(unsafe { RemoteHost::new(host) });
    serve_logic(Box::new(Harness(Page::new(host, site))))
}

/// Turns the app for this long.
fn turns(stage: &paper::Stage, time: Duration) {
    let until = Instant::now() + time;
    loop {
        stage.turn();
        if Instant::now() >= until {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

struct Driver<'s> {
    stage: &'s paper::Stage,
    window: WindowRef,
    view: ViewRef,
    at: Cell<(f64, f64)>,
}

impl Driver<'_> {
    fn command(&self, line: &str) -> Result<String, String> {
        let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
        match command {
            "eval" => {
                let n = rest.strip_prefix("krate:").ok_or("only compiled texts")?;
                ANSWER.with(|a| a.borrow_mut().take());
                self.stage.key(self.window, &format!("{ASK}{n}"), 0);
                let started = Instant::now();
                loop {
                    if let Some(answer) = ANSWER.with(|a| a.borrow_mut().take()) {
                        return answer;
                    }
                    if started.elapsed() > Duration::from_secs(10) {
                        return Err("no answer".into());
                    }
                    self.stage.turn();
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            "mouse" => {
                let args: Vec<&str> = rest.split_whitespace().collect();
                let [kind, x, y, button, mods] = args[..] else {
                    return Err("mouse KIND X Y BUTTON MODS".into());
                };
                let number = |v: &str| v.parse::<f64>().map_err(|e| e.to_string());
                let to = (number(x)?, number(y)?);
                let mods = number(mods)? as u32;
                let button = match button {
                    "0" => Button::Main,
                    "1" => Button::Auxiliary,
                    _ => Button::Secondary,
                };
                if kind == "move" || self.at.replace(to) != to {
                    self.at.set(to);
                    let (x, y) = to;
                    self.stage
                        .send(self.window, WindowEvent::Move { x, y, mods });
                }
                match kind {
                    "down" => self
                        .stage
                        .send(self.window, WindowEvent::Down { button, mods }),
                    "up" => self
                        .stage
                        .send(self.window, WindowEvent::Up { button, mods }),
                    _ => {}
                }
                Ok(String::new())
            }
            "keydown" | "keyup" => {
                let (mods, key) = parse_key(rest);
                let event = if command == "keydown" {
                    WindowEvent::KeyDown {
                        key,
                        mods,
                        repeat: false,
                    }
                } else {
                    WindowEvent::KeyUp { key, mods }
                };
                self.stage.send(self.window, event);
                self.stage.turn();
                Ok(String::new())
            }
            // A frame and the tasks after it.
            "idle" => {
                turns(self.stage, Duration::from_millis(40));
                Ok(String::new())
            }
            "query" => self.stage.query(self.view, rest),
            "click" => {
                let at = self.stage.middle(self.view, rest);
                self.stage.click(self.window, at, Button::Main);
                turns(self.stage, Duration::from_millis(150));
                Ok(String::new())
            }
            "key" => {
                let (mods, key) = parse_key(rest);
                self.stage.key(self.window, &key, mods);
                turns(self.stage, Duration::from_millis(150));
                Ok(String::new())
            }
            _ => Err("unknown command".into()),
        }
    }
}

/// The text files under `dir`, by their paths in the site.
fn collect(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<(&'static str, String)>) {
    for entry in std::fs::read_dir(dir).expect("a directory").flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(root, &path, out);
        } else if path.extension().is_some_and(|e| e == "js" || e == "css")
            && let (Ok(text), Ok(name)) = (std::fs::read_to_string(&path), path.strip_prefix(root))
        {
            let name = format!("/{}", name.display());
            out.push((Box::leak(name.into_boxed_str()), text));
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let value = |name: &str| {
        let at = args.iter().position(|a| a == name)?;
        args.get(at + 1).cloned()
    };
    let (Some(root), Some(file)) = (value("--root"), value("--page")) else {
        eprintln!("usage: editing --root <dir> --page <name.html> [--viewport WxH]");
        std::process::exit(2);
    };
    let size = value("--viewport")
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((800, 600));
    let name = file.trim_end_matches(".html").to_owned();
    let root = std::path::PathBuf::from(root);
    let html = std::fs::read_to_string(root.join(&file)).expect("the page");
    let app = if let Some(app) = value("--app") {
        std::path::PathBuf::from(app)
    } else {
        let app = root.join(format!("{name}.app"));
        std::fs::create_dir_all(&app).expect("a directory");
        let manifest =
            format!(r#"{{"version":1,"library":"editing","pages":{{"{file}":"compiled"}}}}"#);
        std::fs::write(app.join("logic.json"), manifest).expect("written");
        SCENARIO.with(|s| *s.borrow_mut() = name);
        provide_logic("editing", entry);
        app
    };

    let path: &'static str = Box::leak(format!("/{file}").into_boxed_str());
    // The files a built page asks for, by their paths in the site.
    let mut others = Vec::new();
    if value("--app").is_some() {
        collect(&root, &root, &mut others);
    }
    let mut pages = vec![(path, &*html)];
    pages.extend(others.iter().map(|(p, t): &(&'static str, String)| (*p, &**t)));
    // Chromium grants clipboard access to the editing scenarios. Only these
    // scenarios get the same access to the in-memory clipboard, never --app.
    let editing = value("--app").is_none();
    paper::play_under("", app, false, editing, &pages, move |stage| {
        let options = WindowOptions {
            width: size.0,
            height: size.1,
            resizable: true,
            path: path.into(),
            ..WindowOptions::default()
        };
        let (window, view) = stage
            .desktop(move |d: &dyn Desktop| d.open_window(options))
            .expect("open");
        stage.hears(&format!("Navigated v{}", view));
        stage.send(window, WindowEvent::Focus(true));
        turns(stage, Duration::from_millis(100));
        let driver = Driver {
            stage,
            window,
            view,
            at: Cell::new((-1.0, -1.0)),
        };
        let mut out = std::io::stdout().lock();
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if line == "quit" {
                break;
            }
            let reply = match driver.command(&line) {
                Ok(s) if s.is_empty() => "ok".to_owned(),
                Ok(s) => format!("ok {s}"),
                Err(e) => format!("err {}", e.replace('\n', " ")),
            };
            if writeln!(out, "{reply}").and_then(|()| out.flush()).is_err() {
                break;
            }
        }
    });
}
