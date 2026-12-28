//! Go tw_variant.go: variant parsing, selector building and classToRule;
//! plus customVariant/chainVariant from tailwind_custom.go.

use std::collections::HashMap;
use std::sync::LazyLock;

use super::container::container_utility_css;
use super::custom::expand;
use super::gostr::{StrMap, atoi, parse_float, to_lower};
use super::legacy::{
    add_important, generate_css, negatable_root, negate_css, selector_suffix,
    valid_declaration_block,
};
use super::theme::TailwindTheme;
use super::util::{
    decode_arbitrary, escape_class, paren_to_bracket, rule_sort_key, top_level_split,
};
use super::v4::{CONTAINER_MARKER, container_rules, is_sibling_utility};
use super::v4_layout::container_screens;

/// One resolved modifier.
#[derive(Clone, Debug, Default)]
pub struct Variant {
    /// Selector template, "" meaning "&".
    pub sel: String,
    /// At-rule preludes, outermost first.
    pub ats: Vec<String>,
    /// Union arms: the rule is emitted once per arm.
    pub alts: Vec<Variant>,
    pub rank: String,
    /// 1 = at-rule, 2 = selector.
    pub comp: i32,
    /// ::before/::after, which need the content declaration.
    pub hook: bool,
    /// A relative arbitrary selector such as [>img].
    pub rel: bool,
    pub scoped: String,
}

const COMP_AT: i32 = 1;
const COMP_SEL: i32 = 2;

const VARIANT_REGISTRATION: &[&str] = &[
    "*",
    "**",
    "not",
    "group",
    "peer",
    "first-letter",
    "first-line",
    "marker",
    "selection",
    "file",
    "placeholder",
    "backdrop",
    "details-content",
    "before",
    "after",
    "first",
    "last",
    "only",
    "odd",
    "even",
    "first-of-type",
    "last-of-type",
    "only-of-type",
    "visited",
    "target",
    "open",
    "default",
    "checked",
    "indeterminate",
    "placeholder-shown",
    "autofill",
    "optional",
    "required",
    "valid",
    "invalid",
    "user-valid",
    "user-invalid",
    "in-range",
    "out-of-range",
    "read-only",
    "empty",
    "focus-within",
    "hover",
    "focus",
    "focus-visible",
    "active",
    "enabled",
    "disabled",
    "inert",
    "in",
    "has",
    "aria",
    "data",
    "nth",
    "nth-last",
    "nth-of-type",
    "nth-last-of-type",
    "supports",
    "motion-safe",
    "motion-reduce",
    "contrast-more",
    "contrast-less",
    "#max",
    "#min",
    "#cmax",
    "#cmin",
    "portrait",
    "landscape",
    "ltr",
    "rtl",
    "dark",
    "starting",
    "print",
    "forced-colors",
    "inverted-colors",
    "pointer-none",
    "pointer-coarse",
    "pointer-fine",
    "any-pointer-none",
    "any-pointer-coarse",
    "any-pointer-fine",
    "noscript",
];

const ARBITRARY_VARIANT_ORDER: i32 = 99;

static VARIANT_ORDER_INDEX: LazyLock<HashMap<&'static str, usize>> = LazyLock::new(|| {
    VARIANT_REGISTRATION
        .iter()
        .enumerate()
        .map(|(i, n)| (*n, i + 1))
        .collect()
});

fn order_rank(name: &str, sub: &str) -> String {
    format!(
        "{:02}:{sub}",
        VARIANT_ORDER_INDEX.get(name).copied().unwrap_or(0)
    )
}

struct StaticDef {
    sels: &'static [&'static str],
    at: String,
    comp: i32,
    hook: bool,
}

fn pseudo(sel: &'static [&'static str]) -> StaticDef {
    let comp = if sel[0].contains("::") { 0 } else { COMP_SEL };
    StaticDef {
        sels: sel,
        at: String::new(),
        comp,
        hook: false,
    }
}

fn media(params: &str) -> StaticDef {
    StaticDef {
        sels: &[],
        at: format!("@media {params}"),
        comp: COMP_AT,
        hook: false,
    }
}

