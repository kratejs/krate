//! Copies the public directory into the output, as is.

use std::io;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

/// Copies every file of `public` into `out` (same relative paths), in
/// parallel. A symlink that leads outside `public` is skipped: the output
/// is published, and only the public directory's own files belong in it.
/// Returns the relative paths copied, sorted, and the skipped files.
pub fn copy_public(public: &Path, out: &Path) -> io::Result<(Vec<String>, Vec<PathBuf>)> {
    let Ok(root) = krate_diag::paths::canonicalize(public) else {
        return Ok((Vec::new(), Vec::new()));
    };
    let mut files = Vec::new();
    collect(&root, &root, 0, &mut files)?;
    files.sort();
    let mut skipped = Vec::new();
    let mut copy = Vec::new();
    for (rel, path) in files {
        match krate_diag::paths::canonicalize(&path) {
            Ok(real) if real.starts_with(&root) => copy.push((rel, real)),
            _ => skipped.push(path),
        }
    }
    copy.par_iter()
        .try_for_each(|(rel, src)| -> io::Result<()> {
            let dst = out.join(rel);
            if let Some(d) = dst.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::copy(src, &dst).map(|_| ())
        })?;
    Ok((copy.into_iter().map(|(r, _)| r).collect(), skipped))
}

/// The relative paths of the public directory's files, sorted.
pub fn list_public(public: &Path) -> Vec<String> {
    let Ok(root) = krate_diag::paths::canonicalize(public) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    if collect(&root, &root, 0, &mut files).is_err() {
        return Vec::new();
    }
    let mut out: Vec<String> = files.into_iter().map(|(r, _)| r).collect();
    out.sort();
    out
}

/// Directory depth past which a symlink cycle is assumed.
const MAX_DEPTH: usize = 64;

fn collect(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<(String, PathBuf)>,
) -> io::Result<()> {
    if depth > MAX_DEPTH {
        return Ok(());
    }
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let path = e.path();
        if path.is_dir() {
            if krate_diag::paths::canonicalize(&path).is_ok_and(|r| r.starts_with(root)) {
                collect(root, &path, depth + 1, out)?;
            }
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, path));
        }
    }
    Ok(())
}
