//! Unpacking updates. An entry never gets out of the target directory: not by
//! its name, not by a link, and not through links that are each harmless.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use flate2::read::GzDecoder;
use tar::EntryType;

use crate::{Error, Result};

/// What one archive may unpack to.
pub(crate) const MAX_SIZE: u64 = 8 << 30;
const MAX_LINK: u64 = 4096;

/// The files under one directory, which nothing written here leaves.
pub(crate) struct Tree {
    root: PathBuf,
    total: u64,
}

fn bad(name: &str, why: &str) -> Error {
    Error::failed(format!("the entry {name:?} of the update {why}"))
}

/// The parts of a name with slashes, without empty ones and dots.
fn parts(name: &str) -> Result<Vec<&str>> {
    if name.contains('\0') {
        return Err(bad(name, "has no valid name"));
    }
    let mut out = Vec::new();
    for part in name.split(['/', '\\']) {
        match part {
            "" | "." => continue,
            ".." => return Err(bad(name, "leaves the directory")),
            // A drive or a stream of a file there.
            part if cfg!(windows) && part.contains(':') => {
                return Err(bad(name, "has no valid name"));
            }
            part => out.push(part),
        }
    }
    Ok(out)
}

/// Whether a link in the entry `name` stays inside.
fn stays_inside(name: &[&str], target: &str) -> bool {
    let target = target.replace('\\', "/");
    if target.is_empty() || target.starts_with('/') || target.contains([':', '\0']) {
        return false;
    }
    let mut depth = name.len().saturating_sub(1);
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => match depth.checked_sub(1) {
                Some(up) => depth = up,
                None => return false,
            },
            _ => depth += 1,
        }
    }
    true
}

pub(crate) fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o777))?;
    }
    let _ = (path, mode);
    Ok(())
}

fn link(target: &str, at: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, at);
    #[cfg(windows)]
    return std::os::windows::fs::symlink_file(target, at);
}

impl Tree {
    /// `root` is made when it is not there.
    pub fn new(root: PathBuf) -> Result<Self> {
        fs::create_dir_all(&root).map_err(Error::at(root.display()))?;
        Ok(Self { root, total: 0 })
    }

    /// The place of an entry. Nothing on the way there may be a link, and with
    /// `last` not the place itself.
    pub fn place(&self, name: &str, last: bool) -> Result<PathBuf> {
        let parts = parts(name)?;
        let mut path = self.root.clone();
        for (n, part) in parts.iter().enumerate() {
            path.push(part);
            if n + 1 == parts.len() && !last {
                break;
            }
            match fs::symlink_metadata(&path) {
                Ok(m) if m.file_type().is_symlink() => {
                    return Err(bad(name, "goes through a link"));
                }
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return Err(Error::failed(format!("{}: {e}", path.display())));
                }
                _ => {}
            }
        }
        Ok(path)
    }

    pub fn directory(&self, name: &str, mode: u32) -> Result<()> {
        let path = self.place(name, true)?;
        fs::create_dir_all(&path).map_err(Error::at(path.display()))?;
        if path == self.root {
            return Ok(());
        }
        // The owner has to put files there.
        set_mode(&path, mode | 0o700).map_err(Error::at(path.display()))
    }

    /// The place of a file, in a directory that is there.
    pub fn file_place(&self, name: &str) -> Result<PathBuf> {
        let path = self.place(name, true)?;
        if path == self.root {
            return Err(bad(name, "has no name"));
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(Error::at(parent.display()))?;
        }
        Ok(path)
    }

    /// Counts what is written, against files that grow without end.
    pub fn grow(&mut self, size: u64) -> Result<()> {
        self.total = self.total.saturating_add(size);
        if self.total > MAX_SIZE {
            return Err(Error::failed("the update unpacks to too much"));
        }
        Ok(())
    }

    pub fn file(&mut self, name: &str, mode: u32, from: impl Read) -> Result<()> {
        let path = self.file_place(name)?;
        let left = MAX_SIZE - self.total;
        let written = File::create(&path)
            .and_then(|mut file| io::copy(&mut from.take(left + 1), &mut file))
            .map_err(Error::at(format!("unpacking {name}")))?;
        self.grow(written)?;
        set_mode(&path, mode).map_err(Error::at(path.display()))
    }

    pub fn link(&self, name: &str, target: &str) -> Result<()> {
        let parts = parts(name)?;
        if parts.is_empty() || !stays_inside(&parts, target) {
            return Err(bad(name, "is a link that leaves the directory"));
        }
        let path = self.place(name, false)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(Error::at(parent.display()))?;
        }
        link(target, &path).map_err(Error::at(path.display()))
    }
}

