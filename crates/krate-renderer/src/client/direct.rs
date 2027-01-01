//! Components as code that works on the document itself.
//!
//! [`Direct::module`] takes a compiled client module and writes its markup as
//! calls that walk the nodes the server sent and bind what changes
//! (direct.js), in place of descriptions a runtime reads. What never changes
//! gives no code. HTML is only written for markup that can be made later:
//! the branches of a condition and the rows of a list.
//!
//! It gives up, with a reason, on anything it does not know to do exactly as
//! the runtime does; the page then gets the runtime.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};
use rustc_hash::FxHashMap;

use super::compact::{arrow_result, returned, runtime_names};
use super::{CLIENT_SPECIFIER, RUNTIME_SPECIFIER};

/// The helpers the code calls.
pub const DIRECT: &str = concat!(include_str!("direct.js"), include_str!("css-scope.js"));
/// What [`DIRECT`] loads for a document that was changed before the page was
/// live, and its specifier.
pub const REPAIR: &str = include_str!("repair.js");
pub const REPAIR_SPECIFIER: &str = "krate:repair";
/// The modules of the runtime that it imports.
pub const DIRECT_MODULES: &[&str] = &["link.js", "base-path.js"];
/// The specifier of [`DIRECT`].
pub const DIRECT_SPECIFIER: &str = "krate:direct";

/// The entry of a page that has only direct modules, from that of one that
/// hydrates with the runtime.
pub fn entry(source: &str) -> String {
    source
        .replace(
            &format!("\"{CLIENT_SPECIFIER}\""),
            &format!("\"{DIRECT_SPECIFIER}\""),
        )
        .replace(
            &format!("'{CLIENT_SPECIFIER}'"),
            &format!("'{DIRECT_SPECIFIER}'"),
        )
        .replace(
            &format!("\"{RUNTIME_SPECIFIER}\""),
            &format!("\"{DIRECT_SPECIFIER}\""),
        )
        .replace(
            &format!("'{RUNTIME_SPECIFIER}'"),
            &format!("'{DIRECT_SPECIFIER}'"),
        )
}

type Fail<T> = Result<T, String>;

fn no<T>(why: impl Into<String>) -> Fail<T> {
    Err(why.into())
}

/// What a module's markup needs to know of a component it renders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Component {
    /// Its HTML without what changes.
    html: String,
    /// It is one element.
    single: bool,
    /// It takes data from the server's render, and cannot be made without.
    reads: bool,
    /// It has the runtime.
    pub unit: Option<Unit>,
    /// It has parts with the runtime.
    units: bool,
    /// Its children are in an element with a handler.
    wraps: bool,
    /// Without state, handlers and effects: with fixed props it stays as the
    /// server rendered it.
    quiet: bool,
    /// It shows its children once, and always.
    keeps: bool,
    /// Something happens in it that is written directly.
    acts: bool,
    id: Id,
    /// The components it has as properties: `Dialog.Title`.
    parts: BTreeMap<String, Component>,
}

/// A component that has the runtime in a page that has not.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Unit {
    /// Its module, or the specifier of the runtime.
    pub path: String,
    pub name: String,
    /// `name` is a name in the module, which may not export it.
    pub own: bool,
}

impl Unit {
    /// What the action of a form needs when it is a function.
    fn action() -> Self {
        Unit {
            path: CLIENT_SPECIFIER.to_owned(),
            name: "formAction".to_owned(),
            own: false,
        }
    }
    fn is_action(&self) -> bool {
        *self == Self::action()
    }

    /// The name that the module exports for it: [`unit_exports`] adds it.
    fn export(&self) -> String {
        if self.own {
            format!("k$unit_{}", self.name)
        } else {
            self.name.clone()
        }
    }

    /// The module to load for it.
    pub fn code(&self) -> String {
        if self.is_action() {
            return format!(
                "import {{ createSignal as signal, formAction as bind }} from {CLIENT_SPECIFIER:?};\nexport default {{ signal, bind }};\n"
            );
        }
        format!(
            "import {{ unitOf }} from {CLIENT_SPECIFIER:?};\nimport {{ {} as Unit }} from {};\nexport default /* @__PURE__ */ unitOf(Unit);\n",
            self.export(),
            js(&self.path)
        )
    }
}

/// What a module's code needs at its end, for the units it has.
pub fn unit_exports<'u>(path: &str, units: impl IntoIterator<Item = &'u Unit>) -> String {
    units
        .into_iter()
        .filter(|u| u.own && u.path == path)
        .map(|u| format!("export {{ {} as {} }};\n", u.name, u.export()))
        .collect()
}

/// A module written by [`Direct::module`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirectModule {
    pub code: String,
    /// The components it exports, by exported name.
    pub exports: BTreeMap<String, Component>,
    /// What it exported, and is only in the module as it was compiled.
    pub missing: BTreeSet<String>,
    /// The parts with the runtime it renders.
    pub units: BTreeSet<Unit>,
    /// The components its code makes, and the ones that its components
    /// render.
    makes: BTreeSet<Id>,
    renders: BTreeMap<Id, BTreeSet<Id>>,
    /// Whether something happens in its components, and whether they have
    /// parts with the runtime.
    acts: BTreeMap<Id, (bool, bool)>,
    /// Its components that have the runtime, and why.
    pub why: BTreeMap<String, String>,
    /// The state of the module itself would be another one in a copy of it.
    pub stateful: bool,
    /// The markup it takes data from: the document has to have all of it.
    pub reads: Vec<String>,
    /// An element with a handler has others in it, or may have.
    nested: bool,
    /// Code asks an event for what only React's have.
    dress: bool,
    /// The values in its constant arrays.
    data: usize,
}

/// What [`helpers`] asks of a site.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options<'o> {
    /// A part of a page has the runtime.
    pub mixed: bool,
    /// Build plugins put markup in the documents.
    pub plugins: bool,
    /// The directory of the runtime's modules.
    pub dist: &'o str,
    /// The pictures of icons by name: see [`super::with_icon_table`].
    pub icons: Option<&'o str>,
}

/// The helpers for the direct modules of a site, without what they do not
/// use.
pub fn helpers<'m>(
    modules: impl IntoIterator<Item = &'m DirectModule>,
    options: Options<'_>,
) -> String {
    let all: Vec<&DirectModule> = modules.into_iter().collect();
    let calls = |name: &str| {
        let call = format!("k${name}(");
        all.iter()
            .map(|m| m.code.matches(&call).count())
            .sum::<usize>()
    };
    let effects = calls("effects") > 0;
    let mixed = options.mixed || all.iter().any(|m| !m.units.is_empty());
    // What a change looks at stays little: no rows of their own, few bindings
    // and short arrays. And nothing has an end of its own.
    let bindings = [
        "text", "only", "attr", "words", "url", "cls", "style", "value", "checked", "region",
        "sift", "pick", "select", "starts", "html", "link", "keyed",
    ];
    let track = effects
        || mixed
        || [
            "list",
            "lists",
            "links",
            "ref",
            "onMount",
            "onCleanup",
            "callback",
            "store",
            "watch",
            "spread",
            "provide",
            "useContext",
            "focused",
        ]
        .iter()
        .any(|n| calls(n) > 0)
        || bindings.iter().map(|n| calls(n)).sum::<usize>() > 60
        || all.iter().map(|m| m.data).sum::<usize>() > 1000;
    let mut out = super::compact::with_dist(DIRECT, options.dist);
    if let Some(table) = options.icons {
        out = super::with_icon_table(&out, table);
    }
    for (part, used) in [
        ("EFFECTS", effects),
        ("TRACK", track),
        ("MIXED", mixed),
        ("PLUGINS", options.plugins),
        ("DRESS", all.iter().any(|m| m.dress)),
        // An effect can add listeners, which run before React's.
        ("NESTED", effects || all.iter().any(|m| m.nested)),
    ] {
        if !used {
            out = super::compact::without(&out, part);
        }
    }
    out
}

/// Gives the components of other modules.
trait Modules {
    fn import(&self, specifier: &str) -> Fail<Imported>;
    /// The specifier of a unit.
    fn unit(&self, unit: &Unit) -> String;
    /// Whether a unit looks into the children it gets.
    fn looks(&self, unit: &Unit) -> bool;
    /// See [`Sources::api`].
    fn api(&self, name: &str) -> Option<String>;
    /// Its exports that differ between the server and the browser.
    fn unstable(&self, specifier: &str) -> BTreeSet<String>;
    /// Whether that is a module that uses the runtime.
    fn direct(&self, specifier: &str) -> bool;
}

/// A module that another imports.
#[derive(Clone, Debug, Default)]
struct Imported {
    /// The id to import it with.
    id: String,
    path: String,
    components: BTreeMap<String, Component>,
    /// The names it does not have as direct code. None: it has nothing.
    missing: Option<BTreeSet<String>>,
    /// What it exports when it is not, and whether that is a component of one
    /// element.
    exports: BTreeMap<String, bool>,
    /// It is written as direct code.
    direct: bool,
    /// Why it has nothing.
    why: Option<String>,
}

impl Imported {
    /// What others get of a module that is not written directly.
    fn with_runtime(&self, name: &str) -> Component {
        Component {
            unit: Some(Unit {
                path: self.path.clone(),
                name: name.to_owned(),
                own: false,
            }),
            single: self.exports.get(name).copied().unwrap_or_default(),
            ..Component::default()
        }
    }
    fn component(&self, name: &str) -> Option<Component> {
        self.components.get(name).cloned()
    }
    /// It does not use the runtime.
    fn plain(&self) -> bool {
        self.why.is_none()
            && self.components.is_empty()
            && !self.direct
            && self.missing.as_ref().is_some_and(BTreeSet::is_empty)
    }
    fn lacks(&self, name: &str) -> bool {
        self.missing.as_ref().is_none_or(|m| m.contains(name))
    }
}

/// The modules of a page, as the build has them.
pub trait Sources {
    /// The module that `specifier` in `importer` names.
    fn resolve(&self, importer: &str, specifier: &str) -> Option<String>;
    /// The compiled code of a module. None for one that is bundled as it is,
    /// when that does not use the runtime.
    fn code(&self, path: &str) -> Result<Option<&str>, String>;
    /// Whether what a module exports gives the same in the server's render and
    /// the browser's, whatever it reads.
    fn stable(&self, _path: &str) -> bool {
        false
    }
    /// Whether the build gives a module that does not use the runtime.
    fn host(&self, _specifier: &str) -> bool {
        false
    }

    /// The module to import a name of the runtime from, when that works
    /// without the runtime's state and markup.
    fn api(&self, _name: &str) -> Option<String> {
        None
    }
    /// Whether a module may take data from the document in place of its own.
    fn reads(&self, _path: &str) -> bool {
        false
    }
    /// The specifier for a module: `direct` when it is one of those written.
    fn specifier(&self, written: &str, path: &str, direct: bool) -> String;
    /// The specifier for the module of a unit.
    fn unit(&self, unit: &Unit) -> String;
}

/// The direct code of a site.
#[derive(Debug, Default)]
pub struct Written {
    /// For each page, why it has the runtime as a whole.
    pub pages: Vec<Result<(), String>>,
    /// The modules of the others, by path.
    pub modules: BTreeMap<String, DirectModule>,
    /// The pages whose own component has the runtime, in direct layouts.
    pub units: BTreeMap<usize, Unit>,
    /// What their code loads later, as it was compiled.
    pub loads: BTreeSet<String>,
}

impl Written {
    /// All parts that have the runtime.
    pub fn all_units(&self) -> BTreeSet<Unit> {
        self.modules
            .values()
            .flat_map(|m| &m.units)
            .chain(self.units.values())
            .cloned()
            .collect()
    }
}

/// Writes the pages of a site, each the paths of its layouts and its own, as
/// direct code. They are decided together: a module is one for all of them,
/// and so is its state. `runtime`: what the pages that cannot be written
/// have. `shows`: whether the document of a page has some markup.
pub fn write(
    pages: &[Vec<String>],
    runtime: &[String],
    sources: &dyn Sources,
    shows: &dyn Fn(usize, &str) -> bool,
) -> Written {
    let mut site = Site {
        sources,
        carriers: BTreeMap::new(),
        shared: RefCell::default(),
        keep: RefCell::default(),
        // None, until one is found to be.
        made: RefCell::new(Some(BTreeSet::new())),
        reached: RefCell::default(),
        brought: RefCell::default(),
        single: RefCell::default(),
        imports: RefCell::default(),
        unstable: RefCell::default(),
        done: RefCell::default(),
        open: RefCell::default(),
    };
    let all: BTreeSet<String> = pages.iter().flatten().flat_map(|p| site.reach(p)).collect();
    let codes = all
        .iter()
        .filter_map(|p| Some((p.as_str(), sources.code(p).ok().flatten()?)));
    site.carriers = carriers(codes);
    let mut out = Written {
        pages: vec![Ok(()); pages.len()],
        ..Written::default()
    };
    loop {
        let mut again = false;
        out.units.clear();
        for (i, roots) in pages.iter().enumerate() {
            if out.pages[i].is_err() {
                continue;
            }
            for (k, path) in roots.iter().enumerate() {
                let why = match site.module(path) {
                    State::Failed(why) => Some(why),
                    State::Plain => Some(format!("{path} has no component")),
                    State::Direct(m) => match m.exports.get("default") {
                        Some(Component {
                            unit: Some(u),
                            single,
                            ..
                        }) => {
                            if k + 1 == roots.len() && k > 0 && *single {
                                out.units.insert(i, u.clone());
                                None
                            } else {
                                Some(format!(
                                    "{path}: {}",
                                    m.why.get(&u.name).cloned().unwrap_or_default()
                                ))
                            }
                        }
                        // The entry has no HTML for a page that comes back.
                        Some(c) if k + 1 < roots.len() && !c.keeps => {
                            Some(format!("{path} can hide the page"))
                        }
                        Some(_) => None,
                        None => Some(format!("{path} has no component")),
                    },
                };
                if let Some(why) = why {
                    out.pages[i] = Err(why);
                    again = true;
                    break;
                }
            }
        }
        // What the runtime's copies of modules reach.
        let mut with: BTreeSet<String> = runtime.iter().flat_map(|p| site.brings(p)).collect();
        let mut live: BTreeSet<String> = BTreeSet::new();
        for (i, roots) in pages.iter().enumerate() {
            if out.pages[i].is_err() {
                with.extend(roots.iter().flat_map(|p| site.brings(p)));
            } else {
                live.extend(roots.iter().flat_map(|p| site.reach(p)));
            }
        }
        // What direct code loads later is as it was compiled.
        out.loads = live
            .iter()
            .filter_map(|p| site.imports(p))
            .flat_map(|(_, later)| later)
            .collect();
        with.extend(out.loads.iter().flat_map(|p| site.brings(p)));
        with.extend(out.units.values().flat_map(|u| site.brings(&u.path)));
        for path in &live {
            if let State::Direct(m) = site.module(path) {
                for u in &m.units {
                    with.extend(site.brings(&u.path));
                }
            }
        }
        let mut shared = Vec::new();
        for path in live.iter().filter(|p| with.contains(*p)) {
            if site.shared.borrow().contains(path) {
                continue;
            }
            if matches!(site.module(path), State::Direct(m) if m.stateful) {
                shared.push(path.clone());
            }
        }
        again |= !shared.is_empty();
        site.shared.borrow_mut().extend(shared);
        // Data that a page does not show is kept by its module.
        for (i, roots) in pages.iter().enumerate() {
            if out.pages[i].is_err() {
                continue;
            }
            for path in roots.iter().flat_map(|p| site.reach(p)) {
                if let State::Direct(m) = site.module(&path)
                    && !m.reads.iter().all(|r| shows(i, r))
                {
                    again |= site.keep.borrow_mut().insert(path);
                }
            }
        }
        // The components that the browser makes, and those in them.
        if !again {
            let mut makes: BTreeSet<Id> = BTreeSet::new();
            let mut renders: BTreeMap<Id, BTreeSet<Id>> = BTreeMap::new();
            for path in &live {
                if let State::Direct(m) = site.module(path) {
                    makes.extend(m.makes);
                    renders.extend(m.renders);
                }
            }
            let mut queue: Vec<Id> = makes.iter().cloned().collect();
            while let Some(id) = queue.pop() {
                for r in renders.get(&id).into_iter().flatten() {
                    if makes.insert(r.clone()) {
                        queue.push(r.clone());
                    }
                }
            }
            let known = site.made.borrow().clone();
            if known.as_ref().is_none_or(|k| !makes.is_subset(k)) {
                makes.extend(known.into_iter().flatten());
                *site.made.borrow_mut() = Some(makes);
                again = true;
            }
        }
        // A page in which only parts with the runtime do something is better
        // off with all of it at once.
        if !again {
            let mut components: BTreeMap<Id, (bool, bool)> = BTreeMap::new();
            let mut renders: BTreeMap<Id, BTreeSet<Id>> = BTreeMap::new();
            for path in &live {
                if let State::Direct(m) = site.module(path) {
                    components.extend(m.acts);
                    renders.extend(m.renders);
                }
            }
            for (i, roots) in pages.iter().enumerate() {
                if out.pages[i].is_err() {
                    continue;
                }
                let (mut acts, mut units) = (false, out.units.contains_key(&i));
                let mut seen: BTreeSet<Id> = BTreeSet::new();
                let mut queue: Vec<Id> = roots
                    .iter()
                    .filter_map(|p| match site.module(p) {
                        State::Direct(m) => m.exports.get("default").map(|c| c.id.clone()),
                        _ => None,
                    })
                    .collect();
                while let Some(id) = queue.pop() {
                    if let Some((a, u)) = components.get(&id) {
                        acts |= a;
                        units |= u;
                    }
                    for r in renders.get(&id).into_iter().flatten() {
                        if seen.insert(r.clone()) {
                            queue.push(r.clone());
                        }
                    }
                }
                if units && !acts {
                    out.pages[i] = Err("only parts with the runtime do something".into());
                    again = true;
                }
            }
        }
        if !again {
            out.modules = live
                .into_iter()
                .filter_map(|p| match site.module(&p) {
                    State::Direct(m) => Some((p, *m)),
                    _ => None,
                })
                .collect();
            return out;
        }
        site.done.borrow_mut().clear();
    }
}

/// A component: its module and its name there.
type Id = (String, String);

/// What became of a module.
#[derive(Clone)]
enum State {
    /// It does not use the runtime.
    Plain,
    Direct(Box<DirectModule>),
    Failed(String),
}

struct Site<'s> {
    sources: &'s dyn Sources,
    /// The modules whose state is that of the runtime's copy.
    shared: RefCell<BTreeSet<String>>,
    /// The names of props and variables that may hold markup, by module.
    carriers: BTreeMap<String, BTreeSet<String>>,
    /// The modules that keep their own data.
    keep: RefCell<BTreeSet<String>>,
    /// The components that the browser makes, once that is known.
    made: RefCell<Option<BTreeSet<Id>>>,
    /// What modules import, also through others.
    reached: RefCell<BTreeMap<String, BTreeSet<String>>>,
    brought: RefCell<BTreeMap<String, BTreeSet<String>>>,
    /// See [`exports_of`].
    single: RefCell<BTreeMap<String, BTreeMap<String, bool>>>,
    /// What each module imports itself.
    #[allow(clippy::type_complexity)]
    imports: RefCell<BTreeMap<String, Option<(Vec<String>, Vec<String>)>>>,
    /// See [`unstable_in`].
    unstable: RefCell<BTreeMap<String, BTreeSet<String>>>,
    done: RefCell<BTreeMap<String, State>>,
    open: RefCell<Vec<String>>,
}

impl Site<'_> {
    /// What a module imports, and what it loads later.
    fn imports(&self, path: &str) -> Option<(Vec<String>, Vec<String>)> {
        if let Some(known) = self.imports.borrow().get(path) {
            return known.clone();
        }
        let found = match self.sources.code(path) {
            Ok(Some(code)) => {
                let (now, later) = specifiers(code);
                let paths = |all: Vec<String>| {
                    all.iter()
                        .filter_map(|s| self.sources.resolve(path, s))
                        .collect()
                };
                Some((paths(now), paths(later)))
            }
            _ => None,
        };
        self.imports
            .borrow_mut()
            .insert(path.to_owned(), found.clone());
        found
    }

    fn follow(&self, path: &str, later: bool) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut queue = vec![path.to_owned()];
        while let Some(p) = queue.pop() {
            if out.contains(&p) {
                continue;
            }
            if let Some((now, then)) = self.imports(&p) {
                queue.extend(now);
                if later {
                    queue.extend(then);
                }
                out.insert(p);
            }
        }
        out
    }

    /// A module and all that it imports.
    fn reach(&self, path: &str) -> BTreeSet<String> {
        if let Some(r) = self.reached.borrow().get(path) {
            return r.clone();
        }
        let out = self.follow(path, false);
        self.reached
            .borrow_mut()
            .insert(path.to_owned(), out.clone());
        out
    }

    /// The same with what these load later: the modules the runtime's copy of
    /// one brings.
    fn brings(&self, path: &str) -> BTreeSet<String> {
        if let Some(r) = self.brought.borrow().get(path) {
            return r.clone();
        }
        let out = self.follow(path, true);
        self.brought
            .borrow_mut()
            .insert(path.to_owned(), out.clone());
        out
    }

    fn exports(&self, path: &str) -> BTreeMap<String, bool> {
        if let Some(known) = self.single.borrow().get(path) {
            return known.clone();
        }
        let found = exports_of(self, path, 0);
        self.single
            .borrow_mut()
            .insert(path.to_owned(), found.clone());
        found
    }

    fn module(&self, path: &str) -> State {
        if let Some(m) = self.done.borrow().get(path) {
            return m.clone();
        }
        if self.open.borrow().iter().any(|p| p == path) {
            return State::Failed(format!("{path} imports itself"));
        }
        self.open.borrow_mut().push(path.to_owned());
        let at = At { site: self, path };
        let state = match self.sources.code(path) {
            Ok(Some(code)) => {
                let none = BTreeSet::new();
                let written = Direct {
                    path,
                    modules: &at,
                    reads: self.sources.reads(path) && !self.keep.borrow().contains(path),
                    made: self.made.borrow().clone(),
                    carriers: self.carriers.get(path).unwrap_or(&none),
                    shared: self.shared.borrow().contains(path),
                }
                .module(code);
                match written {
                    Ok(Some(m)) => State::Direct(Box::new(m)),
                    Ok(None) => State::Plain,
                    Err(e) => State::Failed(format!("{path}: {e}")),
                }
            }
            Ok(None) => State::Plain,
            Err(why) => State::Failed(why),
        };
        self.open.borrow_mut().pop();
        self.done
            .borrow_mut()
            .insert(path.to_owned(), state.clone());
        state
    }
}

/// The imports of one module.
struct At<'s> {
    site: &'s Site<'s>,
    path: &'s str,
}

impl Modules for At<'_> {
    fn unstable(&self, specifier: &str) -> BTreeSet<String> {
        unstable_in(self.site, self.path, specifier)
    }
    fn direct(&self, specifier: &str) -> bool {
        self.site
            .sources
            .resolve(self.path, specifier)
            .is_none_or(|path| !matches!(self.site.module(&path), State::Plain))
    }
    fn unit(&self, unit: &Unit) -> String {
        self.site.sources.unit(unit)
    }
    fn api(&self, name: &str) -> Option<String> {
        self.site.sources.api(name)
    }
    fn looks(&self, unit: &Unit) -> bool {
        self.site.reach(&unit.path).iter().any(|p| {
            matches!(self.site.sources.code(p), Ok(Some(code))
                if ["Children as ", "cloneElement", "isValidElement"].iter().any(|w| code.contains(w)))
        })
    }
    fn import(&self, specifier: &str) -> Fail<Imported> {
        if self.site.sources.host(specifier) {
            return Ok(Imported {
                id: specifier.to_owned(),
                path: specifier.to_owned(),
                missing: Some(BTreeSet::new()),
                ..Imported::default()
            });
        }
        let Some(path) = self.site.sources.resolve(self.path, specifier) else {
            return Ok(Imported {
                id: specifier.to_owned(),
                path: specifier.to_owned(),
                why: Some(format!("{specifier} is not a file")),
                ..Imported::default()
            });
        };
        let state = self.site.module(&path);
        let direct = matches!(state, State::Direct(_));
        let id = self.site.sources.specifier(specifier, &path, direct);
        Ok(match state {
            State::Plain => Imported {
                id,
                path,
                missing: Some(BTreeSet::new()),
                ..Imported::default()
            },
            State::Direct(m) => Imported {
                id,
                path,
                components: m.exports,
                exports: BTreeMap::new(),
                direct: true,
                missing: Some(m.missing),
                why: None,
            },
            State::Failed(why) => Imported {
                id,
                exports: self.site.exports(&path),
                path,
                why: Some(why),
                ..Imported::default()
            },
        })
    }
}

