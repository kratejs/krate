//! Markdown in the build: the settings, highlighter, images and URLs every
//! Markdown document of a site is rendered with (content entries, Markdown
//! and MDX pages, docs pages), and `.md`/`.mdx` files as page modules.
//!
//! A relative image in a document (`![x](./diagram.png)`) goes through the
//! `<Image>` pipeline: optimized variants in a `<picture>` when it is a
//! raster image, else the file published at a content-hashed
//! `/assets/<name>-<hash>.<ext>` URL. Both are recorded with the image's
//! digest, so a cached page that shows it is rebuilt when it changes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use krate_highlight::{Registry, Theme};
use krate_markdown::{Config, Document, Host};

use crate::images::Images;

/// What every Markdown document of a build is rendered with (`Send +
/// Sync`).
#[derive(Debug)]
pub struct MarkdownEnv {
    pub config: Config,
    pub theme: Theme,
    /// Theme names chroma does not know (reported once).
    pub unknown_themes: Vec<String>,
    pub highlighter: Arc<Registry>,
    pub root: PathBuf,
    pub base_path: String,
    images: Option<Arc<Images>>,
    /// Local files published as they are: URL path to source.
    assets: Mutex<BTreeMap<String, PathBuf>>,
    /// Files each Markdown page module read besides itself (images).
    module_inputs: Mutex<BTreeMap<PathBuf, Vec<PathBuf>>>,
    source_locations: bool,
}

impl MarkdownEnv {
    pub fn new(
        cfg: &krate_config::Config,
        root: &Path,
        highlighter: Arc<Registry>,
        images: Option<Arc<Images>>,
    ) -> Self {
        let md = &cfg.markdown;
        let config = Config {
            gfm: md.gfm,
            heading_anchors: md.heading_anchors,
            admonitions: md.admonitions,
            code_highlight: md.code_highlight,
            math: md.math,
            mermaid: md.mermaid,
        };
        let (theme, unknown_themes) =
            highlighter.resolve_theme(&md.code_theme, &md.code_theme_dark);
        MarkdownEnv {
            config,
            theme,
            unknown_themes,
            highlighter,
            root: root.to_path_buf(),
            base_path: crate::site::base_url_path(cfg),
            images,
            assets: Mutex::default(),
            module_inputs: Mutex::default(),
            source_locations: false,
        }
    }

    /// Whether the blocks of Markdown pages name their line in the file
    /// (see [`krate_frontend::jsxsrc`]).
    pub fn with_source_locations(mut self, on: bool) -> Self {
        self.source_locations = on;
        self
    }

    /// The host for a document at `file`.
    pub fn host<'e>(&'e self, file: &'e Path) -> DocHost<'e> {
        DocHost {
            env: self,
            dir: file.parent().map(Path::to_path_buf).unwrap_or_default(),
            inputs: Mutex::default(),
        }
    }

    /// Compiles a document.
    pub fn compile(&self, file: &Path, src: &str) -> (Document, Vec<PathBuf>) {
        self.compile_in(file, src, None)
    }

    fn compile_in(
        &self,
        file: &Path,
        src: &str,
        located: Option<&str>,
    ) -> (Document, Vec<PathBuf>) {
        let host = self.host(file);
        let mdx = file.extension().is_some_and(|e| e == "mdx");
        let doc = krate_markdown::compile_located(src, &self.config, &host, mdx, located);
        let inputs = host.inputs.into_inner().unwrap_or_default();
        (doc, inputs)
    }

    /// A document's static HTML.
    pub fn html(&self, file: &Path, doc: &Document) -> String {
        doc.html(&self.config, &self.host(file))
    }

    /// The page module (TSX) of a `.md`/`.mdx` file.
    pub fn page_module(
        &self,
        file: &Path,
        src: &str,
    ) -> Result<String, Vec<krate_diag::Diagnostic>> {
        let located = self
            .source_locations
            .then(|| krate_frontend::jsxsrc::rel_path(&self.root, file))
            .flatten();
        let (doc, inputs) = self.compile_in(file, src, located.as_deref());
        let mut read = self.module_inputs.lock().expect("module inputs");
        if inputs.is_empty() {
            read.remove(file);
        } else {
            read.insert(file.to_path_buf(), inputs);
        }
        drop(read);
        let errors = doc_diagnostics(&self.root, file, &doc);
        if errors
            .iter()
            .any(|d| d.severity == krate_diag::Severity::Error)
        {
            return Err(errors);
        }
        Ok(krate_markdown::page_module(
            &doc,
            &self.config,
            &self.host(file),
        ))
    }

    /// Files a Markdown page module read besides itself (local images).
    pub fn module_inputs(&self, file: &Path) -> Vec<PathBuf> {
        self.module_inputs
            .lock()
            .expect("module inputs")
            .get(file)
            .cloned()
            .unwrap_or_default()
    }

