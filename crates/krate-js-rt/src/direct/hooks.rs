//! `packages/runtime/src/effects.ts`: `useEffect` and its kin. A hook is the
//! object the compiled commit works on; what runs for each is here.

use super::render::{self, owner_of};
use super::signals::{self, Body, module_of, start_effect};
use super::{Core, Fun, Var};
use crate::object::{Kind, Obj};
use crate::rt::{Cx, FnInfo, FnKind, Job, Module, arg};
use crate::value::{FastMap, R, V};

/// The members of a hook, in their order.
const HOOK: [&str; 13] = [
    "owner", "phase", "fn", "deps", "prev", "hasPrev", "cleanup", "mounted", "epoch", "dirty",
    "seq", "stop", "scope",
];
const RECORD: usize = 4;
const OWNER: usize = 0;
const PHASE: usize = 1;
const FN: usize = 2;
const DEPS: usize = 3;
const PREV: usize = 4;
const HAS_PREV: usize = 5;
const CLEANUP: usize = 6;
const MOUNTED: usize = 7;
const EPOCH: usize = 8;
const DIRTY: usize = 9;
const SEQ: usize = 10;
const STOP: usize = 11;

fn slot<'g>(c: Core<'g>, o: &'g Obj<'g>, i: usize) -> usize {
    if c.is_record(RECORD, o) {
        return i;
    }
    o.shape.get().find(c.cx.atom(HOOK[i])).map_or(i, |s| s.0)
}
fn get<'g>(c: Core<'g>, o: &'g Obj<'g>, i: usize) -> V<'g> {
    o.slots.get(slot(c, o, i))
}
fn set<'g>(c: Core<'g>, o: &'g Obj<'g>, i: usize, v: V<'g>) {
    o.slots.set(slot(c, o, i), v);
}

fn hook_of<'g>(c: Core<'g>, v: V<'g>) -> R<'g, &'g Obj<'g>> {
    match v {
        V::Obj(o) if o.shape.get().find(c.cx.atom("hasPrev")).is_some() => Ok(o),
        _ => c.cx.type_error("a hook of the runtime"),
    }
}

fn is_passive(v: V<'_>) -> bool {
    matches!(v, V::Str(s) if s.ascii() == Some("passive"))
}

static NOTHING: FnInfo = FnInfo::new("stop", |_, _, _, _| Ok(V::Undef), 0, FnKind::Arrow);

/// `createEffectDeps(fn, deps, phase)`.
pub fn create<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    let Some(owner) = owner_of(c, c.v(Var::CurrentOwner)) else {
        return Ok(V::Undef);
    };
    let is_root = V::Obj(owner).strict_eq(c.v(Var::OwnerRoot));
    let scope = match is_root {
        true => signals::current_scope(c),
        false => render::scope(c, owner),
    };
    let phase = match arg(args, 2) {
        V::Undef => cx.str("passive"),
        v => v,
    };
    let deps = match arg(args, 1) {
        v if v.truthy() => v,
        _ => V::Null,
    };
    let seq = V::Num(c.num(Var::HookSeq));
    c.add(Var::HookSeq, 1.0);
    let hook = c.record(
        RECORD,
        &HOOK,
        &[
            V::Obj(owner),
            phase,
            arg(args, 0),
            deps,
            V::Undef,
            V::Bool(false),
            V::Null,
            V::Bool(false),
            V::Num(0.0),
            V::Bool(false),
            seq,
            cx.func(&NOTHING, &[]),
            scope,
        ],
    );
    if render::add_hook(c, owner, V::Obj(hook)) {
        let e = start_effect(c, Body::Hook(hook))?;
        set(c, hook, STOP, signals::disposer(cx, e));
    }
    Ok(V::Undef)
}

/// `toDeps`.
fn list<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g> {
    match v {
        V::Undef | V::Null => Ok(V::Undef),
        V::Obj(o) if o.array().is_some() => Ok(v),
        v => Ok(cx.array(cx.list(v)?)),
    }
}

/// `depsEqual`.
fn same<'g>(a: V<'g>, b: V<'g>) -> bool {
    let (Some(a), Some(b)) = (
        a.obj().and_then(|o| o.array()),
        b.obj().and_then(|o| o.array()),
    ) else {
        return false;
    };
    let (a, b) = (a.borrow(), b.borrow());
    let one = |v: &V<'g>| if matches!(v, V::Empty) { V::Undef } else { *v };
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|(a, b)| one(a).same_value(one(b)))
}