/// Names of the runtime that direct.js has under another name, and that are
/// used as values or calls without markup.
const SAME: &[(&str, &str)] = &[
    ("untrack", "untrack"),
    ("krateDerived", "derived"),
    ("createMemo", "derived"),
    ("createMemoDeps", "memo"),
    ("createReducer", "reducer"),
    ("krateDepsOf", "propsOf"),
    ("krateHook", "hook"),
    ("init", "init"),
    ("dflt", "dflt"),
    ("once", "once"),
    ("useRef", "box"),
    ("dispatch", "late"),
    ("callbackDeps", "callback"),
    ("createEffectDeps", "effects"),
    ("guard", "same"),
    ("layoutEffect", "same"),
    ("onMount", "onMount"),
    ("onCleanup", "onCleanup"),
    ("context", "context"),
    ("useContext", "useContext"),
    ("createExternalStore", "store"),
    ("krateUseId", "useId"),
    ("cssScope", "cssScope"),
    ("createCSSChoice", "cssState"),
    ("createCSSToggle", "cssState"),
    ("createCSSGroup", "cssState"),
    ("createCSSRange", "cssState"),
    ("createCSSFlags", "cssFlags"),
    ("rest", "rest"),
    ("liveProps", "live"),
    ("spread", "all"),
    ("createEffect", "watch"),
    ("kids", "kids"),
];

/// Members of React's events that the browser's own do not have.
const EVENT_MEMBERS: &[&str] = &[
    "nativeEvent",
    "isDefaultPrevented",
    "isPropagationStopped",
    "isPersistent",
    "persist",
];

/// Events that are listened to on the root, by React's name.
const ROOT_EVENTS: &[&str] = &[
    "click",
    "doubleclick",
    "input",
    "submit",
    "reset",
    "focus",
    "blur",
    "keydown",
    "keyup",
    "keypress",
    "mousedown",
    "mouseup",
    "mousemove",
    "mouseover",
    "mouseout",
    "contextmenu",
    "pointerdown",
    "pointerup",
    "pointermove",
    "pointerover",
    "pointerout",
    "pointercancel",
    "touchstart",
    "touchend",
    "touchmove",
    "touchcancel",
    "wheel",
    "copy",
    "cut",
    "paste",
    "dragstart",
    "dragend",
    "drop",
    "dragover",
    "drag",
    "dragenter",
    "dragleave",
    "auxclick",
    "compositionstart",
    "compositionend",
    "compositionupdate",
    "select",
    "transitionend",
    "transitionstart",
    "animationend",
    "animationstart",
    "animationiteration",
    "gotpointercapture",
    "lostpointercapture",
];

/// Those whose updates can wait for the next task.
const LATER_EVENTS: &[&str] = &[
    "mousemove",
    "mouseover",
    "mouseout",
    "pointermove",
    "pointerover",
    "pointerout",
    "touchmove",
    "wheel",
    "dragover",
    "drag",
    "dragenter",
    "dragleave",
    "scroll",
    "scrollend",
    "mouseenter",
    "mouseleave",
    "pointerenter",
    "pointerleave",
    "timeupdate",
    "progress",
    "animationend",
    "animationstart",
    "animationiteration",
    "transitionend",
    "transitionstart",
    "load",
    "error",
];

/// What differs between the server and the browser, so that a render can
/// show something else than the HTML has.
const UNSTABLE: &[&str] = &[
    "window",
    "document",
    "navigator",
    "location",
    "localStorage",
    "sessionStorage",
    "history",
    "globalThis",
    "self",
    "Date",
    "Intl",
    "crypto",
    "performance",
    "matchMedia",
    "innerWidth",
];

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

/// Stands for the HTML of a component in its own code.
const SELF_HTML: &str = "k$itself";

/// Stands for the tag of a `<Link>`.
const LINK: &str = "Link";

/// Block elements that the parser takes out of a paragraph only.
const BLOCK: &[&str] = &[
    "div",
    "ul",
    "ol",
    "li",
    "section",
    "article",
    "header",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "p",
    "dl",
    "dt",
    "dd",
    "figure",
    "figcaption",
    "blockquote",
    "hr",
    "aside",
    "main",
    "nav",
    "table",
    "tbody",
    "thead",
    "form",
    "fieldset",
    "address",
];

/// The inputs whose changes are written here.
const CHANGES: &[&str] = &[
    "text",
    "search",
    "email",
    "password",
    "tel",
    "url",
    "number",
    "date",
    "time",
    "range",
    "color",
    "month",
    "week",
    "datetime-local",
    "checkbox",
    "radio",
    "file",
];

/// Events that are listened to on the element.
const ELEMENT_EVENTS: &[&str] = &[
    "scroll",
    "scrollend",
    "load",
    "error",
    "abort",
    "cancel",
    "close",
    "invalid",
    "toggle",
    "beforetoggle",
    "mouseenter",
    "mouseleave",
    "pointerenter",
    "pointerleave",
    "canplay",
    "canplaythrough",
    "durationchange",
    "emptied",
    "ended",
    "loadeddata",
    "loadedmetadata",
    "loadstart",
    "pause",
    "play",
    "playing",
    "progress",
    "ratechange",
    "resize",
    "seeked",
    "seeking",
    "stalled",
    "suspend",
    "timeupdate",
    "volumechange",
    "waiting",
];

/// Elements with rules of their own that are not written here.
const SPECIAL: &[&str] = &[
    "script", "template", "iframe", "html", "head", "body", "title", "meta", "link", "base",
    "math", "slot", "object", "listing",
];

const PHRASING: &[&str] = &[
    "select", "option", "optgroup", "textarea", "picture", "source", "audio", "video", "a", "abbr",
    "b", "bdi", "bdo", "br", "button", "cite", "code", "data", "del", "dfn", "em", "i", "img",
    "input", "ins", "kbd", "label", "mark", "meter", "output", "progress", "q", "s", "samp",
    "small", "span", "strong", "sub", "sup", "svg", "time", "u", "var", "wbr",
];

/// The JavaScript of a string.
fn js(s: &str) -> String {
    serde_json::to_string(s)
        .unwrap_or_default()
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// Marks HTML that is only parsed right inside of an `<svg>`.
fn in_svg(path: &Path, html: String) -> String {
    if html.contains('<') && path.iter().any(|p| p == "svg") {
        format!("<!svg>{html}")
    } else {
        html
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn is_call<'p, 'a>(e: &'p Expression<'a>) -> Option<(&'p str, &'p CallExpression<'a>)> {
    match e.without_parentheses() {
        Expression::CallExpression(c) => match &c.callee {
            Expression::Identifier(id) => Some((id.name.as_str(), c)),
            _ => None,
        },
        _ => None,
    }
}

/// The names of helpers that give markup.
const MARKUP: &[&str] = &[
    "spreadEl", "provide", "consumer", "keyed", "h", "el", "field", "dyn", "cond", "and", "or",
    "nullish", "list", "still", "root",
];

/// What a walk over one module collects first.
#[derive(Default)]
struct Scan {
    names: FxHashMap<String, String>,
    /// What `el` renders.
    rendered: BTreeSet<String>,
    members: BTreeSet<String>,
    refs: BTreeSet<String>,
    mentions: FxHashMap<String, u32>,
    allowed: FxHashMap<String, u32>,
    /// The variables that get another value.
    assigned: BTreeSet<String>,
}

impl<'a> Visit<'a> for Scan {
    fn visit_simple_assignment_target(&mut self, t: &SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = t {
            self.assigned.insert(id.name.to_string());
        }
        walk::walk_simple_assignment_target(self, t);
    }
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        *self.mentions.entry(id.name.to_string()).or_default() += 1;
    }
    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        self.members.insert(m.property.name.to_string());
        walk::walk_static_member_expression(self, m);
    }
    fn visit_binding_property(&mut self, p: &BindingProperty<'a>) {
        if let Some(n) = p
            .key
            .static_name()
            .and_then(|n| n.as_str().map(str::to_owned))
        {
            self.members.insert(n);
        }
        walk::walk_binding_property(self, p);
    }
    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let (BindingPattern::BindingIdentifier(id), Some(e)) = (&d.id, &d.init)
            && (is_call(e).is_some_and(|(n, _)| self.names.get(n).is_some_and(|n| n == "useRef"))
                // What useRef() compiles to.
                || matches!(e, Expression::ObjectExpression(o) if matches!(&o.properties[..],
                    [ObjectPropertyKind::ObjectProperty(p)] if p.key.is_specific_static_name("current"))))
        {
            self.refs.insert(id.name.to_string());
        }
        walk::walk_variable_declarator(self, d);
    }
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if let Expression::Identifier(f) = &c.callee
            && let Some(name) = self.names.get(f.name.as_str())
            && matches!(name.as_str(), "el" | "named")
            && let Some(id) = c.arguments.first().and_then(component_of_arg)
        {
            if name == "el" {
                self.rendered.insert(id.to_owned());
            }
            *self.allowed.entry(id.to_owned()).or_default() += 1;
        }
        walk::walk_call_expression(self, c);
    }
}

/// The variable of a component that is rendered: `Dialog`, also for
/// `Dialog.Title`.
fn component_of_arg<'p>(a: &'p Argument<'_>) -> Option<&'p str> {
    match a {
        Argument::Identifier(id) => Some(id.name.as_str()),
        Argument::StaticMemberExpression(m) => match &m.object {
            Expression::Identifier(id) => Some(id.name.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// A property of a component: the statement, its names, and the component that
/// it is given.
type Part = (usize, (String, String, Option<String>));

fn own_part<'p>(a: &Argument<'_>, parts: &'p [Part]) -> Option<&'p str> {
    let Argument::StaticMemberExpression(m) = a else {
        return None;
    };
    let Expression::Identifier(id) = &m.object else {
        return None;
    };
    parts
        .iter()
        .find(|(_, (of, part, _))| id.name == of.as_str() && m.property.name == part.as_str())
        .and_then(|(_, (_, _, value))| value.as_deref())
}

/// `Dialog.Title = DialogTitle` and `Dialog.displayName = "Dialog"`.
fn part_of(s: &Statement<'_>) -> Option<(String, String, Option<String>)> {
    let Statement::ExpressionStatement(s) = s else {
        return None;
    };
    let Expression::AssignmentExpression(a) = &s.expression else {
        return None;
    };
    let AssignmentTarget::StaticMemberExpression(m) = &a.left else {
        return None;
    };
    let Expression::Identifier(of) = &m.object else {
        return None;
    };
    let upper = |n: &str| n.starts_with(|c: char| c.is_ascii_uppercase());
    if a.operator != AssignmentOperator::Assign || !upper(of.name.as_str()) {
        return None;
    }
    let value = match a.right.without_parentheses() {
        Expression::Identifier(id) if upper(id.name.as_str()) => Some(id.name.to_string()),
        Expression::StringLiteral(_) => None,
        _ => return None,
    };
    Some((of.name.to_string(), m.property.name.to_string(), value))
}

/// The function of a component: its name here, parameters and body.
struct Function<'p, 'a> {
    params: Option<&'p FormalParameters<'a>>,
    body: Option<&'p FunctionBody<'a>>,
    /// An arrow function with an expression.
    value: Option<&'p Expression<'a>>,
}

/// Writes modules as direct code.
struct Direct<'m> {
    /// The module's own.
    path: &'m str,
    modules: &'m dyn Modules,
    reads: bool,
    /// Its state is in the copy the runtime has.
    shared: bool,
    /// See [`Site::made`].
    made: Option<BTreeSet<Id>>,
    carriers: &'m BTreeSet<String>,
}

/// An item of a constant array: a string, or an object of strings and
/// numbers (`true`).
#[derive(Clone, Debug, PartialEq)]
enum Item {
    Text(String),
    Fields(Vec<(String, String, bool)>),
}

/// Where a row shows a part of its item.
#[derive(Clone, Debug)]
struct Spot {
    /// The offset of the text in the row's HTML.
    html: usize,
    /// The places of its element among the elements of each parent.
    path: Vec<u32>,
    /// The field of an object.
    field: Option<String>,
}

/// The value of a prop, or what a getter of it returns.
#[derive(Clone, Copy)]
enum Value<'p, 'a> {
    Is(&'p Expression<'a>),
    Getter(&'p Expression<'a>),
}

/// Where an `<Icon>` has its name, when that is written on it.
fn icon_name(c: &CallExpression<'_>) -> Option<Span> {
    let Some(Argument::ObjectExpression(o)) = c.arguments.get(1) else {
        return None;
    };
    o.properties.iter().find_map(|p| match p {
        ObjectPropertyKind::ObjectProperty(p) if p.key.is_specific_static_name("name") => {
            match &p.value {
                Expression::StringLiteral(s)
                    if s.value
                        .as_str()
                        .is_some_and(|s| s.starts_with(super::ICON_MARKER)) =>
                {
                    Some(s.span)
                }
                _ => None,
            }
        }
        _ => None,
    })
}

/// The key of a property with one.
fn prop_key(p: &ObjectPropertyKind<'_>) -> Option<String> {
    let key = match p {
        ObjectPropertyKind::ObjectProperty(p) => &p.key,
        ObjectPropertyKind::MethodProperty(p) => &p.key,
        _ => return None,
    };
    Some(key.static_name()?.as_str()?.to_owned())
}

/// `() => "literal"` is that literal.
fn value_of_thunk<'p, 'a>(e: &'p Expression<'a>) -> &'p Expression<'a> {
    let e = e.without_parentheses();
    if let Expression::ArrowFunctionExpression(f) = e
        && f.params.items.is_empty()
        && let Some(v) = f.body.as_expression().map(Expression::without_parentheses)
        && matches!(
            v,
            Expression::StringLiteral(_)
                | Expression::NumericLiteral(_)
                | Expression::BooleanLiteral(_)
                | Expression::NullLiteral(_)
        )
    {
        return v;
    }
    e
}

/// Whether an object of inner HTML has a text.
fn constant_html(e: &Expression<'_>) -> bool {
    matches!(e.without_parentheses(), Expression::ObjectExpression(o)
        if o.properties.iter().all(|p| matches!(p, ObjectPropertyKind::ObjectProperty(p)
            if plain(&p.value)
                || matches!(&p.value, Expression::TemplateLiteral(t) if t.expressions.is_empty()))))
}

/// `liveProps(() => scope.$radio("a"))`: an input of a CSS scope.
fn css_input(e: &Expression<'_>) -> bool {
    let Some((_, c)) = is_call(e) else {
        return false;
    };
    let Some(Argument::ArrowFunctionExpression(f)) = c.arguments.first() else {
        return false;
    };
    matches!(f.body.as_expression().map(Expression::without_parentheses),
        Some(Expression::CallExpression(c)) if matches!(&c.callee, Expression::StaticMemberExpression(m)
            if matches!(m.property.name.as_str(), "$radio" | "$own" | "$sentinel")))
}

/// The markup of the `children` of a component's props.
fn link_children<'p, 'a>(
    props: Option<&'p Expression<'a>>,
    names: &FxHashMap<String, String>,
) -> Option<&'p Expression<'a>> {
    let Some(Expression::ObjectExpression(o)) = props else {
        return None;
    };
    o.properties.iter().find_map(|p| {
        if prop_key(p).as_deref() != Some("children") {
            return None;
        }
        match p {
            ObjectPropertyKind::ObjectProperty(p) => Some(&p.value),
            ObjectPropertyKind::MethodProperty(m) => {
                let v = m.value.body.as_deref().and_then(returned)?;
                match is_call(v) {
                    Some((f, c)) if names.get(f).is_some_and(|n| n == "once") => {
                        match c.arguments.get(2) {
                            Some(Argument::ArrowFunctionExpression(f)) => arrow_result(f),
                            _ => None,
                        }
                    }
                    _ => Some(v),
                }
            }
            _ => None,
        }
    })
}

struct Gen<'s> {
    modules: &'s dyn Modules,
    /// The names of props and variables that may hold markup.
    carriers: &'s BTreeSet<String>,
    path: &'s str,
    src: &'s str,
    names: &'s FxHashMap<String, String>,
    /// The members that the code reads.
    members: BTreeSet<String>,
    /// The components this module renders, by local name.
    known: RefCell<BTreeMap<String, Component>>,
    /// Constant arrays of plain values.
    constants: &'s BTreeSet<String>,
    /// The variables that get another value.
    assigned: &'s BTreeSet<String>,
    /// The CSS scopes of the component under way, and their kinds.
    scopes: BTreeMap<String, String>,
    /// See [`Top::parts`].
    parts: &'s [Part],
    /// A variable that has its children.
    alias: Option<String>,
    used: BTreeSet<&'static str>,
    count: u32,
    /// Writes rows that cannot change.
    fixed: bool,
    /// Writes markup that can be made without the server's.
    made: u32,
    /// The constant arrays that are only used once, when rows may be read.
    items: BTreeMap<String, Vec<Item>>,
    /// Those that are read from the document.
    dropped: BTreeSet<String>,
    /// Names of the runtime that are imported from its modules.
    apis: BTreeMap<String, String>,
    reads: Vec<String>,
    /// For a row: the place of the next element, and the texts.
    place: Vec<u32>,
    spots: Option<Vec<Spot>>,
    handlers: u32,
    opaque: u32,
    nested: bool,
    /// The parts with the runtime, and their names here.
    units: BTreeMap<Unit, String>,
    /// How many of them were rendered so far.
    inside: u32,
    /// How many places for children were.
    slots: u32,
    wraps: bool,
    /// The component under way is never made in the browser.
    server: bool,
    /// It does more than show its props.
    loud: bool,
    /// The markup to come is the children of a component that keeps them.
    keep: bool,
    keep_next: bool,
    /// Where children were shown for good.
    kept: u32,
    /// Code under way can run again.
    again: u32,
    /// See [`Site::made`].
    all_made: &'s Option<BTreeSet<Id>>,
    makes: BTreeSet<Id>,
    renders: BTreeSet<Id>,
}

/// Where a generator was: see [`Gen::mark`].
struct Mark {
    used: BTreeSet<&'static str>,
    dropped: BTreeSet<String>,
    reads: usize,
    nested: bool,
    units: BTreeMap<Unit, String>,
}

/// Markup in the order it is in.
enum Child<'p, 'a> {
    Literal(String),
    /// Text, or a getter of it.
    Text(&'p Expression<'a>),
    /// A getter, which is made once.
    Getter(&'p Expression<'a>),
    /// The code of a getter of children.
    Given(String),
    /// An `<Icon>` whose name is written on it.
    Icon(&'p CallExpression<'a>),
    /// Code that gives other markup each time it runs.
    Again(&'p Expression<'a>),
    /// `<SyntaxHighlight>`.
    Code(&'p CallExpression<'a>),
    /// `if (a) return markup; return markup;`
    Returns(&'p [Statement<'a>]),
    /// `provide(context, get, () => markup)`, `keyed(key, () => markup)`.
    Provide(&'p CallExpression<'a>),
    Keyed(&'p CallExpression<'a>),
    Element(&'p CallExpression<'a>, String),
    Component(&'p CallExpression<'a>),
    Region(&'p CallExpression<'a>),
    List(&'p CallExpression<'a>),
    Still(u32),
    /// The input of a CSS scope, if its option has it here.
    Hidden,
    /// An element without anything to do.
    Fixed(&'static str),
}

/// The elements around.
type Path = Vec<String>;

/// What a level passed.
struct Passed(u32, String, Vec<String>);

impl Passed {
    fn of(level: &Level) -> Self {
        Passed(level.passed, level.literal.clone(), level.before.clone())
    }
    fn restore(self, level: &mut Level) {
        level.passed = self.0;
        level.before = self.2;
        level.literal = self.1;
    }
}

/// Code under way for the nodes of one cursor.
struct Level {
    cursor: String,
    /// What finds the place to go on from, if anything does.
    before: Vec<String>,
    /// Elements passed without code.
    passed: u32,
    /// Text passed without code since.
    literal: String,
    /// The cursor goes on after this markup.
    shared: bool,
}

/// Whether a value is text: it has no markup, and no name that may hold some.
fn is_text(
    c: &Child<'_, '_>,
    carriers: &BTreeSet<String>,
    names: &FxHashMap<String, String>,
) -> bool {
    match c {
        Child::Literal(_) => true,
        Child::Text(e) | Child::Getter(e) => {
            let h = Holds::of(e, names);
            !h.markup && h.of.is_disjoint(carriers)
        }
        _ => false,
    }
}

/// An edit: what is at a span becomes this.
type Edits = Vec<(Span, String)>;

fn apply(src: &str, span: Span, mut edits: Edits) -> String {
    edits.sort_by_key(|(s, _)| (s.start, std::cmp::Reverse(s.end)));
    let mut out = String::new();
    let mut at = span.start;
    for (s, with) in edits {
        if s.start < at {
            continue;
        }
        out.push_str(&src[at as usize..s.start as usize]);
        out.push_str(&with);
        at = s.end;
    }
    out.push_str(&src[at as usize..span.end as usize]);
    out
}

/// Finds the outermost markup and the calls that change in an expression.
struct Rewrite<'g, 's> {
    g: &'g mut Gen<'s>,
    edits: Edits,
    failed: Option<String>,
}

impl<'a> Visit<'a> for Rewrite<'_, '_> {
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if self.failed.is_some() {
            return;
        }
        if let Expression::Identifier(id) = &c.callee
            && let Some(name) = self.g.names.get(id.name.as_str())
        {
            if MARKUP.contains(&name.as_str()) {
                match self.g.value(c) {
                    Ok(code) => self.edits.push((c.span, code)),
                    Err(e) => self.failed = Some(e),
                }
                return;
            }
            if name == "createSignal" {
                let hook = match c.arguments.get(1) {
                    None => false,
                    Some(Argument::Identifier(o))
                        if self
                            .g
                            .names
                            .get(o.name.as_str())
                            .is_some_and(|n| n == "krateHookState") =>
                    {
                        true
                    }
                    _ => {
                        self.failed = Some("a signal with options".into());
                        return;
                    }
                };
                let arg = match c.arguments.first().map(Argument::as_expression) {
                    None => String::new(),
                    Some(Some(e)) => match self.g.code(e) {
                        Ok(s) => s,
                        Err(e) => {
                            self.failed = Some(e);
                            return;
                        }
                    },
                    Some(None) => {
                        self.failed = Some("a spread".into());
                        return;
                    }
                };
                let f = self.g.use_(if hook { "state" } else { "signal" });
                self.edits.push((c.span, format!("{f}({arg})")));
                return;
            }
        }
        // These call it at once: it runs as often as what is around it.
        if let Expression::StaticMemberExpression(m) = &c.callee
            && matches!(
                m.property.name.as_str(),
                "map" | "flatMap" | "filter" | "find" | "forEach" | "reduce" | "some" | "every"
            )
        {
            self.visit_expression(&c.callee);
            for a in &c.arguments {
                match a {
                    Argument::ArrowFunctionExpression(f) => {
                        walk::walk_arrow_function_expression(self, f);
                    }
                    a => self.visit_argument(a),
                }
            }
            return;
        }
        walk::walk_call_expression(self, c);
    }
    // Markup in a function is made each time that is called, but for what
    // `once` has: a prop.
    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        self.g.again += 1;
        walk::walk_arrow_function_expression(self, f);
        self.g.again -= 1;
    }
    fn visit_function(
        &mut self,
        f: &oxc_ast::ast::Function<'a>,
        flags: oxc_syntax::scope::ScopeFlags,
    ) {
        self.g.again += 1;
        walk::walk_function(self, f, flags);
        self.g.again -= 1;
    }
    fn visit_object_property_kind(&mut self, p: &ObjectPropertyKind<'a>) {
        let keep = self.g.keep_next && prop_key(p).as_deref() == Some("children");
        let was = std::mem::replace(&mut self.g.keep, keep);
        let next = std::mem::replace(&mut self.g.keep_next, false);
        // A getter of a prop is read once, or has `once`.
        if let ObjectPropertyKind::MethodProperty(m) = p {
            let again = std::mem::take(&mut self.g.again);
            let once = m
                .value
                .body
                .as_deref()
                .and_then(returned)
                .and_then(is_call)
                .filter(|(f, _)| self.g.names.get(*f).is_some_and(|n| n == "once"));
            match once.map(|(_, c)| &c.arguments[..]) {
                Some([_, _, Argument::ArrowFunctionExpression(f)]) => {
                    let (_, c) = once.expect("once");
                    self.visit_expression(&c.callee);
                    walk::walk_arrow_function_expression(self, f);
                }
                _ => {
                    self.g.again = 1;
                    if let Some(b) = &m.value.body {
                        self.visit_function_body(b);
                    }
                }
            }
            self.g.again = again;
        } else {
            walk::walk_object_property_kind(self, p);
        }
        self.g.keep = was;
        self.g.keep_next = next;
    }
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if let Some(name) = self.g.names.get(id.name.as_str()) {
            // The last argument of a reducer.
            if name == "krateHookState" {
                self.edits.push((id.span, "undefined".into()));
                return;
            }
            match SAME.iter().find(|(n, _)| n == name) {
                Some((_, to)) => {
                    let to = self.g.use_(to);
                    self.edits.push((id.span, to));
                }
                None => match self.g.modules.api(name) {
                    Some(from) => {
                        let local = format!("k$api_{name}");
                        self.g.apis.insert(name.clone(), from);
                        self.edits.push((id.span, local));
                    }
                    None => self.failed = Some(format!("{name} is not written directly")),
                },
            }
        }
    }
    // What is loaded later is as it was compiled: with the runtime, the
    // state here would not be state there.
    fn visit_import_expression(&mut self, i: &ImportExpression<'a>) {
        if let Expression::StringLiteral(s) = &i.source
            && let Some(s) = s.value.as_str()
            && !self
                .g
                .modules
                .import(s)
                .is_ok_and(|m| m.why.is_some() && m.path == s || m.plain())
        {
            self.failed = Some(format!("{s}, which has the runtime, is loaded later"));
            return;
        }
        walk::walk_import_expression(self, i);
    }
    // `{ h }` would change its key.
    fn visit_object_property(&mut self, p: &ObjectProperty<'a>) {
        if p.shorthand
            && let Expression::Identifier(id) = &p.value
            && self.g.names.contains_key(id.name.as_str())
        {
            self.failed = Some("a helper as a value".into());
            return;
        }
        walk::walk_object_property(self, p);
    }
}