fn static_def(name: &str) -> Option<StaticDef> {
    let plain = |sels: &'static [&'static str]| StaticDef {
        sels,
        at: String::new(),
        comp: 0,
        hook: false,
    };
    Some(match name {
        "*" => plain(&[":is(& > *)"]),
        "**" => plain(&[":is(& *)"]),
        "first-letter" => pseudo(&["&::first-letter"]),
        "first-line" => pseudo(&["&::first-line"]),
        "marker" => plain(&[
            "& *::marker",
            "&::marker",
            "& *::-webkit-details-marker",
            "&::-webkit-details-marker",
        ]),
        "selection" => plain(&["& *::selection", "&::selection"]),
        "file" => pseudo(&["&::file-selector-button"]),
        "placeholder" => pseudo(&["&::placeholder"]),
        "backdrop" => pseudo(&["&::backdrop"]),
        "details-content" => pseudo(&["&::details-content"]),
        "before" => StaticDef {
            sels: &["&::before"],
            at: String::new(),
            comp: 0,
            hook: true,
        },
        "after" => StaticDef {
            sels: &["&::after"],
            at: String::new(),
            comp: 0,
            hook: true,
        },
        "first" => pseudo(&["&:first-child"]),
        "last" => pseudo(&["&:last-child"]),
        "only" => pseudo(&["&:only-child"]),
        "odd" => pseudo(&["&:nth-child(odd)"]),
        "even" => pseudo(&["&:nth-child(even)"]),
        "first-of-type" => pseudo(&["&:first-of-type"]),
        "last-of-type" => pseudo(&["&:last-of-type"]),
        "only-of-type" => pseudo(&["&:only-of-type"]),
        "visited" => pseudo(&["&:visited"]),
        "target" => pseudo(&["&:target"]),
        "open" => pseudo(&["&:is([open], :popover-open, :open)"]),
        "default" => pseudo(&["&:default"]),
        "checked" => pseudo(&["&:checked"]),
        "indeterminate" => pseudo(&["&:indeterminate"]),
        "placeholder-shown" => pseudo(&["&:placeholder-shown"]),
        "autofill" => pseudo(&["&:autofill"]),
        "optional" => pseudo(&["&:optional"]),
        "required" => pseudo(&["&:required"]),
        "valid" => pseudo(&["&:valid"]),
        "invalid" => pseudo(&["&:invalid"]),
        "user-valid" => pseudo(&["&:user-valid"]),
        "user-invalid" => pseudo(&["&:user-invalid"]),
        "in-range" => pseudo(&["&:in-range"]),
        "out-of-range" => pseudo(&["&:out-of-range"]),
        "read-only" => pseudo(&["&:read-only"]),
        "empty" => pseudo(&["&:empty"]),
        "focus-within" => pseudo(&["&:focus-within"]),
        "hover" => StaticDef {
            sels: &["&:hover"],
            at: "@media (hover: hover)".into(),
            comp: COMP_SEL,
            hook: false,
        },
        "focus" => pseudo(&["&:focus"]),
        "focus-visible" => pseudo(&["&:focus-visible"]),
        "active" => pseudo(&["&:active"]),
        "enabled" => pseudo(&["&:enabled"]),
        "disabled" => pseudo(&["&:disabled"]),
        "inert" => pseudo(&["&:is([inert], [inert] *)"]),
        "motion-safe" => media("(prefers-reduced-motion: no-preference)"),
        "motion-reduce" => media("(prefers-reduced-motion: reduce)"),
        "contrast-more" => media("(prefers-contrast: more)"),
        "contrast-less" => media("(prefers-contrast: less)"),
        "portrait" => media("(orientation: portrait)"),
        "landscape" => media("(orientation: landscape)"),
        "ltr" => pseudo(&[r#"&:where(:dir(ltr), [dir="ltr"], [dir="ltr"] *)"#]),
        "rtl" => pseudo(&[r#"&:where(:dir(rtl), [dir="rtl"], [dir="rtl"] *)"#]),
        "starting" => StaticDef {
            sels: &[],
            at: "@starting-style".into(),
            comp: 0,
            hook: false,
        },
        "print" => media("print"),
        "forced-colors" => media("(forced-colors: active)"),
        "inverted-colors" => media("(inverted-colors: inverted)"),
        "pointer-none" => media("(pointer: none)"),
        "pointer-coarse" => media("(pointer: coarse)"),
        "pointer-fine" => media("(pointer: fine)"),
        "any-pointer-none" => media("(any-pointer: none)"),
        "any-pointer-coarse" => media("(any-pointer: coarse)"),
        "any-pointer-fine" => media("(any-pointer: fine)"),
        "noscript" => media("(scripting: none)"),
        _ => return None,
    })
}

fn extra_static(name: &str) -> Option<(StaticDef, &'static str)> {
    Some(match name {
        "closed" => (pseudo(&["&:not([open])"]), "open"),
        "supports-grid" => (
            StaticDef {
                sels: &[],
                at: "@supports (display: grid)".into(),
                comp: COMP_AT,
                hook: false,
            },
            "supports",
        ),
        "supports-backdrop" => (
            StaticDef {
                sels: &[],
                at: "@supports (backdrop-filter: blur(0))".into(),
                comp: COMP_AT,
                hook: false,
            },
            "supports",
        ),
        _ => return None,
    })
}

fn is_functional_root(s: &str) -> bool {
    matches!(
        s,
        "min"
            | "max"
            | "aria"
            | "data"
            | "nth"
            | "nth-last"
            | "nth-of-type"
            | "nth-last-of-type"
            | "supports"
            | "@"
            | "@min"
            | "@max"
    )
}

fn compound_with(s: &str) -> i32 {
    match s {
        "not" => COMP_AT | COMP_SEL,
        "group" | "peer" | "in" | "has" => COMP_SEL,
        _ => 0,
    }
}

/// splitClass splits a class into variant tokens, base and important flag.
pub fn split_class(cls: &str) -> (Vec<&str>, &str, bool) {
    let b = cls.as_bytes();
    let mut variants = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'[' => depth += 1,
            b']' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            b':' => {
                if depth == 0 {
                    variants.push(&cls[start..i]);
                    start = i + 1;
                }
            }
            _ => {}
        }
    }
    let mut base = &cls[start..];
    let mut important = false;
    if let Some(r) = base.strip_prefix('!') {
        important = true;
        base = r;
    } else if base.ends_with('!') && !base.ends_with("\\!") {
        important = true;
        base = &base[..base.len() - 1];
    }
    (variants, base, important)
}

/// parseVariants.
pub fn parse_variants(cls: &str) -> (Vec<&str>, &str) {
    let (v, b, _) = split_class(cls);
    (v, b)
}

fn valid_named_value(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    for (i, &c) in s.as_bytes().iter().enumerate() {
        let alnum = c.is_ascii_alphanumeric();
        if !alnum && !(i > 0 && (c == b'-' || c == b'_')) {
            return false;
        }
    }
    !s.ends_with('-') && !s.ends_with('_')
}

/// resolveVariant maps a variant token to its CSS form.
pub fn resolve_variant(v: &str, theme: &TailwindTheme) -> Option<Variant> {
    if let Some(cv) = custom_variant(v, theme) {
        return Some(cv);
    }
    let r = parse_variant_token(v, theme)?;
    if r.rel {
        return None;
    }
    Some(r)
}

fn parse_variant_token(v: &str, theme: &TailwindTheme) -> Option<Variant> {
    if v.starts_with('[') && v.ends_with(']') && v.len() >= 2 {
        return arbitrary_variant(&v[1..v.len() - 1]);
    }
    let parts = top_level_split(v, b'/');
    if parts.len() > 2 {
        return None;
    }
    let name = parts[0];
    let has_mod = parts.len() == 2;
    let mut m = String::new();
    if has_mod {
        m = parts[1].to_string();
        if m.is_empty() {
            return None;
        }
    }
    if let Some(sv) = static_variant(name, theme) {
        if has_mod {
            return None;
        }
        return Some(sv);
    }
    for c in root_candidates(name) {
        if compound_with(c.root) != 0 {
            if !c.has_val || c.val.is_empty() {
                return None;
            }
            let mut inner = c.val.to_string();
            if has_mod && (c.root == "not" || c.root == "has" || c.root == "in") {
                inner = format!("{inner}/{m}");
                m.clear();
            }
            let iv = parse_variant_token(&inner, theme)?;
            return compound_variant(c.root, iv, &m, theme);
        }
        if is_functional_root(c.root) {
            return functional_variant(c.root, c.val, c.has_val, &m, has_mod, theme);
        }
    }
    None
}

struct RootCand<'a> {
    root: &'a str,
    val: &'a str,
    has_val: bool,
}

