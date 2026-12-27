//! The built-ins of the language that the scripts of Krate sites use.

use crate::items::Items;
use crate::slot::Slot;
use crate::co::In;
use crate::object_api::{self, to_object};
use crate::regexp_api;
use crate::replace::What;
use crate::array_api;
pub use crate::json::{json_parse, json_text};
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
            let method = self.func(f, &[]);
            if a.is_symbol() {
                self.name_function(method, self.str(&format!("[Symbol.{}]", &f.name[2..])));
            }
            self.define(o, a, method, HIDDEN);
        }
    }

    pub fn set_global(&'g self, name: &str, v: V<'g>) {
        self.define(self.global(), self.atom(name), v, HIDDEN);
    }

    pub(crate) fn add_species(&'g self, ctor: &'g Obj<'g>) {
        let get = self.func(&crate::array_api::SPECIES, &[]);
        self.define_acc(ctor, self.names.species, Some(get), None, C);
    }

    /// A global constructor whose instances have the prototype `p`.
    pub fn add_class(&'g self, info: &'static FnInfo, p: P, statics: List) -> &'g Obj<'g> {
        let f = self.func(info, &[]);
        let proto = self.proto(p);
        if let V::Obj(o) = f {
            self.add(o, self.names.prototype, V::Obj(proto), 0);
            self.define(proto, self.names.constructor, f, HIDDEN);
            self.add_methods(o, statics);
            if matches!(p, P::Map | P::Set | P::ArrayBuffer) {
                self.add_species(o);
            }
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
            v if v.nullish() => self.type_error("Array method called on null or undefined"),
            v => self.elements(V::Obj(to_object(self, v)?)),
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
            return self.writing(V::Obj(to_object(self, this)?), f);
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

    pub(crate) fn descriptor(&'g self, p: Prop<'g>) -> V<'g> {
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

    fn define_element(&'g self, o: &'g Obj<'g>, i: usize, d: V<'g>) -> R<'g, bool> {
        let Kind::Typed(view) = &o.kind else { unreachable!() };
        let V::Obj(desc) = d else { return self.type_error("Property description must be an object"); };
        let prop = self.read_descriptor(desc)?;
        if matches!(prop, Prop::Acc(..)) {
            if self.has(desc, self.names.value)? || self.has(desc, self.atom("writable"))? {
                return self.type_error("Invalid property descriptor");
            }
            return Ok(false);
        }
        if i >= view.live_len() { return Ok(false); }
        if view.immutable() {
            if prop.flags() & (W | C) != 0 || (prop.flags() & E == 0 && self.has(desc, self.atom("enumerable"))?) {
                return Ok(false);
            }
            if let Prop::Data(value, _) = prop && self.has(desc, self.names.value)? {
                return Ok(view.get(self, i).is_some_and(|x| x.same_value(value)));
            }
            return Ok(true);
        }
        for (name, bit) in [("enumerable", E), ("configurable", C), ("writable", W)] {
            if prop.flags() & bit == 0 && self.has(desc, self.atom(name))? {
                return Ok(false);
            }
        }
        if let Prop::Data(value, _) = prop && self.has(desc, self.names.value)? {
            view.set(self, i, value)?;
        }
        Ok(true)
    }

    pub(crate) fn define_from(&'g self, o: &'g Obj<'g>, a: Atom, d: V<'g>) -> R<'g, ()> {
        if self.define_result(o, a, d)? { return Ok(()); }
        self.type_error(&format!("Cannot define property {}", self.atom_name(a)))
    }

    /// A refusal is distinct from an exception thrown by a trap or descriptor getter.
    pub(crate) fn define_result(&'g self, o: &'g Obj<'g>, a: Atom, d: V<'g>) -> R<'g, bool> {
        let V::Obj(d) = d else {
            return self.type_error("Property description must be an object");
        };
        if matches!(o.kind, Kind::Typed(_)) && let Some(i) = self.typed_index(a) {
            return self.define_element(o, i, V::Obj(d));
        }
        if let Some((target, trap)) = self.trap(o, "defineProperty")? {
            let Some((handler, trap)) = trap else {
                return self.define_result(target, a, V::Obj(d));
            };
            let key = self.atom_value(a);
            let ok = self.call(trap, handler, &[V::Obj(target), key, V::Obj(d)])?;
            if !ok.truthy() {
                return Ok(false);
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
            return Ok(true);
        }
        let old = self.own(o, a)?;
        let new = self.read_descriptor(d)?;
        if old.is_none() && o.fixed() {
            return Ok(false);
        }
        if let Some(previous) = old && previous.flags() & C == 0 {
            let present = |name| self.has(d, self.atom(name));
            if new.flags() & C != 0 || (present("enumerable")? && (new.flags() ^ previous.flags()) & E != 0) {
                return Ok(false);
            }
            match (previous, new) {
                (Prop::Data(..), Prop::Acc(..)) => return Ok(false),
                (Prop::Acc(..), Prop::Data(..)) => return Ok(!present("value")? && !present("writable")?),
                (Prop::Acc(g, s, _), Prop::Acc(get, set, _)) => {
                    return Ok((!present("get")? || g.same_value(get)) && (!present("set")? || s.same_value(set)));
                }
                (Prop::Data(value, flags), Prop::Data(next, _)) if flags & W == 0 => {
                    return Ok(new.flags() & W == 0 && (!present("value")? || value.same_value(next)));
                }
                _ => {}
            }
        }
        // What the description does not say stays as it was.
        let mut flags = new.flags();
        for (name, bit) in [("enumerable", E), ("configurable", C), ("writable", W)] {
            if !self.has(d, self.atom(name))? {
                flags = flags & !bit | old.as_ref().map_or(0, |o| o.flags() & bit);
            }
        }
        if let (Some(Prop::Acc(g, s, _)), Prop::Data(..)) = (old, new)
            && !self.has(d, self.atom("value"))?
            && !self.has(d, self.atom("writable"))?
        {
            self.define_acc(o, a, Some(g), Some(s), flags);
            return Ok(true);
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
        Ok(true)
    }
}

fn arg_obj<'g>(cx: Cx<'g>, args: &[V<'g>], i: usize) -> R<'g, &'g Obj<'g>> {
    match arg(args, i) {
        V::Obj(o) => Ok(o),
        v => cx.type_error(&format!("{} is not an object", cx.show(v))),
    }
}

// A borrowed array method snapshots length only. Empty slots let present()
// read the original receiver in callback order, including inherited indices.
fn callback_input<'g>(cx: Cx<'g>, this: V<'g>, callback: V<'g>) -> R<'g, (V<'g>, &'g Items<'g>, V<'g>)> {
    let o = to_object(cx, this)?;
    let target = V::Obj(o);
    if let Some(items) = o.array() {
        return Ok((target, items, function(cx, callback)?));
    }
    let length = array_length(cx, target)?;
    let f = function(cx, callback)?;
    if length > 1 << 26 {
        return cx.range_error("Invalid array length");
    }
    let slots = Items::default();
    slots.resize(length, V::Empty);
    let list = cx.items(slots);
    Ok((target, list.array().expect("array storage"), f))
}

/// A method of `loops` with a function that is a value.
macro_rules! called {
    ($cx:ident, $this:ident, $args:ident, $method:ident) => {{
        let ($this, l, f) = callback_input($cx, $this, arg($args, 0))?;
        let own = arg($args, 1);
        $cx.$method($this, l, |x, i| $cx.call(f, own, &[x, i, $this]))
    }};
}

pub(crate) static RESTRICTED: FnInfo = FnInfo::new("", |cx, _, _, _| {
    cx.type_error("Restricted function property")
}, 0, FnKind::Arrow);

pub(crate) static ARG_VALUES: FnInfo = FnInfo::new("values", |cx, _, this, _| {
    iterate(cx, this, 1)
}, 0, FnKind::Arrow);

