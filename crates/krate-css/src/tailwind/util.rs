//! Value helpers shared by the utilities: Go tailwind_utils.go, tw_arb.go,
//! tw_color.go, tw_datatype.go, tw_escape.go, tw_guard.go, tw_sort.go and the
//! splitting helpers of tw_v4_more.go / tw_variant.go.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::LazyLock;

use regex::Regex;

use super::gostr::{atoi, contains_any, eq_fold, format_float, parse_float, to_lower};
use super::proporder::TW_PROPERTY_ORDER;
use super::theme::TailwindTheme;

/// unwrapArbitrary.
pub fn unwrap_arbitrary(v: &str) -> Option<String> {
    if is_arbitrary(v) {
        return Some(normalize_arbitrary(&v[1..v.len() - 1]));
    }
    None
}

/// arbitraryValue returns (value, hint) of a bracketed value.
pub fn arbitrary_value(v: &str) -> Option<(String, String)> {
    let inner = unwrap_arbitrary(v)?;
    if let Some(i) = inner.find(':')
        && i > 0
    {
        let h = &inner[..i];
        if matches!(
            h,
            "color"
                | "length"
                | "size"
                | "image"
                | "position"
                | "url"
                | "number"
                | "percentage"
                | "family"
                | "angle"
                | "line-width"
                | "shadow"
                | "transform"
                | "string"
                | "integer"
                | "custom"
                | "bg-size"
                | "family-name"
                | "generic-name"
                | "absolute-size"
                | "relative-size"
                | "ratio"
                | "vector"
        ) {
            return Some((inner[i + 1..].trim().to_string(), h.to_string()));
        }
    }
    Some((inner, String::new()))
}

/// isArbitrary.
pub fn is_arbitrary(key: &str) -> bool {
    let b = key.as_bytes();
    if b.len() < 2 || b[0] != b'[' || b[b.len() - 1] != b']' {
        return false;
    }
    let mut depth = 0;
    let mut quote = 0u8;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'\\' {
            i += 1;
        } else if quote != 0 {
            if c == quote {
                quote = 0;
            }
        } else if c == b'"' || c == b'\'' {
            quote = c;
        } else if c == b'[' {
            depth += 1;
        } else if c == b']' {
            depth -= 1;
            if depth == 0 {
                return i == b.len() - 1;
            }
        }
        i += 1;
    }
    false
}

/// arbType returns (value, type).
pub fn arb_type(key: &str, types: &[&str]) -> Option<(String, String)> {
    let (val, hint) = arbitrary_value(key)?;
    if !hint.is_empty() {
        return Some((val, hint));
    }
    let t = tw_infer(&val, types).to_string();
    Some((val, t))
}

/// arbColor.
pub fn arb_color(key: &str) -> Option<String> {
    let (base, m) = split_color_modifier(key);
    let (inner, _) = arbitrary_value(base)?;
    if m.is_empty() {
        return Some(inner);
    }
    let a = resolve_alpha(m)?;
    Some(with_alpha(&inner, &a))
}

/// looksLikeColor.
pub fn looks_like_color(v: &str) -> bool {
    let lv = to_lower(v.trim());
    if lv.is_empty() {
        return false;
    }
    for p in [
        "#",
        "rgb(",
        "rgba(",
        "hsl(",
        "hsla(",
        "hwb(",
        "oklch(",
        "oklab(",
        "lab(",
        "lch(",
        "color(",
        "color-mix(",
    ] {
        if lv.starts_with(p) {
            return true;
        }
    }
    if matches!(
        lv.as_str(),
        "transparent" | "currentcolor" | "white" | "black" | "inherit" | "revert"
    ) {
        return true;
    }
    if lv.starts_with("var(") {
        return is_var_only(&lv);
    }
    false
}

/// isDigits.
pub fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}

/// angleValue.
pub fn angle_value(key: &str) -> Option<String> {
    if let Some(v) = unwrap_arbitrary(key) {
        return Some(v);
    }
    if parse_float(key).is_some() {
        return Some(format!("{key}deg"));
    }
    None
}

/// scaleFactor.
pub fn scale_factor(key: &str) -> String {
    if let Some(v) = unwrap_arbitrary(key) {
        return v;
    }
    if let Some(f) = parse_float(key) {
        return format_float(f / 100.0);
    }
    key.to_string()
}

