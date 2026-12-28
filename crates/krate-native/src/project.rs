//! The files of a project that the checks and the build read.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use krate_config::Config;
use krate_diag::Diagnostic;
use krate_frontend::parse::{ParseOptions, Parsed, locate, parse};
use krate_jseval::tiers::{TierScan, scan_tiers};
use oxc_allocator::Allocator;
use oxc_ast::ast::Program;
use oxc_semantic::{Semantic, SemanticBuilder};

const SCRIPTS: [&str; 6] = ["ts", "tsx", "js", "jsx", "mjs", "mts"];
const NOT_SOURCE: [&str; 5] = ["node_modules", ".krate", "dist", "dist-native", ".git"];

fn extension(path: &Path) -> &str {
    path.extension().and_then(|e| e.to_str()).unwrap_or("")
}

pub fn is_go(path: &Path) -> bool {
    extension(path) == "go"
}

pub fn is_rust(path: &Path) -> bool {
    extension(path) == "rs"
}

/// Whether a file is host code by its language.
pub fn is_compiled(path: &Path) -> bool {
    is_go(path) || is_rust(path)
}

pub fn is_script(path: &Path) -> bool {
    SCRIPTS.contains(&extension(path)) && !path.to_string_lossy().ends_with(".d.ts")
}

/// Whether a file is host code by its name, as `db.host.ts`.
pub fn is_host_file_name(path: &Path) -> bool {
    let stem = path.file_stem().and_then(|s| s.to_str());
    is_script(path) && stem.is_some_and(|s| s.ends_with(".host"))
}

/// A path as messages show it: below the root, with slashes.
pub fn relative(root: &Path, path: &Path) -> String {
    let shown = path.strip_prefix(root).unwrap_or(path);
    shown.to_string_lossy().replace('\\', "/")
}

/// One source file. Its text is read once for all checks.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: PathBuf,
    /// Relative to the root, with slashes.
    pub rel: String,
    pub text: String,
}

impl SourceFile {
    pub fn new(root: &Path, path: PathBuf, text: String) -> Self {
        let rel = relative(root, &path);
        Self { path, rel, text }
    }

    /// A diagnostic at a line, or at the first one when that is not known.
    pub fn at_line(&self, line: usize, code: &str, message: String, hint: &str) -> Diagnostic {
        let line = line.max(1);
        let text = self.text.split('\n').nth(line - 1).unwrap_or_default();
        let text = text.trim_end_matches('\r');
        Diagnostic::new(&self.rel, line as i64, 1, message, hint, text).with_code(code)
    }

    /// A diagnostic at a byte offset.
    pub fn at(&self, offset: u32, code: &str, message: String, hint: &str) -> Diagnostic {
        let at = locate(&self.text, offset as usize);
        Diagnostic::new(&self.rel, at.line, at.col, message, hint, at.text).with_code(code)
    }

    /// Parses a script and hands the tree to `read`. Decorators such as `@host`
    /// are blanked first and come beside it; every offset stays the same.
    pub fn parsed<T>(&self, read: impl FnOnce(&Parsed<'_>, Option<&TierScan>) -> T) -> T {
        let tiers = scan_tiers(&self.path, &self.text);
        let text = tiers.as_ref().map_or(&*self.text, |t| &*t.source);
        let options = ParseOptions {
            rename_shadowed: Some(false),
            ..ParseOptions::default()
        };
        let allocator = Allocator::default();
        read(
            &parse(&allocator, &self.path, text, &options),
            tiers.as_ref(),
        )
    }
}

/// The scopes and names of a program, with the nodes that [`Parsed`] leaves
/// out.
pub(crate) fn names_of<'a>(program: &'a Program<'a>) -> Semantic<'a> {
    let builder = SemanticBuilder::new().with_build_nodes(true);
    builder.build(program).semantic
}

/// The source of a project as it is on disk now.
pub struct Project<'a> {
    pub root: &'a Path,
    pub config: &'a Config,
    /// Scripts, Go and Rust files below `src`, the pages and the host directories,
    /// in the order of their paths.
    pub files: Vec<SourceFile>,
}

/// A directory of the config, which may be relative to the root.
fn below(root: &Path, dir: &str) -> PathBuf {
    krate_diag::paths::native(root.join(dir))
}

/// The files below `roots` that `wanted` takes, each once.
fn walk(roots: &[PathBuf], wanted: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    fn enter(dir: &Path, wanted: &dyn Fn(&Path) -> bool, out: &mut BTreeMap<PathBuf, ()>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let (name, path) = (entry.file_name(), entry.path());
            let name = name.to_string_lossy();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if !NOT_SOURCE.contains(&&*name) {
                    enter(&path, wanted, out);
                }
            } else if !name.starts_with('.') && wanted(&path) {
                out.insert(path, ());
            }
        }
    }
    let mut out = BTreeMap::new();
    for root in roots {
        enter(root, &wanted, &mut out);
    }
    out.into_keys().collect()
}

impl<'a> Project<'a> {
    pub fn read(root: &'a Path, config: &'a Config) -> Self {
        let mut roots = vec![root.join("src")];
        let dirs = config.host_dirs.iter().chain([&config.pages_dir]);
        roots.extend(dirs.filter(|d| !d.is_empty()).map(|d| below(root, d)));
        let paths = walk(&roots, |p| is_script(p) || is_compiled(p));
        Self {
            root,
            config,
            files: read_all(root, paths),
        }
    }

    /// What pages are made of: scripts and stylesheets below `src`, the pages
    /// and the public directory.
    pub fn page_sources(&self) -> Vec<SourceFile> {
        let mut roots = vec![self.root.join("src")];
        let dirs = [&self.config.pages_dir, &self.config.public_dir];
        let dirs = dirs.into_iter().filter(|d| !d.is_empty());
        roots.extend(dirs.map(|d| below(self.root, d)));
        let paths = walk(&roots, |p| is_script(p) || extension(p) == "css");
        read_all(self.root, paths)
    }

    pub fn pages_dir(&self) -> Option<PathBuf> {
        let dir = &self.config.pages_dir;
        (!dir.is_empty()).then(|| below(self.root, dir))
    }

    /// The name of the config file, for what is wrong in the config.
    pub fn config_file(&self) -> &'static str {
        let names = [
            "krate.config.ts",
            "krate.config.js",
            "krate.config.mjs",
            "krate.config.json",
        ];
        let found = names.iter().find(|n| self.root.join(n).is_file());
        found.unwrap_or(&names[0])
    }

    pub fn in_config(&self, code: &str, message: &str, hint: &str) -> Diagnostic {
        Diagnostic::new(self.config_file(), 1, 1, message, hint, "").with_code(code)
    }
}

/// Files that are gone or no text are left out.
fn read_all(root: &Path, paths: Vec<PathBuf>) -> Vec<SourceFile> {
    let read = |path: PathBuf| {
        let bytes = std::fs::read(&path).ok()?;
        let text = String::from_utf8(bytes).ok()?;
        Some(SourceFile::new(root, path, text))
    };
    paths.into_iter().filter_map(read).collect()
}
