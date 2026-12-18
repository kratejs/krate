//! next/font/local calls and geist/font imports (Go's fonts_local.go):
//! generated @font-face CSS and the font files copied into public/.

use std::collections::{HashMap, HashSet};

use sha2::{Digest, Sha256};

use super::fontmetrics::{Lit, LitParser, format_num};
use super::fonts::FONT_LOCAL_IMPORT;
use super::jsscan::{font_slug, match_paren};
use super::types::{FileKind, ManualItem, PlannedFile};
use super::util::{fp, go_re, quote_meta, re};

pub(crate) const PUBLIC_FONT_DIR: &str = "migrated-fonts";

re!(
    GEIST_IMPORT,
    r#"import\s*(?:type\s+)?\{([^}]*)\}\s*from\s*["']geist/font/(sans|mono)["']\s*;?[ \t]*\r?\n?"#
);
re!(pub(crate) CSS_FAMILY_OK, r"^[A-Za-z0-9 _.\-]{1,80}$");
re!(pub(crate) CSS_VAR_NAME_OK, r"^--[A-Za-z0-9_-]{1,80}$");
re!(CSS_WEIGHT_OK, r"^(?:normal|bold|\d{1,4}(?: \d{1,4})?)$");
re!(CSS_STYLE_OK, r"^(?:normal|italic|oblique(?: \d{1,3}deg)?)$");
re!(pub(crate) CSS_DISPLAY_OK, r"^(?:auto|block|swap|fallback|optional)$");
re!(CSS_DECL_PROP_OK, r"^[a-z][a-z-]{0,60}$");
re!(CSS_DECL_VALUE_OK, r"^[^;{}\\<>]{1,200}$");
re!(NON_ALNUM, r"[^A-Za-z0-9]+");

#[derive(Clone, Debug, Default, PartialEq)]
struct FontFace {
    file: String,
    weight: String,
    style: String,
}

#[derive(Clone, Debug, Default)]
struct LocalFontSpec {
    faces: Vec<FontFace>,
    weight: String,
    style: String,
    variable: String,
    display: String,
    fallback: Vec<String>,
    declaration: Vec<(String, String)>,
    family: String,
    no_preload: bool,
}

#[derive(Clone, Debug)]
struct LocalFontOut {
    class: String,
    family: String,
    fallback_css: String,
    weight: String,
    style: String,
}

impl LocalFontOut {
    fn literal(&self) -> String {
        let dq = krate_diag::escape::js_string_dq;
        let mut style = format!(
            "fontFamily: {}",
            dq(&format!("{}, {}", self.family, self.fallback_css))
        );
        if !self.weight.is_empty() {
            style.push_str(&format!(", fontWeight: {}", dq(&self.weight)));
        }
        if !self.style.is_empty() {
            style.push_str(&format!(", fontStyle: {}", dq(&self.style)));
        }
        format!(
            "{{ className: {}, variable: {}, style: {{ {style} }} }}",
            dq(&self.class),
            dq(&format!("{}-variable", self.class))
        )
    }
}

/// The local fonts of one migration.
pub(crate) struct LocalFonts {
    root: String,
    by_key: HashMap<String, LocalFontOut>,
    ids: HashSet<String>,
    files: HashMap<String, String>,
    pub css: String,
    flagged: HashSet<String>,
    pub manual: Vec<ManualItem>,
    pub pending: Vec<PlannedFile>,
    /// The URLs of the woff2 files next/font preloads.
    pub preload: Vec<String>,
}

impl LocalFonts {
    pub(crate) fn new(root: &str) -> Self {
        LocalFonts {
            root: root.to_string(),
            by_key: HashMap::new(),
            ids: HashSet::new(),
            files: HashMap::new(),
            css: String::new(),
            flagged: HashSet::new(),
            manual: Vec::new(),
            pending: Vec::new(),
            preload: Vec::new(),
        }
    }

    pub(crate) fn used(&self) -> bool {
        !self.css.is_empty()
    }

    fn flag(&mut self, source: &str, reason: String, hint: &str) {
        if self.flagged.insert(format!("{source}\x00{reason}")) {
            self.manual.push(ManualItem::new(source, reason, hint));
        }
    }

