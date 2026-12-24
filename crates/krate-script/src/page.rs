//! A document with its script engine, and what happens between documents:
//! a navigation tears the engine down with its page and starts another for
//! the next one. The session (history, storage) carries over.

use crate::{ConsoleEntry, DirHost, Host, Level, Navigation, Options, Pending, Script, Session};
use krate_doc::control::{self, Reply};
use krate_doc::editing::transfer::Format;
use krate_doc::{json_str, Doc};
use std::rc::Rc;

/// Makes the host of a document: a viewer serves the site directory.
pub type HostFactory = Box<dyn Fn(&Doc) -> Rc<dyn Host>>;

pub struct Page {
    pub doc: Doc,
    /// `None` when scripts are off or the engine could not start.
    pub script: Option<Script>,
    pub session: Rc<Session>,
    doc_options: krate_doc::Options,
    script_options: Options,
    hosts: HostFactory,
    scripts: bool,
    /// Documents loaded so far.
    pub loads: u32,
    /// Console output of documents that are gone.
    carried: Vec<ConsoleEntry>,
    /// Milliseconds of frame time on the virtual clock.
    frame_at: f64,
    /// The page clock when the document started, for its animations.
    clock_start: f64,
    /// Time spent in the engine for the current document: platform layer,
    /// then the document's scripts up to the first idle point.
    pub prelude_ms: f64,
    pub scripts_ms: f64,
}

const EMPTY: &str = "<!doctype html><html><head></head><body></body></html>";
const FRAME_MS: f64 = 16.0;

impl Page {
    /// Loads `doc_options.page` and, with `scripts`, runs its scripts up to
    /// the end of the synchronous ones.
    pub fn open(
        doc_options: krate_doc::Options,
        script_options: Options,
        session: Rc<Session>,
        scripts: bool,
        hosts: Option<HostFactory>,
    ) -> std::io::Result<Page> {
        let doc = Doc::open(&doc_options)?;
        let hosts = hosts.unwrap_or_else(|| {
            Box::new(|doc: &Doc| Rc::new(DirHost::new(doc.net())) as Rc<dyn Host>)
        });
        let mut page = Page {
            doc,
            script: None,
            session,
            doc_options,
            script_options,
            hosts,
            scripts,
            loads: 1,
            carried: Vec::new(),
            frame_at: 0.0,
            clock_start: 0.0,
            prelude_ms: 0.0,
            scripts_ms: 0.0,
        };
        page.start(false, None);
        Ok(page)
    }

    fn start(&mut self, replace: bool, traverse: Option<usize>) {
        self.frame_at = 0.0;
        self.prelude_ms = 0.0;
        self.scripts_ms = 0.0;
        if !self.scripts {
            return;
        }
        let host = (self.hosts)(&self.doc);
        let t = std::time::Instant::now();
        match Script::attach(
            &mut self.doc,
            host,
            self.session.clone(),
            self.script_options.clone(),
            replace,
            traverse,
        ) {
            Ok(mut script) => {
                self.prelude_ms = t.elapsed().as_secs_f64() * 1000.0;
                let t = std::time::Instant::now();
                self.clock_start = script.now();
                self.doc.inner_mut().set_timeline_origin(self.clock_start);
                script.run(&mut self.doc);
                self.scripts_ms = t.elapsed().as_secs_f64() * 1000.0;
                self.script = Some(script);
            }
            Err(e) => {
                self.carried.push(ConsoleEntry {
                    level: Level::Error,
                    message: format!("the script engine did not start: {e}"),
                    stack: String::new(),
                    file: String::new(),
                    line: 0,
                });
            }
        }
    }

    /// Replaces the document when the page asked for another. Returns
    /// whether it did.
    pub fn follow_navigation(&mut self) -> bool {
        let Some(nav) = self.script.as_mut().and_then(Script::take_navigation) else {
            return false;
        };
        self.load(nav);
        true
    }

