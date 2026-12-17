//! Publishing a build as one generation.
//!
//! A build writes into a staging directory next to the output directory
//! (same filesystem), checks it, and only then swaps it in place of the
//! previous output with two renames. Until the swap the previous output
//! is untouched, so a failed build leaves it intact, a reader never sees
//! HTML from one build next to assets of another, and files of routes
//! that no longer exist go with the old generation.

use std::path::{Path, PathBuf};

use krate_diag::Diagnostic;

/// A generation being built.
#[derive(Debug)]
pub struct Generation {
    target: PathBuf,
    staging: PathBuf,
    published: bool,
}

impl Generation {
    /// Starts a generation that will replace `target`.
    pub fn begin(target: &Path) -> Result<Self, Vec<Diagnostic>> {
        let staging = sibling(target, "next")?;
        std::fs::create_dir_all(&staging).map_err(|e| {
            vec![Diagnostic::error(format!(
                "cannot create {}: {e}",
                staging.display()
            ))]
        })?;
        Ok(Generation {
            target: target.to_path_buf(),
            staging,
            published: false,
        })
    }

    /// Where the build writes.
    pub fn dir(&self) -> &Path {
        &self.staging
    }

    /// Checks the staged output and swaps it in. On error nothing changes
    /// and the staging directory is removed.
    pub fn publish(mut self) -> Result<(), Vec<Diagnostic>> {
        let missing = missing_references(&self.staging);
        if !missing.is_empty() {
            return Err(missing
                .into_iter()
                .map(|(page, url)| {
                    Diagnostic::error(format!(
                        "{page} references {url}, which the build did not write"
                    ))
                })
                .collect());
        }
        let previous = if self.target.exists() {
            let prev = sibling(&self.target, "prev")?;
            std::fs::rename(&self.target, &prev).map_err(|e| {
                vec![Diagnostic::error(format!(
                    "cannot move the previous output {} aside: {e}",
                    self.target.display()
                ))]
            })?;
            Some(prev)
        } else {
            None
        };
        if let Err(e) = std::fs::rename(&self.staging, &self.target) {
            if let Some(prev) = &previous {
                let _ = std::fs::rename(prev, &self.target);
            }
            return Err(vec![Diagnostic::error(format!(
                "cannot publish {}: {e}",
                self.target.display()
            ))]);
        }
        self.published = true;
        if let Some(prev) = previous {
            let _ = std::fs::remove_dir_all(prev);
        }
        Ok(())
    }
}

impl Drop for Generation {
    fn drop(&mut self) {
        if !self.published {
            let _ = std::fs::remove_dir_all(&self.staging);
        }
    }
}

/// `<parent>/.<name>.<kind>-<pid>-<nanos>`: a unique directory beside
/// `target`, so renames stay on one filesystem.
fn sibling(target: &Path, kind: &str) -> Result<PathBuf, Vec<Diagnostic>> {
    let parent = target.parent().filter(|p| !p.as_os_str().is_empty());
    let (Some(parent), Some(name)) = (parent, target.file_name()) else {
        return Err(vec![Diagnostic::error(format!(
            "the output directory {} has no parent directory",
            target.display()
        ))]);
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    Ok(parent.join(format!(
        ".{}.{kind}-{}-{nanos}",
        name.to_string_lossy(),
        std::process::id()
    )))
}

/// Scripts and stylesheets under `/assets/` (the build's own output) that
/// the staged pages load but the staged output lacks: (page, URL). Other
/// URLs may be served by something else and are not checked.
pub fn missing_references(dir: &Path) -> Vec<(String, String)> {
    let mut pages = Vec::new();
    collect_html(dir, &mut pages);
    pages.sort();
    let mut out = Vec::new();
    for page in pages {
        let Ok(html) = std::fs::read_to_string(&page) else {
            continue;
        };
        let rel = page
            .strip_prefix(dir)
            .unwrap_or(&page)
            .to_string_lossy()
            .replace('\\', "/");
        for url in local_asset_urls(&html) {
            let path = url.split(['?', '#']).next().unwrap_or("");
            if !dir.join(path.trim_start_matches('/')).is_file() {
                out.push((rel.clone(), url));
            }
        }
    }
    out
}

fn collect_html(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            if e.file_name() != ".krate" {
                collect_html(&p, out);
            }
        } else if p.extension().is_some_and(|x| x == "html") {
            out.push(p);
        }
    }
}

/// `src`/`href` values of a page that name a `.js`, `.mjs` or `.css` file
/// under `/assets/`.
fn local_asset_urls(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    for attr in ["src=\"", "href=\"", "data-krate-page=\""] {
        let mut rest = html;
        while let Some(i) = rest.find(attr) {
            rest = &rest[i + attr.len()..];
            let Some(end) = rest.find('"') else { break };
            let url = &rest[..end];
            let path = url.split(['?', '#']).next().unwrap_or("");
            if path.starts_with("/assets/")
                && (path.ends_with(".js") || path.ends_with(".mjs") || path.ends_with(".css"))
                && !out.iter().any(|u| u == url)
            {
                out.push(url.to_owned());
            }
            rest = &rest[end..];
        }
    }
    out
}
