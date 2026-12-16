//! UTF-16 view helpers over Rust strings.
//!
//! JavaScript strings are sequences of UTF-16 code units and may contain
//! lone surrogates. Evaluator strings are Rust `str`, so every operation that
//! indexes by code unit goes through these helpers, and any operation whose
//! result would contain a lone surrogate declines instead.

use std::cmp::Ordering;

/// WhiteSpace and LineTerminator code points, as used by String.prototype.trim
/// and StringToNumber.
pub fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{9}' | '\u{a}' | '\u{b}' | '\u{c}' | '\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// Length in UTF-16 code units.
pub fn utf16_len(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.chars().map(char::len_utf16).sum()
    }
}

/// The code units of `s`.
pub fn to_utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Decodes code units, or None when they contain a lone surrogate.
pub fn from_utf16(units: &[u16]) -> Option<String> {
    String::from_utf16(units).ok()
}

/// The code unit at `index`, if any.
pub fn code_unit_at(s: &str, index: usize) -> Option<u16> {
    if s.is_ascii() {
        return s.as_bytes().get(index).map(|&b| u16::from(b));
    }
    s.encode_utf16().nth(index)
}

/// The substring between code unit offsets. None when a boundary splits a
/// surrogate pair.
pub fn substring(s: &str, start: usize, end: usize) -> Option<String> {
    if start >= end {
        return Some(String::new());
    }
    if s.is_ascii() {
        return Some(s[start.min(s.len())..end.min(s.len())].to_owned());
    }
    let start_b = byte_offset(s, start)?;
    let end_b = byte_offset(s, end)?;
    Some(s[start_b..end_b].to_owned())
}

/// The byte offset of a code unit offset, or None inside a surrogate pair.
/// Offsets past the end clamp to the end.
pub fn byte_offset(s: &str, unit: usize) -> Option<usize> {
    if s.is_ascii() {
        return Some(unit.min(s.len()));
    }
    let mut u = 0;
    for (b, c) in s.char_indices() {
        if u == unit {
            return Some(b);
        }
        u += c.len_utf16();
        if u > unit {
            return None;
        }
    }
    Some(s.len())
}

/// Compares two strings by UTF-16 code units, as the relational operators and
/// the default sort do.
pub fn cmp_utf16(a: &str, b: &str) -> Ordering {
    if a.is_ascii() && b.is_ascii() {
        return a.cmp(b);
    }
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Finds `needle` in `hay` at or after code unit `from`, returning the code
/// unit index.
pub fn index_of(hay: &str, needle: &str, from: usize) -> Option<usize> {
    if hay.is_ascii() && needle.is_ascii() {
        if from > hay.len() {
            return None;
        }
        return hay[from..].find(needle).map(|i| i + from);
    }
    let h = to_utf16(hay);
    let n = to_utf16(needle);
    if from > h.len() || n.len() > h.len() {
        return None;
    }
    (from..=h.len() - n.len()).find(|&i| h[i..i + n.len()] == n[..])
}

/// The last index of `needle` in `hay` starting at or before `from`.
pub fn last_index_of(hay: &str, needle: &str, from: usize) -> Option<usize> {
    let h = to_utf16(hay);
    let n = to_utf16(needle);
    if n.len() > h.len() {
        return None;
    }
    let start = from.min(h.len() - n.len());
    (0..=start).rev().find(|&i| h[i..i + n.len()] == n[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units() {
        assert_eq!(utf16_len("\u{1f600}a"), 3);
        assert_eq!(substring("\u{1f600}a", 2, 3).as_deref(), Some("a"));
        assert_eq!(substring("\u{1f600}a", 1, 3), None);
        assert_eq!(cmp_utf16("\u{ff61}", "\u{1f600}"), Ordering::Greater);
        assert_eq!(index_of("a\u{e9}b\u{e9}", "\u{e9}", 2), Some(3));
    }
}
