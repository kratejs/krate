//! The migration plan: planned files, manual items, routes and the report.

use serde::{Deserialize, Serialize, Serializer};

use super::nextconfig::NextRewrite;
use super::packagedeps::KrateSpecs;
use super::preflight::PreflightSummary;

/// Classifies a planned copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum FileKind {
    #[default]
    Page,
    Layout,
    Api,
    /// A GET-only route handler migrated for build-time static generation.
    StaticRoute,
    Loading,
    NotFound,
    Forbidden,
    Unauthorized,
    Error,
    Config,
    Package,
    Asset,
    /// sitemap/robots/manifest/opengraph-image/twitter-image modules.
    MetadataRoute,
    /// A static metadata file copied byte for byte into public/.
    Public,
    Middleware,
    /// A file left at an old path inside a moved route tree because
    /// something outside the project references it.
    Stub,
    /// A project module a route imports, copied or rewritten in place.
    Module,
}

impl FileKind {
    pub fn is(self, kinds: &[FileKind]) -> bool {
        kinds.contains(&self)
    }
    pub fn as_str(self) -> &'static str {
        match self {
            FileKind::Page => "page",
            FileKind::Layout => "layout",
            FileKind::Api => "api",
            FileKind::StaticRoute => "static-route",
            FileKind::Loading => "loading",
            FileKind::NotFound => "not-found",
            FileKind::Forbidden => "forbidden",
            FileKind::Unauthorized => "unauthorized",
            FileKind::Error => "error",
            FileKind::Config => "config",
            FileKind::Package => "package",
            FileKind::Asset => "asset",
            FileKind::MetadataRoute => "metadata-route",
            FileKind::Public => "public",
            FileKind::Middleware => "middleware",
            FileKind::Stub => "stub",
            FileKind::Module => "module",
        }
    }
}

impl Serialize for FileKind {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

/// How much a manual item blocks the migration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Severity {
    #[default]
    Unset,
    Blocker,
    Advisory,
}

impl Severity {
    pub fn is_unset(&self) -> bool {
        *self == Severity::Unset
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Unset => "",
            Severity::Blocker => "blocker",
            Severity::Advisory => "advisory",
        }
    }
}

impl Serialize for Severity {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

/// A migration decision the CLI will not make automatically.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct ManualItem {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    pub reason: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hint: String,
    #[serde(skip_serializing_if = "Severity::is_unset")]
    pub severity: Severity,
}

impl ManualItem {
    pub fn new(
        source: impl Into<String>,
        reason: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        ManualItem {
            source: source.into(),
            reason: reason.into(),
            hint: hint.into(),
            severity: Severity::Unset,
        }
    }
    pub fn advisory(mut self) -> Self {
        self.severity = Severity::Advisory;
        self
    }
}

/// One file the migrator can copy or generate.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedFile {
    pub kind: FileKind,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    pub target: String,
    #[serde(skip_serializing_if = "is_false")]
    pub conflict: bool,
    /// The target already exists: --apply needs --force.
    #[serde(skip_serializing_if = "is_false")]
    pub overwrites: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rewrites: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
    #[serde(skip)]
    pub content: Vec<u8>,
    /// The unmodified source of an in-place module.
    #[serde(skip)]
    pub(crate) orig: Option<Vec<u8>>,
}

