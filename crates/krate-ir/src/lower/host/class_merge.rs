//! Tailwind class merging, the rules of `twMerge` in
//! packages/runtime/src/class-helpers.ts (and of the Go compiler's
//! classmerge.go). All three are checked against
//! packages/runtime/src/testdata/class-merge-vectors.json, so change them
//! together.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

/// Merges conflicting Tailwind utilities: a later class wins over an
/// earlier one of the same group and variant chain and takes the later
/// position. Unrecognised classes only dedupe on an exact match.
pub(crate) fn merge<'s>(tokens: impl IntoIterator<Item = &'s str>) -> String {
    let mut entries: Vec<(String, &'s str)> = Vec::new();
    let remove = |entries: &mut Vec<(String, &str)>, key: &str| {
        if let Some(i) = entries.iter().position(|(k, _)| k == key) {
            entries.remove(i);
        }
    };
    for t in tokens {
        for token in t.split_whitespace() {
            let Some((scope, group)) = classify(token) else {
                let key = format!("\0{token}");
                remove(&mut entries, &key);
                entries.push((key, token));
                continue;
            };
            let key = format!("{scope}{group}");
            remove(&mut entries, &key);
            for loser in CONFLICTS.get(group.as_str()).copied().unwrap_or_default() {
                remove(&mut entries, &format!("{scope}{loser}"));
            }
            entries.push((key, token));
        }
    }
    entries
        .iter()
        .map(|(_, v)| *v)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Groups that a later class of the key group also overrides when they
/// were seen earlier.
static CONFLICTS: LazyLock<HashMap<&'static str, &'static [&'static str]>> = LazyLock::new(|| {
    HashMap::from([
        ("p", &["px", "py", "pt", "pr", "pb", "pl", "ps", "pe"][..]),
        ("px", &["pr", "pl", "ps", "pe"]),
        ("py", &["pt", "pb"]),
        ("m", &["mx", "my", "mt", "mr", "mb", "ml", "ms", "me"]),
        ("mx", &["mr", "ml", "ms", "me"]),
        ("my", &["mt", "mb"]),
        (
            "inset",
            &["inset-x", "inset-y", "top", "right", "bottom", "left", "start", "end"],
        ),
        ("inset-x", &["right", "left", "start", "end"]),
        ("inset-y", &["top", "bottom"]),
        ("gap", &["gap-x", "gap-y"]),
        ("size", &["w", "h"]),
        ("overflow", &["overflow-x", "overflow-y"]),
        ("scale", &["scale-x", "scale-y"]),
        (
            "rounded",
            &[
                "rounded-t",
                "rounded-r",
                "rounded-b",
                "rounded-l",
                "rounded-s",
                "rounded-e",
                "rounded-tl",
                "rounded-tr",
                "rounded-br",
                "rounded-bl",
                "rounded-ss",
                "rounded-se",
                "rounded-ee",
                "rounded-es",
            ],
        ),
        ("rounded-t", &["rounded-tl", "rounded-tr"]),
        ("rounded-r", &["rounded-tr", "rounded-br"]),
        ("rounded-b", &["rounded-br", "rounded-bl"]),
        ("rounded-l", &["rounded-tl", "rounded-bl"]),
        ("rounded-s", &["rounded-ss", "rounded-es"]),
        ("rounded-e", &["rounded-se", "rounded-ee"]),
        (
            "border-w",
            &[
                "border-w-x",
                "border-w-y",
                "border-w-t",
                "border-w-r",
                "border-w-b",
                "border-w-l",
                "border-w-s",
                "border-w-e",
            ],
        ),
        (
            "border-w-x",
            &["border-w-r", "border-w-l", "border-w-s", "border-w-e"],
        ),
        ("border-w-y", &["border-w-t", "border-w-b"]),
        (
            "border-color",
            &[
                "border-color-x",
                "border-color-y",
                "border-color-t",
                "border-color-r",
                "border-color-b",
                "border-color-l",
                "border-color-s",
                "border-color-e",
            ],
        ),
        (
            "border-color-x",
            &[
                "border-color-r",
                "border-color-l",
                "border-color-s",
                "border-color-e",
            ],
        ),
        ("border-color-y", &["border-color-t", "border-color-b"]),
        ("font-size", &["leading"]),
    ])
});

/// Splits `s` on `sep` outside `[]` and `()`, so arbitrary values stay
/// intact.
fn split_top(s: &str, sep: u8) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0u32, 0);
    for (i, c) in s.bytes().enumerate() {
        match c {
            b'[' | b'(' => depth += 1,
            b']' | b')' => depth = depth.saturating_sub(1),
            c if c == sep && depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("class merge pattern")
}

// JavaScript's \d is ASCII, as are the case-insensitive letters.
static LEN_HINT: LazyLock<Regex> = LazyLock::new(|| {
    re("^(length|size|percentage|number|position|image|url|family|weight|line-width|bg-size)$")
});
static KIND_HINT: LazyLock<Regex> = LazyLock::new(|| re("^([a-z-]+):(.*)$"));
static COLOR_FUNC: LazyLock<Regex> =
    LazyLock::new(|| re("(?i-u)^(#|rgb|hsl|hwb|lab|lch|oklab|oklch|color\\()"));
static MATH_FUNC: LazyLock<Regex> = LazyLock::new(|| re("^(calc|min|max|clamp)\\("));
static DIMENSION: LazyLock<Regex> =
    LazyLock::new(|| re("(?i-u)^[+-]?([0-9]+\\.?[0-9]*|\\.[0-9]+)(%|[a-z]+)$"));
static PLAIN_NUMBER: LazyLock<Regex> = LazyLock::new(|| re("^[+-]?([0-9]+\\.?[0-9]*|\\.[0-9]+)$"));
static FRACTION: LazyLock<Regex> = LazyLock::new(|| re("^[0-9]+/[0-9]+$"));
static TEXT_SIZE: LazyLock<Regex> = LazyLock::new(|| re("^(xs|sm|base|lg|xl|[0-9]+xl)$"));
static ARB_PROP: LazyLock<Regex> = LazyLock::new(|| re("^\\[([a-z-]+):"));
static SIDE: LazyLock<Regex> = LazyLock::new(|| re("^(x|y|t|r|b|l|s|e)(?:-(.*))?$"));
static BG_REPEAT: LazyLock<Regex> = LazyLock::new(|| re("^(repeat|no-repeat)"));
static BG_IMAGE: LazyLock<Regex> = LazyLock::new(|| re("^(gradient-to|linear|radial|conic)"));
static BG_POSITION_ARB: LazyLock<Regex> = LazyLock::new(|| re("^\\[(position|percentage):"));
static BG_IMAGE_ARB: LazyLock<Regex> = LazyLock::new(|| re("^\\[(image|url):"));
static SHADOW_SIZE: LazyLock<Regex> =
    LazyLock::new(|| re("^(2xs|xs|sm|md|lg|xl|2xl|none|inner)$"));

/// The kind of an arbitrary (`[..]`) or variable (`(..)`) value; None when
/// the value is neither.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Length,
    Color,
    Number,
    Other,
    Unknown,
}

