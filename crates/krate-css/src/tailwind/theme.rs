//! The Tailwind theme (Go tailwind_rules.go) and `@theme` handling (Go
//! tailwind_theme_css.go).

use std::cell::RefCell;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::cssparse::{CssAtRule, read_at_rule, split_css_body, top_level_at_rules};
use super::gostr::{StrMap, StrSet, fields, sorted_keys, sorted_set};
use super::keyframes::animation_value;
use super::palette::default_colors;
use super::v4::{DEFAULT_TRACKING, container_size};

/// TailwindTheme holds user-customizable theme values for the generator.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TailwindTheme {
    pub spacing: StrMap,
    pub sizing: StrMap,
    #[serde(rename = "maxWidth")]
    pub max_width: StrMap,
    #[serde(rename = "minWidth")]
    pub min_width: StrMap,
    #[serde(rename = "lineHeight")]
    pub line_height: StrMap,
    pub opacity: StrMap,
    pub screens: StrMap,
    pub colors: HashMap<String, StrMap>,
    #[serde(rename = "textSizes")]
    pub text_sizes: StrMap,
    #[serde(rename = "fontWeights")]
    pub font_weights: StrMap,
    #[serde(rename = "fontFamily")]
    pub font_family: StrMap,
    pub radii: StrMap,
    pub shadows: StrMap,
    #[serde(rename = "bgColors")]
    pub bg_colors: StrMap,
    /// "media" (default), "class", or "selector".
    #[serde(rename = "darkMode")]
    pub dark_mode: String,
    /// The selector of class/selector dark mode (default ".dark").
    #[serde(rename = "darkSelector")]
    pub dark_selector: String,
    pub animation: StrMap,
    /// Keyframes name to block body without the @keyframes wrapper.
    pub keyframes: StrMap,
    /// Theme variables (no leading "--") read through var().
    #[serde(skip)]
    pub live_vars: StrSet,
    pub tracking: StrMap,
    pub containers: StrMap,
    #[serde(rename = "spacingUnit")]
    pub spacing_unit: String,
    pub prefix: String,
    /// "true" makes every utility !important; another value is a scope.
    pub important: String,
    #[serde(rename = "customUtilities")]
    pub custom_utilities: StrMap,
    #[serde(rename = "functionalUtilities")]
    pub functional_utilities: StrMap,
    #[serde(rename = "customVariants")]
    pub custom_variants: StrMap,
    #[serde(rename = "themeVars")]
    pub theme_vars: StrMap,
    /// The custom utilities being expanded, to stop @apply cycles. Go keeps
    /// it on a theme copy; pushes here are always popped on return.
    #[serde(skip)]
    pub(crate) util_stack: RefCell<Vec<String>>,
}

