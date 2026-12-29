//! Runtime tiers: which runtime a module runs on, chosen from what its code
//! uses, cheapest first.
//!
//! ```text
//! Krate     source components (React source included), compiled to signals
//! Preact    compiled npm packages built against React, and local modules
//!           that use them, in isolated islands
//! React     react-reconciler libraries and packages in react.islands, in
//!           real React islands (server-rendered unless they draw through
//!           a reconciler)
//! ```
//!
//! Packages are classified from their package.json: a dependency (or peer
//! dependency) on a reconciler library, or a listing in `react.islands`,
//! means real React; one on `react` or `react-dom` means the package was
//! built against React and runs on Preact; anything else is plain
//! JavaScript bundled with the page.
//!
//! A local module that imports from a React-tier package (or a local module
//! of that tier) is an island module of the same tier; a Preact-tier hook
//! (`useX`) imported from a local island module makes the importer Preact
//! too. Pages and layouts are never islands: what they render from an
//! island module becomes an island inside them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use krate_frontend::Resolver;
use krate_frontend::graph::{BindingKind, ImportKind, module_info};
use krate_frontend::resolve::in_node_modules;
use oxc_parser::Parser;
use rustc_hash::FxHashMap;

/// A runtime tier.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum Tier {
    /// The Krate runtime: the code is compiled to signals.
    Krate,
    /// A Preact island.
    Preact,
    /// A real React island.
    React,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Krate => "krate",
            Tier::Preact => "preact",
            Tier::React => "react",
        }
    }
}

/// Packages that need React's reconciler.
const RECONCILERS: &[&str] = &["react-reconciler", "@react-three/fiber", "react-konva"];

/// What a package is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageInfo {
    pub name: String,
    pub root: PathBuf,
    pub tier: Tier,
    /// Built against React (Preact or React tier).
    pub react: bool,
}

/// What one module imports, resolved.
#[derive(Clone, Debug, Default)]
struct ModuleImports {
    client: bool,
    motion_island: bool,
    // Imported values used to select a JSX tag outside a direct JSX member.
    selectors: BTreeSet<String>,
    server_marker: bool,
    /// Static imports: (resolved path, binding names imported, "default"
    /// and "*" included).
    imports: Vec<(String, Vec<String>)>,
    /// Every specifier, requires and `import()` included.
    specifiers: Vec<String>,
    /// Every resolved target, requires and `import()` included.
    targets: Vec<String>,
}

/// React itself (or its renderers), as imported.
pub fn is_react_specifier(spec: &str) -> bool {
    matches!(spec, "react" | "react-dom" | "react-reconciler")
        || spec.starts_with("react/")
        || spec.starts_with("react-dom/")
        || spec.starts_with("react-reconciler/")
}

/// Who reads a module with inline server actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineReader {
    /// Build-time evaluation: actions are their endpoint URLs.
    Eval,
    /// Client bundles: the runtime's action proxy.
    Client,
    /// Server bundles: the call that seals captured values.
    Server,
}

type GeneratedSource = Arc<Result<String, Vec<krate_diag::Diagnostic>>>;

/// Tier analysis with caches shared by all pages (`Send + Sync`).
pub struct TierAnalyzer {
    resolver: Resolver,
    /// Packages listed in `react.islands`.
    react_islands: Vec<String>,
    packages: RwLock<FxHashMap<PathBuf, Option<Arc<PackageInfo>>>>,
    modules: RwLock<FxHashMap<String, Arc<ModuleImports>>>,
    tiers: RwLock<FxHashMap<String, Tier>>,
    reaches: RwLock<FxHashMap<String, bool>>,
    package_reaches: RwLock<FxHashMap<String, bool>>,
    server_only: RwLock<FxHashMap<String, bool>>,
    server_marker: RwLock<FxHashMap<String, bool>>,
    server_only_module: RwLock<FxHashMap<String, bool>>,
    file_cache: RwLock<FxHashMap<String, Arc<String>>>,
    /// Raised by every invalidation. What was worked out before one is not
    /// kept after it: a build that runs meanwhile read the old files.
    generation: AtomicU64,
    /// The exports of project modules, as re-exports are followed.
    exports: RwLock<FxHashMap<String, Arc<crate::islands::ModuleExports>>>,
    /// Modules that are not read as they are (Markdown).
    sources: Option<Arc<dyn crate::sources::ModuleSource>>,
    /// What `sources` returned, kept until the module is released: one
    /// compilation reads a module several times, and rendering Markdown
    /// costs more than the rest of a small page. Only a build's own
    /// analyzer keeps it (see [`Self::with_source_memo`]).
    generated: Option<RwLock<FxHashMap<String, GeneratedSource>>>,
    /// Server action modules and the runtime module their proxies import.
    actions: Option<(Arc<crate::actions::ActionRegistry>, String)>,
    /// The project's directory, which names made of paths leave out.
    root: Option<PathBuf>,
    /// The project whose JSX names its source, in a dev build with source
    /// locations (see [`krate_frontend::jsxsrc`]).
    located: Option<PathBuf>,
}

impl std::fmt::Debug for TierAnalyzer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TierAnalyzer").finish_non_exhaustive()
    }
}

impl TierAnalyzer {
    pub fn new(resolver: Resolver, react_islands: Vec<String>) -> Self {
        TierAnalyzer {
            sources: None,
            generated: None,
            generation: AtomicU64::new(0),
            actions: None,
            root: None,
            located: None,
            resolver,
            react_islands,
            packages: RwLock::default(),
            modules: RwLock::default(),
            tiers: RwLock::default(),
            reaches: RwLock::default(),
            package_reaches: RwLock::default(),
            server_only: RwLock::default(),
            server_marker: RwLock::default(),
            server_only_module: RwLock::default(),
            file_cache: RwLock::default(),
            exports: RwLock::default(),
        }
    }

