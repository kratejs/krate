//! Go tw_v4_color.go: borders, outlines, rings, shadows, gradients, divide
//! and space utilities.

use std::sync::LazyLock;

use regex::Regex;

use super::gostr::{atoi, format_float, parse_float, to_lower};
use super::legacy::spacing_value;
use super::theme::TailwindTheme;
use super::util::{
    arb_color, arb_type, arbitrary_value, color_value, is_arbitrary, is_digits, is_var_only,
    looks_like_color, negate_length, plain_number, resolve_alpha, split_color_modifier,
    unwrap_arbitrary, with_alpha,
};

const SHADOW_COMPOSE: &str = "box-shadow: var(--tw-inset-shadow), var(--tw-inset-ring-shadow), var(--tw-ring-offset-shadow), var(--tw-ring-shadow), var(--tw-shadow);";
const GRADIENT_STOPS: &str = "var(--tw-gradient-via-stops, var(--tw-gradient-position), var(--tw-gradient-from) var(--tw-gradient-from-position), var(--tw-gradient-to) var(--tw-gradient-to-position))";
const VIA_STOPS: &str = "var(--tw-gradient-position), var(--tw-gradient-from) var(--tw-gradient-from-position), var(--tw-gradient-via) var(--tw-gradient-via-position), var(--tw-gradient-to) var(--tw-gradient-to-position)";

/// colorOf resolves a color utility key such as "red-500/50".
pub fn color_of(key: &str, theme: &TailwindTheme) -> Option<String> {
    let (base, m) = split_color_modifier(key);
    if let Some((inner, hint)) = arbitrary_value(base) {
        if !hint.is_empty() && hint != "color" {
            return None;
        }
        if hint.is_empty() && !is_var_only(&inner) && !looks_like_color(&inner) {
            return None;
        }
        if !m.is_empty() {
            let a = resolve_alpha(m)?;
            return Some(with_alpha(&inner, &a));
        }
        return Some(inner);
    }
    color_value(base, m, theme)
}

fn is_border_style(s: &str) -> bool {
    matches!(
        s,
        "solid" | "dashed" | "dotted" | "double" | "hidden" | "none"
    )
}

fn border_side(s: &str) -> Option<&'static str> {
    Some(match s {
        "t" => "top",
        "r" => "right",
        "b" => "bottom",
        "l" => "left",
        "x" => "inline",
        "y" => "block",
        "s" => "inline-start",
        "e" => "inline-end",
        "bs" => "block-start",
        "be" => "block-end",
        _ => return None,
    })
}

/// borderUtility resolves border width, color and style utilities.
pub fn border_utility(cls: &str, theme: &TailwindTheme) -> Option<String> {
    let rest = cls.strip_prefix("border")?;
    if rest.is_empty() {
        return Some("border-style: var(--tw-border-style); border-width: 1px;".into());
    }
    if !rest.starts_with('-') {
        return None;
    }
    let mut rest = &rest[1..];
    if is_border_style(rest) {
        return Some(format!("--tw-border-style: {rest}; border-style: {rest};"));
    }
    let mut side = "";
    let mut side_prop = "";
    let (head, tail, has_tail) = match rest.split_once('-') {
        Some((h, t)) => (h, t, true),
        None => (rest, "", false),
    };
    if let Some(p) = border_side(head) {
        side = head;
        side_prop = p;
        rest = if has_tail { tail } else { "" };
    }
    let prefix = if side_prop.is_empty() {
        "border".to_string()
    } else {
        format!("border-{side_prop}")
    };
    let width = |w: &str| format!("{prefix}-style: var(--tw-border-style); {prefix}-width: {w};");
    if side.is_empty() && (rest == "collapse" || rest == "separate" || rest.starts_with("spacing"))
    {
        return None;
    }
    if rest.is_empty() {
        return Some(width("1px"));
    }
    if is_digits(rest) {
        return Some(width(&format!("{rest}px")));
    }
    if !side.is_empty() && is_border_style(rest) {
        return None;
    }
    let mut c = color_of(rest, theme);
    let (base, m) = split_color_modifier(rest);
    if is_arbitrary(base) {
        let (v, typ) = arb_type(base, &["color", "line-width", "length"]).unwrap_or_default();
        if typ == "line-width" || typ == "length" {
            if !m.is_empty() {
                return None;
            }
            return Some(width(&v));
        }
        c = arb_color(rest);
    }
    c.map(|c| format!("{prefix}-color: {c};"))
}

