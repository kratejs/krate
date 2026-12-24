//! `packages/runtime/src/signal.ts`: signals, effects, roots and the flush.
//!
//! The order of everything a page can see is that of the source: who runs
//! after whom, which microtasks are asked for, which error is thrown first.

use super::{Core, Direct, Fun, Var, effect, effect_of, signal_of};
use crate::heap::Tracer;
use crate::object::{Kind, Obj};
use crate::rt::{Cx, FnInfo, FnKind, Job, Module, P, arg};
use crate::value::{Atom, R, Thrown, V};
use smallvec::SmallVec;
use std::cell::{Cell, RefCell};

/// The subscribers of a source, in the order they came, as a `Set` has them.
#[derive(Default)]
pub struct Subs<'g> {
    list: RefCell<Vec<Option<&'g Obj<'g>>>>,
    gone: Cell<u32>,
}

impl<'g> Subs<'g> {
    fn trace(&self, t: &mut Tracer<'g>) {
        self.list.borrow().iter().flatten().for_each(|e| t.obj(e));
    }

    /// Takes one out, leaving a gap; the last one leaves none.
    fn remove(&self, at: u32) {
        let mut l = self.list.borrow_mut();
        if at as usize + 1 == l.len() {
            l.pop();
            while matches!(l.last(), Some(None)) {
                l.pop();
                self.gone.set(self.gone.get() - 1);
            }
        } else if let Some(x) = l.get_mut(at as usize) {
            *x = None;
            self.gone.set(self.gone.get() + 1);
        }
    }

    /// Closes the gaps when most of the list is gaps.
    #[inline]
    pub(super) fn tidy(&self, of: &'g Obj<'g>) {
        if self.gone.get() >= 32 {
            self.close(of);
        }
    }

    fn close(&self, of: &'g Obj<'g>) {
        // Not while a write goes through the list.
        let Ok(mut l) = self.list.try_borrow_mut() else {
            return;
        };
        if (self.gone.get() as usize) * 2 < l.len() {
            return;
        }
        l.retain(Option::is_some);
        self.gone.set(0);
        for (i, e) in l.iter().flatten().enumerate() {
            if let Some(e) = effect_of(e) {
                for s in e.sources.borrow_mut().iter_mut() {
                    if std::ptr::eq(s.0, of) {
                        s.1 = i as u32;
                    }
                }
            }
        }
    }
}

/// React state: the value of the last commit, and those before it that an
/// effect may still read.
pub struct React<'g> {
    committed: Cell<V<'g>>,
    history: RefCell<Vec<(f64, V<'g>)>>,
    /// The object `changedCells` and `historyCells` hold.
    cell: Cell<V<'g>>,
}

pub struct Signal<'g> {
    pub m: &'g Module<'g>,
    pub value: Cell<V<'g>>,
    subs: Subs<'g>,
    react: Option<Box<React<'g>>>,
}

impl<'g> Signal<'g> {
    pub fn trace(&self, t: &mut Tracer<'g>) {
        t.value(self.value.get());
        self.subs.trace(t);
        if let Some(r) = &self.react {
            t.value(r.committed.get());
            t.value(r.cell.get());
            r.history.borrow().iter().for_each(|h| t.value(h.1));
        }
    }
}

/// A memo or a derived value.
pub struct Memo<'g> {
    m: &'g Module<'g>,
    value: Cell<V<'g>>,
    subs: Subs<'g>,
    fun: V<'g>,
    /// Read for its subscriptions only.
    triggers: V<'g>,
    /// The effect state that has its sources; queued while out of date.
    node: Cell<Option<&'g Obj<'g>>>,
    /// Of a memo: settles it in the next flush even when nothing reads it.
    checker: Cell<Option<&'g Obj<'g>>>,
}

impl<'g> Memo<'g> {
    pub fn trace(&self, t: &mut Tracer<'g>) {
        t.value(self.value.get());
        t.value(self.fun);
        t.value(self.triggers);
        self.subs.trace(t);
        [self.node.get(), self.checker.get()]
            .into_iter()
            .flatten()
            .for_each(|o| t.obj(o));
    }
}

fn memo_of<'g>(o: &'g Obj<'g>) -> Option<&'g Memo<'g>> {
    match &o.kind {
        Kind::Direct(d) => match &**d {
            Direct::Memo(m) => Some(m),
            _ => None,
        },
        _ => None,
    }
}

/// The subscribers of a signal or a memo.
fn subs_of<'g>(o: &'g Obj<'g>) -> Option<&'g Subs<'g>> {
    match &o.kind {
        Kind::Direct(d) => match &**d {
            Direct::Signal(s) => Some(&s.subs),
            Direct::Memo(m) => Some(&m.subs),
            _ => None,
        },
        _ => None,
    }
}

/// What an effect does when it runs.
#[derive(Clone, Copy)]
pub enum Body<'g> {
    Js(V<'g>),
    /// Renders a region (`region.rs`).
    #[cfg(feature = "dom")]
    Region(&'g Obj<'g>),
    /// Writes an attribute (`elements.rs`).
    #[cfg(feature = "dom")]
    Binding(&'g Obj<'g>),
    /// Looks at what a hook depends on (`hooks.rs`).
    #[cfg(feature = "dom")]
    Hook(&'g Obj<'g>),
    /// Applies the properties of a spread (`spread.rs`).
    #[cfg(feature = "dom")]
    Spread(&'g Obj<'g>),
    /// Brings a memo up to date.
    Memo(&'g Obj<'g>),
    Nothing,
}

#[derive(Clone, Copy)]
pub enum Cleanup<'g> {
    Call(V<'g>),
    /// Disposes an effect made inside.
    Effect(&'g Obj<'g>),
    Memo(&'g Obj<'g>),
    /// Ends a root.
    Root(&'g Obj<'g>),
    /// Unmounts a component.
    Unmount(V<'g>),
}

impl<'g> Cleanup<'g> {
    pub fn trace(&self, t: &mut Tracer<'g>) {
        match self {
            Cleanup::Call(f) | Cleanup::Unmount(f) => t.value(*f),
            Cleanup::Effect(e) | Cleanup::Memo(e) | Cleanup::Root(e) => t.obj(e),
        }
    }
}

pub struct Effect<'g> {
    pub m: &'g Module<'g>,
    pub body: Body<'g>,
    pub host: Option<&'g Obj<'g>>,
    pub owner: V<'g>,
    pub boundary: V<'g>,
    pub scope: V<'g>,
    checked: Cell<f64>,
    /// The memo or derived value this is the state of.
    of: Cell<Option<&'g Obj<'g>>>,
    pub disposed: Cell<bool>,
    pub running: Cell<bool>,
    pub rerun: Cell<bool>,
    pub queued: Cell<bool>,
    pub root: Cell<bool>,
    pub dead: Cell<bool>,
    pub cleanups: RefCell<SmallVec<[Cleanup<'g>; 2]>>,
    /// The signals it read, and its place among their subscribers.
    pub(super) sources: RefCell<SmallVec<[(&'g Obj<'g>, u32); 2]>>,
}

impl<'g> Effect<'g> {
    pub fn trace(&self, t: &mut Tracer<'g>) {
        match self.body {
            Body::Js(f) => t.value(f),
            #[cfg(feature = "dom")]
            Body::Region(r) | Body::Binding(r) | Body::Spread(r) | Body::Hook(r) => t.obj(r),
            Body::Memo(m) => t.obj(m),
            Body::Nothing => {}
        }
        if let Some(o) = self.of.get() {
            t.obj(o);
        }
        if let Some(h) = self.host {
            t.obj(h);
        }
        [self.owner, self.boundary, self.scope]
            .iter()
            .for_each(|v| t.value(*v));
        for c in self.cleanups.borrow().iter() {
            c.trace(t);
        }
        self.sources.borrow().iter().for_each(|s| t.obj(s.0));
    }
}

fn core<'g>(cx: Cx<'g>, m: &'g Module<'g>) -> Core<'g> {
    Core::new(cx, m)
}

