//! The core utility chain of Go tailwind.go (generateCSS and its helpers).

use std::sync::LazyLock;

use regex::Regex;

use super::extra::generate_extra_css;
use super::gostr::{contains_any, eq_fold, format_float_prec, parse_float, trim_right_set};
use super::theme::{TailwindTheme, default_spacing_value};
use super::util::plain_number;
use super::util::{
    arb_type, arbitrary_value, color_value, nested_at_rule, normalize_arbitrary, paren_to_bracket,
    spacing_multiple, split_color_modifier, split_decls, unwrap_arbitrary,
};
use super::v4::{has_custom_unit, v4_utility};

static ROUNDED_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^rounded-([a-zA-Z0-9]+|\[.+\])$").unwrap());
static ROUNDED_SIDE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^rounded-(tl|tr|bl|br|ss|se|es|ee|t|r|b|l|s|e)-([a-zA-Z0-9]+|\[.+\])$").unwrap()
});
static BG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^bg-(.+)$").unwrap());
static ARBITRARY_UTILITY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([a-z-]+)-\[(.+)\]$").unwrap());
static CSS_IDENTIFIER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(-{1,2})?[a-zA-Z][a-zA-Z0-9_-]*$").unwrap());

/// bareUtilities: valid utilities that contain no hyphen (plus a few with).
pub fn is_bare_utility(s: &str) -> bool {
    matches!(
        s,
        "flex"
            | "grid"
            | "block"
            | "inline"
            | "hidden"
            | "contents"
            | "static"
            | "fixed"
            | "absolute"
            | "relative"
            | "sticky"
            | "visible"
            | "invisible"
            | "underline"
            | "overline"
            | "truncate"
            | "italic"
            | "not-italic"
            | "uppercase"
            | "lowercase"
            | "capitalize"
            | "normal-case"
            | "container"
            | "sr-only"
            | "not-sr-only"
            | "ring"
            | "border"
            | "shadow"
            | "rounded"
            | "transform"
            | "antialiased"
            | "subpixel-antialiased"
            | "inline-block"
            | "inline-flex"
            | "inline-grid"
            | "inline-table"
            | "table"
            | "flow-root"
            | "list-item"
            | "isolate"
            | "grayscale"
            | "sepia"
            | "invert"
            | "grow"
            | "shrink"
            | "resize"
            | "filter"
            | "outline"
            | "transition"
            | "blur"
            | "collapse"
            | "ordinal"
            | "slashed-zero"
            | "lining-nums"
            | "oldstyle-nums"
            | "proportional-nums"
            | "tabular-nums"
            | "diagonal-fractions"
            | "stacked-fractions"
            | "hyphens"
    )
}

/// validDeclarationBlock.
pub fn valid_declaration_block(css: &str) -> bool {
    for decl in split_decls(css) {
        let decl = decl.trim();
        if decl.is_empty() {
            continue;
        }
        if let Some((_, inner)) = nested_at_rule(decl) {
            if !valid_declaration_block(inner) {
                return false;
            }
            continue;
        }
        let Some((prop, val)) = decl.split_once(':') else {
            return false;
        };
        if prop.trim().is_empty() || contains_any(prop, "{}") {
            return false;
        }
        let val = val.trim();
        if val.is_empty() {
            return false;
        }
        if !valid_css_value(val) {
            return false;
        }
    }
    true
}

/// validCSSValue.
pub fn valid_css_value(val: &str) -> bool {
    if contains_any(val, "{}<>") {
        return false;
    }
    if is_bare_keyword(val) {
        if matches!(
            val,
            "auto"
                | "none"
                | "inherit"
                | "initial"
                | "unset"
                | "revert"
                | "transparent"
                | "currentColor"
                | "currentcolor"
                | "solid"
                | "dashed"
                | "dotted"
                | "double"
                | "hidden"
                | "visible"
                | "collapse"
                | "separate"
                | "normal"
        ) {
            return true;
        }
        return CSS_IDENTIFIER_RE.is_match(val);
    }
    true
}

