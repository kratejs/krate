//! Built-ins of the later editions, and older ones the sites did not use.

use crate::builtins::methods;
use crate::object::{C, DEFAULT, HIDDEN, IterState, Kind, Obj, Table, W};
use crate::rt::{Ctx, Cx, FnInfo, FnKind, P, arg};
use crate::value::{Builder, HashKey, R, Text, V};
use std::cell::RefCell;

type Entries<'g> = &'g RefCell<Table<'g>>;

fn set_of<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, Entries<'g>> {
    match v.obj().map(|o| &o.kind) {
        Some(Kind::Set(t)) => Ok(t),
        _ => cx.type_error("Method called on incompatible receiver"),
    }
}

/// What the set methods need of their argument.
struct SetLike<'g> {
    of: &'g Obj<'g>,
    size: f64,
    has: V<'g>,
    keys: V<'g>,
}

impl<'g> SetLike<'g> {
    fn new(cx: Cx<'g>, v: V<'g>) -> R<'g, Self> {
        let V::Obj(of) = v else {
            return cx.type_error("the argument is not an object");
        };
        let size = cx.to_num(cx.get_named(v, "size")?)?;
        if size.is_nan() {
            return cx.type_error("The 'size' property is NaN");
        }
        if size < 0.0 {
            return cx.range_error("'size' is negative");
        }
        let has = cx.get_named(v, "has")?;
        if cx.type_of(has) != "function" {
            return cx.type_error("The 'has' property is not a function");
        }
        let keys = cx.get_named(v, "keys")?;
        if cx.type_of(keys) != "function" {
            return cx.type_error("The 'keys' property is not a function");
        }
        Ok(SetLike {
            of,
            size: size.trunc(),
            has,
            keys,
        })
    }

    fn has(&self, cx: Cx<'g>, v: V<'g>) -> R<'g, bool> {
        Ok(cx.call(self.has, V::Obj(self.of), &[v])?.truthy())
    }

    fn keys(&self, cx: Cx<'g>) -> R<'g, IterState<'g>> {
        let it = cx.call(self.keys, V::Obj(self.of), &[])?;
        let V::Obj(o) = it else {
            return cx.type_error("'keys' did not give an object");
        };
        let next = cx.get_atom(it, cx.names.next)?;
        Ok(IterState::Js(o, next))
    }
}

/// A new set with the values of `from`.
fn copy<'g>(cx: Cx<'g>, from: Entries<'g>) -> (V<'g>, Entries<'g>) {
    let o = cx.alloc(P::Set, Kind::Set(RefCell::default()));
    let Kind::Set(t) = &o.kind else {
        unreachable!("just made as a set")
    };
    let values: Vec<_> = from.borrow().entries().collect();
    for (k, v) in values {
        t.borrow_mut().set(k, v);
    }
    (V::Obj(o), t)
}

/// The value after the one `pos` and `last` point to.
fn after<'g>(t: Entries<'g>, pos: &mut usize, last: &mut u64) -> Option<V<'g>> {
    t.borrow().after(pos, last).map(|e| e.0)
}

