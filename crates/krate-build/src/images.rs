//! `<Image>`: responsive variants, `<picture>` markup and blur
//! placeholders.
//!
//! An `<Image>` whose source is a raster file of the public directory
//! becomes a `<picture>` with a `<source>` per modern format (AVIF and
//! WebP when configured and smaller than the fallback at every width), the
//! original format as the fallback set, and an `<img>` sized for layout
//! stability, with a tiny blurred placeholder painted behind it until the
//! image loads. An image with a requested width gets 1x and 2x variants;
//! one without, a variant per breakpoint below its own width and the full
//! size. Vector and animated sources, and remote URLs, are passed through.
//!
//! Processing is content addressed: a source is identified by the hash of
//! its bytes and the options that shape its variants. Each one is decoded,
//! resized (SIMD, Catmull-Rom) and encoded once per build, on the first
//! page worker that needs it while others wait, and the encoded files and
//! a record of the result are kept in `.krate/cache/images`, so a rebuild
//! reads the record and copies the files without decoding anything.
//! Output URLs are `/_krate/images/<hash>_q<quality>_<width>.<ext>`.
//!
//! Codecs: PNG, JPEG, GIF and the WebP decoder are the pure-Rust ones of
//! the `image` crate; AVIF is ravif (rav1e, pure Rust, no assembly); lossy
//! WebP is libwebp, compiled from source by `libwebp-sys` with the C
//! compiler the workspace already needs for QuickJS.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use image::{DynamicImage, ImageDecoder, ImageFormat, RgbaImage};
use krate_diag::{Diagnostic, escape};
use krate_ir::ir::{AttrValue, Builtin, Node, PropValue};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// The URL directory of variants.
pub const URL_PREFIX: &str = "/_krate/images";
/// Widths used when none are configured.
pub const DEFAULT_BREAKPOINTS: &[u32] = &[640, 768, 1024, 1280, 1536];
/// Width of the blur placeholder.
const PLACEHOLDER_WIDTH: u32 = 16;
/// Bumped when the variants of the same options change.
const PIPELINE_VERSION: u32 = 2;

/// An output format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Format {
    Avif,
    Webp,
    Png,
    Jpeg,
}

impl Format {
    pub fn mime(self) -> &'static str {
        match self {
            Format::Avif => "image/avif",
            Format::Webp => "image/webp",
            Format::Png => "image/png",
            Format::Jpeg => "image/jpeg",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Avif => "avif",
            Format::Webp => "webp",
            Format::Png => "png",
            Format::Jpeg => "jpg",
        }
    }
}

/// The options that shape every variant set.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Options {
    /// Encode quality, 1 to 100.
    pub quality: u32,
    pub breakpoints: Vec<u32>,
    pub avif: bool,
    pub webp: bool,
    /// The original format as the fallback set.
    pub original: bool,
    pub placeholder: bool,
    /// The default `sizes` for images without a requested width.
    pub sizes: String,
    /// No processing at all: `<img>` as written.
    pub unoptimized: bool,
}

impl Options {
    pub fn from_config(cfg: &krate_config::Config) -> Self {
        let c = &cfg.images;
        let formats: Vec<String> = c.formats.iter().map(|f| f.trim().to_lowercase()).collect();
        let has = |f: &str| formats.is_empty() && f != "avif" || formats.iter().any(|x| x == f);
        let mut breakpoints: Vec<u32> = c
            .breakpoints
            .iter()
            .filter_map(|&b| u32::try_from(b).ok().filter(|&b| b > 0))
            .collect();
        breakpoints.sort_unstable();
        breakpoints.dedup();
        if breakpoints.is_empty() {
            breakpoints = DEFAULT_BREAKPOINTS.to_vec();
        }
        Options {
            quality: u32::try_from(c.quality)
                .ok()
                .filter(|q| (1..=100).contains(q))
                .unwrap_or(82),
            breakpoints,
            // Without the encoder (the `avif` feature), AVIF is left out
            // and the build reports it (see [`Options::avif_unavailable`]).
            avif: has("avif") && cfg!(feature = "avif"),
            webp: has("webp"),
            original: has("original") || !(formats.iter().any(|x| x == "avif" || x == "webp")),
            placeholder: c.placeholder.unwrap_or(true),
            sizes: if c.sizes.is_empty() {
                "(max-width: 768px) 100vw, 50vw".into()
            } else {
                c.sizes.clone()
            },
            unoptimized: c.unoptimized,
        }
    }
}

impl Options {
    /// Whether the config asks for AVIF but this build has no encoder.
    pub fn avif_unavailable(cfg: &krate_config::Config) -> bool {
        !cfg!(feature = "avif")
            && cfg
                .images
                .formats
                .iter()
                .any(|f| f.trim().eq_ignore_ascii_case("avif"))
    }
}

impl Default for Options {
    fn default() -> Self {
        Options {
            quality: 82,
            breakpoints: DEFAULT_BREAKPOINTS.to_vec(),
            avif: false,
            webp: true,
            original: true,
            placeholder: true,
            sizes: "(max-width: 768px) 100vw, 50vw".into(),
            unoptimized: false,
        }
    }
}

/// What the image stage did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Distinct sources processed.
    pub sources: usize,
    /// Variant files published.
    pub variants: usize,
    /// Sources whose variants came from the cache.
    pub cache_hits: usize,
}

/// One variant file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Variant {
    pub width: u32,
    pub height: u32,
    /// The file name under `_krate/images`.
    pub file: String,
    pub bytes: u64,
}

/// The variants of one format.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariantSet {
    pub format: Format,
    pub variants: Vec<Variant>,
}

/// A processed source: what every `<Image>` of it needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Processed {
    pub version: u32,
    pub width: u32,
    pub height: u32,
    /// Modern formats first, the fallback last.
    pub sets: Vec<VariantSet>,
    /// `data:` URI, when placeholders are on.
    pub placeholder: Option<String>,
}

impl Processed {
    pub fn fallback(&self) -> Option<&VariantSet> {
        self.sets.last()
    }
}

/// A source of an `<Image>` and how to show it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Job {
    /// The canonical source path.
    path: PathBuf,
    /// The requested width and height (0 when not given).
    req: (u32, u32),
    quality: u32,
}

