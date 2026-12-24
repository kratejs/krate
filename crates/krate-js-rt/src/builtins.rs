//! The built-ins of the language that the scripts of Krate sites use.

use crate::items::Items;
use crate::slot::Slot;
use crate::co::In;
use crate::object_api::{self, to_object};
use crate::regexp_api;
use crate::replace::What;
use crate::array_api;
use crate::object::{
    ACC, C, DEFAULT, E, HIDDEN, IterState, Kind, Obj, Prop, Regex, Table, W,
};
use crate::rt::{Ctx, Cx, FnInfo, FnKind, Job, P, arg};
use crate::text;
use crate::value::*;
use std::rc::Rc;
use std::cell::{Cell, RefCell};

pub(crate) type List = &'static [FnInfo];

macro_rules! methods {
    ($($name:literal $len:literal |$cx:ident, $this:tt, $args:tt| $body:expr;)*) => {
        &[$(FnInfo::fast($name, |$cx, _me, this, $args| {
            let $this = this.v();
            crate::regs::out(|| $body)
        }, $len, FnKind::Arrow)),*]
    };
}
pub(crate) use methods;

/// The same inside a function.
macro_rules! statics {
    ($($t:tt)*) => {{
        static L: List = methods! { $($t)* };
        L
    }};
}

macro_rules! ctor {
    ($name:literal $len:literal |$cx:ident, $args:tt| $body:expr) => {{
        static F: FnInfo = FnInfo::new($name, |$cx, _env, _this, $args| $body, $len, FnKind::Ctor);
        &F
    }};
}

fn num<'g>(n: f64) -> R<'g> {
    Ok(V::Num(n))
}
fn boolean<'g>(b: bool) -> R<'g> {
    Ok(V::Bool(b))
}

impl<'g> Ctx<'g> {
    pub fn add_methods(&'g self, o: &'g Obj<'g>, list: List) {
        for f in list {
            let a = match f.name.strip_prefix("@@") {
                Some("iterator") => self.names.iterator,
                Some("asyncIterator") => self.names.async_iterator,
                _ => self.atom(f.name),
            };
            self.define(o, a, self.func(f, &[]), HIDDEN);
        }
    }

    pub fn set_global(&'g self, name: &str, v: V<'g>) {
        self.define(self.global(), self.atom(name), v, HIDDEN);
    }

    /// A global constructor whose instances have the prototype `p`.
    pub fn add_class(&'g self, info: &'static FnInfo, p: P, statics: List) -> &'g Obj<'g> {
        let f = self.func(info, &[]);
        let proto = self.proto(p);
        if let V::Obj(o) = f {
            self.add(o, self.names.prototype, V::Obj(proto), 0);
            self.define(proto, self.names.constructor, f, HIDDEN);
            self.add_methods(o, statics);
            self.set_global(info.name, f);
            return o;
        }
        proto
    }

    fn elements(&'g self, v: V<'g>) -> R<'g, &'g Items<'g>> {
        match v {
            V::Obj(o) => match &o.kind {
                Kind::Array(a) => Ok(a),
                _ => {
                    // A method borrowed for something like an array.
                    let list = self.array_like(v)?;
                    self.elements(self.array(list))
                }
            },
            V::Str(_) => {
                let list = self.list(v)?;
                self.elements(self.array(list))
            }
            _ => self.type_error("Array method called on null or undefined"),
        }
    }

    /// Runs a method that changes its array. For something that is only like
    /// one, on a copy whose elements and length are then written back.
    fn writing(
        &'g self,
        this: V<'g>,
        f: impl FnOnce(&'g Items<'g>) -> R<'g>,
    ) -> R<'g> {
        let V::Obj(o) = this else {
            return f(self.elements(this)?);
        };
        if let Kind::Array(a) = &o.kind {
            if o.fixed() {
                return self.type_error("Cannot change a frozen array");
            }
            return f(a);
        }
        let list = self.array_like(this)?;
        let before = list.len();
        let V::Obj(copy) = self.array(list) else {
            return Ok(V::Undef);
        };
        let Some(items) = copy.array() else {
            return Ok(V::Undef);
        };
        let out = f(items)?;
        let after = items.list();
        for i in 0..after.len().max(before) {
            match after.get(i) {
                Some(x) if !matches!(x, V::Empty) => {
                    self.set_index(this, V::Num(i as f64), *x)?;
                }
                _ => {
                    self.delete_key(this, V::Num(i as f64))?;
                }
            }
        }
        self.set_atom(this, self.names.length, V::Num(after.len() as f64))?;
        Ok(out)
    }

    /// Calls `f` for each item, reading the array anew each time.
    fn each(
        &'g self,
        this: V<'g>,
        args: &[V<'g>],
        mut done: impl FnMut(usize, V<'g>, V<'g>) -> bool,
    ) -> R<'g, ()> {
        let a = self.elements(this)?;
        let f = arg(args, 0);
        if self.type_of(f) != "function" {
            let what = self.show(f);
            return self.type_error(&format!("{what} is not a function"));
        }
        let n = a.len();
        for i in 0..n {
            let Some(x) = a.get(i) else {
                break;
            };
            if matches!(x, V::Empty) {
                continue;
            }
            let r = self.call(f, arg(args, 1), &[x, V::Num(i as f64), this])?;
            if done(i, x, r) {
                break;
            }
        }
        Ok(())
    }

    /// An index argument that may count from the end.
    pub(crate) fn relative(&'g self, v: V<'g>, len: usize, default: usize) -> R<'g, usize> {
        if matches!(v, V::Undef) {
            return Ok(default);
        }
        let n = self.to_num(v)?;
        let n = if n.is_nan() { 0.0 } else { n.trunc() };
        Ok(if n < 0.0 {
            (len as f64 + n).max(0.0)
        } else {
            n.min(len as f64)
        } as usize)
    }

    fn descriptor(&'g self, p: Prop<'g>) -> V<'g> {
        let o = self.object();
        let set = |n: &str, v| self.define(o, self.atom(n), v, DEFAULT);
        let f = p.flags();
        match p {
            Prop::Data(v, _) => {
                set("value", v);
                set("writable", V::Bool(f & W != 0));
            }
            Prop::Acc(g, s, _) => {
                set("get", g);
                set("set", s);
            }
        }
        set("enumerable", V::Bool(f & E != 0));
        set("configurable", V::Bool(f & C != 0));
        V::Obj(o)
    }

    pub(crate) fn define_from(&'g self, o: &'g Obj<'g>, a: Atom, d: V<'g>) -> R<'g, ()> {
        let V::Obj(d) = d else {
            return self.type_error("Property description must be an object");
        };
        if let Some((target, trap)) = self.trap(o, "defineProperty")? {
            let Some((handler, trap)) = trap else {
                return self.define_from(target, a, V::Obj(d));
            };
            let key = self.atom_value(a);
            let ok = self.call(trap, handler, &[V::Obj(target), key, V::Obj(d)])?;
            if !ok.truthy() {
                return self.type_error("'defineProperty' on proxy: trap returned falsish");
            }
            // The trap may not claim what the target cannot have.
            let lasting = self.has(d, self.atom("configurable"))?
                && !self.get_named(V::Obj(d), "configurable")?.truthy();
            let allowed = match self.own(target, a)? {
                None => !lasting && self.extensible(target)?,
                Some(old) if old.flags() & C == 0 => {
                    !self.has(d, self.atom("configurable"))? || lasting
                }
                Some(_) => !lasting,
            };
            if !allowed {
                return self.type_error("'defineProperty' on proxy: the target does not allow it");
            }
            return Ok(());
        }
        let old = self.own(o, a)?;
        let new = self.read_descriptor(d)?;
        if old.is_none() && o.fixed() {
            return self.type_error(&format!(
                "Cannot define property {}, object is not extensible",
                self.atom_name(a)
            ));
        }
        if let Some(old) = &old
            && old.flags() & C == 0
            && old.flags() & (W | ACC) != W
        {
            return self.type_error(&format!("Cannot redefine property: {}", self.atom_name(a)));
        }
        // What the description does not say stays as it was.
        let mut flags = new.flags();
        for (name, bit) in [("enumerable", E), ("configurable", C), ("writable", W)] {
            if !self.has(d, self.atom(name))? {
                flags = flags & !bit | old.as_ref().map_or(0, |o| o.flags() & bit);
            }
        }
        match new {
            Prop::Acc(g, s, _) => {
                // The half it does not name stays.
                let get = self.has(d, self.atom("get"))?.then_some(g);
                let set = self.has(d, self.atom("set"))?.then_some(s);
                self.define_acc(o, a, get, set, flags);
            }
            Prop::Data(v, _) => {
                let v = match old {
                    Some(Prop::Data(old, _)) if !self.has(d, self.atom("value"))? => old,
                    _ => v,
                };
                self.define(o, a, v, flags & !ACC);
            }
        }
        Ok(())
    }
}