    pub fn resolver(&self) -> &Resolver {
        &self.resolver
    }

    /// Sets the project's directory (see [`Self::stable_path`]).
    pub fn with_root(mut self, root: &Path) -> Self {
        self.root = Some(root.to_path_buf());
        self
    }

    /// The path of a module from the project's directory, with `/`: what ids
    /// and class names are made of, so a copy of the project in another
    /// directory gives the same files.
    pub fn stable_path(&self, path: &str) -> String {
        let file = Path::new(path);
        let real = self
            .root
            .as_deref()
            .and_then(|r| krate_diag::paths::canonicalize(r).ok());
        for root in self.root.iter().chain(&real) {
            if let Ok(rel) = file.strip_prefix(root) {
                return rel.to_string_lossy().replace('\\', "/");
            }
        }
        // A workspace package beside the project.
        let Some(root) = real.or_else(|| self.root.clone()) else {
            return path.to_owned();
        };
        let shared = root
            .components()
            .zip(file.components())
            .take_while(|(a, b)| a == b)
            .count();
        if shared == 0 {
            return path.to_owned();
        }
        let up = root.components().count() - shared;
        let rest: PathBuf = file.components().skip(shared).collect();
        format!("{}{}", "../".repeat(up), rest.to_string_lossy()).replace('\\', "/")
    }

    /// Keeps a value worked out since `generation`, unless files changed.
    fn keep<K: std::hash::Hash + Eq, V>(
        &self,
        map: &RwLock<FxHashMap<K, V>>,
        generation: u64,
        entries: impl IntoIterator<Item = (K, V)>,
    ) {
        let mut map = map.write().expect("analysis");
        // Read with the map locked: an invalidation raises it first and
        // clears the map after.
        if self.generation.load(Ordering::SeqCst) == generation {
            map.extend(entries);
        }
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// Files were added or removed: imports may resolve to others.
    pub fn invalidate_resolution(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        // They hold the targets of their imports.
        self.modules.write().expect("modules").clear();
        self.package_reaches
            .write()
            .expect("package reaches")
            .clear();
        self.exports.write().expect("exports").clear();
        self.invalidate(&[]);
    }

    /// Evicts cached module imports for `paths` and clears derived tier maps
    /// while keeping parsed `node_modules` package metadata warm across dev builds.
    pub fn invalidate(&self, paths: &[PathBuf]) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let mut mods = self.modules.write().expect("modules");
        let mut files = self.file_cache.write().expect("file_cache");
        let mut exports = self.exports.write().expect("exports");
        for p in paths {
            let s = p.to_string_lossy();
            mods.remove(s.as_ref());
            files.remove(s.as_ref());
            exports.remove(s.as_ref());
        }
        drop(exports);
        drop(files);
        drop(mods);
        self.tiers.write().expect("tiers").clear();
        self.reaches.write().expect("reaches").clear();
        self.server_only.write().expect("server_only").clear();
        self.server_marker.write().expect("server_marker").clear();
        self.server_only_module
            .write()
            .expect("server_only_module")
            .clear();
    }

    /// Reads each generated module once until it is released. For analyzers
    /// that live for one build: a dev session's would miss changes to the
    /// files a Markdown module embeds.
    pub fn with_source_memo(mut self) -> Self {
        self.generated = Some(RwLock::default());
        self
    }

