//! Go `strings`/`strconv` behaviour on `&str` for the Tailwind engine.

use std::collections::{HashMap, HashSet};

use crate::goutil;

/// A Go map[string]string.
pub type StrMap = HashMap<String, String>;
/// A Go map[string]bool used as a set.
pub type StrSet = HashSet<String>;

/// strings.ToLower (Go simple case mapping).
pub fn to_lower(s: &str) -> String {
    goutil::into_string(goutil::to_lower(s.as_bytes()).into_owned())
}

/// strings.EqualFold.
pub fn eq_fold(a: &str, b: &str) -> bool {
    goutil::eq_fold(a.as_bytes(), b.as_bytes())
}

/// strconv.Quote.
pub fn quote(s: &str) -> String {
    goutil::go_quote(s.as_bytes())
}

/// strings.Fields.
pub fn fields(s: &str) -> Vec<&str> {
    s.split_whitespace().collect()
}

/// strings.Join(strings.Fields(s), sep).
pub fn join_fields(s: &str, sep: &str) -> String {
    fields(s).join(sep)
}

/// strings.TrimLeft with an ASCII cutset.
pub fn trim_left_set<'a>(s: &'a str, set: &str) -> &'a str {
    s.trim_start_matches(|c: char| set.contains(c))
}

/// strings.TrimRight with an ASCII cutset.
pub fn trim_right_set<'a>(s: &'a str, set: &str) -> &'a str {
    s.trim_end_matches(|c: char| set.contains(c))
}

/// strings.Trim with an ASCII cutset.
pub fn trim_set<'a>(s: &'a str, set: &str) -> &'a str {
    trim_right_set(trim_left_set(s, set), set)
}

/// strings.TrimPrefix.
pub fn trim_prefix<'a>(s: &'a str, p: &str) -> &'a str {
    s.strip_prefix(p).unwrap_or(s)
}

/// strings.TrimSuffix.
pub fn trim_suffix<'a>(s: &'a str, p: &str) -> &'a str {
    s.strip_suffix(p).unwrap_or(s)
}

/// strings.IndexAny for an ASCII set.
pub fn index_any(s: &str, set: &str) -> Option<usize> {
    s.bytes().position(|c| set.as_bytes().contains(&c))
}

/// strings.ContainsAny for an ASCII set.
pub fn contains_any(s: &str, set: &str) -> bool {
    index_any(s, set).is_some()
}

/// strings.Replace(s, old, new, 1).
pub fn replace1(s: &str, old: &str, new: &str) -> String {
    s.replacen(old, new, 1)
}

/// strconv.Atoi.
pub fn atoi(s: &str) -> Option<i64> {
    goutil::atoi(s.as_bytes())
}

/// strconv.Atoi as Go returns it on overflow: the clamped value with an error.
/// `Some` only for syntax-valid input; the bool is the error flag.
pub fn atoi_clamped(s: &str) -> Option<(i64, bool)> {
    if let Some(v) = atoi(s) {
        return Some((v, false));
    }
    let b = s.as_bytes();
    let (neg, digits) = match b.first() {
        Some(b'+') => (false, &b[1..]),
        Some(b'-') => (true, &b[1..]),
        _ => (false, b),
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some((if neg { i64::MIN } else { i64::MAX }, true))
}

/// underscoreOK from strconv: underscores only between digits (a base prefix
/// counts as a digit).
fn underscore_ok(s: &str) -> bool {
    let mut b = s.as_bytes();
    if let Some(&c) = b.first()
        && (c == b'-' || c == b'+')
    {
        b = &b[1..];
    }
    let mut saw = b'^';
    let mut i = 0;
    let mut hex = false;
    if b.len() >= 2 && b[0] == b'0' && matches!(b[1] | 0x20, b'b' | b'o' | b'x') {
        i = 2;
        saw = b'0';
        hex = b[1] | 0x20 == b'x';
    }
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_digit() || (hex && c.is_ascii_hexdigit()) {
            saw = b'0';
        } else if c == b'_' {
            if saw != b'0' {
                return false;
            }
            saw = b'_';
        } else {
            if saw == b'_' {
                return false;
            }
            saw = b'!';
        }
        i += 1;
    }
    saw != b'_'
}