    /// Replaces next/font/local calls and geist font imports in one file;
    /// returns the new source when it changed.
    pub(crate) fn rewrite(&mut self, f: &mut PlannedFile, src: &str) -> Option<String> {
        if f.source.is_empty() || (!src.contains("next/font/local") && !src.contains("geist/font/"))
        {
            return None;
        }
        let mut src = src.to_string();
        let mut changed = false;
        if let Some(c) = FONT_LOCAL_IMPORT.captures(&src) {
            let binding = c[1].to_string();
            let imp = c.get(0).map(|m| (m.start(), m.end())).unwrap_or((0, 0));
            if let Some(out) = self.rewrite_local_calls(f, &src, &binding, imp) {
                src = out;
                changed = true;
            }
        }
        loop {
            let Some(c) = GEIST_IMPORT.captures(&src) else {
                break;
            };
            let whole = c.get(0).map(|m| (m.start(), m.end())).unwrap_or((0, 0));
            let (specs, kind) = (c[1].to_string(), c[2].to_string());
            match self.geist_import_replacement(f, &specs, &kind) {
                None => {
                    let masked =
                        src[whole.0..whole.1].replacen("geist/font/", "geist/font\x00/", 1);
                    src = format!("{}{masked}{}", &src[..whole.0], &src[whole.1..]);
                }
                Some(repl) => {
                    src = format!("{}{repl}{}", &src[..whole.0], &src[whole.1..]);
                    changed = true;
                }
            }
        }
        let src = src.replace("geist/font\x00/", "geist/font/");
        changed.then_some(src)
    }

    fn rewrite_local_calls(
        &mut self,
        f: &mut PlannedFile,
        src: &str,
        binding: &str,
        imp: (usize, usize),
    ) -> Option<String> {
        let call_re = go_re(&format!(r"\b{}\s*\(", quote_meta(binding)));
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        let mut failed = false;
        let source = f.source.clone();
        for loc in call_re.find_iter(src) {
            if loc.start() >= imp.0 && loc.start() < imp.1 {
                continue;
            }
            let open = loc.end() - 1;
            let Some(close) = match_paren(src, open) else {
                failed = true;
                continue;
            };
            let spec = match parse_local_font_call(&src[open + 1..close]) {
                Ok(s) => s,
                Err(e) => {
                    self.flag(&source, format!("next/font/local call could not be migrated: {e}"), "write the @font-face rules for it by hand and replace the call with { className, variable, style }");
                    failed = true;
                    continue;
                }
            };
            match self.generate(&source, spec) {
                Ok(out) => edits.push((loc.start(), close + 1, out.literal())),
                Err(e) => {
                    self.flag(
                        &source,
                        format!("next/font/local call could not be migrated: {e}"),
                        "check the font file paths and options",
                    );
                    failed = true;
                }
            }
        }
        if edits.is_empty() {
            return None;
        }
        let n = edits.len();
        edits.sort_by(|a, b| b.0.cmp(&a.0));
        let mut out = src.to_string();
        for (s, e, text) in edits {
            out = format!("{}{}{}", &out[..s], text, &out[e..]);
        }
        if !failed {
            if let Some(m) = FONT_LOCAL_IMPORT.find(&out) {
                let rest = format!("{}{}", &out[..m.start()], &out[m.end()..]);
                if !go_re(&format!(r"\b{}\b", quote_meta(binding))).is_match(&rest) {
                    out = rest;
                }
            }
        }
        f.rewrites.push(format!(
            "migrated {n} next/font/local call(s) to @font-face CSS and self-hosted font files"
        ));
        Some(out)
    }