fn typed<'g>(cx: Cx<'g>, d: Direct<'g>) -> &'g Obj<'g> {
    cx.alloc_direct(d)
}

// Signals.

static GET: FnInfo = FnInfo::new("", |cx, env, _, _| Ok(read(cx, env[0])), 0, FnKind::Arrow);
static SET: FnInfo = FnInfo::new(
    "",
    |cx, env, _, args| write(cx, env[0], arg(args, 0)).map(|()| V::Undef),
    1,
    FnKind::Arrow,
);

/// The signal behind a getter, when `f` is one.
#[inline]
pub fn getter_of<'g>(f: V<'g>) -> Option<V<'g>> {
    match f {
        V::Obj(Obj {
            kind: Kind::Func(f),
            ..
        }) if std::ptr::eq(f.info, &GET) => f.env.first().copied(),
        _ => None,
    }
}

pub fn new_signal<'g>(c: Core<'g>, value: V<'g>, react: bool) -> V<'g> {
    let react = react.then(|| {
        Box::new(React {
            committed: Cell::new(value),
            history: RefCell::default(),
            cell: Cell::default(),
        })
    });
    let s = V::Obj(typed(
        c.cx,
        Direct::Signal(Signal {
            m: c.m,
            value: Cell::new(value),
            subs: Subs::default(),
            react,
        }),
    ));
    if let Some(Signal { react: Some(r), .. }) = signal_of(s) {
        let cell = c.cx.object();
        for (name, info) in [("commit", &COMMIT), ("prune", &PRUNE)] {
            let f = c.cx.func(info, &[s]);
            c.cx.define(cell, c.cx.atom(name), f, 7);
        }
        r.cell.set(V::Obj(cell));
    }
    s
}

static COMMIT: FnInfo = FnInfo::new(
    "commit",
    |cx, env, _, args| {
        if let Some(s) = signal_of(env[0])
            && let Some(r) = &s.react
        {
            let now = s.value.get();
            if !r.committed.get().same_value(now) {
                let mut h = r.history.borrow_mut();
                if h.is_empty() {
                    h.push((0.0, r.committed.get()));
                }
                let V::Num(at) = arg(args, 0) else {
                    return Ok(V::Undef);
                };
                h.push((at, now));
                r.committed.set(now);
                core(cx, s.m)
                    .table(Var::HistoryCells)
                    .borrow_mut()
                    .set(r.cell.get(), r.cell.get());
            }
        }
        Ok(V::Undef)
    },
    1,
    FnKind::Arrow,
);
static PRUNE: FnInfo = FnInfo::new(
    "prune",
    |_, env, _, args| {
        let Some(Signal { react: Some(r), .. }) = signal_of(env[0]) else {
            return Ok(V::Bool(false));
        };
        let V::Num(min) = arg(args, 0) else {
            return Ok(V::Bool(false));
        };
        let mut h = r.history.borrow_mut();
        let old = h.iter().skip(1).take_while(|e| e.0 <= min).count();
        h.drain(..old);
        if h.len() <= 1 {
            h.clear();
        }
        Ok(V::Bool(!h.is_empty()))
    },
    1,
    FnKind::Arrow,
);

/// Subscribes the running effect to a source.
fn track<'g>(c: Core<'g>, of: &'g Obj<'g>, subs: &Subs<'g>) {
    subs.tidy(of);
    let Some(V::Obj(top)) = c.arr(Var::Context).borrow().last().copied() else {
        return;
    };
    let Some(e) = effect_of(top) else { return };
    if e.disposed.get() {
        return;
    }
    let mut sources = e.sources.borrow_mut();
    if sources.iter().rev().any(|s| std::ptr::eq(s.0, of)) {
        return;
    }
    let mut l = subs.list.borrow_mut();
    sources.push((of, l.len() as u32));
    l.push(Some(top));
}

/// The value of a signal, as its getter gives it.
pub fn read<'g>(cx: Cx<'g>, v: V<'g>) -> V<'g> {
    let (V::Obj(of), Some(s)) = (v, signal_of(v)) else {
        return V::Undef;
    };
    let c = core(cx, s.m);
    track(c, of, &s.subs);
    if let Some(r) = &s.react {
        if let V::Num(at) = c.v(Var::SnapshotEpoch) {
            let h = r.history.borrow();
            let then = h.iter().rev().find(|e| e.0 <= at).or(h.first());
            return then.map_or(r.committed.get(), |e| e.1);
        }
        if c.num(Var::RenderDepth) == 0.0 {
            return r.committed.get();
        }
    }
    s.value.get()
}

/// A getter of a signal, for compiled code.
pub fn getter<'g>(c: Core<'g>, s: V<'g>) -> V<'g> {
    let get = c.cx.func(&GET, &[s]);
    remember(c, Var::SignalGetters, get);
    get
}

/// What the setter of a signal does.
pub fn write<'g>(cx: Cx<'g>, v: V<'g>, next: V<'g>) -> R<'g, ()> {
    let (V::Obj(of), Some(s)) = (v, signal_of(v)) else {
        return Ok(());
    };
    let next = match next {
        V::Obj(o) if o.func().is_some() => cx.call(next, V::Undef, &[s.value.get()])?,
        v => v,
    };
    put(cx, V::Obj(of), next);
    Ok(())
}

/// Gives a signal a value, which may be a function.
pub fn put<'g>(cx: Cx<'g>, v: V<'g>, next: V<'g>) {
    let (V::Obj(of), Some(s)) = (v, signal_of(v)) else {
        return;
    };
    if next.same_value(s.value.get()) {
        return;
    }
    s.value.set(next);
    let c = core(cx, s.m);
    if let Some(r) = &s.react {
        let mut changed = c.table(Var::ChangedCells).borrow_mut();
        changed.set(r.cell.get(), r.cell.get());
    }
    notify(c, of, s.react.is_some());
}

fn notify<'g>(c: Core<'g>, of: &'g Obj<'g>, react: bool) {
    let Some(subs) = subs_of(of) else { return };
    subs.tidy(of);
    let pending = c.arr(Var::Pending);
    for x in subs.list.borrow().iter().flatten() {
        let Some(e) = effect_of(x) else { continue };
        if e.disposed.get() {
            continue;
        }
        if let Some(memo) = e.of.get() {
            mark(c, e, memo, react);
        } else if e.running.get() {
            // One more run after this one, and no further.
            e.rerun.set(true);
        } else if !e.queued.replace(true) {
            pending.borrow_mut().push(V::Obj(x));
        }
    }
    schedule(c, react);
}

/// `createSignal`; one that is persisted is left to the compiled function.
pub fn create_signal<'g>(cx: Cx<'g>, m: &'g Module<'g>, args: &[V<'g>]) -> Option<R<'g>> {
    let options = arg(args, 1);
    let mut react = false;
    if !options.nullish() {
        let flag = |name: &str| cx.get_named(options, name).map(V::truthy);
        match (flag("persist"), flag("react")) {
            (Ok(false), Ok(r)) => react = r,
            (Ok(true), _) => return None,
            _ => return Some(Err(Thrown)),
        }
    }
    let c = core(cx, m);
    let s = new_signal(c, arg(args, 0), react);
    let get = getter(c, s);
    Some(Ok(cx.array(vec![get, cx.func(&SET, &[s])])))
}

/// `createSignal` of a build without persistence.
pub fn create_plain_signal<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    create_signal(cx, m, args).unwrap_or_else(|| {
        let e = cx.error(
            P::Error,
            "[krate] signal persistence was left out of this build: the build found no code that uses it",
        );
        cx.throw(e)
    })
}

