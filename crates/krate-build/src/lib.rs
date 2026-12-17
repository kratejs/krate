//! Build orchestration, content collections, narrow disk cache, dev watcher,
//! dev/prod HTTP server, SSR/API sidecar supervision, images, and precompress.
//!
//! Until Stage 7, a build is the bundler stage's: pages compiled, bundled
//! by tier and written with a minimal document (krate_bundler::app).

pub mod precompress;
pub mod site;

use std::path::{Path, PathBuf};

use krate_bundler::{AppConfig, AppOutput, RolldownBundler, build_app};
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
    /// The project root.
    pub root: PathBuf,
    pub dev_mode: bool,
}

impl Builder {
    /// A builder for the project in the current directory.
    pub fn new(config: Config) -> Self {
        Self::for_project(std::env::current_dir().unwrap_or_default(), config)
    }

    pub fn for_project(root: impl Into<PathBuf>, config: Config) -> Self {
        Self {
            config,
            root: root.into(),
            dev_mode: false,
        }
    }

    /// The bundler stage's configuration for this project.
    pub fn app_config(&self) -> Result<AppConfig, Vec<Diagnostic>> {
        let root = self.root.clone();
        let abs = |p: &str| {
            let p = Path::new(p);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                root.join(p)
            }
        };
        let runtime_dist = runtime_dist(&root).ok_or_else(|| {
            vec![
                Diagnostic::error("@krate/runtime is not installed or not built").with_hint(
                    "install @krate/runtime, or set KRATE_RUNTIME_DIST to its dist directory",
                ),
            ]
        })?;
        let mut cfg = AppConfig::for_project(&root, runtime_dist);
        if !self.config.pages_dir.is_empty() {
            cfg.pages_dir = abs(&self.config.pages_dir);
        }
        if !self.config.out_dir.is_empty() {
            cfg.out_dir = abs(&self.config.out_dir);
        }
        cfg.minify = self.config.minify;
        cfg.spa = self.config.spa.unwrap_or(true);
        cfg.react_islands = self.config.react.islands.clone();
        cfg.resolver = krate_frontend::Resolver::from_config(&self.config);
        Ok(cfg)
    }

    pub fn build_app(&self) -> Result<AppOutput, Vec<Diagnostic>> {
        build_app(&self.app_config()?, &RolldownBundler)
    }

    pub fn build_all(&self) -> Result<BuildSummary, Vec<Diagnostic>> {
        let out = self.build_app()?;
        Ok(BuildSummary {
            pages_built: out.pages.len(),
            cache_hits: 0,
            cache_misses: out.pages.len(),
        })
    }
}

/// @krate/runtime's dist: `KRATE_RUNTIME_DIST`, or the package in the
/// project's (or an ancestor's) node_modules.
pub fn runtime_dist(root: &Path) -> Option<PathBuf> {
    if let Ok(d) = std::env::var("KRATE_RUNTIME_DIST")
        && !d.is_empty()
    {
        return Some(PathBuf::from(d));
    }
    let mut dir = Some(root);
    while let Some(d) = dir {
        let dist = d.join("node_modules/@krate/runtime/dist");
        if dist.join("krate-features.json").is_file() {
            return dist.canonicalize().ok();
        }
        dir = d.parent();
    }
    None
}
