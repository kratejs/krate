//! Go tailwind_extra.go (filters, blend modes, layout, typography,
//! interactivity, 3D transforms, border spacing) and animationUtility from
//! tw_v4_motion.go.

use super::gostr::{atoi, parse_float};
use super::keyframes::animation_value;
use super::legacy::spacing_value;
use super::theme::TailwindTheme;
use super::util::{
    arb_color, arb_type, arbitrary_value, color_value, is_arbitrary, scale_factor,
    split_color_modifier, unwrap_arbitrary,
};
use super::v4_color::color_of;
use super::v4_layout::default_container;

/// generateExtraCSS.
pub fn generate_extra_css(cls: &str, theme: &TailwindTheme) -> String {
    let r = filter_utility(cls)
        .or_else(|| animation_utility(cls, theme))
        .or_else(|| blend_utility(cls))
        .or_else(|| layout_extra_utility(cls))
        .or_else(|| typography_extra_utility(cls, theme))
        .or_else(|| interactivity_utility(cls, theme))
        .or_else(|| transform_3d_utility(cls))
        .or_else(|| border_extra_utility(cls, theme))
        .or_else(|| misc_utility(cls, theme));
    r.unwrap_or_default()
}

fn misc_utility(cls: &str, theme: &TailwindTheme) -> Option<String> {
    if let Some(rest) = cls.strip_prefix("fill-") {
        match rest {
            "none" => return Some("fill: none;".into()),
            "current" => return Some("fill: currentColor;".into()),
            _ => {}
        }
        if let Some((v, _)) = arbitrary_value(rest) {
            return Some(format!("fill: {v};"));
        }
        if let Some(v) = color_of(rest, theme) {
            return Some(format!("fill: {v};"));
        }
    }
    if let Some(rest) = cls.strip_prefix("stroke-") {
        match rest {
            "none" => return Some("stroke: none;".into()),
            "current" => return Some("stroke: currentColor;".into()),
            _ => {}
        }
        if let Some((inner, typ)) = arb_type(rest, &["color", "number", "length", "percentage"]) {
            if matches!(typ.as_str(), "number" | "length" | "percentage") {
                return Some(format!("stroke-width: {inner};"));
            }
            return Some(format!("stroke: {inner};"));
        }
        if let Some(n) = atoi(rest) {
            return Some(format!("stroke-width: {n};"));
        }
        if let Some(v) = color_of(rest, theme) {
            return Some(format!("stroke: {v};"));
        }
    }
    if let Some(rest) = cls.strip_prefix("placeholder-") {
        if let Some((v, _)) = arbitrary_value(rest) {
            return Some(format!("color: {v};"));
        }
        if let Some(v) = color_of(rest, theme) {
            return Some(format!("color: {v};"));
        }
    }
    if let Some(v) = logical_spacing(cls, theme) {
        return Some(v);
    }
    let s = match cls {
        "text-ellipsis" => Some("text-overflow: ellipsis;"),
        "text-clip" => Some("text-overflow: clip;"),
        "bg-none" => Some("background-image: none;"),
        "table-auto" => Some("table-layout: auto;"),
        "table-fixed" => Some("table-layout: fixed;"),
        "border-collapse" => Some("border-collapse: collapse;"),
        "border-separate" => Some("border-collapse: separate;"),
        "caption-top" => Some("caption-side: top;"),
        "caption-bottom" => Some("caption-side: bottom;"),
        "forced-color-adjust-auto" => Some("forced-color-adjust: auto;"),
        "forced-color-adjust-none" => Some("forced-color-adjust: none;"),
        _ => None,
    };
    if let Some(s) = s {
        return Some(s.into());
    }
    if let Some(rest) = cls.strip_prefix("bg-clip-") {
        let s = match rest {
            "border" => Some("background-clip: border-box;"),
            "padding" => Some("background-clip: padding-box;"),
            "content" => Some("background-clip: content-box;"),
            "text" => Some("-webkit-background-clip: text; background-clip: text;"),
            _ => None,
        };
        if let Some(s) = s {
            return Some(s.into());
        }
    }
    if let Some(rest) = cls.strip_prefix("bg-origin-") {
        let s = match rest {
            "border" => Some("background-origin: border-box;"),
            "padding" => Some("background-origin: padding-box;"),
            "content" => Some("background-origin: content-box;"),
            _ => None,
        };
        if let Some(s) = s {
            return Some(s.into());
        }
    }
    if let Some(rest) = cls.strip_prefix("snap-") {
        let s = match rest {
            "none" => Some("scroll-snap-type: none;"),
            "x" => Some("scroll-snap-type: x var(--tw-scroll-snap-strictness, proximity);"),
            "y" => Some("scroll-snap-type: y var(--tw-scroll-snap-strictness, proximity);"),
            "both" => Some("scroll-snap-type: both var(--tw-scroll-snap-strictness, proximity);"),
            "mandatory" => Some("--tw-scroll-snap-strictness: mandatory;"),
            "proximity" => Some("--tw-scroll-snap-strictness: proximity;"),
            "start" => Some("scroll-snap-align: start;"),
            "end" => Some("scroll-snap-align: end;"),
            "center" => Some("scroll-snap-align: center;"),
            "align-none" => Some("scroll-snap-align: none;"),
            "normal" => Some("scroll-snap-stop: normal;"),
            "always" => Some("scroll-snap-stop: always;"),
            _ => None,
        };
        if let Some(s) = s {
            return Some(s.into());
        }
    }
    None
}

