//! The file capabilities plugins get (Go: internal/pluginapi): resolving,
//! reading and writing files against the project root. Every path is
//! anchored to the root, and one that leaves it, lexically or through a
//! symlink, is refused.

use std::path::{Component, Path, PathBuf};

/// `p` cleaned lexically: `.` dropped, `..` folded into its parent.
pub fn clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Whether `p` is `root` or inside it, lexically.
pub fn within_root(root: &Path, p: &Path) -> bool {
    clean(p).starts_with(clean(root))
}

/// [`within_root`] with symlinks resolved on both sides where they exist.
pub fn within_root_eval(root: &Path, p: &Path) -> bool {
    let root = krate_diag::paths::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let p = krate_diag::paths::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    within_root(&root, &p)
}

/// Whether the deepest existing ancestor of `p` (`p` may not exist yet,
/// for a write) resolves outside `root`.
fn escapes_via_symlink(root: &Path, p: &Path) -> bool {
    let mut probe = p.to_path_buf();
    loop {
        if let Ok(resolved) = krate_diag::paths::canonicalize(&probe) {
            return !within_root_eval(root, &resolved);
        }
        if !probe.pop() {
            return false;
        }
    }
}

fn contained(root: &Path, p: &Path) -> bool {
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    within_root(&root, p) && !escapes_via_symlink(&root, p)
}

fn is_path_like(spec: &str) -> bool {
    ["./", "../", ".\\", "..\\"]
        .iter()
        .any(|p| spec.starts_with(p))
}

/// Turns a plugin file specifier into an absolute path. Absolute and
/// explicit relative paths must stay under the root; a bare specifier
/// resolves through node_modules (subpaths included), else as a file
/// relative to the root. The path must exist.
pub fn resolve(root: &Path, spec: &str) -> Result<PathBuf, String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("empty path".into());
    }
    let explicit = |p: PathBuf, outside: &str| {
        if !within_root(root, &p) {
            return Err(format!("path {spec:?} {outside}"));
        }
        if !contained(root, &p) {
            return Err(format!("path {spec:?} {outside} via a symlink"));
        }
        if !p.exists() {
            return Err(format!("file not found: {spec}"));
        }
        Ok(p)
    };
    if Path::new(spec).is_absolute() {
        return explicit(clean(Path::new(spec)), "resolves outside the project root");
    }
    if is_path_like(spec) {
        return explicit(clean(&root.join(spec)), "escapes the project root");
    }
    if let Some(p) = node_module(root, spec) {
        return Ok(p);
    }
    let p = clean(&root.join(spec));
    if contained(root, &p) && p.exists() {
        return Ok(p);
    }
    Err(format!("could not resolve {spec:?}"))
}

/// A bare specifier through node_modules, walking up from `dir`: the
/// package's entry (exports, module, main, index) or a file below it.
fn node_module(dir: &Path, spec: &str) -> Option<PathBuf> {
    let (name, sub) = split_package(spec)?;
    let mut d = Some(dir);
    while let Some(cur) = d {
        let pkg = cur.join("node_modules").join(name);
        if pkg.is_dir() {
            if let Some(sub) = sub {
                let p = pkg.join(sub);
                if p.exists() {
                    return Some(p);
                }
            }
            let resolver = oxc_resolver::Resolver::new(oxc_resolver::ResolveOptions {
                condition_names: vec!["import".into(), "module".into(), "default".into()],
                main_fields: vec!["module".into(), "main".into()],
                extensions: [".ts", ".tsx", ".mjs", ".js", ".cjs", ".json", ".css"]
                    .map(String::from)
                    .to_vec(),
                ..Default::default()
            });
            if let Ok(r) = resolver.resolve(cur, spec) {
                return Some(r.full_path());
            }
            return None;
        }
        d = cur.parent();
    }
    None
}

/// "pkg/sub" or "@scope/pkg/sub" as the package name and the subpath.
fn split_package(spec: &str) -> Option<(&str, Option<&str>)> {
    let mut parts = spec.splitn(if spec.starts_with('@') { 3 } else { 2 }, '/');
    let first = parts.next()?;
    let name_len = if spec.starts_with('@') {
        first.len() + 1 + parts.next()?.len()
    } else {
        first.len()
    };
    let rest = spec.get(name_len + 1..).filter(|s| !s.is_empty());
    Some((&spec[..name_len], rest))
}

/// Resolves `spec` ([`resolve`]) and reads it as text.
pub fn read_file(root: &Path, spec: &str) -> Result<String, String> {
    read_path(&resolve(root, spec)?, spec)
}

/// Reads a resolved path as text; errors name `spec`.
pub fn read_path(p: &Path, spec: &str) -> Result<String, String> {
    std::fs::read(p)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .map_err(|e| format!("reading {spec}: {e}"))
}

/// [`resolve`] while a build is staged: `staging` maps the output
/// directory to the staged output, so a path under the output directory
/// (`dist/index.html`) is the file the build is about to publish, as in
/// Go, which writes into the output directory as it builds. Other paths
/// resolve as usual.
pub fn resolve_staged(
    root: &Path,
    spec: &str,
    staging: Option<&(PathBuf, PathBuf)>,
) -> Result<PathBuf, String> {
    if let Some((out, stage)) = staging {
        let s = spec.trim();
        let candidate = if Path::new(s).is_absolute() {
            clean(Path::new(s))
        } else {
            clean(&root.join(s))
        };
        if let Ok(rel) = candidate.strip_prefix(clean(out)) {
            let staged = clean(&stage.join(rel));
            if within_root(stage, &staged) && staged.exists() {
                return Ok(staged);
            }
            return Err(format!("file not found: {s}"));
        }
    }
    resolve(root, spec)
}