type Slot = Arc<OnceLock<Result<Arc<Processed>, String>>>;

/// The images of a build (`Send + Sync`, shared by the page workers).
#[derive(Debug)]
pub struct Images {
    root: PathBuf,
    public: PathBuf,
    cache: PathBuf,
    opts: Options,
    /// Allowed remote hosts.
    remote_hosts: Vec<String>,
    jobs: Mutex<BTreeMap<Job, Slot>>,
    /// The sources each page file showed (for cached pages).
    used_by: Mutex<BTreeMap<String, BTreeSet<Job>>>,
    hits: Mutex<BTreeSet<Job>>,
    /// Cache records read or written by this build.
    records: Mutex<BTreeSet<String>>,
    /// Cache size above which the least recently used entries go.
    cache_cap: u64,
    /// The base path the site is served under ("" or "/docs").
    base_path: String,
    /// The pool sources are resized and encoded on (see [`Images::process`]).
    pool: OnceLock<Result<rayon::ThreadPool, String>>,
    /// Threads of that pool: how many variants of one source are in memory
    /// at once.
    threads: usize,
    /// The largest source decoded.
    limits: SourceLimits,
    /// Imported files by URL: an `<Image src={imported}>` names one.
    imported: std::sync::OnceLock<krate_bundler::client::AssetIndex>,
    /// The variants being made, for a progress display.
    doing: Mutex<Option<Arc<krate_diag::progress::Node>>>,
}

/// The largest image a build decodes. Decoding allocates width x height x
/// 4 bytes (and more for 16-bit sources) before anything is resized, so an
/// oversized or hostile file would otherwise decide the build's memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceLimits {
    /// Per side, in pixels.
    pub max_side: u32,
    /// Bytes the decoder may allocate.
    pub max_alloc: u64,
}

impl Default for SourceLimits {
    fn default() -> Self {
        SourceLimits {
            max_side: 16_384,
            max_alloc: 512 << 20,
        }
    }
}

impl Images {
    pub fn new(root: &Path, public: &Path, cfg: &krate_config::Config) -> Self {
        let mut images = Self::with_options(root, public, Options::from_config(cfg));
        images.base_path = crate::site::base_url_path(cfg);
        images.with_remote_hosts(
            cfg.images
                .remote_patterns
                .iter()
                .map(|p| p.hostname.clone())
                .collect(),
        )
    }

    pub fn with_options(root: &Path, public: &Path, opts: Options) -> Self {
        Images {
            root: root.to_path_buf(),
            public: public.to_path_buf(),
            cache: root.join(".krate/cache/images"),
            opts,
            remote_hosts: Vec::new(),
            jobs: Mutex::default(),
            used_by: Mutex::default(),
            hits: Mutex::default(),
            records: Mutex::default(),
            cache_cap: 2 << 30,
            base_path: String::new(),
            pool: OnceLock::new(),
            // One resized copy per thread is alive at a time; eight keep the
            // largest sources (512 MB decode limit) well inside a few GB.
            threads: std::thread::available_parallelism()
                .map_or(2, |n| n.get())
                .min(8),
            limits: SourceLimits::default(),
            imported: std::sync::OnceLock::new(),
            doing: Mutex::default(),
        }
    }

    /// Resizes and encodes on `threads` threads (at least 1).
    pub fn with_threads(mut self, threads: usize) -> Self {
        self.threads = threads.max(1);
        self
    }

    /// Sets the image cache's size cap in bytes (2 GiB by default).
    pub fn with_cache_cap(mut self, bytes: u64) -> Self {
        self.cache_cap = bytes;
        self
    }