fn root_candidates(name: &str) -> Vec<RootCand<'_>> {
    let mut out = Vec::new();
    if is_variant_root(name) {
        out.push(RootCand {
            root: name,
            val: "",
            has_val: false,
        });
    }
    let mut cur = name.rfind('-');
    while let Some(i) = cur {
        if i == 0 {
            break;
        }
        let root = &name[..i];
        if is_variant_root(root) {
            let val = &name[i + 1..];
            if val.is_empty() || (root == "@" && name.as_bytes()[i] == b'-') {
                break;
            }
            out.push(RootCand {
                root,
                val,
                has_val: true,
            });
        }
        cur = name[..i].rfind('-');
    }
    if name.starts_with('@') && name.len() > 1 {
        out.push(RootCand {
            root: "@",
            val: &name[1..],
            has_val: true,
        });
    }
    out
}

fn is_variant_root(s: &str) -> bool {
    is_functional_root(s) || compound_with(s) != 0
}

fn static_variant(name: &str, theme: &TailwindTheme) -> Option<Variant> {
    if let Some(bp) = theme.screens.get(name)
        && !bp.is_empty()
        && !bp.contains("var(")
    {
        return Some(Variant {
            ats: vec![format!("@media (min-width: {bp})")],
            rank: order_rank("#min", &dim_key(bp, false, true)),
            comp: COMP_AT,
            ..Default::default()
        });
    }
    if name == "dark" {
        return Some(dark_variant(theme));
    }
    if let Some(d) = static_def(name) {
        return Some(from_static(name, "", d));
    }
    if let Some((d, order)) = extra_static(name) {
        return Some(from_static(order, "~", d));
    }
    None
}