fn logical_spacing(cls: &str, theme: &TailwindTheme) -> Option<String> {
    for (prefix, prop) in [
        ("ps-", "padding-inline-start"),
        ("pe-", "padding-inline-end"),
        ("ms-", "margin-inline-start"),
        ("me-", "margin-inline-end"),
    ] {
        let Some(rest) = cls.strip_prefix(prefix) else {
            continue;
        };
        if let Some(v) = unwrap_arbitrary(rest) {
            return Some(format!("{prop}: {v};"));
        }
        return Some(format!("{prop}: {};", spacing_value(rest, theme)));
    }
    None
}

const FILTER_CHAIN: &str = "var(--tw-blur,) var(--tw-brightness,) var(--tw-contrast,) var(--tw-grayscale,) var(--tw-hue-rotate,) var(--tw-invert,) var(--tw-saturate,) var(--tw-sepia,) var(--tw-drop-shadow,)";
const BACKDROP_CHAIN: &str = "var(--tw-backdrop-blur,) var(--tw-backdrop-brightness,) var(--tw-backdrop-contrast,) var(--tw-backdrop-grayscale,) var(--tw-backdrop-hue-rotate,) var(--tw-backdrop-invert,) var(--tw-backdrop-opacity,) var(--tw-backdrop-saturate,) var(--tw-backdrop-sepia,)";

fn filter_var(name: &str, value: &str) -> String {
    format!("--tw-{name}: {value}; filter: {FILTER_CHAIN};")
}

fn backdrop_var(name: &str, value: &str) -> String {
    format!(
        "--tw-backdrop-{name}: {value}; -webkit-backdrop-filter: {BACKDROP_CHAIN}; backdrop-filter: {BACKDROP_CHAIN};"
    )
}

const BLUR_SCALE: &[(&str, &str)] = &[
    ("", "8px"),
    ("none", ""),
    ("xs", "4px"),
    ("sm", "8px"),
    ("md", "12px"),
    ("lg", "16px"),
    ("xl", "24px"),
    ("2xl", "40px"),
    ("3xl", "64px"),
];