/// isVarOnly reports whether v is exactly one var() call.
pub fn is_var_only(v: &str) -> bool {
    if !v.starts_with("var(") || !v.ends_with(')') {
        return false;
    }
    let b = v.as_bytes();
    let mut depth = 0i64;
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 && i != b.len() - 1 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

// tw_arb.go

fn is_math_func(name: &str) -> bool {
    matches!(
        name,
        "calc"
            | "min"
            | "max"
            | "clamp"
            | "mod"
            | "rem"
            | "round"
            | "abs"
            | "sign"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "atan2"
            | "pow"
            | "sqrt"
            | "hypot"
            | "log"
            | "exp"
    )
}

#[derive(Clone, Copy, Default)]
struct ArbFrame {
    math: bool,
    raw: bool,
}

/// normalizeArbitrary applies Tailwind v4's arbitrary value rules.
pub fn normalize_arbitrary(s: &str) -> String {
    if !contains_any(s, "_+-*/,\\") {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len() + 8);
    let mut stack: Vec<ArbFrame> = Vec::new();
    let mut skip_space = false;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let top = stack.last().copied().unwrap_or_default();
        if top.raw {
            match c {
                b'(' => stack.push(ArbFrame {
                    raw: true,
                    math: false,
                }),
                b')' => {
                    stack.pop();
                }
                _ => {}
            }
            out.push(c);
            i += 1;
            continue;
        }
        if skip_space && (c == b' ' || c == b'_') {
            i += 1;
            continue;
        }
        skip_space = false;
        if c == b'\\' && i + 1 < b.len() && b[i + 1] == b'_' {
            out.push(b'_');
            i += 1;
        } else if c == b'\\' && i + 1 < b.len() {
            out.push(c);
            out.push(b[i + 1]);
            i += 1;
        } else if c == b'_' {
            out.push(b' ');
        } else if c == b'"' || c == b'\'' {
            out.push(c);
            let mut j = i + 1;
            while j < b.len() && b[j] != c {
                if b[j] == b'\\' && j + 1 < b.len() && b[j + 1] == b'_' {
                    out.push(b'_');
                    j += 1;
                } else if b[j] == b'\\' && j + 1 < b.len() {
                    out.push(b[j]);
                    out.push(b[j + 1]);
                    j += 1;
                } else if b[j] == b'_' {
                    out.push(b' ');
                } else {
                    out.push(b[j]);
                }
                j += 1;
            }
            if j < b.len() {
                out.push(c);
            }
            i = j;
        } else if c == b'(' {
            let name = to_lower(&String::from_utf8_lossy(ident_before(&out)));
            if name == "url" {
                stack.push(ArbFrame {
                    raw: true,
                    math: false,
                });
            } else if name.is_empty() && top.math {
                stack.push(ArbFrame {
                    math: true,
                    raw: false,
                });
            } else {
                stack.push(ArbFrame {
                    math: is_math_func(&name),
                    raw: false,
                });
            }
            out.push(c);
        } else if c == b')' {
            stack.pop();
            out.push(c);
        } else if top.math && (c == b'*' || c == b'/') {
            write_operator(&mut out, c);
            skip_space = true;
        } else if top.math && (c == b'+' || c == b'-') {
            if operand_ends(&out) {
                write_operator(&mut out, c);
                skip_space = true;
            } else {
                out.push(c);
            }
        } else if top.math && c == b',' {
            trim_trailing_space(&mut out);
            out.extend_from_slice(b", ");
            skip_space = true;
        } else {
            out.push(c);
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

fn write_operator(out: &mut Vec<u8>, op: u8) {
    trim_trailing_space(out);
    out.push(b' ');
    out.push(op);
    out.push(b' ');
}

fn trim_trailing_space(out: &mut Vec<u8>) {
    while out.last() == Some(&b' ') {
        out.pop();
    }
}

fn ident_before(s: &[u8]) -> &[u8] {
    let mut i = s.len();
    while i > 0 {
        let c = s[i - 1];
        if c.is_ascii_alphanumeric() || c == b'-' || c == b'_' {
            i -= 1;
            continue;
        }
        break;
    }
    &s[i..]
}

fn operand_ends(s: &[u8]) -> bool {
    let mut n = s.len();
    while n > 0 && s[n - 1] == b' ' {
        n -= 1;
    }
    let s = &s[..n];
    if s.is_empty() {
        return false;
    }
    let c = s[s.len() - 1];
    if c.is_ascii_digit() || c == b'.' || c == b'%' || c == b')' {
        return true;
    }
    if c.is_ascii_alphabetic() {
        let mut i = s.len();
        while i > 0 && s[i - 1].is_ascii_alphabetic() {
            i -= 1;
        }
        if i == 0 {
            return false;
        }
        let p = s[i - 1];
        return p.is_ascii_digit() || p == b'.' || p == b'%';
    }
    false
}

/// parenToBracket rewrites the v4 `name-(--x)` shorthand to brackets.
pub fn paren_to_bracket(cls: &str) -> String {
    if !cls.contains('(') || !cls.ends_with(')') {
        return cls.to_string();
    }
    let b = cls.as_bytes();
    let mut depth = 0;
    for i in 0..b.len() {
        match b[i] {
            b'[' => depth += 1,
            b']' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            b'(' => {
                if depth > 0 {
                    continue;
                }
                if i == 0 || (b[i - 1] != b'-' && b[i - 1] != b'/') {
                    return cls.to_string();
                }
                let mut inner = &cls[i + 1..cls.len() - 1];
                let mut typ = "";
                if let Some(j) = inner.find(':')
                    && j > 0
                {
                    typ = &inner[..j];
                    inner = &inner[j + 1..];
                }
                if !inner.starts_with("--") || contains_any(inner, "[]") {
                    return cls.to_string();
                }
                let mut typ = typ.to_string();
                if typ == "family-name" {
                    typ = "family".into();
                }
                if !typ.is_empty() {
                    typ.push(':');
                }
                return format!("{}[{typ}var({inner})]", &cls[..i]);
            }
            _ => {}
        }
    }
    cls.to_string()
}

/// plainNumber reports whether s is an unsigned decimal such as 4 or 0.5.
pub fn plain_number(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || b[0] == b'.' || b[b.len() - 1] == b'.' {
        return false;
    }
    let mut dots = 0;
    for &c in b {
        if c.is_ascii_digit() {
        } else if c == b'.' {
            dots += 1;
        } else {
            return false;
        }
    }
    dots <= 1
}

/// formatNum formats a float without trailing zeros or float noise.
pub fn format_num(f: f64) -> String {
    let sign = if f < 0.0 { -1.0 } else { 1.0 };
    let f = super::gostr::f64_to_i64(f * 1e6 + sign * 0.5) as f64 / 1e6;
    format_float(f)
}

/// spacingMultiple resolves a numeric spacing key to a multiple of the unit.
pub fn spacing_multiple(key: &str, theme: &TailwindTheme) -> Option<String> {
    if !plain_number(key) {
        return None;
    }
    let f = parse_float(key)?;
    if f == 0.0 {
        return Some("0".into());
    }
    if theme.live_vars.contains("spacing") {
        return Some(format!("calc(var(--spacing) * {key})"));
    }
    let mut unit = theme.spacing_unit.trim();
    if unit.is_empty() {
        unit = "0.25rem";
    }
    let ub = unit.as_bytes();
    let mut i = 0;
    while i < ub.len() && (ub[i].is_ascii_digit() || ub[i] == b'.') {
        i += 1;
    }
    if i > 0
        && plain_number(&unit[..i])
        && is_unit_suffix(&unit[i..])
        && let Some(n) = parse_float(&unit[..i])
    {
        return Some(format_num(f * n) + &unit[i..]);
    }
    Some(format!("calc({unit} * {key})"))
}

fn is_unit_suffix(s: &str) -> bool {
    s.bytes().all(|c| c.is_ascii_lowercase() || c == b'%')
}

/// negateLength negates a CSS length.
pub fn negate_length(v: &str) -> String {
    let v = v.trim();
    if v.is_empty() || v == "0" || v == "auto" {
        return v.to_string();
    }
    if v.starts_with('-') && !v.starts_with("--") && !contains_any(v, "( ") {
        return v[1..].to_string();
    }
    let c = v.as_bytes()[0];
    if c.is_ascii_digit() || c == b'.' {
        if !contains_any(v, "( ,") {
            return format!("-{v}");
        }
    } else if let Some(rest) = v.strip_prefix("calc(var(--spacing) * ")
        && !v.contains("-1)")
    {
        return format!("calc(var(--spacing) * -{rest}");
    }
    format!("calc({v} * -1)")
}

// tw_color.go

/// splitColorModifier splits "blue-500/50" into ("blue-500", "50").
pub fn split_color_modifier(v: &str) -> (&str, &str) {
    let b = v.as_bytes();
    let mut depth = 0;
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'[' => depth += 1,
            b']' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            b'/' => {
                if depth == 0 {
                    return (&v[..i], &v[i + 1..]);
                }
            }
            _ => {}
        }
    }
    (v, "")
}

/// resolveAlpha.
pub fn resolve_alpha(a: &str) -> Option<String> {
    if a.is_empty() {
        return None;
    }
    if a.starts_with('[') && a.ends_with(']') && a.len() >= 2 {
        return Some(a[1..a.len() - 1].to_string());
    }
    if let Some(n) = atoi(a)
        && (0..=100).contains(&n)
    {
        return Some(format_float(n as f64 / 100.0));
    }
    None
}

/// colorValue looks a color key up in the theme.
pub fn color_value(key: &str, alpha: &str, theme: &TailwindTheme) -> Option<String> {
    let resolved = |v: &str| -> Option<String> {
        let v = theme.theme_ref(&format!("color-{key}"), v);
        if let Some(a) = resolve_alpha(alpha) {
            return Some(with_alpha(&v, &a));
        }
        Some(v)
    };
    if let Some(v) = theme.bg_colors.get(key) {
        return resolved(v);
    }
    if let Some(i) = key.rfind('-')
        && i > 0
    {
        let (name, shade) = (&key[..i], &key[i + 1..]);
        if let Some(shades) = theme.colors.get(name)
            && let Some(hex) = shades.get(shade)
        {
            return resolved(hex);
        }
    }
    if let Some(shades) = theme.colors.get(key)
        && let Some(hex) = shades.get("DEFAULT")
    {
        return resolved(hex);
    }
    if let Some((inner, hint)) = arbitrary_value(key) {
        if !hint.is_empty() && hint != "color" {
            return None;
        }
        return resolved(&inner);
    }
    None
}

fn hex_byte(b: &[u8]) -> Option<u8> {
    let s = std::str::from_utf8(b).ok()?;
    if !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u8::from_str_radix(s, 16).ok()
}

/// withAlpha applies an alpha component to a color.
pub fn with_alpha(color: &str, alpha: &str) -> String {
    let mut hex: Vec<u8> = color.strip_prefix('#').unwrap_or(color).as_bytes().to_vec();
    if hex.len() == 3 {
        hex = vec![hex[0], hex[0], hex[1], hex[1], hex[2], hex[2]];
    }
    if color.starts_with('#')
        && hex.len() == 6
        && let (Some(r), Some(g), Some(b)) = (
            hex_byte(&hex[0..2]),
            hex_byte(&hex[2..4]),
            hex_byte(&hex[4..6]),
        )
    {
        return format!("rgb({r} {g} {b} / {alpha})");
    }
    let mut pct = alpha.to_string();
    if let Some(f) = parse_float(alpha) {
        pct = format_num(f * 100.0) + "%";
    }
    format!("color-mix(in oklab, {color} {pct}, transparent)")
}

/// negateValue.
pub fn negate_value(v: &str) -> String {
    if v.is_empty() {
        return String::new();
    }
    if let Some(r) = v.strip_prefix('-') {
        return r.to_string();
    }
    format!("-{v}")
}

// tw_datatype.go

const NUM: &str = r"[+-]?[0-9]*\.?[0-9]+(?:[eE][+-]?[0-9]+)?";
const SP: &str = r"[\t\n\f\r ]";

macro_rules! lazy_re {
    ($name:ident, $e:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new(&$e).unwrap());
    };
}