fn arg_obj<'g>(cx: Cx<'g>, args: &[V<'g>], i: usize) -> R<'g, &'g Obj<'g>> {
    match arg(args, i) {
        V::Obj(o) => Ok(o),
        v => cx.type_error(&format!("{} is not an object", cx.show(v))),
    }
}

static ARRAY: List = methods! {
    "push" 1 |cx, this, args| cx.writing(this, |a| {
        match args {
            [one] => a.push(*one),
            all => a.extend(all),
        }
        num(a.len() as f64)
    });
    "pop" 0 |cx, this, _| cx.writing(this, |a| Ok(a.pop().unwrap_or_default().solid()));
    "shift" 0 |cx, this, _| cx.writing(this, |a| {
        let first = a.get(0);
        if first.is_some() {
            a.splice(0..1, &[]);
        }
        Ok(first.unwrap_or_default().solid())
    });
    "unshift" 1 |cx, this, args| cx.writing(this, |a| {
        a.splice(0..0, args);
        num(a.len() as f64)
    });
    "slice" 2 |cx, this, args| {
        let a = cx.elements(this)?;
        let n = a.len();
        let (from, to) = (cx.relative(arg(args, 0), n, 0)?, cx.relative(arg(args, 1), n, n)?);
        let list = a.borrow().get(from..to.max(from)).unwrap_or(&[]).iter().map(Slot::get).collect();
        array_api::made(cx, this, list)
    };
    "splice" 2 |cx, this, args| cx.writing(this, |a| {
        let n = a.len();
        let from = cx.relative(arg(args, 0), n, 0)?;
        let count = match args.len() {
            0 => 0,
            1 => n - from,
            _ => (cx.to_num(args[1])?.max(0.0) as usize).min(n - from),
        };
        let gone = a.borrow()[from..from + count].iter().map(Slot::get).collect();
        a.splice(from..from + count, args.get(2..).unwrap_or(&[]));
        array_api::made(cx, this, gone)
    });
    "concat" 1 |cx, this, args| {
        // Holes stay holes.
        let mine = cx.elements(this)?;
        let more = |v: &V<'_>| v.obj().and_then(|o| o.array()).map_or(1, Items::len);
        let out = Items::with_room(mine.len() + args.iter().map(more).sum::<usize>());
        out.extend_from(mine);
        for v in args {
            match v {
                V::Obj(o) if let Some(a) = o.array() => out.extend_from(a),
                v => out.push(*v),
            }
        }
        array_api::made(cx, this, out)
    };
    "map" 1 |cx, this, args| {
        let out = Items::with_room(cx.elements(this)?.len());
        cx.each(this, args, |i, _, r| { out.resize(i, V::Empty); out.push(r); false })?;
        let n = cx.elements(this)?.len();
        if out.len() < n {
            out.resize(n, V::Empty);
        }
        array_api::made(cx, this, out)
    };
    "filter" 1 |cx, this, args| {
        let out = Items::default();
        cx.each(this, args, |_, x, r| { if r.truthy() { out.push(x) } false })?;
        array_api::made(cx, this, out)
    };
    "forEach" 1 |cx, this, args| cx.each(this, args, |_, _, _| false).map(|_| V::Undef);
    "some" 1 |cx, this, args| {
        let mut any = false;
        cx.each(this, args, |_, _, r| { any = r.truthy(); any })?;
        boolean(any)
    };
    "every" 1 |cx, this, args| {
        let mut all = true;
        cx.each(this, args, |_, _, r| { all = r.truthy(); !all })?;
        boolean(all)
    };
    "find" 1 |cx, this, args| find_first(cx, this, args).map(|r| r.1);
    "findIndex" 1 |cx, this, args| find_first(cx, this, args).map(|r| V::Num(r.0));
    "findLastIndex" 1 |cx, this, args| find_last(cx, this, args).map(|r| V::Num(r.0));
    "findLast" 1 |cx, this, args| find_last(cx, this, args).map(|r| r.1);
    "indexOf" 1 |cx, this, args| {
        let a = cx.elements(this)?.borrow();
        let from = cx.relative(arg(args, 1), a.len(), 0)?;
        let x = arg(args, 0);
        num(place_of(&a[from..], x).map_or(-1.0, |i| (i + from) as f64))
    };
    "lastIndexOf" 1 |cx, this, args| {
        let a = cx.elements(this)?.borrow();
        let x = arg(args, 0);
        num(a.iter().rposition(|v| v.get().strict_eq(x)).map_or(-1.0, |i| i as f64))
    };
    "includes" 1 |cx, this, args| {
        let a = cx.elements(this)?.borrow();
        boolean(match arg(args, 0) {
            x @ (V::Undef | V::Num(_)) => a.iter().any(|v| v.get().solid().same_value_zero(x)),
            x => place_of(&a, x).is_some(),
        })
    };
    "join" 1 |cx, this, args| {
        let list = cx.array_like(this)?;
        let sep = match arg(args, 0) {
            V::Undef => cx.str(","),
            s => V::Str(cx.to_js(s)?),
        };
        let Some(o) = this.obj() else { return join(cx, list, sep) };
        // An array inside itself is empty.
        if cx.joining.borrow().iter().any(|x| std::ptr::eq(*x, o)) {
            return Ok(cx.str(""));
        }
        cx.joining.borrow_mut().push(o);
        let out = join(cx, list, sep);
        cx.joining.borrow_mut().pop();
        out
    };
    "toString" 0 |cx, this, _| {
        let join = cx.get_named(this, "join")?;
        if join.obj().is_some_and(|f| f.func().is_some()) {
            cx.call(join, this, &[])
        } else {
            object_api::tag(cx, this)
        }
    };
    "reverse" 0 |cx, this, _| cx.writing(this, |a| {
        let mut list = a.list();
        list.reverse();
        list.iter().enumerate().for_each(|(i, v)| _ = a.set(i, *v));
        Ok(this)
    });
    "sort" 1 |cx, this, args| cx.writing(this, |a| {
        let sorted = sort(cx, a.list(), arg(args, 0))?;
        a.take_from(sorted.into());
        Ok(this)
    });
    "toSorted" 1 |cx, this, args| {
        let sorted = sort(cx, cx.array_like(this)?, arg(args, 0))?;
        Ok(cx.array(sorted))
    };
    "reduce" 1 |cx, this, args| reduce(cx, this, args, false);
    "reduceRight" 1 |cx, this, args| reduce(cx, this, args, true);
    "toReversed" 0 |cx, this, _| {
        let mut list = cx.array_like(this)?;
        list.reverse();
        Ok(cx.array(list))
    };
    "toSpliced" 2 |cx, this, args| {
        let mut list = cx.array_like(this)?;
        let n = list.len();
        let from = cx.relative(arg(args, 0), n, 0)?;
        let count = match args.len() {
            0 => 0,
            1 => n - from,
            _ => (cx.to_num(args[1])?.max(0.0) as usize).min(n - from),
        };
        list.splice(from..from + count, args.get(2..).unwrap_or(&[]).iter().copied());
        Ok(cx.array(list))
    };
    "with" 2 |cx, this, args| {
        let mut list = cx.array_like(this)?;
        let n = cx.to_num(arg(args, 0))?.trunc();
        let i = if n < 0.0 { list.len() as f64 + n } else if n.is_nan() { 0.0 } else { n };
        if !(0.0..list.len() as f64).contains(&i) {
            return cx.range_error("Invalid array index");
        }
        list[i as usize] = arg(args, 1);
        Ok(cx.array(list))
    };
    "copyWithin" 2 |cx, this, args| cx.writing(this, |a| {
        let n = a.len();
        let to = cx.relative(arg(args, 0), n, 0)?;
        let from = cx.relative(arg(args, 1), n, 0)?;
        let end = cx.relative(arg(args, 2), n, n)?;
        let count = end.saturating_sub(from).min(n - to);
        // The length is that of now: what converts the numbers may change it.
        if from + count <= a.len() && to + count <= a.len() {
            let part: Vec<_> = a.borrow()[from..from + count].iter().map(Slot::get).collect();
            part.iter().enumerate().for_each(|(i, v)| _ = a.set(to + i, *v));
        }
        Ok(this)
    });
    "toLocaleString" 0 |cx, this, _| {
        let mut out = Builder::default();
        for (i, v) in cx.array_like(this)?.into_iter().enumerate() {
            if i > 0 {
                out.str(",");
            }
            if !v.nullish() {
                let s = cx.call_named(v, "toLocaleString", &[])?;
                out.js(cx.to_js(s)?);
            }
        }
        Ok(cx.text(out.finish()))
    };
    "fill" 1 |cx, this, args| cx.writing(this, |a| {
        let n = a.len();
        let (from, to) = (cx.relative(arg(args, 1), n, 0)?, cx.relative(arg(args, 2), n, n)?);
        // The length is that of now.
        (from..to).for_each(|i| _ = a.set(i, arg(args, 0)));
        Ok(this)
    });
    "at" 1 |cx, this, args| {
        let a = cx.elements(this)?;
        let len = a.len() as f64;
        let n = cx.to_num(arg(args, 0))?.trunc();
        let i = if n < 0.0 { len + n } else { n };
        Ok(if i < 0.0 { V::Undef } else { a.get(i as usize).unwrap_or_default().solid() })
    };
    "flat" 0 |cx, this, args| {
        let depth = if args.is_empty() { 1.0 } else { cx.to_num(args[0])? };
        let mut out = Vec::new();
        flatten(cx, this, depth, &mut out)?;
        array_api::made(cx, this, out.into())
    };
    "flatMap" 1 |cx, this, args| {
        let mut list = Vec::new();
        cx.each(this, args, |_, _, r| { list.push(r); false })?;
        let mut out = Vec::new();
        flatten(cx, cx.array(list), 1.0, &mut out)?;
        array_api::made(cx, this, out.into())
    };
    "keys" 0 |cx, this, _| iterate(cx, this, 0);
    "values" 0 |cx, this, _| iterate(cx, this, 1);
    "entries" 0 |cx, this, _| iterate(cx, this, 2);
    "@@iterator" 0 |cx, this, _| iterate(cx, this, 1);
};

/// Where the first element is that is `===` to `x`.
fn place_of<'g>(list: &[Slot<'g>], x: V<'g>) -> Option<usize> {
    match x {
        V::Num(_) | V::Str(_) | V::Big(_) => list.iter().position(|v| v.get().strict_eq(x)),
        // Equal to nothing but itself.
        _ => {
            let x = Slot::of(x);
            list.iter().position(|v| v.same(&x))
        }
    }
}

fn join<'g>(cx: Cx<'g>, list: Vec<V<'g>>, sep: V<'g>) -> R<'g> {
    let mut out = Builder::default();
    for (i, v) in list.into_iter().enumerate() {
        if i > 0 {
            out.js(cx.to_js(sep)?);
        }
        if !v.nullish() {
            out.js(cx.to_js(v)?);
        }
    }
    Ok(cx.text(out.finish()))
}

fn iterate<'g>(cx: Cx<'g>, this: V<'g>, what: u8) -> R<'g> {
    match this {
        V::Obj(o) => match &o.kind {
            Kind::Map(_) | Kind::Set(_) => Ok(cx.iter_object(IterState::Table(o, 0, 0, what))),
            _ => Ok(cx.iter_object(IterState::Array(o, 0, what))),
        },
        _ => cx.type_error("not iterable"),
    }
}

fn find_last<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>]) -> R<'g, (f64, V<'g>)> {
    let a = cx.elements(this)?;
    let n = a.len();
    for i in (0..n).rev() {
        let x = a.get(i).unwrap_or_default().solid();
        if cx
            .call(arg(args, 0), arg(args, 1), &[x, V::Num(i as f64), this])?
            .truthy()
        {
            return Ok((i as f64, x));
        }
    }
    Ok((-1.0, V::Undef))
}

fn find_first<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>]) -> R<'g, (f64, V<'g>)> {
    let a = cx.elements(this)?;
    let n = a.len();
    for i in 0..n {
        let x = a.get(i).unwrap_or_default().solid();
        if cx
            .call(arg(args, 0), arg(args, 1), &[x, V::Num(i as f64), this])?
            .truthy()
        {
            return Ok((i as f64, x));
        }
    }
    if cx.type_of(arg(args, 0)) != "function" {
        return cx.type_error("predicate is not a function");
    }
    Ok((-1.0, V::Undef))
}

fn reduce<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], right: bool) -> R<'g> {
    let a = cx.elements(this)?;
    let f = arg(args, 0);
    if cx.type_of(f) != "function" {
        let what = cx.show(f);
        return cx.type_error(&format!("{what} is not a function"));
    }
    let n = a.len();
    let mut places = (0..n).map(|i| if right { n - 1 - i } else { i });
    // Holes are skipped, and the array may shrink while it is read.
    let next = |places: &mut dyn Iterator<Item = usize>| {
        for i in places {
            match a.get(i) {
                None | Some(V::Empty) => {}
                Some(x) => return Some((i, x)),
            }
        }
        None
    };
    let mut acc = match args.get(1) {
        Some(v) => *v,
        None => match next(&mut places) {
            Some((_, x)) => x,
            None => return cx.type_error("Reduce of empty array with no initial value"),
        },
    };
    while let Some((i, x)) = next(&mut places) {
        acc = cx.call(f, V::Undef, &[acc, x, V::Num(i as f64), this])?;
    }
    Ok(acc)
}

fn flatten<'g>(cx: Cx<'g>, v: V<'g>, depth: f64, out: &mut Vec<V<'g>>) -> R<'g, ()> {
    cx.check_stack()?;
    let items = cx.elements(v)?.list();
    for x in items {
        match x {
            V::Empty => {}
            V::Obj(o) if o.array().is_some() && depth >= 1.0 => flatten(cx, x, depth - 1.0, out)?,
            x => out.push(x),
        }
    }
    Ok(())
}

/// A stable merge sort: the order function may throw or be inconsistent.
fn sort<'g>(cx: Cx<'g>, mut a: Vec<V<'g>>, f: V<'g>) -> R<'g, Vec<V<'g>>> {
    // `undefined` goes behind all values, and holes behind that; nobody is
    // asked about them.
    let n = a.len();
    let holes = a.iter().filter(|x| matches!(x, V::Empty)).count();
    a.retain(|x| !matches!(x, V::Undef | V::Empty));
    if f.nullish() {
        let mut keyed = Vec::with_capacity(a.len());
        for x in a {
            keyed.push((cx.to_js(x)?, x));
        }
        keyed.sort_by(|x, y| x.0.order(y.0));
        a = keyed.into_iter().map(|x| x.1).collect();
    } else {
        a = merge_sort(a, |x, y| {
            // The later one first, as V8 asks: it shows when the answers do
            // not fit together, as those of `(a, b) => a > b`.
            let n = cx.call(f, V::Undef, &[y, x])?;
            Ok(cx.to_num(n)? < 0.0)
        })?;
    }
    a.resize(n - holes, V::Undef);
    a.resize(n, V::Empty);
    Ok(a)
}

/// Sorts with an order that may throw, and may contradict itself. Those of
/// the standard library take no such order.
fn merge_sort<'g>(
    mut a: Vec<V<'g>>,
    after: impl Fn(V<'g>, V<'g>) -> R<'g, bool>,
) -> R<'g, Vec<V<'g>>> {
    const RUN: usize = 6;
    for run in a.chunks_mut(RUN) {
        for i in 1..run.len() {
            let x = run[i];
            let mut at = i;
            while at > 0 && after(run[at - 1], x)? {
                run[at] = run[at - 1];
                at -= 1;
            }
            run[at] = x;
        }
    }
    let mut to = Vec::with_capacity(a.len());
    let mut size = RUN;
    while size < a.len() {
        to.clear();
        for pair in a.chunks(size * 2) {
            let (l, r) = pair.split_at(size.min(pair.len()));
            let (Some(last), Some(first)) = (l.last(), r.first()) else {
                to.extend_from_slice(l);
                continue;
            };
            if !after(*last, *first)? {
                to.extend_from_slice(pair);
                continue;
            }
            let (mut i, mut j) = (0, 0);
            while let (Some(x), Some(y)) = (l.get(i), r.get(j)) {
                if after(*x, *y)? {
                    to.push(*y);
                    j += 1;
                } else {
                    to.push(*x);
                    i += 1;
                }
            }
            to.extend_from_slice(&l[i..]);
            to.extend_from_slice(&r[j..]);
        }
        std::mem::swap(&mut a, &mut to);
        size *= 2;
    }
    Ok(a)
}

