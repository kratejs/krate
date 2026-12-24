//! Objects: shapes, slots and inline caches.

use crate::heap::{NEW, Trace, Tracer};
use crate::items::Items;
use crate::regs::{In, Out};
use crate::rt::{Cx, FnInfo};
use crate::slot::Slot;
pub use crate::table::Table;
use crate::value::{Atom, FastMap, HashKey, JsStr, R, V, VarCell};
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

pub use crate::slots::Slots;

pub const W: u8 = 1;
pub const E: u8 = 2;
pub const C: u8 = 4;
/// The slot holds an accessor pair.
pub const ACC: u8 = 8;
pub const DEFAULT: u8 = W | E | C;
/// Of methods of built-ins and classes.
pub const HIDDEN: u8 = W | C;

/// More properties than this and the object keeps its own table.
pub(crate) const SHARED: usize = 48;

static SHAPE_ID: AtomicU32 = AtomicU32::new(1);
fn next_id() -> u32 {
    // Reused only after 4 billion shapes.
    SHAPE_ID.fetch_add(1, Relaxed).max(1)
}

/// The names of the slots of objects, shared by objects that got the same
/// properties in the same order.
pub struct Shape<'g> {
    pub mark: Cell<u8>,
    pub id: Cell<u32>,
    pub parent: Option<&'g Shape<'g>>,
    pub proto: Option<&'g Obj<'g>>,
    props: RefCell<Vec<(Atom, u8)>>,
    /// Set for a table that belongs to one object and changes in place.
    dict: Option<RefCell<FastMap<Atom, u32>>>,
    next: RefCell<Vec<(Atom, u8, &'g Shape<'g>)>>,
    /// The shape that objects of this one had next the last time.
    then: Cell<Option<(Atom, &'g Shape<'g>)>>,
    /// How many slots an instance is made with, when it is the empty shape of
    /// a prototype: grows when instances get more properties.
    pub(crate) room: Cell<u8>,
    /// The empty shape of what has the object as its prototype, which has this
    /// shape: found here without a table when objects are made.
    pub(crate) root: Cell<Option<(&'g Obj<'g>, &'g Shape<'g>)>>,
    /// Whether a copy of an object may have this shape; found out when asked.
    copied: OnceCell<bool>,
    /// What `Object.keys` gives, when that is the order of the properties.
    listed: RefCell<Option<Option<Rc<[Atom]>>>>,
}

/// What is known about adding a property: shape and name, the epoch, and the
/// shape afterwards.
pub(crate) type Grown<'g> = Option<(u32, u32, u32, &'g Shape<'g>)>;

impl<'g> Trace<'g> for Shape<'g> {
    fn mark(&self) -> &Cell<u8> {
        &self.mark
    }
    fn trace(&self, _: &mut Tracer<'g>) {}
}

impl<'g> Shape<'g> {
    pub fn root(proto: Option<&'g Obj<'g>>) -> Self {
        Self::make(None, proto, Vec::new(), None)
    }

    fn make(
        parent: Option<&'g Shape<'g>>,
        proto: Option<&'g Obj<'g>>,
        props: Vec<(Atom, u8)>,
        dict: Option<FastMap<Atom, u32>>,
    ) -> Self {
        Shape {
            mark: Cell::default(),
            id: Cell::new(next_id()),
            parent,
            proto,
            props: RefCell::new(props),
            dict: dict.map(RefCell::new),
            next: RefCell::default(),
            then: Cell::new(None),
            room: Cell::new(3),
            root: Cell::new(None),
            copied: OnceCell::new(),
            listed: RefCell::default(),
        }
    }

    /// All properties are plain values that `{ ...v }` takes over. Order is
    /// no matter: names that are numbers and symbols are sorted when listed.
    pub(crate) fn copies(&self) -> bool {
        self.dict.is_none()
            && *self.copied.get_or_init(|| {
                let plain = |p: &(Atom, u8)| p.1 == DEFAULT && !p.0.is_private();
                self.props.borrow().iter().all(plain)
            })
    }

    pub(crate) fn len(&self) -> usize {
        self.props.borrow().len()
    }

    /// Belongs to one object, and changes with it.
    pub(crate) fn is_dict(&self) -> bool {
        self.dict.is_some()
    }

    #[inline]
    pub fn find(&self, a: Atom) -> Option<(usize, u8)> {
        if let Some(d) = &self.dict {
            let i = *d.borrow().get(&a)? as usize;
            return Some((i, self.props.borrow()[i].1));
        }
        let props = self.props.borrow();
        let i = props.iter().position(|p| p.0 == a)?;
        Some((i, props[i].1))
    }

    pub(crate) fn each_name(&self, f: impl FnMut(Atom)) {
        self.props.borrow().iter().map(|p| p.0).for_each(f);
    }

    /// Gives the properties named `old` the name `new`.
    pub(crate) fn rename(&self, old: Atom, new: Atom) {
        let mut changed = false;
        for p in self.props.borrow_mut().iter_mut().filter(|p| p.0 == old) {
            p.0 = new;
            changed = true;
            self.listed.take();
        }
        if let Some(d) = &self.dict {
            let mut d = d.borrow_mut();
            if let Some(i) = d.remove(&old) {
                d.insert(new, i);
            }
        }
        for n in self.next.borrow_mut().iter_mut().filter(|n| n.0 == old) {
            n.0 = new;
        }
        self.then.set(None);
        if changed {
            // The caches of places know shapes by number. The objects take it
            // over in `Ctx::register`.
            self.id.set(next_id());
        }
    }

    /// Forgets shapes nothing uses. Called while the marks are set.
    pub fn sweep_next(&self) {
        if self.mark.get() != NEW {
            self.next.borrow_mut().retain(|n| n.2.mark.get() != NEW);
            if self.then.get().is_some_and(|t| t.1.mark.get() == NEW) {
                self.then.set(None);
            }
            if self.root.get().is_some_and(|r| r.1.mark.get() == NEW) {
                self.root.set(None);
            }
        }
    }
}

/// What a typed array holds.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Elem {
    I8,
    U8,
    Clamped,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
    F16,
    I64,
    U64,
}

pub use crate::matcher::Regex;