    /// Sets the largest source decoded.
    pub fn with_limits(mut self, limits: SourceLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Runs `f` on the image pool from a plain thread. The page worker that
    /// calls this blocks on the thread's join, which never runs other
    /// rayon jobs, so a page job stolen while a source is processed cannot
    /// re-enter the source's `OnceLock` on the same thread (a deadlock),
    /// and the pool bounds how many variants are in memory at once.
    fn on_pool<T: Send>(&self, f: impl FnOnce() -> Result<T, String> + Send) -> Result<T, String> {
        let pool = self
            .pool
            .get_or_init(|| {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(self.threads)
                    .thread_name(|i| format!("krate-images-{i}"))
                    .build()
                    .map_err(|e| format!("image threads: {e}"))
            })
            .as_ref()
            .map_err(Clone::clone)?;
        std::thread::scope(|s| {
            s.spawn(|| pool.install(f))
                .join()
                .unwrap_or_else(|_| Err("image processing panicked".into()))
        })
    }

    fn with_remote_hosts(mut self, hosts: Vec<String>) -> Self {
        self.remote_hosts = hosts;
        self
    }

    /// The markup of an `<Image>`, or None to keep its plain `<img>`.
    pub fn render(&self, tag: &Builtin<'_>, file: &str) -> Result<Option<String>, Box<Diagnostic>> {
        let krate_ir::ir::BuiltinData::Image {
            src,
            width,
            height,
            priority,
        } = tag.data
        else {
            return Ok(None);
        };
        let (at_file, line, col) = tag_position(&self.root, tag, file);
        let at = |msg: String, hint: &str| {
            Box::new(
                Diagnostic::error(msg)
                    .with_code("KR8801")
                    .with_span(at_file.clone(), line, col)
                    .with_hint(hint.to_owned()),
            )
        };
        let Some(img) = tag.render.iter().find_map(|n| match n {
            Node::Element(e) if e.tag == "img" => Some(*e),
            _ => None,
        }) else {
            return Ok(None);
        };
        let mut attrs: Vec<(String, String)> = Vec::new();
        for a in img.attrs {
            match a.value {
                AttrValue::Static(v) => attrs.push((a.name.to_owned(), v.to_owned())),
                // A value that changes in the browser stays the browser's.
                AttrValue::Dynamic(_) => return Ok(None),
            }
        }
        if !img.spreads.is_empty() || !img.bindings.is_empty() {
            return Ok(None);
        }
        let Some(src) = src else {
            return Err(Box::new((*at(
                "<Image> src is not known at build time".into(),
                "use a string literal, a const initialised with one, or an imported image; for a src known only in the browser render a plain <img>",
            )).with_code("KR8803")));
        };
        let req_w = width
            .and_then(|w| w.trim().parse::<f64>().ok())
            .map_or(0, |w| w as u32);
        let req_h = height
            .and_then(|h| h.trim().parse::<f64>().ok())
            .map_or(0, |h| h as u32);
        let quality = prop_number(tag, "quality").map_or(self.opts.quality, |q| q.clamp(1, 100));
        let placeholder = match prop_string(tag, "placeholder").as_deref() {
            Some("empty") => false,
            Some(_) => true,
            None => self.opts.placeholder,
        };
        let remote = src.starts_with("http://") || src.starts_with("https://");
        let processed = if remote {
            let host = src
                .split("://")
                .nth(1)
                .and_then(|r| r.split(['/', '?', '#', ':']).next())
                .unwrap_or("");
            if !self.remote_hosts.iter().any(|h| host_matches(h, host)) {
                return Err(at(
                    format!("<Image> remote src {src:?} is not allowed"),
                    &format!(
                        "add {host:?} to images.remotePatterns in krate.config.ts, or download the file into the public directory"
                    ),
                ));
            }
            None
        } else if self.opts.unoptimized || is_passthrough(src) {
            None
        } else {
            let path = self.resolve(src).map_err(|m| {
                at(
                    m,
                    "check the path: a src starting with / is relative to the public directory",
                )
            })?;
            let job = Job {
                path,
                req: (req_w, req_h),
                quality,
            };
            self.used_by
                .lock()
                .expect("image uses")
                .entry(file.to_owned())
                .or_default()
                .insert(job.clone());
            match self.process(&job) {
                Ok(Some(p)) => Some(p),
                Ok(None) => None,
                Err(e) => {
                    return Err(at(
                        format!("<Image> {src:?} cannot be processed: {e}"),
                        "use a PNG, JPEG, GIF, WebP or SVG file",
                    ));
                }
            }
        };

        // Display size: the request, else the intrinsic size.
        let (disp_w, disp_h) = match &processed {
            Some(p) => display_dims(p.width, p.height, req_w, req_h),
            None => (req_w, req_h),
        };
        let auto_sizes = req_w > 0 || req_h > 0;
        let sizes = attrs
            .iter()
            .find(|(k, _)| k == "sizes")
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| {
                if auto_sizes && disp_w > 0 {
                    format!("(max-width: {disp_w}px) 100vw, {disp_w}px")
                } else {
                    self.opts.sizes.clone()
                }
            });
        let user_style = attrs
            .iter()
            .find(|(k, _)| k == "style")
            .map(|(_, v)| v.clone());
        let class = attrs
            .iter()
            .find(|(k, _)| k == "class")
            .map(|(_, v)| v.clone());
        let user_loading = attrs
            .iter()
            .find(|(k, _)| k == "loading")
            .map(|(_, v)| v.clone());
        let mut img_attrs: Vec<(String, String)> = Vec::new();
        let url = if remote {
            src.to_owned()
        } else {
            format!("{}/{}", self.base_path, src.trim_start_matches('/'))
        };
        img_attrs.push(("src".into(), url));
        img_attrs.push((
            "alt".into(),
            attrs
                .iter()
                .find(|(k, _)| k == "alt")
                .map(|(_, v)| v.clone())
                .unwrap_or_default(),
        ));
        let loading = if priority {
            "eager".to_owned()
        } else {
            user_loading.unwrap_or_else(|| "lazy".into())
        };
        img_attrs.push(("loading".into(), loading));
        img_attrs.push(("decoding".into(), "async".into()));
        if disp_w > 0 {
            img_attrs.push(("width".into(), disp_w.to_string()));
        }
        if disp_h > 0 {
            img_attrs.push(("height".into(), disp_h.to_string()));
        }
        let mut decls: Vec<String> = Vec::new();
        if let Some(p) = &processed
            && disp_w > 0
            && disp_h > 0
        {
            decls.push("max-width:100%".into());
            decls.push("height:auto".into());
            decls.push(format!("aspect-ratio:{disp_w}/{disp_h}"));
            if req_w > 0 && req_h > 0 {
                decls.push("object-fit:cover".into());
            }
            if placeholder && let Some(ph) = &p.placeholder {
                decls.push(format!("background-image:url({ph})"));
                decls.push("background-size:cover".into());
                decls.push("background-position:center".into());
            }
        }
        let style = match (decls.is_empty(), user_style) {
            (true, None) => None,
            (true, Some(u)) => Some(u),
            (false, None) => Some(decls.join(";")),
            (false, Some(u)) => Some(format!(
                "{};{}",
                decls.join(";"),
                u.trim_start_matches([';', ' '])
            )),
        };
        if let Some(s) = style {
            img_attrs.push(("style".into(), s));
        }
        if priority {
            img_attrs.push(("fetchpriority".into(), "high".into()));
        }
        if let Some(c) = &class {
            img_attrs.push(("class".into(), c.clone()));
        }
        let Some(p) = processed else {
            // Passthrough: the plain <img> with sizing.
            for (k, v) in &attrs {
                if !img_attrs.iter().any(|(n, _)| n == k) && !is_managed(k) {
                    img_attrs.push((k.clone(), v.clone()));
                }
            }
            let mut out = String::from("<img");
            push_attrs(&mut out, &img_attrs);
            out.push_str("/>");
            return Ok(Some(out));
        };
        let srcset = |set: &VariantSet| srcset(&self.base_path, set);
        let fallback = p.fallback().map(srcset).unwrap_or_default();
        if !fallback.is_empty() {
            img_attrs.push(("srcset".into(), fallback.clone()));
            img_attrs.push(("sizes".into(), sizes.clone()));
        }
        for (k, v) in &attrs {
            if !img_attrs.iter().any(|(n, _)| n == k) && !is_managed(k) {
                img_attrs.push((k.clone(), v.clone()));
            }
        }
        let mut out = String::from("<picture");
        if let Some(c) = &class {
            push_attrs(&mut out, &[("class".into(), c.clone())]);
        }
        out.push('>');
        for set in &p.sets {
            let _ = write!(
                out,
                "<source type=\"{}\" srcset=\"{}\" sizes=\"{}\"/>",
                set.format.mime(),
                escape::html_attr(&srcset(set)),
                escape::html_attr(&sizes)
            );
        }
        out.push_str("<img");
        push_attrs(&mut out, &img_attrs);
        out.push_str("/></picture>");
        Ok(Some(out))
    }

