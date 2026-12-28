//! Go `css_value.go`: value-level minification of one declaration value.

// Mirrors the Go control flow case by case, so nested ifs stay as in Go.
#![allow(clippy::collapsible_match, clippy::collapsible_if)]
use std::sync::LazyLock;

use regex::bytes::{Captures, Regex};

use crate::dedupe::{MinCtx, strip_vendor_prefix};
use crate::goutil::{contains, find_byte, parse_float, to_lower, trim_space};
use crate::scan::{css_skip_string, has_prefix_fold, is_ident_byte, match_paren};
use crate::tighten::tighten_value_spaces;

// Go's \s is [\t\n\f\r ] and \d is ASCII; spell both out for regex::bytes.
static HEX_COLOR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?-u)#[0-9a-fA-F]{6,8}\b").unwrap());
static RGBA_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?-u)rgba\([\t\n\f\r ]*([0-9]{1,3})[\t\n\f\r ]*,[\t\n\f\r ]*([0-9]{1,3})[\t\n\f\r ]*,[\t\n\f\r ]*([0-9]{1,3})[\t\n\f\r ]*,[\t\n\f\r ]*(0?\.?[0-9]+|1\.0*)[\t\n\f\r ]*\)",
    )
    .unwrap()
});
static RGB_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?-u)rgb\([\t\n\f\r ]*([0-9]{1,3})[\t\n\f\r ]*,[\t\n\f\r ]*([0-9]{1,3})[\t\n\f\r ]*,[\t\n\f\r ]*([0-9]{1,3})[\t\n\f\r ]*\)",
    )
    .unwrap()
});
static RGB_SPACE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?-u)rgb\([\t\n\f\r ]*([0-9]{1,3})[\t\n\f\r ]+([0-9]{1,3})[\t\n\f\r ]+([0-9]{1,3})[\t\n\f\r ]*(?:/[\t\n\f\r ]*([0-9.]+)[\t\n\f\r ]*)?\)",
    )
    .unwrap()
});

const CALC_OPERAND: &str = r"[+-]?(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)?(?:%|[a-zA-Z]+)?";
static CALC_MUL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?-u)^({CALC_OPERAND})[\t\n\f\r ]*([*/])[\t\n\f\r ]*({CALC_OPERAND})$"
    ))
    .unwrap()
});
static CALC_ADD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?-u)^({CALC_OPERAND})[\t\n\f\r ]+([+-])[\t\n\f\r ]+({CALC_OPERAND})$"
    ))
    .unwrap()
});
static CALC_NUM_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?-u)^([+-]?(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)?)(.*)$").unwrap()
});

/// minifyValue applies the value-level transforms to one declaration value.
pub fn minify_value(prop: &[u8], val: &[u8], ctx: MinCtx) -> Vec<u8> {
    let val = rgba_to_hex(val);
    let val = shorten_hex_colors(&val);
    if prop.starts_with(b"--") || ctx.property {
        return val;
    }
    let val = simplify_calc(&val);
    let lp = to_lower(prop);
    if matches!(strip_vendor_prefix(&lp), b"flex" | b"flex-basis") {
        return tighten_value_spaces(&val);
    }
    tighten_value_spaces(&remove_zero_units(&val))
}

/// shortenHexColors shortens #rrggbb to #rgb and #rrggbbaa to #rgba.
pub fn shorten_hex_colors(val: &[u8]) -> Vec<u8> {
    HEX_COLOR_RE
        .replace_all(val, |c: &Captures<'_>| {
            let m = &c[0];
            if m.len() == 7 && m[1] == m[2] && m[3] == m[4] && m[5] == m[6] {
                return vec![b'#', m[1], m[3], m[5]];
            }
            if m.len() == 9 && m[1] == m[2] && m[3] == m[4] && m[5] == m[6] && m[7] == m[8] {
                return vec![b'#', m[1], m[3], m[5], m[7]];
            }
            m.to_vec()
        })
        .into_owned()
}

