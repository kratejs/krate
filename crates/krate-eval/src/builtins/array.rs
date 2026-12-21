//! Array constructor, Array.prototype and builtin iterators.

use std::cmp::Ordering;

use super::{Native, arg, key};
use crate::interp::{Evaluator, R};
use crate::strings::cmp_utf16;
use crate::value::{IterKind, IterState, JsStr, Obj, ObjectKind, Value};

/// The receiver as an Array object. Array-likes decline.
fn this_array<'a>(ev: &mut Evaluator<'a, '_>, this: &Value<'a>) -> R<'a, Obj<'a>> {
    match this {
        Value::Object(o) if matches!(o.borrow().kind, ObjectKind::Array(_)) => Ok(o.clone()),
        Value::Undefined | Value::Null => Err(ev.type_error()),
        Value::Unknown => Err(ev.decline("unknown receiver")),
        _ => Err(ev.decline("array method on non-array")),
    }
}

pub(crate) fn len(o: &Obj<'_>) -> usize {
    match &o.borrow().kind {
        ObjectKind::Array(items) => items.len(),
        _ => 0,
    }
}

/// The element at `i`, or None for a hole or out of range.
pub(crate) fn element<'a>(o: &Obj<'a>, i: usize) -> Option<Value<'a>> {
    match &o.borrow().kind {
        ObjectKind::Array(items) => items.get(i).cloned().flatten(),
        _ => None,
    }
}

fn callback<'a>(ev: &mut Evaluator<'a, '_>, f: &Value<'a>) -> R<'a, ()> {
    if ev.is_callable(f) {
        Ok(())
    } else if f.is_unknown() {
        Err(ev.decline("unknown callback"))
    } else {
        Err(ev.type_error())
    }
}

/// Checks that an array may change its elements and length.
fn mutable<'a>(ev: &mut Evaluator<'a, '_>, o: &Obj<'a>) -> R<'a, ()> {
    ev.writable(o)?;
    let d = o.borrow();
    if d.frozen || !d.extensible {
        drop(d);
        return Err(ev.type_error());
    }
    Ok(())
}

fn with_items<'a, T>(o: &Obj<'a>, f: impl FnOnce(&mut Vec<Option<Value<'a>>>) -> T) -> T {
    match &mut o.borrow_mut().kind {
        ObjectKind::Array(items) => f(items),
        _ => f(&mut Vec::new()),
    }
}

fn num<'a>(n: usize) -> Value<'a> {
    Value::Number(n as f64)
}

