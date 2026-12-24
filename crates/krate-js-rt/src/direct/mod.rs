//! Functions of `@krate/runtime` written in Rust, which take the place of
//! their compiled JavaScript.
//!
//! The bundler says which function of a chunk is which function of the
//! runtime (`krate-native-logic/src/direct.rs`). What the functions share
//! stays in the variables of their module, so a function that is not ported
//! works on the same queue, the same stack and the same owners. Only signals
//! and effects are Rust values of their own (`Kind::Direct`).

#[cfg(feature = "dom")]
pub mod adopt;
pub mod classes;
#[cfg(feature = "dom")]
pub mod elements;
#[cfg(feature = "dom")]
pub mod events;
#[cfg(feature = "dom")]
pub mod hooks;
#[cfg(feature = "dom")]
pub mod list;
#[cfg(feature = "dom")]
pub mod nodes;
#[cfg(feature = "dom")]
pub mod region;
#[cfg(feature = "dom")]
pub mod render;
pub mod signals;
#[cfg(feature = "dom")]
pub mod spread;

use crate::heap::Tracer;
use crate::object::{Kind, Obj, Prop, Table};
use crate::rt::{Code, Cx, Module, P};
use crate::value::{Atom, R, V};
use std::cell::{Cell, RefCell};

pub use signals::{Effect, Signal};

/// What the build step knows about a chunk with the runtime in it.
pub struct DirectInfo {
    /// Variables of the runtime and their slots in the module.
    pub vars: &'static [(&'static str, usize)],
    /// Compiled functions of the runtime that direct code may call.
    pub fns: &'static [(&'static str, Code)],
}

macro_rules! names {
    ($name:ident { $($v:ident $s:literal $($d:ident)?),* $(,)? }) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        #[repr(usize)]
        pub enum $name { $($v),* }
        impl $name {
            pub const ALL: &'static [(&'static str, &'static str)] =
                &[$(($s, concat!($(stringify!($d))?))),*];
        }
    };
}

// The variables, and what they start as when the bundle left them out.
names!(Var {
    Context "signal#context" array,
    MountQueue "signal#mountQueue" array,
    MountScheduled "signal#mountScheduled" no,
    MountGate "signal#mountGate" null,
    OwnerHooks "signal#ownerHooks" null,
    AfterQueue "signal#afterQueue" array,
    AllEffects "signal#allEffects" set,
    RootCleanups "signal#rootCleanups" array,
    RouteScope "signal#routeScope" null,
    OwnerScopes "signal#ownerScopes" map,
    Pending "signal#pending" array,
    Clock "signal#clock" zero,
    Host "signal#host" null,
    OwnerEffects "signal#ownerEffects" map,
    OwnerCleanups "signal#ownerCleanups" map,
    RenderDepth "signal#renderDepth" zero,
    SnapshotEpoch "signal#snapshotEpoch" null,
    ChangedCells "signal#changedCells" set,
    HistoryCells "signal#historyCells" set,
    Committing "signal#committing" zero,
    SyncLane "signal#syncLane" no,
    DiscreteDispatch "signal#discreteDispatch" zero,
    TransitionWrites "signal#transitionWrites" zero,
    CurrentOwner "signal#currentOwner" null,
    BeforeFlushHooks "signal#beforeFlushHooks" array,
    AfterFlushHooks "signal#afterFlushHooks" array,
    SignalGetters "signal#signalGetters",
    DerivedGetters "signal#derivedGetters",
    FlushMode "signal#flushMode" zero,
    FlushToken "signal#flushToken" zero,
    FlushDepth "signal#flushDepth" zero,
    LastPassEffects "signal#lastPassEffects" array,
    SettleHooks "signal#settleHooks" array,
    SettleDepth "signal#settleDepth" zero,
    Muted "events#muted" zero,
    Captured "events#captured",
    AllTypes "events#allTypes",
    Roots "events#roots",
    HasCaught "events#hasCaught" no,
    Caught "events#caught",
    EventProto "events#proto",
    EventTraps "events#traps",
    VnodeDepth "dom#vnodeDepth" zero,
    Suspense "client#SUSPENSE",
    RouteError "client#routeError" null,
    SvgTags "dom#SVG_TAGS",
    RefsDepth "refs#batchDepth" zero,
    ExitHook "dom#exitHook" null,
    OwnerRoot "effects#root",
    IdScope "use-id#scope" null,
    ObjectIds "list#objectIds",
    NextObjectId "list#nextObjectId" zero,
    WarnedObjectKey "list#warnedObjectKey" no,
    AdoptingCursor "client#adoptingCursor",
    OnceCache "client#onceCache" weak,
    SpreadKeys "dom#spreadKeys" weak,
    AppliedStyles "dom#appliedStyles" weak,
    Merged "class-helpers#-merged" map,
    Merging "class-helpers#-merging" no,
    Dirty "effects#dirty" set,
    UnmountHooks "effects#unmountHooks" array,
    PassiveCleanups "effects#passiveCleanups" array,
    PassiveSetups "effects#passiveSetups" array,
    PassiveTimer "effects#passiveTimer" null,
    CommitQueued "effects#commitQueued" no,
    LiveEpochs "effects#liveEpochs" map,
    Updater "effects#updater" null,
    HookSeq "effects#seq" zero,
});

