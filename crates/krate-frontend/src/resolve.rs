//! Module resolution, ported from Go's internal/resolver (package entry
//! files, `exports`/`imports`, probing, caches) and the bundler's specifier
//! resolution (bundler.go resolveImportForModuleUncached, resolveImport,
//! resolvePathAlias, resolveKratePackage and ImportResolver).
//!
//! Go's resolver is hand-written with its own rules (the extension order
//! includes .md/.css/.json, a CJS-only "require" pass, `browser` only when
//! `exports` does not match, a self-reference rule, the `@krate/` link
//! exception), so it is ported directly rather than mapped onto oxc_resolver,
//! whose results differ on those cases. Paths are strings with Go's
//! path/filepath semantics (see `fpath`), so they print as Go prints them.

pub mod fpath;
mod node;

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

pub use node::{
    Conditions, INDEX_FILES, NODE_BUILTINS, PkgJson, ResolutionContext, SOURCE_EXTENSIONS, Stat,
    cache_enabled, client_conditions, exists, file, is_compiled_dependency, is_node_builtin,
    is_vendor_path, node_module, node_module_dir, node_module_with, package_dir, package_dir_of,
    package_import, read_pkg_json, server_conditions, stat_path, vendor_prefixes,
};

/// One tsconfig `paths` entry (Go's pathAlias / config.PathAlias).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PathAlias {
    pub prefix: String,
    pub targets: Vec<String>,
}

impl PathAlias {
    pub fn new(prefix: impl Into<String>, targets: &[&str]) -> Self {
        PathAlias {
            prefix: prefix.into(),
            targets: targets.iter().map(|s| s.to_string()).collect(),
        }
    }
}

/// Path aliases from a loaded config, in config order (Go's
/// cfgPathAliasPrefixes / cfgPathAliasTargets).
pub fn config_path_aliases(cfg: &krate_config::Config) -> Vec<PathAlias> {
    cfg.path_aliases
        .0
        .iter()
        .map(|a| PathAlias {
            prefix: a.prefix.clone(),
            targets: a.targets.0.clone().unwrap_or_default(),
        })
        .collect()
}

/// The bundler's full specifier resolution (Go's Bundler.Resolve): virtual
/// modules, the React compatibility runtime, tsconfig `paths`, relative
/// paths, `krate/*` packages, `#imports`, node_modules and then `baseUrl`.
#[derive(Debug, Default)]
pub struct Resolver {
    context: Arc<ResolutionContext>,
    pub aliases: Vec<PathAlias>,
    /// The directory alias targets are relative to (Go's tsBaseDir).
    pub ts_base_dir: String,
    /// compilerOptions.baseUrl, absolute; "" when unset.
    pub base_url: String,
    /// Specifier to absolute path (codegen'd `krate/content` and the like).
    pub virtual_modules: HashMap<String, String>,
    /// Dev builds use the "development" export condition.
    pub dev: bool,
    memo: Arc<RwLock<HashMap<String, HashMap<String, String>>>>,
}

impl Clone for Resolver {
    fn clone(&self) -> Self {
        Resolver {
            context: self.context.clone(),
            aliases: self.aliases.clone(),
            ts_base_dir: self.ts_base_dir.clone(),
            base_url: self.base_url.clone(),
            virtual_modules: self.virtual_modules.clone(),
            dev: self.dev,
            memo: self.memo.clone(),
        }
    }
}

