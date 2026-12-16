//! Low-level CSS scanning helpers (Go `scan.go` plus the string, comment and
//! parenthesis skippers shared by the rest of the package) and `RewriteURLs`.

// Mirrors the Go control flow case by case, so nested ifs stay as in Go.
#![allow(clippy::collapsible_match, clippy::collapsible_if)]
use crate::goutil::{contains, eq_fold_ascii, find, into_string, to_lower, trim_space};

/// skipComment: the index just past a /* */ comment starting at s[i].
pub fn skip_comment(s: &[u8], i: usize) -> usize {
    match find(&s[i + 2..], b"*/") {
        None => s.len(),
        Some(j) => i + 2 + j + 2,
    }
}

/// skipCSSComment (compat.go); same as [`skip_comment`].
pub fn skip_css_comment(s: &[u8], i: usize) -> usize {
    skip_comment(s, i)
}

/// cssSkipString: the index just past a string literal starting at s[i] (a
/// quote), honouring backslash escapes; unterminated strings run to the end.
pub fn css_skip_string(s: &[u8], mut i: usize) -> usize {
    let quote = s[i];
    i += 1;
    while i < s.len() {
        if s[i] == b'\\' {
            i += 2;
            continue;
        }
        if s[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    s.len()
}

/// skipCSSString (compat.go): like [`css_skip_string`] but an escape at the
/// very end may return len(s)+1, as in Go.
pub fn skip_css_string(s: &[u8], mut i: usize) -> usize {
    let quote = s[i];
    i += 1;
    while i < s.len() {
        if s[i] == b'\\' {
            i += 2;
            continue;
        }
        if s[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    i
}

/// matchParen: the index of the ')' matching the '(' at s[i], honouring
/// strings and nesting.
pub fn match_paren(s: &[u8], mut i: usize) -> Option<usize> {
    if i >= s.len() || s[i] != b'(' {
        return None;
    }
    let mut depth = 0i64;
    while i < s.len() {
        match s[i] {
            b'"' | b'\'' => i = css_skip_string(s, i) - 1,
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// matchCSSBlock (tailwind_cssparse.go): the index of the '}' matching the
/// '{' at open, skipping strings and comments.
pub fn match_css_block(s: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0i64;
    let mut i = open;
    while i < s.len() {
        match s[i] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            b'"' | b'\'' => i = skip_css_string(s, i) - 1,
            b'/' => {
                if i + 1 < s.len() && s[i + 1] == b'*' {
                    i = skip_css_comment(s, i) - 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// isIdentChar: ASCII letters, digits, '_' and '-'.
pub fn is_ident_char(c: u8) -> bool {
    c == b'_' || c == b'-' || c.is_ascii_alphanumeric()
}

/// isIdentByte: ASCII letters, digits, '_' and any non-ASCII byte.
pub fn is_ident_byte(c: u8) -> bool {
    c == b'_' || c >= 0x80 || c.is_ascii_alphanumeric()
}

/// hasFoldAt: whether s[i:] starts with word, ASCII case-insensitively.
pub fn has_fold_at(s: &[u8], i: usize, word: &[u8]) -> bool {
    if i + word.len() > s.len() {
        return false;
    }
    eq_fold_ascii(&s[i..i + word.len()], word)
}

/// hasPrefixFold (css_minify.go).
pub fn has_prefix_fold(s: &[u8], prefix: &[u8]) -> bool {
    has_fold_at(s, 0, prefix)
}

/// stmtEnd: the index just past the ';' ending the at-rule statement that
/// starts at s[i]. None (Go -1) when a '{' block starts first; the end of the
/// input when the statement runs to it.
pub fn stmt_end(s: &[u8], mut i: usize) -> Option<usize> {
    let mut depth = 0i64;
    while i < s.len() {
        let c = s[i];
        if c == b'/' && i + 1 < s.len() && s[i + 1] == b'*' {
            i = skip_comment(s, i);
            continue;
        }
        if c == b'"' || c == b'\'' {
            i = css_skip_string(s, i);
            continue;
        }
        match c {
            b'(' | b'[' => depth += 1,
            b')' | b']' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            b'{' if depth == 0 => return None,
            b';' if depth == 0 => return Some(i + 1),
            _ => {}
        }
        i += 1;
    }
    Some(s.len())
}

/// isWordEnd: end of input or a non-ident byte at s[i].
pub fn is_word_end(s: &[u8], i: usize) -> bool {
    i >= s.len() || !is_ident_char(s[i])
}

/// isCSSSpace.
pub fn is_css_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

/// unquoteCSSString: the contents of the quoted literal at s[i] and the index
/// just past it. Escapes other than a line continuation keep the escaped byte.
pub fn unquote_css_string(s: &[u8], i: usize) -> (Vec<u8>, usize) {
    let end = css_skip_string(s, i);
    let mut inner = &s[i + 1..end];
    if end > i + 1 && end <= s.len() && s[end - 1] == s[i] {
        inner = &s[i + 1..end - 1];
    }
    if !inner.contains(&b'\\') {
        return (inner.to_vec(), end);
    }
    let mut b = Vec::with_capacity(inner.len());
    let mut k = 0;
    while k < inner.len() {
        if inner[k] == b'\\' && k + 1 < inner.len() {
            k += 1;
            if inner[k] == b'\n' {
                k += 1;
                continue;
            }
        }
        b.push(inner[k]);
        k += 1;
    }
    (b, end)
}

/// A parsed `url(...)` token.
pub struct UrlToken {
    pub reference: Vec<u8>,
    /// The quote byte, 0 when unquoted.
    pub quote: u8,
    /// The index just past the closing parenthesis.
    pub end: usize,
}

/// parseURLToken: parses a `url(...)` token whose keyword starts at s[i].
pub fn parse_url_token(s: &[u8], i: usize) -> Option<UrlToken> {
    if !has_fold_at(s, i, b"url(") {
        return None;
    }
    let mut j = i + 4;
    while j < s.len() && is_css_space(s[j]) {
        j += 1;
    }
    if j >= s.len() {
        return None;
    }
    if s[j] == b'"' || s[j] == b'\'' {
        let quote = s[j];
        let (reference, mut k) = unquote_css_string(s, j);
        while k < s.len() && is_css_space(s[k]) {
            k += 1;
        }
        if k >= s.len() || s[k] != b')' {
            return None;
        }
        return Some(UrlToken {
            reference,
            quote,
            end: k + 1,
        });
    }
    let mut k = j;
    while k < s.len() && s[k] != b')' {
        if s[k] == b'"' || s[k] == b'\'' || s[k] == b'(' {
            return None;
        }
        k += 1;
    }
    if k >= s.len() {
        return None;
    }
    Some(UrlToken {
        reference: trim_space(&s[j..k]).to_vec(),
        quote: 0,
        end: k + 1,
    })
}

/// RewriteURLs on bytes: calls f for every `url(...)` reference (quoted or
/// bare, any case) and replaces it when f returns Some. Comments, other
/// strings and `@import` statements are left untouched.
pub fn rewrite_urls_bytes(css: &[u8], f: &mut dyn FnMut(&[u8]) -> Option<Vec<u8>>) -> Vec<u8> {
    if !contains(&to_lower(css), b"url(") {
        return css.to_vec();
    }
    let mut out = Vec::with_capacity(css.len());
    let (mut i, mut last) = (0, 0);
    while i < css.len() {
        let c = css[i];
        if c == b'/' && i + 1 < css.len() && css[i + 1] == b'*' {
            i = skip_comment(css, i);
        } else if c == b'"' || c == b'\'' {
            i = css_skip_string(css, i);
        } else if c == b'@' && has_fold_at(css, i, b"@import") && is_word_end(css, i + 7) {
            i = stmt_end(css, i).unwrap_or(i + 1);
        } else if (c == b'u' || c == b'U') && (i == 0 || !is_ident_char(css[i - 1])) {
            let Some(tok) = parse_url_token(css, i) else {
                i += 1;
                continue;
            };
            if let Some(repl) = f(&tok.reference) {
                out.extend_from_slice(&css[last..i]);
                out.extend_from_slice(b"url(");
                let mut quote = tok.quote;
                if quote == 0 && repl.iter().any(|c| b" \t\n()'\"\\".contains(c)) {
                    quote = b'"';
                }
                if quote != 0 {
                    out.push(quote);
                }
                out.extend_from_slice(&repl);
                if quote != 0 {
                    out.push(quote);
                }
                out.push(b')');
                last = tok.end;
            }
            i = tok.end;
        } else {
            i += 1;
        }
    }
    out.extend_from_slice(&css[last..]);
    out
}

/// RewriteURLs: calls f for every `url(...)` reference and replaces it with
/// f's result when f returns Some.
pub fn rewrite_urls(css: &str, mut f: impl FnMut(&str) -> Option<String>) -> String {
    let mut g = |r: &[u8]| -> Option<Vec<u8>> {
        let r = String::from_utf8_lossy(r);
        f(&r).map(String::into_bytes)
    };
    into_string(rewrite_urls_bytes(css.as_bytes(), &mut g))
}
