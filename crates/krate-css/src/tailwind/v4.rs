//! Tailwind v4 utility dispatch (Go tw_v4.go), filter functions
//! (tw_v4_filter.go) and the remaining small families (tw_v4_more.go).

use std::sync::LazyLock;

use regex::Regex;

use super::extra::{animation_utility, apply_filter};
use super::keyframes::TW_PROPERTY_BY_NAME;
use super::theme::TailwindTheme;
use super::util::{
    arb_color, is_arbitrary, is_digits, normalize_arbitrary, plain_number, split_color_modifier,
    unwrap_arbitrary,
};

pub use super::v4_color::{
    BOX_SHADOW_SCALE, background_gradient_utility, border_utility, color_of, colorize_shadow,
    divide_utility, gradient_stop_utility, is_sibling_utility, outline_utility, ring_utility,
    shadow_utility, space_utility,
};
pub use super::v4_layout::{
    CONTAINER_MARKER, alignment_utility, aspect_utility, container_rules, container_size,
    css_length_px, flex_utility, grid_auto_utility, grid_line_utility, grid_template_utility,
    has_custom_unit, misc_value_utility, size_utility, spacing_utility, static_utility,
};
pub use super::v4_mask::{mask_properties, mask_utility};
pub use super::v4_type::{
    DEFAULT_TRACKING, color_decl, font_utility, leading_utility, text_utility, tracking_utility,
    transform_utility, transition_utility,
};

/// v4Utility resolves the utility families that follow Tailwind v4
/// semantics. `Some` means handled, even when the CSS is empty.
pub fn v4_utility(cls: &str, theme: &TailwindTheme) -> Option<String> {
    v4_utility_raw(cls, theme).map(|c| add_var_fallbacks(&c))
}

fn v4_utility_raw(cls: &str, theme: &TailwindTheme) -> Option<String> {
    let mut neg = false;
    let mut base = cls;
    if base.starts_with('-') && base.len() > 1 && base.as_bytes()[1] != b'-' {
        neg = true;
        base = &base[1..];
    }
    if let Some(c) = arbitrary_property(cls) {
        return Some(c);
    }
    macro_rules! try_ {
        ($e:expr) => {
            if let Some(c) = $e {
                return Some(c);
            }
        };
    }
    try_!(mask_utility(base, neg, theme));
    try_!(more_utility(base, neg, theme));
    try_!(transform_utility(base, neg, theme));
    try_!(spacing_utility(base, neg, theme));
    try_!(space_utility(base, neg, theme));
    try_!(outline_utility(base, neg, theme));
    try_!(tracking_utility(base, neg, theme));
    try_!(misc_value_utility(base, neg));
    try_!(grid_line_utility(base, neg));
    try_!(filter_fn_utility(base, neg));
    try_!(background_gradient_utility(base, neg));
    if neg {
        return None;
    }
    if base == "container" {
        return Some(CONTAINER_MARKER.into());
    }
    try_!(static_utility(base));
    try_!(alignment_utility(base));
    try_!(size_utility(base, theme));
    try_!(grid_auto_utility(base));
    try_!(grid_template_utility(base));
    try_!(flex_utility(base));
    try_!(aspect_utility(base));
    try_!(shadow_utility(base, theme));
    try_!(ring_utility(base, theme));
    try_!(border_utility(base, theme));
    try_!(divide_utility(base, theme));
    try_!(gradient_stop_utility(base, theme));
    try_!(text_utility(base, theme));
    try_!(leading_utility(base, theme));
    try_!(font_utility(base, theme));
    try_!(animation_utility(base, theme));
    try_!(transition_utility(base));
    None
}

static ARBITRARY_PROP_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(--[A-Za-z0-9_-]+|-?[a-z][a-z0-9-]*)$").unwrap());
static BARE_TW_VAR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"var\((--tw-[a-z0-9-]+)\)").unwrap());

/// arbitraryProperty resolves `[property:value]` utilities.
pub fn arbitrary_property(cls: &str) -> Option<String> {
    let b = cls.as_bytes();
    if b.len() < 5 || b[0] != b'[' || b[b.len() - 1] != b']' {
        return None;
    }
    let (prop, val) = cls[1..cls.len() - 1].split_once(':')?;
    if val.is_empty() || !ARBITRARY_PROP_RE.is_match(prop) {
        return None;
    }
    Some(format!("{prop}: {};", normalize_arbitrary(val)))
}

/// addVarFallbacks gives bare var(--tw-x) an inline fallback.
pub fn add_var_fallbacks(css: &str) -> String {
    if !css.contains("var(--tw-") {
        return css.to_string();
    }
    BARE_TW_VAR_RE
        .replace_all(css, |c: &regex::Captures<'_>| {
            let name = &c[1];
            if let Some(p) = TW_PROPERTY_BY_NAME.get(name)
                && p.has_init
            {
                return format!("var({name}, {})", p.initial);
            }
            c[0].to_string()
        })
        .into_owned()
}

// tw_v4_filter.go

const FILTER_FN_NAMES: &[&str] = &[
    "brightness",
    "contrast",
    "grayscale",
    "hue-rotate",
    "invert",
    "opacity",
    "saturate",
    "sepia",
];

