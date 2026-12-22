//! What the node target's server needs beside its bundle (Go:
//! build/servertrace.go, serverexternals.go and instrumentation.go):
//! packages with native addons stay external and are copied, with their
//! dependencies, into a node_modules next to server.mjs; the
//! outputFileTracingIncludes files are copied there too; and
//! instrumentation.ts is found for the entry to run.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The npm package a file inside node_modules belongs to.
pub fn owner_package(path: &str) -> Option<String> {
    let p = path.replace('\\', "/");
    let i = p.rfind("/node_modules/")?;
    let mut parts = p[i + "/node_modules/".len()..].split('/');
    let first = parts.next().filter(|s| !s.is_empty())?;
    if first.starts_with('@') {
        let second = parts.next().filter(|s| !s.is_empty())?;
        return Some(format!("{first}/{second}"));
    }
    Some(first.to_owned())
}

/// The native addons (`.node` files) a failed bundle tried to load, by
/// owning package ("" for a file of the project's own sources).
pub fn native_addons(errors: &[krate_diag::Diagnostic]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for d in errors {
        for text in [d.file.as_str(), d.message.as_str()] {
            for word in text.split(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
                // `file:line:col`; a Windows path has a colon of its own.
                let drive = usize::from(word.get(1..3) == Some(":\\")) * 2;
                let end = word[drive..].find(':').map_or(word.len(), |i| drive + i);
                let file = &word[..end];
                if file.ends_with(".node") {
                    out.insert(owner_package(file).unwrap_or_default(), file.to_owned());
                }
            }
        }
    }
    out
}

/// The node_modules directory of package `name` as Node finds it from
/// `from`, walking up.
fn resolve_package_dir(name: &str, from: &Path) -> Option<PathBuf> {
    let mut d = Some(from);
    while let Some(dir) = d {
        let cand = if dir.file_name().is_some_and(|n| n == "node_modules") {
            dir.join(name)
        } else {
            dir.join("node_modules").join(name)
        };
        if cand.join("package.json").is_file() {
            return Some(cand);
        }
        d = dir.parent();
    }
    None
}

fn package_deps(dir: &Path) -> Vec<(String, bool)> {
    let Ok(text) = std::fs::read_to_string(dir.join("package.json")) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, optional) in [("dependencies", false), ("optionalDependencies", true)] {
        if let Some(m) = v.get(key).and_then(|m| m.as_object()) {
            out.extend(m.keys().map(|n| (n.clone(), optional)));
        }
    }
    out.sort();
    out
}

fn copy_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::copy(src, dst).map(|_| ())
}

/// Copies a package directory, following symlinked files, without its
/// nested node_modules (traced as dependencies) and .git.
fn copy_package_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)?.flatten() {
        let name = e.file_name();
        let from = e.path();
        let Ok(meta) = std::fs::metadata(&from) else {
            continue;
        };
        if meta.is_dir() {
            if name == "node_modules" || name == ".git" {
                continue;
            }
            copy_package_dir(&from, &dst.join(&name))?;
        } else if meta.is_file() {
            copy_file(&from, &dst.join(&name))?;
        }
    }
    Ok(())
}

/// Copies packages and their dependency closure into a node_modules
/// (Go's serverTrace).
pub struct Trace {
    dest: PathBuf,
    seen: BTreeMap<PathBuf, PathBuf>,
    pub warnings: Vec<String>,
}

impl Trace {
    pub fn new(dest: PathBuf) -> Self {
        Trace {
            dest,
            seen: BTreeMap::new(),
            warnings: Vec::new(),
        }
    }

    /// Copies each named package, resolved from `root`.
    pub fn add_packages(&mut self, root: &Path, names: &[String]) {
        for n in names {
            let dest = self.dest.clone();
            if !self.add(n, root, &dest, None) {
                self.warnings.push(format!(
                    "package {n:?} is external to the server bundle but is not installed under {}; install it before running the server",
                    root.display()
                ));
            }
        }
    }

    /// One package and its dependencies; a second version nests under the
    /// package that needs it. False when it is not installed.
    fn add(&mut self, name: &str, from: &Path, nm: &Path, dependent: Option<&Path>) -> bool {
        let Some(src) = resolve_package_dir(name, from) else {
            return false;
        };
        let Ok(real) = krate_diag::paths::canonicalize(&src) else {
            return false;
        };
        let dest = nm.join(name);
        if let Some(prev) = self.seen.get(&dest) {
            if *prev == real {
                return true;
            }
            let Some(dep) = dependent else {
                self.warnings.push(format!(
                    "two versions of {name:?} are installed; the server output keeps the first"
                ));
                return true;
            };
            let nested = dep.join("node_modules");
            return self.add(name, from, &nested, Some(dep));
        }
        self.seen.insert(dest.clone(), real.clone());
        if let Err(e) = copy_package_dir(&real, &dest) {
            self.warnings.push(format!("copying package {name:?}: {e}"));
            return true;
        }
        for (d, optional) in package_deps(&real) {
            if !self.add(&d, &real, nm, Some(&dest)) && !optional {
                self.warnings.push(format!(
                    "package {name:?} depends on {d:?}, which is not installed"
                ));
            }
        }
        true
    }
}

/// `pat` (glob segments, `**` for any depth) matches `name`.
fn match_segs(pat: &[&str], name: &[&str]) -> bool {
    match pat.split_first() {
        None => name.is_empty(),
        Some((&"**", rest)) => (0..=name.len()).any(|i| match_segs(rest, &name[i..])),
        Some((p, rest)) => !name.is_empty() && wildcard(p, name[0]) && match_segs(rest, &name[1..]),
    }
}