lazy_re!(TW_IS_NUMBER, format!("^{NUM}$"));
lazy_re!(TW_IS_PERCENTAGE, format!("^{NUM}%$"));
lazy_re!(TW_IS_FRACTION, format!("^{NUM}{SP}*/{SP}*{NUM}$"));
lazy_re!(
    TW_IS_LENGTH,
    format!(
        "^{NUM}(?:cm|mm|Q|in|pc|pt|px|em|ex|ch|cap|ic|rem|rex|rch|rcap|ric|lh|rlh|vw|vh|vmin|vmax|vb|vi|svw|svh|svi|svb|svmin|svmax|lvw|lvh|lvi|lvb|lvmin|lvmax|dvw|dvh|dvi|dvb|dvmin|dvmax|cqw|cqh|cqi|cqb|cqmin|cqmax)$"
    )
);
lazy_re!(TW_IS_ANGLE, format!("^{NUM}(?:deg|rad|grad|turn)$"));
lazy_re!(TW_IS_VECTOR, format!("^{NUM} +{NUM} +{NUM}$"));
lazy_re!(TW_SPACING_FN, r"(?i)^--spacing\(");
lazy_re!(
    TW_COLOR_FN,
    r"(?i)^(?:rgba?|hsla?|hwb|color|(?:ok)?(?:lab|lch)|light-dark|color-mix|--alpha)\("
);
lazy_re!(TW_URL, r"^url\(.*\)$");
lazy_re!(
    TW_GRADIENT,
    r"^(?:repeating-)?(?:conic|linear|radial)-gradient\("
);
lazy_re!(TW_IMAGE_FN, r"^(?:element|image|cross-fade|image-set)\(");
lazy_re!(TW_CANON_NUMBER, r"^(?:0|[1-9][0-9]*)(?:\.[0-9]*[1-9])?$");
lazy_re!(TW_CANON_INT, r"^(?:0|[1-9][0-9]*)$");

