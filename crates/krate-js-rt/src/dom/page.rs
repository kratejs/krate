use super::*;

impl<'g> Ctx<'g> {
    /// What a realm has before it has a document. Registers `modules`; others
    /// are when they run.
    pub fn prepare(&'g self, modules: &[&'static ModInfo], late: &'static [Late]) {
        web::install(self);
        modules.iter().for_each(|m| self.register(m));
        late::install(self, late);
    }

    /// Opens the document the realm's scripts work on.
    pub fn open(&'g self, over: Box<dyn Host>, modules: &[&'static ModInfo]) {
        self.open_with(over, modules, &[]);
    }

    /// The same with parts of the platform that wait for a use.
    pub fn open_with(
        &'g self,
        over: Box<dyn Host>,
        modules: &[&'static ModInfo],
        late: &'static [Late],
    ) {
        self.prepare(modules, late);
        self.open_prepared(over, modules, late);
    }

    /// The same after [`Self::prepare`]. `modules` are those `import()` finds.
    pub fn open_prepared(
        &'g self,
        over: Box<dyn Host>,
        modules: &[&'static ModInfo],
        late: &'static [Late],
    ) {
        let _ = self.dom.set(Box::new(Dom {
            hidden: Cell::new(page_hidden(&*over)),
            host: over,
            wrappers: RefCell::default(),
            listeners: RefCell::default(),
            ties: RefCell::default(),
            marks: RefCell::default(),
            targets: RefCell::default(),
            detached: RefCell::default(),
            seen: RefCell::default(),
            templates: Cell::default(),
            timers: RefCell::default(),
            frames: RefCell::default(),
            tasks: RefCell::default(),
            next: Cell::new(0),
            event: Cell::default(),
            known: RefCell::new(modules.to_vec()),
            state: Cell::default(),
            held: RefCell::default(),
            fingers: RefCell::default(),
            ready: Cell::new("loading"),
            on: RefCell::default(),
            hooks: Default::default(),
            exact: RefCell::default(),
            late: Cell::new(late),
            site: Cell::default(),
            loads: RefCell::default(),
            loaded: RefCell::default(),
            beside: RefCell::default(),
            platform: RefCell::default(),
            script: Cell::new(V::Null),
            manual: Cell::new(false),
            at: RefCell::default(),
        }));
        let at = host(self).url();
        dom(self).at.replace(at);
        // After a reload the entry has the state it was given.
        if let Some(s) = host(self).state()
            && let Ok(state) = crate::builtins::json_parse(self, &s)
        {
            dom(self).state.set(state);
        }
        window::begin(self);
        let document = node(self, host(self).document());
        self.set_global("document", document);
        window::location_of_document(self, document);
        loads::platform(self, &HashSet::new());
    }

    /// `import(...)` of a module that was compiled in.
    pub fn import(&'g self, v: V<'g>) -> R<'g> {
        let p = self.promise();
        let s = self.to_string(v)?;
        let path = host(self)
            .parse_url(&s, Some(&host(self).url()))
            .into_iter()
            .nth(5)
            .unwrap_or(s);
        let m = dom(self)
            .known
            .borrow()
            .iter()
            .copied()
            .find(|m| m.url == path);
        match m {
            None => {
                let e = self.error(
                    P::TypeError,
                    &format!("Failed to fetch dynamically imported module: {path}"),
                );
                self.settle(p, crate::promise::State::Failed(e));
            }
            Some(m) => match self.run_module(m) {
                Ok(()) => self.settle(p, crate::promise::State::Done(self.namespace(m))),
                Err(_) => {
                    let e = self.caught();
                    self.settle(p, crate::promise::State::Failed(e));
                }
            },
        }
        Ok(V::Obj(p))
    }

    pub fn import_meta(&'g self, url: &crate::rt::Lit) -> V<'g> {
        let o = self.object();
        let u = self.atom_name(url.a());
        let u = host(self)
            .parse_url(&u, Some(&host(self).url()))
            .into_iter()
            .next()
            .unwrap_or(u);
        self.define(o, self.atom("url"), self.str(&u), 7);
        V::Obj(o)
    }

    /// The document is parsed and its scripts ran.
    pub fn loaded(&'g self) {
        let doc = V::Obj(self.global());
        dom(self).ready.set("interactive");
        if let Ok(document) = self.get_named(doc, "document") {
            let _ = fire(self, document, H::Event, "DOMContentLoaded", true);
        }
        self.run_jobs();
        dom(self).ready.set("complete");
        let _ = fire(self, doc, H::Event, "load", false);
        self.run_jobs();
    }

    /// Runs one task that is due, or the animation callbacks when `frame` is
    /// set. Returns how long until the next task, in milliseconds, 0 after
    /// one, and nothing when none is left.
    pub fn turn(&'g self, frame: bool) -> Option<f64> {
        let dm = dom(self);
        self.run_jobs();
        let task = dm.tasks.borrow_mut().pop_front();
        if let Some((f, this, args)) = task {
            if self.call(f, this, &args).is_err() {
                self.report();
            }
            self.run_jobs();
            return Some(0.0);
        }
        let now = dm.time();
        let next = {
            let timers = dm.timers.borrow();
            timers
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.at.total_cmp(&b.1.at))
                .map(|(i, t)| (i, t.at))
        };
        if let Some((i, at)) = next
            && at <= now
        {
            let (f, args) = {
                let mut timers = dm.timers.borrow_mut();
                match timers[i].every {
                    Some(ms) => {
                        timers[i].at = now + ms;
                        (timers[i].f, timers[i].args.clone())
                    }
                    None => {
                        let t = timers.remove(i);
                        (t.f, t.args)
                    }
                }
            };
            if self.call(f, V::Obj(self.global()), &args).is_err() {
                self.report();
            }
            self.run_jobs();
            return Some(0.0);
        }
        if frame && self.wants_frame() {
            self.run_frame();
            return Some(0.0);
        }
        next.map(|(_, at)| at - now)
    }

    /// The whole document as HTML.
    pub fn html(&'g self) -> String {
        host(self)
            .root_element()
            .map_or(String::new(), |r| host(self).outer_html(r))
    }

    pub fn node_count(&'g self) -> (usize, usize, usize) {
        let dm = dom(self);
        (
            dm.wrappers.borrow().len(),
            dm.detached.borrow().len(),
            dm.listeners.borrow().len(),
        )
    }
}