/// `*` and `?` within one path segment.
fn wildcard(p: &str, s: &str) -> bool {
    let (p, s): (Vec<char>, Vec<char>) = (p.chars().collect(), s.chars().collect());
    let (mut i, mut j, mut star, mut mark) = (0, 0, None, 0);
    while j < s.len() {
        if i < p.len() && (p[i] == '?' || p[i] == s[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some(i);
            mark = j;
            i += 1;
        } else if let Some(st) = star {
            i = st + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    while i < p.len() && p[i] == '*' {
        i += 1;
    }
    i == p.len()
}

fn has_glob_meta(s: &str) -> bool {
    s.contains(['*', '?', '['])
}

/// The files under `root` a glob matches, as slash paths (Go's
/// expandProjectGlob): a glob without wildcards that names a directory
/// matches everything in it; .git and, outside node_modules, nested
/// node_modules are skipped.
fn expand_glob(root: &Path, glob: &str) -> Result<Vec<String>, String> {
    let segs: Vec<&str> = glob.split('/').collect();
    let prefix = segs.iter().take_while(|s| !has_glob_meta(s)).count();
    let start_rel = segs[..prefix].join("/");
    let start = root.join(&start_rel);
    if segs[..prefix].contains(&"..") {
        return Err(format!(
            "outputFileTracingIncludes glob {glob:?} leaves the project root"
        ));
    }
    let Ok(meta) = std::fs::metadata(&start) else {
        return Ok(Vec::new());
    };
    if !meta.is_dir() {
        return Ok(if prefix == segs.len() {
            vec![start_rel]
        } else {
            Vec::new()
        });
    }
    let literal_dir = prefix == segs.len();
    let mut out = Vec::new();
    let mut stack = vec![(
        start_rel.clone(),
        start_rel.split('/').any(|s| s == "node_modules"),
    )];
    let mut visited = BTreeSet::new();
    while let Some((dir_rel, nm)) = stack.pop() {
        let abs = root.join(&dir_rel);
        let Ok(real) = krate_diag::paths::canonicalize(&abs) else {
            continue;
        };
        if !visited.insert(real) {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&abs) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if dir_rel.is_empty() {
                name.clone()
            } else {
                format!("{dir_rel}/{name}")
            };
            let Ok(m) = std::fs::metadata(e.path()) else {
                continue;
            };
            if m.is_dir() {
                if name == ".git" || (name == "node_modules" && !nm) {
                    continue;
                }
                stack.push((rel, nm || name == "node_modules"));
            } else if m.is_file() {
                let parts: Vec<&str> = rel.split('/').collect();
                if literal_dir || match_segs(&segs, &parts) {
                    out.push(rel);
                }
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Copies the files the outputFileTracingIncludes globs match into
/// `dest`, at their project-relative paths; returns the globs that
/// matched nothing.
pub fn copy_trace_includes(
    root: &Path,
    includes: &BTreeMap<String, Vec<String>>,
    dest: &Path,
) -> Result<Vec<String>, String> {
    let globs: BTreeSet<String> = includes
        .values()
        .flatten()
        .map(|g| {
            let g = g.replace('\\', "/");
            g.trim_start_matches("./").to_owned()
        })
        .collect();
    let mut unmatched = Vec::new();
    for g in globs {
        let files = expand_glob(root, &g)?;
        if files.is_empty() {
            unmatched.push(g);
            continue;
        }
        for rel in files {
            copy_file(&root.join(&rel), &dest.join(&rel))
                .map_err(|e| format!("outputFileTracingIncludes {g:?}: copying {rel}: {e}"))?;
        }
    }
    Ok(unmatched)
}

/// instrumentation.{ts,js,mjs} at the project root or in src/.
pub fn instrumentation_source(root: &Path) -> Option<PathBuf> {
    [root.to_path_buf(), root.join("src")]
        .iter()
        .flat_map(|d| ["ts", "js", "mjs"].map(|e| d.join(format!("instrumentation.{e}"))))
        .find(|p| p.is_file())
}

/// Go's instrumentationFailureMessage.
pub const INSTRUMENTATION_FAILURE: &str = "An error occurred while loading instrumentation hook: ";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owners_and_addons() {
        assert_eq!(
            owner_package("/p/node_modules/a/build/x.node").as_deref(),
            Some("a")
        );
        assert_eq!(
            owner_package("/p/node_modules/.pnpm/b@1/node_modules/@s/b/x.node").as_deref(),
            Some("@s/b")
        );
        assert_eq!(owner_package("/p/src/x.node"), None);
        let d = krate_diag::Diagnostic::error(
            "/p/node_modules/native/build/addon.node:1:4: Expected a semicolon",
        );
        assert_eq!(
            native_addons(&[d]).into_iter().collect::<Vec<_>>(),
            [(
                "native".to_owned(),
                "/p/node_modules/native/build/addon.node".to_owned()
            )]
        );
    }

    #[test]
    fn globs_match_by_segment() {
        assert!(match_segs(&["data", "**", "*"], &["data", "a", "b.txt"]));
        assert!(match_segs(&["data", "**", "*"], &["data", "b.txt"]));
        assert!(match_segs(&["*.json"], &["x.json"]));
        assert!(!match_segs(&["*.json"], &["d", "x.json"]));
    }
}