    /// The stylesheet of the code theme.
    pub fn theme_css(&self) -> String {
        self.highlighter.theme_css(&self.theme)
    }

    /// The local files to publish as they are (URL path, source).
    pub fn assets(&self) -> BTreeMap<String, PathBuf> {
        self.assets.lock().expect("assets").clone()
    }
}

/// A document's diagnostics as build diagnostics, at their file positions.
pub fn doc_diagnostics(root: &Path, file: &Path, doc: &Document) -> Vec<krate_diag::Diagnostic> {
    let rel = file
        .strip_prefix(root)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/");
    doc.diagnostics
        .iter()
        .map(|d| {
            let diag = krate_diag::Diagnostic::error(d.message.clone())
                .with_span(rel.clone(), d.line as i64, d.col as i64)
                .with_hint(d.hint.clone());
            if d.warning {
                diag.with_severity(krate_diag::Severity::Warning)
            } else {
                diag
            }
        })
        .collect()
}

/// The [`Host`] of one document: highlighting, local images relative to
/// its directory, and the base path on root-relative links.
pub struct DocHost<'e> {
    env: &'e MarkdownEnv,
    dir: PathBuf,
    /// Files the document read (local images).
    inputs: Mutex<Vec<PathBuf>>,
}

impl Host for DocHost<'_> {
    fn highlight(&self, code: &str, lang: &str, lines: &str) -> Option<String> {
        Some(
            self.env
                .highlighter
                .highlight(code, lang, lines, !lines.is_empty()),
        )
    }

    fn image(&self, dest: &str, alt: &str, title: &str) -> Option<String> {
        let rel = relative_image(dest)?;
        let abs = normalize(&self.dir.join(&rel.0));
        if !abs.starts_with(&self.env.root) {
            return None;
        }
        self.inputs.lock().expect("inputs").push(abs.clone());
        if !abs.is_file() {
            return None;
        }
        if let Some(images) = &self.env.images
            && let Ok(Some(html)) = images.render_local(&abs, alt, title)
        {
            return Some(html);
        }
        let bytes = std::fs::read(&abs).ok()?;
        let url = asset_url(&abs, &bytes);
        self.env
            .assets
            .lock()
            .expect("assets")
            .insert(url.clone(), abs);
        let mut html = format!(
            "<img src=\"{}{}{}\" alt=\"{}\"",
            self.env.base_path,
            url,
            krate_markdown::escape::attr(&rel.1),
            krate_markdown::escape::attr(alt)
        );
        if !title.is_empty() {
            html.push_str(&format!(
                " title=\"{}\"",
                krate_markdown::escape::attr(title)
            ));
        }
        html.push('>');
        Some(html)
    }

    fn url(&self, dest: &str) -> Option<String> {
        let base = &self.env.base_path;
        if base.is_empty() || !dest.starts_with('/') || dest.starts_with("//") {
            return None;
        }
        if dest == base || dest.starts_with(&format!("{base}/")) {
            return None;
        }
        Some(format!("{base}{dest}"))
    }
}

/// A relative image destination: the file path and the `?query#hash`
/// suffix.
fn relative_image(dest: &str) -> Option<(String, String)> {
    let d = dest.trim();
    if d.is_empty() || d.starts_with(['/', '#', '?']) {
        return None;
    }
    if let Some(i) = d.find(':') {
        let scheme = &d[..i];
        if scheme
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        {
            return None;
        }
    }
    let (path, suffix) = match d.find(['?', '#']) {
        Some(i) => (&d[..i], &d[i..]),
        None => (d, ""),
    };
    if path.is_empty() {
        return None;
    }
    Some((percent_decode(path), suffix.to_owned()))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `a/./b/../c` as `a/c`, without touching the file system.
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// `/assets/<name>-<hash8>.<ext>` for a published local file.
pub fn asset_url(path: &Path, bytes: &[u8]) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut name: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if name.is_empty() {
        name = "image".into();
    }
    let hash = blake3::hash(bytes).to_hex();
    format!("/assets/{name}-{}{ext}", &hash[..8])
}

/// Markdown files as page modules for the bundler.
#[derive(Debug)]
pub struct MarkdownModules(pub Arc<MarkdownEnv>);

impl krate_bundler::ModuleSource for MarkdownModules {
    fn load(&self, path: &str) -> Option<Result<String, Vec<krate_diag::Diagnostic>>> {
        if !(path.ends_with(".md") || path.ends_with(".mdx")) {
            return None;
        }
        let src = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                return Some(Err(vec![krate_diag::Diagnostic::error(format!(
                    "cannot read {path}: {e}"
                ))]));
            }
        };
        Some(self.0.page_module(Path::new(path), &src))
    }
}
