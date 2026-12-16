//! HTML and client hydration code from krate-ir's page IR (Stage 5).
//!
//! ```text
//! html::render_page     the initial render, with the markers hydration adopts
//! client::compile_module a module's components, compiled to run once
//! client::hydration_entry the per-page entry that hydrates #root
//! runtime::RuntimeUsage  which @krate/runtime pieces a page needs
//! ```

pub mod client;
pub mod html;
pub mod runtime;