/// `sources.add` as a compiled signal calls it: `env` has the effect.
static ADD_SOURCE: FnInfo = FnInfo::new(
    "add",
    |_, env, _, args| {
        if let (Some(e), V::Obj(set)) = (effect(env[0]), arg(args, 0)) {
            let mut all = e.sources.borrow_mut();
            if !all.iter().any(|s| std::ptr::eq(s.0, set)) {
                all.push((set, 0));
            }
        }
        Ok(V::Undef)
    },
    1,
    FnKind::Arrow,
);
static MARK: FnInfo = FnInfo::new(
    "mark",
    |cx, env, _, args| {
        if let Some(e) = effect(env[0])
            && let Some(memo) = e.of.get()
        {
            mark(core(cx, e.m), e, memo, arg(args, 0).truthy());
        }
        Ok(V::Undef)
    },
    1,
    FnKind::Arrow,
);

/// What an effect does, as a function.
static RUN_BODY: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| match (env[0], effect(env[0])) {
        (V::Obj(_), Some(e)) => body(core(cx, e.m), e),
        _ => Ok(V::Undef),
    },
    0,
    FnKind::Arrow,
);
/// A cleanup, as a function: `env` has its kind and what it ends.
static CLEAN: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        let (Some(e), V::Num(kind)) = (effect(env[0]), env[1]) else {
            return Ok(V::Undef);
        };
        let what = match (kind as u8, env[2]) {
            (0, V::Obj(o)) => Cleanup::Effect(o),
            (1, V::Obj(o)) => Cleanup::Memo(o),
            (2, V::Obj(o)) => Cleanup::Root(o),
            (_, v) => Cleanup::Unmount(v),
        };
        run_cleanup(core(cx, e.m), what).map(|()| V::Undef)
    },
    0,
    FnKind::Arrow,
);
static ADD_CLEANUP: FnInfo = FnInfo::new(
    "push",
    |_, env, _, args| {
        if let Some(e) = effect(env[0]) {
            let mut all = e.cleanups.borrow_mut();
            all.extend(args.iter().map(|f| Cleanup::Call(*f)));
        }
        Ok(V::Undef)
    },
    1,
    FnKind::Arrow,
);
static TAKE_CLEANUPS: FnInfo = FnInfo::new(
    "splice",
    |cx, env, _, _| {
        let Some(e) = effect(env[0]) else {
            return Ok(cx.array(Vec::new()));
        };
        let all = std::mem::take(&mut *e.cleanups.borrow_mut());
        let all = all.into_iter().map(|c| match c {
            Cleanup::Call(f) => f,
            Cleanup::Effect(o) => cleaner(cx, env[0], 0.0, V::Obj(o)),
            Cleanup::Memo(o) => cleaner(cx, env[0], 1.0, V::Obj(o)),
            Cleanup::Root(o) => cleaner(cx, env[0], 2.0, V::Obj(o)),
            Cleanup::Unmount(v) => cleaner(cx, env[0], 3.0, v),
        });
        Ok(cx.array(all.collect()))
    },
    1,
    FnKind::Arrow,
);

fn cleaner<'g>(cx: Cx<'g>, e: V<'g>, kind: f64, v: V<'g>) -> V<'g> {
    cx.func(&CLEAN, &[e, V::Num(kind), v])
}

/// The members of an effect that compiled code of the runtime uses, where the
/// minifier put a function of it into another: `fn`, `sources`, `cleanups`
/// and `mark`.
pub(super) fn member<'g>(cx: Cx<'g>, o: &'g Obj<'g>, e: &Effect<'g>, name: &str) -> V<'g> {
    let with = |all: &[(&str, &'static FnInfo)]| {
        let to = cx.object();
        for (name, info) in all {
            cx.define(to, cx.atom(name), cx.func(info, &[V::Obj(o)]), 7);
        }
        V::Obj(to)
    };
    match name {
        "sources" => with(&[("add", &ADD_SOURCE)]),
        "cleanups" => with(&[("push", &ADD_CLEANUP), ("splice", &TAKE_CLEANUPS)]),
        "fn" => match e.body {
            Body::Js(f) => f,
            _ => cx.func(&RUN_BODY, &[V::Obj(o)]),
        },
        _ if e.of.get().is_some() => cx.func(&MARK, &[V::Obj(o)]),
        _ => V::Undef,
    }
}

// Owners and scopes.

pub(super) fn current_scope<'g>(c: Core<'g>) -> V<'g> {
    if let Some(e) = c.arr(Var::Context).borrow().last().and_then(|t| effect(*t)) {
        return e.scope;
    }
    let scope = c.v(Var::RouteScope);
    if !matches!(scope, V::Null) {
        return scope;
    }
    match c.v(Var::CurrentOwner) {
        V::Null => V::Null,
        o => {
            let known = c.table(Var::OwnerScopes).borrow().get(o);
            known.filter(|s| !s.nullish()).unwrap_or(V::Null)
        }
    }
}

pub fn krate_current_scope<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, _: &[V<'g>]) -> R<'g> {
    Ok(current_scope(core(cx, m)))
}

pub(super) fn tag_owner<'g>(c: Core<'g>, owner: V<'g>, scope: V<'g>) {
    let mut t = c.table(Var::OwnerScopes).borrow_mut();
    if !matches!(owner, V::Null) && !t.has(owner) {
        t.set(owner, scope);
    }
}

fn boundary<'g>(c: Core<'g>) -> R<'g> {
    match c.v(Var::OwnerHooks) {
        h @ V::Obj(_) => c.cx.call_named(h, "current", &[]),
        _ => Ok(V::Null),
    }
}

pub fn new_effect<'g>(c: Core<'g>, body: Body<'g>) -> R<'g, &'g Obj<'g>> {
    let cx = c.cx;
    let scope = current_scope(c);
    let owner = c.v(Var::CurrentOwner);
    let host = match c.v(Var::Host) {
        V::Obj(h) => Some(h),
        _ if owner.nullish() => None,
        _ => cx.get_named(owner, "host")?.obj(),
    };
    let e = typed(
        cx,
        Direct::Effect(Effect {
            m: c.m,
            body,
            host,
            owner,
            boundary: boundary(c)?,
            scope,
            checked: Cell::new(-1.0),
            of: Cell::new(None),
            disposed: Cell::new(false),
            running: Cell::new(false),
            rerun: Cell::new(false),
            queued: Cell::new(false),
            root: Cell::new(false),
            dead: Cell::new(false),
            cleanups: RefCell::default(),
            sources: RefCell::default(),
        }),
    );
    if !matches!(owner, V::Null) {
        tag_owner(c, owner, scope);
        let known = c.table(Var::OwnerEffects).borrow().get(owner);
        let set = known.unwrap_or_else(|| {
            let set = V::Obj(cx.alloc(P::Set, Kind::Set(RefCell::default())));
            c.table(Var::OwnerEffects).borrow_mut().set(owner, set);
            set
        });
        if let V::Obj(Obj {
            kind: Kind::Set(t), ..
        }) = set
        {
            t.borrow_mut().set(V::Obj(e), V::Obj(e));
        }
    }
    Ok(e)
}

pub fn new_effect_state<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    new_effect(core(cx, m), Body::Js(arg(args, 0))).map(V::Obj)
}

// Disposal.

