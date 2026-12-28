//! Go tailwind_directives.go: the CSS-first directives.

use std::collections::HashSet;
use std::sync::LazyLock;

use krate_frontend::resolve::fpath;
use regex::Regex;

use super::cssparse::{CssAtRule, split_css_body, split_css_nodes, top_level_at_rules};
use super::custom::utility_warnings;
use super::gostr::{StrMap, StrSet, atoi, fields, quote, trim_set};
use super::scanner::collect_vars;
use super::theme::{AtTheme, TailwindTheme, ThemeVar, theme_var_value};
use super::variant::VARIANT_CHAIN_SEP;

/// TailwindDirectives accumulates the Tailwind v4 CSS-first directives.
#[derive(Clone, Debug, Default)]
pub struct TailwindDirectives {
    pub root: String,
    pub theme: AtTheme,
    pub utilities: StrMap,
    pub functional: StrMap,
    pub variants: StrMap,
    pub sources: Vec<String>,
    pub excludes: Vec<String>,
    pub inline: Vec<String>,
    pub no_auto_source: bool,
    pub prefix: String,
    pub important: bool,
    pub imported: bool,
    pub parts_selected: bool,
    pub preflight_part: bool,
    pub var_refs: StrSet,
    pub var_decls: StrSet,
    warnings: StrSet,
    seen_src: StrSet,
}

/// withinPath (Go import.go).
pub fn within_path(base: &str, target: &str) -> bool {
    crate::import::within_path(base, target)
}

static TAILWIND_IMPORT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^(?:url\()?["'](tailwindcss(?:/[A-Za-z0-9._/-]*)?)["']\)?[\t\n\f\r ]*(.*)$"#)
        .unwrap()
});
static MODIFIER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([A-Za-z-]+)(?:\(([^)]*)\))?").unwrap());

impl TailwindDirectives {
    /// NewTailwindDirectives creates an empty collection rooted at root.
    pub fn new(root: &str) -> Self {
        TailwindDirectives {
            root: root.to_string(),
            ..Default::default()
        }
    }

    /// OmitsPreflight reports whether the CSS selects Tailwind's parts and
    /// leaves out the base reset.
    pub fn omits_preflight(&self) -> bool {
        self.parts_selected && !self.preflight_part
    }

    fn warn(&mut self, msg: String) {
        self.warnings.insert(msg);
    }

    /// Warnings returns the deduplicated warnings, sorted.
    pub fn warnings(&mut self) -> Vec<String> {
        for w in std::mem::take(&mut self.theme.warnings) {
            self.warnings.insert(w);
        }
        let mut out: Vec<String> = self.warnings.iter().cloned().collect();
        out.sort();
        out
    }

    /// Add parses one CSS text. base_dir resolves relative @source paths.
    pub fn add(&mut self, css_text: &str, base_dir: &str) {
        collect_vars(css_text, &mut self.var_refs, &mut self.var_decls);
        if !css_text.contains('@') {
            return;
        }
        for r in top_level_at_rules(css_text) {
            self.handle(&r, base_dir);
        }
    }

