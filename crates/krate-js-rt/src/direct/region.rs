//! `region` and `dyn` of the client helpers: what renders again when a
//! signal it reads changes. A text that stays a text is written in place;
//! everything else is what the compiled runtime does, with the value that was
//! already computed.

use super::signals::{Body, Cleanup, new_signal, read, start_effect, write};
use super::{Core, Direct, Fun, Var, nodes};
use crate::dom::direct::{host_of, marks, node_id, put_in, put_text};
use crate::dom::node;
use crate::heap::Tracer;
use crate::object::{Kind, Obj};
use crate::rt::{Cx, FnInfo, FnKind, Module, P, arg};
use crate::value::{R, Thrown, V};
use krate_logic_abi::Node;
use std::cell::Cell;

pub struct Region<'g> {
    pub m: &'g Module<'g>,
    owner: V<'g>,
    read: V<'g>,
    /// What makes nodes of the value; undefined when it is the value itself.
    build: V<'g>,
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
            self.build,
            self.cursor,
            self.prev.get(),
            self.retry.get(),
        ] {
            t.value(v);
        }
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
    build: V<'g>,
}

impl<'g> Ranged<'g> {
    pub fn trace(&self, t: &mut Tracer<'g>) {
        [self.owner, self.read, self.build]
            .iter()
            .for_each(|v| t.value(*v));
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

/// The region, when no component is tied to it.
pub fn plain<'g>(o: &'g Obj<'g>) -> Option<&'g Ranged<'g>> {
    // Its only own names are `__read` and, with components, `u`.
    ranged_of(o).filter(|_| o.slots.len() < 2)
}

fn markers<'g>(c: Core<'g>) -> (Node, Node) {
    let host = host_of(c.cx);
    let (start, end) = (host.create_comment(""), host.create_comment(""));
    marks(c.cx).borrow_mut().extend([start, end]);
    (start, end)
}

fn fill<'g>(c: Core<'g>, of: &Ranged<'g>, start: Node, end: Node, cursor: V<'g>) -> R<'g, ()> {
    let r = Region {
        m: of.m,
        owner: of.owner,
        read: of.read,
        build: of.build,
        start,
        end,
        cursor,
        first: Cell::new(true),
        prev: Cell::default(),
        retry: Cell::default(),
    };
    let r = c
        .cx
        .alloc(P::Object, Kind::Direct(Box::new(Direct::Region(r))));
    let e = start_effect(c, Body::Region(r))?;
    nodes::tie(c, start, Cleanup::Effect(e));
    Ok(())
}

static FILL: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        if let V::Obj(o) = env[0]
            && let Some(of) = ranged_of(o)
            && let (Some(start), Some(end)) = (node_id(env[1]), node_id(env[2]))
        {
            fill(Core::new(cx, of.m), of, start, end, env[3])?;
        }
        Ok(V::Undef)
    },
    0,
    FnKind::Arrow,
);

/// Renders between new markers at the end of `into`.
pub fn mount<'g>(c: Core<'g>, of: &Ranged<'g>, into: Node) -> R<'g, ()> {
    let (start, end) = markers(c);
    put_in(c.cx, into, start, None)?;
    put_in(c.cx, into, end, None)?;
    batch(c, || fill(c, of, start, end, V::Null))
}

static NOTHING: FnInfo = FnInfo::new("", |_, _, _, _| Ok(V::Undef), 0, FnKind::Arrow);