impl Resolver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_context(context: Arc<ResolutionContext>) -> Self {
        Self {
            context,
            ..Self::default()
        }
    }

    /// A resolver with a config's path aliases, tsBaseDir and baseUrl (Go's
    /// Builder.newBundler).
    pub fn from_config(cfg: &krate_config::Config) -> Self {
        Resolver {
            aliases: config_path_aliases(cfg),
            ts_base_dir: cfg.ts_base_dir.clone(),
            base_url: cfg.ts_base_url.clone(),
            ..Self::default()
        }
    }

    /// Go's SetPathAliases.
    pub fn set_path_aliases(&mut self, aliases: Vec<PathAlias>, ts_base_dir: &str) {
        self.aliases = aliases;
        self.ts_base_dir = ts_base_dir.to_string();
        self.clear_memo();
    }

    /// Drops memoized results (Go resets its build cache per build).
    pub fn clear_memo(&mut self) {
        self.memo = Arc::default();
        self.context = Arc::default();
    }

    /// The export conditions of the client build.
    pub fn conditions(&self) -> Conditions {
        Conditions::client(self.dev)
    }

    /// Resolves a specifier, returning None on a miss.
    pub fn try_resolve(&self, importer: &str, spec: &str) -> Option<String> {
        let path = self.resolve(importer, spec);
        (!path.is_empty()).then_some(path)
    }

    /// Resolves spec as imported from importer, or "" (Go's
    /// Bundler.Resolve, memoized per importer directory and specifier).
    pub fn resolve(&self, importer: &str, spec: &str) -> String {
        if let Some((file, _)) = data_query(spec) {
            let mut path = self.resolve(importer, file);
            if !path.is_empty() {
                path.push_str(&spec[file.len()..]);
            }
            return path;
        }
        if !self.context.enabled {
            return self.resolve_uncached(importer, spec);
        }
        let dir = dir_cow(importer);
        if let Some(v) = self
            .memo
            .read()
            .unwrap()
            .get(dir.as_ref())
            .and_then(|m| m.get(spec))
        {
            return v.clone();
        }
        let generation = self.context.generation();
        let v = self.resolve_uncached(importer, spec);
        let mut memo = self.memo.write().unwrap();
        if self.context.generation() == generation {
            memo.entry(dir.into_owned())
                .or_default()
                .insert(spec.to_owned(), v.clone());
        }
        v
    }

    /// Files changed: what is being resolved now is not remembered. Called
    /// before [`Self::saw_otherwise`] is asked about them.
    pub fn files_changed(&self) {
        self.context.changed();
    }

    /// Forgets every result, in every clone: files were added or removed.
    pub fn forget(&self) {
        self.context.forget();
        self.memo.write().unwrap().clear();
    }

    /// Whether a remembered result looked at `path` and found it in another
    /// state than it is in now (`there`: it exists).
    pub fn saw_otherwise(&self, path: &std::path::Path, there: bool) -> bool {
        self.context.saw_otherwise(path, there)
    }

    fn resolve_uncached(&self, importer: &str, imp: &str) -> String {
        if let Some(p) = self.virtual_modules.get(imp) {
            return p.clone();
        }
        if let Some(compat) = react_compat_specifier(imp) {
            let p = self.context.node_module(&fpath::dir(importer), compat);
            if !p.is_empty() {
                return p;
            }
        }
        // tsconfig paths win over node_modules, as in tsc.
        if !self.aliases.is_empty() && !self.ts_base_dir.is_empty() {
            let r = self
                .context
                .resolve_path_alias(imp, &self.aliases, &self.ts_base_dir);
            if !r.is_empty() {
                return r;
            }
        }
        let mut resolved =
            self.context
                .resolve_import_with(importer, imp, Some(&self.conditions()));
        if resolved.is_empty() && !self.base_url.is_empty() && is_bare_specifier(imp) {
            // baseUrl without a matching paths entry; node_modules wins.
            resolved = self
                .context
                .resolve_file_or_dir(&fpath::join2(&self.base_url, &fpath::from_slash(imp)));
        }
        resolved
    }

    /// Resolve for code that runs under Node, Bun or Deno: a node_modules
    /// package resolves with the server conditions (Go's ResolveForNode).
    pub fn resolve_for_node(&self, importer: &str, spec: &str) -> String {
        let p = self.resolve(importer, spec);
        if p.is_empty()
            || !in_node_modules(&p)
            || !is_bare_specifier(spec)
            || react_compat_specifier(spec).is_some()
        {
            return p;
        }
        if !self.aliases.is_empty()
            && !self.ts_base_dir.is_empty()
            && !self
                .context
                .resolve_path_alias(spec, &self.aliases, &self.ts_base_dir)
                .is_empty()
        {
            return p;
        }
        let q = self.context.node_module_with(
            &fpath::dir(importer),
            spec,
            &Conditions::server(self.dev),
        );
        if !q.is_empty() {
            return q;
        }
        p
    }

    /// The configured paths pattern imp matches, so a miss reads as a broken
    /// alias (Go's matchesPathAlias).
    pub fn matches_path_alias(&self, imp: &str) -> Option<&str> {
        self.aliases.iter().find_map(|a| {
            if let Some(base) = a.prefix.strip_suffix("/*") {
                if imp == base || imp.starts_with(&format!("{base}/")) {
                    return Some(a.prefix.as_str());
                }
            } else if imp == a.prefix {
                return Some(a.prefix.as_str());
            }
            None
        })
    }

    /// The alias-only resolver for code without a bundler (Go's
    /// Bundler.ImportResolver).
    pub fn import_resolver(&self) -> ImportResolver {
        ImportResolver {
            context: self.context.clone(),
            aliases: self.aliases.clone(),
            base_dir: self.ts_base_dir.clone(),
        }
    }
}

