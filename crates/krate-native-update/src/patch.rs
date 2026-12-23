//! Files that turn an installed version into the next one.
//!
//! `KRPATCH1`, the length of the manifest in four bytes, the manifest as JSON,
//! and the data. The manifest has every entry of the new version. A file stays
//! the `same`, is a `diff` of the installed one or is `add`ed as it is. Each
//! has the hash of what it has to become and of what it is made from, so a
//! patch works on exactly the version it was made for. The signature of the
//! whole file is checked before anything of it is read.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use flate2::read::DeflateDecoder;
use serde::{Deserialize, Serialize};

use crate::archive::{MAX_SIZE, Tree, extract, set_mode};
use crate::diff::{deflate, diff};
use crate::install::{Place, find_bundle, unwrap_tree};
use crate::sign::digest;
use crate::{Error, Result};

pub const MAGIC: &[u8; 8] = b"KRPATCH1";
const MAX_MANIFEST: u32 = 64 << 20;
const MAX_ENTRIES: usize = 500_000;
/// The installed file a difference is applied to is in memory as a whole, and
/// so is the new one.
const MAX_BASE: u64 = 256 << 20;
const MAX_FILE: u64 = 1 << 30;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Manifest {
    pub v: u32,
    pub kind: String,
    pub from: String,
    pub to: String,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    #[serde(rename = "p")]
    pub path: String,
    /// `f` for a file, `d` for a directory, `l` for a link.
    #[serde(rename = "t")]
    pub kind: String,
    #[serde(rename = "m")]
    pub mode: u32,
    #[serde(rename = "n")]
    pub size: u64,
    /// The SHA-512 of what the file has to be, in hex.
    #[serde(rename = "h")]
    pub hash: String,
    /// `same`, `diff` or `add`.
    #[serde(rename = "o")]
    pub op: String,
    /// The hash of the installed file.
    #[serde(rename = "b")]
    pub base: String,
    /// The name of the installed file, when it has another one.
    #[serde(rename = "f")]
    pub from: String,
    #[serde(rename = "l")]
    pub link: String,
    #[serde(rename = "off")]
    pub offset: u64,
    #[serde(rename = "len")]
    pub length: u64,
}

struct Patch {
    file: File,
    manifest: Manifest,
    data: u64,
    length: u64,
}

impl Patch {
    fn open(path: &Path) -> Result<Self> {
        let damaged = |_| Error::failed("the patch is damaged");
        let mut file = File::open(path).map_err(Error::at(path.display()))?;
        let mut head = [0; 12];
        file.read_exact(&mut head).map_err(damaged)?;
        let (magic, size) = head.split_at(8);
        let size = u32::from_be_bytes([size[0], size[1], size[2], size[3]]);
        if magic != MAGIC || size == 0 || size > MAX_MANIFEST {
            return Err(Error::failed("the file is no patch"));
        }
        let mut json = vec![0; size as usize];
        file.read_exact(&mut json).map_err(damaged)?;
        let manifest: Manifest = serde_json::from_slice(&json)
            .map_err(|e| Error::failed(format!("the manifest of the patch: {e}")))?;
        if manifest.v != 1 || manifest.entries.len() > MAX_ENTRIES {
            return Err(Error::failed(
                "the patch has a format this app does not know",
            ));
        }
        let data = 12 + u64::from(size);
        let length = file.metadata().map_err(Error::at(path.display()))?.len();
        Ok(Self {
            file,
            manifest,
            data,
            length: length.saturating_sub(data),
        })
    }

    fn blob(&mut self, e: &Entry) -> Result<Vec<u8>> {
        let inside = e.offset.checked_add(e.length);
        if inside.is_none_or(|end| end > self.length) {
            return Err(Error::failed("its data is not in the patch"));
        }
        let size = usize::try_from(e.length).map_err(Error::failed)?;
        let mut blob = vec![0; size];
        self.file
            .seek(SeekFrom::Start(self.data + e.offset))
            .and_then(|_| self.file.read_exact(&mut blob))
            .map_err(Error::at("reading the patch"))?;
        Ok(blob)
    }