/// Recognize a key comparison instead of constructing a quadratic proof
/// table. Only simple parameters and identical, own data-property paths are
/// allowed, including stable host fields. Never run user getters or execute
/// JavaScript comparisons inside the Rust sort.
fn large_sort<'a>(
    ev: &mut Evaluator<'a, '_>,
    values: &mut [Value<'a>],
    cmp: &Value<'a>,
) -> R<'a, ()> {
    use crate::value::{FuncNode, Slot};
    use oxc_ast::ast::{BindingPattern, Expression, FormalParameter};
    use oxc_syntax::operator::{BinaryOperator, UnaryOperator};

    fn param<'a>(p: &'a FormalParameter<'a>) -> Option<&'a str> {
        let BindingPattern::BindingIdentifier(id) = &p.pattern else {
            return None;
        };
        p.initializer.is_none().then_some(id.name.as_str())
    }
    fn path<'a>(mut e: &'a Expression<'a>) -> Option<(&'a str, Vec<&'a str>)> {
        let mut keys = Vec::new();
        loop {
            match e.get_inner_expression() {
                Expression::Identifier(id) => return Some((id.name.as_str(), keys)),
                Expression::StaticMemberExpression(m) if !m.optional => {
                    keys.push(m.property.name.as_str());
                    e = &m.object;
                }
                _ => return None,
            }
        }
    }
    fn sign(e: &Expression<'_>) -> Option<bool> {
        match e.get_inner_expression() {
            Expression::NumericLiteral(n) if n.value == 1.0 => Some(true),
            Expression::UnaryExpression(u)
                if u.operator == UnaryOperator::UnaryNegation
                    && matches!(u.argument.get_inner_expression(), Expression::NumericLiteral(n) if n.value == 1.0) =>
            {
                Some(false)
            }
            _ => None,
        }
    }

    let decline = "comparator sort too large to verify";
    let Some(FuncNode::Arrow(f)) = cmp.as_object().and_then(|o| o.function_node()) else {
        return Err(ev.decline(decline));
    };
    let [a, b] = f.params.items.as_slice() else {
        return Err(ev.decline(decline));
    };
    if f.r#async || f.params.rest.is_some() {
        return Err(ev.decline(decline));
    }
    let (left, right, numeric, reverse) =
        match f.get_expression().map(Expression::get_inner_expression) {
            Some(Expression::BinaryExpression(e)) if e.operator == BinaryOperator::Subtraction => {
                (&e.left, &e.right, true, false)
            }
            Some(Expression::ConditionalExpression(e)) => {
                let Expression::BinaryExpression(test) = e.test.get_inner_expression() else {
                    return Err(ev.decline(decline));
                };
                let Some(positive) = sign(&e.consequent) else {
                    return Err(ev.decline(decline));
                };
                if sign(&e.alternate) != Some(!positive) {
                    return Err(ev.decline(decline));
                }
                let rev = match test.operator {
                    BinaryOperator::LessThan => positive,
                    BinaryOperator::GreaterThan => !positive,
                    _ => return Err(ev.decline(decline)),
                };
                (&test.left, &test.right, false, rev)
            }
            _ => return Err(ev.decline(decline)),
        };
    let (l, keys) = path(left).ok_or_else(|| ev.decline(decline))?;
    let (r, other) = path(right).ok_or_else(|| ev.decline(decline))?;
    if l == r || keys != other {
        return Err(ev.decline(decline));
    }
    let reversed_args = match (param(a), param(b)) {
        (Some(x), Some(y)) if x == l && y == r => false,
        (Some(x), Some(y)) if x == r && y == l => true,
        _ => return Err(ev.decline(decline)),
    };
    ev.tick(values.len() as u64 * (values.len().ilog2() as u64 + 1 + keys.len() as u64))?;
    let mut order = Vec::with_capacity(values.len());
    for (i, value) in values.iter().enumerate() {
        let mut v = value.clone();
        for &key in keys.iter().rev() {
            let Value::Object(o) = v else {
                return Err(ev.decline(decline));
            };
            v = match ev.own_lookup(&o, &JsStr::Borrowed(key))? {
                Some(Slot::Data(next)) => next,
                Some(Slot::Accessor { get: Some(get), .. })
                    if get
                        .as_object()
                        .and_then(|g| g.host_function())
                        .is_some_and(|h| h.0.is_stable_getter()) =>
                {
                    ev.call(&get, Value::Object(o), &[])?
                }
                _ => return Err(ev.decline(decline)),
            };
        }
        match &v {
            Value::Number(n) if n.is_finite() => (),
            Value::String(_) if !numeric => (),
            _ => return Err(ev.decline(decline)),
        }
        if let Some((_, first)) = order.first()
            && std::mem::discriminant(first) != std::mem::discriminant(&v)
        {
            return Err(ev.decline(decline));
        }
        order.push((i, v));
    }
    let compare = |a: &Value<'a>, b: &Value<'a>| match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.partial_cmp(b).expect("finite keys"),
        (Value::String(a), Value::String(b)) => cmp_utf16(a, b),
        _ => unreachable!("homogeneous keys"),
    };
    order.sort_by(|(_, a), (_, b)| {
        let ord = compare(a, b);
        if reverse ^ reversed_args {
            ord.reverse()
        } else {
            ord
        }
    });
    // A two-branch comparator returning +/-1 is inconsistent on ties.
    if !numeric && order.windows(2).any(|w| compare(&w[0].1, &w[1].1).is_eq()) {
        return Err(ev.decline("inconsistent comparator"));
    }
    let original = values.to_vec();
    for (v, (i, _)) in values.iter_mut().zip(order) {
        *v = original[i].clone();
    }
    Ok(())
}

