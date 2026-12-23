//! ECMAScript number conversions: Number::toString (with radix), toFixed,
//! toExponential, toPrecision, StringToNumber, parseInt and parseFloat.

use crate::strings::is_js_whitespace;

/// Number::toString(x) with radix 10: the shortest digits that round-trip,
/// laid out with the ECMAScript exponent rules.
pub fn to_js_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x == 0.0 {
        return "0".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    zmij_ecma::Buffer::new().format_finite(x).to_owned()
}

const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

fn next_double(x: f64) -> f64 {
    // x is finite and non-negative here.
    f64::from_bits(x.to_bits() + 1)
}

/// The binary exponent of x as a 53-bit integer significand times 2^e.
fn significand_exponent(x: f64) -> i32 {
    let biased = ((x.to_bits() >> 52) & 0x7ff) as i32;
    if biased == 0 { -1074 } else { biased - 1075 }
}

/// Number::toString(radix) for radix 2..=36 other than 10. This follows the
/// digit generation every major engine uses: fractional digits stop once
/// they no longer distinguish x from its neighbours, rounding half to even.
pub fn to_radix_string(x: f64, radix: u32) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x == 0.0 {
        return "0".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let negative = x < 0.0;
    let value = x.abs();
    let r = f64::from(radix);
    let mut integer = value.floor();
    let mut fraction = value - integer;
    let mut delta = 0.5 * (next_double(value) - value);
    delta = delta.max(next_double(0.0));
    let mut frac: Vec<u8> = Vec::new();
    if fraction >= delta {
        loop {
            fraction *= r;
            delta *= r;
            let digit = fraction as usize;
            frac.push(DIGITS[digit]);
            fraction -= digit as f64;
            if (fraction > 0.5 || (fraction == 0.5 && (digit & 1) == 1)) && fraction + delta > 1.0 {
                // Round up, propagating the carry through written digits.
                loop {
                    match frac.pop() {
                        None => {
                            integer += 1.0;
                            break;
                        }
                        Some(c) => {
                            let d = if c > b'9' {
                                (c - b'a' + 10) as usize
                            } else {
                                (c - b'0') as usize
                            };
                            if d + 1 < radix as usize {
                                frac.push(DIGITS[d + 1]);
                                break;
                            }
                        }
                    }
                }
                break;
            }
            if fraction < delta {
                break;
            }
        }
    }
    let mut int_digits: Vec<u8> = Vec::new();
    while significand_exponent(integer / r) > 0 {
        integer /= r;
        int_digits.push(b'0');
    }
    loop {
        let rem = integer % r;
        int_digits.push(DIGITS[rem as usize]);
        integer = (integer - rem) / r;
        if integer <= 0.0 {
            break;
        }
    }
    let mut out = String::with_capacity(int_digits.len() + frac.len() + 2);
    if negative {
        out.push('-');
    }
    out.extend(int_digits.iter().rev().map(|&b| b as char));
    if !frac.is_empty() {
        out.push('.');
        out.extend(frac.iter().map(|&b| b as char));
    }
    out
}

/// The exact decimal expansion of a finite, positive x as (digits, exp)
/// with x = 0.d1 d2 d3 ... * 10^exp and no trailing zero digits.
fn exact_decimal(x: f64) -> (Vec<u8>, i32) {
    // 800 fractional digits in scientific form exceed the 767 significant
    // digits a double can have, so the expansion is exact.
    let s = format!("{x:.800e}");
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let mut digits: Vec<u8> = mant
        .bytes()
        .filter(u8::is_ascii_digit)
        .map(|b| b - b'0')
        .collect();
    while digits.len() > 1 && digits.last() == Some(&0) {
        digits.pop();
    }
    (digits, exp + 1)
}

/// Rounds the exact digits of x to `keep` significant digits, half up (the
/// "larger n" rule the spec uses). Returns the digits and the adjusted
/// decimal exponent.
fn round_digits(digits: &[u8], exp: i32, keep: usize) -> (Vec<u8>, i32) {
    if digits.len() <= keep {
        let mut d = digits.to_vec();
        d.resize(keep, 0);
        return (d, exp);
    }
    let mut d = digits[..keep].to_vec();
    if digits[keep] >= 5 {
        let mut i = keep;
        loop {
            if i == 0 {
                d.insert(0, 1);
                d.truncate(keep);
                return (d, exp + 1);
            }
            i -= 1;
            if d[i] == 9 {
                d[i] = 0;
            } else {
                d[i] += 1;
                break;
            }
        }
    }
    (d, exp)
}

fn digits_str(d: &[u8]) -> String {
    d.iter().map(|&b| (b + b'0') as char).collect()
}