fn map(pairs: &[(&str, &str)]) -> StrMap {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

/// DefaultTailwindTheme.
pub fn default_tailwind_theme() -> TailwindTheme {
    TailwindTheme {
        spacing: default_spacing(),
        sizing: default_sizing(),
        max_width: default_max_width(),
        min_width: default_min_width(),
        line_height: default_line_height(),
        opacity: default_opacity(),
        screens: default_screens(),
        font_family: default_font_family(),
        colors: default_colors(),
        dark_mode: "media".into(),
        text_sizes: map(&[
            ("xs", "font-size: 0.75rem; line-height: 1rem;"),
            ("sm", "font-size: 0.875rem; line-height: 1.25rem;"),
            ("base", "font-size: 1rem; line-height: 1.5rem;"),
            ("lg", "font-size: 1.125rem; line-height: 1.75rem;"),
            ("xl", "font-size: 1.25rem; line-height: 1.75rem;"),
            ("2xl", "font-size: 1.5rem; line-height: 2rem;"),
            ("3xl", "font-size: 1.875rem; line-height: 2.25rem;"),
            ("4xl", "font-size: 2.25rem; line-height: 2.5rem;"),
            ("5xl", "font-size: 3rem; line-height: 1;"),
            ("6xl", "font-size: 3.75rem; line-height: 1;"),
            ("7xl", "font-size: 4.5rem; line-height: 1;"),
            ("8xl", "font-size: 6rem; line-height: 1;"),
            ("9xl", "font-size: 8rem; line-height: 1;"),
        ]),
        font_weights: map(&[
            ("thin", "100"),
            ("extralight", "200"),
            ("light", "300"),
            ("normal", "400"),
            ("medium", "500"),
            ("semibold", "600"),
            ("bold", "700"),
            ("extrabold", "800"),
            ("black", "900"),
        ]),
        radii: map(&[
            ("none", "0"),
            ("xs", "0.125rem"),
            ("sm", "0.25rem"),
            ("", "0.25rem"),
            ("md", "0.375rem"),
            ("lg", "0.5rem"),
            ("xl", "0.75rem"),
            ("2xl", "1rem"),
            ("3xl", "1.5rem"),
            ("4xl", "2rem"),
            ("full", "calc(infinity * 1px)"),
        ]),
        shadows: default_shadows(),
        bg_colors: map(&[
            ("transparent", "transparent"),
            ("current", "currentColor"),
            ("white", "#fff"),
            ("black", "#000"),
            ("inherit", "inherit"),
        ]),
        ..Default::default()
    }
}

/// defaultScreens.
pub fn default_screens() -> StrMap {
    map(&[
        ("sm", "40rem"),
        ("md", "48rem"),
        ("lg", "64rem"),
        ("xl", "80rem"),
        ("2xl", "96rem"),
    ])
}

fn default_max_width() -> StrMap {
    map(&[
        ("none", "none"),
        ("0", "0rem"),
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
        ("full", "100%"),
        ("min", "min-content"),
        ("max", "max-content"),
        ("fit", "fit-content"),
        ("prose", "65ch"),
        ("screen-sm", "40rem"),
        ("screen-md", "48rem"),
        ("screen-lg", "64rem"),
        ("screen-xl", "80rem"),
        ("screen-2xl", "96rem"),
    ])
}

fn default_min_width() -> StrMap {
    map(&[
        ("0", "0px"),
        ("full", "100%"),
        ("min", "min-content"),
        ("max", "max-content"),
        ("fit", "fit-content"),
    ])
}

fn default_line_height() -> StrMap {
    map(&[
        ("none", "1"),
        ("tight", "1.25"),
        ("snug", "1.375"),
        ("normal", "1.5"),
        ("relaxed", "1.625"),
        ("loose", "2"),
    ])
}

fn default_opacity() -> StrMap {
    map(&[
        ("0", "0"),
        ("5", "0.05"),
        ("10", "0.1"),
        ("15", "0.15"),
        ("20", "0.2"),
        ("25", "0.25"),
        ("30", "0.3"),
        ("35", "0.35"),
        ("40", "0.4"),
        ("45", "0.45"),
        ("50", "0.5"),
        ("55", "0.55"),
        ("60", "0.6"),
        ("65", "0.65"),
        ("70", "0.7"),
        ("75", "0.75"),
        ("80", "0.8"),
        ("85", "0.85"),
        ("90", "0.9"),
        ("95", "0.95"),
        ("100", "1"),
    ])
}

/// defaultFontFamily.
pub fn default_font_family() -> StrMap {
    map(&[
        (
            "sans",
            "-apple-system, BlinkMacSystemFont, \"Segoe UI\", Roboto, \"Helvetica Neue\", \"Noto Sans\", Arial, sans-serif, \"Apple Color Emoji\", \"Segoe UI Emoji\", \"Segoe UI Symbol\", \"Noto Color Emoji\"",
        ),
        (
            "serif",
            "ui-serif, Georgia, Cambria, \"Times New Roman\", Times, serif",
        ),
        (
            "mono",
            "ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, \"Liberation Mono\", \"Courier New\", monospace",
        ),
    ])
}

const SPACING_SCALE: &[(&str, &str)] = &[
    ("0", "0"),
    ("px", "1px"),
    ("0.5", "0.125rem"),
    ("1", "0.25rem"),
    ("1.5", "0.375rem"),
    ("2", "0.5rem"),
    ("2.5", "0.625rem"),
    ("3", "0.75rem"),
    ("3.5", "0.875rem"),
    ("4", "1rem"),
    ("5", "1.25rem"),
    ("6", "1.5rem"),
    ("7", "1.75rem"),
    ("8", "2rem"),
    ("9", "2.25rem"),
    ("10", "2.5rem"),
    ("11", "2.75rem"),
    ("12", "3rem"),
    ("14", "3.5rem"),
    ("16", "4rem"),
    ("20", "5rem"),
    ("24", "6rem"),
    ("28", "7rem"),
    ("32", "8rem"),
    ("36", "9rem"),
    ("40", "10rem"),
    ("44", "11rem"),
    ("48", "12rem"),
    ("52", "13rem"),
    ("56", "14rem"),
    ("60", "15rem"),
    ("64", "16rem"),
    ("72", "18rem"),
    ("80", "20rem"),
    ("96", "24rem"),
];

/// defaultSpacing.
pub fn default_spacing() -> StrMap {
    map(SPACING_SCALE)
}

/// The default spacing value of a key (Go defaultSpacingTable).
pub fn default_spacing_value(key: &str) -> Option<&'static str> {
    SPACING_SCALE
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| *v)
}

