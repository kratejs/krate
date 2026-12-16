//! Go tw_v4_layout.go: spacing, sizing, inset, grid lines, aspect ratio,
//! flex shorthand and the static keyword utilities.

use super::gostr::{StrMap, atoi_clamped, parse_float};
use super::legacy::{fraction_percent, named_spacing, spacing_value};
use super::theme::TailwindTheme;
use super::util::{
    format_num, is_digits, negate_length, plain_number, spacing_multiple, unwrap_arbitrary,
};
use super::variant::wrap_at_rules;

const TW_CONTAINER_SIZES: &[(&str, &str)] = &[
    ("3xs", "16rem"),
    ("2xs", "18rem"),
    ("xs", "20rem"),
    ("sm", "24rem"),
    ("md", "28rem"),
    ("lg", "32rem"),
    ("xl", "36rem"),
    ("2xl", "42rem"),
    ("3xl", "48rem"),
    ("4xl", "56rem"),
    ("5xl", "64rem"),
    ("6xl", "72rem"),
    ("7xl", "80rem"),
];

/// The default container widths (also Go containerScreens).
pub fn default_container(name: &str) -> Option<&'static str> {
    TW_CONTAINER_SIZES
        .iter()
        .find(|(k, _)| *k == name)
        .map(|(_, v)| *v)
}

/// containerScreens as a map.
pub fn container_screens() -> StrMap {
    TW_CONTAINER_SIZES
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

/// containerSize resolves a container size name against the theme.
pub fn container_size(name: &str, theme: &TailwindTheme) -> Option<String> {
    if let Some(v) = theme.containers.get(name)
        && !v.is_empty()
    {
        return Some(v.clone());
    }
    default_container(name).map(str::to_string)
}

fn container_utility_size(name: &str, theme: &TailwindTheme) -> Option<String> {
    let v = container_size(name, theme);
    let r = theme.theme_ref(&format!("container-{name}"), v.as_deref().unwrap_or(""));
    v.map(|_| r)
}

struct SpacingRoot {
    root: &'static str,
    prop: &'static str,
    auto: bool,
    frac: bool,
    neg: bool,
}

const fn sr(
    root: &'static str,
    prop: &'static str,
    auto: bool,
    frac: bool,
    neg: bool,
) -> SpacingRoot {
    SpacingRoot {
        root,
        prop,
        auto,
        frac,
        neg,
    }
}

const SPACING_ROOTS: &[SpacingRoot] = &[
    sr("inset-bs", "inset-block-start", true, true, true),
    sr("inset-be", "inset-block-end", true, true, true),
    sr("inset-x", "inset-inline", true, true, true),
    sr("inset-y", "inset-block", true, true, true),
    sr("inset-s", "inset-inline-start", true, true, true),
    sr("inset-e", "inset-inline-end", true, true, true),
    sr("inset", "inset", true, true, true),
    sr("top", "top", true, true, true),
    sr("right", "right", true, true, true),
    sr("bottom", "bottom", true, true, true),
    sr("left", "left", true, true, true),
    sr("start", "inset-inline-start", true, true, true),
    sr("end", "inset-inline-end", true, true, true),
    sr("mbs", "margin-block-start", true, false, true),
    sr("mbe", "margin-block-end", true, false, true),
    sr("mx", "margin-inline", true, false, true),
    sr("my", "margin-block", true, false, true),
    sr("mt", "margin-top", true, false, true),
    sr("mr", "margin-right", true, false, true),
    sr("mb", "margin-bottom", true, false, true),
    sr("ml", "margin-left", true, false, true),
    sr("ms", "margin-inline-start", true, false, true),
    sr("me", "margin-inline-end", true, false, true),
    sr("m", "margin", true, false, true),
    sr("pbs", "padding-block-start", false, false, false),
    sr("pbe", "padding-block-end", false, false, false),
    sr("px", "padding-inline", false, false, false),
    sr("py", "padding-block", false, false, false),
    sr("pt", "padding-top", false, false, false),
    sr("pr", "padding-right", false, false, false),
    sr("pb", "padding-bottom", false, false, false),
    sr("pl", "padding-left", false, false, false),
    sr("ps", "padding-inline-start", false, false, false),
    sr("pe", "padding-inline-end", false, false, false),
    sr("p", "padding", false, false, false),
    sr("gap-x", "column-gap", false, false, false),
    sr("gap-y", "row-gap", false, false, false),
    sr("gap", "gap", false, false, false),
    sr("indent", "text-indent", false, false, true),
    sr("scroll-mt", "scroll-margin-top", false, false, true),
    sr("scroll-mr", "scroll-margin-right", false, false, true),
    sr("scroll-mb", "scroll-margin-bottom", false, false, true),
    sr("scroll-ml", "scroll-margin-left", false, false, true),
    sr(
        "scroll-ms",
        "scroll-margin-inline-start",
        false,
        false,
        true,
    ),
    sr("scroll-me", "scroll-margin-inline-end", false, false, true),
    sr(
        "scroll-mbs",
        "scroll-margin-block-start",
        false,
        false,
        true,
    ),
    sr("scroll-mbe", "scroll-margin-block-end", false, false, true),
    sr("scroll-mx", "scroll-margin-inline", false, false, true),
    sr("scroll-my", "scroll-margin-block", false, false, true),
    sr("scroll-m", "scroll-margin", false, false, true),
    sr("scroll-pt", "scroll-padding-top", false, false, false),
    sr("scroll-pr", "scroll-padding-right", false, false, false),
    sr("scroll-pb", "scroll-padding-bottom", false, false, false),
    sr("scroll-pl", "scroll-padding-left", false, false, false),
    sr(
        "scroll-ps",
        "scroll-padding-inline-start",
        false,
        false,
        false,
    ),
    sr(
        "scroll-pe",
        "scroll-padding-inline-end",
        false,
        false,
        false,
    ),
    sr(
        "scroll-pbs",
        "scroll-padding-block-start",
        false,
        false,
        false,
    ),
    sr(
        "scroll-pbe",
        "scroll-padding-block-end",
        false,
        false,
        false,
    ),
    sr("scroll-px", "scroll-padding-inline", false, false, false),
    sr("scroll-py", "scroll-padding-block", false, false, false),
    sr("scroll-p", "scroll-padding", false, false, false),
];

fn cut_root<'a>(cls: &'a str, root: &str) -> Option<&'a str> {
    cls.strip_prefix(root)?.strip_prefix('-')
}