/// twCanonInt.
pub fn is_canon_int(s: &str) -> bool {
    TW_CANON_INT.is_match(s)
}

/// twCanonNumber.
pub fn is_canon_number(s: &str) -> bool {
    TW_CANON_NUMBER.is_match(s)
}

/// twDataTypes.
pub fn is_tw_data_type(t: &str) -> bool {
    matches!(
        t,
        "color"
            | "length"
            | "percentage"
            | "ratio"
            | "number"
            | "integer"
            | "url"
            | "position"
            | "bg-size"
            | "line-width"
            | "image"
            | "family-name"
            | "generic-name"
            | "absolute-size"
            | "relative-size"
            | "angle"
            | "vector"
            | "duration"
    )
}

const TW_MATH_FNS: &[&str] = &[
    "calc", "min", "max", "clamp", "mod", "rem", "sin", "cos", "tan", "asin", "acos", "atan",
    "atan2", "pow", "sqrt", "hypot", "log", "exp", "round",
];

fn tw_has_math_fn(v: &str) -> bool {
    if !v.contains('(') {
        return false;
    }
    TW_MATH_FNS.iter().any(|f| v.contains(&format!("{f}(")))
}

/// twInfer returns the first of types that v can be read as, or "".
pub fn tw_infer<'a>(v: &str, types: &[&'a str]) -> &'a str {
    for t in types {
        if infer_data_type(v, t) {
            return t;
        }
    }
    ""
}