    /// Makes one file of the new version.
    fn file(&mut self, e: &Entry, base: &Path, to: &Path) -> Result<()> {
        let missing = Error::at("the installed file");
        match &*e.op {
            "same" => {
                if e.base != e.hash {
                    return Err(Error::failed("it says two things about its content"));
                }
                let base = open_plain(base).map_err(missing)?;
                write_checked(e, base, to)
            }
            "add" => {
                let blob = self.blob(e)?;
                write_checked(e, &*inflate(&blob, e.size)?, to)
            }
            "diff" => {
                if e.size > MAX_FILE {
                    return Err(Error::failed("it is too large for a patch"));
                }
                let base = open_plain(base).map_err(missing)?;
                let mut old = Vec::new();
                let read = base.take(MAX_BASE + 1).read_to_end(&mut old);
                read.map_err(Error::at("the installed file"))?;
                let hash = digest(&*old).map_err(Error::failed)?.0;
                if old.len() as u64 > MAX_BASE || hash != e.base {
                    let why = "the installed file is not the one the patch was made for";
                    return Err(Error::failed(why));
                }
                let blob = self.blob(e)?;
                write_checked(e, &*apply_diff(&old, &blob, e.size)?, to)
            }
            other => Err(Error::failed(format!("the patch has no way {other:?}"))),
        }
    }
}

/// Opens a file that is no link and nothing special.
fn open_plain(path: &Path) -> std::io::Result<File> {
    if fs::symlink_metadata(path)?.is_file() {
        File::open(path)
    } else {
        Err(std::io::Error::other("is no regular file"))
    }
}

/// Writes a file and looks whether it became what it should.
fn write_checked(e: &Entry, from: impl Read, to: &Path) -> Result<()> {
    struct Tee<R>(R, File);
    impl<R: Read> Read for Tee<R> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buffer)?;
            self.1.write_all(&buffer[..n])?;
            Ok(n)
        }
    }
    let at = || Error::at(to.display().to_string());
    let file = File::create(to).map_err(at())?;
    let (hash, size) = digest(Tee(from.take(e.size + 1), file)).map_err(at())?;
    if size != e.size || hash != e.hash {
        return Err(Error::failed("it did not become what the patch promises"));
    }
    set_mode(to, e.mode).map_err(at())
}

fn inflate(blob: &[u8], limit: u64) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let read = DeflateDecoder::new(blob)
        .take(limit + 1)
        .read_to_end(&mut out);
    read.map_err(Error::at("the data of the patch"))?;
    if out.len() as u64 > limit {
        return Err(Error::failed("its data is larger than it says"));
    }
    Ok(out)
}

/// The numbers of Go's `encoding/binary`: seven bits in each byte, the lowest
/// first.
fn number(from: &mut &[u8]) -> Option<u64> {
    let mut out = 0u64;
    for n in 0..10 {
        let (byte, rest) = from.split_first()?;
        *from = rest;
        let bits = u64::from(byte & 0x7f);
        out |= bits.checked_shl(7 * n).filter(|v| v >> (7 * n) == bits)?;
        if byte & 0x80 == 0 {
            return Some(out);
        }
    }
    None
}

fn signed(from: &mut &[u8]) -> Option<i64> {
    let n = number(from)?;
    Some((n >> 1).cast_signed() ^ -(n & 1).cast_signed())
}

fn cut<'a>(from: &mut &'a [u8], size: u64) -> Option<&'a [u8]> {
    let (part, rest) = from.split_at_checked(usize::try_from(size).ok()?)?;
    *from = rest;
    Some(part)
}

