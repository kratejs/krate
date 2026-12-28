//! Object constructor, Object.prototype and Function.prototype.

use std::rc::Rc;

use super::{ErrorKind, Intrinsic, Native, arg, intrinsic_proto, key};
use crate::interp::{Evaluator, R};
use crate::strings::utf16_len;
use crate::value::{BoundFunction, IterState, JsStr, Obj, ObjectKind, Prop, Slot, Value};

/// The object for ToObject on an object-like value; primitives other than
/// strings decline (wrapper objects are not modelled).
fn require_object<'a>(ev: &mut Evaluator<'a, '_>, v: &Value<'a>) -> R<'a, Obj<'a>> {
    match v {
        Value::Object(o) => Ok(o.clone()),
        Value::Undefined | Value::Null => Err(ev.type_error()),
        Value::Unknown => Err(ev.decline("unknown value")),
        _ => Err(ev.decline("wrapper object")),
    }
}

/// Own enumerable string keys of ToObject(v).
pub(super) fn enumerable_keys<'a>(ev: &mut Evaluator<'a, '_>, v: &Value<'a>) -> R<'a, Vec<JsStr<'a>>> {
    match v {
        Value::Object(o) => ev.own_keys(o, true),
        Value::String(s) => Ok((0..utf16_len(s)).map(|i| ev.alloc_usize(i)).collect()),
        Value::Number(_) | Value::Bool(_) | Value::BigInt(_) => Ok(Vec::new()),
        Value::Undefined | Value::Null => Err(ev.type_error()),
        Value::Unknown => Err(ev.decline("unknown value")),
        Value::Native(_) | Value::Intrinsic(_) => Err(ev.decline("keys of builtin")),
    }
}

fn has_own<'a>(ev: &mut Evaluator<'a, '_>, v: &Value<'a>, k: &JsStr<'a>) -> R<'a, bool> {
    match v {
        Value::Object(o) => Ok(ev.own_lookup(o, k)?.is_some()),
        Value::String(s) => Ok(k.as_str() == "length"
            || crate::number::array_index(k).is_some_and(|i| (i as usize) < utf16_len(s))),
        Value::Number(_) | Value::Bool(_) | Value::BigInt(_) => Ok(false),
        Value::Undefined | Value::Null => Err(ev.type_error()),
        Value::Unknown => Err(ev.decline("unknown value")),
        Value::Native(_) | Value::Intrinsic(_) => Err(ev.decline("own property of builtin")),
    }
}

pub(crate) fn proto_of<'a>(ev: &mut Evaluator<'a, '_>, v: &Value<'a>) -> R<'a> {
    ev.not_jsx(v)?;
    Ok(match v {
        Value::Object(o) => o.proto(),
        Value::String(_) => Value::Intrinsic(Intrinsic::StringPrototype),
        Value::Number(_) => Value::Intrinsic(Intrinsic::NumberPrototype),
        Value::Bool(_) => Value::Intrinsic(Intrinsic::BooleanPrototype),
        Value::BigInt(_) => Value::Intrinsic(Intrinsic::BigIntPrototype),
        Value::Native(_) => Value::Intrinsic(Intrinsic::FunctionPrototype),
        Value::Intrinsic(i) => intrinsic_proto(*i),
        Value::Undefined | Value::Null => return Err(ev.type_error()),
        Value::Unknown => return Err(ev.decline("unknown value")),
    })
}

fn freeze<'a>(o: &Obj<'a>) {
    let mut d = o.borrow_mut();
    d.extensible = false;
    d.frozen = true;
    for p in d.props.values_mut() {
        p.configurable = false;
        if let Slot::Data(_) = p.slot {
            p.writable = false;
        }
    }
}

fn is_frozen(o: &Obj<'_>) -> bool {
    let d = o.borrow();
    if d.extensible {
        return false;
    }
    let elements_ok = match &d.kind {
        ObjectKind::Array(items) => d.frozen || items.iter().all(Option::is_none),
        _ => true,
    };
    elements_ok
        && d.props
            .values()
            .all(|p| !p.configurable && (!matches!(p.slot, Slot::Data(_)) || !p.writable))
}

