//! `Proxy`: making and revoking one, and the traps of what is done to an
//! object as a whole. Those of one property are where properties are.

use crate::object::{Kind, Obj, Shape};
use crate::rt::{Ctx, Cx, FnInfo, FnKind, arg};
use crate::value::{R, V};

/// A proxy of `target`.
pub(crate) fn proxy<'g>(cx: Cx<'g>, target: &'g Obj<'g>, handler: &'g Obj<'g>) -> &'g Obj<'g> {
    // A shape of its own: caches never see another object through it.
    let shape = cx.pools.shapes.alloc(Shape::root(None));
    let of = [V::Obj(target), cx.var(V::Obj(handler))];
    cx.pools.objs.make(shape, Kind::Proxy, &of, &[], 0)
}

fn make<'g>(cx: Cx<'g>, args: &[V<'g>]) -> R<'g, &'g Obj<'g>> {
    let (V::Obj(t), V::Obj(h)) = (arg(args, 0), arg(args, 1)) else {
        return cx.type_error("Cannot create a proxy with a non-object as target or handler");
    };
    Ok(proxy(cx, t, h))
}

fn constructor<'g>(cx: Cx<'g>, _: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if matches!(cx.new_target.replace(V::Undef), V::Undef) {
        return cx.type_error("Constructor Proxy requires 'new'");
    }
    make(cx, args).map(V::Obj)
}
pub(crate) static CONSTRUCTOR: FnInfo = FnInfo::new("Proxy", constructor, 2, FnKind::Ctor);