fn is_bare_keyword(val: &str) -> bool {
    !val.is_empty()
        && val
            .chars()
            .all(|r| r.is_ascii_alphabetic() || r == '-' || r == '_')
}

/// negatableRoot.
pub fn negatable_root(base: &str) -> bool {
    [
        "m-",
        "mx-",
        "my-",
        "mt-",
        "mr-",
        "mb-",
        "ml-",
        "ms-",
        "me-",
        "inset-",
        "top-",
        "right-",
        "bottom-",
        "left-",
        "start-",
        "end-",
        "z-",
        "order-",
        "indent-",
        "scroll-m",
        "space-",
        "outline-offset-",
        "col-start-",
        "col-end-",
        "row-start-",
        "row-end-",
        "tracking-",
    ]
    .iter()
    .any(|p| base.starts_with(p))
}

/// negateCSS generates the positive form and negates its numeric values.
pub fn negate_css(positive: &str, theme: &TailwindTheme) -> String {
    let css = generate_css(positive, theme);
    if css.is_empty() {
        return String::new();
    }
    let mut changed = false;
    let mut parts: Vec<String> = Vec::new();
    for decl in css.split(';') {
        let decl = decl.trim();
        if decl.is_empty() {
            continue;
        }
        let Some((prop, val)) = decl.split_once(':') else {
            parts.push(decl.to_string());
            continue;
        };
        let mut val = val.trim().to_string();
        if is_length_like(&val) {
            val = super::util::negate_value(&val);
            changed = true;
        }
        parts.push(format!("{}: {val}", prop.trim()));
    }
    if parts.is_empty() || !changed {
        return String::new();
    }
    parts.join("; ") + ";"
}

fn is_length_like(v: &str) -> bool {
    if v.is_empty() {
        return false;
    }
    if contains_any(v, "()#,\"' ") {
        return false;
    }
    for bad in [
        "auto",
        "none",
        "inherit",
        "currentcolor",
        "transparent",
        "normal",
    ] {
        if eq_fold(v, bad) {
            return false;
        }
    }
    let has_digit = v.bytes().any(|c| c.is_ascii_digit());
    let c = v.as_bytes()[0];
    has_digit && (c == b'-' || c == b'.' || c.is_ascii_digit())
}

/// fractionPercent converts an "a/b" fraction key to a percentage.
pub fn fraction_percent(key: &str) -> Option<String> {
    let i = key.find('/')?;
    if i == 0 {
        return None;
    }
    let num = parse_float(&key[..i])?;
    let den = parse_float(&key[i + 1..])?;
    if den == 0.0 {
        return None;
    }
    let pct = num / den * 100.0;
    let s = format_float_prec(pct, 6);
    let s = trim_right_set(&s, "0");
    let s = trim_right_set(s, ".");
    Some(format!("{s}%"))
}

/// selectorSuffix returns the pseudo selector a utility applies to.
pub fn selector_suffix(base: &str) -> &'static str {
    if base.starts_with("placeholder-") {
        return "::placeholder";
    }
    ""
}

fn radius_value(key: &str, theme: &TailwindTheme) -> String {
    if let Some(v) = theme.radii.get(key) {
        return theme.theme_ref(&format!("radius-{key}"), v);
    }
    if let Some(v) = unwrap_arbitrary(key) {
        return v;
    }
    String::new()
}

/// addImportant appends !important to every declaration.
pub fn add_important(css: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for p in split_decls(css) {
        let p = p.trim();
        if p.is_empty() {
            continue;
        }
        if let Some((head, inner)) = nested_at_rule(p) {
            out.push(format!("{head}{{{}}}", add_important(inner)));
            continue;
        }
        out.push(format!("{p} !important"));
    }
    out.join("; ") + ";"
}

