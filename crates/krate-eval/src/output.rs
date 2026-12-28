//! Turning values into what the IR builder emits: HTML text children,
//! attribute values, embeddable JavaScript source and JSON.

use crate::builtins::{Intrinsic, json};
use crate::interp::{Abort, Decline, Evaluator};
use crate::number::to_js_string;
use crate::value::{JsxValue, ObjectKind, Slot, Value};

/// Shared work allowance for a page's output, including repeated references.
#[derive(Debug)]
pub struct OutputBudget {
    nodes: u64,
    bytes: usize,
}

impl Default for OutputBudget {
    fn default() -> Self {
        Self::from_limits(&crate::EvalLimits::default())
    }
}

impl OutputBudget {
    pub fn new(nodes: u64, bytes: usize) -> Self {
        Self { nodes, bytes }
    }

    pub fn from_limits(limits: &crate::EvalLimits) -> Self {
        Self::new(limits.max_steps, limits.max_string_len)
    }

    pub fn visit(&mut self) -> Option<()> {
        self.nodes = self.nodes.checked_sub(1)?;
        Some(())
    }

    pub fn emit(&mut self, bytes: usize) -> Option<()> {
        self.bytes = self.bytes.checked_sub(bytes)?;
        Some(())
    }
}

struct Writer<'b> {
    text: String,
    budget: &'b mut OutputBudget,
}

impl Writer<'_> {
    fn push_str(&mut self, s: &str) -> Option<()> {
        self.budget.emit(s.len())?;
        self.text.push_str(s);
        Some(())
    }

    fn push(&mut self, c: char) -> Option<()> {
        self.push_str(c.encode_utf8(&mut [0; 4]))
    }
}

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
    children_with_budget(v, &mut OutputBudget::default())
}

pub fn children_with_budget<'a>(
    v: &Value<'a>,
    budget: &mut OutputBudget,
) -> Option<Vec<Child<'a>>> {
    let mut out = Vec::new();
    push_children(v, &mut out, 0, budget)?;
    Some(out)
}

