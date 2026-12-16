//! String constructor statics and String.prototype.

use super::regexp::{self, is_regexp};
use super::{Native, arg, key};
use crate::interp::{Evaluator, R};
use crate::number::to_uint32;
use crate::strings::{
    code_unit_at, from_utf16, index_of, is_js_whitespace, last_index_of, substring, to_utf16,
    utf16_len,
};
use crate::value::{JsStr, Value};

/// RequireObjectCoercible(this) then ToString.
fn this_str<'a>(ev: &mut Evaluator<'a, '_>, this: &Value<'a>) -> R<'a, JsStr<'a>> {
    match this {
        Value::String(s) => Ok(s.clone()),
        Value::Undefined | Value::Null => Err(ev.type_error()),
        v => ev.to_string(v),
    }
}

fn sub<'a>(ev: &mut Evaluator<'a, '_>, s: &str, a: usize, b: usize) -> R<'a> {
    match substring(s, a, b) {
        Some(x) => Ok(Value::String(JsStr::from(x))),
        None => Err(ev.decline("lone surrogate")),
    }
}

fn unit_string<'a>(ev: &mut Evaluator<'a, '_>, u: u16) -> R<'a> {
    match char::from_u32(u32::from(u)) {
        Some(c) => Ok(Value::String(JsStr::from(c.to_string()))),
        None => Err(ev.decline("lone surrogate")),
    }
}

fn no_regexp<'a>(ev: &mut Evaluator<'a, '_>, v: &Value<'a>) -> R<'a, ()> {
    if is_regexp(v) {
        Err(ev.type_error())
    } else {
        Ok(())
    }
}

fn replace_string<'a>(
    ev: &mut Evaluator<'a, '_>,
    s: &JsStr<'a>,
    search: &str,
    replacement: &Value<'a>,
    all: bool,
) -> R<'a> {
    let units = to_utf16(s);
    let needle = to_utf16(search);
    let mut positions = Vec::new();
    let mut from = 0usize;
    loop {
        if from > units.len() || needle.len() > units.len() {
            break;
        }
        let found =
            (from..=units.len() - needle.len()).find(|&i| units[i..i + needle.len()] == needle[..]);
        let Some(p) = found else { break };
        positions.push(p);
        if !all {
            break;
        }
        from = p + needle.len().max(1);
        ev.tick(1)?;
    }
    let functional = ev.is_callable(replacement);
    let template = if functional {
        None
    } else {
        ev.known(replacement)?;
        Some(ev.to_string(replacement)?)
    };
    let mut out: Vec<u16> = Vec::with_capacity(units.len());
    let mut last = 0usize;
    for p in positions {
        out.extend_from_slice(&units[last..p]);
        let rep = match &template {
            Some(t) => {
                let m = regexp::RegexMatch {
                    start: p,
                    end: p + needle.len(),
                    caps: Vec::new(),
                };
                regexp::substitute(ev, t, &units, &m, &Value::Undefined)?
            }
            None => {
                let r = ev.call(
                    replacement,
                    Value::Undefined,
                    &[
                        Value::String(JsStr::from(search.to_owned())),
                        Value::Number(p as f64),
                        Value::String(s.clone()),
                    ],
                )?;
                ev.to_string(&r)?.to_string()
            }
        };
        out.extend(rep.encode_utf16());
        last = p + needle.len();
        ev.check_string_len(out.len())?;
    }
    out.extend_from_slice(&units[last..]);
    match from_utf16(&out) {
        Some(x) => ev.new_string(x),
        None => Err(ev.decline("lone surrogate")),
    }
}

