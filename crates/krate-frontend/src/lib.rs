//! TSX/TS/JS frontend built on oxc: parsing with scope and symbol tables,
//! printing, module resolution and module graph discovery.
//!
//! Go reference: internal/lexer, internal/parser, internal/ast,
//! internal/resolver, and the import/directive/route-export discovery in
//! internal/bundler and internal/build.

pub mod astdoc;
pub mod astprint;
pub mod graph;
pub mod parse;
pub mod print;
pub mod rename;
pub mod resolve;
mod source;

pub use graph::{ModuleGraph, ModuleInfo, discover_graph, module_info};
pub use resolve::{Conditions, ImportResolver, PathAlias, Resolver};
pub use source::{SourceKind, classify_source};
