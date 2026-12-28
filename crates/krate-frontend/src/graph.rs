//! Module discovery: imports, exports, directives and route exports of a
//! parsed module, and the module graph reached from entry files.
//!
//! Go reference: bundler.go collectImports, resolveModule and
//! resolveModuleImports; tsstrip/elide.go; bundler/clientboundary.go,
//! servercomponents.go, tier_conflict.go and action_diag.go;
//! inlineaction; and the route readers in internal/build.
//!
//! The functions take an already parsed `oxc_ast::ast::Program` plus the
//! original source text and path. When a file has Krate tier decorators
//! (`@server function Page`), parse the text with the decorators blanked
//! (`krate_jseval::tiers::blank_tier_decorators`, offsets are kept) and pass
//! the original text as `source`.

pub mod directives;
pub mod imports;
mod names;
pub mod route;
mod util;
mod walk;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock, RwLock};

use oxc_ast::ast::{Program, Statement};
use oxc_span::GetSpan;
use serde::Serialize;

pub use directives::{
    ComponentClass, Directives, FileTier, TierDecl, classify_component, file_tier_sources,
    has_directive, has_runtime_directive, has_server_directive, has_static_directive,
    has_use_client_directive,
};
pub use imports::{Binding, BindingKind, ExportList, ImportKind, ImportRecord};
pub use route::{PageConfig, RenderMode, RouteExport, RouteExports, StaticValue, route_exports};
pub use walk::{
    Edge, GraphOptions, ModuleGraph, ModuleNode, NodeKind, discover_graph, parse_module,
};

/// Everything discovered about one module.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleInfo {
    pub path: String,
    /// Static imports, re-exports, dynamic imports and requires, statements
    /// first (in order), then calls (in source order).
    pub imports: Vec<ImportRecord>,
    /// The specifiers Go's bundler follows (Module.Imports): static imports
    /// and re-exports that survive the type-only rules, in statement order.
    pub specifiers: Vec<String>,
    pub exports: ExportList,
    pub directives: Directives,
    pub route: RouteExports,
}

impl ModuleInfo {
    /// Dynamic imports with a string literal argument, as Go records them.
    pub fn dynamic_imports(&self) -> impl Iterator<Item = &str> {
        self.imports
            .iter()
            .filter(|r| r.kind == ImportKind::Dynamic && !r.template)
            .map(|r| r.specifier.as_str())
    }

    /// `require("x")` calls (and `import x = require("x")`).
    pub fn requires(&self) -> impl Iterator<Item = &str> {
        self.imports
            .iter()
            .filter(|r| r.kind == ImportKind::Require && !r.type_only)
            .map(|r| r.specifier.as_str())
    }
}

/// Maximum entries in the process-wide `module_info` cache (~4-8 MiB upper bound).
const MAX_MODULE_INFO_CACHE: usize = 4096;

#[derive(Hash, PartialEq, Eq)]
struct ModuleInfoKey {
    path: String,
    source_len: usize,
    hash_a: u64,
    hash_b: u64,
    body_len: usize,
    source_type_bits: u8,
}

fn hash_source_128(source: &str) -> (u64, u64) {
    // Two independent 64-bit word-at-a-time hashes over the source bytes;
    // paired with `source_len` and `path` this is fast even in debug builds
    // without adding crate dependencies.
    let mut a: u64 = 0xcbf29ce484222325;
    let mut b: u64 = 0x84222325cbf29ce4;
    let mut chunks = source.as_bytes().chunks_exact(8);
    for (i, chunk) in chunks.by_ref().enumerate() {
        let w = u64::from_le_bytes([
            chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
        ]);
        a = (a ^ w).wrapping_mul(0x100000001b3);
        b = (b ^ w.wrapping_add(i as u64)).wrapping_mul(0x9e3779b97f4a7c15);
    }
    for (i, &byte) in chunks.remainder().iter().enumerate() {
        a = (a ^ byte as u64).wrapping_mul(0x100000001b3);
        b = (b ^ (byte as u64).wrapping_add(i as u64)).wrapping_mul(0x9e3779b97f4a7c15);
    }
    (a, b)
}

