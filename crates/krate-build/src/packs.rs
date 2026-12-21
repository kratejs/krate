//! Content-addressed records in append-only segment files.
//!
//! A build writes thousands of small records. One file each costs a
//! temporary file, a rename, an inode and a disk block; appended to one
//! segment they cost their bytes.
//!
//! ```text
//! packs/<name>.pack   records one build added, back to back
//! ```
//!
//! An [`Object`] says where a record is and what it hashes to, and reads
//! verify the hash, so a truncated or damaged segment is a miss. A segment
//! is written by the process that created it and never changed afterwards:
//! a reader holding an older index keeps reading the files that index
//! names until a later build sweeps them (see [`Packs::finish`]).

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

const EXTENSION: &str = "pack";
/// Appended records are written out in blocks of this size.
const BUFFER: usize = 1024 * 1024;

/// Where a record is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Object {
    hash: Digest,
    /// A key of the segment table.
    segment: u32,
    offset: u64,
    len: u32,
}

/// A BLAKE3 hash, written as hex.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Digest(blake3::Hash);

impl Default for Digest {
    fn default() -> Self {
        Digest(blake3::Hash::from_bytes([0; 32]))
    }
}

impl Serialize for Digest {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.0.to_hex().as_str())
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let hex = std::borrow::Cow::<'de, str>::deserialize(d)?;
        blake3::Hash::from_hex(hex.as_bytes())
            .map(Digest)
            .map_err(serde::de::Error::custom)
    }
}

/// The segments an index refers to: number to file name.
pub type Segments = BTreeMap<u32, String>;

#[derive(Debug)]
pub struct Packs {
    dir: PathBuf,
    segments: Segments,
    /// The number of the segment this process appends to.
    current: u32,
    writer: Mutex<Writer>,
    /// Open segments, by number.
    readers: Mutex<HashMap<u32, Arc<File>>>,
}

#[derive(Debug, Default)]
struct Writer {
    /// Created with the first record.
    file: Option<(String, File)>,
    buffer: Vec<u8>,
    /// Bytes in the file and the buffer.
    len: u64,
    /// Records by hash, so equal ones are stored once.
    known: HashMap<Digest, Object>,
    /// A write failed: the segment takes no more records.
    failed: bool,
}

impl Writer {
    fn flush(&mut self) -> io::Result<()> {
        if let Some((_, file)) = &mut self.file
            && !self.buffer.is_empty()
        {
            file.write_all(&self.buffer)?;
            self.buffer.clear();
        }
        Ok(())
    }
}

impl Packs {
    /// `segments` and `objects` are those of the index being continued.
    pub fn open<'o>(
        dir: PathBuf,
        segments: Segments,
        objects: impl Iterator<Item = &'o Object>,
    ) -> Self {
        let current = segments.keys().next_back().map_or(0, |n| n + 1);
        let known = objects
            .filter(|o| segments.contains_key(&o.segment))
            .map(|o| (o.hash, *o))
            .collect();
        Packs {
            dir,
            segments,
            current,
            writer: Mutex::new(Writer {
                known,
                ..Default::default()
            }),
            readers: Mutex::default(),
        }
    }

    /// Stores a record. None when it cannot be written: the cache then
    /// lacks it and the next build makes it again.
    pub fn put(&self, bytes: &[u8]) -> Option<Object> {
        let hash = Digest(blake3::hash(bytes));
        let len = u32::try_from(bytes.len()).ok()?;
        let known = self.writer.lock().expect("packs").known.get(&hash).copied();
        // One from an earlier build may have been damaged since.
        if let Some(o) = known
            && (o.segment == self.current || self.get(&o).is_some())
        {
            return Some(o);
        }
        let mut w = self.writer.lock().expect("packs");
        if w.failed {
            return None;
        }
        if w.file.is_none() {
            let created = std::fs::create_dir_all(&self.dir).and_then(|()| self.create());
            w.failed = created.is_err();
            w.file = Some(created.ok()?);
        }
        let object = Object {
            hash,
            segment: self.current,
            offset: w.len,
            len,
        };
        w.buffer.extend_from_slice(bytes);
        w.len += u64::from(len);
        if w.buffer.len() >= BUFFER && w.flush().is_err() {
            w.failed = true;
            return None;
        }
        w.known.insert(hash, object);
        Some(object)
    }

    /// Creates this process's segment, under a name no other build uses.
    fn create(&self) -> io::Result<(String, File)> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let name = format!("{nanos:x}-{:x}.{EXTENSION}", std::process::id());
        let file = File::create_new(self.dir.join(&name))?;
        Ok((name, file))
    }

    /// The bytes of a record, or None when they are not what was stored.
    pub fn get(&self, object: &Object) -> Option<Vec<u8>> {
        let file = self.reader(object.segment)?;
        // A damaged index must not ask for more than the file holds.
        let end = object.offset.checked_add(u64::from(object.len))?;
        if end > file.metadata().ok()?.len() {
            return None;
        }
        let mut bytes = vec![0; object.len as usize];
        read_exact_at(&file, &mut bytes, object.offset).ok()?;
        (blake3::hash(&bytes) == object.hash.0).then_some(bytes)
    }

    fn reader(&self, segment: u32) -> Option<Arc<File>> {
        let name = if segment == self.current {
            let mut w = self.writer.lock().expect("packs");
            w.flush().ok()?;
            w.file.as_ref()?.0.clone()
        } else {
            self.segments.get(&segment)?.clone()
        };
        let mut readers = self.readers.lock().expect("pack readers");
        if let Some(f) = readers.get(&segment) {
            return Some(f.clone());
        }
        let file = Arc::new(File::open(self.dir.join(name)).ok()?);
        readers.insert(segment, file.clone());
        Some(file)
    }

    /// Finishes this build's segment and returns the segments the `live`
    /// records are in. Records of an older segment that is mostly dead
    /// move to the new one, so edits do not grow the cache without bound.
    /// None when a record could not be written.
    pub fn finish(&self, live: &mut [&mut Object]) -> Option<Segments> {
        let mut bytes: BTreeMap<u32, u64> = BTreeMap::new();
        for o in live.iter() {
            *bytes.entry(o.segment).or_default() += u64::from(o.len);
        }
        let sparse = |segment: u32| {
            segment != self.current
                && self
                    .reader(segment)
                    .and_then(|f| f.metadata().ok())
                    .is_some_and(|m| m.len() / 2 > bytes[&segment])
        };
        let sparse: Vec<u32> = bytes.keys().copied().filter(|s| sparse(*s)).collect();
        for o in live.iter_mut().filter(|o| sparse.contains(&o.segment)) {
            let Some(data) = self.get(o) else { continue };
            // Not `put`, which would find the record where it is.
            self.writer.lock().expect("packs").known.remove(&o.hash);
            **o = self.put(&data)?;
        }
        let mut w = self.writer.lock().expect("packs");
        if w.failed || w.flush().is_err() {
            return None;
        }
        let used: std::collections::BTreeSet<u32> = live.iter().map(|o| o.segment).collect();
        let mut segments = self.segments.clone();
        if let Some((name, _)) = &w.file {
            segments.insert(self.current, name.clone());
        }
        segments.retain(|n, _| used.contains(n));
        Some(segments)
    }

    /// The segment files present, by name.
    pub fn files(&self) -> Vec<(String, PathBuf)> {
        let Ok(rd) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        rd.flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                name.ends_with(&format!(".{EXTENSION}"))
                    .then(|| (name, e.path()))
            })
            .collect()
    }
}