// Compiled functions direct code calls for the rare cases.
names!(Fun {
    CommitSnapshot "signal#krateCommitSnapshot",
    RunAfterFlush "signal#runAfterFlush",
    ChangePlugin "events#changePlugin",
    BeforeInputPlugin "events#beforeInputPlugin",
    InScene "client#inScene",
    MountFields "client#mountFields",
    IsSuspend "client#isSuspend",
    RefsBatch "refs#krateRefsBatch",
    AdoptRegion "dom#adoptRegion",
    BuildElement "dom#buildElement",
    SceneElement "client#sceneElement",
    Placeholder "client#placeholder",
    BindSpreadAction "client#bindSpreadAction",
    FieldEdit "client#fieldEdit",
    TwMerge "class-helpers#twMerge",
    KrateList "list#krateList",
    ReportHookError "effects#reportHookError",
    LinkHref "dom#linkHref",
    SetLinkHref "dom#setLinkHref",
    ReleaseEpoch "effects#releaseEpoch",
    TakePassiveCleanup "effects#takePassiveCleanup",
    RunCleanup "effects#runCleanup",
    SchedulePassive "effects#schedulePassive",
    UseId "use-id#__krate_useId",
    AppendChild "dom#appendChild",
    ApplyProps "dom#applyProps",
    SetAttr "dom#setAttr",
    On "events#krateOn",
    RemoveNode "dom#krateRemoveNode",
    CaptureFocus "list#captureFocus",
    AdoptRow "list#adoptRow",
});

/// Shapes of objects that direct code makes, kept by the module.
pub(crate) const RECORDS: usize = 5;

macro_rules! known {
    ($($f:ident $s:literal),* $(,)?) => {
        pub(crate) const KNOWN: &[&str] = &[$($s),*];
        /// Names that every event or row asks for, as numbers.
        pub struct Known { $(pub $f: Atom),* }
        impl Known {
            fn new() -> Self {
                Known { $($f: Atom(crate::rt::intern($s))),* }
            }
        }
    };
}
known! {
    handlers "__kh", portal "__kpp", captured_flag "__kdc", bubbled_flag "__kdb",
    stopped "_s", current_target "currentTarget", value "__kv", controls "__kc",
    hooks "hooks", children "children", vnode "__kv", tag "tag", props "props", owner "o",
    unmounts "u", adoptable "__ka", mount "mount", adopt "adopt", kind "type", read "__read",
    parent "parent", next "next", end "end", retry "retry", retry_owner "retryOwner",
    provided "provided", h "h", page_h "__kdom",
}

