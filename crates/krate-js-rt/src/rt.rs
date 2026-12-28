//! The realm: names, prototypes, calls, errors and modules.

use crate::heap::{Due, NEW, OLD, Pools, Tracer};
use crate::items::Items;
use crate::object::{C, DEFAULT, Given, HIDDEN, Kind, Obj, Shape};
use crate::regs::{In, Out};
use crate::value::*;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{
    AtomicU32,
    Ordering::{AcqRel, Acquire, Relaxed},
};

pub type Cx<'g> = &'g Ctx<'g>;
/// A function: environment, `this`, arguments.
pub type Code = for<'g> fn(Cx<'g>, &[V<'g>], V<'g>, &[V<'g>]) -> R<'g>;
/// The same with everything in registers, as compiled functions and the lists
/// of built-ins have it.
pub type Fast = for<'g> fn(Cx<'g>, &'g Obj<'g>, In<'g>, &[V<'g>]) -> Out<'g>;

/// Runs a function of the slower kind.
fn forward<'g>(cx: Cx<'g>, me: &'g Obj<'g>, this: In<'g>, args: &[V<'g>]) -> Out<'g> {
    match me.func().and_then(|f| f.slow) {
        Some(f) => Out::of(f(cx, me.env(), this.v(), args)),
        None => Out::of(Ok(V::Undef)),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FnKind {
    Function,
    /// Arrow functions, methods, async functions and most built-ins.
    Arrow,
    Class,
    Derived,
    /// A built-in constructor: makes the object itself.
    Ctor,
    Async,
    Generator,
    AsyncGenerator,
}

impl FnKind {
    pub fn has_prototype(self) -> bool {
        !matches!(self, FnKind::Arrow | FnKind::Async)
    }
    /// Only `new` may run it.
    #[inline]
    pub fn is_class(self) -> bool {
        matches!(self, FnKind::Class | FnKind::Derived)
    }
    pub fn is_generator(self) -> bool {
        matches!(self, FnKind::Generator | FnKind::AsyncGenerator)
    }
}

pub struct FnInfo {
    pub name: &'static str,
    pub(crate) source: Option<&'static str>,
    code: Fast,
    slow: Option<Code>,
    pub len: u8,
    pub kind: FnKind,
    /// Does not look at its arguments.
    pub quiet: bool,
}

impl FnInfo {
    pub const fn new(name: &'static str, code: Code, len: u8, kind: FnKind) -> Self {
        FnInfo {
            name,
            source: None,
            code: forward,
            slow: Some(code),
            len,
            kind,
            quiet: false,
        }
    }

    pub const fn fast(name: &'static str, code: Fast, len: u8, kind: FnKind) -> Self {
        FnInfo {
            name,
            source: None,
            code,
            slow: None,
            len,
            kind,
            quiet: false,
        }
    }
    pub const fn with_source(self, source: &'static str) -> Self {
        FnInfo {
            source: Some(source),
            ..self
        }
    }
    pub const fn quiet(self) -> Self {
        FnInfo {
            quiet: true,
            ..self
        }
    }
}

/// Built-in prototypes, by number.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub enum P {
    Object,
    Function,
    Array,
    String,
    Number,
    Boolean,
    Symbol,
    Error,
    TypeError,
    RangeError,
    ReferenceError,
    SyntaxError,
    EvalError,
    URIError,
    Map,
    Set,
    WeakMap,
    WeakSet,
    Promise,
    RegExp,
    Date,
    Iterator,
    Generator,
    AsyncGenerator,
    Bytes,
    BigInt,
    ArrayBuffer,
    DataView,
    WeakRef,
    FinalizationRegistry,
    Helper,
    AggregateError,
    MatchIterator,
    CollectionIterator,
    GeneratorFunction,
    AsyncGeneratorFunction,
    AsyncIterator,
    StringIterator,
    MapIterator,
    SetIterator,
    AsyncFunction,

    #[cfg(feature = "dom")]
    Host(crate::dom::H),
}
const BUILTINS: usize = 41;
/// Powers of two, so that a masked number needs no check.
const PROTOS: usize = 128;
const MODULES: usize = 1024;

impl P {
    pub fn at(self) -> usize {
        match self {
            #[cfg(feature = "dom")]
            P::Host(h) => BUILTINS + h as usize,
            P::Object => 0,
            P::Function => 1,
            P::Array => 2,
            P::String => 3,
            P::Number => 4,
            P::Boolean => 5,
            P::Symbol => 6,
            P::Error => 7,
            P::TypeError => 8,
            P::RangeError => 9,
            P::ReferenceError => 10,
            P::SyntaxError => 11,
            P::Map => 12,
            P::Set => 13,
            P::WeakMap => 14,
            P::WeakSet => 15,
            P::Promise => 16,
            P::RegExp => 17,
            P::Date => 18,
            P::Iterator => 19,
            P::Generator => 20,
            P::AsyncGenerator => 21,
            P::Bytes => 22,
            P::BigInt => 23,
            P::ArrayBuffer => 24,
            P::DataView => 25,
            P::WeakRef => 26,
            P::FinalizationRegistry => 27,
            P::Helper => 28,
            P::AggregateError => 29,
            P::MatchIterator => 30,
            P::EvalError => 31,
            P::URIError => 32,
            P::CollectionIterator => 33,
            P::GeneratorFunction => 34,
            P::AsyncGeneratorFunction => 35,
            P::AsyncIterator => 36,
            P::StringIterator => 37,
            P::MapIterator => 38,
            P::SetIterator => 39,
            P::AsyncFunction => 40,

        }
    }
}

/// Names the runtime itself asks for.
pub struct Names {
    pub length: Atom,
    pub prototype: Atom,
    pub constructor: Atom,
    pub name: Atom,
    pub next: Atom,
    pub done: Atom,
    pub value: Atom,
    pub then: Atom,
    pub message: Atom,
    pub iterator: Atom,
    pub async_iterator: Atom,
    pub to_string_tag: Atom,
    pub has_instance: Atom,
    pub to_primitive: Atom,
    pub species: Atom,
    pub match_: Atom,
    pub match_all: Atom,
    pub replace: Atom,
    pub search: Atom,
    pub split: Atom,
    pub unscopables: Atom,
    pub spreadable: Atom,
    pub last_index: Atom,
    pub index: Atom,
    pub input: Atom,
    pub groups: Atom,
    pub exec: Atom,
    pub flags: Atom,
}

struct Interner {
    names: Vec<(&'static str, u32)>,
    map: FastMap<&'static str, u32>,
}

impl Interner {
    fn new() -> Self {
        let mut map = FastMap::default();
        // What the runtime has itself, and the scripts of a page.
        map.reserve(3000);
        let mut names = Vec::with_capacity(3000);
        names.push(("", NO_INDEX));
        Interner { names, map }
    }

    /// A name that is not there yet.
    fn add(&mut self, name: &'static str) -> u32 {
        let a = self.names.len() as u32;
        self.names.push((name, index_of(name)));
        self.map.insert(name, a);
        a
    }
}

/// A name of a realm.
struct Made<'g> {
    text: Box<str>,
    /// The string, while something holds it.
    string: Option<&'g JsStr>,
    index: u32,
    /// Was asked for by something that may keep the number.
    pinned: bool,
}

/// Names of properties, the same in every realm and never freed: generated
/// code keeps their numbers in statics.
static INTERNER: Mutex<Option<Interner>> = Mutex::new(None);
const NO_INDEX: u32 = u32::MAX;

fn index_of(name: &str) -> u32 {
    let b = name.as_bytes();
    if b.is_empty()
        || b.len() > 9
        || !b.iter().all(u8::is_ascii_digit)
        || (b[0] == b'0' && b.len() > 1)
    {
        return NO_INDEX;
    }
    name.parse().unwrap_or(NO_INDEX)
}

pub(crate) fn intern(name: &str) -> u32 {
    intern_name(name).0
}

/// The names of a module in one text: a library has one address to fill in for
/// them when it is loaded, not one for each.
pub struct NameList {
    pub text: &'static str,
    /// Where each ends.
    pub ends: &'static [u32],
}

impl NameList {
    pub fn iter(&self) -> impl Iterator<Item = &'static str> {
        let text = self.text;
        let mut from = 0;
        self.ends.iter().map(move |end| {
            let to = *end as usize;
            text.get(std::mem::replace(&mut from, to)..to)
                .unwrap_or_default()
        })
    }
}

