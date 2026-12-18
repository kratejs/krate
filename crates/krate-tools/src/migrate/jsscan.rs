//! Tells code from comments, strings, regex literals and template text in a
//! JavaScript or TypeScript source (Go's internal/jsscan), plus the small
//! text helpers the migrators share (Go's migrate/jsscan.go).

use std::collections::HashSet;

use super::util::{is_ident_byte, re};

/// For each byte of src, whether it is code: false inside comments, string
/// literals, regex literals and the text parts of template literals. The
/// expressions of a `${...}` substitution are code.
pub(crate) fn mask(src: &str) -> Vec<bool> {
    let b = src.as_bytes();
    let n = b.len();
    let mut mask = vec![false; n];
    #[derive(Clone, Copy, Default)]
    struct Frame {
        template: bool,
        braces: i32,
    }
    let mut stack = vec![Frame::default()];
    let mut prev = 0u8;
    let mut i = 0usize;
    while i < n {
        let top = stack.len() - 1;
        let c = b[i];
        if stack[top].template {
            if c == b'\\' {
                i += 2;
            } else if c == b'`' {
                stack.pop();
                i += 1;
                prev = b'`';
            } else if c == b'$' && i + 1 < n && b[i + 1] == b'{' {
                stack.push(Frame::default());
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if c == b'/' && i + 1 < n && b[i + 1] == b'/' {
            while i < n && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && i + 1 < n && b[i + 1] == b'*' {
            match src[i + 2..].find("*/") {
                None => i = n,
                Some(end) => i += end + 4,
            }
        } else if c == b'\'' || c == b'"' {
            i += 1;
            while i < n && b[i] != c && b[i] != b'\n' {
                if b[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            prev = c;
        } else if c == b'`' {
            stack.push(Frame {
                template: true,
                braces: 0,
            });
            i += 1;
        } else if c == b'/' && regex_allowed_after(prev) {
            i = skip_regex(b, i);
            prev = b'/';
        } else if c == b'}' && stack[top].braces == 0 && stack.len() > 1 {
            stack.pop();
            i += 1;
        } else {
            if c == b'{' {
                stack[top].braces += 1;
            } else if c == b'}' && stack[top].braces > 0 {
                stack[top].braces -= 1;
            }
            mask[i] = true;
            if !matches!(c, b' ' | b'\t' | b'\n' | b'\r') {
                prev = c;
            }
            i += 1;
        }
    }
    mask
}

fn regex_allowed_after(prev: u8) -> bool {
    prev == 0 || b"(,=:[!&|?{};+-*%<>~^".contains(&prev)
}

fn skip_regex(b: &[u8], mut i: usize) -> usize {
    i += 1;
    let mut in_class = false;
    while i < b.len() && b[i] != b'\n' {
        match b[i] {
            b'\\' => i += 1,
            b'[' => in_class = true,
            b']' => in_class = false,
            b'/' if !in_class => {
                i += 1;
                while i < b.len() && is_ident_byte(b[i]) {
                    i += 1;
                }
                return i;
            }
            _ => {}
        }
        i += 1;
    }
    i
}

/// src with everything that is not code replaced by spaces (newlines kept).
pub(crate) fn code_only(src: &str) -> String {
    let m = mask(src);
    let mut b = src.as_bytes().to_vec();
    for (i, c) in b.iter_mut().enumerate() {
        if !m[i] && *c != b'\n' {
            *c = b' ';
        }
    }
    String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// For the code bracket at each index of src, the index of its partner, and
/// None for every other byte (and an unbalanced bracket).
pub(crate) fn pairs(src: &str, mask: &[bool]) -> Vec<Option<usize>> {
    let b = src.as_bytes();
    let mut out = vec![None; b.len()];
    let mut stack: Vec<usize> = Vec::new();
    for i in 0..b.len() {
        if !mask[i] {
            continue;
        }
        match b[i] {
            b'(' | b'[' | b'{' => stack.push(i),
            b')' | b']' | b'}' => {
                if let Some(open) = stack.pop() {
                    out[i] = Some(open);
                    out[open] = Some(i);
                }
            }
            _ => {}
        }
    }
    out
}

re!(JS_IDENT, r"[A-Za-z_$][\w$]*");

/// The identifier-like words in the code of src (property names included).
pub(crate) fn identifiers(src: &str) -> HashSet<String> {
    JS_IDENT
        .find_iter(&code_only(src))
        .map(|m| m.as_str().to_string())
        .collect()
}

/// Splits the bracketed expression starting at src[open] (`[`, `{` or `(`)
/// at its top-level commas; empty parts are dropped.
pub(crate) fn split_top(src: &str, open: usize) -> Option<Vec<String>> {
    let b = src.as_bytes();
    if open >= b.len() || !b"[{(".contains(&b[open]) {
        return None;
    }
    let m = mask(src);
    let mut depth = 0i32;
    let mut start = open + 1;
    let mut parts = Vec::new();
    let add = |parts: &mut Vec<String>, start: usize, end: usize| {
        let p = src[start..end].trim();
        if !p.is_empty() {
            parts.push(p.to_string());
        }
    };
    for i in open..b.len() {
        if !m[i] {
            continue;
        }
        match b[i] {
            b'[' | b'{' | b'(' => depth += 1,
            b']' | b'}' | b')' => {
                depth -= 1;
                if depth == 0 {
                    add(&mut parts, start, i);
                    return Some(parts);
                }
            }
            b',' if depth == 1 => {
                add(&mut parts, start, i);
                start = i + 1;
            }
            _ => {}
        }
    }
    None
}

/// Removes the indentation shared by the lines after the first.
pub(crate) fn dedent(s: &str) -> String {
    let mut lines: Vec<String> = s.split('\n').map(str::to_string).collect();
    if lines.len() < 2 {
        return s.to_string();
    }
    let mut min: Option<usize> = None;
    for l in &lines[1..] {
        if l.trim().is_empty() {
            continue;
        }
        let n = l.len() - l.trim_start_matches([' ', '\t']).len();
        if min.is_none_or(|m| n < m) {
            min = Some(n);
        }
    }
    let Some(min) = min.filter(|m| *m > 0) else {
        return s.to_string();
    };
    for l in lines.iter_mut().skip(1) {
        if l.len() >= min {
            *l = l[min..].to_string();
        } else {
            *l = l.trim_start_matches([' ', '\t']).to_string();
        }
    }
    lines.join("\n")
}

/// Prefixes every non-blank line after the first with indent.
pub(crate) fn indent_lines(s: &str, indent: &str) -> String {
    let mut lines: Vec<String> = s.split('\n').map(str::to_string).collect();
    for l in lines.iter_mut().skip(1) {
        if !l.trim().is_empty() {
            *l = format!("{indent}{l}");
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_only_blanks_comments_strings_and_templates() {
        let src = "a = 'x' // c\nb = `t ${y} u` /* d */ / 2\nr = /ab+/g";
        let got = code_only(src);
        assert!(got.contains("a ="));
        assert!(!got.contains('x'));
        assert!(got.contains('y'));
        assert!(!got.contains("ab+"));
        assert_eq!(got.len(), src.len());
    }

    #[test]
    fn pairs_match_brackets_in_code() {
        let src = "f(a, [b], '(')";
        let m = mask(src);
        let p = pairs(src, &m);
        assert_eq!(p[1], Some(13));
        assert_eq!(p[5], Some(7));
    }

    #[test]
    fn split_top_splits_at_top_level_commas() {
        let src = "[a, f(b, c), {d: 1},]";
        assert_eq!(split_top(src, 0).unwrap(), vec!["a", "f(b, c)", "{d: 1}"]);
    }
}

/// The index of the ")" closing the "(" at open (strings and comments
/// skipped), or None.
pub(crate) fn match_paren(src: &str, open: usize) -> Option<usize> {
    let b = src.as_bytes();
    let mut depth = 0i32;
    let mut i = open;
    while i < b.len() {
        let c = b[i];
        match c {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            b'"' | b'\'' | b'`' => {
                i += 1;
                while i < b.len() && b[i] != c {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'/' => {
                if i + 1 < b.len() && b[i + 1] == b'/' {
                    while i < b.len() && b[i] != b'\n' {
                        i += 1;
                    }
                } else if i + 1 < b.len() && b[i + 1] == b'*' {
                    let end = src[i + 2..].find("*/")?;
                    i += end + 3;
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Inserts line after the directive prologue so a directive stays first.
pub(crate) fn insert_import_after_directive(src: &str, line: &str) -> String {
    let at = directive_prologue_end(src);
    format!("{}{}{}", &src[..at], line, &src[at..])
}

/// The offset just past the last directive line at the top of src (0 when
/// there is none, or the end of a leading #! line).
pub(crate) fn directive_prologue_end(src: &str) -> usize {
    let b = src.as_bytes();
    let (mut end, mut i) = (0usize, 0usize);
    if src.starts_with("#!") {
        match src.find('\n') {
            Some(n) => {
                end = n + 1;
                i = n + 1;
            }
            None => return src.len(),
        }
    }
    while i < b.len() {
        if matches!(b[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        } else if src[i..].starts_with("//") {
            let Some(n) = src[i..].find('\n') else {
                return end;
            };
            i += n + 1;
        } else if src[i..].starts_with("/*") {
            let Some(n) = src[i + 2..].find("*/") else {
                return end;
            };
            i += n + 4;
        } else if b[i] == b'"' || b[i] == b'\'' {
            let q = b[i];
            let mut j = i + 1;
            while j < b.len() && b[j] != q && b[j] != b'\n' && b[j] != b'\\' {
                j += 1;
            }
            if j >= b.len() || b[j] != q {
                return end;
            }
            j += 1;
            while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
                j += 1;
            }
            if j < b.len() && b[j] == b';' {
                j += 1;
            }
            while j < b.len() && matches!(b[j], b' ' | b'\t' | b'\r') {
                j += 1;
            }
            if j < b.len() && b[j] != b'\n' {
                return end;
            }
            if j < b.len() {
                j += 1;
            }
            end = j;
            i = j;
        } else {
            return end;
        }
    }
    end
}

/// A lower-case slug: runs of other characters become one dash.
pub(crate) fn font_slug(name: &str) -> String {
    let mut b = String::new();
    let mut last_dash = false;
    for r in name.to_lowercase().chars() {
        if r.is_ascii_lowercase() || r.is_ascii_digit() {
            b.push(r);
            last_dash = false;
        } else if !last_dash {
            b.push('-');
            last_dash = true;
        }
    }
    b.trim_matches('-').to_string()
}