    /// Forgets what is cached for modules nothing will read again. A later
    /// read computes the same values.
    pub(crate) fn release<'p>(&self, paths: impl Iterator<Item = &'p str>) {
        let mut modules = self.modules.write().expect("modules");
        let mut files = self.file_cache.write().expect("file_cache");
        let mut exports = self.exports.write().expect("exports");
        let mut tiers = self.tiers.write().expect("tiers");
        let mut server_only = self.server_only_module.write().expect("server_only_module");
        let mut markers = self.server_marker.write().expect("server_marker");
        let mut generated = self
            .generated
            .as_ref()
            .map(|g| g.write().expect("generated"));
        for p in paths {
            modules.remove(p);
            files.remove(p);
            exports.remove(p);
            tiers.remove(p);
            server_only.remove(p);
            markers.remove(p);
            if let Some(g) = &mut generated {
                g.remove(p);
            }
        }
    }

    /// Clears every cached entry (e.g. after lockfile or action registry changes).
    pub fn invalidate_all(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.packages.write().expect("packages").clear();
        self.modules.write().expect("modules").clear();
        self.tiers.write().expect("tiers").clear();
        self.reaches.write().expect("reaches").clear();
        self.package_reaches
            .write()
            .expect("package reaches")
            .clear();
        self.server_only.write().expect("server_only").clear();
        self.server_marker.write().expect("server_marker").clear();
        self.server_only_module
            .write()
            .expect("server_only_module")
            .clear();
        self.file_cache.write().expect("file_cache").clear();
        self.exports.write().expect("exports").clear();
    }

    /// Explicit server-only markers in the static graph of a page/layout
    /// opt it into server rendering. Stop at client boundaries: a forbidden
    /// import within a client component cannot be repaired by changing its parent.
    pub(crate) fn reaches_server_marker(&self, path: &str) -> bool {
        if let Some(&found) = self.server_marker.read().expect("server_marker").get(path) {
            return found;
        }
        let generation = self.generation();
        let mut seen = BTreeSet::new();
        let mut pending = vec![path.to_owned()];
        let mut found = false;
        while let Some(file) = pending.pop() {
            if !seen.insert(file.clone()) || in_node_modules(&file) || !is_script(&file) {
                continue;
            }
            let imports = self.imports_of(&file);
            if imports.client {
                continue;
            }
            if imports.server_marker {
                found = true;
                break;
            }
            pending.extend(imports.imports.iter().map(|(target, _)| target.clone()));
        }
        self.keep(&self.server_marker, generation, [(path.to_owned(), found)]);
        found
    }

    /// Reports whether a local module transitively imports `server-only`,
    /// a `node:*` / Node server builtin, or a server-only DB driver, meaning
    /// it cannot be bundled into a browser client island.
    pub fn reaches_server_only(&self, path: &str) -> bool {
        if let Some(&cached) = self.server_only.read().expect("server_only").get(path) {
            return cached;
        }
        let generation = self.generation();
        let mut seen = BTreeSet::new();
        let mut pending = vec![path.to_owned()];
        let mut found = false;
        while let Some(file) = pending.pop() {
            if !seen.insert(file.clone()) || in_node_modules(&file) || !is_script(&file) {
                continue;
            }
            let imports = self.imports_of(&file);
            if imports
                .specifiers
                .iter()
                .any(|s| is_server_only_specifier(s))
            {
                found = true;
                break;
            }
            for target in &imports.targets {
                if !in_node_modules(target) && is_script(target) && !seen.contains(target) {
                    pending.push(target.clone());
                }
            }
        }
        self.keep(&self.server_only, generation, [(path.to_owned(), found)]);
        found
    }

    /// Reports whether a module needs the server when it runs: it, or a
    /// module or package it imports, imports a Node built-in, or project code
    /// reads an environment variable that `defines` does not make public.
    /// Client components are not followed: they run in the browser.
    pub(crate) fn needs_server(&self, path: &str, defines: &crate::defines::Defines) -> bool {
        // Enough to find the entry of a driver; a package that needs more is
        // taken to run anywhere.
        const PACKAGE_FILES: usize = 300;
        let mut seen = BTreeSet::new();
        let mut packages = 0;
        let mut pending = std::collections::VecDeque::from([path.to_owned()]);
        while let Some(file) = pending.pop_front() {
            if !seen.insert(file.clone()) || !is_script(&file) {
                continue;
            }
            let package = in_node_modules(&file);
            packages += usize::from(package);
            if packages > PACKAGE_FILES {
                return false;
            }
            let imports = self.imports_of(&file);
            if imports.client {
                continue;
            }
            let built_in = |s: &String| krate_frontend::resolve::is_node_builtin(s);
            if imports.specifiers.iter().any(built_in)
                || !package
                    && self
                        .read_module(&file)
                        .is_ok_and(|s| crate::defines::reads_private(&s, defines))
            {
                return true;
            }
            // Krate's own packages have entries for both sides.
            let krate = |t: &str| {
                self.metadata(t)
                    .is_some_and(|p| p.name.starts_with("@krate/"))
            };
            pending.extend(
                imports
                    .imports
                    .iter()
                    .map(|(target, _)| target)
                    .filter(|t| !krate(t))
                    .cloned(),
            );
        }
        false
    }

    /// Reads modules the embedder compiles (Markdown) through `sources`.
    pub fn with_sources(mut self, sources: Option<Arc<dyn crate::sources::ModuleSource>>) -> Self {
        self.sources = sources;
        self
    }

    /// Reads `"use server"` modules as their client proxies, which import
    /// `__krateAction` from `runtime`: action code never enters a page or
    /// island bundle.
    pub fn with_actions(
        mut self,
        actions: Option<Arc<crate::actions::ActionRegistry>>,
        runtime: String,
    ) -> Self {
        self.actions = actions.filter(|a| !a.is_empty()).map(|a| (a, runtime));
        self
    }

    /// Marks the JSX of the project at `root` with its source (see
    /// [`krate_frontend::jsxsrc`]). `krate dev` only.
    pub fn with_source_locations(mut self, root: Option<PathBuf>) -> Self {
        self.located = root;
        self
    }

    /// `source` with its source marks, when it is the text of a project
    /// file and the build has source locations.
    pub fn locate(&self, path: &str, source: &str) -> Option<String> {
        let root = self.located.as_deref()?;
        if !is_script(path) || in_node_modules(path) {
            return None;
        }
        let file = Path::new(path);
        let rel = krate_frontend::jsxsrc::rel_path(root, file)?;
        // Positions in a text that is not the file's name nothing.
        if self.read_raw_file(path).ok()? != source {
            return None;
        }
        krate_frontend::jsxsrc::annotate(file, source, &rel)
    }

    /// The file at `path` as the build compiles it: with its source marks.
    pub(crate) fn read_file(&self, path: &str) -> Result<String, Vec<krate_diag::Diagnostic>> {
        let text = self.read_raw_file(path)?;
        Ok(self.locate(path, &text).unwrap_or(text))
    }

    /// Whether the build has source locations.
    pub(crate) fn locates(&self) -> bool {
        self.located.is_some()
    }

    /// The server action registry, if the build has actions.
    pub fn actions(&self) -> Option<&Arc<crate::actions::ActionRegistry>> {
        self.actions.as_ref().map(|(a, _)| a)
    }

    /// `src` (the file at `path`) with its inline server actions replaced
    /// for `reader` (see [`crate::inline_actions`]); None when it has none.
    pub fn inline_actions(&self, path: &str, src: &str, reader: InlineReader) -> Option<String> {
        let (reg, runtime) = self.actions.as_ref()?;
        let base = reg.base_path().to_owned();
        let mode = match reader {
            InlineReader::Eval => crate::inline_actions::Mode::Url(&base),
            InlineReader::Client => crate::inline_actions::Mode::Proxy(runtime),
            InlineReader::Server => crate::inline_actions::Mode::Server,
        };
        reg.inline_text(path, src, mode)
    }

    /// The source of a module: the embedder's for the modules it compiles,
    /// else the file. Errors are the module's diagnostics.
    /// Cached check for whether `path` is a server-only module (no `"use client"`
    /// directive and either reaches server-only imports or has no direct client
    /// package import).
    pub(crate) fn is_server_only_module(&self, path: &str, source: &str) -> bool {
        if let Some(&cached) = self
            .server_only_module
            .read()
            .expect("server_only_module")
            .get(path)
        {
            return cached;
        }
        let generation = self.generation();
        let v = crate::islands::is_server_only_module(self, path, source);
        self.keep(&self.server_only_module, generation, [(path.to_owned(), v)]);
        v
    }

    /// The text of a project file the last builds read, while it is kept.
    pub fn cached_file(&self, path: &str) -> Option<Arc<String>> {
        self.file_cache
            .read()
            .expect("file_cache")
            .get(path)
            .cloned()
    }

    /// Reads a file from disk with per-build in-memory caching (bypasses action proxies).
    pub(crate) fn read_raw_file(&self, path: &str) -> Result<String, Vec<krate_diag::Diagnostic>> {
        if let Some(cached) = self.file_cache.read().expect("file_cache").get(path) {
            return Ok((**cached).clone());
        }
        let generation = self.generation();
        let text = std::fs::read_to_string(path).map_err(|e| {
            vec![krate_diag::Diagnostic::error(format!(
                "cannot read {path}: {e}"
            ))]
        })?;
        let kept = (path.to_owned(), Arc::new(text.clone()));
        self.keep(&self.file_cache, generation, [kept]);
        Ok(text)
    }

    /// Whether the build reads another text for a script than its file has.
    pub(crate) fn replaces(&self, path: &str) -> bool {
        let sources = self.sources.as_ref();
        // Markdown always is another text, which takes work to make.
        sources.is_some_and(|s| !crate::sources::is_markdown(path) && s.load(path).is_some())
    }

    pub fn read_module(&self, path: &str) -> Result<String, Vec<krate_diag::Diagnostic>> {
        if let Some((reg, runtime)) = &self.actions
            && let Some(m) = reg.get(path)
        {
            return Ok(reg.proxy_module(m, runtime));
        }
        if let Some(sources) = &self.sources {
            if let Some(memo) = &self.generated
                && let Some(r) = memo.read().expect("generated").get(path)
            {
                return (**r).clone();
            }
            if let Some(r) = sources.load(path) {
                if let Some(memo) = &self.generated {
                    memo.write()
                        .expect("generated")
                        .insert(path.to_owned(), Arc::new(r.clone()));
                }
                return r;
            }
        }
        self.read_file(path)
    }

    /// What the module at `path` exports. Each import of a name from a
    /// barrel asks this of the barrel and of the modules behind it.
    pub(crate) fn exports_of(&self, path: &str) -> Arc<crate::islands::ModuleExports> {
        if let Some(e) = self.exports.read().expect("exports").get(path) {
            return e.clone();
        }
        let generation = self.generation();
        let e = Arc::new(
            self.read_module(path)
                .map(|source| crate::islands::ModuleExports::parse(path, &source))
                .unwrap_or_default(),
        );
        self.keep(&self.exports, generation, [(path.to_owned(), e.clone())]);
        e
    }

    /// Resolves an import to a file path.
    pub fn resolve(&self, importer: &str, spec: &str) -> Option<String> {
        self.resolver.try_resolve(importer, spec)
    }

    /// The package a resolved file belongs to, when it is under
    /// node_modules.
    pub fn package_of(&self, path: &str) -> Option<Arc<PackageInfo>> {
        let p = self.metadata(path)?;
        // Source packages can import React hooks directly. Only infer
        // undeclared runtime requirements from compiled JavaScript.
        if p.react
            || path.ends_with(".tsx")
            || path.ends_with(".ts")
            || matches!(
                p.name.as_str(),
                "react" | "react-dom" | "scheduler" | "preact" | "react-reconciler"
            )
            || !self.package_uses_react(path, &p.root)
        {
            return Some(p);
        }
        Some(Arc::new(PackageInfo {
            react: true,
            tier: Tier::Preact,
            ..(*p).clone()
        }))
    }

    /// Whether `path` is in an installed package of components written for
    /// the Krate runtime: compiled code, which does not tell its client
    /// components from the others.
    pub(crate) fn is_runtime_package(&self, path: &str) -> bool {
        if !in_node_modules(path) || crate::client::is_krate_package_source(self, path) {
            return false;
        }
        let Some(package) = self.package_of(path) else {
            return false;
        };
        if package.tier != Tier::Krate
            || matches!(
                package.name.as_str(),
                "@krate/runtime" | "@krate/core" | "@krate/plugin" | "@krate/auth"
            )
        {
            return false;
        }
        let mut seen = BTreeSet::new();
        let mut pending = vec![path.to_owned()];
        while let Some(file) = pending.pop() {
            if !is_script(&file) || !seen.insert(file.clone()) {
                continue;
            }
            let imports = self.imports_of(&file);
            if imports.specifiers.iter().any(|s| {
                s == "@krate/runtime"
                    || s.starts_with("@krate/runtime/") && !s.starts_with("@krate/runtime/server")
            }) {
                return true;
            }
            pending.extend(
                imports
                    .targets
                    .iter()
                    .filter(|t| self.package_of(t).is_some_and(|p| p.root == package.root))
                    .cloned(),
            );
        }
        false
    }

    fn package_uses_react(&self, path: &str, root: &Path) -> bool {
        if let Some(&cached) = self
            .package_reaches
            .read()
            .expect("package reachability")
            .get(path)
        {
            return cached;
        }
        let generation = self.generation();
        let reaches = self.scan_package(path, root);
        self.keep(
            &self.package_reaches,
            generation,
            [(path.to_owned(), reaches)],
        );
        reaches
    }

    fn scan_package(&self, path: &str, root: &Path) -> bool {
        let mut pending = vec![path.to_owned()];
        let mut seen = std::collections::BTreeSet::new();
        while let Some(file) = pending.pop() {
            if !seen.insert(file.clone()) {
                continue;
            }
            let imports = self.imports_of(&file);
            if imports.specifiers.iter().any(|s| is_react_specifier(s)) {
                return true;
            }
            pending.extend(
                imports
                    .targets
                    .iter()
                    .filter(|t| {
                        if !is_script(t) {
                            return false;
                        }
                        if Path::new(t).starts_with(root) {
                            return true;
                        }
                        // A compiled wrapper can delegate to another React package
                        // without declaring React as its own peer.
                        self.metadata(t)
                            .is_some_and(|p| p.react && p.tier == Tier::Preact)
                    })
                    .cloned(),
            );
        }
        false
    }

    fn metadata(&self, path: &str) -> Option<Arc<PackageInfo>> {
        if !in_node_modules(path) {
            return None;
        }
        let mut dir = Path::new(path).parent();
        while let Some(d) = dir {
            if d.file_name().is_some_and(|n| n == "node_modules") {
                return None;
            }
            let pj = d.join("package.json");
            if pj.is_file() {
                if let Some(cached) = self.packages.read().expect("packages").get(d) {
                    return cached.clone();
                }
                let info = self.read_package(d, &pj).map(Arc::new);
                // Subpath package.json files ({"type":"module"}) have no
                // name; the package is further up.
                if info.is_none() {
                    dir = d.parent();
                    continue;
                }
                self.packages
                    .write()
                    .expect("packages")
                    .insert(d.to_path_buf(), info.clone());
                return info;
            }
            dir = d.parent();
        }
        None
    }

    fn read_package(&self, root: &Path, pj: &Path) -> Option<PackageInfo> {
        let text = std::fs::read_to_string(pj).ok()?;
        let json: serde_json::Value = serde_json::from_str(&text).ok()?;
        let name = json.get("name")?.as_str()?.to_owned();
        let mut deps = Vec::new();
        for key in ["dependencies", "peerDependencies"] {
            if let Some(obj) = json.get(key).and_then(|v| v.as_object()) {
                deps.extend(obj.keys().cloned());
            }
        }
        let has = |n: &str| deps.iter().any(|d| d == n);
        let listed = self.react_islands.contains(&name);
        let reconciler =
            RECONCILERS.contains(&name.as_str()) || RECONCILERS.iter().any(|r| has(r)) || listed;
        // React itself, react-dom and their internals are not islands.
        let is_react = matches!(
            name.as_str(),
            "react" | "react-dom" | "scheduler" | "preact" | "react-reconciler"
        );
        let react = !is_react && (has("react") || has("react-dom") || reconciler);
        let tier = if is_react {
            Tier::Krate
        } else if reconciler {
            Tier::React
        } else if react {
            Tier::Preact
        } else {
            Tier::Krate
        };
        Some(PackageInfo {
            name,
            root: root.to_path_buf(),
            tier,
            react,
        })
    }

    /// The files a module's imports resolve to.
    pub fn import_targets(&self, path: &str) -> Vec<String> {
        self.imports_of(path).targets.clone()
    }

    /// The static imports of a module: (resolved path, names imported).
    pub(crate) fn static_imports(&self, path: &str) -> Vec<(String, Vec<String>)> {
        self.imports_of(path).imports.clone()
    }

    pub(crate) fn selects_component(&self, path: &str) -> bool {
        !self.imports_of(path).selectors.is_empty()
    }

    // Follow static value edges through local wrappers. Stop at package
    // boundaries and at server-only imports, and tolerate import cycles.
    pub(crate) fn client_dependency_tier(&self, path: &str) -> Tier {
        if self.reaches_server_only(path) {
            return Tier::Krate;
        }
        let mut pending = vec![path.to_owned()];
        let mut seen = BTreeSet::new();
        let mut required = Tier::Krate;
        while let Some(file) = pending.pop() {
            if !seen.insert(file.clone()) {
                continue;
            }
            for (target, names) in &self.imports_of(&file).imports {
                if names.is_empty() || in_node_modules(target) || !is_script(target) {
                    continue;
                }
                let tier = self.module_tier(target);
                required = required.max(tier);
                if tier == Tier::Krate {
                    pending.push(target.clone())
                }
                if required == Tier::React {
                    return required;
                }
            }
        }
        required
    }

    /// Whether a module starts with "use client".
    pub(crate) fn is_client_module(&self, path: &str) -> bool {
        self.imports_of(path).client
    }

    /// Reports whether `path` directly imports React/Preact or any `node_modules`
    /// package with a non-Krate tier other than `lucide-react` (which server
    /// components render directly).
    pub fn has_direct_client_package_import(&self, path: &str) -> bool {
        let imports = self.imports_of(path);
        if imports.specifiers.iter().any(|s| is_react_specifier(s)) {
            return true;
        }
        imports.targets.iter().any(|target| {
            in_node_modules(target)
                && self
                    .package_of(target)
                    .is_some_and(|pkg| pkg.tier != Tier::Krate && pkg.name != "lucide-react")
        })
    }

    fn imports_of(&self, path: &str) -> Arc<ModuleImports> {
        if let Some(m) = self.modules.read().expect("modules").get(path) {
            return m.clone();
        }
        let generation = self.generation();
        let mut out = ModuleImports::default();
        if let Ok(source) = self.read_module(path) {
            krate_frontend::with_allocator(|alloc| {
                let st = crate::islands::source_type(path);
                let ret = Parser::new(alloc, &source, st).parse();
                if !ret.diagnostics.has_errors() {
                    out.client = ret
                        .program
                        .directives
                        .iter()
                        .any(|d| d.directive == "use client");
                    if !in_node_modules(path) && source.contains('<') && source.contains("const") {
                        out.selectors = crate::islands::indirect_imports(&ret.program);
                    }
                    let info = module_info(&ret.program, &source, path);
                    for r in &info.imports {
                        // An import only types refer to is erased, never
                        // resolved (TypeScript's import elision).
                        if r.elided {
                            continue;
                        }
                        if !r.type_only {
                            out.specifiers.push(r.specifier.clone());
                            if !is_react_specifier(&r.specifier)
                                && let Some(t) = self.resolve(path, &r.specifier)
                            {
                                out.targets.push(t);
                            }
                        }
                        if r.type_only
                            || !matches!(
                                r.kind,
                                ImportKind::Static
                                    | ImportKind::ReexportNamed
                                    | ImportKind::ReexportAll
                                    | ImportKind::SideEffect
                            )
                        {
                            continue;
                        }
                        out.server_marker |= r.specifier == "server-only";
                        let Some(target) = self.resolve(path, &r.specifier) else {
                            continue;
                        };
                        // Motion's React hooks and components use its Preact adapter.
                        // Keep vanilla engine calls and native Krate modules on signals.
                        if out.client
                            && r.specifier == "@krate/motion"
                            && r.kind == ImportKind::Static
                            && r.value_bindings().any(|b| {
                                b.kind == BindingKind::Namespace
                                    || is_hook_name(&b.imported)
                                    || matches!(
                                        b.imported.as_str(),
                                        "motion"
                                            | "m"
                                            | "AnimatePresence"
                                            | "Reorder"
                                            | "LazyMotion"
                                            | "LayoutGroup"
                                            | "MotionConfig"
                                    )
                            })
                        {
                            out.motion_island =
                                self.resolve(path, "@krate/motion/island").is_some();
                        }
                        let names = r
                            .bindings
                            .iter()
                            .filter(|b| !b.type_only)
                            .map(|b| match b.kind {
                                BindingKind::Named => b.imported.clone(),
                                BindingKind::Default => "default".into(),
                                BindingKind::Namespace => "*".into(),
                            })
                            .collect();
                        out.imports.push((target, names));
                    }
                }
            });
        }
        let out = Arc::new(out);
        self.keep(&self.modules, generation, [(path.to_owned(), out.clone())]);
        out
    }

    /// Whether a module imports React (or a renderer), directly or through
    /// what it imports: such a module needs its own copy in each kind of
    /// island, the rest is shared.
    pub fn reaches_react(&self, path: &str) -> bool {
        let generation = self.generation();
        let mut stack = vec![path.to_owned()];
        let mut seen = std::collections::BTreeSet::new();
        let mut order = Vec::new();
        // Depth-first over the import graph; a cycle reads as "no" for the
        // node being visited, decided by the rest.
        while let Some(p) = stack.pop() {
            if !seen.insert(p.clone()) {
                continue;
            }
            if let Some(r) = self.reaches.read().expect("reaches").get(&p) {
                if *r {
                    return true;
                }
                continue;
            }
            let imports = self.imports_of(&p);
            if imports.specifiers.iter().any(|s| is_react_specifier(s)) {
                self.keep(&self.reaches, generation, [(p, true)]);
                return true;
            }
            order.push(p);
            stack.extend(imports.targets.iter().cloned());
        }
        self.keep(
            &self.reaches,
            generation,
            order.into_iter().map(|p| (p, false)),
        );
        false
    }

    /// The react-reconciler renderer a resolved module reaches, by package
    /// name: the first package found (depth first, in import order) whose
    /// code imports `react-reconciler`, or that is one of [`RECONCILERS`].
    /// Such a renderer draws in the browser (a canvas, WebGL), so a React
    /// island that uses one is not rendered on the server.
    pub fn reconciler_reached(&self, path: &str) -> Option<String> {
        let mut stack = vec![path.to_owned()];
        let mut seen = std::collections::BTreeSet::new();
        while let Some(p) = stack.pop() {
            if !seen.insert(p.clone()) {
                continue;
            }
            let package = self.metadata(&p);
            if let Some(pkg) = &package
                && pkg.name != "react-reconciler"
                && RECONCILERS.contains(&pkg.name.as_str())
            {
                return Some(pkg.name.clone());
            }
            let imports = self.imports_of(&p);
            if imports
                .specifiers
                .iter()
                .any(|s| s == "react-reconciler" || s.starts_with("react-reconciler/"))
            {
                return Some(package.map_or(p, |pkg| pkg.name.clone()));
            }
            stack.extend(
                imports
                    .targets
                    .iter()
                    .rev()
                    .filter(|t| is_script(t))
                    .cloned(),
            );
        }
        None
    }

    /// The tier of a resolved import target: a package's tier, or a local
    /// module's.
    pub fn tier_of_target(&self, path: &str) -> Tier {
        match self.package_of(path) {
            Some(p) => p.tier,
            None if in_node_modules(path) => Tier::Krate,
            None => self.module_tier(path),
        }
    }

    /// Local inputs that determine the tiers of a page's imports.
    pub(crate) fn local_inputs(&self, mut pending: Vec<String>) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        while let Some(file) = pending.pop() {
            if seen.insert(file.clone()) && is_script(&file) {
                for (target, _) in &self.imports_of(&file).imports {
                    let file = krate_frontend::resolve::file_of_module(target);
                    if !in_node_modules(file)
                        && (is_script(target)
                            || crate::client::is_asset(target)
                            || target.ends_with(".json"))
                    {
                        pending.push(file.to_owned());
                    }
                }
            }
        }
        seen
    }

    /// The tier of a local (non-entry) module.
    pub fn module_tier(&self, path: &str) -> Tier {
        use petgraph::{algo::kosaraju_scc, graph::DiGraph, visit::EdgeRef};
        if let Some(t) = self.tiers.read().expect("tiers").get(path) {
            return *t;
        }
        let generation = self.generation();
        let mut graph = DiGraph::new();
        let start = graph.add_node(Tier::Krate);
        let mut clients = FxHashMap::default();
        let mut ids = BTreeMap::from([(path.to_owned(), start)]);
        let mut pending = vec![path.to_owned()];
        while let Some(file) = pending.pop() {
            let from = ids[&file];
            let imports = self.imports_of(&file);
            if imports.motion_island {
                graph[from] = Tier::Preact;
            }
            for (target, names) in &imports.imports {
                if let Some(package) = self.package_of(target) {
                    graph[from] = graph[from].max(package.tier);
                } else if !in_node_modules(target) && is_script(target) {
                    let to = *ids.entry(target.clone()).or_insert_with(|| {
                        pending.push(target.clone());
                        graph.add_node(Tier::Krate)
                    });
                    graph.add_edge(
                        from,
                        to,
                        names.iter().any(|n| is_hook_name(n) || n == "*")
                            || (!imports.selectors.is_empty()
                                && imports.selectors.iter().any(|spec| {
                                    self.resolve(&file, spec).as_deref() == Some(target)
                                })
                                && !self.reaches_server_only(&file)),
                    );
                }
            }
            if imports.client {
                clients.insert(from, file);
            }
        }
        // Dependencies first. Preact crosses only hook and namespace edges,
        // so members of a cycle can have different final tiers.
        for group in kosaraju_scc(&graph) {
            loop {
                let mut changed = false;
                for &id in &group {
                    let tier =
                        graph
                            .edges(id)
                            .fold(graph[id], |tier, edge| match graph[edge.target()] {
                                Tier::Preact if !edge.weight() => tier,
                                // A "use client" provider with a local Preact child
                                // renders in Preact (islands::boundary_tier). Its
                                // client hook consumers must use the same renderer.
                                Tier::Krate
                                    if *edge.weight()
                                        && clients.contains_key(&edge.target())
                                        && graph
                                            .neighbors(edge.target())
                                            .any(|child| graph[child] == Tier::Preact)
                                        && clients.get(&id).is_some_and(|file| {
                                            !self.reaches_server_only(file)
                                        }) =>
                                {
                                    tier.max(Tier::Preact)
                                }
                                t => tier.max(t),
                            });
                    changed |= tier != graph[id];
                    graph[id] = tier;
                }
                if !changed {
                    break;
                }
            }
        }
        let found = ids.into_iter().map(|(p, id)| (p, graph[id]));
        self.keep(&self.tiers, generation, found);
        graph[start]
    }
}