fn from_static(order_name: &str, sub: &str, d: StaticDef) -> Variant {
    let mut v = Variant {
        rank: order_rank(order_name, sub),
        comp: d.comp,
        hook: d.hook,
        ..Default::default()
    };
    if !d.sels.is_empty() {
        v.sel = d.sels.join(", ");
    }
    if !d.at.is_empty() {
        v.ats = vec![d.at];
    }
    v
}

fn dark_variant(theme: &TailwindTheme) -> Variant {
    let rank = order_rank("dark", "");
    match theme.dark_mode.as_str() {
        "class" | "selector" => {
            let sel = if theme.dark_selector.is_empty() {
                ".dark"
            } else {
                &theme.dark_selector
            };
            Variant {
                sel: format!("&:where({sel}, {sel} *)"),
                rank,
                comp: COMP_SEL,
                ..Default::default()
            }
        }
        _ => Variant {
            ats: vec!["@media (prefers-color-scheme: dark)".into()],
            rank,
            comp: COMP_AT,
            ..Default::default()
        },
    }
}

fn arbitrary_variant(raw: &str) -> Option<Variant> {
    let decoded = decode_arbitrary(raw);
    let inner = decoded.trim();
    if inner.is_empty() {
        return None;
    }
    let rank = format!("{ARBITRARY_VARIANT_ORDER:02}:{inner}");
    let ib = inner.as_bytes();
    if ib[0] == b'@' {
        if inner.contains('&') {
            return None;
        }
        let mut i = 1;
        while i < ib.len() && (ib[i].is_ascii_lowercase() || ib[i] == b'-') {
            i += 1;
        }
        let (name, params) = (&inner[..i], inner[i..].trim());
        if name.len() < 2 {
            return None;
        }
        let comp = match name {
            "@media" | "@supports" | "@container" => COMP_AT,
            _ => 0,
        };
        let mut at = name.to_string();
        if !params.is_empty() {
            at = format!("{at} {params}");
        }
        return Some(Variant {
            ats: vec![at],
            rank,
            comp,
            ..Default::default()
        });
    }
    let rel = ib[0] == b'>' || ib[0] == b'+' || ib[0] == b'~';
    let inner = if rel {
        format!("{} {}", &inner[..1], inner[1..].trim())
    } else {
        inner.to_string()
    };
    let mut sel = inner.clone();
    if !rel && !inner.contains('&') {
        sel = format!("&:is({inner})");
    }
    let comp = if inner.contains("::") { 0 } else { COMP_SEL };
    let rank = format!("{ARBITRARY_VARIANT_ORDER:02}:{sel}");
    let mut v = Variant {
        sel: sel.clone(),
        rank,
        comp,
        rel,
        ..Default::default()
    };
    if !rel {
        v.scoped = scope_selector_list(&sel);
    }
    Some(v)
}

fn scope_selector_list(sel: &str) -> String {
    let parts = top_level_split(sel, b',');
    if parts.len() < 2 {
        return String::new();
    }
    let mut changed = false;
    let mut out = Vec::new();
    for p in parts {
        let p = p.trim();
        if !p.contains('&') {
            out.push(format!("& {p}"));
            changed = true;
        } else {
            out.push(p.to_string());
        }
    }
    if !changed {
        return String::new();
    }
    out.join(", ")
}

fn attr_value(e: &str) -> String {
    let Some((k, val)) = e.split_once('=') else {
        return e.to_string();
    };
    let val = val.trim();
    if val.is_empty() {
        return format!("{k}=\"\"");
    }
    let vb = val.as_bytes();
    if vb[0] == b'\'' || vb[0] == b'"' {
        return e.to_string();
    }
    if vb.len() > 1 {
        let last = vb[vb.len() - 1];
        if vb[vb.len() - 2] == b' ' && matches!(last, b'i' | b'I' | b's' | b'S') {
            return format!("{k}=\"{}\" {}", &val[..val.len() - 2], last as char);
        }
    }
    format!("{k}=\"{val}\"")
}

