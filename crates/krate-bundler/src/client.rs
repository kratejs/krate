//! The Krate tier of the client bundle: the source transform that compiles
//! project modules for @krate/runtime (after island extraction), the
//! virtual modules they import, and the CSS they import.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use krate_diag::Diagnostic;
use krate_frontend::resolve::{fpath, in_node_modules, is_vendor_path, read_pkg_json};
use krate_renderer::client::{self, ClientModule};
use krate_renderer::runtime::{RuntimeManifest, RuntimeUsage, prelude_imports};

use crate::bundler::SourceTransform;
use crate::is_host_language;
use crate::islands::{Extracted, Island, extract};
use crate::tiers::{Tier, TierAnalyzer, is_script};

fn request_layout(path: &str, mut source: String, tiers: &TierAnalyzer) -> String {
    use oxc_ast::ast::{ExportDefaultDeclarationKind, ImportDeclarationSpecifier, Statement};
    let alloc = oxc_allocator::Allocator::default();
    let st = oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx());
    let program = oxc_parser::Parser::new(&alloc, &source, st).parse().program;
    if program
        .directives
        .iter()
        .any(|d| d.directive == "use client")
    {
        return source;
    }
    let Some(layout) = program.body.iter().find_map(|stmt| match stmt {
        Statement::ExportDefaultDeclaration(e) => match &e.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) if !f.r#async => Some(f.span),
            _ => None,
        },
        _ => None,
    }) else {
        return source;
    };
    let semantic = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&program)
        .semantic;
    let calls: BTreeSet<_> = semantic
        .nodes()
        .iter()
        .filter_map(|node| {
            let oxc_ast::AstKind::CallExpression(call) = node.kind() else {
                return None;
            };
            if !layout.contains_inclusive(call.span) {
                return None;
            }
            let oxc_ast::ast::Expression::Identifier(id) = call.callee.without_parentheses() else {
                return None;
            };
            semantic
                .scoping()
                .get_reference(id.reference_id.get()?)
                .symbol_id()
        })
        .collect();
    if calls.is_empty() {
        return source;
    }
    for stmt in &program.body {
        let Statement::ImportDeclaration(d) = stmt else {
            continue;
        };
        if d.import_kind.is_type() {
            continue;
        }
        let Some(target) = d
            .source
            .value
            .as_str()
            .and_then(|spec| tiers.resolve(path, spec))
        else {
            continue;
        };
        if in_node_modules(&target) || !is_script(&target) {
            continue;
        }
        let Ok(module) = tiers.read_module(&target) else {
            continue;
        };
        if !module.contains("@krate/runtime/server") {
            continue;
        }
        if d.specifiers.iter().flatten().any(|spec| {
            let ImportDeclarationSpecifier::ImportSpecifier(binding) = spec else {
                return false;
            };
            !binding.import_kind.is_type()
                && binding
                    .local
                    .symbol_id
                    .get()
                    .is_some_and(|id| calls.contains(&id))
                && crate::islands::async_export(&target, &module, binding.imported.name().as_str())
        }) {
            source.insert_str(layout.start as usize, "async ");
            break;
        }
    }
    source
}

/// The island host helpers (`krate:islands`).
pub const ISLANDS_JS: &str = include_str!("js/islands.js");
/// What islands.js imports from the runtime.
pub const ISLANDS_RUNTIME: &[&str] = &[
    "createEffect",
    "createSignal",
    "disposeNode",
    "insertAt",
    "krateGetOwner",
    "krateHosted",
    "krateSetOwner",
    "krateTrackNode",
    "untrack",
];

/// A project module compiled for the Krate runtime.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct CompiledModule {
    pub client: ClientModule,
    pub islands: Vec<Island>,
    pub diagnostics: Vec<Diagnostic>,
}

/// The client side of a runtime component, inlined into each stub module
/// (an import would be classified as a package by the tier analysis).
const HOLE_JS: &str = include_str!("js/hole.js");

/// Whether a module is runtime tier as a whole: a `.runtime` file name or a
/// leading `// @runtime` comment.
pub fn is_runtime_module(path: &str, source: &str) -> bool {
    let name = Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if name.ends_with(".runtime") {
        return true;
    }
    let first = source
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && *l != "\"use client\";" && *l != "'use client';");
    first.is_some_and(|l| {
        l.strip_prefix("//")
            .is_some_and(|c| c.split_whitespace().next() == Some("@runtime"))
    })
}

/// The client form of a runtime module: each exported component adopts
/// the markup the server rendered for it (`js/hole.js`).
fn runtime_module_stub(path: &str, source: &str) -> Option<String> {
    use oxc_ast::ast::Statement;
    if !is_runtime_module(path, source) {
        return None;
    }
    let alloc = oxc_allocator::Allocator::default();
    let st = oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx());
    let ret = oxc_parser::Parser::new(&alloc, source, st).parse();
    let mut names: Vec<String> = Vec::new();
    let mut default = false;
    for s in &ret.program.body {
        match s {
            Statement::ExportDefaultDeclaration(_) => default = true,
            Statement::ExportDeclaration(d) => match &d.declaration {
                oxc_ast::ast::Declaration::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        names.push(id.name.to_string());
                    }
                }
                oxc_ast::ast::Declaration::VariableDeclaration(v) => {
                    for d in &v.declarations {
                        if let Some(id) = d.id.get_binding_identifier() {
                            names.push(id.name.to_string());
                        }
                    }
                }
                oxc_ast::ast::Declaration::ClassDeclaration(c) => {
                    if let Some(id) = &c.id {
                        names.push(id.name.to_string());
                    }
                }
                _ => {}
            },
            Statement::ExportNamedDeclaration(d) => {
                for sp in &d.specifiers {
                    let n = sp.exported.name().to_string();
                    if n == "default" {
                        default = true;
                    } else {
                        names.push(n);
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = String::from(HOLE_JS);
    if default {
        out.push_str("export default function RuntimeComponent() { return __krateHole(); }\n");
    }
    for n in names {
        out.push_str(&format!(
            "export function {n}() {{ return __krateHole(); }}\n"
        ));
    }
    Some(out)
}

/// Files a module may import as a URL (images, fonts, media).
const ASSET_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "svg", "webp", "avif", "ico", "bmp", "woff", "woff2", "ttf",
    "otf", "eot", "mp4", "webm", "ogg", "mp3", "wav", "pdf", "txt",
];

/// Krate's own packages that ship component source (`@krate/components`,
/// `@krate/three`, themes): their modules are compiled like the project's.
/// The runtime and the tooling packages are not.
pub fn is_krate_source_package(name: &str) -> bool {
    name.starts_with("@krate/")
        && !matches!(name, "@krate/runtime" | "@krate/core" | "@krate/plugin")
}

/// The package name a bare specifier names (`@krate/three/engine` gives
/// `@krate/three`).
pub fn package_name(spec: &str) -> &str {
    let mut parts = spec.splitn(3, '/');
    let first = parts.next().unwrap_or("");
    if first.starts_with('@') {
        let second = parts.next().unwrap_or("");
        &spec[..(first.len() + 1 + second.len()).min(spec.len())]
    } else {
        first
    }
}

/// Whether `path` falls under `pkg_root`'s declared `krate.vendor` prefixes.
fn is_vendor_in_package(pkg_root: &Path, path: &str) -> bool {
    let Ok(rel) = Path::new(path).strip_prefix(pkg_root) else {
        return false;
    };
    let rel = fpath::to_slash(&rel.to_string_lossy());
    if rel.is_empty() {
        return false;
    }
    let pkg = read_pkg_json(&pkg_root.to_string_lossy());
    is_vendor_path(pkg.krate.as_ref(), &rel)
}

/// Whether `path` falls under its enclosing package's declared `krate.vendor`
/// directory (works for both `node_modules` and workspace-linked packages).
pub fn is_vendor_file(path: &str) -> bool {
    let mut dir = Path::new(path).parent();
    while let Some(d) = dir {
        if d.file_name().is_some_and(|n| n == "node_modules") {
            return false;
        }
        if d.join("package.json").is_file() {
            let pkg = read_pkg_json(&d.to_string_lossy());
            if pkg.krate.is_some() && is_vendor_in_package(d, path) {
                return true;
            }
            // Stop at the nearest named package root; subpath package.json
            // files (e.g. `{"type":"module"}`) have no name.
            if !pkg.name.is_empty() {
                return false;
            }
        }
        dir = d.parent();
    }
    false
}

/// Whether an installed file is source of a Krate source package.
pub fn is_krate_package_source(tiers: &TierAnalyzer, path: &str) -> bool {
    (path.ends_with(".tsx") || path.ends_with(".ts") || path.ends_with(".jsx"))
        && !path.ends_with(".d.ts")
        && !Path::new(path)
            .components()
            .any(|c| c.as_os_str() == "dist")
        && tiers.package_of(path).is_some_and(|p| {
            is_krate_source_package(&p.name) && !is_vendor_in_package(&p.root, path)
        })
}

/// Whether a resolved import is a constant of the build: an asset file (its
/// URL), or any file imported with `?raw` or `?url`.
pub fn is_asset(path: &str) -> bool {
    krate_frontend::resolve::data_query(path).is_some()
        || Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| ASSET_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// The URL of an asset: `/assets/<name>-<hash>.<ext>`, the hash of its
/// content, so the same file gets the same URL in every build and bundle.
pub fn asset_url(path: &str, bytes: &[u8]) -> String {
    let p = Path::new(path);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("asset");
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
    format!("/assets/{stem}-{}.{ext}", crate::app::content_hash(bytes))
}

/// Where imported assets may come from. An asset is published under
/// `/assets`, so a symlink in the project that points elsewhere must not
/// publish what it points to: the asset's canonical path has to be in the
/// project, in a workspace package the project links in node_modules, or
/// in a `node_modules` directory inside the project or its workspace
/// (never one in a directory above them, such as the home directory).
#[derive(Clone, Debug, Default)]
pub struct AssetRoots {
    roots: Vec<std::path::PathBuf>,
    /// Where an installed package's files may be: the project and, in a
    /// monorepo, the workspace root.
    installed: Vec<std::path::PathBuf>,
}

/// The workspace root above a project: the nearest directory with a
/// `pnpm-workspace.yaml` or a package.json declaring `workspaces`.
fn workspace_root(root: &Path) -> Option<std::path::PathBuf> {
    let mut dir = Some(root);
    while let Some(d) = dir {
        if d.join("pnpm-workspace.yaml").is_file()
            || std::fs::read_to_string(d.join("package.json"))
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .is_some_and(|v| v.get("workspaces").is_some())
        {
            return Some(d.to_path_buf());
        }
        dir = d.parent();
    }
    None
}

impl AssetRoots {
    /// The roots of a project: the project itself and the workspace
    /// packages linked from its node_modules (and those of the directories
    /// up to its workspace root).
    pub fn for_project(root: &Path) -> Self {
        let mut roots = Vec::new();
        let mut installed = Vec::new();
        let real_root = krate_diag::paths::canonicalize(root).ok();
        if let Some(r) = &real_root {
            roots.push(r.clone());
            installed.push(r.clone());
        }
        let top = workspace_root(root);
        if let Some(w) = top
            .as_deref()
            .and_then(|w| krate_diag::paths::canonicalize(w).ok())
            && !installed.contains(&w)
        {
            installed.push(w);
        }
        let mut dir = Some(root);
        while let Some(d) = dir {
            let nm = d.join("node_modules");
            let mut links = Vec::new();
            for e in std::fs::read_dir(&nm).into_iter().flatten().flatten() {
                let name = e.file_name();
                let name = name.to_string_lossy();
                if name.starts_with('@') {
                    for s in std::fs::read_dir(e.path()).into_iter().flatten().flatten() {
                        links.push(s.path());
                    }
                } else if !name.starts_with('.') {
                    links.push(e.path());
                }
            }
            for l in links {
                if let Ok(t) = krate_diag::paths::canonicalize(&l)
                    && !in_node_modules(&t.to_string_lossy())
                    && !roots.contains(&t)
                {
                    roots.push(t);
                }
            }
            if top.as_deref().is_none_or(|t| d == t) {
                break;
            }
            dir = d.parent();
        }
        AssetRoots { roots, installed }
    }

    /// The canonical path of an asset that may be published, or why not.
    pub fn check(&self, path: &str) -> Result<std::path::PathBuf, String> {
        let real = krate_diag::paths::canonicalize(path)
            .map_err(|e| format!("cannot read {path}: {e}"))?;
        let s = real.to_string_lossy();
        let installed = in_node_modules(&s) && self.installed.iter().any(|r| real.starts_with(r));
        if installed || self.roots.iter().any(|r| real.starts_with(r)) {
            Ok(real)
        } else {
            Err(format!(
                "the imported asset {path} resolves to {s}, outside the project, its workspace packages and their node_modules"
            ))
        }
    }
}

/// What an exported hook is, the surest last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Hook {
    /// From a module that is not compiled here: called as written.
    Foreign,
    /// A value made in a compiled module (`create(...)`).
    Unknown,
    /// Compiled here, with the arguments its callers must pass.
    Compiled(usize),
}

/// The members of namespace imports that a module calls (`ns.useCart()`).
fn member_calls<T>(
    program: &oxc_ast::ast::Program<'_>,
    namespaces: &BTreeMap<String, T>,
) -> BTreeSet<(String, String)> {
    use oxc_ast::ast::{CallExpression, Expression};
    use oxc_ast_visit::{Visit, walk};
    struct Calls<'n, T> {
        namespaces: &'n BTreeMap<String, T>,
        found: BTreeSet<(String, String)>,
    }
    impl<'a, T> Visit<'a> for Calls<'_, T> {
        fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
            if let Expression::StaticMemberExpression(m) = c.callee.without_parentheses()
                && let Expression::Identifier(ns) = m.object.without_parentheses()
                && self.namespaces.contains_key(ns.name.as_str())
            {
                self.found
                    .insert((ns.name.to_string(), m.property.name.to_string()));
            }
            walk::walk_call_expression(self, c);
        }
    }
    let mut calls = Calls {
        namespaces,
        found: BTreeSet::new(),
    };
    calls.visit_program(program);
    calls.found
}