static SET: &[FnInfo] = methods! {
    "union" 1 |cx, this, args| {
        let mine = set_of(cx, this)?;
        let other = SetLike::new(cx, arg(args, 0))?;
        let mut keys = other.keys(cx)?;
        let (out, t) = copy(cx, mine);
        while let Some(x) = cx.step(&mut keys)? {
            t.borrow_mut().set(x, x);
        }
        Ok(out)
    };
    "intersection" 1 |cx, this, args| {
        let mine = set_of(cx, this)?;
        let other = SetLike::new(cx, arg(args, 0))?;
        let out = cx.alloc(P::Set, Kind::Set(RefCell::default()));
        let Kind::Set(t) = &out.kind else { return Ok(V::Undef) };
        if mine.borrow().len() as f64 <= other.size {
            let (mut pos, mut last) = (0, 0);
            while let Some(x) = after(mine, &mut pos, &mut last) {
                if other.has(cx, x)? {
                    t.borrow_mut().set(x, x);
                }
            }
        } else {
            let mut keys = other.keys(cx)?;
            while let Some(x) = cx.step(&mut keys)? {
                if mine.borrow().has(x) {
                    t.borrow_mut().set(x, x);
                }
            }
        }
        Ok(V::Obj(out))
    };
    "difference" 1 |cx, this, args| {
        let mine = set_of(cx, this)?;
        let other = SetLike::new(cx, arg(args, 0))?;
        let (out, t) = copy(cx, mine);
        if mine.borrow().len() as f64 <= other.size {
            let (mut pos, mut last) = (0, 0);
            while let Some(x) = after(mine, &mut pos, &mut last) {
                if other.has(cx, x)? {
                    t.borrow_mut().delete(x);
                }
            }
        } else {
            let mut keys = other.keys(cx)?;
            while let Some(x) = cx.step(&mut keys)? {
                t.borrow_mut().delete(x);
            }
        }
        Ok(out)
    };
    "symmetricDifference" 1 |cx, this, args| {
        let mine = set_of(cx, this)?;
        let other = SetLike::new(cx, arg(args, 0))?;
        let mut keys = other.keys(cx)?;
        let (out, t) = copy(cx, mine);
        while let Some(x) = cx.step(&mut keys)? {
            if mine.borrow().has(x) {
                t.borrow_mut().delete(x);
            } else {
                t.borrow_mut().set(x, x);
            }
        }
        Ok(out)
    };
    "isSubsetOf" 1 |cx, this, args| {
        let mine = set_of(cx, this)?;
        let other = SetLike::new(cx, arg(args, 0))?;
        if mine.borrow().len() as f64 > other.size {
            return Ok(V::Bool(false));
        }
        let (mut pos, mut last) = (0, 0);
        while let Some(x) = after(mine, &mut pos, &mut last) {
            if !other.has(cx, x)? {
                return Ok(V::Bool(false));
            }
        }
        Ok(V::Bool(true))
    };
    "isSupersetOf" 1 |cx, this, args| {
        let mine = set_of(cx, this)?;
        let other = SetLike::new(cx, arg(args, 0))?;
        if (mine.borrow().len() as f64) < other.size {
            return Ok(V::Bool(false));
        }
        let mut keys = other.keys(cx)?;
        while let Some(x) = cx.step(&mut keys)? {
            if !mine.borrow().has(x) {
                cx.close(&keys)?;
                return Ok(V::Bool(false));
            }
        }
        Ok(V::Bool(true))
    };
    "isDisjointFrom" 1 |cx, this, args| {
        let mine = set_of(cx, this)?;
        let other = SetLike::new(cx, arg(args, 0))?;
        if mine.borrow().len() as f64 <= other.size {
            let (mut pos, mut last) = (0, 0);
            while let Some(x) = after(mine, &mut pos, &mut last) {
                if other.has(cx, x)? {
                    return Ok(V::Bool(false));
                }
            }
        } else {
            let mut keys = other.keys(cx)?;
            while let Some(x) = cx.step(&mut keys)? {
                if mine.borrow().has(x) {
                    cx.close(&keys)?;
                    return Ok(V::Bool(false));
                }
            }
        }
        Ok(V::Bool(true))
    };
};

