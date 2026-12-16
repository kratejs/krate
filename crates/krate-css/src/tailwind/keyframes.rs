//! Go tailwind_keyframes.go (animations, @property registrations, usage)
//! and tailwind_preflight.go.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use super::gostr::StrSet;
use super::theme::{TailwindTheme, default_font_family};
use super::v4::mask_properties;

const BUILTIN_KEYFRAMES: &[(&str, &str)] = &[
    ("spin", "to{transform:rotate(360deg)}"),
    ("ping", "75%,100%{transform:scale(2);opacity:0}"),
    ("pulse", "50%{opacity:0.5}"),
    (
        "bounce",
        "0%,100%{transform:translateY(-25%);animation-timing-function:cubic-bezier(0.8,0,1,1)}50%{transform:none;animation-timing-function:cubic-bezier(0,0,0.2,1)}",
    ),
];

const BUILTIN_ANIMATIONS: &[(&str, &str)] = &[
    ("spin", "spin 1s linear infinite"),
    ("ping", "ping 1s cubic-bezier(0, 0, 0.2, 1) infinite"),
    ("pulse", "pulse 2s cubic-bezier(0.4, 0, 0.6, 1) infinite"),
    ("bounce", "bounce 1s infinite"),
];

fn lookup(t: &[(&str, &str)], k: &str) -> Option<String> {
    t.iter()
        .find(|(n, _)| *n == k)
        .map(|(_, v)| (*v).to_string())
}

/// animationValue resolves animate-<name> against the theme, then built-ins.
pub fn animation_value(name: &str, theme: &TailwindTheme) -> Option<String> {
    if let Some(v) = theme.animation.get(name)
        && !v.is_empty()
    {
        return Some(v.clone());
    }
    if let Some(v) = theme.animation.get(&format!("animate-{name}"))
        && !v.is_empty()
    {
        return Some(v.clone());
    }
    lookup(BUILTIN_ANIMATIONS, name)
}

/// keyframesBody resolves a keyframes name to its body.
pub fn keyframes_body(name: &str, theme: &TailwindTheme) -> Option<String> {
    if let Some(v) = theme.keyframes.get(name)
        && !v.is_empty()
    {
        return Some(v.clone());
    }
    lookup(BUILTIN_KEYFRAMES, name)
}

/// A custom property registered with @property.
#[derive(Clone, Debug, Default)]
pub struct TwProperty {
    pub name: String,
    pub initial: String,
    pub has_init: bool,
    /// "" means "*".
    pub syntax: String,
}

fn tp(name: &str) -> TwProperty {
    TwProperty {
        name: name.into(),
        ..Default::default()
    }
}

/// tpi.
pub fn tpi(name: &str, init: &str) -> TwProperty {
    TwProperty {
        name: name.into(),
        initial: init.into(),
        has_init: true,
        syntax: String::new(),
    }
}

fn tps(name: &str, syntax: &str, init: &str) -> TwProperty {
    TwProperty {
        name: name.into(),
        initial: init.into(),
        has_init: true,
        syntax: syntax.into(),
    }
}

