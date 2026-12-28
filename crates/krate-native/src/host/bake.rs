//! Functions that run while the app is built (`@build` in TypeScript,
//! `//krate:build` in Go). Every call in the UI has literal arguments, and its
//! value stands in the page.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::Path;

use oxc_ast::AstKind;
use oxc_ast::ast::{Argument, ArrayExpressionElement, Expression, ObjectPropertyKind};
use oxc_semantic::Semantic;
use oxc_span::GetSpan;
use oxc_syntax::operator::UnaryOperator;
use serde_json::{Map, Number, Value};

/// The largest value, in bytes of JSON.
const MAX_BYTES: usize = 8 << 20;
const MAX_DEPTH: usize = 512;
const MAX_LENGTH: usize = 1_000_000;

/// How the UI uses a name of host code.
#[derive(Debug, Clone, PartialEq)]
pub enum How {
    /// Called with these literal arguments.
    Called(Vec<Value>),
    /// Called, and this argument (from 1) is not a literal.
    Computed(usize),
    /// Passed on, renamed or read.
    Mentioned,
}

/// One use of an imported name.
#[derive(Debug, Clone, PartialEq)]
pub struct Use {
    /// The name in the module it is imported from.
    pub name: String,
    /// The bytes of the call, or of the name.
    pub range: std::ops::Range<usize>,
    pub how: How,
}

/// Finds the uses of the top-level names in `locals`, which are those of other
/// modules by the local name. Names that are shadowed do not count.
pub fn uses(semantic: &Semantic<'_>, locals: &HashMap<String, String>) -> Vec<Use> {
    let scoping = semantic.scoping();
    let nodes = semantic.nodes();
    let mut out = Vec::new();
    for (local, &symbol) in scoping.get_bindings(scoping.root_scope_id()) {
        let Some(name) = locals.get(&**local) else {
            continue;
        };
        for r in scoping.get_resolved_references(symbol) {
            if !r.is_value() {
                continue;
            }
            let at = nodes.get_node(r.node_id()).kind().span();
            let (range, how) = match nodes.parent_kind(r.node_id()) {
                AstKind::CallExpression(c) if c.callee.span() == at && !c.optional => {
                    (c.span, arguments(&c.arguments))
                }
                _ => (at, How::Mentioned),
            };
            out.push(Use {
                name: name.clone(),
                range: range.start as usize..range.end as usize,
                how,
            });
        }
    }
    out.sort_by_key(|u| u.range.start);
    out
}

fn arguments(all: &[Argument<'_>]) -> How {
    let mut out = Vec::new();
    for (n, a) in all.iter().enumerate() {
        match a.as_expression().and_then(literal) {
            Some(v) => out.push(v),
            None => return How::Computed(n + 1),
        }
    }
    How::Called(out)
}

/// The value of an expression that is written out.
fn literal(e: &Expression<'_>) -> Option<Value> {
    let number = |n: f64| Number::from_f64(n).map(Value::Number);
    match e.get_inner_expression() {
        Expression::StringLiteral(s) => Some(s.value.as_str()?.into()),
        Expression::NumericLiteral(n) => number(n.value),
        Expression::BooleanLiteral(b) => Some(b.value.into()),
        Expression::NullLiteral(_) => Some(Value::Null),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
            let text = t.quasis.first()?.value.cooked.as_ref()?;
            Some(text.as_str()?.into())
        }
        Expression::UnaryExpression(u) => {
            let Expression::NumericLiteral(n) = u.argument.get_inner_expression() else {
                return None;
            };
            match u.operator {
                UnaryOperator::UnaryNegation => number(-n.value),
                UnaryOperator::UnaryPlus => number(n.value),
                _ => None,
            }
        }
        Expression::ArrayExpression(a) => {
            let element = |e: &ArrayExpressionElement<'_>| literal(e.as_expression()?);
            a.elements.iter().map(element).collect()
        }
        Expression::ObjectExpression(o) => {
            let mut out = Map::new();
            for p in &o.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else {
                    return None;
                };
                if p.shorthand {
                    return None;
                }
                let key = p.key.static_name()?.as_str()?.to_owned();
                out.insert(key, literal(&p.value)?);
            }
            Some(Value::Object(out))
        }
        _ => None,
    }
}

/// The text by which a stub finds a value: the arguments as `JSON.stringify`
/// writes them, with the keys of objects in order. [`KEY`] makes the same one.
pub fn key(arguments: &[Value]) -> String {
    let mut out = String::from("[");
    for (n, v) in arguments.iter().enumerate() {
        if n > 0 {
            out.push(',');
        }
        write_key(&mut out, v);
    }
    out + "]"
}

fn write_key(out: &mut String, v: &Value) {
    match v {
        Value::Number(n) => out.push_str(&number_text(n.as_f64().unwrap_or(0.0))),
        Value::Array(a) => out.push_str(&key(a)),
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().collect();
            // As JavaScript sorts texts.
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (n, k) in keys.into_iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{}:", Value::from(k.as_str()));
                write_key(out, &o[k]);
            }
            out.push('}');
        }
        other => {
            let _ = write!(out, "{other}");
        }
    }
}