fn eq_table(cls: &str) -> Option<&'static str> {
    Some(match cls {
        "block" => "display: block;",
        "inline-block" => "display: inline-block;",
        "inline" => "display: inline;",
        "flex" => "display: flex;",
        "inline-flex" => "display: inline-flex;",
        "grid" => "display: grid;",
        "inline-grid" => "display: inline-grid;",
        "hidden" => "display: none;",
        "contents" => "display: contents;",
        "flex-row" => "flex-direction: row;",
        "flex-col" => "flex-direction: column;",
        "flex-row-reverse" => "flex-direction: row-reverse;",
        "flex-col-reverse" => "flex-direction: column-reverse;",
        "flex-wrap" => "flex-wrap: wrap;",
        "flex-wrap-reverse" => "flex-wrap: wrap-reverse;",
        "flex-nowrap" => "flex-wrap: nowrap;",
        "flex-1" => "flex: 1 1 0%;",
        "flex-auto" => "flex: 1 1 auto;",
        "flex-initial" => "flex: 0 1 auto;",
        "flex-none" => "flex: none;",
        "justify-start" => "justify-content: flex-start;",
        "justify-end" => "justify-content: flex-end;",
        "justify-center" => "justify-content: center;",
        "justify-between" => "justify-content: space-between;",
        "justify-around" => "justify-content: space-around;",
        "justify-evenly" => "justify-content: space-evenly;",
        "items-start" => "align-items: flex-start;",
        "items-end" => "align-items: flex-end;",
        "items-center" => "align-items: center;",
        "items-baseline" => "align-items: baseline;",
        "items-stretch" => "align-items: stretch;",
        "self-auto" => "align-self: auto;",
        "self-start" => "align-self: flex-start;",
        "self-end" => "align-self: flex-end;",
        "self-center" => "align-self: center;",
        "self-baseline" => "align-self: baseline;",
        "self-stretch" => "align-self: stretch;",
        "content-center" => "align-content: center;",
        "content-start" => "align-content: flex-start;",
        "content-end" => "align-content: flex-end;",
        "content-between" => "align-content: space-between;",
        "content-around" => "align-content: space-around;",
        "content-evenly" => "align-content: space-evenly;",
        "content-baseline" => "align-content: baseline;",
        "content-stretch" => "align-content: stretch;",
        "justify-items-start" => "justify-items: start;",
        "justify-items-end" => "justify-items: end;",
        "justify-items-center" => "justify-items: center;",
        "justify-items-stretch" => "justify-items: stretch;",
        "justify-self-auto" => "justify-self: auto;",
        "justify-self-start" => "justify-self: flex-start;",
        "justify-self-end" => "justify-self: flex-end;",
        "justify-self-center" => "justify-self: center;",
        "justify-self-stretch" => "justify-self: stretch;",
        "place-items-center" => "place-items: center;",
        "place-items-start" => "place-items: start;",
        "place-items-end" => "place-items: end;",
        "place-items-stretch" => "place-items: stretch;",
        "place-content-center" => "place-content: center;",
        "place-content-start" => "place-content: start;",
        "place-content-end" => "place-content: end;",
        "place-content-between" => "place-content: space-between;",
        "place-content-around" => "place-content: space-around;",
        "place-content-evenly" => "place-content: space-evenly;",
        "place-content-stretch" => "place-content: stretch;",
        "place-self-auto" => "place-self: auto;",
        "place-self-start" => "place-self: start;",
        "place-self-end" => "place-self: end;",
        "place-self-center" => "place-self: center;",
        "place-self-stretch" => "place-self: stretch;",
        "flex-grow" | "grow" => "flex-grow: 1;",
        "flex-grow-0" | "grow-0" => "flex-grow: 0;",
        "flex-shrink" | "shrink" => "flex-shrink: 1;",
        "flex-shrink-0" | "shrink-0" => "flex-shrink: 0;",
        "grid-flow-row" => "grid-auto-flow: row;",
        "grid-flow-col" => "grid-auto-flow: column;",
        "grid-flow-dense" => "grid-auto-flow: dense;",
        "grid-flow-row-dense" => "grid-auto-flow: row dense;",
        "grid-flow-col-dense" => "grid-auto-flow: column dense;",
        "text-left" => "text-align: left;",
        "text-center" => "text-align: center;",
        "text-right" => "text-align: right;",
        "text-justify" => "text-align: justify;",
        "uppercase" => "text-transform: uppercase;",
        "lowercase" => "text-transform: lowercase;",
        "capitalize" => "text-transform: capitalize;",
        "normal-case" => "text-transform: none;",
        "align-baseline" => "vertical-align: baseline;",
        "align-top" => "vertical-align: top;",
        "align-middle" => "vertical-align: middle;",
        "align-bottom" => "vertical-align: bottom;",
        "align-text-top" => "vertical-align: text-top;",
        "align-text-bottom" => "vertical-align: text-bottom;",
        "list-none" => "list-style: none;",
        "list-disc" => "list-style: disc;",
        "list-decimal" => "list-style: decimal;",
        "list-inside" => "list-style-position: inside;",
        "list-outside" => "list-style-position: outside;",
        "bg-fixed" => "background-attachment: fixed;",
        "bg-local" => "background-attachment: local;",
        "bg-scroll" => "background-attachment: scroll;",
        "bg-bottom" => "background-position: bottom;",
        "bg-center" => "background-position: center;",
        "bg-left" => "background-position: left;",
        "bg-left-bottom" => "background-position: left bottom;",
        "bg-left-top" => "background-position: left top;",
        "bg-right" => "background-position: right;",
        "bg-right-bottom" => "background-position: right bottom;",
        "bg-right-top" => "background-position: right top;",
        "bg-top" => "background-position: top;",
        "bg-cover" => "background-size: cover;",
        "bg-contain" => "background-size: contain;",
        "bg-auto" => "background-size: auto;",
        _ => return None,
    })
}