fn arbitrary_kind(value: &str) -> Option<Kind> {
    let inner = if value.len() >= 2
        && ((value.starts_with('[') && value.ends_with(']'))
            || (value.starts_with('(') && value.ends_with(')')))
    {
        &value[1..value.len() - 1]
    } else {
        return None;
    };
    if let Some(m) = KIND_HINT.captures(inner)
        && !m[2].starts_with(':')
    {
        let hint = &m[1];
        if hint == "color" {
            return Some(Kind::Color);
        }
        if hint == "number" || hint == "weight" {
            return Some(Kind::Number);
        }
        if LEN_HINT.is_match(hint) {
            return Some(if matches!(hint, "family" | "image" | "url") {
                Kind::Other
            } else {
                Kind::Length
            });
        }
    }
    if value.starts_with('(') {
        return Some(Kind::Unknown);
    }
    let v = inner.replace('_', " ");
    Some(if COLOR_FUNC.is_match(&v) {
        Kind::Color
    } else if MATH_FUNC.is_match(&v) || DIMENSION.is_match(&v) {
        Kind::Length
    } else if PLAIN_NUMBER.is_match(&v) {
        Kind::Number
    } else {
        Kind::Unknown
    })
}

fn is_numeric(v: &str) -> bool {
    PLAIN_NUMBER.is_match(v) || FRACTION.is_match(v)
}