/// Gives the names of a module their numbers.
fn intern_all(names: &NameList, lits: &[Lit]) {
    let mut guard = INTERNER.lock().unwrap_or_else(|e| e.into_inner());
    let i = guard.get_or_insert_with(Interner::new);
    for (name, l) in names.iter().zip(lits) {
        let a = i.map.get(name).copied();
        // The name is in the library, which stays loaded.
        l.0.store(a.unwrap_or_else(|| i.add(name)), Relaxed);
    }
}

fn intern_name(name: &str) -> (u32, &'static str) {
    let mut guard = INTERNER.lock().unwrap_or_else(|e| e.into_inner());
    let i = guard.get_or_insert_with(Interner::new);
    if let Some((name, a)) = i.map.get_key_value(name) {
        return (*a, name);
    }
    let name: &'static str = Box::leak(name.to_string().into_boxed_str());
    (i.add(name), name)
}

/// The number of a name that every realm has, if it is one.
fn interned(name: &str) -> Option<u32> {
    let guard = INTERNER.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().and_then(|i| i.map.get(name).copied())
}

/// A name in generated code.
pub struct Lit(AtomicU32);
impl Lit {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Lit(AtomicU32::new(0))
    }
    #[inline]
    pub fn a(&self) -> Atom {
        Atom(self.0.load(Relaxed))
    }
}

/// What a compiled module is before a realm runs it.
pub struct ModInfo {
    pub url: &'static str,
    pub id: AtomicU32,
    pub vars: usize,
    pub shapes: usize,
    pub names: NameList,
    pub lits: &'static [Lit],
    pub exports: &'static [(&'static str, usize)],
    pub deps: &'static [&'static ModInfo],
    /// Hoisted functions of the module.
    pub hoist: for<'g> fn(Cx<'g>) -> R<'g, ()>,
    pub run: Code,
    /// What direct code needs to know, when the runtime is in the module.
    pub direct: Option<&'static crate::direct::DirectInfo>,
}

pub struct Module<'g> {
    pub info: &'static ModInfo,
    pub vars: Box<[Cell<V<'g>>]>,
    pub shapes: Box<[Cell<Option<&'g Shape<'g>>>]>,
    /// 0 is new, 1 runs, 2 ran.
    pub state: Cell<u8>,
    pub namespace: Cell<Option<&'g Obj<'g>>>,
    pub places: crate::runs::Places<'g>,
    pub direct: Option<crate::direct::Tables>,
}

impl<'g> Module<'g> {
    #[inline]
    pub fn v(&self, i: usize) -> V<'g> {
        match self.vars.get(i) {
            Some(c) => c.get(),
            None => V::Undef,
        }
    }
    #[inline]
    pub fn s(&self, i: usize, v: V<'g>) {
        if let Some(c) = self.vars.get(i) {
            c.set(v);
        }
    }
}

pub enum Job<'g> {
    Call(V<'g>, Vec<V<'g>>),
    /// Handler, its argument, the promise that gets the result, rejected.
    React(V<'g>, V<'g>, Option<&'g Obj<'g>>, bool),
    Thenable(&'g Obj<'g>, V<'g>, V<'g>),
    Resume(&'g Obj<'g>, Result<V<'g>, V<'g>>),
}

/// Shape, name, where, epoch: an entry of the cache all places share.
pub(crate) type Seen = (u32, u32, u32, u32);