    fn handle(&mut self, r: &CssAtRule<'_>, base_dir: &str) {
        match r.name.as_ref() {
            "import" => {
                let Some(m) = TAILWIND_IMPORT_RE.captures(r.prelude) else {
                    return;
                };
                self.imported = true;
                let target = &m[1];
                match target {
                    "tailwindcss"
                    | "tailwindcss/index.css"
                    | "tailwindcss/preflight"
                    | "tailwindcss/preflight.css" => {
                        self.preflight_part = true;
                        if target.starts_with("tailwindcss/preflight") {
                            self.parts_selected = true;
                        }
                    }
                    _ => self.parts_selected = true,
                }
                let rest = m[2].to_string();
                for mm in MODIFIER_RE.captures_iter(&rest) {
                    let arg = trim_set(
                        mm.get(2).map(|x| x.as_str()).unwrap_or("").trim(),
                        "\"'",
                    )
                    .to_string();
                    match &mm[1] {
                        "prefix" => self.prefix = arg,
                        "important" => self.important = true,
                        "source" => {
                            if arg != "none" {
                                self.add_source(&arg, base_dir);
                            }
                            self.no_auto_source = true;
                        }
                        "theme" | "layer" => {}
                        _ => self.warn(format!(
                            "@import \"tailwindcss\": unsupported modifier {}",
                            quote(&mm[0])
                        )),
                    }
                }
            }
            "tailwind" => {
                self.parts_selected = true;
                if r.prelude.trim() == "base" {
                    self.preflight_part = true;
                }
            }
            "theme" => {
                if r.has_body {
                    self.theme.add_block(r);
                }
            }
            "config" => self.warn(format!(
                "@config {} is not supported: Krate reads tailwind.config.{{ts,js,mjs}} from the project root; the directive was removed",
                r.prelude
            )),
            "plugin" => self.warn(format!(
                "@plugin {} is not supported: JS plugins are not executed; the directive was removed",
                r.prelude
            )),
            "source" => self.handle_source(&r.prelude, base_dir),
            "utility" => self.handle_utility(r),
            "custom-variant" => self.handle_custom_variant(r),
            "variant" => {
                if top_level_variant_defines(r) {
                    self.handle_custom_variant(r);
                }
            }
            _ => {}
        }
    }

    fn add_source(&mut self, p: &str, base_dir: &str) {
        let mut p = p.to_string();
        if let Some(i) = p.find(['*', '?', '{', '[']) {
            p.truncate(i);
            p = match p.rfind('/') {
                Some(j) => p[..j].to_string(),
                None => ".".into(),
            };
            if p.is_empty() {
                p = "/".into();
            }
        }
        let mut abs = p.clone();
        // "/abs" is no drive path on Windows, but no relative one either.
        if !fpath::is_abs(&abs) && !abs.starts_with('/') {
            abs = fpath::join2(base_dir, &p);
        }
        let abs = fpath::clean(&abs);
        if !within_path(&self.root, &abs) {
            self.warn(format!(
                "@source {} is outside the project root and was ignored",
                quote(&p)
            ));
            return;
        }
        if self.seen_src.insert(abs.clone()) {
            self.sources.push(abs);
        }
    }

    fn handle_source(&mut self, prelude: &str, base_dir: &str) {
        let mut p = prelude.trim();
        let mut not = false;
        if p.starts_with("not")
            && (p.len() == 3 || matches!(p.as_bytes()[3], b' ' | b'(' | b'"' | b'\''))
        {
            not = true;
            p = p[3..].trim();
        }
        if p.starts_with("inline(") && p.ends_with(')') && p.len() >= "inline()".len() {
            if not {
                self.warn("@source not inline(...) is not supported and was ignored".into());
                return;
            }
            let arg = trim_set(p["inline(".len()..p.len() - 1].trim(), "\"'");
            self.inline.extend(expand_braces(arg));
            return;
        }
        let pb = p.as_bytes();
        if pb.len() >= 2 && (pb[0] == b'"' || pb[0] == b'\'') && pb[pb.len() - 1] == pb[0] {
            let mut path = p[1..p.len() - 1].to_string();
            if let Some(i) = path.find(['*', '?', '{', '[']) {
                path.truncate(i);
                path = match path.rfind('/') {
                    Some(j) => path[..j].to_string(),
                    None => ".".into(),
                };
            }
            if path.is_empty() {
                path = ".".into();
            }
            if not {
                let mut abs = path.clone();
                if !fpath::is_abs(&abs) {
                    abs = fpath::join2(base_dir, &path);
                }
                self.excludes.push(fpath::clean(&abs));
                return;
            }
            self.add_source(&path, base_dir);
            return;
        }
        self.warn(format!(
            "@source {prelude}: unrecognized form; use @source \"path\", @source not \"path\" or @source inline(\"classes\")"
        ));
    }

