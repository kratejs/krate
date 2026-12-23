//! `region` and `dyn` of the client helpers: what renders again when a
//! signal it reads changes. A text that stays a text is written in place;
//! everything else is what the compiled runtime does, with the value that was
//! already computed.

use super::signals::{Body, disposer, new_signal, read, start_effect, write};
use super::{Core, Direct, Fun, Var, nodes};
use crate::dom::direct::{host_of, node_id, put_text};
use crate::heap::Tracer;
use crate::object::{Kind, Obj};
use crate::rt::{Cx, FnInfo, FnKind, Module, P, arg};
use crate::value::{R, Thrown, V};
use std::cell::Cell;

pub struct Region<'g> {
    pub m: &'g Module<'g>,
    owner: V<'g>,
    read: V<'g>,
    /// What makes nodes of the value; undefined when it is the value itself.
    build: V<'g>,
    start: V<'g>,
    end: V<'g>,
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
            self.start,
            self.end,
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

static MOUNT: FnInfo = FnInfo::new(
    "",
    |cx, env, _, args| {
        let V::Obj(Obj {
            kind: Kind::Module(m, _),
            ..
        }) = env[0]
        else {
            return Ok(V::Undef);
        };
        let c = Core::new(cx, m);
        let r = Region {
            m,
            owner: env[1],
            read: env[2],
            build: env[3],
            start: arg(args, 0),
            end: arg(args, 1),
            cursor: arg(args, 2),
            first: Cell::new(true),
            prev: Cell::default(),
            retry: Cell::default(),
        };
        let r = cx.alloc(P::Object, Kind::Direct(Box::new(Direct::Region(r))));
        let e = start_effect(c, Body::Region(r))?;
        nodes::tie(c, arg(args, 0), disposer(cx, e));
        Ok(V::Undef)
    },
    3,
    FnKind::Arrow,
);

fn make<'g>(c: Core<'g>, read: V<'g>, build: V<'g>) -> R<'g> {
    let env = [c.cx.namespace(c.m.info), c.v(Var::CurrentOwner), read, build];
    let mount = c.cx.func(&MOUNT, &env);
    c.call(Fun::Ranged, &[mount])
}

/// `region(read, build)`.
pub fn region<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    make(Core::new(cx, m), arg(args, 0), arg(args, 1))
}

/// `dyn(read)`.
pub fn dynamic<'g>(cx: Cx<'g>, m: &'g Module<'g>, _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let (c, read) = (Core::new(cx, m), arg(args, 0));
    if c.call(Fun::InScene, &[])?.truthy() {
        return Ok(read);
    }
    let r = make(c, read, V::Undef)?;
    cx.set_named(r, "__read", read)?;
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
    if first || !r.build.nullish() || !in_place(c, r, v)? {
        let context = c.arr(Var::Context);
        context.borrow_mut().push(V::Null);
        let done = under(c, r.owner, false, || build(c, o, r, v));
        context.borrow_mut().pop();
        done?;
    }
    r.first.set(false);
    Ok(())
}

/// Calls a getter; one of a signal needs no call.
#[inline]
fn value<'g>(cx: Cx<'g>, f: V<'g>) -> R<'g> {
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
    let (Some(start), Some(end)) = (node_id(r.start), node_id(r.end)) else {
        return Ok(false);
    };
    let host = host_of(cx);
    let Some(text) = host.next_sibling(start, false) else {
        return Ok(false);
    };
    if host.node_type(text) != 3 || host.next_sibling(text, false) != Some(end) {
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

static BUILD: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        if let V::Obj(o) = env[0]
            && let Some(r) = region_of(o)
        {
            place(Core::new(cx, r.m), r, env[1])?;
        }
        Ok(V::Undef)
    },
    0,
    FnKind::Arrow,
);

fn build<'g>(c: Core<'g>, o: &'g Obj<'g>, r: &Region<'g>, v: V<'g>) -> R<'g> {
    let cx = c.cx;
    if !r.first.get()
        && let (Some(start), Some(end)) = (node_id(r.start), node_id(r.end))
    {
        nodes::end_between(c, start, end)?;
    }
    if c.fun(Fun::RefsBatch).is_none() {
        return place(c, r, v);
    }
    c.call(Fun::RefsBatch, &[cx.func(&BUILD, &[V::Obj(o), v])])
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
    c.call(Fun::AdoptRange, &[tree, r.start, r.end])?;
    c.call(Fun::MountFields, &[r.start, r.end])
}