pub(super) fn run_cleanup<'g>(c: Core<'g>, f: Cleanup<'g>) -> R<'g, ()> {
    match f {
        Cleanup::Call(f) => c.cx.call(f, V::Undef, &[]).map(drop),
        Cleanup::Root(o) => {
            end_root(c.cx, o);
            Ok(())
        }
        #[cfg(feature = "dom")]
        Cleanup::Unmount(o) => super::render::end_owner(c, o),
        #[cfg(not(feature = "dom"))]
        Cleanup::Unmount(_) => Ok(()),
        Cleanup::Effect(e) => {
            let r = dispose_effect(c, e);
            c.table(Var::AllEffects).borrow_mut().delete(V::Obj(e));
            r
        }
        Cleanup::Memo(o) => {
            let Some(m) = memo_of(o) else { return Ok(()) };
            let states = [m.node.get(), m.checker.get()];
            if states[0]
                .and_then(effect_of)
                .is_some_and(|e| e.disposed.get())
            {
                return Ok(());
            }
            states
                .into_iter()
                .flatten()
                .try_for_each(|e| run_cleanup(c, Cleanup::Effect(e)))
        }
    }
}

/// Runs every cleanup in order; the first error is thrown once all have run,
/// the others are logged.
fn run_cleanups<'g>(c: Core<'g>, e: &Effect<'g>) -> R<'g, ()> {
    if e.cleanups.borrow().is_empty() {
        return Ok(());
    }
    let mut first = None;
    for f in std::mem::take(&mut *e.cleanups.borrow_mut()) {
        if run_cleanup(c, f).is_err() {
            let err = c.cx.caught();
            match first {
                None => first = Some(err),
                Some(_) => c.complain(err),
            }
        }
    }
    match first {
        Some(e) => c.cx.throw(e),
        None => Ok(()),
    }
}

fn unsubscribe<'g>(o: &'g Obj<'g>, e: &Effect<'g>) {
    for (of, at) in std::mem::take(&mut *e.sources.borrow_mut()) {
        if let Some(s) = subs_of(of) {
            s.remove(at);
        } else if let Kind::Set(s) = &of.kind {
            // Of a signal that is still JavaScript.
            s.borrow_mut().delete(V::Obj(o));
        }
    }
}

pub fn dispose_effect<'g>(c: Core<'g>, o: &'g Obj<'g>) -> R<'g, ()> {
    let Some(e) = effect_of(o) else {
        return Ok(());
    };
    if e.disposed.replace(true) {
        return Ok(());
    }
    e.queued.set(false);
    forget(c, e, o);
    unsubscribe(o, e);
    run_cleanups(c, e)
}

/// Takes an effect off the list of its owner.
fn forget<'g>(c: Core<'g>, e: &Effect<'g>, o: &'g Obj<'g>) {
    if matches!(e.owner, V::Null) {
        return;
    }
    let known = c.table(Var::OwnerEffects).borrow().get(e.owner);
    if let Some(V::Obj(Obj {
        kind: Kind::Set(t), ..
    })) = known
    {
        t.borrow_mut().delete(V::Obj(o));
    }
}

pub fn dispose<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    match arg(args, 0) {
        V::Obj(e) => dispose_effect(core(cx, m), e).map(|()| V::Undef),
        _ => Ok(V::Undef),
    }
}

pub fn dispose_quietly<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = core(cx, m);
    if let V::Obj(e) = arg(args, 0)
        && dispose_effect(c, e).is_err()
    {
        c.complain(cx.caught());
    }
    Ok(V::Undef)
}

static DISPOSE: FnInfo = FnInfo::new(
    "dispose",
    |cx, env, _, _| {
        if let V::Obj(o) = env[0]
            && let Some(e) = effect_of(o)
        {
            run_cleanup(core(cx, e.m), Cleanup::Effect(o))?;
        }
        Ok(V::Undef)
    },
    0,
    FnKind::Arrow,
);

/// The function that disposes an effect.
pub fn disposer<'g>(cx: Cx<'g>, e: &'g Obj<'g>) -> V<'g> {
    cx.func(&DISPOSE, &[V::Obj(e)])
}

// Effects.

/// Makes an effect and runs it.
pub fn start_effect<'g>(c: Core<'g>, body: Body<'g>) -> R<'g, &'g Obj<'g>> {
    let o = new_effect(c, body)?;
    c.table(Var::AllEffects)
        .borrow_mut()
        .set(V::Obj(o), V::Obj(o));
    let owner = c.arr(Var::Context).borrow().last().copied();
    if let Some(e) = effect_of(o)
        && !e.boundary.nullish()
    {
        let hooks = c.v(Var::OwnerHooks);
        let dispose = disposer(c.cx, o);
        c.cx.call_named(hooks, "cleanup", &[e.boundary, dispose])?;
    }
    run_effect(c, o)?;
    if let Some(of) = owner.and_then(effect) {
        if !of.disposed.get() {
            of.cleanups.borrow_mut().push(Cleanup::Effect(o));
        } else if of.root.get() {
            add_cleanup(c, of, Cleanup::Effect(o))?;
        }
    }
    Ok(o)
}

pub fn create_effect<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let o = start_effect(core(cx, m), Body::Js(arg(args, 0)))?;
    Ok(disposer(cx, o))
}

fn add_cleanup<'g>(c: Core<'g>, of: &Effect<'g>, f: Cleanup<'g>) -> R<'g, ()> {
    if of.dead.get() {
        return run_cleanup(c, f);
    }
    of.cleanups.borrow_mut().push(f);
    Ok(())
}

/// `addOwnerCleanup`.
pub fn add_owner_cleanup<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if let Some(e) = effect(arg(args, 0)) {
        add_cleanup(core(cx, m), e, Cleanup::Call(arg(args, 1)))?;
    }
    Ok(V::Undef)
}

pub fn on_cleanup<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let (c, f) = (core(cx, m), arg(args, 0));
    let top = c.arr(Var::Context).borrow().last().copied();
    if let Some(e) = top.and_then(effect) {
        add_cleanup(c, e, Cleanup::Call(f))?;
        return Ok(V::Undef);
    }
    let of = boundary(c)?;
    if !of.nullish() {
        cx.call_named(c.v(Var::OwnerHooks), "cleanup", &[of, f])?;
        return Ok(V::Undef);
    }
    let scope = current_scope(c);
    let owner = c.v(Var::CurrentOwner);
    if matches!(owner, V::Null) {
        let entry = cx.object();
        cx.define(entry, cx.atom("fn"), f, 7);
        cx.define(entry, cx.atom("scope"), scope, 7);
        c.arr(Var::RootCleanups).borrow_mut().push(V::Obj(entry));
        return Ok(V::Undef);
    }
    tag_owner(c, owner, scope);
    let known = c.table(Var::OwnerCleanups).borrow().get(owner);
    if let Some(V::Obj(Obj {
        kind: Kind::Array(a),
        ..
    })) = known
    {
        a.borrow_mut().push(f);
    } else {
        let list = cx.array(vec![f]);
        c.table(Var::OwnerCleanups).borrow_mut().set(owner, list);
    }
    Ok(V::Undef)
}

/// `routeOwnerError`: whether the owner of the effect took the error.
fn route<'g>(c: Core<'g>, e: &Effect<'g>, err: V<'g>) -> R<'g, bool> {
    route_to(c, e.boundary, e.owner, err)
}

fn route_to<'g>(c: Core<'g>, boundary: V<'g>, owner: V<'g>, err: V<'g>) -> R<'g, bool> {
    let hooks = c.v(Var::OwnerHooks);
    if hooks.nullish() {
        return Ok(false);
    }
    if boundary.truthy() {
        let r = c.cx.call_named(hooks, "error", &[boundary, err])?;
        return Ok(r.truthy());
    }
    if owner.nullish() || !c.cx.get_named(hooks, "route")?.truthy() {
        return Ok(false);
    }
    let r = c.cx.call_named(hooks, "route", &[owner, err])?;
    Ok(r.truthy())
}