fn bg_repeat(cls: &str) -> Option<&'static str> {
    Some(match cls {
        "bg-repeat" => "background-repeat: repeat;",
        "bg-no-repeat" => "background-repeat: no-repeat;",
        "bg-repeat-x" => "background-repeat: repeat-x;",
        "bg-repeat-y" => "background-repeat: repeat-y;",
        "bg-repeat-round" => "background-repeat: round;",
        "bg-repeat-space" => "background-repeat: space;",
        _ => return None,
    })
}

fn eq_table2(cls: &str) -> Option<&'static str> {
    Some(match cls {
        "static" => "position: static;",
        "fixed" => "position: fixed;",
        "absolute" => "position: absolute;",
        "relative" => "position: relative;",
        "sticky" => "position: sticky;",
        "overflow-hidden" => "overflow: hidden;",
        "overflow-auto" => "overflow: auto;",
        "overflow-scroll" => "overflow: scroll;",
        "overflow-visible" => "overflow: visible;",
        "overflow-x-auto" => "overflow-x: auto;",
        "overflow-y-auto" => "overflow-y: auto;",
        "overflow-x-hidden" => "overflow-x: hidden;",
        "overflow-y-hidden" => "overflow-y: hidden;",
        "overflow-x-scroll" => "overflow-x: scroll;",
        "overflow-y-scroll" => "overflow-y: scroll;",
        "whitespace-normal" => "white-space: normal;",
        "whitespace-nowrap" => "white-space: nowrap;",
        "whitespace-pre" => "white-space: pre;",
        "whitespace-pre-line" => "white-space: pre-line;",
        "whitespace-pre-wrap" => "white-space: pre-wrap;",
        "break-normal" => "overflow-wrap: normal; word-break: normal;",
        "break-words" => "overflow-wrap: break-word;",
        "break-all" => "word-break: break-all;",
        "truncate" => "overflow: hidden; text-overflow: ellipsis; white-space: nowrap;",
        "box-border" => "box-sizing: border-box;",
        "box-content" => "box-sizing: content-box;",
        "appearance-none" => "appearance: none;",
        "content-none" => "content: none;",
        _ => return None,
    })
}

fn eq_table3(cls: &str) -> Option<&'static str> {
    Some(match cls {
        "visible" => "visibility: visible;",
        "invisible" => "visibility: hidden;",
        "object-contain" => "object-fit: contain;",
        "object-cover" => "object-fit: cover;",
        "object-fill" => "object-fit: fill;",
        "object-none" => "object-fit: none;",
        "object-scale-down" => "object-fit: scale-down;",
        "object-bottom" => "object-position: bottom;",
        "object-center" => "object-position: center;",
        "object-left" => "object-position: left;",
        "object-left-bottom" => "object-position: left bottom;",
        "object-left-top" => "object-position: left top;",
        "object-right" => "object-position: right;",
        "object-right-bottom" => "object-position: right bottom;",
        "object-right-top" => "object-position: right top;",
        "object-top" => "object-position: top;",
        _ => return None,
    })
}

