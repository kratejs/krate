//! Go tailwind_config.go and tailwind_config_exec.go: config loading,
//! merging and the full generation pipeline.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{LazyLock, Mutex};

use krate_frontend::resolve::fpath;
use serde::{Deserialize, Serialize};

use super::config_parse::{installed_v3_colors, parse_with_theme};
use super::custom::custom_utility_roots;
use super::directives::TailwindDirectives;
use super::generate::TailwindGenerator;
use super::gostr::{StrMap, StrSet, quote, sorted_keys, sorted_set};
use super::keyframes::tailwind_preflight;
use super::scanner::TailwindScanner;
use super::theme::{AtTheme, TailwindTheme, ThemeVar, default_tailwind_theme, theme_layer_vars};
use crate::tw_shared::with_properties_fallback;

/// TailwindConfig represents the tailwind.config.ts/js parsed values.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TailwindConfig {
    pub theme: TailwindTheme,
    #[serde(rename = "darkMode")]
    pub dark_mode: String,
    pub warnings: Vec<String>,
    pub extend: TailwindTheme,
}

/// TailwindOptions carries site config that influences generation.
#[derive(Clone, Debug, Default)]
pub struct TailwindOptions {
    pub scan_session: std::sync::Arc<super::scanner::ScanSession>,
    pub scan_dirs: Vec<String>,
    pub content_overrides: Vec<String>,
    pub preflight: bool,
    pub preflight_set: bool,
    pub strict: bool,
    pub dark_mode: String,
    pub execute_config: bool,
    pub source_files: Vec<String>,
}

const CONFIG_FILE_NAMES: &[&str] = &[
    "tailwind.config.ts",
    "tailwind.config.js",
    "tailwind.config.mjs",
];

/// FindTailwindConfig returns the project's tailwind config path, or "".
pub fn find_tailwind_config(root: &str) -> String {
    for c in CONFIG_FILE_NAMES {
        let p = fpath::join2(root, c);
        if std::fs::metadata(&p).is_ok() {
            return p;
        }
    }
    String::new()
}

/// LoadTailwindConfig.
pub fn load_tailwind_config(root: &str) -> TailwindConfig {
    load_tailwind_config_with_options(root, &TailwindOptions::default())
}

/// LoadTailwindConfigWithOptions prefers a static parse and falls back to
/// in-process evaluation.
pub fn load_tailwind_config_with_options(root: &str, opts: &TailwindOptions) -> TailwindConfig {
    let mut cfg = TailwindConfig {
        theme: default_tailwind_theme(),
        ..Default::default()
    };
    if let Some(colors) = installed_v3_colors(root) {
        merge_color_shades(&mut cfg.theme.colors, &colors);
    }
    let config_path = find_tailwind_config(root);
    if config_path.is_empty() {
        if !opts.dark_mode.is_empty() {
            cfg.theme.dark_mode = opts.dark_mode.clone();
        }
        return cfg;
    }
    if !opts.execute_config
        && let Some(parsed) = parse_with_theme(&config_path, cfg.theme.clone())
    {
        merge_tailwind_config(&mut cfg, Some(&parsed));
        if !opts.dark_mode.is_empty() {
            cfg.theme.dark_mode = opts.dark_mode.clone();
        }
        return cfg;
    }
    if let Some(parsed) = execute_tailwind_config(root, &config_path) {
        merge_tailwind_config(&mut cfg, Some(&parsed));
    } else if let Some(parsed) = parse_with_theme(&config_path, cfg.theme.clone()) {
        merge_tailwind_config(&mut cfg, Some(&parsed));
    }
    if !opts.dark_mode.is_empty() {
        cfg.theme.dark_mode = opts.dark_mode.clone();
    }
    cfg
}

/// execConfigJS normalizes an evaluated tailwind.config into the JSON shape
/// of TailwindConfig.
pub const EXEC_CONFIG_JS: &str = include_str!("exec_config.js");