/// Reads what a hook depends on, and marks it when that changed.
pub fn check<'g>(c: Core<'g>, hook: &'g Obj<'g>) -> R<'g, ()> {
    let cx = c.cx;
    let deps = get(c, hook, DEPS);
    let next = match deps.truthy() {
        true => list(cx, cx.call(deps, V::Undef, &[])?)?,
        false => cx.array(Vec::new()),
    };
    if get(c, hook, HAS_PREV).truthy() && same(get(c, hook, PREV), next) {
        return Ok(());
    }
    set(c, hook, PREV, next);
    set(c, hook, HAS_PREV, V::Bool(true));
    if let V::Obj(owner) = get(c, hook, OWNER)
        && render::is_active(c, owner)
    {
        mark(c, hook);
    }
    Ok(())
}

/// `markDirty`.
fn mark<'g>(c: Core<'g>, hook: &'g Obj<'g>) {
    set(c, hook, DIRTY, V::Bool(true));
    let v = V::Obj(hook);
    c.table(Var::Dirty).borrow_mut().set(v, v);
    schedule(c);
}

pub fn mark_dirty<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    mark(c, hook_of(c, arg(args, 0))?);
    Ok(V::Undef)
}

static COMMIT: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        if let Some(m) = module_of(env[0]) {
            let c = Core::new(cx, m);
            // A flush that is asked for runs the commit when it settles.
            if c.arr(Var::Pending).borrow().is_empty() {
                flush(c)?;
                signals::run_after_flush(cx, m, V::Undef, &[])?;
            }
        }
        Ok(V::Undef)
    },
    0,
    FnKind::Arrow,
);

/// `scheduleCommit`.
fn schedule(c: Core<'_>) {
    if c.on(Var::CommitQueued) {
        return;
    }
    c.s(Var::CommitQueued, V::Bool(true));
    let f = c.cx.func(&COMMIT, &[c.cx.namespace(c.m.info)]);
    c.cx.jobs.borrow_mut().push_back(Job::Call(f, Vec::new()));
}

pub fn schedule_commit<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, _: &[V<'g>]) -> R<'g> {
    schedule(Core::new(cx, m));
    Ok(V::Undef)
}

/// Runs `f` with the state of commit `at`, and reads that subscribe nothing.
fn as_of<'g>(c: Core<'g>, at: V<'g>, f: V<'g>) -> R<'g> {
    let was = c.swap(Var::SnapshotEpoch, at);
    let r = signals::untracked(c, || c.cx.call(f, V::Undef, &[]));
    c.s(Var::SnapshotEpoch, was);
    r
}

/// `runSetup`.
fn setup<'g>(c: Core<'g>, hook: &'g Obj<'g>, at: V<'g>) -> R<'g, ()> {
    let owner = get(c, hook, OWNER);
    if owner.obj().is_none_or(|o| render::is_disposed(c, o)) {
        return Ok(());
    }
    let pending = || !c.arr(Var::Pending).borrow().is_empty();
    let idle = !pending();
    let r = match as_of(c, at, get(c, hook, FN)) {
        Ok(v) => Ok(Some(v)),
        Err(_) => c
            .call(Fun::ReportHookError, &[c.cx.caught(), owner])
            .map(|_| None),
    };
    // State a layout effect changes makes the next commit a nested one.
    if idle && !is_passive(get(c, hook, PHASE)) && pending() {
        c.s(Var::Updater, owner);
    }
    let Some(given) = r? else { return Ok(()) };
    let f = matches!(given, V::Obj(o) if o.func().is_some());
    set(c, hook, CLEANUP, if f { given } else { V::Null });
    set(c, hook, MOUNTED, V::Bool(true));
    set(c, hook, EPOCH, at);
    let mut live = c.table(Var::LiveEpochs).borrow_mut();
    let n = match live.get(at) {
        Some(V::Num(n)) => n,
        _ => 0.0,
    };
    live.set(at, V::Num(n + 1.0));
    Ok(())
}

