//! Map and Set.

use super::{Intrinsic, Native, arg, key};
use crate::interp::{Evaluator, R};
use crate::value::{Collection, IterKind, IterState, KeyRepr, Obj, ObjectKind, Value};

fn key_of<'a>(ev: &mut Evaluator<'a, '_>, v: &Value<'a>) -> R<'a, KeyRepr<'a>> {
    match KeyRepr::of(v) {
        Some(k) => Ok(k),
        None => Err(ev.decline("unknown key")),
    }
}

pub(crate) fn construct<'a>(ev: &mut Evaluator<'a, '_>, n: Native, args: &[Value<'a>]) -> R<'a> {
    let is_map = n == Native::MapCtor;
    let (kind, proto) = if is_map {
        (
            ObjectKind::Map(Collection::default()),
            Intrinsic::MapPrototype,
        )
    } else {
        (
            ObjectKind::Set(Collection::default()),
            Intrinsic::SetPrototype,
        )
    };
    let o = ev.alloc(kind, Value::Intrinsic(proto));
    let init = arg(args, 0);
    if init.is_nullish() {
        return Ok(Value::Object(o));
    }
    let it = ev.get_iterator(&init)?;
    while let Some(item) = ev.iter_step(&it)? {
        ev.charge(1)?;
        if is_map {
            if !matches!(item, Value::Object(_)) {
                return Err(if item.is_unknown() {
                    ev.decline("unknown entry")
                } else {
                    ev.type_error()
                });
            }
            let k = ev.get(&item, &key("0"))?;
            let v = ev.get(&item, &key("1"))?;
            let repr = key_of(ev, &k)?;
            if let ObjectKind::Map(c) = &mut o.borrow_mut().kind {
                c.set(repr, k, v);
            }
        } else {
            let repr = key_of(ev, &item)?;
            if let ObjectKind::Set(c) = &mut o.borrow_mut().kind {
                c.add(repr, item);
            }
        }
    }
    Ok(Value::Object(o))
}

fn this_collection<'a>(ev: &mut Evaluator<'a, '_>, this: &Value<'a>, map: bool) -> R<'a, Obj<'a>> {
    if let Value::Object(o) = this {
        let ok = match &o.borrow().kind {
            ObjectKind::Map(_) => map,
            ObjectKind::Set(_) => !map,
            _ => false,
        };
        if ok {
            return Ok(o.clone());
        }
    }
    if this.is_unknown() {
        return Err(ev.decline("unknown receiver"));
    }
    Err(ev.type_error())
}

fn with<'a, T>(o: &Obj<'a>, f: impl FnOnce(&mut Collection<'a>) -> T) -> T {
    match &mut o.borrow_mut().kind {
        ObjectKind::Map(c) | ObjectKind::Set(c) => f(c),
        _ => f(&mut Collection::default()),
    }
}

pub(crate) fn call<'a>(
    ev: &mut Evaluator<'a, '_>,
    n: Native,
    this: &Value<'a>,
    args: &[Value<'a>],
) -> R<'a> {
    if matches!(n, Native::MapCtor | Native::SetCtor) {
        // Calling Map or Set without `new` throws.
        return Err(ev.type_error());
    }
    let is_map = matches!(
        n,
        Native::MapGet
            | Native::MapSet
            | Native::MapHas
            | Native::MapDelete
            | Native::MapClear
            | Native::MapForEach
            | Native::MapKeys
            | Native::MapValues
            | Native::MapEntries
            | Native::MapSize
    );
    let o = this_collection(ev, this, is_map)?;
    let a0 = arg(args, 0);
    match n {
        Native::MapGet => {
            let k = key_of(ev, &a0)?;
            Ok(with(&o, |c| c.get(&k).cloned()).unwrap_or(Value::Undefined))
        }
        Native::MapHas | Native::SetHas => {
            let k = key_of(ev, &a0)?;
            Ok(Value::Bool(with(&o, |c| c.index.contains_key(&k))))
        }
        Native::MapSet | Native::SetAdd => {
            ev.writable(&o)?;
            let k = key_of(ev, &a0)?;

            ev.charge(1)?;
            with(&o, |c| {
                if is_map {
                    c.set(k, a0, arg(args, 1));
                } else {
                    c.add(k, a0);
                }
            });
            Ok(this.clone())
        }
        Native::MapDelete | Native::SetDelete => {
            ev.writable(&o)?;
            let k = key_of(ev, &a0)?;
            Ok(Value::Bool(with(&o, |c| c.delete(&k))))
        }
        Native::MapClear | Native::SetClear => {
            ev.writable(&o)?;
            with(&o, Collection::clear);
            Ok(Value::Undefined)
        }
        Native::MapSize | Native::SetSize => Ok(Value::Number(with(&o, |c| c.len()) as f64)),
        Native::MapForEach | Native::SetForEach => {
            if !ev.is_callable(&a0) {
                return Err(if a0.is_unknown() {
                    ev.decline("unknown callback")
                } else {
                    ev.type_error()
                });
            }
            let this_arg = arg(args, 1);
            let mut i = 0;
            loop {
                ev.tick(1)?;
                let entry = with(&o, |c| {
                    while i < c.entries.len() {
                        i += 1;
                        if let Some(e) = &c.entries[i - 1] {
                            return Some(e.clone());
                        }
                    }
                    None
                });
                let Some((k, v)) = entry else { break };
                ev.call(&a0, this_arg.clone(), &[v, k, this.clone()])?;
            }
            Ok(Value::Undefined)
        }
        Native::MapKeys
        | Native::MapValues
        | Native::MapEntries
        | Native::SetValues
        | Native::SetEntries => {
            let kind = match n {
                Native::MapKeys => IterKind::Keys,
                Native::MapValues | Native::SetValues => IterKind::Values,
                _ => IterKind::Entries,
            };
            let state = if is_map {
                IterState::Map {
                    target: o,
                    index: 0,
                    kind,
                    done: false,
                }
            } else {
                IterState::Set {
                    target: o,
                    index: 0,
                    kind,
                    done: false,
                }
            };
            Ok(ev.new_iterator(state))
        }
        _ => Err(ev.decline("unimplemented builtin")),
    }
}
