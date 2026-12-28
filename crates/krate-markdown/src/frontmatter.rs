//! Frontmatter: the YAML subset Krate reads between `---` lines.
//!
//! Supported: `key: value` maps (nested by indentation), `- item` lists,
//! plain, single- and double-quoted scalars (with the double-quoted
//! escapes), quoted values continued on following lines, `|` and `>` block
//! scalars with `-`/`+` chomping, `[a, b]` and `{k: v}` flow collections,
//! `#` comments, `true`/`false`/`null`/`~` and numbers. Anchors, aliases
//! and tags are not supported. Unquoted dates stay strings (`2026-01-02`),
//! as content schemas expect.
//!
//! [`parse`] is lenient; [`check`] reports what `parse` would read wrongly
//! (an unclosed quote, text after a closing quote, an unclosed flow
//! collection, a line that is not `key: value`), with 1-based positions in
//! the whole file.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// A frontmatter value. Maps are ordered by key.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Value>),
    Map(BTreeMap<String, Value>),
}

/// A frontmatter block, ordered by key.
pub type Map = BTreeMap<String, Value>;

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&Map> {
        match self {
            Value::Map(m) => Some(m),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(l) => Some(l),
            _ => None,
        }
    }

    /// The value as text: strings as they are, numbers and booleans
    /// printed, anything else empty.
    pub fn to_text(&self) -> String {
        match self {
            Value::Str(s) => s.clone(),
            Value::Bool(b) => b.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => format_float(*f),
            _ => String::new(),
        }
    }

    /// A list of strings: a list's non-empty items, or a string split at
    /// commas and whitespace (`keywords: a, b`).
    pub fn to_string_list(&self) -> Vec<String> {
        match self {
            Value::List(items) => items
                .iter()
                .map(Value::to_text)
                .filter(|s| !s.is_empty())
                .collect(),
            Value::Str(s) => s
                .trim()
                .trim_matches(|c| matches!(c, '[' | ']' | '"' | '\''))
                .split(|c: char| c == ',' || c.is_whitespace())
                .map(|p| p.trim_matches(|c| matches!(c, ',' | '"' | '\'')))
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// An integer reading (numbers truncate, strings parse, booleans 0/1).
    pub fn to_int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Float(f) => Some(*f as i64),
            Value::Bool(b) => Some(i64::from(*b)),
            Value::Str(s) => s.trim().parse().ok(),
            _ => None,
        }
    }

    /// A boolean reading (`true`, `"true"`, nonzero integers).
    pub fn to_bool(&self) -> bool {
        match self {
            Value::Bool(b) => *b,
            Value::Str(s) => matches!(s.trim(), "true" | "TRUE" | "True" | "1" | "t" | "T"),
            Value::Int(i) => *i != 0,
            _ => false,
        }
    }

    /// The value as JSON (maps keep key order).
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        self.write_json(&mut out);
        out
    }

    fn write_json(&self, out: &mut String) {
        match self {
            Value::Null => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Int(i) => {
                let _ = write!(out, "{i}");
            }
            Value::Float(f) if f.is_finite() => out.push_str(&format_float(*f)),
            Value::Float(_) => out.push_str("null"),
            Value::Str(s) => out.push_str(&json_string(s)),
            Value::List(items) => {
                out.push('[');
                for (i, v) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.write_json(out);
                }
                out.push(']');
            }
            Value::Map(m) => {
                out.push('{');
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&json_string(k));
                    out.push(':');
                    v.write_json(out);
                }
                out.push('}');
            }
        }
    }
}

/// A JSON string literal (also a valid JavaScript string literal).
pub fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// A float as JavaScript prints it for the values frontmatter holds:
/// integral values without a fraction.
pub fn format_float(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e15 {
        format!("{}", f as i64)
    } else {
        format!("{f}")
    }
}

