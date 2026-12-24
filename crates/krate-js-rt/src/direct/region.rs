//! `region` and `dyn` of the client helpers: what renders again when a
//! signal it reads changes. A text that stays a text is written in place;
//! everything else is what the compiled runtime does, with the value that was
//! already computed.

use super::adopt::{self, At};
use super::signals::{Body, Cleanup, new_signal, read, start_effect, write};
use super::{Core, Direct, Fun, Var, nodes, render as components};
use crate::dom::direct::{host_of, marks, put_in, put_text};
use crate::dom::node;
use crate::heap::Tracer;
use crate::object::{Kind, Obj};
use crate::rt::{Cx, FnInfo, FnKind, Module, arg};
use crate::value::{Atom, R, Thrown, V};
use krate_logic_abi::Node;
use std::cell::Cell;

/// What a region makes of the value it reads.
#[derive(Clone, Copy)]
pub enum How<'g> {
    /// The value itself is shown.
    Value,
    /// It is not read again: `owned`.
    Held,
    Build(V<'g>),
    /// `test ? a : b`
    Cond(V<'g>, V<'g>),
    /// `test && a`
    And(V<'g>),
    /// `test || b`
    Or(V<'g>),
    /// `test ?? b`
    Nullish(V<'g>),
    /// A new key renders again.
    Keyed(V<'g>),
}

impl<'g> How<'g> {
    fn trace(self, t: &mut Tracer<'g>) {
        match self {
            How::Value | How::Held => {}
            How::Build(a) | How::And(a) | How::Or(a) | How::Nullish(a) | How::Keyed(a) => {
                t.value(a)
            }
            How::Cond(a, b) => {
                t.value(a);
                t.value(b);
            }
        }
    }

    /// The part of the value that decides what is rendered.
    fn pick(self, v: V<'g>) -> V<'g> {
        match self {
            How::Cond(..) => V::Bool(v.truthy()),
            How::And(_) if v.truthy() => V::Bool(true),
            How::Or(_) if !v.truthy() => V::Bool(false),
            // No value that is there is this one.
            How::Nullish(_) if v.nullish() => V::Empty,
            _ => v,
        }
    }

    fn build(self, cx: Cx<'g>, v: V<'g>) -> R<'g> {
        let f = match self {
            How::Value | How::Held => return Ok(v),
            How::Build(f) => return cx.call(f, V::Undef, &[v]),
            How::Cond(a, b) => match v {
                V::Bool(true) => a,
                _ if b.truthy() => b,
                _ => return Ok(V::Null),
            },
            How::And(a) if matches!(v, V::Bool(true)) => a,
            How::Or(b) if matches!(v, V::Bool(false)) => b,
            How::Nullish(b) if matches!(v, V::Empty) => b,
            How::Keyed(f) => f,
            _ => return Ok(v),
        };
        cx.call(f, V::Undef, &[])
    }
}

pub struct Region<'g> {
    pub m: &'g Module<'g>,
    owner: V<'g>,
    read: V<'g>,
    how: How<'g>,
    start: Node,
    end: Node,
    cursor: V<'g>,
    first: Cell<bool>,
    prev: Cell<V<'g>>,
    /// Counts up when a promise the region waits for settles.
    retry: Cell<V<'g>>,
}

impl<'g> Region<'g> {
    pub fn trace(&self, t: &mut Tracer<'g>) {
        for v in [
            self.owner,
            self.read,
            self.cursor,
            self.prev.get(),
            self.retry.get(),
        ] {
            t.value(v);
        }
        self.how.trace(t);
    }
}

fn region_of<'g>(o: &'g Obj<'g>) -> Option<&'g Region<'g>> {
    match &o.kind {
        Kind::Direct(d) => match &**d {
            Direct::Region(r) => Some(r),
            _ => None,
        },
        _ => None,
    }
}

/// What `region` returns: something that mounts, or adopts the nodes at a
/// cursor (`ranged`).
pub struct Ranged<'g> {
    m: &'g Module<'g>,
    owner: V<'g>,
    read: V<'g>,
    how: How<'g>,
}

impl<'g> Ranged<'g> {
    pub fn trace(&self, t: &mut Tracer<'g>) {
        [self.owner, self.read].iter().for_each(|v| t.value(*v));
        self.how.trace(t);
    }
}

fn ranged_of<'g>(o: &'g Obj<'g>) -> Option<&'g Ranged<'g>> {
    match &o.kind {
        Kind::Direct(d) => match &**d {
            Direct::Ranged(r) => Some(r),
            _ => None,
        },
        _ => None,
    }
}

fn markers<'g>(c: Core<'g>) -> (Node, Node) {
    let host = host_of(c.cx);
    let (start, end) = (host.create_comment(""), host.create_comment(""));
    marks(c.cx).borrow_mut().extend([start, end]);
    (start, end)
}