/// inferDataType.
pub fn infer_data_type(v: &str, typ: &str) -> bool {
    if v.starts_with("var(") {
        return false;
    }
    tw_is_type(v, typ)
}

static TW_NAMED_COLORS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "transparent currentcolor aliceblue antiquewhite aqua aquamarine azure beige bisque
black blanchedalmond blue blueviolet brown burlywood cadetblue chartreuse chocolate coral cornflowerblue cornsilk
crimson cyan darkblue darkcyan darkgoldenrod darkgray darkgreen darkgrey darkkhaki darkmagenta darkolivegreen
darkorange darkorchid darkred darksalmon darkseagreen darkslateblue darkslategray darkslategrey darkturquoise
darkviolet deeppink deepskyblue dimgray dimgrey dodgerblue firebrick floralwhite forestgreen fuchsia gainsboro
ghostwhite gold goldenrod gray green greenyellow grey honeydew hotpink indianred indigo ivory khaki lavender
lavenderblush lawngreen lemonchiffon lightblue lightcoral lightcyan lightgoldenrodyellow lightgray lightgreen
lightgrey lightpink lightsalmon lightseagreen lightskyblue lightslategray lightslategrey lightsteelblue lightyellow
lime limegreen linen magenta maroon mediumaquamarine mediumblue mediumorchid mediumpurple mediumseagreen
mediumslateblue mediumspringgreen mediumturquoise mediumvioletred midnightblue mintcream mistyrose moccasin
navajowhite navy oldlace olive olivedrab orange orangered orchid palegoldenrod palegreen paleturquoise
palevioletred papayawhip peachpuff peru pink plum powderblue purple rebeccapurple red rosybrown royalblue
saddlebrown salmon sandybrown seagreen seashell sienna silver skyblue slateblue slategray slategrey snow
springgreen steelblue tan teal thistle tomato turquoise violet wheat white whitesmoke yellow yellowgreen
canvas canvastext linktext visitedtext activetext buttonface buttontext buttonborder field fieldtext highlight
highlighttext selecteditem selecteditemtext mark marktext graytext accentcolor accentcolortext"
        .split_whitespace()
        .collect()
});