/// Object.prototype.toString's builtin tag.
pub(crate) fn to_string_tag<'a>(ev: &mut Evaluator<'a, '_>, v: &Value<'a>) -> R<'a, &'static str> {
    Ok(match v {
        Value::Undefined => "Undefined",
        Value::Null => "Null",
        Value::Bool(_) => "Boolean",
        Value::Number(_) => "Number",
        Value::String(_) => "String",
        Value::BigInt(_) => "BigInt",
        Value::Native(_) => "Function",
        Value::Unknown => return Err(ev.decline("unknown value")),
        Value::Intrinsic(Intrinsic::Math) => "Math",
        Value::Intrinsic(Intrinsic::Json) => "JSON",
        Value::Intrinsic(_) => return Err(ev.decline("tag of builtin prototype")),
        Value::Object(o) => match &o.borrow().kind {
            ObjectKind::Jsx(_) => return Err(ev.decline("JSX value")),
            ObjectKind::Ordinary => {
                // A user-defined Symbol.toStringTag is impossible without
                // symbols; class instances inherit Object's tag.
                "Object"
            }
            ObjectKind::Array(_) => "Array",
            ObjectKind::Function(_) | ObjectKind::Bound(_) | ObjectKind::Host(_) => "Function",
            ObjectKind::Error => "Error",
            ObjectKind::Date(_) => "Date",
            ObjectKind::RegExp(_) => "RegExp",
            ObjectKind::NumberFormat(_) => "Intl.NumberFormat",
            ObjectKind::Map(_) => "Map",
            ObjectKind::Set(_) => "Set",
            ObjectKind::Iterator(s) => match s {
                IterState::Array { .. } => "Array Iterator",
                IterState::String { .. } => "String Iterator",
                IterState::Map { .. } => "Map Iterator",
                IterState::Set { .. } => "Set Iterator",
                IterState::List { .. } => "RegExp String Iterator",
            },
        },
    })
}