fn units<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, &'g JsStr> {
    if v.nullish() {
        return cx.type_error("String method called on null or undefined");
    }
    cx.to_js(v)
}

pub(crate) fn sub<'g>(cx: Cx<'g>, s: &'g JsStr, from: usize, to: usize) -> V<'g> {
    let to = to.min(s.len());
    if from >= to {
        return cx.str("");
    }
    if from == 0 && to == s.len() {
        return V::Str(s);
    }
    match s.view() {
        View::Ascii(t) => cx.ascii(&t[from..to]),
        View::Wide(t) => {
            let mut b = Builder::default();
            b.units(&t[from..to]);
            cx.text(b.finish())
        }
    }
}

/// Whether `x` stands in `s` at `from`.
fn stands_at(s: &JsStr, x: &JsStr, from: usize) -> bool {
    match (s.view(), x.view()) {
        (View::Ascii(s), View::Ascii(x)) => {
            s.as_bytes().get(from..).is_some_and(|s| s.starts_with(x.as_bytes()))
        }
        (View::Wide(s), View::Wide(x)) => s.get(from..).is_some_and(|s| s.starts_with(x)),
        _ => (0..x.len()).all(|i| s.unit(from + i).is_some_and(|u| x.unit(i) == Some(u))),
    }
}

fn search(s: &JsStr, x: &JsStr, from: usize) -> Option<usize> {
    if let (Some(s), Some(x)) = (s.ascii(), x.ascii()) {
        return s.get(from..)?.find(x).map(|i| i + from);
    }
    let (s, x) = (s.units(), x.units());
    if x.is_empty() {
        return (from <= s.len()).then_some(from);
    }
    s.get(from..)?
        .windows(x.len())
        .position(|w| *w == *x)
        .map(|i| i + from)
}

/// The index `v` names, or `None` for one before the start.
fn position<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, Option<usize>> {
    let n = cx.to_num(v)?.trunc();
    Ok(if n.is_nan() {
        Some(0)
    } else {
        (n >= 0.0).then_some(n as usize)
    })
}

/// The argument of `includes` and the like, which is no regular expression.
fn needle<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, &'g JsStr> {
    if regexp_api::is_regexp(cx, v)? {
        return cx.type_error("the argument must not be a regular expression");
    }
    cx.to_js(v)
}

fn is_regex<'g>(v: V<'g>) -> Option<&'g Obj<'g>> {
    v.obj().filter(|o| matches!(o.kind, Kind::Regex(_)))
}

fn regex_flag(o: &Obj<'_>, f: char) -> bool {
    matches!(&o.kind, Kind::Regex(r) if r.flags.contains(f))
}

fn replace<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], all: bool) -> R<'g> {
    if this.nullish() {
        return cx.type_error("replace called on null or undefined");
    }
    if all {
        regexp_api::needs_global(cx, arg(args, 0))?;
    }
    let (from, to) = (arg(args, 0), Some(arg(args, 1)));
    if let Some(r) = regexp_api::delegate(cx, this, from, cx.names.replace, to)? {
        return Ok(r);
    }
    let s = units(cx, this)?;
    let mut by = arg(args, 1);
    let call = cx.type_of(by) == "function";
    let regex = is_regex(from).map(|o| (o, regex_flag(o, 'g')));
    let sticky = regex.is_some_and(|r| regex_flag(r.0, 'y'));
    if !sticky {
        let what = match from {
            V::Obj(Obj {
                kind: Kind::Regex(r),
                ..
            }) => What::Regex(r),
            x => What::Text(cx.to_js(x)?),
        };
        if !call {
            by = V::Str(cx.to_js(by)?);
        }
        if let Some((re, true)) = regex {
            cx.set_atom(V::Obj(re), cx.names.last_index, V::Num(0.0))?;
        }
        let all = regex.map_or(all, |r| r.1);
        if let Some(r) = crate::replace::replace(cx, s, what, by, all) {
            return r;
        }
    }
    let by_text = if call {
        None
    } else {
        Some(cx.to_js(by)?.units().into_owned())
    };
    let su = s.units();
    let mut out = Builder::default();
    let mut done = 0;
    let mut one = |at: usize, groups: Vec<V<'g>>, named: V<'g>| -> R<'g, ()> {
        let len = match groups[0] {
            V::Str(m) => m.len(),
            _ => 0,
        };
        out.units(&su[done..at]);
        done = at + len;
        if call {
            let mut a = groups;
            a.push(V::Num(at as f64));
            a.push(V::Str(s));
            let r = cx.call(by, V::Undef, &a)?;
            out.js(cx.to_js(r)?);
        } else if let Some(by) = &by_text {
            if by.contains(&u16::from(b'$')) {
                let matched = match groups[0] {
                    V::Str(m) => m.units(),
                    _ => Default::default(),
                };
                let captures = &groups[1..];
                regexp_api::substitute(cx, &mut out, by, &su, at, &matched, captures, named)?;
            } else {
                out.units(by);
            }
        }
        Ok(())
    };
    if let Some((re, global)) = regex {
        if global {
            cx.set_atom(V::Obj(re), cx.names.last_index, V::Num(0.0))?;
        }
        while let V::Obj(m) = regex_exec(cx, re, s)? {
            let groups = cx.list(V::Obj(m))?;
            let at = cx.get_named(V::Obj(m), "index")?;
            let empty = matches!(groups[0], V::Str(g) if g.is_empty());
            let named = cx.get_named(V::Obj(m), "groups")?;
            one(cx.to_num(at)? as usize, groups, named)?;
            if !global {
                break;
            }
            if empty {
                let whole = regex_flag(re, 'u') || regex_flag(re, 'v');
                regexp_api::advance_empty(cx, V::Obj(re), V::Obj(m), s, whole)?;
            }
        }
    } else {
        let x = cx.to_js(arg(args, 0))?;
        let mut from = 0;
        while let Some(i) = search(s, x, from) {
            one(i, vec![V::Str(x)], V::Undef)?;
            if !all {
                break;
            }
            from = i + x.len().max(1);
        }
    }
    out.units(&su[done..]);
    Ok(cx.text(out.finish()))
}

pub fn regex_exec<'g>(cx: Cx<'g>, re: &'g Obj<'g>, s: &'g JsStr) -> R<'g> {
    let Kind::Regex(r) = &re.kind else {
        return cx.type_error("not a regular expression");
    };
    let sticky = r.flags.contains('y');
    let keeps = r.flags.contains('g') || sticky;
    let from = if keeps {
        let v = cx.get_atom(V::Obj(re), cx.names.last_index)?;
        cx.to_num(v)? as usize
    } else {
        0
    };
    let mut st = cx.matching.take();
    if from > s.len() || !r.find(s.view(), from, sticky, &mut st) {
        cx.matching.replace(st);
        if keeps {
            cx.set_atom(V::Obj(re), cx.names.last_index, V::Num(0.0))?;
        }
        return Ok(V::Null);
    }
    let whole = st.group(0).unwrap_or_default();
    if keeps {
        cx.set_atom(V::Obj(re), cx.names.last_index, V::Num(whole.end as f64))?;
    }
    let part = |i: usize| st.group(i).map_or(V::Undef, |g| sub(cx, s, g.start, g.end));
    let list = (0..st.groups()).map(part).collect();
    let mut groups = V::Undef;
    for (name, i) in &r.names {
        if groups.nullish() {
            groups = V::Obj(cx.alloc(None, Kind::Plain));
        }
        named(cx, groups, name, part(*i))?;
    }
    let shape = cx.matched.get_or_init(|| {
        let names = [cx.names.index, cx.names.input, cx.names.groups];
        let bare = cx.items(Items::default()).shape();
        names.iter().fold(bare, |s, n| cx.next_shape(s, *n, DEFAULT))
    });
    let values = [V::Num(whole.start as f64), V::Str(s), groups];
    let kind = Kind::Array(list);
    let out = V::Obj(cx.pools.objs.make(shape, kind, &[], &values, 0));
    if r.flags.contains('d') {
        let pair = |g: Option<std::ops::Range<usize>>| {
            g.map_or(V::Undef, |g| {
                cx.array(vec![V::Num(g.start as f64), V::Num(g.end as f64)])
            })
        };
        let indices = cx.array((0..st.groups()).map(|i| pair(st.group(i))).collect());
        let mut names = V::Undef;
        for (name, i) in &r.names {
            if names.nullish() {
                names = V::Obj(cx.alloc(None, Kind::Plain));
            }
            named(cx, names, name, pair(st.group(*i)))?;
        }
        cx.set_named(indices, "groups", names)?;
        cx.set_named(out, "indices", indices)?;
    }
    cx.matching.replace(st);
    Ok(out)
}

/// Notes a named group. Of two with one name, in different alternatives, the
/// one that took part counts.
pub(crate) fn named<'g>(cx: Cx<'g>, o: V<'g>, name: &str, v: V<'g>) -> R<'g, ()> {
    if v.nullish() && !cx.get_named(o, name)?.nullish() {
        return Ok(());
    }
    cx.set_named(o, name, v)
}

impl<'g> Ctx<'g> {
    pub fn regex(&'g self, source: &str, flags: &str) -> R<'g> {
        let same = |r: &&Rc<Regex>| r.flags == flags;
        let known = {
            let all = self.patterns.borrow();
            all.get(source).and_then(|all| all.iter().find(same).cloned())
        };
        let made = match known {
            Some(r) => Ok(r),
            None => Regex::new(source, flags).map(|r| {
                let r = Rc::new(r);
                let mut all = self.patterns.borrow_mut();
                // Patterns that are made from data end here.
                if all.len() >= 512 {
                    all.clear();
                }
                all.entry(source.into()).or_default().push(r.clone());
                r
            }),
        };
        match made {
            Ok(r) => {
                let o = self.alloc(P::RegExp, Kind::Regex(r));
                self.define(o, self.names.last_index, V::Num(0.0), W);
                Ok(V::Obj(o))
            }
            Err(e) => {
                self.throw(self.error(P::SyntaxError, &format!("Invalid regular expression: {e}")))
            }
        }
    }
}

fn case<'g>(cx: Cx<'g>, this: V<'g>, up: bool) -> R<'g> {
    let s = units(cx, this)?;
    if let Some(t) = s.ascii() {
        let changes = t.bytes().any(|b| {
            if up {
                b.is_ascii_lowercase()
            } else {
                b.is_ascii_uppercase()
            }
        });
        if !changes {
            return Ok(V::Str(s));
        }
    }
    let t = s.utf8();
    Ok(cx.str(&if up {
        t.to_uppercase()
    } else {
        t.to_lowercase()
    }))
}

fn pad<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], start: bool) -> R<'g> {
    let s = units(cx, this)?;
    let n = cx.to_num(arg(args, 0))? as usize;
    let fill = match arg(args, 1) {
        V::Undef => vec![32],
        f => cx.to_js(f)?.units().into_owned(),
    };
    let mut out = Builder::default();
    if !start {
        out.js(s);
    }
    if n > s.len() && !fill.is_empty() {
        let more: Vec<u16> = fill.iter().cycle().take(n - s.len()).copied().collect();
        out.units(&more);
    }
    if start {
        out.js(s);
    }
    Ok(cx.text(out.finish()))
}