static ARRAY: List = methods! {
    "push" 1 |cx, this, args| {
        let o = to_object(cx, this)?;
        if let Some(items) = o.array() && !o.fixed() {
            items.extend(args);
            return num(items.len() as f64);
        }
        let target = V::Obj(o);
        let len = array_length(cx, target)?;
        if len + args.len() > 9007199254740991 {
            return cx.type_error("Invalid array length");
        }
        for (i, value) in args.iter().enumerate() {
            cx.set_atom(target, cx.index_atom(len + i), *value)?;
        }
        let length = V::Num((len + args.len()) as f64);
        cx.set_atom(target, cx.names.length, length)?;
        Ok(length)
    };
    "pop" 0 |cx, this, _| {
        let o = to_object(cx, this)?;
        let target = V::Obj(o);
        let len = array_length(cx, target)?;
        let n = len.saturating_sub(1);
        let result = if len == 0 {
            V::Undef
        } else {
            let key = cx.index_atom(n);
            let value = cx.get_atom(target, key)?;
            if !cx.delete(o, key)? { return cx.type_error("Cannot delete last element"); }
            value
        };
        cx.set_atom(target, cx.names.length, V::Num(n as f64))?;
        Ok(result)
    };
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
        let first = V::Obj(to_object(cx, this)?);
        let result = array_api::made(cx, first, Items::default())?;
        let Some(o) = result.obj() else { return cx.type_error("Expected concat result object"); };
        let mut at = 0;
        for value in std::iter::once(first).chain(args.iter().copied()) {
            let spread = match value {
                V::Obj(item) => match cx.get_atom(value, cx.names.spreadable)? {
                    V::Undef => array_api::is_array(item),
                    flag => flag.truthy(),
                },
                _ => false,
            };
            let len = if spread { array_length(cx, value)? } else { 1 };
            if at + len > 9007199254740991 { return cx.type_error("Invalid concat length"); }
            if at + len > 1 << 26 { return cx.range_error("Invalid array length"); }
            if spread && let Some(items) = value.obj().and_then(|v| v.array())
                && let Some(out) = o.array() && !o.fixed() && out.len() == at
                && !std::ptr::eq(out, items) && items.len() == len
                && items.borrow().iter().all(|slot| !matches!(slot.get(), V::Empty))
            {
                out.extend_from(items);
                at += len;
                continue;
            }
            for i in 0..len {
                let x = if spread {
                    let key = cx.index_atom(i);
                    if !cx.has(value.obj().expect("spreadable object"), key)? { continue; }
                    cx.get_atom(value, key)?
                } else { value };
                if let Some(items) = o.array() && items.len() == at + i && !o.fixed() {
                    items.push(x);
                } else {
                    let d = cx.descriptor(Prop::Data(x, DEFAULT));
                    cx.define_from(o, cx.index_atom(at + i), d)?;
                }
            }
            at += len;
        }
        cx.set_atom(result, cx.names.length, V::Num(at as f64))?;
        Ok(result)
    };
    "map" 1 |cx, this, args| called!(cx, this, args, map_of);
    "filter" 1 |cx, this, args| called!(cx, this, args, filter_of);
    "forEach" 1 |cx, this, args| called!(cx, this, args, each_of);
    "some" 1 |cx, this, args| called!(cx, this, args, some_of);
    "every" 1 |cx, this, args| called!(cx, this, args, every_of);
    "find" 1 |cx, this, args| find_first(cx, this, args).map(|r| r.1);
    "findIndex" 1 |cx, this, args| find_first(cx, this, args).map(|r| V::Num(r.0));
    "findLastIndex" 1 |cx, this, args| find_last(cx, this, args).map(|r| V::Num(r.0));
    "findLast" 1 |cx, this, args| find_last(cx, this, args).map(|r| r.1);
    "indexOf" 1 |cx, this, args| array_search(cx, this, "indexOf", args);
    "lastIndexOf" 1 |cx, this, args| array_search(cx, this, "lastIndexOf", args);
    "includes" 1 |cx, this, args| array_search(cx, this, "includes", args);
    "join" 1 |cx, this, args| {
        let this = V::Obj(to_object(cx, this)?);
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
    "reverse" 0 |cx, this, _| {
        let o = to_object(cx, this)?;
        let target = V::Obj(o);
        let len = array_length(cx, target)?;
        for low in 0..len / 2 {
            let high = len - 1 - low;
            if let Some(items) = o.array() && !o.fixed()
                && let (Some(a), Some(b)) = (items.there(low), items.there(high))
            {
                items.set(low, b);
                items.set(high, a);
                continue;
            }
            let (a, b) = (cx.index_atom(low), cx.index_atom(high));
            let left = if cx.has(o, a)? { Some(cx.get_atom(target, a)?) } else { None };
            let right = if cx.has(o, b)? { Some(cx.get_atom(target, b)?) } else { None };
            if let Some(v) = right { cx.set_atom(target, a, v)?; }
            else if left.is_some() && !cx.delete(o, a)? { return cx.type_error("Cannot delete element"); }
            if let Some(v) = left { cx.set_atom(target, b, v)?; }
            else if right.is_some() && !cx.delete(o, b)? { return cx.type_error("Cannot delete element"); }
        }
        Ok(target)
    };
    "sort" 1 |cx, this, args| sort_indexed(cx, this, arg(args, 0), false);
    "toSorted" 1 |cx, this, args| sort_indexed(cx, this, arg(args, 0), true);
    "reduce" 1 |cx, this, args| reduce(cx, this, args, false);
    "reduceRight" 1 |cx, this, args| reduce(cx, this, args, true);
    "toReversed" 0 |cx, this, _| {
        let o = V::Obj(to_object(cx, this)?);
        let n = cx.to_num(cx.get_atom(o, cx.names.length)?)? as usize;
        if n > 16_777_216 {
            return cx.range_error("Invalid array length");
        }
        let mut list = Vec::with_capacity(n);
        for i in (0..n).rev() {
            list.push(cx.index(o, V::Num(i as f64))?);
        }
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
    "copyWithin" 2 |cx, this, args| {
        let this = V::Obj(to_object(cx, this)?);
        cx.writing(this, |a| {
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
        })
    };
    "toLocaleString" 0 |cx, this, _| {
        let mut out = Builder::default();
        let target = V::Obj(to_object(cx, this)?);
        for i in 0..array_length(cx, target)? {
            let v = cx.get_atom(target, cx.index_atom(i))?;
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
    "fill" 1 |cx, this, args| {
        let o = to_object(cx, this)?;
        let target = V::Obj(o);
        let len = cx.to_num(cx.get_atom(target, cx.names.length)?)?.clamp(0.0, 9007199254740991.0) as usize;
        let from = cx.relative(arg(args, 1), len, 0)?;
        let to = cx.relative(arg(args, 2), len, len)?;
        for i in from..to {
            cx.set_index(target, V::Num(i as f64), arg(args, 0))?;
        }
        Ok(target)
    };
    "at" 1 |cx, this, args| {
        let a = cx.elements(this)?;
        let len = a.len() as f64;
        let n = cx.to_num(arg(args, 0))?.trunc();
        let i = if n < 0.0 { len + n } else { n };
        Ok(if i < 0.0 { V::Undef } else { a.get(i as usize).unwrap_or_default().solid() })
    };
    "flat" 0 |cx, this, args| {
        let source = V::Obj(to_object(cx, this)?);
        let len = array_length(cx, source)?;
        let depth = if args.is_empty() { 1.0 } else { cx.to_num(args[0])? };
        let out = array_api::made(cx, source, Items::default())?;
        flatten(cx, source, len, depth, out, &mut 0, None)?;
        Ok(out)
    };
    "flatMap" 1 |cx, this, args| {
        let source = V::Obj(to_object(cx, this)?);
        let len = array_length(cx, source)?;
        let mapper = function(cx, arg(args, 0))?;
        let out = array_api::made(cx, source, Items::default())?;
        flatten(cx, source, len, 1.0, out, &mut 0, Some((mapper, arg(args, 1))))?;
        Ok(out)
    };
    "keys" 0 |cx, this, _| iterate(cx, this, 0);
    "values" 0 |cx, this, _| iterate(cx, this, 1);
    "entries" 0 |cx, this, _| iterate(cx, this, 2);
    "@@iterator" 0 |cx, this, _| iterate(cx, this, 1);
};

fn array_length<'g>(cx: Cx<'g>, target: V<'g>) -> R<'g, usize> {
    let n = cx.to_num(cx.get_atom(target, cx.names.length)?)?;
    Ok(n.clamp(0.0, 9007199254740991.0) as usize)
}

fn array_search<'g>(cx: Cx<'g>, this: V<'g>, name: &str, args: &[V<'g>]) -> R<'g> {
    let o = to_object(cx, this)?;
    let len = array_length(cx, V::Obj(o))?;
    search_items(cx, len, name, args, |i, includes| {
        if let Some(value) = o.array().and_then(|a| a.there(i)) {
            return Ok(Some(value));
        }
        let key = cx.index_atom(i);
        if !includes && !cx.has(o, key)? { return Ok(None); }
        cx.get_atom(V::Obj(o), key).map(Some)
    })
}