    /// The markup of a Markdown image whose file is local (beside the
    /// document): a `<picture>` of variants, as for `<Image>`. None when
    /// the file is not a raster image the pipeline resizes (the caller
    /// publishes it as it is).
    pub fn render_local(
        &self,
        path: &Path,
        alt: &str,
        title: &str,
    ) -> Result<Option<String>, String> {
        if self.opts.unoptimized || is_passthrough(&path.to_string_lossy()) {
            return Ok(None);
        }
        let path = krate_diag::paths::canonicalize(path).map_err(|e| e.to_string())?;
        let Some(p) = self.process(&Job {
            path,
            req: (0, 0),
            quality: self.opts.quality,
        })?
        else {
            return Ok(None);
        };
        let Some(fallback) = p.fallback() else {
            return Ok(None);
        };
        let Some(largest) = fallback.variants.iter().max_by_key(|v| v.width) else {
            return Ok(None);
        };
        let (w, h) = (p.width, p.height);
        let srcset = |set: &VariantSet| srcset(&self.base_path, set);
        let sizes = self.opts.sizes.clone();
        let mut style = vec![
            "max-width:100%".to_owned(),
            "height:auto".to_owned(),
            format!("aspect-ratio:{w}/{h}"),
        ];
        if self.opts.placeholder
            && let Some(ph) = &p.placeholder
        {
            style.push(format!("background-image:url({ph})"));
            style.push("background-size:cover".into());
            style.push("background-position:center".into());
        }
        let mut img: Vec<(String, String)> = vec![
            (
                "src".into(),
                format!("{}/_krate/images/{}", self.base_path, largest.file),
            ),
            ("alt".into(), alt.to_owned()),
            ("loading".into(), "lazy".into()),
            ("decoding".into(), "async".into()),
            ("width".into(), w.to_string()),
            ("height".into(), h.to_string()),
            ("style".into(), style.join(";")),
            ("srcset".into(), srcset(fallback)),
            ("sizes".into(), sizes.clone()),
        ];
        if !title.is_empty() {
            img.push(("title".into(), title.to_owned()));
        }
        let mut out = String::from("<picture>");
        for set in &p.sets {
            let _ = write!(
                out,
                "<source type=\"{}\" srcset=\"{}\" sizes=\"{}\"/>",
                set.format.mime(),
                escape::html_attr(&srcset(set)),
                escape::html_attr(&sizes)
            );
        }
        out.push_str("<img");
        push_attrs(&mut out, &img);
        out.push_str("/></picture>");
        Ok(Some(out))
    }