/// The default sort order and SortCompare with a comparator.
fn sort_values<'a>(
    ev: &mut Evaluator<'a, '_>,
    values: Vec<Value<'a>>,
    cmp: &Value<'a>,
) -> R<'a, Vec<Value<'a>>> {
    let (mut defined, undefs): (Vec<Value<'a>>, Vec<Value<'a>>) = values
        .into_iter()
        .partition(|v| !matches!(v, Value::Undefined));
    let n = defined.len();
    if matches!(cmp, Value::Undefined) {
        let mut keyed = Vec::with_capacity(n);
        for v in defined {
            let s = ev.to_string(&v)?;
            keyed.push((s, v));
        }
        ev.tick((n as u64) * 4)?;
        keyed.sort_by(|a, b| cmp_utf16(&a.0, &b.0));
        defined = keyed.into_iter().map(|(_, v)| v).collect();
    } else {
        // The comparator's call order is engine-specific, so it must be
        // pure and consistent; then any stable sort yields the result
        // every engine does.
        if n > 256 {
            large_sort(ev, &mut defined, cmp)?;
            defined.extend(undefs);
            return Ok(defined);
        }
        let prev = ev.begin_pure();
        let result = (|| {
            let mut table = vec![vec![0i8; n]; n];
            for i in 0..n {
                for j in 0..n {
                    if i == j {
                        continue;
                    }
                    let r = ev.call(
                        cmp,
                        Value::Undefined,
                        &[defined[i].clone(), defined[j].clone()],
                    )?;
                    let r = ev.to_number(&r)?;
                    table[i][j] = if r < 0.0 {
                        -1
                    } else if r > 0.0 {
                        1
                    } else {
                        0
                    };
                }
            }
            for (i, row) in table.iter().enumerate() {
                for (j, &x) in row.iter().enumerate() {
                    if i != j && x != -table[j][i] {
                        return Err(ev.decline("inconsistent comparator"));
                    }
                }
            }
            let mut order: Vec<usize> = (0..n).collect();
            order.sort_by(|&a, &b| match table[a][b] {
                -1 => Ordering::Less,
                1 => Ordering::Greater,
                _ => a.cmp(&b),
            });
            // The stable order must agree with every pair, which also
            // proves the relation is transitive.
            for x in 0..n {
                for y in x + 1..n {
                    let (a, b) = (order[x], order[y]);
                    let ok = table[a][b] < 0 || (table[a][b] == 0 && a < b);
                    if !ok {
                        return Err(ev.decline("inconsistent comparator"));
                    }
                }
            }
            Ok(order)
        })();
        ev.end_pure(prev);
        let order = result?;
        let mut slots: Vec<Option<Value<'a>>> = defined.into_iter().map(Some).collect();
        defined = order.into_iter().filter_map(|i| slots[i].take()).collect();
    }
    defined.extend(undefs);
    Ok(defined)
}

fn sort_comparator<'a>(ev: &mut Evaluator<'a, '_>, cmp: &Value<'a>) -> R<'a, ()> {
    if matches!(cmp, Value::Undefined) || ev.is_callable(cmp) {
        Ok(())
    } else if cmp.is_unknown() {
        Err(ev.decline("unknown comparator"))
    } else {
        Err(ev.type_error())
    }
}

fn join<'a>(ev: &mut Evaluator<'a, '_>, o: &Obj<'a>, sep: &str) -> R<'a> {
    if ev.joining.iter().any(|p| *p == o.ptr()) {
        return Err(ev.decline("cyclic join"));
    }
    ev.joining.push(o.ptr());
    let r = (|| {
        let n = len(o);
        let mut out = String::new();
        for i in 0..n {
            if i > 0 {
                out.push_str(sep);
            }
            let v = element(o, i).unwrap_or(Value::Undefined);
            if !v.is_nullish() {
                let s = ev.to_string(&v)?;
                out.push_str(&s);
            }
            ev.check_string_len(out.len())?;
        }
        ev.new_string(out)
    })();
    ev.joining.pop();
    r
}

fn flatten_into<'a>(
    ev: &mut Evaluator<'a, '_>,
    out: &mut Vec<Option<Value<'a>>>,
    src: &Obj<'a>,
    depth: f64,
) -> R<'a, ()> {
    let n = len(src);
    for i in 0..n {
        ev.tick(1)?;
        let Some(v) = element(src, i) else { continue };
        if depth > 0.0
            && let Value::Object(inner) = &v
            && matches!(inner.borrow().kind, ObjectKind::Array(_))
        {
            ev.enter()?;
            let r = flatten_into(ev, out, inner, depth - 1.0);
            ev.leave();
            r?;
            continue;
        }
        if v.is_unknown() && depth > 0.0 {
            return Err(ev.decline("flatten unknown value"));
        }
        out.push(Some(v));
    }
    if out.len() > ev.ctx.limits().max_array_len {
        return Err(ev.decline("array too long"));
    }
    Ok(())
}

