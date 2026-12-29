//! Operational helpers for `krate migrate`: unified dry-run diffs, backup
//! discovery/cleanup, package-manager detection, and Oxc-enriched manual items.

use std::collections::HashMap;

use serde::Serialize;

use super::Manifest;
use super::ast::locate_reason_in_source;
use super::preflight::{classify_manual_kind, effective_severity};
use super::types::{Report, Route, Severity};
use super::util::{fp, join};

/// Metadata for a saved migration backup under `.krate/migrate/`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupInfo {
    pub path: String,
    pub name: String,
    pub framework: String,
    pub root: String,
    pub created: String,
    pub file_count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub moved: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<Route>,
}

/// Lists migration backups under `<root>/.krate/migrate`, newest first.
pub fn list_backups(root: &str) -> Result<Vec<BackupInfo>, String> {
    let abs = fp::abs(root);
    let base = fp::join(&[&abs, ".krate", "migrate"]);
    let entries = match std::fs::read_dir(&base) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("read migration backups directory {base}: {e}")),
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let manifest_path = path.join("manifest.json");
        let Ok(data) = std::fs::read(&manifest_path) else {
            continue;
        };
        let Ok(man) = serde_json::from_slice::<Manifest>(&data) else {
            continue;
        };
        let path_str = path.to_string_lossy().replace('\\', "/");
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push(BackupInfo {
            path: path_str,
            name,
            framework: man.framework,
            root: man.root,
            created: man.created,
            file_count: man.files.as_ref().map_or(0, Vec::len),
            moved: man.moved,
            routes: man.routes,
        });
    }
    out.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.name.cmp(&a.name)));
    Ok(out)
}

/// Returns the most recent migration backup under `<root>/.krate/migrate`.
pub fn latest_backup(root: &str) -> Result<BackupInfo, String> {
    let abs = fp::abs(root);
    let backups = list_backups(&abs)?;
    backups.into_iter().next().ok_or_else(|| {
        format!(
            "no migration backups found under {}",
            fp::join(&[&abs, ".krate", "migrate"])
        )
    })
}

/// Removes all migration backup directories under `<root>/.krate/migrate`.
pub fn clean_backups(root: &str) -> Result<Vec<String>, String> {
    let backups = list_backups(root)?;
    let mut removed = Vec::new();
    for b in backups {
        std::fs::remove_dir_all(&b.path).map_err(|e| format!("removing backup {}: {e}", b.path))?;
        removed.push(b.path);
    }
    Ok(removed)
}

/// Reads the planned routes saved in a backup manifest, if present.
pub fn read_backup_routes(backup_dir: &str) -> Result<Vec<Route>, String> {
    let manifest_path = join(backup_dir, "manifest.json");
    let data = std::fs::read(&manifest_path)
        .map_err(|e| format!("read migration manifest {manifest_path}: {e}"))?;
    let man: Manifest =
        serde_json::from_slice(&data).map_err(|e| format!("parse migration manifest: {e}"))?;
    Ok(man.routes)
}

/// Detects the package manager for `root` from lockfiles.
pub fn detect_package_manager(root: &str) -> (&'static str, &'static [&'static str]) {
    let abs = fp::abs(root);
    if std::path::Path::new(&join(&abs, "pnpm-lock.yaml")).exists() {
        ("pnpm", &["install"])
    } else if std::path::Path::new(&join(&abs, "yarn.lock")).exists() {
        ("yarn", &["install"])
    } else if std::path::Path::new(&join(&abs, "bun.lock")).exists()
        || std::path::Path::new(&join(&abs, "bun.lockb")).exists()
    {
        ("bun", &["install"])
    } else {
        ("npm", &["install"])
    }
}

/// A manual migration item enriched with its stable category and optional
/// 1-based source location resolved via Oxc.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EnrichedManualItem {
    pub kind: String,
    pub severity: Severity,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
    pub reason: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hint: String,
}

/// Enriches all manual items in `rep` with stable kinds and Oxc-resolved
/// `(line, column)` spans without modifying `rep` itself.
pub fn enrich_manual_items(rep: &Report) -> Vec<EnrichedManualItem> {
    let mut cache: HashMap<String, Option<String>> = HashMap::new();
    rep.manual
        .iter()
        .map(|m| {
            let loc = if m.source.is_empty() {
                None
            } else {
                let text = cache
                    .entry(m.source.clone())
                    .or_insert_with(|| std::fs::read_to_string(join(&rep.root, &m.source)).ok());
                text.as_deref()
                    .and_then(|src| locate_reason_in_source(src, &m.source, &m.reason))
            };
            EnrichedManualItem {
                kind: classify_manual_kind(m),
                severity: effective_severity(m.severity),
                source: m.source.clone(),
                line: loc.map(|l| l.line),
                column: loc.map(|l| l.column),
                reason: m.reason.clone(),
                hint: m.hint.clone(),
            }
        })
        .collect()
}

/// Ask Git to encode complete additions, deletions and binary changes.
/// Neither the user's index nor the working tree is modified.
pub fn format_plan_diff(rep: &Report) -> Result<String, String> {
    use std::{fs, io, path::Path};
    fn copy(src: &Path, dst: &Path) -> io::Result<()> {
        let meta = src.symlink_metadata()?;
        if meta.is_dir() {
            for entry in fs::read_dir(src)? {
                let entry = entry?;
                copy(&entry.path(), &dst.join(entry.file_name()))?;
            }
        } else if meta.is_file() {
            fs::create_dir_all(dst.parent().unwrap())?;
            fs::copy(src, dst)?;
        } else {
            return Err(io::Error::other(format!(
                "cannot preview special file {}",
                src.display()
            )));
        }
        Ok(())
    }
    let scratch = tempfile::tempdir().map_err(|e| e.to_string())?;
    let old = scratch.path().join("a");
    let new = scratch.path().join("b");
    for dir in [&old, &new] {
        fs::create_dir(dir).map_err(|e| e.to_string())?;
    }
    for tree in &rep.move_aside {
        let src = super::target_path(&rep.root, tree)?;
        copy(Path::new(&src), &old.join(tree)).map_err(|e| e.to_string())?;
    }
    for f in &rep.files {
        let src = super::target_path(&rep.root, &f.target)?;
        if Path::new(&src).is_file() {
            copy(Path::new(&src), &old.join(&f.target)).map_err(|e| e.to_string())?;
        }
        let dst = new.join(&f.target);
        fs::create_dir_all(dst.parent().unwrap())
            .and_then(|_| fs::write(&dst, &f.content))
            .map_err(|e| e.to_string())?;
    }
    let output = std::process::Command::new("git")
        .current_dir(scratch.path())
        .args([
            "-c",
            "core.autocrlf=false",
            "diff",
            "--no-index",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--binary",
            "--no-renames",
            "--no-prefix",
            "--",
            "a",
            "b",
        ])
        .output()
        .map_err(|e| format!("--diff requires Git: {e}"))?;
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    String::from_utf8(output.stdout).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detect_package_manager_checks_lockfiles() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        assert_eq!(detect_package_manager(root).0, "npm");
        std::fs::write(dir.path().join("pnpm-lock.yaml"), "").unwrap();
        assert_eq!(detect_package_manager(root).0, "pnpm");
    }
}