/// Resolves specifiers with one build's tsconfig path aliases but no
/// bundler state (Go's ImportResolver). The default resolves without aliases.
#[derive(Debug, Clone, Default)]
pub struct ImportResolver {
    context: Arc<ResolutionContext>,
    pub aliases: Vec<PathAlias>,
    pub base_dir: String,
}

impl ImportResolver {
    pub fn new(aliases: Vec<PathAlias>, ts_base_dir: &str) -> Self {
        ImportResolver {
            aliases,
            base_dir: ts_base_dir.to_string(),
            context: Arc::default(),
        }
    }

    /// Resolves imp through the path aliases only.
    pub fn resolve_alias(&self, imp: &str) -> String {
        if self.aliases.is_empty() || self.base_dir.is_empty() || imp.starts_with('.') {
            return String::new();
        }
        self.context
            .resolve_path_alias(imp, &self.aliases, &self.base_dir)
    }

    /// Resolves imp as imported from importer, or "".
    pub fn resolve(&self, importer: &str, imp: &str) -> String {
        if !self.aliases.is_empty() && !self.base_dir.is_empty() && !imp.starts_with('.') {
            let r = self
                .context
                .resolve_path_alias(imp, &self.aliases, &self.base_dir);
            if !r.is_empty() {
                return r;
            }
        }
        if !self.context.enabled {
            return self.context.resolve_import_with(importer, imp, None);
        }
        let key = format!("{}\x00{imp}", fpath::dir(importer));
        if let Some(v) = self.context.imports.read().unwrap().get(&key) {
            return v.clone();
        }
        let generation = self.context.generation();
        let v = self.context.resolve_import_with(importer, imp, None);
        self.context
            .keep(&self.context.imports, generation, key, v.clone());
        v
    }
}

/// Fast path for `fpath::dir` that avoids allocation for canonical Unix paths.
#[inline]
fn dir_cow(path: &str) -> Cow<'_, str> {
    #[cfg(not(windows))]
    {
        if path.starts_with('/')
            && !path.ends_with('/')
            && !path.contains("//")
            && !path.contains("/.")
            && let Some(i) = path.rfind('/')
            && i > 0
        {
            return Cow::Borrowed(&path[..i]);
        }
    }
    Cow::Owned(fpath::dir(path))
}

/// Go's ResolveImport: resolution without path aliases.
pub fn resolve_import(importer: &str, imp: &str) -> String {
    ImportResolver::default().resolve(importer, imp)
}

pub fn resolve_import_with(importer: &str, imp: &str, conds: Option<&Conditions>) -> String {
    ResolutionContext::default().resolve_import_with(importer, imp, conds)
}

pub fn ts_source_for_js_specifier(path: &str) -> String {
    ResolutionContext::default().ts_source_for_js_specifier(path)
}

pub fn resolve_path_alias(imp: &str, aliases: &[PathAlias], ts_base_dir: &str) -> String {
    ResolutionContext::default().resolve_path_alias(imp, aliases, ts_base_dir)
}

/// Directory index files the bundler tries (Go's sourceIndexes).
pub const SOURCE_INDEXES: [&str; 9] = [
    "index.tsx",
    "index.ts",
    "index.mts",
    "index.jsx",
    "index.js",
    "index.mjs",
    "index.cjs",
    "index.md",
    "index.mdx",
];

pub fn resolve_file_or_dir(path: &str) -> String {
    ResolutionContext::default().resolve_file_or_dir(path)
}

pub fn resolve_krate_package(importer_dir: &str, imp: &str) -> String {
    ResolutionContext::default().resolve_krate_package(importer_dir, imp)
}

/// Whether imp names a package or a baseUrl-relative path (not relative,
/// absolute, a URL or a #subpath import).
pub fn is_bare_specifier(imp: &str) -> bool {
    !imp.is_empty()
        && !imp.starts_with('.')
        && !imp.starts_with('/')
        && !imp.starts_with('#')
        && !imp.contains(':')
}