fn refuse<'g>(cx: Cx<'g>, _: &[V<'g>], _: V<'g>, _: &[V<'g>]) -> R<'g> {
    cx.type_error("Cannot perform an operation on a proxy that has been revoked")
}
static REFUSE: FnInfo = FnInfo::new("", refuse, 0, FnKind::Arrow);

const TRAPS: [&str; 13] = [
    "apply",
    "construct",
    "defineProperty",
    "deleteProperty",
    "get",
    "getOwnPropertyDescriptor",
    "getPrototypeOf",
    "has",
    "isExtensible",
    "ownKeys",
    "preventExtensions",
    "set",
    "setPrototypeOf",
];

/// `env` is the proxy. A revoked one has a handler on which looking up any
/// trap throws.
fn revoke<'g>(cx: Cx<'g>, env: &[V<'g>], _: V<'g>, _: &[V<'g>]) -> R<'g> {
    if let V::Obj(o) = env[0]
        && let (Kind::Proxy, [_, V::Cell(handler)]) = (&o.kind, o.env())
    {
        let revoked = cx.alloc(None, Kind::Plain);
        let refuse = cx.func(&REFUSE, &[]);
        for trap in TRAPS {
            cx.define_acc(revoked, cx.atom(trap), Some(refuse), None, 0);
        }
        handler.v.set(V::Obj(revoked));
    }
    Ok(V::Undef)
}
static REVOKE: FnInfo = FnInfo::new("", revoke, 0, FnKind::Arrow);

fn revocable<'g>(cx: Cx<'g>, _: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let proxy = V::Obj(make(cx, args)?);
    let out = cx.object();
    cx.define(out, cx.atom("proxy"), proxy, crate::object::DEFAULT);
    let f = cx.func(&REVOKE, &[proxy]);
    cx.define(out, cx.atom("revoke"), f, crate::object::DEFAULT);
    Ok(V::Obj(out))
}
static REVOCABLE: FnInfo = FnInfo::new("revocable", revocable, 2, FnKind::Arrow);

pub(crate) fn install<'g>(cx: Cx<'g>) {
    let f = cx.func(&CONSTRUCTOR, &[]);
    if let V::Obj(o) = f {
        let revocable = cx.func(&REVOCABLE, &[]);
        cx.define(o, cx.atom("revocable"), revocable, crate::object::HIDDEN);
    }
    cx.set_global("Proxy", f);
}

/// The target and, when the handler has the trap, the handler and the trap.
type Trap<'g> = (&'g Obj<'g>, Option<(V<'g>, V<'g>)>);

impl<'g> Ctx<'g> {
    pub(crate) fn trap(&'g self, o: &'g Obj<'g>, name: &str) -> R<'g, Option<Trap<'g>>> {
        let Some((target, handler)) = o.proxied() else {
            return Ok(None);
        };
        self.check_stack()?;
        let handler = V::Obj(handler);
        let trap = self.get_named(handler, name)?;
        Ok(Some((target, (!trap.nullish()).then_some((handler, trap)))))
    }

    /// `[[GetPrototypeOf]]`.
    pub(crate) fn prototype_of(&'g self, o: &'g Obj<'g>) -> R<'g, Option<&'g Obj<'g>>> {
        let Some((target, trap)) = self.trap(o, "getPrototypeOf")? else {
            return Ok(o.proto());
        };
        let Some((handler, trap)) = trap else {
            return self.prototype_of(target);
        };
        let result = self.call(trap, handler, &[V::Obj(target)])?;
        if !matches!(result, V::Obj(_) | V::Null) {
            return self.type_error("'getPrototypeOf' on proxy: not an object or null");
        }
        if !self.extensible(target)? && !result.strict_eq(self.prototype_of(target)?.map_or(V::Null, V::Obj)) {
            return self.type_error("Proxy cannot change the prototype of a non-extensible target");
        }
        Ok(result.obj())
    }

    pub(crate) fn extensible(&'g self, o: &'g Obj<'g>) -> R<'g, bool> {
        let Some((target, trap)) = self.trap(o, "isExtensible")? else {
            return Ok(!o.fixed());
        };
        let Some((handler, trap)) = trap else {
            return self.extensible(target);
        };
        let said = self.call(trap, handler, &[V::Obj(target)])?.truthy();
        if said != self.extensible(target)? {
            return self.type_error("'isExtensible' on proxy: not what the target says");
        }
        Ok(said)
    }

    /// `[[PreventExtensions]]` of a proxy: `false` when it is refused.
    pub(crate) fn prevent(&'g self, o: &'g Obj<'g>) -> R<'g, bool> {
        let Some((target, trap)) = self.trap(o, "preventExtensions")? else {
            o.fix();
            return Ok(true);
        };
        let Some((handler, trap)) = trap else {
            return self.prevent(target);
        };
        let done = self.call(trap, handler, &[V::Obj(target)])?.truthy();
        if done && self.extensible(target)? {
            return self.type_error("'preventExtensions' on proxy: the target is extensible");
        }
        Ok(done)
    }

    /// `[[SetPrototypeOf]]`: `false` when it is refused.
    pub(crate) fn change_prototype(
        &'g self,
        o: &'g Obj<'g>,
        proto: Option<&'g Obj<'g>>,
    ) -> R<'g, bool> {
        let Some((target, trap)) = self.trap(o, "setPrototypeOf")? else {
            return Ok(crate::object_api::set_prototype(self, o, proto));
        };
        let Some((handler, trap)) = trap else {
            return self.change_prototype(target, proto);
        };
        let proto = proto.map_or(V::Null, V::Obj);
        let done = self.call(trap, handler, &[V::Obj(target), proto])?.truthy();
        if done && !self.extensible(target)? && !proto.strict_eq(self.prototype_of(target)?.map_or(V::Null, V::Obj)) {
            return self.type_error("Proxy cannot change the prototype of a non-extensible target");
        }
        Ok(done)
    }

    /// `new` of a proxy.
    pub(crate) fn construct_proxy(
        &'g self,
        o: &'g Obj<'g>,
        args: &[V<'g>],
        new_target: V<'g>,
    ) -> R<'g> {
        let Some((target, trap)) = self.trap(o, "construct")? else {
            return self.type_error("not a proxy");
        };
        let Some((handler, trap)) = trap else {
            return self.construct_as(V::Obj(target), args, new_target);
        };
        if target.func().is_none() && !matches!(target.kind, Kind::Proxy) {
            return self.type_error("object is not a constructor");
        }
        let list = self.array(args.to_vec());
        let out = self.call(trap, handler, &[V::Obj(target), list, new_target])?;
        match out {
            V::Obj(_) => Ok(out),
            _ => self.type_error("'construct' on proxy: trap returned a non-object"),
        }
    }
}