/// Specifiers that only work on Node / the server and can never run in a browser.
fn is_server_only_specifier(spec: &str) -> bool {
    spec == "server-only"
        || spec.starts_with("node:")
        || matches!(
            spec,
            "fs" | "fs/promises"
                | "os"
                | "net"
                | "tls"
                | "dns"
                | "dgram"
                | "http"
                | "https"
                | "http2"
                | "child_process"
                | "worker_threads"
                | "async_hooks"
                | "perf_hooks"
                | "postgres"
                | "pg"
                | "mysql2"
                | "better-sqlite3"
        )
}

/// `useX`.
pub fn is_hook_name(n: &str) -> bool {
    n.strip_prefix("use")
        .and_then(|r| r.chars().next())
        .is_some_and(|c| c.is_ascii_uppercase())
}

/// A JavaScript or TypeScript module.
pub fn is_script(path: &str) -> bool {
    krate_ir::modules::is_source_path(path)
        || path.ends_with(".cjs")
        || path.ends_with(".cts")
        || crate::sources::is_markdown(path)
}

#[test]
fn server_markers_follow_only_static_value_edges_up_to_client_boundaries() {
    let root = tempfile::tempdir().unwrap();
    let entry = root.path().join("page.tsx");
    let data = root.path().join("data.ts");
    let barrel = root.path().join("barrel.ts");
    std::fs::write(&entry, "export * from './barrel'").unwrap();
    std::fs::write(&data, "import 'server-only'; export const value = 1;").unwrap();
    let tiers = TierAnalyzer::new(Resolver::new(), vec![]);
    for (source, expected) in [
        ("export * from './data'", true),
        ("'use client'; export * from './data'", false),
        ("export type { Value } from './data'", false),
        ("export const read = () => import('./data')", false),
        ("export { value } from './data'", true),
    ] {
        std::fs::write(&barrel, source).unwrap();
        tiers.invalidate(std::slice::from_ref(&barrel));
        assert_eq!(
            tiers.reaches_server_marker(entry.to_str().unwrap()),
            expected,
            "{source}"
        );
        let path = entry.to_str().unwrap();
        tiers.release(std::iter::once(path));
        assert!(!tiers.server_marker.read().unwrap().contains_key(path));
        assert_eq!(tiers.reaches_server_marker(path), expected, "{source}");
    }
}

