//! One test binary for the crate: every file here is a module, so the crate's
//! dependencies are linked once. The tests share a process: none may set
//! environment variables, the working directory or other global state.

mod app;
mod assets;
mod async_islands;
mod backend;
mod benchmark;
mod common;
mod components_browser;
mod compact_browser;
mod direct_browser;
mod dropped_rows_browser;
mod hook_imports_browser;
mod hook_values_browser;
mod hydration_drift;
#[path = "../../../krate-ir/tests/it/common/mod.rs"]
mod ircommon;
mod island_browser;
mod island_ssr;
mod live_default_browser;
mod live_values_browser;
mod names;
mod parity;
mod publication;
mod rayon_pool;
mod react;
mod react_ssr;
mod renderer;
mod server;
mod three_browser;
mod tiers;
mod w5c_rolldown_pool;