/// The difference of bsdiff: three streams, of which the first says how much
/// to take of the others and where to go on in the old file.
pub(crate) fn apply_diff(old: &[u8], blob: &[u8], size: u64) -> Result<Vec<u8>> {
    let raw = inflate(blob, size.saturating_mul(4) + (1 << 20))?;
    let patched = || -> Option<Vec<u8>> {
        let mut raw = &*raw;
        let (a, b, c) = (number(&mut raw)?, number(&mut raw)?, number(&mut raw)?);
        let (mut control, mut diff, mut extra) =
            (cut(&mut raw, a)?, cut(&mut raw, b)?, cut(&mut raw, c)?);
        if !raw.is_empty() {
            return None;
        }
        let size = usize::try_from(size).ok()?;
        let mut out = Vec::new();
        let mut at = 0i64;
        while out.len() < size {
            let added = u64::try_from(signed(&mut control)?).ok()?;
            let copied = u64::try_from(signed(&mut control)?).ok()?;
            let jump = signed(&mut control)?;
            for byte in cut(&mut diff, added)? {
                let from = usize::try_from(at).ok().and_then(|at| old.get(at));
                out.push(byte.wrapping_add(from.copied().unwrap_or(0)));
                at = at.checked_add(1)?;
            }
            out.extend_from_slice(cut(&mut extra, copied)?);
            at = at.checked_add(jump)?;
            // One that adds nothing would never end.
            if out.len() > size || (added == 0 && copied == 0 && control.is_empty()) {
                return None;
            }
        }
        Some(out)
    };
    patched().ok_or_else(|| Error::failed("the difference is damaged"))
}

/// Whether a path of a manifest is written in the one way there is.
fn is_clean(path: &str) -> bool {
    let odd = |part: &str| ["", ".", ".."].contains(&part);
    !path.contains(['\\', '\0']) && !path.split('/').any(odd)
}

/// Makes the files of the new version in `stage`, from the patch and the
/// installed files.
pub fn build(patch: &Path, place: &Place, stage: &Path, from: &str, to: &str) -> Result<()> {
    let mut patch = Patch::open(patch)?;
    let manifest = std::mem::take(&mut patch.manifest);
    if manifest.kind != place.kind() {
        return Err(Error::failed(format!(
            "the patch is for a {}, and this is a {}",
            manifest.kind,
            place.kind()
        )));
    }
    if (&*manifest.from, &*manifest.to) != (from, to) {
        return Err(Error::failed(format!(
            "the patch goes from {} to {}, not from {from} to {to}",
            manifest.from, manifest.to
        )));
    }
    let name = place.target().file_name().unwrap_or_default();
    let base = place.target();
    let root: PathBuf = match place {
        Place::Tree { .. } => stage.to_owned(),
        Place::Bundle(_) => stage.join(name),
        Place::File(_) => {
            let [entry] = &*manifest.entries else {
                return Err(Error::failed("a patch of one file must have just that"));
            };
            if !entry.path.is_empty() || entry.kind != "f" {
                return Err(Error::failed("a patch of one file must have just that"));
            }
            fs::create_dir_all(stage).map_err(Error::at(stage.display()))?;
            return patch.file(entry, base, &stage.join(name));
        }
    };
    let mut tree = Tree::new(root)?;
    let mut seen = HashSet::new();
    for e in &manifest.entries {
        if !is_clean(&e.path) || !seen.insert(&*e.path) {
            let why = format!("the patch has an entry {:?} that is no clean path", e.path);
            return Err(Error::Failed(why));
        }
        match &*e.kind {
            "d" => tree.directory(&e.path, e.mode)?,
            "l" => tree.link(&e.path, &e.link)?,
            "f" => {
                tree.grow(e.size.min(MAX_SIZE + 1))?;
                let to = tree.file_place(&e.path)?;
                let from = if e.from.is_empty() { &e.path } else { &e.from };
                if !is_clean(from) {
                    let why = format!("the patch makes {:?} from {from:?}", e.path);
                    return Err(Error::Failed(why));
                }
                let made = patch.file(e, &base.join(from), &to);
                made.map_err(|why| Error::failed(format!("{}: {why}", e.path)))?;
            }
            other => {
                let why = format!("the patch has an entry of the unknown kind {other:?}");
                return Err(Error::Failed(why));
            }
        }
    }
    Ok(())
}

/// What a patch replaces, in the files that people download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind<'a> {
    /// The directory of a program with this name.
    Tree(&'a str),
    Bundle,
    /// One file, such as an AppImage.
    File,
}

impl Kind<'_> {
    fn name(self) -> &'static str {
        match self {
            Self::Tree(_) => "tree",
            Self::Bundle => "bundle",
            Self::File => "file",
        }
    }

    /// The files of a version, unpacked into `work`.
    fn root(self, file: &Path, work: &Path) -> Result<PathBuf> {
        if self != Self::File {
            extract(file, work)?;
        }
        Ok(match self {
            Self::Tree(program) => {
                let root = unwrap_tree(work, program)?.0;
                if !root.join(program).is_file() {
                    let name = file.display();
                    return Err(Error::failed(format!("{name} does not have {program}")));
                }
                root
            }
            Self::Bundle => find_bundle(work, None)?,
            Self::File => file.to_owned(),
        })
    }
}

