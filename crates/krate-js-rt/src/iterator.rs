//! `Iterator` and its helpers.

use crate::builtins::methods;
use crate::heap::Tracer;
use crate::object::{IterState, Kind, Obj};
use crate::rt::{Ctx, Cx, FnInfo, FnKind, P, arg};
use crate::value::{R, V};
use std::cell::RefCell;

#[derive(Clone, Copy, PartialEq)]
enum Does {
    Map,
    Filter,
    Take,
    Drop,
    FlatMap,
    Chunks,
    Windows,
    /// `Iterator.from` of something that is no `Iterator`.
    Wrap,
}

/// What a helper object steps through.
pub struct Helper<'g> {
    does: Does,
    source: &'g Obj<'g>,
    next: V<'g>,
    f: V<'g>,
    /// Values seen, or how many `take` and `drop` have left to do.
    count: f64,
    /// The iterator `flatMap` is inside.
    inner: Option<(&'g Obj<'g>, V<'g>)>,
    group: Vec<V<'g>>,
    done: bool,
}

impl<'g> Helper<'g> {
    pub(crate) fn trace(&self, t: &mut Tracer<'g>) {
        t.obj(self.source);
        t.value(self.next);
        t.value(self.f);
        for &x in &self.group { t.value(x); }
        if let Some((o, n)) = self.inner {
            t.obj(o);
            t.value(n);
        }
    }
}

/// The object whose `next` an iteration calls, and that method.
fn direct<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g, (&'g Obj<'g>, V<'g>)> {
    let V::Obj(o) = this else {
        return cx.type_error("Iterator helper called on a value that is not an object");
    };
    Ok((o, cx.get_atom(this, cx.names.next)?))
}

/// The callback of a helper; the iterator is closed when it is none.
fn callback<'g>(cx: Cx<'g>, o: &'g Obj<'g>, f: V<'g>) -> R<'g, V<'g>> {
    if cx.type_of(f) == "function" {
        return Ok(f);
    }
    let error: R<'g, V<'g>> = cx.type_error(&format!("{} is not a function", cx.show(f)));
    cx.close_thrown(&IterState::Js(o, V::Undef));
    error
}

/// Closes the iterator when `r` is an error.
fn guard<'g, T>(cx: Cx<'g>, o: &'g Obj<'g>, r: R<'g, T>) -> R<'g, T> {
    if r.is_err() {
        cx.close_thrown(&IterState::Js(o, V::Undef));
    }
    r
}

impl<'g> Ctx<'g> {
    pub(crate) fn helper_step(&'g self, h: &mut Helper<'g>) -> R<'g, Option<V<'g>>> {
        if h.done {
            return Ok(None);
        }
        let out = self.helper_value(h);
        if !matches!(out, Ok(Some(_))) {
            h.done = true;
        }
        out
    }

    fn helper_value(&'g self, h: &mut Helper<'g>) -> R<'g, Option<V<'g>>> {
        let source = h.source;
        let mut from = IterState::Js(source, h.next);
        loop {
            if h.does == Does::Take {
                if h.count <= 0.0 {
                    self.close(&from)?;
                    return Ok(None);
                }
                h.count -= 1.0;
            }
            if let Some((o, next)) = h.inner {
                let step = self.step(&mut IterState::Js(o, next));
                match guard(self, source, step)? {
                    Some(x) => return Ok(Some(x)),
                    None => h.inner = None,
                }
            }
            while h.does == Does::Drop && h.count > 0.0 {
                h.count -= 1.0;
                if self.step(&mut from)?.is_none() {
                    return Ok(None);
                }
            }
            if matches!(h.does, Does::Chunks | Does::Windows) {
                while h.group.len() < h.count as usize {
                    let Some(x) = self.step(&mut from)? else {
                        if !h.f.truthy() || h.group.is_empty() {
                            return Ok(None);
                        }
                        h.done = true;
                        break;
                    };
                    h.group.push(x);
                }
                let group = if h.does == Does::Windows {
                    h.f = V::Bool(false);
                    let values = h.group.clone();
                    h.group.remove(0);
                    values
                } else {
                    std::mem::take(&mut h.group)
                };
                return Ok(Some(self.array(group)));
            }
            let Some(x) = self.step(&mut from)? else {
                return Ok(None);
            };
            let call = |count: f64| self.call(h.f, V::Undef, &[x, V::Num(count)]);
            match h.does {
                Does::Take | Does::Drop | Does::Wrap => return Ok(Some(x)),
                Does::Chunks | Does::Windows => unreachable!(),
                Does::Map => {
                    let v = guard(self, source, call(h.count))?;
                    h.count += 1.0;
                    return Ok(Some(v));
                }
                Does::Filter => {
                    let keep = guard(self, source, call(h.count))?;
                    h.count += 1.0;
                    if keep.truthy() {
                        return Ok(Some(x));
                    }
                }
                Does::FlatMap => {
                    let v = guard(self, source, call(h.count))?;
                    h.count += 1.0;
                    let inner = self.flattened(v);
                    h.inner = Some(guard(self, source, inner)?);
                }
            }
        }
    }