/// The frontmatter of a document and its body (the text after the closing
/// `---`). A document without a closed block has no frontmatter and its
/// whole text is the body.
pub fn parse(src: &str) -> (Option<Map>, &str) {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let Some((block, body)) = split(src) else {
        return (None, src);
    };
    (Some(parse_block(block)), body)
}

/// The `---` block (without its fences) and the body after it.
fn split(src: &str) -> Option<(&str, &str)> {
    let mut lines = src.split_inclusive('\n');
    let first = lines.next()?;
    if first.trim() != "---" {
        return None;
    }
    let start = first.len();
    let mut pos = start;
    for line in lines {
        if line.trim() == "---" {
            let block = &src[start..pos];
            let body = &src[pos + line.len()..];
            return Some((block.strip_suffix('\n').unwrap_or(block), body));
        }
        pos += line.len();
    }
    None
}

/// The number of lines before the body (the frontmatter block and its
/// fences), for mapping body lines to file lines.
pub fn body_line_offset(src: &str) -> usize {
    let (_, body) = parse(src);
    src.matches('\n').count() - body.matches('\n').count()
}

/// Parses a frontmatter block (the text between the fences).
pub fn parse_block(block: &str) -> Map {
    let lines: Vec<&str> = block
        .split('\n')
        .map(|l| l.trim_end_matches('\r'))
        .collect();
    if block.trim().is_empty() {
        return Map::new();
    }
    parse_map(&lines, 0, Depth::new(&Cell::new(None))).0
}

const MAX_DEPTH: usize = 64;

#[derive(Clone, Copy)]
struct Depth<'a> {
    level: usize,
    line: usize,
    exceeded: &'a Cell<Option<usize>>,
}

impl<'a> Depth<'a> {
    fn new(exceeded: &'a Cell<Option<usize>>) -> Self {
        Self {
            level: 0,
            line: 0,
            exceeded,
        }
    }

    fn child(self, offset: usize) -> Self {
        Self {
            level: self.level + 1,
            line: self.line + offset,
            ..self
        }
    }

    fn too_deep(self) -> bool {
        if self.level < MAX_DEPTH {
            return false;
        }
        if self.exceeded.get().is_none() {
            self.exceeded.set(Some(self.line));
        }
        true
    }
}

fn indentation(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').count()
}

fn is_list_item(t: &str) -> bool {
    t == "-" || t.starts_with("- ")
}

fn is_skipped(t: &str) -> bool {
    t.is_empty() || t.starts_with('#')
}

fn next_content(lines: &[&str], start: usize) -> usize {
    (start..lines.len())
        .find(|&i| !is_skipped(lines[i].trim()))
        .unwrap_or(lines.len())
}

fn split_key_value(s: &str) -> Option<(&str, &str)> {
    let idx = s.find(':')?;
    if idx == 0 {
        return None;
    }
    let key = s[..idx].trim();
    (!key.is_empty()).then(|| (key, s[idx + 1..].trim()))
}

/// A `key: value` whose key is a plain word (for list items, where
/// `- a: b` is a map but `- "x: y"` is not).
fn split_simple_key_value(s: &str) -> Option<(&str, &str)> {
    let (k, v) = split_key_value(s)?;
    (!k.chars().any(|c| "[]{}()\"'".contains(c) || c == ' ')).then_some((k, v))
}

