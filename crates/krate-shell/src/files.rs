//! The files of an app: a directory, or an archive inside the program.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use krate_native_embed::{Archive, sha256};

use crate::scheme::{Asset, Assets};
use crate::sdk::dirs::{ensure_private, ensure_unswappable};

#[derive(Debug, Clone)]
pub enum AppFiles {
    Dir(PathBuf),
    /// What engines and other programs need stays beside the program, in the
    /// directory here.
    Packed(Archive, PathBuf),
}

impl AppFiles {
    /// The app inside the running program, when it has one.
    pub fn own() -> Option<Result<Self, String>> {
        let open = || {
            let program = std::env::current_exe()?;
            let program = krate_diag::paths::canonicalize(&program).unwrap_or(program);
            let dir = program.parent().unwrap_or(Path::new("."));
            // In a bundle of macOS only code is beside the program.
            Ok::<_, io::Error>(match dir.parent() {
                Some(contents) if dir.ends_with("Contents/MacOS") => contents.join("Resources"),
                _ => dir.to_owned(),
            })
        };
        let found = Archive::own()?.and_then(|a| Ok(Self::Packed(a, open()?)));
        Some(found.map_err(|e| format!("the app in this program is damaged: {e}")))
    }

    /// The directory that the names of programs and extensions start from.
    pub fn dir(&self) -> &Path {
        match self {
            Self::Dir(dir) | Self::Packed(_, dir) => dir,
        }
    }

    pub fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        match self {
            Self::Dir(dir) => std::fs::read(dir.join(name)),
            Self::Packed(archive, _) => archive.read(name),
        }
    }

    /// Whether there is a directory with files.
    pub fn has_dir(&self, name: &str) -> bool {
        match self {
            Self::Dir(dir) => dir.join(name).is_dir(),
            Self::Packed(archive, _) => {
                let below = |n: &str| n.strip_prefix(name).is_some_and(|r| r.starts_with('/'));
                archive.names().any(below)
            }
        }
    }

    /// The files of the built UI.
    pub fn assets(&self, name: &str) -> Arc<dyn Assets> {
        match self {
            Self::Dir(dir) => Arc::new(crate::scheme::DirAssets::new(dir.join(name))),
            Self::Packed(archive, _) => Arc::new(PackedAssets {
                archive: archive.clone(),
                below: format!("{name}/"),
            }),
        }
    }

    /// The library that `logic.json`, given as `logic`, names. A library is
    /// loaded from a file, so one in the archive is written where only this
    /// user can, and its hash is given for the check before it is loaded.
    pub fn logic_library(
        &self,
        logic: &str,
        cache: impl FnOnce() -> Option<PathBuf>,
    ) -> Option<Result<(PathBuf, Option<String>), String>> {
        let logic: serde_json::Value = serde_json::from_str(logic).ok()?;
        let name = logic["library"].as_str()?;
        if Path::new(name).file_name() != Some(name.as_ref()) {
            return None;
        }
        let name = format!("logic/{name}");
        let Self::Packed(archive, _) = self else {
            return Some(Ok((self.dir().join(name), None)));
        };
        if !archive.has(&name) {
            // It is a file beside the program.
            return Some(Ok((self.dir().join(name), None)));
        }
        let cache = cache()?;
        Some(
            archive
                .read(&name)
                .map_err(|e| e.to_string())
                .and_then(|data| {
                    let hash = sha256(&data);
                    let path = self.program(&name, &hash, &cache)?;
                    Ok((path, Some(hash)))
                }),
        )
    }

    /// A program of the app as a file that the system can run. One in the archive
    /// is written into a directory of the user, under the hash that the manifest
    /// has of it, and what is there is checked before each use.
    pub fn program(&self, name: &str, hash: &str, cache: &Path) -> Result<PathBuf, String> {
        let archive = match self {
            Self::Packed(archive, _) if archive.has(name) => archive,
            _ => return Ok(self.dir().join(name)),
        };
        let file = name.rsplit('/').next().unwrap_or(name);
        let all = cache.join("programs");
        let failed = |e: io::Error| format!("unpacking {file}: {e}");
        let short = hash
            .get(..16)
            .ok_or("app.json has no hash of its program")?;
        let dir = all.join(short);
        let path = dir.join(file);
        // Before what is there is trusted: nobody else may be able to put
        // another file in its place after the check.
        for dir in [cache, &all, &dir] {
            ensure_private(&dir.to_path_buf()).map_err(failed)?;
        }
        ensure_unswappable(&dir).map_err(failed)?;
        // A link would let what it names change after the check.
        let plain = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file());
        if plain && std::fs::read(&path).is_ok_and(|data| sha256(&data) == hash) {
            return Ok(path);
        }
        let data = archive.read(name).map_err(failed)?;
        if sha256(&data) != hash {
            return Err(format!("{file} in this program is damaged"));
        }
        let write = || {
            let mut new = tempfile::NamedTempFile::new_in(&dir)?;
            io::Write::write_all(&mut new, &data)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let run = std::fs::Permissions::from_mode(0o700);
                new.as_file().set_permissions(run)?;
            }
            // Closed first: a program that is open for writing does not start.
            new.into_temp_path().persist(&path).map_err(|e| e.error)
        };
        write().map_err(failed)?;
        forget_others(&all, short);
        Ok(path)
    }
}

/// Removes the programs of other versions. One that still runs may stay.
fn forget_others(all: &Path, keep: &str) {
    for entry in std::fs::read_dir(all).into_iter().flatten().flatten() {
        if entry.file_name() != keep {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

struct PackedAssets {
    archive: Archive,
    below: String,
}

impl Assets for PackedAssets {
    fn open(&self, name: &str) -> Option<Asset> {
        let (len, reader) = self.archive.open(&format!("{}{name}", self.below))?;
        Some(Asset { len, reader })
    }
}
