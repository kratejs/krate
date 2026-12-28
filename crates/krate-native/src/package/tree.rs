//! The files of a package before they are written: a directory on disk, or an
//! archive. Names have `/` on every system, and the modes are those of Unix.

use std::collections::BTreeMap;
#[cfg(not(unix))]
use std::io::Read as _;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flate2::Compression;
use flate2::write::GzEncoder;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use crate::app::shell::executable;

#[derive(Debug, Clone)]
pub enum Entry {
    Dir,
    /// The content, and whether it is a program.
    Data(Vec<u8>, bool),
    /// A file on disk, and whether it is a program.
    File(PathBuf, bool),
    Link(String),
}

#[derive(Debug, Clone, Default)]
pub struct Tree(BTreeMap<String, Entry>);

/// Whether a file is a program, by its mode or, where files have none, by how it
/// begins.
fn is_program(path: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(std::fs::metadata(path)?.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        let mut head = Vec::new();
        std::fs::File::open(path)?.take(4).read_to_end(&mut head)?;
        let programs: [&[u8]; 5] = [
            b"\x7fELF",
            b"\xcf\xfa\xed\xfe",
            b"\xca\xfe\xba\xbe",
            b"#!",
            b"MZ",
        ];
        Ok(programs.iter().any(|p| head.starts_with(p)))
    }
}

/// When a package was made: `SOURCE_DATE_EPOCH` gives the same bytes each time.
pub fn build_time() -> SystemTime {
    let given = std::env::var("SOURCE_DATE_EPOCH").ok();
    let given = given.and_then(|s| s.parse().ok());
    given.map_or_else(SystemTime::now, |s| UNIX_EPOCH + Duration::from_secs(s))
}

