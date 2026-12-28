//! The bundler boundary: what Krate asks of a bundler, independent of the
//! one doing the work.
//!
//! A request names entry modules, modules that exist only in memory
//! (generated entries, the runtime facade, the client helpers), a
//! transform for source files (the Krate client compiler), aliases and
//! defines. The output is a set of files with content-hashed names and,
//! for every JavaScript file, the files it imports, so the HTML can
//! preload them. Implementations must be deterministic: the same request
//! gives the same bytes, whatever the thread count.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use krate_diag::Diagnostic;

/// Where the output runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Browser,
    Node,
    /// Cloudflare Workers: package conditions `workerd`, `worker`, then
    /// the browser's; Node built-ins stay imports (`nodejs_compat`).
    Worker,
    /// The engine in the server's own process (see [`crate::embedded`]).
    Embedded,
}

impl Platform {
    /// Server code, where Node's modules are not bundled.
    pub fn is_server(self) -> bool {
        matches!(self, Platform::Node | Platform::Embedded)
    }
}

/// An entry point: the output name and the module (a path or a virtual id).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryPoint {
    pub name: String,
    pub module: String,
}

/// Rewrites a source file before bundling (the Krate client compiler, or
/// the island extraction). Returns None for files it leaves alone.
pub trait SourceTransform: Send + Sync {
    fn transform(&self, path: &str, source: &str) -> Option<Result<String, Vec<Diagnostic>>>;
}

/// Resolves specifiers the bundler's own resolver does not know
/// (tsconfig `paths` aliases, with Krate's rules). None leaves the
/// specifier to the bundler.
pub trait ResolveHook: Send + Sync {
    fn resolve(&self, importer: &str, specifier: &str) -> Option<String>;
}

/// Import contexts: one bundle where some modules need a copy of their own
/// per context. Island bundles use them: `react` is Preact's compat layer
/// in the default context and real React in the `react` context, and a
/// module that reaches React is bundled once per context, while modules
/// that do not (a validation library, a store without React) are shared
/// by both kinds of island.
pub trait ImportContexts: Send + Sync {
    /// The context the code of a virtual module runs in (None: default).
    fn context_of_virtual(&self, id: &str) -> Option<String>;
    /// In context `ctx`, the specifier `spec` resolves as this one.
    fn alias(&self, ctx: Option<&str>, spec: &str) -> Option<String>;
    /// Whether file `path`, imported in context `ctx`, needs its own copy
    /// there.
    fn separate(&self, ctx: &str, path: &str) -> bool;
    /// In context `ctx`, whether the package specifier `spec` stays an
    /// import (Some) instead of following `external_packages` (None).
    fn external(&self, _ctx: &str, _spec: &str) -> Option<bool> {
        None
    }
}