/// spacingUtility resolves margin, padding, inset, gap and indent.
pub fn spacing_utility(cls: &str, neg: bool, theme: &TailwindTheme) -> Option<String> {
    for r in SPACING_ROOTS {
        let Some(key) = cut_root(cls, r.root) else {
            continue;
        };
        if key.is_empty() {
            continue;
        }
        if neg && !r.neg {
            return None;
        }
        let mut v = String::new();
        if r.auto && key == "auto" {
            v = "auto".into();
        } else if r.frac && key == "full" {
            v = "100%".into();
        } else {
            if let Some(inner) = unwrap_arbitrary(key) {
                v = inner;
            } else if r.frac
                && let Some(pct) = fraction_percent(key)
            {
                v = pct;
            }
            if v.is_empty() {
                v = spacing_value(key, theme);
            }
        }
        if v.is_empty() {
            continue;
        }
        if neg {
            v = negate_length(&v);
        }
        return Some(format!("{}: {v};", r.prop));
    }
    None
}

/// sizeValue resolves a sizing key for width/height style properties.
pub fn size_value(kind: &str, key: &str, theme: &TailwindTheme) -> Option<String> {
    if let Some(v) = unwrap_arbitrary(key) {
        return Some(v);
    }
    let is_h = kind == "h" || kind == "min-h" || kind == "max-h";
    match kind {
        "max-w" => {
            if let Some(v) = theme.containers.get(key)
                && !v.is_empty()
            {
                return Some(theme.theme_ref(&format!("container-{key}"), v));
            }
            if let Some(v) = theme.max_width.get(key)
                && !key.starts_with("screen-")
            {
                return Some(theme.theme_ref(&format!("container-{key}"), v));
            }
        }
        "min-w" => {
            if let Some(v) = theme.min_width.get(key) {
                return Some(v.clone());
            }
        }
        _ => {}
    }
    match key {
        "auto" => {
            if kind == "max-w" || kind == "max-h" {
                return None;
            }
            return Some("auto".into());
        }
        "none" => {
            if kind == "max-w" || kind == "max-h" {
                return Some("none".into());
            }
            return None;
        }
        "full" => return Some("100%".into()),
        "px" => return Some("1px".into()),
        "min" => return Some("min-content".into()),
        "max" => return Some("max-content".into()),
        "fit" => return Some("fit-content".into()),
        "screen" => {
            if is_h {
                return Some("100vh".into());
            }
            if kind != "basis" && kind != "size" {
                return Some("100vw".into());
            }
        }
        "svh" | "lvh" | "dvh" | "svw" | "lvw" | "dvw" => {
            if kind != "basis" {
                return Some(format!("100{key}"));
            }
        }
        "lh" => {
            if is_h {
                return Some("1lh".into());
            }
        }
        "prose" => {
            if kind == "max-w" {
                return Some("65ch".into());
            }
        }
        _ => {}
    }
    if kind == "max-w"
        && let Some(bp) = key.strip_prefix("screen-")
        && let Some(w) = theme.screens.get(bp)
    {
        return Some(w.clone());
    }
    if (kind == "w" || kind == "min-w" || kind == "max-w" || kind == "basis")
        && let Some(v) = container_utility_size(key, theme)
    {
        return Some(v);
    }
    if let Some(pct) = fraction_percent(key) {
        return Some(pct);
    }
    if let Some(v) = theme.sizing.get(key)
        && !(plain_number(key) && has_custom_unit(theme))
    {
        return Some(v.clone());
    }
    if let Some(v) = named_spacing(key, theme) {
        return Some(v);
    }
    spacing_multiple(key, theme)
}