pub(crate) fn call<'a>(
    ev: &mut Evaluator<'a, '_>,
    n: Native,
    this: &Value<'a>,
    args: &[Value<'a>],
) -> R<'a> {
    let a0 = arg(args, 0);
    let a1 = arg(args, 1);
    match n {
        Native::ArrayCtor => {
            if args.len() == 1 {
                if let Value::Number(x) = a0 {
                    let l = crate::number::to_uint32(x);
                    if f64::from(l) != x {
                        return Err(ev.range_error());
                    }
                    if l as usize > ev.ctx.limits().max_array_len {
                        return Err(ev.decline("array too long"));
                    }
                    return ev.new_array(vec![None; l as usize]);
                }
                ev.known(&a0)?;
            }
            ev.new_array_values(args.to_vec())
        }
        Native::ArrayIsArray => match &a0 {
            Value::Object(_) if ev.not_jsx(&a0).is_err() => Err(ev.decline("JSX value")),
            Value::Object(o) => Ok(Value::Bool(matches!(o.borrow().kind, ObjectKind::Array(_)))),
            Value::Intrinsic(super::Intrinsic::ArrayPrototype) => Ok(Value::Bool(true)),
            Value::Unknown => Err(ev.decline("unknown value")),
            _ => Ok(Value::Bool(false)),
        },
        Native::ArrayOf => ev.new_array_values(args.to_vec()),
        Native::ArrayFrom => {
            let map = a1;
            if !matches!(map, Value::Undefined) {
                callback(ev, &map)?;
            }
            let iterable = match &a0 {
                Value::String(_) => true,
                Value::Object(o) => matches!(
                    o.borrow().kind,
                    ObjectKind::Array(_)
                        | ObjectKind::Map(_)
                        | ObjectKind::Set(_)
                        | ObjectKind::Iterator(_)
                ),
                Value::Undefined | Value::Null => return Err(ev.type_error()),
                Value::Unknown => return Err(ev.decline("unknown value")),
                Value::Native(_) | Value::Intrinsic(_) => {
                    return Err(ev.decline("Array.from builtin"));
                }
                _ => false,
            };
            let mut out = Vec::new();
            if iterable {
                let it = ev.get_iterator(&a0)?;
                let mut i = 0usize;
                while let Some(v) = ev.iter_step(&it)? {
                    let v = if matches!(map, Value::Undefined) {
                        v
                    } else {
                        ev.call(&map, arg(args, 2), &[v, num(i)])?
                    };
                    out.push(v);
                    i += 1;
                    if out.len() > ev.ctx.limits().max_array_len {
                        return Err(ev.decline("array too long"));
                    }
                }
            } else {
                let length = match &a0 {
                    Value::Object(_) => {
                        let l = ev.get(&a0, &key("length"))?;
                        let l = ev.to_integer(&l)?;
                        l.clamp(0.0, 9007199254740991.0)
                    }
                    _ => 0.0,
                };
                if length > ev.ctx.limits().max_array_len as f64 {
                    return Err(ev.decline("array too long"));
                }
                ev.charge(length as usize)?;
                for i in 0..length as usize {
                    let k = ev.alloc_usize(i);
                    let v = ev.get(&a0, &k)?;
                    let v = if matches!(map, Value::Undefined) {
                        v
                    } else {
                        ev.call(&map, arg(args, 2), &[v, num(i)])?
                    };
                    out.push(v);
                }
            }
            ev.new_array_values(out)
        }
        _ => {
            let o = this_array(ev, this)?;
            proto_method(ev, n, &o, args)
        }
    }
}

