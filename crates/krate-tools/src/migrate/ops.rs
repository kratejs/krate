//! Operational helpers for `krate migrate`: unified dry-run diffs, backup
//! discovery/cleanup, package-manager detection, and Oxc-enriched manual items.

use std::collections::HashMap;
use std::fmt::Write as _;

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

/// Formats a unified diff for every planned file in `rep`.
pub fn format_plan_diff(rep: &Report) -> String {
    let mut out = String::new();
    for f in &rep.files {
        let new_str = match std::str::from_utf8(&f.content) {
            Ok(s) => s,
            Err(_) => {
                let _ = writeln!(
                    out,
                    "Binary file {} ({} bytes)\n",
                    f.target,
                    f.content.len()
                );
                continue;
            }
        };
        let (old_label, old_bytes) = if f.overwrites {
            let p = join(&rep.root, &f.target);
            (
                format!("a/{}", f.target),
                std::fs::read(&p).unwrap_or_default(),
            )
        } else if !f.source.is_empty() {
            let p = join(&rep.root, &f.source);
            (
                format!("a/{}", f.source),
                std::fs::read(&p).unwrap_or_default(),
            )
        } else {
            ("/dev/null".to_string(), Vec::new())
        };
        let old_str = match std::str::from_utf8(&old_bytes) {
            Ok(s) => s,
            Err(_) => {
                let _ = writeln!(
                    out,
                    "Binary file {} -> {} ({} bytes)\n",
                    old_label,
                    f.target,
                    f.content.len()
                );
                continue;
            }
        };
        let body = unified_diff(&old_label, &format!("b/{}", f.target), old_str, new_str, 3);
        if !body.is_empty() {
            out.push_str(&body);
            out.push('\n');
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiffOp<'a> {
    Equal(&'a str),
    Delete(&'a str),
    Insert(&'a str),
}

fn unified_diff(old_label: &str, new_label: &str, old: &str, new: &str, context: usize) -> String {
    if old == new {
        return String::new();
    }
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let ops = diff_lines(&a, &b);
    let mut out = String::new();
    let _ = writeln!(out, "--- {old_label}");
    let _ = writeln!(out, "+++ {new_label}");

    // Group changes into hunks with `context` surrounding unchanged lines.
    let changed: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter_map(|(i, op)| (!matches!(op, DiffOp::Equal(_))).then_some(i))
        .collect();
    if changed.is_empty() {
        return String::new();
    }
    let mut hunks: Vec<(usize, usize)> = Vec::new();
    for idx in changed {
        let start = idx.saturating_sub(context);
        let end = (idx + context + 1).min(ops.len());
        if let Some(last) = hunks.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
            continue;
        }
        hunks.push((start, end));
    }

    for (h_start, h_end) in hunks {
        let mut old_line = 1usize;
        let mut new_line = 1usize;
        for op in &ops[..h_start] {
            match op {
                DiffOp::Equal(_) => {
                    old_line += 1;
                    new_line += 1;
                }
                DiffOp::Delete(_) => old_line += 1,
                DiffOp::Insert(_) => new_line += 1,
            }
        }
        let mut old_count = 0usize;
        let mut new_count = 0usize;
        for op in &ops[h_start..h_end] {
            match op {
                DiffOp::Equal(_) => {
                    old_count += 1;
                    new_count += 1;
                }
                DiffOp::Delete(_) => old_count += 1,
                DiffOp::Insert(_) => new_count += 1,
            }
        }
        let _ = writeln!(out, "@@ -{old_line},{old_count} +{new_line},{new_count} @@");
        for op in &ops[h_start..h_end] {
            match op {
                DiffOp::Equal(l) => {
                    let _ = writeln!(out, " {l}");
                }
                DiffOp::Delete(l) => {
                    let _ = writeln!(out, "-{l}");
                }
                DiffOp::Insert(l) => {
                    let _ = writeln!(out, "+{l}");
                }
            }
        }
    }
    out
}

fn diff_lines<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<DiffOp<'a>> {
    // Strip common prefix and suffix to keep the DP table tiny on large files.
    let mut prefix = 0;
    while prefix < a.len() && prefix < b.len() && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < a.len() - prefix
        && suffix < b.len() - prefix
        && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let mid_a = &a[prefix..a.len() - suffix];
    let mid_b = &b[prefix..b.len() - suffix];

    let mut ops = Vec::with_capacity(a.len() + b.len());
    for &l in &a[..prefix] {
        ops.push(DiffOp::Equal(l));
    }
    // Cap DP memory on huge generated files; fall back to full replace hunk.
    if mid_a.len().saturating_mul(mid_b.len()) > 250_000 {
        for &l in mid_a {
            ops.push(DiffOp::Delete(l));
        }
        for &l in mid_b {
            ops.push(DiffOp::Insert(l));
        }
    } else {
        let (m, n) = (mid_a.len(), mid_b.len());
        let mut dp = vec![vec![0u32; n + 1]; m + 1];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                dp[i][j] = if mid_a[i] == mid_b[j] {
                    dp[i + 1][j + 1] + 1
                } else {
                    dp[i + 1][j].max(dp[i][j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < m && j < n {
            if mid_a[i] == mid_b[j] {
                ops.push(DiffOp::Equal(mid_a[i]));
                i += 1;
                j += 1;
            } else if dp[i + 1][j] >= dp[i][j + 1] {
                ops.push(DiffOp::Delete(mid_a[i]));
                i += 1;
            } else {
                ops.push(DiffOp::Insert(mid_b[j]));
                j += 1;
            }
        }
        while i < m {
            ops.push(DiffOp::Delete(mid_a[i]));
            i += 1;
        }
        while j < n {
            ops.push(DiffOp::Insert(mid_b[j]));
            j += 1;
        }
    }
    for &l in &a[a.len() - suffix..] {
        ops.push(DiffOp::Equal(l));
    }
    ops
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unified_diff_renders_expected_hunk() {
        let old = "import Link from \"next/link\";\nexport default function Home() {\n  return <Link href=\"/\">Hi</Link>;\n}\n";
        let new = "export default function Home() {\n  return <Link href=\"/\">Hi</Link>;\n}\n";
        let d = unified_diff("a/app/page.tsx", "b/src/pages/index.tsx", old, new, 3);
        assert!(d.contains("--- a/app/page.tsx"));
        assert!(d.contains("+++ b/src/pages/index.tsx"));
        assert!(d.contains("-import Link from \"next/link\";"));
        assert!(d.contains(" export default function Home() {"));
    }

    #[test]
    fn detect_package_manager_checks_lockfiles() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        assert_eq!(detect_package_manager(root).0, "npm");
        std::fs::write(dir.path().join("pnpm-lock.yaml"), "").unwrap();
        assert_eq!(detect_package_manager(root).0, "pnpm");
    }
}
