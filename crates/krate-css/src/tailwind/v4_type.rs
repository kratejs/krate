//! Go tw_v4_type.go (typography) and tw_v4_motion.go (transitions and
//! transforms).

use super::legacy::{fraction_percent, named_spacing, spacing_value};
use super::theme::{TailwindTheme, default_font_family};
use super::util::{
    angle_value, arb_type, color_value, is_digits, negate_length, plain_number, resolve_alpha,
    spacing_multiple, split_color_modifier, unwrap_arbitrary, with_alpha,
};

/// defaultTracking.
pub const DEFAULT_TRACKING: &[(&str, &str)] = &[
    ("tighter", "-0.05em"),
    ("tight", "-0.025em"),
    ("normal", "0em"),
    ("wide", "0.025em"),
    ("wider", "0.05em"),
    ("widest", "0.1em"),
];

/// parseTextSize splits a TextSizes entry into font-size and line-height.
pub fn parse_text_size(val: &str) -> (String, String) {
    if !val.contains(':') {
        return (val.trim().to_string(), String::new());
    }
    let (mut fs, mut lh) = (String::new(), String::new());
    for d in val.split(';') {
        let Some((prop, v)) = d.split_once(':') else {
            continue;
        };
        match prop.trim() {
            "font-size" => fs = v.trim().to_string(),
            "line-height" => lh = v.trim().to_string(),
            _ => {}
        }
    }
    (fs, lh)
}

fn leading_fallback(fs: &str, lh: &str) -> String {
    if let (Some(f), Some(l)) = (fs.strip_suffix("rem"), lh.strip_suffix("rem"))
        && plain_number(f)
        && plain_number(l)
    {
        if f == l {
            return "1".into();
        }
        return format!("calc({l} / {f})");
    }
    lh.to_string()
}

fn line_height_value(key: &str, theme: &TailwindTheme) -> Option<String> {
    if let Some(v) = unwrap_arbitrary(key) {
        return Some(v);
    }
    if let Some(v) = theme.line_height.get(key) {
        return Some(theme.theme_ref(&format!("leading-{key}"), v));
    }
    if let Some(v) = named_spacing(key, theme) {
        return Some(v);
    }
    spacing_multiple(key, theme)
}

/// textUtility resolves text-*.
pub fn text_utility(cls: &str, theme: &TailwindTheme) -> Option<String> {
    let key = cls.strip_prefix("text-")?;
    if key.is_empty() {
        return None;
    }
    match key {
        "left" | "center" | "right" | "justify" => return Some(format!("text-align: {key};")),
        "ellipsis" | "clip" => return Some(format!("text-overflow: {key};")),
        _ => {}
    }
    let (base, m) = split_color_modifier(key);
    let size_css = |fs: &str, lh: &str, named: bool| -> Option<String> {
        if !m.is_empty() {
            let v = line_height_value(m, theme)?;
            return Some(format!("font-size: {fs}; line-height: {v};"));
        }
        if !lh.is_empty() && named {
            return Some(format!(
                "font-size: {fs}; line-height: var(--tw-leading, {});",
                leading_fallback(fs, lh)
            ));
        }
        Some(format!("font-size: {fs};"))
    };
    if let Some(val) = theme.text_sizes.get(base) {
        let (fs, mut lh) = parse_text_size(val);
        if fs.is_empty() {
            return None;
        }
        if !lh.is_empty() {
            lh = theme.theme_ref(
                &format!("text-{base}--line-height"),
                &leading_fallback(&fs, &lh),
            );
        }
        let mut css = size_css(&theme.theme_ref(&format!("text-{base}"), &fs), &lh, true)?;
        // A slash modifier requests just a size and explicit line height.
        // Otherwise preserve the rest of a named @theme typography scale.
        if m.is_empty() && !theme.theme_vars.is_empty() {
            for (prop, variable) in [
                ("letter-spacing", "--tw-tracking"),
                ("font-weight", "--tw-font-weight"),
            ] {
                let key = format!("text-{base}--{prop}");
                if let Some(value) = theme.theme_vars.get(&key) {
                    let value = theme.theme_ref(&key, value);
                    css.push_str(&format!(" {prop}: var({variable}, {value});"));
                }
            }
        }
        return Some(css);
    }
    if let Some((inner, typ)) = arb_type(
        base,
        &[
            "color",
            "length",
            "percentage",
            "absolute-size",
            "relative-size",
        ],
    ) {
        if matches!(
            typ.as_str(),
            "size" | "length" | "percentage" | "absolute-size" | "relative-size"
        ) {
            return size_css(&inner, "", false);
        }
        return color_decl("color", &inner, m);
    }
    color_value(base, m, theme).map(|v| format!("color: {v};"))
}