fn default_sizing() -> StrMap {
    let mut m = map(SPACING_SCALE);
    m.extend(map(&[
        ("auto", "auto"),
        ("1/2", "50%"),
        ("1/3", "33.333333%"),
        ("2/3", "66.666667%"),
        ("1/4", "25%"),
        ("3/4", "75%"),
        ("1/5", "20%"),
        ("2/5", "40%"),
        ("3/5", "60%"),
        ("4/5", "80%"),
        ("1/6", "16.666667%"),
        ("5/6", "83.333333%"),
        ("full", "100%"),
    ]));
    m
}

fn default_shadows() -> StrMap {
    let mut m = map(&[("none", "none")]);
    for (k, v) in super::v4::BOX_SHADOW_SCALE {
        m.insert((*k).to_string(), (*v).to_string());
    }
    m
}

impl TailwindTheme {
    /// themeRef returns var(--name) for a live theme variable, otherwise
    /// the inlined value.
    pub fn theme_ref(&self, name: &str, inlined: &str) -> String {
        if self.live_vars.contains(name) {
            return format!("var(--{name})");
        }
        inlined.to_string()
    }

    /// resetNamespace implements `--ns-*: initial` (and `--*: initial`).
    pub fn reset_namespace(&mut self, ns: &str) {
        self.theme_vars
            .retain(|k, _| !(ns.is_empty() || k.starts_with(&format!("{ns}-"))));
        let all = ns.is_empty();
        if all || ns == "color" {
            self.colors = HashMap::new();
            for k in ["white", "black"] {
                self.bg_colors.remove(k);
            }
        }
        let pairs: [(&str, &mut StrMap); 12] = [
            ("spacing", &mut self.spacing),
            ("radius", &mut self.radii),
            ("shadow", &mut self.shadows),
            ("opacity", &mut self.opacity),
            ("leading", &mut self.line_height),
            ("tracking", &mut self.tracking),
            ("breakpoint", &mut self.screens),
            ("container", &mut self.containers),
            ("animate", &mut self.animation),
            ("font-weight", &mut self.font_weights),
            ("font", &mut self.font_family),
            ("text", &mut self.text_sizes),
        ];
        for (name, m) in pairs {
            if all || ns == name {
                m.clear();
            }
        }
    }
}

/// ThemeVar is one `--name: value` declaration from an @theme block.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct ThemeVar {
    pub name: String,
    pub value: String,
    pub reference: bool,
    pub inline: bool,
}

/// AtTheme is the parsed content of all `@theme` blocks, in source order.
#[derive(Clone, Debug, Default)]
pub struct AtTheme {
    pub vars: Vec<ThemeVar>,
    pub keyframes: StrMap,
    pub warnings: Vec<String>,
}