/// An imported asset: the bytes that were hashed are the bytes published.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub url: String,
    pub bytes: Arc<[u8]>,
}

/// Imported files by their published URL (without the base path), shared
/// with other stages that meet the URL (an `<Image>` of an imported file).
pub type AssetIndex = Arc<Mutex<BTreeMap<String, std::path::PathBuf>>>;

/// A stylesheet a module imported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stylesheet {
    pub path: String,
    pub css: String,
    /// For CSS modules: class name to scoped name(s).
    pub classes: BTreeMap<String, String>,
}

/// The hash and length of a source, and the source prepared from it.
type PreparedSource = (u64, usize, String);

/// Compiles project modules once per build, for every page and bundle
/// that needs them (`Send + Sync`).
pub struct ClientCompiler {
    root: std::path::PathBuf,
    pub(crate) tiers: Arc<TierAnalyzer>,
    /// The runtime's manifest: names it lists are imported through the
    /// trimmed facade, not @krate/runtime's index.
    manifest: Option<Arc<RuntimeManifest>>,
    /// Once the facade is generated, the names it exports: modules
    /// compiled after that (while bundling) only move those.
    facade: std::sync::OnceLock<BTreeSet<String>>,
    /// Pages and layouts: Krate modules whatever they import.
    entries: BTreeSet<String>,
    modules: Mutex<BTreeMap<String, Arc<CompiledModule>>>,
    pub(crate) signal_css: Mutex<BTreeMap<String, String>>,
    styles: Mutex<BTreeMap<String, Arc<Stylesheet>>>,
    /// Assets imported so far: file to URL and published bytes.
    assets: Mutex<BTreeMap<String, Asset>>,
    asset_roots: std::sync::OnceLock<AssetRoots>,
    /// Asset imports refused (outside the asset roots, unreadable).
    asset_errors: Mutex<Vec<Diagnostic>>,
    /// The base path the site is served under ("" or "/docs"): asset
    /// imports evaluate to URLs under it.
    base_path: String,
    /// Modules compiled by earlier builds.
    cache: Option<Arc<dyn crate::cache::BuildCache>>,
    /// Modules compiled by earlier builds of a dev session.
    session: Option<Arc<crate::session::Session>>,
    /// Names modules may use without importing them: (name, specifier).
    host_globals: Vec<(&'static str, &'static str)>,
    /// Environment defines replaced in every project module, and their
    /// fingerprint in cache keys.
    defines: crate::defines::Defines,
    defines_key: String,
    /// The CSS-signal stylesheet mode (`compat.mode`).
    compat: krate_css::signals::StyleMode,
    /// Per module, the no-JS reveal CSS of its CSS signals (legacy and
    /// hybrid modes).
    pub(crate) signal_nojs: Mutex<BTreeMap<String, String>>,
    /// Per module, its CSS signal errors (reported for the components a
    /// page renders).
    pub(crate) signal_errors: Mutex<BTreeMap<String, Vec<crate::signals::SignalError>>>,
    /// The real directories of the project's linked packages, which
    /// stylesheet `@import`s may reach (made on first use).
    package_roots: std::sync::OnceLock<Vec<String>>,
    /// The module-level signal and memo getters each project module
    /// exports (with its re-exports followed), by path.
    reactive_exports: Mutex<BTreeMap<String, Arc<BTreeSet<String>>>>,
    /// The resources (and what holds or makes them) each project module
    /// exports, by path, and whether its imports can lead to one.
    live_exports: Mutex<BTreeMap<String, Arc<BTreeMap<String, client::Live>>>>,
    leads_to_live: Mutex<BTreeMap<String, bool>>,
    /// What [`Self::compiles`] says of a path: every import of a module asks,
    /// and the answer takes the package.json files above it.
    compiles: std::sync::RwLock<rustc_hash::FxHashMap<String, bool>>,
    /// The exports that are shown not to change (see `crate::inert`).
    pub(crate) inert: crate::inert::Found,
    /// The custom hooks each module compiled here exports, by path.
    hook_exports: Mutex<BTreeMap<String, Arc<client::HookExports>>>,
    /// Exported renderer components of a module (see `renderer_exports_of`).
    renderer_exports: Mutex<BTreeMap<String, Arc<BTreeSet<String>>>>,
    /// Runtime globals (`globalThis.<name>`) read transitively by each `krate.vendor` file.
    vendor_globals: Mutex<BTreeMap<String, Arc<BTreeSet<String>>>>,
    /// The evaluated `export const metadata` / `viewport` of each module
    /// (None when it has none or it could not be evaluated). Per-key OnceLock
    /// deduplicates concurrent Rayon workers evaluating shared layouts.
    #[allow(clippy::type_complexity)]
    pub(crate) metadata: Mutex<
        BTreeMap<
            String,
            Arc<std::sync::OnceLock<Option<serde_json::Map<String, serde_json::Value>>>>,
        >,
    >,
    /// The project's Tailwind state; stylesheets go through its
    /// directive pass.
    tailwind: Option<Arc<krate_css::TailwindProject>>,
    /// Directories outside the project whose stylesheets `@import` may
    /// name (`cssImportRoots`).
    css_import_roots: Vec<String>,
    /// Stylesheets that could not be built (a missing `@import`).
    style_errors: Mutex<Vec<Diagnostic>>,
    /// Problems in stylesheets that still build (unbalanced braces, a
    /// `url()` outside the project).
    style_warnings: Mutex<Vec<Diagnostic>>,
    /// Where imported files' URLs are recorded.
    asset_index: Option<AssetIndex>,
    /// Compiles `@krate/3d` custom shaders; the scene passes run only
    /// when it is set (the build's own compiler).
    shaders: Option<Arc<dyn crate::scene3d::ShaderCompiler>>,
    /// The scene passes' diagnostics, by module (the last preparation).
    scene_diags: Mutex<BTreeMap<String, Vec<Diagnostic>>>,
    /// Cached `krate_frontend::graph::module_info` by module path.
    module_infos:
        std::sync::RwLock<rustc_hash::FxHashMap<String, Arc<krate_frontend::graph::ModuleInfo>>>,
    /// Cached `prepare(path, source)` results by path, each with the hash
    /// and length of the source it was made from.
    prepared: std::sync::RwLock<rustc_hash::FxHashMap<String, Vec<PreparedSource>>>,
    /// Cached `server_islands::analyze` extractions keyed by `(path, client_key_hash)`.
    pub(crate) server_island_extract:
        std::sync::RwLock<rustc_hash::FxHashMap<(String, u64), Arc<crate::islands::Extracted>>>,
    /// The client components of modules outside a page's module set, by
    /// path (see `server_islands::outside_client`).
    pub(crate) outside_clients: std::sync::RwLock<
        rustc_hash::FxHashMap<String, Arc<BTreeMap<String, crate::prop_events::Needs>>>,
    >,
}

impl ClientCompiler {
    pub fn new(
        tiers: Arc<TierAnalyzer>,
        entries: BTreeSet<String>,
        manifest: Option<Arc<RuntimeManifest>>,
    ) -> Self {
        ClientCompiler {
            root: Default::default(),
            tiers,
            manifest,
            facade: std::sync::OnceLock::new(),
            entries,
            modules: Mutex::default(),
            signal_css: Mutex::default(),
            styles: Mutex::default(),
            assets: Mutex::default(),
            asset_roots: std::sync::OnceLock::new(),
            asset_errors: Mutex::default(),
            base_path: String::new(),
            cache: None,
            session: None,
            host_globals: Vec::new(),
            defines: Default::default(),
            defines_key: String::new(),
            compat: Default::default(),
            signal_nojs: Mutex::default(),
            signal_errors: Mutex::default(),
            package_roots: Default::default(),
            reactive_exports: Default::default(),
            live_exports: Default::default(),
            leads_to_live: Default::default(),
            compiles: Default::default(),
            inert: Default::default(),
            hook_exports: Default::default(),
            renderer_exports: Default::default(),
            vendor_globals: Default::default(),
            metadata: Default::default(),
            tailwind: None,
            css_import_roots: Vec::new(),
            style_errors: Mutex::default(),
            style_warnings: Mutex::default(),
            asset_index: None,
            shaders: None,
            scene_diags: Mutex::default(),
            module_infos: std::sync::RwLock::default(),
            prepared: std::sync::RwLock::default(),
            server_island_extract: std::sync::RwLock::default(),
            outside_clients: std::sync::RwLock::default(),
        }
    }

    /// Compiles the project's 3D scenes ahead of time (see
    /// [`crate::scene3d`]), with this compiler for custom shaders.
    pub fn with_scenes(mut self, shaders: Option<Arc<dyn crate::scene3d::ShaderCompiler>>) -> Self {
        self.shaders = shaders;
        self
    }

    /// The scene passes' warnings and errors.
    pub fn scene_diagnostics(&self) -> Vec<Diagnostic> {
        self.scene_diags
            .lock()
            .expect("scene diagnostics")
            .values()
            .flatten()
            .cloned()
            .collect()
    }

    /// Runs the scene passes over a project module.
    fn scenes(&self, path: &str, source: &str) -> Option<String> {
        if self.shaders.is_none() || !crate::scene3d::mentions(source) || in_node_modules(path) {
            return None;
        }
        let (code, diags) = crate::scene3d::rewrite(path, source, self);
        self.scene_diags
            .lock()
            .expect("scene diagnostics")
            .insert(path.to_owned(), diags);
        code
    }