/// `Object.groupBy` and `Map.groupBy`: the values under each key, in order.
fn groups<'g>(cx: Cx<'g>, args: &[V<'g>], of_object: bool) -> R<'g, Vec<(V<'g>, Vec<V<'g>>)>> {
    let f = arg(args, 1);
    if arg(args, 0).nullish() {
        return cx.type_error("groupBy needs something to iterate");
    }
    if cx.type_of(f) != "function" {
        return cx.type_error("groupBy needs a function");
    }
    let mut from = cx.iter(arg(args, 0))?;
    let mut out: Vec<(V<'g>, Vec<V<'g>>)> = Vec::new();
    // Keys hash by value, or by address for objects: neither changes.
    #[allow(clippy::mutable_key_type)]
    let mut at = crate::value::FastMap::<HashKey<'g>, usize>::default();
    let mut i = 0.0;
    while let Some(x) = cx.step(&mut from)? {
        let key = cx.call(f, V::Undef, &[x, V::Num(i)]).and_then(|k| {
            if of_object {
                let a = cx.to_key(k)?;
                Ok(cx.atom_value(a))
            } else {
                Ok(if matches!(k, V::Num(n) if n == 0.0) {
                    V::Num(0.0)
                } else {
                    k
                })
            }
        });
        let key = match key {
            Ok(k) => k,
            Err(e) => {
                cx.close_thrown(&from);
                return Err(e);
            }
        };
        let n = *at.entry(HashKey(key)).or_insert(out.len());
        if n == out.len() {
            out.push((key, Vec::new()));
        }
        out[n].1.push(x);
        i += 1.0;
    }
    Ok(out)
}

static OBJECT_STATIC: &[FnInfo] = methods! {
    "isSealed" 1 |cx, _, args| {
        let V::Obj(o) = arg(args, 0) else { return Ok(V::Bool(true)) };
        if !o.fixed.get() {
            return Ok(V::Bool(false));
        }
        for a in cx.own_keys(o)? {
            let is_index = o.array().is_some() && a != cx.names.length;
            if !is_index && cx.own(o, a)?.is_some_and(|p| p.flags() & C != 0) {
                return Ok(V::Bool(false));
            }
        }
        Ok(V::Bool(true))
    };
    "groupBy" 2 |cx, _, args| {
        let out = cx.alloc(None, Kind::Plain);
        for (key, values) in groups(cx, args, true)? {
            let a = cx.to_key(key)?;
            cx.define(out, a, cx.array(values), DEFAULT);
        }
        Ok(V::Obj(out))
    };
};

static MAP_STATIC: &[FnInfo] = methods! {
    "groupBy" 2 |cx, _, args| {
        let out = cx.alloc(P::Map, Kind::Map(RefCell::default()));
        let groups = groups(cx, args, false)?;
        if let Kind::Map(t) = &out.kind {
            for (key, values) in groups {
                t.borrow_mut().set(key, cx.array(values));
            }
        }
        Ok(V::Obj(out))
    };
};

static SYMBOL_STATIC: &[FnInfo] = methods! {
    "keyFor" 1 |cx, _, args| {
        let V::Sym(a) = arg(args, 0) else {
            return cx.type_error("Symbol.keyFor needs a symbol");
        };
        Ok(cx.key_for(a).map_or(V::Undef, |s| cx.str(&s)))
    };
};

static MATH: &[FnInfo] = methods! {
    "fround" 1 |cx, _, args| Ok(V::Num(f64::from(cx.to_num(arg(args, 0))? as f32)));
    "clz32" 1 |cx, _, args| {
        let n = crate::ops::to_u32(cx.to_num(arg(args, 0))?);
        Ok(V::Num(f64::from(n.leading_zeros())))
    };
    "sinh" 1 |cx, _, args| Ok(V::Num(cx.to_num(arg(args, 0))?.sinh()));
    "cosh" 1 |cx, _, args| Ok(V::Num(cx.to_num(arg(args, 0))?.cosh()));
    "tanh" 1 |cx, _, args| Ok(V::Num(cx.to_num(arg(args, 0))?.tanh()));
    "asinh" 1 |cx, _, args| {
        let n = cx.to_num(arg(args, 0))?;
        Ok(V::Num(if n == 0.0 || !n.is_finite() { n } else { n.asinh() }))
    };
    "acosh" 1 |cx, _, args| Ok(V::Num(cx.to_num(arg(args, 0))?.acosh()));
    "atanh" 1 |cx, _, args| {
        let n = cx.to_num(arg(args, 0))?;
        Ok(V::Num(if n == 0.0 { n } else { n.atanh() }))
    };
    "expm1" 1 |cx, _, args| Ok(V::Num(cx.to_num(arg(args, 0))?.exp_m1()));
    "log1p" 1 |cx, _, args| Ok(V::Num(cx.to_num(arg(args, 0))?.ln_1p()));
};

fn number<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g, f64> {
    match this {
        V::Num(n) => Ok(n),
        V::Obj(Obj {
            kind: Kind::Boxed(V::Num(n)),
            ..
        }) => Ok(*n),
        _ => cx.type_error("this is not a Number"),
    }
}

/// `d.ddde+x` as the language writes it.
fn exponential(s: &str) -> String {
    match s.split_once('e') {
        Some((m, e)) if !e.starts_with('-') => format!("{m}e+{e}"),
        _ => s.to_string(),
    }
}

static NUMBER: &[FnInfo] = methods! {
    "toExponential" 1 |cx, this, args| {
        let n = number(cx, this)?;
        let digits = match arg(args, 0) {
            V::Undef => None,
            d => Some(cx.to_num(d)?),
        };
        if !n.is_finite() {
            return Ok(cx.str(&crate::text::number(n)));
        }
        let digits = match digits {
            None => None,
            Some(d) if d.is_nan() => Some(0),
            Some(d) if (0.0..=100.0).contains(&d.trunc()) => Some(d as usize),
            _ => return cx.range_error("toExponential() argument must be between 0 and 100"),
        };
        let n = n + 0.0;
        let s = match digits {
            Some(d) => format!("{n:.d$e}"),
            None => format!("{n:e}"),
        };
        Ok(cx.str(&exponential(&s)))
    };
    "toPrecision" 1 |cx, this, args| {
        let n = number(cx, this)?;
        if matches!(arg(args, 0), V::Undef) {
            return Ok(cx.str(&crate::text::number(n)));
        }
        let p = cx.to_num(arg(args, 0))?.trunc();
        if !n.is_finite() {
            return Ok(cx.str(&crate::text::number(n)));
        }
        if !(1.0..=100.0).contains(&p) {
            return cx.range_error("toPrecision() argument must be between 1 and 100");
        }
        let (p, n) = (p as usize, n + 0.0);
        let s = format!("{n:.*e}", p - 1);
        let e: i32 = s.split_once('e').and_then(|s| s.1.parse().ok()).unwrap_or(0);
        Ok(cx.str(&if e < -6 || e >= p as i32 {
            exponential(&s)
        } else {
            format!("{n:.*}", (p as i32 - 1 - e).max(0) as usize)
        }))
    };
};

static STRING: &[FnInfo] = methods! {
    "substr" 2 |cx, this, args| {
        if this.nullish() {
            return cx.type_error("String method called on null or undefined");
        }
        let s = cx.to_js(this)?;
        let n = s.len();
        let from = cx.relative(arg(args, 0), n, 0)?;
        let count = match arg(args, 1) {
            V::Undef => n as f64,
            c => cx.to_num(c)?,
        };
        let to = from + (count.max(0.0) as usize).min(n - from);
        let mut out = Builder::default();
        out.units(&s.units()[from..to]);
        Ok(cx.text(out.finish()))
    };
    "isWellFormed" 0 |cx, this, _| {
        if this.nullish() {
            return cx.type_error("String method called on null or undefined");
        }
        let s = cx.to_js(this)?;
        Ok(V::Bool(match &s.text {
            Text::Ascii(_) => true,
            Text::Wide(u) => char::decode_utf16(u.iter().copied()).all(|c| c.is_ok()),
        }))
    };
    "toWellFormed" 0 |cx, this, _| {
        if this.nullish() {
            return cx.type_error("String method called on null or undefined");
        }
        let s = cx.to_js(this)?;
        Ok(match &s.text {
            Text::Ascii(_) => V::Str(s),
            Text::Wide(u) => {
                let out: String = char::decode_utf16(u.iter().copied())
                    .map(|c| c.unwrap_or('\u{fffd}'))
                    .collect();
                cx.str(&out)
            }
        })
    };
};

static ERROR_STATIC: &[FnInfo] = methods! {
    "isError" 1 |_cx, _, args| Ok(V::Bool(matches!(
        arg(args, 0).obj().map(|o| &o.kind),
        Some(Kind::Error)
    )));
};

static AGGREGATE: FnInfo = FnInfo::new(
    "AggregateError",
    |cx, _, _, args| {
        let o = cx.alloc_new(P::AggregateError, Kind::Error)?;
        if !matches!(arg(args, 1), V::Undef) {
            let m = V::Str(cx.to_js(arg(args, 1))?);
            cx.define(o, cx.names.message, m, HIDDEN);
        }
        if let V::Obj(options) = arg(args, 2) {
            let cause = cx.atom("cause");
            if cx.has(options, cause)? {
                cx.define(o, cause, cx.get_atom(V::Obj(options), cause)?, HIDDEN);
            }
        }
        let errors = cx.list(arg(args, 0))?;
        cx.define(o, cx.atom("errors"), cx.array(errors), W | C);
        Ok(V::Obj(o))
    },
    2,
    FnKind::Ctor,
);

/// `env`: the errors, the index, how many are left, the promise.
fn rejected<'g>(cx: Cx<'g>, env: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    cx.set_index(env[0], env[1], arg(args, 0))?;
    if let (V::Cell(left), V::Obj(p)) = (env[2], env[3]) {
        let n = cx.to_num(left.v.get())? - 1.0;
        left.v.set(V::Num(n));
        if n == 0.0 {
            let e = aggregate(cx, env[0]);
            cx.settle(p, crate::promise::State::Failed(e));
        }
    }
    Ok(V::Undef)
}
static REJECTED: FnInfo = FnInfo::new("", rejected, 1, FnKind::Arrow);