/// 0.d1d2d3... * 10^exp with `f` fraction digits, rounded half up.
fn fixed_digits(digits: &[u8], exp: i32, f: usize) -> String {
    // n has exp + f integer digits.
    let keep = exp + f as i32;
    let n: Vec<u8> = if keep < 0 {
        vec![0]
    } else if keep == 0 {
        if digits[0] >= 5 { vec![1] } else { vec![0] }
    } else {
        let (d, e) = round_digits(digits, exp, keep as usize);
        // A carry adds one leading digit.
        if e > exp {
            let mut v = d;
            v.push(0);
            v
        } else {
            d
        }
    };
    let mut m = digits_str(&n);
    let m_trim = m.trim_start_matches('0');
    m = if m_trim.is_empty() {
        "0".into()
    } else {
        m_trim.to_owned()
    };
    if f == 0 {
        return m;
    }
    if m.len() <= f {
        m = format!("{}{}", "0".repeat(f + 1 - m.len()), m);
    }
    let (a, b) = m.split_at(m.len() - f);
    format!("{a}.{b}")
}

/// The options of an `en-US` number format that the evaluator knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NumberFormat {
    pub min_fraction: usize,
    pub max_fraction: usize,
    pub grouping: bool,
}

/// `new Intl.NumberFormat("en-US", ..).format(x)`. Engines round the
/// shortest digits of x (1.005 to two digits is 1.01), not its exact value
/// as toFixed does.
pub fn to_en_us(x: f64, format: &NumberFormat) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    let sign = if x.is_sign_negative() { "-" } else { "" };
    if x.is_infinite() {
        return format!("{sign}\u{221e}");
    }
    let (digits, e) = if x == 0.0 {
        (vec![0], 0)
    } else {
        shortest_digits(x.abs())
    };
    let fixed = fixed_digits(&digits, e + 1, format.max_fraction);
    let (int, frac) = fixed.split_once('.').unwrap_or((&fixed, ""));
    let mut out = sign.to_owned();
    for (i, c) in int.chars().enumerate() {
        if format.grouping && i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    let kept = frac.trim_end_matches('0').len().max(format.min_fraction);
    if kept > 0 {
        out.push('.');
        out.push_str(&frac[..kept]);
    }
    out
}

/// Number.prototype.toFixed with f in 0..=100.
pub fn to_fixed(x: f64, f: usize) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.abs() >= 1e21 || x.is_infinite() {
        return to_js_string(x);
    }
    let neg = x < 0.0;
    let ax = x.abs();
    let body = if ax == 0.0 {
        if f == 0 {
            "0".to_owned()
        } else {
            format!("0.{}", "0".repeat(f))
        }
    } else {
        let (digits, exp) = exact_decimal(ax);
        fixed_digits(&digits, exp, f)
    };
    if neg { format!("-{body}") } else { body }
}

/// Number.prototype.toExponential. `f` is None for "as many digits as
/// necessary".
pub fn to_exponential(x: f64, f: Option<usize>) -> String {
    if !x.is_finite() {
        return to_js_string(x);
    }
    let neg = x < 0.0;
    let ax = x.abs();
    let (digits, e) = if ax == 0.0 {
        (vec![0u8; f.unwrap_or(0) + 1], 0)
    } else {
        match f {
            Some(f) => {
                let (d, exp) = exact_decimal(ax);
                let (d, exp) = round_digits(&d, exp, f + 1);
                (d, exp - 1)
            }
            None => shortest_digits(ax),
        }
    };
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    out.push((digits[0] + b'0') as char);
    if digits.len() > 1 {
        out.push('.');
        out.push_str(&digits_str(&digits[1..]));
    }
    out.push('e');
    out.push(if e < 0 { '-' } else { '+' });
    out.push_str(&e.abs().to_string());
    out
}

/// The shortest round-trip digits of a finite positive x, with x =
/// d1.d2d3... * 10^e: those of [`to_js_string`]. Rust's `{:e}` can choose the
/// other one of two equally near candidates (4275856018.0664062).
fn shortest_digits(ax: f64) -> (Vec<u8>, i32) {
    let s = to_js_string(ax);
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.trim_start_matches('+').parse().unwrap_or(0);
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    let all: Vec<u8> = int.bytes().chain(frac.bytes()).map(|b| b - b'0').collect();
    let zeros = all.iter().take_while(|d| **d == 0).count();
    let end = all
        .iter()
        .rposition(|d| *d != 0)
        .map_or(all.len(), |i| i + 1);
    let digits = all.get(zeros..end).unwrap_or(&[0]).to_vec();
    (digits, exp + int.len() as i32 - 1 - zeros as i32)
}