    /// Publishes a file at a fixed URL (without the base path).
    fn publish_at(&self, file: &Path, url: String) -> Result<(), String> {
        let key = file.to_string_lossy().into_owned();
        if self.assets.lock().expect("assets").contains_key(&key) {
            return Ok(());
        }
        let bytes =
            std::fs::read(file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
        self.assets
            .lock()
            .expect("assets")
            .entry(key)
            .or_insert(Asset {
                url,
                bytes: bytes.into(),
            });
        Ok(())
    }

    /// The URL of the directory of every .filamat. The Filament version is
    /// in the path: a .filamat is only valid for the engine that compiled it.
    fn materials_url() -> String {
        format!("/assets/3d/materials-{}", crate::scene3d::FILAMENT_VERSION)
    }

    /// Records each imported file's URL in `index`.
    pub fn with_asset_index(mut self, index: Option<AssetIndex>) -> Self {
        self.asset_index = index;
        self
    }

    /// Runs stylesheets through the project's Tailwind directive pass and
    /// lets `@import` name the given directories outside the project.
    pub fn with_css(
        mut self,
        tailwind: Option<Arc<krate_css::TailwindProject>>,
        import_roots: &[std::path::PathBuf],
    ) -> Self {
        self.tailwind = tailwind;
        self.css_import_roots = import_roots
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        self
    }

    /// Stylesheets that could not be built.
    pub fn style_errors(&self) -> Vec<Diagnostic> {
        self.style_errors.lock().expect("style errors").clone()
    }

    /// Problems found in stylesheets that still build.
    pub fn style_warnings(&self) -> Vec<Diagnostic> {
        self.style_warnings.lock().expect("style warnings").clone()
    }

    fn rel(&self, file: &str) -> String {
        Path::new(file).strip_prefix(&self.root).map_or_else(
            |_| file.to_owned(),
            |r| r.to_string_lossy().replace('\\', "/"),
        )
    }

    /// KR7141: braces, comments or strings a browser would recover from in
    /// a way that changes the sheet.
    fn check_css(&self, file: &str, css: &str) {
        let problems = krate_css::check_syntax(css);
        if problems.is_empty() {
            return;
        }
        let mut w = self.style_warnings.lock().expect("style warnings");
        for p in problems {
            w.push(
                Diagnostic::error(p.message)
                    .with_severity(krate_diag::Severity::Warning)
                    .with_code("KR7141")
                    .with_span(self.rel(file), p.line as i64, p.col as i64)
                    .with_hint("fix the braces in this file; Krate closes the damage at the end of the file so later stylesheets are not affected"),
            );
        }
    }

    /// Imports the names modules use without importing them (see
    /// [`crate::sources::HostProvider::globals`]).
    pub fn with_host_globals(mut self, globals: &[(&'static str, &'static str)]) -> Self {
        self.host_globals = globals.to_vec();
        self
    }

    /// The CSS-signal stylesheet mode (`compat.mode`).
    pub fn with_compat(mut self, mode: krate_css::signals::StyleMode) -> Self {
        self.compat = mode;
        self
    }

    /// Replaces these environment reads in every project module
    /// (`import.meta.env.X`, `process.env.X`).
    /// The compile-time environment defines.
    pub fn env_defines(&self) -> &crate::defines::Defines {
        &self.defines
    }

    pub fn with_defines(mut self, defines: crate::defines::Defines) -> Self {
        self.defines_key = defines.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
        self.defines = defines;
        self
    }

    /// Reuses modules compiled by earlier builds (before the runtime
    /// facade is sealed: their code does not depend on it then).
    pub fn with_cache(mut self, cache: Option<Arc<dyn crate::cache::BuildCache>>) -> Self {
        self.cache = cache;
        self
    }

    /// Reuses modules the builds of a dev session compiled, and keeps new
    /// ones there instead of in the cache.
    pub fn with_session(mut self, session: Option<Arc<crate::session::Session>>) -> Self {
        self.session = session;
        self
    }

    pub(crate) fn project_root(&self) -> Option<&Path> {
        (!self.root.as_os_str().is_empty()).then_some(&self.root)
    }

    /// Set the project root for module compilation and build-time scripts.
    pub fn with_root(mut self, root: &Path) -> Self {
        self.root = root.to_path_buf();
        self
    }

    /// Sets the base path imported assets' URLs start with.
    pub fn with_base_path(mut self, base_path: &str) -> Self {
        self.base_path = base_path.trim_end_matches('/').to_owned();
        self
    }

    /// Sets where imported assets may come from (see [`AssetRoots`]).
    /// Without it only installed packages' assets are accepted.
    pub fn with_asset_roots(self, roots: AssetRoots) -> Self {
        let _ = self.asset_roots.set(roots);
        self
    }

    pub fn tiers(&self) -> &Arc<TierAnalyzer> {
        &self.tiers
    }

    /// The source of a module (see [`TierAnalyzer::read_module`]).
    pub fn read(&self, path: &str) -> Result<String, Vec<Diagnostic>> {
        let source = self.tiers.read_module(path)?;
        let source = match self.is_entry(path) {
            true => {
                crate::entry_exports::own_component(path, &source, &self.tiers).unwrap_or(source)
            }
            false => source,
        };
        Ok(crate::namespaces::name_members(path, &source).unwrap_or(source))
    }

    /// Whether a module is a page or a layout.
    fn is_entry(&self, path: &str) -> bool {
        self.entries.contains(path)
    }

    /// The tier a project module runs on: entries always on Krate.
    pub fn tier(&self, path: &str) -> Tier {
        if self.entries.contains(path) {
            Tier::Krate
        } else {
            self.tiers.module_tier(path)
        }
    }

    pub(crate) fn prepare(&self, path: &str, source: String) -> String {
        let len = source.len();
        let hash = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            source.hash(&mut h);
            h.finish()
        };
        if let Some((_, _, cached)) = self
            .prepared
            .read()
            .expect("prepared")
            .get(path)
            .and_then(|all| all.iter().find(|(h, n, _)| (*h, *n) == (hash, len)))
        {
            return cached.clone();
        }
        let result = self.prepare_uncached(path, source);
        self.prepared
            .write()
            .expect("prepared")
            .entry(path.to_owned())
            .or_default()
            .push((hash, len, result.clone()));
        result
    }