impl<'s> Gen<'s> {
    fn mark(&mut self) -> Mark {
        self.wraps = false;
        Mark {
            used: self.used.clone(),
            dropped: self.dropped.clone(),
            reads: self.reads.len(),
            nested: self.nested,
            units: self.units.clone(),
        }
    }

    /// Whether the props of a component never change, its children included.
    fn fixed_props(&mut self, props: Option<&Expression<'_>>) -> bool {
        let o = match props {
            None | Some(Expression::NullLiteral(_)) => return true,
            Some(Expression::ObjectExpression(o)) => o,
            _ => return false,
        };
        let fixed = o.properties.iter().all(|p| match p {
            ObjectPropertyKind::ObjectProperty(p) => {
                p.key.is_specific_static_name("children") || plain(&p.value)
            }
            ObjectPropertyKind::MethodProperty(p) => p.key.is_specific_static_name("children"),
            _ => false,
        });
        if !fixed {
            return false;
        }
        let Some(children) = link_children(props, self.names) else {
            return !o
                .properties
                .iter()
                .any(|p| prop_key(p).as_deref() == Some("children"));
        };
        self.stays(children)
    }

    /// Whether markup gives no code.
    fn stays(&mut self, e: &Expression<'_>) -> bool {
        let saved = self.mark();
        let wraps = self.wraps;
        let mut all = Vec::new();
        let mut out = String::new();
        let mut level = Level {
            cursor: "c".into(),
            before: Vec::new(),
            passed: 0,
            literal: String::new(),
            shared: false,
        };
        let written = self.gather(e, &mut all).is_ok()
            && self
                .children(all, &mut level, &Vec::new(), &mut out, &mut String::new())
                .is_ok();
        self.used = saved.used;
        self.wraps = wraps;
        written && out.is_empty()
    }

    /// Whether what is written is only for the server's nodes.
    fn only_server(&self) -> bool {
        self.made == 0 && self.server
    }

    /// Takes back what was written since.
    fn reset(&mut self, m: Mark) {
        self.used = m.used;
        self.dropped = m.dropped;
        self.reads.truncate(m.reads);
        self.nested = m.nested;
        self.units = m.units;
        self.fixed = false;
        self.made = 0;
        self.again = 0;
        self.keep = false;
        self.keep_next = false;
        self.spots = None;
        self.place.clear();
    }

    /// A component of this module that has the runtime.
    fn own_unit(&self, name: &str, single: bool) -> Component {
        Component {
            single,
            unit: Some(Unit {
                path: self.path.to_owned(),
                name: name.to_owned(),
                own: true,
            }),
            ..Component::default()
        }
    }

    fn use_(&mut self, name: &'static str) -> String {
        self.used.insert(name);
        format!("k${name}")
    }

    fn fresh(&mut self, of: &str) -> String {
        self.count += 1;
        format!("{of}${}", self.count)
    }

