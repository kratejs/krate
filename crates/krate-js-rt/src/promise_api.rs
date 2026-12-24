//! `Promise` as a program sees it: the constructor, its statics and the
//! methods of its prototype, which work for classes that extend it too. What
//! `await` and jobs do is in `promise`.

use crate::builtins::{List, methods};
use crate::object::{C, DEFAULT, HIDDEN, Kind, Obj, W};
use crate::promise::{Promise, Waiter};
use crate::rt::{Cx, FnInfo, FnKind, P, arg};
use crate::value::{R, V};

/// `Promise` and its statics.
pub(crate) fn install<'g>(cx: Cx<'g>) {
    let f = cx.add_class(&CONSTRUCTOR, P::Promise, STATICS);
    let get = Some(cx.func(&SPECIES, &[]));
    cx.define_acc(f, cx.names.species, get, None, C);
}

pub(crate) fn install_prototype<'g>(cx: Cx<'g>) {
    let proto = cx.proto(P::Promise);
    cx.add_methods(proto, METHODS);
    cx.define(proto, cx.names.to_string_tag, cx.str("Promise"), C);
}

fn species_itself<'g>(_: Cx<'g>, _: &[V<'g>], this: V<'g>, _: &[V<'g>]) -> R<'g> {
    Ok(this)
}
static SPECIES: FnInfo = FnInfo::new("get [Symbol.species]", species_itself, 0, FnKind::Arrow);

fn constructor<'g>(cx: Cx<'g>, _: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if matches!(cx.new_target.get(), V::Undef) {
        return cx.type_error("Promise constructor cannot be invoked without 'new'");
    }
    if !callable(arg(args, 0)) {
        cx.new_target.set(V::Undef);
        return cx.type_error("Promise resolver is not a function");
    }
    let p = cx.alloc_new(P::Promise, Kind::Promise(Box::new(Promise::new())))?;
    let (ok, no) = cx.resolvers(p);
    if cx.call(arg(args, 0), V::Undef, &[ok, no]).is_err() {
        let e = cx.caught();
        cx.call(no, V::Undef, &[e])?;
    }
    Ok(V::Obj(p))
}
static CONSTRUCTOR: FnInfo = FnInfo::new("Promise", constructor, 1, FnKind::Ctor);

fn callable(v: V<'_>) -> bool {
    v.obj()
        .is_some_and(|o| o.func().is_some() || matches!(o.kind, Kind::Proxy))
}

pub(crate) fn intrinsic(c: V<'_>) -> bool {
    c.obj()
        .and_then(Obj::func)
        .is_some_and(|f| std::ptr::eq(f, &CONSTRUCTOR))
}

/// A promise of a constructor and what settles it.
#[derive(Clone, Copy)]
struct Capability<'g> {
    promise: V<'g>,
    resolve: V<'g>,
    reject: V<'g>,
}

/// `env` is where `resolve` and `reject` go.
fn executor<'g>(cx: Cx<'g>, env: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let (V::Cell(ok), V::Cell(no)) = (env[0], env[1]) else {
        return Ok(V::Undef);
    };
    if !matches!(ok.v.get(), V::Undef) || !matches!(no.v.get(), V::Undef) {
        return cx.type_error("Promise executor was already called");
    }
    ok.v.set(arg(args, 0));
    no.v.set(arg(args, 1));
    Ok(V::Undef)
}
static EXECUTOR: FnInfo = FnInfo::new("", executor, 2, FnKind::Arrow);

fn capability<'g>(cx: Cx<'g>, c: V<'g>) -> R<'g, Capability<'g>> {
    if intrinsic(c) {
        let p = cx.promise();
        let (resolve, reject) = cx.resolvers(p);
        return Ok(Capability {
            promise: V::Obj(p),
            resolve,
            reject,
        });
    }
    let (ok, no) = (cx.var(V::Undef), cx.var(V::Undef));
    let promise = cx.construct(c, &[cx.func(&EXECUTOR, &[ok, no])])?;
    let (V::Cell(ok), V::Cell(no)) = (ok, no) else {
        return cx.type_error("Promise capability");
    };
    let (resolve, reject) = (ok.v.get(), no.v.get());
    if !callable(resolve) || !callable(reject) {
        return cx.type_error("Promise resolve or reject function is not callable");
    }
    Ok(Capability {
        promise,
        resolve,
        reject,
    })
}