pub fn seconds() -> u64 {
    let since = build_time().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

/// The day of [`build_time`], as `2026-12-23`, and its date for archives.
pub fn day() -> (i64, u32, u32) {
    // Days since 0000-03-01, in years that end in February.
    let days = i64::try_from(seconds() / 86400).unwrap_or(0) + 719_468;
    let era = days / 146_097;
    let of_era = days % 146_097;
    let year = (of_era - of_era / 1460 + of_era / 36524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    (
        year,
        u32::try_from(month).unwrap_or(1),
        u32::try_from(day).unwrap_or(1),
    )
}

impl Tree {
    pub fn put(&mut self, name: &str, entry: Entry) {
        self.0.insert(name.into(), entry);
    }

    pub fn data(&mut self, name: &str, data: impl Into<Vec<u8>>) {
        self.put(name, Entry::Data(data.into(), false));
    }

    pub fn program(&mut self, name: &str, data: impl Into<Vec<u8>>) {
        self.put(name, Entry::Data(data.into(), true));
    }

    pub fn link(&mut self, name: &str, to: &str) {
        self.put(name, Entry::Link(to.into()));
    }

    /// Adds a file or a directory of the disk. A link of the app becomes what it
    /// names, which every system can have.
    pub fn disk(&mut self, name: &str, from: &Path) -> io::Result<()> {
        if from.is_dir() {
            if !name.is_empty() {
                self.put(name, Entry::Dir);
            }
            for entry in std::fs::read_dir(from)? {
                let entry = entry?;
                let file = entry.file_name();
                let file = file.to_str().ok_or_else(|| {
                    io::Error::other(format!("{} is not UTF-8", entry.path().display()))
                })?;
                self.disk(&joined(name, file), &entry.path())?;
            }
            return Ok(());
        }
        let program = is_program(from)?;
        self.put(name, Entry::File(from.into(), program));
        Ok(())
    }

    /// Adds another tree below a directory.
    pub fn graft(&mut self, below: &str, other: &Self) {
        for (name, entry) in &other.0 {
            self.put(&joined(below, name), entry.clone());
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.0.remove(name);
    }

    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.0.get(name)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// All entries in the order of their names, with the directories that they
    /// are in.
    pub fn all(&self) -> BTreeMap<&str, &Entry> {
        let mut all = BTreeMap::new();
        for (name, entry) in &self.0 {
            for (i, _) in name.match_indices('/') {
                all.entry(&name[..i]).or_insert(&Entry::Dir);
            }
            all.insert(name, entry);
        }
        all
    }

    /// The bytes the files take on a disk with blocks of 4 KB, and a block for
    /// each entry.
    pub fn space(&self) -> io::Result<u64> {
        const BLOCK: u64 = 4096;
        self.all().values().try_fold(0, |sum, entry| {
            let len = match entry {
                Entry::Data(data, _) => data.len() as u64,
                Entry::File(from, _) => std::fs::metadata(from)?.len(),
                Entry::Dir | Entry::Link(_) => 0,
            };
            Ok(sum + len.next_multiple_of(BLOCK) + BLOCK)
        })
    }

    /// Writes the files below a directory.
    pub fn write(&self, root: &Path) -> io::Result<()> {
        std::fs::create_dir_all(root)?;
        for (name, entry) in self.all() {
            let to = root.join(name);
            match entry {
                Entry::Dir => std::fs::create_dir_all(&to)?,
                Entry::Link(target) => link(target, &to)?,
                Entry::Data(data, program) => {
                    std::fs::write(&to, data)?;
                    if *program {
                        executable(&to)?;
                    }
                }
                Entry::File(from, program) => {
                    std::fs::copy(from, &to)?;
                    if *program {
                        executable(&to)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// A tar archive, as Debian wants it when `dots` puts `./` before the names.
    pub fn tar(&self, to: impl Write, dots: bool) -> io::Result<()> {
        let mut tar = tar::Builder::new(to);
        let head = |kind, size, mode| {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(kind);
            h.set_size(size);
            h.set_mode(mode);
            h.set_mtime(seconds());
            (h.set_uid(0), h.set_gid(0));
            h
        };
        use tar::EntryType::{Directory, Regular, Symlink};
        let before = if dots { "./" } else { "" };
        if dots {
            tar.append_data(&mut head(Directory, 0, 0o755), "./", io::empty())?;
        }
        for (name, entry) in self.all() {
            let name = format!("{before}{name}");
            let mode = |program: &bool| if *program { 0o755 } else { 0o644 };
            match entry {
                Entry::Dir => {
                    let name = format!("{name}/");
                    tar.append_data(&mut head(Directory, 0, 0o755), name, io::empty())?;
                }
                Entry::Link(target) => {
                    tar.append_link(&mut head(Symlink, 0, 0o777), name, target)?;
                }
                Entry::Data(data, program) => {
                    let mut head = head(Regular, data.len() as u64, mode(program));
                    tar.append_data(&mut head, name, &**data)?;
                }
                Entry::File(from, program) => {
                    let file = std::fs::File::open(from)?;
                    let mut head = head(Regular, file.metadata()?.len(), mode(program));
                    tar.append_data(&mut head, name, file)?;
                }
            }
        }
        tar.finish()
    }

    pub fn tar_gz(&self, to: impl Write, dots: bool) -> io::Result<()> {
        let mut gz = GzEncoder::new(to, Compression::best());
        self.tar(&mut gz, dots)?;
        gz.finish()?.flush()
    }

    /// A zip archive that keeps the modes and the links.
    pub fn zip(&self, to: impl Write + io::Seek) -> io::Result<()> {
        let mut zip = ZipWriter::new(to);
        let (year, month, day) = day();
        let (month, day) = (month.try_into().unwrap_or(1), day.try_into().unwrap_or(1));
        let year = year.try_into().unwrap_or(1980);
        let time = DateTime::from_date_and_time(year, month, day, 0, 0, 0).unwrap_or_default();
        let options = |mode| {
            SimpleFileOptions::default()
                .last_modified_time(time)
                // The modes count, also when Windows writes them.
                .system(zip::System::Unix)
                .unix_permissions(mode)
                .compression_method(CompressionMethod::Deflated)
                .compression_level(Some(9))
        };
        for (name, entry) in self.all() {
            match entry {
                Entry::Dir => zip.add_directory(name, options(0o755))?,
                Entry::Link(target) => zip.add_symlink(name, target, options(0o777))?,
                Entry::Data(_, program) | Entry::File(_, program) => {
                    zip.start_file(name, options(if *program { 0o755 } else { 0o644 }))?;
                    zip.write_all(&entry.read()?)?;
                }
            }
        }
        zip.finish()?.flush()
    }
}

impl Entry {
    /// The content of a file.
    pub fn read(&self) -> io::Result<Vec<u8>> {
        match self {
            Self::Dir | Self::Link(_) => Ok(Vec::new()),
            Self::Data(data, _) => Ok(data.clone()),
            Self::File(from, _) => std::fs::read(from),
        }
    }
}

fn joined(below: &str, name: &str) -> String {
    match (below, name) {
        ("", name) => name.into(),
        (below, "") => below.into(),
        (below, name) => format!("{below}/{name}"),
    }
}

#[cfg(unix)]
fn link(target: &str, to: &Path) -> io::Result<()> {
    match std::fs::remove_file(to) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::os::unix::fs::symlink(target, to)
}

/// Windows lets few people make links. The directory is then only the input of
/// tools that run on other systems.
#[cfg(not(unix))]
fn link(target: &str, to: &Path) -> io::Result<()> {
    std::fs::write(to, target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> Tree {
        let mut t = Tree::default();
        t.data("usr/share/a.txt", "text");
        t.program("usr/lib/app/app", "#!/bin/sh\n");
        t.link("usr/bin/app", "../lib/app/app");
        t
    }

    #[test]
    fn directories_come_before_what_is_in_them() {
        let tree = tree();
        let names: Vec<&str> = tree.all().into_keys().collect();
        let want = [
            "usr",
            "usr/bin",
            "usr/bin/app",
            "usr/lib",
            "usr/lib/app",
            "usr/lib/app/app",
            "usr/share",
            "usr/share/a.txt",
        ];
        assert_eq!(names, want);
    }

    #[test]
    fn archives_keep_modes_and_links() {
        let mut out = Vec::new();
        tree().tar(&mut out, true).expect("a tar");
        let mut tar = tar::Archive::new(&*out);
        let entries = tar.entries().expect("entries").map(|e| {
            let e = e.expect("an entry");
            let h = e.header();
            let link = h
                .link_name()
                .expect("a name")
                .map(|p| p.display().to_string());
            let name = e.path().expect("a path").display().to_string();
            (name, h.mode().expect("a mode"), link)
        });
        let entries: Vec<_> = entries.collect();
        assert_eq!(entries[0].1, 0o755);
        assert!(
            entries
                .iter()
                .any(|(n, m, _)| n.ends_with("lib/app/app") && *m == 0o755)
        );
        assert!(
            entries
                .iter()
                .any(|(n, m, _)| n.ends_with("a.txt") && *m == 0o644)
        );
        let link = entries.iter().find(|(.., l)| l.is_some()).expect("a link");
        assert_eq!(link.2.as_deref(), Some("../lib/app/app"));

        let mut out = io::Cursor::new(Vec::new());
        tree().zip(&mut out).expect("a zip");
        let mut zip = zip::ZipArchive::new(out).expect("a zip");
        let f = zip.by_name("usr/lib/app/app").expect("there");
        assert_eq!(f.unix_mode().map(|m| m & 0o777), Some(0o755));
        drop(f);
        assert!(zip.by_name("usr/bin/app").expect("there").is_symlink());
    }

    #[test]
    fn a_tree_goes_to_disk_and_back() {
        let dir = tempfile::tempdir().expect("a directory");
        tree().write(dir.path()).expect("written");
        let mut back = Tree::default();
        back.disk("x", dir.path()).expect("read");
        assert!(matches!(
            back.get("x/usr/lib/app/app"),
            Some(Entry::File(_, true))
        ));
        assert!(matches!(
            back.get("x/usr/share/a.txt"),
            Some(Entry::File(_, false))
        ));
        assert_eq!(
            back.get("x/usr/share/a.txt")
                .map(|e| e.read().expect("read")),
            Some(b"text".to_vec())
        );
    }
}