/// executeTailwindConfig evaluates the config in-process.
pub fn execute_tailwind_config(root: &str, config_path: &str) -> Option<TailwindConfig> {
    let rel = fpath::rel(root, config_path).ok()?;
    let spec = format!("./{}", fpath::to_slash(&rel));
    let bootstrap = format!(
        "import cfg from {};\n{EXEC_CONFIG_JS}\nglobalThis.{} = __krateNormalizeConfig(cfg);\n",
        quote(&spec),
        krate_jseval::RESULT_GLOBAL
    );
    let raw = krate_jseval::eval_raw(&krate_jseval::Options {
        source: bootstrap,
        resolve_dir: root.into(),
        sourcefile: Some("krate-tailwind-bootstrap.ts".into()),
        ..Default::default()
    })
    .ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    if v.is_null() {
        return Some(TailwindConfig::default());
    }
    serde_json::from_value(v).ok()
}

fn take_if<T: Clone>(dst: &mut T, src: &T, non_empty: bool) {
    if non_empty {
        *dst = src.clone();
    }
}

/// mergeTailwindConfig folds a parsed config into cfg.
pub fn merge_tailwind_config(cfg: &mut TailwindConfig, parsed: Option<&TailwindConfig>) {
    let Some(parsed) = parsed else { return };
    let t = &parsed.theme;
    let d = &mut cfg.theme;
    take_if(&mut d.spacing, &t.spacing, !t.spacing.is_empty());
    take_if(&mut d.sizing, &t.sizing, !t.sizing.is_empty());
    take_if(&mut d.max_width, &t.max_width, !t.max_width.is_empty());
    take_if(&mut d.min_width, &t.min_width, !t.min_width.is_empty());
    take_if(
        &mut d.line_height,
        &t.line_height,
        !t.line_height.is_empty(),
    );
    take_if(&mut d.opacity, &t.opacity, !t.opacity.is_empty());
    take_if(&mut d.screens, &t.screens, !t.screens.is_empty());
    take_if(&mut d.colors, &t.colors, !t.colors.is_empty());
    take_if(&mut d.text_sizes, &t.text_sizes, !t.text_sizes.is_empty());
    take_if(
        &mut d.font_weights,
        &t.font_weights,
        !t.font_weights.is_empty(),
    );
    take_if(
        &mut d.font_family,
        &t.font_family,
        !t.font_family.is_empty(),
    );
    take_if(&mut d.radii, &t.radii, !t.radii.is_empty());
    take_if(&mut d.shadows, &t.shadows, !t.shadows.is_empty());
    take_if(&mut d.bg_colors, &t.bg_colors, !t.bg_colors.is_empty());
    take_if(&mut d.animation, &t.animation, !t.animation.is_empty());
    take_if(&mut d.keyframes, &t.keyframes, !t.keyframes.is_empty());
    take_if(&mut d.tracking, &t.tracking, !t.tracking.is_empty());
    take_if(&mut d.containers, &t.containers, !t.containers.is_empty());
    take_if(
        &mut d.spacing_unit,
        &t.spacing_unit,
        !t.spacing_unit.is_empty(),
    );
    take_if(
        &mut d.dark_selector,
        &t.dark_selector,
        !t.dark_selector.is_empty(),
    );
    take_if(&mut d.prefix, &t.prefix, !t.prefix.is_empty());
    take_if(&mut d.important, &t.important, !t.important.is_empty());
    cfg.warnings.extend(parsed.warnings.iter().cloned());
    merge_extend(&mut cfg.theme, &parsed.extend);
    if !t.dark_mode.is_empty() {
        cfg.theme.dark_mode = t.dark_mode.clone();
    }
    if !parsed.dark_mode.is_empty() {
        cfg.theme.dark_mode = parsed.dark_mode.clone();
    }
}