/// ParseAtTheme parses every top-level `@theme` block in css_text.
pub fn parse_at_theme(css_text: &str) -> AtTheme {
    let mut at = AtTheme::default();
    for r in top_level_at_rules(css_text) {
        if r.name == "theme" && r.has_body {
            at.add_block(&r);
        }
    }
    at
}

fn parse_nested_at_rule(text: &str) -> Option<CssAtRule> {
    if !text.starts_with('@') {
        return None;
    }
    read_at_rule(text, 0)
}

const UNSUPPORTED_THEME_NAMESPACES: &[&str] = &[
    "ease-",
    "blur-",
    "drop-shadow-",
    "inset-shadow-",
    "perspective-",
    "aspect-",
    "default-",
];

impl AtTheme {
    pub(crate) fn add_block(&mut self, r: &CssAtRule) {
        let (mut reference, mut inline) = (false, false);
        for m in fields(&r.prelude) {
            match m {
                "reference" => reference = true,
                "inline" => inline = true,
                "static" | "default" => {}
                _ => self.warnings.push(format!(
                    "@theme: unsupported modifier \"{m}\" (supported: inline, static, reference, default)"
                )),
            }
        }
        let (decls, nested) = split_css_body(&r.body);
        for d in decls {
            if !d.name.starts_with("--") {
                self.warnings.push(format!(
                    "@theme: ignored non-variable declaration \"{}\"",
                    d.name
                ));
                continue;
            }
            self.vars.push(ThemeVar {
                name: d.name[2..].to_string(),
                value: d.value,
                reference,
                inline,
            });
        }
        for n in nested {
            if let Some(sub) = parse_nested_at_rule(&n)
                && sub.name == "keyframes"
            {
                self.keyframes
                    .insert(sub.prelude.clone(), fields(&sub.body).join(" "));
                continue;
            }
            let mut first = n.as_str();
            if let Some(i) = first.find(['{', ';'])
                && i > 0
            {
                first = &first[..i];
            }
            self.warnings.push(format!(
                "@theme: unsupported content \"{}\" (only --variables and @keyframes are allowed)",
                first.trim()
            ));
        }
    }

    /// Merge appends the other theme's variables and keyframes.
    pub fn merge(&mut self, o: Option<&AtTheme>) {
        let Some(o) = o else { return };
        self.vars.extend(o.vars.iter().cloned());
        for (k, v) in &o.keyframes {
            self.keyframes.insert(k.clone(), v.clone());
        }
        self.warnings.extend(o.warnings.iter().cloned());
    }