/// twProperties.
pub static TW_PROPERTIES: LazyLock<Vec<TwProperty>> = LazyLock::new(|| {
    let mut v = vec![
        tp("--tw-backdrop-blur"),
        tp("--tw-backdrop-brightness"),
        tp("--tw-backdrop-contrast"),
        tp("--tw-backdrop-grayscale"),
        tp("--tw-backdrop-hue-rotate"),
        tp("--tw-backdrop-invert"),
        tp("--tw-backdrop-opacity"),
        tp("--tw-backdrop-saturate"),
        tp("--tw-backdrop-sepia"),
        tp("--tw-blur"),
        tp("--tw-brightness"),
        tp("--tw-contrast"),
        tp("--tw-grayscale"),
        tp("--tw-hue-rotate"),
        tp("--tw-invert"),
        tp("--tw-opacity"),
        tp("--tw-saturate"),
        tp("--tw-sepia"),
        tp("--tw-drop-shadow"),
        tp("--tw-drop-shadow-color"),
        tps("--tw-drop-shadow-alpha", "<percentage>", "100%"),
        tp("--tw-drop-shadow-size"),
        tpi("--tw-border-style", "solid"),
        tps("--tw-border-spacing-x", "<length>", "0"),
        tps("--tw-border-spacing-y", "<length>", "0"),
        tpi("--tw-content", "\"\""),
        tpi("--tw-divide-x-reverse", "0"),
        tpi("--tw-divide-y-reverse", "0"),
        tp("--tw-duration"),
        tp("--tw-ease"),
        tp("--tw-font-weight"),
        tp("--tw-leading"),
        tp("--tw-tracking"),
        tp("--tw-gradient-position"),
        tps("--tw-gradient-from", "<color>", "#0000"),
        tps("--tw-gradient-via", "<color>", "#0000"),
        tps("--tw-gradient-to", "<color>", "#0000"),
        tp("--tw-gradient-stops"),
        tp("--tw-gradient-via-stops"),
        tps("--tw-gradient-from-position", "<length-percentage>", "0%"),
        tps("--tw-gradient-via-position", "<length-percentage>", "50%"),
        tps("--tw-gradient-to-position", "<length-percentage>", "100%"),
        tpi("--tw-shadow", "0 0 #0000"),
        tp("--tw-shadow-color"),
        tps("--tw-shadow-alpha", "<percentage>", "100%"),
        tpi("--tw-inset-shadow", "0 0 #0000"),
        tp("--tw-inset-shadow-color"),
        tps("--tw-inset-shadow-alpha", "<percentage>", "100%"),
        tp("--tw-ring-color"),
        tpi("--tw-ring-shadow", "0 0 #0000"),
        tp("--tw-inset-ring-color"),
        tpi("--tw-inset-ring-shadow", "0 0 #0000"),
        tp("--tw-ring-inset"),
        tps("--tw-ring-offset-width", "<length>", "0px"),
        tpi("--tw-ring-offset-color", "#fff"),
        tpi("--tw-ring-offset-shadow", "0 0 #0000"),
        tp("--tw-text-shadow-color"),
        tps("--tw-text-shadow-alpha", "<percentage>", "100%"),
        tpi("--tw-outline-style", "solid"),
        tp("--tw-rotate-x"),
        tp("--tw-rotate-y"),
        tp("--tw-rotate-z"),
        tp("--tw-skew-x"),
        tp("--tw-skew-y"),
        tpi("--tw-scale-x", "1"),
        tpi("--tw-scale-y", "1"),
        tpi("--tw-scale-z", "1"),
        tpi("--tw-translate-x", "0"),
        tpi("--tw-translate-y", "0"),
        tpi("--tw-translate-z", "0"),
        tpi("--tw-scroll-snap-strictness", "proximity"),
        tp("--tw-contain-size"),
        tp("--tw-contain-layout"),
        tp("--tw-contain-paint"),
        tp("--tw-contain-style"),
        tps("--tw-scrollbar-thumb", "<color>", "#0000"),
        tps("--tw-scrollbar-track", "<color>", "#0000"),
        tpi("--tw-space-x-reverse", "0"),
        tpi("--tw-space-y-reverse", "0"),
        tp("--tw-pan-x"),
        tp("--tw-pan-y"),
        tp("--tw-pinch-zoom"),
        tp("--tw-ordinal"),
        tp("--tw-slashed-zero"),
        tp("--tw-numeric-figure"),
        tp("--tw-numeric-spacing"),
        tp("--tw-numeric-fraction"),
    ];
    v.extend(mask_properties());
    v
});

/// twPropertyByName.
pub static TW_PROPERTY_BY_NAME: LazyLock<HashMap<String, TwProperty>> = LazyLock::new(|| {
    TW_PROPERTIES
        .iter()
        .map(|p| (p.name.clone(), p.clone()))
        .collect()
});

static ANIMATION_DECL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[;{\t\n\f\r ])animation(?:-name)?:[\t\n\f\r ]*([^;}]*)").unwrap()
});
static ANIMATION_IDENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"-?[A-Za-z_][A-Za-z0-9_-]*").unwrap());

/// twUsage records the keyframes and --tw-* properties emitted rules use.
#[derive(Clone, Debug, Default)]
pub struct TwUsage {
    pub keyframes: StrSet,
    pub props: StrSet,
}

impl TwUsage {
    pub fn reset(&mut self) {
        self.keyframes.clear();
        self.props.clear();
    }

    /// record scans one emitted rule.
    pub fn record(&mut self, rule: &str, theme: &TailwindTheme) {
        if rule.contains("animation") {
            for m in ANIMATION_DECL.captures_iter(rule) {
                let mut value = m[1].to_string();
                if let Some(name) = value.trim().strip_prefix("var(--animate-") {
                    let name = name.strip_suffix(')').unwrap_or(name).to_string();
                    if let Some(v) = animation_value(&name, theme) {
                        value = v;
                    }
                }
                for id in ANIMATION_IDENT.find_iter(&value) {
                    if keyframes_body(id.as_str(), theme).is_some() {
                        self.keyframes.insert(id.as_str().to_string());
                    }
                }
            }
        }
        let mut rest = rule;
        while let Some(i) = rest.find("--tw-") {
            rest = &rest[i..];
            let b = rest.as_bytes();
            let mut n = "--tw-".len();
            while n < b.len()
                && (b[n].is_ascii_lowercase() || b[n].is_ascii_digit() || b[n] == b'-')
            {
                n += 1;
            }
            let name = &rest[..n];
            if TW_PROPERTY_BY_NAME.contains_key(name) {
                self.props.insert(name.to_string());
            }
            rest = &rest[n..];
        }
    }