/// A map at `indent`; returns it and the number of lines it used.
fn parse_map(lines: &[&str], indent: usize, depth: Depth<'_>) -> (Map, usize) {
    if depth.too_deep() {
        return (Map::new(), lines.len());
    }
    let mut out = Map::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        if is_skipped(t) {
            i += 1;
            continue;
        }
        if is_list_item(t) {
            return (out, i);
        }
        let ind = indentation(line);
        if ind < indent {
            return (out, i);
        }
        if ind > indent {
            i += 1;
            continue;
        }
        let Some((key, rest)) = split_key_value(t) else {
            i += 1;
            continue;
        };
        let key = unquote_key(key).to_owned();
        if rest.is_empty() {
            let next = next_content(lines, i + 1);
            if next < lines.len() && indentation(lines[next]) > indent {
                let child = indentation(lines[next]);
                let (v, n) = if is_list_item(lines[next].trim()) {
                    let (l, n) = parse_list(&lines[i + 1..], child, depth.child(i + 1));
                    (Value::List(l), n)
                } else {
                    let (m, n) = parse_map(&lines[i + 1..], child, depth.child(i + 1));
                    (Value::Map(m), n)
                };
                out.insert(key, v);
                i += 1 + n;
                continue;
            }
            out.insert(key, Value::Str(String::new()));
        } else if let Some((style, chomp)) = block_scalar_header(rest) {
            let (v, n) = parse_block_scalar(&lines[i + 1..], indent, style, chomp);
            out.insert(key, Value::Str(v));
            i += 1 + n;
            continue;
        } else if let Some((v, n)) = multi_line_quoted(rest, &lines[i + 1..]) {
            out.insert(key, v);
            i += 1 + n;
            continue;
        } else {
            out.insert(key, scalar_at(rest, depth.child(i)));
        }
        i += 1;
    }
    (out, i)
}

fn unquote_key(k: &str) -> &str {
    let k = k.trim();
    let b = k.as_bytes();
    if b.len() >= 2 && (b[0] == b'"' || b[0] == b'\'') && b[b.len() - 1] == b[0] {
        &k[1..k.len() - 1]
    } else {
        k
    }
}

/// A list at `indent`; returns it and the number of lines it used.
fn parse_list(lines: &[&str], indent: usize, depth: Depth<'_>) -> (Vec<Value>, usize) {
    if depth.too_deep() {
        return (Vec::new(), lines.len());
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        if is_skipped(t) {
            i += 1;
            continue;
        }
        let ind = indentation(line);
        if ind < indent {
            return (out, i);
        }
        if ind > indent {
            i += 1;
            continue;
        }
        if !is_list_item(t) {
            return (out, i);
        }
        let item = t[1..].trim();
        if item.is_empty() {
            let next = next_content(lines, i + 1);
            if next < lines.len() && indentation(lines[next]) > indent {
                let child = indentation(lines[next]);
                let (v, n) = if is_list_item(lines[next].trim()) {
                    let (l, n) = parse_list(&lines[i + 1..], child, depth.child(i + 1));
                    (Value::List(l), n)
                } else {
                    let (m, n) = parse_map(&lines[i + 1..], child, depth.child(i + 1));
                    (Value::Map(m), n)
                };
                out.push(v);
                i += 1 + n;
                continue;
            }
            out.push(Value::Str(String::new()));
            i += 1;
            continue;
        }
        // The rest of the item and the more indented lines after it.
        let continued = |first: String| -> (Vec<String>, usize) {
            let mut block = vec![first];
            let mut j = i + 1;
            while j < lines.len() && indentation(lines[j]) > indent {
                block.push(lines[j].to_owned());
                j += 1;
            }
            (block, j)
        };
        if is_list_item(item) {
            // "- - a": a nested list starting on this line.
            let rest = item[1..].trim();
            let child = indent + 2;
            let (block, j) = continued(format!("{}- {rest}", " ".repeat(child)));
            let refs: Vec<&str> = block.iter().map(String::as_str).collect();
            out.push(Value::List(parse_list(&refs, child, depth.child(i)).0));
            i = j;
            continue;
        }
        if split_simple_key_value(item).is_some() {
            let (block, j) = continued(format!("{}{item}", " ".repeat(indent + 2)));
            let refs: Vec<&str> = block.iter().map(String::as_str).collect();
            out.push(Value::Map(parse_map(&refs, indent + 2, depth.child(i)).0));
            i = j;
            continue;
        }
        out.push(scalar_at(item, depth.child(i)));
        i += 1;
    }
    (out, i)
}

