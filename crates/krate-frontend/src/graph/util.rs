//! Small helpers over oxc AST values.

use oxc_ast::ast::{ArrowFunctionBody, ArrowFunctionExpression, FunctionBody};
use oxc_str::JSStr;

/// A JS string value as Rust text (lone surrogates become U+FFFD).
pub(crate) fn jss(v: JSStr<'_>) -> String {
    match v.as_str() {
        Some(s) => s.to_string(),
        None => v.display().to_string(),
    }
}

/// A JS string value borrowed as &str; "" when it holds a lone surrogate.
pub(crate) fn js_str(v: JSStr<'_>) -> &str {
    v.as_str().unwrap_or("")
}

/// The block body of an arrow function (None for `() => expr`).
pub(crate) fn arrow_block<'b, 'a>(
    a: &'b ArrowFunctionExpression<'a>,
) -> Option<&'b FunctionBody<'a>> {
    match &a.body {
        ArrowFunctionBody::FunctionBody(b) => Some(b),
        _ => None,
    }
}