pub(crate) fn call<'a>(
    ev: &mut Evaluator<'a, '_>,
    n: Native,
    this: &Value<'a>,
    args: &[Value<'a>],
) -> R<'a> {
    let a0 = arg(args, 0);
    match n {
        Native::ObjectIsFrozen | Native::ObjectFreeze | Native::ObjProtoIsPrototypeOf
            if ev.not_jsx(&a0).is_err() =>
        {
            Err(ev.decline("JSX value"))
        }
        Native::ObjectCtor => match a0 {
            Value::Undefined | Value::Null => Ok(Value::Object(ev.plain_object())),
            Value::Object(_) | Value::Native(_) | Value::Intrinsic(_) => Ok(a0),
            Value::Unknown => Err(ev.decline("unknown value")),
            _ => Err(ev.decline("wrapper object")),
        },
        Native::ObjectKeys => {
            let keys = enumerable_keys(ev, &a0)?;
            ev.new_array_values(keys.into_iter().map(Value::String).collect())
        }
        Native::ObjectValues | Native::ObjectEntries => {
            let keys = enumerable_keys(ev, &a0)?;
            let mut out = Vec::with_capacity(keys.len());
            for k in keys {
                if let Value::Object(o) = &a0 {
                    let still = o.borrow().props.get(&k).map(|p| p.enumerable);
                    let is_elem = matches!(o.borrow().kind, ObjectKind::Array(_))
                        && crate::number::array_index(&k).is_some();
                    if !is_elem && still != Some(true) {
                        continue;
                    }
                }
                let v = ev.get(&a0, &k)?;
                if n == Native::ObjectValues {
                    out.push(v);
                } else {
                    let pair = ev.new_array_values(vec![Value::String(k), v])?;
                    out.push(pair);
                }
            }
            ev.new_array_values(out)
        }
        Native::ObjectFromEntries => {
            if a0.is_nullish() {
                return Err(ev.type_error());
            }
            let entries = ev.iterate_to_vec(&a0)?;
            let obj = ev.plain_object();
            for e in entries {
                if !matches!(e, Value::Object(_)) {
                    if e.is_unknown() {
                        return Err(ev.decline("unknown entry"));
                    }
                    return Err(ev.type_error());
                }
                let k = ev.get(&e, &key("0"))?;
                let v = ev.get(&e, &key("1"))?;
                let k = ev.to_property_key(&k)?;
                ev.define(&obj, k, v)?;
            }
            Ok(Value::Object(obj))
        }
        Native::ObjectAssign => {
            let target = require_object(ev, &a0)?;
            let tv = Value::Object(target);
            for src in args.iter().skip(1) {
                if src.is_nullish() {
                    continue;
                }
                let keys = enumerable_keys(ev, src)?;
                for k in keys {
                    let v = ev.get(src, &k)?;
                    ev.set(&tv, &k, v)?;
                }
            }
            Ok(tv)
        }
        Native::ObjectFreeze => {
            if let Value::Object(o) = &a0 {
                ev.writable(o)?;
                freeze(o);
            } else if a0.is_unknown() {
                return Err(ev.decline("unknown value"));
            } else if matches!(a0, Value::Native(_) | Value::Intrinsic(_)) {
                return Err(ev.decline("freeze builtin"));
            }
            Ok(a0)
        }
        Native::ObjectIsFrozen => match &a0 {
            Value::Object(o) => Ok(Value::Bool(is_frozen(o))),
            Value::Unknown => Err(ev.decline("unknown value")),
            Value::Native(_) | Value::Intrinsic(_) => Err(ev.decline("builtin")),
            _ => Ok(Value::Bool(true)),
        },
        Native::ObjectCreate => {
            let proto = match &a0 {
                Value::Object(_) | Value::Null | Value::Intrinsic(_) => a0.clone(),
                Value::Unknown => return Err(ev.decline("unknown value")),
                Value::Native(_) => return Err(ev.decline("function prototype")),
                _ => return Err(ev.type_error()),
            };
            if !matches!(arg(args, 1), Value::Undefined) {
                return Err(ev.decline("Object.create with descriptors"));
            }
            Ok(Value::Object(ev.alloc(ObjectKind::Ordinary, proto)))
        }
        Native::ObjectGetPrototypeOf => proto_of(ev, &a0),
        Native::ObjectHasOwn => {
            if a0.is_nullish() {
                return Err(ev.type_error());
            }
            let k = ev.to_property_key(&arg(args, 1))?;
            has_own(ev, &a0, &k).map(Value::Bool)
        }
        Native::ObjectGetOwnPropertyNames => {
            let keys = match &a0 {
                Value::Object(o) => ev.own_keys(o, false)?,
                Value::String(s) => {
                    let mut ks: Vec<JsStr<'a>> = (0..utf16_len(s))
                        .map(|i| ev.alloc_usize(i))
                        .collect();
                    ks.push(key("length"));
                    ks
                }
                Value::Number(_) | Value::Bool(_) | Value::BigInt(_) => Vec::new(),
                Value::Undefined | Value::Null => return Err(ev.type_error()),
                _ => return Err(ev.decline("own names of builtin")),
            };
            ev.new_array_values(keys.into_iter().map(Value::String).collect())
        }
        Native::ObjectIs => {
            let b = arg(args, 1);
            ev.known(&a0)?;
            ev.known(&b)?;
            Ok(Value::Bool(a0.same_value(&b)))
        }
        Native::ObjectDefineProperty => define_property(ev, &a0, &arg(args, 1), &arg(args, 2)),
        Native::ObjectGroupBy => {
            let cb = arg(args, 1);
            if !ev.is_callable(&cb) {
                return Err(if cb.is_unknown() {
                    ev.decline("unknown callback")
                } else {
                    ev.type_error()
                });
            }
            let items = ev.iterate_to_vec(&a0)?;
            let out = ev.alloc(ObjectKind::Ordinary, Value::Null);
            for (i, v) in items.into_iter().enumerate() {
                let k = ev.call(&cb, Value::Undefined, &[v.clone(), Value::Number(i as f64)])?;
                let k = ev.to_property_key(&k)?;
                let existing = out.borrow().props.get(&k).map(|p| p.slot.clone());
                match existing {
                    Some(Slot::Data(Value::Object(arr))) => {
                        if let ObjectKind::Array(items) = &mut arr.borrow_mut().kind {
                            items.push(Some(v));
                        }
                    }
                    _ => {
                        let arr = ev.new_array_values(vec![v])?;
                        out.borrow_mut().props.insert(k, Prop::data(arr));
                    }
                }
            }
            Ok(Value::Object(out))
        }
        Native::ObjProtoHasOwnProperty => {
            let k = ev.to_property_key(&a0)?;
            has_own(ev, this, &k).map(Value::Bool)
        }
        Native::ObjProtoIsPrototypeOf => {
            let Value::Object(o) = &a0 else {
                return if a0.is_unknown() {
                    Err(ev.decline("unknown value"))
                } else {
                    Ok(Value::Bool(false))
                };
            };
            if this.is_nullish() {
                return Err(ev.type_error());
            }
            let mut cur = o.proto();
            loop {
                ev.tick(1)?;
                if cur.strict_equals(this) {
                    return Ok(Value::Bool(true));
                }
                cur = match cur {
                    Value::Object(p) => p.proto(),
                    Value::Intrinsic(i) => intrinsic_proto(i),
                    _ => return Ok(Value::Bool(false)),
                };
            }
        }
        Native::ObjProtoPropertyIsEnumerable => {
            let k = ev.to_property_key(&a0)?;
            match this {
                Value::Object(o) => {
                    let is_elem = matches!(&o.borrow().kind, ObjectKind::Array(items)
                        if crate::number::array_index(&k).is_some_and(|i| items.get(i as usize).is_some_and(Option::is_some)));
                    if is_elem {
                        return Ok(Value::Bool(true));
                    }
                    if matches!(o.borrow().kind, ObjectKind::Array(_)) && k.as_str() == "length" {
                        return Ok(Value::Bool(false));
                    }
                    if matches!(o.borrow().kind, ObjectKind::Error) && k.as_str() == "stack" {
                        return Err(ev.decline("error stack"));
                    }
                    Ok(Value::Bool(
                        o.borrow().props.get(&k).is_some_and(|p| p.enumerable),
                    ))
                }
                Value::String(s) => Ok(Value::Bool(
                    crate::number::array_index(&k).is_some_and(|i| (i as usize) < utf16_len(s)),
                )),
                Value::Undefined | Value::Null => Err(ev.type_error()),
                Value::Number(_) | Value::Bool(_) | Value::BigInt(_) => Ok(Value::Bool(false)),
                _ => Err(ev.decline("builtin")),
            }
        }
        Native::ObjProtoToString => {
            let tag = to_string_tag(ev, this)?;
            ev.new_string(format!("[object {tag}]"))
        }
        Native::ObjProtoValueOf => match this {
            Value::Object(_) | Value::Native(_) | Value::Intrinsic(_) => Ok(this.clone()),
            Value::Undefined | Value::Null => Err(ev.type_error()),
            Value::Unknown => Err(ev.decline("unknown value")),
            _ => Err(ev.decline("wrapper object")),
        },
        _ => Err(ev.decline("unimplemented builtin")),
    }
}

