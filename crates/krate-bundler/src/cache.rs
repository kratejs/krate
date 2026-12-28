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
    use sha2::Digest as _;
    fn feed_str(h: &mut sha2::Sha256, s: &str) {
        h.update((s.len() as u64).to_le_bytes());
        h.update(s.as_bytes());
    }
    let mut h = sha2::Sha256::new();
    // A bundle made without names has none to give.
    h.update([u8::from(crate::names::dir().is_some())]);
    h.update((req.entries.len() as u64).to_le_bytes());
    for e in &req.entries {
        feed_str(&mut h, &e.name);
        feed_str(&mut h, &e.module);
    }
    h.update((req.virtual_modules.len() as u64).to_le_bytes());
    for (k, v) in &req.virtual_modules {
        feed_str(&mut h, k);
        feed_str(&mut h, v);
    }
    h.update((req.alias.len() as u64).to_le_bytes());
    for (a, b) in &req.alias {
        feed_str(&mut h, a);
        feed_str(&mut h, b);
    }
    h.update((req.self_resolve.len() as u64).to_le_bytes());
    for (a, b) in &req.self_resolve {
        feed_str(&mut h, a);
        feed_str(&mut h, &b.to_string_lossy());
    }
    match &req.external_packages {
        None => h.update([0u8]),
        Some(list) => {
            h.update([1u8]);
            h.update((list.len() as u64).to_le_bytes());
            for p in list {
                feed_str(&mut h, p);
            }
        }
    }
    match &req.jsx_import_source {
        None => h.update([0u8]),
        Some(s) => {
            h.update([1u8]);
            feed_str(&mut h, s);
        }
    }
    h.update((req.define.len() as u64).to_le_bytes());
    for (k, v) in &req.define {
        feed_str(&mut h, k);
        feed_str(&mut h, v);
    }
    h.update((req.external.len() as u64).to_le_bytes());
    for e in &req.external {
        feed_str(&mut h, e);
    }
    h.update([match req.platform {
        crate::bundler::Platform::Browser => 0,
        crate::bundler::Platform::Node => 1,
        crate::bundler::Platform::Worker => 2,
        crate::bundler::Platform::Embedded => 3,
    }]);
    h.update([
        u8::from(req.minify),
        u8::from(req.transform.is_some()),
        u8::from(req.resolve_hook.is_some()),
        u8::from(req.contexts.is_some()),
        u8::from(req.single_file),
    ]);
    feed_str(&mut h, &req.cwd.to_string_lossy());
    feed_str(&mut h, &req.entry_names);
    feed_str(&mut h, &req.chunk_names);
    feed_str(&mut h, &req.asset_names);
    h.update((req.served.len() as u64).to_le_bytes());
    for (p, u) in &req.served {
        feed_str(&mut h, &p.to_string_lossy());
        feed_str(&mut h, u);
    }
    feed_str(&mut h, &req.transform_key);
    if let Some(script) = &req.script {
        feed_str(&mut h, &format!("{script:?}"));
    }
    let digest = h.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    hex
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