#[derive(Clone, Copy)]
enum Format {
    Zip,
    TarGz,
}

fn format(file: &Path) -> Option<Format> {
    let name = file.file_name()?.to_str()?.to_ascii_lowercase();
    if name.ends_with(".zip") {
        Some(Format::Zip)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        Some(Format::TarGz)
    } else {
        None
    }
}

/// By its name, as a feed calls it.
pub fn is_archive(file: &Path) -> bool {
    format(file).is_some()
}

/// Unpacks a `.zip` or `.tar.gz` file.
pub fn extract(file: &Path, to: &Path) -> Result<()> {
    let name = file.display().to_string();
    let Some(format) = format(file) else {
        return Err(Error::failed(format!("{name} is no .zip or .tar.gz file")));
    };
    let opened = File::open(file).map_err(Error::at(&name))?;
    let tree = Tree::new(to.to_owned())?;
    match format {
        Format::Zip => unzip(opened, tree),
        Format::TarGz => untar(opened, tree),
    }
}

fn unzip(file: File, mut tree: Tree) -> Result<()> {
    let damaged = |e: zip::result::ZipError| Error::failed(format!("the update is damaged: {e}"));
    let mut zip = zip::ZipArchive::new(io::BufReader::new(file)).map_err(damaged)?;
    for n in 0..zip.len() {
        let mut entry = zip.by_index(n).map_err(damaged)?;
        let name = entry.name().map_err(damaged)?.into_owned();
        // A zip of Windows says nothing about modes.
        let mode = entry.unix_mode();
        const KIND: u32 = 0o170_000;
        match mode.map_or(0, |m| m & KIND) {
            _ if entry.is_dir() => tree.directory(&name, mode.unwrap_or(0o755))?,
            0o120_000 => {
                let mut target = String::new();
                let read = (&mut entry).take(MAX_LINK).read_to_string(&mut target);
                read.map_err(Error::at(&name))?;
                tree.link(&name, &target)?;
            }
            0 | 0o100_000 => tree.file(&name, mode.unwrap_or(0o644), &mut entry)?,
            _ => return Err(bad(&name, "is a special file")),
        }
    }
    Ok(())
}

fn untar(file: File, mut tree: Tree) -> Result<()> {
    let damaged = |e: io::Error| Error::failed(format!("the update is damaged: {e}"));
    let mut tar = tar::Archive::new(GzDecoder::new(io::BufReader::new(file)));
    for entry in tar.entries().map_err(damaged)? {
        let mut entry = entry.map_err(damaged)?;
        let text = |bytes: &[u8]| {
            let text = std::str::from_utf8(bytes).map(str::to_owned);
            text.map_err(|_| Error::failed("an entry of the update has a name that is no text"))
        };
        let name = text(&entry.path_bytes())?;
        let mode = entry.header().mode().map_err(damaged)?;
        match entry.header().entry_type() {
            EntryType::Directory => tree.directory(&name, mode)?,
            EntryType::Regular => tree.file(&name, mode, &mut entry)?,
            EntryType::Symlink => {
                let target = entry.link_name_bytes().unwrap_or_default();
                tree.link(&name, &text(&target)?)?;
            }
            EntryType::XGlobalHeader | EntryType::XHeader => {}
            _ => return Err(bad(&name, "is a special file")),
        }
    }
    Ok(())
}

/// Whether a name is that of one file, in its directory.
pub(crate) fn is_plain_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(Component::Normal(p)) if p == name) && parts.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_followed_on_paper() {
        for (name, target, inside) in [
            ("a", "b", true),
            ("a/b", "../c", true),
            ("a/b", "../../c", false),
            ("a/b", "x/../../c", true),
            ("a", "..", false),
            ("a/b", "..", true),
            ("a", "/etc/passwd", false),
            ("a", "\\x", false),
            ("a", "C:x", false),
            ("a", "", false),
        ] {
            let parts: Vec<_> = name.split('/').collect();
            assert_eq!(stays_inside(&parts, target), inside, "{name} to {target}");
        }
    }

    #[test]
    fn names_of_one_file() {
        assert!(is_plain_name("app") && is_plain_name(".krate"));
        for bad in ["", ".", "..", "a/b", "/a", "a/", "../a"] {
            assert!(!is_plain_name(bad), "{bad}");
        }
    }
}