/// outlineUtility resolves outline width, style, color and offset.
pub fn outline_utility(cls: &str, neg: bool, theme: &TailwindTheme) -> Option<String> {
    if cls == "outline" && !neg {
        return Some("outline-style: var(--tw-outline-style); outline-width: 1px;".into());
    }
    let rest = cls.strip_prefix("outline-")?;
    if let Some(off) = rest.strip_prefix("offset-") {
        let mut v = if is_digits(off) {
            format!("{off}px")
        } else if let Some(inner) = unwrap_arbitrary(off) {
            inner
        } else {
            return None;
        };
        if neg {
            v = negate_length(&v);
        }
        return Some(format!("outline-offset: {v};"));
    }
    if neg {
        return None;
    }
    match rest {
        "solid" | "dashed" | "dotted" | "double" => {
            return Some(format!(
                "--tw-outline-style: {rest}; outline-style: {rest};"
            ));
        }
        "none" => return Some("--tw-outline-style: none; outline-style: none;".into()),
        "hidden" => {
            return Some("--tw-outline-style: none; outline-style: none; @media (forced-colors: active){outline: 2px solid transparent; outline-offset: 2px;}".into());
        }
        _ => {}
    }
    if is_digits(rest) {
        return Some(format!(
            "outline-style: var(--tw-outline-style); outline-width: {rest}px;"
        ));
    }
    let (base, m) = split_color_modifier(rest);
    if is_arbitrary(base) {
        let (v, typ) =
            arb_type(base, &["color", "length", "number", "percentage"]).unwrap_or_default();
        if matches!(typ.as_str(), "length" | "number" | "percentage") {
            if !m.is_empty() {
                return None;
            }
            return Some(format!(
                "outline-style: var(--tw-outline-style); outline-width: {v};"
            ));
        }
        let c = arb_color(rest)?;
        return Some(format!("outline-color: {c};"));
    }
    color_of(rest, theme).map(|c| format!("outline-color: {c};"))
}

/// ringUtility resolves ring-*, inset-ring-* and ring-offset-*.
pub fn ring_utility(cls: &str, theme: &TailwindTheme) -> Option<String> {
    if cls == "ring" || (cls.starts_with("ring-") && !cls.starts_with("ring-offset-")) {
        let rest = cls.strip_prefix("ring").unwrap_or(cls);
        let rest = rest.strip_prefix('-').unwrap_or(rest);
        let mut w = String::new();
        if rest.is_empty() {
            w = "1px".into();
        } else if rest == "inset" {
            return Some("--tw-ring-inset: inset;".into());
        } else if is_digits(rest) {
            w = format!("{rest}px");
        } else if let Some(lw) = ring_arb_width(rest) {
            w = lw;
        }
        if !w.is_empty() {
            return Some(format!(
                "--tw-ring-shadow: var(--tw-ring-inset,) 0 0 0 calc({w} + var(--tw-ring-offset-width)) var(--tw-ring-color, currentcolor); {SHADOW_COMPOSE}"
            ));
        }
        return ring_color(rest, theme).map(|c| format!("--tw-ring-color: {c};"));
    }
    if let Some(rest) = cls.strip_prefix("ring-offset-") {
        let mut w = String::new();
        if is_digits(rest) {
            w = format!("{rest}px");
        } else if let Some(lw) = ring_arb_width(rest) {
            w = lw;
        }
        if !w.is_empty() {
            return Some(format!(
                "--tw-ring-offset-width: {w}; --tw-ring-offset-shadow: var(--tw-ring-inset,) 0 0 0 var(--tw-ring-offset-width) var(--tw-ring-offset-color);"
            ));
        }
        return ring_color(rest, theme).map(|c| format!("--tw-ring-offset-color: {c};"));
    }
    if cls == "inset-ring" || cls.starts_with("inset-ring-") {
        let rest = cls.strip_prefix("inset-ring").unwrap_or(cls);
        let rest = rest.strip_prefix('-').unwrap_or(rest);
        let mut w = String::new();
        if rest.is_empty() {
            w = "1px".into();
        } else if is_digits(rest) {
            w = format!("{rest}px");
        } else if let Some(lw) = ring_arb_width(rest) {
            w = lw;
        }
        if !w.is_empty() {
            return Some(format!(
                "--tw-inset-ring-shadow: inset 0 0 0 {w} var(--tw-inset-ring-color, currentcolor); {SHADOW_COMPOSE}"
            ));
        }
        if let Some(c) = ring_color(rest, theme) {
            return Some(format!("--tw-inset-ring-color: {c};"));
        }
    }
    None
}