fn valid_attr_selector(e: &str) -> bool {
    let b = e.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'-' || c == b'_' || c.is_ascii_alphanumeric() || c >= 0x80 {
            i += 1;
            continue;
        }
        break;
    }
    if i == 0 {
        return false;
    }
    let mut rest = e[i..].trim_start_matches(' ');
    if rest.is_empty() {
        return e[i..].trim().is_empty();
    }
    if b"~|^$*".contains(&rest.as_bytes()[0]) {
        rest = &rest[1..];
    }
    rest.starts_with('=')
}

fn value_sub(arbitrary: bool, val: &str) -> String {
    if arbitrary {
        return format!("1{val}");
    }
    format!("0{val}")
}

fn functional_variant(
    root: &str,
    val: &str,
    has_val: bool,
    m: &str,
    has_mod: bool,
    theme: &TailwindTheme,
) -> Option<Variant> {
    let mut arbitrary = false;
    let mut val = val.to_string();
    if has_val {
        if val.starts_with('[') && val.ends_with(']') && val.len() >= 2 {
            arbitrary = true;
            let raw = decode_arbitrary(&val[1..val.len() - 1]);
            val = raw.trim().to_string();
            if val.is_empty() {
                return None;
            }
            if (root == "aria" || root == "data") && !valid_attr_selector(&raw) {
                return None;
            }
        } else if !valid_named_value(&val) {
            return None;
        }
    }
    match root {
        "min" | "max" => {
            if !has_val || has_mod {
                return None;
            }
            let w = breakpoint_value(&val, arbitrary, &theme.screens)?;
            if root == "max" {
                return Some(Variant {
                    ats: vec![format!("@media (width < {w})")],
                    rank: order_rank("#max", &dim_key(&w, true, !arbitrary)),
                    comp: COMP_AT,
                    ..Default::default()
                });
            }
            return Some(Variant {
                ats: vec![format!("@media (min-width: {w})")],
                rank: order_rank("#min", &dim_key(&w, false, !arbitrary)),
                comp: COMP_AT,
                ..Default::default()
            });
        }
        "@" | "@min" | "@max" => {
            if !has_val {
                return None;
            }
            let w = breakpoint_value(&val, arbitrary, &container_sizes(theme))?;
            let name = if has_mod {
                format!("{m} ")
            } else {
                String::new()
            };
            if root == "@max" {
                return Some(Variant {
                    ats: vec![format!("@container {name}(width < {w})")],
                    rank: order_rank("#cmax", &dim_key(&w, true, false)),
                    comp: COMP_AT,
                    ..Default::default()
                });
            }
            return Some(Variant {
                ats: vec![format!("@container {name}(width >= {w})")],
                rank: order_rank("#cmin", &dim_key(&w, false, false)),
                comp: COMP_AT,
                ..Default::default()
            });
        }
        _ => {}
    }
    if !has_val || has_mod {
        return None;
    }
    let rank = order_rank(root, &value_sub(arbitrary, &val));
    let sel = match root {
        "aria" => {
            if arbitrary {
                format!("&[aria-{}]", attr_value(&val))
            } else {
                format!("&[aria-{val}=\"true\"]")
            }
        }
        "data" => {
            if arbitrary {
                format!("&[data-{}]", attr_value(&val))
            } else {
                format!("&[data-{val}]")
            }
        }
        "nth" | "nth-last" | "nth-of-type" | "nth-last-of-type" => {
            if !arbitrary && !valid_nth(&val) {
                return None;
            }
            let f = match root {
                "nth" => ":nth-child",
                "nth-last" => ":nth-last-child",
                "nth-of-type" => ":nth-of-type",
                _ => ":nth-last-of-type",
            };
            format!("&{f}({val})")
        }
        "supports" => return Some(supports_variant(&val, rank)),
        _ => return None,
    };
    Some(Variant {
        sel,
        rank,
        comp: COMP_SEL,
        ..Default::default()
    })
}

fn valid_nth(s: &str) -> bool {
    if s == "odd" || s == "even" {
        return true;
    }
    matches!(atoi(s), Some(n) if n > 0)
}