    /// The sources a page file showed in this build.
    pub fn jobs_of(&self, file: &str) -> Vec<Job> {
        self.used_by
            .lock()
            .expect("image uses")
            .get(file)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Processes the sources of a page that comes from the cache, so its
    /// variants are published (from the variant cache: nothing is
    /// decoded).
    pub fn replay(&self, file: &str, jobs: &[Job]) {
        for job in jobs {
            self.used_by
                .lock()
                .expect("image uses")
                .entry(file.to_owned())
                .or_default()
                .insert(job.clone());
            let _ = self.process(job);
        }
    }

    /// A job's source file.
    pub fn job_path(job: &Job) -> &Path {
        &job.path
    }

    /// Shares the index of imported files with the build's compiler.
    pub fn set_imported(&self, index: krate_bundler::client::AssetIndex) {
        let _ = self.imported.set(index);
    }

    /// The file of a public-directory URL, inside the public directory
    /// (or the imported file the URL names).
    fn resolve(&self, src: &str) -> Result<PathBuf, String> {
        // A URL already under the base path names the same file.
        let src = if self.base_path.is_empty() {
            src
        } else {
            src.strip_prefix(self.base_path.as_str())
                .filter(|r| r.starts_with('/'))
                .unwrap_or(src)
        };
        // An imported image: its URL names the source file.
        if let Some(index) = self.imported.get()
            && let Some(file) = index
                .lock()
                .expect("asset index")
                .get(src.split(['?', '#']).next().unwrap_or(""))
        {
            return krate_diag::paths::canonicalize(file)
                .map_err(|e| format!("<Image> {src:?}: {e}"));
        }
        let rel = src
            .split(['?', '#'])
            .next()
            .unwrap_or("")
            .trim_start_matches('/');
        let rel = percent_decode(rel);
        let path = self.public.join(&rel);
        let real = krate_diag::paths::canonicalize(&path).map_err(|_| {
            format!(
                "<Image> source {src:?} was not found (looked for {})",
                path.strip_prefix(&self.root).unwrap_or(&path).display()
            )
        })?;
        let public =
            krate_diag::paths::canonicalize(&self.public).unwrap_or_else(|_| self.public.clone());
        if !real.starts_with(&public) {
            return Err(format!("<Image> src {src:?} resolves outside public/"));
        }
        Ok(real)
    }

    /// Processes a source file as an `<Image>` with that requested size
    /// and quality would (0 for none), for tools and tests.
    pub fn process_file(
        &self,
        path: &Path,
        req_w: u32,
        req_h: u32,
        quality: u32,
    ) -> Result<Option<Arc<Processed>>, String> {
        let path = krate_diag::paths::canonicalize(path).map_err(|e| e.to_string())?;
        self.process(&Job {
            path,
            req: (req_w, req_h),
            quality,
        })
    }

    /// The directory variants are cached in.
    pub fn cache_dir(&self) -> &Path {
        &self.cache
    }

    /// Processes a source once per build; None for an animated GIF (served
    /// as is).
    fn process(&self, job: &Job) -> Result<Option<Arc<Processed>>, String> {
        let slot = self
            .jobs
            .lock()
            .expect("image jobs")
            .entry(job.clone())
            .or_default()
            .clone();
        let r = slot.get_or_init(|| self.on_pool(|| self.process_uncached(job).map(Arc::new)));
        match r {
            Ok(p) if p.sets.is_empty() => Ok(None),
            Ok(p) => Ok(Some(p.clone())),
            Err(e) => Err(e.clone()),
        }
    }

    fn options_key(&self, job: &Job) -> String {
        let mut h = blake3::Hasher::new();
        let o = &self.opts;
        let _ = write!(
            Hasher(&mut h),
            "v{PIPELINE_VERSION},{}x{},q{},{:?},a{}w{}o{}p{}",
            job.req.0,
            job.req.1,
            job.quality,
            o.breakpoints,
            o.avif,
            o.webp,
            o.original,
            o.placeholder
        );
        h.finalize().to_hex()[..8].to_owned()
    }

    fn process_uncached(&self, job: &Job) -> Result<Processed, String> {
        let bytes = std::fs::read(&job.path).map_err(|e| e.to_string())?;
        let key = blake3::hash(&bytes).to_hex()[..16].to_owned();
        let record_name = format!("{key}_{}.json", self.options_key(job));
        self.records
            .lock()
            .expect("image records")
            .insert(record_name.clone());
        let record = self.cache.join(&record_name);
        if let Some(p) = std::fs::read(&record)
            .ok()
            .and_then(|b| serde_json::from_slice::<Processed>(&b).ok())
            .filter(|p| p.version == PIPELINE_VERSION)
            .filter(|p| {
                p.sets
                    .iter()
                    .flat_map(|s| &s.variants)
                    .all(|v| self.cache.join(&v.file).is_file())
            })
        {
            self.hits.lock().expect("image hits").insert(job.clone());
            return Ok(p);
        }
        let format = image::guess_format(&bytes).map_err(|e| e.to_string())?;
        if format == ImageFormat::Gif && is_animated_gif(&bytes) {
            return Ok(Processed {
                version: PIPELINE_VERSION,
                width: 0,
                height: 0,
                sets: Vec::new(),
                placeholder: None,
            });
        }
        let img = decode(&bytes, format, &self.limits)?;
        let (w, h) = (img.width(), img.height());
        let source_alpha = img.color().has_alpha();
        // One RGBA copy (none when the source decoded as RGBA), shared by
        // every width.
        let rgba = Arc::new(img.into_rgba8());
        let alpha = source_alpha && rgba.pixels().any(|p| p.0[3] < 255);
        let fallback = if alpha || matches!(format, ImageFormat::Png | ImageFormat::Gif) {
            Format::Png
        } else {
            Format::Jpeg
        };
        let widths = if job.req.0 > 0 || job.req.1 > 0 {
            let (dw, _) = display_dims(w, h, job.req.0, job.req.1);
            density_widths(dw, w)
        } else {
            breakpoint_widths(&self.opts.breakpoints, w)
        };
        let mut formats = Vec::new();
        if self.opts.avif {
            formats.push(Format::Avif);
        }
        if self.opts.webp {
            formats.push(Format::Webp);
        }
        if self.opts.original || formats.is_empty() {
            formats.push(fallback);
        }
        // Per width: resize from the shared source, encode every format,
        // drop the resized copy. At most one resized copy per pool thread
        // is alive at a time.
        let doing = self
            .doing
            .lock()
            .expect("image progress")
            .get_or_insert_with(|| Arc::new(krate_diag::progress::phase("images", Some(0))))
            .clone();
        doing.expect(widths.len());
        let file = job.path.file_name().unwrap_or_default();
        let per_width: Vec<Vec<(Format, Vec<u8>)>> = widths
            .par_iter()
            .map(|&vw| {
                let _item = doing.item(format_args!("{} {vw}w", file.display()));
                let vh = scaled_height(w, h, vw);
                let px = if vw == w && vh == h {
                    rgba.clone()
                } else {
                    Arc::new(resize(&rgba, vw, vh)?)
                };
                let q = width_quality(job.quality, vw);
                let full = vw == w && vh == h;
                formats
                    .iter()
                    .map(|&f| {
                        let mut out = encode(f, &px, q)?;
                        // A PNG source smaller than its re-encode is
                        // served as is.
                        if f == Format::Png
                            && full
                            && format == ImageFormat::Png
                            && bytes.len() < out.len()
                        {
                            out = bytes.clone();
                        }
                        Ok((f, out))
                    })
                    .collect::<Result<Vec<_>, String>>()
            })
            .collect::<Result<_, String>>()?;
        let resized: Vec<(u32, u32)> = widths
            .iter()
            .map(|&vw| (vw, scaled_height(w, h, vw)))
            .collect();
        let encoded: Vec<(Format, usize, Vec<u8>)> = per_width
            .into_iter()
            .enumerate()
            .flat_map(|(i, v)| v.into_iter().map(move |(f, b)| (f, i, b)))
            .collect();
        std::fs::create_dir_all(&self.cache).map_err(|e| e.to_string())?;
        let fallback_sizes: Vec<usize> = encoded
            .iter()
            .filter(|(f, _, _)| *f == fallback)
            .map(|(_, _, b)| b.len())
            .collect();
        let mut sets = Vec::new();
        for f in formats {
            let mine: Vec<&(Format, usize, Vec<u8>)> =
                encoded.iter().filter(|(x, _, _)| *x == f).collect();
            // A modern set that is not smaller at every width would cost
            // the visitor more than the fallback: leave it out.
            if f != fallback
                && self.opts.original
                && mine
                    .iter()
                    .zip(&fallback_sizes)
                    .any(|((_, _, b), &fb)| b.len() >= fb)
            {
                continue;
            }
            let mut variants = Vec::new();
            for (_, i, b) in mine {
                let (vw, vh) = &resized[*i];
                let file = format!("{key}_q{}_{vw}.{}", job.quality, f.extension());
                crate::precompress::write_atomic(&self.cache.join(&file), b)
                    .map_err(|e| e.to_string())?;
                variants.push(Variant {
                    width: *vw,
                    height: *vh,
                    file,
                    bytes: b.len() as u64,
                });
            }
            sets.push(VariantSet {
                format: f,
                variants,
            });
        }
        let placeholder = self
            .opts
            .placeholder
            .then(|| placeholder(&rgba, alpha))
            .transpose()?;
        let p = Processed {
            version: PIPELINE_VERSION,
            width: w,
            height: h,
            sets,
            placeholder,
        };
        if let Ok(text) = serde_json::to_vec(&p) {
            let _ = crate::precompress::write_atomic(&record, &text);
        }
        Ok(p)
    }

    /// Copies the variants the pages use into `<out>/_krate/images`.
    /// Copies the variants made so far that `out` does not have yet (the
    /// dev server publishes pages one at a time into one directory).
    pub fn write_new_variants(&self, out: &Path) -> io::Result<()> {
        let jobs = self.jobs.lock().expect("image jobs").clone();
        let dir = out.join("_krate/images");
        for slot in jobs.values() {
            if let Some(Ok(p)) = slot.get() {
                for v in p.sets.iter().flat_map(|s| &s.variants) {
                    let dest = dir.join(&v.file);
                    if !dest.is_file() {
                        std::fs::create_dir_all(&dir)?;
                        crate::precompress::write_atomic(
                            &dest,
                            &std::fs::read(self.cache.join(&v.file))?,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    pub fn write_variants(&self, out: &Path) -> io::Result<Report> {
        self.doing.lock().expect("image progress").take();
        let jobs = self.jobs.lock().expect("image jobs").clone();
        let mut files = BTreeSet::new();
        let mut sources = BTreeSet::new();
        for slot in jobs.values() {
            if let Some(Ok(p)) = slot.get() {
                for v in p.sets.iter().flat_map(|s| &s.variants) {
                    files.insert(v.file.clone());
                }
            }
        }
        for j in jobs.keys() {
            sources.insert(j.path.clone());
        }
        let dir = out.join("_krate/images");
        if !files.is_empty() {
            std::fs::create_dir_all(&dir)?;
            files.par_iter().try_for_each(|f| -> io::Result<()> {
                std::fs::copy(self.cache.join(f), dir.join(f)).map(|_| ())
            })?;
        }
        let mut used = files.clone();
        used.extend(self.records.lock().expect("image records").iter().cloned());
        // A cache that cannot be pruned only costs disk.
        let _ = prune_cache(&self.cache, &used, self.cache_cap);
        Ok(Report {
            sources: sources.len(),
            variants: files.len(),
            cache_hits: self.hits.lock().expect("image hits").len(),
        })
    }
}

/// Builds a cache entry may go unused before it is removed.
const CACHE_KEEP_BUILDS: u64 = 5;
/// The cache's record of when each entry was last used.
const USAGE_FILE: &str = "usage.json";

/// Removes image cache entries no build used in the last
/// [`CACHE_KEEP_BUILDS`] builds, then, while the cache is over `cap`
/// bytes, the least recently used ones. Entries of this build stay. The
/// caller holds the project's build lock.
fn prune_cache(cache: &Path, used: &BTreeSet<String>, cap: u64) -> io::Result<()> {
    #[derive(Default, Serialize, Deserialize)]
    struct Usage {
        build: u64,
        last: BTreeMap<String, u64>,
    }
    let usage_path = cache.join(USAGE_FILE);
    let mut usage: Usage = std::fs::read(&usage_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    usage.build += 1;
    let now = usage.build;
    let mut entries: Vec<(String, u64, u64)> = Vec::new();
    for e in std::fs::read_dir(cache)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if name == USAGE_FILE || !e.file_type()?.is_file() {
            continue;
        }
        let last = if used.contains(&name) {
            now
        } else {
            // An entry from before usage was recorded starts now.
            *usage.last.get(&name).unwrap_or(&now)
        };
        entries.push((name, last, e.metadata()?.len()));
    }
    entries.sort_by_key(|(name, last, _)| (*last, name.clone()));
    let mut total: u64 = entries.iter().map(|(_, _, n)| n).sum();
    let mut last = BTreeMap::new();
    for (name, at, size) in entries {
        let stale = now.saturating_sub(at) >= CACHE_KEEP_BUILDS;
        let over = total > cap && at < now;
        if stale || over {
            match std::fs::remove_file(cache.join(&name)) {
                Ok(()) => total -= size,
                Err(e) if e.kind() == io::ErrorKind::NotFound => total -= size,
                Err(_) => {
                    last.insert(name, at);
                }
            }
        } else {
            last.insert(name, at);
        }
    }
    usage.last = last;
    let text = serde_json::to_vec(&usage).map_err(io::Error::other)?;
    crate::precompress::write_atomic(&usage_path, &text)
}

/// `fmt::Write` into a BLAKE3 hasher.
struct Hasher<'h>(&'h mut blake3::Hasher);

impl std::fmt::Write for Hasher<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.update(s.as_bytes());
        Ok(())
    }
}

/// Attributes the `<picture>` markup sets itself.
fn is_managed(name: &str) -> bool {
    matches!(
        name,
        "src"
            | "alt"
            | "loading"
            | "decoding"
            | "width"
            | "height"
            | "style"
            | "fetchpriority"
            | "class"
            | "srcset"
            | "sizes"
    )
}

fn push_attrs(out: &mut String, attrs: &[(String, String)]) {
    for (k, v) in attrs {
        let _ = write!(out, " {k}=\"{}\"", escape::html_attr(v));
    }
}

fn srcset(base_path: &str, set: &VariantSet) -> String {
    set.variants
        .iter()
        .map(|v| format!("{base_path}{URL_PREFIX}/{} {}w", v.file, v.width))
        .collect::<Vec<_>>()
        .join(", ")
}

fn prop_static<'a>(tag: &Builtin<'a>, name: &str) -> Option<&'a str> {
    tag.props
        .iter()
        .rev()
        .find(|p| p.name == name)
        .and_then(|p| match p.value {
            PropValue::Static(s) => Some(s),
            _ => None,
        })
}

fn prop_number(tag: &Builtin<'_>, name: &str) -> Option<u32> {
    let s = prop_static(tag, name)?;
    let s = s.trim().trim_matches(['"', '\'']);
    s.parse::<f64>().ok().filter(|f| *f > 0.0).map(|f| f as u32)
}

fn prop_string(tag: &Builtin<'_>, name: &str) -> Option<String> {
    let s = prop_static(tag, name)?.trim();
    serde_json::from_str::<String>(s)
        .ok()
        .or_else(|| Some(s.trim_matches(['"', '\'']).to_owned()))
}

fn host_matches(pattern: &str, host: &str) -> bool {
    match pattern.strip_prefix("**.") {
        Some(suffix) => host == suffix || host.ends_with(&format!(".{suffix}")),
        None => match pattern.strip_prefix("*.") {
            Some(suffix) => host
                .strip_suffix(&format!(".{suffix}"))
                .is_some_and(|sub| !sub.contains('.')),
            None => pattern.eq_ignore_ascii_case(host),
        },
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) =
                u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16)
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

/// Formats served as they are: vectors and formats this stage does not
/// re-encode.
fn is_passthrough(src: &str) -> bool {
    let path = src.split(['?', '#']).next().unwrap_or("");
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "svg" | "svgz" | "avif" | "ico" | "cur" | "bmp" | "tif" | "tiff" | "heic" | "heif"
    )
}

fn is_animated_gif(bytes: &[u8]) -> bool {
    use image::AnimationDecoder;
    let Ok(d) = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)) else {
        return false;
    };
    d.into_frames().take(2).count() > 1
}

