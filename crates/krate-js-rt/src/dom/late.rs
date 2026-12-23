//! Parts of the platform that run when a script asks for the first of their
//! names: a page that never calls `fetch` does not pay for it at its start.

use super::*;
use crate::object::{ACC, DEFAULT, HIDDEN};

/// A module and the names it gives, each of the window or, as
/// `Document.createRange`, of the prototype of a class or of an object.
pub struct Late {
    pub module: &'static ModInfo,
    pub names: &'static [&'static str],
}

/// Until its part has run, a name is a property with these two.
static GET: FnInfo = FnInfo::new(
    "get",
    |cx, env, this, _| {
        let (on, a) = open(cx, env)?;
        cx.get_atom(if this.nullish() { on } else { this }, a)
    },
    0,
    FnKind::Arrow,
);
static SET: FnInfo = FnInfo::new(
    "set",
    |cx, env, this, args| {
        // What the script puts in its place stays there.
        let (on, a) = open(cx, env)?;
        cx.set_atom(if this.nullish() { on } else { this }, a, arg(args, 0))?;
        Ok(V::Undef)
    },
    1,
    FnKind::Arrow,
);

/// The object a name is on, and its name there.
fn place<'g>(cx: Cx<'g>, name: &str) -> Option<(&'g Obj<'g>, Atom)> {
    let Some((class, member)) = name.split_once('.') else {
        return Some((cx.global(), cx.atom(name)));
    };
    let class = cx.get_named(V::Obj(cx.global()), class).ok()?;
    let proto = cx.get_atom(class, cx.names.prototype).ok()?;
    // `navigator` is no class.
    Some((proto.obj().or(class.obj())?, cx.atom(member)))
}

/// What a property holds, as it is stored.
fn held<'g>(o: &'g Obj<'g>, a: Atom) -> Option<(V<'g>, u8)> {
    let (slot, flags) = o.shape().find(a)?;
    Some((o.slots.get(slot), flags))
}

fn waits(v: V<'_>) -> bool {
    let V::Obj(Obj {
        kind: Kind::Accessor(V::Obj(get), _),
        ..
    }) = v
    else {
        return false;
    };
    get.func().is_some_and(|f| std::ptr::eq(f.info, &GET))
}

/// Names the parts that wait.
pub(super) fn install<'g>(cx: Cx<'g>, parts: &'static [Late]) {
    for (i, part) in parts.iter().enumerate() {
        for (k, name) in part.names.iter().enumerate() {
            let Some((on, a)) = place(cx, name) else {
                continue;
            };
            let env = [V::Num(i as f64), V::Num(k as f64)];
            let (get, set) = (cx.func(&GET, &env), cx.func(&SET, &env));
            // Not what was there: the runtime's own `URL`.
            let _ = cx.delete(on, a);
            cx.define_acc(on, a, Some(get), Some(set), HIDDEN);
        }
    }
}

/// Runs the part of a name. What the scripts did to the names of the part in
/// the meantime stays as if the part had run before them.
fn open<'g>(cx: Cx<'g>, env: &[V<'g>]) -> R<'g, (V<'g>, Atom)> {
    let at = |i: usize| match env.get(i) {
        Some(V::Num(n)) => *n as usize,
        _ => usize::MAX,
    };
    let part = dom(cx).late.get().get(at(0));
    let Some((part, name)) = part.and_then(|p| Some((p, p.names.get(at(1))?))) else {
        return cx.type_error("a part of the platform is missing");
    };
    let places: Vec<_> = part.names.iter().filter_map(|n| place(cx, n)).collect();
    let mut changed = Vec::new();
    for (on, a) in places {
        match held(on, a) {
            // The part must not find itself.
            Some((v, _)) if waits(v) => {
                cx.delete(on, a)?;
            }
            found => changed.push((on, a, found)),
        }
    }
    let ran = cx.run_module(part.module);
    for (on, a, found) in changed {
        match found {
            Some((v, flags)) => {
                cx.delete(on, a)?;
                cx.define(on, a, v, flags & (DEFAULT | ACC));
            }
            None => {
                cx.delete(on, a)?;
            }
        }
    }
    ran?;
    let Some((on, a)) = place(cx, name) else {
        return cx.type_error("a part of the platform has no such name");
    };
    Ok((V::Obj(on), a))
}
