//! Port of the Tailwind engine of Go internal/css (tailwind*.go, tw_*.go):
//! the class scanner, the utility and variant generator, `@apply`, the
//! CSS-first directives, config loading and the layered sheet assembly.

// Mirrors the Go control flow case by case.
#![allow(
    clippy::collapsible_match,
    clippy::collapsible_if,
    clippy::if_same_then_else,
    clippy::question_mark,
    clippy::result_unit_err
)]

pub mod config;
pub mod config_parse;
pub mod container;
pub mod cssparse;
pub mod custom;
pub mod directives;
pub mod extra;
pub mod generate;
pub mod gostr;
pub mod keyframes;
pub mod legacy;
pub mod palette;
pub mod proporder;
pub mod scanner;
pub mod theme;
pub mod util;
pub mod v4;
pub mod v4_color;
pub mod v4_layout;
pub mod v4_mask;
pub mod v4_type;
pub mod variant;

pub use config::{
    TailwindConfig, TailwindOptions, TailwindResult, assemble_tailwind_sheet,
    execute_tailwind_config, find_tailwind_config, generate_tailwind, generate_tailwind_directives,
    generate_tailwind_with_options, generate_tailwind_with_theme, load_tailwind_config,
    load_tailwind_config_with_options, reset_generate_memo, resolve_scan_dirs,
};
pub use config_parse::parse_tailwind_config_static;
pub use directives::{
    TailwindDirectives, scan_at_theme, scan_tailwind_directives, strip_at_tailwind,
    strip_tailwind_directives, tailwind_directive_use,
};
pub use generate::{TailwindGenerator, expand_apply};
pub use keyframes::tailwind_preflight;
pub use scanner::{TailwindScanner, candidate_tokens, reset_scan_cache};
pub use theme::{
    AtTheme, TailwindTheme, ThemeVar, default_tailwind_theme, extract_at_theme, merge_at_theme,
    parse_at_theme,
};
pub use util::escape_class;
