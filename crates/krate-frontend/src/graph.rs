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

use std::collections::HashSet;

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

/// Discovers the imports, exports, directives and route exports of one
/// parsed module. `source` is the original text (see the module docs).
pub fn module_info(program: &Program<'_>, source: &str, path: &str) -> ModuleInfo {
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
    let use_server_file = directives::program_is_use_server(program, &is_elided);
    let inline_use_server = directives::has_inline_use_server(program, &is_elided);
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
        renderers: directives::renderer_functions(program),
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