fn filter_utility(cls: &str) -> Option<String> {
    match cls {
        "filter" => return Some(format!("filter: {FILTER_CHAIN};")),
        "filter-none" => return Some("filter: none;".into()),
        "backdrop-filter" => {
            return Some(format!(
                "-webkit-backdrop-filter: {BACKDROP_CHAIN}; backdrop-filter: {BACKDROP_CHAIN};"
            ));
        }
        "backdrop-filter-none" => {
            return Some("-webkit-backdrop-filter: none; backdrop-filter: none;".into());
        }
        _ => {}
    }
    if let Some(rest) = cls.strip_prefix("backdrop-filter-")
        && let Some((v, _)) = arbitrary_value(rest)
    {
        return Some(format!(
            "-webkit-backdrop-filter: {v}; backdrop-filter: {v};"
        ));
    }
    if let Some(rest) = cls.strip_prefix("filter-")
        && let Some((v, _)) = arbitrary_value(rest)
    {
        return Some(format!("filter: {v};"));
    }
    if let Some(rest) = cls.strip_prefix("backdrop-") {
        if let Some(c) = filter_scale_value(rest, true) {
            return Some(c);
        }
        if let Some(r) = rest.strip_prefix("blur-")
            && let Some(v) = unwrap_arbitrary(r)
        {
            return Some(backdrop_var("blur", &format!("blur({v})")));
        }
    }
    if let Some(rest) = cls.strip_prefix("drop-shadow-") {
        if rest == "none" {
            return Some(filter_var("drop-shadow", "drop-shadow(0 0 #0000)"));
        }
        if let Some(v) = unwrap_arbitrary(rest) {
            return Some(filter_var("drop-shadow", &format!("drop-shadow({v})")));
        }
        let v = match rest {
            "sm" => Some("drop-shadow(0 1px 1px rgb(0 0 0 / 0.05))"),
            "" => Some(
                "drop-shadow(0 1px 2px rgb(0 0 0 / 0.1)) drop-shadow(0 1px 1px rgb(0 0 0 / 0.06))",
            ),
            "md" => Some(
                "drop-shadow(0 4px 3px rgb(0 0 0 / 0.07)) drop-shadow(0 2px 2px rgb(0 0 0 / 0.06))",
            ),
            "lg" => Some(
                "drop-shadow(0 10px 8px rgb(0 0 0 / 0.04)) drop-shadow(0 4px 3px rgb(0 0 0 / 0.1))",
            ),
            "xl" => Some(
                "drop-shadow(0 20px 13px rgb(0 0 0 / 0.03)) drop-shadow(0 8px 5px rgb(0 0 0 / 0.08))",
            ),
            "2xl" => Some("drop-shadow(0 25px 25px rgb(0 0 0 / 0.15))"),
            _ => None,
        };
        if let Some(v) = v {
            return Some(filter_var("drop-shadow", v));
        }
    }
    filter_scale_value(cls, false)
}

fn filter_scale_value(cls: &str, backdrop: bool) -> Option<String> {
    let name = "blur";
    let rest = if cls == name {
        ""
    } else {
        cls.strip_prefix(name)?.strip_prefix('-')?
    };
    if let Some(v) = unwrap_arbitrary(rest) {
        return Some(apply_filter(name, &format!("{name}({v})"), backdrop));
    }
    let v = BLUR_SCALE.iter().find(|(k, _)| *k == rest)?.1;
    if v.is_empty() {
        return Some(apply_filter(name, "initial", backdrop));
    }
    Some(apply_filter(name, &format!("blur({v})"), backdrop))
}

/// applyFilter.
pub fn apply_filter(name: &str, f: &str, backdrop: bool) -> String {
    if backdrop {
        return backdrop_var(name, f);
    }
    filter_var(name, f)
}

fn is_blend_mode(s: &str) -> bool {
    matches!(
        s,
        "normal"
            | "multiply"
            | "screen"
            | "overlay"
            | "darken"
            | "lighten"
            | "color-dodge"
            | "color-burn"
            | "hard-light"
            | "soft-light"
            | "difference"
            | "exclusion"
            | "hue"
            | "saturation"
            | "color"
            | "luminosity"
            | "plus-darker"
            | "plus-lighter"
    )
}