    fn handle_utility(&mut self, r: &CssAtRule<'_>) {
        let name = r.prelude.trim().to_string();
        if !r.has_body || name.is_empty() {
            self.warn(format!(
                "@utility {}: expected a name and a {{ }} block",
                quote(&name)
            ));
            return;
        }
        let functional = name.ends_with("-*");
        if name.contains('*') && !functional {
            self.warn(format!(
                "@utility {name}: the wildcard must end the name (`name-*`); the utility was skipped"
            ));
            return;
        }
        let body = r.body.trim().to_string();
        if split_css_nodes(&body).is_empty() {
            return;
        }
        for w in utility_warnings(&name, &body) {
            self.warn(w);
        }
        if functional {
            self.functional
                .insert(name[..name.len() - 2].to_string(), body);
            return;
        }
        self.utilities.insert(name, body);
    }

    fn handle_custom_variant(&mut self, r: &CssAtRule<'_>) {
        let pre = r.prelude.trim();
        let (name, sel_part) = match pre.split_once(' ') {
            Some((n, s)) => (n, Some(s)),
            None => (pre, None),
        };
        if name.is_empty() {
            self.warn("@custom-variant: missing name".into());
            return;
        }
        if !r.has_body {
            let Some(sel) = sel_part else {
                self.warn(format!("@custom-variant {name}: missing selector"));
                return;
            };
            let sel = sel.trim();
            if !sel.starts_with('(') || !sel.ends_with(')') || sel.len() < 2 {
                self.warn(format!(
                    "@custom-variant {name}: expected (selector) after the name"
                ));
                return;
            }
            let sel = sel[1..sel.len() - 1].trim().to_string();
            self.set_variant(name, &sel);
            return;
        }
        if let Some(tmpl) = slot_variant_template(&r.body) {
            self.set_variant(name, &tmpl);
            return;
        }
        self.warn(format!(
            "@custom-variant {name}: only `(selector)` and a block of nested single rules ending in `@slot;` are supported; skipped"
        ));
    }

    fn set_variant(&mut self, name: &str, tmpl: &str) {
        if !tmpl.starts_with('@') && !tmpl.contains('&') {
            self.warn(format!(
                "@custom-variant {name}: selector must contain & (got {})",
                quote(tmpl)
            ));
            return;
        }
        self.variants.insert(name.to_string(), tmpl.to_string());
    }

    /// ApplyTo folds the directive content into a generator's theme.
    pub fn apply_to(&mut self, theme: &mut TailwindTheme) {
        self.theme.apply(theme);
        for (k, v) in &self.utilities {
            theme.custom_utilities.insert(k.clone(), v.clone());
        }
        for (k, v) in &self.functional {
            theme.functional_utilities.insert(k.clone(), v.clone());
        }
        for (k, v) in &self.variants {
            theme.custom_variants.insert(k.clone(), v.clone());
        }
        if !self.prefix.is_empty() {
            theme.prefix = self.prefix.clone();
        }
        if self.important {
            theme.important = "true".into();
        }
    }

    /// MergeFrom folds o into d; o's values win on conflicts.
    pub fn merge_from(&mut self, o: Option<&TailwindDirectives>) {
        let Some(o) = o else { return };
        let have: HashSet<ThemeVar> = self.theme.vars.iter().cloned().collect();
        for v in &o.theme.vars {
            if !have.contains(v) {
                self.theme.vars.push(v.clone());
            }
        }
        for (k, v) in &o.theme.keyframes {
            self.theme.keyframes.insert(k.clone(), v.clone());
        }
        self.theme.warnings.extend(o.theme.warnings.iter().cloned());
        for (k, v) in &o.utilities {
            self.utilities.insert(k.clone(), v.clone());
        }
        for (k, v) in &o.functional {
            self.functional.insert(k.clone(), v.clone());
        }
        for (k, v) in &o.variants {
            self.variants.insert(k.clone(), v.clone());
        }
        for s in &o.sources {
            if self.seen_src.insert(s.clone()) {
                self.sources.push(s.clone());
            }
        }
        self.excludes.extend(o.excludes.iter().cloned());
        self.inline.extend(o.inline.iter().cloned());
        self.no_auto_source |= o.no_auto_source;
        self.imported |= o.imported;
        self.parts_selected |= o.parts_selected;
        self.preflight_part |= o.preflight_part;
        self.important |= o.important;
        if !o.prefix.is_empty() {
            self.prefix = o.prefix.clone();
        }
        for k in &o.var_refs {
            self.var_refs.insert(k.clone());
        }
        for k in &o.var_decls {
            self.var_decls.insert(k.clone());
        }
        for w in &o.warnings {
            self.warnings.insert(w.clone());
        }
    }