    /// Drops the compiled form of modules no bundle will load, with every
    /// analysis cached for them. Their CSS signal styles stay: pages link
    /// those whether or not they ship code. Compiling one again gives the
    /// same result.
    pub(crate) fn release<'p>(&self, paths: impl Iterator<Item = &'p str> + Clone) {
        self.tiers.release(paths.clone());
        self.inert.release(paths.clone());
        let mut modules = self.modules.lock().expect("modules");
        let mut prepared = self.prepared.write().expect("prepared");
        let mut infos = self.module_infos.write().expect("module_infos");
        let mut metadata = self.metadata.lock().expect("metadata");
        let mut reactive = self.reactive_exports.lock().expect("reactive exports");
        let mut renderers = self.renderer_exports.lock().expect("renderer exports");
        let mut live = self.live_exports.lock().expect("live exports");
        let mut leads = self.leads_to_live.lock().expect("live imports");
        let mut hooks = self.hook_exports.lock().expect("hook exports");
        for p in paths {
            hooks.remove(p);
            live.remove(p);
            leads.remove(p);
            modules.remove(p);
            prepared.remove(p);
            infos.remove(p);
            reactive.remove(p);
            renderers.remove(p);
            for name in ["metadata", "viewport"] {
                metadata.remove(&format!("{p}\0{name}"));
            }
        }
    }

    /// Whether any of `paths` has CSS signal styles.
    pub(crate) fn has_signal_styles(&self, paths: &[String]) -> bool {
        let css = self.signal_css.lock().expect("signal styles");
        if !css.is_empty() && paths.iter().any(|p| css.contains_key(p)) {
            return true;
        }
        drop(css);
        let nojs = self.signal_nojs.lock().expect("signal styles");
        !nojs.is_empty() && paths.iter().any(|p| nojs.contains_key(p))
    }

    fn prepare_uncached(&self, path: &str, source: String) -> String {
        // A synchronous layout can pass pending request data to a provider.
        // Mark it for the same server analysis as a layout that awaits it.
        let source = if Path::new(path).file_stem().is_some_and(|s| s == "_layout") {
            request_layout(path, source, &self.tiers)
        } else {
            source
        };
        // Checked on the source as written, for its positions.
        if !in_node_modules(path) {
            let errors = crate::signals::check(path, &source);
            let mut all = self.signal_errors.lock().expect("signal errors");
            if errors.is_empty() {
                all.remove(path);
            } else {
                all.insert(path.to_owned(), errors);
            }
        }
        let source = self
            .tiers
            .inline_actions(path, &source, crate::tiers::InlineReader::Eval)
            .unwrap_or(source);
        let source = crate::defines::apply(path, &source, &self.defines).unwrap_or(source);
        let source = with_global_imports(path, &source, &self.host_globals).unwrap_or(source);
        let source = strip_tier_decorators(path, &source).unwrap_or(source);
        let source = self.scenes(path, &source).unwrap_or(source);
        let source = crate::decorators::lower(path, &source).unwrap_or(source);
        let source = if let Some((lowered, css, nojs)) =
            crate::signals::lower_mode(path, &self.tiers.stable_path(path), &source, self.compat)
        {
            self.signal_css
                .lock()
                .expect("signal styles")
                .insert(path.to_owned(), css);
            if !nojs.is_empty() {
                self.signal_nojs
                    .lock()
                    .expect("signal styles")
                    .insert(path.to_owned(), nojs);
            }
            lowered
        } else {
            source
        };
        let source = crate::show_if::lower(path, &source).unwrap_or(source);
        let imported = |s: &str| self.resolved_imports(path, s).hooks;
        let source = crate::hook_calls::lower(path, &source, &imported).unwrap_or(source);
        crate::scope_parts::lower(path, &self.tiers.stable_path(path), &source).unwrap_or(source)
    }

    /// The renderer boundary components `source` declares or imports
    /// (`@renderer`, `"use renderer"`), by local name. Packages count too:
    /// a renderer such as a three.js Canvas usually comes from one.
    pub(crate) fn renderer_imports(&self, path: &str, source: &str) -> BTreeSet<String> {
        use oxc_ast::ast::{ImportDeclarationSpecifier, Statement};
        let mut out: BTreeSet<String> = renderer_exports(path, source)
            .into_iter()
            .map(|(local, _)| local)
            .collect();
        if !source.contains("import") {
            return out;
        }
        let alloc = oxc_allocator::Allocator::default();
        let st =
            oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx());
        let ret = oxc_parser::Parser::new(&alloc, source, st).parse();
        for stmt in &ret.program.body {
            let Statement::ImportDeclaration(d) = stmt else {
                continue;
            };
            let Some(spec) = d.source.value.as_str() else {
                continue;
            };
            let names = d.specifiers.iter().flatten().filter_map(|s| match s {
                ImportDeclarationSpecifier::ImportSpecifier(s) => {
                    Some((s.imported.name().to_string(), s.local.name.to_string()))
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                    Some(("default".to_owned(), s.local.name.to_string()))
                }
                _ => None,
            });
            let names: Vec<(String, String)> = names.collect();
            if names.is_empty() {
                continue;
            }
            let Some(target) = self.tiers.resolve(path, spec) else {
                continue;
            };
            let exported = self.renderer_exports_of(&target, 0);
            for (imported, local) in names {
                if exported.contains(&imported) {
                    out.insert(local);
                }
            }
        }
        out
    }

    /// The exported names of a module that are renderer components, its
    /// re-exports followed (cached).
    fn renderer_exports_of(&self, path: &str, depth: usize) -> Arc<BTreeSet<String>> {
        if let Some(e) = self.renderer_exports.lock().expect("renderers").get(path) {
            return e.clone();
        }
        let mut names = BTreeSet::new();
        if depth < 8
            && krate_ir::modules::is_source_path(path)
            && let Ok(source) = self.read(path)
            && (source.contains("renderer") || source.contains("export"))
        {
            for (local, exported) in renderer_exports(path, &source) {
                if let Some(e) = exported {
                    names.insert(e);
                } else {
                    names.insert(local);
                }
            }
            for (spec, list) in reexports(path, &source) {
                let Some(target) = self.tiers.resolve(path, &spec) else {
                    continue;
                };
                let inner = self.renderer_exports_of(&target, depth + 1);
                match list {
                    None => names.extend(inner.iter().filter(|n| *n != "default").cloned()),
                    Some(pairs) => {
                        for (imported, exported) in pairs {
                            if inner.contains(&imported) {
                                names.insert(exported);
                            }
                        }
                    }
                }
            }
        }
        let names = Arc::new(names);
        self.renderer_exports
            .lock()
            .expect("renderers")
            .insert(path.to_owned(), names.clone());
        names
    }

    /// Whether the client compiler compiles the module at `path`: the
    /// project's sources, those of workspace packages and of Krate's own
    /// packages. Everything else is bundled as it is: installed packages,
    /// `krate.vendor` code and compiled JavaScript.
    ///
    /// This decides what an import is, never the text of its specifier: an
    /// alias (`@/cart`, `#cart`, `lib/cart`) can name a project file, and a
    /// package name can be a link to a workspace package.
    pub(crate) fn compiles(&self, path: &str) -> bool {
        if let Some(known) = self.compiles.read().expect("compiles").get(path) {
            return *known;
        }
        let compiles = self.is_compiled(path);
        let mut all = self.compiles.write().expect("compiles");
        all.insert(path.to_owned(), compiles);
        compiles
    }

    fn is_compiled(&self, path: &str) -> bool {
        let linked = in_node_modules(path)
            .then(|| krate_diag::paths::canonicalize(path).ok())
            .flatten();
        let path = linked.as_ref().and_then(|p| p.to_str()).unwrap_or(path);
        let built = path.ends_with(".js")
            && Path::new(path)
                .components()
                .any(|c| c.as_os_str() == "dist");
        // The host code of an app in Go or Rust has a script in its place.
        (is_script(path) || is_host_language(path) && self.tiers.replaces(path))
            && !path.ends_with(".d.ts")
            && !built
            && !is_vendor_file(path)
            && (!in_node_modules(path) || is_krate_package_source(&self.tiers, path))
    }

    /// The imports of `source` that are compiled here, and which of them
    /// are custom hooks, by following each to where it is defined.
    pub(crate) fn resolved_imports(&self, path: &str, source: &str) -> client::ResolvedImports {
        use oxc_ast::ast::{ImportDeclarationSpecifier, Statement};
        let mut out = client::ResolvedImports::default();
        if !source.contains("import") {
            return out;
        }
        let alloc = oxc_allocator::Allocator::default();
        let st =
            oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx());
        let ret = oxc_parser::Parser::new(&alloc, source, st).parse();
        let mut namespaces = BTreeMap::new();
        for stmt in &ret.program.body {
            let Statement::ImportDeclaration(d) = stmt else {
                continue;
            };
            let Some(spec) = d.source.value.as_str() else {
                continue;
            };
            if d.import_kind.is_type() || client::is_runtime_api_source(spec) {
                continue;
            }
            let Some(target) = self.tiers.resolve(path, spec) else {
                // Reported where the module is bundled.
                if krate_diag::paths::is_path_specifier(spec) {
                    out.source.insert(spec.to_owned());
                }
                continue;
            };
            if !self.compiles(&target) {
                continue;
            }
            out.source.insert(spec.to_owned());
            // A hook that cannot be followed to its definition is one of the
            // project by its name; Krate's packages say what theirs are.
            let krate = is_krate_source_package(package_name(spec));
            let mut add = |imported: &str, local: String| {
                if let Some(n) = self.hook_arguments(&target, imported, &local, krate) {
                    out.hooks.insert(local, n);
                }
            };
            for s in d.specifiers.iter().flatten() {
                let local = s.local().name.to_string();
                match s {
                    ImportDeclarationSpecifier::ImportSpecifier(s) => {
                        add(s.imported.name().as_str(), local);
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => add("default", local),
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {
                        namespaces.insert(local, (target.clone(), krate));
                    }
                }
            }
        }
        if !namespaces.is_empty() {
            for (ns, member) in member_calls(&ret.program, &namespaces) {
                let (target, krate) = &namespaces[&ns];
                if let Some(n) = self.hook_arguments(target, &member, &member, *krate) {
                    out.hooks.insert(format!("{ns}.{member}"), n);
                }
            }
        }
        out
    }

    /// The arguments callers of a compiled hook must pass; None when the
    /// import `local` is no hook that is compiled here.
    fn hook_arguments(&self, target: &str, name: &str, local: &str, krate: bool) -> Option<usize> {
        match self.hook_of(target, name, 0) {
            Some(Hook::Compiled(n)) => Some(n),
            Some(Hook::Foreign) => None,
            Some(Hook::Unknown) | None => (!krate && client::is_hook_name(local)).then_some(0),
        }
    }

    /// What the export `name` of the module at `path` is; None when the
    /// module exports no hook under that name.
    fn hook_of(&self, path: &str, name: &str, depth: usize) -> Option<Hook> {
        if depth > 16 {
            return None;
        }
        if !self.compiles(path) {
            return Some(Hook::Foreign);
        }
        let exports = self.hook_exports_of(path);
        let follow = |spec: &str, name: &str| match self.tiers.resolve(path, spec) {
            Some(target) => self.hook_of(&target, name, depth + 1),
            None => Some(Hook::Foreign),
        };
        match exports.names.get(name) {
            Some(client::HookExport::Hook(n)) => Some(Hook::Compiled(*n)),
            Some(client::HookExport::Unknown) => Some(Hook::Unknown),
            Some(client::HookExport::From { specifier, name }) => follow(specifier, name),
            // What a package exports is not known: a module that is
            // compiled here wins.
            None => exports
                .stars
                .iter()
                .filter_map(|spec| follow(spec, name))
                .max(),
        }
    }

    fn hook_exports_of(&self, path: &str) -> Arc<client::HookExports> {
        if let Some(e) = self.hook_exports.lock().expect("hook exports").get(path) {
            return e.clone();
        }
        let exports = self
            .read(path)
            .map(|source| client::hook_exports(path, &source))
            .unwrap_or_default();
        let exports = Arc::new(exports);
        self.hook_exports
            .lock()
            .expect("hook exports")
            .insert(path.to_owned(), exports.clone());
        exports
    }

    /// The local names `source` imports that are module-level signal or
    /// memo getters of the project modules they come from, as `name()` the
    /// functions that create state (see `client::created_by`) and as
    /// `<name>` contexts (`client::context_named`).
    fn reactive_imports(&self, path: &str, source: &str) -> BTreeSet<String> {
        use oxc_ast::ast::{ImportDeclarationSpecifier, Statement};
        let mut out = BTreeSet::new();
        if !source.contains("import") {
            return out;
        }
        let alloc = oxc_allocator::Allocator::default();
        let st =
            oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx());
        let ret = oxc_parser::Parser::new(&alloc, source, st).parse();
        for stmt in &ret.program.body {
            let Statement::ImportDeclaration(d) = stmt else {
                continue;
            };
            let Some(spec) = d.source.value.as_str() else {
                continue;
            };
            let Some(target) = self.tiers.resolve(path, spec) else {
                continue;
            };
            if !self.compiles(&target) {
                continue;
            }
            let exports = self.reactive_exports_of(&target, 0);
            for s in d.specifiers.iter().flatten() {
                let ImportDeclarationSpecifier::ImportSpecifier(s) = s else {
                    continue;
                };
                let (imported, local) = (s.imported.name(), s.local.name.as_str());
                if exports.contains(imported.as_str()) {
                    out.insert(local.to_owned());
                }
                for mark in [client::created_by, client::context_named] {
                    if exports.contains(&mark(imported.as_str())) {
                        out.insert(mark(local));
                    }
                }
            }
        }
        out
    }

    /// The module-level signal and memo getters and the state creating
    /// functions the project module at `path` exports, its re-exports and
    /// the functions it calls followed (cached).
    fn reactive_exports_of(&self, path: &str, depth: usize) -> Arc<BTreeSet<String>> {
        if let Some(e) = self.reactive_exports.lock().expect("reactive").get(path) {
            return e.clone();
        }
        let mut names = BTreeSet::new();
        if depth < 8
            && (krate_ir::modules::is_source_path(path) || is_host_language(path))
            && let Ok(source) = self.read(path)
        {
            let found = krate_renderer::client::reactive_exports(path, &source);
            names = found.names;
            for (exported, spec, imported) in found.calls {
                if let Some(target) = self.tiers.resolve(path, &spec)
                    && self.compiles(&target)
                    && self
                        .reactive_exports_of(&target, depth + 1)
                        .contains(&client::created_by(&imported))
                {
                    names.insert(client::created_by(&exported));
                }
            }
            for (spec, list) in found.reexports {
                let Some(target) = self.tiers.resolve(path, &spec) else {
                    continue;
                };
                if !self.compiles(&target) {
                    continue;
                }
                let inner = self.reactive_exports_of(&target, depth + 1);
                match list {
                    None => names.extend(inner.iter().cloned()),
                    Some(pairs) => {
                        for (imported, exported) in pairs {
                            for mark in [client::created_by, client::context_named] {
                                if inner.contains(&mark(&imported)) {
                                    names.insert(mark(&exported));
                                }
                            }
                            if inner.contains(&imported) {
                                names.insert(exported);
                            }
                        }
                    }
                }
            }
        }
        let names = Arc::new(names);
        self.reactive_exports
            .lock()
            .expect("reactive")
            .insert(path.to_owned(), names.clone());
        names
    }

    /// The local names `source` imports from project modules that are, hold
    /// or make a resource (see `krate_renderer::client::live_exports`).
    fn live_imports(
        &self,
        path: &str,
        source: &str,
        depth: usize,
    ) -> BTreeMap<String, client::Live> {
        use oxc_ast::ast::{ImportDeclarationSpecifier, Statement};
        let mut out = BTreeMap::new();
        if depth > 8
            || !self
                .tiers
                .import_targets(path)
                .iter()
                .any(|t| self.leads_to_live(t))
        {
            return out;
        }
        let alloc = oxc_allocator::Allocator::default();
        let st =
            oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx());
        let ret = oxc_parser::Parser::new(&alloc, source, st).parse();
        for stmt in &ret.program.body {
            let Statement::ImportDeclaration(d) = stmt else {
                continue;
            };
            let Some(target) = d
                .source
                .value
                .as_str()
                .and_then(|spec| self.tiers.resolve(path, spec))
                .filter(|t| self.leads_to_live(t))
            else {
                continue;
            };
            let exports = self.live_exports_of(&target, depth + 1);
            for s in d.specifiers.iter().flatten() {
                let live = match s {
                    ImportDeclarationSpecifier::ImportSpecifier(s) => {
                        exports.get(s.imported.name().as_str()).cloned()
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                        exports.get("default").cloned()
                    }
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {
                        (!exports.is_empty()).then(|| client::Live::Record((*exports).clone()))
                    }
                };
                if let Some(live) = live {
                    out.insert(s.local().name.to_string(), live);
                }
            }
        }
        out
    }

    /// What `live_imports` finds behind the project module at `path`, its
    /// re-exports followed (cached).
    fn live_exports_of(&self, path: &str, depth: usize) -> Arc<BTreeMap<String, client::Live>> {
        if let Some(e) = self.live_exports.lock().expect("live exports").get(path) {
            return e.clone();
        }
        let mut names = BTreeMap::new();
        if depth < 8
            && krate_ir::modules::is_source_path(path)
            && let Ok(source) = self.read(path)
        {
            for (spec, list) in client::reactive_exports(path, &source).reexports {
                let Some(target) = self
                    .tiers
                    .resolve(path, &spec)
                    .filter(|t| self.leads_to_live(t))
                else {
                    continue;
                };
                let inner = self.live_exports_of(&target, depth + 1);
                match list {
                    None => names.extend(inner.iter().map(|(k, v)| (k.clone(), v.clone()))),
                    Some(pairs) => {
                        for (imported, exported) in pairs {
                            if let Some(live) = inner.get(&imported) {
                                names.insert(exported, live.clone());
                            }
                        }
                    }
                }
            }
            let imported = client::ImportFacts {
                live: self.live_imports(path, &source, depth),
                resolved: Some(self.resolved_imports(path, &source)),
                ..Default::default()
            };
            names.extend(client::live_exports(path, &source, &imported));
        }
        let names = Arc::new(names);
        self.live_exports
            .lock()
            .expect("live exports")
            .insert(path.to_owned(), names.clone());
        names
    }

    /// Whether a project module, or one it reaches through imports, can
    /// make a resource. A text search, so that the modules of a site
    /// without one are not analyzed for them.
    fn leads_to_live(&self, path: &str) -> bool {
        if let Some(found) = self.leads_to_live.lock().expect("live imports").get(path) {
            return *found;
        }
        let mut seen = BTreeSet::from([path.to_owned()]);
        let mut queue = vec![path.to_owned()];
        let mut found = false;
        while let Some(p) = queue.pop() {
            if !self.compiles(&p) {
                continue;
            }
            let known = self
                .leads_to_live
                .lock()
                .expect("live imports")
                .get(&p)
                .copied();
            match known {
                Some(false) => continue,
                Some(true) => found = true,
                None => found = self.read(&p).is_ok_and(|s| client::mentions_live(&s)),
            }
            if found {
                break;
            }
            for t in self.tiers.import_targets(&p) {
                if seen.insert(t.clone()) {
                    queue.push(t);
                }
            }
        }
        let mut memo = self.leads_to_live.lock().expect("live imports");
        if found {
            memo.insert(path.to_owned(), true);
        } else {
            // Nothing the search reached leads to one.
            memo.extend(seen.into_iter().map(|p| (p, false)));
        }
        found
    }

    /// Runtime globals (`globalThis.<name>`) read by `krate.vendor` modules
    /// imported from `path` (transitively within vendor code).
    fn vendor_globals(&self, path: &str, source: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        if !source.contains("import") && !source.contains("export") {
            return out;
        }
        let alloc = oxc_allocator::Allocator::default();
        let st =
            oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx());
        let ret = oxc_parser::Parser::new(&alloc, source, st).parse();
        if ret.diagnostics.has_errors() {
            return out;
        }
        let info = krate_frontend::graph::module_info(&ret.program, source, path);
        for r in &info.imports {
            if r.type_only {
                continue;
            }
            let Some(target) = self.tiers.resolve(path, &r.specifier) else {
                continue;
            };
            if is_vendor_file(&target) {
                out.extend(self.vendor_file_globals(&target).iter().cloned());
            }
        }
        out
    }

    fn vendor_file_globals(&self, entry: &str) -> Arc<BTreeSet<String>> {
        if let Some(cached) = self
            .vendor_globals
            .lock()
            .expect("vendor globals")
            .get(entry)
        {
            return cached.clone();
        }
        let mut out = BTreeSet::new();
        let mut queue = vec![entry.to_owned()];
        let mut seen = BTreeSet::new();
        seen.insert(entry.to_owned());
        while let Some(file) = queue.pop() {
            let Ok(source) = self.read(&file) else {
                continue;
            };
            out.extend(client::scan_global_reads(&file, &source));
            if !source.contains("import") && !source.contains("export") {
                continue;
            }
            let alloc = oxc_allocator::Allocator::default();
            let st = oxc_span::SourceType::from_path(&file)
                .unwrap_or_else(|_| oxc_span::SourceType::tsx());
            let ret = oxc_parser::Parser::new(&alloc, &source, st).parse();
            if ret.diagnostics.has_errors() {
                continue;
            }
            let info = krate_frontend::graph::module_info(&ret.program, &source, &file);
            for r in &info.imports {
                if r.type_only {
                    continue;
                }
                let Some(target) = self.tiers.resolve(&file, &r.specifier) else {
                    continue;
                };
                if is_vendor_file(&target) && seen.insert(target.clone()) {
                    queue.push(target);
                }
            }
        }
        let out = Arc::new(out);
        self.vendor_globals
            .lock()
            .expect("vendor globals")
            .insert(entry.to_owned(), out.clone());
        out
    }

    /// Fast path: returns the already-compiled module for `path` without
    /// reading `path` from disk, falling back to `read` + `compile`.
    pub fn compile_path(&self, path: &str) -> Arc<CompiledModule> {
        if let Some(m) = self.modules.lock().expect("modules").get(path) {
            return m.clone();
        }
        let source = self.read(path).unwrap_or_default();
        self.compile(path, &source)
    }

    /// Returns cached `module_info` for `path`, if already computed.
    pub fn cached_module_info(&self, path: &str) -> Option<Arc<krate_frontend::graph::ModuleInfo>> {
        self.module_infos
            .read()
            .expect("module_infos")
            .get(path)
            .cloned()
    }

    /// Cached [`krate_frontend::graph::module_info`] for `path`.
    pub fn module_info(
        &self,
        program: &oxc_ast::ast::Program<'_>,
        source: &str,
        path: &str,
    ) -> Arc<krate_frontend::graph::ModuleInfo> {
        if let Some(info) = self.module_infos.read().expect("module_infos").get(path) {
            return info.clone();
        }
        let info = Arc::new(krate_frontend::graph::module_info(program, source, path));
        self.module_infos
            .write()
            .expect("module_infos")
            .insert(path.to_owned(), info.clone());
        info
    }

    /// The compiled form of a project module (cached).
    pub fn compile(&self, path: &str, source: &str) -> Arc<CompiledModule> {
        if let Some(m) = self.modules.lock().expect("modules").get(path) {
            return m.clone();
        }
        // A scene module registers engine files and reports warnings as
        // it is prepared, so it is always compiled.
        let cacheable = self.facade.get().is_none() && !crate::scene3d::mentions(source);
        // Reads of signals other modules export render reactively.
        let reactive = self.reactive_imports(path, source);
        let live = self.live_imports(path, source, 0);
        let resolved = self.resolved_imports(path, source);
        let inert = self.inert_imports(path, source, !reactive.is_empty());
        // Island extraction reads the tiers of the modules it imports.
        let cache_key = || {
            let mut key = String::from(source);
            for name in reactive.iter() {
                key.push_str("\0reactive:");
                key.push_str(name);
            }
            for (name, live) in &live {
                key.push_str(&format!("\0live:{name}:{live:?}"));
            }
            for (name, keys) in &inert {
                key.push_str(&format!("\0inert:{name}:{keys:?}"));
            }
            if !resolved.hooks.is_empty() {
                key.push_str(&format!("\0hooks:{:?}", resolved.hooks));
            }
            if source.contains(".env") {
                key.push('\0');
                key.push_str(&self.defines_key);
            }
            if source.contains("createCSS") {
                key.push_str("\0compat:");
                key.push_str(self.compat.as_str());
            }
            for t in self.tiers.import_targets(path) {
                key.push('\0');
                key.push_str(&t);
                key.push(':');
                key.push_str(self.tier(&t).as_str());
            }
            key
        };
        let kept = || -> Option<crate::session::KeptModule> {
            if let Some(session) = &self.session {
                return session.module(path, &cache_key());
            }
            let cached = self.cache.as_ref()?.module(path, &cache_key())?;
            Some(crate::session::KeptModule {
                module: Arc::new(cached.module),
                signal_css: cached.signal_css,
                signal_nojs: cached.signal_nojs,
            })
        };
        if cacheable && let Some(cached) = kept() {
            if let Some(css) = cached.signal_css {
                self.signal_css
                    .lock()
                    .expect("signal styles")
                    .insert(path.to_owned(), css);
            }
            if let Some(css) = cached.signal_nojs {
                self.signal_nojs
                    .lock()
                    .expect("signal styles")
                    .insert(path.to_owned(), css);
            }
            return self
                .modules
                .lock()
                .expect("modules")
                .entry(path.to_owned())
                .or_insert(cached.module)
                .clone();
        }
        // Inline server actions are the runtime's proxies in the browser.
        let proxied = self
            .tiers
            .inline_actions(path, source, crate::tiers::InlineReader::Client);
        let source = proxied.as_deref().unwrap_or(source);
        // A runtime module renders on the server only: the browser gets
        // components that keep the server's markup.
        let stub = runtime_module_stub(path, source);
        let source = stub.as_deref().unwrap_or(source);
        // Krate tier decorators (`@server`, `@static`) are blanked, offsets
        // kept, as krate-ir parses the module.
        let blanked = self.prepare(
            path,
            krate_jseval::tiers::blank_tier_decorators(Path::new(path), source),
        );
        // Islands are found at the offsets krate-ir sees.
        let Extracted {
            code,
            islands,
            mut diagnostics,
        } = extract(path, &blanked, &self.tiers);
        let code = code.unwrap_or(blanked);
        let code = with_builtin_imports(path, &code).unwrap_or(code);
        let imports = client::ImportFacts {
            renderers: self.renderer_imports(path, source),
            reactive: reactive.clone(),
            live: live.clone(),
            resolved: Some(resolved.clone()),
            inert: inert.clone(),
        };
        let mut client = match client::compile_module_full(&self.root, path, &code, &imports) {
            Ok(mut m) => {
                if let Some(manifest) = &self.manifest {
                    let sealed = self.facade.get();
                    through_facade(&mut m, |n| match sealed {
                        Some(names) => names.contains(n),
                        None => manifest.module_of(n).is_some(),
                    });
                }
                m
            }
            Err(errs) => {
                diagnostics.extend(errs.into_iter().map(|d| {
                    if d.file.is_empty() {
                        d.with_span(path, 0, 0)
                    } else {
                        d
                    }
                }));
                ClientModule::default()
            }
        };
        client.globals.extend(self.vendor_globals(path, source));
        diagnostics.extend(client.diagnostics.iter().cloned().map(|d| {
            if d.file.is_empty() {
                d.with_span(path, 0, 0)
            } else {
                d
            }
        }));
        // The project's own modules get Go's source warnings.
        if !in_node_modules(path) && Path::new(path).starts_with(&self.root) {
            diagnostics.extend(crate::lints::module_with_renderers(
                path,
                source,
                &self.base_path,
                &imports.renderers,
            ));
        }
        let m = Arc::new(CompiledModule {
            client,
            islands,
            diagnostics,
        });
        if cacheable
            && (self.session.is_some() || self.cache.is_some())
            && !m.diagnostics.iter().any(|d| !d.is_warning())
        {
            let of = |styles: &Mutex<BTreeMap<String, String>>| {
                styles.lock().expect("signal styles").get(path).cloned()
            };
            let signal_css = of(&self.signal_css);
            let signal_nojs = of(&self.signal_nojs);
            if let Some(session) = &self.session {
                let module = m.clone();
                session.store_module(
                    path,
                    &cache_key(),
                    crate::session::KeptModule {
                        module,
                        signal_css,
                        signal_nojs,
                    },
                );
            } else if let Some(cache) = &self.cache {
                cache.store_module(
                    path,
                    &cache_key(),
                    &crate::cache::CachedModule {
                        module: (*m).clone(),
                        signal_css,
                        signal_nojs,
                    },
                );
            }
        }
        self.modules
            .lock()
            .expect("modules")
            .entry(path.to_owned())
            .or_insert(m)
            .clone()
    }

    /// The module an asset import becomes: its URL as the default export, or
    /// the text of a `?raw` import. The file of a URL is read once; its URL is
    /// the hash of those bytes, and they are what the build publishes.
    pub fn asset_module(&self, path: &str) -> Result<String, Vec<Diagnostic>> {
        use krate_frontend::resolve::{DataQuery, data_query};
        let value = match data_query(path) {
            Some((file, DataQuery::Raw)) => {
                let bytes = self.asset_bytes(file)?;
                String::from_utf8_lossy(&bytes).into_owned()
            }
            Some((file, DataQuery::Url)) => self.asset(file)?,
            None => self.asset(path)?,
        };
        Ok(format!(
            "export default {};\n",
            serde_json::to_string(&value).unwrap_or_default()
        ))
    }

    /// The content of an imported file, when the project may publish it.
    fn asset_bytes(&self, path: &str) -> Result<Vec<u8>, Vec<Diagnostic>> {
        let roots = self.asset_roots.get_or_init(AssetRoots::default);
        roots
            .check(path)
            .and_then(|real| std::fs::read(&real).map_err(|e| format!("cannot read {path}: {e}")))
            .map_err(|msg| {
                let d = Diagnostic::error(msg).with_span(path, 0, 0).with_hint(
                    "keep imported files inside the project, or install them as a package",
                );
                self.asset_errors
                    .lock()
                    .expect("asset errors")
                    .push(d.clone());
                vec![d]
            })
    }

    /// The published URL of an asset file (under the base path), read and
    /// registered once.
    pub fn asset(&self, path: &str) -> Result<String, Vec<Diagnostic>> {
        let existing = self.assets.lock().expect("assets").get(path).cloned();
        let asset = match existing {
            Some(a) => a,
            None => {
                let bytes = self.asset_bytes(path)?;
                let asset = Asset {
                    url: asset_url(path, &bytes),
                    bytes: bytes.into(),
                };
                if let Some(index) = &self.asset_index {
                    index
                        .lock()
                        .expect("asset index")
                        .insert(asset.url.clone(), path.into());
                }
                self.assets
                    .lock()
                    .expect("assets")
                    .entry(path.to_owned())
                    .or_insert(asset)
                    .clone()
            }
        };
        Ok(format!("{}{}", self.base_path, asset.url))
    }

    /// Every asset imported so far, by file.
    pub fn assets(&self) -> BTreeMap<String, Asset> {
        self.assets.lock().expect("assets").clone()
    }

    /// The asset imports that were refused.
    pub fn asset_errors(&self) -> Vec<Diagnostic> {
        self.asset_errors.lock().expect("asset errors").clone()
    }

    /// Records the names the runtime facade exports (see `facade`).
    pub fn seal_facade(&self, names: BTreeSet<String>) {
        let _ = self.facade.set(names);
    }

    /// Every module compiled so far, by path.
    pub fn compiled(&self) -> BTreeMap<String, Arc<CompiledModule>> {
        self.modules.lock().expect("modules").clone()
    }

    /// A stylesheet, processed once: its `@import`s inlined (each file's
    /// relative `url()`s published), Tailwind directives applied, and for
    /// CSS modules, class names scoped.
    pub fn stylesheet(&self, path: &str) -> Option<Arc<Stylesheet>> {
        if let Some(s) = self.styles.lock().expect("styles").get(path) {
            return Some(s.clone());
        }
        let text = std::fs::read_to_string(path).ok()?;
        self.check_css(path, &text);
        let dir = Path::new(path).parent().unwrap_or(Path::new(""));
        let text = krate_css::balance(&self.relative_urls_of(path, dir, &text));
        let mut missing = None;
        let root = self.root.to_string_lossy().into_owned();
        let text = if text.contains("@import") {
            let tiers = self.tiers.clone();
            krate_css::inline_imports_with(
                &text,
                &dir.to_string_lossy(),
                krate_css::ImportOptions {
                    root: if root.is_empty() {
                        dir.to_string_lossy().into_owned()
                    } else {
                        root.clone()
                    },
                    allow_roots: self.css_import_roots.clone(),
                    package_roots: self
                        .package_roots
                        .get_or_init(|| {
                            let find = || linked_package_roots(&self.root);
                            match &self.session {
                                Some(session) => session.package_roots(find),
                                None => find(),
                            }
                        })
                        .clone(),
                    resolve: Some(Box::new(move |spec: &str, from: &str| {
                        resolve_css_specifier(&tiers, spec, from)
                    })),
                    rewrite_urls: Some(Box::new(|css: &[u8], d: &str| {
                        let css = String::from_utf8_lossy(css);
                        krate_css::balance(&self.relative_urls_of(d, Path::new(d), &css))
                            .into_bytes()
                    })),
                    missing: Some(Box::new(|m| {
                        missing.get_or_insert(m);
                    })),
                    tailwind: krate_css::TailwindImportMode::Keep,
                    ..Default::default()
                },
            )
        } else {
            text
        };
        if let Some(m) = missing {
            let file = if m.from.is_empty() { path } else { &m.from };
            let file = Path::new(file).strip_prefix(&self.root).map_or_else(
                |_| file.to_owned(),
                |r| r.to_string_lossy().replace('\\', "/"),
            );
            let hint = if m.hint.is_empty() {
                "fix the path, or restore the file if it was moved; a relative @import that does not resolve would otherwise be shipped as written and 404 in the browser".to_owned()
            } else {
                m.hint
            };
            self.style_errors.lock().expect("style errors").push(
                Diagnostic::error(m.msg)
                    .with_code("KR7145")
                    .with_span(file, m.line as i64, m.col as i64)
                    .with_hint(hint),
            );
        }
        let text = match &self.tailwind {
            Some(tw) => tw.process(path, &text),
            None => text,
        };
        let sheet = if path.ends_with(".module.css") {
            let (css, mapping) = krate_css::process_module(&self.tiers.stable_path(path), &text);
            Stylesheet {
                path: path.to_owned(),
                css,
                classes: mapping
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            }
        } else {
            Stylesheet {
                path: path.to_owned(),
                css: text,
                classes: BTreeMap::new(),
            }
        };
        let sheet = Arc::new(sheet);
        self.styles
            .lock()
            .expect("styles")
            .insert(path.to_owned(), sheet.clone());
        Some(sheet)
    }
}