/// One bundling job.
#[derive(Clone)]
pub struct BundleRequest {
    pub entries: Vec<EntryPoint>,
    /// Modules that exist only in memory, by id. An id that is also a file
    /// path replaces the file's content.
    pub virtual_modules: BTreeMap<String, String>,
    /// Specifiers resolved to another specifier or path before anything
    /// else (`react` to `preact/compat`): an exact match, or a match of the
    /// whole first segments (`react/jsx-runtime` for `react`); a source
    /// ending in `$` matches exactly. Targets that are packages resolve
    /// from `cwd`.
    pub alias: Vec<(String, String)>,
    /// Packages resolved from their own directory (self-reference through
    /// their `exports`), wherever they are imported: the runtime, which a
    /// project may not have in its node_modules.
    pub self_resolve: Vec<(String, PathBuf)>,
    /// Leave every package import external except these (and aliases):
    /// for server bundles, which load packages from node_modules.
    pub external_packages: Option<Vec<String>>,
    /// The JSX runtime of modules the bundler compiles itself (`preact`,
    /// `react`); None for the bundler's default.
    pub jsx_import_source: Option<String>,
    /// Global expressions replaced at build time.
    pub define: Vec<(String, String)>,
    /// Specifiers left as imports: exact names, or prefixes ending in `/`
    /// or `*`. Absolute URLs (`/assets/..`) are always external.
    pub external: Vec<String>,
    /// Directories whose files are not bundled but served as they are:
    /// an import of `<dir>/a/b.js` becomes an import of `<url>/a/b.js`
    /// (the dev server serves the runtime's modules this way).
    pub served: Vec<(PathBuf, String)>,
    pub transform: Option<Arc<dyn SourceTransform>>,
    pub resolve_hook: Option<Arc<dyn ResolveHook>>,
    /// Import contexts; when set, they alias instead of `alias`.
    pub contexts: Option<Arc<dyn ImportContexts>>,
    pub platform: Platform,
    pub minify: bool,
    /// The directory packages resolve from.
    pub cwd: PathBuf,
    /// File name templates, with `[name]` and `[hash]`.
    pub entry_names: String,
    pub chunk_names: String,
    pub asset_names: String,
    /// One file per entry: dynamic imports are inlined, no shared chunks
    /// (the serverless deploy bundles).
    pub single_file: bool,
    /// What else the transform's output depends on, for the bundle cache
    /// (the app's scope class numbering).
    pub transform_key: String,
    /// The bundle is a script for a JavaScript runtime of its own, as the host
    /// code of a native app is. The output then has source maps, and tells the
    /// module graph.
    pub script: Option<ScriptOptions>,
}

/// What a script is to its runtime.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScriptForm {
    #[default]
    Module,
    /// One call of a function, which leaves nothing in the global scope.
    Enclosed,
    /// The script of a Node program in one file, which is not a module.
    CommonJs,
}

/// What only a bundle for a JavaScript runtime of its own needs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptOptions {
    pub form: ScriptForm,
    /// The version of the language, as `es2020`.
    pub target: String,
    /// The conditions of package exports, in place of the platform's.
    pub conditions: Vec<String>,
    /// The fields of a package that name its module, or none for those of the
    /// platform.
    pub main_fields: Option<Vec<String>>,
    /// Put before the code.
    pub banner: String,
}

impl BundleRequest {
    pub fn new(platform: Platform, cwd: impl Into<PathBuf>) -> Self {
        BundleRequest {
            entries: Vec::new(),
            virtual_modules: BTreeMap::new(),
            alias: Vec::new(),
            jsx_import_source: None,
            self_resolve: Vec::new(),
            external_packages: None,
            define: Vec::new(),
            external: Vec::new(),
            served: Vec::new(),
            transform: None,
            resolve_hook: None,
            contexts: None,
            platform,
            minify: true,
            cwd: cwd.into(),
            entry_names: "assets/[name]-[hash].js".into(),
            chunk_names: "assets/[name]-[hash].js".into(),
            asset_names: "assets/[name]-[hash][extname]".into(),
            single_file: false,
            transform_key: String::new(),
            script: None,
        }
    }
}

/// What a file of the output is.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FileKind {
    /// The chunk of an entry point.
    Entry { name: String },
    /// A chunk shared by entries, or loaded by `import()`.
    Chunk { dynamic: bool },
    /// A file a module imported (an image, a font, a stylesheet).
    Asset,
}

/// File contents in a cache record: a string when they are UTF-8, as
/// scripts and stylesheets are, else a sequence of numbers. As numbers, a
/// bundle took four times its size and most of a cached build's time.
mod text_or_bytes {
    use serde::de::{Deserializer, SeqAccess, Visitor};
    use serde::ser::Serializer;

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        match std::str::from_utf8(bytes) {
            Ok(text) => s.serialize_str(text),
            Err(_) => s.collect_seq(bytes),
        }
    }

    struct Contents;

    impl<'de> Visitor<'de> for Contents {
        type Value = Vec<u8>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a string or a sequence of bytes")
        }

        fn visit_str<E>(self, v: &str) -> Result<Vec<u8>, E> {
            Ok(v.as_bytes().to_vec())
        }

        fn visit_string<E>(self, v: String) -> Result<Vec<u8>, E> {
            Ok(v.into_bytes())
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<u8>, A::Error> {
            let mut out = Vec::new();
            while let Some(b) = seq.next_element()? {
                out.push(b);
            }
            Ok(out)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        d.deserialize_any(Contents)
    }
}