pub fn route_owner_error<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    // An effect, or an entry of a ref with the same members.
    let (c, of) = (core(cx, m), arg(args, 0));
    let member = |name: &str| cx.get_named(of, name);
    let to = (member("boundaryOwner")?, member("owner")?);
    route_to(c, to.0, to.1, arg(args, 1)).map(V::Bool)
}

/// What an effect does, and the cleanup it gives.
fn body<'g>(c: Core<'g>, e: &Effect<'g>) -> R<'g> {
    Ok(match e.body {
        Body::Js(f) => c.cx.call(f, V::Undef, &[])?,
        #[cfg(feature = "dom")]
        Body::Region(r) => {
            super::region::render(c, r)?;
            V::Undef
        }
        #[cfg(feature = "dom")]
        Body::Hook(h) => {
            super::hooks::check(c, h)?;
            V::Undef
        }
        #[cfg(feature = "dom")]
        Body::Spread(s) => {
            super::spread::apply(c, s)?;
            V::Undef
        }
        #[cfg(feature = "dom")]
        Body::Binding(b) => {
            super::elements::bind(c, b)?;
            V::Undef
        }
        Body::Memo(m) => {
            pull(c, m)?;
            V::Undef
        }
        Body::Nothing => V::Undef,
    })
}

/// `runEffect`, for compiled code.
pub fn run<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if let V::Obj(o) = arg(args, 0) {
        run_effect(core(cx, m), o)?;
    }
    Ok(V::Undef)
}

/// `unsubscribe`, for compiled code.
pub fn forget_sources<'g>(_: Cx<'g>, _: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if let V::Obj(o) = arg(args, 0)
        && let Some(e) = effect_of(o)
    {
        unsubscribe(o, e);
    }
    Ok(V::Undef)
}

/// `settleSources`, for compiled code.
pub fn settle<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if let Some(e) = effect(arg(args, 0)) {
        settle_sources(core(cx, m), e)?;
    }
    Ok(V::Undef)
}

pub fn run_effect<'g>(c: Core<'g>, o: &'g Obj<'g>) -> R<'g, ()> {
    let Some(e) = effect_of(o) else {
        return Ok(());
    };
    e.running.set(true);
    let owner = c.swap(Var::CurrentOwner, e.owner);
    let host = c.swap(Var::Host, V::Obj(o));
    c.add(Var::RenderDepth, 1.0);
    let epoch = c.swap(Var::SnapshotEpoch, V::Null);
    let mut pushed = false;
    let r = run_cleanups(c, e).and_then(|()| {
        unsubscribe(o, e);
        c.arr(Var::Context).borrow_mut().push(V::Obj(o));
        pushed = true;
        let after = body(c, e)?;
        if let V::Obj(f) = after
            && f.func().is_some()
        {
            e.cleanups.borrow_mut().push(Cleanup::Call(after));
        }
        Ok(())
    });
    let r = r.or_else(|Thrown| {
        let err = c.cx.caught();
        match route(c, e, err) {
            Ok(true) => Ok(()),
            Ok(false) => c.cx.throw(err),
            Err(t) => Err(t),
        }
    });
    c.s(Var::SnapshotEpoch, epoch);
    c.add(Var::RenderDepth, -1.0);
    c.s(Var::CurrentOwner, owner);
    c.s(Var::Host, host);
    if pushed {
        c.arr(Var::Context).borrow_mut().pop();
    }
    e.running.set(false);
    r
}

// Roots and mounts.

static END_ROOT: FnInfo = FnInfo::new(
    "dispose",
    |cx, env, _, _| {
        if let V::Obj(o) = env[0] {
            end_root(cx, o);
        }
        Ok(V::Undef)
    },
    0,
    FnKind::Arrow,
);

pub fn end_root<'g>(cx: Cx<'g>, o: &'g Obj<'g>) {
    let Some(e) = effect_of(o) else { return };
    if e.dead.replace(true) {
        return;
    }
    let c = core(cx, e.m);
    forget(c, e, o);
    for f in std::mem::take(&mut *e.cleanups.borrow_mut()) {
        if run_cleanup(c, f).is_err() {
            c.complain(cx.caught());
        }
    }
}

pub fn create_root<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = core(cx, m);
    let o = new_effect(c, Body::Nothing)?;
    if let Some(e) = effect_of(o) {
        e.disposed.set(true);
        e.root.set(true);
    }
    let end = cx.func(&END_ROOT, &[V::Obj(o)]);
    c.arr(Var::Context).borrow_mut().push(V::Obj(o));
    let r = cx.call(arg(args, 0), V::Undef, &[end]);
    c.arr(Var::Context).borrow_mut().pop();
    r
}

static HOSTED: FnInfo = FnInfo::new(
    "",
    |cx, env, _, args| {
        let c = core(
            cx,
            match env[1] {
                V::Obj(Obj {
                    kind: Kind::Module(m, _),
                    ..
                }) => m,
                _ => return Ok(V::Undef),
            },
        );
        let was = c.swap(Var::Host, env[2]);
        let r = cx.call(env[0], V::Undef, args);
        c.s(Var::Host, was);
        r
    },
    0,
    FnKind::Arrow,
);

/// `onMount`, with the queue `flushMounts` empties.
pub fn on_mount<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = core(cx, m);
    let module = cx.namespace(m.info);
    let hosted = cx.func(&HOSTED, &[arg(args, 0), module, c.v(Var::Host)]);
    let entry = cx.object();
    let owner = c.arr(Var::Context).borrow().last().copied();
    for (name, v) in [
        ("fn", hosted),
        ("owner", owner.unwrap_or_default()),
        ("boundary", boundary(c)?),
        ("scope", current_scope(c)),
        ("component", c.v(Var::CurrentOwner)),
    ] {
        cx.define(entry, cx.atom(name), v, 7);
    }
    c.arr(Var::MountQueue).borrow_mut().push(V::Obj(entry));
    if !c.on(Var::MountScheduled) {
        c.s(Var::MountScheduled, V::Bool(true));
        let f = cx.func(&FLUSH_MOUNTS, &[module]);
        cx.jobs.borrow_mut().push_back(Job::Call(f, Vec::new()));
    }
    Ok(V::Undef)
}

pub(super) fn module_of<'g>(v: V<'g>) -> Option<&'g Module<'g>> {
    match v {
        V::Obj(Obj {
            kind: Kind::Module(m, _),
            ..
        }) => Some(m),
        _ => None,
    }
}

static FLUSH_MOUNTS: FnInfo = FnInfo::new(
    "flushMounts",
    |cx, env, _, _| match module_of(env[0]) {
        Some(m) => flush_mounts(cx, m, V::Undef, &[]),
        None => Ok(V::Undef),
    },
    0,
    FnKind::Arrow,
);

pub fn flush_mounts<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, _: &[V<'g>]) -> R<'g> {
    let c = core(cx, m);
    c.s(Var::MountScheduled, V::Bool(false));
    let queue = std::mem::take(&mut *c.arr(Var::MountQueue).borrow_mut());
    for entry in queue {
        let module = cx.namespace(m.info);
        let run = cx.func(&MOUNT, &[module, entry]);
        let boundary = cx.get_named(entry, "boundary")?;
        let hooks = c.v(Var::OwnerHooks);
        let go = if boundary.truthy() && !hooks.nullish() {
            cx.func(&BOUNDED, &[hooks, boundary, run])
        } else {
            run
        };
        let component = cx.get_named(entry, "component")?;
        let gate = c.v(Var::MountGate);
        if gate.truthy() && !component.nullish() {
            cx.call(gate, V::Undef, &[component, go])?;
        } else {
            cx.call(go, V::Undef, &[])?;
        }
    }
    Ok(V::Undef)
}

static BOUNDED: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| cx.call_named(env[0], "run", &[env[1], env[2]]),
    0,
    FnKind::Arrow,
);