fn fill<'g>(c: Core<'g>, of: &Ranged<'g>, start: Node, end: Node, cursor: V<'g>) -> R<'g, ()> {
    if matches!(of.how, How::Held) {
        return match cursor {
            V::Null => adopt::range(c, of.read, start, end),
            _ => adopt::value(c, of.read, At(cursor)),
        };
    }
    let r = Region {
        m: of.m,
        owner: of.owner,
        read: of.read,
        how: of.how,
        start,
        end,
        cursor,
        first: Cell::new(true),
        prev: Cell::default(),
        retry: Cell::default(),
    };
    let r = c.cx.alloc_direct(Direct::Region(r));
    let e = start_effect(c, Body::Region(r))?;
    nodes::tie(c, start, Cleanup::Effect(e));
    Ok(())
}

/// Renders between new markers at the end of `into`.
pub fn mount<'g>(c: Core<'g>, of: &Ranged<'g>, into: Node) -> R<'g, ()> {
    let (start, end) = markers(c);
    put_in(c.cx, into, start, None)?;
    put_in(c.cx, into, end, None)?;
    batch(c, || fill(c, of, start, end, V::Null))
}

static NOTHING: FnInfo = FnInfo::new("", |_, _, _, _| Ok(V::Undef), 0, FnKind::Arrow);

/// `krateRefsBatch`, when the build has refs.
pub fn batch<'g>(c: Core<'g>, f: impl FnOnce() -> R<'g, ()>) -> R<'g, ()> {
    if !c.has(Var::RefsDepth) || c.fun(Fun::RefsBatch).is_none() {
        return f();
    }
    c.add(Var::RefsDepth, 1.0);
    let r = f();
    if c.add(Var::RefsDepth, -1.0) == 0.0 {
        // The end of an outermost batch attaches what was collected.
        c.call(Fun::RefsBatch, &[c.cx.func(&NOTHING, &[])])?;
    }
    r
}

static MOUNT: FnInfo = FnInfo::new(
    "mount",
    |cx, env, _, _| {
        let (id, into) = crate::dom::direct::fragment(cx);
        if let V::Obj(o) = env[0]
            && let Some(of) = ranged_of(o)
        {
            mount(Core::new(cx, of.m), of, id)?;
        }
        Ok(into)
    },
    0,
    FnKind::Arrow,
);

/// Renders onto the nodes at a cursor, between new markers.
pub fn adopt<'g>(c: Core<'g>, of: &Ranged<'g>, at: At<'g>) -> R<'g, ()> {
    let cx = c.cx;
    adopt::drop_stale(c, at)?;
    let (start, end) = markers(c);
    adopt::insert(c, at, start)?;
    let inner = At::new(c, at.parent(c)?, at.next(c)?, at.end(c)?);
    batch(c, || fill(c, of, start, end, inner.0))?;
    // The retry threw again: the fallback stays inside the region.
    let retry = cx.get_atom(at.0, c.known().retry_owner)?;
    if !retry.nullish() && cx.get_named(retry, "inError")?.truthy() {
        inner.go(c, at.end(c)?)?;
    }
    adopt::insert(c, inner, end)?;
    at.go(c, host_of(cx).next_sibling(end, false))
}

static ADOPT: FnInfo = FnInfo::new(
    "adopt",
    |cx, env, _, args| {
        if let V::Obj(o) = env[0]
            && let Some(of) = ranged_of(o)
        {
            adopt(Core::new(cx, of.m), of, At(arg(args, 0)))?;
        }
        Ok(V::Undef)
    },
    1,
    FnKind::Arrow,
);

static READ: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        let Some(of) = env[0].obj().and_then(ranged_of) else {
            return Ok(V::Undef);
        };
        let v = cx.call(of.read, V::Undef, &[])?;
        of.how.build(cx, of.how.pick(v))
    },
    0,
    FnKind::Arrow,
);

/// What compiled code reads of a region.
pub(super) fn member<'g>(cx: Cx<'g>, o: &'g Obj<'g>, of: &Ranged<'g>, a: Atom) -> Option<V<'g>> {
    let known = Core::new(cx, of.m).known();
    match a {
        _ if a == known.adoptable => Some(V::Num(1.0)),
        _ if a == known.mount => Some(cx.func(&MOUNT, &[V::Obj(o)])),
        _ if a == known.adopt => Some(cx.func(&ADOPT, &[V::Obj(o)])),
        // What it reads, for `<Slot>`, which renders the element itself.
        _ if a == known.read => match of.how {
            How::Value => Some(of.read),
            How::Held | How::Build(_) => None,
            _ => Some(cx.func(&READ, &[V::Obj(o)])),
        },
        _ => None,
    }
}

