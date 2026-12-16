//! JSON.parse and JSON.stringify.

use super::{ErrorKind, Intrinsic, Native, arg, key};
use crate::OutputBudget;
use crate::interp::{Evaluator, R};
use crate::number::to_js_string;
use crate::value::{JsStr, ObjectKind, Value};

struct Parser<'t> {
    s: &'t [u8],
    text: &'t str,
    i: usize,
}

enum PErr {
    Syntax,
    Decline,
}

impl<'t> Parser<'t> {
    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.s.get(self.i) == Some(&b) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn string(&mut self) -> Result<String, PErr> {
        if !self.eat(b'"') {
            return Err(PErr::Syntax);
        }
        let mut out = String::new();
        loop {
            let Some(&c) = self.s.get(self.i) else {
                return Err(PErr::Syntax);
            };
            match c {
                b'"' => {
                    self.i += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.i += 1;
                    let Some(&e) = self.s.get(self.i) else {
                        return Err(PErr::Syntax);
                    };
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            if (0xd800..0xdc00).contains(&hi) {
                                if self.s.get(self.i) == Some(&b'\\')
                                    && self.s.get(self.i + 1) == Some(&b'u')
                                {
                                    self.i += 2;
                                    let lo = self.hex4()?;
                                    if (0xdc00..0xe000).contains(&lo) {
                                        let cp = 0x10000
                                            + ((u32::from(hi) - 0xd800) << 10)
                                            + (u32::from(lo) - 0xdc00);
                                        out.push(char::from_u32(cp).ok_or(PErr::Decline)?);
                                        continue;
                                    }
                                }
                                return Err(PErr::Decline);
                            }
                            out.push(char::from_u32(u32::from(hi)).ok_or(PErr::Decline)?);
                        }
                        _ => return Err(PErr::Syntax),
                    }
                }
                0..=0x1f => return Err(PErr::Syntax),
                _ => {
                    let ch = self.text[self.i..].chars().next().ok_or(PErr::Syntax)?;
                    out.push(ch);
                    self.i += ch.len_utf8();
                }
            }
        }
    }

    fn hex4(&mut self) -> Result<u16, PErr> {
        let h = self.s.get(self.i..self.i + 4).ok_or(PErr::Syntax)?;
        if !h.iter().all(u8::is_ascii_hexdigit) {
            return Err(PErr::Syntax);
        }
        self.i += 4;
        u16::from_str_radix(std::str::from_utf8(h).map_err(|_| PErr::Syntax)?, 16)
            .map_err(|_| PErr::Syntax)
    }

    fn number(&mut self) -> Result<f64, PErr> {
        let start = self.i;
        self.eat(b'-');
        let digits = |p: &mut Self| {
            let s = p.i;
            while p.i < p.s.len() && p.s[p.i].is_ascii_digit() {
                p.i += 1;
            }
            p.i - s
        };
        if self.eat(b'0') {
        } else if digits(self) == 0 {
            return Err(PErr::Syntax);
        }
        if self.eat(b'.') && digits(self) == 0 {
            return Err(PErr::Syntax);
        }
        if self.eat(b'e') || self.eat(b'E') {
            if !self.eat(b'+') {
                self.eat(b'-');
            }
            if digits(self) == 0 {
                return Err(PErr::Syntax);
            }
        }
        self.text[start..self.i]
            .parse::<f64>()
            .map_err(|_| PErr::Syntax)
    }
}