    fn text(&self, span: Span) -> &'s str {
        &self.src[span.start as usize..span.end as usize]
    }

    /// The code of an expression, its markup written as parts.
    fn code(&mut self, e: &Expression<'_>) -> Fail<String> {
        let span = e.span();
        let mut r = Rewrite {
            g: self,
            edits: Vec::new(),
            failed: None,
        };
        r.visit_expression(e);
        let (edits, failed) = (r.edits, r.failed);
        match failed {
            Some(e) => Err(e),
            None => Ok(apply(self.src, span, edits)),
        }
    }

    fn statement(&mut self, s: &Statement<'_>) -> Fail<String> {
        let span = s.span();
        let mut r = Rewrite {
            g: self,
            edits: Vec::new(),
            failed: None,
        };
        r.visit_statement(s);
        let (edits, failed) = (r.edits, r.failed);
        match failed {
            Some(e) => Err(e),
            None => Ok(apply(self.src, span, edits)),
        }
    }

    fn name_of(&self, e: &Expression<'_>) -> Option<&'s str> {
        let (local, _) = is_call(e)?;
        self.names.get(local).map(String::as_str)
    }

    /// A call of a function without parameters: its value.
    fn value_of(&mut self, e: &Expression<'_>) -> Fail<String> {
        if let Expression::ArrowFunctionExpression(f) = e.without_parentheses()
            && !f.r#async
            && f.params.items.is_empty()
            && let Some(v) = f.body.as_expression()
        {
            let code = self.code(v)?;
            return Ok(format!("({code})"));
        }
        Ok(format!("({})()", self.code(e)?))
    }

    /// A getter. What is not written as one is a value, or a getter that is
    /// made once: the helpers take both.
    fn getter(&mut self, e: &Expression<'_>, out: &mut String) -> Fail<String> {
        match e.without_parentheses() {
            Expression::ArrowFunctionExpression(_) => self.code(e),
            _ => Ok(format!("() => {}", self.hoisted(e, out)?)),
        }
    }

    fn hoisted(&mut self, e: &Expression<'_>, out: &mut String) -> Fail<String> {
        let code = self.code(e)?;
        let v = self.fresh("v");
        out.push_str(&format!("const {v} = {code};\n"));
        Ok(v)
    }

    /// Markup as a value: a part.
    fn value(&mut self, c: &CallExpression<'_>) -> Fail<String> {
        if self.fixed {
            return no("markup as a value in a row");
        }
        // Its code runs later, and would find the value of that time.
        struct Changes<'n>(&'n BTreeSet<String>, bool);
        impl<'a> Visit<'a> for Changes<'_> {
            fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
                self.1 |= self.0.contains(id.name.as_str());
            }
            // The runtime calls these later too.
            fn visit_object_property(&mut self, p: &ObjectProperty<'a>) {
                let later = p.key.static_name().is_some_and(|n| {
                    n.as_str()
                        .is_some_and(|n| n == "ref" || n.starts_with("on"))
                });
                if !later {
                    walk::walk_object_property(self, p);
                }
            }
        }
        let mut changes = Changes(self.assigned, false);
        changes.visit_call_expression(c);
        if changes.1 {
            return no("markup with a variable that changes");
        }
        let mut children = Vec::new();
        self.child_call(c, &mut children)?;
        let mut out = String::new();
        let get = self.tested(&children, &mut out)?;
        let part = self.part(children, &[])?;
        if get.is_empty() {
            return Ok(part);
        }
        let part = format!("{}, {get})", part.trim_end_matches(')'));
        Ok(part)
    }

    /// For markup that may be nothing: a getter of what it comes to, as far as
    /// a test of it goes.
    fn tested(&mut self, children: &[Child<'_, '_>], out: &mut String) -> Fail<String> {
        // `children || "none"` asks what there is.
        if let [Child::Text(e) | Child::Getter(e)] = children
            && !has_markup(e, self.names)
        {
            let saved = (self.used.clone(), self.count);
            let get = match e.without_parentheses() {
                Expression::ArrowFunctionExpression(_) => self.code(e)?,
                _ => format!("() => ({})", self.code(e)?),
            };
            (self.used, self.count) = saved;
            return Ok(get);
        }
        let [Child::Region(c)] = children else {
            return Ok(String::new());
        };
        let arg = |i: usize| c.arguments.get(i).and_then(Argument::as_expression);
        let Some(test) = arg(0) else {
            return Ok(String::new());
        };
        let saved = (self.used.clone(), self.count);
        let test = self.value_of(test)?;
        (self.used, self.count) = saved;
        let shows = |e: Option<&Expression<'_>>| match e.map(Expression::without_parentheses) {
            None | Some(Expression::NullLiteral(_)) => "null",
            Some(Expression::ArrowFunctionExpression(f))
                if matches!(
                    f.body.as_expression().map(Expression::without_parentheses),
                    Some(Expression::NullLiteral(_) | Expression::BooleanLiteral(_))
                ) =>
            {
                "null"
            }
            _ => "1",
        };
        let _ = out;
        Ok(match self.name_of_callee(c) {
            Some("cond") => format!("() => {test} ? {} : {}", shows(arg(1)), shows(arg(2))),
            Some("and") => format!("() => {test} && 1"),
            Some("or") => format!("() => {test} || 1"),
            _ => format!("() => {test} ?? 1"),
        })
    }

    fn part(&mut self, children: Vec<Child<'_, '_>>, lead: &[String]) -> Fail<String> {
        let keep = u32::from(!std::mem::take(&mut self.keep));
        let again = std::mem::take(&mut self.again);
        let before = (self.handlers, self.inside);
        let loud = std::mem::take(&mut self.loud);
        self.made += keep;
        let made = self.function(children, &Vec::new(), lead);
        self.made -= keep;
        self.again = again;
        // Code that runs again makes its markup anew: what it had is gone
        // then, and must not matter.
        if again > 0 && (self.loud || before != (self.handlers, self.inside)) {
            return no("markup with state from code that runs again");
        }
        self.loud |= loud;
        let (html, f, _) = made?;
        let part = self.use_("part");
        Ok(format!("{part}({}, {f})", js(&html)))
    }

    /// A function of a cursor for markup, its HTML, and whether that is one
    /// element.
    fn function(
        &mut self,
        children: Vec<Child<'_, '_>>,
        path: &Path,
        lead: &[String],
    ) -> Fail<(String, String, bool)> {
        let single = match &children[..] {
            [Child::Element(..) | Child::Icon(_) | Child::Code(_)] => true,
            [Child::Component(c)] => self
                .component(c)
                .is_ok_and(|(_, k)| k.single && k.unit.is_none()),
            _ => false,
        };
        let cursor = self.fresh("c");
        let mut level = Level {
            cursor: cursor.clone(),
            before: Vec::new(),
            passed: 0,
            literal: String::new(),
            shared: true,
        };
        let mut out = lead.concat();
        let mut html = String::new();
        self.children(children, &mut level, path, &mut out, &mut html)?;
        Ok((html, format!("({cursor}) => {{\n{out}}}"), single))
    }

    fn gather<'p, 'a>(&mut self, e: &'p Expression<'a>, out: &mut Vec<Child<'p, 'a>>) -> Fail<()> {
        match e.without_parentheses() {
            Expression::NullLiteral(_) | Expression::BooleanLiteral(_) => {}
            Expression::Identifier(id) if id.name == "undefined" => {}
            Expression::StringLiteral(s) => {
                let Some(s) = s.value.as_str() else {
                    return no("a lone surrogate");
                };
                out.push(Child::Literal(s.to_owned()));
            }
            Expression::NumericLiteral(n) => out.push(Child::Literal(
                self.text(n.span)
                    .parse::<u64>()
                    .map(|n| n.to_string())
                    .or_else(|_| no("a number"))?,
            )),
            Expression::ArrayExpression(a) => {
                for e in &a.elements {
                    let Some(e) = e.as_expression() else {
                        return no("a spread in markup");
                    };
                    self.gather(e, out)?;
                }
            }
            Expression::CallExpression(c)
                if self.name_of(e).is_some_and(|n| MARKUP.contains(&n)) =>
            {
                self.child_call(c, out)?;
            }
            e => out.push(Child::Text(e)),
        }
        Ok(())
    }

    fn child_call<'p, 'a>(
        &mut self,
        c: &'p CallExpression<'a>,
        out: &mut Vec<Child<'p, 'a>>,
    ) -> Fail<()> {
        let Expression::Identifier(f) = &c.callee else {
            return no("a call");
        };
        if c.arguments.iter().any(Argument::is_spread) {
            return no("a spread in markup");
        }
        let first = c.arguments.first().and_then(Argument::as_expression);
        match (self.names.get(f.name.as_str()).map(String::as_str), first) {
            (Some("spreadEl"), Some(_)) => match c.arguments.get(1) {
                Some(Argument::StringLiteral(tag)) => {
                    let tag = tag.value.as_str().unwrap_or("-").to_owned();
                    if tag.contains('-') || SPECIAL.contains(&tag.as_str()) {
                        return no(format!("<{tag}>"));
                    }
                    out.push(Child::Element(c, tag));
                }
                _ => return no("a tag known at run time"),
            },
            (Some("provide"), Some(_)) => out.push(Child::Provide(c)),
            (Some("keyed"), Some(_)) => out.push(Child::Keyed(c)),
            (Some("el"), Some(Expression::Identifier(id)))
                if self
                    .names
                    .get(id.name.as_str())
                    .is_some_and(|n| n == "icon" || n == "iconNamed") =>
            {
                out.push(Child::Icon(c));
            }
            (Some("el"), Some(Expression::Identifier(id)))
                if self
                    .names
                    .get(id.name.as_str())
                    .is_some_and(|n| n == "syntaxHighlight") =>
            {
                out.push(Child::Code(c));
            }
            (Some("el"), Some(Expression::Identifier(id)))
                if self
                    .names
                    .get(id.name.as_str())
                    .is_some_and(|n| n == "Link") =>
            {
                out.push(Child::Element(c, LINK.to_owned()));
            }
            (Some("h" | "field"), Some(Expression::StringLiteral(tag))) => {
                let tag = tag.value.as_str().unwrap_or("-").to_owned();
                // What it has is for browsers without scripts.
                if tag == "noscript" {
                    out.push(Child::Fixed("<noscript></noscript>"));
                    return Ok(());
                }
                if tag.contains('-') || SPECIAL.contains(&tag.as_str()) {
                    return no(format!("<{tag}>"));
                }
                out.push(Child::Element(c, tag));
            }
            (Some("el"), _) => out.push(Child::Component(c)),
            (Some("root"), Some(e)) => self.gather(e, out)?,
            (Some("dyn"), Some(e)) => {
                // `dyn(() => cond(...))`
                if let Expression::ArrowFunctionExpression(a) = e.without_parentheses()
                    && let Some(v) = a.body.as_expression()
                    && self.name_of(v).is_some_and(|n| MARKUP.contains(&n))
                {
                    return self.gather(v, out);
                }
                if has_markup(e, self.names) {
                    match e.without_parentheses() {
                        Expression::ArrowFunctionExpression(a) => match &a.body {
                            ArrowFunctionBody::FunctionBody(b) if only_returns(&b.statements) => {
                                out.push(Child::Returns(&b.statements));
                            }
                            _ => out.push(Child::Again(e)),
                        },
                        _ => return no("markup in code that runs again"),
                    }
                    return Ok(());
                }
                out.push(Child::Getter(e));
            }
            (Some("and"), Some(test))
                if self.only_server()
                    && self.scoped(test).is_some_and(|(k, m)| {
                        matches!(m.as_str(), "$radio" | "$own" | "$sentinel")
                            || m == "$alt" && k != "group"
                    }) =>
            {
                if self.scoped(test).is_some_and(|(_, m)| m != "$alt") {
                    out.push(Child::Hidden);
                }
            }
            (Some("cond" | "and" | "or" | "nullish"), Some(_)) => out.push(Child::Region(c)),
            (Some("list"), Some(_)) => out.push(Child::List(c)),
            (Some("still"), Some(Expression::NumericLiteral(n))) => {
                out.push(Child::Still(n.value as u32))
            }
            _ => return no("markup that is made elsewhere"),
        }
        Ok(())
    }

    /// The component that `Dialog.Title` is, when both are of this module.
    fn own_part(&self, a: &Argument<'_>) -> Option<&'s str> {
        own_part(a, self.parts)
    }

    fn component(&self, c: &CallExpression<'_>) -> Fail<(String, Component)> {
        if let Some(Argument::StaticMemberExpression(m)) = c.arguments.first()
            && let Expression::Identifier(id) = &m.object
            && let Some(k) = self.known.borrow().get(id.name.as_str())
            && let Some(part) = k.parts.get(m.property.name.as_str())
        {
            return Ok((format!("{}.{}", id.name, m.property.name), part.clone()));
        }
        // One of this module is itself.
        if let Some(name) = c.arguments.first().and_then(|a| self.own_part(a)) {
            return match self.known.borrow().get(name) {
                Some(k) => Ok((name.to_owned(), k.clone())),
                None => no(format!("<{name}>")),
            };
        }
        let Some(Argument::Identifier(id)) = c.arguments.first() else {
            return no("a component known at run time");
        };
        match self.known.borrow().get(id.name.as_str()) {
            Some(k) => Ok((id.name.to_string(), k.clone())),
            None => no(format!("<{}>", id.name)),
        }
    }

    /// Moves the cursor past what gave no code.
    fn flush(&mut self, level: &mut Level, text: bool, out: &mut String) {
        for hidden in std::mem::take(&mut level.before) {
            self.use_("hidden");
            self.use_("skip");
            out.push_str(&hidden);
        }
        if level.passed > 0 {
            let f = self.use_("skip");
            out.push_str(&format!("{f}({}, {});\n", level.cursor, level.passed));
            level.passed = 0;
        }
        if text && !level.literal.is_empty() {
            let f = self.use_("literal");
            out.push_str(&format!("{f}({}, {});\n", level.cursor, js(&level.literal)));
        }
        level.literal.clear();
    }

    fn children(
        &mut self,
        children: Vec<Child<'_, '_>>,
        level: &mut Level,
        path: &Path,
        out: &mut String,
        html: &mut String,
    ) -> Fail<()> {
        // How many elements come after each child, when there is nothing else.
        let mut after: Vec<Option<u32>> = vec![Some(0)];
        for c in children.iter().rev() {
            let one = match c {
                Child::Element(..) | Child::Icon(_) | Child::Code(_) | Child::Fixed(_) => Some(1),
                Child::Still(n) => Some(*n),
                Child::Component(c) => {
                    let (_, k) = self.component(c)?;
                    k.single.then_some(1)
                }
                _ => None,
            };
            after.push(after.last().copied().flatten().zip(one).map(|(a, b)| a + b));
        }
        let mut all = children.into_iter().peekable();
        while let Some(child) = all.next() {
            match child {
                Child::Text(e) | Child::Getter(e)
                    if !is_text(&child, self.carriers, self.names) =>
                {
                    self.flush(level, true, out);
                    self.opaque += 1;
                    self.slots += 1;
                    if self.made == 0 && self.is_children(e) {
                        self.kept += 1;
                    }
                    let get = self.getter(e, out)?;
                    let f = self.use_("region");
                    out.push_str(&format!("{f}({}, {get});\n", level.cursor));
                }
                Child::Literal(_) | Child::Text(_) | Child::Getter(_) => {
                    // Text that is next to other text is one node.
                    let mut run = vec![child];
                    while let Some(c) = all.next_if(|c| is_text(c, self.carriers, self.names)) {
                        run.push(c);
                    }
                    self.text_run(run, level, out, html)?;
                }
                Child::Element(c, tag) => {
                    let mut el = String::new();
                    self.element(c, &tag, level, path, &mut el, html)?;
                    if let Some(at) = self.place.last_mut() {
                        *at += 1;
                    }
                    if el.is_empty() {
                        level.passed += 1;
                        level.literal.clear();
                    } else {
                        out.push_str(&el);
                    }
                }
                Child::Still(n) => {
                    level.passed += n;
                    level.literal.clear();
                }
                Child::Hidden => {
                    if level.passed > 0 {
                        level
                            .before
                            .push(format!("k$skip({}, {});\n", level.cursor, level.passed));
                        level.passed = 0;
                    }
                    level.before.push(format!("k$hidden({});\n", level.cursor));
                    level.literal.clear();
                }
                Child::Fixed(s) => {
                    html.push_str(s);
                    if let Some(at) = self.place.last_mut() {
                        *at += 1;
                    }
                    level.passed += 1;
                    level.literal.clear();
                }
                Child::Component(c) => {
                    let (before, length) = (Passed::of(level), out.len());
                    self.flush(level, true, out);
                    let (name, known) = self.component(c)?;
                    // One that shows what the server rendered, for good.
                    if self.only_server()
                        && known.quiet
                        && known.single
                        && self.fixed_props(c.arguments.get(1).and_then(Argument::as_expression))
                    {
                        before.restore(level);
                        level.passed += 1;
                        level.literal.clear();
                        out.truncate(length);
                        continue;
                    }
                    self.loud |= !known.quiet;
                    if self.made > 0 {
                        self.makes.insert(known.id.clone());
                    }
                    self.renders.insert(known.id.clone());
                    if known.reads && self.made > 0 {
                        return no(format!("{name} reads the server's markup"));
                    }
                    self.opaque += 1;
                    let (units, slots) = (self.inside, self.slots);
                    let props = match c.arguments.get(1).and_then(Argument::as_expression) {
                        None | Some(Expression::NullLiteral(_)) => "{}".to_owned(),
                        Some(e) => {
                            let keeps = known.keeps
                                && self.made == 0
                                && self
                                    .all_made
                                    .as_ref()
                                    .is_some_and(|m| !m.contains(&known.id));
                            if keeps
                                && link_children(Some(e), self.names)
                                    .is_some_and(|e| self.is_children(e))
                            {
                                self.kept += 1;
                            }
                            let was = std::mem::replace(&mut self.keep_next, keeps);
                            let code = self.code(e);
                            self.keep_next = was;
                            code?
                        }
                    };
                    if known.wraps {
                        if self.inside > units {
                            return no("a handler around a part with the runtime");
                        }
                        self.wraps |= self.slots > slots;
                    }
                    if let Some(unit) = &known.unit {
                        if props.contains("k$part(") && self.modules.looks(unit) {
                            return no(format!("<{name}> looks into its children"));
                        }
                        let rest = !known.single;
                        if self.fixed {
                            return no("a part with the runtime in a row that cannot change");
                        }
                        // Also markup that can be made finds the server's nodes at
                        // first.
                        let rest = match after[all.len()] {
                            _ if !rest => String::new(),
                            Some(n) if !level.shared => format!(", {n}"),
                            _ => return no(format!("<{name}> may be any number of elements")),
                        };
                        self.inside += 1;
                        let next = self.units.len();
                        let u = self
                            .units
                            .entry(unit.clone())
                            .or_insert_with(|| format!("u${next}"))
                            .clone();
                        let f = self.use_("unit");
                        out.push_str(&format!("{f}({}, {u}, {props}{rest});\n", level.cursor));
                        continue;
                    }
                    self.inside += u32::from(known.units);
                    html.push_str(&known.html);
                    out.push_str(&format!("{name}({props})({});\n", level.cursor));
                }
                Child::Icon(c) => self.icon(c, level, out)?,
                Child::Again(e) => {
                    self.flush(level, true, out);
                    let code = self.code(e)?;
                    let f = self.use_("region");
                    out.push_str(&format!("{f}({}, {code});\n", level.cursor));
                }
                Child::Code(c) => {
                    let props = c.arguments.get(1).and_then(Argument::as_expression);
                    if self.only_server() && self.fixed_props(props) {
                        level.passed += 1;
                        level.literal.clear();
                        continue;
                    }
                    self.flush(level, false, out);
                    let Some(props) = props else {
                        return no("code without props");
                    };
                    let props = self.code(props)?;
                    html.push_str("<pre><code></code></pre>");
                    let (f, next) = (self.use_("highlight"), self.use_("next"));
                    out.push_str(&format!(
                        "{f}({next}({}), {props}, {}.f);\n",
                        level.cursor, level.cursor
                    ));
                }
                Child::Returns(all) => {
                    self.flush(level, true, out);
                    let get = self.returns(&all.iter().collect::<Vec<_>>(), path, out)?;
                    let f = self.use_("region");
                    out.push_str(&format!("{f}({}, () => {get});\n", level.cursor));
                }
                Child::Given(get) => {
                    self.flush(level, true, out);
                    let f = self.use_("region");
                    out.push_str(&format!("{f}({}, {get});\n", level.cursor));
                }
                Child::Provide(c) => {
                    self.flush(level, true, out);
                    let arg = |i: usize| c.arguments.get(i).and_then(Argument::as_expression);
                    let (Some(of), Some(get), Some(Expression::ArrowFunctionExpression(build))) =
                        (arg(0), arg(1), arg(2))
                    else {
                        return no("a provider");
                    };
                    let (of, get) = (self.code(of)?, self.code(get)?);
                    let (lead, value) = self.body(build)?;
                    let mut children = Vec::new();
                    self.gather(value, &mut children)?;
                    let (inside, code, _) = self.function(children, path, &lead)?;
                    html.push_str(&inside);
                    let f = self.use_("provide");
                    out.push_str(&format!("{f}({}, {of}, {get}, {code});\n", level.cursor));
                }
                Child::Keyed(c) => {
                    self.flush(level, true, out);
                    let arg = |i: usize| c.arguments.get(i).and_then(Argument::as_expression);
                    let Some(key) = arg(0) else {
                        return no("a key");
                    };
                    let key = self.code(key)?;
                    let p = self.branch(arg(1), path, out)?;
                    let f = self.use_("keyed");
                    out.push_str(&format!("{f}({}, {key}, {p});\n", level.cursor));
                }
                Child::Region(c) => {
                    self.flush(level, true, out);
                    self.region(c, level, path, out)?;
                }
                Child::List(c) => {
                    self.flush(level, true, out);
                    self.list(c, level, path, out)?;
                }
            }
        }
        if level.shared {
            self.flush(level, true, out);
        }
        Ok(())
    }

    fn text_run(
        &mut self,
        run: Vec<Child<'_, '_>>,
        level: &mut Level,
        out: &mut String,
        html: &mut String,
    ) -> Fail<()> {
        if run.iter().all(|c| matches!(c, Child::Literal(_))) {
            for c in run {
                if let Child::Literal(s) = c {
                    html.push_str(&escape(&s));
                    level.literal.push_str(&s);
                }
            }
            return Ok(());
        }
        let get = self.joined(run, out)?;
        self.flush(level, false, out);
        let f = self.use_("text");
        out.push_str(&format!("{f}({}, {get});\n", level.cursor));
        Ok(())
    }

    /// A getter of the text of a run.
    fn joined(&mut self, run: Vec<Child<'_, '_>>, out: &mut String) -> Fail<String> {
        if let [Child::Text(e) | Child::Getter(e)] = &run[..] {
            return self.getter(e, out);
        }
        let mut parts = Vec::new();
        for c in run {
            match c {
                Child::Literal(s) => parts.push(js(&s)),
                Child::Text(e) | Child::Getter(e) => parts.push(match e.without_parentheses() {
                    Expression::ArrowFunctionExpression(_) => self.value_of(e)?,
                    _ => self.hoisted(e, out)?,
                }),
                _ => return no("text"),
            }
        }
        Ok(format!("() => [{}]", parts.join(", ")))
    }

    fn element(
        &mut self,
        c: &CallExpression<'_>,
        tag: &str,
        level: &mut Level,
        path: &Path,
        out: &mut String,
        html: &mut String,
    ) -> Fail<()> {
        let link = tag == LINK;
        let spread = self.name_of_callee(c).is_some_and(|n| n == "spreadEl");
        let tag = if link { "a" } else { tag };
        // What the parser would put elsewhere.
        let svg = path.iter().any(|p| p == "svg");
        let parent = path.last().map(String::as_str);
        let inside = |names: &[&str]| path.iter().any(|p| names.contains(&p.as_str()));
        if (!PHRASING.contains(&tag)
            && !svg
            && inside(&["p", "button", "a", "span"])
            && !(inside(&["a", "span", "button"]) && !inside(&["p"]) && BLOCK.contains(&tag)))
            || (BLOCK.contains(&tag) && inside(&["p"]))
            || (matches!(tag, "a" | "button" | "form" | "label") && inside(&[tag]))
            || (tag == "tr" && !matches!(parent, None | Some("tbody" | "thead" | "tfoot")))
            || (tag == "foreignObject" || (svg && parent.is_none()))
        {
            return no(format!("<{tag}> in <{}>", parent.unwrap_or_default()));
        }
        let svg_only = matches!(
            tag,
            "path"
                | "circle"
                | "g"
                | "rect"
                | "line"
                | "polyline"
                | "polygon"
                | "ellipse"
                | "defs"
                | "use"
        );
        if svg_only && !svg {
            return no(format!("<{tag}> without its <svg>"));
        }
        self.loud |= matches!(
            tag,
            "input" | "textarea" | "select" | "details" | "dialog" | "video" | "audio" | "iframe"
        );
        let n = self.fresh("n");
        let mut code = String::new();
        // What needs the children: refs, and the value of a select.
        let mut late = String::new();
        html.push_str(&format!("<{tag}"));
        let before = self.handlers;
        let arg = |i: usize| c.arguments.get(i).and_then(Argument::as_expression);
        let (props, first) = if spread { (arg(2), 3) } else { (arg(1), 2) };
        let fresh = format!("{}.f", level.cursor);
        let mut given: Option<Child<'_, '_>> = None;
        let mut inner_html = false;
        let view = link && !matches!(props, Some(Expression::ObjectExpression(_)));
        if view {
            let Some(e) = props else {
                return no("<Link> without props");
            };
            let v = self.fresh("v");
            let f = self.use_("links");
            code.push_str(&format!("const {v} = {};\n", self.code(e)?));
            late.push_str(&format!("{f}({n}, {v}, {fresh});\n"));
            self.handlers += 1;
            self.nested = true;
            self.slots += 1;
            self.opaque += 1;
            given = Some(Child::Given(format!("() => {v}.children")));
        } else if link {
            self.link_props(props, &n, &fresh, &mut code, &mut late, html)?;
        } else {
            inner_html = self.props(props, tag, &n, &fresh, &mut code, &mut late, html)?;
        }
        if spread {
            let Some(parts) = arg(0) else {
                return no("a spread");
            };
            let Expression::ArrayExpression(a) = parts.without_parentheses() else {
                return no("a spread");
            };
            let fixed = self.only_server()
                && a.elements
                    .iter()
                    .all(|e| e.as_expression().is_some_and(|e| self.scoped_props(e)));
            let mut all = Vec::new();
            for e in a.elements.iter().filter(|_| !fixed) {
                let Some(e) = e.as_expression() else {
                    return no("a spread");
                };
                let code = self.code(e)?;
                all.push(match e.without_parentheses() {
                    Expression::ObjectExpression(_) => {
                        let f = self.use_("gets");
                        format!("{f}({code})")
                    }
                    _ => code,
                });
            }
            let view = self.fresh("v");
            if !fixed {
                let (f, each) = (self.use_("spread"), self.use_("all"));
                code.push_str(&format!("const {view} = {each}({});\n", all.join(", ")));
                // The inputs of a CSS scope are the visitor's.
                let free = if a
                    .elements
                    .iter()
                    .any(|e| e.as_expression().is_some_and(css_input))
                {
                    ", true"
                } else {
                    ""
                };
                late.push_str(&format!("{f}({n}, {view}, {fresh}{free});\n"));
                self.handlers += 1;
                self.nested = true;
            }
            if !fixed && c.arguments.len() <= first && !VOID.contains(&tag) && tag != "textarea" {
                self.slots += 1;
                self.opaque += 1;
                given = Some(Child::Given(format!("() => {view}.children")));
            }
        }
        let within = (self.handlers > before).then_some((self.handlers, self.opaque));
        let parts = (self.inside, self.slots);
        html.push('>');
        if !VOID.contains(&tag) {
            let mut children = Vec::new();
            if link {
                if let Some(e) = link_children(props, self.names) {
                    self.gather(e, &mut children)?;
                }
            } else {
                for a in c.arguments.iter().skip(first) {
                    let Some(e) = a.as_expression() else {
                        return no("a spread");
                    };
                    self.gather(e, &mut children)?;
                }
            }
            children.extend(given);
            if inner_html {
                if !children.is_empty() {
                    return no("children and inner HTML");
                }
            } else if tag == "style" {
                for c in children {
                    match c {
                        Child::Literal(s) if !s.contains("</") => html.push_str(&s),
                        _ => return no("a <style> that changes"),
                    }
                }
            } else if tag == "textarea" {
                if !children.is_empty() {
                    return no("children of a <textarea>");
                }
            } else {
                self.inner(children, tag, &n, level, path, &mut code, html)?;
            }
            html.push_str(&format!("</{tag}>"));
        } else if c.arguments.len() > first {
            return no("children of a void element");
        }
        self.nested |= within.is_some_and(|i| i != (self.handlers, self.opaque));
        if within.is_some() {
            if self.inside > parts.0 {
                return no("a handler around a part with the runtime");
            }
            self.wraps |= self.slots > parts.1;
        }
        code.push_str(&late);
        if !code.is_empty() {
            self.flush(level, false, out);
            let f = self.use_("next");
            out.push_str(&format!("const {n} = {f}({});\n{code}", level.cursor));
        }
        Ok(())
    }

    /// What asks a CSS scope for markup that never changes: the kind of the
    /// scope and the name of its method.
    fn scoped(&self, e: &Expression<'_>) -> Option<(String, String)> {
        let e = match e.without_parentheses() {
            Expression::ArrowFunctionExpression(f) if f.params.items.is_empty() => {
                f.body.as_expression()?.without_parentheses()
            }
            e => e,
        };
        if self.name_of(e) == Some("liveProps") {
            return self.scoped(is_call(e)?.1.arguments.first()?.as_expression()?);
        }
        let Expression::CallExpression(c) = e else {
            return None;
        };
        let Expression::StaticMemberExpression(m) = &c.callee else {
            return None;
        };
        let Expression::Identifier(of) = &m.object else {
            return None;
        };
        let kind = self.scopes.get(of.name.as_str())?;
        let fixed = c.arguments.iter().all(|a| {
            a.as_expression().is_some_and(|e| {
                plain(e) || matches!(e, Expression::Identifier(id) if id.name == "undefined")
            })
        });
        fixed.then(|| (kind.clone(), m.property.name.to_string()))
    }

    /// Whether an object of props only has those, and values.
    fn scoped_props(&self, e: &Expression<'_>) -> bool {
        match e.without_parentheses() {
            Expression::ObjectExpression(o) => o.properties.iter().all(|p| {
                matches!(p, ObjectPropertyKind::ObjectProperty(p)
                    if plain(value_of_thunk(&p.value)) || self.scoped(&p.value).is_some())
            }),
            e => self.scoped(e).is_some(),
        }
    }

    /// A statement that makes a CSS scope: what is asked of it is known.
    fn scope_of(&mut self, s: &Statement<'_>) {
        let Statement::VariableDeclaration(v) = s else {
            return;
        };
        let [d] = &v.declarations[..] else { return };
        let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) else {
            return;
        };
        if v.kind != VariableDeclarationKind::Const || self.name_of(init) != Some("cssScope") {
            return;
        }
        let kind = is_call(init)
            .and_then(|(_, c)| match c.arguments.get(1) {
                Some(Argument::ObjectExpression(o)) => Some(o),
                _ => None,
            })
            .and_then(|o| {
                o.properties.iter().find_map(|p| match p {
                    ObjectPropertyKind::ObjectProperty(p) if p.key.is_specific_static_name("k") => {
                        match &p.value {
                            Expression::StringLiteral(s) => s.value.as_str(),
                            _ => None,
                        }
                    }
                    _ => None,
                })
            });
        if let Some(kind) = kind {
            self.scopes.insert(id.name.to_string(), kind.to_owned());
        }
    }

    /// Whether an expression is `props.children`, or a getter of that.
    fn is_children(&self, e: &Expression<'_>) -> bool {
        match e.without_parentheses() {
            Expression::StaticMemberExpression(m) => {
                m.property.name == "children" && matches!(m.object, Expression::Identifier(_))
            }
            Expression::ArrowFunctionExpression(f) => {
                f.body.as_expression().is_some_and(|e| self.is_children(e))
            }
            Expression::Identifier(id) => {
                self.alias.as_ref().is_some_and(|a| id.name == a.as_str())
            }
            Expression::CallExpression(c) => {
                c.arguments.is_empty()
                    && matches!(&c.callee, Expression::Identifier(id)
                        if self.alias.as_ref().is_some_and(|a| id.name == a.as_str()))
            }
            _ => false,
        }
    }

    /// A statement that gives the children a name of their own:
    /// `const children = props.children || ""`.
    fn alias_of(&mut self, s: &Statement<'_>) {
        let Statement::VariableDeclaration(v) = s else {
            return;
        };
        let [d] = &v.declarations[..] else { return };
        let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) else {
            return;
        };
        let mut init = init;
        if self.assigned.contains(id.name.as_str()) {
            return;
        }
        if self.name_of(init) == Some("krateDerived")
            && let Some((_, c)) = is_call(init)
            && let Some(Argument::ArrowFunctionExpression(f)) = c.arguments.first()
            && let Some(e) = f.body.as_expression()
        {
            init = e;
        }
        if let Expression::LogicalExpression(l) = init.without_parentheses()
            && l.operator != LogicalOperator::And
            && plain(&l.right)
        {
            init = &l.left;
        }
        if self.name_of(init) == Some("kids")
            && let Some(e) = is_call(init)
                .and_then(|(_, c)| c.arguments.first())
                .and_then(Argument::as_expression)
        {
            init = e;
        }
        if matches!(
            init.without_parentheses(),
            Expression::StaticMemberExpression(_)
        ) && self.is_children(init)
        {
            self.alias = Some(id.name.to_string());
        }
    }

    fn name_of_callee(&self, c: &CallExpression<'_>) -> Option<&'s str> {
        match &c.callee {
            Expression::Identifier(id) => self.names.get(id.name.as_str()).map(String::as_str),
            _ => None,
        }
    }

    /// The props of a `<Link>`: its anchor has the address and the marks that
    /// the server wrote.
    fn link_props(
        &mut self,
        props: Option<&Expression<'_>>,
        n: &str,
        fresh: &str,
        code: &mut String,
        late: &mut String,
        html: &mut String,
    ) -> Fail<()> {
        let Some(Expression::ObjectExpression(o)) = props else {
            return no("<Link> without props");
        };
        let mut plain = true;
        let mut own = Vec::new();
        for p in &o.properties {
            let key = prop_key(p);
            let Some(key) = key else {
                return no("<Link> with a spread");
            };
            match key.as_str() {
                "children" | "key" => {}
                "prefetch" | "replace" | "scroll" | "basePath" | "passHref" | "href" | "target"
                | "download" => {
                    plain &= matches!(p, ObjectPropertyKind::ObjectProperty(p)
                        if matches!(p.value, Expression::StringLiteral(_) | Expression::BooleanLiteral(_)));
                    own.push(self.property(p)?);
                }
                _ => {}
            }
            let option = matches!(
                key.as_str(),
                "children"
                    | "key"
                    | "prefetch"
                    | "replace"
                    | "scroll"
                    | "basePath"
                    | "passHref"
                    | "href"
            );
            if !option {
                match p {
                    ObjectPropertyKind::ObjectProperty(p) => {
                        self.attribute(
                            "a",
                            "",
                            &key,
                            Value::Is(&p.value),
                            n,
                            fresh,
                            code,
                            late,
                            html,
                        )?;
                    }
                    ObjectPropertyKind::MethodProperty(m) => {
                        let Some(v) = m.value.body.as_deref().and_then(returned) else {
                            return no("a getter");
                        };
                        self.attribute(
                            "a",
                            "",
                            &key,
                            Value::Getter(v),
                            n,
                            fresh,
                            code,
                            late,
                            html,
                        )?;
                    }
                    _ => return no("<Link> with a spread"),
                }
            }
        }
        // All of it is in the document, when that has it.
        if plain && self.only_server() {
            return Ok(());
        }
        let f = self.use_("link");
        code.push_str(&format!("{f}({n}, {{ {} }}, {fresh});\n", own.join(", ")));
        Ok(())
    }

    /// The code of a property of an object, as it is.
    fn property(&mut self, p: &ObjectPropertyKind<'_>) -> Fail<String> {
        let span = p.span();
        let mut r = Rewrite {
            g: self,
            edits: Vec::new(),
            failed: None,
        };
        r.visit_object_property_kind(p);
        let (edits, failed) = (r.edits, r.failed);
        match failed {
            Some(e) => Err(e),
            None => Ok(apply(self.src, span, edits)),
        }
    }

    /// Writes the props of an element; whether it has its HTML from one.
    #[allow(clippy::too_many_arguments)]
    fn props(
        &mut self,
        props: Option<&Expression<'_>>,
        tag: &str,
        n: &str,
        fresh: &str,
        code: &mut String,
        late: &mut String,
        html: &mut String,
    ) -> Fail<bool> {
        let props = match props {
            None | Some(Expression::NullLiteral(_)) => return Ok(false),
            Some(Expression::ObjectExpression(o)) => o,
            _ => return no("props known at run time"),
        };
        let mut all: Vec<(String, &Expression<'_>)> = Vec::new();
        for p in &props.properties {
            let (ObjectPropertyKind::ObjectProperty(o), Some(key)) = (p, prop_key(p)) else {
                return no("props with a spread or getter");
            };
            all.push((key, o.value.without_parentheses()));
        }
        let literal = |key: &str| {
            all.iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| match value_of_thunk(v) {
                    Expression::StringLiteral(s) => s.value.as_str(),
                    _ => None,
                })
        };
        let kind = match literal("type") {
            None => "text",
            Some(Some(t)) => t,
            Some(None) if tag == "input" => return no("an input of any type"),
            Some(None) => "",
        };
        let kind = kind.to_owned();
        let has = |key: &str| all.iter().any(|(k, _)| k == key);
        if has("onChange") && (has("onInput") || has("onClick")) {
            self.nested = true;
        }
        let field = matches!(tag, "input" | "textarea" | "select");
        // The value comes before its handler.
        let mut order: Vec<&(String, &Expression<'_>)> = all.iter().collect();
        order.sort_by_key(|(k, _)| k.starts_with("on"));
        let mut inner_html = false;
        for (key, v) in order {
            inner_html |= key == "dangerouslySetInnerHTML";
            if self.only_server() && self.scoped(v).is_some() {
                continue;
            }
            self.attribute(tag, &kind, key, Value::Is(v), n, fresh, code, late, html)?;
        }
        if tag == "input" && kind == "radio" && (has("checked") || has("onChange")) {
            let f = self.use_("radio");
            late.push_str(&format!("{f}({n});\n"));
        }
        // A field that shows a value goes back to it without a handler too.
        if field
            && !has("onChange")
            && (has("value") || has("checked"))
            && CHANGES.contains(&kind.as_str())
        {
            self.changes(tag, &kind, n, "() => {}", late)?;
        }
        Ok(inner_html)
    }

    fn changes(
        &mut self,
        tag: &str,
        kind: &str,
        n: &str,
        handler: &str,
        out: &mut String,
    ) -> Fail<()> {
        self.handlers += 1;
        let (f, of) = match (tag, kind) {
            ("select", _) | ("input", "file") => ("changes", ""),
            ("input", "checkbox" | "radio") => ("change", ", \"checked\""),
            ("input" | "textarea", k) if CHANGES.contains(&k) => ("change", ""),
            _ => return no("onChange of this element"),
        };
        let f = self.use_(f);
        out.push_str(&format!("{f}({n}, {handler}{of});\n"));
        Ok(())
    }

    /// One prop of an element: in its HTML when it is fixed, and as code.
    #[allow(clippy::too_many_arguments)]
    fn attribute(
        &mut self,
        tag: &str,
        kind: &str,
        key: &str,
        value: Value<'_, '_>,
        n: &str,
        fresh: &str,
        code: &mut String,
        late: &mut String,
        html: &mut String,
    ) -> Fail<()> {
        let v = match value {
            Value::Is(v) => value_of_thunk(v),
            Value::Getter(v) => v.without_parentheses(),
        };
        if self.fixed && !matches!(v, Expression::StringLiteral(_)) {
            return no("an attribute in a row that cannot change");
        }
        let getter = |g: &mut Self, code: &mut String| match value {
            Value::Is(v) => g.getter(v, code),
            Value::Getter(v) => Ok(format!("() => ({})", g.code(v)?)),
        };
        match key {
            "key" | "suppressHydrationWarning" => return Ok(()),
            "children" | "is" | "slot" | "muted" | "selected" => return no(key),
            "autoFocus" | "autofocus" => {
                let get = getter(self, late)?;
                let f = self.use_("focused");
                late.push_str(&format!("{f}({n}, {get});\n"));
                return Ok(());
            }
            "dangerouslySetInnerHTML" => {
                // The document has what never changes; `{}` is given for what a
                // ref sets.
                if let Value::Is(e) = value
                    && let e = match e.without_parentheses() {
                        Expression::ArrowFunctionExpression(f) => {
                            f.body.as_expression().unwrap_or(e)
                        }
                        e => e,
                    }
                    && constant_html(e)
                    && (self.only_server()
                        || matches!(e.without_parentheses(), Expression::ObjectExpression(o) if o.properties.is_empty()))
                {
                    return Ok(());
                }
                let get = getter(self, code)?;
                let f = self.use_("html");
                code.push_str(&format!("{f}({n}, {get}, {fresh});\n"));
                return Ok(());
            }
            "ref" => return self.reference(v, tag, kind, n, fresh, code, late, html),
            "value" if tag == "select" => {
                let get = getter(self, late)?;
                let f = self.use_("select");
                late.push_str(&format!("{f}({n}, {get}, false, {fresh});\n"));
                return Ok(());
            }
            "defaultValue" if tag == "select" => {
                let get = getter(self, late)?;
                let f = self.use_("select");
                late.push_str(&format!("{f}({n}, {get}, true, {fresh});\n"));
                return Ok(());
            }
            "value"
                if tag == "textarea"
                    || (tag == "input"
                        && CHANGES.contains(&kind)
                        && !matches!(kind, "checkbox" | "radio" | "file")) =>
            {
                let get = getter(self, code)?;
                let f = self.use_("value");
                code.push_str(&format!("{f}({n}, {get});\n"));
                return Ok(());
            }
            "checked" if tag == "input" && matches!(kind, "checkbox" | "radio") => {
                let get = getter(self, code)?;
                let f = self.use_("checked");
                code.push_str(&format!("{f}({n}, {get});\n"));
                return Ok(());
            }
            "defaultValue" | "defaultChecked" if matches!(tag, "input" | "textarea") => {
                match v {
                    Expression::StringLiteral(s) if key == "defaultValue" => {
                        let s = escape(s.value.as_str().unwrap_or_default());
                        if tag == "input" {
                            html.push_str(&format!(" value=\"{s}\""));
                            if !s.is_empty() && !matches!(kind, "checkbox" | "radio" | "hidden") {
                                let f = self.use_("caret");
                                code.push_str(&format!("{f}({n});\n"));
                            }
                            return Ok(());
                        }
                    }
                    Expression::BooleanLiteral(b) if key == "defaultChecked" => {
                        if b.value {
                            html.push_str(" checked=\"\"");
                        }
                        return Ok(());
                    }
                    _ => {}
                }
                let get = getter(self, code)?;
                let f = self.use_("starts");
                code.push_str(&format!("{f}({n}, {}, {get});\n", js(key)));
                return Ok(());
            }
            "defaultValue" | "defaultChecked" | "checked" => return no(key),
            "value" if tag == "select" => return no(key),
            _ => {}
        }
        if let Some(event) = key
            .strip_prefix("on")
            .filter(|e| e.starts_with(|c: char| c.is_ascii_uppercase()))
        {
            return self.event(event, tag, kind, v, n, late);
        }
        if key.to_ascii_lowercase().starts_with("on") {
            return no(key);
        }
        let name = match key {
            "className" => "class",
            "htmlFor" => "for",
            k => k,
        };
        if name.starts_with("data-krate") {
            return no(name);
        }
        let words = name.starts_with("aria-") || name.starts_with("data-");
        let fixed = match v {
            Expression::StringLiteral(s) => s.value.as_str().map(str::to_owned),
            Expression::NumericLiteral(x) => Some(self.text(x.span).to_owned()),
            Expression::BooleanLiteral(b) if words => Some(b.value.to_string()),
            Expression::BooleanLiteral(b) if b.value => Some(String::new()),
            Expression::BooleanLiteral(_) | Expression::NullLiteral(_) => return Ok(()),
            _ => None,
        };
        let url = matches!(
            name.to_ascii_lowercase().as_str(),
            "href" | "src" | "action" | "formaction" | "xlink:href"
        );
        match fixed {
            Some(s) if url && s.to_ascii_lowercase().contains("script") => {
                return no("a script URL");
            }
            // The runtime adds the base path.
            Some(s) => html.push_str(&format!(" {name}=\"{}\"", escape(&s))),
            None => {
                let get = getter(self, code)?;
                let call = match name {
                    "class" => format!("{}({n}, {get})", self.use_("cls")),
                    "style" => format!("{}({n}, {get})", self.use_("style")),
                    _ => {
                        let f = self.use_(if url {
                            "url"
                        } else if words {
                            "words"
                        } else {
                            "attr"
                        });
                        format!("{f}({n}, {}, {get})", js(name))
                    }
                };
                code.push_str(&format!("{call};\n"));
            }
        }
        Ok(())
    }

    fn event(
        &mut self,
        event: &str,
        tag: &str,
        kind: &str,
        v: &Expression<'_>,
        n: &str,
        out: &mut String,
    ) -> Fail<()> {
        let mut event = event.to_ascii_lowercase();
        let down = event.ends_with("capture") && !event.ends_with("pointercapture");
        if down {
            event.truncate(event.len() - "capture".len());
        }
        let mut handler = self.handler(v)?;
        let native = match event.as_str() {
            "doubleclick" => "dblclick",
            "focus" => "focusin",
            "blur" => "focusout",
            e => e,
        }
        .to_owned();
        if (native != event || event == "change") && self.members.contains("type") {
            let f = self.use_("typed");
            handler = format!("{f}({}, {handler})", js(&event));
        }
        if event == "change" && !down {
            return self.changes(tag, kind, n, &handler, out);
        }
        let later = if LATER_EVENTS.contains(&event.as_str()) {
            ", true"
        } else {
            ""
        };
        let f = if ROOT_EVENTS.contains(&event.as_str()) {
            if down { "capture" } else { "on" }
        } else if ELEMENT_EVENTS.contains(&event.as_str()) && !down {
            "listen"
        } else {
            return no(format!("on{event}"));
        };
        self.nested |= down;
        let f = self.use_(f);
        out.push_str(&format!("{f}({n}, {}, {handler}{later});\n", js(&native)));
        Ok(())
    }

    /// `ref`: also where the compiler puts what sets a prop late.
    #[allow(clippy::too_many_arguments)]
    fn reference(
        &mut self,
        v: &Expression<'_>,
        tag: &str,
        kind: &str,
        n: &str,
        fresh: &str,
        code: &mut String,
        late: &mut String,
        html: &mut String,
    ) -> Fail<()> {
        let call = is_call(v).and_then(|(f, c)| Some((self.names.get(f)?.as_str(), c)));
        let arg = |c: &'_ CallExpression<'_>, i: usize| c.arguments.get(i).is_some();
        match call {
            Some(("ref" | "refs", c)) => {
                for a in &c.arguments {
                    let Some(e) = a.as_expression() else {
                        return no("a ref");
                    };
                    self.reference(e, tag, kind, n, fresh, code, late, html)?;
                }
                Ok(())
            }
            Some(("selectValue", _)) => Ok(()),
            // The document has it.
            Some(("lazyHTML", _)) if self.only_server() => Ok(()),
            // And is loaded for an element that is made again.
            Some(("lazyHTML", c)) if arg(c, 0) => {
                let Some(load) = c.arguments[0].as_expression() else {
                    return no("a ref");
                };
                let load = self.code(load)?;
                let f = self.use_("lazyHTML");
                late.push_str(&format!("{f}({n}, {load});\n"));
                Ok(())
            }
            Some(("attr", c)) if arg(c, 1) => {
                let (Some(Expression::StringLiteral(name)), Some(get)) = (
                    c.arguments[0].as_expression(),
                    c.arguments[1].as_expression(),
                ) else {
                    return no("a ref");
                };
                let name = name.value.as_str().unwrap_or_default().to_owned();
                // The value of an option, which is an attribute.
                if name == "value" {
                    let v = value_of_thunk(get);
                    if let Expression::StringLiteral(s) = v {
                        let s = escape(s.value.as_str().unwrap_or_default());
                        html.push_str(&format!(" value=\"{s}\""));
                        return Ok(());
                    }
                    let get = self.getter(get, code)?;
                    let f = self.use_("attr");
                    code.push_str(&format!("{f}({n}, \"value\", {get});\n"));
                    return Ok(());
                }
                self.attribute(tag, kind, &name, Value::Is(get), n, fresh, code, late, html)
            }
            // A function needs the runtime, which is only loaded for one.
            Some(("formAction", c)) if arg(c, 0) => {
                let Some(get) = c.arguments[0].as_expression() else {
                    return no("a ref");
                };
                let get = self.getter(get, late)?;
                let next = self.units.len();
                let u = self
                    .units
                    .entry(Unit::action())
                    .or_insert_with(|| format!("u${next}"))
                    .clone();
                let f = self.use_("action");
                late.push_str(&format!("{f}({n}, {u}, {get});\n"));
                Ok(())
            }
            Some(("autoFocus", c)) if arg(c, 0) => {
                let Some(get) = c.arguments[0].as_expression() else {
                    return no("a ref");
                };
                self.attribute(
                    tag,
                    kind,
                    "autoFocus",
                    Value::Is(get),
                    n,
                    fresh,
                    code,
                    late,
                    html,
                )
            }
            Some(("innerHTML", c)) if arg(c, 0) => {
                let Some(get) = c.arguments[0].as_expression() else {
                    return no("a ref");
                };
                // The document has what never changes.
                if self.only_server()
                    && constant_html(match get.without_parentheses() {
                        Expression::ArrowFunctionExpression(f) => {
                            f.body.as_expression().unwrap_or(get)
                        }
                        e => e,
                    })
                {
                    return Ok(());
                }
                let get = self.getter(get, late)?;
                let f = self.use_("html");
                late.push_str(&format!("{f}({n}, {get}, {fresh});\n"));
                Ok(())
            }
            Some(("bindRef", c)) if arg(c, 0) => {
                let Some(get) = c.arguments[0].as_expression() else {
                    return no("a ref");
                };
                let get = self.code(get)?;
                let f = self.use_("ref");
                late.push_str(&format!("{f}({n}, 0, {get});\n"));
                Ok(())
            }
            Some((name, _)) if !SAME.iter().any(|(n, _)| *n == name) => {
                no(format!("{name} as a ref"))
            }
            _ => {
                if self.fixed {
                    return no("a ref in a row that cannot change");
                }
                let r = self.code(v)?;
                let f = self.use_("ref");
                late.push_str(&format!("{f}({n}, {r});\n"));
                Ok(())
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn inner(
        &mut self,
        children: Vec<Child<'_, '_>>,
        tag: &str,
        n: &str,
        level: &Level,
        path: &Path,
        code: &mut String,
        html: &mut String,
    ) -> Fail<()> {
        if let Some(spots) = &mut self.spots {
            if let [Child::Text(e) | Child::Getter(e)] = &children[..]
                && let Some(field) = shown(e)
            {
                spots.push(Spot {
                    html: html.len(),
                    path: self.place[..self.place.len()].to_vec(),
                    field,
                });
            } else if !children
                .iter()
                .all(|c| matches!(c, Child::Literal(_) | Child::Element(..)))
            {
                self.spots = None;
            }
        }
        if let [Child::List(c)] = &children[..]
            && let Some(code_) = self.sift(c, n)?
        {
            code.push_str(&code_);
            return Ok(());
        }
        let only = children
            .iter()
            .all(|c| is_text(c, self.carriers, self.names));
        if only && !children.iter().all(|c| matches!(c, Child::Literal(_))) {
            let get = self.joined(children, code)?;
            if self.fixed {
                let f = self.use_("fill");
                code.push_str(&format!("{f}({n}, ({get})());\n"));
            } else {
                let f = self.use_("only");
                code.push_str(&format!("{f}({n}, {get});\n"));
            }
            return Ok(());
        }
        let mut path = path.clone();
        path.push(tag.to_owned());
        let cursor = self.fresh("c");
        let mut inner = Level {
            cursor: cursor.clone(),
            before: Vec::new(),
            passed: 0,
            literal: String::new(),
            shared: false,
        };
        let mut inside = String::new();
        self.place.push(0);
        let done = self.children(children, &mut inner, &path, &mut inside, html);
        self.place.pop();
        done?;
        if !inside.is_empty() {
            let f = self.use_("into");
            code.push_str(&format!(
                "const {cursor} = {f}({}, {n});\n{inside}",
                level.cursor
            ));
        }
        Ok(())
    }

    fn handler(&mut self, v: &Expression<'_>) -> Fail<String> {
        if self.fixed {
            return no("a handler in a row that cannot change");
        }
        self.handlers += 1;
        // `dispatch(() => () => ...)`
        if self.name_of(v) == Some("dispatch")
            && let Some((_, c)) = is_call(v)
            && let Some(Argument::ArrowFunctionExpression(a)) = c.arguments.first()
            && matches!(&a.body, ArrowFunctionBody::FunctionBody(b) if b.statements.len() == 1)
                | a.body.as_expression().is_some()
            && let Some(f) = arrow_result(a)
            && matches!(
                f.without_parentheses(),
                Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
            )
        {
            return self.code(f);
        }
        self.code(v)
    }

    /// A branch: null, or a part that is declared before.
    fn branch(
        &mut self,
        e: Option<&Expression<'_>>,
        path: &Path,
        out: &mut String,
    ) -> Fail<String> {
        let Some(e) = e else {
            return Ok("null".into());
        };
        let Expression::ArrowFunctionExpression(f) = e.without_parentheses() else {
            return match e.without_parentheses() {
                Expression::NullLiteral(_) => Ok("null".into()),
                _ => no("a branch made elsewhere"),
            };
        };
        if !f.params.items.is_empty() {
            return no("a branch with parameters");
        }
        let (lead, value) = self.body(f)?;
        let mut children = Vec::new();
        self.gather(value, &mut children)?;
        if children.is_empty() && lead.is_empty() {
            return Ok("null".into());
        }
        self.made += 1;
        let made = self.function(children, path, &lead);
        self.made -= 1;
        let (html, f, _) = made?;
        let name = self.fresh("p");
        let part = self.use_("part");
        let html = js(&in_svg(path, html));
        out.push_str(&format!("const {name} = {part}({html}, {f});\n"));
        Ok(name)
    }

    /// An icon: its picture is in the document, or comes with the script.
    fn icon(&mut self, c: &CallExpression<'_>, level: &mut Level, out: &mut String) -> Fail<()> {
        let Some(Argument::ObjectExpression(o)) = c.arguments.get(1) else {
            return no("an icon");
        };
        let fixed = self.fixed_props(c.arguments.get(1).and_then(Argument::as_expression));
        if self.only_server() && fixed {
            level.passed += 1;
            level.literal.clear();
            return Ok(());
        }
        self.flush(level, false, out);
        let n = self.fresh("n");
        let server = self.only_server();
        // One with a name that changes is another element then.
        let named = icon_name(c).is_none();
        let mut code = String::new();
        if let Some(name) = icon_name(c) {
            let asset = if server { "null" } else { self.text(name) };
            let f = self.use_("icon");
            out.push_str(&format!("const {n} = {f}({}, {asset});\n", level.cursor));
        } else {
            let name = o
                .properties
                .iter()
                .find(|p| prop_key(p).as_deref() == Some("name"));
            let get = match name {
                Some(ObjectPropertyKind::ObjectProperty(p)) => self.getter(&p.value, out)?,
                Some(ObjectPropertyKind::MethodProperty(m)) => {
                    let Some(v) = m.value.body.as_deref().and_then(returned) else {
                        return no("a getter");
                    };
                    format!("() => ({})", self.code(v)?)
                }
                _ => return no("an icon without a name"),
            };
            let f = self.use_("iconNamed");
            code.push_str(&format!("{f}({}, {get}, ({n}) => {{\n", level.cursor));
        }
        for p in &o.properties {
            let Some(key) = prop_key(p) else {
                return no("an icon with a spread");
            };
            if key == "name" {
                continue;
            }
            let (get, literal) = match p {
                ObjectPropertyKind::ObjectProperty(p) => {
                    (self.getter(&p.value, out)?, plain(&p.value))
                }
                ObjectPropertyKind::MethodProperty(m) => {
                    let Some(v) = m.value.body.as_deref().and_then(returned) else {
                        return no("a getter");
                    };
                    (format!("() => ({})", self.code(v)?), false)
                }
                _ => return no("an icon with a spread"),
            };
            if key == "children" || (literal && server && !named) {
                continue;
            }
            if key.starts_with("on") || key == "ref" || key == "style" {
                return no(format!("{key} of an icon"));
            }
            let names: &[&str] = match key.as_str() {
                "size" => &["width", "height"],
                "className" => &["class"],
                k => &[k],
            };
            for name in names {
                let f = self.use_(if name.starts_with("aria-") || name.starts_with("data-") {
                    "words"
                } else {
                    "attr"
                });
                code.push_str(&format!("{f}({n}, {}, {get});\n", js(name)));
            }
        }
        if named {
            code.push_str("});\n");
        }
        out.push_str(&code);
        Ok(())
    }

    /// The part that statements return, as an expression.
    fn returns(&mut self, all: &[&Statement<'_>], path: &Path, out: &mut String) -> Fail<String> {
        fn given<'p, 'a>(s: &'p Statement<'a>) -> Option<Option<&'p Expression<'a>>> {
            match s {
                Statement::ReturnStatement(r) => Some(r.argument.as_ref()),
                Statement::BlockStatement(b) => match &b.body[..] {
                    [s] => given(s),
                    _ => None,
                },
                _ => None,
            }
        }
        match all {
            [] => Ok("null".into()),
            [Statement::IfStatement(s), rest @ ..] => {
                let Some(then) = given(&s.consequent) else {
                    return no("markup in code that runs again");
                };
                let test = self.code(&s.test)?;
                let a = self.returned_part(then, path, out)?;
                // What an `else` does not return goes on after it.
                let after: Vec<&Statement<'_>> =
                    s.alternate.iter().chain(rest.iter().copied()).collect();
                let b = self.returns(&after, path, out)?;
                Ok(format!("(({test}) ? {a} : {b})"))
            }
            [s, ..] => match given(s) {
                Some(e) => self.returned_part(e, path, out),
                None => no("markup in code that runs again"),
            },
        }
    }

    fn returned_part(
        &mut self,
        e: Option<&Expression<'_>>,
        path: &Path,
        out: &mut String,
    ) -> Fail<String> {
        let Some(e) = e else {
            return Ok("null".into());
        };
        let mut children = Vec::new();
        self.gather(e, &mut children)?;
        if children.is_empty() {
            return Ok("null".into());
        }
        self.made += 1;
        let made = self.function(children, path, &[]);
        self.made -= 1;
        let (html, f, _) = made?;
        let name = self.fresh("p");
        let part = self.use_("part");
        out.push_str(&format!(
            "const {name} = {part}({}, {f});\n",
            js(&in_svg(path, html))
        ));
        Ok(name)
    }

    /// The statements of an arrow function, and what it returns.
    fn body<'p, 'a>(
        &mut self,
        f: &'p ArrowFunctionExpression<'a>,
    ) -> Fail<(Vec<String>, &'p Expression<'a>)> {
        let Some(value) = arrow_result(f) else {
            return no("markup with more than one return");
        };
        let mut lead = Vec::new();
        if let ArrowFunctionBody::FunctionBody(b) = &f.body {
            for s in &b.statements[..b.statements.len() - 1] {
                lead.push(self.statement(s)? + "\n");
            }
        }
        Ok((lead, value))
    }

    fn region(
        &mut self,
        c: &CallExpression<'_>,
        level: &Level,
        path: &Path,
        out: &mut String,
    ) -> Fail<()> {
        if self.fixed {
            return no("a condition in a row that cannot change");
        }
        let name = match &c.callee {
            Expression::Identifier(id) => self.names[id.name.as_str()].clone(),
            _ => return no("a call"),
        };
        let arg = |i: usize| c.arguments.get(i).and_then(Argument::as_expression);
        let Some(test) = arg(0) else {
            return no("a condition");
        };
        let test = self.value_of(test)?;
        let a = self.branch(arg(1), path, out)?;
        let get = match name.as_str() {
            "cond" => {
                let b = self.branch(arg(2), path, out)?;
                format!("{test} ? {a} : {b}")
            }
            "and" => format!("{test} && {a}"),
            "or" => format!("{test} || {a}"),
            _ => format!("{test} ?? {a}"),
        };
        let f = self.use_("region");
        out.push_str(&format!("{f}({}, () => {get});\n", level.cursor));
        Ok(())
    }

    fn list(
        &mut self,
        c: &CallExpression<'_>,
        level: &Level,
        path: &Path,
        out: &mut String,
    ) -> Fail<()> {
        if self.fixed {
            return no("a list in a row that cannot change");
        }
        let arg = |i: usize| c.arguments.get(i).and_then(Argument::as_expression);
        let (Some(items), Some(key), Some(Expression::ArrowFunctionExpression(row))) =
            (arg(0), arg(1), arg(2))
        else {
            return no("rows made elsewhere");
        };
        if !matches!(arg(3), Some(Expression::NumericLiteral(n)) if n.value == 1.0) {
            return no("rows made elsewhere");
        }
        let mut params = Vec::new();
        for p in &row.params.items {
            let BindingPattern::BindingIdentifier(id) = &p.pattern else {
                return no("a row's parameters");
            };
            params.push(id.name.to_string());
        }
        let still = !matches!(key, Expression::NullLiteral(_))
            && params.len() < 2
            && self.never_changes(items, row, &params);
        let (lead, value) = self.body(row)?;
        let items = self.code(items)?;
        let key = self.code(key)?;
        let mut children = Vec::new();
        self.gather(value, &mut children)?;
        let saved = (self.count, self.used.clone());
        self.fixed = still && lead.is_empty();
        self.made += 1;
        let mut made = self.function(children, path, &[]);
        let mut helper = "pick";
        if !self.fixed || made.is_err() {
            self.fixed = false;
            (self.count, self.used) = saved;
            helper = "list";
            let mut children = Vec::new();
            self.gather(value, &mut children)?;
            made = self.function(children, path, &[]);
        }
        self.made -= 1;
        self.fixed = false;
        let (html, f, single) = made?;
        let helper = if single { helper } else { "lists" };
        let params = params.join(", ");
        let f = if lead.is_empty() {
            format!("({params}) => {f}")
        } else {
            format!("({params}) => {{\n{}return {f};\n}}", lead.concat())
        };
        let list = self.use_(helper);
        out.push_str(&format!(
            "{list}({}, {items}, {key}, {}, {f});\n",
            level.cursor,
            js(&in_svg(path, html))
        ));
        Ok(())
    }

    /// The list of an element that has nothing else, when the document shows
    /// all of a constant array: its items are read from the rows.
    fn sift(&mut self, c: &CallExpression<'_>, n: &str) -> Fail<Option<String>> {
        let arg = |i: usize| c.arguments.get(i).and_then(Argument::as_expression);
        let (
            Some(Expression::ArrowFunctionExpression(items)),
            Some(Expression::ArrowFunctionExpression(_)),
            Some(Expression::ArrowFunctionExpression(row)),
        ) = (arg(0), arg(1), arg(2))
        else {
            return Ok(None);
        };
        let Some(value) = row.body.as_expression() else {
            return Ok(None);
        };
        let params: Vec<String> = row
            .params
            .items
            .iter()
            .filter_map(|p| match &p.pattern {
                BindingPattern::BindingIdentifier(id) => Some(id.name.to_string()),
                _ => None,
            })
            .collect();
        let Some(array) = items.body.as_expression().and_then(source_of) else {
            return Ok(None);
        };
        if self.made > 0
            || self.fixed
            || params.len() != 1
            || row.params.items.len() != 1
            || !self.items.contains_key(array)
            || !self.never_changes(arg(0).expect("items"), row, &params)
        {
            return Ok(None);
        }
        // The row's HTML, and where it shows what.
        let mut children = Vec::new();
        self.gather(value, &mut children)?;
        let saved = (self.count, self.used.clone());
        let place = std::mem::take(&mut self.place);
        self.fixed = true;
        self.spots = Some(Vec::new());
        let made = self.function(children, &Vec::new(), &[]);
        self.fixed = false;
        self.place = place;
        let spots = self.spots.take();
        (self.count, self.used) = saved;
        let (Ok((html, _, true)), Some(spots)) = (made, spots) else {
            return Ok(None);
        };
        let all = &self.items[array];
        let Some(rows) = rows_of(all, &html, &spots) else {
            return Ok(None);
        };
        let read = |s: &Spot| {
            let path: String = s.path.iter().map(|i| format!(".children[{i}]")).collect();
            format!("r{path}.textContent")
        };
        let read = match &all[0] {
            Item::Text(_) => read(&spots[0]),
            Item::Fields(f) => {
                let fields: Vec<String> = f
                    .iter()
                    .filter_map(|(name, _, number)| {
                        let s = spots.iter().find(|s| s.field.as_ref() == Some(name))?;
                        let sign = if *number { "+" } else { "" };
                        Some(format!("{}: {sign}{}", js(name), read(s)))
                    })
                    .collect();
                format!("({{ {} }})", fields.join(", "))
            }
        };
        let array = array.to_owned();
        let Some(items) = items.body.as_expression() else {
            return Ok(None);
        };
        let items = self.code(items)?;
        self.reads.push(rows);
        let f = self.use_("sift");
        let out = format!("{f}({n}, (r) => {read}, ({array}) => {items});\n");
        self.dropped.insert(array);
        Ok(Some(out))
    }

    /// Whether the items are some of a constant array's, and a row depends on
    /// nothing else.
    fn never_changes(
        &self,
        items: &Expression<'_>,
        row: &ArrowFunctionExpression<'_>,
        params: &[String],
    ) -> bool {
        let Expression::ArrowFunctionExpression(get) = items.without_parentheses() else {
            return false;
        };
        let Some(mut of) = get
            .body
            .as_expression()
            .map(Expression::without_parentheses)
        else {
            return false;
        };
        loop {
            match of {
                Expression::Identifier(id) if self.constants.contains(id.name.as_str()) => break,
                Expression::CallExpression(c) => match &c.callee {
                    Expression::StaticMemberExpression(m)
                        if matches!(
                            m.property.name.as_str(),
                            "filter" | "slice" | "toSorted" | "toReversed"
                        ) =>
                    {
                        of = m.object.without_parentheses();
                    }
                    _ => return false,
                },
                _ => return false,
            }
        }
        struct Names<'n> {
            ok: bool,
            may: &'n dyn Fn(&str) -> bool,
        }
        impl<'a> Visit<'a> for Names<'_> {
            fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
                self.ok &= (self.may)(id.name.as_str());
            }
        }
        let may = |n: &str| {
            params.iter().any(|p| p == n)
                || self.constants.contains(n)
                || self
                    .names
                    .get(n)
                    .is_some_and(|n| matches!(n.as_str(), "h" | "dyn" | "root"))
                || matches!(n, "String" | "Number" | "Math")
        };
        let mut names = Names {
            ok: true,
            may: &may,
        };
        names.visit_arrow_function_expression(row);
        names.ok
    }
}

/// The array that a chain of calls starts with.
fn source_of<'p>(e: &'p Expression<'_>) -> Option<&'p str> {
    match e.without_parentheses() {
        Expression::Identifier(id) => Some(id.name.as_str()),
        Expression::CallExpression(c) => match &c.callee {
            Expression::StaticMemberExpression(m) => source_of(&m.object),
            _ => None,
        },
        _ => None,
    }
}

/// What of its item a row's text is: `item()` (None) or `item().field`.
fn shown(e: &Expression<'_>) -> Option<Option<String>> {
    let Expression::ArrowFunctionExpression(f) = e.without_parentheses() else {
        return None;
    };
    let item = |e: &Expression<'_>| is_call(e).is_some_and(|(_, c)| c.arguments.is_empty());
    match f.body.as_expression()?.without_parentheses() {
        Expression::StaticMemberExpression(m) if item(&m.object) => {
            Some(Some(m.property.name.to_string()))
        }
        e if item(e) => Some(None),
        _ => None,
    }
}

/// The HTML of the rows for all items, when it has every value of them as a
/// text that reads back the same.
fn rows_of(all: &[Item], html: &str, spots: &[Spot]) -> Option<String> {
    let mut seen = BTreeSet::new();
    let mut out = String::new();
    for item in all {
        let value = |field: &Option<String>| match (item, field) {
            (Item::Text(s), None) => Some(s.as_str()),
            (Item::Fields(f), Some(n)) => {
                f.iter().find(|(k, ..)| k == n).map(|(_, v, _)| v.as_str())
            }
            _ => None,
        };
        if let Item::Fields(f) = item
            && !f
                .iter()
                .all(|(k, ..)| spots.iter().any(|s| s.field.as_ref() == Some(k)))
        {
            return None;
        }
        // Strings find their row by what they are.
        if let Item::Text(s) = item
            && !seen.insert(s)
        {
            return None;
        }
        let mut at = 0;
        for s in spots {
            let v = value(&s.field)?;
            let same = !v.is_empty()
                && v.split(' ').all(|w| !w.is_empty())
                && !v.contains(['&', '<', '>', '"', '\'', '\n', '\t', '\r', '\u{a0}']);
            if !same {
                return None;
            }
            out.push_str(&html[at..s.html]);
            out.push_str(v);
            at = s.html;
        }
        out.push_str(&html[at..]);
    }
    (!spots.is_empty() && !all.is_empty()).then_some(out)
}

/// The items of the constant arrays that are mentioned once: in their list.
fn items_of(
    program: &Program<'_>,
    constants: &BTreeSet<String>,
    scan: &Scan,
) -> BTreeMap<String, Vec<Item>> {
    let text = |e: &Expression<'_>| match e.without_parentheses() {
        Expression::StringLiteral(s) => Some((s.value.as_str()?.to_owned(), false)),
        Expression::NumericLiteral(n) if n.value.fract() == 0.0 && n.value.abs() < 1e15 => {
            Some((format!("{}", n.value as i64), true))
        }
        _ => None,
    };
    let item = |e: &Expression<'_>| match e.without_parentheses() {
        Expression::StringLiteral(s) => Some(Item::Text(s.value.as_str()?.to_owned())),
        Expression::ObjectExpression(o) => o
            .properties
            .iter()
            .map(|p| match p {
                ObjectPropertyKind::ObjectProperty(p) => {
                    let (v, number) = text(&p.value)?;
                    Some((p.key.static_name()?.as_str()?.to_owned(), v, number))
                }
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(Item::Fields),
        _ => None,
    };
    let shape = |i: &Item| match i {
        Item::Text(_) => Vec::new(),
        Item::Fields(f) => f.iter().map(|(k, _, n)| (k.clone(), *n)).collect(),
    };
    let mut out = BTreeMap::new();
    for s in &program.body {
        let Statement::VariableDeclaration(v) = s else {
            continue;
        };
        let [d] = &v.declarations[..] else { continue };
        let (BindingPattern::BindingIdentifier(id), Some(Expression::ArrayExpression(a))) =
            (&d.id, &d.init)
        else {
            continue;
        };
        if !constants.contains(id.name.as_str()) || scan.mentions.get(id.name.as_str()) != Some(&1)
        {
            continue;
        }
        let all: Option<Vec<Item>> = a
            .elements
            .iter()
            .map(|e| e.as_expression().and_then(item))
            .collect();
        if let Some(all) = all
            && let Some(first) = all.first().map(shape)
            && all.iter().all(|i| shape(i) == first)
        {
            out.insert(id.name.to_string(), all);
        }
    }
    out
}

/// What each function and variable of a module reads when a render reaches it:
/// other names, and what differs between the server and the browser.
struct Reads<'n> {
    names: &'n FxHashMap<String, String>,
    at: Vec<String>,
    /// By name; what a top-level statement declares inside has that name and
    /// the statement's.
    refs: BTreeMap<String, BTreeSet<String>>,
    acts: u32,
    /// How many functions of a component are around: what one of them does
    /// only matters when a render reaches it, and then counts as its own.
    inner: u32,
    /// The statement, and the names it declares inside.
    within: String,
    locals: BTreeSet<String>,
}

impl<'n> Reads<'n> {
    fn of(program: &Program<'_>, names: &'n FxHashMap<String, String>) -> Self {
        let mut out = Reads {
            names,
            at: Vec::new(),
            refs: BTreeMap::new(),
            acts: 0,
            inner: 0,
            within: String::new(),
            locals: BTreeSet::new(),
        };
        for (i, s) in program.body.iter().enumerate() {
            let mut all = Names::default();
            all.visit_statement(s);
            let mut top = Names::default();
            match s {
                Statement::VariableDeclaration(v) => {
                    for d in &v.declarations {
                        top.visit_binding_pattern(&d.id);
                    }
                }
                Statement::FunctionDeclaration(f) => {
                    top.0.extend(f.id.iter().map(|i| i.name.to_string()))
                }
                Statement::ExportDeclaration(e) => match &e.declaration {
                    Declaration::VariableDeclaration(v) => {
                        for d in &v.declarations {
                            top.visit_binding_pattern(&d.id);
                        }
                    }
                    Declaration::FunctionDeclaration(f) => {
                        top.0.extend(f.id.iter().map(|i| i.name.to_string()));
                    }
                    _ => {}
                },
                Statement::ExportDefaultDeclaration(d) => {
                    if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &d.declaration {
                        top.0.extend(f.id.iter().map(|i| i.name.to_string()));
                    }
                }
                _ => {}
            }
            out.within = i.to_string();
            out.locals = all.0.into_iter().filter(|n| !top.0.contains(n)).collect();
            out.visit_statement(s);
        }
        out
    }

    /// A name as it is in `refs`.
    fn name(&self, n: &str) -> String {
        if self.locals.contains(n) {
            format!("{}:{n}", self.within)
        } else {
            n.to_owned()
        }
    }

    fn add(&mut self, name: &str) {
        let name = self.name(name);
        let at = self.at.last().cloned().unwrap_or_default();
        self.refs.entry(at).or_default().insert(name);
    }

    /// What of `names` a render of `of` reaches.
    fn finds(&self, of: &str, names: &dyn Fn(&str) -> bool) -> Option<String> {
        let mut seen = BTreeSet::new();
        let mut queue = vec![of.to_owned()];
        while let Some(n) = queue.pop() {
            for r in self.refs.get(&n).into_iter().flatten() {
                if !self.refs.contains_key(r) && !r.contains(':') && names(r) {
                    return Some(r.clone());
                }
                if seen.insert(r.clone()) {
                    queue.push(r.clone());
                }
            }
        }
        None
    }
}

impl<'a> Visit<'a> for Reads<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.add(id.name.as_str());
    }
    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        if matches!(&m.object, Expression::Identifier(o) if o.name == "Math")
            && m.property.name == "random"
        {
            self.add("Math.random");
        }
        walk::walk_static_member_expression(self, m);
    }
    // Handlers and effects run later.
    fn visit_object_property(&mut self, p: &ObjectProperty<'a>) {
        let handler = p
            .key
            .static_name()
            .is_some_and(|n| n.as_str().is_some_and(|n| n.starts_with("on")));
        if !handler {
            walk::walk_object_property(self, p);
        }
    }
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        let name = match &c.callee {
            Expression::Identifier(id) => self.names.get(id.name.as_str()),
            _ => None,
        };
        let from = match name.map(String::as_str) {
            Some(
                "dispatch" | "onMount" | "onCleanup" | "callbackDeps" | "createEffect" | "ref",
            ) => {
                return;
            }
            Some("createEffectDeps") => 1,
            // A component that is rendered answers for itself.
            Some("el")
                if c.arguments
                    .first()
                    .is_some_and(|a| component_of_arg(a).is_some()) =>
            {
                1
            }
            _ => {
                walk::walk_call_expression(self, c);
                return;
            }
        };
        for a in c.arguments.iter().skip(from) {
            self.visit_argument(a);
        }
    }
    // A variable has what it starts with, and matters where it is read.
    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        let mut names = Names::default();
        names.visit_binding_pattern(&d.id);
        let names: Vec<String> = names.0.iter().map(|n| self.name(n)).collect();
        for n in &names {
            self.refs.entry(n.clone()).or_default();
        }
        let Some(first) = names.first() else { return };
        let inner = u32::from(
            !self.at.is_empty()
                && matches!(
                    d.init.as_ref().map(Expression::without_parentheses),
                    Some(
                        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
                    )
                ),
        );
        self.inner += inner;
        self.at.push(first.clone());
        walk::walk_variable_declarator(self, d);
        self.at.pop();
        self.inner -= inner;
        for n in names.iter().skip(1) {
            self.refs
                .entry(n.clone())
                .or_default()
                .insert(first.clone());
        }
    }
    // What a statement does, it can do to all it mentions.
    fn visit_expression_statement(&mut self, s: &ExpressionStatement<'a>) {
        self.acts += 1;
        let name = format!("\0{}", self.acts);
        self.at.push(name.clone());
        self.refs.entry(name.clone()).or_default();
        walk::walk_expression_statement(self, s);
        self.at.pop();
        if self.inner > 0 {
            self.add(&name);
            return;
        }
        let all = self.refs.get(&name).cloned().unwrap_or_default();
        let inside = format!("{}:", self.within);
        for n in all.into_iter().filter(|n| n.starts_with(&inside)) {
            self.refs.entry(n).or_default().insert(name.clone());
        }
    }
    fn visit_function(
        &mut self,
        f: &oxc_ast::ast::Function<'a>,
        flags: oxc_syntax::scope::ScopeFlags,
    ) {
        let name = f.id.as_ref().map(|i| self.name(i.name.as_str()));
        let name = name.or_else(|| self.at.is_empty().then(|| "default".to_owned()));
        let inner = u32::from(f.id.is_some() && !self.at.is_empty());
        self.inner += inner;
        if let Some(name) = &name {
            self.at.push(name.clone());
            self.refs.entry(name.clone()).or_default();
        }
        walk::walk_function(self, f, flags);
        if name.is_some() {
            self.at.pop();
        }
        self.inner -= inner;
    }
}

