//! Turning values into what the IR builder emits: HTML text children,
//! attribute values, embeddable JavaScript source and JSON.

use crate::builtins::{Intrinsic, json};
use crate::interp::{Abort, Decline, Evaluator};
use crate::number::to_js_string;
use crate::value::{JsxValue, ObjectKind, Slot, Value};

/// One rendered child of a JSX expression container.
#[derive(Clone, Debug)]
pub enum Child<'a> {
    /// Text, not yet HTML-escaped.
    Text(String),
    /// A JSX element or fragment to lower.
    Jsx(JsxValue<'a>),
}

/// Flattens a value into JSX children with React's rules: null, undefined
/// and booleans render nothing, strings and numbers render as text, arrays
/// flatten. None for anything React would reject or the evaluator does not
/// know.
pub fn children<'a>(v: &Value<'a>) -> Option<Vec<Child<'a>>> {
    let mut out = Vec::new();
    push_children(v, &mut out, 0)?;
    Some(out)
}

fn push_children<'a>(v: &Value<'a>, out: &mut Vec<Child<'a>>, depth: u32) -> Option<()> {
    if depth > 64 {
        return None;
    }
    match v {
        Value::Undefined | Value::Null | Value::Bool(_) => {}
        Value::String(s) => out.push(Child::Text(s.to_string())),
        Value::Number(n) => out.push(Child::Text(to_js_string(*n))),
        Value::BigInt(b) => out.push(Child::Text(b.to_string())),
        Value::Object(o) => {
            let d = o.borrow();
            match &d.kind {
                ObjectKind::Jsx(j) => out.push(Child::Jsx(j.clone())),
                ObjectKind::Array(items) => {
                    for x in items.iter().flatten() {
                        push_children(x, out, depth + 1)?;
                    }
                }
                _ => return None,
            }
        }
        Value::Native(_) | Value::Intrinsic(_) | Value::Unknown => return None,
    }
    Some(())
}

/// The escaped HTML text of a value with no JSX parts (adjacent text parts
/// are concatenated).
pub fn html_text(v: &Value<'_>) -> Option<String> {
    let mut s = String::new();
    for c in children(v)? {
        match c {
            Child::Text(t) => s.push_str(&t),
            Child::Jsx(_) => return None,
        }
    }
    Some(krate_diag::escape::text(&s))
}

/// An attribute value before attribute-specific rules apply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttrValue {
    /// null, undefined or false: the attribute is not rendered.
    Omit,
    /// true: rendering depends on the attribute (boolean attributes render
    /// bare, `aria-*` and `data-*` render "true").
    True,
    /// A string value, not yet escaped.
    Text(String),
}

/// The attribute value of a primitive. None for objects, functions and
/// unknown values, which need attribute-specific handling.
pub fn attr_value(v: &Value<'_>) -> Option<AttrValue> {
    Some(match v {
        Value::Undefined | Value::Null | Value::Bool(false) => AttrValue::Omit,
        Value::Bool(true) => AttrValue::True,
        Value::String(s) => AttrValue::Text(s.to_string()),
        Value::Number(n) => AttrValue::Text(to_js_string(*n)),
        Value::BigInt(b) => AttrValue::Text(b.to_string()),
        _ => return None,
    })
}

fn js_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// JavaScript source for an expression that evaluates to an equal value,
/// safe to embed in a `<script>` element. None for values whose identity,
/// prototype or behaviour cannot be reproduced from source (functions,
/// shared or cyclic references, class instances, accessors, JSX, unknown).
pub fn to_js_source(v: &Value<'_>) -> Option<String> {
    let mut out = String::new();
    let mut seen = Vec::new();
    write_js(v, &mut out, &mut seen, 0)?;
    Some(out)
}