fn aggregate<'g>(cx: Cx<'g>, errors: V<'g>) -> V<'g> {
    let o = cx.alloc(P::AggregateError, Kind::Error);
    cx.define(o, cx.names.message, cx.str("All promises were rejected"), HIDDEN);
    cx.define(o, cx.atom("errors"), errors, W | C);
    V::Obj(o)
}

static PROMISE_STATIC: &[FnInfo] = methods! {
    "any" 1 |cx, _, args| {
        let list = cx.list(arg(args, 0))?;
        let p = cx.promise();
        let errors = cx.array(vec![V::Undef; list.len()]);
        if list.is_empty() {
            let e = aggregate(cx, errors);
            cx.settle(p, crate::promise::State::Failed(e));
        }
        let left = cx.var(V::Num(list.len() as f64));
        let (yes, _) = cx.resolvers(p);
        for (i, v) in list.into_iter().enumerate() {
            let env = [errors, V::Num(i as f64), left, V::Obj(p)];
            cx.then(cx.promise_of(v), yes, cx.func(&REJECTED, &env));
        }
        Ok(V::Obj(p))
    };
    "try" 1 |cx, _, args| {
        let p = cx.promise();
        match cx.call(arg(args, 0), V::Undef, args.get(1..).unwrap_or(&[])) {
            Ok(v) => cx.resolve(p, v),
            Err(_) => {
                let e = cx.caught();
                cx.settle(p, crate::promise::State::Failed(e));
            }
        }
        Ok(V::Obj(p))
    };
};