static STRING: List = methods! {
    "toString" 0 |cx, this, _| this_value(cx, this, "string", "String");
    "valueOf" 0 |cx, this, _| this_value(cx, this, "string", "String");
    "charCodeAt" 1 |cx, this, args| {
        let s = units(cx, this)?;
        num(position(cx, arg(args, 0))?.and_then(|i| s.unit(i)).map_or(f64::NAN, f64::from))
    };
    "codePointAt" 1 |cx, this, args| {
        let s = units(cx, this)?;
        let Some(i) = position(cx, arg(args, 0))? else { return Ok(V::Undef) };
        let u: Vec<u16> = [s.unit(i), s.unit(i.saturating_add(1))].into_iter().flatten().collect();
        Ok(match char::decode_utf16(u).next() {
            Some(Ok(c)) => V::Num(c as u32 as f64),
            Some(Err(e)) => V::Num(e.unpaired_surrogate() as f64),
            None => V::Undef,
        })
    };
    "charAt" 1 |cx, this, args| {
        let s = units(cx, this)?;
        let u = position(cx, arg(args, 0))?.and_then(|i| s.unit(i));
        Ok(u.map_or_else(|| cx.str(""), |u| cx.unit_str(u)))
    };
    "at" 1 |cx, this, args| {
        let s = units(cx, this)?;
        let n = cx.to_num(arg(args, 0))?;
        let i = if n < 0.0 { s.len() as f64 + n } else { n };
        Ok(if i < 0.0 { None } else { s.unit(i as usize) }.map_or(V::Undef, |u| cx.unit_str(u)))
    };
    "indexOf" 1 |cx, this, args| {
        let from = cx.to_num(arg(args, 1))?.max(0.0) as usize;
        num(search(units(cx, this)?, cx.to_js(arg(args, 0))?, from).map_or(-1.0, |i| i as f64))
    };
    "lastIndexOf" 1 |cx, this, args| {
        let (s, x) = (units(cx, this)?.units(), cx.to_js(arg(args, 0))?.units());
        // What is no number is the end.
        let n = cx.to_num(arg(args, 1))?;
        let last = if n.is_nan() { s.len() } else { n.max(0.0) as usize };
        let Some(end) = s.len().checked_sub(x.len()) else { return num(-1.0) };
        let found = (0..=end.min(last)).rev().find(|i| s[*i..].starts_with(&x));
        num(found.map_or(-1.0, |i| i as f64))
    };
    "includes" 1 |cx, this, args| {
        let s = units(cx, this)?;
        let x = needle(cx, arg(args, 0))?;
        let from = position(cx, arg(args, 1))?.unwrap_or(0).min(s.len());
        boolean(search(s, x, from).is_some())
    };
    "startsWith" 1 |cx, this, args| {
        let (s, x) = (units(cx, this)?, needle(cx, arg(args, 0))?);
        let from = position(cx, arg(args, 1))?.unwrap_or(0);
        boolean(stands_at(s, x, from.min(s.len())))
    };
    "endsWith" 1 |cx, this, args| {
        let (s, x) = (units(cx, this)?, needle(cx, arg(args, 0))?);
        let to = match arg(args, 1) {
            V::Undef => s.len(),
            v => position(cx, v)?.unwrap_or(0).min(s.len()),
        };
        boolean(to >= x.len() && stands_at(s, x, to - x.len()))
    };
    "slice" 2 |cx, this, args| {
        let s = units(cx, this)?;
        let n = s.len();
        Ok(sub(cx, s, cx.relative(arg(args, 0), n, 0)?, cx.relative(arg(args, 1), n, n)?))
    };
    "substring" 2 |cx, this, args| {
        let s = units(cx, this)?;
        let at = |v: V<'_>, n: f64| if matches!(v, V::Undef) { s.len() } else { n.max(0.0).min(s.len() as f64) as usize };
        let a = cx.to_num(arg(args, 0))?.max(0.0).min(s.len() as f64) as usize;
        let b = at(arg(args, 1), cx.to_num(arg(args, 1))?);
        Ok(sub(cx, s, a.min(b), a.max(b)))
    };
    "toLowerCase" 0 |cx, this, _| case(cx, this, false);
    "toUpperCase" 0 |cx, this, _| case(cx, this, true);
    "toLocaleLowerCase" 0 |cx, this, _| case(cx, this, false);
    "toLocaleUpperCase" 0 |cx, this, _| case(cx, this, true);
    "trim" 0 |cx, this, _| Ok(cx.str(units(cx, this)?.utf8().trim_matches(text::is_space)));
    "trimStart" 0 |cx, this, _| Ok(cx.str(units(cx, this)?.utf8().trim_start_matches(text::is_space)));
    "trimEnd" 0 |cx, this, _| Ok(cx.str(units(cx, this)?.utf8().trim_end_matches(text::is_space)));
    "padStart" 2 |cx, this, args| pad(cx, this, args, true);
    "padEnd" 2 |cx, this, args| pad(cx, this, args, false);
    "repeat" 1 |cx, this, args| {
        let s = units(cx, this)?;
        let n = cx.to_num(arg(args, 0))?;
        let n = if n.is_nan() { 0.0 } else { n.trunc() };
        if n < 0.0 || !n.is_finite() {
            return cx.range_error("Invalid count value");
        }
        let mut out = Builder::default();
        (0..n as usize).for_each(|_| out.js(s));
        Ok(cx.text(out.finish()))
    };
    "concat" 1 |cx, this, args| {
        let mut all = vec![this];
        all.extend_from_slice(args);
        cx.concat(&all)
    };
    "localeCompare" 1 |cx, this, args| {
        let (a, b) = (cx.to_string(this)?, cx.to_string(arg(args, 0))?);
        let key = |s: &str| (s.to_lowercase(), s.chars().map(|c| !c.is_lowercase()).collect::<Vec<_>>());
        num(key(&a).cmp(&key(&b)) as i8 as f64)
    };
    "split" 2 |cx, this, args| {
        if let Some(r) = regexp_api::delegate(cx, this, arg(args, 0), cx.names.split, Some(arg(args, 1)))? {
            return Ok(r);
        }
        let s = units(cx, this)?;
        let limit = if matches!(arg(args, 1), V::Undef) { usize::MAX } else { cx.to_num(args[1])? as usize };
        let mut out = Vec::new();
        if let Some(re) = is_regex(arg(args, 0)) {
            let Kind::Regex(r) = &re.kind else { return Ok(V::Undef) };
            let mut st = cx.matching.take();
            let (mut from, mut at) = (0, 0);
            while at <= s.len() && out.len() < limit && r.find(s.view(), at, false, &mut st) {
                let m = st.group(0).unwrap_or_default();
                at = m.end;
                if m.is_empty() {
                    at = regexp_api::advance(s, at, regexp_api::unicode(&r.flags));
                    if m.start == from || m.start >= s.len() {
                        continue;
                    }
                }
                out.push(sub(cx, s, from, m.start));
                let groups = (1..st.groups()).map(|i| st.group(i));
                out.extend(groups.map(|g| g.map_or(V::Undef, |g| sub(cx, s, g.start, g.end))));
                from = m.end;
            }
            cx.matching.replace(st);
            out.push(sub(cx, s, from, s.len()));
        } else if matches!(arg(args, 0), V::Undef) {
            out.push(V::Str(s));
        } else {
            let x = cx.to_js(arg(args, 0))?;
            if x.is_empty() {
                out.extend((0..s.len()).filter_map(|i| s.unit(i)).map(|u| cx.unit_str(u)));
            } else {
                let mut from = 0;
                while let Some(i) = search(s, x, from) {
                    out.push(sub(cx, s, from, i));
                    from = i + x.len();
                }
                out.push(sub(cx, s, from, s.len()));
            }
        }
        out.truncate(limit);
        Ok(cx.array(out))
    };
    "replace" 2 |cx, this, args| replace(cx, this, args, false);
    "replaceAll" 2 |cx, this, args| replace(cx, this, args, true);
    "match" 1 |cx, this, args| {
        if let Some(r) = regexp_api::delegate(cx, this, arg(args, 0), cx.names.match_, None)? {
            return Ok(r);
        }
        let s = units(cx, this)?;
        let re = match is_regex(arg(args, 0)) {
            Some(r) => r,
            None => match cx.regex(&match arg(args, 0) {
                V::Undef => String::new(),
                p => cx.to_string(p)?,
            }, "")? {
                V::Obj(o) => o,
                _ => return Ok(V::Null),
            },
        };
        if !regex_flag(re, 'g') {
            return regex_exec(cx, re, s);
        }
        cx.set_atom(V::Obj(re), cx.names.last_index, V::Num(0.0))?;
        let mut it = IterState::Matches(re, s, regexp_api::GLOBAL);
        let mut out = Vec::new();
        while let Some(m) = cx.step(&mut it)? {
            out.push(cx.index(m, V::Num(0.0))?);
        }
        Ok(if out.is_empty() { V::Null } else { cx.array(out) })
    };
    "matchAll" 1 |cx, this, args| {
        let pattern = arg(args, 0);
        regexp_api::needs_global(cx, pattern)?;
        if let Some(r) = regexp_api::delegate(cx, this, pattern, cx.names.match_all, None)? {
            return Ok(r);
        }
        let s = units(cx, this)?;
        // A string is a pattern, and the copy starts where the expression is.
        let (re, at) = match is_regex(pattern) {
            Some(re) => {
                let Kind::Regex(r) = &re.kind else { return Ok(V::Undef) };
                (cx.regex(&r.source, &r.flags)?, cx.get_named(pattern, "lastIndex")?)
            }
            None => {
                let text = match pattern {
                    V::Undef => String::new(),
                    p => cx.to_string(p)?,
                };
                (cx.regex(&text, "g")?, V::Num(0.0))
            }
        };
        let V::Obj(copy) = re else { return Ok(V::Undef) };
        cx.set_named(re, "lastIndex", at)?;
        let how = if regex_flag(copy, 'u') || regex_flag(copy, 'v') {
            regexp_api::GLOBAL | regexp_api::UNICODE
        } else {
            regexp_api::GLOBAL
        };
        Ok(cx.match_iterator(IterState::Matches(copy, s, how)))
    };
    "search" 1 |cx, this, args| {
        let pattern = arg(args, 0);
        if let Some(r) = regexp_api::delegate(cx, this, pattern, cx.names.search, None)? {
            return Ok(r);
        }
        let s = units(cx, this)?;
        let text = match pattern {
            V::Undef => String::new(),
            p => cx.to_string(p)?,
        };
        let re = cx.regex(&text, "")?;
        let f = cx.get_atom(re, cx.names.search)?;
        cx.call(f, re, &[V::Str(s)])
    };
    "normalize" 0 |cx, this, args| {
        use unicode_normalization::UnicodeNormalization as _;
        let s = units(cx, this)?;
        let form = match arg(args, 0) {
            V::Undef => "NFC".to_string(),
            f => cx.to_string(f)?,
        };
        let text = s.utf8();
        let out: String = match form.as_str() {
            // ASCII is in every form as it is.
            "NFC" | "NFD" | "NFKC" | "NFKD" if s.ascii().is_some() => return Ok(V::Str(s)),
            "NFC" => text.nfc().collect(),
            "NFD" => text.nfd().collect(),
            "NFKC" => text.nfkc().collect(),
            "NFKD" => text.nfkd().collect(),
            _ => return cx.range_error("The normalization form should be one of NFC, NFD, NFKC, NFKD."),
        };
        Ok(cx.str(&out))
    };
    "@@iterator" 0 |cx, this, _| Ok(cx.iter_object(IterState::Str(units(cx, this)?, 0)));
};

fn table<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, &'g RefCell<Table<'g>>> {
    match v {
        V::Obj(Obj {
            kind: Kind::Map(t) | Kind::Set(t),
            ..
        }) => Ok(t),
        _ => cx.type_error("Method called on incompatible receiver"),
    }
}
fn weak<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, &'g RefCell<FastMap<HashKey<'g>, V<'g>>>> {
    match v {
        V::Obj(Obj {
            kind: Kind::Weak(t),
            ..
        }) => Ok(t),
        _ => cx.type_error("Method called on incompatible receiver"),
    }
}

fn table_each<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>]) -> R<'g> {
    let t = table(cx, this)?;
    let (mut pos, mut last) = (0, 0);
    while let Some((k, v)) = { t.borrow().after(&mut pos, &mut last) } {
        cx.call(arg(args, 0), arg(args, 1), &[v, k, this])?;
    }
    Ok(V::Undef)
}

static MAP: List = methods! {
    "get" 1 |cx, this, args| Ok(table(cx, this)?.borrow().get(arg(args, 0)).unwrap_or_default());
    "has" 1 |cx, this, args| boolean(table(cx, this)?.borrow().has(arg(args, 0)));
    "set" 2 |cx, this, args| {
        table(cx, this)?.borrow_mut().set(arg(args, 0), arg(args, 1));
        Ok(this)
    };
    "delete" 1 |cx, this, args| boolean(table(cx, this)?.borrow_mut().delete(arg(args, 0)));
    "clear" 0 |cx, this, _| {
        table(cx, this)?.borrow_mut().clear();
        Ok(V::Undef)
    };
    "forEach" 1 |cx, this, args| table_each(cx, this, args);
    "keys" 0 |cx, this, _| iterate(cx, this, 0);
    "values" 0 |cx, this, _| iterate(cx, this, 1);
    "entries" 0 |cx, this, _| iterate(cx, this, 2);
    "@@iterator" 0 |cx, this, _| iterate(cx, this, 2);
};
static SET: List = methods! {
    "has" 1 |cx, this, args| boolean(table(cx, this)?.borrow().has(arg(args, 0)));
    "add" 1 |cx, this, args| {
        table(cx, this)?.borrow_mut().set(arg(args, 0), arg(args, 0));
        Ok(this)
    };
    "delete" 1 |cx, this, args| boolean(table(cx, this)?.borrow_mut().delete(arg(args, 0)));
    "clear" 0 |cx, this, _| {
        table(cx, this)?.borrow_mut().clear();
        Ok(V::Undef)
    };
    "forEach" 1 |cx, this, args| table_each(cx, this, args);
    "keys" 0 |cx, this, _| iterate(cx, this, 0);
    "values" 0 |cx, this, _| iterate(cx, this, 0);
    "entries" 0 |cx, this, _| iterate(cx, this, 2);
    "@@iterator" 0 |cx, this, _| iterate(cx, this, 0);
};
static WEAK: List = methods! {
    "get" 1 |cx, this, args| Ok(weak(cx, this)?.borrow().get(&HashKey(arg(args, 0))).copied().unwrap_or_default());
    "has" 1 |cx, this, args| boolean(weak(cx, this)?.borrow().contains_key(&HashKey(arg(args, 0))));
    "set" 2 |cx, this, args| weak_set(cx, this, arg(args, 0), arg(args, 1));
    "add" 1 |cx, this, args| weak_set(cx, this, arg(args, 0), V::Bool(true));
    "delete" 1 |cx, this, args| boolean(weak(cx, this)?.borrow_mut().remove(&HashKey(arg(args, 0))).is_some());
};