    /// import { GeistSans } from "geist/font/sans" as const declarations
    /// backed by the font files of the geist package.
    fn geist_import_replacement(
        &mut self,
        f: &mut PlannedFile,
        specs: &str,
        kind: &str,
    ) -> Option<String> {
        let (want, dir, file, variable, family, fallback): (
            &str,
            &str,
            &str,
            &str,
            &str,
            Vec<String>,
        ) = if kind == "mono" {
            (
                "GeistMono",
                "geist-mono",
                "GeistMono-Variable.woff2",
                "--font-geist-mono",
                "Geist Mono",
                [
                    "ui-monospace",
                    "SFMono-Regular",
                    "Roboto Mono",
                    "Menlo",
                    "Monaco",
                    "Liberation Mono",
                    "DejaVu Sans Mono",
                    "Courier New",
                    "monospace",
                ]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            )
        } else {
            (
                "GeistSans",
                "geist-sans",
                "Geist-Variable.woff2",
                "--font-geist-sans",
                "Geist",
                Vec::new(),
            )
        };
        let source = f.source.clone();
        let (mut decls, mut keep) = (Vec::new(), Vec::new());
        for s in specs.split(',') {
            let s = s.trim();
            if s.is_empty() {
                continue;
            }
            let (name, alias) = match s.split_once(" as ") {
                Some((a, b)) => (a.trim(), Some(b.trim())),
                None => (s, None),
            };
            if name != want {
                keep.push(s.to_string());
                continue;
            }
            let local = alias.unwrap_or(name);
            let abs = find_geist_font(&self.root, &format!("dist/fonts/{dir}/{file}"));
            if abs.is_empty() {
                self.flag(
                    &source,
                    "geist font files were not found in node_modules".into(),
                    "install the geist package, then migrate again",
                );
                return None;
            }
            let spec = LocalFontSpec {
                faces: vec![FontFace {
                    file: abs,
                    ..Default::default()
                }],
                weight: "100 900".into(),
                variable: variable.into(),
                fallback: fallback.clone(),
                family: family.into(),
                ..Default::default()
            };
            match self.generate("", spec) {
                Ok(out) => decls.push(format!("const {local} = {};\n", out.literal())),
                Err(e) => {
                    self.flag(
                        &source,
                        format!("geist font could not be migrated: {e}"),
                        "install the geist package, then migrate again",
                    );
                    return None;
                }
            }
        }
        if decls.is_empty() {
            return None;
        }
        let mut b = String::new();
        if !keep.is_empty() {
            b.push_str(&format!(
                "import {{ {} }} from \"geist/font/{kind}\";\n",
                keep.join(", ")
            ));
        }
        b.push_str(&decls.concat());
        f.rewrites.push(format!(
            "mapped geist/font/{kind} to self-hosted @font-face CSS"
        ));
        Some(b)
    }

