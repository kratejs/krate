//! Go tw_v4_mask.go: the mask-* utilities.

use super::keyframes::{TwProperty, tpi};
use super::legacy::spacing_value;
use super::theme::TailwindTheme;
use super::util::{
    arb_color, arb_type, arbitrary_value, is_arbitrary, is_digits, plain_number,
    split_color_modifier, unwrap_arbitrary,
};
use super::v4_color::color_of;

const MASK_COMPOSE: &str = "mask-image: var(--tw-mask-linear), var(--tw-mask-radial), var(--tw-mask-conic); mask-composite: intersect;";

fn mask_static(cls: &str) -> Option<&'static str> {
    Some(match cls {
        "mask-none" => "mask-image: none;",
        "mask-add" => "mask-composite: add;",
        "mask-subtract" => "mask-composite: subtract;",
        "mask-intersect" => "mask-composite: intersect;",
        "mask-exclude" => "mask-composite: exclude;",
        "mask-alpha" => "mask-mode: alpha;",
        "mask-luminance" => "mask-mode: luminance;",
        "mask-match" => "mask-mode: match-source;",
        "mask-type-alpha" => "mask-type: alpha;",
        "mask-type-luminance" => "mask-type: luminance;",
        "mask-auto" => "mask-size: auto;",
        "mask-cover" => "mask-size: cover;",
        "mask-contain" => "mask-size: contain;",
        "mask-no-clip" => "mask-clip: no-clip;",
        "mask-center" => "mask-position: center;",
        "mask-top" => "mask-position: top;",
        "mask-right" => "mask-position: right;",
        "mask-bottom" => "mask-position: bottom;",
        "mask-left" => "mask-position: left;",
        "mask-top-left" => "mask-position: left top;",
        "mask-top-right" => "mask-position: right top;",
        "mask-bottom-left" => "mask-position: left bottom;",
        "mask-bottom-right" => "mask-position: right bottom;",
        "mask-repeat" => "mask-repeat: repeat;",
        "mask-no-repeat" => "mask-repeat: no-repeat;",
        "mask-repeat-x" => "mask-repeat: repeat-x;",
        "mask-repeat-y" => "mask-repeat: repeat-y;",
        "mask-repeat-space" => "mask-repeat: space;",
        "mask-repeat-round" => "mask-repeat: round;",
        "mask-circle" => "--tw-mask-radial-shape: circle;",
        "mask-ellipse" => "--tw-mask-radial-shape: ellipse;",
        "mask-radial-closest-side" => "--tw-mask-radial-size: closest-side;",
        "mask-radial-closest-corner" => "--tw-mask-radial-size: closest-corner;",
        "mask-radial-farthest-side" => "--tw-mask-radial-size: farthest-side;",
        "mask-radial-farthest-corner" => "--tw-mask-radial-size: farthest-corner;",
        _ => return None,
    })
}

fn mask_box(k: &str) -> Option<&'static str> {
    Some(match k {
        "border" => "border-box",
        "padding" => "padding-box",
        "content" => "content-box",
        "fill" => "fill-box",
        "stroke" => "stroke-box",
        "view" => "view-box",
        _ => return None,
    })
}

const MASK_RADIAL_POSITIONS: &[&str] = &[
    "center",
    "top",
    "top-right",
    "right",
    "bottom-right",
    "bottom",
    "bottom-left",
    "left",
    "top-left",
];

fn mask_sides(axis: &str) -> Option<&'static [&'static str]> {
    Some(match axis {
        "t" => &["top"],
        "r" => &["right"],
        "b" => &["bottom"],
        "l" => &["left"],
        "x" => &["right", "left"],
        "y" => &["top", "bottom"],
        _ => return None,
    })
}