fn weak_set<'g>(cx: Cx<'g>, this: V<'g>, k: V<'g>, v: V<'g>) -> R<'g> {
    if !crate::weak::can_be_weak(cx, k) {
        return cx.type_error("Invalid value used as weak map key");
    }
    weak(cx, this)?.borrow_mut().insert(HashKey(k), v);
    Ok(this)
}

fn size<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, _: &[V<'g>]) -> R<'g> {
    num(table(cx, this)?.borrow().len() as f64)
}
static SIZE: FnInfo = FnInfo::new("size", size, 0, FnKind::Arrow);

static OBJECT: List = methods! {
    "hasOwnProperty" 1 |cx, this, args| {
        let a = cx.to_key(arg(args, 0))?;
        let o = to_object(cx, this)?;
        boolean(cx.has_own(o, a)?)
    };
    "isPrototypeOf" 1 |cx, this, args| {
        let Some(v) = arg(args, 0).obj() else { return boolean(false) };
        let this = V::Obj(to_object(cx, this)?);
        let mut at = v.proto();
        while let Some(o) = at {
            if V::Obj(o).strict_eq(this) {
                return boolean(true);
            }
            at = o.proto();
        }
        boolean(false)
    };
    "propertyIsEnumerable" 1 |cx, this, args| {
        let a = cx.to_key(arg(args, 0))?;
        let o = to_object(cx, this)?;
        boolean(cx.own(o, a)?.is_some_and(|p| p.flags() & E != 0))
    };
    "valueOf" 0 |cx, this, _| Ok(V::Obj(to_object(cx, this)?));
    "toLocaleString" 0 |cx, this, _| cx.call_named(this, "toString", &[]);
    "toString" 0 |cx, this, _| object_api::tag(cx, this);
};

fn key_values<'g>(cx: Cx<'g>, v: V<'g>, what: u8) -> R<'g> {
    let o = match v {
        V::Obj(o) => o,
        V::Str(_) => {
            let list = cx.list(v)?;
            match cx.array(list) {
                V::Obj(o) => o,
                _ => return Ok(V::Undef),
            }
        }
        _ if v.nullish() => return cx.type_error("Cannot convert undefined or null to object"),
        _ => return Ok(cx.array(Vec::new())),
    };
    let names = match cx.listed(o) {
        Some(names) => names,
        None => cx.enum_keys(o)?.into(),
    };
    if what == 0 {
        let names = names.iter().map(|a| cx.atom_value(*a)).collect();
        return Ok(V::Obj(cx.items(names)));
    }
    let out = Items::with_room(names.len());
    for a in names.iter().copied() {
        // A getter that ran may have taken a later one away or hidden it.
        let x = match cx.own(o, a)? {
            Some(p) if p.flags() & E != 0 => match p {
                Prop::Data(x, _) => x.solid(),
                Prop::Acc(..) => cx.get_atom(V::Obj(o), a)?,
            },
            _ => continue,
        };
        out.push(match what {
            1 => x,
            _ => cx.array_of(&[cx.atom_value(a), x]),
        });
    }
    Ok(V::Obj(cx.items(out)))
}

static OBJECT_STATIC: List = methods! {
    "keys" 1 |cx, _, args| key_values(cx, arg(args, 0), 0);
    "values" 1 |cx, _, args| key_values(cx, arg(args, 0), 1);
    "entries" 1 |cx, _, args| key_values(cx, arg(args, 0), 2);
    "assign" 2 |cx, _, args| {
        let to = V::Obj(to_object(cx, arg(args, 0))?);
        for from in args.iter().skip(1) {
            if let V::Str(s) = from {
                // The characters of a string are not in its shape.
                for i in 0..s.len() {
                    cx.set_index(to, V::Num(i as f64), s.unit(i).map_or(V::Undef, |u| cx.unit_str(u)))?;
                }
            }
            if let V::Obj(_) = from {
                let o = to_object(cx, *from)?;
                for a in cx.own_keys(o)? {
                    if cx.own(o, a)?.is_some_and(|p| p.flags() & E != 0) {
                        let x = cx.get_atom(*from, a)?;
                        cx.set_atom(to, a, x)?;
                    }
                }
            }
        }
        Ok(to)
    };
    "is" 2 |_cx, _, args| boolean(arg(args, 0).solid().same_value(arg(args, 1).solid()));
    "create" 2 |cx, _, args| {
        let o = match arg(args, 0) {
            V::Obj(p) => cx.alloc_with(p, Kind::Plain),
            _ => cx.alloc(None, Kind::Plain),
        };
        if let V::Obj(d) = arg(args, 1) {
            define_all(cx, o, d)?;
        }
        Ok(V::Obj(o))
    };
    "getPrototypeOf" 1 |cx, _, args| {
        let o = cx.base(arg(args, 0), String::new)?;
        if arg(args, 0).obj().is_none() {
            return Ok(V::Obj(o));
        }
        Ok(cx.prototype_of(o)?.map_or(V::Null, V::Obj))
    };
    "setPrototypeOf" 2 |cx, _, args| object_api::set_prototype_of(cx, arg(args, 0), arg(args, 1));
    "defineProperty" 3 |cx, _, args| {
        let a = cx.to_key(arg(args, 1))?;
        cx.define_from(arg_obj(cx, args, 0)?, a, arg(args, 2))?;
        Ok(arg(args, 0))
    };
    "defineProperties" 2 |cx, _, args| {
        define_all(cx, arg_obj(cx, args, 0)?, arg_obj(cx, args, 1)?)?;
        Ok(arg(args, 0))
    };
    "getOwnPropertyDescriptor" 2 |cx, _, args| {
        let o = to_object(cx, arg(args, 0))?;
        let a = cx.to_key(arg(args, 1))?;
        Ok(cx.own(o, a)?.map_or(V::Undef, |p| cx.descriptor(p)))
    };
    "getOwnPropertyDescriptors" 1 |cx, _, args| {
        let (o, out) = (to_object(cx, arg(args, 0))?, cx.object());
        for a in cx.own_keys(o)? {
            if let Some(p) = cx.own(o, a)? {
                cx.define(out, a, cx.descriptor(p), DEFAULT);
            }
        }
        Ok(V::Obj(out))
    };
    "getOwnPropertyNames" 1 |cx, _, args| {
        let v = arg(args, 0);
        if let V::Str(s) = v {
            let mut names: Vec<V> = (0..s.len()).map(|i| cx.str(&i.to_string())).collect();
            names.push(cx.str("length"));
            return Ok(cx.array(names));
        }
        let keys = cx.own_keys(to_object(cx, v)?)?;
        Ok(cx.array(keys.into_iter().filter(|a| !a.is_symbol()).map(|a| cx.atom_value(a)).collect()))
    };
    "getOwnPropertySymbols" 1 |cx, _, args| {
        let keys = cx.own_keys(to_object(cx, arg(args, 0))?)?;
        Ok(cx.array(keys.into_iter().filter(|a| a.is_symbol()).map(V::Sym).collect()))
    };
    "hasOwn" 2 |cx, _, args| {
        let o = to_object(cx, arg(args, 0))?;
        let a = cx.to_key(arg(args, 1))?;
        boolean(cx.has_own(o, a)?)
    };
    "fromEntries" 1 |cx, _, args| {
        let out = cx.object();
        let mut it = cx.iter(arg(args, 0))?;
        while let Some(e) = cx.step(&mut it)? {
            let added = (|| {
                if !matches!(e, V::Obj(_)) {
                    return cx.type_error("an entry is not an object");
                }
                let k = cx.index(e, V::Num(0.0))?;
                let x = cx.index(e, V::Num(1.0))?;
                let a = cx.property_key(k)?;
                cx.define(out, a, x, DEFAULT);
                Ok(())
            })();
            if let Err(thrown) = added {
                let e = cx.caught();
                let _ = cx.close(&it);
                cx.exc.set(e);
                return Err(thrown);
            }
        }
        Ok(V::Obj(out))
    };
    "freeze" 1 |cx, _, args| freeze(cx, args, W | C);
    "seal" 1 |cx, _, args| freeze(cx, args, C);
    "preventExtensions" 1 |cx, _, args| freeze(cx, args, 0);
    "isFrozen" 1 |cx, _, args| object_api::locked(cx, arg(args, 0), true);
    "isExtensible" 1 |cx, _, args| match arg(args, 0) {
        V::Obj(o) => boolean(cx.extensible(o)?),
        _ => boolean(false),
    };
};

fn define_all<'g>(cx: Cx<'g>, o: &'g Obj<'g>, d: &'g Obj<'g>) -> R<'g, ()> {
    for a in cx.own_keys(d)? {
        let one = cx.get_atom(V::Obj(d), a)?;
        cx.define_from(o, a, one)?;
    }
    Ok(())
}

fn freeze<'g>(cx: Cx<'g>, args: &[V<'g>], without: u8) -> R<'g> {
    if let V::Obj(o) = arg(args, 0) {
        // Elements of arrays are not in the shape: `fixed` guards them.
        if without != 0 && o.array().is_none() {
            for a in cx.own_keys(o)? {
                match cx.own(o, a)? {
                    Some(Prop::Data(v, f)) if o.func().is_none() => {
                        cx.define(o, a, v, f & !without)
                    }
                    Some(Prop::Acc(g, s, f)) => {
                        cx.define_acc(o, a, Some(g), Some(s), f & !(without & C))
                    }
                    _ => {}
                }
            }
        }
        if matches!(o.kind, Kind::Proxy) {
            if !cx.prevent(o)? {
                return cx.type_error("'preventExtensions' on proxy: trap returned falsish");
            }
        } else {
            o.fix();
        }
    }
    Ok(arg(args, 0))
}

fn bound<'g>(cx: Cx<'g>, env: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let mut all = env[2..].to_vec();
    all.extend_from_slice(args);
    cx.call(env[0], env[1], &all)
}
static BOUND: FnInfo = FnInfo::new("bound", bound, 0, FnKind::Arrow);

/// The function a bound one calls and all its arguments.
pub(crate) fn unbind<'g>(
    f: &'g Obj<'g>,
    args: &[V<'g>],
) -> Option<(V<'g>, Vec<V<'g>>)> {
    f.func().is_some_and(|i| std::ptr::eq(i, &BOUND)).then(|| {
        let env = f.env();
        let mut all = env[2..].to_vec();
        all.extend_from_slice(args);
        (env[0], all)
    })
}

static FUNCTION: List = methods! {
    "call" 1 |cx, this, args| cx.call(this, arg(args, 0), args.get(1..).unwrap_or(&[]));
    "apply" 2 |cx, this, args| {
        let list = cx.array_like(arg(args, 1))?;
        cx.call(this, arg(args, 0), &list)
    };
    "bind" 1 |cx, this, args| {
        if cx.type_of(this) != "function" {
            return cx.type_error("Bind must be called on a function");
        }
        let mut env = vec![this, arg(args, 0)];
        env.extend_from_slice(args.get(1..).unwrap_or(&[]));
        let f = cx.func(&BOUND, &env);
        if let V::Obj(o) = f {
            let name = match cx.get_atom(this, cx.names.name)? {
                V::Str(s) => s.utf8().into_owned(),
                _ => String::new(),
            };
            cx.name_function(f, cx.str(&format!("bound {name}")));
            let len = cx.get_atom(this, cx.names.length)?;
            let len = (cx.to_num(len)? - args.len().saturating_sub(1) as f64).max(0.0);
            cx.define(o, cx.names.length, V::Num(len), C);
        }
        Ok(f)
    };
    "toString" 0 |cx, this, _| {
        let name = match cx.get_atom(this, cx.names.name)? { V::Str(s) => s.utf8().into_owned(), _ => String::new() };
        Ok(cx.str(&format!("function {name}() {{ [native code] }}")))
    };
};