fn object<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, V<'g>> {
    match v {
        V::Obj(_) => Ok(v),
        _ => cx.type_error("Promise method called on a value that is not an object"),
    }
}

fn a_promise<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, &'g Obj<'g>> {
    match v {
        V::Obj(o) if matches!(o.kind, Kind::Promise(_)) => Ok(o),
        _ => cx.type_error("not a promise"),
    }
}

/// `SpeciesConstructor`, or `None` for `Promise` itself.
fn species<'g>(cx: Cx<'g>, o: V<'g>) -> R<'g, Option<V<'g>>> {
    let c = cx.get_atom(o, cx.names.constructor)?;
    if matches!(c, V::Undef) || intrinsic(c) {
        return Ok(None);
    }
    if !matches!(c, V::Obj(_)) {
        return cx.type_error("constructor is not an object");
    }
    let s = cx.get_atom(c, cx.names.species)?;
    Ok((!s.nullish() && !intrinsic(s)).then_some(s))
}

fn invoke<'g>(cx: Cx<'g>, v: V<'g>, name: &str, args: &[V<'g>]) -> R<'g> {
    let f = cx.get_named(v, name)?;
    cx.call(f, v, args)
}

fn invoke_then<'g>(cx: Cx<'g>, v: V<'g>, ok: V<'g>, no: V<'g>) -> R<'g> {
    let f = cx.get_atom(v, cx.names.then)?;
    cx.call(f, v, &[ok, no])
}

/// A reaction of a `then` that makes a promise of another class.
/// `env`: the handler, `resolve`, `reject`, whether this is for a rejection.
fn react<'g>(cx: Cx<'g>, env: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let v = arg(args, 0);
    let r = if callable(env[0]) {
        cx.call(env[0], V::Undef, &[v]).map_err(|_| cx.caught())
    } else if env[3].truthy() {
        Err(v)
    } else {
        Ok(v)
    };
    match r {
        Ok(v) => cx.call(env[1], V::Undef, &[v]),
        Err(e) => cx.call(env[2], V::Undef, &[e]),
    }
}
static REACT: FnInfo = FnInfo::new("", react, 1, FnKind::Arrow);

fn then<'g>(cx: Cx<'g>, this: V<'g>, ok: V<'g>, no: V<'g>) -> R<'g> {
    let p = a_promise(cx, this)?;
    let Some(c) = species(cx, this)? else {
        return Ok(cx.then(p, ok, no));
    };
    let to = capability(cx, c)?;
    let wrap = |handler, failed| {
        cx.func(&REACT, &[handler, to.resolve, to.reject, V::Bool(failed)])
    };
    cx.wait_for(p, Waiter::Then(wrap(ok, false), wrap(no, true), None));
    Ok(to.promise)
}

/// `PromiseResolve(c, v)`.
fn resolved<'g>(cx: Cx<'g>, c: V<'g>, v: V<'g>) -> R<'g> {
    if let V::Obj(o) = v
        && matches!(o.kind, Kind::Promise(_))
        && cx.get_atom(v, cx.names.constructor)?.strict_eq(c)
    {
        return Ok(v);
    }
    if intrinsic(c) {
        let p = cx.promise();
        cx.resolve(p, v);
        return Ok(V::Obj(p));
    }
    let to = capability(cx, c)?;
    cx.call(to.resolve, V::Undef, &[v])?;
    Ok(to.promise)
}