fn blend_utility(cls: &str) -> Option<String> {
    if let Some(rest) = cls.strip_prefix("mix-blend-")
        && is_blend_mode(rest)
    {
        return Some(format!("mix-blend-mode: {rest};"));
    }
    if let Some(rest) = cls.strip_prefix("bg-blend-")
        && is_blend_mode(rest)
    {
        return Some(format!("background-blend-mode: {rest};"));
    }
    if let Some(rest) = cls.strip_prefix("mix-blend-")
        && let Some(v) = unwrap_arbitrary(rest)
    {
        return Some(format!("mix-blend-mode: {v};"));
    }
    if let Some(rest) = cls.strip_prefix("bg-blend-")
        && let Some(v) = unwrap_arbitrary(rest)
    {
        return Some(format!("background-blend-mode: {v};"));
    }
    None
}

fn font_variant_numeric(cls: &str) -> Option<(&'static str, &'static str)> {
    Some(match cls {
        "ordinal" => ("ordinal", "ordinal"),
        "slashed-zero" => ("slashed-zero", "slashed-zero"),
        "lining-nums" => ("numeric-figure", "lining-nums"),
        "oldstyle-nums" => ("numeric-figure", "oldstyle-nums"),
        "proportional-nums" => ("numeric-spacing", "proportional-nums"),
        "tabular-nums" => ("numeric-spacing", "tabular-nums"),
        "diagonal-fractions" => ("numeric-fraction", "diagonal-fractions"),
        "stacked-fractions" => ("numeric-fraction", "stacked-fractions"),
        _ => return None,
    })
}

fn layout_extra_utility(cls: &str) -> Option<String> {
    let s = match cls {
        "container" => Some("width: 100%;"),
        "flow-root" => Some("display: flow-root;"),
        "inline-table" => Some("display: inline-table;"),
        "table" => Some("display: table;"),
        "list-item" => Some("display: list-item;"),
        "isolate" => Some("isolation: isolate;"),
        "isolation-auto" => Some("isolation: auto;"),
        "box-decoration-clone" => {
            Some("-webkit-box-decoration-break: clone; box-decoration-break: clone;")
        }
        "box-decoration-slice" => {
            Some("-webkit-box-decoration-break: slice; box-decoration-break: slice;")
        }
        _ => None,
    };
    if let Some(s) = s {
        return Some(s.into());
    }
    if let Some(rest) = cls.strip_prefix("float-") {
        if let Some(v) = unwrap_arbitrary(rest) {
            return Some(format!("float: {v};"));
        }
        let s = match rest {
            "right" => Some("float: right;"),
            "left" => Some("float: left;"),
            "none" => Some("float: none;"),
            "start" => Some("float: inline-start;"),
            "end" => Some("float: inline-end;"),
            _ => None,
        };
        if let Some(s) = s {
            return Some(s.into());
        }
    }
    if let Some(rest) = cls.strip_prefix("clear-") {
        if let Some(v) = unwrap_arbitrary(rest) {
            return Some(format!("clear: {v};"));
        }
        match rest {
            "start" | "end" => return Some(format!("clear: inline-{rest};")),
            "left" | "right" | "both" | "none" => return Some(format!("clear: {rest};")),
            _ => {}
        }
    }
    if let Some(rest) = cls.strip_prefix("overscroll-") {
        match rest.split_once('-') {
            None => {
                if matches!(rest, "auto" | "contain" | "none") {
                    return Some(format!("overscroll-behavior: {rest};"));
                }
            }
            Some((axis, val)) => {
                if (axis == "x" || axis == "y") && matches!(val, "auto" | "contain" | "none") {
                    return Some(format!("overscroll-behavior-{axis}: {val};"));
                }
            }
        }
    }
    if let Some(rest) = cls.strip_prefix("columns-") {
        if let Some(v) = unwrap_arbitrary(rest) {
            return Some(format!("columns: {v};"));
        }
        if rest == "auto" {
            return Some("columns: auto;".into());
        }
        if matches!(
            rest,
            "3xs"
                | "2xs"
                | "xs"
                | "sm"
                | "md"
                | "lg"
                | "xl"
                | "2xl"
                | "3xl"
                | "4xl"
                | "5xl"
                | "6xl"
                | "7xl"
        ) && let Some(w) = default_container(rest)
        {
            return Some(format!("columns: {w};"));
        }
        if atoi(rest).is_some() {
            return Some(format!("columns: {rest};"));
        }
    }
    if let Some(rest) = cls.strip_prefix("break-after-")
        && let Some(v) = break_value(rest)
    {
        return Some(format!("break-after: {v};"));
    }
    if let Some(rest) = cls.strip_prefix("break-before-")
        && let Some(v) = break_value(rest)
    {
        return Some(format!("break-before: {v};"));
    }
    if let Some(rest) = cls.strip_prefix("break-inside-") {
        match rest {
            "auto" => return Some("break-inside: auto;".into()),
            "avoid" => return Some("break-inside: avoid;".into()),
            "avoid-page" => return Some("break-inside: avoid-page;".into()),
            _ => {}
        }
    }
    None
}