    /// LiveVars returns the theme variables utilities must read through
    /// var().
    pub fn live_vars(&self, theme: &TailwindTheme) -> StrSet {
        let mut live = StrSet::new();
        for n in &self.var_decls {
            if n.starts_with("shadow-") || n.starts_with("breakpoint-") || n.starts_with("spacing-")
            {
                continue;
            }
            if theme_var_value(theme, n).is_some() {
                live.insert(n.clone());
            }
        }
        for v in &self.theme.vars {
            if v.inline || v.reference || v.value == "initial" {
                live.remove(&v.name);
            } else {
                live.insert(v.name.clone());
            }
        }
        live
    }
}

/// topLevelVariantDefines: a top-level `@variant` that defines a variant.
pub fn top_level_variant_defines(r: &CssAtRule<'_>) -> bool {
    !r.has_body || r.body.contains("@slot")
}

fn slot_variant_template(mut body: &str) -> Option<String> {
    let mut heads: Vec<String> = Vec::new();
    loop {
        let (_, nested) = split_css_body(body);
        if nested.len() != 1 {
            return None;
        }
        let n = nested[0];
        let i = n.find('{')?;
        if i == 0 || !n.ends_with('}') {
            return None;
        }
        let head = fields(&n[..i]).join(" ");
        if !head.starts_with("@media")
            && !head.starts_with("@supports")
            && !head.starts_with("@container")
            && !head.contains('&')
        {
            return None;
        }
        heads.push(head);
        body = n[i + 1..n.len() - 1].trim();
        if body == "@slot;" || body == "@slot" {
            return Some(heads.join(VARIANT_CHAIN_SEP));
        }
    }
}

/// StripTailwindDirectives removes the CSS-first directives from CSS.
pub fn strip_tailwind_directives(css_text: &str) -> String {
    let css_text = strip_at_tailwind(css_text);
    if !css_text.contains('@') {
        return css_text;
    }
    let b = css_text.as_bytes();
    let mut out = String::with_capacity(css_text.len());
    let mut last = 0;
    for r in top_level_at_rules(&css_text) {
        let drop = match r.name.as_ref() {
            "theme" | "utility" | "custom-variant" | "config" | "plugin" | "source" => true,
            "variant" => top_level_variant_defines(&r),
            "import" => TAILWIND_IMPORT_RE.is_match(r.prelude),
            _ => false,
        };
        if !drop {
            continue;
        }
        out.push_str(&css_text[last..r.start]);
        last = r.end;
        if last < b.len() && b[last] == b'\r' {
            last += 1;
        }
        if last < b.len() && b[last] == b'\n' {
            last += 1;
        }
    }
    out.push_str(&css_text[last..]);
    out
}

static AT_TAILWIND_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^[ \t]*@tailwind[^;{}]*;[ \t]*\r?\n?").unwrap());
static AT_TAILWIND_IMPORT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"@import[\t\n\f\r ]+(?:url\([\t\n\f\r ]*)?["']tailwindcss(?:/[A-Za-z0-9._/-]*)?["']"#,
    )
    .unwrap()
});