/// `krateRefsBatch`, when the build has refs.
fn batch<'g>(c: Core<'g>, f: impl FnOnce() -> R<'g, ()>) -> R<'g, ()> {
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

static ADOPT: FnInfo = FnInfo::new(
    "adopt",
    |cx, env, _, args| {
        let V::Obj(o) = env[0] else {
            return Ok(V::Undef);
        };
        let (Some(of), at) = (ranged_of(o), arg(args, 0)) else {
            return Ok(V::Undef);
        };
        let c = Core::new(cx, of.m);
        nodes::stale(cx, of.m, V::Undef, &[at])?;
        let (start, end) = markers(c);
        let (start, end) = (node(cx, start), node(cx, end));
        c.call(Fun::SafeInsertAt, &[at, start])?;
        let inner = cx.object();
        for name in ["parent", "next", "end"] {
            cx.define(inner, cx.atom(name), cx.get_named(at, name)?, 7);
        }
        let inner = V::Obj(inner);
        let run = cx.func(&FILL, &[env[0], start, end, inner]);
        batch(c, || cx.call(run, V::Undef, &[]).map(drop))?;
        // The retry threw again: the fallback stays inside the region.
        let retry = cx.get_named(at, "retryOwner")?;
        if !retry.nullish() && cx.get_named(retry, "inError")?.truthy() {
            cx.set_named(inner, "next", cx.get_named(at, "end")?)?;
        }
        c.call(Fun::SafeInsertAt, &[inner, end])?;
        cx.set_named(at, "next", cx.get_named(end, "nextSibling")?)?;
        Ok(V::Undef)
    },
    1,
    FnKind::Arrow,
);

/// What compiled code reads of a region.
pub(super) fn member<'g>(cx: Cx<'g>, o: &'g Obj<'g>, name: &str) -> Option<V<'g>> {
    ranged_of(o)?;
    match name {
        "__ka" => Some(V::Num(1.0)),
        "mount" => Some(cx.func(&MOUNT, &[V::Obj(o)])),
        "adopt" => Some(cx.func(&ADOPT, &[V::Obj(o)])),
        _ => None,
    }
}

fn make<'g>(c: Core<'g>, read: V<'g>, build: V<'g>) -> V<'g> {
    let of = Ranged {
        m: c.m,
        owner: c.v(Var::CurrentOwner),
        read,
        build,
    };
    let kind = Kind::Direct(Box::new(Direct::Ranged(of)));
    V::Obj(c.cx.alloc(P::Object, kind))
}

/// `region(read, build)`.
pub fn region<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    Ok(make(Core::new(cx, m), arg(args, 0), arg(args, 1)))
}

/// `dyn(read)`.
pub fn dynamic<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let (c, read) = (Core::new(cx, m), arg(args, 0));
    if c.call(Fun::InScene, &[])?.truthy() {
        return Ok(read);
    }
    let r = make(c, read, V::Undef);
    if let V::Obj(o) = r {
        cx.add(o, cx.atom("__read"), read, crate::object::DEFAULT);
    }
    Ok(r)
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

/// An error of the read: a promise is waited for, others go to the owner.
fn failed<'g>(c: Core<'g>, r: &Region<'g>) -> R<'g, ()> {
    let cx = c.cx;
    let e = cx.caught();
    if c.call(Fun::IsSuspend, &[e])?.truthy() {
        let thenable = cx.get_named(e, "thenable")?;
        let boundary = c.call(Fun::Lookup, &[c.v(Var::Suspense), r.owner])?;
        if boundary.truthy() {
            cx.call_named(boundary, "suspend", &[thenable])?;
        }
        if r.retry.get().nullish() {
            r.retry.set(new_signal(c, V::Num(0.0), false));
            read(cx, r.retry.get());
        }
        let again = cx.func(&AGAIN, &[r.retry.get()]);
        cx.call_named(thenable, "then", &[again, again])?;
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
        Ok(v) => v,
        Err(Thrown) => return failed(c, r),
    };
    let first = r.first.get();
    // The same value renders the same nodes.
    if !first && v.strict_eq(r.prev.get()) {
        return Ok(());
    }
    r.prev.set(v);
    if !r.build.nullish() || !in_place(c, r, v)? {
        let context = c.arr(Var::Context);
        context.borrow_mut().push(V::Null);
        let done = under(c, r.owner, false, || build(c, r, v));
        context.borrow_mut().pop();
        done?;
    }
    r.first.set(false);
    Ok(())
}

/// Calls a getter; one of a signal needs no call.
#[inline]
pub(super) fn value<'g>(cx: Cx<'g>, f: V<'g>) -> R<'g> {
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
    let tree = under(c, owner, true, || match r.build {
        V::Undef => Ok(v),
        f => c.cx.call(f, V::Undef, &[v]),
    })?;
    if r.first.get() && r.cursor.truthy() {
        return c.call(Fun::AdoptValue, &[tree, r.cursor]);
    }
    let (start, end) = (node(c.cx, r.start), node(c.cx, r.end));
    c.call(Fun::AdoptRange, &[tree, start, end])?;
    c.call(Fun::MountFields, &[start, end])
}