/// Search in iteration order, without borrowing elements across argument or getter calls.
pub(crate) fn search_items<'g>(
    cx: Cx<'g>, len: usize, name: &str, args: &[V<'g>],
    mut read: impl FnMut(usize, bool) -> R<'g, Option<V<'g>>>,
) -> R<'g> {
    let includes = name == "includes";
    let missing = if includes { V::Bool(false) } else { V::Num(-1.0) };
    if len == 0 { return Ok(missing); }
    let reverse = name == "lastIndexOf";
    let start = if reverse {
        let n = if args.len() < 2 { len as f64 - 1.0 } else { cx.to_num(args[1])? };
        let n = if n.is_nan() { 0.0 } else { n.trunc() };
        let at = if n < 0.0 { len as f64 + n } else { n.min(len as f64 - 1.0) };
        if at < 0.0 { return Ok(missing); }
        len - 1 - at as usize
    } else {
        cx.relative(arg(args, 1), len, 0)?
    };
    let needle = arg(args, 0);
    for step in start..len {
        let i = if reverse { len - 1 - step } else { step };
        let value = read(i, includes)?;
        if includes && value.unwrap_or_default().same_value_zero(needle) { return Ok(V::Bool(true)); }
        if !includes && value.is_some_and(|x| x.strict_eq(needle)) { return Ok(V::Num(i as f64)); }
    }
    Ok(missing)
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
    let this = V::Obj(to_object(cx, this)?);
    let n = array_length(cx, this)?;
    function(cx, arg(args, 0))?;
    for i in (0..n).rev() {
        let x = cx.get_atom(this, cx.index_atom(i))?;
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
    let (l, f) = (cx.elements(this)?, function(cx, arg(args, 0))?);
    let found = cx.first_of(this, l, |x, i| cx.call(f, arg(args, 1), &[x, i, this]))?;
    Ok(found.map_or((-1.0, V::Undef), |r| (r.0 as f64, r.1)))
}

/// What is to be called, which is looked at before the elements are.
fn function<'g>(cx: Cx<'g>, f: V<'g>) -> R<'g> {
    if cx.type_of(f) == "function" {
        return Ok(f);
    }
    let what = cx.show(f);
    cx.type_error(&format!("{what} is not a function"))
}

/// Whether a function is the method of all arrays with this name.
pub(crate) fn is_of_arrays(f: &'static FnInfo, name: &str) -> bool {
    ARRAY.as_ptr_range().contains(&std::ptr::from_ref(f)) && f.name == name
}

fn reduce<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], right: bool) -> R<'g> {
    let (this, a, f) = callback_input(cx, this, arg(args, 0))?;
    if !right {
        return cx.reduce_on(this, a, args.get(1).copied(), |v, x, i| cx.call(f, V::Undef, &[v, x, i, this]));
    }
    let mut now = args.get(1).copied();
    for i in (0..a.len()).rev() {
        // Holes are skipped, and the array may shrink while it is read.
        let Some(x) = cx.present(this, a, i)? else { continue };
        now = Some(match now {
            Some(v) => cx.call(f, V::Undef, &[v, x, V::Num(i as f64), this])?,
            None => x,
        });
    }
    match now {
        Some(v) => Ok(v),
        None => cx.type_error("Reduce of empty array with no initial value"),
    }
}

fn flatten<'g>(
    cx: Cx<'g>, source: V<'g>, len: usize, depth: f64, out: V<'g>, at: &mut usize,
    mapper: Option<(V<'g>, V<'g>)>,
) -> R<'g, ()> {
    cx.check_stack()?;
    let input = source.obj().expect("flatten source object");
    let target = out.obj().expect("flatten target object");
    for i in 0..len {
        let key = cx.index_atom(i);
        if !cx.has(input, key)? {
            continue;
        }
        let mut x = cx.get_atom(source, key)?;
        if let Some((f, receiver)) = mapper {
            x = cx.call(f, receiver, &[x, V::Num(i as f64), source])?;
        }
        if depth >= 1.0 && x.obj().is_some_and(array_api::is_array) {
            flatten(cx, x, array_length(cx, x)?, depth - 1.0, out, at, None)?;
        } else {
            if *at >= 9007199254740991 {
                return cx.type_error("Invalid flattened length");
            }
            if let Some(items) = target.array() && !target.fixed() && items.len() == *at {
                items.push(x);
            } else {
                let d = cx.descriptor(Prop::Data(x, DEFAULT));
                cx.define_from(target, cx.index_atom(*at), d)?;
            }
            *at += 1;
        }
    }
    Ok(())
}

// Read in index order before comparing. Accessors may change later elements.
fn sort_indexed<'g>(cx: Cx<'g>, this: V<'g>, compare: V<'g>, copy: bool) -> R<'g> {
    if !matches!(compare, V::Undef) {
        function(cx, compare)?;
    }
    let o = to_object(cx, this)?;
    let target = V::Obj(o);
    let len = array_length(cx, target)?;
    if len > 1 << 26 {
        return cx.range_error("Invalid array length");
    }
    let mut values = Vec::new();
    for i in 0..len {
        let key = cx.index_atom(i);
        if copy || cx.has(o, key)? {
            values.push(cx.get_atom(target, key)?);
        }
    }
    let sorted = sort(cx, values, compare)?;
    if copy {
        return Ok(cx.array(sorted));
    }
    let count = sorted.len();
    for (i, x) in sorted.into_iter().enumerate() {
        cx.set_atom(target, cx.index_atom(i), x)?;
    }
    for i in count..len {
        if !cx.delete(o, cx.index_atom(i))? {
            return cx.type_error("Cannot delete sorted element");
        }
    }
    Ok(target)
}

fn put_sorted<'g>(a: &Items<'g>, sorted: Vec<V<'g>>) {
    if a.len() == sorted.len() {
        a.take_from(sorted.into());
    } else {
        // What the order added to the array stays behind the sorted part.
        sorted.iter().enumerate().for_each(|(i, v)| _ = a.set(i, *v));
    }
}

impl<'g> Ctx<'g> {
    /// `this.sort(f)` for an array.
    pub fn sort_of(&'g self, this: V<'g>, _: &'g Items<'g>, f: Order<'_, 'g>) -> R<'g> {
        self.writing(this, |a| {
            put_sorted(a, sort_with(self, a.list(), Some(f))?);
            Ok(this)
        })
    }
}

