//! The script engine as a viewer embeds it: one object next to the
//! viewer's document that is told when a document was loaded, ticked when
//! the viewer is idle, and asked for a frame before each paint.

use crate::{ConsoleEntry, DirHost, Evaluation, Host, Navigation, Options, Script, Session};
use krate_doc::control::Reply;
use krate_doc::{Doc, json_str};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

/// What a viewer does after a tick.
#[derive(Debug, Default)]
pub struct Tick {
    /// The page asked for another document: load it, then call `loaded`.
    pub navigation: Option<Navigation>,
    /// Tick again after this long (a timer is due then); `None` when
    /// nothing is scheduled.
    pub again: Option<Duration>,
    /// The page wants a frame: it has animation callbacks or a new observer
    /// of the layout.
    pub frame: bool,
}

pub struct Embed {
    script: Option<Script>,
    session: Rc<Session>,
    options: Options,
    host: Option<Rc<dyn Host>>,
    enabled: bool,
    carried: Vec<ConsoleEntry>,
}

impl Embed {
    /// `storage` is the directory `localStorage` is kept in.
    pub fn new(enabled: bool, storage: Option<PathBuf>) -> Self {
        Self::with_session(enabled, Session::new(storage))
    }

    pub fn with_session(enabled: bool, session: Session) -> Self {
        Self {
            script: None,
            session: Rc::new(session),
            options: Options::default(),
            host: None,
            enabled,
            carried: Vec::new(),
        }
    }

    /// Answers the pages' requests instead of the site directory.
    pub fn set_host(&mut self, host: Rc<dyn Host>) {
        self.host = Some(host);
    }

