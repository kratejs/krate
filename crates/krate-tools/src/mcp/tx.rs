//! File transactions (Go's mcp/transaction.go): every write tool stages its
//! files, then commits them together with a backup under
//! `.krate/mcp/transactions/<id>` so `undo` can restore them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::policy::{Policy, normalize};

pub const DEFAULT_MAX_FILE_BYTES: i64 = 2 * 1024 * 1024;
pub const DEFAULT_MAX_BATCH_FILES: i64 = 50;

/// One file of a transaction.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TxFile {
    pub path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub original: String,
    #[serde(default, skip_serializing_if = "String::is_empty", rename = "new")]
    pub new_text: String,
    #[serde(default)]
    pub existed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delete: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub mode: u32,
    #[serde(skip)]
    pub expected: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TxMeta {
    pub id: String,
    pub created: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undone: bool,
    #[serde(default)]
    pub files: Vec<TxFile>,
}

/// SHA-256 hex of a string.
pub fn hash_string(s: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn go_io(e: &std::io::Error, path: &Path) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => {
            format!("open {}: no such file or directory", path.display())
        }
        std::io::ErrorKind::PermissionDenied => {
            format!("open {}: permission denied", path.display())
        }
        _ => e.to_string(),
    }
}

#[cfg(unix)]
fn file_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .ok()
        .map(|m| m.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn file_mode(_path: &Path) -> Option<u32> {
    Some(0o644)
}

#[cfg(unix)]
fn write_with_mode(path: &Path, data: &[u8], mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, data)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn write_with_mode(path: &Path, data: &[u8], _mode: u32) -> std::io::Result<()> {
    std::fs::write(path, data)
}

fn now_ids() -> (String, String) {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = d.as_secs() as i64;
    let nanos = d.subsec_nanos();
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, mo, dd) = civil(days);
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let id_stamp = format!("{y:04}{mo:02}{dd:02}T{h:02}{mi:02}{s:02}.{nanos:09}");
    let mut frac = format!("{nanos:09}");
    while frac.ends_with('0') {
        frac.pop();
    }
    let created = if frac.is_empty() {
        format!("{y:04}-{mo:02}-{dd:02}T{h:02}:{mi:02}:{s:02}Z")
    } else {
        format!("{y:04}-{mo:02}-{dd:02}T{h:02}:{mi:02}:{s:02}.{frac}Z")
    };
    (id_stamp, created)
}

fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn random_suffix() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    );
    format!("{:08x}", h.finish() as u32)
}

/// Staged writes and deletes committed together.
pub struct Transaction<'p> {
    root: PathBuf,
    policy: &'p Policy,
    pub id: String,
    files: HashMap<String, TxFile>,
    order: Vec<String>,
}

impl<'p> Transaction<'p> {
    pub fn new(root: &Path, policy: &'p Policy) -> Self {
        let (stamp, _) = now_ids();
        Transaction {
            root: root.to_path_buf(),
            policy,
            id: format!("{stamp}-{}", random_suffix()),
            files: HashMap::new(),
            order: Vec::new(),
        }
    }

    fn max_file_bytes(&self) -> i64 {
        if self.policy.max_file_bytes > 0 {
            self.policy.max_file_bytes
        } else {
            DEFAULT_MAX_FILE_BYTES
        }
    }

    fn max_batch_files(&self) -> i64 {
        if self.policy.max_batch_files > 0 {
            self.policy.max_batch_files
        } else {
            DEFAULT_MAX_BATCH_FILES
        }
    }

    pub fn count(&self) -> usize {
        self.files.len()
    }