/// A width-like value: a number, a fraction or an arbitrary length or
/// number.
fn is_width(v: &str) -> bool {
    is_numeric(v) || matches!(arbitrary_kind(v), Some(Kind::Length | Kind::Number))
}

/// Utility heads whose every value collapses into one group.
static SIMPLE: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    HashSet::from([
        "p", "px", "py", "pt", "pr", "pb", "pl", "ps", "pe", "m", "mx", "my", "mt", "mr", "mb",
        "ml", "ms", "me", "gap", "gap-x", "gap-y", "space-x", "space-y", "inset", "inset-x",
        "inset-y", "top", "right", "bottom", "left", "start", "end", "z", "order", "opacity",
        "duration", "delay", "ease", "animate", "basis", "grow", "shrink", "w", "h", "size",
        "min-w", "max-w", "min-h", "max-h", "grid-cols", "grid-rows", "col-span", "col-start",
        "col-end", "row-span", "row-start", "row-end", "leading", "tracking", "line-clamp",
        "columns", "aspect", "blur", "brightness", "contrast", "grayscale", "hue-rotate",
        "invert", "saturate", "sepia", "backdrop-blur", "backdrop-brightness",
        "backdrop-contrast", "backdrop-grayscale", "backdrop-hue-rotate", "backdrop-invert",
        "backdrop-opacity", "backdrop-saturate", "backdrop-sepia", "scale", "scale-x",
        "scale-y", "rotate", "translate-x", "translate-y", "skew-x", "skew-y", "origin",
        "cursor", "select", "underline-offset", "indent", "perspective", "will-change",
        "overflow", "overflow-x", "overflow-y", "overscroll", "pointer-events", "resize",
        "whitespace", "rounded", "rounded-t", "rounded-r", "rounded-b", "rounded-l",
        "rounded-s", "rounded-e", "rounded-tl", "rounded-tr", "rounded-br", "rounded-bl",
        "rounded-ss", "rounded-se", "rounded-ee", "rounded-es", "transition",
    ])
});

const FONT_WEIGHTS: &[&str] = &[
    "thin",
    "extralight",
    "light",
    "normal",
    "medium",
    "semibold",
    "bold",
    "extrabold",
    "black",
];
const BORDER_STYLES: &[&str] = &["solid", "dashed", "dotted", "double", "hidden", "none"];
const BG_POSITIONS: &[&str] = &[
    "bottom",
    "center",
    "left",
    "left-bottom",
    "left-top",
    "right",
    "right-bottom",
    "right-top",
    "top",
];

/// Value-less utilities and their group.
fn standalone(base: &str) -> Option<&'static str> {
    Some(match base {
        "truncate" => "truncate",
        "block" | "inline-block" | "inline" | "flex" | "inline-flex" | "table" | "inline-table"
        | "table-caption" | "table-cell" | "table-column" | "table-column-group"
        | "table-footer-group" | "table-header-group" | "table-row-group" | "table-row"
        | "flow-root" | "grid" | "inline-grid" | "contents" | "list-item" | "hidden" => "display",
        "static" | "fixed" | "absolute" | "relative" | "sticky" => "position",
        "visible" | "invisible" | "collapse" => "visibility",
        "italic" | "not-italic" => "font-style",
        "uppercase" | "lowercase" | "capitalize" | "normal-case" => "text-transform",
        "underline" | "overline" | "line-through" | "no-underline" => "text-decoration",
        "flex-row" | "flex-row-reverse" | "flex-col" | "flex-col-reverse" => "flex-direction",
        "flex-wrap" | "flex-nowrap" | "flex-wrap-reverse" => "flex-wrap",
        _ => return None,
    })
}