static MOUNT: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        let Some(m) = module_of(env[0]) else {
            return Ok(V::Undef);
        };
        let (c, entry) = (core(cx, m), env[1]);
        let f = cx.get_named(entry, "fn")?;
        let Some(owner) = effect(cx.get_named(entry, "owner")?) else {
            let scope = c.swap(Var::RouteScope, cx.get_named(entry, "scope")?);
            let component = cx.get_named(entry, "component")?;
            let was = c.swap(Var::CurrentOwner, component);
            let r = cx.call(f, V::Undef, &[]);
            c.s(Var::RouteScope, scope);
            c.s(Var::CurrentOwner, was);
            return r.map(|_| V::Undef);
        };
        if owner.dead.get() || (!owner.root.get() && owner.disposed.get()) {
            return Ok(V::Undef);
        }
        // Gets the cleanups the callback registers, and none of its reads.
        let o = new_effect(c, Body::Nothing)?;
        let Some(e) = effect_of(o) else {
            return Ok(V::Undef);
        };
        e.disposed.set(true);
        c.arr(Var::Context).borrow_mut().push(V::Obj(o));
        let r = cx.call(f, V::Undef, &[]);
        c.arr(Var::Context).borrow_mut().pop();
        r?;
        for f in std::mem::take(&mut *e.cleanups.borrow_mut()) {
            add_cleanup(c, owner, f)?;
        }
        Ok(V::Undef)
    },
    0,
    FnKind::Arrow,
);

// The flush.

pub(super) const DISCRETE: &[&str] = &[
    "auxclick",
    "beforeinput",
    "blur",
    "cancel",
    "change",
    "click",
    "close",
    "compositionend",
    "compositionstart",
    "compositionupdate",
    "contextmenu",
    "copy",
    "cut",
    "dblclick",
    "dragend",
    "dragstart",
    "drop",
    "focusin",
    "focusout",
    "input",
    "invalid",
    "keydown",
    "keypress",
    "keyup",
    "mousedown",
    "mouseup",
    "paste",
    "pause",
    "play",
    "pointercancel",
    "pointerdown",
    "pointerup",
    "ratechange",
    "reset",
    "resize",
    "seeked",
    "select",
    "submit",
    "touchcancel",
    "touchend",
    "touchstart",
    "volumechange",
    "focus",
];

pub fn in_discrete_event(c: Core<'_>) -> bool {
    if c.num(Var::DiscreteDispatch) > 0.0 {
        return true;
    }
    #[cfg(feature = "dom")]
    if let Some(kind) = crate::dom::current_event(c.cx) {
        return c.discrete(kind);
    }
    false
}

static RUN_FLUSH: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        if let Some(m) = module_of(env[0]) {
            let c = core(cx, m);
            if env[1].strict_eq(c.v(Var::FlushToken)) {
                flush(c)?;
            }
        }
        Ok(V::Undef)
    },
    0,
    FnKind::Arrow,
);

fn schedule<'g>(c: Core<'g>, react: bool) {
    let cx = c.cx;
    let transition = c.num(Var::TransitionWrites) > 0.0;
    let discrete = !transition && in_discrete_event(c);
    if discrete {
        c.s(Var::SyncLane, V::Bool(true));
    }
    let micro = !(react || transition)
        || discrete
        || c.num(Var::Committing) > 0.0
        || c.num(Var::RenderDepth) > 0.0;
    let mode = c.num(Var::FlushMode);
    if mode == 1.0 || (!micro && mode == 2.0) {
        return;
    }
    let token = V::Num(c.add(Var::FlushToken, 1.0));
    let run = cx.func(&RUN_FLUSH, &[cx.namespace(c.m.info), token]);
    if micro {
        c.s(Var::FlushMode, V::Num(1.0));
        cx.jobs.borrow_mut().push_back(Job::Call(run, Vec::new()));
        return;
    }
    c.s(Var::FlushMode, V::Num(2.0));
    let window = V::Obj(cx.global());
    if cx
        .call_named(window, "setTimeout", &[run, V::Num(0.0)])
        .is_err()
    {
        cx.caught();
        c.s(Var::FlushMode, V::Num(1.0));
        cx.jobs.borrow_mut().push_back(Job::Call(run, Vec::new()));
    }
}

pub fn schedule_flush<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    schedule(core(cx, m), arg(args, 0).truthy());
    Ok(V::Undef)
}

/// The errors of a flush: the first is thrown at its end, the others logged.
struct Errors<'g>(Option<V<'g>>);

impl<'g> Errors<'g> {
    fn add(&mut self, c: Core<'g>) {
        let e = c.cx.caught();
        match self.0 {
            None => self.0 = Some(e),
            Some(_) => c.complain(e),
        }
    }
    fn keep(&mut self, c: Core<'g>, r: R<'g, ()>) {
        if r.is_err() {
            self.add(c);
        }
    }
    fn end(self, c: Core<'g>) -> R<'g, ()> {
        match self.0 {
            Some(e) => c.cx.throw(e),
            None => Ok(()),
        }
    }
}

/// Runs what an effect lives in and is waiting to run, outermost first.
fn settle_hosts<'g>(c: Core<'g>, e: &Effect<'g>, errors: &mut Errors<'g>) {
    let Some(outer) = e.host else { return };
    let Some(h) = effect_of(outer) else { return };
    settle_hosts(c, h, errors);
    let r = if h.queued.get() {
        Ok(())
    } else {
        settle_sources(c, h)
    };
    let of = h.of.get();
    // The memo that failed is in the queue itself and reports it.
    if r.and_then(|()| match of {
        Some(m) if h.queued.get() => pull(c, m),
        _ => Ok(()),
    })
    .is_err()
    {
        c.cx.caught();
    }
    if of.is_none() {
        run_queued(c, outer, errors);
    }
}

fn run_queued<'g>(c: Core<'g>, o: &'g Obj<'g>, errors: &mut Errors<'g>) {
    let Some(e) = effect_of(o) else { return };
    // An effect that writes what it reads runs once more, no further.
    let mut again = false;
    while e.queued.get() {
        settle_hosts(c, e, errors);
        if !e.queued.get() {
            return;
        }
        e.queued.set(false);
        e.rerun.set(false);
        let r = run_effect(c, o);
        errors.keep(c, r);
        if again {
            return;
        }
        if e.rerun.get() && !e.disposed.get() {
            e.queued.set(true);
        }
        again = true;
    }
}