fn break_value(rest: &str) -> Option<&str> {
    match rest {
        "auto" | "avoid" | "all" | "avoid-page" | "page" | "left" | "right" | "column" => {
            Some(rest)
        }
        _ => None,
    }
}

fn typography_extra_utility(cls: &str, theme: &TailwindTheme) -> Option<String> {
    let s = match cls {
        "italic" => Some("font-style: italic;"),
        "not-italic" => Some("font-style: normal;"),
        "overline" => Some("text-decoration-line: overline;"),
        "no-underline" => Some("text-decoration-line: none;"),
        "underline-offset-auto" => Some("text-underline-offset: auto;"),
        "whitespace-break-spaces" => Some("white-space: break-spaces;"),
        "break-keep" => Some("word-break: keep-all;"),
        "break-words" => Some("overflow-wrap: break-word;"),
        "break-all" => Some("word-break: break-all;"),
        "break-normal" => Some("overflow-wrap: normal; word-break: normal;"),
        _ => None,
    };
    if let Some(s) = s {
        return Some(s.into());
    }
    if let Some(rest) = cls.strip_prefix("underline-offset-") {
        if let Some(v) = unwrap_arbitrary(rest) {
            return Some(format!("text-underline-offset: {v};"));
        }
        if atoi(rest).is_some() {
            if rest == "0" {
                return Some("text-underline-offset: 0px;".into());
            }
            return Some(format!("text-underline-offset: {rest}px;"));
        }
    }
    if let Some(rest) = cls.strip_prefix("indent-") {
        if let Some(v) = unwrap_arbitrary(rest) {
            return Some(format!("text-indent: {v};"));
        }
        if parse_float(rest).is_some() {
            return Some(format!("text-indent: {};", spacing_value(rest, theme)));
        }
    }
    if let Some(rest) = cls.strip_prefix("decoration-") {
        let (base, m) = split_color_modifier(rest);
        if is_arbitrary(base) {
            let (v, typ) = arb_type(base, &["color", "length", "percentage"]).unwrap_or_default();
            if typ == "length" || typ == "percentage" {
                if !m.is_empty() {
                    return None;
                }
                return Some(format!("text-decoration-thickness: {v};"));
            }
            return arb_color(rest).map(|c| format!("text-decoration-color: {c};"));
        }
        if matches!(rest, "solid" | "double" | "dotted" | "dashed" | "wavy") {
            return Some(format!("text-decoration-style: {rest};"));
        }
        if atoi(rest).is_some() {
            return Some(format!("text-decoration-thickness: {rest}px;"));
        }
        if rest == "from-font" {
            return Some("text-decoration-thickness: from-font;".into());
        }
        if rest == "auto" {
            return Some("text-decoration-thickness: auto;".into());
        }
        let (key, alpha) = split_color_modifier(rest);
        if let Some(v) = color_value(key, alpha, theme) {
            return Some(format!("text-decoration-color: {v};"));
        }
    }
    if let Some(rest) = cls.strip_prefix("font-stretch-") {
        if let Some(v) = unwrap_arbitrary(rest) {
            return Some(format!("font-stretch: {v};"));
        }
        if matches!(
            rest,
            "ultra-condensed"
                | "extra-condensed"
                | "condensed"
                | "semi-condensed"
                | "normal"
                | "semi-expanded"
                | "expanded"
                | "extra-expanded"
                | "ultra-expanded"
        ) || rest.ends_with('%')
        {
            return Some(format!("font-stretch: {rest};"));
        }
    }
    if let Some((var, val)) = font_variant_numeric(cls) {
        return Some(format!(
            "--tw-{var}: {val}; font-variant-numeric: var(--tw-ordinal,) var(--tw-slashed-zero,) var(--tw-numeric-figure,) var(--tw-numeric-spacing,) var(--tw-numeric-fraction,);"
        ));
    }
    for root in ["font-features-", "font-feature-settings-"] {
        if let Some(rest) = cls.strip_prefix(root)
            && let Some((v, _)) = arbitrary_value(rest)
        {
            return Some(format!("font-feature-settings: {v};"));
        }
    }
    if matches!(cls, "hyphens-none" | "hyphens-manual" | "hyphens-auto") {
        let v = &cls["hyphens-".len()..];
        return Some(format!("-webkit-hyphens: {v}; hyphens: {v};"));
    }
    if let Some(rest) = cls.strip_prefix("list-image-")
        && let Some(v) = unwrap_arbitrary(rest)
    {
        if v == "none" {
            return Some("list-style-image: none;".into());
        }
        return Some(format!("list-style-image: {v};"));
    }
    if cls == "list-image-none" {
        return Some("list-style-image: none;".into());
    }
    None
}