    /// Loads the document of a navigation in place of the current one.
    pub fn load(&mut self, nav: Navigation) {
        if !nav.url.starts_with(krate_doc::ORIGIN) {
            return;
        }
        // The old page: `pagehide`, then the engine goes with everything
        // the page allocated in it.
        if let Some(mut script) = self.script.take() {
            script.unload(&mut self.doc);
            self.carried.extend(script.take_console());
            script.detach(&mut self.doc);
            drop(script);
        }
        let root = self.doc_options.root.clone();
        let page = krate_doc::resolve_page(&root, &nav.url);
        let mut options = self.doc_options.clone();
        options.viewport = self.doc.viewport();
        options.scale = self.doc.scale();
        options.scheme = self.doc.scheme();
        let doc = match &page {
            Some(page) => {
                options.page = page.clone();
                Doc::open(&options).unwrap_or_else(|_| Doc::load(EMPTY, &options))
            }
            None => {
                // What a static server answers for a missing page.
                options.page = "404.html".to_string();
                self.carried.push(ConsoleEntry {
                    level: Level::Error,
                    message: "Failed to load resource: the server responded with a status of 404 (Not Found)".to_string(),
                    stack: String::new(),
                    file: nav.url.clone(),
                    line: 0,
                });
                Doc::load(EMPTY, &options)
            }
        };
        self.doc = doc;
        // The document's URL keeps the query and the fragment.
        self.doc.inner_mut().set_base_url(&nav.url);
        self.doc_options = options;
        self.loads += 1;
        self.start(nav.replace, nav.history_index);
    }

    /// Navigates as a typed address would.
    pub fn goto(&mut self, url: &str) {
        let url = if url.starts_with('/') {
            format!("{}{url}", krate_doc::ORIGIN)
        } else {
            url.to_string()
        };
        self.load(Navigation {
            url,
            replace: false,
            history_index: None,
        });
    }

    fn now(&self) -> f64 {
        self.script.as_ref().map(Script::now).unwrap_or(0.0)
    }

    /// Moves the document's animation clock to the page's clock.
    fn tick_animations(&mut self) {
        let seconds = (self.now() - self.clock_start) / 1000.0;
        self.doc.set_time(seconds);
    }

    /// What CSS animations and transitions have to tell the scripts.
    fn hear_animations(&mut self) {
        let events = self.doc.take_animation_events();
        if let Some(script) = self.script.as_mut() {
            script.css_events(&mut self.doc, &events);
        }
    }

    /// Runs the tasks that are ready, without letting time pass.
    pub fn pump(&mut self) -> Pending {
        let mut last = Pending {
            next_timer_ms: -1.0,
            ..Pending::default()
        };
        for _ in 0..64 {
            // Without pictures of their own, what a task changed is styled
            // here, which starts and ends animations.
            if self.script.is_some() {
                self.doc.resolve_for_script();
                self.hear_animations();
            }
            let Some(script) = self.script.as_mut() else {
                return last;
            };
            last = script.pump(&mut self.doc);
            if !self.follow_navigation() {
                break;
            }
        }
        last
    }

    /// Does what the document asks of the clipboard.
    fn clipboard(&mut self) {
        let effects = self.doc.take_effects();
        let Some(host) = self.script.as_ref().map(Script::host) else {
            return;
        };
        if let Some(formats) = effects.clipboard_formats {
            host.clipboard_write_formats(formats);
        }
        if effects.clipboard_read {
            let names = host.clipboard_formats().unwrap_or_default();
            let read = |name: String| Some(Format::new(&name, host.clipboard_read_format(&name)?));
            let formats = names.into_iter().filter_map(read).collect();
            self.doc.paste_formats(formats, effects.clipboard_plain);
        }
    }

    /// One frame: animation callbacks and layout observers.
    pub fn frame(&mut self) -> bool {
        self.doc.scroll_on();
        self.hear_animations();
        let ran = match self.script.as_mut() {
            Some(script) => script.frame(&mut self.doc),
            None => false,
        };
        // After layout the pointer may rest on another element.
        self.doc.resolve();
        self.doc.refresh_pointer();
        self.follow_navigation();
        ran
    }