fn hex3(c: &Captures<'_>) -> Vec<u8> {
    format!(
        "#{:02x}{:02x}{:02x}",
        parse_byte(&c[1]),
        parse_byte(&c[2]),
        parse_byte(&c[3])
    )
    .into_bytes()
}

/// rgbaToHex converts opaque color functions to #hex.
pub fn rgba_to_hex(val: &[u8]) -> Vec<u8> {
    let val = RGBA_RE.replace_all(val, |c: &Captures<'_>| {
        let a = &c[4];
        if a != b"1" && a != b"1.0" && a != b"1.00" {
            return c[0].to_vec();
        }
        hex3(c)
    });
    let val = RGB_RE
        .replace_all(&val, |c: &Captures<'_>| hex3(c))
        .into_owned();
    RGB_SPACE_RE
        .replace_all(&val, |c: &Captures<'_>| {
            let a = trim_space(c.get(4).map_or(&b""[..], |m| m.as_bytes()));
            if !a.is_empty() && a != b"1" && a != b"1.0" {
                return c[0].to_vec();
            }
            hex3(c)
        })
        .into_owned()
}

fn parse_byte(s: &[u8]) -> u8 {
    let mut n: u32 = 0;
    for &c in s {
        if c.is_ascii_digit() {
            n = n * 10 + u32::from(c - b'0');
        }
    }
    n.min(255) as u8
}

const ZERO_STRIP_UNITS: &[&[u8]] = &[
    b"px", b"em", b"rem", b"ex", b"ch", b"pt", b"pc", b"in", b"cm", b"mm", b"q", b"vw", b"vh",
    b"vmin", b"vmax", b"vi", b"vb", b"lh", b"rlh", b"cap", b"ic", b"svw", b"svh", b"lvw", b"lvh",
    b"dvw", b"dvh", b"svmin", b"svmax", b"lvmin", b"lvmax", b"dvmin", b"dvmax", b"cqw", b"cqh",
    b"cqi", b"cqb", b"cqmin", b"cqmax",
];

const ZERO_KEEP_FUNCS: &[&[u8]] = &[
    b"calc",
    b"min",
    b"max",
    b"clamp",
    b"abs",
    b"sign",
    b"mod",
    b"rem",
    b"round",
    b"hypot",
    b"sqrt",
    b"pow",
    b"log",
    b"exp",
    b"sin",
    b"cos",
    b"tan",
    b"asin",
    b"acos",
    b"atan",
    b"atan2",
    b"calc-size",
    b"var",
    b"env",
    b"attr",
    b"if",
];

/// Copies a protected-literal marker (NUL ... NUL) starting at val[i] and
/// returns the index after it.
fn copy_marker(val: &[u8], i: usize, out: &mut Vec<u8>) -> usize {
    let end = match find_byte(&val[i + 1..], 0) {
        Some(j) => i + 1 + j + 1,
        None => val.len(),
    };
    out.extend_from_slice(&val[i..end]);
    end
}