fn ring_arb_width(key: &str) -> Option<String> {
    match arb_type(key, &["color", "length"]) {
        Some((v, t)) if t == "length" => Some(v),
        _ => None,
    }
}

fn ring_color(key: &str, theme: &TailwindTheme) -> Option<String> {
    let (base, _) = split_color_modifier(key);
    if is_arbitrary(base) {
        if ring_arb_width(base).is_some() {
            return None;
        }
        return arb_color(key);
    }
    color_of(key, theme)
}

static SHADOW_TOKEN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"rgba?\([^)]*\)|hsla?\([^)]*\)|oklch\([^)]*\)|oklab\([^)]*\)|#[0-9a-fA-F]{3,8}(?-u:\b)",
    )
    .unwrap()
});

/// colorizeShadow wraps each color in a shadow value with var(colorVar, c).
pub fn colorize_shadow(val: &str, color_var: &str) -> String {
    let val = colorize_named(val, color_var);
    SHADOW_TOKEN_RE
        .replace_all(&val, |c: &regex::Captures<'_>| {
            format!("var({color_var}, {})", &c[0])
        })
        .into_owned()
}

/// boxShadowScale.
pub const BOX_SHADOW_SCALE: &[(&str, &str)] = &[
    ("2xs", "0 1px rgb(0 0 0 / 0.05)"),
    ("xs", "0 1px 2px 0 rgb(0 0 0 / 0.05)"),
    (
        "sm",
        "0 1px 3px 0 rgb(0 0 0 / 0.1), 0 1px 2px -1px rgb(0 0 0 / 0.1)",
    ),
    (
        "",
        "0 1px 3px 0 rgb(0 0 0 / 0.1), 0 1px 2px -1px rgb(0 0 0 / 0.1)",
    ),
    (
        "md",
        "0 4px 6px -1px rgb(0 0 0 / 0.1), 0 2px 4px -2px rgb(0 0 0 / 0.1)",
    ),
    (
        "lg",
        "0 10px 15px -3px rgb(0 0 0 / 0.1), 0 4px 6px -4px rgb(0 0 0 / 0.1)",
    ),
    (
        "xl",
        "0 20px 25px -5px rgb(0 0 0 / 0.1), 0 8px 10px -6px rgb(0 0 0 / 0.1)",
    ),
    ("2xl", "0 25px 50px -12px rgb(0 0 0 / 0.25)"),
    ("inner", "inset 0 2px 4px 0 rgb(0 0 0 / 0.05)"),
];

const INSET_SHADOW_SCALE: &[(&str, &str)] = &[
    ("2xs", "inset 0 1px rgb(0 0 0 / 0.05)"),
    ("xs", "inset 0 1px 1px rgb(0 0 0 / 0.05)"),
    ("sm", "inset 0 2px 4px rgb(0 0 0 / 0.05)"),
    ("", "inset 0 2px 4px rgb(0 0 0 / 0.05)"),
];