/// generateCSS resolves one base utility to its declaration block.
pub fn generate_css(cls: &str, theme: &TailwindTheme) -> String {
    let cls = paren_to_bracket(cls);
    let cls = cls.as_str();
    if let Some(css) = v4_utility(cls, theme) {
        return css;
    }
    if let Some(s) = eq_table(cls) {
        return s.into();
    }
    for (prefix, prop) in [
        ("bg-size-", "background-size"),
        ("bg-position-", "background-position"),
    ] {
        if let Some(rest) = cls.strip_prefix(prefix) {
            if let Some((v, _)) = arbitrary_value(rest) {
                return format!("{prop}: {v};");
            }
            if rest.starts_with('(') && rest.ends_with(')') && rest.len() > 2 {
                return format!(
                    "{prop}: var({});",
                    normalize_arbitrary(&rest[1..rest.len() - 1])
                );
            }
        }
    }
    if let Some(s) = bg_repeat(cls) {
        return s.into();
    }
    if let Some(m) = BG_RE.captures(cls) {
        let key = m.get(1).unwrap().as_str();
        if let Some((inner, typ)) = arb_type(
            key,
            &[
                "image",
                "color",
                "percentage",
                "position",
                "bg-size",
                "length",
                "url",
            ],
        ) {
            return match typ.as_str() {
                "percentage" | "position" => format!("background-position: {inner};"),
                "bg-size" | "length" | "size" => format!("background-size: {inner};"),
                "image" | "url" => format!("background-image: {inner};"),
                _ => format!("background-color: {inner};"),
            };
        }
        let (color_key, alpha) = split_color_modifier(key);
        if let Some(v) = color_value(color_key, alpha, theme) {
            return format!("background-color: {v};");
        }
    }
    if cls == "rounded" {
        return format!("border-radius: {};", radius_value("", theme));
    }
    if let Some(m) = ROUNDED_RE.captures(cls) {
        let v = radius_value(&m[1], theme);
        if !v.is_empty() {
            return format!("border-radius: {v};");
        }
    }
    if let Some(m) = ROUNDED_SIDE_RE.captures(cls) {
        let v = radius_value(&m[2], theme);
        if v.is_empty() {
            return String::new();
        }
        return match &m[1] {
            "t" => format!("border-top-left-radius: {v}; border-top-right-radius: {v};"),
            "r" => format!("border-top-right-radius: {v}; border-bottom-right-radius: {v};"),
            "b" => format!("border-bottom-right-radius: {v}; border-bottom-left-radius: {v};"),
            "l" => format!("border-top-left-radius: {v}; border-bottom-left-radius: {v};"),
            "tl" => format!("border-top-left-radius: {v};"),
            "tr" => format!("border-top-right-radius: {v};"),
            "bl" => format!("border-bottom-left-radius: {v};"),
            "br" => format!("border-bottom-right-radius: {v};"),
            "s" => format!("border-start-start-radius: {v}; border-end-start-radius: {v};"),
            "e" => format!("border-start-end-radius: {v}; border-end-end-radius: {v};"),
            "ss" => format!("border-start-start-radius: {v};"),
            "se" => format!("border-start-end-radius: {v};"),
            "es" => format!("border-end-start-radius: {v};"),
            "ee" => format!("border-end-end-radius: {v};"),
            _ => String::new(),
        };
    }
    if let Some(s) = eq_table2(cls) {
        return s.into();
    }
    if let Some(rest) = cls.strip_prefix("content-")
        && let Some(v) = unwrap_arbitrary(rest)
    {
        return format!("--tw-content: {v}; content: var(--tw-content);");
    }
    if let Some(s) = eq_table3(cls) {
        return s.into();
    }
    if let Some(rest) = cls.strip_prefix("object-")
        && let Some((inner, _)) = arbitrary_value(rest)
    {
        return format!("object-position: {inner};");
    }
    if cls == "pointer-events-none" {
        return "pointer-events: none;".into();
    }
    if cls == "pointer-events-auto" {
        return "pointer-events: auto;".into();
    }
    let css = generate_extra_css(cls, theme);
    if !css.is_empty() {
        return css;
    }
    if let Some(m) = ARBITRARY_UTILITY_RE.captures(cls) {
        let val = normalize_arbitrary(&m[2]);
        let p = arbitrary_prop_to_css(&m[1], &val);
        if !p.is_empty() {
            return p;
        }
    }
    String::new()
}