/// The tables of a chunk, made once when its module is registered.
pub struct Tables {
    vars: Vec<usize>,
    fns: Vec<Option<Code>>,
    /// Variables the bundle has.
    has: Vec<bool>,
    known: Known,
    /// The types of discrete events, as numbers of their names.
    discrete: Vec<u32>,
    /// Names of properties that are handlers, as they were met.
    #[cfg(feature = "dom")]
    handlers: RefCell<crate::value::FastMap<u32, events::Named>>,
}

impl Tables {
    pub fn new(info: &DirectInfo, first: usize) -> Self {
        let slot = |n: &str| info.vars.iter().find(|v| v.0 == n).map(|v| v.1);
        let named = Var::ALL.iter().enumerate();
        Tables {
            #[cfg(feature = "dom")]
            handlers: RefCell::default(),
            known: Known::new(),
            discrete: signals::DISCRETE
                .iter()
                .map(|n| crate::rt::intern(n))
                .collect(),
            vars: named.map(|(i, v)| slot(v.0).unwrap_or(first + i)).collect(),
            has: Var::ALL.iter().map(|v| slot(v.0).is_some()).collect(),
            fns: Fun::ALL
                .iter()
                .map(|f| info.fns.iter().find(|x| x.0 == f.0).map(|x| x.1))
                .collect(),
        }
    }

    /// Gives the variables the bundle left out their first value.
    pub(crate) fn fill<'g>(&self, cx: Cx<'g>, m: &'g Module<'g>) {
        for (i, (_, first)) in Var::ALL.iter().enumerate() {
            if self.has[i] {
                continue;
            }
            let v = match *first {
                "array" => cx.array(Vec::new()),
                "set" => V::Obj(cx.alloc(P::Set, Kind::Set(RefCell::default()))),
                "map" => V::Obj(cx.alloc(P::Map, Kind::Map(RefCell::default()))),
                "weak" => V::Obj(cx.alloc(P::WeakMap, Kind::Weak(RefCell::default()))),
                "zero" => V::Num(0.0),
                "null" => V::Null,
                "no" => V::Bool(false),
                _ => V::Undef,
            };
            m.s(self.vars[i], v);
        }
    }
}

/// One copy of the runtime in a page: its realm and its module.
#[derive(Clone, Copy)]
pub struct Core<'g> {
    pub cx: Cx<'g>,
    pub m: &'g Module<'g>,
}

impl<'g> Core<'g> {
    pub fn new(cx: Cx<'g>, m: &'g Module<'g>) -> Self {
        Core { cx, m }
    }