/// Decodes with the orientation a JPEG's EXIF data asks for applied, so
/// the variants (written without EXIF) show upright. A source over the
/// limits is refused before its pixels are allocated.
fn decode(
    bytes: &[u8],
    format: ImageFormat,
    limits: &SourceLimits,
) -> Result<DynamicImage, String> {
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    // The header is read without limits, to name the size; the pixels are
    // decoded with them.
    reader.no_limits();
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    let refuse = || {
        format!(
            "the image ({w}x{h}) is larger than the build processes (at most {} px per side and {} MiB decoded); resize it, or mark the <Image> unoptimized",
            limits.max_side,
            limits.max_alloc >> 20
        )
    };
    if w > limits.max_side || h > limits.max_side {
        return Err(refuse());
    }
    let mut l = image::Limits::default();
    l.max_image_width = Some(limits.max_side);
    l.max_image_height = Some(limits.max_side);
    l.max_alloc = Some(limits.max_alloc);
    decoder.set_limits(l).map_err(|_| refuse())?;
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| match e {
        image::ImageError::Limits(_) => refuse(),
        e => e.to_string(),
    })?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Ok(img)
}

/// `width` x `height` with a requested width or height (or both).
fn display_dims(w: u32, h: u32, req_w: u32, req_h: u32) -> (u32, u32) {
    match (req_w, req_h) {
        (0, 0) => (w, h),
        (rw, 0) => (rw, scaled_height(w, h, rw)),
        (0, rh) => (scaled_height(h, w, rh), rh),
        (rw, rh) => (rw, rh),
    }
}