pub fn run_setup<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    setup(c, hook_of(c, arg(args, 0))?, arg(args, 1))?;
    Ok(V::Undef)
}

/// `releaseEpoch`.
fn release<'g>(c: Core<'g>, at: V<'g>) {
    let mut live = c.table(Var::LiveEpochs).borrow_mut();
    match live.get(at) {
        Some(V::Num(n)) if n > 1.0 => live.set(at, V::Num(n - 1.0)),
        _ => {
            live.delete(at);
        }
    }
}

pub fn release_epoch<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    release(Core::new(cx, m), arg(args, 0));
    Ok(V::Undef)
}

/// `takeCleanup`: the cleanup of the last setup and the commit it belongs to.
fn take<'g>(c: Core<'g>, hook: &'g Obj<'g>) -> Option<(V<'g>, V<'g>)> {
    if !get(c, hook, MOUNTED).truthy() {
        return None;
    }
    set(c, hook, MOUNTED, V::Bool(false));
    let (at, f) = (get(c, hook, EPOCH), get(c, hook, CLEANUP));
    set(c, hook, CLEANUP, V::Null);
    if !f.truthy() {
        release(c, at);
        return None;
    }
    Some((f, at))
}

fn clean<'g>(c: Core<'g>, f: V<'g>, at: V<'g>, owner: V<'g>) -> R<'g, ()> {
    let r = as_of(c, at, f);
    release(c, at);
    if r.is_err() {
        let e = c.cx.caught();
        c.call(Fun::ReportHookError, &[e, owner])?;
    }
    Ok(())
}

/// `runCleanup`.
pub fn run_cleanup<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    let hook = hook_of(c, arg(args, 0))?;
    if let Some((f, at)) = take(c, hook) {
        clean(c, f, at, get(c, hook, OWNER))?;
    }
    Ok(V::Undef)
}

static CLEAN: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        if let Some(m) = module_of(env[3]) {
            clean(Core::new(cx, m), env[0], env[1], env[2])?;
        }
        Ok(V::Undef)
    },
    0,
    FnKind::Arrow,
);

/// `takePassiveCleanup`.
pub fn take_passive<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    let hook = hook_of(c, arg(args, 0))?;
    Ok(match take(c, hook) {
        Some((f, at)) => {
            let owner = get(c, hook, OWNER);
            cx.func(&CLEAN, &[f, at, owner, cx.namespace(m.info)])
        }
        None => V::Null,
    })
}

static FLUSH: FnInfo = FnInfo::new(
    "flushPassive",
    |cx, env, _, _| {
        if let Some(m) = module_of(env[0]) {
            flush(Core::new(cx, m))?;
        }
        Ok(V::Undef)
    },
    0,
    FnKind::Arrow,
);

/// `schedulePassive`: after the page was drawn.
pub fn schedule_passive<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, _: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    if matches!(c.v(Var::PassiveTimer), V::Null) {
        let f = cx.func(&FLUSH, &[cx.namespace(m.info)]);
        let all = V::Obj(cx.global());
        let timer = cx.call_named(all, "setTimeout", &[f, V::Num(0.0)])?;
        c.s(Var::PassiveTimer, timer);
    }
    Ok(V::Undef)
}

/// `flushPassive`.
fn flush<'g>(c: Core<'g>) -> R<'g, ()> {
    let cx = c.cx;
    let timer = c.swap(Var::PassiveTimer, V::Null);
    if !matches!(timer, V::Null) {
        cx.call_named(V::Obj(cx.global()), "clearTimeout", &[timer])?;
    }
    let mut first = None;
    let mut keep = |r: R<'g, ()>| {
        if r.is_err() {
            let e = cx.caught();
            match first {
                None => first = Some(e),
                Some(_) => c.complain(e),
            }
        }
    };
    // One of them may unmount components, which gives more.
    loop {
        let cleanups = std::mem::take(&mut *c.arr(Var::PassiveCleanups).borrow_mut());
        let setups = std::mem::take(&mut *c.arr(Var::PassiveSetups).borrow_mut());
        if cleanups.is_empty() && setups.is_empty() {
            break;
        }
        c.add(Var::Committing, 1.0);
        for f in cleanups {
            keep(cx.call(f, V::Undef, &[]).map(drop));
        }
        for pair in setups {
            let pair = pair
                .obj()
                .and_then(|o| o.array())
                .map(|a| a.borrow().clone());
            let Some([V::Obj(hook), at]) = pair.as_deref() else {
                continue;
            };
            if let V::Obj(owner) = get(c, hook, OWNER)
                && render::is_active(c, owner)
            {
                keep(setup(c, hook, *at));
            }
        }
        c.add(Var::Committing, -1.0);
    }
    match first {
        Some(e) => cx.throw(e),
        None => Ok(()),
    }
}