/// maskUtility resolves mask-* utilities.
pub fn mask_utility(cls: &str, neg: bool, theme: &TailwindTheme) -> Option<String> {
    if !cls.starts_with("mask-") {
        return None;
    }
    if neg {
        for kind in ["linear", "conic"] {
            let p = format!("mask-{kind}-");
            if let Some(rest) = cls.strip_prefix(&p)
                && let Some(v) = unwrap_arbitrary(rest)
            {
                return Some(format!(
                    "{MASK_COMPOSE} --tw-mask-{kind}: {kind}-gradient(var(--tw-mask-{kind}-stops, var(--tw-mask-{kind}-position))); --tw-mask-{kind}-position: calc({v} * -1);"
                ));
            }
        }
        return mask_angle(cls, true);
    }
    if let Some(c) = mask_static(cls) {
        return Some(c.into());
    }
    let rest = &cls["mask-".len()..];
    if let Some(c) = mask_angle(cls, false) {
        return Some(c);
    }
    if let Some(k) = rest.strip_prefix("origin-") {
        return mask_box(k).map(|b| format!("mask-origin: {b};"));
    }
    if let Some(k) = rest.strip_prefix("clip-") {
        return mask_box(k).map(|b| format!("mask-clip: {b};"));
    }
    if let Some(k) = rest.strip_prefix("size-") {
        return unwrap_arbitrary(k).map(|v| format!("mask-size: {v};"));
    }
    if let Some(k) = rest.strip_prefix("position-") {
        return unwrap_arbitrary(k).map(|v| format!("mask-position: {v};"));
    }
    if let Some(k) = rest.strip_prefix("radial-at-") {
        for p in MASK_RADIAL_POSITIONS {
            if k == *p {
                return Some(format!(
                    "--tw-mask-radial-position: {};",
                    p.replace('-', " ")
                ));
            }
        }
        return arbitrary_value(k).map(|(v, _)| format!("--tw-mask-radial-position: {v};"));
    }
    if let Some(k) = rest.strip_prefix("radial-")
        && let Some(v) = unwrap_arbitrary(k)
    {
        return Some(format!(
            "{MASK_COMPOSE} --tw-mask-radial: radial-gradient(var(--tw-mask-radial-stops, var(--tw-mask-radial-size))); --tw-mask-radial-size: {v};"
        ));
    }
    if let Some(k) = rest.strip_prefix("linear-")
        && let Some(v) = unwrap_arbitrary(k)
    {
        return Some(format!(
            "{MASK_COMPOSE} --tw-mask-linear: linear-gradient(var(--tw-mask-linear-stops, var(--tw-mask-linear-position))); --tw-mask-linear-position: {v};"
        ));
    }
    if let Some(k) = rest.strip_prefix("conic-")
        && let Some(v) = unwrap_arbitrary(k)
    {
        return Some(format!(
            "{MASK_COMPOSE} --tw-mask-conic: conic-gradient(var(--tw-mask-conic-stops, var(--tw-mask-conic-position))); --tw-mask-conic-position: {v};"
        ));
    }
    if let Some(c) = mask_stop_utility(rest, theme) {
        return Some(c);
    }
    if let Some((v, typ)) = arb_type(
        rest,
        &[
            "image",
            "percentage",
            "position",
            "bg-size",
            "length",
            "url",
        ],
    ) {
        return Some(match typ.as_str() {
            "percentage" | "position" => format!("mask-position: {v};"),
            "bg-size" | "length" | "size" => format!("mask-size: {v};"),
            _ => format!("mask-image: {v};"),
        });
    }
    None
}

fn mask_angle(cls: &str, neg: bool) -> Option<String> {
    for kind in ["linear", "conic"] {
        let Some(key) = cls.strip_prefix(&format!("mask-{kind}-")) else {
            continue;
        };
        if !plain_number(key) {
            continue;
        }
        let mut pos = format!("{key}deg");
        if neg {
            pos = format!("-{pos}");
        }
        return Some(format!(
            "{MASK_COMPOSE} --tw-mask-{kind}: {kind}-gradient(var(--tw-mask-{kind}-stops, var(--tw-mask-{kind}-position))); --tw-mask-{kind}-position: {pos};"
        ));
    }
    None
}

