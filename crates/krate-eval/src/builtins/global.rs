//! Global functions, primitive constructors and errors.

use std::rc::Rc;

use num_bigint::BigInt;
use num_traits::ToPrimitive;

use super::{ErrorKind, Intrinsic, Native, arg, key};
use crate::interp::{Evaluator, R};
use crate::number::{parse_float, parse_int, to_int32};
use crate::strings::is_js_whitespace;
use crate::value::{JsStr, ObjectKind, Prop, Value};

const URI_UNRESERVED: &str = "-_.!~*'()";
const URI_RESERVED: &str = ";/?:@&=+$,#";

fn encode(s: &str, keep: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut buf = [0u8; 4];
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || URI_UNRESERVED.contains(c) || keep.contains(c) {
            out.push(c);
        } else {
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

/// Decode; None is a URIError.
fn decode(s: &str, preserve: &str) -> Option<String> {
    let b = s.as_bytes();
    let hex = |i: usize| -> Option<u8> {
        if b.get(i) != Some(&b'%') {
            return None;
        }
        let h = b.get(i + 1..i + 3)?;
        if !h.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()
    };
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'%' {
            let c = s[i..].chars().next()?;
            out.push(c);
            i += c.len_utf8();
            continue;
        }
        let first = hex(i)?;
        if first < 0x80 {
            let c = first as char;
            if preserve.contains(c) {
                out.push_str(&s[i..i + 3]);
            } else {
                out.push(c);
            }
            i += 3;
            continue;
        }
        let n = match first {
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf7 => 4,
            _ => return None,
        };
        let mut bytes = vec![first];
        let mut j = i + 3;
        for _ in 1..n {
            let cont = hex(j)?;
            if cont & 0xc0 != 0x80 {
                return None;
            }
            bytes.push(cont);
            j += 3;
        }
        out.push_str(std::str::from_utf8(&bytes).ok()?);
        i = j;
    }
    Some(out)
}

/// StringToBigInt; None is a SyntaxError.
pub(crate) fn string_to_bigint(s: &str) -> Option<BigInt> {
    let t = s.trim_matches(is_js_whitespace);
    if t.is_empty() {
        return Some(BigInt::from(0));
    }
    let (radix, digits) = match t.get(..2) {
        Some("0x" | "0X") => (16, &t[2..]),
        Some("0o" | "0O") => (8, &t[2..]),
        Some("0b" | "0B") => (2, &t[2..]),
        _ => (10, t),
    };
    if radix != 10 && digits.is_empty() {
        return None;
    }
    let (neg, digits) = match (radix, digits.as_bytes().first()) {
        (10, Some(b'-')) => (true, &digits[1..]),
        (10, Some(b'+')) => (false, &digits[1..]),
        _ => (false, digits),
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    let v = BigInt::parse_bytes(digits.as_bytes(), radix)?;
    Some(if neg { -v } else { v })
}

pub(crate) fn call<'a>(
    ev: &mut Evaluator<'a, '_>,
    n: Native,
    this: &Value<'a>,
    args: &[Value<'a>],
) -> R<'a> {
    let a0 = arg(args, 0);
    match n {
        Native::ParseInt => {
            let s = ev.to_string(&a0)?;
            let r = ev.to_number(&arg(args, 1))?;
            match parse_int(&s, to_int32(r)) {
                Some(v) => Ok(Value::Number(v)),
                None => Err(ev.decline("imprecise parseInt")),
            }
        }
        Native::ParseFloat => {
            let s = ev.to_string(&a0)?;
            Ok(Value::Number(parse_float(&s)))
        }
        Native::IsNaN => Ok(Value::Bool(ev.to_number(&a0)?.is_nan())),
        Native::IsFinite => Ok(Value::Bool(ev.to_number(&a0)?.is_finite())),
        Native::EncodeUriComponent | Native::EncodeUri => {
            let s = ev.to_string(&a0)?;
            let keep = if n == Native::EncodeUri {
                URI_RESERVED
            } else {
                ""
            };
            let out = encode(&s, keep);
            ev.new_string(out)
        }
        Native::DecodeUriComponent | Native::DecodeUri => {
            let s = ev.to_string(&a0)?;
            let preserve = if n == Native::DecodeUri {
                URI_RESERVED
            } else {
                ""
            };
            match decode(&s, preserve) {
                Some(out) => ev.new_string(out),
                None => Err(ev.throw(ErrorKind::UriError)),
            }
        }
        Native::StringCtor => {
            if args.is_empty() {
                return Ok(Value::str(""));
            }
            Ok(Value::String(ev.to_string(&a0)?))
        }
        Native::NumberCtor => {
            if args.is_empty() {
                return Ok(Value::Number(0.0));
            }
            match ev.to_numeric(&a0)? {
                Value::BigInt(b) => {
                    if b.bits() > 53 {
                        return Err(ev.decline("large bigint to number"));
                    }
                    Ok(Value::Number(b.to_f64().unwrap_or(f64::NAN)))
                }
                v => Ok(v),
            }
        }
        Native::BooleanCtor => Ok(Value::Bool(ev.to_boolean(&a0)?)),
        Native::BigIntCtor => {
            let p = ev.to_primitive(&a0, crate::interp::Hint::Number)?;
            match p {
                Value::Number(x) => {
                    if !x.is_finite() || x.trunc() != x {
                        return Err(ev.range_error());
                    }
                    match num_traits::FromPrimitive::from_f64(x) {
                        Some(b) => Ok(Value::BigInt(Rc::new(b))),
                        None => Err(ev.decline("bigint conversion")),
                    }
                }
                Value::Bool(b) => Ok(Value::BigInt(Rc::new(BigInt::from(u8::from(b))))),
                Value::BigInt(_) => Ok(p),
                Value::String(s) => match string_to_bigint(&s) {
                    Some(b) => Ok(Value::BigInt(Rc::new(b))),
                    None => Err(ev.throw(ErrorKind::SyntaxError)),
                },
                _ => Err(ev.type_error()),
            }
        }
        n if n.error_kind().is_some() => construct_error(ev, n, args),
        Native::ErrorProtoToString => {
            if !matches!(this, Value::Object(_) | Value::Intrinsic(_)) {
                return Err(ev.type_error());
            }
            let name = ev.get(this, &key("name"))?;
            let name = if matches!(name, Value::Undefined) {
                JsStr::Borrowed("Error")
            } else {
                ev.to_string(&name)?
            };
            let msg = ev.get(this, &key("message"))?;
            let msg = if matches!(msg, Value::Undefined) {
                JsStr::Borrowed("")
            } else {
                ev.to_string(&msg)?
            };
            if name.is_empty() {
                return Ok(Value::String(msg));
            }
            if msg.is_empty() {
                return Ok(Value::String(name));
            }
            ev.new_string(format!("{name}: {msg}"))
        }
        Native::BooleanProtoToString | Native::BooleanProtoValueOf => match this {
            Value::Bool(b) => {
                if n == Native::BooleanProtoValueOf {
                    Ok(Value::Bool(*b))
                } else {
                    Ok(Value::str(if *b { "true" } else { "false" }))
                }
            }
            Value::Unknown => Err(ev.decline("unknown receiver")),
            _ => Err(ev.type_error()),
        },
        Native::BigIntProtoToString | Native::BigIntProtoValueOf => match this {
            Value::BigInt(b) => {
                if n == Native::BigIntProtoValueOf {
                    return Ok(this.clone());
                }
                let radix = match arg(args, 0) {
                    Value::Undefined => 10,
                    r => {
                        let r = ev.to_integer(&r)?;
                        if !(2.0..=36.0).contains(&r) {
                            return Err(ev.range_error());
                        }
                        r as u32
                    }
                };
                ev.new_string(b.to_str_radix(radix))
            }
            Value::Unknown => Err(ev.decline("unknown receiver")),
            _ => Err(ev.type_error()),
        },
        _ => Err(ev.decline("unimplemented builtin")),
    }
}

/// `new Error(message, options)` and the other error constructors.
pub(crate) fn construct_error<'a>(
    ev: &mut Evaluator<'a, '_>,
    n: Native,
    args: &[Value<'a>],
) -> R<'a> {
    let kind = n.error_kind().unwrap_or(ErrorKind::Error);
    let o = ev.alloc(
        ObjectKind::Error,
        Value::Intrinsic(Intrinsic::ErrorPrototype(kind)),
    );
    let msg = arg(args, 0);
    if !matches!(msg, Value::Undefined) {
        let s = ev.to_string(&msg)?;
        o.borrow_mut()
            .props
            .insert(key("message"), Prop::hidden(Value::String(s)));
    }
    if let Value::Object(opts) = arg(args, 1) {
        let optv = Value::Object(opts);
        if ev.has_property(&optv, &key("cause"))? {
            let cause = ev.get(&optv, &key("cause"))?;
            o.borrow_mut()
                .props
                .insert(key("cause"), Prop::hidden(cause));
        }
    } else if arg(args, 1).is_unknown() {
        return Err(ev.decline("unknown error options"));
    }
    Ok(Value::Object(o))
}