fn define_property<'a>(
    ev: &mut Evaluator<'a, '_>,
    o: &Value<'a>,
    k: &Value<'a>,
    desc: &Value<'a>,
) -> R<'a> {
    let Value::Object(obj) = o else {
        return match o {
            Value::Unknown => Err(ev.decline("unknown value")),
            Value::Native(_) | Value::Intrinsic(_) => Err(ev.decline("define on builtin")),
            _ => Err(ev.type_error()),
        };
    };
    let key = ev.to_property_key(k)?;
    let Value::Object(_) = desc else {
        return if desc.is_unknown() {
            Err(ev.decline("unknown descriptor"))
        } else {
            Err(ev.type_error())
        };
    };
    ev.writable(obj)?;
    if !matches!(obj.borrow().kind, ObjectKind::Ordinary)
        || obj.borrow().props.contains_key(&key)
        || !obj.borrow().extensible
    {
        return Err(ev.decline("defineProperty on existing or exotic property"));
    }
    let mut field = |name: &'static str| -> R<'a, Option<Value<'a>>> {
        if ev.has_property(desc, &key_of(name))? {
            Ok(Some(ev.get(desc, &key_of(name))?))
        } else {
            Ok(None)
        }
    };
    let enumerable = field("enumerable")?;
    let configurable = field("configurable")?;
    let value = field("value")?;
    let writable = field("writable")?;
    let get = field("get")?;
    let set = field("set")?;
    let flag = |ev: &mut Evaluator<'a, '_>, v: Option<Value<'a>>| -> R<'a, bool> {
        match v {
            Some(v) => ev.to_boolean(&v),
            None => Ok(false),
        }
    };
    let enumerable = flag(ev, enumerable)?;
    let configurable = flag(ev, configurable)?;
    let prop = if get.is_some() || set.is_some() {
        if value.is_some() || writable.is_some() {
            return Err(ev.type_error());
        }
        let check =
            |ev: &mut Evaluator<'a, '_>, f: Option<Value<'a>>| -> R<'a, Option<Value<'a>>> {
                match f {
                    None | Some(Value::Undefined) => Ok(None),
                    Some(f) if ev.is_callable(&f) => Ok(Some(f)),
                    Some(Value::Unknown) => Err(ev.decline("unknown accessor")),
                    Some(_) => Err(ev.type_error()),
                }
            };
        let get = check(ev, get)?;
        let set = check(ev, set)?;
        Prop {
            slot: Slot::Accessor { get, set },
            enumerable,
            writable: false,
            configurable,
        }
    } else {
        let writable = flag(ev, writable)?;
        Prop {
            slot: Slot::Data(value.unwrap_or(Value::Undefined)),
            enumerable,
            writable,
            configurable,
        }
    };
    obj.borrow_mut().props.insert(key, prop);
    Ok(o.clone())
}