/// What a value may be: markup, or what some names stand for.
struct Holds<'n> {
    names: &'n FxHashMap<String, String>,
    markup: bool,
    of: BTreeSet<String>,
}

impl<'n> Holds<'n> {
    fn of(e: &Expression<'_>, names: &'n FxHashMap<String, String>) -> Self {
        let mut h = Holds {
            names,
            markup: false,
            of: BTreeSet::new(),
        };
        h.visit_expression(e);
        h
    }
}

impl<'a> Visit<'a> for Holds<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.of.insert(id.name.to_string());
    }
    // `a.b` is what some `b` was given.
    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        self.of.insert(format!(".{}", m.property.name));
    }
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        match &c.callee {
            Expression::Identifier(f) => match self.names.get(f.name.as_str()) {
                Some(n) if MARKUP.contains(&n.as_str()) => {
                    self.markup = true;
                    return;
                }
                Some(_) => {}
                None => {
                    self.of.insert(f.name.to_string());
                }
            },
            Expression::StaticMemberExpression(m) => {
                self.of.insert(format!(".{}", m.property.name));
                self.visit_expression(&m.object);
            }
            e => self.visit_expression(e),
        }
        self.visit_arguments(&c.arguments);
    }
    fn visit_conditional_expression(&mut self, c: &ConditionalExpression<'a>) {
        self.visit_expression(&c.consequent);
        self.visit_expression(&c.alternate);
    }
    // These give text, numbers and booleans; the values of an object have
    // names of their own.
    fn visit_binary_expression(&mut self, _: &BinaryExpression<'a>) {}
    fn visit_unary_expression(&mut self, _: &UnaryExpression<'a>) {}
    fn visit_template_literal(&mut self, _: &TemplateLiteral<'a>) {}
    fn visit_object_expression(&mut self, _: &ObjectExpression<'a>) {}
    // A function is what it returns.
    fn visit_function_body(&mut self, b: &FunctionBody<'a>) {
        struct Returned<'h, 'n>(&'h mut Holds<'n>);
        impl<'a> Visit<'a> for Returned<'_, '_> {
            fn visit_return_statement(&mut self, r: &ReturnStatement<'a>) {
                if let Some(e) = &r.argument {
                    self.0.visit_expression(e);
                }
            }
            fn visit_expression(&mut self, _: &Expression<'a>) {}
            fn visit_function(
                &mut self,
                _: &oxc_ast::ast::Function<'a>,
                _: oxc_syntax::scope::ScopeFlags,
            ) {
            }
        }
        let mut r = Returned(self);
        walk::walk_function_body(&mut r, b);
    }
}

/// The names of props and variables that hold markup in some code: from what
/// is given to them, also under another name.
///
/// A prop is `.name` in all modules, and a variable is `name` in its own. In
/// between, `#name` is what modules export, and `@name:0` the first parameter
/// of a function that others call.
fn carriers<'c>(
    codes: impl Iterator<Item = (&'c str, &'c str)>,
) -> BTreeMap<String, BTreeSet<String>> {
    struct V<'n> {
        names: &'n FxHashMap<String, String>,
        /// The parameters of functions, by the name of those.
        params: FxHashMap<String, Vec<Vec<String>>>,
        sure: BTreeSet<String>,
        from: Vec<(String, BTreeSet<String>)>,
        /// The module, before its variables.
        at: usize,
        /// The names of imports in their modules.
        imported: FxHashMap<String, String>,
    }
    impl V<'_> {
        fn key(&self, name: &str) -> String {
            if name.starts_with(['.', '#', '@']) {
                name.to_owned()
            } else {
                format!("{}:{name}", self.at)
            }
        }
        fn link(&mut self, to: &str, of: String) {
            let (to, of) = (self.key(to), self.key(&of));
            self.from.push((to, BTreeSet::from([of])));
        }
        /// The parameters of a function that others have under a name.
        fn called(&mut self, name: &str, params: &[Vec<String>]) {
            for (i, names) in params.iter().enumerate() {
                for n in names {
                    self.link(n, format!("@{name}:{i}"));
                }
            }
        }
        fn calls(&mut self, name: &str, args: &[Holds<'_>]) {
            for (i, h) in args.iter().enumerate() {
                self.give(&format!("@{name}:{i}"), h);
            }
        }
        fn give(&mut self, name: &str, h: &Holds<'_>) {
            let name = self.key(name);
            if h.markup {
                self.sure.insert(name);
            } else if !h.of.is_empty() {
                let of = h.of.iter().map(|n| self.key(n)).collect();
                self.from.push((name, of));
            }
        }
        fn given(&mut self, name: &str, e: &Expression<'_>) {
            let h = Holds::of(e, self.names);
            self.give(name, &h);
        }
        fn pattern(&mut self, p: &BindingPattern<'_>, h: &Holds<'_>) {
            let mut names = Names::default();
            names.visit_binding_pattern(p);
            for n in names.0 {
                self.give(&n, h);
            }
        }
        fn body(&mut self, name: &str, b: &FunctionBody<'_>) {
            let mut h = Holds {
                names: self.names,
                markup: false,
                of: BTreeSet::new(),
            };
            h.visit_function_body(b);
            self.give(name, &h);
        }
    }
    fn names_of(p: &FormalParameters<'_>) -> Vec<Vec<String>> {
        p.items
            .iter()
            .map(|p| {
                let mut names = Names::default();
                names.visit_binding_pattern(&p.pattern);
                names.0
            })
            .collect()
    }
    /// The parameters of the functions that have a name.
    struct Functions(FxHashMap<String, Vec<Vec<String>>>);
    impl<'a> Visit<'a> for Functions {
        fn visit_function(
            &mut self,
            f: &oxc_ast::ast::Function<'a>,
            flags: oxc_syntax::scope::ScopeFlags,
        ) {
            if let Some(id) = &f.id {
                self.0.insert(id.name.to_string(), names_of(&f.params));
            }
            walk::walk_function(self, f, flags);
        }
        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            if let BindingPattern::BindingIdentifier(id) = &d.id
                && let Some(Expression::ArrowFunctionExpression(f)) = &d.init
            {
                self.0.insert(id.name.to_string(), names_of(&f.params));
            }
            // `const [value, setValue] = ...`
            if let BindingPattern::ArrayPattern(a) = &d.id
                && let [get, set] = &a.elements[..]
            {
                let (mut value, mut setter) = (Names::default(), Names::default());
                value.visit_array_pattern_element(get);
                setter.visit_array_pattern_element(set);
                for s in setter.0 {
                    self.0.insert(s, vec![value.0.clone()]);
                }
            }
            walk::walk_variable_declarator(self, d);
        }
    }
    impl<'a> Visit<'a> for V<'_> {
        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            if let Some(e) = &d.init {
                let h = Holds::of(e, self.names);
                self.pattern(&d.id, &h);
            }
            walk::walk_variable_declarator(self, d);
        }
        // `{ icon: Icon }` and `{ icon = markup }`
        fn visit_binding_property(&mut self, p: &BindingProperty<'a>) {
            if let Some(key) = p
                .key
                .static_name()
                .and_then(|n| n.as_str().map(str::to_owned))
            {
                let h = Holds {
                    names: self.names,
                    markup: false,
                    of: BTreeSet::from([format!(".{key}")]),
                };
                self.pattern(&p.value, &h);
            }
            walk::walk_binding_property(self, p);
        }
        // `function Layout(children)`
        fn visit_formal_parameters(&mut self, p: &FormalParameters<'a>) {
            let first = p.items.first().map(|p| &p.pattern);
            if matches!(first, Some(BindingPattern::BindingIdentifier(id)) if id.name == "children")
            {
                self.link("children", ".children".to_owned());
            }
            walk::walk_formal_parameters(self, p);
        }
        fn visit_assignment_pattern(&mut self, p: &AssignmentPattern<'a>) {
            let h = Holds::of(&p.right, self.names);
            self.pattern(&p.left, &h);
            walk::walk_assignment_pattern(self, p);
        }
        fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
            match &a.left {
                AssignmentTarget::AssignmentTargetIdentifier(id) => {
                    self.given(id.name.as_str(), &a.right);
                }
                AssignmentTarget::StaticMemberExpression(m) => {
                    self.given(&format!(".{}", m.property.name), &a.right);
                }
                // `rows[i] = markup`
                AssignmentTarget::ComputedMemberExpression(m) => {
                    let h = Holds::of(&a.right, self.names);
                    for n in Holds::of(&m.object, self.names).of {
                        self.give(&n, &h);
                    }
                }
                _ => {}
            }
            walk::walk_assignment_expression(self, a);
        }
        fn visit_object_property(&mut self, p: &ObjectProperty<'a>) {
            if let Some(n) = p
                .key
                .static_name()
                .and_then(|n| n.as_str().map(str::to_owned))
            {
                self.given(&format!(".{n}"), &p.value);
                if let Expression::ArrowFunctionExpression(f) = p.value.without_parentheses() {
                    self.called(&n, &names_of(&f.params));
                }
            }
            walk::walk_object_property(self, p);
        }
        // `get icon() { return once(this, "icon", () => markup); }`
        fn visit_object_property_kind(&mut self, p: &ObjectPropertyKind<'a>) {
            if let (ObjectPropertyKind::MethodProperty(m), Some(n)) = (p, prop_key(p))
                && let Some(b) = m.value.body.as_deref()
            {
                self.body(&format!(".{n}"), b);
                self.called(&n, &names_of(&m.value.params));
            }
            walk::walk_object_property_kind(self, p);
        }
        fn visit_function(
            &mut self,
            f: &oxc_ast::ast::Function<'a>,
            flags: oxc_syntax::scope::ScopeFlags,
        ) {
            if let (Some(id), Some(b)) = (&f.id, f.body.as_deref()) {
                self.body(id.name.as_str(), b);
            }
            walk::walk_function(self, f, flags);
        }
        fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
            let args: Vec<Holds<'_>> = c
                .arguments
                .iter()
                .filter_map(Argument::as_expression)
                .map(|e| Holds::of(e, self.names))
                .collect();
            match &c.callee {
                Expression::Identifier(f) => {
                    if let Some(params) = self.params.get(f.name.as_str()).cloned() {
                        for (names, h) in params.iter().zip(&args) {
                            for n in names {
                                self.give(n, h);
                            }
                        }
                    } else {
                        let name = self.imported.get(f.name.as_str()).cloned();
                        self.calls(&name.unwrap_or_else(|| f.name.to_string()), &args);
                    }
                }
                // `rows.push(markup)`
                Expression::StaticMemberExpression(m)
                    if matches!(
                        m.property.name.as_str(),
                        "push" | "unshift" | "splice" | "set" | "add" | "fill"
                    ) =>
                {
                    for n in Holds::of(&m.object, self.names).of {
                        for h in &args {
                            self.give(&n, h);
                        }
                    }
                }
                Expression::StaticMemberExpression(m) => {
                    self.calls(m.property.name.as_str(), &args);
                }
                _ => {}
            }
            // `icons.map((icon) => ...)`, `list(icons, (icon) => ...)`
            for (i, a) in c.arguments.iter().enumerate() {
                let Some(Expression::ArrowFunctionExpression(f)) = a.as_expression() else {
                    continue;
                };
                for names in names_of(&f.params) {
                    for n in names {
                        if let Expression::StaticMemberExpression(m) = &c.callee {
                            self.given(&n, &m.object);
                        }
                        for (_, h) in args.iter().enumerate().filter(|(k, _)| *k != i) {
                            self.give(&n, h);
                        }
                    }
                }
            }
            walk::walk_call_expression(self, c);
        }
    }
    let mut sure = BTreeSet::from([".children".to_owned()]);
    let mut from = Vec::new();
    let mut paths = Vec::new();
    for (at, (path, code)) in codes.enumerate() {
        paths.push(path);
        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
        let names = runtime_names(&ret.program);
        let mut functions = Functions(FxHashMap::default());
        functions.visit_program(&ret.program);
        let mut imported = FxHashMap::default();
        for s in &ret.program.body {
            if let Statement::ImportDeclaration(d) = s {
                for s in d.specifiers.iter().flatten() {
                    let name = match s {
                        ImportDeclarationSpecifier::ImportSpecifier(s) => {
                            s.imported.name().to_string()
                        }
                        _ => "default".to_owned(),
                    };
                    imported.insert(s.local().name.to_string(), name);
                }
            }
        }
        let top = Top::of(&ret.program, &names, &mut Scan::default());
        let mut v = V {
            names: &names,
            params: functions.0,
            sure: BTreeSet::new(),
            from: Vec::new(),
            at,
            imported: imported.clone(),
        };
        v.visit_program(&ret.program);
        for (local, name) in imported {
            v.link(&local, format!("#{name}"));
        }
        for (name, local) in &top.exported {
            v.link(&format!("#{name}"), local.clone());
            if let Some(params) = v.params.get(local).cloned() {
                v.called(name, &params);
            }
        }
        sure.extend(v.sure);
        from.extend(v.from);
    }
    loop {
        let before = sure.len();
        for (name, of) in &from {
            if !sure.contains(name) && of.iter().any(|n| sure.contains(n)) {
                sure.insert(name.clone());
            }
        }
        if sure.len() == before {
            break;
        }
    }
    let props: BTreeSet<String> = sure
        .iter()
        .filter(|n| n.starts_with('.'))
        .cloned()
        .collect();
    let mut out: BTreeMap<String, BTreeSet<String>> = paths
        .iter()
        .map(|p| ((*p).to_owned(), props.clone()))
        .collect();
    for n in &sure {
        if let Some((at, name)) = n.split_once(':')
            && let Ok(at) = at.parse::<usize>()
            && let Some(all) = out.get_mut(paths[at])
        {
            all.insert(name.to_owned());
        }
    }
    out
}

