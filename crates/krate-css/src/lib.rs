//! Krate's CSS pipeline: a byte-exact port of Go `internal/css` (minifier,
//! CSS Modules, @import inlining, url() rewriting, Tailwind) and
//! `internal/csssignals` (reactive CSS signal lowering).

pub mod collect;
pub mod compat;
pub mod dedupe;
pub mod goutil;
pub mod import;
pub mod items;
pub mod minify;
pub mod module;
pub mod parts;
pub mod project;
pub mod scan;
pub mod signals;
pub mod syntax;
pub mod tailwind;
pub mod tighten;
pub mod tw_shared;
pub mod value;

pub use collect::{Asset, collect};
pub use compat::{
    remove_at_rule_block, remove_at_rule_block_bytes, split_css_rules, split_css_rules_bytes,
    unwrap_at_rule_block, unwrap_at_rule_block_bytes,
};
pub use dedupe::{remove_duplicate_declarations, remove_duplicate_declarations_bytes};
pub use import::{
    ImportOptions, MAX_IMPORT_DEPTH, MAX_IMPORT_FILES, MissingImport, PathFn, ResolveFn, RewriteFn,
    TailwindImportMode, hoist_imports, hoist_imports_bytes, inline_imports, inline_imports_with,
    inline_imports_with_bytes,
};
pub use minify::{minify, minify_bytes};
pub use module::{
    ComposedFn, Mapping, ModuleOptions, ModuleResult, camel_case_name, hash_path, process_module,
    process_module_with,
};
pub use parts::{
    PART_MARKER_OPEN, Part, map_parts, part_marker, split_parts, starts_with_part,
    strip_part_markers,
};
pub use project::{GlobalSheet, TailwindProject, project_uses_tailwind};
pub use scan::{rewrite_urls, rewrite_urls_bytes};
pub use syntax::{SyntaxProblem, balance, balance_bytes, check_syntax, check_syntax_bytes};
pub use tailwind::{
    AtTheme, TailwindConfig, TailwindDirectives, TailwindGenerator, TailwindOptions,
    TailwindResult, TailwindScanner, TailwindTheme, ThemeVar, default_tailwind_theme, escape_class,
    expand_apply, find_tailwind_config, generate_tailwind_directives, load_tailwind_config,
    load_tailwind_config_with_options, parse_at_theme, scan_tailwind_directives, strip_at_tailwind,
    strip_tailwind_directives, tailwind_directive_use, tailwind_preflight,
};
pub use tw_shared::{
    PROPERTIES_FALLBACK_SUPPORTS, absolutize_source_paths, absolutize_source_paths_bytes,
    with_properties_fallback, with_properties_fallback_bytes,
};