fn merge_extend(dst: &mut TailwindTheme, ext: &TailwindTheme) {
    fn merge(d: &mut StrMap, s: &StrMap) {
        for (k, v) in s {
            d.insert(k.clone(), v.clone());
        }
    }
    merge(&mut dst.spacing, &ext.spacing);
    merge(&mut dst.sizing, &ext.sizing);
    merge(&mut dst.max_width, &ext.max_width);
    merge(&mut dst.min_width, &ext.min_width);
    merge(&mut dst.line_height, &ext.line_height);
    merge(&mut dst.opacity, &ext.opacity);
    merge(&mut dst.screens, &ext.screens);
    merge(&mut dst.text_sizes, &ext.text_sizes);
    merge(&mut dst.font_weights, &ext.font_weights);
    merge(&mut dst.font_family, &ext.font_family);
    merge(&mut dst.radii, &ext.radii);
    merge(&mut dst.shadows, &ext.shadows);
    merge(&mut dst.animation, &ext.animation);
    merge(&mut dst.keyframes, &ext.keyframes);
    merge(&mut dst.tracking, &ext.tracking);
    if !ext.colors.is_empty() {
        merge_color_shades(&mut dst.colors, &ext.colors);
    }
}

/// mergeColorShades deep-merges extend colors into dst.
pub fn merge_color_shades(dst: &mut HashMap<String, StrMap>, ext: &HashMap<String, StrMap>) {
    for (name, shades) in ext {
        let e = dst.entry(name.clone()).or_default();
        for (k, v) in shades {
            e.insert(k.clone(), v.clone());
        }
    }
}

/// The output of a Tailwind generation run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TailwindResult {
    pub css: String,
    pub unknown: Vec<String>,
    pub dropped: Vec<String>,
    pub warnings: Vec<String>,
}

/// GenerateTailwind.
pub fn generate_tailwind(root: &str, cfg: Option<&TailwindConfig>) -> String {
    generate_tailwind_with_options(root, cfg, &TailwindOptions::default())
}

/// GenerateTailwindWithOptions.
pub fn generate_tailwind_with_options(
    root: &str,
    cfg: Option<&TailwindConfig>,
    opts: &TailwindOptions,
) -> String {
    generate_tailwind_directives(root, cfg, opts, None).css
}

/// GenerateTailwindWithTheme is GenerateTailwindWithOptions with `@theme`
/// variables merged first.
pub fn generate_tailwind_with_theme(
    root: &str,
    cfg: Option<&TailwindConfig>,
    opts: &TailwindOptions,
    theme_vars: &StrMap,
) -> String {
    let mut d = TailwindDirectives::new(root);
    for k in sorted_keys(theme_vars) {
        d.theme.vars.push(ThemeVar {
            name: k.clone(),
            value: theme_vars[k].clone(),
            ..Default::default()
        });
    }
    generate_tailwind_directives(root, cfg, opts, Some(&mut d)).css
}