/// The names a module exports that read what differs in the browser, also
/// those it passes on. What it imports for itself is checked with it.
fn unstable_in(site: &Site<'_>, importer: &str, specifier: &str) -> BTreeSet<String> {
    let sources = site.sources;
    let Some(path) = sources.resolve(importer, specifier) else {
        return BTreeSet::new();
    };
    if let Some(known) = site.unstable.borrow().get(&path) {
        return known.clone();
    }
    // For those that import each other.
    site.unstable
        .borrow_mut()
        .insert(path.clone(), BTreeSet::new());
    let found = match sources.code(&path) {
        Ok(Some(code)) if !sources.stable(&path) => unstable_of(site, &path, code),
        _ => BTreeSet::new(),
    };
    site.unstable.borrow_mut().insert(path, found.clone());
    found
}

fn unstable_of(site: &Site<'_>, path: &str, code: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
    let names = runtime_names(&ret.program);
    let reads = Reads::of(&ret.program, &names);
    let from = |source: &StringLiteral<'_>| {
        unstable_in(site, path, source.value.as_str().unwrap_or_default())
    };
    let mut imported = BTreeSet::new();
    for s in &ret.program.body {
        match s {
            Statement::ImportDeclaration(d) => {
                let differs = from(&d.source);
                for s in d.specifiers.iter().flatten() {
                    let name = match s {
                        ImportDeclarationSpecifier::ImportSpecifier(s) => {
                            s.imported.name().to_string()
                        }
                        _ => "default".into(),
                    };
                    if differs.contains(&name) {
                        imported.insert(s.local().name.to_string());
                    }
                }
            }
            Statement::ExportAllDeclaration(d) => out.extend(from(&d.source)),
            Statement::ExportFromDeclaration(d) => {
                let differs = from(&d.source);
                out.extend(
                    d.specifiers
                        .iter()
                        .filter(|s| differs.contains(s.local.name().as_str()))
                        .map(|s| s.exported.name().to_string()),
                );
            }
            _ => {}
        }
    }
    let unstable = |n: &str| UNSTABLE.contains(&n) || n == "Math.random" || imported.contains(n);
    let found: Vec<String> = reads
        .refs
        .keys()
        .filter(|n| reads.finds(n, &unstable).is_some())
        .cloned()
        .collect();
    for s in &ret.program.body {
        match s {
            Statement::ExportNamedDeclaration(d) => out.extend(
                d.specifiers
                    .iter()
                    .filter(|s| found.iter().any(|f| s.local.name() == f.as_str()))
                    .map(|s| s.exported.name().to_string()),
            ),
            Statement::ExportDefaultDeclaration(d) => {
                let local = match &d.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        f.id.as_ref().map_or("default", |i| i.name.as_str())
                    }
                    ExportDefaultDeclarationKind::Identifier(i) => i.name.as_str(),
                    _ => continue,
                };
                if found.iter().any(|f| f == local) {
                    out.insert("default".into());
                }
            }
            _ => {}
        }
    }
    out.extend(found);
    out
}

/// Whether a component calls an effect itself.
fn has_effects(f: &Function<'_, '_>, names: &FxHashMap<String, String>) -> bool {
    struct V<'n>(&'n FxHashMap<String, String>, bool);
    impl<'a> Visit<'a> for V<'_> {
        fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
            self.1 |= self
                .0
                .get(id.name.as_str())
                .is_some_and(|n| n == "createEffectDeps" || n == "krateHook");
        }
    }
    let mut v = V(names, false);
    if let Some(b) = f.body {
        v.visit_function_body(b);
    }
    v.1
}

/// A literal made of literals.
fn plain(e: &Expression<'_>) -> bool {
    match e.without_parentheses() {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_) => true,
        Expression::UnaryExpression(u) => plain(&u.argument),
        Expression::ArrayExpression(a) => a.elements.iter().all(|e| e.as_expression().is_some_and(plain)),
        Expression::ObjectExpression(o) => o.properties.iter().all(
            |p| matches!(p, ObjectPropertyKind::ObjectProperty(p) if p.key.static_name().is_some() && plain(&p.value)),
        ),
        _ => false,
    }
}

/// Uses of a constant array that may change it or its items.
struct Uses<'n> {
    arrays: &'n BTreeSet<String>,
    left: FxHashMap<String, i32>,
}

impl<'a> Visit<'a> for Uses<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.arrays.contains(id.name.as_str()) {
            *self.left.entry(id.name.to_string()).or_default() += 1;
        }
    }
    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        if let Expression::Identifier(id) = &m.object
            && matches!(
                m.property.name.as_str(),
                "filter"
                    | "slice"
                    | "map"
                    | "length"
                    | "toSorted"
                    | "toReversed"
                    | "some"
                    | "every"
                    | "includes"
            )
        {
            *self.left.entry(id.name.to_string()).or_default() -= 1;
        }
        walk::walk_static_member_expression(self, m);
    }
}

