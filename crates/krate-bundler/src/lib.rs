//! Thin internal bundler boundary for client islands, shared chunks, and SSR
//! server bundles. Backed by Rolldown or a focused oxc-based bundler without
//! coupling krate-ir or krate-build to bundler internals.

use std::path::PathBuf;

use krate_diag::Diagnostic;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BundleTarget {
    BrowserChunk,
    Island,
    ServerSsr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleRequest {
    pub entry: PathBuf,
    pub out_dir: PathBuf,
    pub target: BundleTarget,
    pub minify: bool,
    pub sourcemap: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BundleOutput {
    pub files: Vec<PathBuf>,
    pub asset_deps: Vec<PathBuf>,
}

pub trait Bundler: Send + Sync {
    fn bundle(&self, req: &BundleRequest) -> Result<BundleOutput, Vec<Diagnostic>>;
}
