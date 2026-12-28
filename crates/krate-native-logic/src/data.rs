//! Literals that are all constants: compiled as their JSON text, which the
//! runtime parses, in place of code that builds them one value at a time.

use oxc_ast::ast::*;
use std::fmt::Write;

/// The JSON of `e` and how many values it has, when `JSON.parse` of that text
/// makes exactly what the literal makes.
pub fn json(e: &Expression<'_>) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut values = 0;
    write(e, &mut out, &mut values).then_some((out, values))
}

fn write(e: &Expression<'_>, out: &mut String, values: &mut usize) -> bool {
    *values += 1;
    match e {
        Expression::NullLiteral(_) => out.push_str("null"),
        Expression::BooleanLiteral(b) => out.push_str(if b.value { "true" } else { "false" }),
        Expression::NumericLiteral(n) => return number(n.value, out),
        Expression::StringLiteral(s) => return s.value.as_str().is_some_and(|s| string(s, out)),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
            let text = t.quasis.first().and_then(|q| q.value.cooked);
            return text
                .and_then(|c| c.as_str())
                .is_some_and(|s| string(s, out));
        }
        Expression::ParenthesizedExpression(p) => {
            *values -= 1;
            return write(&p.expression, out, values);
        }
        Expression::UnaryExpression(u) => match (u.operator, &u.argument) {
            (UnaryOperator::UnaryNegation, Expression::NumericLiteral(n)) => {
                return number(-n.value, out);
            }
            // What minifiers write for `true` and `false`.
            (UnaryOperator::LogicalNot, Expression::NumericLiteral(n)) => {
                out.push_str(if n.value == 0.0 { "true" } else { "false" });
            }
            _ => return false,
        },
        Expression::ArrayExpression(a) => {
            out.push('[');
            for (i, e) in a.elements.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if !e.as_expression().is_some_and(|e| write(e, out, values)) {
                    return false;
                }
            }
            out.push(']');
        }
        Expression::ObjectExpression(o) => {
            out.push('{');
            for (i, p) in o.properties.iter().enumerate() {
                let ObjectPropertyKind::ObjectProperty(p) = p else {
                    return false;
                };
                if p.shorthand {
                    return false;
                }
                // The `Static` variants are the keys that are not computed.
                let key = match &p.key {
                    PropertyKey::StaticIdentifier(k) => k.name.to_string(),
                    PropertyKey::StaticStringLiteral(s) => match s.value.as_str() {
                        Some(s) => s.to_string(),
                        None => return false,
                    },
                    PropertyKey::StaticNumericLiteral(n)
                        if n.value >= 0.0 && n.value <= 1e15 && n.value.fract() == 0.0 =>
                    {
                        format!("{}", n.value as u64)
                    }
                    _ => return false,
                };
                // In a literal this sets the prototype.
                if key == "__proto__" {
                    return false;
                }
                if i > 0 {
                    out.push(',');
                }
                string(&key, out);
                out.push(':');
                if !write(&p.value, out, values) {
                    return false;
                }
            }
            out.push('}');
        }
        _ => return false,
    }
    true
}

fn number(n: f64, out: &mut String) -> bool {
    if !n.is_finite() {
        return false;
    }
    let _ = write!(out, "{n:?}");
    true
}

fn string(s: &str, out: &mut String) -> bool {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    true
}
