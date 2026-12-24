//! TSX/TS/JS frontend built on oxc: parsing with scope and symbol tables,
//! printing, module resolution and module graph discovery.
//!
//! Go reference: internal/lexer, internal/parser, internal/ast,
//! internal/resolver, and the import/directive/route-export discovery in
//! internal/bundler and internal/build.

pub mod astdoc;
pub mod astprint;
pub mod graph;
pub mod jsxsrc;
pub mod parse;
pub mod print;
pub mod rename;
pub mod resolve;
mod source;

pub use graph::{ModuleGraph, ModuleInfo, discover_graph, module_info};
pub use resolve::{Conditions, ImportResolver, PathAlias, Resolver};
pub use source::{SourceKind, classify_source};

/// Runs `f` with a reusable thread-local `oxc_allocator::Allocator`.
///
/// The allocator is reset after `f` returns so its backing slabs stay hot in
/// cache across parses without per-file OS allocations. If a single large file
/// grew the slab past 4 MiB, it is replaced with a fresh allocator on exit so
/// peak RSS does not stay pinned on worker threads. Re-entrant calls on the
/// same thread fall back to a fresh allocator.
pub fn with_allocator<R>(f: impl FnOnce(&oxc_allocator::Allocator) -> R) -> R {
    use std::cell::RefCell;
    const MAX_RETAINED_BYTES: usize = 4 * 1024 * 1024;
    struct Reset<'a>(&'a mut oxc_allocator::Allocator);
    impl Drop for Reset<'_> {
        fn drop(&mut self) {
            if self.0.capacity() > MAX_RETAINED_BYTES {
                *self.0 = oxc_allocator::Allocator::default();
            } else {
                self.0.reset();
            }
        }
    }
    thread_local! {
        static SCRATCH: RefCell<oxc_allocator::Allocator> =
            RefCell::new(oxc_allocator::Allocator::default());
    }
    SCRATCH.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            let reset = Reset(&mut guard);
            f(reset.0)
        } else {
            let alloc = oxc_allocator::Allocator::default();
            f(&alloc)
        }
    })
}
