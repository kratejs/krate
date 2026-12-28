//! Byte-level equivalents of the Go `strings`, `unicode/utf8` and `strconv`
//! helpers the CSS code relies on. Go strings may hold invalid UTF-8, so these
//! work on `&[u8]` and decode runes the way Go does (an invalid byte is one
//! U+FFFD rune of width 1).

use std::borrow::Cow;

/// strings.Index.
pub fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    if n.is_empty() {
        return Some(0);
    }
    if n.len() > h.len() {
        return None;
    }
    if n.len() == 1 {
        return h.iter().position(|&c| c == n[0]);
    }
    let first = n[0];
    let last = h.len() - n.len();
    let mut i = 0;
    while i <= last {
        i += h[i..=last].iter().position(|&c| c == first)?;
        if &h[i..i + n.len()] == n {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// strings.LastIndex.
pub fn rfind(h: &[u8], n: &[u8]) -> Option<usize> {
    if n.len() > h.len() {
        return None;
    }
    (0..=h.len() - n.len())
        .rev()
        .find(|&i| &h[i..i + n.len()] == n)
}

/// strings.Contains.
pub fn contains(h: &[u8], n: &[u8]) -> bool {
    find(h, n).is_some()
}

/// strings.IndexByte.
pub fn find_byte(h: &[u8], b: u8) -> Option<usize> {
    h.iter().position(|&c| c == b)
}

/// strings.LastIndexByte.
pub fn rfind_byte(h: &[u8], b: u8) -> Option<usize> {
    h.iter().rposition(|&c| c == b)
}

/// strings.ContainsAny for an ASCII set.
pub fn contains_any(h: &[u8], set: &[u8]) -> bool {
    h.iter().any(|c| set.contains(c))
}

/// strings.Count for a non-empty needle.
pub fn count(h: &[u8], n: &[u8]) -> usize {
    let mut c = 0;
    let mut i = 0;
    while let Some(k) = find(&h[i..], n) {
        c += 1;
        i += k + n.len();
    }
    c
}

/// strings.Replace with n = -1 (all) or a limit.
pub fn replace(s: &[u8], old: &[u8], new: &[u8], limit: Option<usize>) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    let mut done = 0;
    while limit.is_none_or(|l| done < l) {
        match find(&s[i..], old) {
            Some(k) => {
                out.extend_from_slice(&s[i..i + k]);
                out.extend_from_slice(new);
                i += k + old.len();
                done += 1;
            }
            None => break,
        }
    }
    out.extend_from_slice(&s[i..]);
    out
}

/// utf8.DecodeRune: the rune at the start of b and its width. None is
/// utf8.RuneError for an invalid or empty sequence.
pub fn decode_rune(b: &[u8]) -> (Option<char>, usize) {
    if b.is_empty() {
        return (None, 0);
    }
    if b[0] < 0x80 {
        return (Some(b[0] as char), 1);
    }
    let end = b.len().min(4);
    let valid = match std::str::from_utf8(&b[..end]) {
        Ok(s) => s,
        Err(e) => std::str::from_utf8(&b[..e.valid_up_to()]).unwrap_or_default(),
    };
    match valid.chars().next() {
        Some(c) => (Some(c), c.len_utf8()),
        None => (None, 1),
    }
}

/// utf8.DecodeLastRune.
pub fn decode_last_rune(b: &[u8]) -> (Option<char>, usize) {
    let n = b.len();
    if n == 0 {
        return (None, 0);
    }
    if b[n - 1] < 0x80 {
        return (Some(b[n - 1] as char), 1);
    }
    let lim = n.saturating_sub(4);
    let mut start = n - 1;
    while start > lim && (b[start] & 0xC0) == 0x80 {
        start -= 1;
    }
    let (r, size) = decode_rune(&b[start..]);
    if start + size != n {
        return (None, 1);
    }
    (r, size)
}

/// unicode.IsSpace.
pub fn is_space_rune(r: Option<char>) -> bool {
    r.is_some_and(char::is_whitespace)
}

/// strings.TrimSpace.
pub fn trim_space(s: &[u8]) -> &[u8] {
    let mut start = 0;
    while start < s.len() {
        let (r, w) = decode_rune(&s[start..]);
        if !is_space_rune(r) {
            break;
        }
        start += w;
    }
    let mut end = s.len();
    while end > start {
        let (r, w) = decode_last_rune(&s[start..end]);
        if !is_space_rune(r) {
            break;
        }
        end -= w;
    }
    &s[start..end]
}

/// strings.TrimLeft with an ASCII cutset.
pub fn trim_left_set<'a>(s: &'a [u8], set: &[u8]) -> &'a [u8] {
    let i = s.iter().position(|c| !set.contains(c)).unwrap_or(s.len());
    &s[i..]
}