/// `|` or `>` with optional chomping and indentation indicators.
fn block_scalar_header(rest: &str) -> Option<(u8, u8)> {
    let b = rest.as_bytes();
    let style = *b.first()?;
    if style != b'|' && style != b'>' {
        return None;
    }
    let mut chomp = 0;
    for &c in &b[1..] {
        match c {
            b'-' | b'+' => chomp = c,
            b'1'..=b'9' => {}
            b' ' | b'#' => return Some((style, chomp)),
            _ => return None,
        }
    }
    Some((style, chomp))
}

fn parse_block_scalar(lines: &[&str], parent: usize, style: u8, chomp: u8) -> (String, usize) {
    let mut end = 0;
    let mut block_indent: Option<usize> = None;
    while end < lines.len() {
        if !lines[end].trim().is_empty() {
            let ind = indentation(lines[end]);
            if ind <= parent {
                break;
            }
            let bi = *block_indent.get_or_insert(ind);
            if ind < bi {
                break;
            }
        }
        end += 1;
    }
    let Some(bi) = block_indent else {
        return (String::new(), end);
    };
    let mut text: Vec<&str> = lines[..end]
        .iter()
        .map(|l| {
            if l.len() >= bi && l.is_char_boundary(bi) {
                &l[bi..]
            } else {
                l.trim_start_matches([' ', '\t'])
            }
        })
        .collect();
    let mut trailing = 0;
    while text.last().is_some_and(|l| l.trim().is_empty()) {
        text.pop();
        trailing += 1;
    }
    let mut out = if style == b'|' {
        text.join("\n")
    } else {
        let mut s = String::new();
        for (i, l) in text.iter().enumerate() {
            if i > 0 {
                let prev = text[i - 1];
                if l.trim().is_empty() {
                    s.push('\n');
                } else if prev.trim().is_empty() {
                    // The blank line already broke the paragraph.
                } else if l.starts_with(' ') || prev.starts_with(' ') {
                    s.push('\n');
                } else {
                    s.push(' ');
                }
            }
            s.push_str(l);
        }
        s
    };
    match chomp {
        b'-' => {}
        b'+' => out.push_str(&"\n".repeat(trailing + 1)),
        _ => {
            if !out.is_empty() {
                out.push('\n');
            }
        }
    }
    (out, end)
}

/// The index of the quote closing a quoted scalar that starts at s[0].
fn quote_end(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let q = *b.first()?;
    let mut i = 1;
    while i < b.len() {
        if q == b'"' && b[i] == b'\\' {
            i += 2;
            continue;
        }
        if b[i] == q {
            if q == b'\'' && b.get(i + 1) == Some(&b'\'') {
                i += 2;
                continue;
            }
            return Some(i);
        }
        i += 1;
    }
    None
}

/// A quoted value continued on the following lines (breaks fold to a
/// space, blank lines to newlines); returns it and the lines it used.
fn multi_line_quoted(rest: &str, following: &[&str]) -> Option<(Value, usize)> {
    if !(rest.starts_with('"') || rest.starts_with('\'')) || quote_end(rest).is_some() {
        return None;
    }
    let mut b = rest.to_owned();
    let mut breaks = 0;
    for (n, l) in following.iter().enumerate() {
        let t = l.trim();
        if t.is_empty() {
            breaks += 1;
            continue;
        }
        if breaks > 0 {
            b.push_str(&"\n".repeat(breaks));
        } else {
            b.push(' ');
        }
        breaks = 0;
        b.push_str(t);
        if quote_end(b.trim()).is_some() {
            return Some((parse_scalar(b.trim()), n + 1));
        }
    }
    None
}

/// A scalar or flow collection.
pub fn parse_scalar(raw: &str) -> Value {
    scalar_at(raw, Depth::new(&Cell::new(None)))
}