/// The primitive a method of its wrapper is called on.
fn this_value<'g>(cx: Cx<'g>, this: V<'g>, kind: &str, name: &str) -> R<'g> {
    let v = match this {
        V::Obj(Obj {
            kind: Kind::Boxed(v),
            ..
        }) => v.get(),
        // The prototype is a wrapper of its own.
        V::Obj(o) if std::ptr::eq(o, cx.proto(P::String)) && kind == "string" => cx.str(""),
        V::Obj(o) if std::ptr::eq(o, cx.proto(P::Number)) && kind == "number" => V::Num(0.0),
        V::Obj(o) if std::ptr::eq(o, cx.proto(P::Boolean)) && kind == "boolean" => V::Bool(false),
        v => v,
    };
    if cx.type_of(v) != kind {
        return cx.type_error(&format!("{name}.prototype method called on incompatible receiver"));
    }
    Ok(v)
}

fn this_num<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g, f64> {
    let v = this_value(cx, this, "number", "Number")?;
    cx.to_num(v)
}

static NUMBER: List = methods! {
    "toString" 1 |cx, this, args| {
        let n = this_num(cx, this)?;
        match arg(args, 0) {
            V::Undef | V::Num(10.0) => Ok(V::Str(cx.to_js(V::Num(n))?)),
            r => {
                let r = cx.to_num(r)?;
                if !(2.0..=36.0).contains(&r) {
                    return cx.range_error("toString() radix must be between 2 and 36");
                }
                Ok(cx.str(&text::radix(n, r as u32)))
            }
        }
    };
    "toFixed" 1 |cx, this, args| {
        let (n, d) = (this_num(cx, this)?, cx.to_num(arg(args, 0))?);
        let d = if d.is_nan() { 0 } else { d as usize };
        // Half goes away from zero where the number is exactly half.
        let s = format!("{n:.d$}");
        let scale = 10f64.powi(d as i32);
        let half = (n.abs() * scale).fract() == 0.5 && d < 15;
        Ok(cx.str(&if half { format!("{:.d$}", ((n.abs() * scale).ceil() / scale).copysign(n)) } else { s }))
    };
    "toLocaleString" 0 |cx, this, _| {
        let n = this_num(cx, this)?;
        let s = text::number((n.abs() * 1000.0).round() / 1000.0);
        let (whole, frac) = s.split_once('.').map_or((s.as_str(), None), |(a, b)| (a, Some(b)));
        let mut out = String::new();
        for (i, c) in whole.chars().enumerate() {
            if i > 0 && (whole.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        if let Some(f) = frac {
            out.push('.');
            out.push_str(f);
        }
        Ok(cx.str(&if n < 0.0 { format!("-{out}") } else { out }))
    };
    "valueOf" 0 |cx, this, _| num(this_num(cx, this)?);
};
static NUMBER_STATIC: List = methods! {
    "isInteger" 1 |_cx, _, args| boolean(matches!(arg(args, 0), V::Num(n) if n.is_finite() && n.fract() == 0.0));
    "isSafeInteger" 1 |_cx, _, args| boolean(matches!(arg(args, 0), V::Num(n) if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0));
    "isFinite" 1 |_cx, _, args| boolean(matches!(arg(args, 0), V::Num(n) if n.is_finite()));
    "isNaN" 1 |_cx, _, args| boolean(matches!(arg(args, 0), V::Num(n) if n.is_nan()));
};

static BOOLEAN: List = methods! {
    "toString" 0 |cx, this, _| {
        let v = this_value(cx, this, "boolean", "Boolean")?;
        Ok(cx.str(&v.truthy().to_string()))
    };
    "valueOf" 0 |cx, this, _| this_value(cx, this, "boolean", "Boolean");
};
static SYMBOL: List = methods! {
    "toString" 0 |cx, this, _| {
        let v = this_value(cx, this, "symbol", "Symbol")?;
        Ok(cx.str(&cx.show(v)))
    };
    "valueOf" 0 |cx, this, _| this_value(cx, this, "symbol", "Symbol");
};
static SYMBOL_STATIC: List = methods! {
    "for" 1 |cx, _, args| Ok(V::Sym(cx.symbol_for(cx.to_string(arg(args, 0))?)));
};

fn math1<'g>(cx: Cx<'g>, args: &[V<'g>], f: fn(f64) -> f64) -> R<'g> {
    num(f(cx.to_num(arg(args, 0))?))
}
thread_local!(static SEED: Cell<u64> = const { Cell::new(0) });
/// Numbers for `Math.random`, seeded from the addresses and time of the process.
pub fn random() -> f64 {
    SEED.with(|s| {
        let mut x = s.get();
        if x == 0 {
            use std::hash::{BuildHasher, Hasher};
            x = std::collections::hash_map::RandomState::new()
                .build_hasher()
                .finish()
                | 1;
        }
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.set(x);
        (x >> 11) as f64 / (1u64 << 53) as f64
    })
}
static MATH: List = methods! {
    "floor" 1 |cx, _, args| math1(cx, args, f64::floor);
    "fround" 1 |cx, _, args| math1(cx, args, |n| f64::from(n as f32));
    "ceil" 1 |cx, _, args| math1(cx, args, f64::ceil);
    "round" 1 |cx, _, args| math1(cx, args, |n| if n.fract() == -0.5 { n.ceil() } else { n.round() });
    "trunc" 1 |cx, _, args| math1(cx, args, f64::trunc);
    "abs" 1 |cx, _, args| math1(cx, args, f64::abs);
    "sign" 1 |cx, _, args| math1(cx, args, |n| if n == 0.0 || n.is_nan() { n } else { n.signum() });
    "sqrt" 1 |cx, _, args| math1(cx, args, f64::sqrt);
    "cbrt" 1 |cx, _, args| math1(cx, args, f64::cbrt);
    "exp" 1 |cx, _, args| math1(cx, args, f64::exp);
    "log" 1 |cx, _, args| math1(cx, args, f64::ln);
    "log2" 1 |cx, _, args| math1(cx, args, f64::log2);
    "log10" 1 |cx, _, args| math1(cx, args, f64::log10);
    "sin" 1 |cx, _, args| math1(cx, args, f64::sin);
    "cos" 1 |cx, _, args| math1(cx, args, f64::cos);
    "tan" 1 |cx, _, args| math1(cx, args, f64::tan);
    "atan" 1 |cx, _, args| math1(cx, args, f64::atan);
    "asin" 1 |cx, _, args| math1(cx, args, f64::asin);
    "acos" 1 |cx, _, args| math1(cx, args, f64::acos);
    "atan2" 2 |cx, _, args| num(cx.to_num(arg(args, 0))?.atan2(cx.to_num(arg(args, 1))?));
    "pow" 2 |cx, _, args| num(cx.to_num(arg(args, 0))?.powf(cx.to_num(arg(args, 1))?));
    "hypot" 2 |cx, _, args| {
        let mut sum = 0.0;
        for a in args {
            sum += cx.to_num(*a)?.powi(2);
        }
        num(sum.sqrt())
    };
    "max" 2 |cx, _, args| {
        let mut m = f64::NEG_INFINITY;
        for a in args {
            let n = cx.to_num(*a)?;
            m = if n.is_nan() || m.is_nan() { f64::NAN } else { m.max(n) };
        }
        num(m)
    };
    "min" 2 |cx, _, args| {
        let mut m = f64::INFINITY;
        for a in args {
            let n = cx.to_num(*a)?;
            m = if n.is_nan() || m.is_nan() { f64::NAN } else { m.min(n) };
        }
        num(m)
    };
    "random" 0 |_cx, _, _| num(random());
    "imul" 2 |cx, _, args| {
        let (a, b) = (cx.to_num(arg(args, 0))?, cx.to_num(arg(args, 1))?);
        num(crate::ops::to_int32(a).wrapping_mul(crate::ops::to_int32(b)) as f64)
    };
};

pub(crate) static ITERATOR: List = methods! {
    "next" 0 |cx, this, _| {
        let r = cx.step_object(this)?;
        Ok(cx.iter_result(r.unwrap_or_default(), r.is_none()))
    };
    "@@iterator" 0 |_cx, this, _| Ok(this);
};
pub(crate) static GENERATOR: List = methods! {
    "next" 1 |cx, this, args| cx.generator_call(this, In::Value(arg(args, 0)));
    "throw" 1 |cx, this, args| cx.generator_call(this, In::Throw(arg(args, 0)));
    "return" 1 |cx, this, args| cx.generator_call(this, In::Return(arg(args, 0)));
    "@@iterator" 0 |_cx, this, _| Ok(this);
    "@@asyncIterator" 0 |_cx, this, _| Ok(this);
};
static ERROR: List = methods! {
    "toString" 0 |cx, this, _| {
        let (n, m) = (cx.get_atom(this, cx.names.name)?, cx.get_atom(this, cx.names.message)?);
        let (n, m) = (cx.to_string(n)?, cx.to_string(m)?);
        Ok(cx.str(&if m.is_empty() { n } else { format!("{n}: {m}") }))
    };
};

static REFLECT: List = methods! {
    "apply" 3 |cx, _, args| {
        let list = cx.array_like(arg(args, 2))?;
        cx.call(arg(args, 0), arg(args, 1), &list)
    };
    "construct" 2 |cx, _, args| {
        let list = cx.array_like(arg(args, 1))?;
        let target = *args.get(2).unwrap_or(&args[0]);
        let constructs = target.obj().and_then(|t| t.func()).is_some_and(|f| {
            !matches!(f.kind, FnKind::Arrow | FnKind::Generator)
        });
        if !constructs && !matches!(target.obj().map(|t| &t.kind), Some(Kind::Proxy)) {
            return cx.type_error("newTarget is not a constructor");
        }
        cx.construct_as(arg(args, 0), &list, target)
    };
    "defineProperty" 3 |cx, _, args| {
        let o = arg_obj(cx, args, 0)?;
        let a = cx.to_key(arg(args, 1))?;
        match cx.define_from(o, a, arg(args, 2)) {
            Ok(()) => boolean(true),
            // Refused is `false` here; a bad description still throws.
            Err(_) if arg(args, 2).obj().is_some() => {
                cx.caught();
                boolean(false)
            }
            Err(e) => Err(e),
        }
    };
    "getOwnPropertyDescriptor" 2 |cx, _, args| {
        let o = arg_obj(cx, args, 0)?;
        let a = cx.to_key(arg(args, 1))?;
        Ok(cx.own(o, a)?.map_or(V::Undef, |p| cx.descriptor(p)))
    };
    "isExtensible" 1 |cx, _, args| boolean(cx.extensible(arg_obj(cx, args, 0)?)?);
    "preventExtensions" 1 |cx, _, args| {
        let o = arg_obj(cx, args, 0)?;
        if matches!(o.kind, Kind::Proxy) {
            return boolean(cx.prevent(o)?);
        }
        freeze(cx, args, 0)?;
        boolean(true)
    };
    "setPrototypeOf" 2 |cx, _, args| {
        let o = arg_obj(cx, args, 0)?;
        let proto = match arg(args, 1) {
            V::Null => None,
            V::Obj(p) => Some(p),
            _ => return cx.type_error("Object prototype may only be an Object or null"),
        };
        boolean(cx.change_prototype(o, proto)?)
    };
    "get" 2 |cx, _, args| cx.index(arg(args, 0), arg(args, 1));
    "set" 3 |cx, _, args| cx.set_index(arg(args, 0), arg(args, 1), arg(args, 2)).map(|_| V::Bool(true));
    "has" 2 |cx, _, args| boolean(cx.has_in(arg(args, 1), arg(args, 0))?);
    "deleteProperty" 2 |cx, _, args| boolean(cx.delete_key(arg(args, 0), arg(args, 1))?);
    "ownKeys" 1 |cx, _, args| {
        let keys = cx.own_keys(arg_obj(cx, args, 0)?)?;
        Ok(cx.array(keys.into_iter().map(|a| cx.atom_value(a)).collect()))
    };
    "getPrototypeOf" 1 |cx, _, args| {
        let o = arg_obj(cx, args, 0)?;
        Ok(cx.prototype_of(o)?.map_or(V::Null, V::Obj))
    };
};

fn uri<'g>(cx: Cx<'g>, v: V<'g>, keep: &str) -> R<'g> {
    let s = cx.to_string(v)?;
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || keep.contains(b as char) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    Ok(cx.str(&out))
}

/// `decodeURI` leaves the escapes of the characters in `keep`.
fn un_uri<'g>(cx: Cx<'g>, v: V<'g>, keep: &str) -> R<'g> {
    let s = cx.to_string(v)?;
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let Some(n) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            else {
                return cx.throw(cx.error(P::Error, "URI malformed"));
            };
            if keep.contains(n as char) && n < 128 {
                out.extend_from_slice(&b[i..i + 3]);
            } else {
                out.push(n);
            }
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    match String::from_utf8(out) {
        Ok(s) => Ok(cx.str(&s)),
        Err(_) => cx.throw(cx.error(P::Error, "URI malformed")),
    }
}

const MARKS: &str = "-_.!~*'()";
static GLOBALS: List = methods! {
    "parseInt" 2 |cx, _, args| num(text::parse_int(&cx.to_string(arg(args, 0))?, crate::ops::to_u32(cx.to_num(arg(args, 1))?)));
    "parseFloat" 1 |cx, _, args| num(text::parse_float(&cx.to_string(arg(args, 0))?));
    "isNaN" 1 |cx, _, args| boolean(cx.to_num(arg(args, 0))?.is_nan());
    "isFinite" 1 |cx, _, args| boolean(cx.to_num(arg(args, 0))?.is_finite());
    "encodeURIComponent" 1 |cx, _, args| uri(cx, arg(args, 0), MARKS);
    "encodeURI" 1 |cx, _, args| uri(cx, arg(args, 0), "-_.!~*'();/?:@&=+$,#");
    "decodeURIComponent" 1 |cx, _, args| un_uri(cx, arg(args, 0), "");
    "decodeURI" 1 |cx, _, args| un_uri(cx, arg(args, 0), ";/?:@&=+$,#");
    "queueMicrotask" 1 |cx, _, args| {
        cx.jobs.borrow_mut().push_back(Job::Call(arg(args, 0), Vec::new()));
        Ok(V::Undef)
    };
};

macro_rules! console {
    ($($name:literal)*) => {
        methods! { $($name 0 |cx, _, args| {
            let line = args.iter().map(|v| cx.describe(*v)).collect::<Vec<_>>().join(" ");
            cx.log(format!("{}: {line}", $name));
            Ok(V::Undef)
        };)* }
    };
}
static CONSOLE: List = console! { "log" "info" "warn" "error" "debug" };

impl Ctx<'_> {
    /// The time of day in milliseconds, by the clock of the document's host
    /// when there is one, so that a test can hold it.
    pub fn wall(&self) -> f64 {
        #[cfg(feature = "dom")]
        if let Some(d) = self.dom.get() {
            return (d.host.epoch() + d.host.now()).floor();
        }
        now()
    }
}
pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
}

// JSON.

struct Json<'a, 'g> {
    cx: Cx<'g>,
    s: &'a [u8],
    text: &'a str,
    i: usize,
}

impl<'g> Json<'_, 'g> {
    fn fail<T>(&self) -> R<'g, T> {
        let what = match self.text.get(self.i..).and_then(|s| s.chars().next()) {
            Some(c) => format!("Unexpected token '{c}' in JSON at position {}", self.i),
            None => "Unexpected end of JSON input".to_string(),
        };
        self.cx.throw(self.cx.error(P::SyntaxError, &what))
    }
    fn space(&mut self) {
        while matches!(self.s.get(self.i), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.i += 1;
        }
    }
    fn eat(&mut self, b: u8) -> bool {
        self.space();
        let is = self.s.get(self.i) == Some(&b);
        self.i += is as usize;
        is
    }
    fn string(&mut self) -> R<'g> {
        let mut out = Builder::default();
        loop {
            let start = self.i;
            while !matches!(self.s.get(self.i), None | Some(b'"' | b'\\' | 0..=31)) {
                self.i += 1;
            }
            out.str(&self.text[start..self.i]);
            match self.s.get(self.i) {
                Some(b'"') => {
                    self.i += 1;
                    return Ok(self.cx.text(out.finish()));
                }
                Some(b'\\') => {
                    let c = self.s.get(self.i + 1).copied().unwrap_or(0);
                    self.i += 2;
                    let plain = match c {
                        b'"' => "\"",
                        b'\\' => "\\",
                        b'/' => "/",
                        b'b' => "\u{8}",
                        b'f' => "\u{c}",
                        b'n' => "\n",
                        b'r' => "\r",
                        b't' => "\t",
                        b'u' => {
                            let Some(u) = self
                                .text
                                .get(self.i..self.i + 4)
                                .and_then(|h| u16::from_str_radix(h, 16).ok())
                            else {
                                return self.fail();
                            };
                            self.i += 4;
                            out.units(&[u]);
                            ""
                        }
                        _ => return self.fail(),
                    };
                    out.str(plain);
                }
                _ => return self.fail(),
            }
        }
    }
    fn value(&mut self) -> R<'g> {
        self.cx.check_stack()?;
        self.space();
        let Some(b) = self.s.get(self.i) else {
            return self.fail();
        };
        for (word, v) in [
            ("true", V::Bool(true)),
            ("false", V::Bool(false)),
            ("null", V::Null),
        ] {
            if self.s[self.i..].starts_with(word.as_bytes()) {
                self.i += word.len();
                return Ok(v);
            }
        }
        match b {
            b'"' => {
                self.i += 1;
                self.string()
            }
            b'[' => {
                self.i += 1;
                let mut out = Vec::new();
                if self.eat(b']') {
                    return Ok(self.cx.array(out));
                }
                loop {
                    out.push(self.value()?);
                    if self.eat(b']') {
                        return Ok(self.cx.array(out));
                    }
                    if !self.eat(b',') {
                        return self.fail();
                    }
                }
            }
            b'{' => {
                self.i += 1;
                let o = self.cx.object();
                if self.eat(b'}') {
                    return Ok(V::Obj(o));
                }
                loop {
                    if !self.eat(b'"') {
                        return self.fail();
                    }
                    let k = self.string()?;
                    if !self.eat(b':') {
                        return self.fail();
                    }
                    let v = self.value()?;
                    self.cx.define(o, self.cx.property_key(k)?, v, DEFAULT);
                    if self.eat(b'}') {
                        return Ok(V::Obj(o));
                    }
                    if !self.eat(b',') {
                        return self.fail();
                    }
                }
            }
            b'-' | b'0'..=b'9' => {
                let start = self.i;
                while matches!(
                    self.s.get(self.i),
                    Some(b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
                ) {
                    self.i += 1;
                }
                match self.text[start..self.i].parse() {
                    Ok(n) => num(n),
                    Err(_) => self.fail(),
                }
            }
            _ => self.fail(),
        }
    }
}