#[test]
fn client_hook_follows_providers_local_preact_child() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let lib = path.join("node_modules/fake-badge");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(
        lib.join("package.json"),
        r#"{"name":"fake-badge","main":"index.js","peerDependencies":{"react":"*"}}"#,
    )
    .unwrap();
    std::fs::write(lib.join("index.js"), "export function Badge(){return null}").unwrap();
    std::fs::write(path.join("badge.tsx"), "'use client'; import { Badge } from 'fake-badge'; export function Label(){return <Badge />}").unwrap();
    std::fs::write(path.join("provider.tsx"), r#"
        "use client";
        import { createContext, useContext } from "react";
        import { Label } from "./badge";
        const Context = createContext(false);
        export function useFlag(){return useContext(Context)}
        export function Provider(){return <Context.Provider value={true}><Label /></Context.Provider>}
    "#).unwrap();
    let consumer = "import { useFlag } from './provider'; export function Flag(){return <div>{useFlag()}</div>}";
    let client = format!("'use client'; {consumer}");
    let tier = |file: &str, source: &str| {
        let file = path.join(file);
        std::fs::write(&file, source).unwrap();
        TierAnalyzer::new(Resolver::new(), vec![]).module_tier(file.to_str().unwrap())
    };
    assert_eq!(tier("client.tsx", &client), Tier::Preact);
    assert_eq!(tier("server.tsx", consumer), Tier::Krate);
    assert_eq!(
        tier("private.tsx", &format!("{client} import 'node:fs';")),
        Tier::Krate
    );
    assert_eq!(
        tier(
            "container.tsx",
            "'use client'; import { Provider } from './provider'; export function Shell(){return <Provider />}"
        ),
        Tier::Krate
    );
}

