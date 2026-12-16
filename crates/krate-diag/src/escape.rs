//! Canonical HTML, attribute and JavaScript string escaping.
//!
//! Port of `packages/compiler/internal/escape`. The decoders also exist in a
//! byte form because a `\xNN` escape can produce bytes that are not valid
//! UTF-8 on their own, exactly as in the Go implementation.

use std::fmt::Write as _;

/// Escapes `& < > " '` for HTML text or attribute values.
pub fn html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Alias of [`html`]; safe in quoted attributes and text nodes.
pub fn html_attr(s: &str) -> String {
    html(s)
}

/// Escapes only `& < >` for HTML text positions.
pub fn text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Encodes a value for use inside an HTML comment marker.
pub fn comment(s: &str) -> String {
    if !s.contains(['%', '<', '>', '\0', '\x1f']) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '>' => out.push_str("%3E"),
            '<' => out.push_str("%3C"),
            '\0' => out.push_str("%00"),
            '\x1f' => {}
            _ => out.push(ch),
        }
    }
    out
}

/// Escapes a string for a single-quoted JS string literal (no quotes added).
/// For inline HTML scripts use [html_script_string] instead.
pub fn js_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\x00"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(ch),
        }
    }
    out
}

/// Escapes a string as a double-quoted JS string literal, quotes included.
pub fn js_string_dq(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\x3C"),
            c if (c as u32) < 0x20 || matches!(c, '\u{7f}' | '\u{2028}' | '\u{2029}') => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn push_rune(out: &mut Vec<u8>, v: i64) {
    // Go: rune(v) truncates to int32; invalid values encode as U+FFFD.
    let r = v as i32;
    let ch = u32::try_from(r)
        .ok()
        .and_then(char::from_u32)
        .unwrap_or('\u{fffd}');
    let mut buf = [0u8; 4];
    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
}

fn hex_val(c: u8) -> Option<i64> {
    match c {
        b'0'..=b'9' => Some(i64::from(c - b'0')),
        b'a'..=b'f' => Some(i64::from(c - b'a') + 10),
        b'A'..=b'F' => Some(i64::from(c - b'A') + 10),
        _ => None,
    }
}

/// Hex digits of any length; overflow wraps like a Go `int`.
fn decode_hex(h: &[u8]) -> Option<i64> {
    if h.is_empty() {
        return None;
    }
    let mut v: i64 = 0;
    for &c in h {
        v = v.wrapping_shl(4).wrapping_add(hex_val(c)?);
    }
    Some(v)
}

/// Like Go `strconv.ParseUint(s, 16, bits)`.
fn parse_uint_hex(h: &[u8], bits: u32) -> Option<u64> {
    if h.is_empty() {
        return None;
    }
    let max = if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    };
    let mut v: u64 = 0;
    for &c in h {
        let d = hex_val(c)? as u64;
        v = v.checked_mul(16)?.checked_add(d)?;
        if v > max {
            return None;
        }
    }
    Some(v)
}

/// Decodes the escapes inside a JS string literal's raw source text.
pub fn unescape_js_string(s: &str) -> String {
    String::from_utf8_lossy(&unescape_js_string_bytes(s.as_bytes())).into_owned()
}

/// Byte form of [`unescape_js_string`]; `\xNN` writes a raw byte.
pub fn unescape_js_string_bytes(s: &[u8]) -> Vec<u8> {
    if !s.contains(&b'\\') {
        return s.to_vec();
    }
    let n = s.len();
    let mut out = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        if s[i] != b'\\' || i + 1 >= n {
            out.push(s[i]);
            i += 1;
            continue;
        }
        // adv is the number of extra bytes consumed beyond the backslash.
        let mut adv = 0;
        match s[i + 1] {
            b'n' => {
                out.push(b'\n');
                adv = 1;
            }
            b't' => {
                out.push(b'\t');
                adv = 1;
            }
            b'r' => {
                out.push(b'\r');
                adv = 1;
            }
            b'b' => {
                out.push(8);
                adv = 1;
            }
            b'f' => {
                out.push(12);
                adv = 1;
            }
            b'v' => {
                out.push(11);
                adv = 1;
            }
            b'0' => {
                out.push(0);
                adv = 1;
            }
            b'\\' => {
                out.push(b'\\');
                adv = 1;
            }
            b'\'' => {
                out.push(b'\'');
                adv = 1;
            }
            b'"' => {
                out.push(b'"');
                adv = 1;
            }
            b'`' => {
                out.push(b'`');
                adv = 1;
            }
            b'\n' => adv = 1,
            b'\r' => {
                adv = 1;
                if i + 2 < n && s[i + 2] == b'\n' {
                    adv = 2;
                }
            }
            b'x' => match (i + 3 < n).then(|| decode_hex(&s[i + 2..i + 4])).flatten() {
                Some(v) => {
                    out.push(v as u8);
                    adv = 3;
                }
                None => out.push(b'\\'),
            },
            b'u' => {
                let mut done = false;
                if i + 2 < n && s[i + 2] == b'{' {
                    if let Some(end) = s[i + 3..].iter().position(|&c| c == b'}')
                        && let Some(v) = decode_hex(&s[i + 3..i + 3 + end])
                    {
                        push_rune(&mut out, v);
                        adv = 3 + end;
                        done = true;
                    }
                } else if i + 5 < n
                    && let Some(v) = decode_hex(&s[i + 2..i + 6])
                {
                    adv = 5;
                    done = true;
                    let mut combined = None;
                    if (0xD800..=0xDBFF).contains(&v)
                        && i + 11 < n
                        && s[i + 6] == b'\\'
                        && s[i + 7] == b'u'
                        && let Some(lo) = decode_hex(&s[i + 8..i + 12])
                        && (0xDC00..=0xDFFF).contains(&lo)
                    {
                        combined = Some(((v - 0xD800) << 10) + (lo - 0xDC00) + 0x10000);
                    }
                    match combined {
                        Some(c) => {
                            push_rune(&mut out, c);
                            adv = 11;
                        }
                        None => push_rune(&mut out, v),
                    }
                }
                if !done {
                    out.push(b'\\');
                }
            }
            _ => out.push(b'\\'),
        }
        i += 1 + adv;
    }
    out
}