fn interactivity_utility(cls: &str, theme: &TailwindTheme) -> Option<String> {
    let s = match cls {
        "resize-none" => Some("resize: none;"),
        "resize" => Some("resize: both;"),
        "resize-x" => Some("resize: horizontal;"),
        "resize-y" => Some("resize: vertical;"),
        _ => None,
    };
    if let Some(s) = s {
        return Some(s.into());
    }
    if let Some(rest) = cls.strip_prefix("touch-") {
        match rest {
            "auto" => return Some("touch-action: auto;".into()),
            "none" => return Some("touch-action: none;".into()),
            "manipulation" => return Some("touch-action: manipulation;".into()),
            _ => {}
        }
    }
    if let Some(rest) = cls.strip_prefix("will-change-") {
        if let Some(v) = unwrap_arbitrary(rest) {
            return Some(format!("will-change: {v};"));
        }
        match rest {
            "auto" => return Some("will-change: auto;".into()),
            "scroll" => return Some("will-change: scroll-position;".into()),
            "contents" => return Some("will-change: contents;".into()),
            "transform" => return Some("will-change: transform;".into()),
            _ => {}
        }
    }
    if let Some(rest) = cls.strip_prefix("accent-") {
        if let Some((inner, _)) = arbitrary_value(rest) {
            return Some(format!("accent-color: {inner};"));
        }
        if rest == "auto" {
            return Some("accent-color: auto;".into());
        }
        let (key, alpha) = split_color_modifier(rest);
        if let Some(v) = color_value(key, alpha, theme) {
            return Some(format!("accent-color: {v};"));
        }
    }
    if let Some(rest) = cls.strip_prefix("caret-") {
        if let Some((inner, _)) = arbitrary_value(rest) {
            return Some(format!("caret-color: {inner};"));
        }
        let (key, alpha) = split_color_modifier(rest);
        if let Some(v) = color_value(key, alpha, theme) {
            return Some(format!("caret-color: {v};"));
        }
    }
    if let Some(rest) = cls.strip_prefix("scheme-")
        && matches!(
            rest,
            "normal" | "light" | "dark" | "light-dark" | "only-light" | "only-dark"
        )
    {
        return Some(format!("color-scheme: {};", rest.replacen('-', " ", 1)));
    }
    if let Some(rest) = cls.strip_prefix("field-sizing-")
        && (rest == "fixed" || rest == "content")
    {
        return Some(format!("field-sizing: {rest};"));
    }
    match cls {
        "scroll-auto" => Some("scroll-behavior: auto;".into()),
        "scroll-smooth" => Some("scroll-behavior: smooth;".into()),
        _ => None,
    }
}