/// A number as JavaScript writes it.
fn number_text(n: f64) -> String {
    let n = if n == 0.0 { 0.0 } else { n };
    if n != 0.0 && !(1e-6..1e21).contains(&n.abs()) {
        let text = format!("{n:e}");
        return match text.split_once('e') {
            Some((digits, power)) if !power.starts_with('-') => format!("{digits}e+{power}"),
            _ => text,
        };
    }
    n.to_string()
}

/// The values of build functions by the id of the function and [`key`], as JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table(pub BTreeMap<String, BTreeMap<String, String>>);

impl Table {
    pub fn set(&mut self, id: &str, key: &str, json: String) {
        let of = self.0.entry(id.to_owned()).or_default();
        of.insert(key.to_owned(), json);
    }

    pub fn get(&self, id: &str, key: &str) -> Option<&str> {
        Some(self.0.get(id)?.get(key)?)
    }

    /// What the module of the host client gets: the values, and the function
    /// that the stubs look them up with.
    pub fn module(&self) -> String {
        let mut out = String::from("const __krateBakedTable = {");
        for (n, (id, values)) in self.0.iter().enumerate() {
            let comma = if n > 0 { "," } else { "" };
            let _ = write!(out, "{comma}\n  {}: {{", Value::from(id.as_str()));
            for (n, (key, json)) in values.iter().enumerate() {
                let comma = if n > 0 { "," } else { "" };
                let _ = write!(out, "{comma}\n    {}: {json}", Value::from(key.as_str()));
            }
            out.push_str("\n  }");
        }
        out + "\n};\n" + KEY + LOOK_UP
    }
}

const KEY: &str = "function __krateKey(v) {
  if (v === undefined) return 'null';
  if (v === null || typeof v !== 'object') return JSON.stringify(v);
  if (Array.isArray(v)) return '[' + v.map(__krateKey).join(',') + ']';
  return '{' + Object.keys(v).sort().map(function (k) { return JSON.stringify(k) + ':' + __krateKey(v[k]); }).join(',') + '}';
}
";

const LOOK_UP: &str = "export function baked(id, args) {
  var t = __krateBakedTable[id], k = __krateKey(args);
  if (!t || !Object.prototype.hasOwnProperty.call(t, k)) {
    var e = new Error('no baked value for ' + id + '(' + k.slice(1, -1) + '): a build function can only be called with the literal arguments it has in the source');
    e.code = 'build_args';
    throw e;
  }
  var r = t[k];
  return r !== null && typeof r === 'object' ? JSON.parse(JSON.stringify(r)) : r;
}
";

/// Why a value cannot stand in a page, or nothing.
pub fn refused(json: &str) -> Option<String> {
    if json.len() > MAX_BYTES {
        let size = json.len();
        return Some(format!(
            "the value is {size} bytes of JSON, over the {MAX_BYTES} byte limit"
        ));
    }
    match serde_json::from_str(json) {
        Ok(v) => refused_value(&v, 1, ""),
        Err(e) => Some(format!("the value is not valid JSON: {e}")),
    }
}

fn refused_value(v: &Value, depth: usize, path: &str) -> Option<String> {
    let here = if path.is_empty() { "the result" } else { path };
    if depth > MAX_DEPTH {
        return Some(format!(
            "the value is nested deeper than {MAX_DEPTH} levels at {here}"
        ));
    }
    match v {
        Value::Array(a) if a.len() > MAX_LENGTH => Some(format!(
            "an array at {here} has {} elements, over the {MAX_LENGTH} limit",
            a.len()
        )),
        Value::Array(a) => a
            .iter()
            .enumerate()
            .find_map(|(n, v)| refused_value(v, depth + 1, &format!("{path}[{n}]"))),
        Value::Object(o) => {
            // A Go function sends these for what JSON does not have.
            let tags = [
                ("$b", "binary data"),
                ("$d", "a Date"),
                ("$m", "a Map"),
                ("$s", "a Set"),
            ];
            let tag = tags
                .iter()
                .find(|(t, _)| o.len() == 1 && o.contains_key(*t));
            if let Some((_, what)) = tag {
                return Some(format!(
                    "{here} is {what}, which cannot be baked; use plain JSON data"
                ));
            }
            o.iter()
                .find_map(|(k, v)| refused_value(v, depth + 1, &format!("{path}.{k}")))
        }
        _ => None,
    }
}

/// A function to call while the app is built.
#[derive(Debug, Clone)]
pub struct Call<'c> {
    pub id: &'c str,
    /// The module and the name of the function there.
    pub from: &'c str,
    pub name: &'c str,
    pub arguments: &'c [Value],
}

/// What became of a call.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// The JSON of the value.
    Ok(String),
    /// The function failed.
    Err(String),
    /// The value is no plain data.
    Bad(String),
}