const TEXT_SHADOW_SCALE: &[(&str, &str)] = &[
    ("2xs", "0px 1px 0px rgb(0 0 0 / 0.15)"),
    ("xs", "0px 1px 1px rgb(0 0 0 / 0.2)"),
    (
        "sm",
        "0px 1px 0px rgb(0 0 0 / 0.075), 0px 1px 1px rgb(0 0 0 / 0.075), 0px 2px 2px rgb(0 0 0 / 0.075)",
    ),
    (
        "md",
        "0px 1px 1px rgb(0 0 0 / 0.1), 0px 1px 2px rgb(0 0 0 / 0.1), 0px 2px 4px rgb(0 0 0 / 0.1)",
    ),
    (
        "lg",
        "0px 1px 2px rgb(0 0 0 / 0.1), 0px 3px 2px rgb(0 0 0 / 0.1), 0px 4px 8px rgb(0 0 0 / 0.1)",
    ),
];

const DROP_SHADOW_SCALE: &[(&str, &str)] = &[
    ("xs", "drop-shadow(0 1px 1px rgb(0 0 0 / 0.05))"),
    ("sm", "drop-shadow(0 1px 2px rgb(0 0 0 / 0.15))"),
    (
        "",
        "drop-shadow(0 1px 2px rgb(0 0 0 / 0.1)) drop-shadow(0 1px 1px rgb(0 0 0 / 0.06))",
    ),
    ("md", "drop-shadow(0 3px 3px rgb(0 0 0 / 0.12))"),
    ("lg", "drop-shadow(0 4px 4px rgb(0 0 0 / 0.15))"),
    ("xl", "drop-shadow(0 9px 7px rgb(0 0 0 / 0.1))"),
    ("2xl", "drop-shadow(0 25px 25px rgb(0 0 0 / 0.15))"),
];

/// filterCompose.
pub const FILTER_COMPOSE: &str = "var(--tw-blur,) var(--tw-brightness,) var(--tw-contrast,) var(--tw-grayscale,) var(--tw-hue-rotate,) var(--tw-invert,) var(--tw-saturate,) var(--tw-sepia,) var(--tw-drop-shadow,)";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fam {
    Inset,
    Text,
    Drop,
    Box,
}

struct ShadowFamily {
    fam: Fam,
    root: &'static str,
    color_v: &'static str,
    alpha_v: &'static str,
    scale: &'static [(&'static str, &'static str)],
    apply: String,
    none: &'static str,
}

impl ShadowFamily {
    fn value(&self, v: &str) -> String {
        match self.fam {
            Fam::Inset => format!("--tw-inset-shadow: {v};"),
            Fam::Text => format!("text-shadow: {v};"),
            Fam::Drop => format!("--tw-drop-shadow-size: {v};"),
            Fam::Box => format!("--tw-shadow: {v};"),
        }
    }

    fn emit(&self, shadow: &str) -> String {
        format!("{} {}", self.value(shadow), self.apply)
            .trim()
            .to_string()
    }

    fn theme_map<'a>(&self, theme: &'a TailwindTheme) -> Option<&'a super::gostr::StrMap> {
        if self.fam == Fam::Box {
            Some(&theme.shadows)
        } else {
            None
        }
    }

    fn scale_get(&self, k: &str) -> Option<&'static str> {
        self.scale.iter().find(|(n, _)| *n == k).map(|(_, v)| *v)
    }

    fn has_size(&self, key: &str, theme: &TailwindTheme) -> bool {
        if let Some(m) = self.theme_map(theme)
            && m.contains_key(key)
        {
            return true;
        }
        self.scale_get(key).is_some()
    }

    fn is_arbitrary_shadow(&self, key: &str) -> bool {
        let Some((inner, hint)) = arbitrary_value(key) else {
            return false;
        };
        if hint == "color" || is_var_only(&inner) {
            return false;
        }
        !hint.is_empty() || !looks_like_color(&inner)
    }

    fn color_decl(&self, color: &str) -> String {
        let mut out = format!("{}: {color};", self.color_v);
        if self.root == "drop-shadow" {
            out.push_str(" --tw-drop-shadow: var(--tw-drop-shadow-size);");
        }
        if color != "inherit" {
            out.push_str(&format!(
                " @supports (color: color-mix(in lab, red, red)){{{}: color-mix(in oklab, {color} var({}), transparent);}}",
                self.color_v, self.alpha_v
            ));
        }
        out
    }
}