/// A file, a directory or a link of a version.
struct Found {
    entry: Entry,
    at: PathBuf,
}

#[cfg(not(unix))]
fn is_program(at: &Path) -> std::io::Result<bool> {
    let mut head = Vec::new();
    File::open(at)?.take(4).read_to_end(&mut head)?;
    let begins: [&[u8]; 4] = [b"\x7fELF", b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"#!"];
    Ok(begins.iter().any(|b| head.starts_with(b)))
}

/// Lists what is in a directory, or the one file that `root` is.
fn list(root: &Path) -> Result<Vec<Found>> {
    fn walk(at: &Path, path: &str, out: &mut Vec<Found>) -> Result<()> {
        let bad = |e| Error::at(at.display())(e);
        let meta = fs::symlink_metadata(at).map_err(bad)?;
        #[cfg(unix)]
        let mode = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o777;
        // Windows has no modes, and an app for another system needs them.
        #[cfg(not(unix))]
        let mode = if meta.is_dir() || is_program(at).map_err(bad)? {
            0o755
        } else {
            0o644
        };
        let mut entry = Entry {
            path: path.into(),
            mode,
            ..Entry::default()
        };
        if meta.is_dir() {
            let mut names = Vec::new();
            for e in fs::read_dir(at).map_err(bad)? {
                names.push(e.map_err(bad)?.file_name());
            }
            names.sort_unstable();
            if !path.is_empty() {
                entry.kind = "d".into();
                let at = at.to_owned();
                out.push(Found { entry, at });
            }
            for name in names {
                let name = name.to_str().ok_or_else(|| {
                    Error::failed(format!("{} has a name that is not UTF-8", at.display()))
                })?;
                let below = match path {
                    "" => name.to_owned(),
                    path => format!("{path}/{name}"),
                };
                walk(&at.join(name), &below, out)?;
            }
            return Ok(());
        }
        if meta.is_symlink() {
            entry.kind = "l".into();
            let to = fs::read_link(at).map_err(bad)?;
            entry.link = to.to_string_lossy().replace('\\', "/");
        } else {
            entry.kind = "f".into();
            let file = File::open(at).map_err(bad)?;
            (entry.hash, entry.size) = digest(file).map_err(bad)?;
        }
        let at = at.to_owned();
        out.push(Found { entry, at });
        Ok(())
    }
    let mut out = Vec::new();
    walk(root, "", &mut out)?;
    Ok(out)
}

/// Makes the patch between the files of two versions. Files with the same
/// content are only named, also when their names have changed; of the others the
/// smaller one of the difference and the file is stored.
pub fn make(old: &Path, new: &Path, kind: Kind<'_>, from: &str, to: &str) -> Result<Vec<u8>> {
    let work = TempDir::new()?;
    let old = list(&kind.root(old, &work.0.join("old"))?)?;
    let new = list(&kind.root(new, &work.0.join("new"))?)?;
    let files = || old.iter().filter(|f| f.entry.kind == "f");
    let named: HashMap<&str, &Found> = files().map(|f| (&*f.entry.path, f)).collect();
    let mut same: HashMap<&str, &Found> = HashMap::new();
    for f in files().filter(|f| f.entry.size > 0) {
        same.entry(&f.entry.hash).or_insert(f);
    }
    let mut data = Vec::new();
    let mut entries = Vec::new();
    for Found { mut entry, at } in new {
        if entry.kind != "f" {
            entries.push(entry);
            continue;
        }
        let before = named.get(&*entry.path).copied();
        let equal = before.filter(|b| b.entry.hash == entry.hash);
        if let Some(found) = equal.or_else(|| same.get(&*entry.hash).copied()) {
            entry.op = "same".into();
            entry.base.clone_from(&entry.hash);
            if found.entry.path != entry.path {
                entry.from.clone_from(&found.entry.path);
            }
            entries.push(entry);
            continue;
        }
        if entry.size > MAX_FILE {
            let why = format!("{} is too large for a patch", entry.path);
            return Err(Error::Failed(why));
        }
        let bytes = fs::read(&at).map_err(Error::at(at.display()))?;
        let mut blob = deflate(&bytes).map_err(Error::at("compressing"))?;
        entry.op = "add".into();
        if let Some(b) = before.filter(|b| b.entry.size <= MAX_BASE && entry.size > 0) {
            let base = fs::read(&b.at).map_err(Error::at(b.at.display()))?;
            let smaller = diff(&base, &bytes).map_err(Error::at("compressing"))?;
            if smaller.len() < blob.len() {
                blob = smaller;
                entry.op = "diff".into();
                entry.base.clone_from(&b.entry.hash);
            }
        }
        entry.offset = data.len() as u64;
        entry.length = blob.len() as u64;
        data.extend(blob);
        entries.push(entry);
    }
    let manifest = Manifest {
        v: 1,
        kind: kind.name().into(),
        from: from.into(),
        to: to.into(),
        entries,
    };
    let json = serde_json::to_vec(&manifest).map_err(Error::failed)?;
    let size = u32::try_from(json.len())
        .ok()
        .filter(|n| *n <= MAX_MANIFEST);
    let size = size.ok_or_else(|| Error::failed("the app has too many files for a patch"))?;
    Ok([MAGIC, &size.to_be_bytes()[..], &json, &data].concat())
}