fn mask_stop_utility(rest: &str, theme: &TailwindTheme) -> Option<String> {
    let (axis, tail) = rest.split_once('-')?;
    let (end, key) = tail.split_once('-')?;
    if end != "from" && end != "to" {
        return None;
    }
    let sides = mask_sides(axis);
    if sides.is_none() && axis != "linear" && axis != "radial" && axis != "conic" {
        return None;
    }
    let (kind, value) = mask_stop_value(key, theme)?;
    let mut b = String::from(MASK_COMPOSE);
    if let Some(sides) = sides {
        b.push_str(" --tw-mask-linear: var(--tw-mask-left), var(--tw-mask-right), var(--tw-mask-bottom), var(--tw-mask-top);");
        for s in sides {
            b.push_str(&format!(
                " --tw-mask-{s}: linear-gradient(to {s}, var(--tw-mask-{s}-from-color) var(--tw-mask-{s}-from-position), var(--tw-mask-{s}-to-color) var(--tw-mask-{s}-to-position));"
            ));
            b.push_str(&format!(" --tw-mask-{s}-{end}-{kind}: {value};"));
        }
        return Some(b);
    }
    let mut stops = format!("var(--tw-mask-{axis}-position), ");
    match axis {
        "radial" => {
            stops = "var(--tw-mask-radial-shape) var(--tw-mask-radial-size) at var(--tw-mask-radial-position), ".into();
        }
        "conic" => stops = "from var(--tw-mask-conic-position), ".into(),
        _ => {}
    }
    stops.push_str(&format!(
        "var(--tw-mask-{axis}-from-color) var(--tw-mask-{axis}-from-position), var(--tw-mask-{axis}-to-color) var(--tw-mask-{axis}-to-position)"
    ));
    b.push_str(&format!(" --tw-mask-{axis}-stops: {stops};"));
    b.push_str(&format!(
        " --tw-mask-{axis}: {axis}-gradient(var(--tw-mask-{axis}-stops));"
    ));
    b.push_str(&format!(" --tw-mask-{axis}-{end}-{kind}: {value};"));
    Some(b)
}

fn mask_stop_value(key: &str, theme: &TailwindTheme) -> Option<(&'static str, String)> {
    if key.is_empty() {
        return None;
    }
    if let Some(p) = key.strip_suffix('%')
        && plain_number(p)
    {
        return Some(("position", key.to_string()));
    }
    if plain_number(key) {
        let mut v = spacing_value(key, theme);
        if !v.is_empty() {
            if v == "0" {
                v = "0px".into();
            }
            return Some(("position", v));
        }
    }
    let (base, m) = split_color_modifier(key);
    if is_arbitrary(base) {
        let (v, typ) = arb_type(base, &["length", "percentage", "color"]).unwrap_or_default();
        match typ.as_str() {
            "color" => return arb_color(key).map(|c| ("color", c)),
            "percentage" => {
                if !m.is_empty() || !is_digits(v.strip_suffix('%').unwrap_or(&v)) {
                    return None;
                }
            }
            _ => {}
        }
        if !m.is_empty() {
            return None;
        }
        return Some(("position", v));
    }
    color_of(key, theme).map(|c| ("color", c))
}

/// maskProperties registers the --tw-mask-* variables.
pub fn mask_properties() -> Vec<TwProperty> {
    let mut props = vec![
        tpi("--tw-mask-linear", "linear-gradient(#fff, #fff)"),
        tpi("--tw-mask-radial", "linear-gradient(#fff, #fff)"),
        tpi("--tw-mask-conic", "linear-gradient(#fff, #fff)"),
        tpi("--tw-mask-linear-position", "0deg"),
        tpi("--tw-mask-radial-shape", "ellipse"),
        tpi("--tw-mask-radial-size", "farthest-corner"),
        tpi("--tw-mask-radial-position", "center"),
        tpi("--tw-mask-conic-position", "0deg"),
    ];
    for s in ["top", "right", "bottom", "left"] {
        props.push(tpi(
            &format!("--tw-mask-{s}"),
            "linear-gradient(#fff, #fff)",
        ));
    }
    for a in [
        "top", "right", "bottom", "left", "linear", "radial", "conic",
    ] {
        props.push(tpi(&format!("--tw-mask-{a}-from-position"), "0%"));
        props.push(tpi(&format!("--tw-mask-{a}-to-position"), "100%"));
        props.push(tpi(&format!("--tw-mask-{a}-from-color"), "black"));
        props.push(tpi(&format!("--tw-mask-{a}-to-color"), "transparent"));
    }
    props
}
