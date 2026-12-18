//! next/font/google calls (Go's fonts_google.go): generated CSS and the
//! self-hosted font files.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::fontmetrics::{FallbackFace, FontMetricsSource, Lit, LitParser, format_num};
use super::fonts::FONT_GOOGLE_IMPORT;
use super::fonts_local::{CSS_DISPLAY_OK, CSS_FAMILY_OK, CSS_VAR_NAME_OK, PUBLIC_FONT_DIR};
use super::jsscan::{font_slug, match_paren};
use super::types::{FileKind, ManualItem, PlannedFile, Report};
use super::util::{go_re, quote_meta, re};

/// The literal option set of one next/font/google call.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct GoogleFontSpec {
    pub family: String,
    pub weights: Vec<String>,
    pub styles: Vec<String>,
    pub display: String,
    pub variable: String,
    pub fallback: Vec<String>,
    pub no_adjust: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct GoogleFontOut {
    pub spec: GoogleFontSpec,
    pub id: String,
    pub url: String,
    class: String,
    pub literal: String,
    pub face: Option<FallbackFace>,
}

pub(crate) struct GoogleFonts {
    by_key: HashMap<GoogleFontSpec, usize>,
    ids: HashSet<String>,
    pub order: Vec<GoogleFontOut>,
    metrics: FontMetricsSource,
}

re!(GOOGLE_WEIGHT_OK, r"^\d{1,4}$");

/// Noto_Sans_Display becomes Noto Sans Display.
pub(crate) fn google_family_name(ident: &str) -> String {
    ident.replace('_', " ")
}

fn lit_strings(v: Option<&Lit>) -> Option<Vec<String>> {
    match v {
        None | Some(Lit::Null) => Some(Vec::new()),
        Some(Lit::Str(s)) => Some(vec![s.clone()]),
        Some(Lit::Num(n)) => Some(vec![format_num(*n)]),
        Some(Lit::Arr(items)) => {
            let mut out = Vec::new();
            for it in items {
                let s = lit_strings(Some(it))?;
                if s.len() != 1 {
                    return None;
                }
                out.extend(s);
            }
            Some(out)
        }
        _ => None,
    }
}

fn q(s: &str) -> String {
    krate_config::json::go_quote(s)
}

/// Reads the options object of a next/font/google call.
fn parse_google_font_call(family: &str, arg: &str) -> Result<GoogleFontSpec, String> {
    let mut spec = GoogleFontSpec {
        family: family.to_string(),
        ..Default::default()
    };
    let obj = if arg.trim().is_empty() {
        BTreeMap::new()
    } else {
        match LitParser::new(arg).value()? {
            Lit::Obj(o) => o,
            _ => return Err("the argument is not an object literal".into()),
        }
    };
    let weights =
        lit_strings(obj.get("weight")).ok_or("weight must be a string, number or array of them")?;
    for w in weights {
        if w == "variable" {
            continue;
        }
        if !GOOGLE_WEIGHT_OK.is_match(&w) {
            return Err(format!("unsupported weight {}", q(&w)));
        }
        spec.weights.push(w);
    }
    let styles =
        lit_strings(obj.get("style")).ok_or("style must be a string or array of strings")?;
    for s in styles {
        if s != "normal" && s != "italic" {
            return Err(format!("unsupported style {}", q(&s)));
        }
        spec.styles.push(s);
    }
    if let Some(Lit::Str(d)) = obj.get("display") {
        if !CSS_DISPLAY_OK.is_match(d) {
            return Err(format!("unsupported display {}", q(d)));
        }
        spec.display = d.clone();
    }
    if let Some(Lit::Str(v)) = obj.get("variable") {
        if !CSS_VAR_NAME_OK.is_match(v) {
            return Err(format!("unsupported variable name {}", q(v)));
        }
        spec.variable = v.clone();
    }
    if let Some(Lit::Bool(false)) = obj.get("adjustFontFallback") {
        spec.no_adjust = true;
    }
    if let Some(Lit::Arr(fb)) = obj.get("fallback") {
        for x in fb {
            match x {
                Lit::Str(s) if CSS_FAMILY_OK.is_match(s) => spec.fallback.push(s.clone()),
                _ => return Err("unsupported fallback font".into()),
            }
        }
    }
    Ok(spec)
}

