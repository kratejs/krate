//! Krate configuration schema, defaults, validation, and root-bounded path checks.

use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub root: PathBuf,
    pub pages_dir: PathBuf,
    pub public_dir: PathBuf,
    pub out_dir: PathBuf,
    pub base_path: String,
    pub dev_port: u16,
    pub server_port: u16,
}

impl Config {
    pub fn default_for(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            pages_dir: root.join("src").join("pages"),
            public_dir: root.join("public"),
            out_dir: root.join("dist"),
            base_path: String::new(),
            dev_port: 3000,
            server_port: 3000,
            root,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_paths_resolve_under_root() {
        let cfg = Config::default_for("/tmp/my-app");
        assert_eq!(cfg.pages_dir, PathBuf::from("/tmp/my-app/src/pages"));
        assert_eq!(cfg.out_dir, PathBuf::from("/tmp/my-app/dist"));
    }

    #[test]
    fn within_root_rejects_parent_traversal() {
        let root = Path::new("/tmp/site");
        assert!(within_root(root, Path::new("/tmp/site/src/pages/index.tsx")));
        assert!(!within_root(root, Path::new("/tmp/site/../etc/passwd")));
    }
}
