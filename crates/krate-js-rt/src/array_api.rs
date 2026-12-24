//! The parts of `Array` that make arrays of other classes, and `fromAsync`.

use crate::items::Items;
use crate::object::{C, DEFAULT, Kind, Obj, W};
use crate::rt::{Cx, FnInfo, FnKind, P, arg};
use crate::value::{R, V};

/// `IsArray`: a proxy of an array is one.
pub(crate) fn is_array<'g>(mut o: &'g Obj<'g>) -> bool {
    while let Some((target, _)) = o.proxied() {
        o = target;
    }
    o.array().is_some()
}

/// `ArraySpeciesCreate` with the elements already at hand. An array of the
/// plain class, which is nearly every one, costs two looks.
pub(crate) fn made<'g>(cx: Cx<'g>, from: V<'g>, items: Items<'g>) -> R<'g> {
    let V::Obj(mut o) = from else {
        return Ok(V::Obj(cx.items(items)));
    };
    while let Some((target, _)) = o.proxied() {
        o = target;
    }
    let plain = o.array().is_none()
        || matches!(&from, V::Obj(f) if f.proto().is_some_and(|p| std::ptr::eq(p, cx.proto(P::Array))))
            && o.shape.get().find(cx.names.constructor).is_none();
    if plain {
        return Ok(V::Obj(cx.items(items)));
    }
    let mut c = cx.get_atom(from, cx.names.constructor)?;
    if let V::Obj(_) = c {
        c = cx.get_atom(c, cx.names.species)?;
        if matches!(c, V::Null) {
            c = V::Undef;
        }
    }
    if matches!(c, V::Undef) || intrinsic(c) {
        return Ok(V::Obj(cx.items(items)));
    }
    filled(cx, c, &[V::Num(items.len() as f64)], items, false)
}

fn intrinsic(c: V<'_>) -> bool {
    c.obj()
        .and_then(Obj::func)
        .is_some_and(|f| f.name == "Array" && matches!(f.kind, FnKind::Ctor))
}

/// What `new c(...args)` makes, with `items` defined as its elements.
fn filled<'g>(cx: Cx<'g>, c: V<'g>, args: &[V<'g>], items: Items<'g>, set_length: bool) -> R<'g> {
    let out = cx.construct(c, args)?;
    let V::Obj(o) = out else {
        return cx.type_error("the constructor gave no object");
    };
    for (i, x) in items.list().iter().enumerate() {
        if matches!(x, V::Empty) {
            continue;
        }
        let d = cx.object();
        cx.define(d, cx.names.value, *x, DEFAULT);
        for name in ["writable", "enumerable", "configurable"] {
            cx.define(d, cx.atom(name), V::Bool(true), DEFAULT);
        }
        let a = cx.to_key(V::Num(i as f64))?;
        cx.define_from(o, a, V::Obj(d))?;
    }
    if set_length {
        cx.set_atom(out, cx.names.length, V::Num(items.len() as f64))?;
    }
    Ok(out)
}

/// `Array.of` and `Array.from` on `this`: an array of its class.
pub(crate) fn of_class<'g>(cx: Cx<'g>, this: V<'g>, items: Vec<V<'g>>) -> R<'g> {
    let other = this
        .obj()
        .and_then(Obj::func)
        .is_some_and(|f| !matches!(f.kind, FnKind::Arrow | FnKind::Async | FnKind::Generator | FnKind::AsyncGenerator))
        && !intrinsic(this);
    if !other {
        return Ok(cx.array(items));
    }
    filled(cx, this, &[V::Num(items.len() as f64)], items.into(), true)
}

/// Where `fromAsync` is. The values are kept in an array of this order.
const ITERATOR: usize = 0;
const NEXT: usize = 1;
const OUT: usize = 2;
const INDEX: usize = 3;
const MAP: usize = 4;
const THIS: usize = 5;
const RESOLVE: usize = 6;
const REJECT: usize = 7;
const CLASS: usize = 8;
/// Set for an array-like, which has no iterator: its length.
const LENGTH: usize = 9;
/// 0: async iterator, 1: sync iterator, 2: array-like.
const HOW: usize = 10;

fn at<'g>(cx: Cx<'g>, state: V<'g>, i: usize) -> R<'g> {
    cx.index(state, V::Num(i as f64))
}