const SIZE_PROPS: &[(&str, &str, &[&str])] = &[
    ("min-w", "min-w", &["min-width"]),
    ("min-h", "min-h", &["min-height"]),
    ("max-w", "max-w", &["max-width"]),
    ("max-h", "max-h", &["max-height"]),
    ("min-inline", "min-w", &["min-inline-size"]),
    ("min-block", "min-h", &["min-block-size"]),
    ("max-inline", "max-w", &["max-inline-size"]),
    ("max-block", "max-h", &["max-block-size"]),
    ("inline", "w", &["inline-size"]),
    ("block", "h", &["block-size"]),
    ("size", "size", &["width", "height"]),
    ("basis", "basis", &["flex-basis"]),
    ("w", "w", &["width"]),
    ("h", "h", &["height"]),
];

/// sizeUtility resolves w-*, h-*, min-*, max-*, size-* and basis-*.
pub fn size_utility(cls: &str, theme: &TailwindTheme) -> Option<String> {
    for (root, kind, props) in SIZE_PROPS {
        let Some(key) = cut_root(cls, root) else {
            continue;
        };
        if key.is_empty() {
            continue;
        }
        let v = size_value(kind, key, theme)?;
        let parts: Vec<String> = props.iter().map(|p| format!("{p}: {v};")).collect();
        return Some(parts.join(" "));
    }
    None
}

/// containerMarker is returned by generateCSS for the `container` utility.
pub const CONTAINER_MARKER: &str = "@@container";

/// containerRules builds the container utility.
pub fn container_rules(sel: &str, ats: &[String], theme: &TailwindTheme) -> String {
    let mut bps: Vec<(f64, &String)> = theme
        .screens
        .values()
        .map(|w| (css_length_px(w), w))
        .collect();
    bps.sort_by(|a, b| {
        if a.0 != b.0 {
            return a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal);
        }
        a.1.cmp(b.1)
    });
    let mut parts = vec![wrap_at_rules(sel, "width: 100%;", ats)];
    for (_, raw) in bps {
        let mut inner: Vec<String> = ats.to_vec();
        inner.push(format!("@media (min-width: {raw})"));
        parts.push(wrap_at_rules(sel, &format!("max-width: {raw};"), &inner));
    }
    parts.join("\n")
}

/// cssLengthPx converts a px/rem/em length to pixels for ordering only.
pub fn css_length_px(v: &str) -> f64 {
    let mut v = v.trim();
    let mut mult = 1.0;
    if let Some(r) = v.strip_suffix("rem") {
        v = r;
        mult = 16.0;
    } else if let Some(r) = v.strip_suffix("em") {
        v = r;
        mult = 16.0;
    } else if let Some(r) = v.strip_suffix("px") {
        v = r;
    }
    match parse_float(v) {
        Some(f) => f * mult,
        None => 0.0,
    }
}