fn proto_method<'a>(
    ev: &mut Evaluator<'a, '_>,
    n: Native,
    o: &Obj<'a>,
    args: &[Value<'a>],
) -> R<'a> {
    let a0 = arg(args, 0);
    let a1 = arg(args, 1);
    let ov = Value::Object(o.clone());
    let length = len(o);
    match n {
        Native::ArrayAt => {
            let i = ev.to_integer(&a0)?;
            let k = if i < 0.0 { length as f64 + i } else { i };
            if k < 0.0 || k >= length as f64 {
                return Ok(Value::Undefined);
            }
            Ok(element(o, k as usize).unwrap_or(Value::Undefined))
        }
        Native::ArrayConcat => {
            let mut out: Vec<Option<Value<'a>>> = match &o.borrow().kind {
                ObjectKind::Array(items) => items.clone(),
                _ => Vec::new(),
            };
            for a in args {
                match a {
                    Value::Object(x) if matches!(x.borrow().kind, ObjectKind::Array(_)) => {
                        if let ObjectKind::Array(items) = &x.borrow().kind {
                            out.extend(items.iter().cloned());
                        }
                    }
                    Value::Unknown => return Err(ev.decline("concat unknown value")),
                    v => out.push(Some(v.clone())),
                }
            }
            ev.new_array(out)
        }
        Native::ArrayEntries | Native::ArrayKeys | Native::ArrayValues => {
            let kind = match n {
                Native::ArrayEntries => IterKind::Entries,
                Native::ArrayKeys => IterKind::Keys,
                _ => IterKind::Values,
            };
            Ok(ev.new_iterator(IterState::Array {
                target: ov,
                index: 0,
                kind,
                done: false,
            }))
        }
        Native::ArrayEvery
        | Native::ArraySome
        | Native::ArrayForEach
        | Native::ArrayMap
        | Native::ArrayFilter
        | Native::ArrayFlatMap => {
            callback(ev, &a0)?;
            let mut mapped: Vec<Option<Value<'a>>> = if n == Native::ArrayMap {
                vec![None; length]
            } else {
                Vec::new()
            };
            ev.charge(mapped.len())?;
            for i in 0..length {
                ev.tick(1)?;
                let Some(v) = element(o, i) else { continue };
                let r = ev.call(&a0, a1.clone(), &[v.clone(), num(i), ov.clone()])?;
                match n {
                    Native::ArrayEvery => {
                        if !ev.to_boolean(&r)? {
                            return Ok(Value::Bool(false));
                        }
                    }
                    Native::ArraySome => {
                        if ev.to_boolean(&r)? {
                            return Ok(Value::Bool(true));
                        }
                    }
                    Native::ArrayMap => mapped[i] = Some(r),
                    Native::ArrayFilter => {
                        if ev.to_boolean(&r)? {
                            mapped.push(Some(v));
                        }
                    }
                    Native::ArrayFlatMap => match &r {
                        Value::Object(inner)
                            if matches!(inner.borrow().kind, ObjectKind::Array(_)) =>
                        {
                            flatten_into(ev, &mut mapped, inner, 0.0)?;
                        }
                        Value::Unknown => return Err(ev.decline("flatMap unknown value")),
                        _ => mapped.push(Some(r)),
                    },
                    _ => {}
                }
            }
            match n {
                Native::ArrayEvery => Ok(Value::Bool(true)),
                Native::ArraySome => Ok(Value::Bool(false)),
                Native::ArrayForEach => Ok(Value::Undefined),
                _ => ev.new_array(mapped),
            }
        }
        Native::ArrayFind
        | Native::ArrayFindIndex
        | Native::ArrayFindLast
        | Native::ArrayFindLastIndex => {
            callback(ev, &a0)?;
            let rev = matches!(n, Native::ArrayFindLast | Native::ArrayFindLastIndex);
            for step in 0..length {
                ev.tick(1)?;
                let i = if rev { length - 1 - step } else { step };
                let v = element(o, i).unwrap_or(Value::Undefined);
                let r = ev.call(&a0, a1.clone(), &[v.clone(), num(i), ov.clone()])?;
                if ev.to_boolean(&r)? {
                    return Ok(match n {
                        Native::ArrayFind | Native::ArrayFindLast => v,
                        _ => num(i),
                    });
                }
            }
            Ok(match n {
                Native::ArrayFind | Native::ArrayFindLast => Value::Undefined,
                _ => Value::Number(-1.0),
            })
        }
        Native::ArrayReduce | Native::ArrayReduceRight => {
            callback(ev, &a0)?;
            let rev = n == Native::ArrayReduceRight;
            let idx = |step: usize| if rev { length - 1 - step } else { step };
            let mut step = 0;
            let mut acc = if args.len() >= 2 {
                a1
            } else {
                loop {
                    if step >= length {
                        return Err(ev.type_error());
                    }
                    let i = idx(step);
                    step += 1;
                    if let Some(v) = element(o, i) {
                        break v;
                    }
                }
            };
            while step < length {
                ev.tick(1)?;
                let i = idx(step);
                step += 1;
                let Some(v) = element(o, i) else { continue };
                acc = ev.call(&a0, Value::Undefined, &[acc, v, num(i), ov.clone()])?;
            }
            Ok(acc)
        }
        Native::ArrayFill => {
            mutable(ev, o)?;
            let start = ev.relative_index(&a1, length, 0)?;
            let end = ev.relative_index(&arg(args, 2), length, length)?;
            with_items(o, |items| {
                for slot in items.iter_mut().take(end).skip(start) {
                    *slot = Some(a0.clone());
                }
            });
            Ok(ov)
        }
        Native::ArrayFlat => {
            let depth = match a0 {
                Value::Undefined => 1.0,
                d => ev.to_integer(&d)?.max(0.0),
            };
            let mut out = Vec::new();
            flatten_into(ev, &mut out, o, depth)?;
            ev.new_array(out)
        }
        Native::ArrayIncludes | Native::ArrayIndexOf => {
            if length == 0 {
                return Ok(if n == Native::ArrayIncludes {
                    Value::Bool(false)
                } else {
                    Value::Number(-1.0)
                });
            }
            let start = ev.relative_index(&a1, length, 0)?;
            ev.known(&a0)?;
            for i in start..length {
                ev.tick(1)?;
                let v = element(o, i);
                if n == Native::ArrayIncludes {
                    let v = v.unwrap_or(Value::Undefined);
                    ev.known(&v)?;
                    if v.same_value_zero(&a0) {
                        return Ok(Value::Bool(true));
                    }
                } else if let Some(v) = v {
                    ev.known(&v)?;
                    if v.strict_equals(&a0) {
                        return Ok(num(i));
                    }
                }
            }
            Ok(if n == Native::ArrayIncludes {
                Value::Bool(false)
            } else {
                Value::Number(-1.0)
            })
        }
        Native::ArrayLastIndexOf => {
            if length == 0 {
                return Ok(Value::Number(-1.0));
            }
            let from = if args.len() >= 2 {
                let f = ev.to_integer(&a1)?;
                if f < 0.0 {
                    length as f64 + f
                } else {
                    f.min(length as f64 - 1.0)
                }
            } else {
                length as f64 - 1.0
            };
            ev.known(&a0)?;
            if from < 0.0 {
                return Ok(Value::Number(-1.0));
            }
            for i in (0..=from as usize).rev() {
                ev.tick(1)?;
                if let Some(v) = element(o, i) {
                    ev.known(&v)?;
                    if v.strict_equals(&a0) {
                        return Ok(num(i));
                    }
                }
            }
            Ok(Value::Number(-1.0))
        }
        Native::ArrayJoin | Native::ArrayToString => {
            let sep = match (n, &a0) {
                (Native::ArrayJoin, Value::Undefined) | (Native::ArrayToString, _) => {
                    JsStr::Borrowed(",")
                }
                _ => ev.to_string(&a0)?,
            };
            join(ev, o, &sep)
        }
        Native::ArrayPop => {
            mutable(ev, o)?;
            Ok(with_items(o, |items| items.pop().flatten()).unwrap_or(Value::Undefined))
        }
        Native::ArrayPush => {
            mutable(ev, o)?;
            if length + args.len() > ev.ctx.limits().max_array_len {
                return Err(ev.decline("array too long"));
            }
            ev.charge(args.len())?;
            let n = with_items(o, |items| {
                items.extend(args.iter().cloned().map(Some));
                items.len()
            });
            Ok(num(n))
        }
        Native::ArrayShift => {
            mutable(ev, o)?;
            ev.tick(length as u64)?;
            Ok(with_items(o, |items| {
                if items.is_empty() {
                    None
                } else {
                    items.remove(0)
                }
            })
            .unwrap_or(Value::Undefined))
        }
        Native::ArrayUnshift => {
            mutable(ev, o)?;
            if length + args.len() > ev.ctx.limits().max_array_len {
                return Err(ev.decline("array too long"));
            }
            ev.charge(args.len())?;
            ev.tick(length as u64)?;
            let n = with_items(o, |items| {
                items.splice(0..0, args.iter().cloned().map(Some));
                items.len()
            });
            Ok(num(n))
        }
        Native::ArrayReverse => {
            ev.writable(o)?;
            if o.borrow().frozen && length > 1 {
                return Err(ev.type_error());
            }
            with_items(o, |items| items.reverse());
            Ok(ov)
        }
        Native::ArraySlice => {
            let start = ev.relative_index(&a0, length, 0)?;
            let end = ev.relative_index(&a1, length, length)?;
            let out = match &o.borrow().kind {
                ObjectKind::Array(items) if start < end => items[start..end].to_vec(),
                _ => Vec::new(),
            };
            ev.new_array(out)
        }
        Native::ArraySort => {
            sort_comparator(ev, &a0)?;
            ev.writable(o)?;
            let values: Vec<Value<'a>> = match &o.borrow().kind {
                ObjectKind::Array(items) => items.iter().flatten().cloned().collect(),
                _ => Vec::new(),
            };
            for v in &values {
                ev.known(v)?;
            }
            let sorted = sort_values(ev, values, &a0)?;
            if o.borrow().frozen && length > 0 {
                return Err(ev.type_error());
            }
            with_items(o, |items| {
                let total = items.len();
                let mut new: Vec<Option<Value<'a>>> = sorted.into_iter().map(Some).collect();
                new.resize(total, None);
                *items = new;
            });
            Ok(ov)
        }
        Native::ArraySplice | Native::ArrayToSpliced => {
            let start = ev.relative_index(&a0, length, 0)?;
            let delete = match args.len() {
                0 => 0,
                1 => length - start,
                _ => {
                    let d = ev.to_integer(&a1)?;
                    d.clamp(0.0, (length - start) as f64) as usize
                }
            };
            let inserted: Vec<Value<'a>> = args.iter().skip(2).cloned().collect();
            if length - delete + inserted.len() > ev.ctx.limits().max_array_len {
                return Err(ev.decline("array too long"));
            }
            ev.charge(inserted.len())?;
            ev.tick(length as u64)?;
            if n == Native::ArrayToSpliced {
                let mut out: Vec<Option<Value<'a>>> =
                    Vec::with_capacity(length - delete + inserted.len());
                for i in 0..start {
                    out.push(Some(element(o, i).unwrap_or(Value::Undefined)));
                }
                out.extend(inserted.into_iter().map(Some));
                for i in start + delete..length {
                    out.push(Some(element(o, i).unwrap_or(Value::Undefined)));
                }
                return ev.new_array(out);
            }
            mutable(ev, o)?;
            let removed = with_items(o, |items| {
                items
                    .splice(start..start + delete, inserted.into_iter().map(Some))
                    .collect::<Vec<_>>()
            });
            ev.new_array(removed)
        }
        Native::ArrayToReversed => {
            let mut out: Vec<Option<Value<'a>>> = (0..length)
                .map(|i| Some(element(o, i).unwrap_or(Value::Undefined)))
                .collect();
            out.reverse();
            ev.new_array(out)
        }
        Native::ArrayToSorted => {
            sort_comparator(ev, &a0)?;
            let values: Vec<Value<'a>> = (0..length)
                .map(|i| element(o, i).unwrap_or(Value::Undefined))
                .collect();
            for v in &values {
                ev.known(v)?;
            }
            let sorted = sort_values(ev, values, &a0)?;
            ev.new_array_values(sorted)
        }
        Native::ArrayWith => {
            let i = ev.to_integer(&a0)?;
            let k = if i < 0.0 { length as f64 + i } else { i };
            if k < 0.0 || k >= length as f64 {
                return Err(ev.range_error());
            }
            let mut out: Vec<Option<Value<'a>>> = (0..length)
                .map(|i| Some(element(o, i).unwrap_or(Value::Undefined)))
                .collect();
            out[k as usize] = Some(a1);
            ev.new_array(out)
        }
        _ => Err(ev.decline("unimplemented builtin")),
    }
}