fn supports_variant(val: &str, rank: String) -> Variant {
    let mut m = val.to_string();
    if is_function_like(&m) {
        for kw in ["and", "or", "not"] {
            m = replace_word(&m, kw, &format!(" {kw} "));
        }
        return Variant {
            ats: vec![format!("@supports {m}")],
            rank,
            comp: COMP_AT,
            ..Default::default()
        };
    }
    if !m.contains(':') {
        m.push_str(": var(--tw)");
    }
    if !(m.starts_with('(') && m.ends_with(')')) {
        m = format!("({m})");
    }
    Variant {
        ats: vec![format!("@supports {m}")],
        rank,
        comp: COMP_AT,
        ..Default::default()
    }
}

fn is_function_like(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && (b[i] == b'-' || b[i] == b'_' || b[i].is_ascii_alphanumeric()) {
        i += 1;
    }
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
        i += 1;
    }
    i < b.len() && b[i] == b'('
}

fn replace_word(s: &str, word: &str, repl: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i..].starts_with(word.as_bytes())
            && word_boundary(b, i as isize - 1)
            && word_boundary(b, (i + word.len()) as isize)
        {
            out.extend_from_slice(repl.as_bytes());
            i += word.len();
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_default()
}

fn word_boundary(s: &[u8], i: isize) -> bool {
    if i < 0 || i as usize >= s.len() {
        return true;
    }
    let c = s[i as usize];
    !(c == b'_' || c.is_ascii_alphanumeric())
}

fn container_sizes(theme: &TailwindTheme) -> StrMap {
    let mut m = container_screens();
    for (k, v) in &theme.containers {
        m.insert(k.clone(), v.clone());
    }
    m
}

fn breakpoint_value(val: &str, arbitrary: bool, scale: &StrMap) -> Option<String> {
    if arbitrary {
        if val.contains("var(") {
            return None;
        }
        return Some(val.to_string());
    }
    let w = scale.get(val)?;
    if w.is_empty() || w.contains("var(") {
        return None;
    }
    Some(w.clone())
}

fn dim_key(val: &str, desc: bool, named: bool) -> String {
    let Some((mut n, mut unit)) = split_dim(val) else {
        return format!("1{val}");
    };
    if named && unit == "px" && [640.0, 768.0, 1024.0, 1280.0, 1536.0].contains(&n) {
        n /= 16.0;
        unit = "rem".into();
    }
    if desc {
        n = 1e7 - n;
    }
    format!("0{unit}|{:016.4}", n.max(0.0))
}

fn split_dim(s: &str) -> Option<(f64, String)> {
    let s = s.trim();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len()
        && (b[i].is_ascii_digit() || b[i] == b'.' || (i == 0 && (b[i] == b'-' || b[i] == b'+')))
    {
        i += 1;
    }
    let n = parse_float(&s[..i])?;
    let u = to_lower(&s[i..]);
    match u.as_str() {
        "" => Some((n, "px".into())),
        "px" | "rem" | "em" => Some((n, u)),
        _ => None,
    }
}

fn rep_amp(sel: &str, repl: &str, star: bool) -> String {
    let b = sel.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    for i in 0..b.len() {
        if b[i] != b'&' {
            out.push(b[i]);
            continue;
        }
        if star {
            if i + 1 < b.len() && b":[.#".contains(&b[i + 1]) {
                continue;
            }
            out.push(b'*');
            continue;
        }
        out.extend_from_slice(repl.as_bytes());
    }
    String::from_utf8(out).unwrap_or_default()
}

fn compound_variant(root: &str, inner: Variant, m: &str, theme: &TailwindTheme) -> Option<Variant> {
    if !inner.alts.is_empty() || inner.comp & compound_with(root) == 0 {
        return None;
    }
    let mut rank = order_rank(root, &format!("{}|", inner.rank));
    if !m.is_empty() {
        rank.push('1');
        rank.push_str(m);
    } else {
        rank.push('0');
    }
    match root {
        "not" => not_variant(inner, rank),
        "group" | "peer" => {
            if inner.rel || inner.sel.is_empty() {
                return None;
            }
            let mut cls = root.to_string();
            if !theme.prefix.is_empty() {
                cls = format!("{}:{root}", theme.prefix);
            }
            cls = format!(".{}", escape_class(&cls));
            if !m.is_empty() {
                cls = format!("{cls}\\/{}", escape_class(m));
            }
            let mm = format!(":where({cls})");
            let mut k = rep_amp(&inner.sel, &mm, false);
            if top_level_split(&k, b',').len() > 1 {
                k = format!(":is({k})");
            }
            let comb = if root == "peer" { " ~ *" } else { " *" };
            Some(Variant {
                sel: format!("&:is({k}{comb})"),
                ats: inner.ats,
                rank,
                comp: COMP_SEL,
                ..Default::default()
            })
        }
        "in" => {
            if !m.is_empty() || inner.rel || inner.sel.is_empty() {
                return None;
            }
            Some(Variant {
                sel: format!(":where({}) &", rep_amp(&inner.sel, "*", true)),
                ats: inner.ats,
                rank,
                comp: COMP_SEL,
                ..Default::default()
            })
        }
        "has" => {
            if !m.is_empty() || inner.sel.is_empty() {
                return None;
            }
            Some(Variant {
                sel: format!("&:has({})", rep_amp(&inner.sel, "*", true)),
                ats: inner.ats,
                rank,
                comp: COMP_SEL,
                ..Default::default()
            })
        }
        _ => None,
    }
}