pub fn json_parse<'g>(cx: Cx<'g>, s: &str) -> R<'g> {
    let mut p = Json {
        cx,
        s: s.as_bytes(),
        text: s,
        i: 0,
    };
    let v = p.value()?;
    p.space();
    if p.i < s.len() {
        return p.fail();
    }
    Ok(v)
}

fn quote(s: &JsStr, out: &mut Builder) {
    out.str("\"");
    for u in s.units().iter() {
        match *u {
            34 => out.str("\\\""),
            92 => out.str("\\\\"),
            10 => out.str("\\n"),
            13 => out.str("\\r"),
            9 => out.str("\\t"),
            8 => out.str("\\b"),
            12 => out.str("\\f"),
            u @ 0..32 => out.str(&format!("\\u{u:04x}")),
            u => out.units(&[u]),
        }
    }
    out.str("\"");
}

struct Writer<'a, 'g> {
    replacer: V<'g>,
    only: Option<Vec<Atom>>,
    gap: &'a str,
    stack: Vec<&'g Obj<'g>>,
}

impl<'g> Writer<'_, 'g> {
    /// Whether anything was written: functions and undefined are left out.
    fn value(
        &mut self,
        cx: Cx<'g>,
        holder: V<'g>,
        key: V<'g>,
        v: V<'g>,
        out: &mut Builder,
    ) -> R<'g, bool> {
        cx.check_stack()?;
        let mut v = v;
        if v.obj().is_some() {
            let f = cx.get_named(v, "toJSON")?;
            if cx.type_of(f) == "function" {
                v = cx.call(f, v, &[key])?;
            }
        }
        if !self.replacer.nullish() {
            v = cx.call(self.replacer, holder, &[key, v])?;
        }
        if let V::Obj(Obj {
            kind: Kind::Boxed(p),
            ..
        }) = v
        {
            v = p.get();
        }
        match v {
            V::Big(_) => return cx.type_error("Do not know how to serialize a BigInt"),
            V::Undef | V::Empty | V::Sym(_) | V::Cell(_) => return Ok(false),
            V::Null => out.str("null"),
            V::Bool(b) => out.str(if b { "true" } else { "false" }),
            V::Num(n) => out.str(&if n.is_finite() {
                text::number(n)
            } else {
                "null".into()
            }),
            V::Str(s) => quote(s, out),
            V::Obj(o) if o.func().is_some() => return Ok(false),
            V::Obj(o) => {
                if self.stack.iter().any(|s| std::ptr::eq(*s, o)) {
                    return cx.type_error("Converting circular structure to JSON");
                }
                self.stack.push(o);
                let line = |n: usize| {
                    if self.gap.is_empty() {
                        String::new()
                    } else {
                        format!("\n{}", self.gap.repeat(n))
                    }
                };
                let (inner, outer) = (line(self.stack.len()), line(self.stack.len() - 1));
                let mut any = false;
                if array_api::is_array(o) {
                    out.str("[");
                    for (i, x) in cx.array_like(v)?.into_iter().enumerate() {
                        if i > 0 {
                            out.str(",");
                        }
                        out.str(&inner);
                        any = true;
                        if !self.value(cx, v, V::Num(i as f64), x, out)? {
                            out.str("null");
                        }
                    }
                    if any {
                        out.str(&outer);
                    }
                    out.str("]");
                } else {
                    out.str("{");
                    let keys = match &self.only {
                        Some(k) => k.clone(),
                        None => cx.enum_keys(o)?,
                    };
                    for a in keys {
                        let x = cx.get_atom(v, a)?;
                        let mut one = Builder::default();
                        let key = cx.atom_value(a);
                        if self.value(cx, v, key, x, &mut one)? {
                            if any {
                                out.str(",");
                            }
                            any = true;
                            out.str(&inner);
                            quote(cx.to_js(key)?, out);
                            out.str(if self.gap.is_empty() { ":" } else { ": " });
                            out.js(&JsStr::new(one.finish()));
                        }
                    }
                    if any {
                        out.str(&outer);
                    }
                    out.str("}");
                }
                self.stack.pop();
            }
        }
        Ok(true)
    }
}