/// The Krate React compatibility module for a React ecosystem specifier.
pub fn react_compat_specifier(imp: &str) -> Option<&'static str> {
    match imp {
        "react" | "react-dom" | "react-dom/client" => Some("@krate/runtime/react"),
        "react/jsx-runtime" | "react/jsx-dev-runtime" => Some("@krate/runtime/react/jsx-runtime"),
        "@radix-ui/react-slot" => Some("@krate/runtime/slot"),
        _ => None,
    }
}

/// Whether path lies under a node_modules directory.
pub fn in_node_modules(path: &str) -> bool {
    fpath::to_slash(path).contains("/node_modules/")
}

/// Splits `./x.svg?raw` into its path and query (Go's splitImportQuery).
pub fn split_import_query(spec: &str) -> Option<(&str, &str)> {
    let i = spec.rfind('?')?;
    if i == 0 || i == spec.len() - 1 {
        return None;
    }
    Some((&spec[..i], &spec[i + 1..]))
}

/// What a data import (`./note.txt?raw`, `./logo.svg?url`) takes of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataQuery {
    /// Its text, as a string.
    Raw,
    /// The URL it is published at.
    Url,
}

/// The file and query of a data import, for its specifier and for the module
/// path it resolves to (the file's path with the same query: a component and
/// its `?raw` source are two modules).
pub fn data_query(path: &str) -> Option<(&str, DataQuery)> {
    let (file, query) = if let Some(f) = path.strip_suffix("?raw") {
        (f, DataQuery::Raw)
    } else {
        (path.strip_suffix("?url")?, DataQuery::Url)
    };
    (!file.is_empty()).then_some((file, query))
}

/// The file on disk of a module path.
pub fn file_of_module(path: &str) -> &str {
    data_query(path).map_or(path, |(file, _)| file)
}

/// The package name of a bare specifier (Go's packageNameOf).
pub fn package_name_of(spec: &str) -> String {
    let parts: Vec<&str> = spec.split('/').collect();
    if spec.starts_with('@') && parts.len() >= 2 {
        return format!("{}/{}", parts[0], parts[1]);
    }
    parts[0].to_string()
}

impl ResolutionContext {
    /// Go's resolveImport: relative paths, `krate/*` packages, `#imports` and
    /// node_modules. None picks the default (production client) conditions.
    pub fn resolve_import_with(
        &self,
        importer: &str,
        imp: &str,
        conds: Option<&Conditions>,
    ) -> String {
        let dir = fpath::dir(importer);
        if imp.starts_with('.') {
            let resolved = fpath::clean(&fpath::join2(&dir, imp));
            let ts = self.ts_source_for_js_specifier(&resolved);
            if !ts.is_empty() {
                return ts;
            }
            return self.resolve_file_or_dir(&resolved);
        }
        let r = self.resolve_krate_package(&dir, imp);
        if !r.is_empty() {
            return r;
        }
        let default;
        let conds = match conds {
            Some(c) => c,
            None => {
                default = Conditions::client(false);
                &default
            }
        };
        if imp.starts_with('#') {
            return self.package_import(&dir, imp, conds);
        }
        self.node_module_with(&dir, imp, conds)
    }

    /// Maps a TypeScript ESM import written with a JS extension to the TS source
    /// beside it (tsc under node16/nodenext/bundler), or "".
    pub fn ts_source_for_js_specifier(&self, path: &str) -> String {
        let alts: &[&str] = match fpath::ext(path).to_ascii_lowercase().as_str() {
            ".js" => &[".ts", ".tsx"],
            ".jsx" => &[".tsx"],
            ".mjs" => &[".mts"],
            ".cjs" => &[".cts"],
            _ => return String::new(),
        };
        let stem = &path[..path.len() - fpath::ext(path).len()];
        for ext in alts {
            let p = format!("{stem}{ext}");
            if self.exists(&p) {
                return p;
            }
        }
        String::new()
    }