fn scaled_height(w: u32, h: u32, to_w: u32) -> u32 {
    if w == 0 {
        return 0;
    }
    ((u64::from(to_w) * u64::from(h)) / u64::from(w)).max(1) as u32
}

/// 1x and 2x of the display width, capped at the source width.
fn density_widths(display: u32, orig: u32) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for w in [display.max(1), display.max(1) * 2] {
        let w = w.min(orig);
        if out.last() != Some(&w) {
            out.push(w);
        }
    }
    out
}

/// The breakpoints below the source width, and the source width.
fn breakpoint_widths(breakpoints: &[u32], orig: u32) -> Vec<u32> {
    let mut out: Vec<u32> = breakpoints.iter().copied().filter(|&b| b < orig).collect();
    if out.last() != Some(&orig) {
        out.push(orig);
    }
    out
}

/// Small variants are shown on small screens, where artifacts hide well.
fn width_quality(base: u32, width: u32) -> u32 {
    if width < 768 && base >= 58 {
        base - 8
    } else {
        base
    }
}

/// Catmull-Rom resampling with alpha premultiplied (SIMD where the CPU
/// has it).
fn resize(src: &RgbaImage, w: u32, h: u32) -> Result<RgbaImage, String> {
    use fast_image_resize::images::{Image, ImageRef};
    use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
    // Borrowed: the source is shared by every width, never copied.
    let from = ImageRef::new(src.width(), src.height(), src.as_raw(), PixelType::U8x4)
        .map_err(|e| e.to_string())?;
    let mut to = Image::new(w.max(1), h.max(1), PixelType::U8x4);
    Resizer::new()
        .resize(
            &from,
            &mut to,
            &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom)),
        )
        .map_err(|e| e.to_string())?;
    RgbaImage::from_raw(w.max(1), h.max(1), to.into_vec()).ok_or_else(|| "resize buffer".into())
}

fn encode(f: Format, img: &RgbaImage, quality: u32) -> Result<Vec<u8>, String> {
    let (w, h) = img.dimensions();
    let mut out = Vec::new();
    match f {
        Format::Jpeg => {
            let rgb = DynamicImage::ImageRgba8(img.clone()).to_rgb8();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality as u8)
                .encode_image(&rgb)
                .map_err(|e| e.to_string())?;
        }
        Format::Png => out = encode_png(img)?,
        Format::Webp => {
            let enc = webp::Encoder::from_rgba(img.as_raw(), w, h);
            out = enc
                .encode_simple(false, quality as f32)
                .map_err(|e| format!("webp: {e:?}"))?
                .to_vec();
        }
        #[cfg(feature = "avif")]
        Format::Avif => {
            use image::ImageEncoder;
            // AVIF at the same nominal quality looks better than JPEG;
            // speed 6 balances size and build time. One thread: ravif
            // derives its tile count from the thread count, which would
            // make the bytes depend on the pool size (images are already
            // encoded in parallel).
            image::codecs::avif::AvifEncoder::new_with_speed_quality(&mut out, 6, quality as u8)
                .with_num_threads(Some(1))
                .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
                .map_err(|e| e.to_string())?;
        }
        #[cfg(not(feature = "avif"))]
        Format::Avif => {
            let _ = (w, h, quality);
            return Err("this build of Krate has no AVIF encoder (the avif feature)".into());
        }
    }
    Ok(out)
}