impl Direct<'_> {
    fn import_of(&self, source: &StringLiteral<'_>) -> Fail<Imported> {
        let source = source.value.as_str().unwrap_or_default();
        if matches!(source, RUNTIME_SPECIFIER | CLIENT_SPECIFIER) {
            return no("a module that exports the runtime's");
        }
        self.modules.import(source)
    }

    fn module(&self, code: &str) -> Fail<Option<DirectModule>> {
        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
        if ret.diagnostics.has_errors() {
            return no("it does not parse");
        }
        let program = &ret.program;
        let names = runtime_names(program);
        let mut scan = Scan {
            names: names.clone(),
            ..Scan::default()
        };
        scan.visit_program(program);
        let imports = program.body.iter().filter_map(|s| match s {
            Statement::ImportDeclaration(d) => d.source.value.as_str(),
            Statement::ExportFromDeclaration(d) => d.source.value.as_str(),
            Statement::ExportAllDeclaration(d) => d.source.value.as_str(),
            _ => None,
        });
        // One that only imports others that do not use the runtime, too.
        if !names.keys().any(|n| scan.mentions.contains_key(n)) {
            let mut uses = false;
            for s in imports.filter(|s| !matches!(*s, RUNTIME_SPECIFIER | CLIENT_SPECIFIER)) {
                uses |= self.modules.direct(s);
            }
            if !uses {
                return Ok(None);
            }
        }

        let top = Top::of(program, &names, &mut scan);
        let data = program
            .body
            .iter()
            .filter_map(|s| match s {
                Statement::VariableDeclaration(v) => Some(&v.declarations),
                _ => None,
            })
            .flatten()
            .filter_map(|d| match &d.init {
                Some(Expression::ArrayExpression(a)) => Some(a.elements.len()),
                _ => None,
            })
            .sum();
        let mut uses = Uses {
            arrays: &top.arrays,
            left: FxHashMap::default(),
        };
        uses.visit_program(program);
        let constants: BTreeSet<String> = top
            .arrays
            .iter()
            .filter(|a| {
                !top.exported.values().any(|e| e == *a) && uses.left.get(*a).is_none_or(|n| *n <= 0)
            })
            .cloned()
            .collect();

        let mut g = Gen {
            modules: self.modules,
            carriers: self.carriers,
            path: self.path,
            src: code,
            names: &names,
            members: scan.members.clone(),
            known: RefCell::default(),
            constants: &constants,
            assigned: &scan.assigned,
            scopes: BTreeMap::new(),
            parts: &top.parts,
            alias: None,
            used: BTreeSet::new(),
            count: 0,
            fixed: false,
            made: 0,
            items: if self.reads {
                items_of(program, &constants, &scan)
            } else {
                BTreeMap::new()
            },
            dropped: BTreeSet::new(),
            apis: BTreeMap::new(),
            reads: Vec::new(),
            place: Vec::new(),
            spots: None,
            handlers: 0,
            opaque: 0,
            nested: false,
            units: BTreeMap::new(),
            inside: 0,
            slots: 0,
            wraps: false,
            server: false,
            loud: false,
            keep: false,
            keep_next: false,
            kept: 0,
            again: 0,
            all_made: &self.made,
            makes: BTreeSet::new(),
            renders: BTreeSet::new(),
        };
        let mut edits: Edits = Vec::new();
        // The names that are not here, and why.
        let mut bad: BTreeMap<String, String> = BTreeMap::new();
        // What is imported and differs in the browser.
        let mut differs: BTreeSet<String> = BTreeSet::new();
        let mut passed: BTreeMap<String, Component> = BTreeMap::new();
        let mut missing: BTreeSet<String> = BTreeSet::new();
        let mut whole = true;

        for s in &program.body {
            match s {
                Statement::ExportFromDeclaration(d) => {
                    let from = self.import_of(&d.source)?;
                    let mut kept = Vec::new();
                    for s in &d.specifiers {
                        let (local, exported) = (s.local.name(), s.exported.name().to_string());
                        if let Some(c) = from.component(local.as_str()) {
                            let unit = c.unit.is_some();
                            passed.insert(exported.clone(), c);
                            if unit {
                                missing.insert(exported);
                                continue;
                            }
                        } else if from.lacks(local.as_str()) {
                            passed.insert(exported.clone(), from.with_runtime(local.as_str()));
                            missing.insert(exported);
                            continue;
                        }
                        kept.push(self_text(code, s.span));
                    }
                    edits.push((
                        d.span,
                        format!("export {{ {} }} from {};", kept.join(", "), js(&from.id)),
                    ));
                }
                Statement::ExportAllDeclaration(d) => {
                    let from = self.import_of(&d.source)?;
                    if from.missing.is_none() {
                        // Each of them has the runtime where it is used.
                        if d.exported.is_some() || from.exports.is_empty() {
                            return Err(from
                                .why
                                .unwrap_or_else(|| format!("{} is passed on", from.path)));
                        }
                        for name in from.exports.keys().filter(|n| *n != "default") {
                            passed.insert(name.clone(), from.with_runtime(name));
                            missing.insert(name.clone());
                        }
                        edits.push((d.span, String::new()));
                        continue;
                    }
                    edits.push((d.source.span, js(&from.id)));
                    if d.exported.is_none() {
                        missing.extend(from.missing.iter().flatten().cloned());
                        passed.extend(from.components.into_iter().filter(|(n, _)| n != "default"));
                    } else if from.missing.iter().flatten().next().is_some() {
                        return no(format!("{} is passed on", from.path));
                    }
                }
                Statement::ImportDeclaration(d) => {
                    let source = d.source.value.as_str().unwrap_or_default();
                    if matches!(source, RUNTIME_SPECIFIER | CLIENT_SPECIFIER) {
                        edits.push((d.span, String::new()));
                        for s in d.specifiers.iter().flatten() {
                            if let ImportDeclarationSpecifier::ImportSpecifier(s) = s {
                                // A tag of the runtime: `el(Link, ...)`.
                                let unit = Unit {
                                    path: source.to_owned(),
                                    name: s.imported.name().to_string(),
                                    own: false,
                                };
                                g.known.borrow_mut().insert(
                                    s.local.name.to_string(),
                                    Component {
                                        unit: Some(unit),
                                        single: matches!(
                                            s.imported.name().as_str(),
                                            "Link" | "Icon" | "image" | "syntaxHighlight"
                                        ),
                                        ..Component::default()
                                    },
                                );
                            }
                        }
                        continue;
                    }
                    let api = d.specifiers.iter().flatten().any(|s| {
                        names.contains_key(s.local().name.as_str())
                            && scan.mentions.contains_key(s.local().name.as_str())
                    });
                    let from = if api {
                        Imported {
                            id: source.to_owned(),
                            path: source.to_owned(),
                            ..Imported::default()
                        }
                    } else {
                        self.modules.import(source)?
                    };
                    let unstable = self.modules.unstable(source);
                    let mut kept = Vec::new();
                    let mut left_out = false;
                    for s in d.specifiers.iter().flatten() {
                        let local = s.local().name.to_string();
                        let imported = match s {
                            ImportDeclarationSpecifier::ImportSpecifier(s) => {
                                s.imported.name().to_string()
                            }
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                                "default".to_owned()
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {
                                if from.missing.as_ref().is_none_or(|m| !m.is_empty()) {
                                    bad.insert(local, format!("{source} as a namespace"));
                                    left_out = true;
                                } else {
                                    kept.push(format!("* as {local}"));
                                }
                                continue;
                            }
                        };
                        if unstable.contains(&imported) {
                            differs.insert(local.clone());
                        }
                        let component = from.component(&imported);
                        if from.lacks(&imported) {
                            bad.insert(
                                local.clone(),
                                from.why
                                    .clone()
                                    .unwrap_or_else(|| format!("{imported} of {source}")),
                            );
                            left_out = true;
                        } else {
                            kept.push(format!("{{ {imported} as {local} }}"));
                        }
                        let component = component.or_else(|| {
                            from.lacks(&imported).then(|| from.with_runtime(&imported))
                        });
                        if let Some(c) = component {
                            g.known.borrow_mut().insert(local, c);
                        }
                    }
                    if left_out {
                        // Those that are there, one by one.
                        let id = js(&from.id);
                        let text: String = kept
                            .iter()
                            .map(|k| format!("import {k} from {id};\n"))
                            .collect();
                        edits.push((d.span, text));
                    } else {
                        edits.push((d.source.span, js(&from.id)));
                    }
                }
                _ => {}
            }
        }

        let reads = Reads::of(program, &names);
        let unstable = |n: &str| UNSTABLE.contains(&n) || n == "Math.random" || differs.contains(n);

        // Everything but components: hooks, functions, state. One that cannot
        // be written is not here, nor what mentions it.
        let component_names = top.components(&scan);
        let mut rest: BTreeMap<usize, Edits> = BTreeMap::new();
        for (i, s) in program.body.iter().enumerate() {
            let t = &top.statements[i];
            if t.fixed || t.names.iter().any(|n| component_names.contains(n)) {
                continue;
            }
            let mut why = (self.shared && t.stateful)
                .then(|| "state that a part with the runtime uses".to_owned());
            if why.is_none() {
                let mut r = Rewrite {
                    g: &mut g,
                    edits: Vec::new(),
                    failed: None,
                };
                r.visit_statement(s);
                why = r.failed;
                rest.insert(i, r.edits);
            }
            if let Some(why) = why {
                rest.remove(&i);
                if t.names.is_empty() {
                    return Err(why);
                }
                bad.extend(t.names.iter().map(|n| (n.clone(), why.clone())));
            }
        }
        for (_, of) in &top.aliases {
            *scan.allowed.entry(of.clone()).or_default() += 1;
        }
        // A component that is also a value is not one that can be called.
        for n in &component_names {
            let used = scan.mentions.get(n).copied().unwrap_or_default();
            if used > scan.allowed.get(n).copied().unwrap_or_default() {
                bad.insert(n.clone(), format!("{n} is used as a value"));
            }
        }
        loop {
            let found: Vec<(String, String)> = top
                .statements
                .iter()
                .filter(|t| !t.names.iter().all(|n| bad.contains_key(n)) || t.names.is_empty())
                .filter_map(|t| {
                    let why = t.mentions.iter().find_map(|m| bad.get(m))?;
                    if t.names.is_empty() && !t.fixed {
                        whole = false;
                    }
                    Some(t.names.iter().map(|n| (n.clone(), why.clone())))
                })
                .flatten()
                .collect();
            if found.is_empty() {
                break;
            }
            bad.extend(found);
        }
        if !whole {
            return no("a statement that needs the runtime");
        }

        // Those without others first, so that their HTML is known.
        let mut left: Vec<&(String, Function<'_, '_>)> = top
            .functions
            .iter()
            .filter(|(n, _)| component_names.contains(n))
            .collect();
        for n in &component_names {
            if !top.functions.iter().any(|(f, _)| f == n) {
                bad.entry(n.clone())
                    .or_insert_with(|| format!("{n} is made by a call"));
                g.known.borrow_mut().insert(n.clone(), g.own_unit(n, false));
            }
        }
        let mut done: BTreeMap<String, Edits> = BTreeMap::new();
        let mut rendered: BTreeMap<Id, BTreeSet<Id>> = BTreeMap::new();
        let mut active: BTreeMap<Id, (bool, bool)> = BTreeMap::new();
        while !left.is_empty() {
            let before = left.len();
            let mut next = Vec::new();
            for f in left {
                let waits = top.functions.iter().any(|(n, _)| {
                    component_names.contains(n)
                        && !g.known.borrow().contains_key(n)
                        && n != &f.0
                        && renders(&f.1, n, &names, &top.parts)
                });
                if waits {
                    next.push(f);
                    continue;
                }
                let why = bad.get(&f.0).cloned().or_else(|| {
                    reads
                        .finds(&f.0, &unstable)
                        .map(|n| format!("{n} in a render"))
                });
                let effects = has_effects(&f.1, &names);
                let id = (self.path.to_owned(), f.0.clone());
                // One that renders itself: its HTML is put there when known,
                // and it is quiet unless it turns out not to be.
                let itself = renders(&f.1, &f.0, &names, &top.parts);
                let single = single_root(&f.1, &g);
                let mut quiet = true;
                let (saved, written) = loop {
                    let saved = g.mark();
                    if itself {
                        g.known.borrow_mut().insert(
                            f.0.clone(),
                            Component {
                                html: SELF_HTML.to_owned(),
                                single,
                                quiet,
                                id: id.clone(),
                                ..Component::default()
                            },
                        );
                    }
                    g.server = self.made.as_ref().is_some_and(|m| !m.contains(&id));
                    g.renders.clear();
                    let written = match &why {
                        Some(why) => Err(why.clone()),
                        None => component(&mut g, &f.1, effects),
                    };
                    if itself && quiet && !written.as_ref().is_ok_and(|(_, k)| k.quiet) {
                        quiet = false;
                        g.reset(saved);
                        continue;
                    }
                    break (saved, written);
                };
                let written = written.and_then(|(mut edits, info)| {
                    if itself {
                        if info.html.contains(SELF_HTML) {
                            return no("it always renders itself");
                        }
                        let html = js(&info.html);
                        for (_, code) in &mut edits {
                            *code = code.replace(SELF_HTML, html.trim_matches('"'));
                        }
                    }
                    Ok((edits, info))
                });
                let info = match written {
                    Ok((edit, info)) => {
                        done.insert(f.0.clone(), edit);
                        rendered.insert(id.clone(), std::mem::take(&mut g.renders));
                        active.insert(id.clone(), (info.acts, info.units));
                        Component { id, ..info }
                    }
                    Err(why) => {
                        g.reset(saved);
                        bad.insert(f.0.clone(), why);
                        g.own_unit(&f.0, single_root(&f.1, &g))
                    }
                };
                g.known.borrow_mut().insert(f.0.clone(), info);
            }
            if next.len() == before {
                // Those that render each other.
                for f in &next {
                    bad.insert(f.0.clone(), "it renders what renders it".into());
                    g.known
                        .borrow_mut()
                        .insert(f.0.clone(), g.own_unit(&f.0, single_root(&f.1, &g)));
                }
                break;
            }
            left = next;
        }

        for (name, of) in &top.aliases {
            let info = g.known.borrow().get(of).cloned();
            if let Some(info) = info {
                if info.unit.is_some() {
                    bad.entry(name.clone())
                        .or_insert_with(|| format!("{of} has the runtime"));
                }
                g.known.borrow_mut().insert(name.clone(), info);
            }
        }

        // The parts of components. One that is only in the module as it was
        // compiled has its parts there.
        let mut without: BTreeSet<usize> = BTreeSet::new();
        for (i, (of, part, value)) in &top.parts {
            let here = |n: &String| top.functions.iter().any(|(f, _)| f == n);
            if !here(of) || value.as_ref().is_some_and(|v| !here(v)) {
                return no("a statement that needs the runtime");
            }
            let gone = bad.contains_key(of);
            let Some(value) = value else {
                if gone {
                    without.insert(*i);
                }
                continue;
            };
            let mut info = g.known.borrow().get(value).cloned().unwrap_or_default();
            if gone && info.unit.is_none() {
                info = g.own_unit(value, info.single);
            }
            info.parts.clear();
            if info.unit.is_some() {
                without.insert(*i);
            }
            if let Some(k) = g.known.borrow_mut().get_mut(of) {
                k.parts.insert(part.clone(), info);
            }
        }

        // Put together.
        for (i, s) in program.body.iter().enumerate() {
            let t = &top.statements[i];
            if without.contains(&i) {
                edits.push((s.span(), String::new()));
                continue;
            }
            if matches!(
                s,
                Statement::ImportDeclaration(_)
                    | Statement::ExportAllDeclaration(_)
                    | Statement::ExportFromDeclaration(_)
            ) {
                continue;
            }
            if let Statement::ExportNamedDeclaration(d) = s {
                let kept: Vec<&str> = d
                    .specifiers
                    .iter()
                    .filter(|s| !bad.contains_key(s.local.name().as_str()))
                    .map(|s| self_text(code, s.span))
                    .collect();
                edits.push((s.span(), format!("export {{ {} }};", kept.join(", "))));
                continue;
            }
            let gone = t.named
                || t.names
                    .iter()
                    .any(|n| bad.contains_key(n) || g.dropped.contains(n))
                || (matches!(s, Statement::ExportDefaultDeclaration(_))
                    && t.names.is_empty()
                    && top
                        .exported
                        .get("default")
                        .is_some_and(|n| bad.contains_key(n)));
            if gone {
                if t.names
                    .iter()
                    .any(|n| !bad.contains_key(n) && !g.dropped.contains(n))
                {
                    return no("a declaration of more than one name");
                }
                edits.push((s.span(), String::new()));
            } else if let Some(e) = rest.remove(&i) {
                edits.extend(e);
            } else {
                edits.extend(t.names.iter().filter_map(|n| done.remove(n)).flatten());
            }
        }
        let stateful = top.statements.iter().any(|t| {
            t.stateful
                && !t
                    .names
                    .iter()
                    .any(|n| bad.contains_key(n) || g.dropped.contains(n))
        });
        let body = apply(code, Span::new(0, code.len() as u32), edits);
        let mut head = String::new();
        if !g.units.is_empty() {
            g.used.insert("lazy");
        }
        if !g.used.is_empty() {
            let helpers: Vec<String> = g.used.iter().map(|n| format!("{n} as k${n}")).collect();
            head.push_str(&format!(
                "import {{ {} }} from {DIRECT_SPECIFIER:?};\n",
                helpers.join(", ")
            ));
        }
        for (name, from) in &g.apis {
            head.push_str(&format!(
                "import {{ {name} as k$api_{name} }} from {};\n",
                js(from)
            ));
        }
        for (unit, name) in &g.units {
            head.push_str(&format!(
                "const {name} = /* @__PURE__ */ k$lazy(() => import({}){});\n",
                js(&self.modules.unit(unit)),
                if unit.is_action() { ", true" } else { "" }
            ));
        }
        let known = g.known.into_inner();
        for (name, local) in &top.exported {
            if bad.contains_key(local) {
                missing.insert(name.clone());
            }
        }
        Ok(Some(DirectModule {
            code: head + body.trim_start(),
            exports: top
                .exported
                .iter()
                .filter_map(|(name, local)| Some((name.clone(), known.get(local)?.clone())))
                .chain(passed)
                .collect(),
            missing,
            units: g.units.into_keys().collect(),
            makes: g.makes,
            renders: rendered,
            acts: active,
            why: bad,
            stateful,
            reads: g.reads,
            nested: g.nested,
            dress: EVENT_MEMBERS.iter().any(|m| scan.members.contains(*m)),
            data,
        }))
    }
}

/// What a module imports from.
fn specifiers(code: &str) -> (Vec<String>, Vec<String>) {
    struct Later(Vec<String>);
    impl<'a> Visit<'a> for Later {
        fn visit_import_expression(&mut self, i: &ImportExpression<'a>) {
            if let Expression::StringLiteral(s) = &i.source
                && let Some(s) = s.value.as_str()
            {
                self.0.push(s.to_owned());
            }
            walk::walk_import_expression(self, i);
        }
    }
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
    let now = ret
        .program
        .body
        .iter()
        .filter_map(|s| match s {
            Statement::ImportDeclaration(d) => d.source.value.as_str(),
            Statement::ExportFromDeclaration(d) => d.source.value.as_str(),
            Statement::ExportAllDeclaration(d) => d.source.value.as_str(),
            _ => None,
        })
        .map(str::to_owned)
        .collect();
    let mut later = Later(Vec::new());
    if code.contains("import(") {
        later.visit_program(&ret.program);
    }
    (now, later.0)
}

/// The text of a span.
fn self_text(code: &str, span: Span) -> &str {
    &code[span.start as usize..span.end as usize]
}

/// A top-level statement.
#[derive(Default)]
struct TopStatement {
    names: Vec<String>,
    /// The names it mentions, but for the components it renders.
    mentions: BTreeSet<String>,
    members: BTreeSet<String>,
    /// An import or export.
    fixed: bool,
    /// `named(Component, "Component")`.
    named: bool,
    /// It makes something that is one for the page.
    stateful: bool,
}

/// The declarations of a module.
#[derive(Default)]
struct Top<'p, 'a> {
    statements: Vec<TopStatement>,
    functions: Vec<(String, Function<'p, 'a>)>,
    /// Constant arrays of plain values.
    arrays: BTreeSet<String>,
    /// Other names of components.
    aliases: Vec<(String, String)>,
    /// By exported name.
    exported: BTreeMap<String, String>,
    /// Components given to others as properties: the statement, and its names.
    parts: Vec<Part>,
}

/// The names and members in a statement.
struct Mentions<'n> {
    names: &'n FxHashMap<String, String>,
    out: TopStatement,
}

impl<'a> Visit<'a> for Mentions<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.out.mentions.insert(id.name.to_string());
    }
    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        self.out.members.insert(m.property.name.to_string());
        walk::walk_static_member_expression(self, m);
    }
    fn visit_binding_property(&mut self, p: &BindingProperty<'a>) {
        if let Some(n) = p
            .key
            .static_name()
            .and_then(|n| n.as_str().map(str::to_owned))
        {
            self.out.members.insert(n);
        }
        walk::walk_binding_property(self, p);
    }
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if let Expression::Identifier(f) = &c.callee
            && self
                .names
                .get(f.name.as_str())
                .is_some_and(|n| n == "el" || n == "named")
            && c.arguments
                .first()
                .is_some_and(|a| component_of_arg(a).is_some())
        {
            for a in c.arguments.iter().skip(1) {
                self.visit_argument(a);
            }
            return;
        }
        walk::walk_call_expression(self, c);
    }
}

impl<'p, 'a> Top<'p, 'a> {
    fn of(
        program: &'p Program<'a>,
        names: &FxHashMap<String, String>,
        scan: &mut Scan,
    ) -> Top<'p, 'a> {
        let mut out = Top::default();
        for s in &program.body {
            let mut m = Mentions {
                names,
                out: TopStatement::default(),
            };
            m.visit_statement(s);
            let mut t = m.out;
            if let Some(part) = part_of(s) {
                for n in [Some(&part.0), part.2.as_ref()].into_iter().flatten() {
                    *scan.allowed.entry(n.clone()).or_default() += 1;
                }
                scan.rendered.extend(part.2.clone());
                t.fixed = true;
                t.mentions.clear();
                out.parts.push((out.statements.len(), part));
                out.statements.push(t);
                continue;
            }
            match s {
                Statement::ImportDeclaration(_)
                | Statement::ExportAllDeclaration(_)
                | Statement::ExportFromDeclaration(_) => {
                    t.fixed = true;
                    t.mentions.clear();
                }
                Statement::ExportNamedDeclaration(d) => {
                    t.fixed = true;
                    t.mentions.clear();
                    for s in &d.specifiers {
                        let local = s.local.name().to_string();
                        *scan.mentions.entry(local.clone()).or_default() += 1;
                        *scan.allowed.entry(local.clone()).or_default() += 1;
                        out.exported.insert(s.exported.name().to_string(), local);
                    }
                }
                Statement::ExportDefaultDeclaration(d) => match &d.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        let name =
                            f.id.as_ref()
                                .map_or_else(|| "default".into(), |i| i.name.to_string());
                        out.exported.insert("default".into(), name.clone());
                        out.functions.push((name.clone(), Function::of(f)));
                        t.names.push(name);
                    }
                    ExportDefaultDeclarationKind::Identifier(id) => {
                        out.exported.insert("default".into(), id.name.to_string());
                        *scan.allowed.entry(id.name.to_string()).or_default() += 1;
                        t.fixed = true;
                        t.mentions.clear();
                    }
                    _ => t.stateful = true,
                },
                Statement::ExportDeclaration(e) => {
                    match &e.declaration {
                        Declaration::VariableDeclaration(v) => out.variables(v, true, &mut t),
                        Declaration::FunctionDeclaration(f) => out.function(f, true, &mut t),
                        _ => t.stateful = true,
                    };
                }
                Statement::FunctionDeclaration(f) => out.function(f, false, &mut t),
                Statement::VariableDeclaration(v) => out.variables(v, false, &mut t),
                Statement::ExpressionStatement(e)
                    if is_call(&e.expression)
                        .is_some_and(|(n, _)| names.get(n).is_some_and(|n| n == "named")) =>
                {
                    t.named = true;
                    t.fixed = true;
                    t.mentions.clear();
                }
                Statement::EmptyStatement(_) => t.fixed = true,
                _ => t.stateful = true,
            }
            out.statements.push(t);
        }
        out
    }

    fn function(&mut self, f: &'p oxc_ast::ast::Function<'a>, export: bool, t: &mut TopStatement) {
        if let Some(id) = &f.id {
            let name = id.name.to_string();
            if export {
                self.exported.insert(name.clone(), name.clone());
            }
            self.functions.push((name.clone(), Function::of(f)));
            t.names.push(name);
        }
    }

    fn variables(&mut self, v: &'p VariableDeclaration<'a>, export: bool, t: &mut TopStatement) {
        for d in &v.declarations {
            let mut names = Names::default();
            names.visit_binding_pattern(&d.id);
            if export {
                for n in &names.0 {
                    self.exported.insert(n.clone(), n.clone());
                }
            }
            t.names.extend(names.0);
            let BindingPattern::BindingIdentifier(id) = &d.id else {
                t.stateful = true;
                continue;
            };
            let name = id.name.to_string();
            let fixed = v.kind == VariableDeclarationKind::Const;
            // `const Other = Component`.
            if fixed
                && v.declarations.len() == 1
                && let Some(Expression::Identifier(of)) = &d.init
            {
                self.aliases.push((name, of.name.to_string()));
                continue;
            }
            match d.init.as_ref().map(Expression::without_parentheses) {
                Some(Expression::ArrowFunctionExpression(f)) if fixed => {
                    let (body, value) = match &f.body {
                        ArrowFunctionBody::FunctionBody(b) => (Some(&**b), None),
                        b => (None, b.as_expression()),
                    };
                    let params = Some(&*f.params);
                    self.functions.push((
                        name,
                        Function {
                            params,
                            body,
                            value,
                        },
                    ));
                }
                // `memo(...)` and `forwardRef(...)` come to this.
                Some(Expression::FunctionExpression(f)) if fixed && !f.r#async && !f.generator => {
                    self.functions.push((name, Function::of(f)));
                }
                Some(e) if fixed && plain(e) => {
                    if matches!(e, Expression::ArrayExpression(_)) && !export {
                        self.arrays.insert(name);
                    }
                }
                _ => t.stateful = true,
            }
        }
    }

    /// What is rendered: by a component here, or by others.
    fn components(&self, scan: &Scan) -> BTreeSet<String> {
        let default = self.exported.get("default");
        self.statements
            .iter()
            .flat_map(|t| &t.names)
            .filter(|n| {
                let function = self.functions.iter().any(|(f, _)| f == *n);
                let upper = n.starts_with(|c: char| c.is_ascii_uppercase());
                scan.rendered.contains(*n)
                    || (function && default == Some(n))
                    || (function && upper && self.exported.values().any(|e| e == *n))
            })
            .cloned()
            .collect()
    }
}