/// What a step of the reactions does next. `env`: the state, the step.
fn react<'g>(cx: Cx<'g>, env: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let (state, step) = (env[0], env[1]);
    let v = arg(args, 0);
    let done = match step {
        V::Num(0.0) => got(cx, state, v),
        V::Num(1.0) => value(cx, state, v),
        V::Num(2.0) => keep(cx, state, v),
        // A rejection, which also ends the iterator when the value or the
        // function of the caller failed.
        V::Num(n) => {
            if n == 4.0 {
                close(cx, state);
            }
            cx.throw(v)
        }
        _ => Ok(()),
    };
    if done.is_err() {
        fail(cx, state)?;
    }
    Ok(V::Undef)
}
static REACT: FnInfo = FnInfo::new("", react, 1, FnKind::Arrow);

fn fail<'g>(cx: Cx<'g>, state: V<'g>) -> R<'g, ()> {
    let e = cx.caught();
    cx.call(at(cx, state, REJECT)?, V::Undef, &[e])?;
    Ok(())
}

fn close<'g>(cx: Cx<'g>, state: V<'g>) {
    let kept = cx.exc.get();
    if let Ok(it @ V::Obj(_)) = at(cx, state, ITERATOR)
        && let Ok(f) = cx.get_named(it, "return")
        && !f.nullish()
    {
        let _ = cx.call(f, it, &[]);
    }
    cx.exc.set(kept);
}

fn wait<'g>(cx: Cx<'g>, state: V<'g>, v: V<'g>, step: f64, failed: f64) -> R<'g, ()> {
    let p = cx.promise_of(v);
    let ok = cx.func(&REACT, &[state, V::Num(step)]);
    let no = cx.func(&REACT, &[state, V::Num(failed)]);
    cx.then(p, ok, no);
    Ok(())
}

fn finish<'g>(cx: Cx<'g>, state: V<'g>) -> R<'g, ()> {
    let out = at(cx, state, OUT)?;
    let items = cx.array_like(out)?;
    let whole = of_class(cx, at(cx, state, CLASS)?, items)?;
    cx.call(at(cx, state, RESOLVE)?, V::Undef, &[whole])?;
    Ok(())
}

/// Asks for the next value.
fn ask<'g>(cx: Cx<'g>, state: V<'g>) -> R<'g, ()> {
    let how = at(cx, state, HOW)?;
    if matches!(how, V::Num(2.0)) {
        let i = at(cx, state, INDEX)?;
        if i.strict_eq(at(cx, state, LENGTH)?) {
            return finish(cx, state);
        }
        let v = cx.index(at(cx, state, ITERATOR)?, i)?;
        return wait(cx, state, v, 1.0, 3.0);
    }
    let it = at(cx, state, ITERATOR)?;
    let r = cx.call(at(cx, state, NEXT)?, it, &[])?;
    if matches!(how, V::Num(0.0)) {
        return wait(cx, state, r, 0.0, 3.0);
    }
    if !matches!(r, V::Obj(_)) {
        return cx.type_error("iterator result is not an object");
    }
    if cx.get_atom(r, cx.names.done)?.truthy() {
        return finish(cx, state);
    }
    let v = cx.get_atom(r, cx.names.value)?;
    wait(cx, state, v, 1.0, 4.0)
}

/// The result of an async iterator.
fn got<'g>(cx: Cx<'g>, state: V<'g>, r: V<'g>) -> R<'g, ()> {
    if !matches!(r, V::Obj(_)) {
        return cx.type_error("iterator result is not an object");
    }
    if cx.get_atom(r, cx.names.done)?.truthy() {
        return finish(cx, state);
    }
    let v = cx.get_atom(r, cx.names.value)?;
    value(cx, state, v)
}

fn value<'g>(cx: Cx<'g>, state: V<'g>, v: V<'g>) -> R<'g, ()> {
    let map = at(cx, state, MAP)?;
    if matches!(map, V::Undef) {
        return keep(cx, state, v);
    }
    let index = at(cx, state, INDEX)?;
    match cx.call(map, at(cx, state, THIS)?, &[v, index]) {
        Ok(m) => wait(cx, state, m, 2.0, 4.0),
        Err(e) => {
            close(cx, state);
            Err(e)
        }
    }
}

