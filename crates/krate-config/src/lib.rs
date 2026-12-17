//! Project configuration executes trusted code and may read shared files outside
//! the project. Config and module reads accept regular files up to 64 MiB.
//! A blocking system call can delay a timeout until the call returns.
//!
//! Krate configuration: the Rust port of Go's `internal/config` and
//! `internal/environ`.
//!
//! [`load_with`] reads `krate.config.{ts,js,mjs,json}` (evaluated in the
//! embedded QuickJS runtime through `krate-jseval`, with `extends` chains and
//! a static fallback parser), decodes it with Go encoding/json semantics into
//! [`Config`], validates it, resolves paths and reads tsconfig.json path
//! aliases. [`Config::to_json`] prints it exactly like Go's
//! `json.MarshalIndent`.
//!
//! [`checks::from_map`] validates the `checks` block (Go `check.FromMap`) and
//! [`plugin_warnings::config_warnings`] reports built-in plugin option typos
//! (Go `plugin.ConfigWarnings`). Not ported here: Windows path semantics in
//! [`paths`].

pub mod auth;
pub mod checks;
pub mod cli;
pub mod environ;
pub mod gotype;
pub mod json;
pub mod load;
pub mod model;
pub mod native;
pub mod paths;
pub mod plugin_warnings;
pub mod route_order;
pub mod routesource;
pub mod schema;
pub mod static_parse;
pub mod tsconfig_paths;
pub mod validate;

use std::path::{Component, Path, PathBuf};

pub use environ::Environ;
pub use load::{
    CONFIG_NAMES, ConfigError, LoadOptions, check_explicit_config, config_eval_bootstrap,
    evaluate_source, load_with,
};
pub use model::*;
pub use native::NativeConfig;
pub use schema::schema_json;
pub use validate::{describe_unmarshal_error, known_top_level_keys, unknown_key_warnings};

/// Default request body cap for pages and middleware (1 MiB).
pub const DEFAULT_MAX_BODY_BYTES: i64 = 1 << 20;
/// Default request body cap for API routes (25 MiB).
pub const DEFAULT_MAX_API_BODY_BYTES: i64 = 25 << 20;
/// Where run logs go when logs.dir is unset.
pub const DEFAULT_LOGS_DIR: &str = ".krate/logs";
/// How many run logs are kept when logs.keep is unset.
pub const DEFAULT_LOGS_KEEP: i64 = 20;
/// The env prefix inlined into client code unless envPrefix says otherwise.
pub const DEFAULT_ENV_PREFIX: &str = "KRATE_PUBLIC_";

impl Config {
    /// The default config resolved against root.
    pub fn default_for(root: impl Into<PathBuf>) -> Self {
        let root: PathBuf = root.into();
        let mut cfg = Config::go_default();
        cfg.resolve(&root.to_string_lossy());
        cfg
    }

    /// The config as Go's `json.MarshalIndent(cfg, "", "  ")` prints it.
    pub fn to_json(&self) -> String {
        json::marshal_indent(&gotype::GoType::encode(self))
    }

    /// The general request body cap.
    pub fn max_body_bytes(&self) -> i64 {
        if self.server.max_body_size > 0 {
            self.server.max_body_size
        } else {
            DEFAULT_MAX_BODY_BYTES
        }
    }

    /// The API request body cap.
    pub fn max_api_body_bytes(&self) -> i64 {
        if self.server.max_body_size > 0 {
            self.server.max_body_size
        } else {
            DEFAULT_MAX_API_BODY_BYTES
        }
    }

    pub fn pages_path(&self) -> PathBuf {
        PathBuf::from(&self.pages_dir)
    }

    pub fn out_path(&self) -> PathBuf {
        PathBuf::from(&self.out_dir)
    }

    pub fn public_path(&self) -> PathBuf {
        PathBuf::from(&self.public_dir)
    }
}

impl LogsConfig {
    /// Log files to keep; -1 means all.
    pub fn keep_count(&self) -> i64 {
        match self.keep {
            k if k < 0 => -1,
            0 => DEFAULT_LOGS_KEEP,
            k => k,
        }
    }

    /// The absolute log directory, or an error when it leaves the project.
    pub fn logs_path(&self, root: &str) -> Result<String, String> {
        let dir = if self.dir.is_empty() {
            DEFAULT_LOGS_DIR
        } else {
            &self.dir
        };
        let abs = if paths::is_abs(dir) {
            paths::clean(dir)
        } else {
            paths::join2(root, dir)
        };
        match paths::rel(root, &abs) {
            Ok(rel) if rel != "." && rel != ".." && !rel.starts_with("../") => Ok(abs),
            _ => Err(format!(
                "logs.dir {} must be a directory inside the project",
                json::go_quote(&self.dir)
            )),
        }
    }
}

/// Returns true when `candidate` stays lexically within `root` (no `..` escape).
pub fn within_root(root: &Path, candidate: &Path) -> bool {
    let norm_root = normalize_lexical(root);
    let norm_cand = normalize_lexical(candidate);
    norm_cand.starts_with(&norm_root)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

const _: fn() = || {
    fn assert<T: Send + Sync>() {}
    assert::<Config>();
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_paths_resolve_under_root() {
        let cfg = Config::default_for("/srv/my-app");
        assert_eq!(cfg.pages_dir, "/srv/my-app/src/pages");
        assert_eq!(cfg.out_dir, "/srv/my-app/dist");
    }

    #[test]
    fn within_root_rejects_parent_traversal() {
        let root = Path::new("/srv/site");
        assert!(within_root(
            root,
            Path::new("/srv/site/src/pages/index.tsx")
        ));
        assert!(!within_root(root, Path::new("/srv/site/../etc/passwd")));
    }

    #[test]
    fn default_json_matches_go_shape() {
        let cfg = Config::default_for("/p");
        let out = cfg.to_json();
        assert!(
            out.starts_with("{\n  \"entry\": \"/p/src/index.tsx\",\n  \"outDir\": \"/p/dist\",")
        );
        assert!(out.contains("\"logs\": {},"));
        assert!(out.contains("\"tailwind\": {\n    \"preflight\": true\n  },"));
    }
}