/// strconv.ParseFloat(s, 64): decimal and hex forms, underscores between
/// digits, inf/infinity/nan, and an error on overflow.
pub fn parse_float(s: &str) -> Option<f64> {
    if s.is_empty() {
        return None;
    }
    let b = s.as_bytes();
    // Specials.
    {
        let (sign, rest) = match b[0] {
            b'+' => (1.0, &s[1..]),
            b'-' => (-1.0, &s[1..]),
            _ => (0.0, s),
        };
        let l = rest.to_ascii_lowercase();
        if l == "inf" || l == "infinity" {
            return Some(if sign < 0.0 {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            });
        }
        if l == "nan" {
            return if sign == 0.0 { Some(f64::NAN) } else { None };
        }
    }
    let mut i = 0;
    let mut neg = false;
    if b[0] == b'+' || b[0] == b'-' {
        neg = b[0] == b'-';
        i = 1;
    }
    let is_hex = b.len() >= i + 2 && b[i] == b'0' && (b[i + 1] | 0x20) == b'x';
    let mut underscores = false;
    let v = if is_hex {
        i += 2;
        let mut mant: f64 = 0.0;
        let mut exp: i64 = 0;
        let mut saw_dot = false;
        let mut saw_digits = false;
        while i < b.len() {
            let c = b[i];
            if c == b'_' {
                underscores = true;
            } else if c == b'.' {
                if saw_dot {
                    break;
                }
                saw_dot = true;
            } else if c.is_ascii_hexdigit() {
                saw_digits = true;
                mant = mant * 16.0 + f64::from((c as char).to_digit(16)?);
                if saw_dot {
                    exp -= 4;
                }
            } else {
                break;
            }
            i += 1;
        }
        if !saw_digits || i >= b.len() || (b[i] | 0x20) != b'p' {
            return None;
        }
        i += 1;
        let mut esign = 1i64;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            if b[i] == b'-' {
                esign = -1;
            }
            i += 1;
        }
        if i >= b.len() || !b[i].is_ascii_digit() {
            return None;
        }
        let mut e: i64 = 0;
        while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
            if b[i] == b'_' {
                underscores = true;
            } else if e < 100_000 {
                e = e * 10 + i64::from(b[i] - b'0');
            }
            i += 1;
        }
        if i != b.len() {
            return None;
        }
        let total = (exp + esign * e).clamp(-100_000, 100_000) as i32;
        mant * 2f64.powi(total)
    } else {
        let start = i;
        let mut saw_dot = false;
        let mut saw_digits = false;
        while i < b.len() {
            let c = b[i];
            if c == b'_' {
                underscores = true;
            } else if c == b'.' {
                if saw_dot {
                    break;
                }
                saw_dot = true;
            } else if c.is_ascii_digit() {
                saw_digits = true;
            } else {
                break;
            }
            i += 1;
        }
        if !saw_digits {
            return None;
        }
        if i < b.len() && (b[i] | 0x20) == b'e' {
            i += 1;
            if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
                i += 1;
            }
            if i >= b.len() || !b[i].is_ascii_digit() {
                return None;
            }
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
                if b[i] == b'_' {
                    underscores = true;
                }
                i += 1;
            }
        }
        if i != b.len() {
            return None;
        }
        let clean: String = s[start..].chars().filter(|&c| c != '_').collect();
        clean.parse::<f64>().ok()?
    };
    if underscores && !underscore_ok(s) {
        return None;
    }
    if v.is_infinite() {
        return None;
    }
    Some(if neg { -v } else { v })
}

/// strconv.FormatFloat(f, 'f', -1, 64).
pub fn format_float(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 {
            "+Inf".into()
        } else {
            "-Inf".into()
        };
    }
    format!("{f}")
}

/// strconv.FormatFloat(f, 'f', prec, 64).
pub fn format_float_prec(f: f64, prec: usize) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 {
            "+Inf".into()
        } else {
            "-Inf".into()
        };
    }
    format!("{f:.prec$}")
}

/// Go float64 to int64 conversion as amd64 performs it (out of range gives
/// the minimum value).
pub fn f64_to_i64(f: f64) -> i64 {
    if f.is_nan() || f >= 9.223_372_036_854_776e18 || f < -9.223_372_036_854_776e18 {
        return i64::MIN;
    }
    f as i64
}

/// Sorted keys of a map.
pub fn sorted_keys<V>(m: &HashMap<String, V>) -> Vec<&String> {
    let mut k: Vec<&String> = m.keys().collect();
    k.sort();
    k
}

/// Sorted members of a set.
pub fn sorted_set(m: &StrSet) -> Vec<&String> {
    let mut k: Vec<&String> = m.iter().collect();
    k.sort();
    k
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_float_matches_go() {
        assert_eq!(parse_float("1_000"), Some(1000.0));
        assert_eq!(parse_float("0x1p4"), Some(16.0));
        assert_eq!(parse_float("0x_1p4"), Some(16.0));
        assert_eq!(parse_float("+nan"), None);
        assert!(parse_float("nan").unwrap().is_nan());
        assert_eq!(parse_float("-inf"), Some(f64::NEG_INFINITY));
        assert_eq!(parse_float("1e400"), None);
        assert_eq!(parse_float("1."), Some(1.0));
        assert_eq!(parse_float("+.5"), Some(0.5));
        assert_eq!(parse_float("0x10"), None);
        assert_eq!(parse_float("1e"), None);
        assert_eq!(parse_float("1__0"), None);
        assert_eq!(parse_float("0x1.8p1"), Some(3.0));
        assert_eq!(parse_float("."), None);
        assert_eq!(format_float(-0.0), "-0");
        assert_eq!(format_float(0.95), "0.95");
    }
}