/// strings.TrimRight with an ASCII cutset.
pub fn trim_right_set<'a>(s: &'a [u8], set: &[u8]) -> &'a [u8] {
    let i = s
        .iter()
        .rposition(|c| !set.contains(c))
        .map_or(0, |i| i + 1);
    &s[..i]
}

/// strings.Trim with an ASCII cutset.
pub fn trim_set<'a>(s: &'a [u8], set: &[u8]) -> &'a [u8] {
    trim_right_set(trim_left_set(s, set), set)
}

/// strings.TrimPrefix.
pub fn trim_prefix<'a>(s: &'a [u8], p: &[u8]) -> &'a [u8] {
    s.strip_prefix(p).unwrap_or(s)
}

/// strings.TrimSuffix.
pub fn trim_suffix<'a>(s: &'a [u8], p: &[u8]) -> &'a [u8] {
    s.strip_suffix(p).unwrap_or(s)
}

/// unicode.ToLower for one rune (simple case mapping).
fn lower_rune(c: char) -> char {
    let mut it = c.to_lowercase();
    match (it.next(), it.next()) {
        (Some(l), None) => l,
        // U+0130 is the only rune with a multi-rune full lowercase; Go maps
        // it to 'i'.
        _ => {
            if c == '\u{130}' {
                'i'
            } else {
                c
            }
        }
    }
}

/// strings.ToLower. Invalid UTF-8 bytes become U+FFFD, as in Go.
pub fn to_lower(s: &[u8]) -> Cow<'_, [u8]> {
    if s.is_ascii() {
        if !s.iter().any(u8::is_ascii_uppercase) {
            return Cow::Borrowed(s);
        }
        return Cow::Owned(s.to_ascii_lowercase());
    }
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    let mut buf = [0u8; 4];
    while i < s.len() {
        let (r, w) = decode_rune(&s[i..]);
        match r {
            Some(c) => out.extend_from_slice(lower_rune(c).encode_utf8(&mut buf).as_bytes()),
            None => out.extend_from_slice("\u{FFFD}".as_bytes()),
        }
        i += w;
    }
    if out == s {
        return Cow::Borrowed(s);
    }
    Cow::Owned(out)
}

/// ASCII case-insensitive equality; equals strings.EqualFold whenever one
/// side is ASCII and both have the same byte length.
pub fn eq_fold_ascii(a: &[u8], b: &[u8]) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn fold_eq_rune(a: char, b: char) -> bool {
    if a == b {
        return true;
    }
    let canon = |c: char| -> char {
        match c {
            '\u{212A}' => 'k',
            '\u{17F}' => 's',
            '\u{2126}' => '\u{3C9}',
            '\u{212B}' => '\u{E5}',
            c => lower_rune(c),
        }
    };
    canon(a) == canon(b)
}

/// strings.EqualFold (simple Unicode case folding).
pub fn eq_fold(a: &[u8], b: &[u8]) -> bool {
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let (ra, wa) = decode_rune(&a[i..]);
        let (rb, wb) = decode_rune(&b[j..]);
        let ra = ra.unwrap_or('\u{FFFD}');
        let rb = rb.unwrap_or('\u{FFFD}');
        if !fold_eq_rune(ra, rb) {
            return false;
        }
        i += wa;
        j += wb;
    }
    i == a.len() && j == b.len()
}

/// strings.Fields.
pub fn fields(s: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut i = 0;
    while i < s.len() {
        let (r, w) = decode_rune(&s[i..]);
        if is_space_rune(r) {
            if let Some(st) = start.take() {
                out.push(&s[st..i]);
            }
        } else if start.is_none() {
            start = Some(i);
        }
        i += w;
    }
    if let Some(st) = start {
        out.push(&s[st..]);
    }
    out
}

/// strings.Join.
pub fn join(parts: &[&[u8]], sep: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (k, p) in parts.iter().enumerate() {
        if k > 0 {
            out.extend_from_slice(sep);
        }
        out.extend_from_slice(p);
    }
    out
}