static SHADOW_FAMILIES: LazyLock<Vec<ShadowFamily>> = LazyLock::new(|| {
    vec![
        ShadowFamily {
            fam: Fam::Inset,
            root: "inset-shadow",
            color_v: "--tw-inset-shadow-color",
            alpha_v: "--tw-inset-shadow-alpha",
            scale: INSET_SHADOW_SCALE,
            apply: SHADOW_COMPOSE.into(),
            none: "inset 0 0 #0000",
        },
        ShadowFamily {
            fam: Fam::Text,
            root: "text-shadow",
            color_v: "--tw-text-shadow-color",
            alpha_v: "--tw-text-shadow-alpha",
            scale: TEXT_SHADOW_SCALE,
            apply: String::new(),
            none: "none",
        },
        ShadowFamily {
            fam: Fam::Drop,
            root: "drop-shadow",
            color_v: "--tw-drop-shadow-color",
            alpha_v: "--tw-drop-shadow-alpha",
            scale: DROP_SHADOW_SCALE,
            apply: format!(
                "--tw-drop-shadow: var(--tw-drop-shadow-size); filter: {FILTER_COMPOSE};"
            ),
            none: "",
        },
        ShadowFamily {
            fam: Fam::Box,
            root: "shadow",
            color_v: "--tw-shadow-color",
            alpha_v: "--tw-shadow-alpha",
            scale: BOX_SHADOW_SCALE,
            apply: SHADOW_COMPOSE.into(),
            none: "0 0 #0000",
        },
    ]
});

/// shadowUtility resolves shadow, inset-shadow, text-shadow and drop-shadow.
pub fn shadow_utility(cls: &str, theme: &TailwindTheme) -> Option<String> {
    for f in SHADOW_FAMILIES.iter() {
        let mut key: &str;
        if cls == f.root {
            key = "";
        } else if let Some(k) = cls.strip_prefix(f.root).and_then(|r| r.strip_prefix('-'))
            && !k.is_empty()
        {
            key = k;
        } else {
            continue;
        }
        let mut alpha = String::new();
        let mut alpha_var = false;
        let (b, m) = split_color_modifier(key);
        if !m.is_empty() && b != key && (f.has_size(b, theme) || f.is_arbitrary_shadow(b)) {
            let (a, is_var) = shadow_alpha(m)?;
            alpha = a;
            alpha_var = is_var;
            key = b;
        }
        let sized = |v: &str| -> String {
            if alpha.is_empty() {
                return f.emit(v);
            }
            let decl = format!("{}: {alpha}; ", f.alpha_v);
            if alpha_var {
                return format!(
                    "{decl}{} @supports (color: lab(from red l a b)){{{}}}",
                    f.emit(v),
                    f.value(&apply_shadow_alpha(v, f.color_v, &alpha))
                );
            }
            format!(
                "{decl}{}",
                f.emit(&apply_shadow_alpha(v, f.color_v, &alpha))
            )
        };
        if key == "none" {
            if f.root == "drop-shadow" {
                return Some(format!(
                    "--tw-drop-shadow: initial; filter: {FILTER_COMPOSE};"
                ));
            }
            return Some(format!("{} {}", f.value(f.none), f.apply));
        }
        let scaled = |v: &str| -> String {
            if f.root == "drop-shadow" && alpha.is_empty() {
                return format!(
                    "{} --tw-drop-shadow: {v}; filter: {FILTER_COMPOSE};",
                    f.value(&colorize_shadow(v, f.color_v))
                );
            }
            sized(&colorize_shadow(v, f.color_v))
        };
        if let Some(tm) = f.theme_map(theme)
            && let Some(v) = tm.get(key)
        {
            if v == "none" {
                return Some(format!("{} {}", f.value(f.none), f.apply));
            }
            return Some(scaled(v));
        }
        if let Some(v) = f.scale_get(key) {
            return Some(scaled(v));
        }
        if key.is_empty() {
            return None;
        }
        if let Some((inner, hint)) = arbitrary_value(key) {
            if hint == "color"
                || (hint.is_empty() && looks_like_color(&inner) && !is_var_only(&inner))
            {
                return Some(f.color_decl(&inner));
            }
            let mut val = inner;
            if f.root == "inset-shadow" && !val.starts_with("inset") && !is_var_only(&val) {
                val = format!("inset {val}");
            }
            if f.root == "drop-shadow" {
                return Some(sized(&format!(
                    "drop-shadow({})",
                    colorize_shadow(&val, f.color_v)
                )));
            }
            if is_var_only(&val) {
                return Some(sized(&val));
            }
            return Some(sized(&colorize_shadow(&val, f.color_v)));
        }
        if let Some(c) = color_of(key, theme) {
            return Some(f.color_decl(&c));
        }
        return None;
    }
    None
}