/// PNG at the best compression; an opaque image of at most 256 colours is
/// written with a palette, which is lossless and much smaller for flat
/// graphics.
fn encode_png(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let (w, h) = img.dimensions();
    let mut out = Vec::new();
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut index: std::collections::HashMap<[u8; 3], u8> = std::collections::HashMap::new();
    let mut indices = Vec::with_capacity((w * h) as usize);
    let mut paletted = true;
    for p in img.pixels() {
        if p.0[3] != 255 {
            paletted = false;
            break;
        }
        let c = [p.0[0], p.0[1], p.0[2]];
        let i = match index.get(&c) {
            Some(&i) => i,
            None => {
                if palette.len() == 256 {
                    paletted = false;
                    break;
                }
                let i = palette.len() as u8;
                index.insert(c, i);
                palette.push(c);
                i
            }
        };
        indices.push(i);
    }
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        // zlib level 6 with each row's filter chosen by entropy: faster than
        // level 9 and smaller (photos shrink by about a tenth).
        enc.set_deflate_compression(png::DeflateCompression::Level(6));
        enc.set_filter(png::Filter::MinEntropy);
        if paletted {
            // Sorted palette: the output depends only on the pixels.
            let mut order: Vec<usize> = (0..palette.len()).collect();
            order.sort_by_key(|&i| palette[i]);
            let mut remap = vec![0u8; palette.len()];
            for (new, &old) in order.iter().enumerate() {
                remap[old] = new as u8;
            }
            let pal: Vec<u8> = order.iter().flat_map(|&i| palette[i]).collect();
            for i in &mut indices {
                *i = remap[*i as usize];
            }
            enc.set_color(png::ColorType::Indexed);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_palette(pal);
            let mut wr = enc.write_header().map_err(|e| e.to_string())?;
            wr.write_image_data(&indices).map_err(|e| e.to_string())?;
        } else {
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut wr = enc.write_header().map_err(|e| e.to_string())?;
            wr.write_image_data(img.as_raw())
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(out)
}

/// A 16 px wide, box-blurred copy as a `data:` URI: PNG for transparent
/// sources, otherwise whichever of PNG and JPEG is smaller.
fn placeholder(img: &RgbaImage, alpha: bool) -> Result<String, String> {
    let (w, h) = img.dimensions();
    let ph = scaled_height(w, h, PLACEHOLDER_WIDTH).max(1);
    let tiny = resize(img, PLACEHOLDER_WIDTH, ph)?;
    let blurred = box_blur(&tiny, 2);
    let png = encode_png(&blurred)?;
    let (mime, data) = if alpha {
        ("image/png", png)
    } else {
        let jpg = encode(Format::Jpeg, &blurred, 50)?;
        if jpg.len() < png.len() {
            ("image/jpeg", jpg)
        } else {
            ("image/png", png)
        }
    };
    use base64::Engine as _;
    Ok(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(data)
    ))
}

/// A separable box blur (edges average what is inside the image).
fn box_blur(img: &RgbaImage, r: i64) -> RgbaImage {
    let (w, h) = (i64::from(img.width()), i64::from(img.height()));
    let pass = |src: &RgbaImage, horizontal: bool| -> RgbaImage {
        let mut out = RgbaImage::new(src.width(), src.height());
        for y in 0..h {
            for x in 0..w {
                let mut sum = [0u32; 4];
                let mut n = 0u32;
                for d in -r..=r {
                    let (xx, yy) = if horizontal { (x + d, y) } else { (x, y + d) };
                    if xx < 0 || yy < 0 || xx >= w || yy >= h {
                        continue;
                    }
                    let p = src.get_pixel(xx as u32, yy as u32).0;
                    for c in 0..4 {
                        sum[c] += u32::from(p[c]);
                    }
                    n += 1;
                }
                let px = sum.map(|s| (s / n.max(1)) as u8);
                out.put_pixel(x as u32, y as u32, image::Rgba(px));
            }
        }
        out
    };
    pass(&pass(img, false), true)
}

/// Where a built-in tag is written: its module relative to the project
/// (else `fallback`), line and column.
pub(crate) fn tag_position(root: &Path, tag: &Builtin<'_>, fallback: &str) -> (String, i64, i64) {
    if tag.module.is_empty() || tag.line == 0 {
        return (fallback.to_owned(), 0, 0);
    }
    let file = Path::new(tag.module).strip_prefix(root).map_or_else(
        |_| tag.module.to_owned(),
        |r| r.to_string_lossy().replace('\\', "/"),
    );
    (file, tag.line as i64, tag.col as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths() {
        assert_eq!(density_widths(800, 1600), vec![800, 1600]);
        assert_eq!(density_widths(800, 1000), vec![800, 1000]);
        assert_eq!(density_widths(2000, 1000), vec![1000]);
        assert_eq!(
            breakpoint_widths(DEFAULT_BREAKPOINTS, 1000),
            vec![640, 768, 1000]
        );
        assert_eq!(breakpoint_widths(DEFAULT_BREAKPOINTS, 500), vec![500]);
        assert_eq!(display_dims(1600, 1000, 800, 0), (800, 500));
        assert_eq!(display_dims(1600, 1000, 0, 250), (400, 250));
        assert_eq!(width_quality(80, 640), 72);
        assert_eq!(width_quality(80, 1024), 80);
    }

    #[test]
    fn hosts() {
        assert!(host_matches("images.example.com", "images.example.com"));
        assert!(host_matches("*.example.com", "a.example.com"));
        assert!(!host_matches("*.example.com", "a.b.example.com"));
        assert!(host_matches("**.example.com", "a.b.example.com"));
        assert!(!host_matches("example.com", "evil.com"));
    }

    #[test]
    fn paletted_png_round_trips() {
        let mut img = RgbaImage::new(8, 4);
        for (x, _, p) in img.enumerate_pixels_mut() {
            *p = image::Rgba([if x < 4 { 255 } else { 0 }, 10, 20, 255]);
        }
        let png = encode_png(&img).unwrap();
        let back = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(back, img);
    }
}