/// GenerateTailwindDirectives scans the project, applies the config and the
/// directives, and returns the layered stylesheet.
pub fn generate_tailwind_directives(
    root: &str,
    cfg: Option<&TailwindConfig>,
    opts: &TailwindOptions,
    d: Option<&mut TailwindDirectives>,
) -> TailwindResult {
    let mut own = TailwindDirectives::new(root);
    let d = match d {
        Some(d) => d,
        None => &mut own,
    };
    let mut res = TailwindResult::default();
    let mut opts = opts.clone();
    if !opts.preflight_set && d.omits_preflight() {
        opts.preflight = false;
    }
    let mut generator = TailwindGenerator::new();
    generator.merge_config(cfg);
    d.apply_to(&mut generator.theme);
    generator.strict = opts.strict;
    if let Some(c) = cfg {
        res.warnings.extend(c.warnings.iter().cloned());
    }
    let mut dirs: Vec<String> = Vec::new();
    let mut files: Vec<String> = Vec::new();
    if !d.no_auto_source {
        dirs = resolve_scan_dirs(root, &opts);
        if opts.content_overrides.is_empty() && opts.scan_dirs.is_empty() {
            files = opts.source_files.clone();
        }
    }
    dirs.extend(d.sources.iter().cloned());
    let mut scanner = TailwindScanner::new(root);
    scanner.session = opts.scan_session.clone();
    scanner.exclude = d.excludes.clone();
    scanner.names = custom_utility_roots(&generator.theme);
    let mut classes = scanner.scan_classes(&dirs, &files);
    for c in &d.inline {
        classes.insert(c.clone());
    }
    let user_vars = d.theme.vars.iter().filter(|v| !v.reference).count();
    res.warnings.extend(d.warnings());
    if classes.is_empty() && user_vars == 0 && !opts.preflight {
        res.warnings.sort();
        return res;
    }
    for k in &scanner.var_decls {
        d.var_decls.insert(k.clone());
    }
    let key = gen_key(cfg, &opts, d, &classes, &scanner.var_refs);
    if let Some(cached) = memo_get(key) {
        return cached;
    }
    generator.theme.live_vars = d.live_vars(&generator.theme);
    let utilities = generator.generate(classes.iter());
    res.unknown.extend(generator.unknown.iter().cloned());
    res.unknown.sort();
    res.dropped.extend(generator.dropped.iter().cloned());
    res.dropped.sort();
    let mut refs: StrSet = scanner.var_refs.clone();
    refs.extend(d.var_refs.iter().cloned());
    refs.extend(generator.theme.live_vars.iter().cloned());
    res.css = assemble_tailwind_sheet(
        &generator.theme,
        &d.theme,
        &refs,
        &utilities,
        &generator.keyframes_css(),
        opts.preflight,
    );
    memo_put(key, res.clone());
    res
}

type MemoKey = (u64, u64);

static GEN_MEMO: LazyLock<Mutex<HashMap<MemoKey, TailwindResult>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn memo_get(k: MemoKey) -> Option<TailwindResult> {
    GEN_MEMO.lock().ok()?.get(&k).cloned()
}

fn memo_put(k: MemoKey, res: TailwindResult) {
    if let Ok(mut m) = GEN_MEMO.lock() {
        if m.len() >= 16 {
            m.clear();
        }
        m.insert(k, res);
    }
}

/// Drops the generation memo (tests and timing use it).
pub fn reset_generate_memo() {
    if let Ok(mut m) = GEN_MEMO.lock() {
        m.clear();
    }
}

struct KeyHasher(
    std::collections::hash_map::DefaultHasher,
    std::collections::hash_map::DefaultHasher,
);

impl KeyHasher {
    fn new() -> Self {
        let a = std::collections::hash_map::DefaultHasher::new();
        let mut b = std::collections::hash_map::DefaultHasher::new();
        0x006b_7261_7465_u64.hash(&mut b);
        KeyHasher(a, b)
    }
    fn s(&mut self, s: &str) {
        s.hash(&mut self.0);
        s.hash(&mut self.1);
    }
    fn sep(&mut self) {
        1u8.hash(&mut self.0);
        1u8.hash(&mut self.1);
    }
    fn map(&mut self, m: &StrMap) {
        for k in sorted_keys(m) {
            self.s(k);
            self.s(&m[k]);
        }
        self.sep();
    }
    fn set(&mut self, m: &StrSet) {
        for k in sorted_set(m) {
            self.s(k);
        }
        self.sep();
    }
    fn theme(&mut self, t: &TailwindTheme) {
        for m in [
            &t.spacing,
            &t.sizing,
            &t.max_width,
            &t.min_width,
            &t.line_height,
            &t.opacity,
            &t.screens,
            &t.text_sizes,
            &t.font_weights,
            &t.font_family,
            &t.radii,
            &t.shadows,
            &t.bg_colors,
            &t.animation,
            &t.keyframes,
            &t.tracking,
            &t.containers,
            &t.custom_utilities,
            &t.functional_utilities,
            &t.custom_variants,
            &t.theme_vars,
        ] {
            self.map(m);
        }
        for k in sorted_keys(&t.colors) {
            self.s(k);
            self.map(&t.colors[k]);
        }
        self.sep();
        for s in [
            &t.dark_mode,
            &t.dark_selector,
            &t.spacing_unit,
            &t.prefix,
            &t.important,
        ] {
            self.s(s);
        }
    }
}