fn write_js(v: &Value<'_>, out: &mut String, seen: &mut Vec<*const ()>, depth: u32) -> Option<()> {
    if depth > 128 {
        return None;
    }
    match v {
        Value::Undefined => out.push_str("(void 0)"),
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if n.is_nan() {
                out.push_str("(0/0)");
            } else if n.is_infinite() {
                out.push_str(if *n > 0.0 { "(1/0)" } else { "(-1/0)" });
            } else if *n == 0.0 && n.is_sign_negative() {
                out.push_str("(-0)");
            } else if *n < 0.0 {
                out.push_str(&format!("({})", to_js_string(*n)));
            } else {
                out.push_str(&to_js_string(*n));
            }
        }
        Value::String(s) => js_string(s, out),
        Value::BigInt(b) => {
            if b.sign() == num_bigint::Sign::Minus {
                out.push_str(&format!("({b}n)"));
            } else {
                out.push_str(&format!("{b}n"));
            }
        }
        Value::Native(_) | Value::Intrinsic(_) | Value::Unknown => return None,
        Value::Object(o) => {
            if seen.contains(&o.ptr()) {
                return None;
            }
            seen.push(o.ptr());
            let d = o.borrow();
            let plain_proto = matches!(d.proto, Value::Intrinsic(Intrinsic::ObjectPrototype));
            let default_props = d.props.values().all(|p| {
                p.enumerable && p.writable && p.configurable && matches!(p.slot, Slot::Data(_))
            });
            if !d.extensible || d.frozen {
                return None;
            }
            match &d.kind {
                ObjectKind::Array(items) => {
                    if !d.props.is_empty()
                        || !matches!(d.proto, Value::Intrinsic(Intrinsic::ArrayPrototype))
                    {
                        return None;
                    }
                    out.push('[');
                    for (i, it) in items.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        if let Some(x) = it {
                            write_js(x, out, seen, depth + 1)?;
                        }
                    }
                    if matches!(items.last(), Some(None)) {
                        out.push(',');
                    }
                    out.push(']');
                }
                ObjectKind::Ordinary => {
                    if !plain_proto || !default_props {
                        return None;
                    }
                    out.push('{');
                    for (i, k) in d.ordered_keys().iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        if k.as_str() == "__proto__" {
                            out.push('[');
                            js_string(k, out);
                            out.push(']');
                        } else {
                            js_string(k, out);
                        }
                        out.push(':');
                        let Slot::Data(x) = &d.props[k].slot else {
                            return None;
                        };
                        write_js(x, out, seen, depth + 1)?;
                    }
                    out.push('}');
                }
                ObjectKind::Date(t) if d.props.is_empty() => {
                    out.push_str("new Date(");
                    write_js(&Value::Number(*t), out, seen, depth + 1)?;
                    out.push(')');
                }
                ObjectKind::Map(c) | ObjectKind::Set(c) if d.props.is_empty() => {
                    let is_map = matches!(d.kind, ObjectKind::Map(_));
                    out.push_str(if is_map { "new Map([" } else { "new Set([" });
                    for (i, (k, v)) in c.entries.iter().flatten().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        if is_map {
                            out.push('[');
                            write_js(k, out, seen, depth + 1)?;
                            out.push(',');
                            write_js(v, out, seen, depth + 1)?;
                            out.push(']');
                        } else {
                            write_js(k, out, seen, depth + 1)?;
                        }
                    }
                    out.push_str("])");
                }
                ObjectKind::RegExp(r) => {
                    let last = d.props.get("lastIndex").map(|p| &p.slot);
                    if d.props.len() != 1
                        || !matches!(last, Some(Slot::Data(Value::Number(n))) if *n == 0.0)
                    {
                        return None;
                    }
                    out.push_str("new RegExp(");
                    js_string(&r.source, out);
                    out.push(',');
                    js_string(&r.flags.as_string(), out);
                    out.push(')');
                }
                _ => return None,
            }
        }
    }
    Some(())
}

impl<'a> Evaluator<'a, '_> {
    /// JSON.stringify(value, null, indent). Ok(None) when the result is
    /// undefined; Err when stringify would throw or the evaluator declines.
    pub fn to_json(&mut self, v: &Value<'a>, indent: usize) -> Result<Option<String>, Decline> {
        let space = Value::Number(indent as f64);
        json::stringify(self, v, &Value::Undefined, &space).map_err(|e| match e {
            Abort::Decline(d) => d,
            Abort::Throw(_) => Decline {
                reason: "JSON.stringify throws",
            },
        })
    }
}