/// spacingValue resolves a spacing key.
pub fn spacing_value(key: &str, theme: &TailwindTheme) -> String {
    if let Some(v) = named_spacing(key, theme) {
        return v;
    }
    if let Some(v) = unwrap_arbitrary(key) {
        return v;
    }
    if let Some(v) = spacing_multiple(key, theme) {
        return v;
    }
    String::new()
}

fn arbitrary_prop_to_css(prop: &str, val: &str) -> String {
    match prop {
        "w" => format!("width: {val};"),
        "h" => format!("height: {val};"),
        "min-w" => format!("min-width: {val};"),
        "min-h" => format!("min-height: {val};"),
        "max-w" => format!("max-width: {val};"),
        "max-h" => format!("max-height: {val};"),
        "p" => format!("padding: {val};"),
        "px" => format!("padding-left: {val}; padding-right: {val};"),
        "py" => format!("padding-top: {val}; padding-bottom: {val};"),
        "pt" => format!("padding-top: {val};"),
        "pr" => format!("padding-right: {val};"),
        "pb" => format!("padding-bottom: {val};"),
        "pl" => format!("padding-left: {val};"),
        "m" => format!("margin: {val};"),
        "mx" => format!("margin-left: {val}; margin-right: {val};"),
        "my" => format!("margin-top: {val}; margin-bottom: {val};"),
        "mt" => format!("margin-top: {val};"),
        "mr" => format!("margin-right: {val};"),
        "mb" => format!("margin-bottom: {val};"),
        "ml" => format!("margin-left: {val};"),
        "gap" => format!("gap: {val};"),
        "gap-x" => format!("column-gap: {val};"),
        "gap-y" => format!("row-gap: {val};"),
        "top" => format!("top: {val};"),
        "right" => format!("right: {val};"),
        "bottom" => format!("bottom: {val};"),
        "left" => format!("left: {val};"),
        "inset" => format!("inset: {val};"),
        "text" => format!("color: {val};"),
        "bg" => format!("background-color: {val};"),
        "border" => format!("border-color: {val};"),
        "rounded" => format!("border-radius: {val};"),
        "opacity" => format!("opacity: {val};"),
        "z" => format!("z-index: {val};"),
        "shadow" => format!("box-shadow: {val};"),
        "translate-x" => format!("transform: translateX({val});"),
        "translate-y" => format!("transform: translateY({val});"),
        "rotate" => format!("transform: rotate({val});"),
        "scale" => format!("transform: scale({val});"),
        "blur" => format!("filter: blur({val});"),
        "brightness" => format!("filter: brightness({val});"),
        "contrast" => format!("filter: contrast({val});"),
        "from" => format!(
            "--tw-gradient-from: {val}; --tw-gradient-stops: var(--tw-gradient-from), var(--tw-gradient-to);"
        ),
        "via" => {
            format!("--tw-gradient-stops: var(--tw-gradient-from), {val}, var(--tw-gradient-to);")
        }
        "to" => format!("--tw-gradient-to: {val};"),
        _ => String::new(),
    }
}

/// namedSpacing looks key up in the theme spacing scale.
pub fn named_spacing(key: &str, theme: &TailwindTheme) -> Option<String> {
    let v = theme.spacing.get(key)?;
    if has_custom_unit(theme)
        && plain_number(key)
        && let Some(d) = default_spacing_value(key)
        && d == v
    {
        return None;
    }
    Some(theme.theme_ref(&format!("spacing-{key}"), v))
}