/// strconv.Atoi (base 10, optional sign, 64-bit range).
pub fn atoi(s: &[u8]) -> Option<i64> {
    let (neg, digits) = match s.first() {
        Some(b'+') => (false, &s[1..]),
        Some(b'-') => (true, &s[1..]),
        _ => (false, s),
    };
    if digits.is_empty() {
        return None;
    }
    let mut v: i64 = 0;
    for &c in digits {
        if !c.is_ascii_digit() {
            return None;
        }
        let d = i64::from(c - b'0');
        v = v.checked_mul(10)?;
        v = if neg {
            v.checked_sub(d)?
        } else {
            v.checked_add(d)?
        };
    }
    Some(v)
}

/// strconv.ParseFloat(s, 64) for the decimal forms the calc regexes accept:
/// out-of-range values are an error, as in Go.
pub fn parse_float(s: &[u8]) -> Option<f64> {
    let t = std::str::from_utf8(s).ok()?;
    let v: f64 = t.parse().ok()?;
    if v.is_infinite() {
        return None;
    }
    Some(v)
}

/// unicode.IsPrint, approximated: ASCII exactly; non-ASCII printable except
/// controls, format characters, private use, separators other than U+0020
/// and the noncharacters.
fn is_go_printable(c: char) -> bool {
    let u = c as u32;
    if u < 0x80 {
        return (0x20..0x7f).contains(&u);
    }
    if (0x80..0xa0).contains(&u) || u == 0xad {
        return false;
    }
    if matches!(
        u,
        0x600..=0x605
            | 0x61c
            | 0x6dd
            | 0x70f
            | 0x180e
            | 0x2028
            | 0x2029
            | 0x200b..=0x200f
            | 0x202a..=0x202e
            | 0x2060..=0x2064
            | 0x2066..=0x206f
            | 0xfeff
            | 0xfff9..=0xfffb
            | 0xfffe
            | 0xffff
    ) {
        return false;
    }
    if (0xe000..0xf900).contains(&u) || u >= 0xf0000 || (0xe0000..0xe0080).contains(&u) {
        return false;
    }
    if u == 0x3000
        || (0x2000..=0x200a).contains(&u)
        || u == 0xa0
        || u == 0x1680
        || u == 0x202f
        || u == 0x205f
    {
        return false;
    }
    true
}

/// strconv.Quote (the %q verb for strings).
pub fn go_quote(s: &[u8]) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    let mut i = 0;
    while i < s.len() {
        let (r, w) = decode_rune(&s[i..]);
        match r {
            None => out.push_str(&format!("\\x{:02x}", s[i])),
            Some(c) => match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\u{7}' => out.push_str("\\a"),
                '\u{8}' => out.push_str("\\b"),
                '\u{c}' => out.push_str("\\f"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\u{b}' => out.push_str("\\v"),
                c if is_go_printable(c) => out.push(c),
                c if (c as u32) < 0x80 => out.push_str(&format!("\\x{:02x}", c as u32)),
                c if (c as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push_str(&format!("\\U{:08x}", c as u32)),
            },
        }
        i += w;
    }
    out.push('"');
    out
}

/// Converts bytes that came from a `&str` input back to a String. Every
/// transform keeps valid UTF-8 valid, so the lossy branch is a safety net.
pub fn into_string(v: Vec<u8>) -> String {
    match String::from_utf8(v) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    }
}

/// Lossy view of bytes for messages and paths.
pub fn lossy(b: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_space_matches_go() {
        assert_eq!(trim_space(b" \t a b \n"), b"a b");
        assert_eq!(trim_space("\u{a0}x\u{3000}".as_bytes()), b"x");
        assert_eq!(trim_space(b"\xffx\xff "), b"\xffx\xff");
        assert_eq!(trim_space(b"\x0b x \x0b"), b"x");
    }

    #[test]
    fn to_lower_matches_go() {
        assert_eq!(&*to_lower(b"ABC"), b"abc");
        assert_eq!(&*to_lower("\u{130}A".as_bytes()), b"ia");
        assert_eq!(&*to_lower(b"A\xff"), "a\u{FFFD}".as_bytes());
    }

    #[test]
    fn quote_matches_go() {
        assert_eq!(
            go_quote(b"a\"b\\\n\x00\xff\xc3\xa9"),
            "\"a\\\"b\\\\\\n\\x00\\xffé\""
        );
        assert_eq!(go_quote("\u{a0}".as_bytes()), "\"\\u00a0\"");
    }

    #[test]
    fn eq_fold_matches_go() {
        assert!(eq_fold(b"IMPORTANT", b"important"));
        assert!(eq_fold(".c\u{17F}s".as_bytes(), b".css"));
        assert!(!eq_fold(b"importan", b"important"));
    }
}