/// filterFnUtility.
pub fn filter_fn_utility(cls: &str, neg: bool) -> Option<String> {
    let mut cls = cls;
    let mut backdrop = false;
    if let Some(rest) = cls.strip_prefix("backdrop-") {
        backdrop = true;
        cls = rest;
    }
    for name in FILTER_FN_NAMES {
        let name = *name;
        if name == "opacity" && !backdrop {
            continue;
        }
        let mut arg;
        if cls == name {
            if name != "grayscale" && name != "invert" && name != "sepia" {
                continue;
            }
            arg = "100%".to_string();
        } else if let Some(key) = cls.strip_prefix(name).and_then(|r| r.strip_prefix('-')) {
            if let Some(v) = unwrap_arbitrary(key) {
                arg = v;
            } else if plain_number(key) {
                arg = format!("{key}%");
                if name == "hue-rotate" {
                    arg = format!("{key}deg");
                }
            } else {
                continue;
            }
        } else {
            continue;
        }
        if neg {
            if name != "hue-rotate" {
                return None;
            }
            arg = format!("calc({arg} * -1)");
        }
        return Some(apply_filter(name, &format!("{name}({arg})"), backdrop));
    }
    None
}

// tw_v4_more.go

fn more_static(cls: &str) -> Option<&'static str> {
    Some(match cls {
        "justify-baseline" => "justify-content: baseline;",
        "place-content-baseline" => "place-content: baseline;",
        "place-items-baseline" => "place-items: baseline;",
        "place-content-center-safe" => "place-content: safe center;",
        "place-content-end-safe" => "place-content: safe end;",
        "place-items-center-safe" => "place-items: safe center;",
        "place-items-end-safe" => "place-items: safe end;",
        "place-self-center-safe" => "place-self: safe center;",
        "place-self-end-safe" => "place-self: safe end;",
        "content-center-safe" => "align-content: safe center;",
        "content-end-safe" => "align-content: safe flex-end;",
        "break-inside-avoid-column" => "break-inside: avoid-column;",
        "overflow-x-visible" => "overflow-x: visible;",
        "overflow-y-visible" => "overflow-y: visible;",
        "normal-nums" => "font-variant-numeric: normal;",
        "translate-3d" => {
            "translate: var(--tw-translate-x) var(--tw-translate-y) var(--tw-translate-z);"
        }
        "scrollbar-auto" => "scrollbar-width: auto;",
        "scrollbar-thin" => "scrollbar-width: thin;",
        "scrollbar-none" => "scrollbar-width: none;",
        "scrollbar-gutter-auto" => "scrollbar-gutter: auto;",
        "scrollbar-gutter-stable" => "scrollbar-gutter: stable;",
        "scrollbar-gutter-both" => "scrollbar-gutter: stable both-edges;",
        "contain-none" => "contain: none;",
        "contain-content" => "contain: content;",
        "contain-strict" => "contain: strict;",
        "transform-border" => "transform-box: border-box;",
        "transform-content" => "transform-box: content-box;",
        "transform-fill" => "transform-box: fill-box;",
        "transform-stroke" => "transform-box: stroke-box;",
        "transform-view" => "transform-box: view-box;",
        "bg-top-left" => "background-position: left top;",
        "bg-top-right" => "background-position: right top;",
        "bg-bottom-left" => "background-position: left bottom;",
        "bg-bottom-right" => "background-position: right bottom;",
        "object-top-left" => "object-position: left top;",
        "object-top-right" => "object-position: right top;",
        "object-bottom-left" => "object-position: left bottom;",
        "object-bottom-right" => "object-position: right bottom;",
        "via-none" => "--tw-gradient-via-stops: initial;",
        "shadow-initial" => "--tw-shadow-color: initial;",
        "inset-shadow-initial" => "--tw-inset-shadow-color: initial;",
        "text-shadow-initial" => "--tw-text-shadow-color: initial;",
        _ => return None,
    })
}

const CONTAIN_COMPOSE: &str = "contain: var(--tw-contain-size,) var(--tw-contain-layout,) var(--tw-contain-paint,) var(--tw-contain-style,);";

/// moreUtility.
pub fn more_utility(cls: &str, neg: bool, theme: &TailwindTheme) -> Option<String> {
    if neg {
        if let Some(rest) = cls.strip_prefix("underline-offset-") {
            let v = match unwrap_arbitrary(rest) {
                Some(v) => v,
                None => {
                    if !is_digits(rest) {
                        return None;
                    }
                    format!("{rest}px")
                }
            };
            return Some(format!("text-underline-offset: calc({v} * -1);"));
        }
        return None;
    }
    if let Some(c) = more_static(cls) {
        return Some(c.into());
    }
    if matches!(
        cls,
        "contain-size"
            | "contain-layout"
            | "contain-paint"
            | "contain-style"
            | "contain-inline-size"
    ) {
        let kind = &cls["contain-".len()..];
        let name = if kind == "inline-size" { "size" } else { kind };
        return Some(format!("--tw-contain-{name}: {kind}; {CONTAIN_COMPOSE}"));
    }
    if let Some(rest) = cls.strip_prefix("contain-")
        && let Some(v) = unwrap_arbitrary(rest)
    {
        return Some(format!("contain: {v};"));
    }
    if let Some(rest) = cls.strip_prefix("tab-") {
        if let Some(v) = unwrap_arbitrary(rest) {
            return Some(format!("tab-size: {v};"));
        }
        if is_digits(rest) {
            return Some(format!("tab-size: {rest};"));
        }
        return None;
    }
    for part in ["thumb", "track"] {
        let Some(rest) = cls.strip_prefix(&format!("scrollbar-{part}-")) else {
            continue;
        };
        let mut c = color_of(rest, theme);
        let (base, _) = split_color_modifier(rest);
        if is_arbitrary(base) {
            c = arb_color(rest);
        }
        let c = c?;
        return Some(format!(
            "--tw-scrollbar-{part}: {c}; scrollbar-color: var(--tw-scrollbar-thumb) var(--tw-scrollbar-track);"
        ));
    }
    None
}