/// The real directories of the packages in the project's node_modules
/// that are links (pnpm workspace packages, a store outside the project):
/// a stylesheet of one may live outside the project, as Go allows any
/// `@import` reached through node_modules.
/// The renderer boundary components a module declares: a `@renderer`
/// decorator or a `"use renderer"` / `"@renderer"` directive (Go's
/// IsRendererFn and IsRendererDecl). Each is its local name and the name
/// it is exported as ("default" for a default export), if it is.
fn renderer_exports(path: &str, source: &str) -> Vec<(String, Option<String>)> {
    use oxc_ast::ast::{ExportDefaultDeclarationKind, Statement};
    if !source.contains("renderer") {
        return Vec::new();
    }
    let mut locals: Vec<(String, bool)> = Vec::new();
    let mut text = std::borrow::Cow::Borrowed(source);
    if let Some(scan) = krate_jseval::tiers::scan_tiers(Path::new(path), source) {
        for m in scan.marks.iter().filter(|m| m.tier == "renderer") {
            locals.push((m.name.clone(), m.is_default));
        }
        text = std::borrow::Cow::Owned(scan.source);
    }
    let alloc = oxc_allocator::Allocator::default();
    let st = oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx());
    let ret = oxc_parser::Parser::new(&alloc, &text, st).parse();
    if ret.diagnostics.has_errors() {
        return Vec::new();
    }
    for name in krate_frontend::graph::directives::renderer_functions(&ret.program) {
        locals.push((name, false));
    }
    let mut out = Vec::new();
    for (local, is_default) in locals {
        let mut exported = is_default.then(|| "default".to_owned());
        for stmt in &ret.program.body {
            match stmt {
                Statement::ExportDeclaration(e) => {
                    let declares = match &e.declaration {
                        oxc_ast::ast::Declaration::FunctionDeclaration(f) => {
                            f.id.as_ref().is_some_and(|i| i.name == local.as_str())
                        }
                        oxc_ast::ast::Declaration::VariableDeclaration(v) => {
                            v.declarations.iter().any(|x| {
                                x.id.get_identifier_name()
                                    .is_some_and(|n| n == local.as_str())
                            })
                        }
                        _ => false,
                    };
                    if declares {
                        exported = Some(local.clone());
                    }
                }
                Statement::ExportNamedDeclaration(e) => {
                    for s in &e.specifiers {
                        if s.local.name() == local.as_str() {
                            exported = Some(s.exported.name().to_string());
                        }
                    }
                }
                Statement::ExportDefaultDeclaration(e) => {
                    let hit = match &e.declaration {
                        ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                            f.id.as_ref().is_some_and(|i| i.name == local.as_str())
                        }
                        ExportDefaultDeclarationKind::Identifier(i) => i.name == local.as_str(),
                        _ => false,
                    };
                    if hit {
                        exported = Some("default".to_owned());
                    }
                }
                _ => {}
            }
        }
        if !local.is_empty() || exported.is_some() {
            out.push((local, exported));
        }
    }
    out
}