    /// Stages content for rel; expected (a SHA-256) guards against a file
    /// that changed since it was read.
    pub fn stage_write(
        &mut self,
        abs: &Path,
        rel: &str,
        content: &str,
        expected: &str,
    ) -> Result<(), String> {
        let rel = normalize(rel);
        if self.files.contains_key(&rel) {
            return Err(format!("{rel} is already part of this transaction"));
        }
        let (original, existed) = match std::fs::read(abs) {
            Ok(d) => (String::from_utf8_lossy(&d).into_owned(), true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (String::new(), false),
            Err(e) => return Err(format!("reading {rel}: {}", go_io(&e, abs))),
        };
        if !expected.is_empty() && hash_string(&original) != expected {
            return Err(format!(
                "{rel} changed since it was read; refresh and retry"
            ));
        }
        if content.len() as i64 > self.max_file_bytes() {
            return Err(format!(
                "{rel} is larger than the {}-byte limit",
                self.max_file_bytes()
            ));
        }
        let mode = if existed {
            file_mode(abs).unwrap_or(0o644)
        } else {
            0o644
        };
        self.files.insert(
            rel.clone(),
            TxFile {
                path: rel.clone(),
                original,
                new_text: content.to_string(),
                existed,
                delete: false,
                mode,
                expected: expected.to_string(),
            },
        );
        self.order.push(rel);
        Ok(())
    }

    /// The staged new content of rel.
    pub fn staged(&self, rel: &str) -> Option<&str> {
        self.files
            .get(&normalize(rel))
            .filter(|f| !f.delete)
            .map(|f| f.new_text.as_str())
    }

    pub fn restage(&mut self, rel: &str, content: &str) -> Result<(), String> {
        let max = self.max_file_bytes();
        match self.files.get_mut(&normalize(rel)) {
            Some(f) if !f.delete => {
                if content.len() as i64 > max {
                    return Err(format!("{rel} is larger than the {max}-byte limit"));
                }
                f.new_text = content.to_string();
                Ok(())
            }
            _ => Err(format!("{rel} is not staged for writing")),
        }
    }

    pub fn stage_delete(&mut self, abs: &Path, rel: &str, expected: &str) -> Result<(), String> {
        let rel = normalize(rel);
        if self.files.contains_key(&rel) {
            return Err(format!("{rel} is already part of this transaction"));
        }
        let data = std::fs::read(abs).map_err(|e| format!("reading {rel}: {}", go_io(&e, abs)))?;
        let original = String::from_utf8_lossy(&data).into_owned();
        if !expected.is_empty() && hash_string(&original) != expected {
            return Err(format!(
                "{rel} changed since it was read; refresh and retry"
            ));
        }
        let mode = file_mode(abs).unwrap_or(0o644);
        self.files.insert(
            rel.clone(),
            TxFile {
                path: rel.clone(),
                original,
                new_text: String::new(),
                existed: true,
                delete: true,
                mode,
                expected: expected.to_string(),
            },
        );
        self.order.push(rel);
        Ok(())
    }

    /// The unified diff of every staged file.
    pub fn diff(&self) -> String {
        self.order
            .iter()
            .map(|rel| {
                let f = &self.files[rel];
                let new = if f.delete { "" } else { f.new_text.as_str() };
                super::tools::unified_diff(rel, &f.original, new)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Writes every staged file, keeping the originals for undo.
    pub fn commit(&self) -> Result<(), String> {
        if self.files.is_empty() {
            return Err("no changes".into());
        }
        if self.files.len() as i64 > self.max_batch_files() {
            return Err(format!(
                "transaction has {} files; limit is {}",
                self.files.len(),
                self.max_batch_files()
            ));
        }
        let tx_dir = self.root.join(".krate/mcp/transactions").join(&self.id);
        std::fs::create_dir_all(tx_dir.join("stage"))
            .map_err(|e| format!("creating transaction directory: {e}"))?;
        for rel in &self.order {
            let f = &self.files[rel];
            if f.expected.is_empty() {
                continue;
            }
            let abs = self.root.join(rel);
            let current = std::fs::read(&abs)
                .map_err(|e| format!("re-reading {rel} before commit: {}", go_io(&e, &abs)))?;
            if hash_string(&String::from_utf8_lossy(&current)) != f.expected {
                return Err(format!(
                    "{rel} changed since it was read; refresh and retry"
                ));
            }
        }
        for rel in &self.order {
            let f = &self.files[rel];
            if f.existed {
                write_with_mode(
                    &tx_dir.join(format!("backup-{}", hash_string(rel))),
                    f.original.as_bytes(),
                    f.mode,
                )
                .map_err(|e| format!("backing up {rel}: {e}"))?;
            }
            if !f.delete {
                write_with_mode(
                    &tx_dir.join("stage").join(hash_string(rel)),
                    f.new_text.as_bytes(),
                    f.mode,
                )
                .map_err(|e| format!("staging {rel}: {e}"))?;
            }
        }
        let (_, created) = now_ids();
        let meta = TxMeta {
            id: self.id.clone(),
            created,
            undone: false,
            files: self.order.iter().map(|r| self.files[r].clone()).collect(),
        };
        let meta_bytes = serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())?;
        std::fs::write(tx_dir.join("transaction.json"), meta_bytes)
            .map_err(|e| format!("writing transaction metadata: {e}"))?;
        let rollback = |upto: usize| {
            for rel in self.order[..upto].iter().rev() {
                let f = &self.files[rel];
                let abs = self.root.join(rel);
                if f.existed {
                    if let Some(d) = abs.parent() {
                        let _ = std::fs::create_dir_all(d);
                    }
                    let _ = write_with_mode(&abs, f.original.as_bytes(), f.mode);
                } else {
                    let _ = std::fs::remove_file(&abs);
                }
            }
        };
        for (i, rel) in self.order.iter().enumerate() {
            let f = &self.files[rel];
            let abs = self.root.join(rel);
            if f.delete {
                if let Err(e) = std::fs::remove_file(&abs)
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    rollback(i + 1);
                    return Err(format!("deleting {rel}: {e}"));
                }
                continue;
            }
            if let Some(d) = abs.parent()
                && let Err(e) = std::fs::create_dir_all(d)
            {
                rollback(i + 1);
                return Err(format!("creating the directory for {rel}: {e}"));
            }
            let stage = tx_dir.join("stage").join(hash_string(rel));
            let _ = std::fs::remove_file(&abs);
            if let Err(e) = rename_retrying(&stage, &abs) {
                rollback(i + 1);
                return Err(format!("committing {rel}: {e}"));
            }
        }
        Ok(())
    }
}

fn rename_retrying(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        let mut delay = std::time::Duration::from_millis(20);
        for _ in 0..5 {
            match std::fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                    std::thread::sleep(delay);
                    delay *= 2;
                }
                Err(e) => return Err(e),
            }
        }
    }
    std::fs::rename(from, to)
}