/// The variant/important scope and utility group of a class; None when
/// the class has no known group.
fn classify(token: &str) -> Option<(String, String)> {
    let mut parts = split_top(token, b':');
    let mut base = parts.pop().unwrap_or_default();
    parts.sort_unstable();
    let mut important = "";
    if let Some(b) = base.strip_prefix('!') {
        important = "!";
        base = b;
    }
    if let Some(b) = base.strip_suffix('!') {
        important = "!";
        base = b;
    }
    let scope = format!("{}:{important}", parts.join(":"));
    let base = base.strip_prefix('-').unwrap_or(base);
    if base.starts_with('[') {
        let m = ARB_PROP.captures(base)?;
        return Some((scope, format!("arb:{}", &m[1])));
    }
    let slash = split_top(base, b'/');
    let base = if slash.len() > 1 {
        slash[..slash.len() - 1].join("/")
    } else {
        base.to_owned()
    };
    Some((scope, utility_group(&base)?))
}

/// The longest dash-separated head of `base` (up to three segments) in
/// [`SIMPLE`].
fn simple_head(base: &str) -> Option<String> {
    let segs = split_top(base, b'-');
    (1..=segs.len().min(3))
        .rev()
        .map(|n| segs[..n].join("-"))
        .find(|head| SIMPLE.contains(head.as_str()))
}

