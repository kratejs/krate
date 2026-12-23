//! Pages that take more memory than they need: pictures larger than they are
//! shown, data in URLs, web fonts, effects with a layer of their own, and long
//! lists. All of these are warnings.

mod css;
mod script;

use std::collections::HashSet;
use std::sync::LazyLock;

use krate_config::Config;
use krate_diag::{Diagnostic, Severity};
use rayon::prelude::*;
use regex::Regex;

use crate::placement::{Placement, line_of};
use crate::project::{Project, SourceFile, is_script};

pub const IMAGE: &str = "KR7270";
pub const DATA_URL: &str = "KR7271";
pub const WEB_FONT: &str = "KR7272";
pub const LAYER: &str = "KR7273";
pub const LONG_LIST: &str = "KR7274";

/// So many elements with `will-change` are too many.
const MANY_LAYERS: usize = 5;

const NO_BACKDROP: &str = "use a solid or semi-transparent background, or limit the effect to one overlay that is not repeated";
const NO_BLUR: &str =
    "keep blurs under 16px, pre-render the blurred image as a file, or drop the effect";

/// The limits of `native.lean`.
struct Limits {
    data_bytes: usize,
    image_ratio: f64,
    list_items: usize,
}

impl Limits {
    fn of(config: &Config) -> Self {
        let lean = config.native.as_ref().map(|n| &n.lean);
        let set = |n: Option<i64>, default| {
            let n = n.and_then(|n| usize::try_from(n).ok());
            n.filter(|n| *n > 0).unwrap_or(default)
        };
        Self {
            data_bytes: set(lean.map(|l| l.data_uri_kb), 16) << 10,
            image_ratio: lean
                .map(|l| l.image_ratio)
                .filter(|r| *r > 0.0)
                .unwrap_or(2.0),
            list_items: set(lean.map(|l| l.list_items), 100),
        }
    }
}

struct Check<'p> {
    project: &'p Project<'p>,
    placement: &'p Placement,
    limits: Limits,
}

/// What one file has.
#[derive(Default)]
struct Found {
    warnings: Vec<Diagnostic>,
    /// Fonts are told once for the whole app, by this name.
    fonts: Vec<(String, Diagnostic)>,
    /// The lines with `will-change`.
    layers: Vec<usize>,
}

impl Found {
    fn font(&mut self, f: &SourceFile, line: usize, what: &str, key: String) {
        let message = format!(
            "{what} is loaded as a web font; every family and weight adds the font file, a parsed copy and glyph caches to the web process"
        );
        let hint = "use a system stack such as `system-ui, -apple-system, \"Segoe UI\", sans-serif` unless the design needs this typeface (silence with native.lean.ignore)";
        self.fonts
            .push((key, f.at_line(line, WEB_FONT, message, hint)));
    }
}

/// Checks the pages of an app, in the order of files and lines.
pub fn check(project: &Project<'_>, placement: &Placement) -> Vec<Diagnostic> {
    let check = Check {
        project,
        placement,
        limits: Limits::of(project.config),
    };
    let files = project.page_sources();
    let found: Vec<Found> = files.par_iter().map(|f| check.file(f)).collect();
    let layers: usize = found.iter().map(|f| f.layers.len()).sum();
    let mut out = Vec::new();
    if layers >= MANY_LAYERS
        && let Some((f, line)) = files
            .iter()
            .zip(&found)
            .find_map(|(f, found)| Some((f, *found.layers.first()?)))
    {
        let message = format!(
            "will-change is set in {layers} places; each promoted element keeps its own layer"
        );
        out.push(f.at_line(line, LAYER, message, css::ONE_LAYER));
    }
    let mut told = HashSet::new();
    for file in found {
        out.extend(file.warnings);
        let fonts = file.fonts.into_iter();
        out.extend(fonts.filter_map(|(key, d)| told.insert(key).then_some(d)));
    }
    let ignored = |d: &Diagnostic| {
        let lean = project.config.native.as_ref().map(|n| &n.lean.ignore);
        let mut codes = lean.into_iter().flatten();
        codes.any(|c| c.trim().eq_ignore_ascii_case(d.code.as_str()))
    };
    out.retain(|d| !ignored(d));
    for d in &mut out {
        d.severity = Severity::Warning;
    }
    out.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    out
}

impl Check<'_> {
    fn file(&self, f: &SourceFile) -> Found {
        let mut found = Found::default();
        self.data_urls(f, &mut found);
        if is_script(&f.path) {
            script::check(self, f, &mut found);
        } else {
            css::check(f, &mut found);
        }
        found
    }

    fn data_urls(&self, f: &SourceFile, found: &mut Found) {
        const MARKER: &str = ";base64,";
        let limit = self.limits.data_bytes;
        let encoded = |b: &u8| b.is_ascii_alphanumeric() || b"+/=-_".contains(b);
        let bytes = f.text.as_bytes();
        for (at, _) in f.text.match_indices(MARKER) {
            let start = at + MARKER.len();
            let head = &bytes[at.saturating_sub(80)..at];
            let length = bytes[start..].iter().take_while(|b| encoded(b)).count();
            let size = length * 3 / 4;
            if size <= limit || !head.windows(5).any(|w| w == b"data:") {
                continue;
            }
            let message = format!(
                "a data: URL of about {} is inlined here; it is parsed with the file and decoded again on each use",
                size_text(size)
            );
            let hint = format!(
                "move the asset into the public directory and reference it by URL (the limit is native.lean.dataUriKb, now {})",
                size_text(limit)
            );
            let line = line_of(&f.text, start);
            found
                .warnings
                .push(f.at_line(line, DATA_URL, message, &hint));
        }
    }
}

fn size_text(bytes: usize) -> String {
    if bytes >= 1 << 20 {
        format!("{:.1} MiB", bytes as f64 / f64::from(1 << 20))
    } else {
        format!("{} KiB", (bytes + 512) >> 10)
    }
}

/// Addresses of services that send web fonts.
static FONT_SERVICE: LazyLock<Regex> = LazyLock::new(|| {
    let hosts = r"(?i)fonts\.googleapis\.com|fonts\.bunny\.net|use\.typekit\.net|fast\.fonts\.net|use\.fontawesome\.com|fonts\.adobe\.com";
    Regex::new(hosts).expect("a valid pattern")
});

static BLUR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)blur\(\s*([0-9.]+)\s*(px|rem|em)?\s*\)").expect("a valid pattern")
});

/// The blurs in a value: how they are written, and their size in pixels.
fn blurs(value: &str) -> impl Iterator<Item = (String, f64)> {
    BLUR.captures_iter(value).map(|c| {
        let unit = c.get(2).map_or("", |u| u.as_str());
        (format!("{}{unit}", &c[1]), pixels(&c[1], unit))
    })
}

fn pixels(number: &str, unit: &str) -> f64 {
    let n: f64 = number.parse().unwrap_or(0.0);
    match unit.to_ascii_lowercase().as_str() {
        "rem" | "em" => n * 16.0,
        _ => n,
    }
}