/// The function that gives back the value, or throws the reason, after the
/// function of a `finally` is done. `env`: what, whether to throw.
fn pass<'g>(cx: Cx<'g>, env: &[V<'g>], _: V<'g>, _: &[V<'g>]) -> R<'g> {
    if env[1].truthy() {
        cx.throw(env[0])
    } else {
        Ok(env[0])
    }
}
static PASS: FnInfo = FnInfo::new("", pass, 0, FnKind::Arrow);

/// `env`: the function, the constructor, whether this is for a rejection.
fn settled_finally<'g>(cx: Cx<'g>, env: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let r = cx.call(env[0], V::Undef, &[])?;
    let p = resolved(cx, env[1], r)?;
    let last = cx.func(&PASS, &[arg(args, 0), env[2]]);
    invoke(cx, p, "then", &[last])
}
static FINALLY: FnInfo = FnInfo::new("", settled_finally, 1, FnKind::Arrow);

static METHODS: List = methods! {
    "then" 2 |cx, this, args| then(cx, this, arg(args, 0), arg(args, 1));
    "catch" 1 |cx, this, args| invoke_then(cx, this, V::Undef, arg(args, 0));
    "finally" 1 |cx, this, args| {
        object(cx, this)?;
        let c = match species(cx, this)? {
            Some(c) => c,
            None => cx.get_atom(V::Obj(cx.proto(P::Promise)), cx.names.constructor)?,
        };
        let f = arg(args, 0);
        if !callable(f) {
            return invoke_then(cx, this, f, f);
        }
        let wrap = |failed| cx.func(&FINALLY, &[f, c, V::Bool(failed)]);
        invoke_then(cx, this, wrap(false), wrap(true))
    };
};

fn outcome<'g>(cx: Cx<'g>, status: &str, name: &str, v: V<'g>) -> V<'g> {
    let o = cx.object();
    cx.define(o, cx.atom("status"), cx.str(status), DEFAULT);
    cx.define(o, cx.atom(name), v, DEFAULT);
    V::Obj(o)
}

fn aggregate<'g>(cx: Cx<'g>, errors: V<'g>) -> V<'g> {
    let o = cx.alloc(P::AggregateError, Kind::Error);
    cx.define(o, cx.names.message, cx.str("All promises were rejected"), HIDDEN);
    cx.define(o, cx.atom("errors"), errors, W | C);
    V::Obj(o)
}

#[derive(Clone, Copy, PartialEq)]
enum Combine {
    All,
    Settled,
    Any,
    Race,
}

/// What one of the promises gives. `env`: the results, the index, how many are
/// left, what settles the whole, what to record, whether this one was heard.
fn element<'g>(cx: Cx<'g>, env: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let V::Cell(heard) = env[5] else {
        return Ok(V::Undef);
    };
    if heard.v.replace(V::Bool(true)).truthy() {
        return Ok(V::Undef);
    }
    let v = match env[4] {
        V::Num(1.0) => outcome(cx, "fulfilled", "value", arg(args, 0)),
        V::Num(2.0) => outcome(cx, "rejected", "reason", arg(args, 0)),
        _ => arg(args, 0),
    };
    cx.set_index(env[0], env[1], v)?;
    counted(cx, env[0], env[2], env[3], matches!(env[4], V::Num(3.0)))
}
static ELEMENT: FnInfo = FnInfo::new("", element, 1, FnKind::Arrow);

/// One result less to wait for.
fn counted<'g>(cx: Cx<'g>, results: V<'g>, left: V<'g>, settle: V<'g>, errors: bool) -> R<'g> {
    if let V::Cell(left) = left {
        let n = cx.to_num(left.v.get())? - 1.0;
        left.v.set(V::Num(n));
        if n == 0.0 {
            let whole = if errors {
                aggregate(cx, results)
            } else {
                results
            };
            cx.call(settle, V::Undef, &[whole])?;
        }
    }
    Ok(V::Undef)
}

/// `all`, `allSettled`, `any` and `race` on `c`.
fn combine<'g>(cx: Cx<'g>, c: V<'g>, iterable: V<'g>, how: Combine) -> R<'g> {
    let to = capability(cx, c)?;
    if drain(cx, c, iterable, how, to).is_err() {
        let e = cx.caught();
        cx.call(to.reject, V::Undef, &[e])?;
    }
    Ok(to.promise)
}

fn drain<'g>(
    cx: Cx<'g>,
    c: V<'g>,
    iterable: V<'g>,
    how: Combine,
    to: Capability<'g>,
) -> R<'g, ()> {
    let resolve = cx.get_named(c, "resolve")?;
    if !callable(resolve) {
        return cx.type_error("Promise resolve is not a function");
    }
    let results = cx.array(Vec::new());
    let left = cx.var(V::Num(1.0));
    let mut it = cx.iter(iterable)?;
    let mut i = 0.0;
    while let Some(v) = cx.step(&mut it)? {
        let index = V::Num(i);
        let r = (|| {
            let next = cx.call(resolve, c, &[v])?;
            let env = |settle: V<'g>, what: f64, heard: V<'g>| {
                cx.func(&ELEMENT, &[results, index, left, settle, V::Num(what), heard])
            };
            let (ok, no) = match how {
                Combine::Race => (to.resolve, to.reject),
                _ => {
                    cx.set_index(results, index, V::Undef)?;
                    if let V::Cell(n) = left {
                        n.v.set(V::Num(cx.to_num(n.v.get())? + 1.0));
                    }
                    let heard = cx.var(V::Bool(false));
                    match how {
                        Combine::All => (env(to.resolve, 0.0, heard), to.reject),
                        Combine::Settled => {
                            (env(to.resolve, 1.0, heard), env(to.resolve, 2.0, heard))
                        }
                        _ => (to.resolve, env(to.reject, 3.0, heard)),
                    }
                }
            };
            invoke_then(cx, next, ok, no)
        })();
        if let Err(thrown) = r {
            // What closing throws does not replace the reason.
            let e = cx.caught();
            let _ = cx.close(&it);
            cx.exc.set(e);
            return Err(thrown);
        }
        i += 1.0;
    }
    match how {
        Combine::Race => {}
        Combine::Any => {
            counted(cx, results, left, to.reject, true)?;
        }
        _ => {
            counted(cx, results, left, to.resolve, false)?;
        }
    }
    Ok(())
}