    /// Resolves imp through tsconfig path aliases, or "" (Go's resolvePathAlias).
    pub fn resolve_path_alias(
        &self,
        imp: &str,
        aliases: &[PathAlias],
        ts_base_dir: &str,
    ) -> String {
        for alias in aliases {
            let prefix = alias.prefix.as_str();
            if let Some(prefix_base) = prefix.strip_suffix("/*") {
                if imp == prefix_base || imp.starts_with(&format!("{prefix_base}/")) {
                    let mut suffix = &imp[prefix_base.len()..];
                    if suffix.is_empty() {
                        suffix = "/";
                    }
                    for target in &alias.targets {
                        let mut tp = target.replacen('*', suffix, 1);
                        if !fpath::is_abs(&tp) {
                            tp = fpath::join2(ts_base_dir, &tp);
                        }
                        let tp = fpath::clean(&tp);
                        let ts = self.ts_source_for_js_specifier(&tp);
                        if !ts.is_empty() {
                            return ts;
                        }
                        let found = self.resolve_file_or_dir(&tp);
                        if !found.is_empty() {
                            return found;
                        }
                    }
                }
            } else if imp == prefix {
                for target in &alias.targets {
                    let mut tp = target.clone();
                    if !fpath::is_abs(&tp) {
                        tp = fpath::join2(ts_base_dir, &tp);
                    }
                    let found = self.resolve_file_or_dir(&fpath::clean(&tp));
                    if !found.is_empty() {
                        return found;
                    }
                }
            }
        }
        String::new()
    }

    /// An exact file, then the path plus each extension, then a directory index
    /// (Go's resolveFileOrDir); "" when nothing matches.
    pub fn resolve_file_or_dir(&self, path: &str) -> String {
        let mut is_dir = false;
        if self.exists(path) {
            if !self.stat_path(path).is_dir {
                return path.to_string();
            }
            is_dir = true;
        }
        for ext in SOURCE_EXTENSIONS {
            let c = format!("{path}{ext}");
            if self.exists(&c) {
                return c;
            }
        }
        if is_dir {
            for index in SOURCE_INDEXES {
                let c = fpath::join2(path, index);
                if self.exists(&c) {
                    return c;
                }
            }
        }
        String::new()
    }

    /// Resolves `krate/<name>` and `@krate/<name>` to an index file of
    /// node_modules/@krate/<name>, walking up from importer_dir.
    pub fn resolve_krate_package(&self, importer_dir: &str, imp: &str) -> String {
        let name = imp
            .strip_prefix("krate/")
            .or_else(|| imp.strip_prefix("@krate/"))
            .unwrap_or("");
        if name.is_empty() {
            return String::new();
        }
        let mut dir = importer_dir.to_string();
        loop {
            let pkg_dir = fpath::join(&[&dir, "node_modules", "@krate", name]);
            if self.stat_path(&pkg_dir).exists {
                for idx in ["index.tsx", "index.ts", "index.jsx", "index.js"] {
                    let c = fpath::join2(&pkg_dir, idx);
                    if self.exists(&c) {
                        return c;
                    }
                }
            }
            let parent = fpath::dir(&dir);
            if parent == dir {
                break;
            }
            dir = parent;
        }
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resolver_forgets_files_that_came_and_went() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let importer = root.join("page.tsx").to_string_lossy().into_owned();
        let (file, index) = (root.join("label.ts"), root.join("label/index.ts"));
        std::fs::create_dir(root.join("label")).unwrap();
        std::fs::write(&index, "").unwrap();
        let r = Resolver::new();
        let clone = r.clone();
        let label = || std::path::PathBuf::from(clone.resolve(&importer, "./label"));
        assert_eq!(label(), index);
        std::fs::write(&file, "").unwrap();
        assert!(r.saw_otherwise(&file, true));
        assert!(!r.saw_otherwise(&root.join("other.ts"), true));
        r.forget();
        assert_eq!(label(), file);
        assert!(!r.saw_otherwise(&file, true));
        std::fs::remove_file(&file).unwrap();
        assert!(r.saw_otherwise(&file, false));
        r.forget();
        assert_eq!(label(), index);
        // A directory that is gone, by its own name.
        assert!(r.saw_otherwise(&root.join("label"), false));
        assert!(!r.saw_otherwise(&root.join("lab"), false));
    }

    #[test]
    fn clone_shares_memo_and_clear_memo_detaches() {
        let mut a = Resolver::new();
        a.virtual_modules
            .insert("virtual:mod".into(), "/abs/virtual.ts".into());
        let b = a.clone();
        assert_eq!(a.resolve("/app/src/a.ts", "virtual:mod"), "/abs/virtual.ts");
        assert_eq!(b.memo.read().unwrap().len(), 1);

        let mut c = a.clone();
        c.clear_memo();
        assert_eq!(c.memo.read().unwrap().len(), 0);
        assert_eq!(a.memo.read().unwrap().len(), 1);
    }
}