    /// Apply merges the variables into theme.
    pub fn apply(&mut self, theme: &mut TailwindTheme) {
        let mut text_touched: StrSet = StrSet::new();
        let mut text_extra: HashMap<String, StrMap> = HashMap::new();
        for v in &self.vars {
            let (name, val) = (v.name.as_str(), v.value.as_str());
            if val == "initial" && (name == "*" || name.ends_with("-*")) {
                let ns = name.strip_suffix('*').unwrap_or(name);
                let ns = ns.strip_suffix('-').unwrap_or(ns);
                theme.reset_namespace(ns);
                continue;
            }
            theme.theme_vars.insert(name.to_string(), val.to_string());
            let val = val.to_string();
            if let Some(rest) = name.strip_prefix("color-") {
                match rest.rfind('-') {
                    Some(i) if i > 0 && is_numeric_shade(&rest[i + 1..]) => {
                        ensure_color(theme, &rest[..i]).insert(rest[i + 1..].to_string(), val);
                    }
                    _ => {
                        ensure_color(theme, rest).insert("DEFAULT".into(), val.clone());
                        if let Some(e) = theme.bg_colors.get_mut(rest) {
                            *e = val;
                        }
                    }
                }
            } else if name == "spacing" {
                theme.spacing_unit = val;
            } else if let Some(k) = name.strip_prefix("spacing-") {
                theme.spacing.insert(k.into(), val);
            } else if let Some(k) = name.strip_prefix("radius-") {
                theme.radii.insert(k.into(), val);
            } else if let Some(k) = name.strip_prefix("shadow-") {
                theme.shadows.insert(k.into(), val);
            } else if let Some(k) = name.strip_prefix("opacity-") {
                theme.opacity.insert(k.into(), val);
            } else if let Some(k) = name.strip_prefix("leading-") {
                theme.line_height.insert(k.into(), val);
            } else if let Some(k) = name.strip_prefix("tracking-") {
                theme.tracking.insert(k.into(), val);
            } else if let Some(k) = name.strip_prefix("breakpoint-") {
                theme.screens.insert(k.into(), val);
            } else if let Some(k) = name.strip_prefix("container-") {
                theme.containers.insert(k.into(), val);
            } else if let Some(k) = name.strip_prefix("animate-") {
                theme.animation.insert(k.into(), val);
            } else if let Some(k) = name.strip_prefix("font-weight-") {
                theme.font_weights.insert(k.into(), val);
            } else if let Some(k) = name.strip_prefix("font-") {
                theme.font_family.insert(k.into(), val);
            } else if let Some(rest) = name.strip_prefix("text-") {
                match rest.find("--") {
                    Some(i) if i > 0 => {
                        text_extra
                            .entry(rest[..i].to_string())
                            .or_default()
                            .insert(rest[i + 2..].to_string(), val);
                        text_touched.insert(rest[..i].to_string());
                    }
                    _ => {
                        theme
                            .text_sizes
                            .insert(rest.to_string(), format!("font-size: {val};"));
                        text_touched.insert(rest.to_string());
                        text_extra.remove(rest);
                    }
                }
            } else {
                for ns in UNSUPPORTED_THEME_NAMESPACES {
                    if name.starts_with(ns) {
                        self.warnings.push(format!(
                            "@theme: --{name} is emitted as a variable but Krate has no utility for the --{}-* namespace",
                            ns.strip_suffix('-').unwrap_or(ns)
                        ));
                        break;
                    }
                }
            }
        }
        for name in text_touched {
            let mut block = theme.text_sizes.get(&name).cloned().unwrap_or_default();
            if block.is_empty() {
                block = "font-size: inherit;".into();
            }
            if let Some(extra) = text_extra.get(&name) {
                for k in ["line-height", "letter-spacing", "font-weight"] {
                    if let Some(v) = extra.get(k) {
                        block = set_decl(&block, k, v);
                    }
                }
            }
            theme.text_sizes.insert(name, block);
        }
        for (k, v) in &self.keyframes {
            theme.keyframes.insert(k.clone(), v.clone());
        }
    }
}

/// setDecl sets (or appends) a declaration in an "a: b; c: d;" block.
pub fn set_decl(block: &str, prop: &str, val: &str) -> String {
    let (decls, _) = split_css_body(block);
    let mut parts = Vec::new();
    let mut found = false;
    for mut d in decls {
        if d.name == prop {
            d.value = val.to_string();
            found = true;
        }
        parts.push(format!("{}: {};", d.name, d.value));
    }
    if !found {
        parts.push(format!("{prop}: {val};"));
    }
    parts.join(" ")
}

fn ensure_color<'a>(theme: &'a mut TailwindTheme, name: &str) -> &'a mut StrMap {
    theme.colors.entry(name.to_string()).or_default()
}

/// isNumericShade.
pub fn is_numeric_shade(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}

/// ExtractAtTheme returns the custom properties declared in `@theme` blocks.
pub fn extract_at_theme(css_text: &str) -> StrMap {
    parse_at_theme(css_text)
        .vars
        .into_iter()
        .map(|v| (v.name, v.value))
        .collect()
}

/// MergeAtTheme applies `@theme` variables to a theme in name order.
pub fn merge_at_theme(theme: &mut TailwindTheme, vars: &StrMap) {
    let mut at = AtTheme::default();
    for k in sorted_keys(vars) {
        at.vars.push(ThemeVar {
            name: k.clone(),
            value: vars[k].clone(),
            ..Default::default()
        });
    }
    at.apply(theme);
}