fn shadow_alpha(m: &str) -> Option<(String, bool)> {
    if m.starts_with('[') && m.ends_with(']') && m.len() >= 2 {
        let inner = &m[1..m.len() - 1];
        if is_var_only(inner) {
            return Some((inner.to_string(), true));
        }
        if let Some(p) = inner.strip_suffix('%') {
            if parse_float(p).is_some() {
                return Some((inner.to_string(), false));
            }
            return None;
        }
        let f = parse_float(inner)?;
        if !(0.0..=1.0).contains(&f) {
            return None;
        }
        return Some((format_float(f * 100.0) + "%", false));
    }
    let n = atoi(m)?;
    if !(0..=100).contains(&n) {
        return None;
    }
    Some((format!("{n}%"), false))
}

fn apply_shadow_alpha(val: &str, color_var: &str, alpha: &str) -> String {
    let marker = format!("var({color_var},");
    let mut b = String::new();
    let mut val = val;
    loop {
        let Some(i) = val.find(&marker) else {
            b.push_str(val);
            return b;
        };
        let vb = val.as_bytes();
        let mut depth = 0;
        let mut end = None;
        let mut j = i;
        while j < vb.len() && end.is_none() {
            match vb[j] {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(j);
                    }
                }
                _ => {}
            }
            j += 1;
        }
        let Some(end) = end else {
            b.push_str(val);
            return b;
        };
        let fallback = val[i + marker.len()..end].trim();
        b.push_str(&val[..i]);
        b.push_str(&format!(
            "var({color_var}, oklab(from {fallback} l a b / {alpha}))"
        ));
        val = &val[end + 1..];
    }
}

fn gradient_interp(m: &str) -> Option<String> {
    match m {
        "" => Some("oklab".into()),
        "srgb" | "hsl" | "hwb" | "lab" | "lch" | "oklab" | "oklch" => Some(m.into()),
        "longer" | "shorter" | "increasing" | "decreasing" => Some(format!("oklch {m} hue")),
        _ => None,
    }
}

fn gradient_image(f: &str, position: &str, interp: &str) -> String {
    format!(
        "--tw-gradient-position: {position} in {interp}; background-image: {f}-gradient(var(--tw-gradient-stops));"
    )
}

fn linear_gradient_image(position: &str, interp: &str) -> String {
    format!(
        "--tw-gradient-position: {position}; background-image: linear-gradient(var(--tw-gradient-stops)); @supports (background-image: linear-gradient(in lab, red, red)){{--tw-gradient-position: {position} in {interp};}}"
    )
}

fn linear_direction(k: &str) -> Option<&'static str> {
    Some(match k {
        "to-t" => "to top",
        "to-tr" => "to top right",
        "to-r" => "to right",
        "to-br" => "to bottom right",
        "to-b" => "to bottom",
        "to-bl" => "to bottom left",
        "to-l" => "to left",
        "to-tl" => "to top left",
        _ => return None,
    })
}