/// One step of a builtin iterator.
pub(crate) fn iterator_next<'a>(
    ev: &mut Evaluator<'a, '_>,
    it: &Obj<'a>,
) -> R<'a, Option<Value<'a>>> {
    enum Step<'a> {
        Done,
        Array(Value<'a>, usize, IterKind),
        Value(Value<'a>),
        Entry(Value<'a>, Value<'a>),
    }
    let step = {
        let mut d = it.borrow_mut();
        let ObjectKind::Iterator(state) = &mut d.kind else {
            drop(d);
            return Err(ev.decline("not a builtin iterator"));
        };
        match state {
            IterState::Array {
                target,
                index,
                kind,
                done,
            } => {
                let n = match target {
                    Value::Object(o) => len(o),
                    _ => 0,
                };
                if *done || *index >= n {
                    *done = true;
                    Step::Done
                } else {
                    let i = *index;
                    *index += 1;
                    Step::Array(target.clone(), i, *kind)
                }
            }
            IterState::String { s, pos } => match s[*pos..].chars().next() {
                Some(c) => {
                    *pos += c.len_utf8();
                    Step::Value(Value::String(JsStr::from(c.to_string())))
                }
                None => Step::Done,
            },
            IterState::Map {
                target,
                index,
                kind,
                done,
            }
            | IterState::Set {
                target,
                index,
                kind,
                done,
            } => {
                let mut out = Step::Done;
                if !*done {
                    let td = target.borrow();
                    if let ObjectKind::Map(c) | ObjectKind::Set(c) = &td.kind {
                        while *index < c.entries.len() {
                            let i = *index;
                            *index += 1;
                            if let Some((k, v)) = &c.entries[i] {
                                out = match kind {
                                    IterKind::Keys => Step::Value(k.clone()),
                                    IterKind::Values => Step::Value(v.clone()),
                                    IterKind::Entries => Step::Entry(k.clone(), v.clone()),
                                };
                                break;
                            }
                        }
                    }
                }
                if matches!(out, Step::Done) {
                    *done = true;
                }
                out
            }
            IterState::List { items, index } => {
                if *index < items.len() {
                    *index += 1;
                    Step::Value(items[*index - 1].clone())
                } else {
                    Step::Done
                }
            }
        }
    };
    Ok(match step {
        Step::Done => None,
        Step::Value(v) => Some(v),
        Step::Entry(k, v) => Some(ev.new_array_values(vec![k, v])?),
        Step::Array(target, i, kind) => {
            let Value::Object(o) = &target else {
                return Ok(None);
            };
            let v = element(o, i).unwrap_or(Value::Undefined);
            Some(match kind {
                IterKind::Keys => num(i),
                IterKind::Values => v,
                IterKind::Entries => ev.new_array_values(vec![num(i), v])?,
            })
        }
    })
}

/// Iterator.prototype methods and %ArrayIteratorPrototype%.next.
pub(crate) fn call_iterator<'a>(
    ev: &mut Evaluator<'a, '_>,
    n: Native,
    this: &Value<'a>,
    args: &[Value<'a>],
) -> R<'a> {
    let it = match this {
        Value::Object(o) if matches!(o.borrow().kind, ObjectKind::Iterator(_)) => o.clone(),
        Value::Unknown => return Err(ev.decline("unknown receiver")),
        Value::Object(_) => return Err(ev.decline("iterator method on non-builtin iterator")),
        _ => return Err(ev.type_error()),
    };
    let f = arg(args, 0);
    if n != Native::IterNext && n != Native::IterToArray && n != Native::IterReduce {
        callback(ev, &f)?;
    }
    match n {
        Native::IterNext => {
            let step = ev.iter_step(&it)?;
            let obj = ev.plain_object();
            let (value, done) = match step {
                Some(v) => (v, false),
                None => (Value::Undefined, true),
            };
            ev.define(&obj, key("value"), value)?;
            ev.define(&obj, key("done"), Value::Bool(done))?;
            Ok(Value::Object(obj))
        }
        Native::IterToArray => {
            let mut out = Vec::new();
            while let Some(v) = ev.iter_step(&it)? {
                out.push(v);
                if out.len() > ev.ctx.limits().max_array_len {
                    return Err(ev.decline("array too long"));
                }
            }
            ev.new_array_values(out)
        }
        Native::IterReduce => {
            callback(ev, &f)?;
            let mut counter = 0usize;
            let mut acc = if args.len() >= 2 {
                arg(args, 1)
            } else {
                match ev.iter_step(&it)? {
                    Some(v) => {
                        counter = 1;
                        v
                    }
                    None => return Err(ev.type_error()),
                }
            };
            while let Some(v) = ev.iter_step(&it)? {
                acc = ev.call(&f, Value::Undefined, &[acc, v, num(counter)])?;
                counter += 1;
            }
            Ok(acc)
        }
        Native::IterForEach | Native::IterSome | Native::IterEvery | Native::IterFind => {
            let mut counter = 0usize;
            while let Some(v) = ev.iter_step(&it)? {
                let r = ev.call(&f, Value::Undefined, &[v.clone(), num(counter)])?;
                counter += 1;
                match n {
                    Native::IterSome if ev.to_boolean(&r)? => return Ok(Value::Bool(true)),
                    Native::IterEvery if !ev.to_boolean(&r)? => return Ok(Value::Bool(false)),
                    Native::IterFind if ev.to_boolean(&r)? => return Ok(v),
                    _ => {}
                }
            }
            Ok(match n {
                Native::IterSome => Value::Bool(false),
                Native::IterEvery => Value::Bool(true),
                _ => Value::Undefined,
            })
        }
        _ => Err(ev.decline("unimplemented builtin")),
    }
}