#[cfg(unix)]
fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
}

#[cfg(windows)]
fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !buf.is_empty() {
        let n = std::os::windows::fs::FileExt::seek_read(file, buf, offset)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        buf = &mut buf[n..];
        offset += n as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(dir: &std::path::Path, segments: Segments, objects: &[Object]) -> Packs {
        Packs::open(dir.to_path_buf(), segments, objects.iter())
    }

    #[test]
    fn records_read_back_within_and_across_builds() {
        let tmp = tempfile::tempdir().unwrap();
        let first = open(tmp.path(), Segments::new(), &[]);
        let mut a = first.put(b"alpha").unwrap();
        let mut b = first.put(&vec![7; 3 * BUFFER]).unwrap();
        assert_eq!(first.put(b"alpha").unwrap(), a, "equal records are one");
        assert_eq!(first.get(&a).unwrap(), b"alpha");
        let segments = first.finish(&mut [&mut a, &mut b]).unwrap();
        assert_eq!(segments.len(), 1);

        let second = open(tmp.path(), segments, &[a, b]);
        assert_eq!(second.get(&b).unwrap(), vec![7; 3 * BUFFER]);
        assert_eq!(second.put(b"alpha").unwrap(), a);
        assert_eq!(second.files().len(), 1, "nothing new to write");
    }

    #[test]
    fn damaged_and_truncated_records_are_misses_and_stored_again() {
        let tmp = tempfile::tempdir().unwrap();
        let first = open(tmp.path(), Segments::new(), &[]);
        let mut a = first.put(b"alpha").unwrap();
        let mut b = first.put(b"bravo").unwrap();
        let segments = first.finish(&mut [&mut a, &mut b]).unwrap();
        let file = first.files().pop().unwrap().1;
        std::fs::write(file, b"alphXbr").unwrap();
        let second = open(tmp.path(), segments, &[a, b]);
        assert!(second.get(&a).is_none() && second.get(&b).is_none());
        let again = second.put(b"alpha").unwrap();
        assert_ne!(again, a);
        assert_eq!(second.get(&again).unwrap(), b"alpha");
    }

    #[test]
    fn mostly_dead_segments_are_rewritten() {
        let tmp = tempfile::tempdir().unwrap();
        let first = open(tmp.path(), Segments::new(), &[]);
        let mut keep = first.put(b"kept").unwrap();
        let mut dead = first.put(&[1; 1000]).unwrap();
        let segments = first.finish(&mut [&mut keep, &mut dead]).unwrap();
        let old = segments.values().next().unwrap().clone();
        let second = open(tmp.path(), segments, std::slice::from_ref(&keep));
        let segments = second.finish(&mut [&mut keep]).unwrap();
        assert_eq!(segments.len(), 1);
        assert!(!segments.values().any(|n| *n == old));
        assert_eq!(second.get(&keep).unwrap(), b"kept");
    }
}