impl PlannedFile {
    pub fn new(kind: FileKind, source: impl Into<String>, target: impl Into<String>) -> Self {
        PlannedFile {
            kind,
            source: source.into(),
            target: target.into(),
            ..Default::default()
        }
    }
    pub fn with_content(mut self, content: impl Into<Vec<u8>>) -> Self {
        self.content = content.into();
        self
    }
    /// The content as text (Go's string(f.Content)).
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.content).into_owned()
    }
    /// Replaces the content with text. Binary content (not UTF-8) whose
    /// lossy text view is unchanged keeps its bytes, as Go's string round
    /// trip does.
    pub fn set_text(&mut self, s: impl Into<String>) {
        let s = s.into();
        if std::str::from_utf8(&self.content).is_err()
            && String::from_utf8_lossy(&self.content) == s
        {
            return;
        }
        self.content = s.into_bytes();
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn null_if_empty<T: Serialize, S: Serializer>(v: &[T], s: S) -> Result<S::Ok, S::Error> {
    if v.is_empty() {
        s.serialize_none()
    } else {
        v.serialize(s)
    }
}

/// A complete migration plan. It is safe to print as JSON.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub prerequisites: Vec<super::Prerequisite>,
    pub root: String,
    pub framework: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub detected: Vec<String>,
    #[serde(serialize_with = "null_if_empty")]
    pub files: Vec<PlannedFile>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<Route>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub manual: Vec<ManualItem>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Notes that need no action.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub info: Vec<String>,
    /// The original Next route trees --apply moves into the backup.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub move_aside: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preflight: Option<PreflightSummary>,

    #[serde(skip)]
    pub(crate) specs: Option<KrateSpecs>,
    #[serde(skip)]
    pub(crate) api_rewrites: Vec<NextRewrite>,
    #[serde(skip)]
    pub(crate) head_links: Vec<String>,
    /// Why the middleware needs ssr.middlewareRuntime "node".
    #[serde(skip)]
    pub(crate) middleware_node: Vec<String>,
    /// Google font files are not downloaded.
    #[serde(skip)]
    pub(crate) offline: bool,
}

impl Report {
    pub(crate) fn manual(
        &mut self,
        source: impl Into<String>,
        reason: impl Into<String>,
        hint: impl Into<String>,
    ) {
        self.manual.push(ManualItem::new(source, reason, hint));
    }
    pub(crate) fn warn(&mut self, w: impl Into<String>) {
        self.warnings.push(w.into());
    }
    pub(crate) fn note(&mut self, i: impl Into<String>) {
        self.info.push(i.into());
    }
}

/// One route the migration will produce.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    pub route: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    pub target: String,
    pub kind: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
}

/// Controls the write step.
#[derive(Clone, Debug, Default)]
pub struct ApplyOptions {
    /// Permits overwriting existing targets (backed up first).
    pub force: bool,
    /// Overrides the backup location (default
    /// .krate/migrate/nextjs-<timestamp>).
    pub backup_dir: String,
}

/// A completed migration and its rollback point.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyResult {
    pub backup_dir: String,
    #[serde(serialize_with = "null_if_empty")]
    pub written: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub moved: Vec<String>,
}

/// Optional migration outputs.
#[derive(Clone, Debug, Default)]
pub struct ScanOptions {
    /// Leave package.json alone.
    pub no_update_package: bool,
    /// The running compiler's version; empty or "dev" is a development build.
    pub krate_version: String,
    /// The Krate checkout a development build links to.
    pub krate_root: String,
    /// Never download Google font files (KRATE_OFFLINE_FONTS has the same
    /// effect); Go's tests replace the HTTP client to the same end.
    pub offline: bool,
    /// Skip optional third-party library swaps (framer-motion, lenis,
    /// react-konva, @react-three/fiber).
    pub skip_libs: bool,
    /// Include build prerequisites and environment names in plan warnings.
    pub check_prerequisites: bool,
    /// Remove unused Next build plugins after checking retained files and scripts.
    pub clean_next_plugins: bool,
}

/// Go's json.MarshalIndent(v, "", "  ") of a serde value, with Go's
/// HTML-safe escaping of `<`, `>`, `&` and U+2028/U+2029.
pub fn go_json_indent<T: Serialize>(v: &T) -> String {
    let s = serde_json::to_string_pretty(v).unwrap_or_default();
    go_escape_json(&s)
}

pub(crate) fn go_escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_text_keeps_binary_bytes_when_unchanged() {
        let bytes = vec![0x77, 0x4f, 0x46, 0x32, 0xff, 0xfe, 0x00, 0x80];
        let mut f =
            PlannedFile::new(FileKind::Asset, "", "public/a.woff2").with_content(bytes.clone());
        let t = f.text();
        f.set_text(t);
        assert_eq!(f.content, bytes);
        f.set_text("text");
        assert_eq!(f.content, b"text");
    }
}