fn parse_value<'a>(
    ev: &mut Evaluator<'a, '_>,
    p: &mut Parser<'_>,
    depth: u32,
) -> R<'a, Result<Value<'a>, PErr>> {
    ev.tick(1)?;
    if depth > 512 {
        return Err(ev.decline("JSON nesting"));
    }
    p.ws();
    let Some(&c) = p.s.get(p.i) else {
        return Ok(Err(PErr::Syntax));
    };
    let v = match c {
        b'{' => {
            p.i += 1;
            let obj = ev.plain_object();
            p.ws();
            if !p.eat(b'}') {
                loop {
                    p.ws();
                    let k = match p.string() {
                        Ok(k) => k,
                        Err(e) => return Ok(Err(e)),
                    };
                    p.ws();
                    if !p.eat(b':') {
                        return Ok(Err(PErr::Syntax));
                    }
                    let v = match parse_value(ev, p, depth + 1)? {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };
                    ev.charge(1)?;
                    ev.define(&obj, JsStr::from(k), v)?;
                    p.ws();
                    if p.eat(b',') {
                        continue;
                    }
                    if p.eat(b'}') {
                        break;
                    }
                    return Ok(Err(PErr::Syntax));
                }
            }
            Value::Object(obj)
        }
        b'[' => {
            p.i += 1;
            let mut items = Vec::new();
            p.ws();
            if !p.eat(b']') {
                loop {
                    let v = match parse_value(ev, p, depth + 1)? {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };
                    items.push(v);
                    p.ws();
                    if p.eat(b',') {
                        continue;
                    }
                    if p.eat(b']') {
                        break;
                    }
                    return Ok(Err(PErr::Syntax));
                }
            }
            ev.new_array_values(items)?
        }
        b'"' => match p.string() {
            Ok(s) => ev.new_string(s)?,
            Err(e) => return Ok(Err(e)),
        },
        b't' | b'f' | b'n' => {
            let rest = &p.s[p.i..];
            let (word, v): (&[u8], Value<'a>) = if rest.starts_with(b"true") {
                (b"true", Value::Bool(true))
            } else if rest.starts_with(b"false") {
                (b"false", Value::Bool(false))
            } else if rest.starts_with(b"null") {
                (b"null", Value::Null)
            } else {
                return Ok(Err(PErr::Syntax));
            };
            p.i += word.len();
            v
        }
        b'-' | b'0'..=b'9' => match p.number() {
            Ok(n) => Value::Number(n),
            Err(e) => return Ok(Err(e)),
        },
        _ => return Ok(Err(PErr::Syntax)),
    };
    Ok(Ok(v))
}

struct Stringifier<'a, 'b> {
    budget: &'b mut OutputBudget,
    replacer: Option<Value<'a>>,
    keys: Option<Vec<JsStr<'a>>>,
    gap: String,
    indent: String,
    stack: Vec<*const ()>,
}

fn serialize<'a>(
    ev: &mut Evaluator<'a, '_>,
    st: &mut Stringifier<'a, '_>,
    holder: &Value<'a>,
    k: JsStr<'a>,
    value: Value<'a>,
) -> R<'a, Option<String>> {
    ev.tick(1)?;
    st.budget
        .visit()
        .ok_or_else(|| ev.decline("output node limit"))?;
    let mut value = value;
    if matches!(value, Value::Object(_) | Value::BigInt(_)) {
        let to_json = ev.get(&value, &key("toJSON"))?;
        ev.known(&to_json)?;
        if ev.is_callable(&to_json) {
            value = ev.call(&to_json, value.clone(), &[Value::String(k.clone())])?;
        }
    }
    if let Some(r) = st.replacer.clone() {
        value = ev.call(&r, holder.clone(), &[Value::String(k), value])?;
    }
    let scalar = match &value {
        Value::Null => Ok(Some("null".into())),
        Value::Bool(b) => Ok(Some(if *b { "true" } else { "false" }.into())),
        Value::String(s) => {
            let text = crate::output::json_string(s, st.budget)
                .ok_or_else(|| ev.decline("output byte limit"))?;
            ev.check_string_len(text.len())?;
            return Ok(Some(text));
        }
        Value::Number(n) => Ok(Some(if n.is_finite() {
            to_js_string(*n)
        } else {
            "null".into()
        })),
        Value::BigInt(_) => Err(ev.type_error()),
        Value::Undefined | Value::Native(_) => Ok(None),
        Value::Unknown => Err(ev.decline("unknown value")),
        Value::Intrinsic(Intrinsic::Math | Intrinsic::Json) => Ok(Some("{}".into())),
        Value::Intrinsic(_) => Err(ev.decline("stringify builtin")),
        Value::Object(o) => {
            let (callable, is_array, jsx) = {
                let d = o.borrow();
                (
                    d.kind.is_callable(),
                    matches!(d.kind, ObjectKind::Array(_)),
                    matches!(d.kind, ObjectKind::Jsx(_)),
                )
            };
            if callable {
                return Ok(None);
            }
            if jsx {
                return Err(ev.decline("stringify JSX"));
            }
            if st.stack.contains(&o.ptr()) {
                return Err(ev.type_error());
            }
            st.stack.push(o.ptr());
            let stepback = st.indent.clone();
            st.indent.push_str(&st.gap.clone());
            ev.enter()?;
            let r = if is_array {
                serialize_array(ev, st, &value)
            } else {
                serialize_object(ev, st, &value)
            };
            ev.leave();
            st.indent = stepback;
            st.stack.pop();
            return r.map(Some);
        }
    }?;
    if let Some(text) = &scalar {
        st.budget
            .emit(text.len())
            .ok_or_else(|| ev.decline("output byte limit"))?;
    }
    Ok(scalar)
}