    #[inline]
    fn cell(self, x: Var) -> &'g Cell<V<'g>> {
        match &self.m.direct {
            Some(t) => &self.m.vars[t.vars[x as usize]],
            None => unreachable!("only a module with the runtime has direct code"),
        }
    }
    #[inline]
    pub fn v(self, x: Var) -> V<'g> {
        self.cell(x).get()
    }
    #[inline]
    pub fn s(self, x: Var, v: V<'g>) {
        self.cell(x).set(v);
    }
    #[inline]
    pub fn swap(self, x: Var, v: V<'g>) -> V<'g> {
        self.cell(x).replace(v)
    }
    pub fn num(self, x: Var) -> f64 {
        match self.v(x) {
            V::Num(n) => n,
            _ => 0.0,
        }
    }
    pub fn add(self, x: Var, by: f64) -> f64 {
        let n = self.num(x) + by;
        self.s(x, V::Num(n));
        n
    }
    pub fn on(self, x: Var) -> bool {
        self.v(x).truthy()
    }
    #[inline]
    pub fn known(self) -> &'g Known {
        match &self.m.direct {
            Some(t) => &t.known,
            None => unreachable!("only a module with the runtime has direct code"),
        }
    }
    pub fn discrete(self, kind: Atom) -> bool {
        let all = self.m.direct.as_ref().map(|t| &t.discrete);
        all.is_some_and(|d| d.contains(&kind.0))
    }
    #[cfg(feature = "dom")]
    fn handler_name(
        self,
        prop: Atom,
        make: impl FnOnce() -> Option<events::Named>,
    ) -> Option<events::Named> {
        let known = &self.m.direct.as_ref()?.handlers;
        if let Some(n) = known.borrow().get(&prop.0) {
            return Some(*n);
        }
        let n = make()?;
        known.borrow_mut().insert(prop.0, n);
        Some(n)
    }
    pub fn has(self, x: Var) -> bool {
        self.m.direct.as_ref().is_some_and(|t| t.has[x as usize])
    }

    /// An array of the runtime.
    pub fn arr(self, x: Var) -> &'g RefCell<Vec<V<'g>>> {
        if let V::Obj(o) = self.v(x)
            && let Kind::Array(a) = &o.kind
        {
            return a;
        }
        unreachable!("{x:?} is an array")
    }

    /// A `Map` or a `Set` of the runtime.
    pub fn table(self, x: Var) -> &'g RefCell<Table<'g>> {
        if let V::Obj(o) = self.v(x)
            && let Kind::Map(t) | Kind::Set(t) = &o.kind
        {
            return t;
        }
        unreachable!("{x:?} is a table")
    }

    /// An object with these members; `kind` numbers those of one shape.
    pub fn record(self, kind: usize, names: &[&str], values: &[V<'g>]) -> &'g Obj<'g> {
        let cx = self.cx;
        let kept = &self.m.shapes[self.m.info.shapes + kind];
        let shape = kept.get().unwrap_or_else(|| {
            let mut s = cx.root_of(Some(cx.proto(P::Object)));
            for n in names {
                s = cx.next_shape(s, cx.atom(n), crate::object::DEFAULT);
            }
            kept.set(Some(s));
            s
        });
        let slots = crate::object::Slots::from_slice(values);
        cx.pools.objs.object(shape, slots, Kind::Plain)
    }

    pub fn is_record(self, kind: usize, o: &'g Obj<'g>) -> bool {
        let kept = self.m.shapes[self.m.info.shapes + kind].get();
        kept.is_some_and(|s| std::ptr::eq(s, o.shape.get()))
    }

    pub fn fun(self, f: Fun) -> Option<Code> {
        self.m.direct.as_ref()?.fns[f as usize]
    }

    /// Calls a compiled function of the runtime, which the build step made
    /// sure is there.
    pub fn call(self, f: Fun, args: &[V<'g>]) -> R<'g> {
        match self.fun(f) {
            Some(code) => code(self.cx, &[], V::Undef, args),
            None => self.cx.type_error(&format!("{f:?} is not in this build")),
        }
    }

    /// `console.error`.
    pub fn complain(self, e: V<'g>) {
        let cx = self.cx;
        let to = cx.get_named(V::Obj(cx.global()), "console");
        if to.and_then(|c| cx.call_named(c, "error", &[e])).is_err() {
            cx.caught();
        }
    }
}

/// Values of direct code in the heap.
pub enum Direct<'g> {
    Signal(Signal<'g>),
    Effect(Effect<'g>),
    Memo(signals::Memo<'g>),
    #[cfg(feature = "dom")]
    Region(region::Region<'g>),
    #[cfg(feature = "dom")]
    Ranged(region::Ranged<'g>),
    #[cfg(feature = "dom")]
    Binding(elements::Binding<'g>),
    #[cfg(feature = "dom")]
    Element(render::Element<'g>),
    #[cfg(feature = "dom")]
    Cursor(adopt::Cursor<'g>),
    #[cfg(feature = "dom")]
    View(spread::View<'g>),
    #[cfg(feature = "dom")]
    Spread(spread::Spread<'g>),
    #[cfg(feature = "dom")]
    Spreading(spread::Spreading<'g>),
}

impl<'g> Direct<'g> {
    pub fn trace(&self, t: &mut Tracer<'g>) {
        match self {
            Direct::Signal(s) => s.trace(t),
            Direct::Effect(e) => e.trace(t),
            Direct::Memo(m) => m.trace(t),
            #[cfg(feature = "dom")]
            Direct::Region(r) => r.trace(t),
            #[cfg(feature = "dom")]
            Direct::Ranged(r) => r.trace(t),
            #[cfg(feature = "dom")]
            Direct::Binding(b) => b.trace(t),
            #[cfg(feature = "dom")]
            Direct::Element(e) => e.trace(t),
            #[cfg(feature = "dom")]
            Direct::Cursor(_) => {}
            #[cfg(feature = "dom")]
            Direct::View(v) => v.trace(t),
            #[cfg(feature = "dom")]
            Direct::Spread(s) => s.trace(t),
            #[cfg(feature = "dom")]
            Direct::Spreading(s) => s.trace(t),
        }
    }
}

/// An item of a list that code may change between two looks.
fn at<'g>(list: &RefCell<Vec<V<'g>>>, i: usize) -> Option<V<'g>> {
    list.borrow().get(i).copied()
}

/// An own property of an object that was given it, without a prototype walk.
pub fn own_slot<'g>(o: &'g Obj<'g>, a: Atom) -> Option<V<'g>> {
    let (slot, _) = o.shape.get().find(a)?;
    Some(o.slots.get(slot))
}

pub fn effect<'g>(v: V<'g>) -> Option<&'g Effect<'g>> {
    match v {
        V::Obj(o) => effect_of(o),
        _ => None,
    }
}

pub fn effect_of<'g>(o: &'g Obj<'g>) -> Option<&'g Effect<'g>> {
    match &o.kind {
        Kind::Direct(d) => match &**d {
            Direct::Effect(e) => Some(e),
            _ => None,
        },
        _ => None,
    }
}

pub fn signal_of<'g>(v: V<'g>) -> Option<&'g Signal<'g>> {
    match v {
        V::Obj(Obj {
            kind: Kind::Direct(d),
            ..
        }) => match &**d {
            Direct::Signal(s) => Some(s),
            _ => None,
        },
        _ => None,
    }
}

/// What compiled code of the runtime reads of an effect.
pub(crate) fn own<'g>(cx: Cx<'g>, o: &'g Obj<'g>, a: Atom) -> Option<Prop<'g>> {
    let Kind::Direct(d) = &o.kind else {
        return None;
    };
    #[cfg(feature = "dom")]
    {
        let v = match &**d {
            Direct::Ranged(r) => region::member(cx, o, r, a),
            Direct::Element(e) => render::member(cx, o, e, a),
            Direct::Cursor(c) => adopt::member(cx, c, a),
            Direct::Spreading(s) => spread::member(cx, o, s, a),
            _ => None,
        };
        if let Some(v) = v {
            return Some(Prop::Data(v, crate::object::DEFAULT));
        }
    }
    let Direct::Effect(e) = &**d else {
        return None;
    };
    let v = match cx.atom_name(a).as_str() {
        n @ ("sources" | "mark" | "cleanups" | "fn") => signals::member(cx, o, e, n),
        "rerun" => V::Bool(e.rerun.get()),
        "disposed" => V::Bool(e.disposed.get()),
        "queued" => V::Bool(e.queued.get()),
        "running" => V::Bool(e.running.get()),
        "root" => V::Bool(e.root.get()),
        "dead" => V::Bool(e.dead.get()),
        "scope" => e.scope,
        "owner" => e.owner,
        "boundaryOwner" => e.boundary,
        "host" => e.host.map_or(V::Null, V::Obj),
        _ => return None,
    };
    Some(Prop::Data(v, crate::object::DEFAULT))
}

/// What compiled code of the runtime writes of an effect.
pub(crate) fn put<'g>(cx: Cx<'g>, o: &'g Obj<'g>, a: Atom, x: V<'g>) -> bool {
    #[cfg(feature = "dom")]
    if let Kind::Direct(d) = &o.kind
        && let Direct::Cursor(c) = &**d
    {
        return adopt::put(cx, c, a, x);
    }
    let Some(e) = effect_of(o) else { return false };
    let of = match cx.atom_name(a).as_str() {
        "disposed" => &e.disposed,
        "queued" => &e.queued,
        "running" => &e.running,
        "rerun" => &e.rerun,
        "root" => &e.root,
        "dead" => &e.dead,
        _ => return false,
    };
    of.set(x.truthy());
    true
}

/// A value that answers for every name itself, with no prototype behind it.
#[cfg(feature = "dom")]
pub(crate) fn view<'g>(o: &'g Obj<'g>) -> Option<&'g spread::View<'g>> {
    spread::view_of(o)
}

#[cfg(feature = "dom")]
pub(crate) fn own_of_view<'g>(cx: Cx<'g>, o: &'g Obj<'g>, a: Atom) -> R<'g, Option<Prop<'g>>> {
    match spread::view_of(o) {
        Some(v) => spread::own(cx, o, v, a),
        None => Ok(None),
    }
}

/// The names of a value of direct code that pages may copy.
pub(crate) fn keys<'g>(cx: Cx<'g>, o: &'g Obj<'g>) -> Vec<Atom> {
    #[cfg(feature = "dom")]
    if let Kind::Direct(d) = &o.kind
        && let Direct::Element(e) = &**d
    {
        return render::keys(cx, e);
    }
    let _ = (cx, o);
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::signals::{Body, new_effect};
    use super::{Core, DirectInfo};
    use crate::object::Ic;
    use crate::rt::ModInfo;
    use crate::{V, Vm};

    static MOD: ModInfo = ModInfo {
        url: "/runtime.js",
        id: std::sync::atomic::AtomicU32::new(0),
        vars: 0,
        shapes: 0,
        names: crate::rt::NameList {
            text: "",
            ends: &[],
        },
        lits: &[],
        exports: &[],
        deps: &[],
        hoist: |_| Ok(()),
        run: |_, _, _, _| Ok(V::Undef),
        direct: Some(&DirectInfo {
            vars: &[],
            fns: &[],
        }),
    };

    /// Caches know an object by its shape alone, so a name that `{}` does not
    /// have says nothing of an effect.
    #[test]
    fn a_cache_does_not_take_an_effect_for_an_empty_object() {
        Vm::new().enter(|cx| {
            cx.register(&MOD);
            let c = Core::new(cx, cx.module(&MOD));
            let effect = new_effect(c, Body::Nothing).expect("an effect");
            let (e, plain) = (V::Obj(effect), V::Obj(cx.object()));
            let is = |v: V<'_>, want: bool| matches!(v, V::Bool(b) if b == want);

            // The same place in the code, and another that asks the cache all
            // places share.
            let (here, there) = (Ic::new(), Ic::new());
            let name = cx.atom("queued");
            assert!(cx.get(plain, name, &here).expect("read").nullish());
            assert!(is(cx.get(e, name, &here).expect("read"), false));
            assert!(is(cx.get(e, name, &there).expect("read"), false));

            // Written where `{}` got the name as a new one.
            let (here, name) = (Ic::new(), cx.atom("rerun"));
            assert!(cx.get(plain, name, &Ic::new()).expect("read").nullish());
            cx.set(plain, name, V::Bool(true), &here).expect("written");
            cx.set(e, name, V::Bool(true), &here).expect("written");
            let state = super::effect_of(effect).expect("an effect");
            assert!(state.rerun.get(), "the write went past the effect");

            // Computed names, `in` and `hasOwnProperty`.
            let empty = V::Obj(cx.object());
            let key = cx.str("disposed");
            assert!(cx.index(empty, key).expect("read").nullish());
            assert!(is(cx.index(e, key).expect("read"), false));
            let name = cx.atom("disposed");
            assert!(cx.has(effect, name).expect("asked"));
            assert!(cx.own(effect, name).expect("asked").is_some());
        });
    }
}