fn pad<'a>(ev: &mut Evaluator<'a, '_>, s: JsStr<'a>, args: &[Value<'a>], start: bool) -> R<'a> {
    let max = ev.to_integer(&arg(args, 0))?;
    let len = utf16_len(&s);
    if max <= len as f64 {
        return Ok(Value::String(s));
    }
    let fill = match arg(args, 1) {
        Value::Undefined => JsStr::Borrowed(" "),
        f => ev.to_string(&f)?,
    };
    if fill.is_empty() {
        return Ok(Value::String(s));
    }
    let need = max as usize - len;
    ev.check_string_len(max as usize)?;
    let fill_units = to_utf16(&fill);
    let mut filler: Vec<u16> = Vec::with_capacity(need);
    while filler.len() < need {
        let take = (need - filler.len()).min(fill_units.len());
        filler.extend_from_slice(&fill_units[..take]);
    }
    let Some(filler) = from_utf16(&filler) else {
        return Err(ev.decline("lone surrogate"));
    };
    let out = if start {
        format!("{filler}{s}")
    } else {
        format!("{s}{filler}")
    };
    ev.new_string(out)
}

fn split_string<'a>(ev: &mut Evaluator<'a, '_>, s: JsStr<'a>, sep: &str, limit: u32) -> R<'a> {
    let mut out: Vec<Value<'a>> = Vec::new();
    if limit == 0 {
        return ev.new_array_values(out);
    }
    if sep.is_empty() {
        for u in s.encode_utf16() {
            if out.len() as u32 == limit {
                break;
            }
            out.push(unit_string(ev, u)?);
        }
        return ev.new_array_values(out);
    }
    for part in s.split(sep) {
        if out.len() as u32 == limit {
            break;
        }
        out.push(Value::String(JsStr::from(part.to_owned())));
        ev.tick(1)?;
    }
    ev.new_array_values(out)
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
        Native::StringFromCharCode => {
            let mut units = Vec::with_capacity(args.len());
            for a in args {
                let x = ev.to_number(a)?;
                units.push(to_uint32(x) as u16);
            }
            match from_utf16(&units) {
                Some(s) => ev.new_string(s),
                None => Err(ev.decline("lone surrogate")),
            }
        }
        Native::StringFromCodePoint => {
            let mut out = String::new();
            for a in args {
                let x = ev.to_number(a)?;
                if x.trunc() != x || !(0.0..=1_114_111.0).contains(&x) {
                    return Err(ev.range_error());
                }
                match char::from_u32(x as u32) {
                    Some(c) => out.push(c),
                    None => return Err(ev.decline("lone surrogate")),
                }
            }
            ev.new_string(out)
        }
        Native::StringRaw => {
            let raw = ev.get(&a0, &key("raw"))?;
            let len = ev.get(&raw, &key("length"))?;
            let len = ev.to_integer(&len)?.max(0.0) as usize;
            if len > ev.ctx.limits().max_array_len {
                return Err(ev.decline("too long"));
            }
            let mut out = String::new();
            for i in 0..len {
                let part = ev.get(&raw, &JsStr::from(i.to_string()))?;
                out.push_str(&ev.to_string(&part)?);
                if i + 1 < len && i + 1 < args.len() {
                    out.push_str(&ev.to_string(&args[i + 1])?);
                }
            }
            ev.new_string(out)
        }
        Native::StrToString | Native::StrValueOf => match this {
            Value::String(_) => Ok(this.clone()),
            Value::Unknown => Err(ev.decline("unknown receiver")),
            _ => Err(ev.type_error()),
        },
        _ => {
            let s = this_str(ev, this)?;
            proto_method(ev, n, s, a0, a1, args)
        }
    }
}