/// Preserve own-key order even when a custom thenable settles synchronously.
fn keyed<'g>(cx: Cx<'g>, c: V<'g>, input: V<'g>, settled: bool) -> R<'g> {
    let to = capability(cx, c)?;
    let setup = (|| -> R<'g, ()> {
        let resolve = cx.get_named(c, "resolve")?;
        if !callable(resolve) {
            return cx.type_error("Promise resolve is not a function");
        }
        let V::Obj(o) = input else {
            return cx.type_error("Expected promise dictionary");
        };
        let results = cx.alloc(None, Kind::Plain);
        let left = cx.var(V::Num(1.0));
        for key in cx.own_keys(o)? {
            if !cx.own(o, key)?.is_some_and(|p| p.flags() & crate::object::E != 0) {
                continue;
            }
            let value = cx.get_atom(input, key)?;
            let next = cx.call(resolve, c, &[value])?;
            cx.define(results, key, V::Undef, DEFAULT);
            if let V::Cell(n) = left {
                n.v.set(V::Num(cx.to_num(n.v.get())? + 1.0));
            }
            let heard = cx.var(V::Bool(false));
            let element = |what| cx.func(&ELEMENT, &[
                V::Obj(results), cx.atom_value(key), left, to.resolve, V::Num(what), heard,
            ]);
            if settled {
                invoke_then(cx, next, element(1.0), element(2.0))?;
            } else {
                invoke_then(cx, next, element(0.0), to.reject)?;
            }
        }
        counted(cx, V::Obj(results), left, to.resolve, false)?;
        Ok(())
    })();
    if setup.is_err() {
        let e = cx.caught();
        cx.call(to.reject, V::Undef, &[e])?;
    }
    Ok(to.promise)
}

static STATICS: List = methods! {
    "allKeyed" 1 |cx, this, args| keyed(cx, this, arg(args, 0), false);
    "allSettledKeyed" 1 |cx, this, args| keyed(cx, this, arg(args, 0), true);
    "resolve" 1 |cx, this, args| {
        object(cx, this)?;
        resolved(cx, this, arg(args, 0))
    };
    "reject" 1 |cx, this, args| {
        let to = capability(cx, this)?;
        cx.call(to.reject, V::Undef, &[arg(args, 0)])?;
        Ok(to.promise)
    };
    "all" 1 |cx, this, args| combine(cx, this, arg(args, 0), Combine::All);
    "allSettled" 1 |cx, this, args| combine(cx, this, arg(args, 0), Combine::Settled);
    "any" 1 |cx, this, args| combine(cx, this, arg(args, 0), Combine::Any);
    "race" 1 |cx, this, args| combine(cx, this, arg(args, 0), Combine::Race);
    "try" 1 |cx, this, args| {
        object(cx, this)?;
        let to = capability(cx, this)?;
        match cx.call(arg(args, 0), V::Undef, args.get(1..).unwrap_or(&[])) {
            Ok(v) if intrinsic(this) => return resolved(cx, this, v),
            Ok(v) => cx.call(to.resolve, V::Undef, &[v])?,
            Err(_) => {
                let e = cx.caught();
                cx.call(to.reject, V::Undef, &[e])?
            }
        };
        Ok(to.promise)
    };
    "withResolvers" 0 |cx, this, _| {
        let to = capability(cx, this)?;
        let o = cx.object();
        for (n, v) in [("promise", to.promise), ("resolve", to.resolve), ("reject", to.reject)] {
            cx.define(o, cx.atom(n), v, DEFAULT);
        }
        Ok(V::Obj(o))
    };
};