#[test]
fn migrate_transitive_wrapper_registry_and_server_guards() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let write = |rel: &str, src: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, src).unwrap();
        p.to_string_lossy().to_string()
    };
    write(
        "node_modules/ui/package.json",
        r#"{"name":"ui","main":"index.js","peerDependencies":{"react":"*"}}"#,
    );
    write(
        "node_modules/ui/index.js",
        "import {useState} from 'react'; export const Badge=()=>useState(1)[0]",
    );
    write(
        "node_modules/wrapper/package.json",
        r#"{"name":"wrapper","main":"index.js"}"#,
    );
    let wrapped = write("node_modules/wrapper/index.js", "export {Badge} from 'ui'");
    write(
        "icons.tsx",
        "import {Badge} from 'wrapper'; export const Icons={check:Badge}",
    );
    let lookup = write(
        "lookup.tsx",
        "import {Icons} from './icons'; export function Pick({name}){const Tag=Icons[name];return <Tag/>}",
    );
    write(
        "middle.tsx",
        "import {Pick} from './lookup'; export function Middle(){return <Pick name='check'/>}",
    );
    let client = write(
        "client.tsx",
        "'use client'; import {Middle} from './middle'; export function Shell(){return <Middle/>}",
    );
    let private = write(
        "private.tsx",
        "import 'node:fs'; import {Icons} from './icons'; export function Page({key}){const Tag=Icons[key];return <Tag/>}",
    );
    let tiers = TierAnalyzer::new(Resolver::new(), vec![]);
    assert_eq!(tiers.tier_of_target(&wrapped), Tier::Preact);
    assert_eq!(tiers.module_tier(&lookup), Tier::Preact);
    assert_eq!(tiers.client_dependency_tier(&client), Tier::Preact);
    assert_eq!(tiers.module_tier(&private), Tier::Krate);
    assert_eq!(tiers.client_dependency_tier(&private), Tier::Krate);
    let extracted = crate::islands::extract(
        &root.join("page.tsx").to_string_lossy(),
        "import {Shell} from './client'; export function Page(){return <Shell/>}",
        &tiers,
    );
    assert_eq!(extracted.islands.len(), 1);
    assert_eq!(extracted.islands[0].tier, Tier::Preact);
}

#[test]
fn migrate_registry_props_stay_inside_package_islands() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = tmp.path().join("node_modules/ui");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(
        lib.join("package.json"),
        r#"{"name":"ui","main":"index.js","peerDependencies":{"react":"*"}}"#,
    )
    .unwrap();
    std::fs::write(
        lib.join("index.js"),
        "export const Viewer=()=>null; export const Button=()=>null",
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("registry.ts"),
        "import {Button} from 'ui';export const components={Button}",
    )
    .unwrap();
    let tiers = TierAnalyzer::new(Resolver::new(), vec![]);
    let extracted = crate::islands::extract(
        &tmp.path().join("page.tsx").to_string_lossy(),
        "import {Viewer} from 'ui'; import {components} from './registry';export function Page({text}){return <Viewer text={text} components={components}/>}",
        &tiers,
    );
    assert_eq!(extracted.islands.len(), 1);
    assert!(
        extracted.islands[0]
            .source
            .contains("components={components}")
    );
    assert!(!extracted.code.unwrap().contains("registry"));
}