fn scalar_at(raw: &str, depth: Depth<'_>) -> Value {
    let mut raw = raw.trim();
    if raw.is_empty() {
        return Value::Str(String::new());
    }
    if !raw.starts_with(['"', '\'']) {
        if let Some(i) = raw.find(" #") {
            raw = raw[..i].trim();
        }
        if raw.is_empty() {
            return Value::Str(String::new());
        }
    }
    let b = raw.as_bytes();
    if b.len() >= 2 {
        if b[0] == b'"' && b[b.len() - 1] == b'"' {
            return Value::Str(unescape_double_quoted(&raw[1..raw.len() - 1]));
        }
        if b[0] == b'\'' && b[b.len() - 1] == b'\'' {
            return Value::Str(raw[1..raw.len() - 1].replace("''", "'"));
        }
    }
    match raw.to_ascii_lowercase().as_str() {
        "true" => return Value::Bool(true),
        "false" => return Value::Bool(false),
        "null" | "~" => return Value::Null,
        _ => {}
    }
    if looks_numeric(raw) {
        if let Ok(i) = raw.parse::<i64>() {
            return Value::Int(i);
        }
        if let Ok(f) = raw.parse::<f64>() {
            return Value::Float(f);
        }
    }
    if raw.starts_with(['[', '{']) && depth.too_deep() {
        return Value::Null;
    }
    if let Some(inner) = raw.strip_prefix('[') {
        let inner = inner.strip_suffix(']').unwrap_or(inner);
        return Value::List(
            split_outside_quotes(inner, b',')
                .into_iter()
                .map(|p| scalar_at(&p, depth.child(0)))
                .collect(),
        );
    }
    if let Some(inner) = raw.strip_prefix('{') {
        let inner = inner.strip_suffix('}').unwrap_or(inner);
        let mut m = Map::new();
        for part in split_outside_quotes(inner, b',') {
            if let Some((k, v)) = split_key_value(&part) {
                m.insert(unquote_key(k).to_owned(), scalar_at(v, depth.child(0)));
            }
        }
        return Value::Map(m);
    }
    Value::Str(raw.to_owned())
}

fn looks_numeric(raw: &str) -> bool {
    !raw.is_empty()
        && raw.char_indices().all(|(i, c)| {
            ((c == '-' || c == '+') && i == 0)
                || c == '.'
                || c == 'e'
                || c == 'E'
                || c.is_ascii_digit()
        })
}

fn unescape_double_quoted(s: &str) -> String {
    if !s.contains('\\') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(e) = chars.next() else {
            out.push('\\');
            break;
        };
        match e {
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            '0' => out.push('\0'),
            'a' => out.push('\u{7}'),
            'b' => out.push('\u{8}'),
            'e' => out.push('\u{1b}'),
            'f' => out.push('\u{c}'),
            'v' => out.push('\u{b}'),
            '_' => out.push('\u{a0}'),
            'N' => out.push('\u{85}'),
            'L' => out.push('\u{2028}'),
            'P' => out.push('\u{2029}'),
            'x' | 'u' | 'U' => {
                let n = match e {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                let hex: String = chars.clone().take(n).collect();
                let decoded = if hex.len() == n {
                    u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                } else {
                    None
                };
                match decoded {
                    Some(ch) => {
                        out.push(ch);
                        for _ in 0..n {
                            chars.next();
                        }
                    }
                    None => out.push(e),
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Splits at `sep` outside quotes and brackets; empty parts are dropped.
fn split_outside_quotes(s: &str, sep: u8) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    let (mut single, mut double) = (false, false);
    let mut depth = 0usize;
    let b = s.as_bytes();
    let push = |cur: &mut Vec<u8>, parts: &mut Vec<String>| {
        let v = String::from_utf8_lossy(cur).trim().to_owned();
        if !v.is_empty() {
            parts.push(v);
        }
        cur.clear();
    };
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b'\'' if !double => {
                single = !single;
                cur.push(c);
            }
            b'"' if !single => {
                double = !double;
                cur.push(c);
            }
            b'\\' if double && i + 1 < b.len() => {
                cur.push(c);
                i += 1;
                cur.push(b[i]);
            }
            b'[' | b'{' | b'(' if !single && !double => {
                depth += 1;
                cur.push(c);
            }
            b']' | b'}' | b')' if !single && !double => {
                depth = depth.saturating_sub(1);
                cur.push(c);
            }
            _ if c == sep && !single && !double && depth == 0 => push(&mut cur, &mut parts),
            _ => cur.push(c),
        }
        i += 1;
    }
    push(&mut cur, &mut parts);
    parts
}

/// A frontmatter problem with its 1-based position in the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub line: usize,
    pub col: usize,
    pub message: String,
    pub hint: &'static str,
    /// A warning (the block was not read) rather than an error.
    pub warning: bool,
}

const HINT_QUOTE: &str = "close the quote, or wrap the value in the other kind of quote; a value containing `: ` or `#` should be quoted";
const HINT_FLOW: &str = "close the bracket, or write the list one item per line";

fn shorten(s: &str) -> String {
    if s.len() > 40 {
        let mut end = 37;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &s[..end])
    } else {
        s.to_owned()
    }
}

