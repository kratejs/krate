//! JSON the way the Go migrator reads and writes it: values decoded into Go
//! maps (keys sorted, numbers float64), written without HTML escaping, with
//! the key order of the original file where Go kept it (Go's
//! orderedjson.go and marshalPackageJSON).

use krate_config::json::{self, Json};

/// Go's json.Unmarshal into `any`: None on a syntax error or a number that
/// does not fit a float64.
pub(crate) fn decode_any(data: &[u8]) -> Option<Json> {
    json::parse(data).ok()?.go_any_roundtrip().ok()
}

/// The keys of a JSON object in file order (Go's jsonKeyOrder).
pub(crate) fn key_order(raw: Option<&Json>) -> Vec<String> {
    match raw {
        Some(Json::Object(pairs)) => pairs.iter().map(|(k, _)| k.clone()).collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn obj(v: &Json) -> Option<&Vec<(String, Json)>> {
    match v {
        Json::Object(p) => Some(p),
        _ => None,
    }
}

pub(crate) fn obj_mut(v: &mut Json) -> Option<&mut Vec<(String, Json)>> {
    match v {
        Json::Object(p) => Some(p),
        _ => None,
    }
}

pub(crate) fn get<'a>(v: &'a Json, key: &str) -> Option<&'a Json> {
    obj(v)?.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

pub(crate) fn get_mut<'a>(v: &'a mut Json, key: &str) -> Option<&'a mut Json> {
    obj_mut(v)?
        .iter_mut()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

/// Sets key (in place when present, appended otherwise), like a Go map
/// assignment.
pub(crate) fn set(v: &mut Json, key: &str, value: Json) {
    if let Some(p) = obj_mut(v) {
        if let Some(slot) = p.iter_mut().find(|(k, _)| k == key) {
            slot.1 = value;
        } else {
            p.push((key.to_string(), value));
        }
    }
}

pub(crate) fn remove(v: &mut Json, key: &str) {
    if let Some(p) = obj_mut(v) {
        p.retain(|(k, _)| k != key);
    }
}

pub(crate) fn str_val(v: &Json) -> Option<&str> {
    v.as_str()
}

pub(crate) fn string(s: impl Into<String>) -> Json {
    Json::String(s.into())
}

pub(crate) fn empty_object() -> Json {
    Json::Object(Vec::new())
}

/// Writes a JSON string the way Go's encoder does with SetEscapeHTML(false).
pub(crate) fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Go's encoder output of a value, compact or indented with prefix and
/// indent. Object keys are written in the order the value holds them.
pub(crate) fn encode(v: &Json, prefix: &str, indent: Option<&str>) -> String {
    let mut out = String::new();
    write_value(&mut out, v, prefix, indent, 0);
    out
}

fn newline(out: &mut String, prefix: &str, indent: &str, depth: usize) {
    out.push('\n');
    out.push_str(prefix);
    for _ in 0..depth {
        out.push_str(indent);
    }
}

fn write_value(out: &mut String, v: &Json, prefix: &str, indent: Option<&str>, depth: usize) {
    match v {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Number(n) => out.push_str(n),
        Json::String(s) => write_string(out, s),
        Json::Array(items) => {
            out.push('[');
            if !items.is_empty() {
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    if let Some(ind) = indent {
                        newline(out, prefix, ind, depth + 1);
                    }
                    write_value(out, item, prefix, indent, depth + 1);
                }
                if let Some(ind) = indent {
                    newline(out, prefix, ind, depth);
                }
            }
            out.push(']');
        }
        Json::Object(pairs) => {
            out.push('{');
            if !pairs.is_empty() {
                for (i, (k, item)) in pairs.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    if let Some(ind) = indent {
                        newline(out, prefix, ind, depth + 1);
                    }
                    write_string(out, k);
                    out.push(':');
                    if indent.is_some() {
                        out.push(' ');
                    }
                    write_value(out, item, prefix, indent, depth + 1);
                }
                if let Some(ind) = indent {
                    newline(out, prefix, ind, depth);
                }
            }
            out.push('}');
        }
    }
}

/// A Go map's marshal order: every object's keys sorted.
pub(crate) fn sorted(v: &Json) -> Json {
    match v {
        Json::Array(items) => Json::Array(items.iter().map(sorted).collect()),
        Json::Object(pairs) => {
            let mut p: Vec<(String, Json)> =
                pairs.iter().map(|(k, v)| (k.clone(), sorted(v))).collect();
            p.sort_by(|a, b| a.0.cmp(&b.0));
            Json::Object(p)
        }
        other => other.clone(),
    }
}