fn tw_is_type(v: &str, typ: &str) -> bool {
    match typ {
        "color" => {
            v.starts_with('#')
                || TW_NAMED_COLORS.contains(to_lower(v).as_str())
                || TW_COLOR_FN.is_match(v)
        }
        "length" => TW_IS_LENGTH.is_match(v) || TW_SPACING_FN.is_match(v) || tw_has_math_fn(v),
        "percentage" => TW_IS_PERCENTAGE.is_match(v) || tw_has_math_fn(v),
        "ratio" => TW_IS_FRACTION.is_match(v) || tw_has_math_fn(v),
        "number" => TW_IS_NUMBER.is_match(v) || tw_has_math_fn(v),
        "integer" => TW_CANON_INT.is_match(v),
        "url" => TW_URL.is_match(v),
        "line-width" => top_level_split(v, b' ').iter().all(|part| {
            tw_is_type(part, "length")
                || tw_is_type(part, "number")
                || *part == "thin"
                || *part == "medium"
                || *part == "thick"
        }),
        "image" => {
            let mut n = 0;
            for part in top_level_split(v, b',') {
                if part.starts_with("var(") {
                } else if TW_URL.is_match(part)
                    || TW_GRADIENT.is_match(part)
                    || TW_IMAGE_FN.is_match(part)
                {
                    n += 1;
                } else {
                    return false;
                }
            }
            n > 0
        }
        "family-name" => {
            let mut n = 0;
            for part in top_level_split(v, b',') {
                if !part.is_empty() && part.as_bytes()[0].is_ascii_digit() {
                    return false;
                }
                if !part.starts_with("var(") {
                    n += 1;
                }
            }
            n > 0
        }
        "generic-name" => matches!(
            v,
            "serif"
                | "sans-serif"
                | "monospace"
                | "cursive"
                | "fantasy"
                | "system-ui"
                | "ui-serif"
                | "ui-sans-serif"
                | "ui-monospace"
                | "ui-rounded"
                | "math"
                | "emoji"
                | "fangsong"
        ),
        "absolute-size" => matches!(
            v,
            "xx-small"
                | "x-small"
                | "small"
                | "medium"
                | "large"
                | "x-large"
                | "xx-large"
                | "xxx-large"
        ),
        "relative-size" => v == "larger" || v == "smaller",
        "angle" => TW_IS_ANGLE.is_match(v),
        "vector" => TW_IS_VECTOR.is_match(v),
        "position" => {
            let mut n = 0;
            for part in top_level_split(v, b' ') {
                if matches!(part, "center" | "top" | "right" | "bottom" | "left") {
                    n += 1;
                } else if part.starts_with("var(") {
                } else if tw_is_type(part, "length") || tw_is_type(part, "percentage") {
                    n += 1;
                } else {
                    return false;
                }
            }
            n > 0
        }
        "bg-size" => {
            let mut n = 0;
            for part in top_level_split(v, b',') {
                if part == "cover" || part == "contain" {
                    n += 1;
                    continue;
                }
                let sizes = top_level_split(part, b' ');
                if sizes.len() != 1 && sizes.len() != 2 {
                    return false;
                }
                let ok = sizes.iter().all(|sz| {
                    *sz == "auto" || tw_is_type(sz, "length") || tw_is_type(sz, "percentage")
                });
                if ok {
                    n += 1;
                }
            }
            n > 0
        }
        _ => false,
    }
}

// Splitting helpers.

/// topLevelSplit splits s at sep outside of (), [] and quotes.
pub fn top_level_split(s: &str, sep: u8) -> Vec<&str> {
    let b = s.as_bytes();
    let mut parts = Vec::new();
    let mut depth = 0;
    let mut quote = 0u8;
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if quote != 0 {
            if c == b'\\' {
                i += 1;
            } else if c == quote {
                quote = 0;
            }
        } else if c == b'"' || c == b'\'' {
            quote = c;
        } else if c == b'(' || c == b'[' {
            depth += 1;
        } else if c == b')' || c == b']' {
            if depth > 0 {
                depth -= 1;
            }
        } else if c == sep && depth == 0 {
            parts.push(&s[start..i]);
            start = i + 1;
        }
        i += 1;
    }
    parts.push(&s[start.min(s.len())..]);
    parts
}

/// splitDecls splits a declaration block on top-level semicolons, keeping
/// nested {...} blocks whole.
pub fn split_decls(css: &str) -> Vec<&str> {
    let b = css.as_bytes();
    let mut parts = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    let mut quote = 0u8;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if quote != 0 {
            if c == b'\\' {
                i += 1;
            } else if c == quote {
                quote = 0;
            }
        } else if c == b'"' || c == b'\'' {
            quote = c;
        } else if c == b'(' || c == b'[' || c == b'{' {
            depth += 1;
        } else if c == b')' || c == b']' || c == b'}' {
            if depth > 0 {
                depth -= 1;
            }
        } else if c == b';' && depth == 0 {
            parts.push(&css[start..i]);
            start = i + 1;
        }
        i += 1;
    }
    parts.push(&css[start.min(css.len())..]);
    parts
}