/// The re-exports of a module: the specifier and the `(imported,
/// exported)` names (None for `export *`).
fn reexports(path: &str, source: &str) -> Vec<(String, Option<Vec<(String, String)>>)> {
    use oxc_ast::ast::{ImportDeclarationSpecifier, Statement};
    if !source.contains("export") {
        return Vec::new();
    }
    let text = krate_jseval::tiers::blank_tier_decorators(Path::new(path), source);
    let alloc = oxc_allocator::Allocator::default();
    let st = oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx());
    let ret = oxc_parser::Parser::new(&alloc, &text, st).parse();
    let spec = |v: &oxc_ast::ast::StringLiteral<'_>| v.value.as_str().unwrap_or("").to_owned();
    let mut out = Vec::new();
    for stmt in &ret.program.body {
        match stmt {
            Statement::ExportFromDeclaration(e) => {
                let list = e
                    .specifiers
                    .iter()
                    .map(|s| (s.local.name().to_string(), s.exported.name().to_string()))
                    .collect();
                out.push((spec(&e.source), Some(list)));
            }
            // `import { A } from "./a"; export { A }`.
            Statement::ExportNamedDeclaration(e) => {
                for s in &e.specifiers {
                    let local = s.local.name();
                    for st in &ret.program.body {
                        let Statement::ImportDeclaration(d) = st else {
                            continue;
                        };
                        for i in d.specifiers.iter().flatten() {
                            let imported = match i {
                                ImportDeclarationSpecifier::ImportSpecifier(i)
                                    if i.local.name == local.as_str() =>
                                {
                                    i.imported.name().to_string()
                                }
                                ImportDeclarationSpecifier::ImportDefaultSpecifier(i)
                                    if i.local.name == local.as_str() =>
                                {
                                    "default".to_owned()
                                }
                                _ => continue,
                            };
                            out.push((
                                spec(&d.source),
                                Some(vec![(imported, s.exported.name().to_string())]),
                            ));
                        }
                    }
                }
            }
            Statement::ExportAllDeclaration(e) if e.exported.is_none() => {
                out.push((spec(&e.source), None));
            }
            _ => {}
        }
    }
    out
}

fn linked_package_roots(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut dirs = vec![root.join("node_modules")];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            let path = e.path();
            if name.starts_with('@') && dir.ends_with("node_modules") {
                dirs.push(path);
                continue;
            }
            if e.file_type().is_ok_and(|t| t.is_symlink())
                && let Ok(real) = krate_diag::paths::canonicalize(&path)
                && !real.starts_with(root)
            {
                out.push(real.to_string_lossy().into_owned());
            }
        }
    }
    out.sort();
    out
}

/// A bare `@import` specifier (`pkg/dist/x.css`, `@scope/pkg`) as a file:
/// a subpath through the module resolver when it names a stylesheet, a
/// package name through its package.json `style` field.
pub(crate) fn resolve_css_specifier(
    tiers: &TierAnalyzer,
    spec: &str,
    from_dir: &str,
) -> Option<String> {
    let importer = Path::new(from_dir).join("index.css");
    let importer = importer.to_string_lossy();
    if let Some(p) = tiers.resolve(&importer, spec)
        && p.to_ascii_lowercase().ends_with(".css")
    {
        return Some(p);
    }
    let parts: Vec<&str> = spec.split('/').collect();
    let n = if spec.starts_with('@') { 2 } else { 1 };
    if parts.len() < n {
        return None;
    }
    let (pkg, sub) = (parts[..n].join("/"), parts[n..].join("/"));
    let mut dir =
        Some(krate_diag::paths::canonicalize(from_dir).unwrap_or_else(|_| from_dir.into()));
    while let Some(d) = dir {
        let pkg_dir = d.join("node_modules").join(&pkg);
        if pkg_dir.is_dir() {
            if !sub.is_empty() {
                let f = pkg_dir.join(&sub);
                return f.is_file().then(|| f.to_string_lossy().into_owned());
            }
            let manifest: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(pkg_dir.join("package.json")).ok()?)
                    .ok()?;
            let style = manifest.get("style")?.as_str()?;
            let f = pkg_dir.join(style);
            return f.is_file().then(|| f.to_string_lossy().into_owned());
        }
        dir = d.parent().map(Path::to_path_buf);
    }
    None
}

impl ClientCompiler {
    /// `url(./x.woff2)` and `url("../img/a.png")` of a stylesheet as the
    /// published URLs of those files. Absolute, root-relative, `data:` and
    /// fragment URLs, and files that cannot be published, stay as they are.
    /// [`Self::relative_urls`], with a warning for each relative `url()`
    /// that points outside the project (it is left as written).
    fn relative_urls_of(&self, file: &str, dir: &Path, css: &str) -> String {
        let roots = self.asset_roots.get_or_init(AssetRoots::default);
        let mut rest = css;
        while let Some(i) = rest.find("url(") {
            rest = &rest[i + 4..];
            let Some(end) = rest.find(')') else { break };
            let raw = rest[..end].trim();
            let inner = raw.trim_matches(|c| c == '"' || c == '\'');
            let target = inner.split(['?', '#']).next().unwrap_or("");
            if !target.is_empty()
                && !inner.starts_with('/')
                && !inner.starts_with('#')
                && !inner.contains(':')
                && is_asset(target)
            {
                let f = dir.join(target);
                let f = krate_diag::paths::canonicalize(&f).unwrap_or(f);
                if f.exists() && roots.check(&f.to_string_lossy()).is_err() {
                    self.style_warnings.lock().expect("style warnings").push(
                        Diagnostic::error(format!(
                            "url({raw}) points outside the project root and was left as written"
                        ))
                        .with_severity(krate_diag::Severity::Warning)
                        .with_span(self.rel(file), 0, 0),
                    );
                }
            }
            rest = &rest[end..];
        }
        self.relative_urls(dir, css)
    }

    fn relative_urls(&self, dir: &Path, css: &str) -> String {
        let mut out = String::with_capacity(css.len());
        let mut rest = css;
        while let Some(i) = rest.find("url(") {
            out.push_str(&rest[..i + 4]);
            rest = &rest[i + 4..];
            let Some(end) = rest.find(')') else { break };
            let raw = &rest[..end];
            let trimmed = raw.trim();
            let (quote, inner) = match trimmed.chars().next() {
                Some(q @ ('"' | '\'')) if trimmed.len() >= 2 && trimmed.ends_with(q) => {
                    (Some(q), &trimmed[1..trimmed.len() - 1])
                }
                _ => (None, trimmed),
            };
            let target = inner.split(['?', '#']).next().unwrap_or("");
            let local = !target.is_empty()
                && !inner.starts_with('/')
                && !inner.starts_with('#')
                && !inner.contains(':')
                && is_asset(target);
            let roots = self.asset_roots.get_or_init(AssetRoots::default);
            let published = local
                .then(|| {
                    let file = dir.join(target);
                    let file = krate_diag::paths::canonicalize(&file).unwrap_or(file);
                    let file = file.to_string_lossy();
                    // A file outside the project stays as written (with a
                    // warning, see relative_urls_of).
                    roots.check(&file).ok()?;
                    self.asset(&file).ok()
                })
                .flatten();
            match published {
                Some(url) => {
                    let suffix = &inner[target.len()..];
                    let q = quote.map(String::from).unwrap_or_default();
                    out.push_str(&format!("{q}{url}{suffix}{q}"));
                }
                None => out.push_str(raw),
            }
            rest = &rest[end..];
        }
        out.push_str(rest);
        out
    }
}

/// Moves the names a compiled module imports from `@krate/runtime` that
/// the trimmed runtime has (createSignal, ...) to its `krate:runtime`
/// facade: importing the package's index would bundle every module it
/// re-exports that has side effects.
fn through_facade(m: &mut ClientModule, in_facade: impl Fn(&str) -> bool) {
    use oxc_ast::ast::{ImportDeclarationSpecifier, Statement};
    if !m.code.contains("@krate/runtime") {
        return;
    }
    let alloc = oxc_allocator::Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, &m.code, oxc_span::SourceType::mjs()).parse();
    if ret.diagnostics.has_errors() {
        return;
    }
    let mut edits: Vec<(u32, u32, String)> = Vec::new();
    for s in &ret.program.body {
        let Statement::ImportDeclaration(d) = s else {
            continue;
        };
        if d.source.value.as_str() != Some("@krate/runtime") {
            continue;
        }
        let Some(specs) = &d.specifiers else { continue };
        let mut facade = Vec::new();
        let mut rest = Vec::new();
        for sp in specs {
            match sp {
                ImportDeclarationSpecifier::ImportSpecifier(sp) => {
                    let imported = sp.imported.name().to_string();
                    let text = format!("{imported} as {}", sp.local.name);
                    if in_facade(&imported) {
                        m.runtime.insert(imported);
                        facade.push(text);
                    } else {
                        rest.push(text);
                    }
                }
                _ => {
                    rest.clear();
                    facade.clear();
                    break;
                }
            }
        }
        if facade.is_empty() {
            continue;
        }
        let mut text = format!(
            "import {{ {} }} from \"{}\";",
            facade.join(", "),
            client::RUNTIME_SPECIFIER
        );
        if !rest.is_empty() {
            text.push_str(&format!(
                "\nimport {{ {} }} from \"@krate/runtime\";",
                rest.join(", ")
            ));
        }
        edits.push((d.span.start, d.span.end, text));
    }
    for (start, end, text) in edits.into_iter().rev() {
        m.code.replace_range(start as usize..end as usize, &text);
    }
}

/// The built-in tags a module may use without importing them.
const BUILTIN_TAGS: &[&str] = &[
    "Head",
    "Icon",
    "Image",
    "Link",
    "Script",
    "Style",
    "Suspense",
    "SyntaxHighlight",
];

/// The alias of a built-in tag in a module that also reads its name as a
/// global value (Go's islandTagAlias).
const TAG_ALIAS: &str = "__krateTag_";