/// gridLineUtility resolves col-*/row-* values.
pub fn grid_line_utility(cls: &str, neg: bool) -> Option<String> {
    let (axis, rest) = if let Some(r) = cls.strip_prefix("col-") {
        ("column", r)
    } else if let Some(r) = cls.strip_prefix("row-") {
        ("row", r)
    } else {
        return None;
    };
    let prop = format!("grid-{axis}");
    let num = |v: &str| -> Option<String> {
        if let Some(inner) = unwrap_arbitrary(v) {
            return Some(inner);
        }
        if is_digits(v) {
            return Some(v.to_string());
        }
        None
    };
    if rest == "auto" && !neg {
        return Some(format!("{prop}: auto;"));
    }
    if rest == "span-full" && !neg {
        return Some(format!("{prop}: 1 / -1;"));
    }
    if rest.starts_with("span-") && !neg {
        if let Some(v) = num(&rest[5..]) {
            return Some(format!("{prop}: span {v} / span {v};"));
        }
        return None;
    }
    if rest.starts_with("start-") || rest.starts_with("end-") {
        let (side, val) = rest.split_once('-').unwrap_or((rest, ""));
        if val == "auto" && !neg {
            return Some(format!("{prop}-{side}: auto;"));
        }
        if let Some(mut v) = num(val) {
            if neg {
                v = negate_length(&v);
            }
            return Some(format!("{prop}-{side}: {v};"));
        }
        return None;
    }
    if let Some(mut v) = unwrap_arbitrary(rest) {
        if neg {
            v = format!("calc({v} * -1)");
        }
        return Some(format!("{prop}: {v};"));
    }
    None
}

/// flexUtility resolves flex-*, grow-* and shrink-* values.
pub fn flex_utility(cls: &str) -> Option<String> {
    if let Some(key) = cls.strip_prefix("flex-") {
        if is_digits(key) {
            return Some(format!("flex: {key};"));
        }
        if let Some(v) = unwrap_arbitrary(key) {
            return Some(format!("flex: {v};"));
        }
        if fraction_percent(key).is_some() {
            let (a, b) = key.split_once('/').unwrap_or((key, ""));
            return Some(format!("flex: calc({a}/{b} * 100%);"));
        }
    }
    for (root, prop) in [
        ("grow", "flex-grow"),
        ("shrink", "flex-shrink"),
        ("flex-grow", "flex-grow"),
        ("flex-shrink", "flex-shrink"),
    ] {
        if let Some(key) = cut_root(cls, root) {
            if is_digits(key) {
                return Some(format!("{prop}: {key};"));
            }
            if let Some(v) = unwrap_arbitrary(key) {
                return Some(format!("{prop}: {v};"));
            }
        }
    }
    None
}

/// aspectUtility.
pub fn aspect_utility(cls: &str) -> Option<String> {
    let key = cls.strip_prefix("aspect-")?;
    match key {
        "auto" => return Some("aspect-ratio: auto;".into()),
        "square" => return Some("aspect-ratio: 1 / 1;".into()),
        "video" => return Some("aspect-ratio: 16 / 9;".into()),
        _ => {}
    }
    if let Some(v) = unwrap_arbitrary(key) {
        return Some(format!("aspect-ratio: {v};"));
    }
    if let Some((a, b)) = key.split_once('/')
        && plain_number(a)
        && plain_number(b)
    {
        return Some(format!("aspect-ratio: {a}/{b};"));
    }
    None
}

/// gridAutoUtility.
pub fn grid_auto_utility(cls: &str) -> Option<String> {
    for (root, prop) in [
        ("auto-cols-", "grid-auto-columns"),
        ("auto-rows-", "grid-auto-rows"),
    ] {
        let Some(key) = cls.strip_prefix(root) else {
            continue;
        };
        match key {
            "auto" => return Some(format!("{prop}: auto;")),
            "min" => return Some(format!("{prop}: min-content;")),
            "max" => return Some(format!("{prop}: max-content;")),
            "fr" => return Some(format!("{prop}: minmax(0, 1fr);")),
            _ => {}
        }
        if let Some(v) = unwrap_arbitrary(key) {
            return Some(format!("{prop}: {v};"));
        }
    }
    None
}

/// gridTemplateUtility.
pub fn grid_template_utility(cls: &str) -> Option<String> {
    for (root, prop) in [
        ("grid-cols-", "grid-template-columns"),
        ("grid-rows-", "grid-template-rows"),
    ] {
        let Some(key) = cls.strip_prefix(root) else {
            continue;
        };
        if key == "none" || key == "subgrid" {
            return Some(format!("{prop}: {key};"));
        }
        if is_digits(key) {
            return Some(format!("{prop}: repeat({key}, minmax(0, 1fr));"));
        }
        if let Some(v) = unwrap_arbitrary(key) {
            return Some(format!("{prop}: {v};"));
        }
    }
    None
}