fn key_of<'a>(s: &'static str) -> JsStr<'a> {
    key(s)
}

/// Function.prototype.call, apply and bind.
pub(crate) fn call_function_proto<'a>(
    ev: &mut Evaluator<'a, '_>,
    n: Native,
    this: &Value<'a>,
    args: &[Value<'a>],
) -> R<'a> {
    if !ev.is_callable(this) {
        return Err(if this.is_unknown() {
            ev.decline("unknown function")
        } else {
            ev.type_error()
        });
    }
    let this_arg = arg(args, 0);
    match n {
        Native::FuncCall => ev.call(this, this_arg, args.get(1..).unwrap_or(&[])),
        Native::FuncApply => {
            let list = match arg(args, 1) {
                Value::Undefined | Value::Null => Vec::new(),
                Value::Object(o) => match &o.borrow().kind {
                    ObjectKind::Array(items) => items
                        .iter()
                        .map(|v| v.clone().unwrap_or(Value::Undefined))
                        .collect(),
                    _ => return Err(ev.decline("apply with array-like")),
                },
                Value::Unknown => return Err(ev.decline("unknown value")),
                _ => return Err(ev.type_error()),
            };
            ev.call(this, this_arg, &list)
        }
        Native::FuncBind => {
            let bound = BoundFunction {
                target: this.clone(),
                this: this_arg,
                args: args.get(1..).unwrap_or(&[]).to_vec(),
            };
            Ok(Value::Object(ev.alloc(
                ObjectKind::Bound(Rc::new(bound)),
                Value::Intrinsic(Intrinsic::FunctionPrototype),
            )))
        }
        _ => Err(ev.throw(ErrorKind::TypeError)),
    }
}