/// The module with an import of the built-in tags it uses as globals
/// (`<Link>` without an import), from @krate/runtime, prepended on its
/// first line (line numbers are kept). None when it uses none. A module
/// that also reads the name as a value (`new Image()` is the DOM
/// constructor) gets the tag under an alias, its tags renamed to it.
pub(crate) fn with_builtin_imports(path: &str, source: &str) -> Option<String> {
    use oxc_ast::ast::{IdentifierReference, JSXElementName};
    use oxc_ast_visit::Visit;
    struct Globals<'s> {
        scoping: &'s oxc_semantic::Scoping,
        found: BTreeSet<&'static str>,
        /// Where each tag's names start.
        at: Vec<(&'static str, u32)>,
        /// Tags whose name is also read as a global value.
        read: BTreeSet<&'static str>,
    }
    impl Globals<'_> {
        fn global(&self, id: &IdentifierReference<'_>) -> Option<&'static str> {
            let tag = BUILTIN_TAGS.iter().find(|t| **t == id.name.as_str())?;
            id.reference_id
                .get()
                .is_some_and(|r| self.scoping.get_reference(r).symbol_id().is_none())
                .then_some(*tag)
        }
    }
    impl<'a> Visit<'a> for Globals<'_> {
        fn visit_jsx_element_name(&mut self, name: &JSXElementName<'a>) {
            if let JSXElementName::IdentifierReference(id) = name
                && let Some(tag) = self.global(id)
            {
                self.found.insert(tag);
                self.at.push((tag, id.span.start));
            }
        }
        fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
            if let Some(tag) = self.global(id) {
                self.read.insert(tag);
            }
        }
    }
    if !BUILTIN_TAGS
        .iter()
        .any(|t| source.contains(&format!("<{t}")))
    {
        return None;
    }
    let alloc = oxc_allocator::Allocator::default();
    let st = crate::islands::source_type(path);
    let ret = oxc_parser::Parser::new(&alloc, source, st).parse();
    if ret.diagnostics.has_errors() {
        return None;
    }
    let semantic = oxc_semantic::SemanticBuilder::new()
        .build(&ret.program)
        .semantic;
    let mut g = Globals {
        scoping: semantic.scoping(),
        found: BTreeSet::new(),
        at: Vec::new(),
        read: BTreeSet::new(),
    };
    g.visit_program(&ret.program);
    if g.found.is_empty() {
        return None;
    }
    let mut code = source.to_owned();
    let mut at = g.at;
    at.sort_by_key(|(_, a)| std::cmp::Reverse(*a));
    for (tag, a) in at {
        if g.read.contains(tag) {
            code.insert_str(a as usize, TAG_ALIAS);
        }
    }
    let names: Vec<String> = g
        .found
        .iter()
        .map(|t| {
            if g.read.contains(t) {
                format!("{t} as {TAG_ALIAS}{t}")
            } else {
                (*t).to_owned()
            }
        })
        .collect();
    Some(format!(
        "import {{ {} }} from \"@krate/runtime\";{code}",
        names.join(", ")
    ))
}

/// `source` with imports of the host names it uses without declaring
/// them, before its first line.
fn with_global_imports(
    path: &str,
    source: &str,
    globals: &[(&'static str, &'static str)],
) -> Option<String> {
    use oxc_ast_visit::Visit;
    if !globals.iter().any(|(n, _)| source.contains(n)) {
        return None;
    }
    struct Free<'s> {
        scoping: &'s oxc_semantic::Scoping,
        names: &'s [(&'static str, &'static str)],
        found: BTreeSet<usize>,
    }
    impl<'a> Visit<'a> for Free<'_> {
        fn visit_identifier_reference(&mut self, id: &oxc_ast::ast::IdentifierReference<'a>) {
            if let Some(i) = self.names.iter().position(|(n, _)| *n == id.name.as_str())
                && id
                    .reference_id
                    .get()
                    .is_some_and(|r| self.scoping.get_reference(r).symbol_id().is_none())
            {
                self.found.insert(i);
            }
        }
    }
    let alloc = oxc_allocator::Allocator::default();
    let st = crate::islands::source_type(path);
    let ret = oxc_parser::Parser::new(&alloc, source, st).parse();
    if ret.diagnostics.has_errors() {
        return None;
    }
    let semantic = oxc_semantic::SemanticBuilder::new()
        .build(&ret.program)
        .semantic;
    let mut f = Free {
        scoping: semantic.scoping(),
        names: globals,
        found: BTreeSet::new(),
    };
    f.visit_program(&ret.program);
    if f.found.is_empty() {
        return None;
    }
    let mut imports = String::new();
    for i in f.found {
        let (name, spec) = globals[i];
        imports.push_str(&format!("import {{ {name} }} from \"{spec}\";"));
    }
    Some(format!("{imports}{source}"))
}

/// The JavaScript module a stylesheet import becomes: the class map of a
/// CSS module, nothing for a plain stylesheet (its CSS is linked by the
/// page).
pub fn stylesheet_module(sheet: &Stylesheet) -> String {
    if sheet.classes.is_empty() && !sheet.path.ends_with(".module.css") {
        return "export {};\n".into();
    }
    let obj = serde_json::to_string(&sheet.classes).unwrap_or_else(|_| "{}".into());
    format!("export default {obj};\n")
}

/// The source transform of the Krate client bundle.
pub struct KrateTransform {
    pub compiler: Arc<ClientCompiler>,
    /// The app's short scope class names.
    pub(crate) names: Arc<crate::scope_names::ScopeNames>,
    pub(crate) icons: Arc<crate::client_icons::ClientIcons>,
    /// Modules bundled as other code than they compile to (see compact.rs).
    pub(crate) settled: Arc<BTreeMap<String, String>>,
}

impl SourceTransform for KrateTransform {
    fn transform(&self, path: &str, source: &str) -> Option<Result<String, Vec<Diagnostic>>> {
        if is_asset(path) {
            return Some(self.compiler.asset_module(path));
        }
        if path.ends_with(".css") {
            let sheet = self.compiler.stylesheet(path)?;
            return Some(Ok(stylesheet_module(&sheet)));
        }
        if !self.compiler.compiles(path) {
            return None;
        }
        // What the build reads for the module: a Markdown file's page
        // module, the component a page names, named runtime imports, or what
        // stands in for the file.
        let read;
        let source = if crate::sources::is_markdown(path)
            || self.compiler.is_entry(path)
            || source.contains("* as ")
            || self.compiler.tiers.replaces(path)
        {
            read = match self.compiler.read(path) {
                Ok(s) => s,
                Err(d) => return Some(Err(d)),
            };
            read.as_str()
        } else {
            source
        };
        if self.compiler.tier(path) != Tier::Krate {
            return Some(Err(vec![
                Diagnostic::error(
                    "an island module (it uses React packages) is imported by Krate code for something other than rendering it",
                )
                .with_code("KR8013")
                .with_span(path, 0, 0)
                .with_hint("import its components and render them as tags; hooks of React packages run inside islands only"),
            ]));
        }
        let m = self.compiler.compile(path, source);
        if m.diagnostics.iter().any(|d| !d.is_warning()) {
            return Some(Err(m
                .diagnostics
                .iter()
                .filter(|d| !d.is_warning())
                .cloned()
                .collect()));
        }
        let code = self.settled.get(path).unwrap_or(&m.client.code);
        let code = self.names.apply(code);
        Some(Ok(self.icons.apply(&code).into_owned()))
    }
}

/// A transform that reads project files with their source marks (a dev
/// build with source locations).
struct Located {
    inner: Arc<dyn SourceTransform>,
    tiers: Arc<TierAnalyzer>,
}

impl SourceTransform for Located {
    fn transform(&self, path: &str, source: &str) -> Option<Result<String, Vec<Diagnostic>>> {
        match self.tiers.locate(path, source) {
            Some(marked) => {
                let out = self.inner.transform(path, &marked);
                out.or(Some(Ok(marked)))
            }
            None => self.inner.transform(path, source),
        }
    }
}

/// Puts source marks in the project files `req` bundles, when the build has
/// source locations.
pub(crate) fn locate_sources(req: &mut crate::bundler::BundleRequest, tiers: &Arc<TierAnalyzer>) {
    if tiers.locates()
        && let Some(inner) = req.transform.take()
    {
        req.transform_key.push_str(" located");
        req.transform = Some(Arc::new(Located {
            inner,
            tiers: tiers.clone(),
        }));
    }
}

/// The stylesheet-only transform of island bundles (their sources are
/// compiled by the bundler's own JSX transform).
pub struct StyleTransform {
    pub compiler: Arc<ClientCompiler>,
}

impl SourceTransform for StyleTransform {
    fn transform(&self, path: &str, source: &str) -> Option<Result<String, Vec<Diagnostic>>> {
        let out = self.unkeyed(path, source);
        self.keyed(path, source, out)
    }
}

impl StyleTransform {
    /// `out` (or the source) with its createContext call sites keyed, for
    /// context across islands (see [`crate::context_keys`]).
    fn keyed(
        &self,
        path: &str,
        source: &str,
        out: Option<Result<String, Vec<Diagnostic>>>,
    ) -> Option<Result<String, Vec<Diagnostic>>> {
        if path.ends_with(".css") || is_asset(path) {
            return out;
        }
        let root = &self.compiler.root;
        match out {
            Some(Ok(code)) => Some(Ok(
                crate::context_keys::key_module(root, path, &code).unwrap_or(code)
            )),
            None => crate::context_keys::key_module(root, path, source).map(Ok),
            err => err,
        }
    }

    fn unkeyed(&self, path: &str, source: &str) -> Option<Result<String, Vec<Diagnostic>>> {
        if is_asset(path) {
            return Some(self.compiler.asset_module(path));
        }
        if !path.ends_with(".css") {
            if !Self::is_source(path) {
                let stripped = strip_tier_decorators(path, source);
                // An installed package of Krate components uses the built-in
                // tags as globals too.
                let code = stripped.as_deref().unwrap_or(source);
                let tags = (path.ends_with(".tsx") || path.ends_with(".jsx"))
                    .then(|| with_builtin_imports(path, code))
                    .flatten();
                return tags.or(stripped).map(Ok);
            }
            let stripped = strip_tier_decorators(path, source);
            let source = stripped.as_deref().unwrap_or(source);
            // Inline server actions are the runtime's proxies in islands;
            // one that captures component values cannot be sealed there.
            if let Some(reg) = self.compiler.tiers.actions() {
                let errors = reg.island_errors(path, source);
                if !errors.is_empty() {
                    return Some(Err(errors));
                }
            }
            let proxied = self.compiler.tiers.inline_actions(
                path,
                source,
                crate::tiers::InlineReader::Client,
            );
            let code = proxied.as_deref().unwrap_or(source);
            // Built-in tags used as globals (`<Link>` without an import),
            // as the client compile provides them.
            return match with_builtin_imports(path, code) {
                Some(out) => Some(Ok(out)),
                None => proxied.or(stripped).map(Ok),
            };
        }
        let sheet = self.compiler.stylesheet(path)?;
        Some(Ok(stylesheet_module(&sheet)))
    }
}

impl StyleTransform {
    fn is_source(path: &str) -> bool {
        krate_ir::modules::is_source_path(path) && !krate_frontend::resolve::in_node_modules(path)
    }
}

/// [`StyleTransform`] for server bundles: project modules also get the
/// environment defines and an import of the built-in tags they use as
/// globals (`<Head>` without an import), as the static render sees them.
pub struct ServerTransform {
    pub compiler: Arc<ClientCompiler>,
}

impl SourceTransform for ServerTransform {
    fn transform(&self, path: &str, source: &str) -> Option<Result<String, Vec<Diagnostic>>> {
        // Inline server actions seal what they capture (the island's
        // client rewrite then no longer applies: the text changed).
        let sealed =
            self.compiler
                .tiers
                .inline_actions(path, source, crate::tiers::InlineReader::Server);
        let original = source;
        let source = sealed.as_deref().unwrap_or(source);
        let style = StyleTransform {
            compiler: self.compiler.clone(),
        };
        if let Some(out) = style.unkeyed(path, source) {
            return style.keyed(path, source, Some(out));
        }
        if path.split(['/', '\\']).any(|c| c == "node_modules")
            || !krate_ir::modules::is_source_path(path)
        {
            let stripped = strip_tier_decorators(path, source);
            return style.keyed(path, source, stripped.map(Ok));
        }
        let defined = crate::defines::apply(path, source, &self.compiler.defines);
        let code = defined.as_deref().unwrap_or(source);
        let out = match with_builtin_imports(path, code) {
            Some(out) => Some(Ok(out)),
            None => defined.or_else(|| sealed.clone()).map(Ok),
        };
        let out = style.keyed(path, sealed.as_deref().unwrap_or(original), out);
        let marks = self
            .compiler
            .tiers
            .actions()
            .and_then(|r| r.server_marks(path));
        match (marks, out) {
            (Some(m), None) => Some(Ok(format!("{source}{m}"))),
            (Some(m), Some(Ok(text))) => Some(Ok(text + &m)),
            (_, out) => out,
        }
    }
}

fn strip_tier_decorators(path: &str, source: &str) -> Option<String> {
    if !source.contains('@') || !krate_ir::modules::is_source_path(path) {
        return None;
    }
    let scan = krate_jseval::tiers::scan_tiers(Path::new(path), source)?;
    (scan.source != source).then_some(scan.source)
}

/// The runtime names a set of compiled modules needs, with the helpers'.
pub fn runtime_usage<'m>(
    modules: impl IntoIterator<Item = &'m ClientModule>,
    extra_helpers: &[&str],
    islands: bool,
) -> RuntimeUsage {
    let entry = ClientModule {
        client: extra_helpers.iter().map(|s| (*s).to_owned()).collect(),
        ..ClientModule::default()
    };
    let mut all: Vec<&ClientModule> = modules.into_iter().collect();
    all.push(&entry);
    let mut usage = RuntimeUsage::of(all);
    if islands {
        usage
            .names
            .extend(ISLANDS_RUNTIME.iter().map(|s| (*s).to_owned()));
    }
    usage
}

