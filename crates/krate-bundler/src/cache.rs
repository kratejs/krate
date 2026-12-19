//! The build's cache, as the app stage sees it: compiled pages, compiled
//! modules and bundles from an earlier build, reused while what they were
//! made from is unchanged. The embedder decides what "unchanged" means
//! (see krate-build's disk cache); this crate says what to keep and when.

use std::collections::BTreeSet;
use std::fmt::Debug;

use crate::app::{CompiledPage, Page};
use crate::bundler::{BundleOutput, BundleRequest};
use crate::client::CompiledModule;

/// A compiled module with the side output of compiling it.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct CachedModule {
    pub module: CompiledModule,
    /// CSS of the module's CSS signals, if it has any.
    pub signal_css: Option<String>,
    /// Their no-JS reveal CSS (legacy and hybrid compat modes).
    #[serde(default)]
    pub signal_nojs: Option<String>,
}

/// Earlier results (`Send + Sync`; called from the page workers).
pub trait BuildCache: Send + Sync + Debug {
    /// The compiled page from an earlier build, when nothing it read has
    /// changed.
    fn page(&self, page: &Page) -> Option<CompiledPage>;

    /// Keeps a compiled page (built without errors) and the files it read.
    fn store_page(&self, page: &Page, compiled: &CompiledPage, inputs: &BTreeSet<String>);

    /// A module compiled from exactly this source.
    fn module(&self, path: &str, source: &str) -> Option<CachedModule>;

    fn store_module(&self, path: &str, source: &str, module: &CachedModule);

    /// A bundle made from the same request (see [`request_key`]), when the
    /// files it read are unchanged.
    fn bundle(&self, name: &str, request: &str) -> Option<BundleOutput>;

    fn store_bundle(&self, name: &str, request: &str, output: &BundleOutput);
}

/// What identifies a bundle request: everything but the hooks, which are
/// the same code for every build of one compiler.
pub fn request_key(req: &BundleRequest) -> String {
    let text = format!(
        "{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{}\n{:?}\n{}\n{}\n{}\n{}{}{}{:?}\n{}\n{}",
        req.entries
            .iter()
            .map(|e| (&e.name, &e.module))
            .collect::<Vec<_>>(),
        req.virtual_modules,
        req.alias,
        req.self_resolve,
        req.external_packages,
        req.jsx_import_source,
        req.define,
        req.external,
        req.platform,
        req.minify,
        req.cwd,
        req.entry_names,
        req.chunk_names,
        req.asset_names,
        req.transform.is_some(),
        req.resolve_hook.is_some(),
        req.contexts.is_some(),
        req.served,
        req.transform_key,
        req.single_file,
    );
    use sha2::Digest as _;
    sha2::Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-file bundle (the portable server) and a code-split one of the
    /// same request are different outputs.
    #[test]
    fn single_file_is_part_of_the_key() {
        let mut req =
            BundleRequest::new(crate::bundler::Platform::Node, std::path::Path::new("/p"));
        let split = request_key(&req);
        req.single_file = true;
        assert_ne!(request_key(&req), split);
    }
}
