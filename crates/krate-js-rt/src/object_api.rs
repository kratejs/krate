//! The parts of `Object` that need more than a few lines: tags, the old
//! accessor methods of the prototype, `__proto__` and integrity.

use crate::slot::Slot;
use crate::builtins::{List, methods};
use crate::object::{ACC, C, E, Kind, Obj, Prop, W};
use crate::rt::{Cx, FnInfo, FnKind, P, arg};
use crate::value::{R, V};

/// `ToObject`.
pub(crate) fn to_object<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, &'g Obj<'g>> {
    match v {
        V::Obj(o) => Ok(o),
        v if v.nullish() => cx.type_error("Cannot convert undefined or null to object"),
        v => {
            let proto = cx.base(v, String::new)?;
            Ok(cx.alloc_with(proto, Kind::Boxed(Slot::of(v))))
        }
    }
}

/// `Object.prototype.toString`.
pub(crate) fn tag<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g> {
    let builtin = match this {
        V::Undef => return Ok(cx.str("[object Undefined]")),
        V::Null => return Ok(cx.str("[object Null]")),
        V::Obj(mut o) => {
            while let Some((target, _)) = o.proxied() {
                o = target;
            }
            match &o.kind {
                Kind::Array(_) => "Array",
                Kind::Arguments => "Arguments",
                Kind::Func(..) => "Function",
                Kind::Error => "Error",
                Kind::Date(_) => "Date",
                Kind::Regex(_) => "RegExp",
                Kind::Boxed(v) if matches!(v.get(), V::Num(_)) => "Number",
                Kind::Boxed(v) if matches!(v.get(), V::Bool(_)) => "Boolean",
                Kind::Boxed(v) if matches!(v.get(), V::Str(_)) => "String",
                _ => "Object",
            }
        }
        V::Bool(_) => "Boolean",
        V::Num(_) => "Number",
        V::Str(_) => "String",
        _ => "Object",
    };
    let own = cx.get_atom(this, cx.names.to_string_tag)?;
    let tag = match own {
        V::Str(s) => s.utf8().into_owned(),
        _ => builtin.to_string(),
    };
    Ok(cx.str(&format!("[object {tag}]")))
}

/// `Object.setPrototypeOf` of an object: `false` when it is refused.
pub(crate) fn set_prototype<'g>(cx: Cx<'g>, o: &'g Obj<'g>, proto: Option<&'g Obj<'g>>) -> bool {
    if o.proto().map(std::ptr::from_ref) == proto.map(std::ptr::from_ref) {
        return true;
    }
    if o.fixed() || std::ptr::eq(o, cx.proto(P::Object)) {
        return false;
    }
    let mut at = proto;
    while let Some(p) = at {
        if std::ptr::eq(p, o) {
            return false;
        }
        at = p.proto();
    }
    cx.set_proto(o, proto);
    true
}

pub(crate) fn set_prototype_of<'g>(cx: Cx<'g>, target: V<'g>, proto: V<'g>) -> R<'g> {
    if target.nullish() {
        return cx.type_error("Object.setPrototypeOf called on null or undefined");
    }
    let proto = match proto {
        V::Null => None,
        V::Obj(p) => Some(p),
        _ => return cx.type_error("Object prototype may only be an Object or null"),
    };
    if let V::Obj(o) = target
        && !cx.change_prototype(o, proto)?
    {
        return cx.type_error("Cannot set the prototype of this object");
    }
    Ok(target)
}

/// `isFrozen` and, without `writable`, `isSealed`.
pub(crate) fn locked<'g>(cx: Cx<'g>, v: V<'g>, writable: bool) -> R<'g> {
    let V::Obj(o) = v else {
        return Ok(V::Bool(true));
    };
    if !o.fixed() {
        return Ok(V::Bool(false));
    }
    // Elements of arrays are guarded by `fixed` alone.
    for a in cx.own_keys(o)? {
        if o.array().is_some() || o.func().is_some() {
            break;
        }
        let Some(p) = cx.own(o, a)? else { continue };
        let f = p.flags();
        if f & C != 0 || writable && f & ACC == 0 && f & W != 0 {
            return Ok(V::Bool(false));
        }
    }
    Ok(V::Bool(true))
}

fn get_proto<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, _: &[V<'g>]) -> R<'g> {
    let o = to_object(cx, this)?;
    Ok(cx.prototype_of(o)?.map_or(V::Null, V::Obj))
}

fn set_proto<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, args: &[V<'g>]) -> R<'g> {
    if this.nullish() {
        return cx.type_error("__proto__ of null or undefined");
    }
    let to = arg(args, 0);
    if let (V::Obj(o), V::Obj(_) | V::Null) = (this, to)
        && !cx.change_prototype(o, to.obj())?
    {
        return cx.type_error("Cannot set the prototype of this object");
    }
    Ok(V::Undef)
}

static GET_PROTO: FnInfo = FnInfo::new("get __proto__", get_proto, 0, FnKind::Arrow);
static SET_PROTO: FnInfo = FnInfo::new("set __proto__", set_proto, 1, FnKind::Arrow);

fn define_old<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], setter: bool) -> R<'g> {
    let o = to_object(cx, this)?;
    let f = arg(args, 1);
    if f.obj().and_then(Obj::func).is_none() {
        return cx.type_error("the accessor is not a function");
    }
    let d = cx.object();
    cx.define(d, cx.atom(if setter { "set" } else { "get" }), f, E | W | C);
    cx.define(d, cx.atom("enumerable"), V::Bool(true), E | W | C);
    cx.define(d, cx.atom("configurable"), V::Bool(true), E | W | C);
    let a = cx.to_key(arg(args, 0))?;
    cx.define_from(o, a, V::Obj(d))?;
    Ok(V::Undef)
}

fn lookup<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], setter: bool) -> R<'g> {
    let mut at = Some(to_object(cx, this)?);
    let a = cx.to_key(arg(args, 0))?;
    while let Some(o) = at {
        if let Some(p) = cx.own(o, a)? {
            return Ok(match p {
                Prop::Acc(g, s, _) => {
                    if setter {
                        s
                    } else {
                        g
                    }
                }
                Prop::Data(..) => V::Undef,
            });
        }
        at = o.proto();
    }
    Ok(V::Undef)
}

static OLD: List = methods! {
    "__defineGetter__" 2 |cx, this, args| define_old(cx, this, args, false);
    "__defineSetter__" 2 |cx, this, args| define_old(cx, this, args, true);
    "__lookupGetter__" 1 |cx, this, args| lookup(cx, this, args, false);
    "__lookupSetter__" 1 |cx, this, args| lookup(cx, this, args, true);
};

pub(crate) fn install<'g>(cx: Cx<'g>) {
    let proto = cx.proto(P::Object);
    cx.add_methods(proto, OLD);
    let (get, set) = (cx.func(&GET_PROTO, &[]), cx.func(&SET_PROTO, &[]));
    cx.define_acc(proto, cx.atom("__proto__"), Some(get), Some(set), C);
    for (p, name) in [
        (P::Map, "Map"),
        (P::Set, "Set"),
        (P::WeakMap, "WeakMap"),
        (P::WeakSet, "WeakSet"),
    ] {
        cx.define(cx.proto(p), cx.names.to_string_tag, cx.str(name), C);
    }
}