/// Go's url.QueryEscape.
fn query_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The css2 URL for a spec.
fn google_css_url(s: &GoogleFontSpec) -> String {
    let display = if s.display.is_empty() {
        "swap"
    } else {
        &s.display
    };
    let has_italic = s.styles.iter().any(|st| st == "italic");
    let has_normal = s.styles.iter().any(|st| st != "italic") || !has_italic;
    let mut weights: Vec<String> = Vec::new();
    for w in &s.weights {
        if !weights.contains(w) {
            weights.push(w.clone());
        }
    }
    weights.sort_by_key(|w| w.parse::<i64>().unwrap_or(0));
    let mut fam = query_escape(&s.family);
    if weights.is_empty() && has_italic && has_normal {
        fam.push_str(":ital@0;1");
    } else if weights.is_empty() && has_italic {
        fam.push_str(":ital@1");
    } else if !weights.is_empty() && !has_italic {
        fam.push_str(&format!(":wght@{}", weights.join(";")));
    } else if !weights.is_empty() {
        let mut tuples = Vec::new();
        for ital in ["0", "1"] {
            if (ital == "0" && !has_normal) || (ital == "1" && !has_italic) {
                continue;
            }
            for w in &weights {
                tuples.push(format!("{ital},{w}"));
            }
        }
        fam.push_str(&format!(":ital,wght@{}", tuples.join(";")));
    }
    format!("https://fonts.googleapis.com/css2?family={fam}&display={display}")
}

impl GoogleFontOut {
    fn fallback_css(&self) -> String {
        let adjusted = self
            .face
            .as_ref()
            .map(|f| format!("\"{}\", ", f.name))
            .unwrap_or_default();
        adjusted + &self.generic_fallback_css()
    }