fn negate_at(at: &str) -> String {
    let (name, params) = at.split_once(' ').unwrap_or((at, ""));
    if let Some(rest) = params.strip_prefix("not ") {
        return format!("{name} {rest}");
    }
    format!("{name} not {params}")
}

fn not_variant(inner: Variant, rank: String) -> Option<Variant> {
    if inner.rel || inner.ats.len() > 1 {
        return None;
    }
    let mut sel_arm = None;
    let mut at_arm = None;
    if !inner.sel.is_empty() {
        if inner.sel.contains("::") {
            return None;
        }
        let parts: Vec<String> = top_level_split(&inner.sel, b',')
            .into_iter()
            .map(|p| rep_amp(p.trim(), "*", true))
            .collect();
        sel_arm = Some(Variant {
            sel: format!("&:not({})", parts.join(", ")),
            rank: rank.clone(),
            comp: COMP_SEL,
            ..Default::default()
        });
    }
    if inner.ats.len() == 1 {
        let at = &inner.ats[0];
        if at == "@starting-style"
            || !(at.starts_with("@media")
                || at.starts_with("@supports")
                || at.starts_with("@container"))
        {
            return None;
        }
        at_arm = Some(Variant {
            ats: vec![negate_at(at)],
            rank: rank.clone(),
            comp: COMP_AT,
            ..Default::default()
        });
    }
    match (sel_arm, at_arm) {
        (Some(s), Some(a)) => Some(Variant {
            alts: vec![s, a],
            rank,
            comp: COMP_SEL,
            ..Default::default()
        }),
        (Some(s), None) => Some(s),
        (None, Some(a)) => Some(a),
        (None, None) => None,
    }
}

fn subst_sel(tpl: &str, cur: &str) -> String {
    let parts = top_level_split(cur, b',');
    if parts.len() == 1 {
        return tpl.replace('&', cur);
    }
    if !cur.contains("::") {
        return tpl.replace('&', &format!(":is({cur})"));
    }
    let out: Vec<String> = parts.iter().map(|p| tpl.replace('&', p.trim())).collect();
    out.join(", ")
}

/// applyVariants builds the final selector and wrapping at-rules.
pub fn apply_variants(base_sel: &str, vs: &[Variant]) -> (String, Vec<String>) {
    let mut cur = "&".to_string();
    let mut ats = Vec::new();
    for v in vs {
        let tpl = if !v.scoped.is_empty() {
            &v.scoped
        } else {
            &v.sel
        };
        if !tpl.is_empty() {
            cur = subst_sel(tpl, &cur);
        }
        ats.extend(v.ats.iter().cloned());
    }
    (cur.replace('&', &format!(".{base_sel}")), ats)
}

/// wrapAtRules wraps a block in at-rules, outermost first.
pub fn wrap_at_rules(sel: &str, decls: &str, ats: &[String]) -> String {
    let mut out = format!("{sel}{{{decls}}}");
    for at in ats.iter().rev() {
        out = format!("{at}{{{out}}}");
    }
    out
}

/// classToRule converts one class to its rule text and sort key.
pub fn class_to_rule(cls: &str, theme: &TailwindTheme) -> (String, String) {
    class_to_rule_in(cls, theme, &[])
}