/// staticUtilities.
pub fn static_utility(cls: &str) -> Option<String> {
    const TOUCH: &str = "touch-action: var(--tw-pan-x,) var(--tw-pan-y,) var(--tw-pinch-zoom,);";
    let s = match cls {
        "collapse" => "visibility: collapse;",
        "underline" => "text-decoration-line: underline;",
        "line-through" => "text-decoration-line: line-through;",
        "appearance-auto" => "appearance: auto;",
        "align-sub" => "vertical-align: sub;",
        "align-super" => "vertical-align: super;",
        "antialiased" => "-webkit-font-smoothing: antialiased; -moz-osx-font-smoothing: grayscale;",
        "subpixel-antialiased" => "-webkit-font-smoothing: auto; -moz-osx-font-smoothing: auto;",
        "text-balance" => "text-wrap: balance;",
        "text-pretty" => "text-wrap: pretty;",
        "text-wrap" => "text-wrap: wrap;",
        "text-nowrap" => "text-wrap: nowrap;",
        "text-start" => "text-align: start;",
        "text-end" => "text-align: end;",
        "overflow-clip" => "overflow: clip;",
        "overflow-x-clip" => "overflow-x: clip;",
        "overflow-y-clip" => "overflow-y: clip;",
        "table-caption" => "display: table-caption;",
        "table-cell" => "display: table-cell;",
        "table-column" => "display: table-column;",
        "table-column-group" => "display: table-column-group;",
        "table-footer-group" => "display: table-footer-group;",
        "table-header-group" => "display: table-header-group;",
        "table-row" => "display: table-row;",
        "table-row-group" => "display: table-row-group;",
        "wrap-anywhere" => "overflow-wrap: anywhere;",
        "wrap-break-word" => "overflow-wrap: break-word;",
        "wrap-normal" => "overflow-wrap: normal;",
        "content-normal" => "align-content: normal;",
        "content-none" => "--tw-content: none; content: none;",
        "justify-normal" => "justify-content: normal;",
        "justify-stretch" => "justify-content: stretch;",
        "justify-items-normal" => "justify-items: normal;",
        "line-clamp-none" => {
            "overflow: visible; display: block; -webkit-box-orient: horizontal; -webkit-line-clamp: unset;"
        }
        "list-none" => "list-style-type: none;",
        "list-disc" => "list-style-type: disc;",
        "list-decimal" => "list-style-type: decimal;",
        "select-none" => "-webkit-user-select: none; user-select: none;",
        "select-text" => "-webkit-user-select: text; user-select: text;",
        "select-all" => "-webkit-user-select: all; user-select: all;",
        "select-auto" => "-webkit-user-select: auto; user-select: auto;",
        "sr-only" => {
            "position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; border-width: 0;"
        }
        "not-sr-only" => {
            "position: static; width: auto; height: auto; padding: 0; margin: 0; overflow: visible; clip-path: none; white-space: normal;"
        }
        "touch-pan-x" => return Some(format!("--tw-pan-x: pan-x; {TOUCH}")),
        "touch-pan-left" => return Some(format!("--tw-pan-x: pan-left; {TOUCH}")),
        "touch-pan-right" => return Some(format!("--tw-pan-x: pan-right; {TOUCH}")),
        "touch-pan-y" => return Some(format!("--tw-pan-y: pan-y; {TOUCH}")),
        "touch-pan-up" => return Some(format!("--tw-pan-y: pan-up; {TOUCH}")),
        "touch-pan-down" => return Some(format!("--tw-pan-y: pan-down; {TOUCH}")),
        "touch-pinch-zoom" => return Some(format!("--tw-pinch-zoom: pinch-zoom; {TOUCH}")),
        _ => return None,
    };
    Some(s.into())
}

/// alignmentUtility adds the v4 safe/last-baseline alignment keywords.
pub fn alignment_utility(cls: &str) -> Option<String> {
    let s = match cls {
        "items-center-safe" => "align-items: safe center;",
        "items-end-safe" => "align-items: safe flex-end;",
        "items-baseline-last" => "align-items: last baseline;",
        "self-center-safe" => "align-self: safe center;",
        "self-end-safe" => "align-self: safe flex-end;",
        "self-baseline-last" => "align-self: last baseline;",
        "justify-center-safe" => "justify-content: safe center;",
        "justify-end-safe" => "justify-content: safe flex-end;",
        "justify-items-center-safe" => "justify-items: safe center;",
        "justify-items-end-safe" => "justify-items: safe end;",
        "justify-self-center-safe" => "justify-self: safe center;",
        "justify-self-end-safe" => "justify-self: safe flex-end;",
        "content-baseline-last" => "align-content: last baseline;",
        _ => return None,
    };
    Some(s.into())
}