pub fn json_text<'g>(cx: Cx<'g>, args: &[V<'g>]) -> R<'g> {
    let gap = match arg(args, 2) {
        V::Num(n) => " ".repeat(n.clamp(0.0, 10.0) as usize),
        V::Str(s) => s.utf8().chars().take(10).collect(),
        _ => String::new(),
    };
    let (mut replacer, mut only) = (V::Undef, None);
    match arg(args, 1) {
        r if cx.type_of(r) == "function" => replacer = r,
        V::Obj(o) if o.array().is_some() => {
            only = Some(
                cx.list(V::Obj(o))?
                    .into_iter()
                    .map(|k| cx.to_key(k))
                    .collect::<Result<_, _>>()?,
            );
        }
        _ => {}
    }
    let mut w = Writer {
        replacer,
        only,
        gap: &gap,
        stack: Vec::new(),
    };
    let mut out = Builder::default();
    Ok(
        if w.value(cx, V::Undef, cx.str(""), arg(args, 0), &mut out)? {
            cx.text(out.finish())
        } else {
            V::Undef
        },
    )
}

static JSON: List = methods! {
    "parse" 2 |cx, _, args| {
        let s = cx.to_string(arg(args, 0))?;
        json_parse(cx, &s)
    };
    "stringify" 3 |cx, _, args| json_text(cx, args);
};

static ENCODER: List = methods! {
    "encode" 1 |cx, _, args| {
        let b = cx.to_string(arg(args, 0))?.into_bytes();
        Ok(cx.bytes(b))
    };
};

fn make_error<'g>(cx: Cx<'g>, p: P, args: &[V<'g>]) -> R<'g> {
    let o = cx.alloc_new(p, Kind::Error)?;
    if !matches!(arg(args, 0), V::Undef) {
        let m = V::Str(cx.to_js(arg(args, 0))?);
        cx.define(o, cx.names.message, m, HIDDEN);
    }
    if let V::Obj(options) = arg(args, 1) {
        let cause = cx.atom("cause");
        if cx.has(options, cause)? {
            cx.define(o, cause, cx.get_atom(V::Obj(options), cause)?, HIDDEN);
        }
    }
    Ok(V::Obj(o))
}

fn make_table<'g>(cx: Cx<'g>, p: P, args: &[V<'g>]) -> R<'g> {
    let map = matches!(p, P::Map | P::WeakMap);
    let kind = match p {
        P::Map => Kind::Map(Box::default()),
        P::Set => Kind::Set(Box::default()),
        _ => Kind::Weak(Box::default()),
    };
    let o = cx.alloc_new(p, kind)?;
    if !arg(args, 0).nullish() {
        let mut it = cx.iter(arg(args, 0))?;
        while let Some(e) = cx.step(&mut it)? {
            let (k, v) = if map {
                (cx.index(e, V::Num(0.0))?, cx.index(e, V::Num(1.0))?)
            } else {
                (e, e)
            };
            match &o.kind {
                Kind::Weak(_) => drop(weak_set(cx, V::Obj(o), k, v)?),
                Kind::Map(t) | Kind::Set(t) => t.borrow_mut().set(k, v),
                _ => {}
            }
        }
    }
    Ok(V::Obj(o))
}

pub(crate) fn install<'g>(cx: Cx<'g>) {
    let f = cx.names.name;
    cx.add_methods(cx.proto(P::Object), OBJECT);
    object_api::install(cx);
    cx.add_methods(cx.proto(P::Function), FUNCTION);
    // What a function shows that has lost its own.
    cx.define(cx.proto(P::Function), cx.names.name, cx.str(""), C);
    cx.define(cx.proto(P::Function), cx.names.length, V::Num(0.0), C);
    cx.add_methods(cx.proto(P::Array), ARRAY);
    cx.add_methods(cx.proto(P::String), STRING);
    cx.add_methods(cx.proto(P::Number), NUMBER);
    cx.add_methods(cx.proto(P::Boolean), BOOLEAN);
    cx.add_methods(cx.proto(P::Symbol), SYMBOL);
    cx.add_methods(cx.proto(P::Error), ERROR);
    cx.add_methods(cx.proto(P::Map), MAP);
    cx.add_methods(cx.proto(P::Set), SET);
    cx.add_methods(cx.proto(P::WeakMap), WEAK);
    cx.add_methods(cx.proto(P::WeakSet), WEAK);
    crate::promise_api::install_prototype(cx);
    cx.add_methods(cx.proto(P::Iterator), ITERATOR);
    cx.add_methods(cx.proto(P::Generator), GENERATOR);
    cx.add_methods(cx.proto(P::AsyncGenerator), GENERATOR);
    for p in [P::Map, P::Set] {
        cx.define_acc(
            cx.proto(p),
            cx.atom("size"),
            Some(cx.func(&SIZE, &[])),
            None,
            C,
        );
    }

    cx.add_class(
        ctor!("Object" 1 |cx, args| match arg(args, 0) {
            v @ V::Obj(_) => Ok(v),
            v if v.nullish() => Ok(V::Obj(cx.alloc_new(P::Object, Kind::Plain)?)),
            v => { let p = cx.base(v, String::new)?; Ok(V::Obj(cx.alloc_with(p, Kind::Boxed(Slot::of(v))))) }
        }),
        P::Object,
        OBJECT_STATIC,
    );
    cx.add_class(
        ctor!("Function" 1 |cx, args| {
            // The one use in packages: how they ask for the global object.
            static GLOBAL: FnInfo = FnInfo::new("anonymous", |cx, _, _, _| Ok(V::Obj(cx.global())), 0, FnKind::Function);
            if let [V::Str(code)] = args
                && code.utf8().trim().trim_end_matches(';') == "return this"
            {
                return Ok(cx.func(&GLOBAL, &[]));
            }
            cx.type_error("compiled pages have no Function constructor")
        }),
        P::Function,
        &[],
    );
    cx.add_class(ctor!("Array" 1 |cx, args| {
        let items = match args {
            [V::Num(n)] if *n >= 0.0 && n.fract() == 0.0 && *n < 67_108_864.0 => vec![V::Empty; *n as usize],
            [V::Num(_)] => return cx.range_error("Invalid array length"),
            a => a.to_vec(),
        };
        Ok(V::Obj(cx.alloc_new(P::Array, Kind::Array(items.into()))?))
    }), P::Array, statics! {
        "isArray" 1 |_cx, _, args| boolean(arg(args, 0).obj().is_some_and(array_api::is_array));
        "of" 0 |cx, this, args| array_api::of_class(cx, this, args.to_vec());
        "from" 1 |cx, this, args| {
            let from = arg(args, 0);
            if from.nullish() {
                return cx.type_error("Array.from needs a value");
            }
            let iterable = match from {
                V::Str(_) => true,
                V::Obj(_) => !cx.get_atom(from, cx.names.iterator)?.nullish(),
                _ => false,
            };
            let mut list = if iterable { cx.list(from)? } else { cx.array_like(from)? };
            if !arg(args, 1).nullish() {
                for (i, x) in list.iter_mut().enumerate() {
                    *x = cx.call(args[1], arg(args, 2), &[*x, V::Num(i as f64)])?;
                }
            }
            array_api::of_class(cx, this, list)
        };
    });
    cx.add_class(ctor!("String" 1 |cx, args| {
        let s = match args.first() {
            None => cx.str(""),
            Some(V::Sym(a)) => cx.str(&cx.atom_name(*a)),
            Some(v) => V::Str(cx.to_js(*v)?),
        };
        if cx.new_target.get().nullish() { Ok(s) } else { Ok(V::Obj(cx.alloc_new(P::String, Kind::Boxed(Slot::of(s)))?)) }
    }), P::String, statics! {
        "fromCharCode" 1 |cx, _, args| {
            let mut out = Builder::default();
            for a in args {
                out.units(&[crate::ops::to_u32(cx.to_num(*a)?) as u16]);
            }
            Ok(cx.text(out.finish()))
        };
        "fromCodePoint" 1 |cx, _, args| {
            let mut out = Builder::default();
            for a in args {
                let n = cx.to_num(*a)?;
                if !(0.0..=1_114_111.0).contains(&n) || n.fract() != 0.0 {
                    return cx.range_error("Invalid code point");
                }
                // Half of a surrogate pair is a code point too.
                match char::from_u32(n as u32) {
                    Some(c) => out.str(c.encode_utf8(&mut [0; 4])),
                    None => out.units(&[n as u16]),
                }
            }
            Ok(cx.text(out.finish()))
        };
        "raw" 1 |cx, _, args| {
            let raw = cx.get_named(arg(args, 0), "raw")?;
            let mut all = Vec::new();
            for (i, s) in cx.array_like(raw)?.into_iter().enumerate() {
                if i > 0 {
                    all.extend(args.get(i).copied());
                }
                all.push(s);
            }
            cx.concat(&all)
        };
    });
    let number = cx.add_class(ctor!("Number" 1 |cx, args| {
        let n = match args.first() {
            None => 0.0,
            Some(v) => match cx.numeric(*v)? {
                V::Big(b) => crate::bigint::to_f64(&b.n),
                v => cx.to_num(v)?,
            },
        };
        let n = V::Num(n);
        if cx.new_target.get().nullish() { Ok(n) } else { Ok(V::Obj(cx.alloc_new(P::Number, Kind::Boxed(Slot::of(n)))?)) }
    }), P::Number, NUMBER_STATIC);
    for (n, v) in [
        ("MAX_SAFE_INTEGER", 9_007_199_254_740_991.0),
        ("MIN_SAFE_INTEGER", -9_007_199_254_740_991.0),
        ("EPSILON", f64::EPSILON),
        ("MAX_VALUE", f64::MAX),
        ("MIN_VALUE", 5e-324),
        ("POSITIVE_INFINITY", f64::INFINITY),
        ("NEGATIVE_INFINITY", f64::NEG_INFINITY),
        ("NaN", f64::NAN),
    ] {
        cx.define(number, cx.atom(n), V::Num(v), 0);
    }
    cx.add_class(
        ctor!("Boolean" 1 |cx, args| {
            let b = V::Bool(arg(args, 0).truthy());
            if cx.new_target.get().nullish() {
                Ok(b)
            } else {
                Ok(V::Obj(cx.alloc_new(P::Boolean, Kind::Boxed(Slot::of(b)))?))
            }
        }),
        P::Boolean,
        &[],
    );
    let symbol = cx.add_class(
        ctor!("Symbol" 0 |cx, args| {
            let name = if args.is_empty() { String::new() } else { cx.to_string(args[0])? };
            Ok(V::Sym(cx.symbol(name, false)))
        }),
        P::Symbol,
        SYMBOL_STATIC,
    );
    for (n, a) in [
        ("iterator", cx.names.iterator),
        ("asyncIterator", cx.names.async_iterator),
        ("toStringTag", cx.names.to_string_tag),
        ("hasInstance", cx.names.has_instance),
        ("toPrimitive", cx.names.to_primitive),
        ("species", cx.names.species),
        ("match", cx.names.match_),
        ("matchAll", cx.names.match_all),
        ("replace", cx.names.replace),
        ("search", cx.names.search),
        ("split", cx.names.split),
        ("unscopables", cx.names.unscopables),
    ] {
        cx.define(symbol, cx.atom(n), V::Sym(a), 0);
    }
    let error = cx.add_class(
        ctor!("Error" 1 |cx, args| make_error(cx, P::Error, args)),
        P::Error,
        &[],
    );
    cx.add_class(
        ctor!("TypeError" 1 |cx, args| make_error(cx, P::TypeError, args)),
        P::TypeError,
        &[],
    );
    cx.add_class(
        ctor!("RangeError" 1 |cx, args| make_error(cx, P::RangeError, args)),
        P::RangeError,
        &[],
    );
    cx.add_class(
        ctor!("ReferenceError" 1 |cx, args| make_error(cx, P::ReferenceError, args)),
        P::ReferenceError,
        &[],
    );
    cx.add_class(
        ctor!("SyntaxError" 1 |cx, args| make_error(cx, P::SyntaxError, args)),
        P::SyntaxError,
        &[],
    );
    cx.define(cx.proto(P::Error), cx.names.message, cx.str(""), HIDDEN);
    for (p, name) in [
        (P::Error, "Error"),
        (P::TypeError, "TypeError"),
        (P::RangeError, "RangeError"),
        (P::ReferenceError, "ReferenceError"),
        (P::SyntaxError, "SyntaxError"),
    ] {
        if p != P::Error {
            cx.set_proto(cx.proto(p), Some(cx.proto(P::Error)));
        }
        cx.define(cx.proto(p), f, cx.str(name), HIDDEN);
    }
    // Kinds of errors nothing here throws.
    cx.set_global("EvalError", V::Obj(error));
    cx.set_global("URIError", V::Obj(error));
    cx.add_class(
        ctor!("Map" 0 |cx, args| make_table(cx, P::Map, args)),
        P::Map,
        &[],
    );
    cx.add_class(
        ctor!("Set" 0 |cx, args| make_table(cx, P::Set, args)),
        P::Set,
        &[],
    );
    cx.add_class(
        ctor!("WeakMap" 0 |cx, args| make_table(cx, P::WeakMap, args)),
        P::WeakMap,
        &[],
    );
    cx.add_class(
        ctor!("WeakSet" 0 |cx, args| make_table(cx, P::WeakSet, args)),
        P::WeakSet,
        &[],
    );
    crate::promise_api::install(cx);
    crate::regexp_api::install(cx);
    cx.install_date();
    cx.install_bigint();
    crate::proxy::install(cx);
    array_api::install(cx);
    cx.install_buffers();
    cx.install_weak();
    cx.install_iterator();
    static TEXT_ENCODER: FnInfo = FnInfo::new(
        "TextEncoder",
        |cx, _, _, _| {
            let o = cx.object();
            cx.add_methods(o, ENCODER);
            Ok(V::Obj(o))
        },
        0,
        FnKind::Ctor,
    );
    cx.set_global("TextEncoder", cx.func(&TEXT_ENCODER, &[]));

    for (name, list) in [
        ("Math", MATH),
        ("JSON", JSON),
        ("Reflect", REFLECT),
        ("console", CONSOLE),
    ] {
        let o = cx.object();
        cx.add_methods(o, list);
        cx.set_global(name, V::Obj(o));
        if name == "Math" {
            use std::f64::consts::{E, FRAC_1_SQRT_2, LN_2, LN_10, LOG2_E, LOG10_E, PI, SQRT_2};
            for (name, value) in [
                ("PI", PI),
                ("E", E),
                ("LN2", LN_2),
                ("LN10", LN_10),
                ("LOG2E", LOG2_E),
                ("LOG10E", LOG10_E),
                ("SQRT1_2", FRAC_1_SQRT_2),
                ("SQRT2", SQRT_2),
            ] {
                cx.define(o, cx.atom(name), V::Num(value), 0);
            }
        }
    }
    cx.add_methods(cx.global(), GLOBALS);
    cx.set_global("globalThis", V::Obj(cx.global()));
    cx.set_global("undefined", V::Undef);
    cx.set_global("NaN", V::Num(f64::NAN));
    cx.set_global("Infinity", V::Num(f64::INFINITY));
    // Last: it adds to what is made above.
    cx.install_newer();
}
