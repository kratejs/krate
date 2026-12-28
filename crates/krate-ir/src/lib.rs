//! Krate's component compiler front half: component analysis on
//! `oxc_semantic`, the per-page arena IR, lowering with build-time
//! evaluation, and a static serializer of the initial render.
//!
//! ```text
//! Module::parse   parse, semantic model, components, tiers
//! compile_page    run the components at build time into a PageIr
//! html::render    the initial render, as React's renderToStaticMarkup
//! snapshot        a readable dump of the reactive structure
//! ```
//!
//! Concurrency: a page is compiled on one thread, with its own
//! [`oxc_allocator::Allocator`] holding the AST, the evaluator's view of it
//! and the IR; dropping the allocator frees all of it. [`IrContext`] is the
//! only shared input and is `Send + Sync`. There is no global state, and
//! slot ids are assigned in document order, so output does not depend on
//! threads or scheduling.
//!
//! ```
//! use krate_ir::{IrContext, Module, compile_page, html};
//! use oxc_allocator::Allocator;
//!
//! let ctx = IrContext::default();
//! let alloc = Allocator::default();
//! let src = "export default function Page() { return <p>{1 + 1}</p>; }";
//! let module = Module::parse(&alloc, "index.tsx", src, &ctx.tiers).unwrap();
//! let page = compile_page(&ctx, &alloc, &module, &[]).unwrap();
//! assert_eq!(html::render_page(&page, Default::default()), "<p>2</p>");
//! ```

pub mod analysis;
pub mod dom;
pub mod html;
pub mod ir;
pub mod jsx_text;
mod lower;
mod module;
pub mod modules;
pub mod snapshot;

pub use analysis::{ComponentId, Tier, TierConfig};
pub use ir::PageIr;
pub use lower::{
    CompileError, CssScopeUse, HostModules, PARAM_PLACEHOLDER, PageRoute, RouteParam, compile_component,
    compile_page, compile_page_in, compile_page_routed, compile_page_with, layout_takes_params,
};
pub use module::{Module, ParseError};
pub use modules::{FsLoader, Link, ModuleSet, SourceLoader};

use krate_eval::EvalContext;

/// Build-wide inputs shared by every page.
#[derive(Debug, Default)]
pub struct IrContext {
    pub root: std::path::PathBuf,
    pub eval: EvalContext,
    pub tiers: TierConfig,
}

const _: () = {
    const fn send_sync<T: Send + Sync>() {}
    send_sync::<IrContext>();
};