#[test]
fn named_text_styles_keep_tracking_and_weight_unless_leading_is_explicit() {
    let mut theme = super::theme::default_tailwind_theme();
    super::theme::parse_at_theme(
        "@theme { --text-brand: 3rem; --text-brand--line-height: 1.1;
         --text-brand--letter-spacing: -0.03em; --text-brand--font-weight: 650; }",
    )
    .apply(&mut theme);
    theme.live_vars.insert("text-brand--letter-spacing".into());
    assert_eq!(
        text_utility("text-brand", &theme).unwrap(),
        "font-size: 3rem; line-height: var(--tw-leading, 1.1); letter-spacing: var(--tw-tracking, var(--text-brand--letter-spacing)); font-weight: var(--tw-font-weight, 650);"
    );
    assert_eq!(
        text_utility("text-brand/[1.5]", &theme).unwrap(),
        "font-size: 3rem; line-height: 1.5;"
    );
}

/// colorDecl applies an optional alpha modifier to a literal color.
pub fn color_decl(prop: &str, color: &str, alpha: &str) -> Option<String> {
    let mut color = color.to_string();
    if !alpha.is_empty() {
        let a = resolve_alpha(alpha)?;
        color = with_alpha(&color, &a);
    }
    Some(format!("{prop}: {color};"))
}

/// leadingUtility resolves leading-*.
pub fn leading_utility(cls: &str, theme: &TailwindTheme) -> Option<String> {
    let key = cls.strip_prefix("leading-")?;
    if key == "none" {
        return Some("--tw-leading: 1; line-height: 1;".into());
    }
    let v = line_height_value(key, theme)?;
    Some(format!("--tw-leading: {v}; line-height: {v};"))
}

/// trackingUtility resolves tracking-*.
pub fn tracking_utility(cls: &str, neg: bool, theme: &TailwindTheme) -> Option<String> {
    let key = cls.strip_prefix("tracking-")?;
    let v = match theme.tracking.get(key) {
        Some(v) => v.clone(),
        None => match DEFAULT_TRACKING.iter().find(|(k, _)| *k == key) {
            Some((_, v)) => (*v).to_string(),
            None => unwrap_arbitrary(key)?,
        },
    };
    let mut v = theme.theme_ref(&format!("tracking-{key}"), &v);
    if neg {
        v = negate_length(&v);
    }
    Some(format!("--tw-tracking: {v}; letter-spacing: {v};"))
}

/// fontUtility resolves font-<weight>, font-<family> and arbitrary values.
pub fn font_utility(cls: &str, theme: &TailwindTheme) -> Option<String> {
    let key = cls.strip_prefix("font-")?;
    if key.is_empty() {
        return None;
    }
    let weight = |v: &str| format!("--tw-font-weight: {v}; font-weight: {v};");
    if let Some(v) = theme.font_weights.get(key) {
        return Some(weight(&theme.theme_ref(&format!("font-weight-{key}"), v)));
    }
    if let Some(v) = theme.font_family.get(key)
        && !v.is_empty()
    {
        return Some(format!(
            "font-family: {};",
            theme.theme_ref(&format!("font-{key}"), v)
        ));
    }
    if let Some((inner, typ)) = arb_type(key, &["number", "generic-name", "family-name"]) {
        if matches!(typ.as_str(), "generic-name" | "family-name" | "family") {
            return Some(format!("font-family: {inner};"));
        }
        return Some(weight(&inner));
    }
    default_font_family()
        .get(key)
        .map(|v| format!("font-family: {v};"))
}

// tw_v4_motion.go

const TW_TRANSITION_TAIL: &str = "transition-timing-function: var(--tw-ease, cubic-bezier(0.4, 0, 0.2, 1)); transition-duration: var(--tw-duration, 150ms);";
const TW_COLOR_PROPS: &str = "color, background-color, border-color, outline-color, text-decoration-color, fill, stroke, --tw-gradient-from, --tw-gradient-via, --tw-gradient-to";
const TW_TRANSFORM_PROPS: &str = "transform, translate, scale, rotate";
const TW_TRANSFORM_VARS: &str = "var(--tw-rotate-x,) var(--tw-rotate-y,) var(--tw-rotate-z,) var(--tw-skew-x,) var(--tw-skew-y,)";

fn transition_all() -> String {
    format!(
        "{TW_COLOR_PROPS}, opacity, box-shadow, {TW_TRANSFORM_PROPS}, filter, -webkit-backdrop-filter, backdrop-filter, display, content-visibility, overlay, pointer-events"
    )
}