    /// The iterator of what `flatMap` got back.
    fn flattened(&'g self, v: V<'g>) -> R<'g, (&'g Obj<'g>, V<'g>)> {
        if !matches!(v, V::Obj(_) | V::Str(_)) {
            return self.type_error("flatMap: the value is not an object");
        }
        let f = self.get_atom(v, self.names.iterator)?;
        let it = if f.nullish() {
            v
        } else {
            self.call(f, v, &[])?
        };
        direct(self, it)
    }

    /// Ends a helper early.
    pub(crate) fn helper_close(&'g self, h: &Helper<'g>) -> R<'g, ()> {
        if h.done {
            return Ok(());
        }
        if let Some((o, next)) = h.inner {
            self.close(&IterState::Js(o, next))?;
        }
        self.close(&IterState::Js(h.source, h.next))
    }

    fn helper(&'g self, does: Does, source: &'g Obj<'g>, next: V<'g>, f: V<'g>, count: f64) -> V<'g> {
        let state = IterState::Helper(Box::new(Helper {
            does,
            source,
            next,
            f,
            count,
            inner: None,
            group: Vec::new(),
            done: false,
        }));
        V::Obj(self.alloc(P::Helper, Kind::Iter(Box::new(RefCell::new(state)))))
    }

    pub(crate) fn install_iterator(&'g self) {
        let proto = self.proto(P::Iterator);
        self.add_methods(proto, HELPERS);
        static ITER: FnInfo = FnInfo::new("[Symbol.iterator]", |_, _, this, _| Ok(this), 0, FnKind::Arrow);
        self.define(proto, self.names.iterator, self.func(&ITER, &[]), crate::object::HIDDEN);
        self.define(
            proto,
            self.names.to_string_tag,
            self.str("Iterator"),
            crate::object::C,
        );
        self.add_class(&CONSTRUCTOR, P::Iterator, STATICS);
        let helper = self.proto(P::Helper);
        self.set_proto(helper, Some(proto));
        self.add_methods(helper, HELPER);
        self.set_proto(self.proto(P::Generator), Some(proto));
    }
}

fn limit<'g>(cx: Cx<'g>, o: &'g Obj<'g>, v: V<'g>) -> R<'g, f64> {
    let n = guard(cx, o, cx.to_num(v))?;
    let whole = if n.is_nan() { f64::NAN } else { n.trunc() };
    if whole.is_nan() || whole < 0.0 || (n.is_finite() && n > 9007199254740991.0) {
        let error: R<'g, f64> = cx.range_error(&format!("{} must be positive", cx.show(v)));
        cx.close_thrown(&IterState::Js(o, V::Undef));
        return error;
    }
    Ok(whole)
}

fn lazy<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], does: Does) -> R<'g> {
    let V::Obj(o) = this else {
        return cx.type_error("Iterator helper called on a value that is not an object");
    };
    let (f, count) = match does {
        Does::Chunks | Does::Windows => {
            let size = match arg(args, 0) {
                V::Num(n) if n.fract() == 0.0 => n,
                _ => return guard(cx, o, cx.type_error("Expected an integral group size")),
            };
            if !(1.0..=u32::MAX as f64).contains(&size) {
                return guard(cx, o, cx.range_error("Invalid group size"));
            }
            let partial = if does == Does::Windows {
                match arg(args, 1) {
                    V::Undef => false,
                    V::Str(s) if s.utf8() == "only-full" => false,
                    V::Str(s) if s.utf8() == "allow-partial" => true,
                    _ => return guard(cx, o, cx.type_error("Invalid undersized option")),
                }
            } else {
                true
            };
            (V::Bool(partial), size)
        }
        Does::Take | Does::Drop => (V::Undef, limit(cx, o, arg(args, 0))?),
        _ => (callback(cx, o, arg(args, 0))?, 0.0),
    };
    let next = cx.get_atom(this, cx.names.next)?;
    Ok(cx.helper(does, o, next, f, count))
}

/// Calls `each` for the values until it gives something.
fn eager<'g>(
    cx: Cx<'g>,
    this: V<'g>,
    mut each: impl FnMut(V<'g>, f64) -> R<'g, Option<V<'g>>>,
) -> R<'g, Option<V<'g>>> {
    let (o, next) = direct(cx, this)?;
    let mut from = IterState::Js(o, next);
    let mut i = 0.0;
    while let Some(x) = cx.step(&mut from)? {
        match each(x, i) {
            Ok(None) => {}
            Ok(Some(found)) => {
                cx.close(&from)?;
                return Ok(Some(found));
            }
            Err(e) => {
                cx.close_thrown(&from);
                return Err(e);
            }
        }
        i += 1.0;
    }
    Ok(None)
}

fn function_of<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>]) -> R<'g, V<'g>> {
    match this {
        V::Obj(o) => callback(cx, o, arg(args, 0)),
        _ => cx.type_error("Iterator helper called on a value that is not an object"),
    }
}

