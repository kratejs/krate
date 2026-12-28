//! What jsx_inspect returns: an element's tag, attributes, class and
//! style, children, context and the file's imports.

use serde::Serialize;

use super::index::{ChildNode, ExprKind, Owner, Value};
use super::{File, Point, Range, is_intrinsic};

pub const ATTR_STRING: &str = "string";
pub const ATTR_EXPRESSION: &str = "expression";
pub const ATTR_SPREAD: &str = "spread";
pub const ATTR_BOOLEAN: &str = "boolean";

/// One attribute of an opening tag.
#[derive(Debug, Clone, Serialize)]
pub struct Attr {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub kind: &'static str,
    pub text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub expression: String,
    pub range: Range,
    #[serde(skip)]
    pub(crate) index: usize,
    #[serde(skip)]
    pub(crate) value_start: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClassInfo {
    pub attribute: String,
    pub kind: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub call: String,
    pub tokens: Vec<String>,
    pub editable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct StyleEntry {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub expression: String,
    pub text: String,
    pub range: Range,
}

#[derive(Debug, Clone, Serialize)]
pub struct StyleInfo {
    pub entries: Vec<StyleEntry>,
    pub editable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Child {
    pub index: usize,
    pub kind: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tag: String,
    pub text: String,
    pub range: Range,
    pub loc: Point,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportName {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub local: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Import {
    pub from: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub default: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub namespace: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<ImportName>,
    pub range: Range,
}

#[derive(Debug, Clone, Serialize)]
pub struct Component {
    pub name: String,
    pub exported: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
    pub file: String,
    pub range: Range,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParentInfo {
    pub tag: String,
    pub loc: Point,
    pub index: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SiblingRef {
    pub tag: String,
    pub loc: Point,
}

#[derive(Debug, Clone, Serialize)]
pub struct Inspection {
    pub file: String,
    pub tag: String,
    pub intrinsic: bool,
    #[serde(rename = "selfClosing")]
    pub self_closing: bool,
    pub range: Range,
    #[serde(rename = "openingRange")]
    pub opening: Range,
    pub attributes: Vec<Attr>,
    #[serde(rename = "className", skip_serializing_if = "Option::is_none")]
    pub class_name: Option<ClassInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<StyleInfo>,
    pub children: Vec<Child>,
    #[serde(rename = "inMap")]
    pub in_map: bool,
    #[serde(rename = "inConditional")]
    pub in_cond: bool,
    #[serde(rename = "dyn", skip_serializing_if = "Vec::is_empty")]
    pub dyn_: Vec<&'static str>,
    pub movable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component: Option<Component>,
    pub imports: Vec<Import>,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<ParentInfo>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub siblings: Vec<SiblingRef>,
}

/// Describes the element whose opening tag starts at line:col.
pub fn inspect(f: &File, line: usize, col: usize) -> Result<Inspection, String> {
    let i = f.element(line, col)?;
    Ok(f.inspect(i))
}

/// A JS string literal's body decoded (escapes, line continuations).
pub(crate) fn unescape_js(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(e) = it.next() else { break };
        match e {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            'v' => out.push('\u{b}'),
            '0' => out.push('\0'),
            '\n' => {}
            '\r' => {
                if it.peek() == Some(&'\n') {
                    it.next();
                }
            }
            'x' => {
                let h: String = it.by_ref().take(2).collect();
                if let Some(ch) = u32::from_str_radix(&h, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            'u' => {
                let h: String = if it.peek() == Some(&'{') {
                    it.next();
                    it.by_ref().take_while(|c| *c != '}').collect()
                } else {
                    it.by_ref().take(4).collect()
                };
                if let Some(ch) = u32::from_str_radix(&h, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// The index of the `=` after the attribute name in `text`, if any.
fn attr_eq(text: &str) -> Option<usize> {
    for (i, c) in text.char_indices() {
        match c {
            '=' => return Some(i),
            ' ' | '\t' | '\n' | '\r' => {
                let rest = text[i..].trim_start_matches([' ', '\t', '\r', '\n']);
                return rest.starts_with('=').then(|| text.len() - rest.len());
            }
            _ => {}
        }
    }
    None
}

pub(crate) fn find_attr<'a>(attrs: &'a [Attr], names: &[&str]) -> Option<&'a Attr> {
    attrs
        .iter()
        .find(|a| a.kind != ATTR_SPREAD && names.contains(&a.name.as_str()))
}

const CLASS_CALLS: &[&str] = &[
    "cn",
    "clsx",
    "cx",
    "classnames",
    "classNames",
    "twMerge",
    "twJoin",
];

fn starts_space(s: &str) -> bool {
    !s.is_empty() && s.trim_start_matches([' ', '\t', '\r', '\n']).len() != s.len()
}

fn ends_space(s: &str) -> bool {
    !s.is_empty() && s.trim_end_matches([' ', '\t', '\r', '\n']).len() != s.len()
}

/// A token of an object literal's source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok {
    Open,
    Close,
    Comma,
    Colon,
    Spread,
    Str,
    Word,
}

/// Tokens of JS source (strings, templates and comments as one token or
/// skipped), enough to read an object literal's properties.
fn tokens(src: &str) -> Vec<(Tok, usize, usize)> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(b.len());
            }
            b'{' | b'(' | b'[' => {
                out.push((Tok::Open, i, i + 1));
                i += 1;
            }
            b'}' | b')' | b']' => {
                out.push((Tok::Close, i, i + 1));
                i += 1;
            }
            b',' => {
                out.push((Tok::Comma, i, i + 1));
                i += 1;
            }
            b':' => {
                out.push((Tok::Colon, i, i + 1));
                i += 1;
            }
            b'.' if src[i..].starts_with("...") => {
                out.push((Tok::Spread, i, i + 3));
                i += 3;
            }
            b'"' | b'\'' | b'`' => {
                let start = i;
                let q = c;
                i += 1;
                let mut depth = 0usize;
                while i < b.len() {
                    if b[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if q == b'`' && b[i] == b'$' && b.get(i + 1) == Some(&b'{') {
                        depth += 1;
                        i += 2;
                        continue;
                    }
                    if q == b'`' && depth > 0 && b[i] == b'}' {
                        depth -= 1;
                        i += 1;
                        continue;
                    }
                    if b[i] == q && depth == 0 {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                out.push((Tok::Str, start, i.min(b.len())));
            }
            _ => {
                let start = i;
                while i < b.len()
                    && !matches!(
                        b[i],
                        b' ' | b'\t'
                            | b'\r'
                            | b'\n'
                            | b'{'
                            | b'('
                            | b'['
                            | b'}'
                            | b')'
                            | b']'
                            | b','
                            | b':'
                            | b'"'
                            | b'\''
                            | b'`'
                    )
                    && !(b[i] == b'/' && matches!(b.get(i + 1), Some(b'/' | b'*')))
                    && !src[i..].starts_with("...")
                {
                    i += src[i..].chars().next().map_or(1, char::len_utf8);
                }
                if i == start {
                    i += 1;
                }
                out.push((Tok::Word, start, i));
            }
        }
    }
    out
}

/// One property of an object literal, by source offsets.
#[derive(Debug, Clone)]
pub(crate) struct ObjEntry {
    pub key: String,
    pub spread: bool,
    pub start: usize,
    pub end: usize,
    pub val_start: usize,
    pub val_end: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct ObjLiteral {
    pub open: usize,
    pub close: usize,
    pub entries: Vec<ObjEntry>,
    /// A comma follows the last property.
    pub trailing: bool,
}

impl File {
    /// The attributes of element `i`'s opening tag.
    pub(crate) fn attrs(&self, i: usize) -> Vec<Attr> {
        let el = self.el(i);
        let mut out = Vec::new();
        for (k, a) in el.attrs.iter().enumerate() {
            if a.end <= a.start {
                continue;
            }
            let text = &self.src[a.start..a.end];
            let mut at = Attr {
                name: a.name.clone(),
                kind: ATTR_BOOLEAN,
                text: text.to_owned(),
                value: String::new(),
                expression: String::new(),
                range: self.range(a.start, a.end),
                index: k,
                value_start: None,
            };
            if a.spread {
                at.kind = ATTR_SPREAD;
                let inner = text[1..].trim();
                let inner = inner.strip_prefix("...").unwrap_or(inner);
                let inner = inner.strip_suffix('}').unwrap_or(inner);
                at.expression = inner.trim().to_owned();
            } else if let Some(eq) = attr_eq(text) {
                at.value_start = Some(a.start + eq + 1);
                let raw = text[eq + 1..].trim();
                if raw.starts_with(['"', '\'']) {
                    at.kind = ATTR_STRING;
                    if let Some(Value::Str(v)) = &a.value {
                        at.value.clone_from(v);
                    }
                } else {
                    at.kind = ATTR_EXPRESSION;
                    let raw = if raw.starts_with('{') && raw.ends_with('}') {
                        raw[1..raw.len() - 1].trim()
                    } else {
                        raw
                    };
                    at.expression = raw.to_owned();
                }
            }
            out.push(at);
        }
        out
    }

    pub(crate) fn class_info(&self, i: usize, attrs: &[Attr]) -> Option<ClassInfo> {
        let a = find_attr(attrs, &["className", "class"])?;
        let mut ci = ClassInfo {
            attribute: a.name.clone(),
            kind: "expression",
            call: String::new(),
            tokens: Vec::new(),
            editable: false,
        };
        let words = |s: &str| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        match a.kind {
            ATTR_STRING => {
                ci.kind = "string";
                ci.tokens = words(&a.value);
                ci.editable = true;
                return Some(ci);
            }
            ATTR_BOOLEAN | ATTR_SPREAD => return None,
            _ => {}
        }
        match &self.el(i).attrs[a.index].value {
            Some(Value::Expr(ExprKind::StringLit(v))) => {
                ci.kind = "string";
                ci.tokens = words(v);
                ci.editable = true;
            }
            Some(Value::Expr(ExprKind::Template(raws))) => {
                ci.kind = "template";
                let parts = raws.len().saturating_sub(1);
                for (k, raw) in raws.iter().enumerate() {
                    let ws: Vec<&str> = raw.split_whitespace().collect();
                    for (j, w) in ws.iter().enumerate() {
                        // A word touching an interpolation is only part of a class.
                        if j == 0 && k > 0 && !starts_space(raw)
                            || j == ws.len() - 1 && k < parts && !ends_space(raw)
                        {
                            continue;
                        }
                        ci.tokens.push((*w).to_owned());
                    }
                }
            }
            Some(Value::Expr(ExprKind::Call(callee, args)))
                if CLASS_CALLS.contains(&callee.as_str()) =>
            {
                ci.kind = "call";
                ci.call.clone_from(callee);
                for s in args {
                    ci.tokens.extend(words(s));
                }
            }
            _ => {}
        }
        Some(ci)
    }

    /// The object literal whose `{` is at `open`, read up to `limit`.
    pub(crate) fn parse_object(&self, open: usize, limit: usize) -> Option<ObjLiteral> {
        let toks = tokens(&self.src[open..limit]);
        if toks.first().map(|t| t.0) != Some(Tok::Open) {
            return None;
        }
        let mut obj = ObjLiteral {
            open,
            close: 0,
            entries: Vec::new(),
            trailing: false,
        };
        let mut depth = 0usize;
        let mut cur: Option<ObjEntry> = None;
        let mut saw_colon = false;
        let mut last_sig: Option<usize> = None;
        let finish = |cur: &mut Option<ObjEntry>, at: usize, obj: &mut ObjLiteral| {
            if let Some(mut c) = cur.take() {
                c.end = at;
                if c.val_end == 0 {
                    c.val_end = at;
                }
                obj.entries.push(c);
            }
        };
        for (i, &(kind, s, e)) in toks.iter().enumerate() {
            let (off, end) = (open + s, open + e);
            match kind {
                Tok::Open => {
                    depth += 1;
                    if depth == 1 {
                        continue;
                    }
                }
                Tok::Close => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        let at = last_sig.map_or(off, |l| open + toks[l].2);
                        if let Some(c) = cur.as_mut() {
                            c.val_end = at;
                        }
                        finish(&mut cur, at, &mut obj);
                        obj.close = off;
                        obj.trailing = last_sig.is_some_and(|l| toks[l].0 == Tok::Comma);
                        return Some(obj);
                    }
                }
                _ => {}
            }
            if depth == 1 {
                match kind {
                    Tok::Comma => {
                        let at = last_sig.map_or(off, |l| open + toks[l].2);
                        if let Some(c) = cur.as_mut() {
                            c.val_end = at;
                        }
                        finish(&mut cur, at, &mut obj);
                        saw_colon = false;
                        last_sig = Some(i);
                        continue;
                    }
                    Tok::Spread if cur.is_none() => {
                        cur = Some(ObjEntry {
                            key: String::new(),
                            spread: true,
                            start: off,
                            end: 0,
                            val_start: end,
                            val_end: 0,
                        });
                    }
                    _ if cur.is_none() => {
                        let text = &self.src[off..end];
                        let key = if kind == Tok::Str {
                            unescape_js(text.trim_matches(['"', '\'']))
                        } else {
                            text.to_owned()
                        };
                        cur = Some(ObjEntry {
                            key,
                            spread: false,
                            start: off,
                            end: 0,
                            val_start: off,
                            val_end: 0,
                        });
                    }
                    Tok::Colon if !saw_colon => {
                        saw_colon = true;
                        if let (Some(c), Some(next)) = (cur.as_mut(), toks.get(i + 1)) {
                            c.val_start = open + next.1;
                        }
                    }
                    _ => {}
                }
            }
            last_sig = Some(i);
        }
        None
    }

    pub(crate) fn style_object(&self, i: usize, a: &Attr) -> Option<ObjLiteral> {
        if a.kind != ATTR_EXPRESSION {
            return None;
        }
        let node = &self.el(i).attrs[a.index];
        if !matches!(node.value, Some(Value::Expr(ExprKind::Object))) {
            return None;
        }
        let end = node.end;
        let mut k = a.value_start?;
        let b = self.src.as_bytes();
        while k < end && b[k] != b'{' {
            k += 1;
        }
        k += 1;
        while k < end && b[k] != b'{' {
            k += 1;
        }
        if k >= end {
            return None;
        }
        self.parse_object(k, end)
    }

    pub(crate) fn style_info(&self, i: usize, attrs: &[Attr]) -> Option<StyleInfo> {
        let a = find_attr(attrs, &["style"])?;
        let Some(obj) = self.style_object(i, a) else {
            return Some(StyleInfo {
                entries: Vec::new(),
                editable: false,
            });
        };
        let entries = obj
            .entries
            .iter()
            .filter(|e| !e.spread)
            .map(|e| {
                let val = self.src[e.val_start..e.val_end].trim();
                let (value, expression) = match js_string_value(val) {
                    Some(v) => (v, String::new()),
                    None => (String::new(), val.to_owned()),
                };
                StyleEntry {
                    name: e.key.clone(),
                    value,
                    expression,
                    text: self.src[e.start..e.end].to_owned(),
                    range: self.range(e.start, e.end),
                }
            })
            .collect();
        Some(StyleInfo {
            entries,
            editable: true,
        })
    }

    pub(crate) fn children(&self, i: usize) -> Vec<Child> {
        self.children_of(&self.el(i).children)
    }

    fn children_of(&self, kids: &[ChildNode]) -> Vec<Child> {
        let mut out = Vec::new();
        for c in kids {
            let (kind, tag, text, start, end) = match c {
                ChildNode::Text { start, end, value } => {
                    let raw = &self.src[*start..*end];
                    let s =
                        start + (raw.len() - raw.trim_start_matches([' ', '\t', '\r', '\n']).len());
                    let e = end - (raw.len() - raw.trim_end_matches([' ', '\t', '\r', '\n']).len());
                    ("text", String::new(), value.trim().to_owned(), s, e.max(s))
                }
                ChildNode::Expr { start, end } => (
                    "expression",
                    String::new(),
                    self.src[*start..*end].trim().to_owned(),
                    *start,
                    *end,
                ),
                ChildNode::Element(k) => {
                    let el = self.el(*k);
                    (
                        "element",
                        el.name.clone(),
                        self.src[el.start..el.end].to_owned(),
                        el.start,
                        el.end,
                    )
                }
                ChildNode::Fragment(k) => {
                    let f = &self.idx.frags[*k];
                    (
                        "fragment",
                        String::new(),
                        self.src[f.start..f.end].to_owned(),
                        f.start,
                        f.end,
                    )
                }
            };
            let range = self.range(start, end);
            out.push(Child {
                index: out.len(),
                kind,
                tag,
                text,
                range,
                loc: range.start,
            });
        }
        out
    }

    pub(crate) fn imports(&self) -> Vec<Import> {
        self.idx
            .imports
            .iter()
            .map(|im| Import {
                from: im.source.clone(),
                default: im.default.clone(),
                namespace: im.namespace.clone(),
                names: im
                    .named
                    .iter()
                    .map(|(name, local)| ImportName {
                        name: name.clone(),
                        local: if local != name {
                            local.clone()
                        } else {
                            String::new()
                        },
                    })
                    .collect(),
                range: self.range(im.start, im.end),
            })
            .collect()
    }

    pub(crate) fn component(&self, i: usize) -> Option<Component> {
        let c = self.el(i).component.as_ref()?;
        let end = match self.top_stmt_end(c.pos) {
            e if e > 0 => e as usize,
            _ => self.src.len(),
        };
        Some(Component {
            name: c.name.clone(),
            exported: c.exported,
            default: c.default,
            file: self.path.clone(),
            range: if c.pos >= 0 {
                self.range(c.pos as usize, end)
            } else {
                Range::default()
            },
        })
    }

    pub(crate) fn inspect(&self, i: usize) -> Inspection {
        let el = self.el(i);
        let attributes = self.attrs(i);
        let mut inn = Inspection {
            file: self.path.clone(),
            tag: el.name.clone(),
            intrinsic: is_intrinsic(&el.name),
            self_closing: el.self_closing,
            range: self.range(el.start, el.end),
            opening: self.range(el.start, el.open_end),
            class_name: self.class_info(i, &attributes),
            style: self.style_info(i, &attributes),
            attributes,
            children: self.children(i),
            in_map: el.in_map,
            in_cond: el.in_cond,
            dyn_: el.dyn_.clone(),
            movable: false,
            component: self.component(i),
            imports: self.imports(),
            source: self.src[el.start..el.end].to_owned(),
            parent: None,
            siblings: Vec::new(),
        };
        if let Some((owner, kids, k)) = self.parent(i) {
            inn.movable = !inn.in_map;
            let (tag, start) = match owner {
                Owner::Element(o) => (self.el(o).name.clone(), self.el(o).start),
                Owner::Fragment(f) => (String::new(), self.idx.frags[f].start),
            };
            inn.parent = Some(ParentInfo {
                tag,
                loc: self.point(start),
                index: k,
            });
            for c in kids {
                if let ChildNode::Element(s) = c
                    && *s != i
                {
                    inn.siblings.push(SiblingRef {
                        tag: self.el(*s).name.clone(),
                        loc: self.point(self.el(*s).start),
                    });
                }
            }
        }
        inn
    }
}

/// A plain JS string literal decoded (`'...'`, `"..."`, or a template
/// without interpolations).
pub(crate) fn js_string_value(s: &str) -> Option<String> {
    if s.len() < 2 {
        return None;
    }
    let q = s.as_bytes()[0];
    if !matches!(q, b'"' | b'\'' | b'`') || s.as_bytes()[s.len() - 1] != q {
        return None;
    }
    let inner = &s[1..s.len() - 1];
    if q == b'`' && inner.contains("${") {
        return None;
    }
    let b = inner.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        if b[i] == q {
            return None;
        }
        i += 1;
    }
    Some(unescape_js(inner))
}