fn ease_name(k: &str) -> Option<&'static str> {
    Some(match k {
        "linear" => "linear",
        "in" => "cubic-bezier(0.4, 0, 1, 1)",
        "out" => "cubic-bezier(0, 0, 0.2, 1)",
        "in-out" => "cubic-bezier(0.4, 0, 0.2, 1)",
        "initial" => "initial",
        _ => return None,
    })
}

/// transitionUtility resolves transition*, duration-*, delay-* and ease-*.
pub fn transition_utility(cls: &str) -> Option<String> {
    match cls {
        "transition" => {
            return Some(format!(
                "transition-property: {}; {TW_TRANSITION_TAIL}",
                transition_all()
            ));
        }
        "transition-all" => return Some(format!("transition-property: all; {TW_TRANSITION_TAIL}")),
        "transition-colors" => {
            return Some(format!(
                "transition-property: {TW_COLOR_PROPS}; {TW_TRANSITION_TAIL}"
            ));
        }
        "transition-opacity" => {
            return Some(format!(
                "transition-property: opacity; {TW_TRANSITION_TAIL}"
            ));
        }
        "transition-shadow" => {
            return Some(format!(
                "transition-property: box-shadow; {TW_TRANSITION_TAIL}"
            ));
        }
        "transition-transform" => {
            return Some(format!(
                "transition-property: {TW_TRANSFORM_PROPS}; {TW_TRANSITION_TAIL}"
            ));
        }
        "transition-none" => return Some("transition-property: none;".into()),
        "transition-normal" => return Some("transition-behavior: normal;".into()),
        "transition-discrete" => return Some("transition-behavior: allow-discrete;".into()),
        _ => {}
    }
    if let Some(rest) = cls.strip_prefix("transition-") {
        let v = unwrap_arbitrary(rest)?;
        return Some(format!("transition-property: {v}; {TW_TRANSITION_TAIL}"));
    }
    if let Some(rest) = cls.strip_prefix("duration-") {
        if rest == "initial" {
            return Some("--tw-duration: initial;".into());
        }
        if is_digits(rest) {
            return Some(format!(
                "--tw-duration: {rest}ms; transition-duration: {rest}ms;"
            ));
        }
        let v = unwrap_arbitrary(rest)?;
        return Some(format!("--tw-duration: {v}; transition-duration: {v};"));
    }
    if let Some(rest) = cls.strip_prefix("delay-") {
        if is_digits(rest) {
            return Some(format!("transition-delay: {rest}ms;"));
        }
        let v = unwrap_arbitrary(rest)?;
        return Some(format!("transition-delay: {v};"));
    }
    if let Some(rest) = cls.strip_prefix("ease-") {
        if let Some(v) = ease_name(rest) {
            if v == "initial" {
                return Some("--tw-ease: initial;".into());
            }
            return Some(format!("--tw-ease: {v}; transition-timing-function: {v};"));
        }
        if let Some(v) = unwrap_arbitrary(rest) {
            return Some(format!("--tw-ease: {v}; transition-timing-function: {v};"));
        }
    }
    None
}

fn translate_axis_value(key: &str, theme: &TailwindTheme, allow_percent: bool) -> Option<String> {
    if let Some(v) = unwrap_arbitrary(key) {
        return Some(v);
    }
    if allow_percent {
        if key == "full" {
            return Some("100%".into());
        }
        if let Some(p) = fraction_percent(key) {
            return Some(p);
        }
    }
    if key == "0" {
        return Some("0px".into());
    }
    let v = spacing_value(key, theme);
    if !v.is_empty() {
        return Some(v);
    }
    None
}

fn origin_name(k: &str) -> Option<&'static str> {
    Some(match k {
        "center" => "center",
        "top" => "top",
        "bottom" => "bottom",
        "left" => "left",
        "right" => "right",
        "top-left" => "0 0",
        "top-right" => "100% 0",
        "bottom-right" => "100% 100%",
        "bottom-left" => "0 100%",
        _ => return None,
    })
}