/// The names a pattern declares.
#[derive(Default)]
struct Names(Vec<String>);

impl<'a> Visit<'a> for Names {
    fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
        self.0.push(id.name.to_string());
    }
}

impl<'p, 'a> Function<'p, 'a> {
    fn of(f: &'p oxc_ast::ast::Function<'a>) -> Self {
        Function {
            params: Some(&f.params),
            body: f.body.as_deref(),
            value: None,
        }
    }
}

/// Whether a component that is not written directly shows one element.
fn single_root(f: &Function<'_, '_>, g: &Gen<'_>) -> bool {
    one_root(f, g.names, &|name| {
        g.known.borrow().get(name).is_some_and(|k| k.single)
    })
}

/// Whether all that a function returns is one element, whatever it chooses.
fn one_root(
    f: &Function<'_, '_>,
    names: &FxHashMap<String, String>,
    component: &dyn Fn(&str) -> bool,
) -> bool {
    match (f.body, f.value) {
        (Some(b), _) => one_returned(b, names, component),
        (None, Some(e)) => one_element(e, names, component),
        _ => false,
    }
}

fn one_returned(
    b: &FunctionBody<'_>,
    names: &FxHashMap<String, String>,
    component: &dyn Fn(&str) -> bool,
) -> bool {
    struct Returns<'o>(u32, &'o dyn Fn(&Expression<'_>) -> bool, bool);
    impl<'a> Visit<'a> for Returns<'_> {
        fn visit_return_statement(&mut self, r: &ReturnStatement<'a>) {
            self.0 += 1;
            self.2 &= r.argument.as_ref().is_some_and(self.1);
        }
        fn visit_function(
            &mut self,
            _: &oxc_ast::ast::Function<'a>,
            _: oxc_syntax::scope::ScopeFlags,
        ) {
        }
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    }
    let one = |e: &Expression<'_>| one_element(e, names, component);
    let mut r = Returns(0, &one, true);
    r.visit_function_body(b);
    // The end of a function gives nothing.
    r.0 > 0 && r.2 && matches!(b.statements.last(), Some(Statement::ReturnStatement(_)))
}

fn one_element(
    e: &Expression<'_>,
    names: &FxHashMap<String, String>,
    component: &dyn Fn(&str) -> bool,
) -> bool {
    let Some((f, c)) = is_call(e) else {
        return false;
    };
    let arg = |i: usize| c.arguments.get(i).and_then(Argument::as_expression);
    let of = |e: Option<&Expression<'_>>| match e.map(Expression::without_parentheses) {
        Some(Expression::ArrowFunctionExpression(f)) => match &f.body {
            ArrowFunctionBody::FunctionBody(b) => one_returned(b, names, component),
            b => b
                .as_expression()
                .is_some_and(|e| one_element(e, names, component)),
        },
        _ => false,
    };
    match names.get(f).map(String::as_str) {
        Some("h" | "field") => matches!(arg(0), Some(Expression::StringLiteral(_))),
        Some("spreadEl") => true,
        Some("el") => match arg(0) {
            Some(Expression::Identifier(id)) => {
                names.get(id.name.as_str()).is_some_and(|n| n == "Link")
                    || component(id.name.as_str())
            }
            _ => false,
        },
        Some("root") => arg(0).is_some_and(|e| one_element(e, names, component)),
        Some("untrack" | "dyn") => of(arg(0)),
        Some("cond") => of(arg(1)) && of(arg(2)),
        _ => false,
    }
}

/// What a module exports that is not written directly, and whether it is a
/// component of one element.
fn exports_of(site: &Site<'_>, path: &str, depth: u32) -> BTreeMap<String, bool> {
    let mut out = BTreeMap::new();
    let Ok(Some(code)) = site.sources.code(path) else {
        return out;
    };
    if depth > 8 {
        return out;
    }
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
    let names = runtime_names(&ret.program);
    let top = Top::of(&ret.program, &names, &mut Scan::default());
    // Those that render others come after them.
    let mut known: BTreeSet<&str> = BTreeSet::new();
    loop {
        let before = known.len();
        for (name, f) in &top.functions {
            if one_root(f, &names, &|n| known.contains(n)) {
                known.insert(name);
            }
        }
        if known.len() == before {
            break;
        }
    }
    for (name, local) in &top.exported {
        let of = top
            .aliases
            .iter()
            .find(|(n, _)| n == local)
            .map_or(local, |(_, of)| of);
        out.insert(name.clone(), known.contains(of.as_str()));
    }
    let from = |source: &StringLiteral<'_>| {
        source
            .value
            .as_str()
            .and_then(|s| site.sources.resolve(path, s))
            .map(|p| exports_of(site, &p, depth + 1))
            .unwrap_or_default()
    };
    for s in &ret.program.body {
        match s {
            Statement::ExportAllDeclaration(d) if d.exported.is_none() => {
                out.extend(from(&d.source).into_iter().filter(|(n, _)| n != "default"));
            }
            Statement::ExportFromDeclaration(d) => {
                let all = from(&d.source);
                out.extend(d.specifiers.iter().map(|s| {
                    let single = all.get(s.local.name().as_str()).copied();
                    (s.exported.name().to_string(), single.unwrap_or_default())
                }));
            }
            _ => {}
        }
    }
    out
}

fn renders(
    f: &Function<'_, '_>,
    name: &str,
    names: &FxHashMap<String, String>,
    parts: &[Part],
) -> bool {
    struct V<'n> {
        name: &'n str,
        names: &'n FxHashMap<String, String>,
        parts: &'n [Part],
        found: bool,
    }
    impl<'a> Visit<'a> for V<'_> {
        fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
            self.found |= matches!(&c.callee, Expression::Identifier(f) if self.names.get(f.name.as_str()).is_some_and(|n| n == "el"))
                && match c.arguments.first() {
                    Some(Argument::Identifier(id)) => id.name == self.name,
                    Some(a) => own_part(a, self.parts) == Some(self.name),
                    None => false,
                };
            walk::walk_call_expression(self, c);
        }
    }
    let mut v = V {
        name,
        names,
        parts,
        found: false,
    };
    if let Some(b) = f.body {
        v.visit_function_body(b);
    }
    if let Some(e) = f.value {
        v.visit_expression(e);
    }
    v.found
}

/// The edits that make a function one of a cursor, and its HTML.
fn component(g: &mut Gen<'_>, f: &Function<'_, '_>, effects: bool) -> Fail<(Edits, Component)> {
    let used = std::mem::take(&mut g.used);
    g.loud = effects;
    let (handlers, kept) = (g.handlers, g.kept);
    let made = component_of(g, f, effects);
    let keeps = g.kept == kept + 1 && children_in(f, g.names, g.alias.as_ref()) == 1;
    let own = std::mem::replace(&mut g.used, used);
    let acts = g.handlers != handlers
        || effects
        || own.iter().any(|n| {
            !QUIET.contains(n)
                && !matches!(
                    *n,
                    "unit" | "lazy" | "action" | "live" | "all" | "rest" | "gets"
                )
        })
        || f.body.is_some_and(acts);
    let quiet = !g.loud && !acts && own.iter().all(|n| QUIET.contains(n));
    g.used.extend(own);
    made.map(|(edits, c)| {
        (
            edits,
            Component {
                quiet,
                keeps,
                acts,
                ..c
            },
        )
    })
}

/// How often a component reads its children. Its props as a value count as
/// more: what has them may read them too.
fn children_in(
    f: &Function<'_, '_>,
    names: &FxHashMap<String, String>,
    alias: Option<&String>,
) -> u32 {
    struct V<'n>(
        BTreeSet<String>,
        u32,
        &'n FxHashMap<String, String>,
        Option<&'n String>,
    );
    impl<'a> Visit<'a> for V<'_> {
        fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
            if matches!(&m.object, Expression::Identifier(id) if self.0.contains(id.name.as_str()))
            {
                self.1 += u32::from(m.property.name == "children");
                return;
            }
            walk::walk_static_member_expression(self, m);
        }
        fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
            // It leaves the children out.
            let of = matches!(&c.callee, Expression::Identifier(f)
                if self.2.get(f.name.as_str()).is_some_and(|n| n == "krateDepsOf"));
            if !of {
                walk::walk_call_expression(self, c);
            }
        }
        fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
            if self.0.contains(id.name.as_str()) {
                self.1 += 2;
            }
            self.1 += u32::from(self.3.is_some_and(|a| id.name == a.as_str()));
        }
    }
    let mut params = Names::default();
    if let Some(p) = f.params {
        params.visit_formal_parameters(p);
    }
    // `function Layout(children)`
    let only = params.0.iter().map(String::as_str).eq(["children"]);
    if only {
        params.0.clear();
    }
    let mut v = V(params.0.into_iter().collect(), 0, names, alias);
    if let Some(b) = f.body {
        v.visit_function_body(b);
    }
    if let Some(e) = f.value {
        v.visit_expression(e);
    }
    // The variable has the prop, and is mentioned where it is shown.
    v.1.saturating_sub(u32::from(alias.is_some() && !only))
}

/// The helpers of a component that only shows its props.
const QUIET: &[&str] = &[
    "next",
    "into",
    "skip",
    "literal",
    "text",
    "only",
    "attr",
    "words",
    "url",
    "cls",
    "style",
    "region",
    "part",
    "once",
    "untrack",
    "propsOf",
    "init",
    "dflt",
    "derived",
    "icon",
    "link",
    "iconNamed",
    "highlight",
    "kids",
    "pick",
    "list",
    "lists",
];

/// Whether a body has statements that do something.
fn acts(b: &FunctionBody<'_>) -> bool {
    struct V(bool);
    impl<'a> Visit<'a> for V {
        fn visit_expression_statement(&mut self, _: &ExpressionStatement<'a>) {
            self.0 = true;
        }
    }
    let mut v = V(false);
    v.visit_function_body(b);
    v.0
}

fn component_of(g: &mut Gen<'_>, f: &Function<'_, '_>, effects: bool) -> Fail<(Edits, Component)> {
    let before = g.inside;
    let mut edits = Edits::new();
    g.scopes.clear();
    let first = f.params.and_then(|p| p.items.first()).map(|p| &p.pattern);
    g.alias = matches!(first, Some(BindingPattern::BindingIdentifier(id)) if id.name == "children")
        .then(|| "children".to_owned());
    let calls = |g: &Gen<'_>, e: &Expression<'_>, name: &str| g.name_of(e) == Some(name);
    let mut out = match (f.body, f.value) {
        (Some(b), _) => {
            let Some(out) = returned(b) else {
                return no("more than one return");
            };
            for s in &b.statements[..b.statements.len() - 1] {
                g.scope_of(s);
                g.alias_of(s);
                let code = g.statement(s)?;
                edits.push((s.span(), code));
            }
            out
        }
        (None, Some(e)) => e.without_parentheses(),
        _ => return no("no body"),
    };
    // `return untrack(() => { ...; return markup; })`
    if calls(g, out, "untrack")
        && let Some((_, c)) = is_call(out)
        && let Some(Argument::ArrowFunctionExpression(a)) = c.arguments.first()
    {
        let untrack = g.use_("untrack");
        edits.push((c.callee.span(), untrack));
        if let ArrowFunctionBody::FunctionBody(b) = &a.body {
            let Some(inner) = returned(b) else {
                return no("more than one return");
            };
            for s in &b.statements[..b.statements.len() - 1] {
                g.scope_of(s);
                g.alias_of(s);
                let code = g.statement(s)?;
                edits.push((s.span(), code));
            }
            out = inner;
        } else if let Some(inner) = a.body.as_expression() {
            out = inner.without_parentheses();
        }
    }
    let mut children = Vec::new();
    g.gather(out, &mut children)?;
    let (html, mut code, single) = g.function(children, &Vec::new(), &[])?;
    if effects {
        let Some(b) = f.body else {
            return no("no body");
        };
        let (enter, leave) = (g.use_("enter"), g.use_("leave"));
        let start = b.span.start + 1;
        edits.push((Span::new(start, start), format!("\n{enter}();")));
        code = format!("{leave}({code})");
    }
    edits.push((out.span(), code));
    // A CSS scope that no code asks for anything.
    for name in g.scopes.keys() {
        let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        let uses = |code: &str| {
            code.match_indices(name.as_str())
                .filter(|(i, _)| {
                    !code[..*i].ends_with(word) && !code[i + name.len()..].starts_with(word)
                })
                .count()
        };
        let all: Vec<usize> = edits.iter().map(|(_, c)| uses(c)).collect();
        if all.iter().sum::<usize>() == 1 {
            let at = all.iter().position(|n| *n == 1).expect("its own");
            edits[at].1.clear();
        }
    }
    let reads = !g.reads.is_empty()
        || g.known
            .borrow()
            .iter()
            .any(|(n, k)| k.reads && renders(f, n, g.names, g.parts));
    Ok((
        edits,
        Component {
            html,
            single,
            reads,
            unit: None,
            units: g.inside > before,
            wraps: g.wraps,
            ..Component::default()
        },
    ))
}

/// Whether statements are `if (a) return b;` and a return.
fn only_returns(all: &[Statement<'_>]) -> bool {
    all.iter().all(|s| match s {
        Statement::ReturnStatement(_) => true,
        Statement::IfStatement(s) => {
            only_returns(std::slice::from_ref(&s.consequent))
                && s.alternate
                    .as_ref()
                    .is_none_or(|a| only_returns(std::slice::from_ref(a)))
        }
        Statement::BlockStatement(b) => b.body.len() == 1 && only_returns(&b.body),
        _ => false,
    })
}

/// Whether an expression makes markup.
fn has_markup(e: &Expression<'_>, names: &FxHashMap<String, String>) -> bool {
    struct V<'n>(&'n FxHashMap<String, String>, bool);
    impl<'a> Visit<'a> for V<'_> {
        fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
            self.1 |= matches!(&c.callee, Expression::Identifier(f)
                if self.0.get(f.name.as_str()).is_some_and(|n| MARKUP.contains(&n.as_str())));
            walk::walk_call_expression(self, c);
        }
    }
    let mut v = V(names, false);
    v.visit_expression(e);
    v.1
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Alone;
    impl Modules for Alone {
        fn import(&self, s: &str) -> Fail<Imported> {
            Ok(Imported {
                id: s.to_owned(),
                path: s.to_owned(),
                missing: Some(BTreeSet::new()),
                ..Imported::default()
            })
        }
        fn unstable(&self, _: &str) -> BTreeSet<String> {
            BTreeSet::new()
        }
        fn direct(&self, _: &str) -> bool {
            false
        }
        fn looks(&self, _: &Unit) -> bool {
            false
        }
        fn api(&self, _: &str) -> Option<String> {
            None
        }
        fn unit(&self, unit: &Unit) -> String {
            format!("unit:{}", unit.name)
        }
    }

    fn direct(src: &str) -> Fail<String> {
        let m = super::super::compile_module("a.tsx", src).expect("compile");
        let out = Direct {
            path: "a",
            modules: &Alone,
            reads: true,
            shared: false,
            made: None,
            carriers: &BTreeSet::from([".children".to_owned()]),
        }
        .module(&m.code)?;
        let code = out.expect("markup").code;
        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, &code, SourceType::mjs()).parse();
        assert!(!ret.diagnostics.has_errors(), "{code}");
        Ok(code)
    }

    #[test]
    fn what_never_changes_gives_no_code() {
        let out = direct(
            "import { useState } from 'react';
            export default function A() { const [n, set] = useState(0); return <main><h1>Fixed</h1><p>Also <b>this</b></p><button onClick={() => set(n + 1)}>{n}</button><footer>End</footer></main>; }",
        )
        .expect("direct");
        for gone in ["Fixed", "Also", "End"] {
            assert!(!out.contains(gone), "{out}");
        }
        assert!(out.contains("k$skip(") && out.contains("k$on("), "{out}");
    }

    #[test]
    fn rows_of_a_constant_array_are_picked() {
        let page = |row: &str| {
            direct(&format!(
                "import {{ useState }} from 'react';
                const all = ['a', 'b'];
                export default function A() {{ const [q, set] = useState(''); return <div><input value={{q}} onChange={{(e) => set(e.target.value)}} /><ul>{{all.filter((x) => x.includes(q)).map((x) => {row})}}</ul></div>; }}"
            ))
            .expect("direct")
        };
        // The document has all of them, and the items are read from it.
        let out = page("<li key={x}>{x}</li>");
        assert!(
            out.contains("k$sift(") && !out.contains("[\"a\"") && !out.contains("const all"),
            "{out}"
        );
        // Not when a row shows more than its item.
        assert!(page("<li key={x}>Item {x}</li>").contains("k$pick("));
        // These read state, or have no key.
        for row in [
            "<li key={x}>{x}{q}</li>",
            "<li>{x}</li>",
            "<li key={x} onClick={() => set(x)}>{x}</li>",
        ] {
            let out = page(row);
            assert!(out.contains("k$list("), "{out}");
        }
    }

    #[test]
    fn items_are_read_from_rows_that_show_them() {
        let page = |items: &str, row: &str, around: [&str; 2]| {
            let src = format!(
                "import {{ useState }} from 'react';
                const all = {items};
                export default function A() {{ const [q, set] = useState(''); return <div><input value={{q}} onChange={{(e) => set(e.target.value)}} />{}<ul>{{all.filter((x) => x.name.includes(q)).map((x) => {row})}}</ul>{}</div>; }}",
                around[0], around[1]
            );
            let m = super::super::compile_module("a.tsx", &src).expect("compile");
            Direct {
                path: "a",
                modules: &Alone,
                reads: true,
                shared: false,
                made: None,
                carriers: &BTreeSet::from([".children".to_owned()]),
            }
            .module(&m.code)
            .expect("direct")
            .expect("markup")
        };
        let items = "[{ name: 'One', n: 1 }, { name: 'Two', n: 20 }]";
        let row = "<li key={x.name}><b>{x.name}</b><i>No.</i><span class=\"n\">{x.n}</span></li>";
        let m = page(items, row, ["", ""]);
        assert!(
            m.code.contains(
                "{ \"name\": r.children[0].textContent, \"n\": +r.children[2].textContent }"
            ),
            "{}",
            m.code
        );
        assert_eq!(
            m.reads,
            [
                "<li><b>One</b><i>No.</i><span class=\"n\">1</span></li><li><b>Two</b><i>No.</i><span class=\"n\">20</span></li>"
            ]
        );
        for (items, row, around) in [
            // A field that is not shown, a text that reads back as another,
            // and rows that are made later.
            (items, "<li key={x.name}>{x.name}</li>", ["", ""]),
            (
                "[{ name: 'One  two' }]",
                "<li key={x.name}>{x.name}</li>",
                ["", ""],
            ),
            ("[{ name: '' }]", "<li key={x.name}>{x.name}</li>", ["", ""]),
            (
                "[{ name: 'One' }]",
                "<li key={x.name}>{x.name}</li>",
                ["{q !== 'a' && ", "}"],
            ),
        ] {
            let m = page(items, row, around);
            assert!(
                m.reads.is_empty() && m.code.contains("k$pick("),
                "{}",
                m.code
            );
        }
    }

    #[test]
    fn a_small_page_gets_small_helpers() {
        let of = |src: &str| {
            let m = super::super::compile_module("a.tsx", src).expect("compile");
            let d = Direct {
                path: "a",
                modules: &Alone,
                reads: false,
                shared: false,
                made: None,
                carriers: &BTreeSet::from([".children".to_owned()]),
            };
            let m = d.module(&m.code).expect("direct").expect("markup");
            let out = helpers([&m], Options::default());
            ["EFFECTS", "TRACK", "NESTED"].map(|p| out.contains(&format!("const {p} = true")))
        };
        let page = |jsx: &str, body: &str| {
            of(&format!(
                "import {{ useEffect, useState }} from 'react';
                export default function A({{ children }}: any) {{ const [n, set] = useState(0); {body} return <div>{jsx}</div>; }}"
            ))
        };
        let button = "<button onClick={() => set(n + 1)}><b>{n}</b></button>";
        assert_eq!(page(button, ""), [false, false, false]);
        assert_eq!(
            page(&format!("<p onClick={{() => set(0)}}>{button}</p>"), ""),
            [false, false, true]
        );
        assert_eq!(
            page("<p onClick={() => set(0)}>{n}{children}</p>", ""),
            [false, false, true]
        );
        assert_eq!(page(button, "useEffect(() => { set(1); }, []);"), [true; 3]);
        let rows = "{Array.from({ length: n }, (_, i) => i).map((i) => <p key={i}>{i}</p>)}";
        assert_eq!(page(&format!("{button}{rows}"), ""), [false, true, false]);
    }

    #[test]
    fn branches_bring_their_html() {
        let out = direct(
            "import { useState } from 'react';
            function Note({ text }: any) { return <em class=\"n\">Note: {text}</em>; }
            export default function A() { const [on, set] = useState(false); return <div><button onClick={() => set(!on)}>Flip</button>{on ? <Note text=\"a\" /> : <p>Off & <b>on</b></p>}</div>; }",
        )
        .expect("direct");
        assert!(out.contains(r#""<em class=\"n\"></em>""#), "{out}");
        assert!(out.contains(r#""<p>Off &amp; <b>on</b></p>""#), "{out}");
    }

    #[test]
    fn what_is_not_known_is_left_to_the_runtime() {
        for (jsx, body) in [
            ("<p onClick={() => set(1)}>{n}{Date.now()}</p>", ""),
            (
                "<p onClick={() => set(1)}>{n}{now()}</p>",
                "const now = () => Date.now();",
            ),
            (
                "<p onClick={() => set(1)}>{n}{width}</p>",
                "let width = 0; width = window.innerWidth;",
            ),
            ("<x-a onClick={() => set(1)}>{n}</x-a>", ""),
            (
                "<ul>{rows}</ul>",
                "const rows = []; let i = 0; while (i < 3) { rows.push(<li>{i}</li>); i++; }",
            ),
        ] {
            let out = direct(&format!(
                "import {{ useState, useEffect }} from 'react';
                export default function A(p: any) {{ const [n, set] = useState(0); {body} return {jsx}; }}"
            ));
            assert!(!out.is_ok_and(|code| code.contains("function A")), "{jsx}");
        }
    }

    #[test]
    fn what_handlers_read_is_no_reason_for_the_runtime() {
        for (jsx, body) in [
            ("<p {...p} onClick={() => set(1)} />", ""),
            (
                "<select value={n} onChange={() => set(1)}><option>1</option></select>",
                "",
            ),
            ("<p onClickCapture={() => set(1)}>{n}</p>", ""),
            ("<p onClick={(e) => set(e.nativeEvent.detail)}>{n}</p>", ""),
            (
                "<p onClick={go} title={at.name}>{n}</p>",
                "const at = { name: 'x' }; const go = () => { const a = document.createElement('a'); a.download = at.name; a.click(); };",
            ),
            ("<svg>{n > 1 ? <path d=\"M0 0\" /> : null}</svg>", ""),
        ] {
            let out = direct(&format!(
                "import {{ useState, useEffect }} from 'react';
                export default function A(p: any) {{ const [n, set] = useState(0); {body} return {jsx}; }}"
            ));
            assert!(
                out.as_ref().is_ok_and(|code| code.contains("function A")),
                "{jsx}: {out:?}"
            );
        }
    }

    /// Text is written as text, and what may be markup is placed.
    #[test]
    fn markup_is_followed_through_names() {
        let one = "import { h } from 'krate:client';
            import { pick, show } from './two';
            const mark = h('b', null);
            function rows(all) { const out = []; for (const x of all) out.push(h('i', null, x)); return out; }
            const shown = { label: 'text', badge: mark };
            const { badge: Badge } = shown;
            const list = rows(['a']);
            export const title = 'x';
            pick(mark); show('a');";
        let two = "import { title } from './one';
            export const pick = (icon) => [icon];
            export function show(word) { const mark = title + word; return mark; }";
        let all = carriers([("one", one), ("two", two)].into_iter());
        for (module, names) in [
            (
                "one",
                &["mark", "pick", "rows", "out", ".badge", "Badge", "list"][..],
            ),
            ("two", &["icon", "pick"]),
        ] {
            for name in names {
                assert!(all[module].contains(*name), "{name} in {:?}", all[module]);
            }
        }
        for (module, names) in [
            ("one", &[".label", "x", "all", "title", "show"][..]),
            ("two", &["title", "word", "mark", "show"]),
        ] {
            for name in names {
                assert!(!all[module].contains(*name), "{name} in {:?}", all[module]);
            }
        }
    }
}