/// Writes `content` to `rel` under the project root, creating its
/// directories.
pub fn write_file_to_root(root: &Path, rel: &str, content: &[u8]) -> Result<(), String> {
    if rel.trim().is_empty() {
        return Err("empty path".into());
    }
    let p = clean(&root.join(rel));
    if !within_root(root, &p) {
        return Err(format!("path {rel:?} escapes the project root"));
    }
    if !contained(root, &p) {
        return Err(format!(
            "path {rel:?} escapes the project root via a symlink"
        ));
    }
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("creating directory for {rel}: {e}"))?;
    }
    std::fs::write(&p, content).map_err(|e| format!("writing {rel}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = krate_diag::paths::canonicalize(dir.path()).unwrap();
        for (rel, text) in [
            ("src/foo.txt", "foo content"),
            ("node_modules/pkg/index.js", "module.exports = 1"),
            ("node_modules/pkg/styles/x.css", ".x{}"),
            (
                "node_modules/@scope/theme/package.json",
                r#"{"module":"index.ts"}"#,
            ),
            ("node_modules/@scope/theme/index.ts", "export const x = 1"),
        ] {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        (dir, root)
    }

    #[test]
    fn within_root_is_lexical() {
        let root = Path::new("/p/root");
        assert!(within_root(root, &root.join("a/b")));
        assert!(within_root(root, root));
        assert!(!within_root(root, &root.join("../escape")));
        assert!(!within_root(root, Path::new("/p/rootx")));
    }

    #[test]
    fn resolves_relative_bare_and_package_paths() {
        let (_d, root) = project();
        assert_eq!(
            resolve(&root, "./src/foo.txt").unwrap(),
            root.join("src/foo.txt")
        );
        assert_eq!(
            resolve(&root, "src/foo.txt").unwrap(),
            root.join("src/foo.txt")
        );
        assert_eq!(
            resolve(&root, "pkg/styles/x.css").unwrap(),
            root.join("node_modules/pkg/styles/x.css")
        );
        assert_eq!(
            krate_diag::paths::canonicalize(resolve(&root, "pkg").unwrap()).unwrap(),
            krate_diag::paths::canonicalize(root.join("node_modules/pkg/index.js")).unwrap()
        );
        assert_eq!(
            krate_diag::paths::canonicalize(resolve(&root, "@scope/theme").unwrap()).unwrap(),
            krate_diag::paths::canonicalize(root.join("node_modules/@scope/theme/index.ts"))
                .unwrap()
        );
        assert_eq!(read_file(&root, "./src/foo.txt").unwrap(), "foo content");
        assert_eq!(resolve(&root, "").unwrap_err(), "empty path");
        assert_eq!(
            resolve(&root, "./missing.txt").unwrap_err(),
            "file not found: ./missing.txt"
        );
    }

    #[test]
    fn traversal_is_refused() {
        let (_d, root) = project();
        assert!(resolve(&root, "../outside.txt").is_err());
        let outside = root.parent().unwrap().join("outside.txt");
        assert!(resolve(&root, outside.to_str().unwrap()).is_err());
        assert_eq!(
            write_file_to_root(&root, "../outside.txt", b"x").unwrap_err(),
            "path \"../outside.txt\" escapes the project root"
        );
    }

    /// While a build is staged, paths under the output directory read the
    /// staged files; others resolve as usual.
    #[test]
    fn staged_output_is_readable() {
        let (_d, root) = project();
        let stage = root.join(".krate/stage-1");
        std::fs::create_dir_all(stage.join("blog")).unwrap();
        std::fs::write(stage.join("blog/index.html"), "<p>staged</p>").unwrap();
        let map = (root.join("dist"), stage.clone());
        let p = resolve_staged(&root, "dist/blog/index.html", Some(&map)).unwrap();
        assert_eq!(read_path(&p, "x").unwrap(), "<p>staged</p>");
        let abs = root.join("dist/blog/index.html");
        assert_eq!(
            resolve_staged(&root, abs.to_str().unwrap(), Some(&map)).unwrap(),
            stage.join("blog/index.html")
        );
        assert!(resolve_staged(&root, "./dist/missing.html", Some(&map)).is_err());
        assert!(resolve_staged(&root, "dist/../../x", Some(&map)).is_err());
        assert_eq!(
            resolve_staged(&root, "src/foo.txt", Some(&map)).unwrap(),
            root.join("src/foo.txt")
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escapes_are_refused() {
        let (_d, root) = project();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), "s").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("link")).unwrap();
        let err = write_file_to_root(&root, "link/x.txt", b"x").unwrap_err();
        assert!(err.contains("via a symlink"), "{err}");
        let err = resolve(&root, "./link/secret.txt").unwrap_err();
        assert!(err.contains("via a symlink"), "{err}");
        assert!(!outside.path().join("x.txt").exists());
    }
}