fn utility_group(base: &str) -> Option<String> {
    if let Some(g) = standalone(base) {
        return Some(g.into());
    }
    let segs = split_top(base, b'-');
    let head = segs[0];
    let rest = segs[1..].join("-");
    let rest = rest.as_str();
    let group = match head {
        "text" => match rest {
            "" => return None,
            r if TEXT_SIZE.is_match(r) => "font-size",
            "left" | "center" | "right" | "justify" | "start" | "end" => "text-align",
            "wrap" | "nowrap" | "balance" | "pretty" => "text-wrap",
            "ellipsis" | "clip" => "text-overflow",
            r if arbitrary_kind(r) == Some(Kind::Length) => "font-size",
            _ => "text-color",
        },
        "font" => {
            if FONT_WEIGHTS.contains(&rest) || arbitrary_kind(rest) == Some(Kind::Number) {
                "font-weight"
            } else if rest.starts_with("stretch") {
                "font-stretch"
            } else {
                "font-family"
            }
        }
        "bg" => match rest {
            "" => return None,
            "auto" | "cover" | "contain" => "bg-size",
            r if BG_POSITIONS.contains(&r) => "bg-position",
            r if BG_REPEAT.is_match(r) => "bg-repeat",
            "fixed" | "local" | "scroll" => "bg-attachment",
            r if r.starts_with("clip-") => "bg-clip",
            r if r.starts_with("origin-") => "bg-origin",
            r if r.starts_with("blend-") => "bg-blend",
            r if r == "none" || BG_IMAGE.is_match(r) => "bg-image",
            r if arbitrary_kind(r) == Some(Kind::Length) => "bg-size",
            r if r.starts_with('[') && BG_POSITION_ARB.is_match(r) => "bg-position",
            r if r.starts_with('[') && (BG_IMAGE_ARB.is_match(r) || r.starts_with("[url(")) => {
                "bg-image"
            }
            _ => "bg-color",
        },
        "border" => return Some(width_color_style(rest, "border")),
        "divide" => {
            if rest == "x" || rest == "y" || rest.starts_with("x-") || rest.starts_with("y-") {
                return Some(format!("divide-{}", &rest[..1]));
            }
            if rest == "reverse" || rest.ends_with("-reverse") {
                "divide-reverse"
            } else if BORDER_STYLES.contains(&rest) {
                "divide-style"
            } else {
                "divide-color"
            }
        }
        "outline" => {
            if rest.starts_with("offset") {
                "outline-offset"
            } else {
                return Some(width_color_style(rest, "outline"));
            }
        }
        "ring" => {
            if let Some(r) = rest.strip_prefix("offset-") {
                if is_width(r) {
                    "ring-offset-w"
                } else {
                    "ring-offset-color"
                }
            } else if rest == "inset" {
                "ring-inset"
            } else if rest.is_empty() || is_width(rest) {
                "ring-w"
            } else {
                "ring-color"
            }
        }
        "shadow" => match arbitrary_kind(rest) {
            _ if rest.is_empty() => "shadow",
            Some(Kind::Color) => "shadow-color",
            Some(Kind::Length | Kind::Number | Kind::Other) => "shadow",
            Some(Kind::Unknown) if rest.starts_with('[') => "shadow",
            _ if SHADOW_SIZE.is_match(rest) => "shadow",
            _ => "shadow-color",
        },
        "stroke" => {
            if is_width(rest) {
                "stroke-w"
            } else {
                "stroke-color"
            }
        }
        "fill" => "fill",
        "decoration" => {
            if matches!(rest, "solid" | "double" | "dotted" | "dashed" | "wavy") {
                "decoration-style"
            } else if is_width(rest) || rest == "from-font" || rest == "auto" {
                "decoration-thickness"
            } else {
                "decoration-color"
            }
        }
        "object" => {
            if matches!(rest, "contain" | "cover" | "fill" | "none" | "scale-down") {
                "object-fit"
            } else {
                "object-position"
            }
        }
        "list" => {
            if rest == "inside" || rest == "outside" {
                "list-position"
            } else if rest.starts_with("image") {
                "list-image"
            } else {
                "list-style-type"
            }
        }
        "flex" if rest.is_empty() => return None,
        "flex" => "flex",
        "grid" if rest.starts_with("flow") => "grid-flow",
        "shrink" | "grow" | "transition" => head,
        _ => return simple_head(base),
    };
    Some(group.into())
}

/// The group of a border or outline class: width, style or colour, with
/// an optional side for borders.
fn width_color_style(rest: &str, name: &str) -> String {
    let border = name == "border";
    let (side, value) = match SIDE.captures(rest) {
        Some(m) if border => (
            format!("-{}", &m[1]),
            m.get(2).map_or("", |v| v.as_str()),
        ),
        _ => (String::new(), rest),
    };
    if border && (rest == "collapse" || rest == "separate") {
        return "border-collapse".into();
    }
    if border && rest.starts_with("spacing") {
        return "border-spacing".into();
    }
    if value.is_empty() || is_width(value) {
        return if border {
            format!("border-w{side}")
        } else {
            format!("{name}-w")
        };
    }
    if BORDER_STYLES.contains(&value) {
        return if name == "outline" && value != "hidden" {
            "outline-style".into()
        } else {
            format!("{name}-style")
        };
    }
    if border {
        format!("border-color{side}")
    } else {
        format!("{name}-color")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_classes_of_a_group_win() {
        assert_eq!(merge(["px-2 py-1", "p-3"]), "p-3");
        assert_eq!(merge(["p-3", "px-2"]), "p-3 px-2");
        assert_eq!(merge(["hover:p-2 p-4", "hover:p-1"]), "p-4 hover:p-1");
        assert_eq!(merge(["text-sm text-red-500", "text-lg"]), "text-red-500 text-lg");
        assert_eq!(merge(["a b a"]), "b a");
        assert_eq!(merge(["border-2 border-red-500", "border-x-4"]), "border-2 border-red-500 border-x-4");
    }
}