/// The problems of a document's frontmatter: a block that is not read
/// (TOML `+++`, an unclosed `---`) as warnings, and values [`parse`]
/// would read wrongly as errors.
pub fn check(src: &str) -> Vec<Issue> {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let lines: Vec<&str> = src.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let mut issues = Vec::new();
    if lines.len() < 2 {
        return issues;
    }
    match lines[0].trim() {
        "+++" => {
            if lines[1..].iter().any(|l| l.trim() == "+++") {
                issues.push(Issue {
                    line: 1,
                    col: 1,
                    message: "TOML frontmatter (+++) is not supported and renders as body text"
                        .into(),
                    hint: "Use YAML frontmatter between --- lines, e.g. title: My page.",
                    warning: true,
                });
            }
            return issues;
        }
        "---" => {}
        _ => return issues,
    }
    let Some(close) = lines[1..]
        .iter()
        .position(|l| l.trim() == "---")
        .map(|p| p + 1)
    else {
        if split_key_value(lines[1].trim()).is_some() {
            issues.push(Issue {
                line: 1,
                col: 1,
                message: "frontmatter opened with --- is never closed, so it was not read".into(),
                hint: "Add a closing --- line after the last key.",
                warning: true,
            });
        }
        return issues;
    };
    let block = &lines[1..close];
    let mut report = |i: usize, col: usize, message: String, hint: &'static str| {
        issues.push(Issue {
            line: i + 2,
            col,
            message: format!("invalid frontmatter: {message}"),
            hint,
            warning: false,
        });
    };
    // Only reparse blocks long enough to contain that many collections.
    if block.len()
        + block
            .iter()
            .map(|line| line.matches(['-', '[', '{']).count())
            .sum::<usize>()
        >= MAX_DEPTH
    {
        let exceeded = Cell::new(None);
        parse_map(block, 0, Depth::new(&exceeded));
        if let Some(line) = exceeded.get() {
            report(
                line,
                1,
                format!("nesting exceeds {MAX_DEPTH} levels"),
                "reduce the nesting of maps and lists",
            );
            return issues;
        }
    }
    // The indent of the last key or item a plain scalar may continue from.
    let mut cont: Option<usize> = None;
    let mut i = 0;
    while i < block.len() {
        let line = block[i];
        let t = line.trim();
        if is_skipped(t) {
            i += 1;
            continue;
        }
        let ind = indentation(line);
        let mut item = t;
        let mut is_item = false;
        while is_list_item(item) {
            item = item[1..].trim();
            is_item = true;
        }
        if is_item && item.is_empty() {
            cont = None;
            i += 1;
            continue;
        }
        let value = if is_item {
            split_simple_key_value(item).map_or(item, |(_, v)| v)
        } else {
            match split_key_value(item) {
                Some((_, v)) => v,
                None => {
                    if !cont.is_some_and(|c| ind > c) {
                        report(
                            i,
                            ind + 1,
                            format!("expected `key: value`, found `{}`", shorten(t)),
                            "put each frontmatter entry on its own line as `key: value`",
                        );
                    }
                    i += 1;
                    continue;
                }
            }
        };
        if value.is_empty() || value.starts_with('#') {
            cont = Some(ind);
            i += 1;
            continue;
        }
        let col = line.rfind(value).map_or(ind + 1, |c| c + 1);
        if block_scalar_header(value).is_some() {
            while i + 1 < block.len()
                && (block[i + 1].trim().is_empty() || indentation(block[i + 1]) > ind)
            {
                i += 1;
            }
            cont = None;
            i += 1;
            continue;
        }
        match value.as_bytes()[0] {
            b'"' | b'\'' => {
                cont = None;
                match quote_end(value) {
                    None => match multi_line_quoted(value, &block[i + 1..]) {
                        Some((_, n)) => i += n,
                        None => report(
                            i,
                            col,
                            format!("quoted value is never closed: {}", shorten(value)),
                            HINT_QUOTE,
                        ),
                    },
                    Some(end) => {
                        let rest = value[end + 1..].trim();
                        if !rest.is_empty() && !rest.starts_with('#') {
                            report(
                                i,
                                col + end + 1,
                                format!(
                                    "unexpected text after the closing quote: {}",
                                    shorten(rest)
                                ),
                                HINT_QUOTE,
                            );
                        }
                    }
                }
            }
            b'[' | b'{' => {
                cont = None;
                if flow_depth(value) > 0 {
                    let mut text = value.to_owned();
                    let mut closed = false;
                    for (j, l) in block.iter().enumerate().skip(i + 1) {
                        text.push(' ');
                        text.push_str(l.trim());
                        if flow_depth(&text) <= 0 {
                            i = j;
                            closed = true;
                            break;
                        }
                    }
                    if !closed {
                        report(
                            i,
                            col,
                            format!("`{}` is never closed: {}", &value[..1], shorten(value)),
                            HINT_FLOW,
                        );
                    }
                }
            }
            _ => cont = Some(ind),
        }
        i += 1;
    }
    issues
}