/// Converts a template-literal raw segment to its cooked value.
pub fn template_raw(s: &str) -> String {
    String::from_utf8_lossy(&template_raw_bytes(s.as_bytes())).into_owned()
}

/// Byte form of [`template_raw`]; `\xNN` writes a raw byte.
pub fn template_raw_bytes(s: &[u8]) -> Vec<u8> {
    if !s.contains(&b'\\') {
        return s.to_vec();
    }
    let n = s.len();
    let mut out = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        let c = s[i];
        if c != b'\\' || i + 1 >= n {
            out.push(c);
            i += 1;
            continue;
        }
        i += 1;
        match s[i] {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'v' => out.push(11),
            b'0' => out.push(0),
            b'\\' => out.push(b'\\'),
            b'`' => out.push(b'`'),
            b'\'' => out.push(b'\''),
            b'"' => out.push(b'"'),
            b'$' => out.push(b'$'),
            b'\n' => {}
            b'\r' => {
                if i + 1 < n && s[i + 1] == b'\n' {
                    i += 1;
                }
            }
            b'x' => match (i + 2 < n)
                .then(|| parse_uint_hex(&s[i + 1..i + 3], 8))
                .flatten()
            {
                Some(v) => {
                    out.push(v as u8);
                    i += 2;
                }
                None => out.push(b'x'),
            },
            b'u' => {
                let mut done = false;
                if i + 1 < n && s[i + 1] == b'{' {
                    let mut j = i + 2;
                    while j < n && s[j] != b'}' {
                        j += 1;
                    }
                    if j < n
                        && let Some(v) = parse_uint_hex(&s[i + 2..j], 32)
                    {
                        push_rune(&mut out, v as i64);
                        i = j;
                        done = true;
                    }
                } else if i + 4 < n
                    && let Some(v) = parse_uint_hex(&s[i + 1..i + 5], 32)
                {
                    push_rune(&mut out, v as i64);
                    i += 4;
                    done = true;
                }
                if !done {
                    out.push(b'u');
                }
            }
            other => out.push(other),
        }
        i += 1;
    }
    out
}

/// Escapes single-quoted string contents inside an HTML script element.
pub fn html_script_string(s: &str) -> String {
    js_string(s).replace('<', r"\u003c")
}

#[test]
fn html_script_string_blocks_end_tags() {
    assert_eq!(
        html_script_string("</ScRiPt>\u{2028}\u{2029}'"),
        r"\u003c/ScRiPt>\u2028\u2029\'"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_cases() {
        let cases = [
            (
                r#"<script>alert("x")</script>"#,
                "&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt;",
            ),
            ("a & b", "a &amp; b"),
            ("it's", "it&#39;s"),
            ("plain text", "plain text"),
        ];
        for (i, w) in cases {
            assert_eq!(html(i), w);
        }
        assert_eq!(html_attr("a<b"), html("a<b"));
    }

    #[test]
    fn js_string_cases() {
        let cases = [
            ("a\\b", "a\\\\b"),
            ("it's", "it\\'s"),
            ("a\nb", "a\\nb"),
            ("a\rb", "a\\rb"),
            ("a\tb", "a\\tb"),
            ("a\0b", "a\\x00b"),
            ("a\u{2028}b", "a\\u2028b"),
            ("a\u{2029}b", "a\\u2029b"),
            ("plain", "plain"),
        ];
        for (i, w) in cases {
            assert_eq!(js_string(i), w);
        }
    }

    #[test]
    fn template_raw_cases() {
        let cases = [
            ("a\\nb", "a\nb"),
            ("a\\\\nb", "a\\nb"),
            ("a\\tb", "a\tb"),
            ("say \\`hi\\`", "say `hi`"),
            ("\\x41\\u0042\\u{43}", "ABC"),
            ("plain", "plain"),
            ("a\\\nb", "ab"),
        ];
        for (i, w) in cases {
            assert_eq!(template_raw(i), w);
        }
    }

    #[test]
    fn comment_encoding() {
        let cases = [
            ("r0.c1", "r0.c1"),
            ("a-->b", "a--%3Eb"),
            ("<!--x--!>", "%3C!--x--!%3E"),
            ("50%", "50%25"),
            ("k\0\x1f", "k%00"),
            ("item-1:key-2", "item-1:key-2"),
        ];
        for (i, w) in cases {
            assert_eq!(comment(i), w);
        }
    }

    #[test]
    fn unescape_basics() {
        assert_eq!(
            unescape_js_string(r"a\nb\u{1F600}😀"),
            "a\nb\u{1F600}\u{1F600}"
        );
        assert_eq!(unescape_js_string_bytes(br"\xC3\xA9"), "\u{e9}".as_bytes());
        assert_eq!(unescape_js_string(r"\z\x"), r"\z\x");
    }
}
