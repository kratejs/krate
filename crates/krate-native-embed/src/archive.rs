//! The archive itself. Files are read from the program when they are asked for,
//! so an app takes no more memory than what it shows.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;

use flate2::read::DeflateDecoder;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

use crate::slot;

#[derive(Debug, Clone, Copy)]
struct Entry {
    /// From the start of the file on disk.
    start: u64,
    packed: u64,
    len: u64,
    deflated: bool,
}

/// The files of an app inside a program.
#[derive(Debug, Clone)]
pub struct Archive {
    file: Arc<File>,
    entries: Arc<BTreeMap<String, Entry>>,
}

/// A part of a file, read without a shared position.
#[derive(Debug, Clone)]
struct Section {
    file: Arc<File>,
    start: u64,
    at: u64,
    end: u64,
}

impl Read for Section {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let left = usize::try_from(self.end - self.at).unwrap_or(usize::MAX);
        let n = to.len().min(left);
        let n = read_at(&self.file, &mut to[..n], self.at)?;
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for Section {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(n) => self.start.checked_add(n),
            SeekFrom::Current(n) => self.at.checked_add_signed(n),
            SeekFrom::End(n) => self.end.checked_add_signed(n),
        };
        let to = to.filter(|to| (self.start..=self.end).contains(to));
        self.at = to.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at - self.start)
    }
}

#[cfg(unix)]
fn read_at(file: &File, to: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, to, at)
}

#[cfg(windows)]
fn read_at(file: &File, to: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, to, at)
}

impl Archive {
    /// The app inside the running program. `None` in a shell without one.
    pub fn own() -> Option<io::Result<Self>> {
        let place = slot::own()?;
        let open = || {
            // An update may have moved the program that runs.
            let file = if cfg!(target_os = "linux") {
                File::open("/proc/self/exe")
            } else {
                Err(io::ErrorKind::NotFound.into())
            };
            let mut file = file.or_else(|_| File::open(std::env::current_exe()?))?;
            let cpu = cfg!(target_os = "macos").then(slot::own_cpu).flatten();
            let image = slot::image_start(&mut file, cpu)?;
            Self::at(file, image, place)
        };
        Some(open())
    }

    /// The app inside another program.
    pub fn of_program(path: &Path) -> io::Result<Option<Self>> {
        let mut file = File::open(path)?;
        let image = slot::image_start(&mut file, None)?;
        file.seek(SeekFrom::Start(image))?;
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        // A universal program has more images behind the first, each with a slot.
        let mark = slot::mark();
        let at = data.windows(mark.len()).position(|w| w == mark);
        let found = at.and_then(|at| slot::find(data.get(at..at + slot::SIZE)?).ok()?.1);
        found.map(|place| Self::at(file, image, place)).transpose()
    }

    fn at(file: File, image: u64, (offset, len): (u64, u64)) -> io::Result<Self> {
        let size = file.metadata()?.len();
        let start = image.checked_add(offset);
        let end = start.and_then(|s| s.checked_add(len));
        let (Some(start), Some(end)) = (start, end.filter(|end| *end <= size)) else {
            return Err(io::Error::other("the program is cut off"));
        };
        let section = Section {
            file: Arc::new(file),
            start,
            at: start,
            end,
        };
        let file = section.file.clone();
        let mut zip = ZipArchive::new(section)?;
        let mut entries = BTreeMap::new();
        for i in 0..zip.len() {
            let f = zip.by_index_raw(i)?;
            let data = f.data_start().and_then(|s| s.checked_add(start));
            let inside =
                data.filter(|s| s.checked_add(f.compressed_size()).is_some_and(|e| e <= end));
            let entry = Entry {
                start: inside.ok_or_else(|| io::Error::other("a file is cut off"))?,
                packed: f.compressed_size(),
                len: f.size(),
                deflated: f.compression() == CompressionMethod::Deflated,
            };
            entries.insert(f.name()?.into_owned(), entry);
        }
        Ok(Self {
            file,
            entries: Arc::new(entries),
        })
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    pub fn has(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    /// Opens a file: its length and its content.
    pub fn open(&self, name: &str) -> Option<(u64, Box<dyn Read + Send>)> {
        let e = *self.entries.get(name)?;
        let section = Section {
            file: self.file.clone(),
            start: e.start,
            at: e.start,
            end: e.start + e.packed,
        };
        let reader: Box<dyn Read + Send> = if e.deflated {
            Box::new(DeflateDecoder::new(section))
        } else {
            Box::new(section)
        };
        Some((e.len, reader))
    }

    pub fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        let (len, mut reader) = self.open(name).ok_or(io::ErrorKind::NotFound)?;
        let mut data = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
        reader.read_to_end(&mut data)?;
        if data.len() as u64 == len {
            Ok(data)
        } else {
            Err(io::Error::other(format!("{name} is damaged")))
        }
    }
}

/// Files that are compressed already.
fn is_packed(name: &str) -> bool {
    let ending = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    let packed = [
        "png", "jpg", "jpeg", "gif", "webp", "avif", "woff", "woff2", "zip", "gz", "br", "mp3",
        "mp4", "webm", "ogg",
    ];
    ending.is_some_and(|e| packed.contains(&&*e))
}

/// Writes an archive. The same files give the same bytes.
pub struct Packer(ZipWriter<Cursor<Vec<u8>>>);

impl Default for Packer {
    fn default() -> Self {
        Self(ZipWriter::new(Cursor::new(Vec::new())))
    }
}

impl Packer {
    pub fn add(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        let method = if is_packed(name) {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        };
        let options = SimpleFileOptions::default()
            .compression_method(method)
            .compression_level((method == CompressionMethod::Deflated).then_some(9))
            .last_modified_time(DateTime::default());
        self.0.start_file(name, options)?;
        self.0.write_all(data)
    }

    pub fn finish(self) -> io::Result<Vec<u8>> {
        Ok(self.0.finish()?.into_inner())
    }
}