    /// Leaves the deferred scripts of a document to [`Self::tick`], see
    /// [`Options::late_scripts`].
    pub fn set_late_scripts(&mut self, late: bool) {
        self.options.late_scripts = late;
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// What survives the window's documents, storage among it.
    pub fn session(&self) -> Rc<Session> {
        self.session.clone()
    }

    pub fn running(&self) -> bool {
        self.script.is_some()
    }

    /// The document the viewer shows is about to be replaced.
    pub fn unloading(&mut self, doc: &mut Doc) {
        if let Some(mut script) = self.script.take() {
            script.unload(doc);
            self.carried.extend(script.take_console());
            script.detach(doc);
        }
    }

    /// A document was loaded into `doc`: starts its scripts. `navigation`
    /// is what asked for it, when a page did.
    pub fn loaded(&mut self, doc: &mut Doc, navigation: Option<&Navigation>) {
        self.script = None;
        self.options.join = None;
        if !self.enabled {
            return;
        }
        if let Some(nav) = navigation {
            // The document's URL keeps the query and the fragment.
            doc.inner_mut().set_base_url(&nav.url);
        }
        let host = self
            .host
            .clone()
            .unwrap_or_else(|| Rc::new(DirHost::new(doc.net())) as Rc<dyn Host>);
        match Script::attach(
            doc,
            host,
            self.session.clone(),
            self.options.clone(),
            navigation.is_some_and(|n| n.replace),
            navigation.and_then(|n| n.history_index),
        ) {
            Ok(mut script) => {
                script.run(doc);
                self.script = Some(script);
            }
            Err(error) => eprintln!("krate-script: the engine did not start: {error}"),
        }
    }

    /// The document that the next [`Self::loaded_only`] runs beside compiled
    /// code of, see [`Options::join`].
    pub fn set_join(&mut self, doc: Option<u64>) {
        self.options.join = doc;
    }

    /// See [`Script::traversed`].
    pub fn traversed(&mut self, url: String, state: String) {
        if let Some(script) = self.script.as_mut() {
            script.traversed(url, state);
        }
    }

    /// See [`Script::moved`].
    pub fn moved(&mut self, url: String, state: String) {
        if let Some(script) = self.script.as_mut() {
            script.moved(url, state);
        }
    }

    pub fn take_traversal(&mut self) -> Option<(String, String)> {
        self.script.as_mut()?.take_traversal()
    }

    /// Starts an engine that runs only the named scripts of the document:
    /// the scripts of a page whose logic is compiled that are independent of
    /// its components (`krate_abi::logic::Route::scripts`). A name is the
    /// path of a script's src, or `inline:` and the hash of its text (see
    /// `scriptName` in `js/60-boot.js`). Returns whether an engine runs.
    pub fn loaded_only(
        &mut self,
        doc: &mut Doc,
        navigation: Option<&Navigation>,
        scripts: &[String],
    ) -> bool {
        self.script = None;
        if !self.enabled {
            return false;
        }
        let host = self
            .host
            .clone()
            .unwrap_or_else(|| Rc::new(DirHost::new(doc.net())) as Rc<dyn Host>);
        let mut options = self.options.clone();
        let mut only = String::from("globalThis.__krateOnlyScriptList = [");
        for (i, s) in scripts.iter().enumerate() {
            if i > 0 {
                only.push(',');
            }
            json_str(s, &mut only);
        }
        only.push_str("];\n");
        options.init_script = Some(match options.init_script.take() {
            Some(init) => format!("{only}{init}"),
            None => only,
        });
        match Script::attach(
            doc,
            host,
            self.session.clone(),
            options,
            navigation.is_some_and(|n| n.replace),
            navigation.and_then(|n| n.history_index),
        ) {
            Ok(mut script) => {
                script.run(doc);
                self.script = Some(script);
                true
            }
            Err(error) => {
                eprintln!("krate-script: the engine did not start: {error}");
                false
            }
        }
    }

    /// Starts an engine on a document whose own scripts must not run: a
    /// page whose logic is compiled. The engine serves what a test or a
    /// tool evaluates in the page. It runs the shared runtime chunk and no
    /// other script of the document, so that a navigation the evaluated
    /// script starts is the client navigation of the web build. Returns
    /// whether an engine runs.
    pub fn attach_idle(&mut self, doc: &mut Doc) -> bool {
        if self.script.is_some() {
            return true;
        }
        if !self.enabled {
            return false;
        }
        let host = self
            .host
            .clone()
            .unwrap_or_else(|| Rc::new(DirHost::new(doc.net())) as Rc<dyn Host>);
        let mut options = self.options.clone();
        let only = "globalThis.__krateOnlyScripts = '/chunks/(?:runtime|router)\\.[^/]+\\.js$';\n";
        options.init_script = Some(match options.init_script.take() {
            Some(init) => format!("{only}{init}"),
            None => only.to_string(),
        });
        match Script::attach(doc, host, self.session.clone(), options, false, None) {
            Ok(mut script) => {
                script.run(doc);
                self.script = Some(script);
                true
            }
            Err(error) => {
                eprintln!("krate-script: the engine did not start: {error}");
                false
            }
        }
    }

    /// Runs the tasks that are ready.
    pub fn tick(&mut self, doc: &mut Doc) -> Tick {
        let Some(script) = self.script.as_mut() else {
            return Tick::default();
        };
        let pending = script.pump(doc);
        let navigation = script.take_navigation();
        let frame = script.frame_wanted() || pending.frame_callbacks > 0;
        let again = if pending.tasks > 0 {
            Some(Duration::ZERO)
        } else if pending.next_timer_ms >= 0.0 {
            Some(Duration::from_secs_f64(pending.next_timer_ms / 1000.0))
        } else if (pending.requests > 0 || pending.loading > 0)
            && !self.host.as_ref().is_some_and(|h| h.announces_answers())
        {
            // An answer may be on its way from another thread.
            Some(Duration::from_millis(4))
        } else {
            None
        };
        Tick {
            navigation,
            again,
            frame,
        }
    }

    /// Tells the listeners what CSS animations and transitions did.
    pub fn css_events(&mut self, doc: &mut Doc, events: &[krate_doc::AnimationEventRecord]) {
        if let Some(script) = self.script.as_mut() {
            script.css_events(doc, events);
        }
    }

    /// The viewer has armed idle collection after sustained drawing.
    pub fn drawing(&mut self) {
        if let Some(script) = &mut self.script {
            script.drawing();
        }
    }

    /// Runs the garbage collector of the engine once.
    pub fn collect_garbage(&mut self, doc: &mut Doc) {
        if let Some(script) = self.script.as_mut() {
            script.collect_idle(doc);
        }
    }

    /// Before a paint: animation callbacks and layout observers. Returns
    /// whether a callback ran.
    pub fn frame(&mut self, doc: &mut Doc) -> bool {
        match self.script.as_mut() {
            Some(script) => script.frame(doc),
            None => false,
        }
    }

    /// The viewport (`resized`) or the colour scheme changed.
    pub fn environment_changed(&mut self, doc: &mut Doc, resized: bool) {
        if let Some(script) = self.script.as_mut() {
            script.environment_changed(doc, resized);
        }
    }

    pub fn take_console(&mut self) -> Vec<ConsoleEntry> {
        let mut out = std::mem::take(&mut self.carried);
        if let Some(script) = self.script.as_mut() {
            out.extend(script.take_console());
        }
        out
    }

    /// Evaluates a script in the page; the value as JSON. A promise is
    /// awaited for as long as the page has work of its own to do.
    pub fn eval(&mut self, doc: &mut Doc, source: &str) -> Result<String, String> {
        let Some(script) = self.script.as_mut() else {
            return Err("scripts are off".to_string());
        };
        let started = std::time::Instant::now();
        script.eval(doc, source, |script, doc| {
            let p = script.pump(doc);
            if p.frame_callbacks > 0 {
                script.frame(doc);
            }
            if p.tasks == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
            started.elapsed() < Duration::from_secs(10)
        })
    }

    /// Starts to evaluate a script whose value [`Self::value`] has later.
    pub fn start(&mut self, doc: &mut Doc, source: &str) -> Result<Evaluation, String> {
        let script = self.script.as_mut().ok_or("scripts are off")?;
        script.eval_start(doc, source)
    }

    pub fn value(&mut self, doc: &mut Doc, of: &Evaluation) -> Option<Result<String, String>> {
        match self.script.as_mut() {
            Some(script) => script.eval_value(doc, of),
            None => Some(Err("the page is gone".to_string())),
        }
    }

    /// Evaluates a script without waiting for a promise it returns.
    pub fn eval_detached(&mut self, doc: &mut Doc, source: &str) -> Result<(), String> {
        let Some(script) = self.script.as_mut() else {
            return Err("scripts are off".to_string());
        };
        match script.eval(doc, source, |_, _| false) {
            Ok(_) => Ok(()),
            Err(error) if error == "the promise did not settle" => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// The script commands of the control line protocol: `eval JS` and
    /// `console`. `None` for any other line.
    pub fn control(&mut self, doc: &mut Doc, line: &str) -> Option<Reply> {
        let trimmed = line.trim_start();
        let (command, rest) = trimmed
            .split_once(char::is_whitespace)
            .unwrap_or((trimmed, ""));
        match command.trim_end() {
            "eval" => Some(match self.eval(doc, rest.trim()) {
                Ok(json) => Reply::Ok(json),
                Err(e) => Reply::Err(e.replace('\n', " ")),
            }),
            "console" => Some(Reply::Ok(console_json(&self.take_console()))),
            _ => None,
        }
    }
}

/// Console entries as a JSON array, as the `console` command replies.
pub fn console_json(entries: &[ConsoleEntry]) -> String {
    let mut out = String::from("[");
    for (i, e) in entries.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!("{{\"level\":{},\"message\":", e.level as i32));
        json_str(&e.message, &mut out);
        out.push_str(",\"file\":");
        json_str(&e.file, &mut out);
        out.push_str(&format!(",\"line\":{},\"stack\":", e.line));
        json_str(&e.stack, &mut out);
        out.push('}');
    }
    out.push(']');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rquickjs::qjs;

    fn threshold(embed: &mut Embed, doc: &mut Doc) -> usize {
        let script = embed.script.as_mut().unwrap();
        script
            .with(doc, |ctx| {
                // SAFETY: the runtime belongs to this live context on its own thread.
                #[allow(unsafe_code)]
                unsafe {
                    qjs::JS_GetGCThreshold(qjs::JS_GetRuntime(ctx.as_raw().as_ptr())) as usize
                }
            })
            .unwrap()
    }

    #[test]
    fn drawing_borrows_one_bounded_allowance_until_idle() {
        let mut embed = Embed::new(true, None);
        let options = krate_doc::Options::new("", "index.html");
        let mut doc = Doc::load("<!doctype html><body>Hello", &options);
        embed.loaded(&mut doc, None);
        embed.drawing();
        assert_eq!(threshold(&mut embed, &mut doc), crate::LOADING_COLLECTION);
        embed.collect_garbage(&mut doc);
        let small = threshold(&mut embed, &mut doc);
        embed.drawing();
        assert_eq!(threshold(&mut embed, &mut doc), small);

        let set = |embed: &mut Embed, bytes| {
            let script = embed.script.as_mut().unwrap();
            script.runtime.as_ref().unwrap().set_gc_threshold(bytes);
        };
        for (idle, extra) in [(96 << 20, 24 << 20), (384 << 20, 64 << 20)] {
            set(&mut embed, idle);
            embed.drawing();
            embed.drawing();
            assert_eq!(threshold(&mut embed, &mut doc), idle + extra);
            embed.collect_garbage(&mut doc);
            assert_eq!(threshold(&mut embed, &mut doc), idle);
            embed.drawing();
            set(&mut embed, small);
            embed.drawing();
            embed.collect_garbage(&mut doc);
            assert_eq!(threshold(&mut embed, &mut doc), small);
        }
        embed.unloading(&mut doc);
    }

    #[test]
    fn idle_releases_cyclic_buffers_and_keeps_live_data() {
        let mut embed = Embed::new(true, None);
        let options = krate_doc::Options::new("", "index.html");
        let mut doc = Doc::load("<!doctype html><body>Hello", &options);
        embed.loaded(&mut doc, None);
        embed.collect_garbage(&mut doc);
        for _ in 0..3 {
            let script = embed.script.as_ref().unwrap();
            let rt = script.runtime.as_ref().unwrap();
            rt.set_gc_threshold(96 << 20);
            embed.drawing();
            let burst = r#"(() => {
                globalThis.kept = new Uint8Array(1024 * 1024);
                kept[0] = 42;
                globalThis.refs = [];
                for (let i = 0; i < 8; ++i) {
                    const cycle = { data: new Uint8Array(1024 * 1024 + i) };
                    cycle.self = cycle;
                    cycle.data[0] = i;
                    refs.push(new WeakRef(cycle.data));
                }
                return refs.every((ref, i) => ref.deref()[0] === i);
            })()"#;
            assert_eq!(embed.eval(&mut doc, burst).unwrap(), "true");
            embed.collect_garbage(&mut doc);
            let check = "kept[0] === 42 && refs.every(ref => ref.deref() === undefined)";
            assert_eq!(embed.eval(&mut doc, check).unwrap(), "true");
            assert_eq!(threshold(&mut embed, &mut doc), 96 << 20);
        }
        embed.unloading(&mut doc);
    }

    #[test]
    fn first_idle_resets_the_loading_threshold_once_per_document() {
        let mut embed = Embed::new(true, None);
        for _ in 0..2 {
            let options = krate_doc::Options::new("", "index.html");
            let mut doc = Doc::load("<!doctype html><body>Hello", &options);
            embed.loaded(&mut doc, None);
            assert_eq!(threshold(&mut embed, &mut doc), crate::LOADING_COLLECTION);
            embed.collect_garbage(&mut doc);
            let idle = threshold(&mut embed, &mut doc);
            assert!(
                (crate::FIRST_COLLECTION..crate::LOADING_COLLECTION).contains(&idle),
                "{idle}"
            );

            // A later collection must respect the engine's new threshold.
            let runtime = embed.script.as_ref().unwrap().runtime.as_ref().unwrap();
            runtime.set_gc_threshold(idle + 1024);
            embed.collect_garbage(&mut doc);
            assert_eq!(threshold(&mut embed, &mut doc), idle + 1024);
            embed.unloading(&mut doc);
        }
    }
}