/// One output file. `path` is relative to the output directory, with `/`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OutputFile {
    pub path: String,
    #[serde(with = "text_or_bytes")]
    pub contents: Vec<u8>,
    pub kind: FileKind,
    /// For JavaScript: the output files it imports statically.
    pub imports: Vec<String>,
    /// For JavaScript: the output files it loads with `import()`.
    pub dynamic_imports: Vec<String>,
    /// The source modules bundled into it (paths, and virtual ids).
    pub modules: Vec<String>,
    /// Which functions of the runtime its functions are, when a native build
    /// asked for that (`names.rs`).
    #[serde(default)]
    pub names: String,
}

/// The result of a bundling job.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BundleOutput {
    /// Files sorted by path.
    pub files: Vec<OutputFile>,
    /// Every file on disk the output depends on, sorted: what a dev server
    /// watches to rebuild it.
    pub watch_files: Vec<String>,
    /// The `?raw` and `?url` imports in it, as module paths with their query.
    pub data_modules: Vec<String>,
    /// The environment variables a browser bundle's project modules read in
    /// the code that is in it ("" for a read of the whole object).
    pub env_reads: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
    /// For a script ([`ScriptOptions`]): each module and what it imports, by
    /// module id, or by specifier for what is left external.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub graph: BTreeMap<String, Vec<String>>,
    /// For [`Platform::Embedded`]: the imports it keeps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub foreign: Vec<crate::embedded::Foreign>,
    pub warnings: Vec<Diagnostic>,
}

impl BundleOutput {
    /// The file of an entry point.
    pub fn entry(&self, name: &str) -> Option<&OutputFile> {
        self.files
            .iter()
            .find(|f| matches!(&f.kind, FileKind::Entry { name: n } if n == name))
    }

    pub fn file(&self, path: &str) -> Option<&OutputFile> {
        self.files.iter().find(|f| f.path == path)
    }

    /// The files an entry loads before it runs: itself and every file it
    /// imports statically, transitively, in a stable order.
    pub fn static_closure(&self, path: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![path.to_owned()];
        while let Some(p) = stack.pop() {
            if out.contains(&p) {
                continue;
            }
            if let Some(f) = self.file(&p) {
                // What another build serves has a URL; a package left
                // external has nothing to load.
                for i in f.imports.iter().rev() {
                    if i.starts_with('/') || i.contains("://") || self.file(i).is_some() {
                        stack.push(i.clone());
                    }
                }
            }
            out.push(p);
        }
        out
    }
}

/// A bundler.
pub trait Bundler: Send + Sync {
    fn bundle(&self, req: &BundleRequest) -> Result<BundleOutput, Vec<Diagnostic>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_contents_are_text_when_they_can_be() {
        let file = |contents: &[u8]| OutputFile {
            path: "a".into(),
            contents: contents.to_vec(),
            kind: FileKind::Asset,
            imports: Vec::new(),
            dynamic_imports: Vec::new(),
            modules: Vec::new(),
            names: String::new(),
        };
        let text = file("const a = \"\u{e9}\\n\u{2028}\";\0".as_bytes());
        let json = serde_json::to_string(&text).unwrap();
        assert!(json.contains("const a"), "{json}");
        for f in [text, file(b""), file(&[0, 159, 146, 150])] {
            let json = serde_json::to_vec(&f).unwrap();
            assert_eq!(serde_json::from_slice::<OutputFile>(&json).unwrap(), f);
        }
    }
}