fn wrap<'a>(
    ev: &Evaluator<'a, '_>,
    parts: Vec<String>,
    open: char,
    close: char,
    st: &mut Stringifier<'_, '_>,
    stepback: &str,
) -> R<'a, String> {
    let count = parts.len();
    let mut overhead = 2 + count.saturating_sub(1);
    if count > 0 && !st.gap.is_empty() {
        overhead += count * (1 + st.indent.len()) + 1 + stepback.len();
    }
    st.budget
        .emit(overhead)
        .ok_or_else(|| ev.decline("output byte limit"))?;
    if parts.is_empty() {
        return Ok(format!("{open}{close}"));
    }
    if st.gap.is_empty() {
        return Ok(format!("{open}{}{close}", parts.join(",")));
    }
    let sep = format!(",\n{}", st.indent);
    Ok(format!(
        "{open}\n{}{}\n{stepback}{close}",
        st.indent,
        parts.join(&sep)
    ))
}

fn serialize_array<'a>(
    ev: &mut Evaluator<'a, '_>,
    st: &mut Stringifier<'a, '_>,
    v: &Value<'a>,
) -> R<'a, String> {
    let stepback = st.indent[..st.indent.len() - st.gap.len()].to_owned();
    let len = match v {
        Value::Object(o) => super::array::len(o),
        _ => 0,
    };
    let mut parts = Vec::new();
    for i in 0..len {
        let k = JsStr::from(i.to_string());
        let el = ev.get(v, &k)?;
        if let Some(text) = serialize(ev, st, v, k, el)? {
            parts.push(text);
        } else {
            st.budget
                .emit(4)
                .ok_or_else(|| ev.decline("output byte limit"))?;
            parts.push("null".into());
        }
    }
    let out = wrap(ev, parts, '[', ']', st, &stepback)?;
    ev.check_string_len(out.len())?;
    Ok(out)
}

fn serialize_object<'a>(
    ev: &mut Evaluator<'a, '_>,
    st: &mut Stringifier<'a, '_>,
    v: &Value<'a>,
) -> R<'a, String> {
    let stepback = st.indent[..st.indent.len() - st.gap.len()].to_owned();
    let keys = match &st.keys {
        Some(k) => k.clone(),
        None => match v {
            Value::Object(o) => ev.own_keys(o, true)?,
            _ => Vec::new(),
        },
    };
    let mut parts = Vec::new();
    for k in keys {
        let el = ev.get(v, &k)?;
        if let Some(s) = serialize(ev, st, v, k.clone(), el)? {
            let mut part = crate::output::json_string(&k, st.budget)
                .ok_or_else(|| ev.decline("output byte limit"))?;
            part.push(':');
            if !st.gap.is_empty() {
                part.push(' ');
            }
            st.budget
                .emit(1 + usize::from(!st.gap.is_empty()))
                .ok_or_else(|| ev.decline("output byte limit"))?;
            part.push_str(&s);
            parts.push(part);
        }
    }
    let out = wrap(ev, parts, '{', '}', st, &stepback)?;
    ev.check_string_len(out.len())?;
    Ok(out)
}

