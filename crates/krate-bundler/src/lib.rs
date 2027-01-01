//! Krate's bundler boundary (Stage 6): islands, chunks and server bundles.
//!
//! ```text
//! bundler          the Bundler trait: requests, outputs, determinism
//! rolldown_backend Bundler on Rolldown (oxc-based; ESM/CJS interop, code
//!                  splitting, tree shaking, oxc_minifier, content hashes)
//! tiers            runtime tier of packages and modules: Krate, Preact
//!                  island, real React island
//! islands          extraction of island subtrees from Krate modules
//! client           the Krate client transform, runtime facade, CSS
//! app              discover, compile (rayon, per-page arenas), bundle,
//!                  write
//! ssr              build-time server rendering of Preact islands (Node)
//! react_ssr        build-time server rendering of real React islands
//!                  (react-dom/server in Node), hydrated with hydrateRoot
//! server           .krate/server-bundles for request-time rendering
//! server_islands   async pages: server components and their islands,
//!                  prerendered in Node
//! publish          staged output, checked and swapped in as one generation
//! ```
//!
//! Nothing outside this crate depends on the bundler in use: the pipeline
//! talks to [`Bundler`], and [`RolldownBundler`] is one implementation.

pub mod actions;
pub mod app;
pub mod bundler;
pub mod cache;
pub mod client;
mod compact;
mod client_icons;
mod context_keys;
mod decorators;
pub mod defines;
pub mod embedded;
pub mod entry_exports;
pub mod events;
pub mod fonts;
mod hook_calls;
mod html_min;
mod inert;
pub mod inline_actions;
mod ir_notes;
mod island_slots;
pub mod islands;
mod jsx_depth;
mod lean_runtime;
mod links;
mod lints;
pub mod metadata;
pub mod names;
mod namespaces;
mod node_builtins;
pub mod node_eval;
pub mod params;
mod prop_events;
pub mod publish;
mod reach;
pub mod react_ssr;
pub mod rolldown_backend;
mod runtime_compat;
pub mod scene3d;
mod scope_names;
mod scope_parts;
mod scope_script;
pub mod server;
mod server_icons;
pub mod server_islands;
pub mod session;
mod show_if;
mod signals;
pub mod slice;
pub mod sources;
pub mod ssr;
pub mod tiers;

/// Whether a file is host code by its language. In an app a script stands in
/// its place.
pub(crate) fn is_host_language(path: &str) -> bool {
    path.ends_with(".go") || path.ends_with(".rs")
}

pub use app::{
    AppConfig, AppOutput, BuiltPage, Document, Page, PageHooks, RenderedEdit, build_app,
    build_server_routes, default_document, discover_pages,
};
pub use bundler::{
    BundleOutput, BundleRequest, Bundler, EntryPoint, FileKind, OutputFile, Platform, ResolveHook,
    ScriptForm, ScriptOptions, SourceTransform,
};
pub use cache::{BuildCache, CachedModule};
pub use rolldown_backend::{RolldownBundler, RolldownThreads};
pub use server_icons::ServerIcon;
pub use sources::{HostProvider, ModuleSource};
pub use tiers::{Tier, TierAnalyzer};