fn transform_3d_utility(cls: &str) -> Option<String> {
    if let Some(rest) = cls.strip_prefix("perspective-") {
        if let Some(v) = unwrap_arbitrary(rest) {
            return Some(format!("perspective: {v};"));
        }
        let s = match rest {
            "dramatic" => Some("perspective: 100px;"),
            "near" => Some("perspective: 300px;"),
            "normal" => Some("perspective: 500px;"),
            "midrange" => Some("perspective: 800px;"),
            "distant" => Some("perspective: 1200px;"),
            "none" => Some("perspective: none;"),
            _ => None,
        };
        if let Some(s) = s {
            return Some(s.into());
        }
    }
    if let Some(rest) = cls.strip_prefix("perspective-origin-") {
        if let Some(v) = unwrap_arbitrary(rest) {
            return Some(format!("perspective-origin: {v};"));
        }
        if matches!(
            rest,
            "center"
                | "top"
                | "bottom"
                | "left"
                | "right"
                | "top-left"
                | "top-right"
                | "bottom-left"
                | "bottom-right"
        ) {
            return Some(format!("perspective-origin: {};", rest.replace('-', " ")));
        }
    }
    match cls {
        "transform-3d" => return Some("transform-style: preserve-3d;".into()),
        "transform-flat" => return Some("transform-style: flat;".into()),
        _ => {}
    }
    if let Some(rest) = cls.strip_prefix("transform-style-") {
        match rest {
            "3d" => return Some("transform-style: preserve-3d;".into()),
            "flat" => return Some("transform-style: flat;".into()),
            _ => {}
        }
    }
    if let Some(rest) = cls.strip_prefix("backface-") {
        match rest {
            "visible" => return Some("backface-visibility: visible;".into()),
            "hidden" => return Some("backface-visibility: hidden;".into()),
            _ => {}
        }
    }
    if let Some(rest) = cls.strip_prefix("zoom-") {
        if let Some(v) = unwrap_arbitrary(rest) {
            return Some(format!("zoom: {v};"));
        }
        if parse_float(rest).is_some() {
            return Some(format!("zoom: {};", scale_factor(rest)));
        }
    }
    None
}

fn border_extra_utility(cls: &str, theme: &TailwindTheme) -> Option<String> {
    const COMPOSE: &str =
        " border-spacing: var(--tw-border-spacing-x,0) var(--tw-border-spacing-y,0);";
    if let Some(rest) = cls.strip_prefix("border-spacing-x-") {
        let v = unwrap_arbitrary(rest).unwrap_or_else(|| spacing_value(rest, theme));
        return Some(format!("--tw-border-spacing-x: {v};{COMPOSE}"));
    }
    if let Some(rest) = cls.strip_prefix("border-spacing-y-") {
        let v = unwrap_arbitrary(rest).unwrap_or_else(|| spacing_value(rest, theme));
        return Some(format!("--tw-border-spacing-y: {v};{COMPOSE}"));
    }
    if let Some(rest) = cls.strip_prefix("border-spacing-") {
        let mut v = spacing_value(rest, theme);
        if let Some(a) = unwrap_arbitrary(rest) {
            v = a;
        }
        return Some(format!(
            "--tw-border-spacing-x: {v}; --tw-border-spacing-y: {v};{COMPOSE}"
        ));
    }
    None
}

/// animationUtility resolves animate-*.
pub fn animation_utility(cls: &str, theme: &TailwindTheme) -> Option<String> {
    let rest = cls.strip_prefix("animate-")?;
    if rest.is_empty() {
        return None;
    }
    if rest == "none" {
        return Some("animation: none;".into());
    }
    if let Some(v) = unwrap_arbitrary(rest) {
        return Some(format!("animation: {v};"));
    }
    let v = animation_value(rest, theme)?;
    Some(format!(
        "animation: {};",
        theme.theme_ref(&format!("animate-{rest}"), &v)
    ))
}