fn is_cursor_name(k: &str) -> bool {
    matches!(
        k,
        "auto"
            | "default"
            | "pointer"
            | "wait"
            | "text"
            | "move"
            | "help"
            | "not-allowed"
            | "none"
            | "context-menu"
            | "progress"
            | "cell"
            | "crosshair"
            | "vertical-text"
            | "alias"
            | "copy"
            | "no-drop"
            | "grab"
            | "grabbing"
            | "all-scroll"
            | "col-resize"
            | "row-resize"
            | "n-resize"
            | "e-resize"
            | "s-resize"
            | "w-resize"
            | "ne-resize"
            | "nw-resize"
            | "se-resize"
            | "sw-resize"
            | "ew-resize"
            | "ns-resize"
            | "nesw-resize"
            | "nwse-resize"
            | "zoom-in"
            | "zoom-out"
    )
}

/// miscValueUtility resolves single-property utilities.
pub fn misc_value_utility(cls: &str, neg: bool) -> Option<String> {
    if let Some(key) = cls.strip_prefix("cursor-")
        && !neg
    {
        if is_cursor_name(key) {
            return Some(format!("cursor: {key};"));
        }
        if let Some(v) = unwrap_arbitrary(key) {
            return Some(format!("cursor: {v};"));
        }
        return None;
    }
    if let Some(key) = cls.strip_prefix("line-clamp-")
        && !neg
    {
        const LC: &str = "overflow: hidden; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: ";
        if is_digits(key) {
            return Some(format!("{LC}{key};"));
        }
        if let Some(v) = unwrap_arbitrary(key) {
            return Some(format!("{LC}{v};"));
        }
        return None;
    }
    if let Some(key) = cls.strip_prefix("list-")
        && !neg
    {
        match key {
            "inside" => return Some("list-style-position: inside;".into()),
            "outside" => return Some("list-style-position: outside;".into()),
            _ => {}
        }
        if key.starts_with("image-") {
            return None;
        }
        if let Some(v) = unwrap_arbitrary(key) {
            return Some(format!("list-style-type: {v};"));
        }
        return None;
    }
    if let Some(key) = cls.strip_prefix("align-")
        && !neg
    {
        if let Some(v) = unwrap_arbitrary(key) {
            return Some(format!("vertical-align: {v};"));
        }
        return None;
    }
    if let Some(key) = cls.strip_prefix("order-") {
        let mut v = String::new();
        if is_digits(key) {
            v = key.to_string();
        } else if key == "first" && !neg {
            return Some("order: -9999;".into());
        } else if key == "last" && !neg {
            return Some("order: 9999;".into());
        } else if key == "none" && !neg {
            return Some("order: 0;".into());
        } else if let Some(inner) = unwrap_arbitrary(key) {
            v = inner;
        }
        if v.is_empty() {
            return None;
        }
        if neg {
            v = negate_length(&v);
        }
        return Some(format!("order: {v};"));
    }
    if let Some(key) = cls.strip_prefix("z-") {
        let mut v = String::new();
        if is_digits(key) {
            v = key.to_string();
        } else if key == "auto" && !neg {
            return Some("z-index: auto;".into());
        } else if let Some(inner) = unwrap_arbitrary(key) {
            v = inner;
        }
        if v.is_empty() {
            return None;
        }
        if neg {
            v = negate_length(&v);
        }
        return Some(format!("z-index: {v};"));
    }
    if let Some(key) = cls.strip_prefix("opacity-")
        && !neg
    {
        if is_digits(key) {
            let (n, _) = atoi_clamped(key).unwrap_or((0, true));
            if n <= 100 {
                return Some(format!("opacity: {};", format_num(n as f64 / 100.0)));
            }
            return None;
        }
        if let Some(v) = unwrap_arbitrary(key) {
            return Some(format!("opacity: {v};"));
        }
        return None;
    }
    None
}

/// hasCustomUnit.
pub fn has_custom_unit(theme: &TailwindTheme) -> bool {
    let u = theme.spacing_unit.trim();
    theme.live_vars.contains("spacing") || (!u.is_empty() && u != "0.25rem")
}