/// backgroundGradientUtility.
pub fn background_gradient_utility(cls: &str, neg: bool) -> Option<String> {
    let key = cls.strip_prefix("bg-")?;
    let (kind, rest) = if let Some(r) = key.strip_prefix("linear-") {
        ("linear", r)
    } else if key.starts_with("gradient-to-") {
        ("linear", &key["gradient-".len()..])
    } else if key == "radial" || key.starts_with("radial-") || key.starts_with("radial/") {
        let r = &key["radial".len()..];
        ("radial", r.strip_prefix('-').unwrap_or(r))
    } else if key == "conic" || key.starts_with("conic-") || key.starts_with("conic/") {
        let r = &key["conic".len()..];
        ("conic", r.strip_prefix('-').unwrap_or(r))
    } else {
        return None;
    };
    let (mut base, mut m) = split_color_modifier(rest);
    if let Some(b) = base.strip_prefix('/') {
        m = b;
        base = "";
    }
    if let Some(inner) = unwrap_arbitrary(base) {
        if neg && kind != "conic" {
            return None;
        }
        return Some(format!(
            "--tw-gradient-position: {inner}; background-image: {kind}-gradient(var(--tw-gradient-stops,{inner}));"
        ));
    }
    let interp = gradient_interp(m)?;
    let image = |position: &str| -> String {
        if key.starts_with("linear-") {
            return linear_gradient_image(position, &interp);
        }
        gradient_image("linear", position, &interp)
    };
    match kind {
        "linear" => {
            if let Some(dir) = linear_direction(base)
                && !neg
            {
                return Some(image(dir));
            }
            if plain_number(base) {
                let mut ang = format!("{base}deg");
                if neg {
                    ang = format!("-{ang}");
                }
                return Some(image(&ang));
            }
        }
        "radial" => {
            if base.is_empty() && !neg {
                return Some(format!(
                    "--tw-gradient-position: in {interp}; background-image: radial-gradient(var(--tw-gradient-stops));"
                ));
            }
        }
        _ => {
            if neg && plain_number(base) {
                return Some(gradient_image(
                    "conic",
                    &format!("from -{base}deg"),
                    &interp,
                ));
            }
            if base.is_empty() && !neg {
                return Some(format!(
                    "--tw-gradient-position: in {interp}; background-image: conic-gradient(var(--tw-gradient-stops));"
                ));
            }
            if plain_number(base) {
                return Some(gradient_image("conic", &format!("from {base}deg"), &interp));
            }
        }
    }
    None
}

/// gradientStopUtility resolves from-*, via-* and to-*.
pub fn gradient_stop_utility(cls: &str, theme: &TailwindTheme) -> Option<String> {
    for root in ["from", "via", "to"] {
        let Some(key) = cls.strip_prefix(root).and_then(|r| r.strip_prefix('-')) else {
            continue;
        };
        if key.is_empty() {
            continue;
        }
        if let Some(p) = key.strip_suffix('%')
            && plain_number(p)
        {
            return Some(format!("--tw-gradient-{root}-position: {key};"));
        }
        let mut c = color_of(key, theme);
        let (base, m) = split_color_modifier(key);
        if is_arbitrary(base) {
            let (v, typ) = arb_type(base, &["color", "length", "percentage"]).unwrap_or_default();
            if typ == "length" || typ == "percentage" {
                if !m.is_empty() {
                    return None;
                }
                return Some(format!("--tw-gradient-{root}-position: {v};"));
            }
            c = arb_color(key);
        }
        let c = c?;
        return Some(match root {
            "from" => format!("--tw-gradient-from: {c}; --tw-gradient-stops: {GRADIENT_STOPS};"),
            "via" => format!(
                "--tw-gradient-via: {c}; --tw-gradient-via-stops: {VIA_STOPS}; --tw-gradient-stops: var(--tw-gradient-via-stops);"
            ),
            _ => format!("--tw-gradient-to: {c}; --tw-gradient-stops: {GRADIENT_STOPS};"),
        });
    }
    None
}