fn gen_key(
    cfg: Option<&TailwindConfig>,
    opts: &TailwindOptions,
    d: &mut TailwindDirectives,
    classes: &StrSet,
    scan_var_refs: &StrSet,
) -> MemoKey {
    let mut h = KeyHasher::new();
    if let Some(c) = cfg {
        h.theme(&c.theme);
        h.theme(&c.extend);
        h.s(&c.dark_mode);
        for w in &c.warnings {
            h.s(w);
        }
    }
    h.sep();
    h.s(if opts.preflight { "1" } else { "0" });
    h.s(if opts.strict { "1" } else { "0" });
    h.s(&d.prefix);
    h.s(if d.important { "1" } else { "0" });
    for v in &d.theme.vars {
        h.s(&v.name);
        h.s(&v.value);
        h.s(if v.reference { "1" } else { "0" });
        h.s(if v.inline { "1" } else { "0" });
    }
    h.sep();
    h.map(&d.theme.keyframes);
    h.map(&d.utilities);
    h.map(&d.functional);
    h.map(&d.variants);
    h.set(&d.var_decls);
    h.set(&d.var_refs);
    for w in d.warnings() {
        h.s(&w);
    }
    h.sep();
    h.set(classes);
    h.set(scan_var_refs);
    (h.0.finish(), h.1.finish())
}

/// assembleTailwindSheet lays the pieces out in cascade layers.
pub fn assemble_tailwind_sheet(
    theme: &TailwindTheme,
    at: &AtTheme,
    refs: &StrSet,
    utilities: &str,
    keyframes: &str,
    preflight: bool,
) -> String {
    let vars = theme_layer_vars(theme, at, refs);
    if utilities.is_empty() && vars.is_empty() && keyframes.is_empty() && !preflight {
        return String::new();
    }
    let mut b = String::from("@layer theme, base, components, utilities;\n");
    if !vars.is_empty() {
        b.push_str("@layer theme{:root,:host{");
        for v in &vars {
            b.push_str(&format!("--{}:{};", v.name, v.value));
        }
        b.push_str("}}\n");
    }
    if preflight {
        b.push_str("@layer base{\n");
        b.push_str(&tailwind_preflight(theme));
        b.push_str("}\n");
    }
    if !utilities.is_empty() {
        b.push_str("@layer utilities{\n");
        b.push_str(utilities);
        b.push_str("}\n");
    }
    b.push_str(keyframes);
    if !keyframes.is_empty() && !keyframes.ends_with('\n') {
        b.push('\n');
    }
    with_properties_fallback(&b)
}

/// resolveScanDirs returns absolute scan roots.
pub fn resolve_scan_dirs(root: &str, opts: &TailwindOptions) -> Vec<String> {
    let mut patterns: &[String] = &opts.content_overrides;
    if patterns.is_empty() {
        patterns = &opts.scan_dirs;
    }
    let default = vec!["src".to_string()];
    if patterns.is_empty() {
        patterns = &default;
    }
    let mut dirs = Vec::new();
    let mut seen = StrSet::new();
    for p in patterns {
        let mut base = p.as_str();
        if let Some(i) = base.find(['*', '?', '{']) {
            base = &base[..i];
            if let Some(j) = base.rfind('/') {
                base = &base[..j];
            }
        }
        let mut base = base.strip_prefix("./").unwrap_or(base).to_string();
        if base.is_empty() {
            base = ".".into();
        }
        let abs = if fpath::is_abs(&base) {
            base
        } else {
            fpath::join2(root, &base)
        };
        if seen.insert(abs.clone()) {
            dirs.push(abs);
        }
    }
    dirs
}