/// themeLayerVars returns the variables for the `theme` layer.
pub fn theme_layer_vars(theme: &TailwindTheme, at: &AtTheme, refs: &StrSet) -> Vec<ThemeVar> {
    let mut out: Vec<ThemeVar> = Vec::new();
    let mut have: HashMap<String, usize> = HashMap::new();
    for v in &at.vars {
        if v.reference || (v.value == "initial" && v.name.ends_with('*')) {
            continue;
        }
        if let Some(&i) = have.get(&v.name) {
            out[i] = v.clone();
            continue;
        }
        have.insert(v.name.clone(), out.len());
        out.push(v.clone());
    }
    for n in sorted_set(refs) {
        if have.contains_key(n) {
            continue;
        }
        if let Some(val) = theme_var_value(theme, n) {
            have.insert(n.clone(), out.len());
            out.push(ThemeVar {
                name: n.clone(),
                value: val,
                ..Default::default()
            });
        }
    }
    out
}

/// themeVarValue resolves a v4 theme variable name against the theme maps,
/// then against the raw `@theme` variables.
pub fn theme_var_value(theme: &TailwindTheme, name: &str) -> Option<String> {
    if let Some(v) = mapped_theme_var(theme, name) {
        return Some(v);
    }
    match theme.theme_vars.get(name) {
        Some(v) if !v.is_empty() => Some(v.clone()),
        _ => None,
    }
}

fn get(m: Option<&StrMap>, key: &str) -> Option<String> {
    match m?.get(key) {
        Some(v) if !v.is_empty() => Some(v.clone()),
        _ => None,
    }
}

fn mapped_theme_var(theme: &TailwindTheme, name: &str) -> Option<String> {
    if name == "spacing" {
        if !theme.spacing_unit.is_empty() {
            return Some(theme.spacing_unit.clone());
        }
        return Some("0.25rem".into());
    }
    if let Some(rest) = name.strip_prefix("color-") {
        if let Some(v) = theme.bg_colors.get(rest)
            && (rest == "white" || rest == "black")
        {
            return Some(v.clone());
        }
        if let Some(i) = rest.rfind('-')
            && i > 0
            && let Some(v) = get(theme.colors.get(&rest[..i]), &rest[i + 1..])
        {
            return Some(v);
        }
        return get(theme.colors.get(rest), "DEFAULT");
    }
    if let Some(k) = name.strip_prefix("spacing-") {
        return get(Some(&theme.spacing), k);
    }
    if let Some(k) = name.strip_prefix("radius-") {
        return get(Some(&theme.radii), k);
    }
    if let Some(k) = name.strip_prefix("shadow-") {
        return get(Some(&theme.shadows), k);
    }
    if let Some(k) = name.strip_prefix("leading-") {
        return get(Some(&theme.line_height), k);
    }
    if let Some(k) = name.strip_prefix("tracking-") {
        if let Some(v) = get(Some(&theme.tracking), k) {
            return Some(v);
        }
        return match DEFAULT_TRACKING.iter().find(|(n, _)| *n == k) {
            Some((_, v)) if !v.is_empty() => Some((*v).to_string()),
            _ => None,
        };
    }
    if let Some(k) = name.strip_prefix("breakpoint-") {
        return get(Some(&theme.screens), k);
    }
    if let Some(k) = name.strip_prefix("container-") {
        return container_size(k, theme);
    }
    if let Some(k) = name.strip_prefix("animate-") {
        return animation_value(k, theme);
    }
    if let Some(k) = name.strip_prefix("font-weight-") {
        return get(Some(&theme.font_weights), k);
    }
    if let Some(k) = name.strip_prefix("font-") {
        return get(Some(&theme.font_family), k);
    }
    if let Some(rest) = name.strip_prefix("text-") {
        let (mut prop, mut rest) = ("font-size", rest);
        if let Some(i) = rest.find("--")
            && i > 0
        {
            prop = &rest[i + 2..];
            rest = &rest[..i];
        }
        let block = get(Some(&theme.text_sizes), rest)?;
        let (decls, _) = split_css_body(&block);
        for d in &decls {
            if d.name == prop {
                return Some(d.value.clone());
            }
        }
        if prop == "font-size" && decls.is_empty() {
            return Some(block);
        }
    }
    None
}