fn make<'g>(c: Core<'g>, read: V<'g>, how: How<'g>) -> V<'g> {
    let of = Ranged {
        m: c.m,
        owner: c.v(Var::CurrentOwner),
        read,
        how,
    };
    V::Obj(c.cx.alloc_direct(Direct::Ranged(of)))
}

/// `owned(value)` of what gets markers.
pub fn holding<'g>(c: Core<'g>, v: V<'g>) -> V<'g> {
    make(c, v, How::Held)
}

/// `region(read, build)`.
pub fn region<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let how = How::Build(arg(args, 1));
    Ok(make(Core::new(cx, m), arg(args, 0), how))
}

/// A renderer runs these itself, as a function of what they show.
static IN_SCENE: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        let v = cx.call(env[0], V::Undef, &[])?;
        let V::Num(kind) = env[1] else { return Ok(v) };
        let how = kind_of(kind as u8, env[2], env[3]);
        how.build(cx, how.pick(v))
    },
    0,
    FnKind::Arrow,
);

fn kind_of<'g>(kind: u8, a: V<'g>, b: V<'g>) -> How<'g> {
    match kind {
        0 => How::Cond(a, b),
        1 => How::And(a),
        2 => How::Or(a),
        3 => How::Nullish(a),
        _ => How::Keyed(a),
    }
}

fn choice<'g>(cx: Cx<'g>, m: &'g Module<'g>, kind: u8, args: &[V<'g>]) -> R<'g> {
    let c = Core::new(cx, m);
    let (read, a, b) = (arg(args, 0), arg(args, 1), arg(args, 2));
    if components::in_scene(c)? {
        let kind = V::Num(f64::from(kind));
        return Ok(cx.func(&IN_SCENE, &[read, kind, a, b]));
    }
    Ok(make(c, read, kind_of(kind, a, b)))
}

pub fn cond<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    choice(cx, m, 0, args)
}
pub fn and<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    choice(cx, m, 1, args)
}
pub fn or<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    choice(cx, m, 2, args)
}
pub fn nullish<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    choice(cx, m, 3, args)
}
pub fn keyed<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    choice(cx, m, 4, args)
}

/// `dyn(read)`.
pub fn dynamic<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let (c, read) = (Core::new(cx, m), arg(args, 0));
    if components::in_scene(c)? {
        return Ok(read);
    }
    Ok(make(c, read, How::Value))
}

/// Runs `f` under an owner, with `h` making descriptions when `nodes`.
fn under<'g>(c: Core<'g>, owner: V<'g>, nodes: bool, f: impl FnOnce() -> R<'g>) -> R<'g> {
    let was = c.swap(Var::CurrentOwner, owner);
    let by = f64::from(u8::from(nodes));
    c.add(Var::VnodeDepth, by);
    let r = f();
    c.add(Var::VnodeDepth, -by);
    c.s(Var::CurrentOwner, was);
    r
}

static AGAIN: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        if let Some(V::Num(n)) = super::signal_of(env[0]).map(|s| s.value.get()) {
            write(cx, env[0], V::Num(n + 1.0))?;
        }
        Ok(V::Undef)
    },
    0,
    FnKind::Arrow,
);

/// The nearest boundary waits for a promise; what reads the signal runs again
/// when it settles.
pub fn wait<'g>(c: Core<'g>, thenable: V<'g>, owner: V<'g>, retry: V<'g>) -> R<'g> {
    let cx = c.cx;
    let owner = match owner {
        // `krateLookup` takes the current owner for none.
        V::Undef => c.v(Var::CurrentOwner),
        v => v,
    };
    let boundary = components::find(c, c.v(Var::Suspense), owner)?;
    if boundary.truthy() {
        cx.call_named(boundary, "suspend", &[thenable])?;
    }
    let retry = match retry {
        v if v.nullish() => new_signal(c, V::Num(0.0), false),
        v => v,
    };
    read(cx, retry);
    let again = cx.func(&AGAIN, &[retry]);
    cx.call_named(thenable, "then", &[again, again])?;
    Ok(retry)
}

/// An error of the read: a promise is waited for, others go to the owner.
fn failed<'g>(c: Core<'g>, r: &Region<'g>) -> R<'g, ()> {
    let cx = c.cx;
    let e = cx.caught();
    if c.call(Fun::IsSuspend, &[e])?.truthy() {
        let thenable = cx.get_named(e, "thenable")?;
        r.retry.set(wait(c, thenable, r.owner, r.retry.get())?);
        return Ok(());
    }
    let route = c.v(Var::RouteError);
    if route.truthy() {
        let mut kind = V::Null;
        if r.owner.truthy() {
            let name = cx.get_named(r.owner, "__kname")?;
            if name.truthy() {
                let o = cx.object();
                cx.define(o, cx.atom("displayName"), name, 7);
                kind = V::Obj(o);
            }
        }
        if cx.call(route, V::Undef, &[e, r.owner, kind])?.truthy() {
            return Ok(());
        }
    }
    cx.throw(e)
}