/// A directory of its own for unpacked files, which goes away with this.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self> {
        let mut name = [0; 8];
        getrandom::fill(&mut name).map_err(Error::failed)?;
        let path = std::env::temp_dir().join(format!("krate-patch-{}", crate::sign::hex(&name)));
        fs::create_dir(&path).map_err(Error::at(path.display()))?;
        Ok(Self(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut n: u64) -> Vec<u8> {
        let mut out = Vec::new();
        while n > 0x7f {
            out.push(n as u8 | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
        out
    }

    fn zigzag(n: i64) -> Vec<u8> {
        varint(((n << 1) ^ (n >> 63)).cast_unsigned())
    }

    fn blob(control: &[i64], diff: &[u8], extra: &[u8]) -> Vec<u8> {
        let control: Vec<u8> = control.iter().flat_map(|n| zigzag(*n)).collect();
        let mut raw = Vec::new();
        for part in [&*control, diff, extra] {
            raw.extend(varint(part.len() as u64));
        }
        raw.extend([&*control, diff, extra].concat());
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(&raw).expect("written");
        z.finish().expect("written")
    }

    #[test]
    fn a_difference_makes_the_new_file() {
        let old = b"hello world, hello all";
        // "hello " as it is, "brave " new, then "world" from where it was.
        let good = blob(&[6, 6, 0, 5, 0, 0], &[0; 11], b"brave ");
        assert_eq!(
            apply_diff(old, &good, 17).as_deref(),
            Ok(&b"hello brave world"[..])
        );
        for (control, size) in [
            (&[6, 6, 0, 5][..], 17),
            (&[6, 7, 0][..], 13),
            (&[-1, 6, 0][..], 6),
            (&[12, 0, 0][..], 12),
            (&[6, 0, i64::MAX, 1, 0, 0][..], 7),
            (&[0, 0, 0][..], 5),
            (&[6, 6, 0, 5, 0, 0][..], 5),
        ] {
            let bad = blob(control, &[0; 11], b"brave ");
            apply_diff(old, &bad, size).expect_err("damaged");
        }
        apply_diff(old, b"no deflate", 5).expect_err("damaged");
    }

    #[test]
    fn data_does_not_grow_without_end() {
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(&vec![0; 1 << 20]).expect("written");
        let bomb = z.finish().expect("written");
        inflate(&bomb, 1000).expect_err("larger than it says");
        assert_eq!(inflate(&bomb, 1 << 20).map(|b| b.len()), Ok(1 << 20));
    }

    #[test]
    fn paths_are_written_in_one_way() {
        assert!(is_clean("a/b.c") && is_clean("..a"));
        for bad in ["", ".", "/a", "a/", "a//b", "a/../b", "../a", "a\\b", "a\0"] {
            assert!(!is_clean(bad), "{bad:?}");
        }
    }
}