/// spaceUtility resolves space-x/y-* between children.
pub fn space_utility(cls: &str, neg: bool, theme: &TailwindTheme) -> Option<String> {
    let (axis, rest) = if let Some(r) = cls.strip_prefix("space-x-") {
        ("x", r)
    } else if let Some(r) = cls.strip_prefix("space-y-") {
        ("y", r)
    } else {
        return None;
    };
    let rv = format!("--tw-space-{axis}-reverse");
    if rest == "reverse" {
        if neg {
            return None;
        }
        return Some(format!("{rv}: 1;"));
    }
    let mut v = spacing_value(rest, theme);
    if v.is_empty() {
        return None;
    }
    if neg {
        v = negate_length(&v);
    }
    let (start, end) = if axis == "y" {
        ("margin-block-start", "margin-block-end")
    } else {
        ("margin-inline-start", "margin-inline-end")
    };
    Some(format!(
        "{rv}: 0; {start}: calc({v} * var({rv})); {end}: calc({v} * calc(1 - var({rv})));"
    ))
}

/// divideUtility resolves divide-x/y width, reverse, color and style.
pub fn divide_utility(cls: &str, theme: &TailwindTheme) -> Option<String> {
    let rest = cls.strip_prefix("divide-")?;
    if is_border_style(rest) {
        return Some(format!("--tw-border-style: {rest}; border-style: {rest};"));
    }
    for axis in ["x", "y"] {
        if rest != axis && !rest.starts_with(&format!("{axis}-")) {
            continue;
        }
        let val = rest.strip_prefix(axis).unwrap_or(rest);
        let val = val.strip_prefix('-').unwrap_or(val);
        let rv = format!("--tw-divide-{axis}-reverse");
        if val == "reverse" {
            return Some(format!("{rv}: 1;"));
        }
        let w = if val.is_empty() {
            "1px".to_string()
        } else if is_digits(val) {
            format!("{val}px")
        } else {
            arbitrary_value(val)?.0
        };
        if axis == "x" {
            return Some(format!(
                "{rv}: 0; border-inline-style: var(--tw-border-style); border-inline-start-width: calc({w} * var({rv})); border-inline-end-width: calc({w} * calc(1 - var({rv})));"
            ));
        }
        return Some(format!(
            "{rv}: 0; border-bottom-style: var(--tw-border-style); border-top-style: var(--tw-border-style); border-top-width: calc({w} * var({rv})); border-bottom-width: calc({w} * calc(1 - var({rv})));"
        ));
    }
    let mut c = color_of(rest, theme);
    let (base, _) = split_color_modifier(rest);
    if is_arbitrary(base) {
        c = arb_color(rest);
    }
    c.map(|c| format!("border-color: {c};"))
}

/// isSiblingUtility reports whether the rule applies to the children.
pub fn is_sibling_utility(base: &str) -> bool {
    let base = base.strip_prefix('-').unwrap_or(base);
    base.starts_with("space-x-") || base.starts_with("space-y-") || base.starts_with("divide-")
}

fn is_named_shadow_color(s: &str) -> bool {
    matches!(
        s,
        "red"
            | "blue"
            | "green"
            | "black"
            | "white"
            | "gray"
            | "grey"
            | "yellow"
            | "orange"
            | "purple"
            | "pink"
            | "cyan"
            | "magenta"
            | "currentcolor"
            | "transparent"
            | "teal"
            | "navy"
    )
}

fn colorize_named(val: &str, color_var: &str) -> String {
    let mut parts: Vec<String> = split_paren_commas(val)
        .into_iter()
        .map(str::to_string)
        .collect();
    for p in parts.iter_mut() {
        let t = p.trim();
        if t.contains("var(") {
            continue;
        }
        let mut f: Vec<String> = t.split_whitespace().map(str::to_string).collect();
        let Some(last) = f.last().cloned() else {
            continue;
        };
        if is_named_shadow_color(&to_lower(&last)) {
            let n = f.len();
            f[n - 1] = format!("var({color_var}, {last})");
            *p = f.join(" ");
        }
    }
    parts.join(", ")
}

fn split_paren_commas(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let mut parts = Vec::new();
    let mut depth = 0i64;
    let mut start = 0;
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b',' => {
                if depth == 0 {
                    parts.push(&s[start..i]);
                    start = i + 1;
                }
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}
