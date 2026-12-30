//! Journal package-manager writes separately from the source plan.
use super::{join, target_path, write_file_atomic};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;

const NAMES: &[&str] = &[
    "pnpm-lock.yaml",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
];
type State = BTreeMap<String, Option<String>>;

fn read(root: &str, name: &str) -> Result<Option<Vec<u8>>, String> {
    let path = target_path(root, name)?;
    match fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() => fs::read(path).map(Some).map_err(|e| format!("{name}: {e}")),
        Ok(_) => Err(format!("{name} must be a regular file")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}
fn digest(bytes: Option<&[u8]>) -> Option<String> {
    bytes.map(|b| format!("{:x}", Sha256::digest(b)))
}
fn snapshot(root: &str, backup: &str, before: bool) -> Result<(), String> {
    let mut state = State::new();
    let dir = join(backup, "install");
    if before {
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
    }
    for &name in NAMES {
        let data = read(root, name)?;
        if before && let Some(data) = &data {
            write_file_atomic(&join(&dir, name), data).map_err(|e| e.to_string())?;
        }
        state.insert(name.into(), digest(data.as_deref()));
    }
    write_file_atomic(
        &join(&dir, if before { "before.json" } else { "after.json" }),
        &serde_json::to_vec(&state).unwrap(),
    )
    .map_err(|e| e.to_string())
}

pub fn with_lockfile_backup(
    root: &str,
    backup: &str,
    install: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    snapshot(root, backup, true)?;
    let result = install();
    snapshot(root, backup, false)?;
    result
}

pub(super) fn restore(root: &str, backup: &str) -> Result<(), String> {
    let dir = join(backup, "install");
    let Some(data) = read(&dir, "before.json")? else {
        return Ok(());
    };
    let parse = |data: &[u8]| serde_json::from_slice::<State>(data).map_err(|e| e.to_string());
    let before = parse(&data)?;
    let after = read(&dir, "after.json")?
        .map(|v| parse(&v))
        .transpose()?
        .unwrap_or_default();
    let mut changes = Vec::new();
    for &name in NAMES {
        let current = digest(read(root, name)?.as_deref());
        let original = before.get(name).ok_or("incomplete lockfile backup")?;
        if original == &current || after.get(name) == Some(original) {
            continue;
        }
        if after.get(name) != Some(&current) {
            return Err(format!(
                "{name} changed outside the recorded install. Save your changes and reconcile with {dir} before rollback."
            ));
        }
        let bytes = read(&dir, name)?;
        if &digest(bytes.as_deref()) != original {
            return Err(format!("invalid backup of {name}"));
        }
        changes.push((target_path(root, name)?, bytes));
    }
    for (path, bytes) in changes {
        match bytes {
            Some(data) => write_file_atomic(&path, &data),
            None => fs::remove_file(&path),
        }
        .map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_install_restores_binary_and_new_locks_without_clobbering_edits() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_str().unwrap();
        let backup = join(root, "backup");
        fs::create_dir(&backup).unwrap();
        let bun = join(root, "bun.lockb");
        let npm = join(root, "package-lock.json");
        fs::write(&bun, [255]).unwrap();
        assert!(
            with_lockfile_backup(root, &backup, || {
                fs::write(&bun, [0]).unwrap();
                fs::write(&npm, "new").unwrap();
                Err("failed".into())
            })
            .is_err()
        );
        fs::write(&bun, "edit").unwrap();
        assert!(restore(root, &backup).is_err());
        assert!(std::path::Path::new(&npm).exists());
        fs::write(&bun, [0]).unwrap();
        restore(root, &backup).unwrap();
        assert_eq!(fs::read(&bun).unwrap(), [255]);
        assert!(!std::path::Path::new(&npm).exists());
    }
}