/// The body of the effect of a region.
pub fn render<'g>(c: Core<'g>, o: &'g Obj<'g>) -> R<'g, ()> {
    let Some(r) = region_of(o) else {
        return Ok(());
    };
    let cx = c.cx;
    if !r.retry.get().nullish() {
        read(cx, r.retry.get());
    }
    let v = match under(c, r.owner, true, || value(cx, r.read)) {
        Ok(v) => r.how.pick(v),
        Err(Thrown) => return failed(c, r),
    };
    let first = r.first.get();
    // The same value renders the same nodes.
    if !first && same(v, r.prev.get()) {
        return Ok(());
    }
    r.prev.set(v);
    if !matches!(r.how, How::Value) || !in_place(c, r, v)? {
        let context = c.arr(Var::Context);
        context.borrow_mut().push(V::Null);
        let done = under(c, r.owner, false, || build(c, r, v));
        context.borrow_mut().pop();
        done?;
    }
    r.first.set(false);
    Ok(())
}

fn same<'g>(a: V<'g>, b: V<'g>) -> bool {
    matches!((a, b), (V::Empty, V::Empty)) || a.strict_eq(b)
}

/// Calls a getter; one of a signal needs no call.
#[inline]
pub fn value<'g>(cx: Cx<'g>, f: V<'g>) -> R<'g> {
    match super::signals::getter_of(f) {
        Some(s) => Ok(read(cx, s)),
        None => cx.call(f, V::Undef, &[]),
    }
}

/// Writes a text where a text is. False when that is not all there is to do.
fn in_place<'g>(c: Core<'g>, r: &Region<'g>, v: V<'g>) -> R<'g, bool> {
    let cx = c.cx;
    if !matches!(v, V::Num(_) | V::Str(_)) {
        return Ok(false);
    }
    let host = host_of(cx);
    if r.first.get() {
        // Nothing is between new markers, unless there are nodes to adopt.
        let Some(parent) = host.parent(r.end).filter(|_| !r.cursor.truthy()) else {
            return Ok(false);
        };
        let text = host.create_text(&cx.to_js(v)?.utf8());
        put_in(cx, parent, text, Some(r.end))?;
        return Ok(true);
    }
    let Some(text) = host.next_sibling(r.start, false) else {
        return Ok(false);
    };
    if host.node_type(text) != 3 || host.next_sibling(text, false) != Some(r.end) {
        return Ok(false);
    }
    if nodes::has_ties(c, text) {
        return Ok(false);
    }
    let s = cx.to_js(v)?;
    let new = s.utf8();
    let old = host.data(text).unwrap_or_default();
    // The runtime splits a text that starts with the new one.
    if new.is_empty() || (old.len() > new.len() && old.starts_with(&*new)) {
        return Ok(false);
    }
    if old != new {
        put_text(cx, text, &new);
    }
    Ok(true)
}

fn build<'g>(c: Core<'g>, r: &Region<'g>, v: V<'g>) -> R<'g> {
    if !r.first.get() {
        nodes::end_between(c, r.start, r.end)?;
    }
    batch(c, || place(c, r, v).map(drop)).map(|()| V::Undef)
}

fn place<'g>(c: Core<'g>, r: &Region<'g>, v: V<'g>) -> R<'g> {
    let owner = c.v(Var::CurrentOwner);
    let tree = under(c, owner, true, || r.how.build(c.cx, v))?;
    if r.first.get() && r.cursor.truthy() {
        return adopt::value(c, tree, At(r.cursor)).map(|()| V::Undef);
    }
    adopt::range(c, tree, r.start, r.end)?;
    fields(c, r.start, r.end)?;
    Ok(V::Undef)
}

/// `mountFields`: fields that were made here get their value as a property.
/// Most regions have none.
fn fields<'g>(c: Core<'g>, start: Node, end: Node) -> R<'g, ()> {
    let host = host_of(c.cx);
    let mut at = host.next_sibling(start, false);
    while let Some(id) = at.filter(|id| *id != end) {
        if host.node_type(id) == 1
            && (host.local_name(id) == "input"
                || host
                    .query(id, "input[value]", 1)
                    .is_none_or(|l| !l.is_empty()))
        {
            let around = [node(c.cx, start), node(c.cx, end)];
            return c.call(Fun::MountFields, &around).map(drop);
        }
        at = host.next_sibling(id, false);
    }
    Ok(())
}