pub fn flush(c: Core<'_>) -> R<'_, ()> {
    c.add(Var::FlushDepth, 1.0);
    let host = c.swap(Var::Host, V::Null);
    let r = flush_inner(c);
    c.s(Var::Host, host);
    c.add(Var::FlushDepth, -1.0);
    r
}

fn call_all<'g>(c: Core<'g>, list: Var, errors: &mut Option<&mut Errors<'g>>) -> R<'g, ()> {
    let mut i = 0;
    while let Some(f) = {
        let f = c.arr(list).borrow().get(i).copied();
        f
    } {
        i += 1;
        if let Err(t) = c.cx.call(f, V::Undef, &[]) {
            match errors {
                Some(e) => e.add(c),
                None => return Err(t),
            }
        }
    }
    Ok(())
}

fn flush_inner<'g>(c: Core<'g>) -> R<'g, ()> {
    let pending = c.arr(Var::Pending);
    let settled = || {
        c.s(Var::FlushMode, V::Num(0.0));
        c.add(Var::FlushToken, 1.0);
    };
    settled();
    let mut errors = Errors(None);
    call_all(c, Var::BeforeFlushHooks, &mut None)?;
    let mut pass = 0;
    while !pending.borrow().is_empty() && pass < 100 {
        pass += 1;
        let effects = std::mem::take(&mut *pending.borrow_mut());
        // The queue keeps its room for the next writes.
        c.add(Var::RenderDepth, 1.0);
        let epoch = c.swap(Var::SnapshotEpoch, V::Null);
        for e in &effects {
            if let V::Obj(o) = e {
                run_queued(c, o, &mut errors);
            }
        }
        c.s(Var::SnapshotEpoch, epoch);
        c.add(Var::RenderDepth, -1.0);
        let last = c.arr(Var::LastPassEffects);
        *last.borrow_mut() = effects;
    }
    if !pending.borrow().is_empty() {
        let r = abort_loop(c);
        errors.keep(c, r);
    }
    if pending.borrow().is_empty() {
        settled();
        call_all(c, Var::SettleHooks, &mut Some(&mut errors))?;
        if !pending.borrow().is_empty() {
            if c.num(Var::SettleDepth) >= 50.0 && abort_loop(c).is_err() {
                errors.add(c);
                return errors.end(c);
            }
            c.add(Var::SettleDepth, 1.0);
            let r = flush(c);
            errors.keep(c, r);
            c.add(Var::SettleDepth, -1.0);
            return errors.end(c);
        }
        let r = after_flush(c);
        errors.keep(c, r);
    }
    errors.end(c)
}

fn abort_loop<'g>(c: Core<'g>) -> R<'g, ()> {
    let cx = c.cx;
    let looping = std::mem::take(&mut *c.arr(Var::Pending).borrow_mut());
    for e in looping.iter().filter_map(|e| effect(*e)) {
        e.queued.set(false);
    }
    c.s(Var::FlushMode, V::Num(0.0));
    c.add(Var::FlushToken, 1.0);
    let last = std::mem::take(&mut *c.arr(Var::LastPassEffects).borrow_mut());
    let culprits = if looping.is_empty() { last } else { looping };
    let mut names: Vec<String> = Vec::new();
    for e in culprits.iter().filter_map(|e| effect(*e)) {
        let name = match e.body {
            Body::Js(f) => {
                let n = cx.get_atom(f, cx.names.name)?;
                cx.to_string(n)?
            }
            _ => String::new(),
        };
        let name = if name.is_empty() {
            "anonymous effect".to_string()
        } else {
            name
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.truncate(3);
    let err = cx.error(
        P::Error,
        &format!(
            "Maximum update depth exceeded. An effect keeps writing state that re-runs itself or another effect ({}). Make the write conditional or remove the dependency that changes on every run.",
            names.join(", ")
        ),
    );
    for e in culprits.iter().filter_map(|e| effect(*e)) {
        if route(c, e, err)? {
            return Ok(());
        }
    }
    cx.throw(err)
}

pub fn abort_update_loop<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, _: &[V<'g>]) -> R<'g> {
    abort_loop(core(cx, m)).map(|()| V::Undef)
}

/// `runAfterFlush`: a settled flush is a commit.
fn after_flush<'g>(c: Core<'g>) -> R<'g, ()> {
    if !c.table(Var::ChangedCells).borrow().is_empty() {
        c.call(Fun::CommitSnapshot, &[])?;
    }
    // The source reads `document.activeElement` here for its effect on the
    // focus in Firefox. The document of the native renderer has none.
    call_all(c, Var::AfterFlushHooks, &mut None)?;
    let after = std::mem::take(&mut *c.arr(Var::AfterQueue).borrow_mut());
    for f in after {
        c.cx.call(f, V::Undef, &[])?;
    }
    Ok(())
}

pub fn run_after_flush<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, _: &[V<'g>]) -> R<'g> {
    after_flush(core(cx, m)).map(|()| V::Undef)
}

pub fn flush_effects<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, _: &[V<'g>]) -> R<'g> {
    flush(core(cx, m)).map(|()| V::Undef)
}

pub fn flush_effects_inner<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, _: &[V<'g>]) -> R<'g> {
    flush_inner(core(cx, m)).map(|()| V::Undef)
}

pub fn flush_now(c: Core<'_>) -> R<'_, ()> {
    let pending = c.arr(Var::Pending);
    if pending.borrow().is_empty() {
        return after_flush(c);
    }
    let mut guard = 0;
    while !pending.borrow().is_empty() {
        if guard >= 100 {
            abort_loop(c)?;
        }
        guard += 1;
        flush(c)?;
    }
    Ok(())
}

pub fn flush_sync<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, _: &[V<'g>]) -> R<'g> {
    flush_now(core(cx, m)).map(|()| V::Undef)
}

/// `krateRunEvent`: the handlers of one event, then the updates they made.
pub fn during_event<'g>(
    c: Core<'g>,
    kind: Atom,
    flush: bool,
    f: impl FnOnce() -> R<'g, ()>,
) -> R<'g, ()> {
    if !c.discrete(kind) {
        return f();
    }
    c.add(Var::DiscreteDispatch, 1.0);
    let r = f();
    let left = c.add(Var::DiscreteDispatch, -1.0);
    if flush
        && left == 0.0
        && c.num(Var::FlushDepth) == 0.0
        && c.num(Var::Committing) == 0.0
        && (!c.arr(Var::Pending).borrow().is_empty() || c.on(Var::SyncLane))
    {
        // An error of the flush takes the place of one of the handlers.
        flush_now(c)?;
    }
    r
}

pub fn run_event<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let kind = cx.to_key(arg(args, 0))?;
    let run = || cx.call(arg(args, 2), V::Undef, &[]).map(drop);
    during_event(core(cx, m), kind, arg(args, 1).truthy(), run).map(|()| V::Undef)
}

/// Something a memo or derived value read has changed.
fn mark<'g>(c: Core<'g>, e: &Effect<'g>, memo: &'g Obj<'g>, react: bool) {
    let was = e.queued.replace(true);
    if !was {
        c.add(Var::Clock, 1.0);
    }
    let Some(m) = memo_of(memo) else { return };
    match m.checker.get() {
        Some(o) => {
            if let Some(k) = effect_of(o)
                && !k.disposed.get()
                && !k.queued.replace(true)
            {
                c.arr(Var::Pending).borrow_mut().push(V::Obj(o));
            }
        }
        // Those that read a derived value hear of it at once.
        None if !was => notify(c, memo, react),
        None => {}
    }
}

/// Brings the memos and derived values an effect read last time up to date,
/// in the order it read them, until one has changed.
fn settle_sources<'g>(c: Core<'g>, e: &Effect<'g>) -> R<'g, ()> {
    if e.checked.replace(c.num(Var::Clock)) == c.num(Var::Clock) {
        return Ok(());
    }
    let mut i = 0;
    while let Some((of, _)) = {
        let s = e.sources.borrow().get(i).copied();
        s
    } {
        i += 1;
        if e.queued.get() {
            return Ok(());
        }
        if memo_of(of).is_some() {
            pull(c, of)?;
        }
    }
    Ok(())
}

/// Computes the value again, with `o` as what subscribes.
fn compute<'g>(c: Core<'g>, m: &Memo<'g>, o: &'g Obj<'g>, e: &Effect<'g>) -> R<'g> {
    e.queued.set(false);
    let host = c.swap(Var::Host, V::Obj(o));
    c.arr(Var::Context).borrow_mut().push(V::Obj(o));
    let r = match m.triggers {
        t if t.truthy() => c.cx.call(t, V::Undef, &[]),
        _ => Ok(V::Undef),
    };
    let r = r.and_then(|_| c.cx.call(m.fun, V::Undef, &[]));
    c.arr(Var::Context).borrow_mut().pop();
    c.s(Var::Host, host);
    if r.is_err() {
        e.queued.set(true);
    }
    r
}