fn keep<'g>(cx: Cx<'g>, state: V<'g>, v: V<'g>) -> R<'g, ()> {
    let index = at(cx, state, INDEX)?;
    cx.set_index(at(cx, state, OUT)?, index, v)?;
    let next = V::Num(cx.to_num(index)? + 1.0);
    cx.set_index(state, V::Num(INDEX as f64), next)?;
    ask(cx, state)
}

fn start<'g>(cx: Cx<'g>, state: V<'g>, items: V<'g>) -> R<'g, ()> {
    let set = |i: usize, v: V<'g>| cx.set_index(state, V::Num(i as f64), v);
    let map = at(cx, state, MAP)?;
    if !matches!(map, V::Undef) && map.obj().and_then(Obj::func).is_none() {
        return cx.type_error("the mapping of Array.fromAsync is not a function");
    }
    if items.nullish() {
        return cx.type_error("Array.fromAsync needs a value");
    }
    let mut how = 0.0;
    let mut f = cx.get_atom(items, cx.names.async_iterator)?;
    if f.nullish() {
        how = 1.0;
        f = cx.get_atom(items, cx.names.iterator)?;
    }
    if f.nullish() {
        set(HOW, V::Num(2.0))?;
        set(ITERATOR, items)?;
        let n = cx.get_atom(items, cx.names.length)?;
        let n = cx.to_num(n)?;
        let n = if n.is_nan() { 0.0 } else { n.max(0.0).trunc() };
        if n > 16_777_216.0 {
            return cx.range_error("Invalid array length");
        }
        set(LENGTH, V::Num(n))?;
    } else {
        let it = cx.call(f, items, &[])?;
        if !matches!(it, V::Obj(_)) {
            return cx.type_error("the iterator is not an object");
        }
        set(HOW, V::Num(how))?;
        set(ITERATOR, it)?;
        set(NEXT, cx.get_atom(it, cx.names.next)?)?;
    }
    ask(cx, state)
}

fn from_async<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, args: &[V<'g>]) -> R<'g> {
    let p = cx.promise();
    let (ok, no) = cx.resolvers(p);
    let state = cx.array(vec![V::Undef; HOW + 1]);
    for (i, v) in [
        (OUT, cx.array(Vec::new())),
        (INDEX, V::Num(0.0)),
        (MAP, arg(args, 1)),
        (THIS, arg(args, 2)),
        (RESOLVE, ok),
        (REJECT, no),
        (CLASS, this),
    ] {
        cx.set_index(state, V::Num(i as f64), v)?;
    }
    if start(cx, state, arg(args, 0)).is_err() {
        fail(cx, state)?;
    }
    Ok(V::Obj(p))
}
static FROM_ASYNC: FnInfo = FnInfo::new("fromAsync", from_async, 1, FnKind::Arrow);

fn species_itself<'g>(_: Cx<'g>, _: &[V<'g>], this: V<'g>, _: &[V<'g>]) -> R<'g> {
    Ok(this)
}
pub(crate) static SPECIES: FnInfo = FnInfo::new("get [Symbol.species]", species_itself, 0, FnKind::Arrow);

pub(crate) fn install<'g>(cx: Cx<'g>) {
    let proto = cx.proto(P::Array);
    if let Ok(V::Obj(array)) = cx.get_named(V::Obj(cx.global()), "Array") {
        cx.define(array, cx.atom("fromAsync"), cx.func(&FROM_ASYNC, &[]), W | C);
        let get = Some(cx.func(&SPECIES, &[]));
        cx.define_acc(array, cx.names.species, get, None, C);
    }
    // `values` is the iterator itself.
    if let Ok(values) = cx.get_named(V::Obj(proto), "values") {
        cx.define(proto, cx.names.iterator, values, W | C);
    }
    let unscopables = cx.alloc(None, Kind::Plain);
    for name in [
        "at",
        "copyWithin",
        "entries",
        "fill",
        "find",
        "findIndex",
        "findLast",
        "findLastIndex",
        "flat",
        "flatMap",
        "includes",
        "keys",
        "toReversed",
        "toSorted",
        "toSpliced",
        "values",
    ] {
        cx.define(unscopables, cx.atom(name), V::Bool(true), DEFAULT);
    }
    let a = cx.names.unscopables;
    cx.define(proto, a, V::Obj(unscopables), C);
}
