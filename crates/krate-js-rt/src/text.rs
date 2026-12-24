//! Numbers and text.

use crate::value::Text;

pub fn text(s: &str) -> Text {
    if s.is_ascii() {
        Text::ascii(s)
    } else {
        Text::Wide(s.encode_utf16().collect())
    }
}

/// The digits of a whole number, which most numbers of a page are.
pub struct Digits([u8; 20], usize);

impl Digits {
    /// `None` when the number needs more than digits and a sign.
    #[inline]
    pub fn of(n: f64) -> Option<Self> {
        let whole = n as i64;
        // Minus zero is "0", as its whole number is.
        if whole as f64 != n || whole.unsigned_abs() >= 1_000_000_000_000_000 {
            return None;
        }
        let mut d = Digits([b'0'; 20], 20);
        let mut left = whole.unsigned_abs();
        loop {
            d.1 -= 1;
            d.0[d.1] = b'0' + (left % 10) as u8;
            left /= 10;
            if left == 0 {
                break;
            }
        }
        if whole < 0 {
            d.1 -= 1;
            d.0[d.1] = b'-';
        }
        Some(d)
    }

    #[inline]
    pub fn text(&self) -> &str {
        str::from_utf8(&self.0[self.1..]).unwrap_or_default()
    }
}

/// `Number::toString` for radix 10.
pub fn number(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    if let Some(d) = Digits::of(n) {
        return d.text().into();
    }
    // The shortest digits that read back, as "d.ddde-x".
    let e = format!("{n:e}");
    let (digits, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let (sign, digits) = match digits.strip_prefix('-') {
        Some(d) => ("-", d),
        None => ("", digits),
    };
    let mut digits: String = digits.chars().filter(|c| *c != '.').collect();
    // Of two shortest forms that are as near, the one that ends even, as
    // browsers print it: 22.776809692382812, not ...813.
    let decimals = digits.len() as i32 - 1 - exp;
    if digits.ends_with(['1', '3', '5', '7', '9']) && ties(n, decimals) {
        let all = format!("{:.40e}", n.abs());
        let all: String = all.split('e').next().unwrap_or("").replace('.', "");
        let (low, rest) = all.split_at(digits.len().min(all.len()));
        if rest.starts_with('5') && rest[1..].bytes().all(|b| b == b'0') && low != digits {
            digits = low.to_string();
        }
    }
    let k = digits.len() as i32;
    let point = exp + 1;
    let body = if (k..=21).contains(&point) {
        digits + &"0".repeat((point - k) as usize)
    } else if 0 < point && point <= 21 {
        format!(
            "{}.{}",
            &digits[..point as usize],
            &digits[point as usize..]
        )
    } else if -6 < point && point <= 0 {
        format!("0.{}{digits}", "0".repeat(-point as usize))
    } else {
        let sign = if exp < 0 { '-' } else { '+' };
        let rest = if k > 1 {
            format!(".{}", &digits[1..])
        } else {
            String::new()
        };
        format!("{}{rest}e{sign}{}", &digits[..1], exp.abs())
    };
    format!("{sign}{body}")
}

/// Whether the number can be as near to two texts with so many decimals: it is
/// in the middle of them only if it ends one decimal later. A number that is
/// an odd one times two to the power of `-n` has `n` decimals.
fn ties(n: f64, decimals: i32) -> bool {
    let (exp, part) = ((n.to_bits() >> 52 & 0x7ff) as i32, n.to_bits() & ((1 << 52) - 1));
    let (whole, exp) = match exp {
        0 => (part, -1074),
        e => (part | 1 << 52, e - 1075),
    };
    let last = -(exp + whole.trailing_zeros() as i32);
    last <= 0 || last == decimals + 1
}

pub fn is_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// `Number(string)`.
pub fn parse_number(s: &str) -> f64 {
    // Mostly a few digits, as a pattern or a split finds them.
    if (1..=15).contains(&s.len()) {
        let digit = |n: Option<u64>, b: u8| {
            let d = b.wrapping_sub(b'0');
            (d < 10).then_some(n? * 10 + u64::from(d))
        };
        if let Some(n) = s.bytes().fold(Some(0), digit) {
            return n as f64;
        }
    }
    let s = s.trim_matches(is_space);
    if s.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0b", 2),
        ("0B", 2),
        ("0o", 8),
        ("0O", 8),
    ] {
        if let Some(d) = s.strip_prefix(prefix) {
            return u64::from_str_radix(d, radix).map_or(f64::NAN, |n| n as f64);
        }
    }
    match s {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'))
    {
        return f64::NAN;
    }
    s.parse().unwrap_or(f64::NAN)
}

/// The number at the start of a string, for `parseFloat`.
pub fn parse_float(s: &str) -> f64 {
    let s = s.trim_start_matches(is_space);
    let b = s.as_bytes();
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    if s[i..].starts_with("Infinity") {
        return if b[0] == b'-' {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    let digits = |mut i: usize| {
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        i
    };
    let start = i;
    i = digits(i);
    let mut any = i > start;
    if b.get(i) == Some(&b'.') {
        let j = digits(i + 1);
        any |= j > i + 1;
        if any {
            i = j;
        }
    }
    if !any {
        return f64::NAN;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        let j = digits(i + 1 + sign);
        if j > i + 1 + sign {
            i = j;
        }
    }
    s[..i].trim_end_matches('.').parse().unwrap_or(f64::NAN)
}

pub fn parse_int(s: &str, radix: u32) -> f64 {
    let s = s.trim_matches(is_space);
    let (neg, s) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let hex = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"));
    let (radix, s) = match (radix, hex) {
        (0 | 16, Some(h)) => (16, h),
        (0, None) => (10, s),
        (r, _) => (r, s),
    };
    if !(2..=36).contains(&radix) {
        return f64::NAN;
    }
    let mut n = 0.0;
    let mut any = false;
    // Ten is read exactly and rounded once.
    if radix == 10 {
        let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
        let n = s[..end].parse::<f64>().unwrap_or(f64::NAN);
        return if neg { -n } else { n };
    }
    // Digits are gathered in whole numbers first, as V8 does, so that long
    // ones are rounded the same way.
    // Node on ARM64 rounds the product and sum together for these
    // radices. Do not change the power-of-two or decimal paths.
    let append = |n: f64, scale: u32, part: u32| {
        let (scale, part) = (f64::from(scale), f64::from(part));
        if cfg!(target_arch = "aarch64") && !radix.is_power_of_two() {
            n.mul_add(scale, part)
        } else {
            n * scale + part
        }
    };
    let (mut part, mut scale) = (0u32, 1u32);
    for c in s.chars() {
        let Some(d) = c.to_digit(radix) else { break };
        if scale > u32::MAX / 36 / radix {
            n = append(n, scale, part);
            (part, scale) = (0, 1);
        }
        part = part * radix + d;
        scale *= radix;
        any = true;
    }
    n = append(n, scale, part);
    match (any, neg) {
        (false, _) => f64::NAN,
        (true, true) => -n,
        (true, false) => n,
    }
}

pub fn radix(n: f64, radix: u32) -> String {
    if !n.is_finite() {
        return number(n);
    }
    let digit = |d: u32| char::from_digit(d, radix).unwrap_or('0');
    let value = n.abs();
    let base = f64::from(radix);
    let mut whole = value.trunc();
    let mut frac = value - whole;
    // Digits after the point until they tell the number from its neighbours,
    // as V8 writes them.
    let mut delta = (0.5 * (value.next_up() - value)).max(f64::from_bits(1));
    let mut after = String::new();
    while frac >= delta {
        frac *= base;
        delta *= base;
        let d = frac as u32;
        after.push(digit(d));
        frac -= f64::from(d);
        if (frac > 0.5 || (frac == 0.5 && d & 1 == 1)) && frac + delta > 1.0 {
            // Up, with what that carries.
            loop {
                let Some(c) = after.pop() else {
                    whole += 1.0;
                    break;
                };
                let d = c.to_digit(radix).unwrap_or(0);
                if d + 1 < radix {
                    after.push(digit(d + 1));
                    break;
                }
            }
            break;
        }
    }
    // Digits that the number no longer holds are zeros.
    let mut out = Vec::new();
    while whole / base >= 9_007_199_254_740_992.0 {
        whole /= base;
        out.push('0');
    }
    loop {
        let d = whole % base;
        out.push(digit(d as u32));
        whole = (whole - d) / base;
        if whole <= 0.0 {
            break;
        }
    }
    if n < 0.0 {
        out.push('-');
    }
    let mut s: String = out.into_iter().rev().collect();
    if !after.is_empty() {
        s.push('.');
        s.push_str(&after);
    }
    s
}

/// `Number.prototype.toFixed` with `d` digits.
pub fn fixed(n: f64, d: usize) -> String {
    if !n.is_finite() || n.abs() >= 1e21 {
        return number(n);
    }
    // No sign for minus zero. Half goes away from zero where the number is
    // exactly half, which it is only when it ends one digit later.
    let n = if n == 0.0 { 0.0 } else { n };
    let half = n.fract() != 0.0 && {
        let bits = n.to_bits();
        let (exp, part) = ((bits >> 52 & 0x7ff) as i32, bits & ((1 << 52) - 1));
        let (whole, exp) = if exp == 0 { (part, -1074) } else { (part | 1 << 52, exp - 1075) };
        -(exp + whole.trailing_zeros() as i32) == d as i32 + 1
    };
    let n = if half { if n > 0.0 { n.next_up() } else { n.next_down() } } else { n };
    format!("{n:.d$}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_arch = "aarch64")]
    #[test]
    fn long_base_36_numbers_round_once_per_group() {
        let rounded = 1.989_698_611_603_181_2e24;
        assert_eq!(parse_int("9007199254740991", 36), rounded);
        assert_eq!(parse_int("-9007199254740991!", 36), -rounded);
    }

    #[test]
    fn whole_numbers() {
        for (n, text) in [
            (0.0, "0"),
            (-0.0, "0"),
            (7.0, "7"),
            (-10.0, "-10"),
            (1234567890.0, "1234567890"),
            (999_999_999_999_999.0, "999999999999999"),
            (-999_999_999_999_999.0, "-999999999999999"),
            (1e15, "1000000000000000"),
            (1e21, "1e+21"),
            (0.5, "0.5"),
            (-1.25, "-1.25"),
            (f64::NAN, "NaN"),
            (f64::INFINITY, "Infinity"),
            (f64::NEG_INFINITY, "-Infinity"),
            (9_223_372_036_854_775_808.0, "9223372036854776000"),
        ] {
            assert_eq!(number(n), text);
        }
    }

    /// The check that saves the long form says no only when the long form
    /// would too.
    #[test]
    fn ties_are_found() {
        assert_eq!(number(22.776_809_692_382_812), "22.776809692382812");
        assert_eq!(number(5e-324), "5e-324");
        let mut found = 0;
        let mut x = 0x2545_f491_4f6c_dd1du64;
        for i in 0..20_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            // Numbers of single precision end soon, which makes ties.
            let n = match i % 2 {
                0 => f64::from(f32::from_bits(x as u32)),
                _ => f64::from_bits(x),
            };
            if !n.is_finite() {
                continue;
            }
            let e = format!("{n:e}");
            let (d, exp) = e.split_once('e').expect("an exponent");
            let d = d.trim_start_matches('-').replace('.', "");
            let all = format!("{:.800e}", n.abs()).replace('.', "");
            let rest = &all.split('e').next().expect("digits")[d.len()..];
            if rest.starts_with('5') && rest[1..].bytes().all(|b| b == b'0') {
                found += 1;
                let decimals = d.len() as i32 - 1 - exp.parse::<i32>().expect("a number");
                assert!(ties(n, decimals), "{n}");
            }
        }
        assert!(found > 10, "{found}");
    }
}