/// `source`, `flags` and a getter for each flag.
fn regex_part<'g>(cx: Cx<'g>, env: &[V<'g>], this: V<'g>, _: &[V<'g>]) -> R<'g> {
    let what = cx.show(env[0]);
    let Some(Kind::Regex(r)) = this.obj().map(|o| &o.kind) else {
        // The prototype itself answers without complaint.
        return match this {
            V::Obj(o) if std::ptr::eq(o, cx.proto(P::RegExp)) => Ok(match what.as_str() {
                "source" => cx.str("(?:)"),
                "flags" => cx.str(""),
                _ => V::Undef,
            }),
            _ => cx.type_error("this is not a RegExp"),
        };
    };
    Ok(match what.as_str() {
        "source" if r.source.is_empty() => cx.str("(?:)"),
        "source" => cx.str(&r.source),
        "flags" => {
            let flags: String = "dgimsuvy".chars().filter(|f| r.flags.contains(*f)).collect();
            cx.str(&flags)
        }
        flag => V::Bool(r.flags.contains(flag.chars().next().unwrap_or(' '))),
    })
}
static REGEX_PART: FnInfo = FnInfo::new("", regex_part, 0, FnKind::Arrow);

fn description<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, _: &[V<'g>]) -> R<'g> {
    let a = match this {
        V::Sym(a) => a,
        V::Obj(Obj {
            kind: Kind::Boxed(V::Sym(a)),
            ..
        }) => *a,
        _ => return cx.type_error("this is not a Symbol"),
    };
    // The name as `Symbol(name)` shows it.
    let shown = cx.atom_name(a);
    let name = shown.strip_prefix("Symbol(").and_then(|s| s.strip_suffix(')'));
    Ok(cx.str(name.unwrap_or_default()))
}
static DESCRIPTION: FnInfo = FnInfo::new("description", description, 0, FnKind::Arrow);

impl<'g> Ctx<'g> {
    /// Adds `list` to the global constructor `name`.
    fn add_statics(&'g self, name: &str, list: &'static [FnInfo]) {
        if let Ok(V::Obj(o)) = self.get_named(V::Obj(self.global()), name) {
            self.add_methods(o, list);
        }
    }

    pub(crate) fn install_newer(&'g self) {
        self.add_methods(self.proto(P::Set), SET);
        self.add_methods(self.proto(P::Number), NUMBER);
        self.add_methods(self.proto(P::String), STRING);
        let f = self.func(&DESCRIPTION, &[]);
        self.define_acc(self.proto(P::Symbol), self.atom("description"), Some(f), None, C);
        let regex = self.proto(P::RegExp);
        for (name, what) in [
            ("source", "source"),
            ("flags", "flags"),
            ("hasIndices", "d"),
            ("global", "g"),
            ("ignoreCase", "i"),
            ("multiline", "m"),
            ("dotAll", "s"),
            ("unicode", "u"),
            ("unicodeSets", "v"),
            ("sticky", "y"),
        ] {
            let f = self.func(&REGEX_PART, &[self.str(what)]);
            self.define_acc(regex, self.atom(name), Some(f), None, C);
        }
        self.add_statics("Object", OBJECT_STATIC);
        self.add_statics("Map", MAP_STATIC);
        self.add_statics("Symbol", SYMBOL_STATIC);
        self.add_statics("Math", MATH);
        self.add_statics("Error", ERROR_STATIC);
        self.add_statics("Promise", PROMISE_STATIC);
        let proto = self.proto(P::AggregateError);
        self.set_proto(proto, Some(self.proto(P::Error)));
        self.define(proto, self.names.name, self.str("AggregateError"), HIDDEN);
        self.define(proto, self.names.message, self.str(""), HIDDEN);
        self.add_class(&AGGREGATE, P::AggregateError, &[]);
    }
}