fn push_children<'a>(
    v: &Value<'a>,
    out: &mut Vec<Child<'a>>,
    depth: u32,
    budget: &mut OutputBudget,
) -> Option<()> {
    budget.visit()?;
    if depth > 64 {
        return None;
    }
    match v {
        Value::Undefined | Value::Null | Value::Bool(_) => {}
        Value::String(_) | Value::Number(_) | Value::BigInt(_) => {
            out.push(Child::Text(primitive_text(v, budget)?));
        }
        Value::Object(o) => {
            let d = o.borrow();
            match &d.kind {
                ObjectKind::Jsx(j) => out.push(Child::Jsx(j.clone())),
                ObjectKind::Array(items) => {
                    for item in items {
                        if let Some(x) = item {
                            push_children(x, out, depth + 1, budget)?;
                        } else {
                            budget.visit()?;
                        }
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
    html_text_with_budget(v, &mut OutputBudget::default())
}

pub fn html_text_with_budget(v: &Value<'_>, budget: &mut OutputBudget) -> Option<String> {
    let mut s = String::new();
    for c in children_with_budget(v, budget)? {
        match c {
            Child::Text(t) => s.push_str(&t),
            Child::Jsx(_) => return None,
        }
    }
    for byte in s.bytes() {
        match byte {
            b'&' => budget.emit(4)?,
            b'<' | b'>' => budget.emit(3)?,
            _ => {}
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
    attr_value_with_budget(v, &mut OutputBudget::default())
}

pub fn attr_value_with_budget(v: &Value<'_>, budget: &mut OutputBudget) -> Option<AttrValue> {
    budget.visit()?;
    Some(match v {
        Value::Undefined | Value::Null | Value::Bool(false) => AttrValue::Omit,
        Value::Bool(true) => AttrValue::True,
        _ => AttrValue::Text(primitive_text(v, budget)?),
    })
}

fn primitive_text(v: &Value<'_>, budget: &mut OutputBudget) -> Option<String> {
    let text = match v {
        Value::String(s) => {
            budget.emit(s.len())?;
            return Some(s.to_string());
        }
        Value::Number(n) => to_js_string(*n),
        Value::BigInt(b) => b.to_string(),
        _ => return None,
    };
    budget.emit(text.len())?;
    Some(text)
}

pub(crate) fn json_string(s: &str, budget: &mut OutputBudget) -> Option<String> {
    let mut out = Writer {
        text: String::new(),
        budget,
    };
    quoted_string(s, &mut out, false)?;
    Some(out.text)
}

fn js_string(s: &str, out: &mut Writer<'_>) -> Option<()> {
    quoted_string(s, out, true)
}

fn quoted_string(s: &str, out: &mut Writer<'_>, script: bool) -> Option<()> {
    out.push('"')?;
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\"")?,
            '\\' => out.push_str("\\\\")?,
            '\n' => out.push_str("\\n")?,
            '\r' => out.push_str("\\r")?,
            '\t' => out.push_str("\\t")?,
            '<' if script => out.push_str("\\u003c")?,
            '>' if script => out.push_str("\\u003e")?,
            '\u{2028}' if script => out.push_str("\\u2028")?,
            '\u{2029}' if script => out.push_str("\\u2029")?,
            '\u{8}' if !script => out.push_str("\\b")?,
            '\u{c}' if !script => out.push_str("\\f")?,
            c if (c as u32) < 0x20 || (script && c as u32 == 0x7f) => {
                out.push_str(&format!("\\u{:04x}", c as u32))?
            }
            c => out.push(c)?,
        }
    }
    out.push('"')
}

/// JavaScript source for an expression that evaluates to an equal value,
/// safe to embed in a `<script>` element. None for values whose identity,
/// prototype or behaviour cannot be reproduced from source (functions,
/// shared or cyclic references, class instances, accessors, JSX, unknown).
pub fn to_js_source(v: &Value<'_>) -> Option<String> {
    to_js_source_with_budget(v, &mut OutputBudget::default())
}

pub fn to_js_source_with_budget(v: &Value<'_>, budget: &mut OutputBudget) -> Option<String> {
    let mut out = Writer {
        text: String::new(),
        budget,
    };
    let mut seen = rustc_hash::FxHashSet::default();
    write_js(v, &mut out, &mut seen, 0)?;
    Some(out.text)
}

fn write_js(
    v: &Value<'_>,
    out: &mut Writer<'_>,
    seen: &mut rustc_hash::FxHashSet<*const ()>,
    depth: u32,
) -> Option<()> {
    out.budget.visit()?;
    if depth > 128 {
        return None;
    }
    match v {
        Value::Undefined => out.push_str("(void 0)")?,
        Value::Null => out.push_str("null")?,
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" })?,
        Value::Number(n) => {
            if n.is_nan() {
                out.push_str("(0/0)")?;
            } else if n.is_infinite() {
                out.push_str(if *n > 0.0 { "(1/0)" } else { "(-1/0)" })?;
            } else if *n == 0.0 && n.is_sign_negative() {
                out.push_str("(-0)")?;
            } else if *n < 0.0 {
                out.push_str(&format!("({})", to_js_string(*n)))?;
            } else {
                out.push_str(&to_js_string(*n))?;
            }
        }
        Value::String(s) => js_string(s, out)?,
        Value::BigInt(b) => {
            if b.sign() == num_bigint::Sign::Minus {
                out.push_str(&format!("({b}n)"))?;
            } else {
                out.push_str(&format!("{b}n"))?;
            }
        }
        Value::Native(_) | Value::Intrinsic(_) | Value::Unknown => return None,
        Value::Object(o) => {
            if !seen.insert(o.ptr()) {
                return None;
            }

            let d = o.borrow();
            let plain_proto = matches!(d.proto, Value::Intrinsic(Intrinsic::ObjectPrototype));
            if d.props.len() as u64 > out.budget.nodes {
                return None;
            }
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
                    out.push('[')?;
                    for (i, it) in items.iter().enumerate() {
                        if i > 0 {
                            out.push(',')?;
                        }
                        if let Some(x) = it {
                            write_js(x, out, seen, depth + 1)?;
                        } else {
                            out.budget.visit()?;
                        }
                    }
                    if matches!(items.last(), Some(None)) {
                        out.push(',')?;
                    }
                    out.push(']')?;
                }
                ObjectKind::Ordinary => {
                    if !plain_proto || !default_props {
                        return None;
                    }
                    out.push('{')?;
                    for (i, k) in d.ordered_keys().iter().enumerate() {
                        if i > 0 {
                            out.push(',')?;
                        }
                        if k.as_str() == "__proto__" {
                            out.push('[')?;
                            js_string(k, out)?;
                            out.push(']')?;
                        } else {
                            js_string(k, out)?;
                        }
                        out.push(':')?;
                        let Slot::Data(x) = &d.props[k].slot else {
                            return None;
                        };
                        write_js(x, out, seen, depth + 1)?;
                    }
                    out.push('}')?;
                }
                ObjectKind::Date(t) if d.props.is_empty() => {
                    out.push_str("new Date(")?;
                    write_js(&Value::Number(*t), out, seen, depth + 1)?;
                    out.push(')')?;
                }
                ObjectKind::Map(c) | ObjectKind::Set(c) if d.props.is_empty() => {
                    let is_map = matches!(d.kind, ObjectKind::Map(_));
                    out.push_str(if is_map { "new Map([" } else { "new Set([" })?;
                    for (i, (k, v)) in c.entries.iter().flatten().enumerate() {
                        if i > 0 {
                            out.push(',')?;
                        }
                        if is_map {
                            out.push('[')?;
                            write_js(k, out, seen, depth + 1)?;
                            out.push(',')?;
                            write_js(v, out, seen, depth + 1)?;
                            out.push(']')?;
                        } else {
                            write_js(k, out, seen, depth + 1)?;
                        }
                    }
                    out.push_str("])")?;
                }
                ObjectKind::RegExp(r) => {
                    let last = d.props.get("lastIndex").map(|p| &p.slot);
                    if d.props.len() != 1
                        || !matches!(last, Some(Slot::Data(Value::Number(n))) if *n == 0.0)
                    {
                        return None;
                    }
                    out.push_str("new RegExp(")?;
                    js_string(&r.source, out)?;
                    out.push(',')?;
                    js_string(&r.flags.as_string(), out)?;
                    out.push(')')?;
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
        let mut budget = OutputBudget::from_limits(self.ctx.limits());
        self.to_json_with_budget(v, indent, &mut budget)
    }

    pub fn to_json_with_budget(
        &mut self,
        v: &Value<'a>,
        indent: usize,
        budget: &mut OutputBudget,
    ) -> Result<Option<String>, Decline> {
        let space = Value::Number(indent as f64);
        json::stringify_with_budget(self, v, &Value::Undefined, &space, budget).map_err(|e| match e
        {
            Abort::Decline(d) => d,
            Abort::Throw(_) => Decline {
                reason: "JSON.stringify throws",
            },
        })
    }
}