/// JSON.stringify; None for undefined.
pub(crate) fn stringify<'a>(
    ev: &mut Evaluator<'a, '_>,
    value: &Value<'a>,
    replacer: &Value<'a>,
    space: &Value<'a>,
) -> R<'a, Option<String>> {
    let mut budget = OutputBudget::from_limits(ev.ctx.limits());
    stringify_with_budget(ev, value, replacer, space, &mut budget)
}

pub(crate) fn stringify_with_budget<'a>(
    ev: &mut Evaluator<'a, '_>,
    value: &Value<'a>,
    replacer: &Value<'a>,
    space: &Value<'a>,
    budget: &mut OutputBudget,
) -> R<'a, Option<String>> {
    let mut st = Stringifier {
        budget,
        replacer: None,
        keys: None,
        gap: String::new(),
        indent: String::new(),
        stack: Vec::new(),
    };
    match replacer {
        r if ev.is_callable(r) => st.replacer = Some(r.clone()),
        Value::Object(o) if matches!(o.borrow().kind, ObjectKind::Array(_)) => {
            let mut keys: Vec<JsStr<'a>> = Vec::new();
            for i in 0..super::array::len(o) {
                let item = super::array::element(o, i).unwrap_or(Value::Undefined);
                let k = match item {
                    Value::String(s) => Some(s),
                    Value::Number(n) => Some(JsStr::from(to_js_string(n))),
                    Value::Unknown => return Err(ev.decline("unknown value")),
                    Value::Object(_) => return Err(ev.decline("wrapper in replacer list")),
                    _ => None,
                };
                if let Some(k) = k
                    && !keys.contains(&k)
                {
                    keys.push(k);
                }
            }
            st.keys = Some(keys);
        }
        Value::Unknown => return Err(ev.decline("unknown value")),
        _ => {}
    }
    match space {
        Value::Number(n) => {
            let n = crate::number::to_integer_or_infinity(*n).clamp(0.0, 10.0) as usize;
            st.gap = " ".repeat(n);
        }
        Value::String(s) => {
            let units: Vec<u16> = s.encode_utf16().take(10).collect();
            match crate::strings::from_utf16(&units) {
                Some(g) => st.gap = g,
                None => return Err(ev.decline("lone surrogate")),
            }
        }
        Value::Unknown => return Err(ev.decline("unknown value")),
        Value::Object(_) => return Err(ev.decline("wrapper space")),
        _ => {}
    }
    let wrapper = ev.plain_object();
    ev.define(&wrapper, JsStr::Borrowed(""), value.clone())?;
    serialize(
        ev,
        &mut st,
        &Value::Object(wrapper),
        JsStr::Borrowed(""),
        value.clone(),
    )
}

pub(crate) fn call<'a>(ev: &mut Evaluator<'a, '_>, n: Native, args: &[Value<'a>]) -> R<'a> {
    match n {
        Native::JsonParse => {
            let text = ev.to_string(&arg(args, 0))?;
            if ev.is_callable(&arg(args, 1)) {
                return Err(ev.decline("JSON.parse reviver"));
            }
            let mut p = Parser {
                s: text.as_bytes(),
                text: &text,
                i: 0,
            };
            let v = match parse_value(ev, &mut p, 0)? {
                Ok(v) => v,
                Err(PErr::Syntax) => return Err(ev.throw(ErrorKind::SyntaxError)),
                Err(PErr::Decline) => return Err(ev.decline("lone surrogate")),
            };
            p.ws();
            if p.i != p.s.len() {
                return Err(ev.throw(ErrorKind::SyntaxError));
            }
            Ok(v)
        }
        Native::JsonStringify => {
            match stringify(ev, &arg(args, 0), &arg(args, 1), &arg(args, 2))? {
                Some(s) => ev.new_string(s),
                None => Ok(Value::Undefined),
            }
        }
        _ => Err(ev.decline("unimplemented builtin")),
    }
}
