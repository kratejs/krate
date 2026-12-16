//! Build orchestration, content collections, narrow disk cache, dev watcher,
//! dev/prod HTTP server, SSR/API sidecar supervision, images, and precompress.

use krate_config::Config;
use krate_diag::Diagnostic;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BuildSummary {
    pub pages_built: usize,
    pub cache_hits: usize,
    pub cache_misses: usize,
}

pub struct Builder {
    pub config: Config,
    pub dev_mode: bool,
}

impl Builder {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            dev_mode: false,
        }
    }

    pub fn build_all(&self) -> Result<BuildSummary, Vec<Diagnostic>> {
        Err(vec![
            Diagnostic::error("Rust compiler build pipeline not yet implemented (see Stage 3)")
                .with_code("KR0000")
                .with_hint("Use the Go CLI during early feat/rust stages."),
        ])
    }
}