    /// Lets `ms` milliseconds pass on a virtual clock, running every timer
    /// and frame on the way in order. Frames fall on a 16 ms grid. Returns
    /// the number of tasks and frames that ran.
    pub fn advance(&mut self, ms: f64) -> u32 {
        let mut ran = 0;
        let end = self.now() + ms;
        // A page that reschedules itself forever must not hang the caller.
        for _ in 0..200_000 {
            let p = self.pump();
            ran += 1;
            if self.script.is_none() {
                break;
            }
            let now = self.now();
            if self.frame_at > now + 2.0 * FRAME_MS {
                // A new document started its own clock.
                self.frame_at = 0.0;
            }
            let wants_frame = self.script.as_ref().is_some_and(Script::frame_wanted)
                || p.frame_callbacks > 0
                || p.observers > 0;
            let next_frame = if wants_frame {
                let next = ((now / FRAME_MS).floor() + 1.0) * FRAME_MS;
                Some(next.max(self.frame_at))
            } else {
                None
            };
            let animation = self.doc.next_animation_event().filter(|_| self.script.is_some());
            let next_timer = (p.next_timer_ms >= 0.0).then_some(now + p.next_timer_ms);
            let next_timer = match (next_timer, animation.map(|left| now + left.max(1.0))) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let next = match (next_frame, next_timer) {
                (Some(f), Some(t)) => Some(f.min(t)),
                (a, b) => a.or(b),
            };
            // An answer a host gives from another thread is not on the
            // clock: wait for it in real time.
            if p.requests > 0 && p.tasks == 0 && next.is_none_or(|n| n > end) {
                std::thread::sleep(std::time::Duration::from_millis(1));
                if ran > 5_000 {
                    break;
                }
                continue;
            }
            let Some(next) = next.filter(|n| *n <= end) else {
                break;
            };
            let step = (next - now).max(0.0);
            if let Some(script) = self.script.as_mut() {
                script.advance(step);
            }
            self.tick_animations();
            if next_frame == Some(next) {
                self.frame_at = next + FRAME_MS;
                self.frame();
            }
        }
        let left = end - self.now();
        if left > 0.0 {
            if let Some(script) = self.script.as_mut() {
                script.advance(left);
            }
        }
        self.tick_animations();
        self.doc.resolve();
        self.doc.refresh_pointer();
        if self.script.is_some() {
            self.pump();
        }
        ran
    }

    /// With a real clock: pumps and runs frames until nothing is pending
    /// or `limit` passed. Returns whether the page came to rest.
    pub fn wait_idle(&mut self, limit: std::time::Duration) -> bool {
        let start = std::time::Instant::now();
        let mut quiet = 0;
        loop {
            self.tick_animations();
            let p = self.pump();
            let framed = self.frame();
            let soon = p.next_timer_ms >= 0.0 && p.next_timer_ms < 50.0;
            let busy = p.tasks > 0
                || p.requests > 0
                || p.loading > 0
                || p.frame_callbacks > 0
                || framed
                || soon;
            if !busy {
                quiet += 1;
                if quiet >= 2 {
                    return true;
                }
            } else {
                quiet = 0;
            }
            if start.elapsed() > limit {
                return false;
            }
            if p.tasks == 0 {
                std::thread::sleep(std::time::Duration::from_millis(if soon { 1 } else { 4 }));
            }
        }
    }

    pub fn take_console(&mut self) -> Vec<ConsoleEntry> {
        let mut out = std::mem::take(&mut self.carried);
        if let Some(script) = self.script.as_mut() {
            out.extend(script.take_console());
        }
        out
    }