fn proto_method<'a>(
    ev: &mut Evaluator<'a, '_>,
    n: Native,
    s: JsStr<'a>,
    a0: Value<'a>,
    a1: Value<'a>,
    args: &[Value<'a>],
) -> R<'a> {
    let len = utf16_len(&s);
    match n {
        Native::StrAt | Native::StrCharAt | Native::StrCharCodeAt | Native::StrCodePointAt => {
            let i = ev.to_integer(&a0)?;
            let k = if n == Native::StrAt && i < 0.0 {
                len as f64 + i
            } else {
                i
            };
            if k < 0.0 || k >= len as f64 {
                return Ok(match n {
                    Native::StrCharAt => Value::str(""),
                    Native::StrCharCodeAt => Value::Number(f64::NAN),
                    _ => Value::Undefined,
                });
            }
            let k = k as usize;
            let u = code_unit_at(&s, k).unwrap_or(0);
            match n {
                Native::StrCharCodeAt => Ok(Value::Number(f64::from(u))),
                Native::StrCodePointAt => {
                    if (0xd800..0xdc00).contains(&u)
                        && let Some(lo) = code_unit_at(&s, k + 1)
                        && (0xdc00..0xe000).contains(&lo)
                    {
                        let cp =
                            0x10000 + ((u32::from(u) - 0xd800) << 10) + (u32::from(lo) - 0xdc00);
                        return Ok(Value::Number(f64::from(cp)));
                    }
                    Ok(Value::Number(f64::from(u)))
                }
                _ => unit_string(ev, u),
            }
        }
        Native::StrConcat => {
            let mut out = s.to_string();
            for a in args {
                out.push_str(&ev.to_string(a)?);
                ev.check_string_len(out.len())?;
            }
            ev.new_string(out)
        }
        Native::StrStartsWith | Native::StrEndsWith | Native::StrIncludes => {
            no_regexp(ev, &a0)?;
            let search = ev.to_string(&a0)?;
            let su = to_utf16(&s);
            let nu = to_utf16(&search);
            let r = match n {
                Native::StrStartsWith => {
                    let pos = ev.relative_index_abs(&a1, len, 0)?;
                    su.len() >= pos + nu.len() && su[pos..pos + nu.len()] == nu[..]
                }
                Native::StrEndsWith => {
                    let end = ev.relative_index_abs(&a1, len, len)?;
                    end >= nu.len() && su[end - nu.len()..end] == nu[..]
                }
                _ => {
                    let pos = ev.relative_index_abs(&a1, len, 0)?;
                    index_of(&s, &search, pos).is_some()
                }
            };
            Ok(Value::Bool(r))
        }
        Native::StrIndexOf => {
            let search = ev.to_string(&a0)?;
            let pos = ev.relative_index_abs(&a1, len, 0)?;
            Ok(Value::Number(
                index_of(&s, &search, pos).map_or(-1.0, |i| i as f64),
            ))
        }
        Native::StrLastIndexOf => {
            let search = ev.to_string(&a0)?;
            let n = ev.to_number(&a1)?;
            let pos = if n.is_nan() {
                f64::INFINITY
            } else {
                crate::number::to_integer_or_infinity(n)
            };
            let start = pos.clamp(0.0, len as f64) as usize;
            Ok(Value::Number(
                last_index_of(&s, &search, start).map_or(-1.0, |i| i as f64),
            ))
        }
        Native::StrIsWellFormed => Ok(Value::Bool(true)),
        Native::StrToWellFormed => Ok(Value::String(s)),
        Native::StrMatch => regexp::string_match(ev, s, &a0),
        Native::StrMatchAll => regexp::string_match_all(ev, s, &a0),
        Native::StrSearch => regexp::string_search(ev, s, &a0),
        Native::StrNormalize => {
            let form = match a0 {
                Value::Undefined => JsStr::Borrowed("NFC"),
                f => ev.to_string(&f)?,
            };
            if !matches!(form.as_str(), "NFC" | "NFD" | "NFKC" | "NFKD") {
                return Err(ev.range_error());
            }
            if s.is_ascii() {
                Ok(Value::String(s))
            } else {
                Err(ev.decline("unicode normalization"))
            }
        }
        Native::StrPadStart | Native::StrPadEnd => pad(ev, s, args, n == Native::StrPadStart),
        Native::StrRepeat => {
            let count = ev.to_integer(&a0)?;
            if count < 0.0 || count.is_infinite() {
                return Err(ev.range_error());
            }
            let total = s.len() as f64 * count;
            if total > ev.ctx.limits().max_string_len as f64 {
                return Err(ev.decline("string too long"));
            }
            let out = s.repeat(count as usize);
            ev.new_string(out)
        }
        Native::StrReplace | Native::StrReplaceAll => {
            let all = n == Native::StrReplaceAll;
            if is_regexp(&a0) {
                return regexp::regexp_replace(ev, s, &a0, &a1, all);
            }
            ev.known(&a0)?;
            let search = ev.to_string(&a0)?;
            replace_string(ev, &s, &search, &a1, all)
        }
        Native::StrSlice => {
            let start = ev.relative_index(&a0, len, 0)?;
            let end = ev.relative_index(&a1, len, len)?;
            sub(ev, &s, start, end.max(start))
        }
        Native::StrSubstring => {
            let a = ev.relative_index_abs(&a0, len, 0)?;
            let b = ev.relative_index_abs(&a1, len, len)?;
            sub(ev, &s, a.min(b), a.max(b))
        }
        Native::StrSubstr => {
            let start = ev.relative_index(&a0, len, 0)?;
            let count = match a1 {
                Value::Undefined => len as f64,
                c => ev.to_integer(&c)?,
            };
            let end = (start as f64 + count.clamp(0.0, len as f64)).min(len as f64) as usize;
            sub(ev, &s, start, end.max(start))
        }
        Native::StrSplit => {
            if is_regexp(&a0) {
                let limit = match a1 {
                    Value::Undefined => u32::MAX,
                    l => {
                        let x = ev.to_number(&l)?;
                        to_uint32(x)
                    }
                };
                return regexp::regexp_split(ev, s, &a0, limit);
            }
            let limit = match a1 {
                Value::Undefined => u32::MAX,
                l => {
                    let x = ev.to_number(&l)?;
                    to_uint32(x)
                }
            };
            if matches!(a0, Value::Undefined) {
                return ev.new_array_values(if limit == 0 {
                    vec![]
                } else {
                    vec![Value::String(s)]
                });
            }
            ev.known(&a0)?;
            let sep = ev.to_string(&a0)?;
            split_string(ev, s, &sep, limit)
        }
        Native::StrToLowerCase => {
            let out = if s.is_ascii() {
                s.to_ascii_lowercase()
            } else {
                s.to_lowercase()
            };
            ev.new_string(out)
        }
        Native::StrToUpperCase => {
            let out = if s.is_ascii() {
                s.to_ascii_uppercase()
            } else {
                s.to_uppercase()
            };
            ev.new_string(out)
        }
        Native::StrTrim => Ok(Value::String(JsStr::from(
            s.trim_matches(is_js_whitespace).to_owned(),
        ))),
        Native::StrTrimStart => Ok(Value::String(JsStr::from(
            s.trim_start_matches(is_js_whitespace).to_owned(),
        ))),
        Native::StrTrimEnd => Ok(Value::String(JsStr::from(
            s.trim_end_matches(is_js_whitespace).to_owned(),
        ))),
        _ => Err(ev.decline("unimplemented builtin")),
    }
}

impl<'a> Evaluator<'a, '_> {
    /// An absolute position argument clamped to 0..=len (negative is 0).
    pub(crate) fn relative_index_abs(
        &mut self,
        v: &Value<'a>,
        len: usize,
        default: usize,
    ) -> R<'a, usize> {
        if matches!(v, Value::Undefined) {
            return Ok(default);
        }
        let n = self.to_integer(v)?;
        Ok(n.clamp(0.0, len as f64) as usize)
    }
}