/// removeZeroUnits turns a zero length such as 0px into 0.
pub fn remove_zero_units(val: &[u8]) -> Vec<u8> {
    if !val.contains(&b'0') {
        return val.to_vec();
    }
    let mut b = Vec::with_capacity(val.len());
    let mut stack: Vec<bool> = Vec::new();
    let mut keep = 0i64;
    let mut pending: &[u8] = b"";
    let n = val.len();
    let mut i = 0;
    while i < n {
        let c = val[i];
        if c == 0 {
            i = copy_marker(val, i, &mut b);
            pending = b"";
        } else if c == b'"' || c == b'\'' {
            let end = css_skip_string(val, i);
            b.extend_from_slice(&val[i..end]);
            i = end;
            pending = b"";
        } else if c == b'(' {
            let blocked = ZERO_KEEP_FUNCS.contains(&strip_vendor_prefix(&to_lower(pending)));
            stack.push(blocked);
            if blocked {
                keep += 1;
            }
            pending = b"";
            b.push(c);
            i += 1;
        } else if c == b')' {
            if let Some(top) = stack.pop()
                && top
            {
                keep -= 1;
            }
            pending = b"";
            b.push(c);
            i += 1;
        } else if c == b'#' {
            let mut j = i + 1;
            while j < n && (is_ident_byte(val[j]) || val[j] == b'-') {
                j += 1;
            }
            b.extend_from_slice(&val[i..j]);
            i = j;
            pending = b"";
        } else if starts_number(val, i) {
            let j = scan_number(val, i);
            let mut k = j;
            if k < n && val[k] == b'%' {
                k += 1;
            } else {
                while k < n && (is_ident_byte(val[k]) || val[k] == b'-') {
                    k += 1;
                }
            }
            let num = &val[i..j];
            let unit = to_lower(&val[j..k]);
            if keep == 0 && ZERO_STRIP_UNITS.contains(&&*unit) && is_zero_number(num) {
                b.push(b'0');
            } else {
                b.extend_from_slice(&drop_leading_zero(num));
                b.extend_from_slice(&val[j..k]);
            }
            i = k;
            pending = b"";
        } else if is_ident_byte(c) || c == b'-' || c == b'\\' {
            let mut j = i;
            while j < n && (is_ident_byte(val[j]) || val[j] == b'-' || val[j] == b'\\' && j + 1 < n)
            {
                if val[j] == b'\\' {
                    j += 1;
                }
                j += 1;
            }
            if j == i {
                j = i + 1;
            }
            b.extend_from_slice(&val[i..j]);
            pending = &val[i..j];
            i = j;
        } else {
            b.push(c);
            i += 1;
            pending = b"";
        }
    }
    b
}

/// dropLeadingZero turns 0.5 into .5 and -0.5 into -.5.
fn drop_leading_zero(num: &[u8]) -> Vec<u8> {
    let (sign, rest) = match num.first() {
        Some(b'-' | b'+') => (&num[..1], &num[1..]),
        _ => (&b""[..], num),
    };
    if rest.len() > 2 && rest[0] == b'0' && rest[1] == b'.' {
        let mut v = sign.to_vec();
        v.extend_from_slice(&rest[1..]);
        return v;
    }
    num.to_vec()
}

/// startsNumber: whether a numeric token begins at s[i].
pub fn starts_number(s: &[u8], mut i: usize) -> bool {
    let mut c = s[i];
    if c == b'+' || c == b'-' {
        i += 1;
        if i >= s.len() {
            return false;
        }
        c = s[i];
    }
    if c.is_ascii_digit() {
        return true;
    }
    c == b'.' && i + 1 < s.len() && s[i + 1].is_ascii_digit()
}

