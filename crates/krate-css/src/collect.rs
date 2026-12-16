//! Go `Collect` (css.go) with the minimal `fsutil.WalkExt` it needs.

use std::path::Path;

use krate_frontend::resolve::fpath;

/// A stylesheet found by [`collect`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub path: String,
    /// The file bytes (Go keeps them as a string, valid UTF-8 or not).
    pub content: Vec<u8>,
    /// The file name contains `.module.`.
    pub is_module: bool,
}

impl Asset {
    /// The content as text, with invalid UTF-8 replaced.
    pub fn content_str(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.content)
    }
}

/// fsutil.WalkExt over filepath.Walk: lexical order, symlinked directories
/// are not followed, and files whose lowercased extension is not in exts are
/// skipped.
fn walk_ext(
    path: &str,
    exts: &[&str],
    f: &mut dyn FnMut(&str, &str) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.is_dir() {
        let mut names: Vec<String> = std::fs::read_dir(path)?
            .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<Result<_, _>>()?;
        names.sort();
        for name in names {
            walk_ext(&fpath::join2(path, &name), exts, f)?;
        }
        return Ok(());
    }
    if !exts.contains(&fpath::ext(path).to_lowercase().as_str()) {
        return Ok(());
    }
    let name = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    f(path, &name)
}

/// Collect reads every .css file under dir.
pub fn collect(dir: &str) -> std::io::Result<Vec<Asset>> {
    let mut assets = Vec::new();
    walk_ext(dir, &[".css"], &mut |path, name| {
        let content = std::fs::read(path)?;
        assets.push(Asset {
            path: path.to_string(),
            content,
            is_module: name.contains(".module."),
        });
        Ok(())
    })?;
    Ok(assets)
}