/// `<root>/.krate/mcp/transactions`.
pub fn transactions_dir(root: &Path) -> PathBuf {
    root.join(".krate/mcp/transactions")
}

fn latest(root: &Path) -> Result<(TxMeta, PathBuf), String> {
    let rd = std::fs::read_dir(transactions_dir(root)).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "no transactions to undo".to_string()
        } else {
            e.to_string()
        }
    })?;
    let mut dirs: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    dirs.sort();
    dirs.reverse();
    for name in dirs {
        let dir = transactions_dir(root).join(&name);
        let Ok(data) = std::fs::read(dir.join("transaction.json")) else {
            continue;
        };
        let Ok(meta) = serde_json::from_slice::<TxMeta>(&data) else {
            continue;
        };
        if meta.undone {
            continue;
        }
        return Ok((meta, dir));
    }
    Err("no transactions to undo".into())
}

/// Undoes the latest transaction, or the one with id.
pub fn undo(root: &Path, id: &str, force: bool) -> Result<String, String> {
    let (meta, dir) = if id.is_empty() {
        latest(root)?
    } else {
        let base = Path::new(id)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dir = transactions_dir(root).join(base);
        let data = std::fs::read(dir.join("transaction.json"))
            .map_err(|_| format!("transaction not found: {id}"))?;
        let meta: TxMeta = serde_json::from_slice(&data)
            .map_err(|e| format!("invalid transaction metadata: {e}"))?;
        if meta.undone {
            return Err(format!("transaction {id} was already undone"));
        }
        (meta, dir)
    };
    undo_transaction(root, meta, &dir, force)
}

fn undo_transaction(
    root: &Path,
    mut meta: TxMeta,
    dir: &Path,
    force: bool,
) -> Result<String, String> {
    for f in &meta.files {
        let abs = root.join(&f.path);
        let read = std::fs::read(&abs);
        if f.delete {
            if read.is_ok() && !force {
                return Err(format!(
                    "{} was recreated after the transaction; pass force to undo",
                    f.path
                ));
            }
            continue;
        }
        match read {
            Err(e) => {
                if e.kind() == std::io::ErrorKind::NotFound && !force {
                    return Err(format!("{} is missing; pass force to undo", f.path));
                }
            }
            Ok(data) => {
                if !force
                    && hash_string(&String::from_utf8_lossy(&data)) != hash_string(&f.new_text)
                {
                    return Err(format!(
                        "{} changed after the transaction; pass force to undo",
                        f.path
                    ));
                }
            }
        }
    }
    for f in &meta.files {
        let abs = root.join(&f.path);
        if f.existed {
            if let Some(d) = abs.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            write_with_mode(
                &abs,
                f.original.as_bytes(),
                if f.mode == 0 { 0o644 } else { f.mode },
            )
            .map_err(|e| format!("restoring {}: {e}", f.path))?;
        } else {
            let _ = std::fs::remove_file(&abs);
        }
    }
    meta.undone = true;
    if let Ok(data) = serde_json::to_string_pretty(&meta) {
        let _ = std::fs::write(dir.join("transaction.json"), data);
    }
    Ok(meta.id)
}
