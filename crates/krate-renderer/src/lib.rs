//! HTML and client hydration code from krate-ir's page IR (Stage 5).
//!
//! ```text
//! html::render_page        the initial render, with the markers hydration adopts
//! client::compile_module   a module's components, compiled to run once
//! client::hydration_entry  the per-page entry that hydrates #root
//! runtime::RuntimeUsage    which @krate/runtime pieces a page needs
//! render_pages             all of the above for many pages, in parallel
//! ```
//!
//! Concurrency: a page is rendered on one rayon worker with its own
//! arenas (the IR's allocator, and one per compiled module); the only
//! shared input is the `Send + Sync` [`krate_ir::IrContext`]. Results come
//! back in input order and do not depend on the number of threads.

pub mod client;
pub mod devmarks;
pub mod html;
pub mod runtime;
pub mod table_hosts;

use krate_diag::Diagnostic;
use krate_ir::{IrContext, Module, compile_page};
use oxc_allocator::Allocator;
use rayon::prelude::*;

use client::ClientModule;
use runtime::RuntimeUsage;

/// One page to render: its module's path (also the specifier its entry
/// imports) and source.
#[derive(Clone, Debug)]
pub struct PageSource {
    pub path: String,
    pub source: String,
}

/// A rendered page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedPage {
    /// The content of the page's root element.
    pub html: String,
    /// The page module, compiled for the browser.
    pub module: ClientModule,
    /// The hydration entry, importing the page module by its path.
    pub entry: ClientModule,
    /// The runtime exports the page module and its entry use.
    pub usage: RuntimeUsage,
    /// Build diagnostics (warnings included).
    pub diagnostics: Vec<Diagnostic>,
}

/// Renders one page: its server HTML (from the IR) and client modules.
pub fn render_page(ctx: &IrContext, page: &PageSource) -> RenderedPage {
    let alloc = Allocator::default();
    let mut diagnostics = Vec::new();
    let (html, ids) = match Module::parse(&alloc, &page.path, &page.source, &ctx.tiers) {
        Ok(module) => match compile_page(ctx, &alloc, &module, &[]) {
            Ok(ir) => (
                html::render_page(&ir, html::HtmlOptions::default()),
                ir.ids().map(<[String]>::to_vec),
            ),
            Err(e) => {
                diagnostics.push(Diagnostic::error(e.to_string()).with_span(&page.path, 0, 0));
                (String::new(), None)
            }
        },
        // The client compiler reports the syntax errors.
        Err(_) => (String::new(), None),
    };
    let module = match client::compile_module_in(&ctx.root, &page.path, &page.source) {
        Ok(m) => m,
        Err(errs) => {
            diagnostics.extend(errs);
            ClientModule::default()
        }
    };
    diagnostics.extend(module.diagnostics.iter().cloned());
    let entry = client::hydration_entry_with_ids(&page.path, ids.as_deref());
    let usage = RuntimeUsage::of([&module, &entry]);
    RenderedPage {
        html,
        module,
        entry,
        usage,
        diagnostics,
    }
}

/// Renders pages in parallel on the current rayon pool.
pub fn render_pages(ctx: &IrContext, pages: &[PageSource]) -> Vec<RenderedPage> {
    pages.par_iter().map(|p| render_page(ctx, p)).collect()
}

const _: () = {
    const fn send_sync<T: Send + Sync>() {}
    send_sync::<IrContext>();
    send_sync::<RenderedPage>();
};