/// transformUtility resolves translate*, rotate*, skew*, scale*, transform*
/// and origin-*. `Some("")` is a handled but invalid class.
pub fn transform_utility(cls: &str, neg: bool, theme: &TailwindTheme) -> Option<String> {
    let signed = |v: &str| -> String { if neg { negate_length(v) } else { v.to_string() } };
    let fixed = match cls {
        "transform" | "transform-cpu" => Some(format!("transform: {TW_TRANSFORM_VARS};")),
        "transform-gpu" => Some(format!("transform: translateZ(0) {TW_TRANSFORM_VARS};")),
        "transform-none" => Some("transform: none;".into()),
        "translate-none" => Some("translate: none;".into()),
        "rotate-none" => Some("rotate: none;".into()),
        "scale-none" => Some("scale: none;".into()),
        "scale-3d" => Some("scale: var(--tw-scale-x) var(--tw-scale-y) var(--tw-scale-z);".into()),
        _ => None,
    };
    if let Some(f) = fixed {
        return if neg { None } else { Some(f) };
    }
    if let Some(rest) = cls.strip_prefix("transform-")
        && !neg
    {
        return unwrap_arbitrary(rest).map(|v| format!("transform: {v};"));
    }
    if let Some(rest) = cls.strip_prefix("translate-") {
        let (mut axis, mut val) = ("", rest);
        for a in ["x", "y", "z"] {
            if let Some(v) = rest.strip_prefix(a).and_then(|r| r.strip_prefix('-')) {
                axis = a;
                val = v;
            }
        }
        let Some(v) = translate_axis_value(val, theme, axis != "z") else {
            return Some(String::new());
        };
        let v = signed(&v);
        return Some(match axis {
            "x" => format!(
                "--tw-translate-x: {v}; translate: var(--tw-translate-x) var(--tw-translate-y);"
            ),
            "y" => format!(
                "--tw-translate-y: {v}; translate: var(--tw-translate-x) var(--tw-translate-y);"
            ),
            "z" => format!(
                "--tw-translate-z: {v}; translate: var(--tw-translate-x) var(--tw-translate-y) var(--tw-translate-z);"
            ),
            _ => format!(
                "--tw-translate-x: {v}; --tw-translate-y: {v}; translate: var(--tw-translate-x) var(--tw-translate-y);"
            ),
        });
    }
    if let Some(rest) = cls.strip_prefix("rotate-") {
        for a in ["x", "y", "z"] {
            if let Some(v) = rest.strip_prefix(a).and_then(|r| r.strip_prefix('-')) {
                let Some(ang) = angle_value(v) else {
                    return Some(String::new());
                };
                return Some(format!(
                    "--tw-rotate-{a}: rotate{}({}); transform: {TW_TRANSFORM_VARS};",
                    a.to_ascii_uppercase(),
                    signed(&ang)
                ));
            }
        }
        let Some(ang) = angle_value(rest) else {
            return Some(String::new());
        };
        return Some(format!("rotate: {};", signed(&ang)));
    }
    if let Some(rest) = cls.strip_prefix("skew-") {
        let mut axes: Vec<&str> = vec!["x", "y"];
        let mut val = rest;
        for a in ["x", "y"] {
            if let Some(v) = rest.strip_prefix(a).and_then(|r| r.strip_prefix('-')) {
                axes = vec![a];
                val = v;
            }
        }
        let Some(ang) = angle_value(val) else {
            return Some(String::new());
        };
        let ang = signed(&ang);
        let mut b = String::new();
        for a in axes {
            b.push_str(&format!(
                "--tw-skew-{a}: skew{}({ang}); ",
                a.to_ascii_uppercase()
            ));
        }
        b.push_str(&format!("transform: {TW_TRANSFORM_VARS};"));
        return Some(b);
    }
    if let Some(rest) = cls.strip_prefix("scale-") {
        let mut axes: Vec<&str> = vec!["x", "y", "z"];
        let mut val = rest;
        let mut direct = true;
        for a in ["x", "y", "z"] {
            if let Some(v) = rest.strip_prefix(a).and_then(|r| r.strip_prefix('-')) {
                axes = vec![a];
                val = v;
                direct = false;
            }
        }
        if direct && let Some(inner) = unwrap_arbitrary(val) {
            return Some(format!("scale: {};", signed(&inner)));
        }
        let v = if let Some(inner) = unwrap_arbitrary(val) {
            inner
        } else if plain_number(val) {
            format!("{val}%")
        } else {
            return Some(String::new());
        };
        let v = signed(&v);
        let mut b = String::new();
        for a in &axes {
            b.push_str(&format!("--tw-scale-{a}: {v}; "));
        }
        if axes.len() == 1 && axes[0] == "z" {
            b.push_str("scale: var(--tw-scale-x) var(--tw-scale-y) var(--tw-scale-z);");
        } else {
            b.push_str("scale: var(--tw-scale-x) var(--tw-scale-y);");
        }
        return Some(b);
    }
    if let Some(rest) = cls.strip_prefix("origin-")
        && !neg
    {
        if let Some(v) = unwrap_arbitrary(rest) {
            return Some(format!("transform-origin: {v};"));
        }
        if let Some(v) = origin_name(rest) {
            return Some(format!("transform-origin: {v};"));
        }
        return Some(String::new());
    }
    None
}