/// A stable merge sort: the order function may throw or be inconsistent.
fn sort<'g>(cx: Cx<'g>, a: Vec<V<'g>>, f: V<'g>) -> R<'g, Vec<V<'g>>> {
    if matches!(f, V::Undef) {
        return sort_with(cx, a, None);
    }
    function(cx, f)?;
    sort_with(cx, a, Some(&mut |x, y| cx.call(f, V::Undef, &[x, y])))
}

/// What is asked about the order of two.
type Order<'o, 'g> = &'o mut dyn FnMut(V<'g>, V<'g>) -> R<'g>;

fn sort_with<'g>(cx: Cx<'g>, mut a: Vec<V<'g>>, f: Option<Order<'_, 'g>>) -> R<'g, Vec<V<'g>>> {
    // `undefined` goes behind all values, and holes behind that; nobody is
    // asked about them.
    let n = a.len();
    let holes = a.iter().filter(|x| matches!(x, V::Empty)).count();
    a.retain(|x| !matches!(x, V::Undef | V::Empty));
    if f.is_none() {
        let mut keyed = Vec::with_capacity(a.len());
        for x in a {
            keyed.push((cx.to_js(x)?, x));
        }
        keyed.sort_by(|x, y| x.0.order(y.0));
        a = keyed.into_iter().map(|x| x.1).collect();
    }
    if let Some(f) = f {
        a = merge_sort(a, |x, y| {
            // The later one first, as V8 asks: it shows when the answers do
            // not fit together, as those of `(a, b) => a > b`.
            let n = f(y, x)?;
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
    mut after: impl FnMut(V<'g>, V<'g>) -> R<'g, bool>,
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
            if !matches!(named, V::Undef) {
                a.push(named);
            }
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
        let s = units(cx, this)?;
        // Past the end is the end, where the empty text still is.
        num(search(s, cx.to_js(arg(args, 0))?, from.min(s.len())).map_or(-1.0, |i| i as f64))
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
    "padStart" 1 |cx, this, args| pad(cx, this, args, true);
    "padEnd" 1 |cx, this, args| pad(cx, this, args, false);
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
        let mut few = [V::Undef; 8];
        few[0] = this;
        if let Some(rest) = few.get_mut(1..=args.len()) {
            rest.copy_from_slice(args);
            return cx.concat(&few[..=args.len()]);
        }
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
            // An empty text has no parts when the pattern matches it.
            if s.is_empty() && limit > 0 {
                let none = r.find(s.view(), 0, false, &mut st);
                cx.matching.replace(st);
                let part = (!none).then(|| cx.str(""));
                return Ok(cx.array(part.into_iter().collect()));
            }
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

fn table<'g>(cx: Cx<'g>, v: V<'g>, map: bool) -> R<'g, &'g RefCell<Table<'g>>> {
    match (v.obj().map(|o| &o.kind), map) {
        (Some(Kind::Map(t)), true) | (Some(Kind::Set(t)), false) => Ok(t),
        _ => cx.type_error("Method called on incompatible receiver"),
    }
}

fn table_iter<'g>(cx: Cx<'g>, this: V<'g>, map: bool, what: u8) -> R<'g> {
    table(cx, this, map)?;
    iterate(cx, this, what)
}
fn weak<'g>(cx: Cx<'g>, v: V<'g>, map: bool) -> R<'g, &'g RefCell<FastMap<HashKey<'g>, V<'g>>>> {
    match (v.obj().map(|o| &o.kind), map) {
        (Some(Kind::Weak(t)), true) | (Some(Kind::WeakSet(t)), false) => Ok(t),
        _ => cx.type_error("Method called on incompatible receiver"),
    }
}

fn get_or_insert<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], weak_key: bool, computed: bool) -> R<'g> {
    let k = match arg(args, 0) {
        V::Num(n) => V::Num(n + 0.0),
        k => k,
    };
    let prior = if weak_key {
        let t = weak(cx, this, true)?;
        if !crate::weak::can_be_weak(cx, k) {
            return cx.type_error("Invalid value used as weak map key");
        }
        t.borrow().get(&HashKey(k)).copied()
    } else {
        table(cx, this, true)?.borrow().get(k)
    };
    let given = arg(args, 1);
    if computed {
        function(cx, given)?;
    }
    if let Some(v) = prior {
        return Ok(v);
    }
    // The callback may mutate this same table. Do not hold a borrow
    // across it, and write its result even if it inserted the key.
    let value = if computed { cx.call(given, V::Undef, &[k])? } else { given };
    if weak_key {
        weak(cx, this, true)?.borrow_mut().insert(HashKey(k), value);
    } else {
        table(cx, this, true)?.borrow_mut().set(k, value);
    }
    Ok(value)
}

fn table_each<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], map: bool) -> R<'g> {
    let t = table(cx, this, map)?;
    function(cx, arg(args, 0))?;
    let (mut pos, mut last) = (0, 0);
    while let Some((k, v)) = { t.borrow().after(&mut pos, &mut last) } {
        cx.call(arg(args, 0), arg(args, 1), &[v, k, this])?;
    }
    Ok(V::Undef)
}

static MAP: List = methods! {
    "getOrInsert" 2 |cx, this, args| get_or_insert(cx, this, args, false, false);
    "getOrInsertComputed" 2 |cx, this, args| get_or_insert(cx, this, args, false, true);
    "get" 1 |cx, this, args| Ok(table(cx, this, true)?.borrow().get(arg(args, 0)).unwrap_or_default());
    "has" 1 |cx, this, args| boolean(table(cx, this, true)?.borrow().has(arg(args, 0)));
    "set" 2 |cx, this, args| {
        table(cx, this, true)?.borrow_mut().set(arg(args, 0), arg(args, 1));
        Ok(this)
    };
    "delete" 1 |cx, this, args| boolean(table(cx, this, true)?.borrow_mut().delete(arg(args, 0)));
    "clear" 0 |cx, this, _| {
        table(cx, this, true)?.borrow_mut().clear();
        Ok(V::Undef)
    };
    "forEach" 1 |cx, this, args| table_each(cx, this, args, true);
    "keys" 0 |cx, this, _| table_iter(cx, this, true, 0);
    "values" 0 |cx, this, _| table_iter(cx, this, true, 1);
    "entries" 0 |cx, this, _| table_iter(cx, this, true, 2);
};
static SET: List = methods! {
    "has" 1 |cx, this, args| boolean(table(cx, this, false)?.borrow().has(arg(args, 0)));
    "add" 1 |cx, this, args| {
        table(cx, this, false)?.borrow_mut().set(arg(args, 0), arg(args, 0));
        Ok(this)
    };
    "delete" 1 |cx, this, args| boolean(table(cx, this, false)?.borrow_mut().delete(arg(args, 0)));
    "clear" 0 |cx, this, _| {
        table(cx, this, false)?.borrow_mut().clear();
        Ok(V::Undef)
    };
    "forEach" 1 |cx, this, args| table_each(cx, this, args, false);
    "values" 0 |cx, this, _| table_iter(cx, this, false, 0);
    "entries" 0 |cx, this, _| table_iter(cx, this, false, 2);
};
static WEAK: List = methods! {
    "getOrInsert" 2 |cx, this, args| get_or_insert(cx, this, args, true, false);
    "getOrInsertComputed" 2 |cx, this, args| get_or_insert(cx, this, args, true, true);
    "get" 1 |cx, this, args| Ok(weak(cx, this, true)?.borrow().get(&HashKey(arg(args, 0))).copied().unwrap_or_default());
    "has" 1 |cx, this, args| boolean(weak(cx, this, true)?.borrow().contains_key(&HashKey(arg(args, 0))));
    "set" 2 |cx, this, args| weak_set(cx, this, arg(args, 0), arg(args, 1), true);

    "delete" 1 |cx, this, args| boolean(weak(cx, this, true)?.borrow_mut().remove(&HashKey(arg(args, 0))).is_some());
};