/// Brings a memo up to date, or what a derived value reads.
fn pull<'g>(c: Core<'g>, of: &'g Obj<'g>) -> R<'g, ()> {
    let Some(m) = memo_of(of) else { return Ok(()) };
    let Some((o, e)) = m.node.get().and_then(|o| Some((o, effect_of(o)?))) else {
        return Ok(());
    };
    if m.checker.get().is_none() {
        return settle_sources(c, e);
    }
    if !e.queued.get() {
        settle_sources(c, e)?;
    }
    if !e.queued.get() {
        return Ok(());
    }
    run_cleanups(c, e)?;
    unsubscribe(o, e);
    let next = compute(c, m, o, e)?;
    if !next.same_value(m.value.get()) {
        m.value.set(next);
        notify(c, of, false);
    }
    Ok(())
}

static READ_MEMO: FnInfo = FnInfo::new(
    "read",
    |cx, env, _, _| {
        let V::Obj(of) = env[0] else {
            return Ok(V::Undef);
        };
        let Some(m) = memo_of(of) else {
            return Ok(V::Undef);
        };
        let c = core(cx, m.m);
        let r = pull(c, of);
        if m.checker.get().is_some() {
            r?;
            track(c, of, &m.subs);
            return Ok(m.value.get());
        }
        // The reader subscribes when a memo fails too, to run again once
        // that has recovered.
        track(c, of, &m.subs);
        r?;
        let Some((o, e)) = m.node.get().and_then(|o| Some((o, effect_of(o)?))) else {
            return Ok(V::Undef);
        };
        // Outside of render React state reads as of a commit, which the kept
        // value, of the last render, may not fit.
        let at = !matches!(c.v(Var::SnapshotEpoch), V::Null);
        let changed = !c.table(Var::ChangedCells).borrow().is_empty();
        let history = !c.table(Var::HistoryCells).borrow().is_empty();
        let outside = c.num(Var::RenderDepth) == 0.0 || at;
        if e.disposed.get() || (outside && (changed || (at && history))) {
            return untracked(c, || cx.call(m.fun, V::Undef, &[]));
        }
        if e.queued.get() {
            unsubscribe(o, e);
            m.value.set(compute(c, m, o, e)?);
        }
        Ok(m.value.get())
    },
    0,
    FnKind::Arrow,
);

/// Makes a memo or a derived value, and gives its state.
fn new_memo<'g>(
    c: Core<'g>,
    args: &[V<'g>],
    memo: bool,
) -> R<'g, (&'g Obj<'g>, &'g Obj<'g>, V<'g>)> {
    let cx = c.cx;
    let of = typed(
        cx,
        Direct::Memo(Memo {
            m: c.m,
            value: Cell::default(),
            subs: Subs::default(),
            fun: arg(args, 0),
            triggers: if memo { V::Undef } else { arg(args, 1) },
            node: Cell::new(None),
            checker: Cell::new(None),
        }),
    );
    let mut states = [None, None];
    for (i, s) in states.iter_mut().enumerate().take(1 + usize::from(memo)) {
        let body = if i == 0 {
            Body::Nothing
        } else {
            Body::Memo(of)
        };
        let o = new_effect(c, body)?;
        let mut all = c.table(Var::AllEffects).borrow_mut();
        all.set(V::Obj(o), V::Obj(o));
        *s = Some(o);
    }
    let Some(node) = states[0] else {
        return cx.type_error("a memo has a state");
    };
    if let Some(e) = effect_of(node) {
        e.queued.set(true);
        e.of.set(Some(of));
    }
    if let Some(m) = memo_of(of) {
        m.node.set(states[0]);
        m.checker.set(states[1]);
    }
    Ok((of, node, cx.func(&READ_MEMO, &[V::Obj(of)])))
}

pub fn create_memo<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = core(cx, m);
    let (of, _, read) = new_memo(c, args, true)?;
    let checker = memo_of(of).and_then(|m| m.checker.get());
    if let Some(o) = checker {
        run_effect(c, o)?;
    }
    let parent = c.arr(Var::Context).borrow().last().copied();
    if let Some(p) = parent.and_then(effect) {
        p.cleanups.borrow_mut().push(Cleanup::Memo(of));
    } else if let Some(e) = checker.and_then(effect_of)
        && e.boundary.truthy()
    {
        let end = cx.func(&END_MEMO, &[V::Obj(of)]);
        cx.call_named(c.v(Var::OwnerHooks), "cleanup", &[e.boundary, end])?;
    }
    Ok(read)
}

static END_MEMO: FnInfo = FnInfo::new(
    "disposeMemo",
    |cx, env, _, _| {
        if let V::Obj(o) = env[0]
            && let Some(m) = memo_of(o)
        {
            run_cleanup(core(cx, m.m), Cleanup::Memo(o))?;
        }
        Ok(V::Undef)
    },
    0,
    FnKind::Arrow,
);

pub fn derived<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = core(cx, m);
    let (_, node, read) = new_memo(c, args, false)?;
    let parent = c.arr(Var::Context).borrow().last().copied();
    if let Some(p) = parent.and_then(effect) {
        p.cleanups.borrow_mut().push(Cleanup::Effect(node));
    }
    remember(c, Var::DerivedGetters, read);
    remember(c, Var::SignalGetters, read);
    Ok(read)
}

/// Lists a getter where compiled code may look for it.
fn remember<'g>(c: Core<'g>, list: Var, getter: V<'g>) {
    if c.has(list)
        && let V::Obj(Obj {
            kind: Kind::Weak(w),
            ..
        }) = c.v(list)
    {
        let key = crate::value::HashKey(getter);
        w.borrow_mut().insert(key, V::Bool(true));
    }
}

pub(super) fn untracked<'g>(c: Core<'g>, f: impl FnOnce() -> R<'g>) -> R<'g> {
    let context = c.arr(Var::Context);
    context.borrow_mut().push(V::Null);
    let r = f();
    context.borrow_mut().pop();
    r
}

pub fn untrack<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    untracked(core(cx, m), || cx.call(arg(args, 0), V::Undef, &[]))
}

pub fn dispose_owner<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    end_owned(core(cx, m), arg(args, 0)).map(|()| V::Undef)
}

/// `krateDisposeOwner`: the effects and cleanups of an owner.
pub(super) fn end_owned<'g>(c: Core<'g>, owner: V<'g>) -> R<'g, ()> {
    let cx = c.cx;
    let effects = c.table(Var::OwnerEffects).borrow().get(owner);
    c.table(Var::OwnerEffects).borrow_mut().delete(owner);
    if let Some(V::Obj(Obj {
        kind: Kind::Set(t), ..
    })) = effects
    {
        // What disposing one adds is met too, as in a `Set`.
        let (mut at, mut last) = (0, 0);
        while let Some((e, _)) = {
            let next = t.borrow().after(&mut at, &mut last);
            next
        } {
            if let V::Obj(o) = e
                && dispose_effect(c, o).is_err()
            {
                c.complain(cx.caught());
            }
            c.table(Var::AllEffects).borrow_mut().delete(e);
        }
    }
    let cleanups = c.table(Var::OwnerCleanups).borrow().get(owner);
    c.table(Var::OwnerCleanups).borrow_mut().delete(owner);
    c.table(Var::OwnerScopes).borrow_mut().delete(owner);
    if let Some(V::Obj(Obj {
        kind: Kind::Array(a),
        ..
    })) = cleanups
    {
        let mut i = 0;
        while let Some(f) = {
            let f = a.borrow().get(i).copied();
            f
        } {
            i += 1;
            // One that fails must not keep the rest from running.
            if cx.call(f, V::Undef, &[]).is_err() {
                cx.caught();
            }
        }
    }
    Ok(())
}