    /// KeyframesCSS for the recorded usage.
    pub fn keyframes_css(&self, theme: &TailwindTheme) -> String {
        let mut b = String::new();
        let mut names: Vec<&String> = self.keyframes.iter().collect();
        names.sort();
        for n in names {
            let body = keyframes_body(n, theme).unwrap_or_default();
            b.push_str(&format!("@keyframes {n}{{{body}}}\n"));
        }
        let mut props: Vec<&String> = self.props.iter().collect();
        props.sort();
        for n in props {
            let p = &TW_PROPERTY_BY_NAME[n.as_str()];
            let syntax = if p.syntax.is_empty() { "*" } else { &p.syntax };
            b.push_str(&format!(
                "@property {n}{{syntax:\"{syntax}\";inherits:false"
            ));
            if p.has_init {
                b.push_str(&format!(";initial-value:{}", p.initial));
            }
            b.push_str("}\n");
        }
        b
    }
}

/// TailwindPreflight returns Tailwind v4's Preflight base reset.
pub fn tailwind_preflight(theme: &TailwindTheme) -> String {
    let mut b = String::new();
    let mut w = |s: &str| {
        b.push_str(s);
        b.push('\n');
    };
    w(
        "*,::after,::before,::backdrop,::file-selector-button{box-sizing:border-box;margin:0;padding:0;border:0 solid}",
    );
    w(&format!(
        "html,:host{{line-height:1.5;-webkit-text-size-adjust:100%;tab-size:4;font-family:{};font-feature-settings:normal;font-variation-settings:normal;-webkit-tap-highlight-color:transparent}}",
        font_or_default(theme, "sans")
    ));
    w("hr{height:0;color:inherit;border-top-width:1px}");
    w(
        "abbr:where([title]){-webkit-text-decoration:underline dotted;text-decoration:underline dotted}",
    );
    w("h1,h2,h3,h4,h5,h6{font-size:inherit;font-weight:inherit}");
    w("a{color:inherit;-webkit-text-decoration:inherit;text-decoration:inherit}");
    w("b,strong{font-weight:bolder}");
    w(&format!(
        "code,kbd,samp,pre{{font-family:{};font-feature-settings:normal;font-variation-settings:normal;font-size:1em}}",
        font_or_default(theme, "mono")
    ));
    w("small{font-size:80%}");
    w("sub,sup{font-size:75%;line-height:0;position:relative;vertical-align:baseline}");
    w("sub{bottom:-0.25em}");
    w("sup{top:-0.5em}");
    w("table{text-indent:0;border-color:inherit;border-collapse:collapse}");
    w(":-moz-focusring:where(:not(iframe)){outline:auto}");
    w("progress{vertical-align:baseline}");
    w("summary{display:list-item}");
    w("ol,ul,menu{list-style:none}");
    w("img,svg,video,canvas,audio,iframe,embed,object{display:block;vertical-align:middle}");
    w("img,video{max-width:100%;height:auto}");
    w(
        "button,input,select,optgroup,textarea,::file-selector-button{font:inherit;font-feature-settings:inherit;font-variation-settings:inherit;letter-spacing:inherit;color:inherit;border-radius:0;background-color:transparent;opacity:1}",
    );
    w(":where(select:is([multiple],[size])) optgroup{font-weight:bolder}");
    w(":where(select:is([multiple],[size])) optgroup option{padding-inline-start:20px}");
    w("::file-selector-button{margin-inline-end:4px}");
    w("::placeholder{opacity:1}");
    w(
        "@supports (not (-webkit-appearance:-apple-pay-button)) or (contain-intrinsic-size:1px){::placeholder{color:currentcolor}@supports (color:color-mix(in lab,red,red)){::placeholder{color:color-mix(in oklab,currentcolor 50%,transparent)}}}",
    );
    w("textarea{resize:vertical}");
    w("::-webkit-search-decoration{-webkit-appearance:none}");
    w("::-webkit-date-and-time-value{min-height:1lh;text-align:inherit}");
    w("::-webkit-datetime-edit{display:inline-flex}");
    w("::-webkit-datetime-edit-fields-wrapper{padding:0}");
    w(
        "::-webkit-datetime-edit,::-webkit-datetime-edit-year-field,::-webkit-datetime-edit-month-field,::-webkit-datetime-edit-day-field,::-webkit-datetime-edit-hour-field,::-webkit-datetime-edit-minute-field,::-webkit-datetime-edit-second-field,::-webkit-datetime-edit-millisecond-field,::-webkit-datetime-edit-meridiem-field{padding-block:0}",
    );
    w("::-webkit-calendar-picker-indicator{line-height:1}");
    w(":-moz-ui-invalid{box-shadow:none}");
    w(
        "button,input:where([type='button'],[type='reset'],[type='submit']),::file-selector-button{appearance:button}",
    );
    w("::-webkit-inner-spin-button,::-webkit-outer-spin-button{height:auto}");
    w("[hidden]:where(:not([hidden='until-found'])){display:none !important}");
    b
}

fn font_or_default(theme: &TailwindTheme, key: &str) -> String {
    if let Some(v) = theme.font_family.get(key)
        && !v.is_empty()
    {
        return theme.theme_ref(&format!("font-{key}"), v);
    }
    if let Some(d) = default_font_family().get(key) {
        return d.clone();
    }
    "sans-serif".into()
}