/// Where an iteration is.
pub enum IterState<'g> {
    Running,
    Array(&'g Obj<'g>, usize, u8),
    Table(&'g Obj<'g>, usize, u64, u8),
    Str(&'g JsStr, usize),
    /// A list made for the iteration.
    List(Vec<V<'g>>, usize),
    /// Any object with `next`.
    Js(&'g Obj<'g>, V<'g>),
    Matches(&'g Obj<'g>, &'g JsStr, u8),
    Joint(Box<crate::iterator::Joint<'g>>),
    Helper(Box<crate::iterator::Helper<'g>>),
}

/// What an object is besides its properties.
pub enum Kind<'g> {
    Plain,
    Arguments,
    RawJson,
    Array(Items<'g>),
    /// `Obj::env` has the captured variables, and behind them for a class what
    /// sets the fields of an instance.
    Func(&'static FnInfo),
    /// The getter and the setter are in `Obj::env`.
    Accessor,
    Map(Box<RefCell<Table<'g>>>),
    Set(Box<RefCell<Table<'g>>>),
    /// `WeakMap` and `WeakSet`.
    Weak(Box<RefCell<FastMap<HashKey<'g>, V<'g>>>>),
    WeakSet(Box<RefCell<FastMap<HashKey<'g>, V<'g>>>>),
    WeakRef(Slot<'g>),
    Registry(Box<crate::weak::Registry<'g>>),
    Promise(Box<crate::promise::Promise<'g>>),
    Error,
    /// Objects of one literal share it.
    Regex(Rc<Regex>),
    Date(Cell<f64>),
    Iter(Box<RefCell<IterState<'g>>>),
    /// The target and the handler, which revoking replaces, are in `Obj::env`.
    Proxy,
    /// A primitive in an object.
    Boxed(Slot<'g>),
    Co(Box<crate::co::Co<'g>>),
    /// The bytes of an `ArrayBuffer`.
    Buffer(Box<crate::buffer::Storage>),
    Typed(Box<crate::buffer::View<'g>>),
    DataView(Box<crate::buffer::View<'g>>),
    /// The namespace of a module: names and where they are.
    Module(Box<Given<'g>>),
    /// A signal, an effect or a region of direct code.
    Direct(Box<crate::direct::Direct<'g>>),
    #[cfg(feature = "dom")]
    Host(crate::dom::HostKind<'g>),
}

/// What a module gives to others.
pub struct Given<'g> {
    pub of: &'g crate::rt::Module<'g>,
    pub list: &'static [(&'static str, usize)],
}

impl Kind<'_> {
    /// All it refers to is in `Slots` and `Items`, which note writes into old
    /// objects, or never changes. When in doubt a kind is not: every collection
    /// then looks at its objects, also at the old ones.
    #[inline(always)]
    pub(crate) fn is_quiet(&self) -> bool {
        match self {
            Kind::Plain | Kind::Error | Kind::Array(_) | Kind::Func(..) => true,
            Kind::Accessor | Kind::Boxed(_) | Kind::Regex(_) | Kind::Date(_) => true,
            #[cfg(feature = "dom")]
            Kind::Host(h) => h.is_quiet(),
            _ => false,
        }
    }

    /// For how many properties an object of the kind is made when nothing
    /// more is known.
    #[inline(always)]
    pub(crate) fn room(&self) -> usize {
        match self {
            Kind::Plain | Kind::Error => 3,
            #[cfg(feature = "dom")]
            Kind::Host(h) => h.room(),
            _ => 1,
        }
    }
}

/// With three properties an object is a cache line. What a kind has goes into 8
/// bytes, or behind a pointer.
const _: () = {
    assert!(size_of::<Kind<'_>>() == 16);
    assert!(size_of::<Obj<'_>>() + 3 * size_of::<Slot<'_>>() == 64);
};

/// The head of an object. The slots of its properties are behind it, see
/// `slots.rs`; an object with up to three is one cache line.
#[repr(C)]
pub struct Obj<'g> {
    pub slots: Slots<'g>,
    pub(crate) shape: Cell<&'g Shape<'g>>,
    pub kind: Kind<'g>,
}

impl<'g> Trace<'g> for Obj<'g> {
    fn mark(&self) -> &Cell<u8> {
        &self.slots.mark
    }

    fn trace(&self, t: &mut Tracer<'g>) {
        t.shape(self.shape.get());
        self.slots.each(|v| t.slot(v));
        match &self.kind {
            Kind::Plain | Kind::Arguments | Kind::RawJson | Kind::Error | Kind::Regex(_) | Kind::Date(_) | Kind::Buffer(_) => {}
            Kind::Typed(v) | Kind::DataView(v) => t.obj(v.buffer),
            Kind::Direct(d) => d.trace(t),
            // The module itself is a root.
            Kind::Module(_) => {}
            Kind::Array(a) => {
                a.borrow().iter().for_each(|v| t.slot(v));
                a.grew_old();
            }
            Kind::Func(..) | Kind::Accessor | Kind::Proxy => {
                self.env().iter().for_each(|v| t.value(*v));
            }
            Kind::Map(m) | Kind::Set(m) => {
                for (k, v) in m.borrow().entries() {
                    t.value(k);
                    t.value(v);
                }
            }
            // The tracer visits these when it knows which keys live.
            Kind::Weak(_) | Kind::WeakSet(_) | Kind::WeakRef(_) => {}
            Kind::Registry(r) => r.trace(t),
            Kind::Promise(p) => p.trace(t),
            Kind::Iter(i) => match &*i.borrow() {
                IterState::Running => {}
                IterState::Array(o, ..) | IterState::Table(o, ..) => t.obj(o),
                IterState::Str(s, _) => t.str(s),
                IterState::List(l, _) => l.iter().for_each(|v| t.value(*v)),
                IterState::Js(o, n) => {
                    t.obj(o);
                    t.value(*n);
                }
                IterState::Matches(o, s, _) => {
                    t.obj(o);
                    t.str(s);
                }
                IterState::Helper(h) => h.trace(t),
                IterState::Joint(j) => j.trace(t),
            },
            Kind::Boxed(v) => t.slot(v),
            Kind::Co(c) => c.trace(t),
            #[cfg(feature = "dom")]
            Kind::Host(h) => h.trace(t),
        }
    }
}

impl<'g> Obj<'g> {
    #[inline(always)]
    pub fn shape(&self) -> &'g Shape<'g> {
        self.shape.get()
    }

    /// Changes the shape, or takes over its new number.
    pub(crate) fn set_shape(&self, s: &'g Shape<'g>) {
        self.slots.wrote();
        self.shape.set(s);
        self.slots.seen_as.set(s.id.get());
    }

    /// How many properties it has of its own besides those of its kind.
    pub fn named(&self) -> usize {
        self.shape.get().props.borrow().len()
    }

    pub fn is_bare(&self) -> bool {
        self.named() == 0
    }

    pub fn array(&self) -> Option<&Items<'g>> {
        match &self.kind {
            Kind::Array(a) => Some(a),
            _ => None,
        }
    }

    #[inline(always)]
    pub fn func(&self) -> Option<&'static FnInfo> {
        match self.kind {
            Kind::Func(f) => Some(f),
            _ => None,
        }
    }

    /// What sets the fields of an instance, behind the variables of a class.
    pub(crate) fn fields(&self) -> Option<&'g VarCell<'g>> {
        self.func().filter(|f| f.kind.is_class())?;
        match self.env().last() {
            Some(V::Cell(f)) => Some(f),
            _ => None,
        }
    }

    /// The getter and the setter of an accessor.
    #[inline(always)]
    pub fn accessor(&self) -> Option<(V<'g>, V<'g>)> {
        match (&self.kind, self.env()) {
            (Kind::Accessor, [get, set]) => Some((*get, *set)),
            _ => None,
        }
    }

    /// Whether it is a function with this description.
    #[inline(always)]
    pub fn is(&self, info: &'static crate::rt::FnInfo) -> bool {
        self.func().is_some_and(|f| std::ptr::eq(f, info))
    }

    /// The target and the handler of a proxy.
    #[inline]
    pub fn proxied(&self) -> Option<(&'g Obj<'g>, &'g Obj<'g>)> {
        match (&self.kind, self.env()) {
            (Kind::Proxy, [V::Obj(target), V::Cell(handler)]) => Some((target, handler.v.get().obj()?)),
            _ => None,
        }
    }

    /// Marks the values of living keys; whether that marked something.
    pub fn trace_weak(&self, t: &mut Tracer<'g>) -> bool {
        let Kind::Weak(w) = &self.kind else {
            return false;
        };
        let mut any = false;
        for (k, v) in w.borrow().iter() {
            if let (V::Obj(k), V::Obj(v)) = (k.0, v) {
                if k.marked() && !v.marked() {
                    t.obj(v);
                    any = true;
                }
            } else if v.obj().is_none() {
                t.value(*v);
            }
        }
        any
    }

    /// Forgets what the marking did not reach.
    pub fn sweep_weak(&self, cx: &crate::rt::Ctx<'g>) {
        match &self.kind {
            Kind::Weak(w) | Kind::WeakSet(w) => w
                .borrow_mut()
                .retain(|k, _| crate::weak::alive(k.0)),
            Kind::WeakRef(target) => {
                if !crate::weak::alive(target.get()) {
                    target.set(V::Undef);
                }
            }
            Kind::Registry(r) => r.sweep(cx),
            _ => {}
        }
    }

    pub fn proto(&self) -> Option<&'g Obj<'g>> {
        self.shape.get().proto
    }

    #[inline(always)]
    pub(crate) fn slot(&self, i: usize) -> V<'g> {
        self.slots.get(i)
    }
}

/// One place in compiled code that names a property.
pub struct Ic(AtomicU64, AtomicU32);
const DEPTH: u32 = 24;
const IS_ACC: u32 = 1 << 27;
const ABSENT: u32 = 1 << 28;
/// A write that adds a property, which gets the slot.
const ADDS: u32 = 1 << 29;
const FAR: u32 = 7 << DEPTH | ABSENT | ADDS;
/// Below this it is the number of a slot of the object itself.
const OWN: u32 = 1 << DEPTH;

impl Ic {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Ic(AtomicU64::new(0), AtomicU32::new(0))
    }
    #[inline(always)]
    fn put(&self, shape: u32, info: u32, epoch: u32) {
        self.1.store(epoch, Relaxed);
        self.0.store((shape as u64) << 32 | info as u64, Relaxed);
    }
}

/// A property as an object has it.
#[derive(Clone, Copy)]
pub enum Prop<'g> {
    Data(V<'g>, u8),
    Acc(V<'g>, V<'g>, u8),
}

impl<'g> Prop<'g> {
    pub fn flags(&self) -> u8 {
        match self {
            Prop::Data(_, f) | Prop::Acc(_, _, f) => *f,
        }
    }
}

impl<'g> crate::rt::Ctx<'g> {
    /// The object that has the properties of a value.
    pub fn base(&'g self, v: V<'g>, name: impl Fn() -> String) -> R<'g, &'g Obj<'g>> {
        use crate::rt::P;
        Ok(match v {
            V::Obj(o) => o,
            V::Str(_) => self.proto(P::String),
            V::Num(_) => self.proto(P::Number),
            V::Bool(_) => self.proto(P::Boolean),
            V::Sym(_) => self.proto(P::Symbol),
            V::Big(_) => self.proto(P::BigInt),
            V::Null => {
                return self.type_error(&format!(
                    "Cannot read properties of null (reading '{}')",
                    name()
                ));
            }
            _ => {
                return self.type_error(&format!(
                    "Cannot read properties of undefined (reading '{}')",
                    name()
                ));
            }
        })
    }

    /// `v.name`, from a place with a cache.
    #[inline(always)]
    pub fn get(&'g self, v: V<'g>, a: Atom, ic: &Ic) -> R<'g> {
        self.get_in(In::of(v), a, ic).r()
    }

    /// An own property of the shape the place saw last, which most reads are.
    /// What else there is ends in a call, so that this path needs no stack.
    pub fn get_in(&'g self, v: In<'g>, a: Atom, ic: &Ic) -> Out<'g> {
        if let V::Obj(o) = v.v() {
            let key = ic.0.load(Relaxed);
            if let Some(s) = o.slots.hit(key) {
                self.may_answer(o, a);
                return Out::of(Ok(s.get()));
            }
            if (key >> 32) as u32 == o.slots.seen_as.get() {
                self.may_answer(o, a);
                return self.get_hit(v, a, ic);
            }
        }
        self.get_miss(v, a, ic)
    }

    /// Caches go by the shape alone. An object whose kind has names of its own
    /// that no shape knows must not have a shape that others have too, or it
    /// is answered for them: this says so in tests.
    #[inline(always)]
    fn may_answer(&'g self, o: &'g Obj<'g>, a: Atom) {
        debug_assert!(
            !o.is_open() && !(o.is_exotic() && self.place(a).is_some()),
            "a cache answers for an object with properties of its own: {}",
            self.atom_name(a)
        );
    }

    /// Finds the object `depth` prototypes up, as a cache says.
    #[inline(always)]
    fn up(o: &'g Obj<'g>, info: u32) -> Option<&'g Obj<'g>> {
        let mut at = o;
        let mut left = info >> DEPTH & 7;
        while left != 0 {
            at = at.proto()?;
            left -= 1;
        }
        Some(at)
    }

    /// What a cache says about an object of its shape.
    #[inline(always)]
    fn follow(&'g self, v: In<'g>, o: &'g Obj<'g>, info: u32) -> Out<'g> {
        if info & ABSENT != 0 {
            return Out::of(Ok(V::Undef));
        }
        let Some(at) = Self::up(o, info) else {
            return Out::of(Ok(V::Undef));
        };
        let x = at.slot((info & (OWN - 1)) as usize);
        if info & IS_ACC == 0 {
            return Out::of(Ok(x));
        }
        self.getter_in(In::of(x), v)
    }

    /// The method a place calls, when its cache knows it as a value.
    #[inline(always)]
    pub(crate) fn known_method(&'g self, v: In<'g>, a: Atom, ic: &Ic) -> Option<&'g Obj<'g>> {
        let o = match v.v() {
            V::Obj(o) => o,
            // No name of a method is one of a text's own.
            V::Str(_) => self.proto(crate::rt::P::String),
            _ => return None,
        };
        let key = ic.0.load(Relaxed);
        let info = key as u32;
        if (key >> 32) as u32 != o.slots.seen_as.get()
            || info & (ABSENT | IS_ACC | ADDS) != 0
            || (info >= OWN && ic.1.load(Relaxed) != self.epoch.get())
        {
            return None;
        }
        self.may_answer(o, a);
        Self::up(o, info)?.slots.obj((info & (OWN - 1)) as usize)
    }

    /// The place knows the shape: a prototype has it, or an accessor.
    #[inline(never)]
    fn get_hit(&'g self, v: In<'g>, a: Atom, ic: &Ic) -> Out<'g> {
        let info = ic.0.load(Relaxed) as u32;
        // An own accessor does not depend on prototypes.
        if (info & FAR == 0 || (info & ADDS == 0 && ic.1.load(Relaxed) == self.epoch.get()))
            && let V::Obj(o) = v.v()
        {
            return self.follow(v, o, info);
        }
        self.get_miss(v, a, ic)
    }

    /// The place does not know the shape. Many see several: those that walk
    /// over nodes, where every kind of element has its own.
    #[inline(never)]
    fn get_miss(&'g self, v: In<'g>, a: Atom, ic: &Ic) -> Out<'g> {
        if let V::Obj(o) = v.v()
            && let Some(info) = self.seen(o, a)
        {
            // The place has it at hand from now on: as a rule it saw nothing
            // yet, and another place was here before.
            let shape = o.slots.seen_as.get();
            if info < OWN {
                // Places that see many shapes come here all the time.
                ic.0.store((shape as u64) << 32 | info as u64, Relaxed);
                return Out::of(Ok(o.slot(info as usize)));
            }
            ic.put(shape, info, self.epoch.get());
            return self.follow(v, o, info);
        }
        self.get_first(v, a, ic)
    }

    /// The first read of a name of this shape, or of a primitive.
    #[inline(never)]
    fn get_first(&'g self, v: In<'g>, a: Atom, ic: &Ic) -> Out<'g> {
        let o = match v.v() {
            V::Obj(o) => o,
            x => match self.base(x, || self.atom_name(a)) {
                Ok(o) => {
                    // A method of strings or numbers.
                    let key = ic.0.load(Relaxed);
                    let info = key as u32;
                    if (key >> 32) as u32 == o.slots.seen_as.get() && info < OWN {
                        return Out::of(Ok(o.slot(info as usize)));
                    }
                    if !self.is_of_text(x, a)
                        && let Some(info) = self.seen(o, a)
                    {
                        ic.put(o.slots.seen_as.get(), info, self.epoch.get());
                        return self.follow(v, o, info);
                    }
                    o
                }
                Err(e) => return Out::of(Err(e)),
            },
        };
        Out::of(self.get_slow(v.v(), o, a, Some(ic)))
    }

    /// The length or a place of a text, which its prototype, where the caches
    /// look, knows nothing of.
    #[inline(always)]
    fn is_of_text(&'g self, v: V<'g>, a: Atom) -> bool {
        matches!(v, V::Str(_)) && (a == self.names.length || self.atom_index(a).is_some())
    }

    /// What the cache all places share knows about a name of this shape.
    #[inline(always)]
    fn seen(&'g self, o: &'g Obj<'g>, a: Atom) -> Option<u32> {
        let id = o.slots.seen_as.get();
        let (shape, name, info, epoch) = self.shared[Self::shared_at(id, a)].get();
        if shape != id || name != a.0 || epoch != self.epoch.get() {
            return None;
        }
        self.may_answer(o, a);
        Some(info)
    }

    /// Neither the object nor its prototypes have the name, as was found before.
    #[inline(always)]
    pub(crate) fn known_absent(&'g self, o: &'g Obj<'g>, a: Atom) -> bool {
        self.seen(o, a).is_some_and(|info| info & ABSENT != 0)
    }

    fn shared_at(shape: u32, a: Atom) -> usize {
        // The upper bits of the products are the ones that depend on all of it.
        ((shape.wrapping_mul(0x9e37_79b1) ^ a.0.wrapping_mul(0x85eb_ca6b)) >> 22) as usize
    }

    fn remember(&self, ic: Option<&Ic>, shape: u32, a: Atom, info: u32) {
        if let Some(ic) = ic {
            ic.put(shape, info, self.epoch.get());
        }
        self.shared[Self::shared_at(shape, a)].set((shape, a.0, info, self.epoch.get()));
    }

    /// `v.name` of a name that is only known now.
    pub fn get_atom(&'g self, v: V<'g>, a: Atom) -> R<'g> {
        let o = self.base(v, || self.atom_name(a))?;
        if !self.is_of_text(v, a)
            && let Some(info) = self.seen(o, a)
        {
            return self.follow(In::of(v), o, info).r();
        }
        self.get_slow(v, o, a, None)
    }

    fn call_getter(&'g self, pair: V<'g>, this: V<'g>) -> R<'g> {
        self.getter_in(In::of(pair), In::of(this)).r()
    }

    fn getter_in(&'g self, pair: In<'g>, this: In<'g>) -> Out<'g> {
        if let V::Obj(o) = pair.v()
            && let Some((get, _)) = o.accessor()
            && !get.nullish()
        {
            return self.call_in(In::of(get), this, &[]);
        }
        Out::of(Ok(V::Undef))
    }

    #[inline(never)]
    pub(crate) fn get_slow(&'g self, v: V<'g>, base: &'g Obj<'g>, a: Atom, ic: Option<&Ic>) -> R<'g> {
        if let (V::Str(s), true) = (v, !a.is_symbol()) {
            if a == self.names.length {
                return Ok(V::Num(s.len() as f64));
            }
            if let Some(i) = self.atom_index(a) {
                return Ok(s.unit(i).map_or(V::Undef, |u| self.unit_str(u)));
            }
        }
        let mut o = base;
        let mut depth = 0;
        let mut plain = true;
        let mut everywhere = true;
        loop {
            if o.is_exotic() {
                #[cfg(feature = "dom")]
                if let Some(view) = crate::direct::view(o) {
                    self.check_stack()?;
                    return view.get(self, a);
                }
                if let Some((target, handler)) = o.proxied() {
                    self.check_stack()?;
                    let trap = self.get_named(V::Obj(handler), "get")?;
                    if trap.nullish() {
                        return self.get_slow(v, target, a, None);
                    }
                    let key = self.atom_value(a);
                    let result = self.call(trap, V::Obj(handler), &[V::Obj(target), key, v])?;
                    match self.own(target, a)? {
                        Some(Prop::Data(x, f)) if f & (C | W) == 0 && !x.same_value(result) =>
                            return self.type_error("Proxy returned a different value for a frozen property"),
                        Some(Prop::Acc(V::Undef, _, f)) if f & C == 0 && !matches!(result, V::Undef) =>
                            return self.type_error("Proxy returned a value for a property without a getter"),
                        _ => {}
                    }
                    return Ok(result);
                }
                if let Kind::Typed(view) = &o.kind && let Some(i) = self.typed_index(a) {
                    return Ok(view.get(self, i).unwrap_or_default());
                }
                if let Some(p) = self.exotic_own(o, a)? {
                    return match p {
                        Prop::Data(x, _) => Ok(x),
                        Prop::Acc(g, _, _) if !g.nullish() => self.call(g, v, &[]),
                        Prop::Acc(..) => Ok(V::Undef),
                    };
                }
                // Objects whose names are not in a shape have no cache.
                plain &= !o.is_open() && self.place(a).is_none();
                // Functions of one shape differ in whether they have one.
                everywhere &= a != self.names.prototype || o.func().is_none();
            }
            let shape = o.shape.get();
            if let Some((slot, flags)) = shape.find(a) {
                let x = o.slot(slot);
                let acc = flags & ACC != 0;
                if plain && depth < 7 && slot < 1 << 24 {
                    let info = slot as u32 | (depth as u32) << DEPTH | if acc { IS_ACC } else { 0 };
                    self.remember(ic, base.slots.seen_as.get(), a, info);
                }
                return if acc { self.call_getter(x, v) } else { Ok(x) };
            }
            match shape.proto {
                Some(p) => {
                    o = p;
                    depth += 1;
                }
                None => {
                    if plain && everywhere {
                        // A string has no shape of its own: its length is
                        // looked at before the cache only in the slow path.
                        if v.obj().is_some() {
                            self.remember(ic, base.slots.seen_as.get(), a, ABSENT);
                        }
                    }
                    return Ok(V::Undef);
                }
            }
        }
    }

    /// `v.name = x`.
    #[inline(always)]
    pub fn set(&'g self, v: V<'g>, a: Atom, x: V<'g>, ic: &Ic) -> R<'g, ()> {
        self.set_in(In::of(v), In::of(x), a, ic)
    }

    pub fn set_in(&'g self, v: In<'g>, x: In<'g>, a: Atom, ic: &Ic) -> R<'g, ()> {
        if let V::Obj(o) = v.v() {
            let key = ic.0.load(Relaxed);
            if let Some(s) = o.slots.hit(key) {
                self.may_answer(o, a);
                o.slots.wrote();
                s.set(x.v());
                return Ok(());
            }
            if (key >> 32) as u32 == o.slots.seen_as.get() {
                self.may_answer(o, a);
                return self.set_hit(v, x, a, ic);
            }
        }
        self.set_miss(v, x, a, ic)
    }

    /// The place knows the shape: a setter, mostly of the prototype, as every
    /// property of a node is.
    #[inline(never)]
    fn set_hit(&'g self, v: In<'g>, x: In<'g>, a: Atom, ic: &Ic) -> R<'g, ()> {
        let info = ic.0.load(Relaxed) as u32;
        let V::Obj(o) = v.v() else {
            return self.set_miss(v, x, a, ic);
        };
        if info & ADDS != 0
            && ic.1.load(Relaxed) == self.epoch.get()
            && o.is_open_to_more()
            && let Some((name, next)) = o.shape.get().then.get()
            && name == a
        {
            o.set_shape(next);
            self.push(o, (info & (OWN - 1)) as usize, x.v());
            return Ok(());
        }
        if info & IS_ACC != 0
            && ic.1.load(Relaxed) == self.epoch.get()
            && let Some(at) = Self::up(o, info)
        {
            let pair = at.slot((info & (OWN - 1)) as usize);
            return self.call_setter(pair, v.v(), x.v(), a);
        }
        self.set_miss(v, x, a, ic)
    }

    #[inline(never)]
    fn set_miss(&'g self, v: In<'g>, x: In<'g>, a: Atom, ic: &Ic) -> R<'g, ()> {
        if let V::Obj(o) = v.v() {
            let id = o.slots.seen_as.get();
            let was = o.shape.get();
            if self.add_known(o, a, x.v()) {
                // The place knows it from now on.
                was.then.set(Some((a, o.shape.get())));
                ic.put(id, ADDS | (o.named() - 1) as u32, self.epoch.get());
                return Ok(());
            }
        }
        self.set_slow(v.v(), a, x.v(), Some(ic))
    }

    /// Adds a property that objects of this shape got before at this point,
    /// as those of a constructor do.
    #[inline(always)]
    fn add_known(&'g self, o: &'g Obj<'g>, a: Atom, x: V<'g>) -> bool {
        let id = o.slots.seen_as.get();
        if let Some((shape, name, epoch, next)) = self.grown[Self::shared_at(id, a) & 255].get()
            && shape == id
            && name == a.0
            && epoch == self.epoch.get()
            && o.is_open_to_more()
        {
            self.may_answer(o, a);
            let n = next.props.borrow().len() - 1;
            o.set_shape(next);
            self.push(o, n, x);
            return true;
        }
        false
    }

    /// Writes a property when what is remembered of the shape is enough.
    fn set_known(&'g self, o: &'g Obj<'g>, a: Atom, x: V<'g>) -> bool {
        if let Some(info) = self.seen(o, a)
            && info < OWN
            && o.shape.get().props.borrow()[info as usize].1 & W != 0
        {
            o.slots.set(info as usize, x);
            return true;
        }
        self.add_known(o, a, x)
    }

    /// `add` of a property that no prototype has a say in, for `set_miss` to
    /// know the next time.
    fn grow(&'g self, o: &'g Obj<'g>, a: Atom, x: V<'g>) {
        let id = o.slots.seen_as.get();
        self.add(o, a, x, DEFAULT);
        let next = o.shape.get();
        if next.dict.is_none() && !o.is_proto() {
            self.grown[Self::shared_at(id, a) & 255].set(Some((id, a.0, self.epoch.get(), next)));
        }
    }

    /// Copies the properties of a plain object into a literal; whether `o` is
    /// one that can be copied like this.
    pub(crate) fn copy_plain(&'g self, to: &'g Obj<'g>, o: &'g Obj<'g>) -> bool {
        let shape = o.shape.get();
        if !matches!(o.kind, Kind::Plain) || !shape.copies() {
            return false;
        }
        let props = shape.props.borrow();
        let same = to.proto().map(std::ptr::from_ref) == shape.proto.map(std::ptr::from_ref);
        if to.is_bare() && same && matches!(to.kind, Kind::Plain) {
            to.set_shape(shape);
            to.slots.reserve(props.len());
            for i in 0..props.len() {
                to.slots.set(i, o.slot(i));
            }
        } else {
            for (i, p) in props.iter().enumerate() {
                self.define(to, p.0, o.slot(i), DEFAULT);
            }
        }
        true
    }

    pub fn set_atom(&'g self, v: V<'g>, a: Atom, x: V<'g>) -> R<'g, ()> {
        self.set_slow(v, a, x, None)
    }

    fn call_setter(&'g self, pair: V<'g>, this: V<'g>, x: V<'g>, a: Atom) -> R<'g, ()> {
        match pair {
            V::Obj(o) if let Some((_, set)) = o.accessor()
                && !set.nullish() =>
            {
                self.call(set, this, &[x]).map(drop)
            }
            _ => self.type_error(&format!(
                "Cannot set property {} of an object which has only a getter",
                self.atom_name(a)
            )),
        }
    }

    /// `v.name = x` for a number, a text and their like: a setter or a proxy
    /// among their prototypes takes it, and nothing else can.
    #[cold]
    fn set_on_value(&'g self, v: V<'g>, a: Atom, x: V<'g>) -> R<'g, ()> {
        let mut at = Some(self.base(v, || self.atom_name(a).to_string())?);
        let own = match v {
            V::Str(s) => a == self.names.length || self.place(a).is_some_and(|i| i < s.len()),
            _ => false,
        };
        while let Some(o) = at.filter(|_| !own) {
            if let Some((target, handler)) = o.proxied() {
                let trap = self.get_named(V::Obj(handler), "set")?;
                if !trap.nullish() {
                    let args = [V::Obj(target), self.atom_value(a), x, v];
                    if self.call(trap, V::Obj(handler), &args)?.truthy() {
                        return Ok(());
                    }
                    return self.type_error("'set' on proxy: trap returned falsish");
                }
                at = Some(target);
                continue;
            }
            if let Some((slot, flags)) = o.shape.get().find(a) {
                if flags & ACC != 0 {
                    return self.call_setter(o.slot(slot), v, x, a);
                }
                break;
            }
            at = o.proto();
        }
        let name = self.atom_name(a);
        let shown = match v {
            V::Sym(_) => "a symbol".into(),
            v => format!("{} '{}'", self.type_of(v), self.show(v)),
        };
        self.type_error(&match own {
            true => format!("Cannot assign to read only property '{name}' of {shown}"),
            false => format!("Cannot create property '{name}' on {shown}"),
        })
    }

    fn set_slow(&'g self, v: V<'g>, a: Atom, x: V<'g>, ic: Option<&Ic>) -> R<'g, ()> {
        let V::Obj(o) = v else {
            if v.nullish() {
                return self.type_error(&format!(
                    "Cannot set properties of {} (setting '{}')",
                    if matches!(v, V::Null) {
                        "null"
                    } else {
                        "undefined"
                    },
                    self.atom_name(a)
                ));
            }
            return self.set_on_value(v, a, x);
        };
        // A name the object and its prototypes are known not to have: an
        // object that a constructor fills.
        let id = o.slots.seen_as.get();
        let known = self.shared[Self::shared_at(id, a)].get();
        if known == (id, a.0, ABSENT, self.epoch.get()) && !o.fixed() {
            self.may_answer(o, a);
            self.grow(o, a, x);
            return Ok(());
        }
        let mut at = o;
        let mut depth = 0;
        let mut plain = true;
        let mut everywhere = true;
        loop {
            if at.is_exotic() {
                if let Some((target, handler)) = at.proxied() {
                    self.check_stack()?;
                    let trap = self.get_named(V::Obj(handler), "set")?;
                    if trap.nullish() {
                        let key = self.atom_value(a);
                        let ok = crate::builtins::reflect_set(self, &[V::Obj(target), key, x, v])?;
                        if !ok.truthy() { return self.type_error("Proxy receiver refused the write"); }
                        return Ok(());
                    }
                    let key = self.atom_value(a);
                    let ok = self.call(trap, V::Obj(handler), &[V::Obj(target), key, x, v])?;
                    if !ok.truthy() {
                        return self.type_error("'set' on proxy: trap returned falsish");
                    }
                    return Ok(());
                }
                if self.exotic_set(at, a, x)? {
                    return Ok(());
                }
                plain &= !at.is_open() && self.place(a).is_none();
                everywhere &= a != self.names.prototype || at.func().is_none();
            }
            if let Some((slot, flags)) = at.shape.get().find(a) {
                let cache = |info: u32| {
                    if let (Some(ic), true) = (ic, plain && depth < 7 && slot < 1 << 24) {
                        ic.put(o.slots.seen_as.get(), slot as u32 | info, self.epoch.get());
                    }
                };
                if flags & ACC != 0 {
                    cache((depth as u32) << DEPTH | IS_ACC);
                    return self.call_setter(at.slot(slot), v, x, a);
                }
                if flags & W == 0 {
                    return self.type_error(&format!(
                        "Cannot assign to read only property '{}' of object",
                        self.atom_name(a)
                    ));
                }
                if depth == 0 {
                    cache(0);
                    o.slots.set(slot, x);
                    return Ok(());
                }
                break;
            }
            match at.proto() {
                Some(p) => {
                    at = p;
                    depth += 1;
                }
                None => break,
            }
        }
        if plain && everywhere && at.proto().is_none() {
            self.shared[Self::shared_at(id, a)].set((id, a.0, ABSENT, self.epoch.get()));
        }
        if o.fixed() {
            return self.type_error(&format!(
                "Cannot add property {}, object is not extensible",
                self.atom_name(a)
            ));
        }
        self.add(o, a, x, DEFAULT);
        Ok(())
    }

    /// Adds a property the object does not have.
    pub fn add(&'g self, o: &'g Obj<'g>, a: Atom, x: V<'g>, flags: u8) {
        if o.is_proto() {
            self.epoch.set(self.epoch.get().wrapping_add(1));
        }
        let shape = o.shape.get();
        if let Some(d) = &shape.dict {
            let mut props = shape.props.borrow_mut();
            d.borrow_mut().insert(a, props.len() as u32);
            props.push((a, flags));
            shape.id.set(next_id());
            o.set_shape(shape);
            self.push(o, props.len() - 1, x);
            return;
        }
        let n = shape.props.borrow().len();
        if n >= SHARED {
            self.own_shape(o, shape.proto);
            return self.add(o, a, x, flags);
        }
        o.set_shape(self.next_shape(shape, a, flags));
        self.push(o, n, x);
    }

    /// The value of a new property. When it is the first of an instance that
    /// does not fit, the next instances are made larger. One step for each, so
    /// that a single one that is used as a table changes little.
    #[inline(always)]
    fn push(&'g self, o: &'g Obj<'g>, n: usize, x: V<'g>) {
        if o.slots.push(n, x) {
            Self::outgrown(o);
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn outgrown(o: &'g Obj<'g>) {
        let mut root = o.shape.get();
        while let Some(p) = root.parent {
            root = p;
        }
        let more = usize::from(root.room.get()) * 2 + 1;
        root.room.set(more.min(35) as u8);
    }

    /// The shape after adding `a`.
    pub fn next_shape(&'g self, shape: &'g Shape<'g>, a: Atom, flags: u8) -> &'g Shape<'g> {
        if let Some(n) = shape
            .next
            .borrow()
            .iter()
            .find(|n| n.0 == a && n.1 == flags)
        {
            return n.2;
        }
        let mut props = Vec::with_capacity(shape.props.borrow().len() + 1);
        props.extend_from_slice(&shape.props.borrow());
        props.push((a, flags));
        let next = self
            .pools
            .shapes
            .alloc(Shape::make(Some(shape), shape.proto, props, None));
        shape.next.borrow_mut().push((a, flags, next));
        next
    }

    /// Gives the object a table of its own.
    fn own_shape(&'g self, o: &'g Obj<'g>, proto: Option<&'g Obj<'g>>) {
        let props = o.shape.get().props.borrow().clone();
        let dict = props
            .iter()
            .enumerate()
            .map(|(i, p)| (p.0, i as u32))
            .collect();
        if let Some(p) = proto {
            p.set_proto_of_some();
        }
        o.set_shape(
            self.pools
                .shapes
                .alloc(Shape::make(None, proto, props, Some(dict))),
        );
    }

    pub fn set_proto(&'g self, o: &'g Obj<'g>, proto: Option<&'g Obj<'g>>) {
        self.epoch.set(self.epoch.get().wrapping_add(1));
        self.own_shape(o, proto);
    }

    /// Defines or redefines an own property.
    pub fn define(&'g self, o: &'g Obj<'g>, a: Atom, x: V<'g>, flags: u8) {
        if flags & ACC == 0 && o.is_exotic() && matches!(self.exotic_set(o, a, x), Ok(true)) {
            return;
        }
        match o.shape.get().find(a) {
            None => self.add(o, a, x, flags),
            Some((slot, old)) => {
                if old != flags {
                    if o.shape.get().dict.is_none() {
                        self.own_shape(o, o.proto());
                    }
                    let shape = o.shape.get();
                    shape.props.borrow_mut()[slot].1 = flags;
                    shape.id.set(next_id());
                    o.set_shape(shape);
                }
                if o.is_proto() {
                    self.epoch.set(self.epoch.get().wrapping_add(1));
                }
                o.slots.set(slot, x);
            }
        }
    }

    /// Defines a getter, a setter or both, keeping the other half.
    pub fn define_acc(
        &'g self,
        o: &'g Obj<'g>,
        a: Atom,
        get: Option<V<'g>>,
        set: Option<V<'g>>,
        flags: u8,
    ) {
        let (mut g, mut s) = (V::Undef, V::Undef);
        if let Some((slot, f)) = o.shape.get().find(a)
            && f & ACC != 0
            && let V::Obj(old) = o.slot(slot)
            && let Some(old) = old.accessor()
        {
            (g, s) = old;
        }
        // An indexed accessor replaces the dense value. Otherwise the
        // fast indexed read bypasses the getter entirely.
        if let Some(items) = o.array()
            && let Some(i) = self.place(a)
        {
            if !items.set(i, V::Empty) && i < items.len() + (1 << 26) {
                items.resize(i + 1, V::Empty);
            }
        }
        let pair = [get.unwrap_or(g), set.unwrap_or(s)];
        let pair = self.pools.objs.make(self.no_proto(), Kind::Accessor, &pair, &[], 0);
        self.define(o, a, V::Obj(pair), flags & (E | C) | ACC);
    }

    pub fn delete(&'g self, o: &'g Obj<'g>, a: Atom) -> R<'g, bool> {
        if let Kind::Typed(view) = &o.kind && let Some(i) = self.typed_index(a) {
            return Ok(i >= view.live_len());
        }
        if let Some((target, handler)) = o.proxied() {
            let trap = self.get_named(V::Obj(handler), "deleteProperty")?;
            if trap.nullish() {
                return self.delete(target, a);
            }
            let removed = self.call(trap, V::Obj(handler), &[V::Obj(target), self.atom_value(a)])?.truthy();
            if removed && let Some(desc) = self.own(target, a)?
                && (desc.flags() & C == 0 || !self.extensible(target)?)
            {
                return self.type_error("Proxy cannot delete a protected property");
            }
            return Ok(removed);
        }
        if o.is_exotic()
            && let Some(done) = self.exotic_delete(o, a)?
        {
            return Ok(done);
        }
        let Some((slot, flags)) = o.shape.get().find(a) else {
            return Ok(true);
        };
        if flags & C == 0 {
            // Reflect reports a refusal. The strict delete operator throws.
            return Ok(false);
        }
        if o.is_proto() {
            self.epoch.set(self.epoch.get().wrapping_add(1));
        }
        // A new table without the property; the slots move up.
        let mut props = o.shape.get().props.borrow().clone();
        o.slots.remove(slot, props.len());
        props.remove(slot);
        let dict = props
            .iter()
            .enumerate()
            .map(|(i, p)| (p.0, i as u32))
            .collect();
        o.set_shape(
            self.pools
                .shapes
                .alloc(Shape::make(None, o.proto(), props, Some(dict))),
        );
        Ok(true)
    }

    pub fn own(&'g self, o: &'g Obj<'g>, a: Atom) -> R<'g, Option<Prop<'g>>> {
        if let Some((target, handler)) = o.proxied() {
            let trap = self.get_named(V::Obj(handler), "getOwnPropertyDescriptor")?;
            if trap.nullish() {
                return self.own(target, a);
            }
            let d = self.call(trap, V::Obj(handler), &[V::Obj(target), self.atom_value(a)])?;
            if !matches!(d, V::Obj(_) | V::Undef) {
                return self.type_error("Proxy descriptor must be an object or undefined");
            }
            let old = self.own(target, a)?;
            let V::Obj(d) = d else {
                if let Some(prop) = old && (prop.flags() & C == 0 || !self.extensible(target)?) {
                    return self.type_error("Proxy cannot hide a protected property");
                }
                return Ok(None);
            };
            let extensible = self.extensible(target)?;
            let descriptor = self.read_descriptor(d)?;
            if (old.is_none() && !extensible)
                || (descriptor.flags() & C == 0 && old.is_none_or(|p| p.flags() & C != 0))
                || (descriptor.flags() & C != 0 && old.is_some_and(|p| p.flags() & C == 0))
            {
                return self.type_error("Proxy descriptor conflicts with its target");
            }
            return Ok(Some(descriptor));
        }
        if o.is_exotic()
            && let Some(p) = self.exotic_own(o, a)?
        {
            return Ok(Some(p));
        }
        Ok(o.shape
            .get()
            .find(a)
            .map(|(slot, flags)| match o.slot(slot) {
                V::Obj(o) if flags & ACC != 0
                    && let Some((g, s)) = o.accessor() =>
                {
                    Prop::Acc(g, s, flags)
                }
                x => Prop::Data(x, flags),
            }))
    }

    pub fn has(&'g self, o: &'g Obj<'g>, a: Atom) -> R<'g, bool> {
        let mut at = Some(o);
        while let Some(o) = at {
            #[cfg(feature = "dom")]
            if let Some(view) = crate::direct::view(o) {
                return view.has(self, a);
            }
            if let Some((target, handler)) = o.proxied() {
                let trap = self.get_named(V::Obj(handler), "has")?;
                if trap.nullish() {
                    return self.has(target, a);
                }
                let found = self.call(trap, V::Obj(handler), &[V::Obj(target), self.atom_value(a)])?.truthy();
                if !found && let Some(desc) = self.own(target, a)?
                    && (desc.flags() & C == 0 || !self.extensible(target)?)
                {
                    return self.type_error("Proxy cannot hide a protected property");
                }
                return Ok(found);
            }
            if let Kind::Typed(view) = &o.kind && let Some(i) = self.typed_index(a) {
                return Ok(i < view.live_len());
            }
            if self.own(o, a)?.is_some() {
                return Ok(true);
            }
            at = o.proto();
        }
        Ok(false)
    }

    /// The own names in the order of the language, without private ones.
    pub fn own_keys(&'g self, o: &'g Obj<'g>) -> R<'g, Vec<Atom>> {
        #[cfg(feature = "dom")]
        if let Some(view) = crate::direct::view(o) {
            return view.keys(self);
        }
        if let Some((target, handler)) = o.proxied() {
            let trap = self.get_named(V::Obj(handler), "ownKeys")?;
            if trap.nullish() {
                return self.own_keys(target);
            }
            let list = self.call(trap, V::Obj(handler), &[V::Obj(target)])?;
            if !matches!(list, V::Obj(_)) { return self.type_error("Expected a list of property keys"); }
            let mut keys = Vec::new();
            let mut unique = std::collections::HashSet::new();
            for value in self.array_like(list)? {
                if !matches!(value, V::Str(_) | V::Sym(_)) {
                    return self.type_error("Property keys must be strings or symbols");
                }
                let key = self.to_key(value)?;
                if !unique.insert(key.0) { return self.type_error("Duplicate proxy key"); }
                keys.push(key);
            }
            let extensible = self.extensible(target)?;
            for key in self.own_keys(target)? {
                let prop = self.own(target, key)?;
                if !unique.remove(&key.0) && (!extensible || prop.is_some_and(|p| p.flags() & C == 0)) {
                    return self.type_error("Proxy omitted a required property key");
                }
            }
            if !extensible && !unique.is_empty() { return self.type_error("Unexpected proxy key"); }
            return Ok(keys);
        }
        let mut keys = self.exotic_keys(o);
        // For strings the virtual length precedes ordinary names, but
        // all additional numeric keys must still sort ahead of length.
        let named = if matches!(&o.kind, Kind::Boxed(v) if matches!(v.get(), V::Str(_))) {
            keys.len().saturating_sub(1)
        } else {
            keys.len()
        };
        keys.extend(
            o.shape
                .get()
                .props
                .borrow()
                .iter()
                .map(|p| p.0)
                .filter(|a| !a.is_private()),
        );
        let rest = &mut keys[named..];
        if o.func().is_some() {
            // They are there from the start, though the shape may know them
            // later than what the program added.
            let first = [self.names.length, self.names.name, self.names.prototype];
            rest.sort_by_key(|a| first.iter().position(|f| f == a).unwrap_or(first.len()));
        }
        let any = rest
            .iter()
            .any(|a| !a.is_symbol() && self.key_order(*a).is_some());
        if any || rest.iter().any(|a| a.is_symbol()) {
            rest.sort_by_key(|a| match () {
                _ if a.is_symbol() => (2, 0),
                _ => self.key_order(*a).map_or((1, 0), |i| (0, i)),
            });
        }
        Ok(keys)
    }

    /// The names `Object.keys` gives, when all objects of the shape have the
    /// same in the order of their properties.
    pub(crate) fn listed(&'g self, o: &'g Obj<'g>) -> Option<Rc<[Atom]>> {
        let shape = o.shape.get();
        if o.is_exotic() || shape.dict.is_some() {
            return None;
        }
        let mut listed = shape.listed.borrow_mut();
        let known = listed.get_or_insert_with(|| {
            let props = shape.props.borrow();
            let number = |p: &(Atom, u8)| !p.0.is_symbol() && self.key_order(p.0).is_some();
            let shown = |p: &&(Atom, u8)| p.1 & E != 0 && !p.0.is_symbol();
            (!props.iter().any(number)).then(|| props.iter().filter(shown).map(|p| p.0).collect())
        });
        known.clone()
    }

    /// Whether the object itself has the property.
    pub fn has_own(&'g self, o: &'g Obj<'g>, a: Atom) -> R<'g, bool> {
        if let Some(info) = self.seen(o, a) {
            return Ok(info & (ABSENT | 7 << DEPTH) == 0);
        }
        if !o.is_exotic()
            && let Some((slot, flags)) = o.shape.get().find(a)
        {
            let info = slot as u32 | if flags & ACC != 0 { IS_ACC } else { 0 };
            self.remember(None, o.slots.seen_as.get(), a, info);
            return Ok(true);
        }
        Ok(self.own(o, a)?.is_some())
    }

    /// The names `Object.keys` gives.
    pub fn enum_keys(&'g self, o: &'g Obj<'g>) -> R<'g, Vec<Atom>> {
        if let Some(names) = self.listed(o) {
            return Ok(names.to_vec());
        }
        // All names of a view are enumerable.
        #[cfg(feature = "dom")]
        if let Some(view) = crate::direct::view(o) {
            return view.keys(self);
        }
        let mut out = Vec::new();
        for a in self.own_keys(o)? {
            if !a.is_symbol() && self.own(o, a)?.is_some_and(|p| p.flags() & E != 0) {
                out.push(a);
            }
        }
        Ok(out)
    }

    /// Reads a property descriptor object.
    pub fn read_descriptor(&'g self, d: &'g Obj<'g>) -> R<'g, Prop<'g>> {
        let mut flags = 0;
        for (name, bit) in [("enumerable", E), ("configurable", C), ("writable", W)] {
            if self.get_named(V::Obj(d), name)?.truthy() {
                flags |= bit;
            }
        }
        let (get, set) = (
            self.get_named(V::Obj(d), "get")?,
            self.get_named(V::Obj(d), "set")?,
        );
        if self.has(d, self.atom("get"))? || self.has(d, self.atom("set"))? {
            return Ok(Prop::Acc(get, set, flags & !W | ACC));
        }
        Ok(Prop::Data(self.get_named(V::Obj(d), "value")?, flags))
    }
}

impl<'g> Obj<'g> {
    /// Has own properties that are not in its shape.
    pub fn is_exotic(&self) -> bool {
        match &self.kind {
            Kind::Boxed(v) if matches!(v.get(), V::Str(_)) => true,
            Kind::Array(_)
            | Kind::Func(..)
            | Kind::Proxy
            | Kind::Direct(_)
            | Kind::Typed(_)
            | Kind::Module(_) => true,
            #[cfg(feature = "dom")]
            Kind::Host(h) => h.exotic(),
            _ => false,
        }
    }

    /// Any name may be one of those properties, so lookups are not cached.
    pub(crate) fn is_open(&self) -> bool {
        match &self.kind {
            Kind::Proxy | Kind::Module(_) | Kind::Direct(_) => true,
            #[cfg(feature = "dom")]
            Kind::Host(h) => h.exotic(),
            _ => false,
        }
    }
}

impl<'g> crate::rt::Ctx<'g> {
    /// CanonicalNumericIndexString. A canonical but unusable number still
    /// stops prototype lookup, and writes must still convert their value.
    pub(crate) fn typed_index(&'g self, a: Atom) -> Option<usize> {
        if a.is_symbol() { return None; }
        if let Some(i) = self.atom_index(a) { return Some(i); }
        let key = self.atom_name(a);
        if key == "-0" { return Some(usize::MAX); }
        let n = crate::text::parse_number(&key);
        if crate::text::number(n) != key { return None; }
        Some(if n >= 0.0 && n.fract() == 0.0 { n as usize } else { usize::MAX })
    }

    /// The place of a name in an array, when it is one.
    fn place(&'g self, a: Atom) -> Option<usize> {
        if a.is_symbol() {
            None
        } else {
            self.atom_index(a)
        }
    }

    fn exotic_own(&'g self, o: &'g Obj<'g>, a: Atom) -> R<'g, Option<Prop<'g>>> {
        Ok(match &o.kind {
            #[cfg(feature = "dom")]
            Kind::Direct(_) if crate::direct::view(o).is_some() => {
                return crate::direct::own_of_view(self, o, a);
            }
            Kind::Direct(_) => crate::direct::own(self, o, a),
            Kind::Boxed(v) if let V::Str(s) = v.get() => {
                if a == self.names.length {
                    Some(Prop::Data(V::Num(s.len() as f64), 0))
                } else {
                    self.atom_index(a).and_then(|i| s.unit(i)).map(|u| Prop::Data(self.unit_str(u), E))
                }
            }
            Kind::Array(items) => {
                if a == self.names.length {
                    return Ok(Some(Prop::Data(V::Num(items.len() as f64), W)));
                }
                self.place(a).and_then(|i| match items.get(i) {
                    None | Some(V::Empty) => None,
                    Some(v) => Some(Prop::Data(v, if o.fixed() { E } else { DEFAULT })),
                })
            }
            Kind::Typed(v) => self
                .typed_index(a)
                .and_then(|i| v.get(self, i))
                .map(|x| Prop::Data(x, if v.immutable() { E } else { W | E | C })),
            Kind::Func(f) => {
                if o.shape.get().find(a).is_some() {
                    return Ok(None);
                }
                if a == self.names.prototype && f.kind.has_prototype()
                    && !std::ptr::eq(*f, &crate::proxy::CONSTRUCTOR)
                {
                    let p = match f.kind {
                        crate::rt::FnKind::Generator => self.alloc(crate::rt::P::Generator, Kind::Plain),
                        crate::rt::FnKind::AsyncGenerator => self.alloc(crate::rt::P::AsyncGenerator, Kind::Plain),
                        _ => self.object(),
                    };
                    if !f.kind.is_generator() {
                        self.define(p, self.names.constructor, V::Obj(o), HIDDEN);
                    }
                    self.add(o, a, V::Obj(p), W);
                    return Ok(None);
                }
                if o.settled() {
                    return Ok(None);
                }
                if a == self.names.name {
                    return Ok(Some(Prop::Data(self.str(f.name), C)));
                }
                if a == self.names.length {
                    return Ok(Some(Prop::Data(V::Num(f.len as f64), C)));
                }
                None
            }
            Kind::Module(m) => {
                let name = self.atom_name(a);
                let is = m.list.iter().find(|e| e.0 == name);
                is.map(|e| Prop::Data(m.of.vars[e.1].get(), W | E))
            }
            #[cfg(feature = "dom")]
            Kind::Host(h) => self.host_own(o, h, a)?.map(|v| Prop::Data(v, DEFAULT)),
            _ => None,
        })
    }

    /// Makes `name` and `length` of a function properties like others, before
    /// something changes or lists them: until then they take no room.
    fn settle_function(&'g self, o: &'g Obj<'g>, f: &'static FnInfo) {
        if !o.settled() {
            self.settle_as(o, f, None);
        }
    }

    fn settle_as(&'g self, o: &'g Obj<'g>, f: &'static FnInfo, name: Option<V<'g>>) {
        o.settle();
        if o.shape.get().find(self.names.length).is_none() {
            self.add(o, self.names.length, V::Num(f.len as f64), C);
        }
        if o.shape.get().find(self.names.name).is_none() {
            let name = name.unwrap_or_else(|| self.str(f.name));
            self.add(o, self.names.name, name, C);
        }
    }

    /// Names a function without a name after its property, as in
    /// `{ [key]: () => 1 }`.
    pub fn name_by_key(&'g self, f: V<'g>, a: Atom, prefix: &str) {
        let Some(info) = f.obj().and_then(|o| o.func()) else { return };
        if !info.name.is_empty() || f.obj().is_some_and(|o| o.settled()) {
            return;
        }
        let name = match self.atom_name(a) {
            n if !a.is_symbol() => n,
            n => match n.strip_prefix("Symbol(").and_then(|n| n.strip_suffix(')')) {
                None | Some("") => String::new(),
                Some(n) if a.is_private() => n.to_owned(),
                Some(n) => format!("[{n}]"),
            },
        };
        self.name_function(f, self.str(&format!("{prefix}{name}")));
    }

    /// Gives a function a name that is only known now.
    pub(crate) fn name_function(&'g self, f: V<'g>, name: V<'g>) {
        if let V::Obj(o) = f
            && let Some(info) = o.func()
        {
            self.settle_as(o, info, Some(name));
        }
    }

    /// Whether the write was to one of the own properties outside the shape.
    fn exotic_set(&'g self, o: &'g Obj<'g>, a: Atom, x: V<'g>) -> R<'g, bool> {
        match &o.kind {
            Kind::Direct(_) => Ok(crate::direct::put(self, o, a, x)),
            Kind::Func(_) if a == self.names.prototype => {
                // Materialize a lazy own prototype before checking inherited
                // descriptors such as GeneratorFunction.prototype.prototype.
                self.exotic_own(o, a)?;
                Ok(false)
            }
            Kind::Array(items) => {
                if a == self.names.length {
                    let n = self.to_num(x)?;
                    if !(0.0..=4_294_967_295.0).contains(&n) || n.fract() != 0.0 {
                        return self.range_error("Invalid array length");
                    }
                    // Arrays are dense; a far longer one is not held.
                    let n = n as usize;
                    if n > items.len() + (1 << 24) {
                        return self.range_error("Invalid array length");
                    }
                    items.resize(n, V::Empty);
                    return Ok(true);
                }
                let Some(i) = self.place(a) else {
                    return Ok(false);
                };
                if o.shape().find(a).is_some() {
                    return Ok(false);
                }
                self.put(o, i, x)?;
                Ok(true)
            }
            Kind::Typed(v) => {
                let Some(i) = self.typed_index(a) else {
                    return Ok(false);
                };
                v.set(self, i, x)?;
                Ok(true)
            }
            Kind::Func(f) => {
                if a == self.names.name || a == self.names.length {
                    self.settle_function(o, f);
                }
                Ok(false)
            }
            #[cfg(feature = "dom")]
            Kind::Host(h) => self.host_set(o, h, a, x),
            _ => Ok(false),
        }
    }

    /// Writes an element of an array.
    pub fn put(&'g self, o: &'g Obj<'g>, i: usize, x: V<'g>) -> R<'g, ()> {
        if o.fixed() {
            return self.type_error("Cannot assign to an element of a frozen array");
        }
        if let Some(items) = o.array() {
            if items.set(i, x) {
                return Ok(());
            }
            if i < items.len() + (1 << 26) {
                items.resize(i, V::Empty);
                items.push(x);
            } else {
                return self.range_error("Invalid array length");
            }
        }
        Ok(())
    }

    fn exotic_delete(&'g self, o: &'g Obj<'g>, a: Atom) -> R<'g, Option<bool>> {
        match &o.kind {
            Kind::Boxed(v) if let V::Str(s) = v.get()
                && (a == self.names.length || self.atom_index(a).is_some_and(|i| i < s.len())) =>
                Ok(Some(false)),
            Kind::Func(f) => {
                if a == self.names.name || a == self.names.length {
                    self.settle_function(o, f);
                } else if a == self.names.prototype {
                    self.exotic_own(o, a)?;
                }
                Ok(None)
            }
            Kind::Array(items) => {
                let Some(i) = self.place(a) else {
                    return Ok(None);
                };
                if o.shape().find(a).is_some() {
                    return Ok(None);
                }
                items.set(i, V::Empty);
                Ok(Some(true))
            }
            #[cfg(feature = "dom")]
            Kind::Host(h) => self.host_delete(o, h, a),
            _ => Ok(None),
        }
    }

    fn exotic_keys(&'g self, o: &'g Obj<'g>) -> Vec<Atom> {
        match &o.kind {
            Kind::Array(items) => {
                let live: Vec<usize> = items
                    .borrow()
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| !v.is_empty())
                    .map(|(i, _)| i)
                    .collect();
                live.into_iter()
                    .map(|i| self.index_atom(i))
                    .chain([self.names.length])
                    .collect()
            }
            Kind::Boxed(v) if let V::Str(s) = v.get() => (0..s.len())
                .map(|i| self.index_atom(i))
                .chain([self.names.length])
                .collect(),
            Kind::Module(m) => m.list.iter().map(|e| self.atom(e.0)).collect(),
            Kind::Direct(_) => crate::direct::keys(self, o),
            Kind::Func(f) => {
                self.settle_function(o, f);
                // Made when somebody asks for it.
                _ = self.exotic_own(o, self.names.prototype);
                Vec::new()
            }
            Kind::Typed(v) => (0..v.live_len()).map(|i| self.index_atom(i)).collect(),
            #[cfg(feature = "dom")]
            Kind::Host(h) => self.host_keys(o, h),
            _ => Vec::new(),
        }
    }
}

/// `v.#name` and `v.#name = x`. The name is another one for each time its class
/// is made, so the place keeps it beside the shape. An own property needs no
/// epoch, which is there for others.
impl<'g> crate::rt::Ctx<'g> {
    #[inline(always)]
    fn private_at<'a>(o: &'a Obj<'g>, k: V<'g>, ic: &Ic) -> Option<&'a Slot<'g>> {
        let known = matches!(k, V::Sym(a) if a.0 == ic.1.load(Relaxed));
        if known { o.slots.hit(ic.0.load(Relaxed)) } else { None }
    }

    /// Remembers where the name is, when it is a value that can be read, and
    /// with `W` written.
    fn note_private(&'g self, v: V<'g>, k: V<'g>, ic: &Ic, flags: u8) {
        if let (V::Obj(o), V::Sym(a)) = (v, k)
            && !o.is_open()
            && let Some((slot, f)) = o.shape.get().find(a)
            && f & (ACC | flags) == flags
        {
            ic.put(o.slots.seen_as.get(), slot as u32, a.0);
        }
    }

    #[inline(always)]
    pub fn private(&'g self, v: V<'g>, k: V<'g>, ic: &Ic) -> R<'g> {
        self.private_in(In::of(v), In::of(k), ic).r()
    }

    fn private_in(&'g self, v: In<'g>, k: In<'g>, ic: &Ic) -> Out<'g> {
        if let V::Obj(o) = v.v()
            && let Some(s) = Self::private_at(o, k.v(), ic)
        {
            return Out::of(Ok(s.get()));
        }
        self.private_first(v, k, ic)
    }

    #[inline(never)]
    fn private_first(&'g self, v: In<'g>, k: In<'g>, ic: &Ic) -> Out<'g> {
        self.note_private(v.v(), k.v(), ic, 0);
        self.index_in(v, k)
    }

    #[inline(always)]
    pub fn set_private(&'g self, v: V<'g>, k: V<'g>, x: V<'g>, ic: &Ic) -> R<'g, ()> {
        self.set_private_in(In::of(v), In::of(k), In::of(x), ic)
    }

    fn set_private_in(&'g self, v: In<'g>, k: In<'g>, x: In<'g>, ic: &Ic) -> R<'g, ()> {
        if let V::Obj(o) = v.v()
            && let Some(s) = Self::private_at(o, k.v(), ic)
        {
            o.slots.wrote();
            s.set(x.v());
            return Ok(());
        }
        self.note_private(v.v(), k.v(), ic, W);
        self.set_index_in(v, k, x)
    }
}

/// `v[k]` and `v[k] = x`.
impl<'g> crate::rt::Ctx<'g> {
    #[inline(always)]
    pub fn index(&'g self, v: V<'g>, k: V<'g>) -> R<'g> {
        self.index_in(In::of(v), In::of(k)).r()
    }

    pub fn index_in(&'g self, v: In<'g>, k: In<'g>) -> Out<'g> {
        if let (V::Obj(o), V::Num(n)) = (v.v(), k.v())
            && let Kind::Array(items) = &o.kind
        {
            // What is negative or no whole number of 32 bits is not found here.
            let i = crate::regs::cut(n);
            if f64::from(i) == n
                && let Some(x) = items.there(i as u32 as usize)
            {
                return Out::of(Ok(x));
            }
        }
        self.index_other(v, k)
    }

    /// The same at a place that may get names: it remembers one, and where the
    /// objects of the last shape have it.
    #[inline(always)]
    pub fn index_at(&'g self, v: V<'g>, k: V<'g>, ic: &Ic) -> R<'g> {
        self.index_at_in(In::of(v), In::of(k), ic).r()
    }

    fn index_at_in(&'g self, v: In<'g>, k: In<'g>, ic: &Ic) -> Out<'g> {
        let (V::Obj(o), V::Str(s)) = (v.v(), k.v()) else {
            return self.index_in(v, k);
        };
        let a = s.atom.get();
        // A place that has none yet has 0, as a text without a number.
        if a == ic.1.load(Relaxed)
            && let Some(x) = o.slots.hit(ic.0.load(Relaxed))
        {
            return Out::of(Ok(x.get()));
        }
        // Of a place that sees many names the first one is kept.
        let had = ic.1.load(Relaxed);
        if a != 0 && (had == 0 || had == a) {
            return self.index_first(v, k, ic);
        }
        self.index_other(v, k)
    }

    #[inline(never)]
    fn index_first(&'g self, v: In<'g>, k: In<'g>, ic: &Ic) -> Out<'g> {
        if let (V::Obj(o), V::Str(s)) = (v.v(), k.v())
            && let a = s.atom.get()
            && !o.is_open()
            && let Some((slot, f)) = o.shape.get().find(Atom(a))
            && f & ACC == 0
        {
            ic.put(o.slots.seen_as.get(), slot as u32, a);
        }
        self.index_in(v, k)
    }

    #[inline(never)]
    fn index_other(&'g self, v: In<'g>, k: In<'g>) -> Out<'g> {
        // A name that this shape was asked for before.
        if let (V::Obj(o), V::Str(s)) = (v.v(), k.v()) {
            let a = s.atom.get();
            if a != 0
                && a & Atom::DYNAMIC == 0
                && let Some(info) = self.seen(o, Atom(a))
            {
                return self.follow(v, o, info);
            }
        }
        if let (V::Str(s), V::Num(n)) = (v.v(), k.v())
            && let i = n as usize
            && i as f64 == n
            && let Some(u) = s.unit(i)
        {
            return Out::of(Ok(self.unit_str(u)));
        }
        Out::of(self.index_slow(v.v(), k.v()))
    }

    fn index_slow(&'g self, v: V<'g>, k: V<'g>) -> R<'g> {
        if let (V::Obj(o), V::Num(n)) = (v, k) {
            if let Kind::Typed(view) = &o.kind {
                let x = if n >= 0.0 && n.fract() == 0.0 {
                    view.get(self, n as usize)
                } else {
                    None
                };
                return Ok(x.unwrap_or_default());
            }
            #[cfg(feature = "dom")]
            if let Kind::Host(h) = &o.kind
                && let Some(x) = self.host_index(h, n)
            {
                return Ok(x);
            }
        }
        if let (V::Str(s), V::Num(n)) = (v, k)
            && n >= 0.0
            && n.fract() == 0.0
        {
            return Ok(s.unit(n as usize).map_or(V::Undef, |u| self.unit_str(u)));
        }
        if v.nullish() {
            return self.base(v, || self.show(k)).map(V::Obj);
        }
        let a = self.property_key(k)?;
        self.private_there(v, a)?;
        self.get_atom(v, a)
    }

    /// A `#name` is only read and written where it was defined.
    fn private_there(&'g self, v: V<'g>, a: Atom) -> R<'g, ()> {
        if !a.is_private() {
            return Ok(());
        }
        // Methods are on the prototype; what is static is on the class itself
        // and not on one that extends it.
        let there = match v {
            V::Obj(o) if o.proxied().is_some() => false,
            V::Obj(o) if o.func().is_some() => self.has_own(o, a)?,
            V::Obj(o) => self.has(o, a)?,
            _ => false,
        };
        if there { Ok(()) } else { self.type_error("The object has no such private member") }
    }

    #[inline(always)]
    pub fn set_index(&'g self, v: V<'g>, k: V<'g>, x: V<'g>) -> R<'g, ()> {
        self.set_index_in(In::of(v), In::of(k), In::of(x))
    }

    fn set_index_in(&'g self, v: In<'g>, k: In<'g>, x: In<'g>) -> R<'g, ()> {
        let (v, k, x) = (v.v(), k.v(), x.v());
        if let (V::Obj(o), V::Num(n)) = (v, k)
            && let Kind::Array(items) = &o.kind
        {
            let i = crate::regs::cut(n);
            if f64::from(i) == n && !o.fixed() && (o.shape().len() == 0 || items.there(i as u32 as usize).is_some()) && items.set(i as u32 as usize, x) {
                return Ok(());
            }
        }
        self.set_index_other(v, k, x)
    }

    #[inline(never)]
    fn set_index_other(&'g self, v: V<'g>, k: V<'g>, x: V<'g>) -> R<'g, ()> {
        // A name of an object that is used as a table.
        if let (V::Obj(o), V::Str(s)) = (v, k) {
            let a = s.atom.get();
            if a != 0 && a & Atom::DYNAMIC == 0 && self.set_known(o, Atom(a), x) {
                return Ok(());
            }
        }
        if let (V::Obj(o), V::Num(n)) = (v, k) {
            if let Kind::Array(_) = &o.kind
                && n >= 0.0
                && n.fract() == 0.0
            {
                if o.shape().len() != 0 {
                    return self.set_atom(v, self.property_key(k)?, x);
                }
                return self.put(o, n as usize, x);
            }
            if let Kind::Typed(view) = &o.kind {
                let i = if n >= 0.0 && n.fract() == 0.0 {
                    n as usize
                } else {
                    usize::MAX
                };
                return view.set(self, i, x);
            }
        }
        let a = self.property_key(k)?;
        self.private_there(v, a)?;
        self.set_atom(v, a, x)
    }
}

/// For `Cx` users that need the type.
pub type Object<'g> = &'g Obj<'g>;
pub fn object_of<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, &'g Obj<'g>> {
    match v {
        V::Obj(o) => Ok(o),
        _ => cx.type_error("not an object"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        // Every object of a page has these.
        assert_eq!(size_of::<V<'_>>(), 16);
        assert_eq!(size_of::<R<'_>>(), 16);
        println!(
            "object {} kind {} co {} promise {}",
            size_of::<Obj<'_>>(),
            size_of::<Kind<'_>>(),
            size_of::<crate::co::Co<'_>>(),
            size_of::<crate::promise::Promise<'_>>()
        );
    }

    /// The mistake the assertion is for: a kind with names of its own on the shape
    /// of plain objects.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "a cache answers for an object with properties of its own")]
    fn a_shape_shared_with_an_open_kind_is_noticed() {
        let mut vm = crate::Vm::new();
        vm.enter(|cx| {
            let a = cx.atom("missing");
            cx.get_atom(V::Obj(cx.object()), a).ok().unwrap();
            let of = [V::Obj(cx.object()), cx.var(V::Obj(cx.object()))];
            let shape = cx.object().shape();
            let open = cx.pools.objs.make(shape, Kind::Proxy, &of, &[], 0);
            let _ = cx.get_atom(V::Obj(open), a);
        });
    }
}