/// The `krate:runtime` facade: the used names re-exported from the
/// runtime's ES modules. Only those: the client helpers are trimmed to
/// the same names ([`krate_renderer::runtime::trimmed_prelude`]), so the
/// runtime modules nothing uses are never bundled.
pub fn runtime_facade(
    usage: &RuntimeUsage,
    manifest: &RuntimeManifest,
    dist: &Path,
) -> Result<String, Vec<String>> {
    let prelude = prelude_imports();
    let names: BTreeSet<String> = usage
        .names
        .iter()
        .filter(|n| prelude.contains(*n) || manifest.module_of(n).is_some())
        .cloned()
        .collect();
    RuntimeUsage { names }.esm_entry(manifest, &dist.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn javascript_layouts_import_only_unbound_builtin_tags() {
        let src = r#"export default function Layout({ children }) {
            return <><Head><html lang="en" /></Head>{children}</>;
        }"#;
        let out = with_builtin_imports("_layout.js", src).unwrap();
        assert!(
            out.starts_with(r#"import { Head } from "@krate/runtime";"#),
            "{out}"
        );
        let local = "export function Layout({ Head }) { return <Head />; }";
        assert!(with_builtin_imports("_layout.js", local).is_none());
    }

    /// Go's tagImports: `new Image()` stays the DOM constructor in a module
    /// that also renders the built-in <Image>.
    #[test]
    fn a_tag_read_as_a_value_is_imported_under_an_alias() {
        let src = "export function P() { const i = new Image(); return <p><Image src=\"a\" /><Link href=\"/\">x</Link></p>; }";
        let out = with_builtin_imports("p.tsx", src).unwrap();
        assert!(
            out.starts_with("import { Image as __krateTag_Image, Link } from \"@krate/runtime\";"),
            "{out}"
        );
        assert!(out.contains("new Image()"), "{out}");
        assert!(out.contains("<__krateTag_Image src"), "{out}");
        assert!(out.contains("<Link href"), "{out}");
    }

    fn write(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "x").unwrap();
    }

    /// node_modules directories above the project and its workspace are
    /// not asset sources; the project's and the workspace's are.
    #[test]
    fn assets_come_from_the_project_and_its_workspace_only() {
        let t = tempfile::tempdir().unwrap();
        let base = krate_diag::paths::canonicalize(t.path()).unwrap();
        let outside = base.join("node_modules/pkg/evil.png");
        write(&outside);
        let ws = base.join("ws");
        write(&ws.join("pnpm-workspace.yaml"));
        let in_ws = ws.join("node_modules/.pnpm/pkg/node_modules/pkg/logo.png");
        write(&in_ws);
        let app = ws.join("apps/a");
        let own = app.join("node_modules/pkg/own.png");
        write(&own);
        write(&app.join("src/x.png"));
        let roots = AssetRoots::for_project(&app);
        assert!(roots.check(&own.to_string_lossy()).is_ok());
        assert!(roots.check(&in_ws.to_string_lossy()).is_ok());
        assert!(
            roots
                .check(&app.join("src/x.png").to_string_lossy())
                .is_ok()
        );
        let e = roots.check(&outside.to_string_lossy()).unwrap_err();
        assert!(e.contains("outside the project"), "{e}");
        // A project without a workspace: only its own node_modules.
        let solo = base.join("solo");
        write(&solo.join("src/x.png"));
        let roots = AssetRoots::for_project(&solo);
        assert!(roots.check(&outside.to_string_lossy()).is_err());
        assert!(roots.check(&in_ws.to_string_lossy()).is_err());
    }

    #[test]
    fn w4b_vendor_dir_files_are_not_krate_package_source() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let pkg_json = r#"{"name":"@krate/three","krate":{"vendor":["src/engine/"]}}"#;

        // Installed under node_modules/@krate/three
        let nm_pkg = root.join("node_modules/@krate/three");
        std::fs::create_dir_all(nm_pkg.join("src/engine")).unwrap();
        std::fs::write(nm_pkg.join("package.json"), pkg_json).unwrap();
        let nm_vendor = nm_pkg.join("src/engine/hooks.ts");
        let nm_source = nm_pkg.join("src/index.ts");
        std::fs::write(
            &nm_vendor,
            "export function useStore() { return { getState() {} }; }",
        )
        .unwrap();
        std::fs::write(&nm_source, "export { useStore } from './engine/hooks.ts';").unwrap();

        let tiers = TierAnalyzer::new(krate_frontend::Resolver::default(), vec![]);
        let nm_vendor_s = nm_vendor.to_string_lossy().into_owned();
        let nm_source_s = nm_source.to_string_lossy().into_owned();
        assert!(is_vendor_file(&nm_vendor_s));
        assert!(!is_vendor_file(&nm_source_s));
        assert!(!is_krate_package_source(&tiers, &nm_vendor_s));
        assert!(is_krate_package_source(&tiers, &nm_source_s));

        // Workspace-linked package outside node_modules
        let ws_pkg = root.join("packages/three");
        std::fs::create_dir_all(ws_pkg.join("src/engine")).unwrap();
        std::fs::write(ws_pkg.join("package.json"), pkg_json).unwrap();
        let ws_vendor = ws_pkg.join("src/engine/hooks.ts");
        let ws_source = ws_pkg.join("src/index.ts");
        std::fs::write(
            &ws_vendor,
            "export function useStore() { return { getState() {} }; }",
        )
        .unwrap();
        std::fs::write(&ws_source, "export { useStore } from './engine/hooks.ts';").unwrap();

        assert!(is_vendor_file(&ws_vendor.to_string_lossy()));
        assert!(!is_vendor_file(&ws_source.to_string_lossy()));
    }

    #[test]
    fn w4b_vendor_globals_collected_for_runtime_facade() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let pkg = root.join("node_modules/@krate/three");
        std::fs::create_dir_all(pkg.join("src/engine")).unwrap();
        std::fs::write(
            pkg.join("package.json"),
            r#"{"name":"@krate/three","krate":{"vendor":["src/engine/"]},"exports":{".":"./src/index.ts","./engine":"./src/engine/index.ts"}}"#,
        )
        .unwrap();
        std::fs::write(
            pkg.join("src/engine/runtime.ts"),
            "export const rt = () => ({ createSignal: globalThis.createSignal, createEffect: globalThis.createEffect });",
        )
        .unwrap();
        std::fs::write(
            pkg.join("src/engine/index.ts"),
            "export { rt } from './runtime.ts';",
        )
        .unwrap();
        let index = pkg.join("src/index.ts");
        let index_src = "import { rt } from './engine/index.ts'; export const run = () => rt();";
        std::fs::write(&index, index_src).unwrap();

        let tiers = Arc::new(TierAnalyzer::new(
            krate_frontend::Resolver::default(),
            vec![],
        ));
        let compiler = ClientCompiler::new(tiers, BTreeSet::new(), None);
        let compiled = compiler.compile(&index.to_string_lossy(), index_src);
        assert!(
            compiled.client.globals.contains("createSignal"),
            "expected createSignal in globals: {:?}",
            compiled.client.globals
        );
        assert!(
            compiled.client.globals.contains("createEffect"),
            "expected createEffect in globals: {:?}",
            compiled.client.globals
        );
    }
}

/// The directory of an installed package, found from `root` up.
fn installed_package(root: &Path, name: &str) -> Option<std::path::PathBuf> {
    root.ancestors()
        .map(|d| d.join("node_modules").join(name))
        .find(|d| d.join("package.json").is_file())
}

impl crate::scene3d::Env for ClientCompiler {
    /// filament.js and filament.wasm from the app's own filament package
    /// (no bundler resolves the engine) and the packaged .filamat
    /// uber-materials of @krate/3d, published under /assets/3d.
    fn assets(&self) -> Result<crate::scene3d::Assets, String> {
        use crate::scene3d::FILAMENT_VERSION;
        let missing = "the `filament` package is not installed: @krate/3d needs filament.js and filament.wasm from it";
        let pkg = installed_package(&self.root, "filament").ok_or(missing)?;
        let (js, wasm) = (pkg.join("filament.js"), pkg.join("filament.wasm"));
        for f in [&js, &wasm] {
            if !f.is_file() {
                return Err(format!(
                    "the installed `filament` package has no {}",
                    f.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
        }
        let version = std::fs::read_to_string(pkg.join("package.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v.get("version")?.as_str().map(str::to_owned));
        if let Some(v) = &version
            && v != FILAMENT_VERSION
        {
            return Err(format!(
                "the installed `filament` package is {v} but the packaged materials are built for {FILAMENT_VERSION}"
            ));
        }
        let dir = format!("/assets/3d/filament-{FILAMENT_VERSION}");
        self.publish_at(&js, format!("{dir}/filament.js"))?;
        self.publish_at(&wasm, format!("{dir}/filament.wasm"))?;
        let mut out = crate::scene3d::Assets {
            filament_url: format!("{}{dir}/filament.js", self.base_path),
            material_base: String::new(),
        };
        if let Some(k3d) = installed_package(&self.root, "@krate/3d") {
            let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(k3d.join("materials"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "filamat"))
                .collect();
            files.sort();
            for f in &files {
                let name = f.file_name().unwrap_or_default().to_string_lossy();
                self.publish_at(f, format!("{}/{name}", Self::materials_url()))?;
            }
            if !files.is_empty() {
                out.material_base = format!("{}{}", self.base_path, Self::materials_url());
            }
        }
        Ok(out)
    }

    /// Compiles a material into the project's build cache (per Filament
    /// version) and publishes the .filamat beside the packaged ones.
    fn shader(&self, mat: &[u8]) -> Result<String, Diagnostic> {
        let shaders = self.shaders.as_ref().ok_or_else(|| {
            Diagnostic::error("the shaderMaterial cannot be compiled: no material compiler is configured")
                .with_hint("build with `krate build` so matc can be located, or set KRATE_FILAMENT_MATC to a matc binary")
        })?;
        let dir = self
            .root
            .join(".krate/cache/3d")
            .join(crate::scene3d::FILAMENT_VERSION);
        let file = shaders.compile(mat, &dir)?;
        let name = file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let url = format!("{}/{name}", Self::materials_url());
        self.publish_at(&file, url.clone()).map_err(|e| {
            Diagnostic::error(e).with_hint("check that the build cache is readable")
        })?;
        Ok(format!("{}{url}", self.base_path))
    }
}

#[test]
fn w5a_sync_layout_reads_request_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("_layout.tsx");
    let path = path.to_string_lossy();
    std::fs::write(dir.path().join("queries.ts"),
        "import { cookies } from '@krate/runtime/server'; export async function user() { return cookies() }").unwrap();
    let tiers = TierAnalyzer::new(Default::default(), vec![]);
    let source = "import { user } from './queries'; export default function Layout() { return <Provider value={user()}/> }";
    assert!(request_layout(&path, source.into(), &tiers).contains("default async function"));
    let shadowed = source.replace("Layout()", "Layout(user)");
    assert_eq!(request_layout(&path, shadowed.clone(), &tiers), shadowed);
    let client = format!("'use client'; {source}");
    assert_eq!(request_layout(&path, client.clone(), &tiers), client);
}

/// Keep a default Web Crypto binding in a shared browser module without
/// retaining a Node import after its server exports are tree-shaken.
pub struct BrowserImports(pub Option<Arc<dyn SourceTransform>>);

impl SourceTransform for BrowserImports {
    fn transform(&self, path: &str, source: &str) -> Option<Result<String, Vec<Diagnostic>>> {
        use oxc_ast::ast::{ImportDeclarationSpecifier, Statement};
        let out = self.0.as_ref().and_then(|t| t.transform(path, source));
        let code = match &out {
            Some(Ok(s)) => s.as_str(),
            Some(Err(_)) => return out,
            None => source,
        };
        if !code.contains("crypto") || in_node_modules(path) || !is_script(path) {
            return out;
        }
        let alloc = oxc_allocator::Allocator::default();
        let st =
            oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx());
        let program = oxc_parser::Parser::new(&alloc, code, st).parse().program;
        let mut result = None;
        for stmt in program.body.iter().rev() {
            if let Statement::ImportDeclaration(d) = stmt
                && d.source.value == "crypto"
                && !d.import_kind.is_type()
                && let Some([ImportDeclarationSpecifier::ImportDefaultSpecifier(spec)]) =
                    d.specifiers.as_ref().map(|s| s.as_slice())
            {
                result.get_or_insert_with(|| code.to_owned()).replace_range(
                    d.span.start as usize..d.span.end as usize,
                    &format!("const {} = globalThis.crypto;", spec.local.name),
                );
            }
        }
        result.map(Ok).or(out)
    }
}

#[test]
fn w5a_shared_crypto_import() {
    let t = BrowserImports(None);
    let code = t
        .transform(
            "user.ts",
            "import c from 'crypto'; export const id = () => c.randomUUID()",
        )
        .unwrap()
        .unwrap();
    assert!(code.contains("const c = globalThis.crypto;"));
    assert!(
        t.transform("server.ts", "import { createHash } from 'crypto'")
            .is_none()
    );
}