static HELPERS: &[FnInfo] = methods! {
    "chunks" 1 |cx, this, args| lazy(cx, this, args, Does::Chunks);
    "windows" 1 |cx, this, args| lazy(cx, this, args, Does::Windows);
    "includes" 1 |cx, this, args| {
        let V::Obj(o) = this else { return cx.type_error("Expected an iterator"); };
        let skip = match arg(args, 1) {
            V::Undef => 0.0,
            V::Num(n) if n.is_infinite() || n.fract() == 0.0 => n,
            _ => return guard(cx, o, cx.type_error("Expected an integral skip count")),
        };
        if skip < 0.0 || (skip.is_finite() && skip > 9007199254740991.0) {
            return guard(cx, o, cx.range_error("Invalid skip count"));
        }
        let found = eager(cx, this, |x, i| Ok((i >= skip && x.same_value_zero(arg(args, 0))).then_some(x)))?;
        Ok(V::Bool(found.is_some()))
    };
    "join" 1 |cx, this, args| {
        let V::Obj(o) = this else { return cx.type_error("Expected an iterator"); };
        let sep = match arg(args, 0) {
            V::Undef => String::from(","),
            x => guard(cx, o, cx.to_string(x))?,
        };
        let mut text = String::new();
        eager(cx, this, |x, i| {
            if i > 0.0 { text.push_str(&sep); }
            if !x.nullish() { text.push_str(&cx.to_string(x)?); }
            Ok(None)
        })?;
        Ok(cx.str(&text))
    };
    "map" 1 |cx, this, args| lazy(cx, this, args, Does::Map);
    "filter" 1 |cx, this, args| lazy(cx, this, args, Does::Filter);
    "take" 1 |cx, this, args| lazy(cx, this, args, Does::Take);
    "drop" 1 |cx, this, args| lazy(cx, this, args, Does::Drop);
    "flatMap" 1 |cx, this, args| lazy(cx, this, args, Does::FlatMap);
    "toArray" 0 |cx, this, _| {
        let mut out = Vec::new();
        eager(cx, this, |x, _| { out.push(x); Ok(None) })?;
        Ok(cx.array(out))
    };
    "forEach" 1 |cx, this, args| {
        let f = function_of(cx, this, args)?;
        eager(cx, this, |x, i| cx.call(f, V::Undef, &[x, V::Num(i)]).map(|_| None))?;
        Ok(V::Undef)
    };
    "some" 1 |cx, this, args| {
        let f = function_of(cx, this, args)?;
        let found = eager(cx, this, |x, i| Ok(cx.call(f, V::Undef, &[x, V::Num(i)])?.truthy().then_some(x)))?;
        Ok(V::Bool(found.is_some()))
    };
    "every" 1 |cx, this, args| {
        let f = function_of(cx, this, args)?;
        let found = eager(cx, this, |x, i| Ok((!cx.call(f, V::Undef, &[x, V::Num(i)])?.truthy()).then_some(x)))?;
        Ok(V::Bool(found.is_none()))
    };
    "find" 1 |cx, this, args| {
        let f = function_of(cx, this, args)?;
        let found = eager(cx, this, |x, i| Ok(cx.call(f, V::Undef, &[x, V::Num(i)])?.truthy().then_some(x)))?;
        Ok(found.unwrap_or_default())
    };
    "reduce" 1 |cx, this, args| {
        let f = function_of(cx, this, args)?;
        let mut acc = args.get(1).copied();
        eager(cx, this, |x, i| {
            acc = Some(match acc {
                None => x,
                Some(a) => cx.call(f, V::Undef, &[a, x, V::Num(i)])?,
            });
            Ok(None)
        })?;
        match acc {
            Some(a) => Ok(a),
            None => cx.type_error("Reduce of empty iterator with no initial value"),
        }
    };
};

static HELPER: &[FnInfo] = methods! {
    "next" 0 |cx, this, _| {
        let r = cx.step_object(this)?;
        Ok(cx.iter_result(r.unwrap_or_default(), r.is_none()))
    };
    "return" 0 |cx, this, _| {
        cx.close_object(this)?;
        Ok(cx.iter_result(V::Undef, true))
    };
};

static STATICS: &[FnInfo] = methods! {
    "from" 1 |cx, _, args| {
        let v = arg(args, 0);
        if !matches!(v, V::Obj(_) | V::Str(_)) {
            return cx.type_error("Iterator.from needs an object or a string");
        }
        let f = cx.get_atom(v, cx.names.iterator)?;
        let it = if f.nullish() { v } else { cx.call(f, v, &[])? };
        let (o, next) = direct(cx, it)?;
        let base = cx.proto(P::Iterator);
        let mut at = o.proto();
        while let Some(p) = at {
            if std::ptr::eq(p, base) {
                return Ok(it);
            }
            at = p.proto();
        }
        Ok(cx.helper(Does::Wrap, o, next, V::Undef, 0.0))
    };
};

static CONSTRUCTOR: FnInfo = FnInfo::new(
    "Iterator",
    |cx, _, _, _| {
        // Only for classes that extend it.
        let target = cx.new_target.get();
        if target.obj().is_none() {
            return cx.type_error("Abstract class Iterator not directly constructable");
        }
        Ok(V::Obj(cx.alloc_new(P::Iterator, Kind::Plain)?))
    },
    0,
    FnKind::Ctor,
);