/// Number.prototype.toPrecision with p in 1..=100.
pub fn to_precision(x: f64, p: usize) -> String {
    if !x.is_finite() {
        return to_js_string(x);
    }
    let neg = x < 0.0;
    let ax = x.abs();
    let (digits, e) = if ax == 0.0 {
        (vec![0u8; p], 0)
    } else {
        let (d, exp) = exact_decimal(ax);
        let (d, exp) = round_digits(&d, exp, p);
        (d, exp - 1)
    };
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if e < -6 || e >= p as i32 {
        out.push((digits[0] + b'0') as char);
        if p > 1 {
            out.push('.');
            out.push_str(&digits_str(&digits[1..]));
        }
        out.push('e');
        out.push(if e < 0 { '-' } else { '+' });
        out.push_str(&e.abs().to_string());
        return out;
    }
    if e == p as i32 - 1 {
        out.push_str(&digits_str(&digits));
    } else if e >= 0 {
        let k = (e + 1) as usize;
        out.push_str(&digits_str(&digits[..k]));
        out.push('.');
        out.push_str(&digits_str(&digits[k..]));
    } else {
        out.push_str("0.");
        out.push_str(&"0".repeat((-(e + 1)) as usize));
        out.push_str(&digits_str(&digits));
    }
    out
}

fn trim_js(s: &str) -> &str {
    s.trim_matches(is_js_whitespace)
}

/// Length of the longest prefix of `s` that is a StrUnsignedDecimalLiteral
/// without the Infinity form.
fn decimal_prefix_len(s: &[u8]) -> usize {
    let mut i = 0;
    let int_start = i;
    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
    }
    let mut have_digits = i > int_start;
    if i < s.len() && s[i] == b'.' {
        let mut j = i + 1;
        let frac_start = j;
        while j < s.len() && s[j].is_ascii_digit() {
            j += 1;
        }
        if j > frac_start || have_digits {
            have_digits = true;
            i = j;
        }
    }
    if !have_digits {
        return 0;
    }
    if i < s.len() && (s[i] == b'e' || s[i] == b'E') {
        let mut j = i + 1;
        if j < s.len() && (s[j] == b'+' || s[j] == b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < s.len() && s[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            i = j;
        }
    }
    i
}

fn parse_decimal(s: &str) -> f64 {
    // Rust's parser is correctly rounded; it rejects a lone "." which the
    // callers never pass.
    s.parse::<f64>().unwrap_or(f64::NAN)
}

/// StringToNumber. Returns None when the exact value is not representable
/// with certainty (non-decimal literals beyond 2^53).
pub fn string_to_number(s: &str) -> Option<f64> {
    let t = trim_js(s);
    if t.is_empty() {
        return Some(0.0);
    }
    let b = t.as_bytes();
    if b.len() > 2 && b[0] == b'0' {
        let radix = match b[1] {
            b'x' | b'X' => 16,
            b'o' | b'O' => 8,
            b'b' | b'B' => 2,
            _ => 0,
        };
        if radix != 0 {
            return int_digits(&t[2..], radix, true);
        }
    }
    let (sign, rest) = match b[0] {
        b'+' => (1.0, &t[1..]),
        b'-' => (-1.0, &t[1..]),
        _ => (1.0, t),
    };
    if rest == "Infinity" {
        return Some(sign * f64::INFINITY);
    }
    let n = decimal_prefix_len(rest.as_bytes());
    if n == 0 || n != rest.len() {
        return Some(f64::NAN);
    }
    Some(sign * parse_decimal(rest))
}

/// Parses `s` as digits in `radix`. `whole` requires every character to be a
/// digit. Returns None when the value exceeds 2^53 (rounding would differ
/// between engines for non-decimal radixes) and NaN when there is no digit.
fn int_digits(s: &str, radix: u32, whole: bool) -> Option<f64> {
    let mut acc: u64 = 0;
    let mut any = false;
    for c in s.chars() {
        let Some(d) = c.to_digit(36).filter(|&d| d < radix) else {
            if whole {
                return Some(f64::NAN);
            }
            break;
        };
        any = true;
        acc = acc
            .checked_mul(u64::from(radix))?
            .checked_add(u64::from(d))?;
        if acc > (1u64 << 53) {
            return None;
        }
    }
    if !any {
        return Some(f64::NAN);
    }
    Some(acc as f64)
}

/// The global parseFloat.
pub fn parse_float(s: &str) -> f64 {
    let t = s.trim_start_matches(is_js_whitespace);
    let (sign, rest) = match t.as_bytes().first() {
        Some(b'+') => (1.0, &t[1..]),
        Some(b'-') => (-1.0, &t[1..]),
        _ => (1.0, t),
    };
    if rest.starts_with("Infinity") {
        return sign * f64::INFINITY;
    }
    let n = decimal_prefix_len(rest.as_bytes());
    if n == 0 {
        return f64::NAN;
    }
    sign * parse_decimal(&rest[..n])
}