pub struct Ctx<'g> {
    pub pools: Pools<'g>,
    pub names: Names,
    /// Moves when an object that is a prototype changes.
    pub epoch: Cell<u32>,
    pub(crate) shared: Box<[Cell<Seen>]>,
    pub(crate) grown: Box<[Cell<crate::object::Grown<'g>>; 256]>,
    /// By `P::at`, which is below `PROTOS`.
    protos: Box<[Cell<Option<&'g Obj<'g>>>; PROTOS]>,
    /// The prototype of each type of typed array.
    pub(crate) typed_protos: [Cell<Option<&'g Obj<'g>>>; crate::buffer::KINDS],
    roots: Box<[Cell<Option<&'g Shape<'g>>>; PROTOS]>,
    by_proto: RefCell<FastMap<usize, &'g Shape<'g>>>,
    none: OnceCell<&'g Shape<'g>>,
    /// The empty shape of direct objects. Caches know an object by its shape
    /// alone, and these have members that no shape knows.
    direct: OnceCell<&'g Shape<'g>>,
    /// Of `{ value, done }`.
    pub(crate) result: OnceCell<&'g Shape<'g>>,
    /// Of what `exec` gives.
    pub(crate) matched: OnceCell<&'g Shape<'g>>,
    atoms: RefCell<Vec<(Option<&'g JsStr>, u32)>>,
    /// Names made while running, by number and by text.
    made: RefCell<FastMap<u32, Made<'g>>>,
    dynamic: RefCell<FastMap<Box<str>, u32>>,
    next_made: Cell<u32>,
    symbols: RefCell<Vec<Option<String>>>,
    registry: RefCell<FastMap<String, Atom>>,
    units: RefCell<Vec<Option<&'g JsStr>>>,
    /// Atoms by text, without the lock of the table.
    known: RefCell<FastMap<&'static str, u32>>,
    /// Compiled patterns by source, one for each set of flags; a literal in a function makes
    /// an object each time it runs.
    /// What the last search with a regular expression used.
    pub(crate) matching: RefCell<crate::matcher::State>,
    pub(crate) patterns: RefCell<FastMap<String, Vec<std::rc::Rc<crate::object::Regex>>>>,
    pub exc: Cell<V<'g>>,
    /// Where the `throw` of the exception on its way is: script, line, column.
    thrown_at: Cell<Option<(&'static str, u32, u32)>>,
    /// Arrays that are being joined.
    pub(crate) joining: RefCell<Vec<&'g Obj<'g>>>,
    global: Cell<Option<&'g Obj<'g>>>,
    pub modules: RefCell<Vec<&'g Module<'g>>>,
    /// The same by number, for compiled functions.
    by_id: Box<[Cell<Option<&'g Module<'g>>>; MODULES]>,
    pub jobs: RefCell<VecDeque<Job<'g>>>,
    pub rejected: RefCell<Vec<&'g Obj<'g>>>,
    pub console: RefCell<Vec<String>>,
    pub new_target: Cell<V<'g>>,
    /// An `error` event is on its way.
    #[cfg(feature = "dom")]
    pub(crate) reporting: Cell<bool>,
    /// The address the stack of a task must stay above; set by `Vm::enter`.
    floor: Cell<usize>,
    /// What values took after the last collection of everything.
    live: Cell<usize>,
    /// The same after the last collection of any kind.
    kept: Cell<usize>,
    /// The memory of long texts that were made since.
    texts: Cell<usize>,
    #[cfg(feature = "dom")]
    pub dom: OnceCell<Box<crate::dom::Dom<'g>>>,
}

/// What a task may use of the stack of its thread at most, which is 1 MiB for
/// the main thread on Windows and 2 MiB or more elsewhere. Without optimization
/// the same code takes several times as much, and gets as much as the thread
/// has: `stack_floor` keeps the end of it free.
const STACK: usize = match () {
    _ if cfg!(windows) => 600 * 1024,
    _ if cfg!(debug_assertions) => 7 * 1024 * 1024,
    _ => 1536 * 1024,
};

impl<'g> Ctx<'g> {
    pub(crate) fn empty() -> Self {
        let a = |n| Atom(intern(n));
        Ctx {
            pools: Pools::default(),
            names: Names {
                length: a("length"),
                prototype: a("prototype"),
                constructor: a("constructor"),
                name: a("name"),
                next: a("next"),
                done: a("done"),
                value: a("value"),
                then: a("then"),
                message: a("message"),
                iterator: Atom(Atom::SYMBOL),
                async_iterator: Atom(Atom::SYMBOL | 1),
                to_string_tag: Atom(Atom::SYMBOL | 2),
                has_instance: Atom(Atom::SYMBOL | 3),
                to_primitive: Atom(Atom::SYMBOL | 4),
                species: Atom(Atom::SYMBOL | 5),
                match_: Atom(Atom::SYMBOL | 6),
                match_all: Atom(Atom::SYMBOL | 7),
                replace: Atom(Atom::SYMBOL | 8),
                search: Atom(Atom::SYMBOL | 9),
                split: Atom(Atom::SYMBOL | 10),
                unscopables: Atom(Atom::SYMBOL | 11),
                spreadable: Atom(Atom::SYMBOL | 12),
                last_index: a("lastIndex"),
                index: a("index"),
                input: a("input"),
                groups: a("groups"),
                exec: a("exec"),
                flags: a("flags"),
            },
            epoch: Cell::new(0),
            shared: vec![Cell::new((0, 0, 0, 0)); 1024].into(),
            grown: Box::new([const { Cell::new(None) }; 256]),
            protos: Box::new([const { Cell::new(None) }; PROTOS]),
            typed_protos: Default::default(),
            roots: Box::new([const { Cell::new(None) }; PROTOS]),
            by_proto: RefCell::default(),
            none: OnceCell::new(),
            direct: OnceCell::new(),
            result: OnceCell::new(),
            matched: OnceCell::new(),
            atoms: RefCell::default(),
            made: RefCell::default(),
            dynamic: RefCell::default(),
            next_made: Cell::new(0),
            symbols: RefCell::new(
                [
                    "iterator",
                    "asyncIterator",
                    "toStringTag",
                    "hasInstance",
                    "toPrimitive",
                    "species",
                    "match",
                    "matchAll",
                    "replace",
                    "search",
                    "split",
                    "unscopables",
                    "isConcatSpreadable",
                ]
                .map(|s| Some(format!("Symbol.{s}")))
                .to_vec(),
            ),
            registry: RefCell::default(),
            units: RefCell::new(vec![None; 128]),
            known: RefCell::default(),
            matching: RefCell::default(),
            patterns: RefCell::default(),
            exc: Cell::default(),
            thrown_at: Cell::default(),
            joining: RefCell::default(),
            global: Cell::new(None),
            modules: RefCell::default(),
            by_id: Box::new([const { Cell::new(None) }; MODULES]),
            jobs: RefCell::default(),
            rejected: RefCell::default(),
            console: RefCell::default(),
            new_target: Cell::default(),
            #[cfg(feature = "dom")]
            reporting: Cell::default(),
            floor: Cell::new(0),
            live: Cell::new(0),
            kept: Cell::new(0),
            texts: Cell::new(0),
            #[cfg(feature = "dom")]
            dom: OnceCell::new(),
        }
    }

    pub(crate) fn init(&'g self) {
        let object = self.alloc(None, Kind::Plain);
        object.set_proto_of_some();
        #[cfg(feature = "dom")]
        let count = BUILTINS + crate::dom::H::COUNT;
        #[cfg(not(feature = "dom"))]
        let count = BUILTINS;
        assert!(count <= PROTOS);
        self.protos[0].set(Some(object));
        for (index, slot) in self.protos.iter().enumerate().take(count).skip(1) {
            let kind = if index == P::Function.at() {
                static EMPTY: FnInfo = FnInfo::new("", |_, _, _, _| Ok(V::Undef), 0, FnKind::Arrow);
                Kind::Func(&EMPTY)
            } else if index == P::Array.at() {
                Kind::Array(Items::default())
            } else if index == P::Number.at() {
                Kind::Boxed(crate::slot::Slot::of(V::Num(0.0)))
            } else if index == P::Boolean.at() {
                Kind::Boxed(crate::slot::Slot::of(V::Bool(false)))
            } else if index == P::String.at() {
                Kind::Boxed(crate::slot::Slot::of(self.str("")))
            } else {
                Kind::Plain
            };
            let p = self.alloc_with(object, kind);
            p.set_proto_of_some();
            slot.set(Some(p));
        }
        let global = self.object();
        self.global.set(Some(global));
        crate::builtins::install(self);
        #[cfg(feature = "dom")]
        crate::dom::install(self);
    }

    #[inline(always)]
    pub fn global(&'g self) -> &'g Obj<'g> {
        match self.global.get() {
            Some(g) => g,
            None => self.proto(P::Object),
        }
    }

    // Roots and collection.

    /// The roots with their names, for `Vm::path_to_detached`.
    #[cfg(feature = "doc")]
    pub(crate) fn name_roots(&self, f: &mut dyn FnMut(String, &mut dyn FnMut(&mut Tracer<'g>))) {
        if let Some(d) = self.dom.get() {
            d.name_roots(f);
        }
        for m in self.modules.borrow().iter() {
            for (i, v) in m.vars.iter().enumerate() {
                f(format!("{} variable {i}", m.info.url), &mut |t| {
                    t.value(v.get())
                });
            }
        }
        f("the window".into(), &mut |t| {
            if let Some(g) = self.global.get() {
                t.obj(g);
            }
        });
    }

    /// Without `all` only what may be new: the texts of names are old from the
    /// start.
    pub(crate) fn trace_roots(&self, t: &mut Tracer<'g>, all: bool) {
        self.protos
            .iter()
            .filter_map(Cell::get)
            .for_each(|o| t.obj(o));
        self.typed_protos
            .iter()
            .filter_map(Cell::get)
            .for_each(|o| t.obj(o));
        self.roots
            .iter()
            .filter_map(Cell::get)
            .for_each(|s| t.shape(s));
        for s in [&self.none, &self.direct, &self.result, &self.matched] {
            if let Some(s) = s.get() {
                t.shape(s);
            }
        }
        if all {
            let atoms = self.atoms.borrow();
            atoms.iter().filter_map(|a| a.0).for_each(|s| t.str(s));
            self.units.borrow().iter().flatten().for_each(|s| t.str(s));
        }
        t.value(self.exc.replace(V::Undef));
        if let Some(g) = self.global.get() {
            t.obj(g);
        }
        for m in self.modules.borrow().iter() {
            m.vars.iter().for_each(|v| t.value(v.get()));
            m.shapes
                .iter()
                .filter_map(Cell::get)
                .for_each(|s| t.shape(s));
            m.places.shapes(|s| t.shape(s));
            if let Some(n) = m.namespace.get() {
                t.obj(n);
            }
        }
        for j in self.jobs.borrow().iter() {
            match j {
                Job::Call(f, a) => {
                    t.value(*f);
                    a.iter().for_each(|v| t.value(*v));
                }
                Job::React(h, v, p, _) => {
                    t.value(*h);
                    t.value(*v);
                    if let Some(p) = p {
                        t.obj(p);
                    }
                }
                Job::Thenable(p, a, b) => {
                    t.obj(p);
                    t.value(*a);
                    t.value(*b);
                }
                Job::Resume(c, r) => {
                    t.obj(c);
                    t.value(r.unwrap_or_else(|e| e));
                }
            }
        }
        self.rejected.borrow().iter().for_each(|p| t.obj(p));
        #[cfg(feature = "dom")]
        if let Some(d) = self.dom.get() {
            d.trace_roots(t);
        }
    }

    pub(crate) fn trace_host(&self, _t: &mut Tracer<'g>) -> bool {
        #[cfg(feature = "dom")]
        if let Some(d) = self.dom.get() {
            return d.trace_nodes(_t);
        }
        false
    }

    pub(crate) fn sweep_host(&self) {
        #[cfg(feature = "dom")]
        if let Some(d) = self.dom.get() {
            d.sweep();
        }
    }

    pub(crate) fn sweep_shapes(&self) {
        // Their shapes may go now.
        self.grown.iter().for_each(|g| g.set(None));
        self.by_proto.borrow_mut().retain(|_, s| s.mark.get() != NEW);
        self.pools.shapes.each(|s| s.sweep_next());
        self.sweep_names();
    }

    /// Forgets the names no object has any more.
    fn sweep_names(&self) {
        let mut made = self.made.borrow_mut();
        if made.is_empty() {
            return;
        }
        let mut used = HashSet::<u32, FastBuild>::default();
        self.pools.shapes.each(|s| {
            if s.mark.get() != NEW {
                s.each_name(|a| {
                    if a.0 & Atom::DYNAMIC != 0 {
                        used.insert(a.0);
                    }
                });
            }
        });
        let mut dynamic = self.dynamic.borrow_mut();
        made.retain(|id, m| {
            if m.string.is_some_and(|s| s.mark.get() == NEW) {
                m.string = None;
            }
            let keep = m.pinned || used.contains(id);
            if !keep {
                dynamic.remove(&m.text);
            }
            keep
        });
    }

    /// How many names made while running the realm has.
    pub fn made_names(&self) -> usize {
        self.made.borrow().len()
    }

    pub(crate) fn collected(&self, all: bool) {
        let bytes = self.pools.bytes();
        self.kept.set(bytes);
        self.texts.set(0);
        if all {
            self.live.set(bytes);
        }
    }

    /// Whether a collection between tasks is worth it now, and which.
    ///
    /// One of what is new pays by how much of it died, and costs little beside
    /// what survived. What died later adds up, until everything is looked at.
    pub fn due(&self) -> Due {
        self.due_beyond(self.live.get() * 2 + (16 << 20), 4 << 20)
    }

    /// The same when nobody waits for the page: a quarter of what makes an
    /// interaction collect in its middle. Less than that is not worth the time
    /// it takes to look through what lives.
    pub fn due_when_still(&self) -> Due {
        // Everything is collected a while after a page came: not twice.
        if self.live.get() == 0 {
            return Due::Nothing;
        }
        self.due_beyond(self.live.get() / 2 * 3 + (1 << 20), 1 << 20)
    }

    fn due_beyond(&self, all: usize, new: usize) -> Due {
        let (now, texts) = (self.pools.bytes(), self.texts.get());
        // What was left the last time, and not what is there now: most of what
        // is new since then is dead, and does not need a look at the rest.
        if self.kept.get() > all {
            Due::All
        } else if now.saturating_sub(self.kept.get()) + texts > new {
            Due::New
        } else {
            Due::Nothing
        }
    }

    pub fn wants_collection(&self) -> bool {
        self.due() != Due::Nothing
    }

    // Names.

    pub fn atom(&'g self, name: &str) -> Atom {
        if let Some(a) = self.known.borrow().get(name) {
            return Atom(*a);
        }
        if let Some(a) = self.dynamic.borrow().get(name) {
            if let Some(m) = self.made.borrow_mut().get_mut(a) {
                m.pinned = true;
            }
            return Atom(*a);
        }
        let (a, name) = intern_name(name);
        self.known.borrow_mut().insert(name, a);
        Atom(a)
    }

    /// The name of a property that may be gone again, so a new one is not kept
    /// for ever.
    pub(crate) fn made_atom(&'g self, name: &str) -> Atom {
        if let Some(a) = self.known.borrow().get(name) {
            return Atom(*a);
        }
        if let Some(a) = self.dynamic.borrow().get(name) {
            return Atom(*a);
        }
        if interned(name).is_some() {
            return self.atom(name);
        }
        let n = self.next_made.get();
        assert!(n < Atom::DYNAMIC, "names of one realm");
        self.next_made.set(n + 1);
        let id = Atom::DYNAMIC | n;
        self.dynamic.borrow_mut().insert(name.into(), id);
        self.made.borrow_mut().insert(
            id,
            Made {
                text: name.into(),
                string: None,
                index: index_of(name),
                pinned: false,
            },
        );
        Atom(id)
    }

    fn atom_entry(&'g self, a: Atom) -> (Option<&'g JsStr>, u32) {
        if a.0 & Atom::DYNAMIC != 0 {
            let mut made = self.made.borrow_mut();
            let Some(m) = made.get_mut(&a.0) else {
                return (None, NO_INDEX);
            };
            let s = *m.string.get_or_insert_with(|| {
                let s = self
                    .pools
                    .strs
                    .alloc(JsStr::new(crate::text::text(&m.text)));
                s.atom.set(a.0);
                // It stays until everything is collected, as names do.
                s.mark.set(OLD);
                s
            });
            return (Some(s), m.index);
        }
        let i = a.0 as usize;
        if let Some(e) = self.atoms.borrow().get(i)
            && e.0.is_some()
        {
            return *e;
        }
        let (name, index) = {
            let guard = INTERNER.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .as_ref()
                .and_then(|t| t.names.get(i).copied())
                .unwrap_or(("", NO_INDEX))
        };
        let s = self.pools.strs.alloc(JsStr::new(crate::text::text(name)));
        s.atom.set(a.0);
        s.mark.set(OLD);
        let mut atoms = self.atoms.borrow_mut();
        if atoms.len() <= i {
            atoms.resize(i + 1, (None, NO_INDEX));
        }
        atoms[i] = (Some(s), index);
        atoms[i]
    }

    /// The string of a name, or the symbol.
    pub fn atom_value(&'g self, a: Atom) -> V<'g> {
        if a.is_symbol() {
            return V::Sym(a);
        }
        self.atom_entry(a).0.map_or(V::Undef, V::Str)
    }

    pub fn atom_name(&'g self, a: Atom) -> String {
        if a.is_symbol() {
            let i = (a.0 & !(Atom::SYMBOL | Atom::PRIVATE)) as usize;
            return format!(
                "Symbol({})",
                self.symbols.borrow().get(i).cloned().flatten().unwrap_or_default()
            );
        }
        self.atom_entry(a)
            .0
            .map_or(String::new(), |s| s.utf8().into_owned())
    }

    pub fn atom_index(&'g self, a: Atom) -> Option<usize> {
        if a.is_symbol() {
            return None;
        }
        Some(self.atom_entry(a).1)
            .filter(|i| *i != NO_INDEX)
            .map(|i| i as usize)
    }

    /// Where a key stands among the keys of an object: the whole numbers below
    /// 2^32 - 1 come first, in their order. `atom_index` knows those of up to
    /// nine digits.
    pub(crate) fn key_order(&'g self, a: Atom) -> Option<usize> {
        self.atom_index(a).or_else(|| {
            let name = self.atom_entry(a).0.filter(|s| !a.is_symbol() && s.units().len() == 10)?;
            let name = name.utf8();
            let n: u32 = name.parse().ok()?;
            (name.starts_with(|c: char| ('1'..='9').contains(&c)) && n < u32::MAX).then_some(n as usize)
        })
    }

    pub fn index_atom(&'g self, i: usize) -> Atom {
        self.made_atom(&i.to_string())
    }

    /// The name a string has. The caller may keep it.
    pub fn str_atom(&'g self, s: &'g JsStr) -> Atom {
        let a = s.atom.get();
        if a != 0 && a & Atom::DYNAMIC == 0 {
            return Atom(a);
        }
        let a = self.atom(&s.utf8());
        s.atom.set(a.0);
        a
    }

    /// The name for reading or writing a property: kept as long as an object
    /// has it.
    pub fn key_atom(&'g self, s: &'g JsStr) -> Atom {
        let a = s.atom.get();
        if a != 0 && (a & Atom::DYNAMIC == 0 || self.made.borrow().contains_key(&a)) {
            return Atom(a);
        }
        let a = self.made_atom(&s.utf8());
        s.atom.set(a.0);
        a
    }

    pub fn symbol(&'g self, name: String, private: bool) -> Atom {
        self.make_symbol(Some(name), private)
    }

    pub(crate) fn symbol_description(&'g self, a: Atom) -> V<'g> {
        let i = (a.0 & !(Atom::SYMBOL | Atom::PRIVATE)) as usize;
        let name = self.symbols.borrow().get(i).cloned().flatten();
        name.map_or(V::Undef, |s| self.str(&s))
    }

    pub(crate) fn make_symbol(&'g self, name: Option<String>, private: bool) -> Atom {
        let mut all = self.symbols.borrow_mut();
        all.push(name);
        Atom(Atom::SYMBOL | if private { Atom::PRIVATE } else { 0 } | (all.len() as u32 - 1))
    }

    /// Whether the symbol came from `Symbol.for`.
    pub(crate) fn is_registered(&self, a: Atom) -> bool {
        self.registry.borrow().values().any(|r| *r == a)
    }

    /// The name a symbol was registered under.
    pub(crate) fn key_for(&self, a: Atom) -> Option<String> {
        let registry = self.registry.borrow();
        registry.iter().find(|r| *r.1 == a).map(|r| r.0.clone())
    }

    pub fn symbol_for(&'g self, name: String) -> Atom {
        if let Some(a) = self.registry.borrow().get(&name) {
            return *a;
        }
        let a = self.symbol(name.clone(), false);
        self.registry.borrow_mut().insert(name, a);
        a
    }

    /// A string literal of generated code.
    #[inline(always)]
    pub fn lit(&'g self, l: &Lit) -> V<'g> {
        V::Str(self.lit_str(l))
    }

    fn lit_str(&'g self, l: &Lit) -> &'g JsStr {
        if let Some((Some(s), _)) = self.atoms.borrow().get(l.a().0 as usize) {
            return s;
        }
        self.lit_first(l)
    }

    #[cold]
    fn lit_first(&'g self, l: &Lit) -> &'g JsStr {
        match self.atom_entry(l.a()).0 {
            Some(s) => s,
            None => unreachable!("a literal has its name when the module runs"),
        }
    }

    // Making things.

    pub fn str(&'g self, s: &str) -> V<'g> {
        if s.len() == 1 {
            return V::Str(self.unit_text(s.as_bytes()[0]));
        }
        self.text(crate::text::text(s))
    }

    /// A string of ASCII.
    pub(crate) fn ascii(&'g self, s: &str) -> V<'g> {
        debug_assert!(s.is_ascii());
        match s.as_bytes() {
            [one] => V::Str(self.unit_text(*one)),
            _ => self.text(Text::ascii(s)),
        }
    }

    /// A string of code units, which need not be whole characters.
    pub fn utf16(&'g self, units: &[u16]) -> V<'g> {
        let mut out = Builder::default();
        out.units(units);
        self.text(out.finish())
    }

    pub fn text(&'g self, t: Text) -> V<'g> {
        let s = JsStr::new(t);
        let long = s.len();
        if long > 22 {
            self.texts.set(self.texts.get() + long);
        }
        V::Str(self.pools.strs.alloc(s))
    }

    fn unit_text(&'g self, b: u8) -> &'g JsStr {
        let i = (b & 127) as usize;
        if let Some(Some(s)) = self.units.borrow().get(i) {
            return s;
        }
        // With its name, so that comparing it to a literal is one look.
        let mut one = [0];
        let one = (i as u8 as char).encode_utf8(&mut one);
        let named = self.atom_entry(self.atom(one)).0;
        let s = named.unwrap_or_else(|| self.pools.strs.alloc(JsStr::new(Text::ascii(one))));
        s.mark.set(OLD);
        self.units.borrow_mut()[i] = Some(s);
        s
    }

    /// The string of one code unit.
    pub fn unit_str(&'g self, u: u16) -> V<'g> {
        if u < 128 {
            return V::Str(self.unit_text(u as u8));
        }
        self.text(Text::Wide(Box::new([u])))
    }

    pub(crate) fn no_proto(&'g self) -> &'g Shape<'g> {
        self.none
            .get_or_init(|| self.pools.shapes.alloc(Shape::root(None)))
    }

    /// The empty shape of objects with this prototype.
    pub fn root_of(&'g self, proto: Option<&'g Obj<'g>>) -> &'g Shape<'g> {
        let Some(p) = proto else {
            return self.no_proto();
        };
        let own = &p.shape().root;
        if let Some((of, s)) = own.get()
            && std::ptr::eq(of, p)
        {
            return s;
        }
        let key = std::ptr::from_ref(p) as usize;
        let known = self.by_proto.borrow().get(&key).copied();
        if let Some(s) = known {
            own.set(Some((p, s)));
            return s;
        }
        if !p.set_proto_of_some() {
            self.epoch.set(self.epoch.get().wrapping_add(1));
        }
        let s = self.pools.shapes.alloc(Shape::root(Some(p)));
        self.by_proto.borrow_mut().insert(key, s);
        s
    }

    pub fn proto(&self, p: P) -> &'g Obj<'g> {
        match self.protos[p.at() & (PROTOS - 1)].get() {
            Some(o) => o,
            None => unreachable!("prototypes are made first"),
        }
    }

    /// The only way to make an object of direct code.
    pub(crate) fn alloc_direct(&'g self, d: crate::direct::Direct<'g>) -> &'g Obj<'g> {
        let shape = self.direct.get_or_init(|| {
            let proto = self.proto(P::Object);
            self.pools.shapes.alloc(Shape::root(Some(proto)))
        });
        self.alloc_at(shape, Kind::Direct(Box::new(d)))
    }

    /// The empty shape of objects with a built-in prototype.
    #[inline(always)]
    fn root_at(&'g self, p: P) -> &'g Shape<'g> {
        match self.roots[p.at() & (PROTOS - 1)].get() {
            Some(s) => s,
            None => self.root_first(p),
        }
    }

    #[cold]
    #[inline(never)]
    fn root_first(&'g self, p: P) -> &'g Shape<'g> {
        let s = self.root_of(Some(self.proto(p)));
        self.roots[p.at() & (PROTOS - 1)].set(Some(s));
        s
    }

    pub fn alloc(&'g self, p: impl Into<Option<P>>, kind: Kind<'g>) -> &'g Obj<'g> {
        let shape = match p.into() {
            None => self.no_proto(),
            Some(p) => self.root_at(p),
        };
        self.alloc_at(shape, kind)
    }

    /// An object without properties, of a kind that has nothing in `Obj::env`.
    #[inline(always)]
    pub(crate) fn alloc_at(&'g self, shape: &'g Shape<'g>, kind: Kind<'g>) -> &'g Obj<'g> {
        let room = kind.room();
        self.pools.objs.make(shape, kind, &[], &[], room)
    }

    pub fn alloc_with(&'g self, proto: &'g Obj<'g>, kind: Kind<'g>) -> &'g Obj<'g> {
        self.alloc_at(self.root_of(Some(proto)), kind)
    }

    /// An instance: with room for as many properties as those before it got.
    fn instance(&'g self, proto: &'g Obj<'g>) -> &'g Obj<'g> {
        let shape = self.root_of(Some(proto));
        let room = shape.room.get() as usize;
        self.pools.objs.make(shape, Kind::Plain, &[], &[], room)
    }

    /// The object a constructor makes: of `new.target` when a class extends it.
    pub fn alloc_new(&'g self, p: P, kind: Kind<'g>) -> R<'g, &'g Obj<'g>> {
        match self.new_target.replace(V::Undef) {
            nt @ V::Obj(_) => match self.get_atom(nt, self.names.prototype)? {
                V::Obj(proto) => Ok(self.alloc_with(proto, kind)),
                _ => Ok(self.alloc(p, kind)),
            },
            _ => Ok(self.alloc(p, kind)),
        }
    }

    pub fn object(&'g self) -> &'g Obj<'g> {
        self.alloc(P::Object, Kind::Plain)
    }

    /// The same for `n` properties, or for three when none are known.
    pub(crate) fn plain(&'g self, n: usize) -> &'g Obj<'g> {
        let room = if n == 0 { 3 } else { n.min(48) };
        self.pools.objs.make(self.root_at(P::Object), Kind::Plain, &[], &[], room)
    }

    #[inline(always)]
    pub fn array(&'g self, items: Vec<V<'g>>) -> V<'g> {
        V::Obj(self.items(items.into()))
    }

    /// An array of what a literal has.
    #[inline(always)]
    pub fn array_of(&'g self, items: &[V<'g>]) -> V<'g> {
        V::Obj(self.array_with(items))
    }

    fn array_with(&'g self, items: &[V<'g>]) -> &'g Obj<'g> {
        self.pools.objs.array(self.root_at(P::Array), items)
    }

    pub(crate) fn items(&'g self, items: Items<'g>) -> &'g Obj<'g> {
        self.alloc_at(self.root_at(P::Array), Kind::Array(items))
    }

    /// An object literal whose names are all known: the shape is found once
    /// for each place in the source.
    #[inline(always)]
    pub fn literal(
        &'g self,
        m: &'g Module<'g>,
        site: usize,
        names: &[&Lit],
        values: &[V<'g>],
    ) -> V<'g> {
        V::Obj(self.literal_object(m, site, names, values))
    }

    fn literal_object(
        &'g self,
        m: &'g Module<'g>,
        site: usize,
        names: &[&Lit],
        values: &[V<'g>],
    ) -> &'g Obj<'g> {
        let shape = m.shapes[site].get().unwrap_or_else(|| {
            let mut s = self.root_of(Some(self.proto(P::Object)));
            for n in names {
                s = self.next_shape(s, n.a(), DEFAULT);
            }
            m.shapes[site].set(Some(s));
            s
        });
        self.pools.objs.make(shape, Kind::Plain, &[], values, 0)
    }

    #[inline(always)]
    pub fn var(&'g self, v: V<'g>) -> V<'g> {
        V::Cell(self.var_cell(In::of(v)))
    }

    fn var_cell(&'g self, v: In<'g>) -> &'g VarCell<'g> {
        self.pools.cells.alloc(VarCell {
            mark: Cell::default(),
            v: Cell::new(v.v()),
        })
    }

    #[inline(always)]
    pub fn func(&'g self, info: &'static FnInfo, env: &[V<'g>]) -> V<'g> {
        V::Obj(self.func_object(info, env))
    }

    fn func_object(&'g self, info: &'static FnInfo, env: &[V<'g>]) -> &'g Obj<'g> {
        let proto = match info.kind {
            FnKind::Async => P::AsyncFunction,
            FnKind::Generator => P::GeneratorFunction,
            FnKind::AsyncGenerator => P::AsyncGeneratorFunction,
            _ => P::Function,
        };
        self.pools.objs.make(self.root_at(proto), Kind::Func(info), env, &[], 0)
    }

    /// A class: the constructor and its prototype.
    pub fn class(
        &'g self,
        info: &'static FnInfo,
        env: &[V<'g>],
        parent: Option<V<'g>>,
    ) -> R<'g, (V<'g>, V<'g>)> {
        let (of_class, of_proto) = match parent {
            None => (self.proto(P::Function), Some(self.proto(P::Object))),
            Some(V::Null) => (self.proto(P::Function), None),
            Some(V::Obj(p)) if p.func().is_some_and(|f| f.kind.has_prototype() && !f.kind.is_generator()) => {
                let proto = self.get_atom(V::Obj(p), self.names.prototype)?;
                if !matches!(proto, V::Null | V::Obj(_)) {
                    return self.type_error("Class extends value has an invalid prototype");
                }
                (p, proto.obj())
            }
            Some(_) => return self.type_error("Class extends value is not a constructor or null"),
        };
        // Behind the variables is what `set_fields` sets.
        let mut own = env.to_vec();
        own.push(self.var(V::Undef));
        let shape = self.root_of(Some(of_class));
        let f = self.pools.objs.make(shape, Kind::Func(info), &own, &[], 3);
        let proto = match of_proto {
            Some(p) => self.alloc_with(p, Kind::Plain),
            None => self.alloc(None, Kind::Plain),
        };
        self.add(f, self.names.prototype, V::Obj(proto), 0);
        self.define(proto, self.names.constructor, V::Obj(f), HIDDEN);
        Ok((V::Obj(f), V::Obj(proto)))
    }

    /// A method of a class or literal.
    pub fn method(&'g self, home: V<'g>, a: Atom, f: V<'g>, kind: u8) {
        let (V::Obj(home), V::Obj(_)) = (home, f) else {
            return;
        };
        let prefix = match kind {
            1 | 4 => "get ",
            2 | 5 => "set ",
            _ => "",
        };
        self.name_by_key(f, a, prefix);
        match kind {
            0 => self.define(home, a, f, HIDDEN),
            1 => self.define_acc(home, a, Some(f), None, C),
            2 => self.define_acc(home, a, None, Some(f), C),
            // The same in a literal, where they are enumerable.
            3 => self.define(home, a, f, DEFAULT),
            4 => self.define_acc(home, a, Some(f), None, DEFAULT),
            _ => self.define_acc(home, a, None, Some(f), DEFAULT),
        }
    }

    pub fn set_fields(&'g self, class: V<'g>, f: V<'g>) {
        if let Some(at) = class.obj().and_then(|c| c.fields()) {
            at.v.set(f);
        }
    }

    // Calls.

    #[inline(always)]
    pub fn call(&'g self, f: V<'g>, this: V<'g>, args: &[V<'g>]) -> R<'g> {
        self.call_in(In::of(f), In::of(this), args).r()
    }

    pub fn call_in(&'g self, f: In<'g>, this: In<'g>, args: &[V<'g>]) -> Out<'g> {
        if let V::Obj(o) = f.v()
            && let Some(func) = o.func()
            && !func.kind.is_class()
        {
            // Not a `new`, whatever one before left behind.
            self.new_target.set(V::Undef);
            return self.run_in(func, o, this, args);
        }
        self.call_other(f, this, args)
    }

    #[inline(never)]
    fn call_other(&'g self, f: In<'g>, this: In<'g>, args: &[V<'g>]) -> Out<'g> {
        Out::of(self.call_slow(f.v(), this.v(), args))
    }

    /// Calls what is no plain function.
    fn call_slow(&'g self, f: V<'g>, this: V<'g>, args: &[V<'g>]) -> R<'g> {
        if let V::Obj(o) = f {
            if let Some(func) = o.func() {
                return self.type_error(&format!(
                    "Class constructor {} cannot be invoked without 'new'",
                    func.name
                ));
            }
            if let Some((target, handler)) = o.proxied() {
                self.check_stack()?;
                let trap = self.get_named(V::Obj(handler), "apply")?;
                if trap.nullish() {
                    return self.call(V::Obj(target), this, args);
                }
                let list = self.array(args.to_vec());
                return self.call(trap, V::Obj(handler), &[V::Obj(target), this, list]);
            }
        }
        let what = self.show(f);
        self.type_error(&format!("{what} is not a function"))
    }

    /// Counts the stack from here, at the start of a task, and never past the
    /// end of the stack the thread has.
    #[inline(never)]
    pub(crate) fn start_stack(&self) {
        let at = crate::regs::stack();
        let end = crate::heap::stack_floor();
        self.floor.set(at.saturating_sub(STACK).max(end));
    }

    /// Throws what an engine throws for endless recursion. Everything that may
    /// recurse without end calls it: calls through values, compiled functions
    /// that can be called directly, and built-ins that walk values.
    #[inline(always)]
    pub fn check_stack(&'g self) -> R<'g, ()> {
        if crate::regs::stack() < self.floor.get() {
            return self.overflow();
        }
        Ok(())
    }

    #[cold]
    fn overflow(&'g self) -> R<'g, ()> {
        self.range_error("Maximum call stack size exceeded")
    }

    #[inline(always)]
    fn run_in(
        &'g self,
        func: &'static FnInfo,
        me: &'g Obj<'g>,
        this: In<'g>,
        args: &[V<'g>],
    ) -> Out<'g> {
        if let Err(e) = self.check_stack() {
            return Out::of(Err(e));
        }
        let result = (func.code)(self, me, this, args);
        if func.kind.is_generator() {
            return Out::of(result.r().and_then(|value| {
                if let V::Obj(o) = value
                    && let V::Obj(proto) = self.get_atom(V::Obj(me), self.names.prototype)?
                {
                    self.set_proto(o, Some(proto));
                }
                Ok(value)
            }));
        }
        result
    }

    fn run(
        &'g self,
        func: &'static FnInfo,
        me: &'g Obj<'g>,
        this: V<'g>,
        args: &[V<'g>],
    ) -> R<'g> {
        self.run_in(func, me, In::of(this), args).r()
    }

    /// `v.name(args)`.
    #[inline(always)]
    pub fn call_method(
        &'g self,
        v: V<'g>,
        a: Atom,
        ic: &crate::object::Ic,
        args: &[V<'g>],
    ) -> R<'g> {
        self.call_method_in(In::of(v), a, ic, args).r()
    }

    pub fn call_method_in(
        &'g self,
        v: In<'g>,
        a: Atom,
        ic: &crate::object::Ic,
        args: &[V<'g>],
    ) -> Out<'g> {
        // As a rule the cache of the place has a function, and nothing is
        // between finding it and running it.
        if let Some(o) = self.known_method(v, a, ic)
            && let Some(func) = o.func()
            && !func.kind.is_class()
        {
            self.new_target.set(V::Undef);
            return self.run_in(func, o, v, args);
        }
        self.call_method_slow(v, a, ic, args)
    }

    /// The method that the cache of a place has for `v`, for a place that knows
    /// which function that probably is.
    #[inline(always)]
    pub fn method_at(&'g self, v: V<'g>, a: Atom, ic: &crate::object::Ic) -> Option<&'g Obj<'g>> {
        self.method_at_in(In::of(v), a, ic)
    }

    #[inline(never)]
    fn method_at_in(&'g self, v: In<'g>, a: Atom, ic: &crate::object::Ic) -> Option<&'g Obj<'g>> {
        self.known_method(v, a, ic)
    }

    /// `call_method`, where `method_at` gave another function, or none.
    #[inline(always)]
    pub fn call_found(
        &'g self,
        found: Option<&'g Obj<'g>>,
        v: V<'g>,
        a: Atom,
        ic: &crate::object::Ic,
        args: &[V<'g>],
    ) -> R<'g> {
        self.call_found_in(found, In::of(v), a, ic, args).r()
    }

    fn call_found_in(
        &'g self,
        found: Option<&'g Obj<'g>>,
        v: In<'g>,
        a: Atom,
        ic: &crate::object::Ic,
        args: &[V<'g>],
    ) -> Out<'g> {
        if let Some(o) = found
            && let Some(func) = o.func()
            && !func.kind.is_class()
        {
            self.new_target.set(V::Undef);
            return self.run_in(func, o, v, args);
        }
        self.call_method_slow(v, a, ic, args)
    }

    /// `v.call(this, args)`, without a frame for `call` when it is the one of
    /// functions.
    #[inline(always)]
    pub fn call_through(
        &'g self,
        v: V<'g>,
        a: Atom,
        ic: &crate::object::Ic,
        args: &[V<'g>],
    ) -> R<'g> {
        self.call_through_in(In::of(v), a, ic, args).r()
    }

    fn call_through_in(
        &'g self,
        v: In<'g>,
        a: Atom,
        ic: &crate::object::Ic,
        args: &[V<'g>],
    ) -> Out<'g> {
        if let Some(o) = self.known_method(v, a, ic)
            && o.func().is_some_and(crate::builtins::is_call)
            && let [this, args @ ..] = args
        {
            return self.call_in(v, In::of(*this), args);
        }
        self.call_method_in(v, a, ic, args)
    }

    #[inline(never)]
    fn call_method_slow(
        &'g self,
        v: In<'g>,
        a: Atom,
        ic: &crate::object::Ic,
        args: &[V<'g>],
    ) -> Out<'g> {
        match self.get_in(v, a, ic).r() {
            Ok(f) => self.invoke_in(In::of(f), v, a, args),
            Err(e) => Out::of(Err(e)),
        }
    }

    /// Calls `f`, which was read as `v.name`.
    #[inline(always)]
    pub fn invoke(&'g self, f: V<'g>, v: V<'g>, a: Atom, args: &[V<'g>]) -> R<'g> {
        self.invoke_in(In::of(f), In::of(v), a, args).r()
    }

    pub fn invoke_in(&'g self, f: In<'g>, v: In<'g>, a: Atom, args: &[V<'g>]) -> Out<'g> {
        match f.v() {
            V::Obj(_) => self.call_in(f, v, args),
            _ => self.no_method(v, a),
        }
    }

    #[cold]
    fn no_method(&'g self, v: In<'g>, a: Atom) -> Out<'g> {
        Out::of(self.type_error(&format!(
            "{}.{} is not a function",
            self.show(v.v()),
            self.atom_name(a)
        )))
    }

    /// `v.name?.(args)`.
    pub fn call_method_opt(
        &'g self,
        v: V<'g>,
        a: Atom,
        ic: &crate::object::Ic,
        args: &[V<'g>],
    ) -> R<'g> {
        let f = self.get(v, a, ic)?;
        self.call(f, v, args)
    }

    pub fn call_named(&'g self, v: V<'g>, name: &str, args: &[V<'g>]) -> R<'g> {
        let f = self.get_named(v, name)?;
        self.call(f, v, args)
    }

    pub fn construct(&'g self, f: V<'g>, args: &[V<'g>]) -> R<'g> {
        self.construct_as(f, args, f)
    }

    /// `new`, or `super(...)` with the `new.target` of the derived class.
    pub fn construct_as(&'g self, f: V<'g>, args: &[V<'g>], target: V<'g>) -> R<'g> {
        let V::Obj(o) = f else {
            let what = self.show(f);
            return self.type_error(&format!("{what} is not a constructor"));
        };
        if matches!(o.kind, Kind::Proxy) {
            // Called on itself, `new.target` is the proxy.
            return self.construct_proxy(o, args, target);
        }
        let Some(func) = o.func() else {
            return self.type_error("object is not a constructor");
        };
        if let Some((bound, args)) = crate::builtins::unbind(o, args) {
            // `new` of a bound function makes what the function it binds does.
            let target = if target.strict_eq(f) { bound } else { target };
            return self.construct_as(bound, &args, target);
        }
        match func.kind {
            FnKind::Arrow | FnKind::Async | FnKind::Generator | FnKind::AsyncGenerator => {
                self.type_error(&format!("{} is not a constructor", func.name))
            }
            FnKind::Ctor => {
                let same = target.strict_eq(f);
                // Marks a call with `new` for constructors that are functions too.
                self.new_target
                    .set(if same { V::Bool(true) } else { target });
                let r = self.run(func, o, V::Undef, args);
                self.new_target.set(V::Undef);
                r
            }
            FnKind::Function | FnKind::Class => {
                let proto = self.get_atom(target, self.names.prototype)?;
                let this = match proto {
                    V::Obj(p) => self.instance(p),
                    _ => self.object(),
                };
                self.init_fields(o, V::Obj(this))?;
                self.new_target.set(target);
                let r = self.run(func, o, V::Obj(this), args);
                self.new_target.set(V::Undef);
                let r = r?;
                Ok(if r.obj().is_some() { r } else { V::Obj(this) })
            }
            FnKind::Derived => {
                self.new_target.set(target);
                let r = self.run(func, o, V::Empty, args);
                self.new_target.set(V::Undef);
                r
            }
        }
    }

    fn init_fields(&'g self, class: &'g Obj<'g>, this: V<'g>) -> R<'g, ()> {
        if let Some(f) = class.fields().and_then(|f| f.v.get().obj()) {
            self.call(V::Obj(f), this, &[])?;
        }
        Ok(())
    }

    /// `super(...)` in the constructor of `class`.
    pub fn super_call(&'g self, class: V<'g>, args: &[V<'g>], target: V<'g>) -> R<'g> {
        let V::Obj(c) = class else {
            return Ok(V::Undef);
        };
        let Some(parent) = c.proto() else {
            return self
                .type_error("Super constructor null of anonymous class is not a constructor");
        };
        let this = self.construct_as(V::Obj(parent), args, target)?;
        self.init_fields(c, this)?;
        Ok(this)
    }

    /// `super.name = v`: a setter behind `home` gets it, else the receiver
    /// does, as its own property.
    pub fn super_set(&'g self, home: V<'g>, a: Atom, this: V<'g>, v: V<'g>) -> R<'g, ()> {
        let mut at = home.obj().and_then(|h| h.proto());
        while let Some(o) = at {
            match self.own(o, a)? {
                Some(crate::object::Prop::Acc(_, s, _)) if !s.nullish() => {
                    return self.call(s, this, &[v]).map(|_| ());
                }
                Some(crate::object::Prop::Acc(..)) => return self.type_error("Cannot set a property that only has a getter"),
                Some(p) if p.flags() & crate::object::W == 0 => return self.type_error("Cannot assign to a read only property"),
                Some(_) => break,
                None => at = o.proto(),
            }
        }
        let V::Obj(o) = this else {
            return self.type_error("Cannot set a property of what is no object");
        };
        match self.own(o, a)? {
            Some(crate::object::Prop::Data(_, flags)) if flags & crate::object::W != 0 => self.set_atom(this, a, v),
            None if !o.fixed() => {
                self.define(o, a, v, crate::object::DEFAULT);
                Ok(())
            }
            _ => self.type_error("Cannot assign to a read only property"),
        }
    }

    /// `super.name` in a method of `home`.
    pub fn super_get(&'g self, home: V<'g>, a: Atom, this: V<'g>) -> R<'g> {
        let mut at = home.obj().and_then(|h| h.proto());
        while let Some(o) = at {
            match self.own(o, a)? {
                Some(crate::object::Prop::Data(v, _)) => return Ok(v),
                Some(crate::object::Prop::Acc(g, ..)) if !g.nullish() => {
                    return self.call(g, this, &[]);
                }
                Some(_) => return Ok(V::Undef),
                None => at = o.proto(),
            }
        }
        Ok(V::Undef)
    }

    // Errors.

    pub fn throw<T>(&'g self, v: V<'g>) -> R<'g, T> {
        self.exc.set(v);
        Err(Thrown)
    }

    /// A `throw` statement, which error events say the place of.
    pub fn throw_at<T>(
        &'g self,
        v: V<'g>,
        script: &'static str,
        line: u32,
        column: u32,
    ) -> R<'g, T> {
        self.thrown_at.set(Some((script, line, column)));
        self.throw(v)
    }

    pub fn error(&'g self, p: P, message: &str) -> V<'g> {
        let o = self.alloc(p, Kind::Error);
        self.define(o, self.names.message, self.str(message), HIDDEN);
        V::Obj(o)
    }

    #[cold]
    pub fn type_error<T>(&'g self, message: &str) -> R<'g, T> {
        self.throw(self.error(P::TypeError, message))
    }

    #[cold]
    pub fn range_error<T>(&'g self, message: &str) -> R<'g, T> {
        self.throw(self.error(P::RangeError, message))
    }

    #[cold]
    pub fn unbound(&'g self, name: &str) -> R<'g> {
        self.throw(self.error(P::ReferenceError, &format!("{name} is not defined")))
    }

    #[cold]
    pub fn unready(&'g self) -> R<'g> {
        self.throw(self.error(
            P::ReferenceError,
            "Cannot access a variable before initialization",
        ))
    }

    /// A variable that is read before its declaration may have run.
    #[inline(always)]
    pub fn ready(&'g self, v: V<'g>) -> R<'g> {
        match v {
            V::Empty => self.unready(),
            v => Ok(v),
        }
    }

    /// The exception on its way, which ends here.
    pub fn caught(&'g self) -> V<'g> {
        self.thrown_at.set(None);
        self.exc.replace(V::Undef)
    }

    pub fn log(&'g self, line: String) {
        self.console.borrow_mut().push(line);
    }

    /// Reports an exception nobody caught.
    pub fn report(&'g self) {
        #[cfg(feature = "dom")]
        let at = self.thrown_at.get();
        let e = self.caught();
        let text = self.describe(e);
        self.log(format!("Uncaught {text}"));
        #[cfg(feature = "dom")]
        crate::dom::uncaught(self, e, &text, at);
    }

    pub fn describe(&'g self, v: V<'g>) -> String {
        if let V::Obj(o) = v
            && matches!(o.kind, Kind::Error)
        {
            let get = |a| match self.get_atom(v, a) {
                Ok(x) => self.show(x),
                Err(_) => String::new(),
            };
            return format!("{}: {}", get(self.names.name), get(self.names.message));
        }
        self.show(v)
    }

    // Names as text, for the runtime's own use.

    pub fn get_named(&'g self, v: V<'g>, name: &str) -> R<'g> {
        self.get_atom(v, self.atom(name))
    }

    pub fn set_named(&'g self, v: V<'g>, name: &str, x: V<'g>) -> R<'g, ()> {
        self.set_atom(v, self.atom(name), x)
    }

    /// A global of the page.
    #[inline(always)]
    pub fn global_get(&'g self, l: &Lit, ic: &crate::object::Ic) -> R<'g> {
        match self.get(V::Obj(self.global()), l.a(), ic) {
            Ok(V::Undef) => self.global_undefined(l),
            r => r,
        }
    }

    #[cold]
    fn global_undefined(&'g self, l: &Lit) -> R<'g> {
        if !self.has(self.global(), l.a())? {
            return self.unbound(&self.atom_name(l.a()));
        }
        Ok(V::Undef)
    }

    // Modules.

    /// Makes the module and those it imports known, without running them.
    pub fn register(&'g self, info: &'static ModInfo) {
        let mut id = info.id.load(Acquire);
        if id != 0 && self.by_id[id as usize & (MODULES - 1)].get().is_some() {
            return;
        }
        // The first realm of the program that has the module.
        if id == 0 {
            intern_all(&info.names, info.lits);
        }
        if !self.dynamic.borrow().is_empty() {
            let mut renamed = false;
            for (n, l) in info.names.iter().zip(info.lits) {
                renamed |= self.settle_name(n, l.a());
            }
            for n in info.direct.map_or(&[][..], |_| crate::direct::KNOWN) {
                renamed |= self.settle_name(n, Atom(intern(n)));
            }
            if renamed {
                self.pools.objs.each(|o| o.set_shape(o.shape()));
            }
        }
        let m = Module {
            info,
            vars: vec![
                Cell::new(V::Undef);
                info.vars + info.direct.map_or(0, |_| crate::direct::Var::ALL.len())
            ]
            .into(),
            shapes: vec![
                Cell::new(None);
                info.shapes + info.direct.map_or(0, |_| crate::direct::RECORDS)
            ]
            .into(),
            state: Cell::new(0),
            namespace: Cell::new(None),
            places: Default::default(),
            direct: info
                .direct
                .map(|d| crate::direct::Tables::new(d, info.vars)),
        };
        // Modules live as long as the realm.
        let m = self.pools.modules.alloc(m);
        // One number for each module in the process: compiled code finds its
        // module by it in every realm.
        static NEXT: AtomicU32 = AtomicU32::new(1);
        if id == 0 {
            let new = NEXT.fetch_add(1, Relaxed);
            // Whoever sees the number sees the names above too.
            id = match info.id.compare_exchange(0, new, AcqRel, Acquire) {
                Ok(_) => new,
                Err(taken) => taken,
            };
        }
        assert!(
            (id as usize) < MODULES,
            "more modules than the runtime can have"
        );
        self.by_id[id as usize].set(Some(m));
        self.modules.borrow_mut().push(m);
        if let Some(t) = &m.direct {
            t.fill(self, m);
        }
        for d in info.deps {
            self.register(d);
        }
    }

    /// A name of compiled code that the realm already made while running:
    /// the objects that have it change to the number the code has.
    fn settle_name(&'g self, name: &str, a: Atom) -> bool {
        let Some(old) = self.dynamic.borrow_mut().remove(name) else {
            return false;
        };
        let made = self.made.borrow_mut().remove(&old);
        self.pools.shapes.each(|s| s.rename(Atom(old), a));
        self.epoch.set(self.epoch.get().wrapping_add(1));
        #[cfg(feature = "dom")]
        if made.is_some_and(|m| m.pinned)
            && let Some(dom) = self.dom.get()
        {
            dom.rename(&self.pools, Atom(old), a);
        }
        #[cfg(not(feature = "dom"))]
        let _ = made;
        true
    }

    #[inline]
    pub fn module(&self, info: &'static ModInfo) -> &'g Module<'g> {
        match self.by_id[info.id.load(Relaxed) as usize & (MODULES - 1)].get() {
            Some(m) => m,
            None => unregistered(),
        }
    }

    /// Runs a module after those it imports, once.
    pub fn run_module(&'g self, info: &'static ModInfo) -> R<'g, ()> {
        self.register(info);
        let m = self.module(info);
        if m.state.replace(1) != 0 {
            return Ok(());
        }
        (info.hoist)(self)?;
        for d in info.deps {
            self.run_module(d)?;
        }
        #[cfg(feature = "dom")]
        let before = info
            .url
            .starts_with("krate:")
            .then(|| crate::dom::window_names(self));
        (info.run)(self, &[], V::Undef, &[])?;
        m.state.set(2);
        #[cfg(feature = "dom")]
        if let Some(before) = before {
            crate::dom::platform(self, &before);
        }
        Ok(())
    }

    pub fn namespace(&'g self, info: &'static ModInfo) -> V<'g> {
        let m = self.module(info);
        V::Obj(m.namespace.get().unwrap_or_else(|| {
            let names = Given { of: m, list: info.exports };
            let o = self.alloc(None, Kind::Module(Box::new(names)));
            m.namespace.set(Some(o));
            o
        }))
    }
}

impl Default for Ctx<'_> {
    fn default() -> Self {
        Self::empty()
    }
}

/// An argument, `undefined` when it was not given.
#[inline]
pub fn arg<'g>(args: &[V<'g>], i: usize) -> V<'g> {
    match args.get(i) {
        Some(v) => *v,
        None => V::Undef,
    }
}

pub fn rest<'g>(cx: Cx<'g>, args: &[V<'g>], from: usize) -> V<'g> {
    cx.array_of(args.get(from..).unwrap_or(&[]))
}

/// The variable a closure captured.
#[inline]
pub fn cell<'g>(v: V<'g>) -> &'g VarCell<'g> {
    match v {
        V::Cell(c) => c,
        _ => not_a_cell(),
    }
}
#[cold]
fn unregistered() -> ! {
    // `run_module` registers a module before anything in it runs.
    unreachable!("module not registered")
}

#[cold]
fn not_a_cell() -> ! {
    // The generator pairs captures with uses.
    unreachable!("captured value without a cell")
}

/// Without a document there is nothing to load from.
#[cfg(not(feature = "dom"))]
impl<'g> Ctx<'g> {
    pub fn import(&'g self, _: V<'g>) -> R<'g> {
        let p = self.promise();
        let e = self.error(P::TypeError, "Failed to fetch dynamically imported module");
        self.settle(p, crate::promise::State::Failed(e));
        Ok(V::Obj(p))
    }

    pub fn import_meta(&'g self, url: &Lit) -> V<'g> {
        let o = self.object();
        self.define(o, self.atom("url"), self.lit(url), DEFAULT);
        V::Obj(o)
    }
}