/// TailwindDirectiveUse returns the first Tailwind-only directive found in
/// authored CSS, or "".
pub fn tailwind_directive_use(css: &str) -> String {
    if let Some(m) = AT_TAILWIND_IMPORT_RE.find(css) {
        return m.as_str().to_string();
    }
    if let Some(m) = AT_TAILWIND_RE.find(css) {
        let t = m.as_str().trim();
        return t.strip_suffix(';').unwrap_or(t).trim().to_string();
    }
    String::new()
}

/// StripAtTailwind removes `@tailwind base|components|utilities;`.
pub fn strip_at_tailwind(css: &str) -> String {
    AT_TAILWIND_RE.replace_all(css, "").into_owned()
}

/// expandBraces expands shell-style braces.
pub fn expand_braces(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    for w in fields(s) {
        out.extend(expand_brace_word(w));
    }
    out
}

fn expand_brace_word(w: &str) -> Vec<String> {
    let Some(open) = w.find('{') else {
        return vec![w.to_string()];
    };
    let b = w.as_bytes();
    let mut depth = 0;
    let mut close = None;
    for (i, &c) in b.iter().enumerate().skip(open) {
        if c == b'{' {
            depth += 1;
        } else if c == b'}' {
            depth -= 1;
            if depth == 0 {
                close = Some(i);
                break;
            }
        }
    }
    let Some(close) = close else {
        return vec![w.to_string()];
    };
    let (pre, body, post) = (&w[..open], &w[open + 1..close], &w[close + 1..]);
    let alts: Vec<String> = match expand_range(body) {
        Some(r) => r,
        None => {
            let bb = body.as_bytes();
            let mut alts = Vec::new();
            let mut depth = 0;
            let mut start = 0;
            for i in 0..=bb.len() {
                if i == bb.len() || (bb[i] == b',' && depth == 0) {
                    alts.push(body[start..i].to_string());
                    start = i + 1;
                } else if bb[i] == b'{' {
                    depth += 1;
                } else if bb[i] == b'}' {
                    depth -= 1;
                }
            }
            alts
        }
    };
    let mut out = Vec::new();
    for a in alts {
        out.extend(expand_brace_word(&format!("{pre}{a}{post}")));
    }
    out
}

fn expand_range(body: &str) -> Option<Vec<String>> {
    let parts: Vec<&str> = body.split("..").collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let from = atoi(parts[0]);
    let to = atoi(parts[1]);
    let mut step = 1i64;
    if parts.len() == 3 {
        let s = atoi(parts[2])?;
        if s <= 0 {
            return None;
        }
        step = s;
    }
    let (from, to) = (from?, to?);
    if from > to || to.wrapping_sub(from) / step > 10000 {
        return None;
    }
    let mut out = Vec::new();
    let mut i = from;
    while i <= to {
        out.push(i.to_string());
        let Some(n) = i.checked_add(step) else { break };
        i = n;
    }
    Some(out)
}

/// ScanTailwindDirectives collects the directives from the project's .css
/// files under the scan directories.
pub fn scan_tailwind_directives(
    root: &str,
    opts: &super::config::TailwindOptions,
) -> TailwindDirectives {
    let mut d = TailwindDirectives::new(root);
    const THEME_SKIP: &[&str] = &[".git", "node_modules", "dist", "out", ".krate"];
    for dir in super::config::resolve_scan_dirs(root, opts) {
        let mut found: Vec<String> = Vec::new();
        let _ = super::scanner::walk_ext(&dir, &[".css"], THEME_SKIP, &mut |p, _| {
            found.push(p.to_string())
        });
        for p in found {
            let Ok(data) = std::fs::read(&p) else {
                continue;
            };
            d.add(&String::from_utf8_lossy(&data), &fpath::dir(&p));
        }
    }
    d
}

/// ScanAtTheme merges every `@theme` block under the scan directories.
pub fn scan_at_theme(root: &str, opts: &super::config::TailwindOptions) -> StrMap {
    scan_tailwind_directives(root, opts)
        .theme
        .vars
        .into_iter()
        .map(|v| (v.name, v.value))
        .collect()
}