/// How many flow collections stay open at the end of s, quotes ignored.
fn flow_depth(s: &str) -> i32 {
    let b = s.as_bytes();
    let mut depth = 0;
    let mut q = 0u8;
    let mut prev = 0u8;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if q == b'"' && c == b'\\' {
            i += 2;
            continue;
        }
        if q != 0 {
            if c == q {
                q = 0;
                prev = c;
            }
        } else if (c == b'"' || c == b'\'') && matches!(prev, 0 | b'[' | b'{' | b',' | b':') {
            q = c;
        } else if c == b'[' || c == b'{' {
            depth += 1;
            prev = c;
        } else if c == b']' || c == b'}' {
            depth -= 1;
            prev = c;
        } else if c == b'#' && i > 0 && b[i - 1] == b' ' {
            return depth;
        } else if c != b' ' && c != b'\t' {
            prev = c;
        }
        i += 1;
    }
    depth
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> Value {
        Value::Str(v.into())
    }

    #[test]
    fn excessive_block_and_flow_nesting_is_diagnosed() {
        let maps: String = (0..100)
            .map(|i| format!("{}key:\n", " ".repeat(i)))
            .collect();
        for block in [
            maps,
            format!("key:\n  {}end", "- ".repeat(1000)),
            format!("key: {}0{}", "[".repeat(1000), "]".repeat(1000)),
        ] {
            let src = format!("---\n{block}\n---\nbody");
            assert_eq!(parse(&src).1, "body");
            let issues = check(&src);
            assert!(
                issues
                    .iter()
                    .any(|i| !i.warning && i.message.contains("64 levels")),
                "{issues:?}"
            );
        }
        let shallow = format!("---\nkey: {}0{}\n---", "[".repeat(63), "]".repeat(63));
        assert!(check(&shallow).is_empty());
    }

    #[test]
    fn scalars_lists_maps_and_blocks() {
        let src = "---\ntitle: \"Hello: world\"\ndate: 2026-01-02\norder: 3\nratio: 1.5\ndraft: false\nnone: ~\ntags: [a, \"b, c\"]\nmeta: {k: v, n: 2}\nnested:\n  key: value\n  list:\n    - one\n    - two: 2\n      three: 3\ndesc: |\n  line one\n  line two\nfolded: >-\n  a\n  b\nquoted: \"first\n  second\"\n---\nBody\n";
        let (fm, body) = parse(src);
        let fm = fm.expect("frontmatter");
        assert_eq!(body, "Body\n");
        assert_eq!(fm["title"], s("Hello: world"));
        assert_eq!(fm["date"], s("2026-01-02"));
        assert_eq!(fm["order"], Value::Int(3));
        assert_eq!(fm["ratio"], Value::Float(1.5));
        assert_eq!(fm["draft"], Value::Bool(false));
        assert_eq!(fm["none"], Value::Null);
        assert_eq!(fm["tags"], Value::List(vec![s("a"), s("b, c")]));
        assert_eq!(fm["meta"].as_map().unwrap()["n"], Value::Int(2));
        let nested = fm["nested"].as_map().unwrap();
        assert_eq!(nested["key"], s("value"));
        let list = nested["list"].as_list().unwrap();
        assert_eq!(list[0], s("one"));
        assert_eq!(list[1].as_map().unwrap()["three"], Value::Int(3));
        assert_eq!(fm["desc"], s("line one\nline two\n"));
        assert_eq!(fm["folded"], s("a b"));
        assert_eq!(fm["quoted"], s("first second"));
        assert_eq!(body_line_offset(src), 24);
    }

    #[test]
    fn no_block_means_no_frontmatter() {
        assert_eq!(parse("# Title\n"), (None, "# Title\n"));
        assert_eq!(parse("---\ntitle: x\n").0, None);
        let (fm, body) = parse("---\n---\nx");
        assert_eq!(fm, Some(Map::new()));
        assert_eq!(body, "x");
    }

    #[test]
    fn check_reports_positions() {
        let unclosed = check("---\ntitle: \"bad\n---\n");
        assert_eq!(unclosed.len(), 1, "{unclosed:?}");
        assert_eq!((unclosed[0].line, unclosed[0].col), (2, 8));
        assert!(unclosed[0].message.contains("never closed"));
        let flow = check("---\nok: 1\nlist: [a, b\n---\n");
        assert_eq!(flow.len(), 1, "{flow:?}");
        assert_eq!(flow[0].line, 3);
        let after = check("---\nx: \"a\" b\n---\n");
        assert_eq!(after.len(), 1, "{after:?}");
        assert!(after[0].message.contains("after the closing quote"));
        let not_kv = check("---\njust text\n---\n");
        assert_eq!(not_kv.len(), 1, "{not_kv:?}");
        assert!(check("---\ntitle: x\n").iter().all(|i| i.warning));
        assert!(check("---\ntitle: \"a\"\ndesc: |\n  x: y\n---\n").is_empty());
    }

    #[test]
    fn json_is_sorted_and_typed() {
        let (fm, _) = parse("---\nb: 1\na: [x, 2.5, true]\n---\n");
        assert_eq!(
            Value::Map(fm.unwrap()).to_json(),
            r#"{"a":["x",2.5,true],"b":1}"#
        );
    }
}
