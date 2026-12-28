//! Go tailwind_cssparse.go: top-level at-rules and block bodies.

use std::borrow::Cow;

use crate::scan;

/// skipCSSString on a str, clamped to the length (Go would panic past it).
pub fn skip_css_string(s: &str, i: usize) -> usize {
    scan::skip_css_string(s.as_bytes(), i).min(s.len())
}

/// skipCSSString without the clamp, for loops that only compare it.
pub fn skip_css_string_raw(s: &str, i: usize) -> usize {
    scan::skip_css_string(s.as_bytes(), i)
}

/// skipCSSComment.
pub fn skip_css_comment(s: &str, i: usize) -> usize {
    scan::skip_css_comment(s.as_bytes(), i)
}

/// matchCSSBlock: the index of the "}" matching the "{" at open.
pub fn match_css_block(s: &str, open: usize) -> Option<usize> {
    scan::match_css_block(s.as_bytes(), open)
}

/// matchParen (css_module.go).
pub fn match_paren(s: &str, i: usize) -> Option<usize> {
    scan::match_paren(s.as_bytes(), i)
}

/// isCSSSpace.
pub fn is_css_space(c: u8) -> bool {
    scan::is_css_space(c)
}

/// A top-level at-rule found by [`top_level_at_rules`].
#[derive(Clone, Debug, Default)]
pub struct CssAtRule<'a> {
    /// Without "@", lower-case.
    pub name: Cow<'a, str>,
    pub prelude: &'a str,
    pub body: &'a str,
    pub has_body: bool,
    pub start: usize,
    pub end: usize,
}

/// topLevelAtRules lists the at-rules that sit at brace depth 0.
pub fn top_level_at_rules(s: &str) -> Vec<CssAtRule<'_>> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if i + 1 < b.len() && b[i + 1] == b'*' => {
                i = skip_css_comment(s, i);
                continue;
            }
            b'"' | b'\'' => {
                i = skip_css_string_raw(s, i);
                continue;
            }
            b'{' => {
                i = match match_css_block(s, i) {
                    Some(end) => end + 1,
                    None => b.len(),
                };
                continue;
            }
            b'@' => {
                if let Some(r) = read_at_rule(s, i) {
                    i = r.end;
                    out.push(r);
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// readAtRule.
pub fn read_at_rule(s: &str, at: usize) -> Option<CssAtRule<'_>> {
    let b = s.as_bytes();
    let mut j = at + 1;
    while j < b.len() && (b[j] == b'-' || b[j] == b'_' || b[j].is_ascii_alphanumeric()) {
        j += 1;
    }
    if j == at + 1 {
        return None;
    }
    let raw_name = &s[at + 1..j];
    let name = if raw_name.bytes().any(|c| c.is_ascii_uppercase()) {
        Cow::Owned(raw_name.to_ascii_lowercase())
    } else {
        Cow::Borrowed(raw_name)
    };
    let mut r = CssAtRule {
        name,
        start: at,
        ..Default::default()
    };
    let mut k = j;
    let mut paren = 0;
    while k < b.len() {
        let c = b[k];
        if c == b'"' || c == b'\'' {
            k = skip_css_string_raw(s, k);
            continue;
        }
        if c == b'/' && k + 1 < b.len() && b[k + 1] == b'*' {
            k = skip_css_comment(s, k);
            continue;
        }
        if c == b'(' {
            paren += 1;
        } else if c == b')' && paren > 0 {
            paren -= 1;
        }
        if paren == 0 && (c == b';' || c == b'{') {
            break;
        }
        k += 1;
    }
    r.prelude = s[j..k.min(b.len())].trim();
    if k >= b.len() {
        r.end = b.len();
        return Some(r);
    }
    if b[k] == b';' {
        r.end = k + 1;
        return Some(r);
    }
    match match_css_block(s, k) {
        None => {
            r.body = &s[k + 1..];
            r.has_body = true;
            r.end = b.len();
        }
        Some(end) => {
            r.body = &s[k + 1..end];
            r.has_body = true;
            r.end = end + 1;
        }
    }
    Some(r)
}

/// A "name: value" declaration.
#[derive(Clone, Copy, Debug, Default)]
pub struct CssDecl<'a> {
    pub name: &'a str,
    pub value: &'a str,
}

/// splitCSSBody splits a block body into declarations and nested blocks.
pub fn split_css_body(body: &str) -> (Vec<CssDecl<'_>>, Vec<&str>) {
    let mut decls = Vec::new();
    let mut nested = Vec::new();
    for n in split_css_nodes(body) {
        if n.block {
            nested.push(n.text);
            continue;
        }
        match n.text.find(':') {
            Some(c) if c > 0 => decls.push(CssDecl {
                name: n.text[..c].trim(),
                value: n.text[c + 1..].trim(),
            }),
            _ => {
                if !n.text.is_empty() {
                    nested.push(n.text);
                }
            }
        }
    }
    (decls, nested)
}

/// One top-level entry of a block body, in source order.
#[derive(Clone, Copy, Debug, Default)]
pub struct CssNode<'a> {
    pub block: bool,
    pub text: &'a str,
    pub prelude: &'a str,
    pub body: &'a str,
}

/// splitCSSNodes splits a block body into its declarations, statements and
/// nested blocks without losing their relative order.
pub fn split_css_nodes(body: &str) -> Vec<CssNode<'_>> {
    let b = body.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\r' | b';') {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            i = skip_css_comment(body, i);
            continue;
        }
        let start = i;
        let mut paren = 0;
        while i < b.len() {
            let c = b[i];
            if c == b'"' || c == b'\'' {
                i = skip_css_string_raw(body, i);
                continue;
            }
            if c == b'(' {
                paren += 1;
            } else if c == b')' && paren > 0 {
                paren -= 1;
            }
            if paren == 0 && (c == b';' || c == b'{') {
                break;
            }
            i += 1;
        }
        if i < b.len() && b[i] == b'{' {
            let end = match match_css_block(body, i) {
                Some(e) => e,
                None => b.len() - 1,
            };
            let inner = if end > i { &body[i + 1..end] } else { "" };
            out.push(CssNode {
                block: true,
                text: body[start..end + 1].trim(),
                prelude: body[start..i].trim(),
                body: inner,
            });
            i = end + 1;
            continue;
        }
        let text = body[start..i.min(b.len())].trim();
        if !text.is_empty() {
            out.push(CssNode {
                text,
                ..Default::default()
            });
        }
        i += 1;
    }
    out
}