static WEAK_SET: List = methods! {
    "has" 1 |cx, this, args| boolean(weak(cx, this, false)?.borrow().contains_key(&HashKey(arg(args, 0))));
    "add" 1 |cx, this, args| weak_set(cx, this, arg(args, 0), V::Bool(true), false);
    "delete" 1 |cx, this, args| boolean(weak(cx, this, false)?.borrow_mut().remove(&HashKey(arg(args, 0))).is_some());
};

fn weak_set<'g>(cx: Cx<'g>, this: V<'g>, k: V<'g>, v: V<'g>, map: bool) -> R<'g> {
    if !crate::weak::can_be_weak(cx, k) {
        return cx.type_error("Invalid value used as weak map key");
    }
    weak(cx, this, map)?.borrow_mut().insert(HashKey(k), v);
    Ok(this)
}

fn size<'g>(cx: Cx<'g>, env: &[V<'g>], this: V<'g>, _: &[V<'g>]) -> R<'g> {
    num(table(cx, this, env[0].truthy())?.borrow().len() as f64)
}
static SIZE: FnInfo = FnInfo::new("get size", size, 0, FnKind::Arrow);

static OBJECT: List = methods! {
    "hasOwnProperty" 1 |cx, this, args| {
        let a = cx.property_key(arg(args, 0))?;
        let o = to_object(cx, this)?;
        boolean(cx.has_own(o, a)?)
    };
    "isPrototypeOf" 1 |cx, this, args| {
        let Some(v) = arg(args, 0).obj() else { return boolean(false) };
        let this = V::Obj(to_object(cx, this)?);
        let mut at = cx.prototype_of(v)?;
        while let Some(o) = at {
            if V::Obj(o).strict_eq(this) {
                return boolean(true);
            }
            at = cx.prototype_of(o)?;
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
        // A string has a key for each half of a pair, unlike its iterator.
        V::Str(s) => {
            let list = (0..s.len()).map(|i| s.unit(i).map_or(V::Undef, |u| cx.unit_str(u))).collect();
            match cx.array(list) {
                V::Obj(o) => o,
                _ => return Ok(V::Undef),
            }
        }
        _ if v.nullish() => return cx.type_error("Cannot convert undefined or null to object"),
        _ => return Ok(cx.array(Vec::new())),
    };
    if what == 0 {
        let names = cx.enum_keys(o)?.into_iter().map(|a| cx.atom_value(a)).collect();
        return Ok(V::Obj(cx.items(names)));
    }
    // Entries and values interleave descriptor checks and property reads.
    let names = cx.own_keys(o)?;
    let out = Items::with_room(names.len());
    for a in names {
        if a.is_symbol() { continue; }
        // A getter that ran may have taken a later one away or hidden it.
        let x = match cx.own(o, a)? {
            Some(p) if p.flags() & E != 0 => match p {
                Prop::Data(x, _) if o.proxied().is_none() => x.solid(),
                _ => cx.get_atom(V::Obj(o), a)?,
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
        if !cx.own(d, a)?.is_some_and(|p| p.flags() & E != 0) {
            continue;
        }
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

/// `Function.prototype.call`.
#[inline(always)]
pub(crate) fn is_call(f: &'static FnInfo) -> bool {
    std::ptr::eq(f, &FUNCTION[0])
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
        if let Some(source) = this.obj().and_then(Obj::func).and_then(|f| f.source) {
            return Ok(cx.str(source));
        }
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
        let n = this_num(cx, this)?;
        let d = cx.to_num(arg(args, 0))?.trunc();
        if !d.is_nan() && !(0.0..=100.0).contains(&d) {
            return cx.range_error("toFixed() digits argument must be between 0 and 100");
        }
        Ok(cx.str(&text::fixed(n, if d.is_nan() { 0 } else { d as usize })))
    };
    "toLocaleString" 0 |cx, this, args| {
        let n = this_num(cx, this)?;
        // Of the options only the digits after the point.
        let (mut least, mut most) = (None, None);
        if let V::Obj(_) = arg(args, 1) {
            for (name, at) in [("minimumFractionDigits", &mut least), ("maximumFractionDigits", &mut most)] {
                let v = cx.get_named(args[1], name)?;
                if !matches!(v, V::Undef) {
                    *at = Some(cx.to_num(v)?.clamp(0.0, 20.0) as usize);
                }
            }
        }
        let least = least.unwrap_or(0);
        let most = most.unwrap_or(3).max(least);
        if !n.is_finite() {
            return Ok(cx.str(if n.is_nan() { "NaN" } else if n > 0.0 { "\u{221e}" } else { "-\u{221e}" }));
        }
        let mut s = text::fixed(n.abs(), most);
        if n.abs() >= 1e21 {
            // Its shortest digits, and zeros for the rest.
            let e = format!("{:e}", n.abs());
            let (digits, exp) = e.split_once('e').unwrap_or((&e, "0"));
            let digits = digits.replace('.', "");
            s = format!("{digits:0<width$}", width = exp.parse::<usize>().unwrap_or(0) + 1);
            if least > 0 {
                s = format!("{s}.{:0<least$}", "");
            }
        }
        if s.contains('.') {
            let shortest = s.trim_end_matches('0').len().max(s.find('.').unwrap_or(0) + 1 + least);
            s.truncate(shortest);
            s.truncate(s.trim_end_matches('.').len());
        }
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
        // Minus zero has its sign here.
        Ok(cx.str(&if n.is_sign_negative() && !n.is_nan() { format!("-{out}") } else { out }))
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
// Binary64 numbers are multiples of 2^-1074. Sum those integer units
// exactly, then round once, including results that overflow to infinity.
fn sum_precise<'g>(cx: Cx<'g>, input: V<'g>) -> R<'g> {
    use num_bigint::{BigInt, Sign};
    let mut it = cx.iter_by_method(input)?;
    let mut total = BigInt::default();
    let mut negative_zero = true;
    let mut special = 0.0;
    let mut count = 0u64;
    while let Some(value) = cx.step(&mut it)? {
        count += 1;
        if count >= 1 << 53 {
            let error = cx.range_error("Too many numbers");
            cx.close_thrown(&it);
            return error;
        }
        let V::Num(n) = value else {
            let error = cx.type_error("Expected a number");
            cx.close_thrown(&it);
            return error;
        };
        if !n.is_finite() {
            special += n;
            continue;
        }
        negative_zero &= n.to_bits() == (-0.0f64).to_bits();
        let bits = n.to_bits();
        let exponent = ((bits >> 52) & 2047) as usize;
        let significand = (bits & ((1 << 52) - 1)) | (u64::from(exponent != 0) << 52);
        let units = BigInt::from(significand) << exponent.saturating_sub(1);
        if n.is_sign_negative() { total -= units; } else { total += units; }
    }
    if !special.is_finite() { return num(special); }
    if negative_zero { return num(-0.0); }
    let magnitude = total.magnitude();
    let sign = u64::from(total.sign() == Sign::Minus) << 63;
    let shift = magnitude.bits().saturating_sub(53);
    let mut mantissa = u64::try_from(magnitude >> shift).expect("at most 53 bits");
    if shift > 0 && magnitude.bit(shift - 1)
        && (mantissa & 1 != 0 || magnitude.trailing_zeros().is_some_and(|z| z < shift - 1))
    {
        mantissa += 1;
    }
    let encoded = ((shift << 52) + mantissa).min(f64::INFINITY.to_bits());
    num(f64::from_bits(sign | encoded))
}

static MATH: List = methods! {
    "sumPrecise" 1 |cx, _, args| sum_precise(cx, arg(args, 0));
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
    "pow" 2 |cx, _, args| num(crate::bigint::pow(cx.to_num(arg(args, 0))?, cx.to_num(arg(args, 1))?));
    "hypot" 2 |cx, _, args| {
        // Without overflow, and infinity wins over what is no number.
        let mut m = 0.0f64;
        for a in args {
            m = m.hypot(cx.to_num(*a)?);
        }
        num(m)
    };
    "max" 2 |cx, _, args| {
        let mut m = f64::NEG_INFINITY;
        for a in args {
            let n = cx.to_num(*a)?;
            // Minus zero is below zero.
            m = if n.is_nan() || m.is_nan() { f64::NAN } else if n > m || (n == m && n.is_sign_positive()) { n } else { m };
        }
        num(m)
    };
    "min" 2 |cx, _, args| {
        let mut m = f64::INFINITY;
        for a in args {
            let n = cx.to_num(*a)?;
            m = if n.is_nan() || m.is_nan() { f64::NAN } else if n < m || (n == m && n.is_sign_negative()) { n } else { m };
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
        if !matches!(this, V::Obj(o) if matches!(o.kind, Kind::Iter(_))) {
            return cx.type_error("Expected an iterator");
        }
        let r = cx.step_object(this)?;
        Ok(cx.iter_result(r.unwrap_or_default(), r.is_none()))
    };
};
pub(crate) static GENERATOR: List = methods! {
    "next" 1 |cx, this, args| cx.generator_call(this, In::Value(arg(args, 0)));
    "throw" 1 |cx, this, args| cx.generator_call(this, In::Throw(arg(args, 0)));
    "return" 1 |cx, this, args| cx.generator_call(this, In::Return(arg(args, 0)));
    "@@iterator" 0 |_cx, this, _| Ok(this);
};
/// A sync generator is no async iterable, and the other way round.
static ASYNC_GENERATOR: List = methods! {
    "next" 1 |cx, this, args| cx.async_generator_call(this, In::Value(arg(args, 0)));
    "throw" 1 |cx, this, args| cx.async_generator_call(this, In::Throw(arg(args, 0)));
    "return" 1 |cx, this, args| cx.async_generator_call(this, In::Return(arg(args, 0)));
};
static ERROR: List = methods! {
    "toString" 0 |cx, this, _| {
        if !matches!(this, V::Obj(_)) { return cx.type_error("Expected an error object"); }
        let part = |key, fallback: &str| match cx.get_atom(this, key)? {
            V::Undef => Ok(fallback.to_owned()),
            value => cx.to_string(value),
        };
        let name = part(cx.names.name, "Error")?;
        let message = part(cx.names.message, "")?;
        Ok(cx.str(&if name.is_empty() { message } else if message.is_empty() { name } else { format!("{name}: {message}") }))
    };
};

pub(crate) fn constructible(mut v: V<'_>) -> bool {
    while let V::Obj(o) = v {
        if matches!(o.kind, Kind::Proxy) {
            v = o.env()[0];
        } else if o.func().is_some_and(|f| std::ptr::eq(f, &BOUND)) {
            v = o.env()[0];
        } else {
            return o.func().is_some_and(|f| !matches!(f.kind, FnKind::Arrow | FnKind::Async | FnKind::Generator | FnKind::AsyncGenerator));
        }
    }
    false
}

static HAS_INSTANCE: FnInfo = FnInfo::new("[Symbol.hasInstance]", |cx, _, this, args| {
    boolean(cx.ordinary_instance(arg(args, 0), this)?)
}, 1, FnKind::Arrow);

/// Reflect.set uses the receiver for setters and new own properties. A
/// refused write returns false, whereas a throwing setter still propagates.
pub(crate) fn reflect_set<'g>(cx: Cx<'g>, args: &[V<'g>]) -> R<'g> {
    let mut target = arg_obj(cx, args, 0)?;
    let key = cx.to_key(arg(args, 1))?;
    let value = arg(args, 2);
    let receiver = args.get(3).copied().unwrap_or(V::Obj(target));
    loop {
        if let Some((base, handler)) = target.proxied() {
            let trap = cx.get_named(V::Obj(handler), "set")?;
            if !trap.nullish() {
                let result = cx.call(trap, V::Obj(handler), &[V::Obj(base), cx.atom_value(key), value, receiver])?;
                return boolean(result.truthy());
            }
            target = base;
            continue;
        }
        if let Kind::Typed(view) = &target.kind && let Some(i) = cx.typed_index(key) {
            if receiver.strict_eq(V::Obj(target)) {
                if view.immutable() && i < view.live_len() { return boolean(false); }
                view.set(cx, i, value)?;
                return boolean(true);
            }
            if i >= view.live_len() { return boolean(true); }
        }
        match cx.own(target, key)? {
            Some(Prop::Acc(_, setter, _)) => {
                if setter.nullish() { return boolean(false); }
                cx.call(setter, receiver, &[value])?;
                return boolean(true);
            }
            Some(Prop::Data(_, flags)) if flags & W == 0 => return boolean(false),
            None if let Some(p) = target.proto() => target = p,
            _ => break,
        }
    }
    let V::Obj(o) = receiver else { return boolean(false) };
    if let Kind::Typed(view) = &o.kind && let Some(i) = cx.typed_index(key) {
        if i >= view.live_len() || view.immutable() { return boolean(false); }
        view.set(cx, i, value)?;
        return boolean(true);
    }
    let current = cx.own(o, key)?;
    match current {
        Some(Prop::Acc(..)) => return boolean(false),
        Some(Prop::Data(_, flags)) if flags & W == 0 => return boolean(false),
        None if o.fixed() => return boolean(false),
        None if !o.is_exotic() => {
            cx.add(o, key, value, DEFAULT);
            return boolean(true);
        }
        _ => {}
    }
    // OrdinarySetWithOwnDescriptor writes through [[DefineOwnProperty]]
    // on a proxy receiver. Calling [[Set]] here re-enters its set trap.
    if o.proxied().is_some() {
        let descriptor = cx.object();
        cx.define(descriptor, cx.names.value, value, DEFAULT);
        if current.is_none() {
            for flag in ["configurable", "enumerable", "writable"] {
                cx.define(descriptor, cx.atom(flag), V::Bool(true), DEFAULT);
            }
        }
        return boolean(cx.define_result(o, key, V::Obj(descriptor))?);
    }
    cx.set_atom(receiver, key, value)?;
    boolean(true)
}

static REFLECT: List = methods! {
    "apply" 3 |cx, _, args| {
        let list = cx.array_like(V::Obj(arg_obj(cx, args, 2)?))?;
        cx.call(arg(args, 0), arg(args, 1), &list)
    };
    "construct" 2 |cx, _, args| {
        let target = args.get(2).copied().unwrap_or_else(|| arg(args, 0));
        if !constructible(arg(args, 0)) || !constructible(target) {
            return cx.type_error("Target is not a constructor");
        }
        let list = cx.array_like(V::Obj(arg_obj(cx, args, 1)?))?;
        cx.construct_as(arg(args, 0), &list, target)
    };
    "defineProperty" 3 |cx, _, args| {
        let o = arg_obj(cx, args, 0)?;
        let a = cx.to_key(arg(args, 1))?;
        boolean(cx.define_result(o, a, arg(args, 2))?)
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
    "get" 2 |cx, _, args| {
        let target = arg_obj(cx, args, 0)?;
        let key = cx.to_key(arg(args, 1))?;
        let receiver = args.get(2).copied().unwrap_or(V::Obj(target));
        cx.get_slow(receiver, target, key, None)
    };
    "set" 3 |cx, _, args| reflect_set(cx, args);
    "has" 2 |cx, _, args| boolean(cx.has_in(arg(args, 1), arg(args, 0))?);
    "deleteProperty" 2 |cx, _, args| boolean(cx.delete_key(V::Obj(arg_obj(cx, args, 0)?), arg(args, 1))?);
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
    let source = cx.to_js(v)?;
    if source.ascii().is_none() && char::decode_utf16(source.units().iter().copied()).any(|x| x.is_err()) {
        return cx.throw(cx.error(P::URIError, "URI malformed"));
    }
    let s = source.utf8();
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
                return cx.throw(cx.error(P::URIError, "URI malformed"));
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
        Err(_) => cx.throw(cx.error(P::URIError, "URI malformed")),
    }
}

/// Annex B operates on UTF-16 code units, including isolated surrogates.
/// A malformed escape is left verbatim, unlike decodeURIComponent.
fn unescape<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g> {
    let input = cx.to_js(v)?.units();
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%' as u16 {
            let wide = input.get(i + 1) == Some(&(b'u' as u16));
            let start = i + 1 + usize::from(wide);
            let end = start + if wide { 4 } else { 2 };
            if let Some(digits) = input.get(start..end)
                && let Some(unit) = digits.iter().try_fold(0u16, |n, &u| {
                    let digit = char::from_u32(u32::from(u))?.to_digit(16)?;
                    Some(n * 16 + digit as u16)
                })
            {
                out.push(unit);
                i = end;
                continue;
            }
        }
        out.push(input[i]);
        i += 1;
    }
    Ok(cx.utf16(&out))
}

#[test]
fn unescape_preserves_malformed_sequences_and_utf16() {
    crate::Vm::new().enter(|cx| {
        let input = cx.str("%41%2b%u00e9%uD800%u12%41%g0%+F%%42");
        let V::Str(output) = unescape(cx, input).expect("unescape") else {
            panic!("a string");
        };
        let mut expected = vec![65, 43, 233, 0xd800];
        expected.extend("%u12A%g0%+F%B".encode_utf16());
        assert_eq!(output.units().as_ref(), &expected);
    });
}

const MARKS: &str = "-_.!~*'()";
static GLOBALS: List = methods! {
    "parseInt" 2 |cx, _, args| num(text::parse_int(&cx.to_string(arg(args, 0))?, crate::ops::to_u32(cx.to_num(arg(args, 1))?)));
    "parseFloat" 1 |cx, _, args| num(text::parse_float(&cx.to_string(arg(args, 0))?));
    "isNaN" 1 |cx, _, args| boolean(cx.to_num(arg(args, 0))?.is_nan());
    "isFinite" 1 |cx, _, args| boolean(cx.to_num(arg(args, 0))?.is_finite());
    "unescape" 1 |cx, _, args| unescape(cx, arg(args, 0));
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

static JSON: List = methods! {
    "isRawJSON" 1 |_cx, _, args| boolean(matches!(arg(args, 0), V::Obj(o) if matches!(o.kind, Kind::RawJson)));
    "rawJSON" 1 |cx, _, args| {
        let text = cx.to_js(arg(args, 0))?;
        let v = crate::json::parse(cx, &[V::Str(text)])?;
        let source = text.utf8();
        if matches!(v, V::Obj(_)) || source.trim() != source {
            return cx.throw(cx.error(P::SyntaxError, "Expected a JSON primitive without surrounding whitespace"));
        }
        let raw = cx.alloc(None, Kind::RawJson);
        cx.define(raw, cx.atom("rawJSON"), V::Str(text), DEFAULT);
        freeze(cx, &[V::Obj(raw)], W | C)
    };
    "parse" 2 |cx, _, args| crate::json::parse(cx, args);
    "stringify" 3 |cx, _, args| crate::json::json_text(cx, args);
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
        P::WeakSet => Kind::WeakSet(Box::default()),
        _ => Kind::Weak(Box::default()),
    };
    let o = cx.alloc_new(p, kind)?;
    if !arg(args, 0).nullish() {
        let adder = function(cx, cx.get_named(V::Obj(o), if map { "set" } else { "add" })?)?;
        let mut it = cx.iter(arg(args, 0))?;
        while let Some(e) = cx.step(&mut it)? {
            let add = || {
                if !map {
                    return cx.call(adder, V::Obj(o), &[e]);
                }
                if !matches!(e, V::Obj(_)) {
                    return cx.type_error("Iterator value is not an entry object");
                }
                let key = cx.index(e, V::Num(0.0))?;
                let value = cx.index(e, V::Num(1.0))?;
                cx.call(adder, V::Obj(o), &[key, value])
            };
            if let Err(err) = add() {
                cx.close_thrown(&it);
                return Err(err);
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
    cx.define(cx.proto(P::Function), cx.names.has_instance, cx.func(&HAS_INSTANCE, &[]), 0);
    let restricted = cx.func(&RESTRICTED, &[]);
    for name in ["caller", "arguments"] {
        cx.define_acc(cx.proto(P::Function), cx.atom(name), Some(restricted), Some(restricted), C);
    }
    // Libraries may take a reference to this intrinsic without evaluating
    // source. Dynamic source still requires the script engine.
    static EVAL: FnInfo = FnInfo::new("eval", |cx, _, _, args| match arg(args, 0) {
        V::Str(_) => cx.type_error("Dynamic evaluation requires the script engine"),
        other => Ok(other),
    }, 1, FnKind::Arrow);
    cx.set_global("eval", cx.func(&EVAL, &[]));
    // What a function shows that has lost its own.
    cx.define(cx.proto(P::Function), cx.names.name, cx.str(""), C);
    cx.define(cx.proto(P::Function), cx.names.length, V::Num(0.0), C);
    cx.add_methods(cx.proto(P::Array), ARRAY);
    cx.add_methods(cx.proto(P::String), STRING);
    cx.add_methods(cx.proto(P::Number), NUMBER);
    cx.add_methods(cx.proto(P::Boolean), BOOLEAN);
    cx.add_methods(cx.proto(P::Symbol), SYMBOL);
    static DESCRIPTION: FnInfo = FnInfo::new("get description", |cx, _, this, _| {
        let V::Sym(a) = this_value(cx, this, "symbol", "Symbol")? else { unreachable!() };
        Ok(cx.symbol_description(a))
    }, 0, FnKind::Arrow);
    static TO_SYMBOL: FnInfo = FnInfo::new("[Symbol.toPrimitive]", |cx, _, this, _| {
        this_value(cx, this, "symbol", "Symbol")
    }, 1, FnKind::Arrow);
    let proto = cx.proto(P::Symbol);
    cx.define_acc(proto, cx.atom("description"), Some(cx.func(&DESCRIPTION, &[])), None, C);
    cx.define(proto, cx.names.to_primitive, cx.func(&TO_SYMBOL, &[]), C);
    cx.define(proto, cx.names.to_string_tag, cx.str("Symbol"), C);
    // Compiled scripts do not retain JS frames. Use the error's own message
    // without invoking user accessors or consulting a shadowing stack property.
    static STACK_GET: FnInfo = FnInfo::new("get stack", |cx, _, this, _| {
        let V::Obj(o) = this else { return cx.type_error("Expected object"); };
        if !matches!(o.kind, Kind::Error) {
            return Ok(V::Undef);
        }
        match cx.own(o, cx.names.message)? {
            Some(Prop::Data(V::Str(s), _)) => Ok(cx.str(&format!("Error: {}", s.utf8()))),
            _ => Ok(cx.str("Error")),
        }
    }, 0, FnKind::Arrow);
    static STACK_SET: FnInfo = FnInfo::new("set stack", |cx, _, this, args| {
        let value = arg(args, 0);
        let (V::Obj(o), V::Str(_)) = (this, value) else {
            return cx.type_error("Expected an object and a stack string");
        };
        if std::ptr::eq(o, cx.proto(P::Error)) {
            return cx.type_error("Cannot assign Error.prototype.stack");
        }
        let key = cx.atom("stack");
        if cx.own(o, key)?.is_some() {
            cx.set_atom(this, key, value)?;
        } else {
            cx.define_from(o, key, cx.descriptor(Prop::Data(value, DEFAULT)))?;
        }
        Ok(V::Undef)
    }, 1, FnKind::Arrow);
    cx.define_acc(cx.proto(P::Error), cx.atom("stack"),
        Some(cx.func(&STACK_GET, &[])), Some(cx.func(&STACK_SET, &[])), C);
    cx.add_methods(cx.proto(P::Error), ERROR);
    cx.add_methods(cx.proto(P::Map), MAP);
    cx.add_methods(cx.proto(P::Set), SET);
    cx.add_methods(cx.proto(P::WeakMap), WEAK);
    cx.add_methods(cx.proto(P::WeakSet), WEAK_SET);
    crate::promise_api::install_prototype(cx);
    for (kind, name) in [
        (P::CollectionIterator, "Array Iterator"), (P::MapIterator, "Map Iterator"),
        (P::SetIterator, "Set Iterator"), (P::StringIterator, "String Iterator"),
    ] {
        let proto = cx.proto(kind);
        cx.set_proto(proto, Some(cx.proto(P::Iterator)));
        cx.define(proto, cx.names.to_string_tag, cx.str(name), C);
        cx.add_methods(proto, ITERATOR);
    }
    for (kind, parent, name) in [
        (P::Generator, P::GeneratorFunction, "Generator"),
        (P::AsyncGenerator, P::AsyncGeneratorFunction, "AsyncGenerator"),
    ] {
        let proto = cx.proto(kind);
        let function = cx.proto(parent);
        cx.set_proto(function, Some(cx.proto(P::Function)));
        cx.define(function, cx.names.prototype, V::Obj(proto), C);
        cx.define(function, cx.names.to_string_tag, cx.str(&format!("{name}Function")), C);
        cx.define(proto, cx.names.to_string_tag, cx.str(name), C);
        cx.define(proto, cx.names.constructor, V::Obj(function), C);
    }
    static ASYNC_ITER: FnInfo = FnInfo::new("[Symbol.asyncIterator]", |_, _, this, _| Ok(this), 0, FnKind::Arrow);
    cx.define(cx.proto(P::AsyncIterator), cx.names.async_iterator, cx.func(&ASYNC_ITER, &[]), HIDDEN);
    cx.set_proto(cx.proto(P::AsyncGenerator), Some(cx.proto(P::AsyncIterator)));
    cx.add_methods(cx.proto(P::Generator), GENERATOR);
    cx.add_methods(cx.proto(P::AsyncGenerator), ASYNC_GENERATOR);
    for p in [P::Map, P::Set] {
        let proto = cx.proto(p);
        let map = matches!(p, P::Map);
        if let Ok(next) = cx.get_named(V::Obj(proto), if map { "entries" } else { "values" }) {
            cx.define(proto, cx.names.iterator, next, HIDDEN);
            if !map {
                cx.define(proto, cx.atom("keys"), next, HIDDEN);
            }
        }
        cx.define_acc(
            cx.proto(p),
            cx.atom("size"),
            Some(cx.func(&SIZE, &[V::Bool(matches!(p, P::Map))])),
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
    let function = cx.add_class(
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
    // These constructors are reachable through prototypes, never globals.
    for (kind, info) in [
        (P::AsyncFunction, ctor!("AsyncFunction" 1 |cx, _| cx.type_error("Dynamic async functions require the script engine"))),
        (P::GeneratorFunction, ctor!("GeneratorFunction" 1 |cx, _| cx.type_error("Dynamic generators require the script engine"))),
        (P::AsyncGeneratorFunction, ctor!("AsyncGeneratorFunction" 1 |cx, _| cx.type_error("Dynamic generators require the script engine"))),
    ] {
        let proto = cx.proto(kind);
        if matches!(kind, P::AsyncFunction) {
            cx.set_proto(proto, Some(cx.proto(P::Function)));
            cx.define(proto, cx.names.to_string_tag, cx.str("AsyncFunction"), C);
        }
        let constructor = cx.func(info, &[]);
        if let V::Obj(o) = constructor {
            cx.set_proto(o, Some(function));
            cx.add(o, cx.names.prototype, V::Obj(proto), 0);
            cx.define(proto, cx.names.constructor, constructor, C);
        }
    }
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
        // Coercion can call user code and clear the pending constructor.
        let target = cx.new_target.replace(V::Undef);
        let s = match args.first() {
            None => cx.str(""),
            Some(V::Sym(a)) => cx.str(&cx.atom_name(*a)),
            Some(v) => V::Str(cx.to_js(*v)?),
        };
        if target.nullish() { return Ok(s); }
        cx.new_target.set(target);
        Ok(V::Obj(cx.alloc_new(P::String, Kind::Boxed(Slot::of(s)))?))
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
        // Coercion can call user code and clear the pending constructor.
        let target = cx.new_target.replace(V::Undef);
        let n = match args.first() {
            None => 0.0,
            Some(v) => match cx.numeric(*v)? {
                V::Big(b) => crate::bigint::to_f64(&b.n),
                v => cx.to_num(v)?,
            },
        };
        let n = V::Num(n);
        if target.nullish() { return Ok(n); }
        cx.new_target.set(target);
        Ok(V::Obj(cx.alloc_new(P::Number, Kind::Boxed(Slot::of(n)))?))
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
            if !cx.new_target.get().nullish() { return cx.type_error("Symbol is not a constructor"); }
            let name = match arg(args, 0) {
                V::Undef => None,
                v => Some(cx.to_string(v)?),
            };
            Ok(V::Sym(cx.make_symbol(name, false)))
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
        ("isConcatSpreadable", cx.names.spreadable),
    ] {
        cx.define(symbol, cx.atom(n), V::Sym(a), 0);
    }
    let error = cx.add_class(
        ctor!("Error" 1 |cx, args| make_error(cx, P::Error, args)),
        P::Error,
        &[],
    );
    cx.define(cx.proto(P::Error), cx.names.message, cx.str(""), HIDDEN);
    cx.define(cx.proto(P::Error), f, cx.str("Error"), HIDDEN);
    macro_rules! native_error {
        ($kind:ident, $name:literal) => {{
            let ctor = cx.add_class(
                ctor!($name 1 |cx, args| make_error(cx, P::$kind, args)),
                P::$kind,
                &[],
            );
            cx.set_proto(ctor, Some(error));
            let proto = cx.proto(P::$kind);
            cx.set_proto(proto, Some(cx.proto(P::Error)));
            cx.define(proto, f, cx.str($name), HIDDEN);
            cx.define(proto, cx.names.message, cx.str(""), HIDDEN);
        }};
    }
    native_error!(TypeError, "TypeError");
    native_error!(RangeError, "RangeError");
    native_error!(ReferenceError, "ReferenceError");
    native_error!(SyntaxError, "SyntaxError");
    native_error!(EvalError, "EvalError");
    native_error!(URIError, "URIError");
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
        if name != "console" {
            cx.define(o, cx.names.to_string_tag, cx.str(name), C);
        }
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
    // `Number.parseInt` and `Number.parseFloat` are the global ones.
    for n in ["parseInt", "parseFloat"] {
        if let Ok(f) = cx.get_named(V::Obj(cx.global()), n)
            && let Ok(number) = cx.get_named(V::Obj(cx.global()), "Number")
            && let V::Obj(number) = number
        {
            cx.define(number, cx.atom(n), f, W | C);
        }
    }
    cx.set_global("globalThis", V::Obj(cx.global()));
    cx.define(cx.global(), cx.atom("undefined"), V::Undef, 0);
    cx.define(cx.global(), cx.atom("NaN"), V::Num(f64::NAN), 0);
    cx.define(cx.global(), cx.atom("Infinity"), V::Num(f64::INFINITY), 0);
    // Last: it adds to what is made above.
    cx.install_newer();
}