/// nestedAtRule splits `@media (...){inner}` into its prelude and inner.
pub fn nested_at_rule(decl: &str) -> Option<(&str, &str)> {
    let decl = decl.trim();
    if !decl.starts_with('@') || !decl.ends_with('}') {
        return None;
    }
    let i = decl.find('{')?;
    Some((decl[..i].trim(), &decl[i + 1..decl.len() - 1]))
}

/// decodeArbitrary turns `_` into a space; `\_` is a literal underscore.
pub fn decode_arbitrary(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() && b[i + 1] == b'_' {
            out.push(b'_');
            i += 1;
        } else if b[i] == b'_' {
            out.push(b' ');
        } else {
            out.push(b[i]);
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_default()
}

/// skipString (JS) returns the index just past the string literal at i.
pub fn skip_string(s: &str, i: usize) -> usize {
    let b = s.as_bytes();
    let q = b[i];
    let mut i = i + 1;
    while i < b.len() && b[i] != q {
        if b[i] == b'\\' {
            i += 1;
        }
        i += 1;
    }
    if i < b.len() {
        i += 1;
    }
    i
}

/// splitTopLevelCommas splits a list body on commas outside strings/groups.
pub fn split_top_level_commas(body: &str) -> Vec<String> {
    let b = body.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0i64;
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' | b'`' => {
                i = skip_string(body, i);
                continue;
            }
            b'{' | b'[' | b'(' => depth += 1,
            b'}' | b']' | b')' => depth -= 1,
            b',' => {
                if depth == 0 {
                    let t = body[start..i].trim();
                    if !t.is_empty() {
                        out.push(t.to_string());
                    }
                    start = i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    if start <= body.len() {
        let t = body[start..].trim();
        if !t.is_empty() {
            out.push(t.to_string());
        }
    }
    out
}

// tw_escape.go

/// EscapeClass converts a class name into a CSS-selector-safe identifier
/// (CSSOM `CSS.escape`).
pub fn escape_class(s: &str) -> String {
    let mut b = String::with_capacity(s.len() + 8);
    let first = s.as_bytes().first().copied();
    for (i, r) in s.char_indices() {
        let u = r as u32;
        if u == 0 {
            b.push('\u{FFFD}');
        } else if (1..=0x1f).contains(&u) || u == 0x7f {
            write_hex_escape(&mut b, u);
        } else if i == 0 && r.is_ascii_digit() {
            write_hex_escape(&mut b, u);
        } else if i == 1 && first == Some(b'-') && r.is_ascii_digit() {
            write_hex_escape(&mut b, u);
        } else if i == 0 && r == '-' && s.len() == 1 {
            b.push_str("\\-");
        } else if u >= 0x80 || r == '-' || r == '_' || r.is_ascii_alphanumeric() {
            b.push(r);
        } else {
            b.push('\\');
            b.push(r);
        }
    }
    b
}

fn write_hex_escape(b: &mut String, u: u32) {
    let _ = write!(b, "\\{u:x} ");
}

// tw_guard.go

/// unsafeRuleReason reports why rule text could break the stylesheet.
pub fn unsafe_rule_reason(text: &str) -> String {
    let t = text.as_bytes();
    let mut stack: Vec<u8> = Vec::with_capacity(24);
    let mut seg_start = 0;
    let mut saw_colon = false;
    let mut i = 0;
    while i < t.len() {
        let c = t[i];
        match c {
            b'\\' => i += 1,
            b'"' | b'\'' => {
                let mut j = i + 1;
                while j < t.len() && t[j] != c {
                    match t[j] {
                        b'\\' => j += 1,
                        b'\n' => return "unterminated string".into(),
                        _ => {}
                    }
                    j += 1;
                }
                if j >= t.len() {
                    return "unterminated string".into();
                }
                i = j;
            }
            b'/' => {
                if i + 1 < t.len() && t[i + 1] == b'*' {
                    match index_from(t, b"*/", i + 2) {
                        None => return "unterminated comment".into(),
                        Some(end) => i = end + 1,
                    }
                }
            }
            b'(' | b'[' | b'{' => {
                if c == b'(' && is_url_open(t, i) {
                    let mut j = i + 1;
                    while j < t.len() && t[j] != b')' {
                        if t[j] == b'\\' {
                            j += 1;
                        }
                        j += 1;
                    }
                    if j >= t.len() {
                        return "unbalanced (".into();
                    }
                    i = j + 1;
                    continue;
                }
                stack.push(c);
                if c == b'{' {
                    seg_start = i + 1;
                    saw_colon = false;
                }
            }
            b')' | b']' | b'}' => {
                if stack.last() != Some(&closer_open(c)) {
                    return format!("unbalanced {}", c as char);
                }
                stack.pop();
                if c == b'}' {
                    if has_content(&t[seg_start..i]) && !saw_colon {
                        return "stray text before }".into();
                    }
                    seg_start = i + 1;
                    saw_colon = false;
                }
            }
            b':' => {
                if stack.last() == Some(&b'{') {
                    saw_colon = true;
                }
            }
            b';' => match stack.last() {
                None => {
                    if !has_content(&t[seg_start..i]) || t[first_content(t, seg_start)] != b'@' {
                        return "stray ;".into();
                    }
                    seg_start = i + 1;
                    saw_colon = false;
                }
                Some(b'{') => {
                    if !saw_colon {
                        return "stray ;".into();
                    }
                    seg_start = i + 1;
                    saw_colon = false;
                }
                Some(b'[') => return "stray ; inside [".into(),
                _ => {}
            },
            _ => {}
        }
        i += 1;
    }
    if let Some(&c) = stack.last() {
        return format!("unbalanced {}", c as char);
    }
    String::new()
}

fn is_url_open(s: &[u8], i: usize) -> bool {
    if i < 3 || !s[i - 3..i].eq_ignore_ascii_case(b"url") {
        return false;
    }
    let mut j = i + 1;
    while j < s.len() && (s[j] == b' ' || s[j] == b'\t' || s[j] == b'\n') {
        j += 1;
    }
    j < s.len() && s[j] != b'"' && s[j] != b'\''
}

fn closer_open(c: u8) -> u8 {
    match c {
        b')' => b'(',
        b']' => b'[',
        _ => b'{',
    }
}

fn index_from(s: &[u8], sub: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    while i + sub.len() <= s.len() {
        if &s[i..i + sub.len()] == sub {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn first_content(s: &[u8], from: usize) -> usize {
    for (i, &c) in s.iter().enumerate().skip(from) {
        if !matches!(c, b' ' | b'\n' | b'\t' | b'\r') {
            return i;
        }
    }
    s.len().saturating_sub(1)
}

fn has_content(s: &[u8]) -> bool {
    s.iter()
        .any(|&c| !matches!(c, b' ' | b'\n' | b'\t' | b'\r'))
}

// tw_sort.go

static TW_PROPERTY_INDEX: LazyLock<HashMap<&'static str, usize>> = LazyLock::new(|| {
    TW_PROPERTY_ORDER
        .iter()
        .enumerate()
        .map(|(i, p)| (*p, i))
        .collect()
});

/// ruleSortKey orders rules like Tailwind v4.
pub fn rule_sort_key(cls: &str, variant_ranks: &[String], css: &str) -> String {
    let mut uniq = HashSet::new();
    let mut ranks: Vec<&str> = Vec::new();
    for r in variant_ranks {
        if uniq.insert(r.as_str()) {
            ranks.push(r);
        }
    }
    ranks.sort_by(|a, b| b.cmp(a));
    let mut b = String::new();
    for r in ranks {
        b.push_str(r);
        b.push('\u{1}');
    }
    b.push('!');
    let (idx, count) = decl_props(css);
    for i in idx {
        let _ = write!(b, "{i:03}");
    }
    b.push_str("999");
    let _ = write!(b, "{:03}", 999 - count as i64);
    b.push_str(&natural_key(cls));
    b
}

fn decl_props(css: &str) -> (Vec<usize>, usize) {
    let mut seen = HashSet::new();
    let mut idx = Vec::new();
    let mut count = 0;
    for d in split_decls(css) {
        if nested_at_rule(d).is_some() || d.contains('{') {
            continue;
        }
        let Some((name, val)) = d.split_once(':') else {
            continue;
        };
        if val.trim().is_empty() {
            continue;
        }
        count += 1;
        if let Some(&i) = TW_PROPERTY_INDEX.get(name.trim())
            && seen.insert(i)
        {
            idx.push(i);
        }
    }
    idx.sort_unstable();
    (idx, count)
}

/// naturalKey pads digit runs so a byte comparison orders numbers.
pub fn natural_key(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len() + 20);
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let mut j = i;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        let mut run = &b[i..j];
        while run.first() == Some(&b'0') {
            run = &run[1..];
        }
        out.extend(std::iter::repeat_n(b'0', 20usize.saturating_sub(run.len())));
        out.extend_from_slice(run);
        i = j;
    }
    String::from_utf8(out).unwrap_or_default()
}

/// strings.EqualFold against a keyword list.
pub fn eq_fold_any(v: &str, list: &[&str]) -> bool {
    list.iter().any(|b| eq_fold(v, b))
}
