//! Resolved paths that every tool can open.
//!
//! On Windows `std::fs::canonicalize` returns verbatim paths (`\\?\C:\app`).
//! Windows does not accept `/` in them, Node.js and Rolldown cannot open
//! them, and they compare unequal to the same path without the prefix. All
//! crates resolve paths with [`canonicalize`] instead (the test below checks
//! that none calls the standard function).

use std::borrow::Cow;
use std::io;
use std::path::{Path, PathBuf};

/// Resolves links like `std::fs::canonicalize`, without the verbatim prefix
/// it adds on Windows.
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    std::fs::canonicalize(path).map(strip_verbatim)
}

/// [`strip_verbatim_str`] for a path; other platforms have no such prefix.
pub fn strip_verbatim(path: PathBuf) -> PathBuf {
    if cfg!(windows)
        && let Some(s) = path.to_str()
        && s.starts_with(r"\\?\")
    {
        return PathBuf::from(strip_verbatim_str(s).as_ref());
    }
    path
}

/// Removes the Windows verbatim prefix (`\\?\`, `\\?\UNC\`) of a disk or
/// share path. Other verbatim paths (volume ids) have no plain form.
pub fn strip_verbatim_str(s: &str) -> Cow<'_, str> {
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return Cow::Owned(format!(r"\\{rest}"));
    }
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => Cow::Borrowed(rest),
        _ => Cow::Borrowed(s),
    }
}

/// The path with the platform's separators. On Windows a joined
/// `"src/pages"` or a configured path keeps its `/`, and the bundler names
/// the same file with `\\` only: module paths are compared as text, so
/// every path that becomes one goes through this.
pub fn native(path: impl Into<PathBuf>) -> PathBuf {
    let path = path.into();
    match path.to_str() {
        Some(s) if cfg!(windows) && s.contains('/') => PathBuf::from(s.replace('/', "\\")),
        _ => path,
    }
}

/// The `file:` URL of an absolute path, as Node.js's `import()` needs on
/// Windows. For the tests of every crate.
#[doc(hidden)]
pub fn file_url(path: impl AsRef<Path>) -> String {
    let p = path.as_ref().to_string_lossy().replace('\\', "/");
    let mut out = String::from(if p.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for b in p.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~:@".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Whether an import names a file by its path: relative (`./x`, `../x`),
/// or absolute (`/app/x`, and `C:\app\x`, `C:/app/x`, `\\server\x` on
/// Windows: generated modules import project files by absolute path).
pub fn is_path_specifier(spec: &str) -> bool {
    let b = spec.as_bytes();
    spec == "."
        || spec == ".."
        || spec.starts_with("./")
        || spec.starts_with("../")
        || spec.starts_with('/')
        || spec.starts_with(r"\\")
        || (b.len() > 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
}

/// Links the directory `link` to `target` as a package manager does: a
/// symbolic link, or on Windows without that privilege a junction. For the
/// test projects of every crate.
#[doc(hidden)]
pub fn link_dir(target: impl AsRef<Path>, link: impl AsRef<Path>) -> io::Result<()> {
    let (target, link) = (target.as_ref(), link.as_ref());
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    {
        // A relative target is relative to the link, not to the process.
        let target = link.parent().unwrap_or(link).join(native(target));
        let target = canonicalize(target)?;
        std::os::windows::fs::symlink_dir(&target, link).or_else(|e| {
            let made = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(&target)
                .output()?;
            if made.status.success() {
                Ok(())
            } else {
                Err(e)
            }
        })
    }
    #[cfg(not(any(unix, windows)))]
    return Err(io::ErrorKind::Unsupported.into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbatim_prefixes_are_removed() {
        for (from, to) in [
            (r"\\?\C:\Users\dev\app", r"C:\Users\dev\app"),
            (r"\\?\UNC\server\share\app", r"\\server\share\app"),
            (r"\\?\Volume{b75e2c83}\app", r"\\?\Volume{b75e2c83}\app"),
            (r"C:\app", r"C:\app"),
            ("/home/dev/app", "/home/dev/app"),
        ] {
            assert_eq!(strip_verbatim_str(from), to);
        }
    }

    #[test]
    fn path_specifiers_are_told_from_packages_and_urls() {
        for spec in [
            "./a",
            "../a",
            ".",
            "/app/a.tsx",
            r"C:\app\a.tsx",
            "c:/app/a.tsx",
            r"\\server\share\a.tsx",
        ] {
            assert!(is_path_specifier(spec), "{spec}");
        }
        for spec in [
            "react",
            "@scope/pkg",
            "node:fs",
            "krate:client",
            "#lib",
            "c:",
            ".hidden",
            "",
        ] {
            assert!(!is_path_specifier(spec), "{spec}");
        }
    }

    #[test]
    fn native_paths_have_one_separator() {
        let p = native(Path::new("app").join("src/pages").join("index.tsx"));
        let want = ["app", "src", "pages", "index.tsx"].join(std::path::MAIN_SEPARATOR_STR);
        assert_eq!(p.to_str(), Some(want.as_str()));
        assert_eq!(file_url("/a b/c#1.mjs"), "file:///a%20b/c%231.mjs");
        assert_eq!(file_url(r"D:\a\b.mjs"), "file:///D:/a/b.mjs");
    }

    #[test]
    fn a_resolved_path_accepts_forward_slashes() {
        let dir = std::env::temp_dir().join(format!("krate-paths-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("dist")).unwrap();
        std::fs::write(dir.join("dist/a.js"), "a").unwrap();
        let real = canonicalize(&dir).unwrap();
        assert!(!real.to_string_lossy().starts_with(r"\\?\"), "{real:?}");
        // The form that failed: a native path with "/" parts added.
        let mixed = format!("{}/dist/a.js", real.display());
        assert_eq!(std::fs::read_to_string(mixed).unwrap(), "a");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_crate_calls_the_standard_canonicalize() {
        fn walk(dir: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs")
                    && !p.ends_with("krate-diag/src/paths.rs")
                {
                    let text = std::fs::read_to_string(&p).unwrap_or_default();
                    for (i, line) in text.lines().enumerate() {
                        if line.contains("fs::canonicalize(") || line.contains(".canonicalize()") {
                            out.push(format!("{}:{}", p.display(), i + 1));
                        }
                    }
                }
            }
        }
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut found = Vec::new();
        for c in std::fs::read_dir(crates).unwrap().flatten() {
            walk(&c.path().join("src"), &mut found);
        }
        assert!(
            found.is_empty(),
            "use krate_diag::paths::canonicalize: {found:#?}"
        );
    }
}