    /// Validates spec, plans the public font files and appends the CSS.
    fn generate(&mut self, source: &str, spec: LocalFontSpec) -> Result<LocalFontOut, String> {
        let q = krate_config::json::go_quote;
        if spec.faces.is_empty() {
            return Err("no font files in src".into());
        }
        let display = if spec.display.is_empty() {
            "swap".to_string()
        } else {
            spec.display.clone()
        };
        if !CSS_DISPLAY_OK.is_match(&display) {
            return Err(format!("unsupported display {}", q(&display)));
        }
        if !spec.weight.is_empty() && !CSS_WEIGHT_OK.is_match(&spec.weight) {
            return Err(format!("unsupported weight {}", q(&spec.weight)));
        }
        if !spec.style.is_empty() && !CSS_STYLE_OK.is_match(&spec.style) {
            return Err(format!("unsupported style {}", q(&spec.style)));
        }
        if !spec.variable.is_empty() && !CSS_VAR_NAME_OK.is_match(&spec.variable) {
            return Err(format!("unsupported variable name {}", q(&spec.variable)));
        }
        for (p, v) in &spec.declaration {
            if !CSS_DECL_PROP_OK.is_match(p) || !CSS_DECL_VALUE_OK.is_match(v) {
                return Err(format!("unsupported declaration {}", q(p)));
            }
        }
        let fallback: Vec<String> = if spec.fallback.is_empty() {
            ["ui-sans-serif", "system-ui", "sans-serif"]
                .iter()
                .map(|s| s.to_string())
                .collect()
        } else {
            spec.fallback.clone()
        };
        let mut fb = Vec::new();
        for name in fallback {
            if !CSS_FAMILY_OK.is_match(&name) {
                return Err(format!("unsupported fallback font {}", q(&name)));
            }
            fb.push(if name.contains(' ') {
                format!("\"{name}\"")
            } else {
                name
            });
        }
        let mut faces: Vec<(String, String, String, String)> = Vec::new();
        for face in &spec.faces {
            let mut abs = face.file.clone();
            if !fp::is_abs(&abs) {
                abs = fp::join(&[&self.root, &fp::dir(source), &face.file]);
                if !within_root(&self.root, &abs) {
                    return Err(format!("font file {} is outside the project", face.file));
                }
            }
            let data = std::fs::read(&abs).map_err(|e| {
                format!(
                    "font file {}: {}",
                    face.file,
                    super::go_io_error("open", &abs, &e)
                )
            })?;
            let fw = if face.weight.is_empty() {
                spec.weight.clone()
            } else {
                face.weight.clone()
            };
            let fs = if face.style.is_empty() {
                spec.style.clone()
            } else {
                face.style.clone()
            };
            for (re, val) in [(&*CSS_WEIGHT_OK, &fw), (&*CSS_STYLE_OK, &fs)] {
                if !val.is_empty() && !re.is_match(val) {
                    return Err(format!("unsupported weight or style {}", q(val)));
                }
            }
            let ext = fp::ext(&abs).to_ascii_lowercase();
            let format = match ext.as_str() {
                ".woff2" => "woff2",
                ".woff" => "woff",
                ".ttf" => "truetype",
                ".otf" => "opentype",
                _ => return Err(format!("unsupported font format {ext}")),
            };
            let url = self.public_font(&fp::base(&abs), data);
            if format == "woff2" && !spec.no_preload && !self.preload.contains(&url) {
                self.preload.push(url.clone());
            }
            faces.push((url, format.into(), fw, fs));
        }
        let mut family = spec.family.clone();
        if family.is_empty() {
            let base = fp::base(&spec.faces[0].file);
            let stem = &base[..base.len() - fp::ext(&base).len()];
            family = NON_ALNUM.replace_all(stem, " ").trim().to_string();
            if family.is_empty() || !CSS_FAMILY_OK.is_match(&family) {
                family = "LocalFont".into();
            }
        }
        let key = format!(
            "{family:?}|{faces:?}|{:?}|{display:?}|{:?}|{:?}|{fb:?}|{:?}",
            spec.variable, spec.weight, spec.style, spec.declaration
        );
        if let Some(out) = self.by_key.get(&key) {
            return Ok(out.clone());
        }
        let mut id = font_slug(
            spec.variable
                .strip_prefix("--font-")
                .unwrap_or(&spec.variable),
        );
        if spec.variable.is_empty() || id.is_empty() {
            id = font_slug(&family);
        }
        let base = id.clone();
        let mut n = 2;
        while self.ids.contains(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        self.ids.insert(id.clone());
        let mut out = LocalFontOut {
            class: format!("krate-local-font-{id}"),
            family: format!("\"{family}\""),
            fallback_css: fb.join(", "),
            weight: String::new(),
            style: String::new(),
        };
        if faces.len() == 1 {
            if !faces[0].2.contains(' ') {
                out.weight = faces[0].2.clone();
            }
            out.style = faces[0].3.clone();
        }
        for (url, format, weight, style) in &faces {
            self.css.push_str(&format!("@font-face {{\n  font-family: \"{family}\";\n  src: url(\"{url}\") format(\"{format}\");\n"));
            if !weight.is_empty() {
                self.css.push_str(&format!("  font-weight: {weight};\n"));
            }
            if !style.is_empty() {
                self.css.push_str(&format!("  font-style: {style};\n"));
            }
            self.css.push_str(&format!("  font-display: {display};\n"));
            for (p, v) in &spec.declaration {
                self.css.push_str(&format!("  {p}: {v};\n"));
            }
            self.css.push_str("}\n");
        }
        self.css.push_str(&format!(
            ".{} {{ font-family: {}, {}; }}\n",
            out.class, out.family, out.fallback_css
        ));
        if !spec.variable.is_empty() {
            self.css.push_str(&format!(
                ".{}-variable {{ {}: {}, {}; }}\n",
                out.class, spec.variable, out.family, out.fallback_css
            ));
        }
        self.by_key.insert(key, out.clone());
        Ok(out)
    }

    /// Plans data as public/migrated-fonts/<name> and returns its URL.
    fn public_font(&mut self, name: &str, data: Vec<u8>) -> String {
        let hash: String = Sha256::digest(&data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let mut name = name.to_string();
        if self.files.get(&name).is_some_and(|prev| *prev != hash) {
            let ext = fp::ext(&name).to_string();
            name = format!("{}-{}{ext}", &name[..name.len() - ext.len()], &hash[..8]);
        }
        if !self.files.contains_key(&name) {
            self.files.insert(name.clone(), hash);
            let mut f = PlannedFile::new(
                FileKind::Public,
                "",
                format!("public/{PUBLIC_FONT_DIR}/{name}"),
            )
            .with_content(data);
            f.rewrites.push("copied font file for @font-face".into());
            self.pending.push(f);
        }
        format!("/{PUBLIC_FONT_DIR}/{name}")
    }
}

fn within_root(root: &str, p: &str) -> bool {
    let lexical = fp::rel(root, p).is_ok_and(|r| r != ".." && !r.starts_with("../"));
    if !lexical {
        return false;
    }
    match (std::fs::canonicalize(root), std::fs::canonicalize(p)) {
        (Ok(r), Ok(c)) => c.starts_with(r),
        _ => true,
    }
}

/// A file of the installed geist package, in the project's node_modules or
/// a parent's.
fn find_geist_font(root: &str, rel: &str) -> String {
    let mut dir = root.to_string();
    for _ in 0..5 {
        let cand = fp::join(&[&dir, "node_modules", "geist", rel]);
        if super::util::file_exists(&cand) {
            return cand;
        }
        let parent = fp::dir(&dir);
        if parent == dir {
            break;
        }
        dir = parent;
    }
    String::new()
}

/// Reads the options object passed to localFont().
fn parse_local_font_call(arg: &str) -> Result<LocalFontSpec, String> {
    let Lit::Obj(obj) = LitParser::new(arg).value()? else {
        return Err("the argument is not an object literal".into());
    };
    let str_of = |k: &str| match obj.get(k) {
        Some(Lit::Str(s)) => s.clone(),
        Some(Lit::Num(n)) => format_num(*n),
        _ => String::new(),
    };
    let mut spec = LocalFontSpec {
        weight: str_of("weight"),
        style: str_of("style"),
        variable: str_of("variable"),
        display: str_of("display"),
        ..Default::default()
    };
    if let Some(Lit::Bool(false)) = obj.get("preload") {
        spec.no_preload = true;
    }
    match obj.get("src") {
        Some(Lit::Str(s)) => {
            spec.faces = vec![FontFace {
                file: s.clone(),
                ..Default::default()
            }]
        }
        Some(Lit::Arr(items)) => {
            for it in items {
                let Lit::Obj(m) = it else {
                    return Err("src entries must be { path, weight, style } objects".into());
                };
                let file = match m.get("path") {
                    Some(Lit::Str(s)) if !s.is_empty() => s.clone(),
                    _ => return Err("src entry has no path".into()),
                };
                let weight = match m.get("weight") {
                    Some(Lit::Str(s)) => s.clone(),
                    Some(Lit::Num(n)) => format_num(*n),
                    _ => String::new(),
                };
                let style = match m.get("style") {
                    Some(Lit::Str(s)) => s.clone(),
                    _ => String::new(),
                };
                spec.faces.push(FontFace {
                    file,
                    weight,
                    style,
                });
            }
        }
        _ => {
            return Err(
                "src must be a string or an array of { path, weight, style } literals".into(),
            );
        }
    }
    if let Some(Lit::Arr(fb)) = obj.get("fallback") {
        for x in fb {
            match x {
                Lit::Str(s) => spec.fallback.push(s.clone()),
                _ => return Err("fallback must list strings".into()),
            }
        }
    }
    if let Some(Lit::Arr(ds)) = obj.get("declarations") {
        for x in ds {
            let Lit::Obj(m) = x else {
                return Err("declarations must be { prop, value } objects".into());
            };
            let get = |k: &str| match m.get(k) {
                Some(Lit::Str(s)) => s.clone(),
                _ => String::new(),
            };
            spec.declaration.push((get("prop"), get("value")));
        }
    }
    Ok(spec)
}