/// v with every object's keys in the order orig had them, keys orig lacks
/// after them sorted (Go's ordered).
fn ordered(orig: Option<&Json>, v: &Json) -> Json {
    match v {
        Json::Object(pairs) => {
            let mut keys: Vec<String> = Vec::new();
            for k in key_order(orig) {
                if pairs.iter().any(|(pk, _)| *pk == k) && !keys.contains(&k) {
                    keys.push(k);
                }
            }
            let mut added: Vec<String> = pairs
                .iter()
                .map(|(k, _)| k.clone())
                .filter(|k| !keys.contains(k))
                .collect();
            added.sort();
            added.dedup();
            keys.extend(added);
            Json::Object(
                keys.into_iter()
                    .map(|k| {
                        let child = orig.and_then(|o| o.get(&k));
                        let val = pairs
                            .iter()
                            .rev()
                            .find(|(pk, _)| *pk == k)
                            .map(|(_, v)| v)
                            .unwrap_or(&Json::Null);
                        let out = ordered(child, val);
                        (k, out)
                    })
                    .collect(),
            )
        }
        Json::Array(items) => {
            let raw = match orig {
                Some(Json::Array(a)) => Some(a),
                _ => None,
            };
            Json::Array(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| ordered(raw.and_then(|a| a.get(i)), item))
                    .collect(),
            )
        }
        other => other.clone(),
    }
}

/// Go's marshalKeepingOrder: indented, original key order, a trailing
/// newline, `&` and `<` written as they are.
pub(crate) fn marshal_keeping_order(orig: &[u8], v: &Json) -> String {
    let raw = json::parse(orig).ok();
    let mut s = encode(&ordered(raw.as_ref(), v), "", Some("  "));
    s.push('\n');
    s
}

/// Go's marshalPackageJSON: the top-level keys and each top-level object's
/// keys keep the file's order (dependency maps that were sorted stay
/// sorted), new keys go last sorted, and deeper objects sort their keys as a
/// Go map does.
pub(crate) fn marshal_package_json(orig: &[u8], pkg: &Json) -> String {
    let raw = json::parse(orig).ok();
    let order = |m: &[(String, Json)], keys: &[String], sort_rest: bool| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for k in keys {
            if m.iter().any(|(mk, _)| mk == k) && !out.contains(k) {
                out.push(k.clone());
            }
        }
        let mut rest: Vec<String> = m
            .iter()
            .map(|(k, _)| k.clone())
            .filter(|k| !out.contains(k))
            .collect();
        rest.sort();
        rest.dedup();
        if sort_rest && !out.is_empty() {
            out.extend(rest);
            out.sort();
            return out;
        }
        out.extend(rest);
        out
    };
    let empty = Vec::new();
    let top_pairs = obj(pkg).unwrap_or(&empty);
    let top = order(top_pairs, &key_order(raw.as_ref()), false);
    let lookup = |m: &[(String, Json)], k: &str| -> Json {
        m.iter()
            .rev()
            .find(|(mk, _)| mk == k)
            .map(|(_, v)| v.clone())
            .unwrap_or(Json::Null)
    };
    let mut b = String::from("{\n");
    for (i, k) in top.iter().enumerate() {
        let mut ks = String::new();
        write_string(&mut ks, k);
        b.push_str(&format!("  {ks}: "));
        let val = lookup(top_pairs, k);
        match &val {
            Json::Object(m) if !m.is_empty() => {
                let keys = key_order(raw.as_ref().and_then(|r| r.get(k)));
                let is_sorted = keys.windows(2).all(|w| w[0] <= w[1]);
                let sorted_deps = k.ends_with("ependencies") && is_sorted;
                let inner = order(m, &keys, sorted_deps);
                b.push_str("{\n");
                for (j, ik) in inner.iter().enumerate() {
                    let mut iks = String::new();
                    write_string(&mut iks, ik);
                    let vb = encode(&sorted(&lookup(m, ik)), "    ", Some("  "));
                    b.push_str(&format!("    {iks}: {vb}"));
                    if j + 1 < inner.len() {
                        b.push(',');
                    }
                    b.push('\n');
                }
                b.push_str("  }");
            }
            _ => b.push_str(&encode(&sorted(&val), "  ", Some("  "))),
        }
        if i + 1 < top.len() {
            b.push(',');
        }
        b.push('\n');
    }
    b.push_str("}\n");
    b
}

/// Go's json.MarshalIndent(v, "", "  ") of a decoded map (keys sorted, HTML
/// escaped) plus a newline.
pub(crate) fn marshal_indent_map(v: &Json) -> String {
    let mut s = json::marshal_indent(&sorted(v));
    s.push('\n');
    s
}

/// Go's strconv.Quote for the strings the migrator quotes in notes.
pub(crate) fn go_quote(s: &str) -> String {
    json::go_quote(s)
}