/// The global parseInt. `radix` is ToInt32 of the argument (0 when absent).
/// None declines (imprecise non-decimal values).
pub fn parse_int(s: &str, radix: i32) -> Option<f64> {
    let t = s.trim_start_matches(is_js_whitespace);
    let (sign, mut rest) = match t.as_bytes().first() {
        Some(b'+') => (1.0, &t[1..]),
        Some(b'-') => (-1.0, &t[1..]),
        _ => (1.0, t),
    };
    let mut r = radix;
    let mut strip = true;
    if r != 0 {
        if !(2..=36).contains(&r) {
            return Some(f64::NAN);
        }
        if r != 16 {
            strip = false;
        }
    } else {
        r = 10;
    }
    if strip && (rest.starts_with("0x") || rest.starts_with("0X")) {
        rest = &rest[2..];
        r = 16;
    }
    let end = rest
        .find(|c: char| c.to_digit(36).is_none_or(|d| d >= r as u32))
        .unwrap_or(rest.len());
    let digits = &rest[..end];
    if digits.is_empty() {
        return Some(f64::NAN);
    }
    if r == 10 {
        // Decimal digits convert with correct rounding like the spec's
        // mathematical value; the sign applies after.
        let v = parse_decimal(digits);
        return Some(sign * v);
    }
    int_digits(digits, r as u32, true).map(|v| sign * v)
}

/// ToInt32.
pub fn to_int32(x: f64) -> i32 {
    to_uint32(x) as i32
}

/// ToUint32.
pub fn to_uint32(x: f64) -> u32 {
    if !x.is_finite() || x == 0.0 {
        return 0;
    }
    let t = x.trunc();
    let m = t.rem_euclid(4_294_967_296.0);
    m as u32
}

/// ToIntegerOrInfinity.
pub fn to_integer_or_infinity(x: f64) -> f64 {
    if x.is_nan() || x == 0.0 {
        return 0.0;
    }
    if x.is_infinite() {
        return x;
    }
    x.trunc() + 0.0
}

/// CanonicalNumericIndexString restricted to array indices: Some(i) when the
/// key is the canonical string of an integer in 0..2^32-1.
pub fn array_index(key: &str) -> Option<u32> {
    let b = key.as_bytes();
    if b.is_empty() || b.len() > 10 || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    if b.len() > 1 && b[0] == b'0' {
        return None;
    }
    let v: u64 = key.parse().ok()?;
    if v < u64::from(u32::MAX) {
        Some(v as u32)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting() {
        assert_eq!(to_js_string(1e21), "1e+21");
        assert_eq!(to_js_string(1e-7), "1e-7");
        assert_eq!(
            to_js_string(123456789012345680000.0),
            "123456789012345680000"
        );
        assert_eq!(to_js_string(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(to_js_string(-0.0), "0");
        assert_eq!(to_radix_string(25.0, 2), "11001");
        assert_eq!(to_radix_string(0.5, 2), "0.1");
        assert_eq!(to_radix_string(255.0, 16), "ff");
        assert_eq!(to_fixed(1234.5678, 2), "1234.57");
        assert_eq!(to_fixed(1.005, 2), "1.00");
        assert_eq!(to_fixed(0.5, 0), "1");
        assert_eq!(to_fixed(2.5, 0), "3");
        assert_eq!(to_fixed(-0.0001, 2), "-0.00");
        assert_eq!(to_fixed(0.0, 2), "0.00");
        assert_eq!(to_precision(123.456, 4), "123.5");
        assert_eq!(to_precision(0.000123, 2), "0.00012");
        assert_eq!(to_precision(123456.0, 2), "1.2e+5");
        assert_eq!(to_exponential(123456.0, Some(2)), "1.23e+5");
        assert_eq!(to_exponential(0.00015, None), "1.5e-4");
        assert_eq!(to_exponential(1e21, None), "1e+21");
        assert_eq!(to_exponential(1200.0, None), "1.2e+3");
        // Two shortest candidates are equally near.
        assert_eq!(
            to_exponential(4275856018.0664062, None),
            "4.2758560180664062e+9"
        );
    }

    #[test]
    fn parsing() {
        assert_eq!(string_to_number("  42  "), Some(42.0));
        assert_eq!(string_to_number("0x10"), Some(16.0));
        assert!(string_to_number("12px").unwrap().is_nan());
        assert!(string_to_number("-0x10").unwrap().is_nan());
        assert_eq!(string_to_number(".5"), Some(0.5));
        assert_eq!(string_to_number("5."), Some(5.0));
        assert!(string_to_number(".").unwrap().is_nan());
        assert_eq!(parse_int("0x1f", 0), Some(31.0));
        assert_eq!(parse_int("101", 2), Some(5.0));
        assert_eq!(parse_float("2.5abc"), 2.5);
        assert_eq!(parse_float("-.5e1x"), -5.0);
    }
}