/// Calls functions in a JavaScript runtime that has the language and nothing
/// else: no files, no network and no timers. `modules` are texts that are used in the
/// place of files.
pub fn run(
    root: &Path,
    calls: &[Call<'_>],
    modules: &BTreeMap<String, String>,
    resolve: krate_jseval::ResolveHook,
) -> Result<Vec<Outcome>, String> {
    let mut source = String::new();
    let mut list = Vec::new();
    for (n, c) in calls.iter().enumerate() {
        let from = Value::from(c.from);
        let _ = writeln!(source, "import * as __m{n} from {from};");
        let (id, name) = (Value::from(c.id), Value::from(c.name));
        let arguments = Value::from(Value::from(c.arguments).to_string());
        list.push(format!(
            "{{id: {id}, f: __m{n}[{name}], args: {arguments}}}"
        ));
    }
    let _ = writeln!(source, "const calls = [{}];", list.join(", "));
    source.push_str(DRIVER);
    let options = krate_jseval::Options {
        source,
        resolve_dir: root.to_owned(),
        sourcefile: Some("__krate_build.js".into()),
        await_jobs: true,
        virtual_files: modules
            .iter()
            .map(|(path, text)| (path.into(), text.clone()))
            .collect(),
        resolve_import: Some(resolve),
        ..krate_jseval::Options::default()
    };
    let out = krate_jseval::eval(&options).map_err(|e| e.to_string())?;
    let out: Vec<Option<Outcome>> = serde_json::from_value(out).map_err(|e| e.to_string())?;
    let settled = |o: Option<Outcome>| {
        o.unwrap_or_else(|| {
            Outcome::Err("the promise never settled (timers, fetch and other I/O are not available at build time)".into())
        })
    };
    Ok(out.into_iter().map(settled).collect())
}

/// Runs the calls. A value is checked while it becomes plain data, so the
/// message can name the part that is none.
const DRIVER: &str = r#"
const MAX_DEPTH = 512, MAX_LEN = 1000000;
const out = calls.map(() => null);
globalThis.__krateEvalResult = out;
function bad(path, msg) { throw Object.assign(new Error((path || "the result") + " " + msg), { bad: true }); }
function plain(v, depth, path, above) {
  if (depth > MAX_DEPTH) bad(path, "is nested deeper than " + MAX_DEPTH + " levels");
  switch (typeof v) {
    case "string": case "boolean": case "undefined": return v;
    case "number": return isFinite(v) ? v : bad(path, "is " + String(v) + ", which JSON cannot hold");
    case "bigint": case "function": case "symbol": return bad(path, "is a " + typeof v);
  }
  if (v === null) return null;
  if (typeof v.then === "function") bad(path, "is a promise nested in the result");
  if (above.includes(v)) bad(path, "is a circular structure");
  above = [...above, v];
  if (Array.isArray(v)) {
    if (v.length > MAX_LEN) bad(path, "is an array of " + v.length + " elements (limit " + MAX_LEN + ")");
    return Array.from(v, (x, i) => plain(x, depth + 1, path + "[" + i + "]", above) ?? null);
  }
  const proto = Object.getPrototypeOf(v);
  if (proto !== Object.prototype && proto !== null) {
    const name = (proto.constructor && proto.constructor.name) || "an unknown class";
    bad(path, "is " + name + ", not plain data (only strings, numbers, booleans, null, arrays and plain objects)");
  }
  const parts = Object.keys(v).map((k) => [k, plain(v[k], depth + 1, path + "." + k, above)]);
  return Object.fromEntries(parts.filter(([, x]) => x !== undefined));
}
calls.forEach(async (c, i) => {
  try {
    if (typeof c.f !== "function") throw new Error(c.id + " is not a function");
    const v = plain(await c.f(...JSON.parse(c.args)), 1, "", []);
    if (v === undefined) bad("", "is undefined");
    out[i] = { ok: JSON.stringify(v) };
  } catch (e) {
    const text = String((e && e.message) || e);
    out[i] = e && e.bad ? { bad: text } : { err: text };
  }
});
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_those_of_javascript() {
        let v = serde_json::json!([1, -0.5, 1e21, 1e-7, "a\"\u{2028}\n", null, true, {"b": [], "a": {}, "\u{e9}": 0.0}]);
        let v = v.as_array().expect("a list");
        assert_eq!(
            key(v),
            "[1,-0.5,1e+21,1e-7,\"a\\\"\u{2028}\\n\",null,true,{\"a\":{},\"b\":[],\"\u{e9}\":0}]"
        );
    }

    #[test]
    fn values_that_cannot_be_in_a_page() {
        assert_eq!(refused(r#"{"a":[1,{"$b":0,"x":1}]}"#), None);
        let why = refused(r#"{"a":[1,{"$d":0}]}"#).expect("a date");
        assert!(why.starts_with(".a[1] is a Date"), "{why}");
        assert!(refused("{").is_some());
        let deep = format!("{}{}", "[".repeat(100), "]".repeat(100));
        assert_eq!(refused(&deep), None);
    }
}