fn source_type_bits(st: oxc_span::SourceType) -> u8 {
    u8::from(st.is_typescript())
        | (u8::from(st.is_jsx()) << 1)
        | (u8::from(st.is_module()) << 2)
        | (u8::from(st.is_commonjs()) << 3)
        | (u8::from(st.is_typescript_definition()) << 4)
}

fn module_info_cache_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED
        .get_or_init(|| std::env::var_os("KRATE_NO_MODULE_INFO_CACHE").is_none_or(|v| v.is_empty()))
}

fn module_info_cache() -> &'static RwLock<HashMap<ModuleInfoKey, Arc<ModuleInfo>>> {
    static CACHE: OnceLock<RwLock<HashMap<ModuleInfoKey, Arc<ModuleInfo>>>> = OnceLock::new();
    CACHE.get_or_init(RwLock::default)
}

/// Discovers the imports, exports, directives and route exports of one
/// parsed module. `source` is the original text (see the module docs).
pub fn module_info(program: &Program<'_>, source: &str, path: &str) -> ModuleInfo {
    if !module_info_cache_enabled() {
        return compute_module_info(program, source, path);
    }
    let (hash_a, hash_b) = hash_source_128(source);
    let key = ModuleInfoKey {
        path: path.to_owned(),
        source_len: source.len(),
        hash_a,
        hash_b,
        body_len: program.body.len(),
        source_type_bits: source_type_bits(program.source_type),
    };
    if let Some(hit) = module_info_cache().read().unwrap().get(&key) {
        return (**hit).clone();
    }
    let info = compute_module_info(program, source, path);
    let mut cache = module_info_cache().write().unwrap();
    if cache.len() >= MAX_MODULE_INFO_CACHE {
        cache.clear();
    }
    cache.insert(key, Arc::new(info.clone()));
    info
}

fn compute_module_info(program: &Program<'_>, source: &str, path: &str) -> ModuleInfo {
    let statics = imports::static_imports(program, path, source);
    let elided: HashSet<u32> = statics
        .iter()
        .filter(|r| r.elided)
        .map(|r| r.start)
        .collect();
    let is_elided = |s: &Statement<'_>| elided.contains(&s.span().start);
    let specifiers = statics
        .iter()
        .filter(|r| r.is_go_module_import())
        .map(|r| r.specifier.clone())
        .collect();
    let mut all = statics;
    all.extend(imports::call_imports(program));

    let scan = if krate_jseval::tiers::may_have_tier(source) {
        krate_jseval::tiers::scan_tiers(std::path::Path::new(path), source)
    } else {
        None
    };
    let decorators: Vec<directives::DecoratorTier> = scan
        .as_ref()
        .map(|s| {
            s.marks
                .iter()
                .map(|m| (m.name.clone(), m.tier.clone(), m.is_default))
                .collect()
        })
        .unwrap_or_default();
    let (tier_decls, has_default_export) = directives::tier_decls(program, source, &decorators);
    let has_escapes = source.contains("\\u") || source.contains("\\x");
    let may_have_use_server = source.contains("use server") || has_escapes;
    let use_server_file =
        may_have_use_server && directives::program_is_use_server(program, &is_elided);
    let inline_use_server =
        may_have_use_server && directives::has_inline_use_server(program, &is_elided);
    let renderers = if source.contains("renderer") || has_escapes {
        directives::renderer_functions(program)
    } else {
        Vec::new()
    };
    let dirs = Directives {
        use_client: has_use_client_directive(source),
        server_comment: has_server_directive(source),
        runtime_comment: has_runtime_directive(source),
        static_comment: has_static_directive(source),
        client_comment: has_directive(source, directives::DIRECTIVE_CLIENT),
        use_server_file,
        inline_use_server,
        has_use_server_directive: source.contains("use server")
            && (use_server_file || inline_use_server),
        tier_decls,
        renderers,
        module_tier: scan.map(|s| s.module_tier).unwrap_or_default(),
        has_default_export,
    };
    ModuleInfo {
        path: path.to_string(),
        imports: all,
        specifiers,
        exports: imports::exports(program),
        directives: dirs,
        route: route_exports(program, source, path),
    }
}