pub(super) fn class_to_rule_in(
    cls: &str,
    theme: &TailwindTheme,
    stack: &[&str],
) -> (String, String) {
    let pb = paren_to_bracket(cls);
    let (mut tokens, base, important) = split_class(&pb);
    if !theme.prefix.is_empty() {
        if tokens.is_empty() || tokens[0] != theme.prefix {
            return (String::new(), String::new());
        }
        tokens.remove(0);
    }
    if base.is_empty() {
        return (String::new(), String::new());
    }
    let imp = important || theme.important == "true";
    let (mut css, custom) = match expand(base, imp, theme, stack) {
        Some(c) => (c, true),
        None => (generate_css(base, theme), false),
    };
    if css.is_empty() && base.starts_with('-') && negatable_root(&base[1..]) {
        css = negate_css(&base[1..], theme);
    }
    if css.is_empty() {
        css = container_utility_css(base).unwrap_or_default();
    }
    if css.is_empty() || (!custom && css != CONTAINER_MARKER && !valid_declaration_block(&css)) {
        return (String::new(), String::new());
    }
    if !custom && imp && css != CONTAINER_MARKER {
        css = add_important(&css);
    }
    let mut combos: Vec<Vec<Variant>> = vec![Vec::new()];
    let mut ranks: Vec<String> = Vec::with_capacity(tokens.len());
    for vt in &tokens {
        let Some(v) = resolve_variant(vt, theme) else {
            return (String::new(), String::new());
        };
        ranks.push(v.rank.clone());
        let arms = if v.alts.is_empty() { vec![v] } else { v.alts };
        let mut next = Vec::new();
        for c in &combos {
            for a in &arms {
                let mut n = c.clone();
                n.push(a.clone());
                next.push(n);
            }
        }
        combos = next;
    }
    let hook = combos.iter().any(|c| c.iter().any(|v| v.hook));
    if hook && !css.contains("content:") {
        css = format!("content: var(--tw-content); {}", css.trim());
    }
    let suffix = selector_suffix(base);
    let esc = escape_class(cls);
    let mut rules = Vec::new();
    for c in &combos {
        let (mut sel, ats) = apply_variants(&esc, c);
        if is_sibling_utility(base) {
            sel = format!(":where({sel} > :not(:last-child))");
        } else if !suffix.is_empty() {
            sel = append_to_parts(&sel, suffix);
        }
        let scope = &theme.important;
        if !scope.is_empty() && scope != "true" {
            sel = scope_parts(&sel, scope);
        }
        if css == CONTAINER_MARKER {
            rules.push(container_rules(&sel, &ats, theme));
            continue;
        }
        rules.push(wrap_at_rules(&sel, css.trim(), &ats));
    }
    (rules.join("\n"), rule_sort_key(cls, &ranks, &css))
}

fn append_to_parts(sel: &str, suffix: &str) -> String {
    let parts: Vec<String> = top_level_split(sel, b',')
        .into_iter()
        .map(|p| {
            let p = p.trim();
            if suffix.starts_with("::") {
                format!("{p}{suffix}")
            } else {
                format!("{p} {suffix}")
            }
        })
        .collect();
    parts.join(", ")
}

fn scope_parts(sel: &str, scope: &str) -> String {
    let parts: Vec<String> = top_level_split(sel, b',')
        .into_iter()
        .map(|p| format!("{scope} {}", p.trim()))
        .collect();
    parts.join(", ")
}

// tailwind_custom.go: custom variants.

/// variantChainSep joins the heads of a nested custom variant template.
pub const VARIANT_CHAIN_SEP: &str = "\n";

/// customVariant resolves a `@custom-variant` name.
pub fn custom_variant(name: &str, theme: &TailwindTheme) -> Option<Variant> {
    let tmpl = theme.custom_variants.get(name)?.trim();
    let rank = format!("{:02}:custom:{name}", ARBITRARY_VARIANT_ORDER - 1);
    if tmpl.contains(VARIANT_CHAIN_SEP) {
        return chain_variant(tmpl.split(VARIANT_CHAIN_SEP), rank);
    }
    if tmpl.starts_with("@media") || tmpl.starts_with("@supports") || tmpl.starts_with("@container")
    {
        return Some(Variant {
            ats: vec![tmpl.to_string()],
            rank,
            comp: COMP_AT,
            ..Default::default()
        });
    }
    if tmpl.starts_with('@') {
        return Some(Variant {
            ats: vec![tmpl.to_string()],
            rank,
            ..Default::default()
        });
    }
    if tmpl.matches('&').count() == 1 {
        return Some(Variant {
            sel: tmpl.to_string(),
            rank,
            comp: COMP_SEL,
            ..Default::default()
        });
    }
    None
}

fn chain_variant<'a>(heads: impl Iterator<Item = &'a str>, rank: String) -> Option<Variant> {
    let mut v = Variant {
        rank,
        ..Default::default()
    };
    let mut sel = "&".to_string();
    for h in heads {
        if h.starts_with('@') {
            v.ats.push(h.to_string());
            v.comp |= COMP_AT;
        } else if h.matches('&').count() == 1 {
            sel = h.replacen('&', &sel, 1);
            v.comp |= COMP_SEL;
        } else {
            return None;
        }
    }
    if sel != "&" {
        v.sel = sel;
    }
    Some(v)
}