/// scanNumber: the end of the numeric part of the token at s[i].
pub fn scan_number(s: &[u8], mut i: usize) -> usize {
    let n = s.len();
    if i < n && (s[i] == b'+' || s[i] == b'-') {
        i += 1;
    }
    while i < n && s[i].is_ascii_digit() {
        i += 1;
    }
    if i + 1 < n && s[i] == b'.' && s[i + 1].is_ascii_digit() {
        i += 1;
        while i < n && s[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i < n && (s[i] == b'e' || s[i] == b'E') {
        let mut j = i + 1;
        if j < n && (s[j] == b'+' || s[j] == b'-') {
            j += 1;
        }
        if j < n && s[j].is_ascii_digit() {
            while j < n && s[j].is_ascii_digit() {
                j += 1;
            }
            i = j;
        }
    }
    i
}

fn is_zero_number(num: &[u8]) -> bool {
    let mut seen = false;
    for (i, &c) in num.iter().enumerate() {
        if c == b'0' {
            seen = true;
        } else if c == b'.' || ((c == b'+' || c == b'-') && i == 0) {
        } else {
            return false;
        }
    }
    seen
}

/// simplifyCalc folds trivial calc() expressions in a declaration value.
pub fn simplify_calc(val: &[u8]) -> Vec<u8> {
    if !contains(&to_lower(val), b"calc(") {
        return val.to_vec();
    }
    let mut b = Vec::with_capacity(val.len());
    let n = val.len();
    let mut i = 0;
    while i < n {
        let c = val[i];
        if c == b'\\' {
            let end = (i + 2).min(n);
            b.extend_from_slice(&val[i..end]);
            i = end;
        } else if c == 0 {
            i = copy_marker(val, i, &mut b);
        } else if c == b'"' || c == b'\'' {
            let end = css_skip_string(val, i);
            b.extend_from_slice(&val[i..end]);
            i = end;
        } else if (c == b'c' || c == b'C')
            && has_prefix_fold(&val[i..], b"calc(")
            && (i == 0 || !is_ident_byte(val[i - 1]) && val[i - 1] != b'-')
        {
            let Some(close) = match_paren(val, i + 4) else {
                b.extend_from_slice(&val[i..]);
                return b;
            };
            let inner = simplify_calc(&val[i + 5..close]);
            match simplify_calc_body(trim_space(&inner)) {
                Some(out) => b.extend_from_slice(&out),
                None => {
                    b.extend_from_slice(&val[i..i + 5]);
                    b.extend_from_slice(&inner);
                    b.push(b')');
                }
            }
            i = close + 1;
        } else {
            b.push(c);
            i += 1;
        }
    }
    b
}

fn split_calc_operand(op: &[u8]) -> (f64, &[u8]) {
    let Some(m) = CALC_NUM_RE.captures(op) else {
        return (0.0, op);
    };
    match parse_float(m.get(1).unwrap().as_bytes()) {
        Some(f) => (f, m.get(2).unwrap().as_bytes()),
        None => (0.0, op),
    }
}

fn simplify_calc_body(expr: &[u8]) -> Option<Vec<u8>> {
    let m = CALC_MUL_RE
        .captures(expr)
        .or_else(|| CALC_ADD_RE.captures(expr))?;
    let (a, op, c) = (
        m.get(1).unwrap().as_bytes(),
        &m[2],
        m.get(3).unwrap().as_bytes(),
    );
    let (av, au) = split_calc_operand(a);
    let (cv, cu) = split_calc_operand(c);
    let with_unit = |u: &[u8]| {
        let mut v = b"0".to_vec();
        v.extend_from_slice(u);
        v
    };
    match op {
        b"+" => {
            if av == 0.0 {
                return Some(c.to_vec());
            }
            if cv == 0.0 {
                return Some(a.to_vec());
            }
        }
        b"-" => {
            if cv == 0.0 {
                return Some(a.to_vec());
            }
            if av == 0.0 {
                return Some(negate_operand(c));
            }
        }
        b"*" => {
            if au.is_empty() && av == 1.0 {
                return Some(c.to_vec());
            }
            if cu.is_empty() && cv == 1.0 {
                return Some(a.to_vec());
            }
            if au.is_empty() && av == 0.0 {
                return Some(with_unit(cu));
            }
            if cu.is_empty() && cv == 0.0 {
                return Some(with_unit(au));
            }
        }
        b"/" => {
            if cu.is_empty() && cv == 1.0 {
                return Some(a.to_vec());
            }
        }
        _ => {}
    }
    None
}

fn negate_operand(op: &[u8]) -> Vec<u8> {
    match op[0] {
        b'-' => op[1..].to_vec(),
        b'+' => {
            let mut v = b"-".to_vec();
            v.extend_from_slice(&op[1..]);
            v
        }
        _ => {
            let mut v = b"-".to_vec();
            v.extend_from_slice(op);
            v
        }
    }
}