    fn generic_fallback_css(&self) -> String {
        let mono = ["ui-monospace", "SFMono-Regular", "Menlo", "monospace"];
        let sans = ["ui-sans-serif", "system-ui", "sans-serif"];
        let fallback: Vec<String> = if !self.spec.fallback.is_empty() {
            self.spec.fallback.clone()
        } else if self.spec.family.contains("Mono") || self.spec.family.contains("Code") {
            mono.iter().map(|s| s.to_string()).collect()
        } else {
            sans.iter().map(|s| s.to_string()).collect()
        };
        fallback
            .into_iter()
            .map(|n| {
                if n.contains(' ') {
                    format!("\"{n}\"")
                } else {
                    n
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn make_literal(&self) -> String {
        let mut style = format!(
            "fontFamily: {}",
            q(&format!(
                "\"{}\", {}",
                self.spec.family,
                self.fallback_css()
            ))
        );
        if self.spec.weights.len() == 1 {
            style.push_str(&format!(", fontWeight: {}", q(&self.spec.weights[0])));
        }
        if self.spec.styles.len() == 1 && self.spec.styles[0] != "normal" {
            style.push_str(&format!(", fontStyle: {}", q(&self.spec.styles[0])));
        }
        let variable = if self.spec.variable.is_empty() {
            "\"\"".to_string()
        } else {
            q(&format!("{}-variable", self.class))
        };
        format!(
            "{{ className: {}, variable: {variable}, style: {{ {style} }} }}",
            q(&self.class)
        )
    }

    /// The rules for this font.
    pub(crate) fn css(&self) -> String {
        let mut b = format!(
            ".{} {{ font-family: \"{}\", {}; }}\n",
            self.class,
            self.spec.family,
            self.fallback_css()
        );
        if !self.spec.variable.is_empty() {
            b.push_str(&format!(
                ".{}-variable {{ {}: \"{}\", {}; }}\n",
                self.class,
                self.spec.variable,
                self.spec.family,
                self.fallback_css()
            ));
        }
        b
    }
}

impl GoogleFonts {
    pub(crate) fn new(metrics: FontMetricsSource) -> Self {
        GoogleFonts {
            by_key: HashMap::new(),
            ids: HashSet::new(),
            order: Vec::new(),
            metrics,
        }
    }

    pub(crate) fn add(&mut self, spec: GoogleFontSpec) -> &GoogleFontOut {
        if let Some(&i) = self.by_key.get(&spec) {
            return &self.order[i];
        }
        let mut id = font_slug(
            spec.variable
                .strip_prefix("--font-")
                .unwrap_or(&spec.variable),
        );
        if spec.variable.is_empty() || id.is_empty() {
            id = font_slug(&spec.family);
        }
        let base = id.clone();
        let mut n = 2;
        while self.ids.contains(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        self.ids.insert(id.clone());
        let face = if spec.no_adjust {
            None
        } else {
            self.metrics.fallback_for(&spec.family)
        };
        let mut out = GoogleFontOut {
            url: google_css_url(&spec),
            class: format!("krate-font-{id}"),
            id,
            spec: spec.clone(),
            literal: String::new(),
            face,
        };
        out.literal = out.make_literal();
        self.by_key.insert(spec, self.order.len());
        self.order.push(out);
        self.order.last().expect("just pushed")
    }

    /// Replaces every literal call of the imported google fonts with a
    /// className/variable/style object; returns the local names that still
    /// need the runtime helper.
    pub(crate) fn rewrite_calls(
        &mut self,
        rep: &mut Report,
        source: &str,
        src: &str,
        bindings: &BTreeMap<String, String>,
    ) -> (String, BTreeMap<String, String>) {
        let imports: Vec<(usize, usize)> = FONT_GOOGLE_IMPORT
            .find_iter(src)
            .map(|m| (m.start(), m.end()))
            .collect();
        let in_import = |i: usize| imports.iter().any(|&(s, e)| i >= s && i < e);
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        let mut replaced: HashMap<&str, usize> = HashMap::new();
        let b = src.as_bytes();
        for (local, exp) in bindings {
            let call_re = go_re(&format!(r"\b{}\s*\(", quote_meta(local)));
            for loc in call_re.find_iter(src) {
                if in_import(loc.start())
                    || (loc.start() > 0
                        && (b[loc.start() - 1] == b'.' || b[loc.start() - 1] == b'$'))
                {
                    continue;
                }
                let open = loc.end() - 1;
                let Some(close) = match_paren(src, open) else {
                    continue;
                };
                match parse_google_font_call(&google_family_name(exp), &src[open + 1..close]) {
                    Err(e) => rep.manual.push(ManualItem::new(source, format!("next/font/google call could not be migrated: {e}"), "the generated helper ignores its options; set the family, weights and CSS variable in src/migrated/next-fonts.css by hand")),
                    Ok(spec) => {
                        edits.push((loc.start(), close + 1, self.add(spec).literal.clone()));
                        *replaced.entry(local.as_str()).or_default() += 1;
                    }
                }
            }
        }
        let rest = FONT_GOOGLE_IMPORT.replace_all(src, "");
        let mut left = BTreeMap::new();
        for (local, exp) in bindings {
            let uses = go_re(&format!(r"\b{}\b", quote_meta(local)))
                .find_iter(&rest)
                .count();
            if uses > replaced.get(local.as_str()).copied().unwrap_or(0) {
                left.insert(local.clone(), exp.clone());
            }
        }
        edits.sort_by_key(|e| std::cmp::Reverse(e.0));
        let mut out = src.to_string();
        for (s, e, text) in edits {
            out = format!("{}{}{}", &out[..s], text, &out[e..]);
        }
        (out, left)
    }
}

const GOOGLE_FONT_WOFF2_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

re!(CSS_URL, r"url\(([^)]+)\)");

/// Fetches cssURL with a WOFF2 user agent, downloads each font file into
/// public/migrated-fonts and points the @font-face rules at them. None when
/// offline (KRATE_OFFLINE_FONTS) or on any HTTP error, so the caller falls
/// back to @import.
pub(crate) fn self_host_google_font(
    css_url: &str,
    id: &str,
    offline: bool,
) -> Option<(String, Vec<PlannedFile>, Vec<String>)> {
    if offline || std::env::var("KRATE_OFFLINE_FONTS").is_ok_and(|v| !v.is_empty()) {
        return None;
    }
    let timeout = Duration::from_secs(10);
    let (status, raw) =
        krate_build::net::get(css_url, GOOGLE_FONT_WOFF2_UA, timeout, 2 << 20).ok()?;
    if status != 200 || raw.is_empty() {
        return None;
    }
    let css_text = String::from_utf8_lossy(&raw).into_owned();
    if !css_text.contains("@font-face") {
        return None;
    }
    let mut seen: HashMap<String, String> = HashMap::new();
    let mut files = Vec::new();
    let mut preloads = Vec::new();
    let mut failed = false;
    let rewritten = CSS_URL
        .replace_all(&css_text, |c: &regex::Captures| {
            let whole = c[0].to_string();
            if failed {
                return whole;
            }
            let raw_url = c[1].trim_matches(['"', '\'']).trim().to_string();
            if !raw_url.starts_with("https://") && !raw_url.starts_with("http://") {
                return whole;
            }
            if let Some(local) = seen.get(&raw_url) {
                return format!("url({local})");
            }
            let data = match krate_build::net::get(&raw_url, "Go-http-client/1.1", timeout, 5 << 20)
            {
                Ok((200, d)) if !d.is_empty() => d,
                _ => {
                    failed = true;
                    return whole;
                }
            };
            let mut ext = super::util::fp::ext(&raw_url).to_string();
            if let Some(i) = ext.find(['?', '#']) {
                ext.truncate(i);
            }
            if ext.is_empty() {
                ext = ".woff2".into();
            }
            let sum = Sha256::digest(&data);
            let hex: String = sum[..4].iter().map(|b| format!("{b:02x}")).collect();
            let fname = format!("{id}-{hex}{ext}");
            let target = format!("public/{PUBLIC_FONT_DIR}/{fname}");
            let local = format!("/{PUBLIC_FONT_DIR}/{fname}");
            seen.insert(raw_url, local.clone());
            let mut f = PlannedFile::new(FileKind::Asset, "", target).with_content(data);
            f.rewrites.push(format!("self-hosted Google font {id}"));
            files.push(f);
            if ext == ".woff2" && preloads.len() < 2 {
                preloads.push(local.clone());
            }
            format!("url({local})")
        })
        .into_owned();
    if failed || files.is_empty() {
        return None;
    }
    Some((rewritten, files, preloads))
}