pub fn flush_passive<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, _: &[V<'g>]) -> R<'g> {
    flush(Core::new(cx, m)).map(|()| V::Undef)
}

/// `orderHooks`: those of children before those of their parents.
pub fn order<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    let V::Obj(Obj {
        kind: Kind::Set(all),
        ..
    }) = arg(args, 0)
    else {
        return cx.type_error("the hooks of a commit are in a Set");
    };
    let mut hooks: Vec<&'g Obj<'g>> = all.borrow().entries().filter_map(|e| e.0.obj()).collect();
    let seq = |h: &'g Obj<'g>| match get(c, h, SEQ) {
        V::Num(n) => n as u64,
        _ => 0,
    };
    let owner = |h: &'g Obj<'g>| get(c, h, OWNER).obj();
    let one = hooks.first().and_then(|h| owner(h));
    let alone = |h: &&'g Obj<'g>| match (owner(h), one) {
        (Some(a), Some(b)) => std::ptr::eq(a, b),
        _ => false,
    };
    if hooks.iter().all(alone) {
        hooks.sort_by_key(|h| seq(h));
    } else {
        // Each component by its place, counted from the leaves.
        let mut rank: FastMap<usize, usize> = FastMap::default();
        if let V::Obj(root) = c.v(Var::OwnerRoot) {
            visit(c, root, &mut rank);
        }
        let last = rank.len();
        let place = |h: &'g Obj<'g>| {
            let at = owner(h).map(|o| std::ptr::from_ref(o) as usize);
            at.and_then(|a| rank.get(&a).copied()).unwrap_or(last)
        };
        hooks.sort_by_key(|h| (place(h), seq(h)));
    }
    Ok(cx.array(hooks.into_iter().map(V::Obj).collect()))
}

fn visit<'g>(c: Core<'g>, o: &'g Obj<'g>, rank: &mut FastMap<usize, usize>) {
    if let Some(l) = render::children(c, o) {
        for child in l.borrow().iter().filter_map(|v| v.obj()) {
            visit(c, child, rank);
        }
    }
    let n = rank.len();
    rank.insert(std::ptr::from_ref(o) as usize, n);
}

/// `pruneSnapshots`, when no value of an earlier commit is kept.
pub fn prune<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: &[V<'g>]) -> Option<R<'g>> {
    let c = Core::new(cx, m);
    let kept = c.has(Var::HistoryCells) && !c.table(Var::HistoryCells).borrow().is_empty();
    (!kept).then_some(Ok(V::Undef))
}

/// What `useMemo` keeps: `[fn, deps, prev, has, value, module]`.
static MEMO: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        let (Some(state), Some(m)) = (env[0].obj().and_then(|o| o.array()), module_of(env[1]))
        else {
            return Ok(V::Undef);
        };
        let at = |i: usize| state.borrow()[i];
        let next = match list(cx, cx.call(at(1), V::Undef, &[])?)? {
            V::Undef => cx.array(Vec::new()),
            v => v,
        };
        if !at(3).truthy() || !same(at(2), next) {
            state.borrow_mut()[2] = next;
            state.borrow_mut()[3] = V::Bool(true);
            let v = signals::untracked(Core::new(cx, m), || cx.call(at(0), V::Undef, &[]))?;
            state.borrow_mut()[4] = v;
        }
        Ok(at(4))
    },
    0,
    FnKind::Arrow,
);

/// `createMemoDeps(fn, deps)`.
pub fn memo<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let state = vec![
        arg(args, 0),
        arg(args, 1),
        V::Undef,
        V::Bool(false),
        V::Undef,
    ];
    Ok(cx.func(&MEMO, &[cx.array(state), cx.namespace(m.info)]))
}