    fn eval(&mut self, source: &str) -> Result<String, String> {
        let Some(mut script) = self.script.take() else {
            return Err("scripts are off".to_string());
        };
        let virtual_clock = self.script_options.virtual_time.is_some();
        let clock_start = self.clock_start;
        let mut turns = 0;
        let result = script.eval(&mut self.doc, source, |script, doc| {
            turns += 1;
            if turns > 20_000 {
                return false;
            }
            let p = script.pump(doc);
            if p.tasks == 0 {
                if p.frame_callbacks > 0 {
                    script.advance(FRAME_MS);
                    if !virtual_clock {
                        doc.set_time((script.now() - clock_start) / 1000.0);
                    }
                    script.frame(doc);
                } else if p.next_timer_ms >= 0.0 && virtual_clock {
                    script.advance(p.next_timer_ms);
                } else if p.requests == 0 && p.loading == 0 && p.next_timer_ms < 0.0 {
                    return false;
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
            true
        });
        self.script = Some(script);
        self.follow_navigation();
        result
    }

    /// The control line protocol of the document, plus the script side:
    ///
    /// ```text
    /// eval JS            evaluates in the page; the value as JSON
    /// console            console output since the last call, as JSON
    /// advance MS         lets virtual time pass, running timers and frames
    /// idle [MS]          real clock: waits until the page rests; rested, ms
    /// goto URL           navigates
    /// location           the document's URL, JSON string
    /// boxes              every element's box, as the layout tool writes them
    /// html               the document element's outer HTML, JSON string
    /// select SEL VALUE   chooses an option as a user does
    /// gc | heap          runs the collector; engine memory
    /// work               counts of what the engine did since the page was loaded
    /// history            entries and position of the session history
    /// ```
    pub fn exec(&mut self, line: &str) -> Reply {
        let trimmed = line.trim_start();
        let (command, rest) = trimmed
            .split_once(char::is_whitespace)
            .unwrap_or((trimmed, ""));
        let rest = rest.trim();
        match command.trim_end() {
            "eval" => match self.eval(rest) {
                Ok(json) => Reply::Ok(json),
                Err(e) => Reply::Err(e.replace('\n', " ")),
            },
            "console" => Reply::Ok(crate::console_json(&self.take_console())),
            "advance" => {
                let ms: f64 = rest.parse().unwrap_or(0.0);
                let ran = self.advance(ms);
                self.doc.resolve();
                Reply::Ok(ran.to_string())
            }
            "idle" => {
                let ms: u64 = rest.parse().unwrap_or(5000);
                let started = std::time::Instant::now();
                let rested = self.wait_idle(std::time::Duration::from_millis(ms));
                self.doc.resolve();
                Reply::Ok(format!(
                    "{rested} {:.1}",
                    started.elapsed().as_secs_f64() * 1000.0
                ))
            }
            "goto" => {
                self.goto(rest);
                Reply::Ok(String::new())
            }
            "location" => {
                let mut out = String::new();
                json_str(self.doc.inner().base_url().as_str(), &mut out);
                Reply::Ok(out)
            }
            "boxes" => {
                self.doc.resolve();
                let boxes = self.doc.boxes();
                let (w, h) = self.doc.page_size();
                let mut out =
                    format!("{{\"document\":{{\"width\":{w},\"height\":{h}}},\"elements\":");
                krate_doc::write_json(&boxes, &mut out);
                out.push('}');
                Reply::Ok(out)
            }
            "html" => {
                let root = self.doc.inner().root_element().id;
                let mut html = String::new();
                crate::parse::outer_html(self.doc.inner(), root, &mut html);
                let mut out = String::new();
                json_str(&html, &mut out);
                Reply::Ok(out)
            }
            "select" => {
                let Some((selector, value)) = control::selector_and_name(rest) else {
                    return Reply::Err("expected a selector and a value".to_string());
                };
                let mut source = String::from("(() => { const s = document.querySelector(");
                json_str(selector, &mut source);
                source.push_str("); if (!s) throw new Error('no element matches'); const v = ");
                json_str(value, &mut source);
                source.push_str("; if (s.value === v) return false; s.value = v; s.dispatchEvent(new Event('input', { bubbles: true })); s.dispatchEvent(new Event('change', { bubbles: true })); return true; })()");
                match self.eval(&source) {
                    Ok(json) => Reply::Ok(json),
                    Err(e) => Reply::Err(e),
                }
            }
            "gc" => {
                if let Some(script) = self.script.as_mut() {
                    script.collect_garbage(&mut self.doc);
                }
                Reply::Ok(String::new())
            }
            "heap" => match self.script.as_mut() {
                Some(script) => {
                    let h = script.heap(&mut self.doc);
                    Reply::Ok(format!(
                        "{{\"malloc_bytes\":{},\"memory_used_bytes\":{},\"objects\":{},\"wrappers\":{},\"detached_roots\":{}}}",
                        h.malloc_bytes, h.memory_used_bytes, h.objects, h.wrappers, h.detached_roots
                    ))
                }
                None => Reply::Err("scripts are off".to_string()),
            },
            "work" => {
                let work = &self.doc.inner().tree().work;
                let counts = work.all().map(|(name, n)| format!("\"{name}\":{n}"));
                Reply::Ok(format!("{{{}}}", counts.join(",")))
            }
            "history" => {
                let index = self.session.history.borrow().index;
                Reply::Ok(format!("{} {}", self.session.history_len(), index))
            }
            _ => {
                let reply = control::exec(&mut self.doc, line);
                self.clipboard();
                // What the input set off runs before the next command.
                if self.script.is_some() {
                    self.pump();
                    self.doc.resolve();
                }
                reply
            }
        }
    }
}
