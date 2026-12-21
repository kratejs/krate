//! What the embedder adds to the module graph: modules that are not plain
//! source files (Markdown pages, compiled to TSX), and host modules whose
//! exports the build implements (`krate/content`).

use std::collections::BTreeSet;
use std::fmt::Debug;

use krate_diag::Diagnostic;

/// The source of modules that are not read as they are.
pub trait ModuleSource: Send + Sync + Debug {
    /// The module source of `path` (TSX), or None to read the file as it
    /// is. Errors are the module's diagnostics.
    fn load(&self, path: &str) -> Option<Result<String, Vec<Diagnostic>>>;
}

/// Whether a path is a Markdown module.
pub fn is_markdown(path: &str) -> bool {
    path.ends_with(".md") || path.ends_with(".mdx")
}

/// Host modules: their exports at build time, per page, and the module
/// the browser loads for them.
pub trait HostProvider: Send + Sync + Debug {
    /// Largest collection available to a page's static rendering pass.
    fn largest_collection(&self) -> usize {
        0
    }

    /// The specifiers the provider implements.
    fn specifiers(&self) -> &[&'static str];

    /// Names a module may use without importing them, and the specifier
    /// they come from (`getCollection` from `krate/content`).
    fn globals(&self) -> &[(&'static str, &'static str)] {
        &[]
    }

    /// The host modules of one compilation (a page, or a route's
    /// generateStaticParams), identified by `key`. They may record what
    /// the compilation reads; see the provider's own API for the record.
    fn for_page(&self, key: &str) -> Box<dyn krate_ir::HostModules>;

    /// The browser module for a specifier, given every identifier and
    /// string the client modules contain (so it can leave out what no
    /// code reads), or None when no client code imports it.
    fn client_module(&self, specifier: &str, names: &BTreeSet<String>) -> Option<String>;

    /// The module for a specifier in build-time JavaScript (a
    /// generateStaticParams the static evaluator cannot run): every
    /// export with all its data. None when the provider has none.
    fn eval_module(&self, _specifier: &str) -> Option<String> {
        None
    }
}
