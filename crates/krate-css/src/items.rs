//! Go `css_items.go`: splitting a CSS body into statements and blocks, and
//! declaration helpers.

// Mirrors the Go control flow case by case, so nested ifs stay as in Go.
#![allow(clippy::collapsible_match, clippy::collapsible_if)]
use std::borrow::Cow;

use crate::goutil::{eq_fold, to_lower, trim_space};
use crate::scan::{css_skip_string, skip_css_comment};

/// One top-level unit of a CSS body: a statement ended by ';' or a block
/// `head { body }`.
#[derive(Clone, Copy, Debug)]
pub struct CssItem<'a> {
    /// Text before ';' or '{', including leading trivia.
    pub head: &'a [u8],
    /// Block body without braces.
    pub body: &'a [u8],
    pub block: bool,
    /// The statement had its ';', the block had its '}'.
    pub closed: bool,
}

/// splitCSSItems. Concatenating every item (head plus its terminator or
/// braces) reproduces the input exactly.
pub fn split_css_items(s: &[u8]) -> Vec<CssItem<'_>> {
    let mut items = Vec::new();
    let n = s.len();
    let (mut start, mut paren) = (0usize, 0i64);
    let mut i = 0;
    while i < n {
        match s[i] {
            b'\\' => i += 2,
            b'"' | b'\'' => i = css_skip_string(s, i),
            b'/' => {
                if i + 1 < n && s[i + 1] == b'*' {
                    i = skip_css_comment(s, i);
                } else {
                    i += 1;
                }
            }
            b'(' => {
                paren += 1;
                i += 1;
            }
            b')' => {
                if paren > 0 {
                    paren -= 1;
                }
                i += 1;
            }
            b';' => {
                if paren == 0 {
                    items.push(CssItem {
                        head: &s[start..i],
                        body: b"",
                        block: false,
                        closed: true,
                    });
                    start = i + 1;
                }
                i += 1;
            }
            b'{' => {
                if paren != 0 {
                    i += 1;
                    continue;
                }
                match match_block_end(s, i) {
                    None => {
                        items.push(CssItem {
                            head: &s[start..i],
                            body: &s[i + 1..],
                            block: true,
                            closed: false,
                        });
                        return items;
                    }
                    Some(end) => {
                        items.push(CssItem {
                            head: &s[start..i],
                            body: &s[i + 1..end],
                            block: true,
                            closed: true,
                        });
                        i = end + 1;
                        start = i;
                    }
                }
            }
            _ => i += 1,
        }
    }
    if start < n {
        items.push(CssItem {
            head: &s[start..],
            body: b"",
            block: false,
            closed: false,
        });
    }
    items
}

/// matchBlockEnd: the index of the '}' closing the '{' at s[open].
pub fn match_block_end(s: &[u8], open: usize) -> Option<usize> {
    let n = s.len();
    let (mut depth, mut paren) = (1i64, 0i64);
    let mut i = open + 1;
    while i < n {
        match s[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b'"' | b'\'' => {
                i = css_skip_string(s, i);
                continue;
            }
            b'/' => {
                if i + 1 < n && s[i + 1] == b'*' {
                    i = skip_css_comment(s, i);
                    continue;
                }
            }
            b'(' => paren += 1,
            b')' => {
                if paren > 0 {
                    paren -= 1;
                }
            }
            b'{' => {
                if paren == 0 {
                    depth += 1;
                }
            }
            b'}' => {
                if paren == 0 {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// declColon: the index of the first top-level ':' of a declaration.
pub fn decl_colon(s: &[u8]) -> Option<usize> {
    let n = s.len();
    let mut paren = 0i64;
    let mut i = 0;
    while i < n {
        match s[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b'"' | b'\'' => {
                i = css_skip_string(s, i);
                continue;
            }
            b'/' => {
                if i + 1 < n && s[i + 1] == b'*' {
                    i = skip_css_comment(s, i);
                    continue;
                }
            }
            b'(' => paren += 1,
            b')' => {
                if paren > 0 {
                    paren -= 1;
                }
            }
            b':' => {
                if paren == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// parseDecl: property, value and whether a colon existed.
pub fn parse_decl(s: &[u8]) -> (&[u8], &[u8], bool) {
    match decl_colon(s) {
        None => (trim_space(s), b"", false),
        Some(i) => (trim_space(&s[..i]), trim_space(&s[i + 1..]), true),
    }
}

/// declKey: standard properties are case-insensitive, custom ones are not.
pub fn decl_key(prop: &[u8]) -> Cow<'_, [u8]> {
    if prop.starts_with(b"--") {
        return Cow::Borrowed(prop);
    }
    to_lower(prop)
}

/// splitImportant strips a trailing `!important`.
pub fn split_important(val: &[u8]) -> (&[u8], bool) {
    let mut last: Option<usize> = None;
    let n = val.len();
    let mut i = 0;
    while i < n {
        match val[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b'"' | b'\'' => {
                i = css_skip_string(val, i);
                continue;
            }
            b'/' => {
                if i + 1 < n && val[i + 1] == b'*' {
                    i = skip_css_comment(val, i);
                    continue;
                }
            }
            b'!' => last = Some(i),
            _ => {}
        }
        i += 1;
    }
    match last {
        Some(l) if eq_fold(trim_space(&val[l + 1..]), b"important") => {
            (trim_space(&val[..l]), true)
        }
        _ => (val, false),
    }
}

/// stripCSSComments removes comments outside string literals.
pub fn strip_css_comments(s: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if !crate::goutil::contains(s, b"/*") {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut b = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c == b'/' && i + 1 < s.len() && s[i + 1] == b'*' {
            i = skip_css_comment(s, i);
            b.push(b' ');
        } else if c == b'"' || c == b'\'' {
            let j = css_skip_string(s, i);
            b.extend_from_slice(&s[i..j]);
            i = j;
        } else if c == b'\\' && i + 1 < s.len() {
            b.extend_from_slice(&s[i..i + 2]);
            i += 2;
        } else {
            b.push(c);
            i += 1;
        }
    }
    std::borrow::Cow::Owned(b)
}

/// splitLeadingTrivia: leading whitespace and comments, then the rest.
pub fn split_leading_trivia(s: &[u8]) -> (&[u8], &[u8]) {
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c) {
            i += 1;
            continue;
        }
        if c == b'/' && i + 1 < s.len() && s[i + 1] == b'*' {
            i = skip_css_comment(s, i);
            continue;
        }
        break;
    }
    (&s[..i], &s[i..])
}
