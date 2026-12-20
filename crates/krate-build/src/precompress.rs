//! Precompressed `.br` and `.gz` siblings for the static output.
//!
//! A server that finds `page.html.br` next to `page.html` can send it to a
//! client that accepts brotli without compressing per request. Only text
//! formats over 1 KiB are encoded, and a sibling is written only when it is
//! smaller than its source.
//!
//! Encoding is content addressed: an encoded file is kept in the cache
//! directory under the BLAKE3 hash of its input and the encoder settings,
//! so a rebuild that rewrites every output file encodes only what changed.
//! Nothing here reads modification times, so coarse or touched mtimes can
//! never leave a stale sibling behind: a sibling is decided by the bytes of
//! its source alone.
//!
//! Files are encoded in parallel on rayon, largest first. The output does
//! not depend on the thread count: each file's siblings depend only on its
//! own bytes.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;

/// Files smaller than this are left alone: their compressed form is
/// rarely smaller, and the saving would be a few bytes.
pub const MIN_SIZE: u64 = 1024;

/// Extensions of the text formats worth compressing. Images, fonts, wasm
/// and archives are already compressed.
const EXTENSIONS: &[&str] = &[
    "html",
    "htm",
    "css",
    "js",
    "mjs",
    "cjs",
    "json",
    "map",
    "svg",
    "xml",
    "txt",
    "webmanifest",
    "rss",
    "atom",
];

/// Brotli quality for scripts and stylesheets, which are fetched on every
/// visit and cached long: the highest level before the slow Zopfli-style
/// search, within a few percent of 11 at a fraction of the time.
const BROTLI_SCRIPT_QUALITY: u32 = 8;
/// Brotli quality for markup and data.
const BROTLI_QUALITY: u32 = 6;
/// Window size (log2). 22 is brotli's default and covers files up to 4 MiB
/// with full back references.
const BROTLI_LGWIN: u32 = 22;
/// gzip level: the best compression zlib offers.
const GZIP_LEVEL: u32 = 9;

/// Stored in the cache for an input the encoder does not shrink.
const NO_SHRINK: &[u8] = b"krate:no-shrink";

/// What to write.
#[derive(Clone, Debug)]
pub struct Options {
    pub brotli: bool,
    pub gzip: bool,
    /// The content-addressed cache of encoded files, or None to encode
    /// every file.
    pub cache_dir: Option<PathBuf>,
}

/// What a run did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Siblings written.
    pub written: usize,
    /// Encodings taken from the cache.
    pub cache_hits: usize,
    /// Encodings computed.
    pub encoded: usize,
}

/// The encoders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Brotli,
    Gzip,
}

impl Encoding {
    pub fn extension(self) -> &'static str {
        match self {
            Encoding::Brotli => "br",
            Encoding::Gzip => "gz",
        }
    }

    /// The cache tag: the encoder and every setting its output depends on.
    fn tag(self, path: &Path) -> String {
        match self {
            Encoding::Brotli => format!("br{}w{BROTLI_LGWIN}", brotli_quality(path)),
            Encoding::Gzip => format!("gz{GZIP_LEVEL}"),
        }
    }

    pub fn encode(self, path: &Path, data: &[u8]) -> io::Result<Vec<u8>> {
        match self {
            Encoding::Brotli => {
                let params = brotli::enc::BrotliEncoderParams {
                    quality: brotli_quality(path) as i32,
                    lgwin: BROTLI_LGWIN as i32,
                    size_hint: data.len(),
                    ..Default::default()
                };
                let mut out = Vec::with_capacity(data.len() / 3);
                brotli::BrotliCompress(&mut &data[..], &mut out, &params)?;
                Ok(out)
            }
            Encoding::Gzip => {
                // A fixed header (no name, no mtime) keeps the output a
                // function of the input.
                let mut enc = flate2::GzBuilder::new().mtime(0).write(
                    Vec::with_capacity(data.len() / 3),
                    flate2::Compression::new(GZIP_LEVEL),
                );
                enc.write_all(data)?;
                enc.finish()
            }
        }
    }
}

fn brotli_quality(path: &Path) -> u32 {
    match extension(path).as_deref() {
        Some("js" | "mjs" | "cjs" | "css") => BROTLI_SCRIPT_QUALITY,
        _ => BROTLI_QUALITY,
    }
}

fn extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
}

/// Whether a file of this name is one the precompressor encodes (size
/// aside).
pub fn is_compressible(path: &Path) -> bool {
    extension(path).is_some_and(|e| EXTENSIONS.contains(&e.as_str()))
}

/// Writes the siblings for every compressible file under `out_dir`.
/// Directories named `.krate` (internal artifacts, never served) are
/// skipped.
pub fn precompress_dir(out_dir: &Path, opts: &Options) -> io::Result<Report> {
    encode_dir(out_dir, opts, false)
}

/// A new staging tree has no readers until the generation is published.
/// Avoid a temporary file and rename for each newly created sibling.
pub(crate) fn precompress_staged(out_dir: &Path, opts: &Options) -> io::Result<Report> {
    encode_dir(out_dir, opts, true)
}

fn encode_dir(out_dir: &Path, opts: &Options, staged: bool) -> io::Result<Report> {
    let mut encodings = Vec::new();
    if opts.brotli {
        encodings.push(Encoding::Brotli);
    }
    if opts.gzip {
        encodings.push(Encoding::Gzip);
    }
    if encodings.is_empty() {
        return Ok(Report::default());
    }
    let mut files = Vec::new();
    collect(out_dir, &mut files)?;
    // Largest first, so the slowest encodes do not trail at the end.
    files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let cache = opts.cache_dir.as_deref().map(Cache::new);
    let written = AtomicUsize::new(0);
    let hits = AtomicUsize::new(0);
    let encoded = AtomicUsize::new(0);
    files
        .par_iter()
        .try_for_each(|(path, _)| -> io::Result<()> {
            let data = std::fs::read(path)?;
            for &enc in &encodings {
                let tag = enc.tag(path);
                let sibling = sibling_path(path, enc);
                let out = match cache
                    .as_ref()
                    .and_then(|c| c.get(&data, &tag, &sibling, staged))
                {
                    Some(hit) => {
                        hits.fetch_add(1, Ordering::Relaxed);
                        match hit {
                            Hit::Linked => continue,
                            Hit::Bytes(bytes) => Some(bytes),
                            Hit::NoShrink => None,
                        }
                    }
                    None => {
                        encoded.fetch_add(1, Ordering::Relaxed);
                        let out = enc.encode(path, &data)?;
                        let out = (out.len() < data.len()).then_some(out);
                        if let Some(c) = &cache {
                            c.put(&data, &tag, out.as_deref());
                        }
                        out
                    }
                };
                match out {
                    Some(bytes) => {
                        if staged {
                            match std::fs::File::create_new(&sibling) {
                                Ok(mut f) => {
                                    f.write_all(&bytes)?;
                                    written.fetch_add(1, Ordering::Relaxed);
                                    continue;
                                }
                                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                                Err(e) => return Err(e),
                            }
                        }
                        if std::fs::read(&sibling).ok().as_deref() != Some(&bytes[..]) {
                            write_atomic(&sibling, &bytes)?;
                            written.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    None => match std::fs::remove_file(&sibling) {
                        Ok(()) => {}
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => return Err(e),
                    },
                }
            }
            Ok(())
        })?;
    if let Some(c) = &cache {
        c.prune();
    }
    Ok(Report {
        written: written.into_inner(),
        cache_hits: hits.into_inner(),
        encoded: encoded.into_inner(),
    })
}

/// `page.html` gives `page.html.br`.
pub fn sibling_path(path: &Path, enc: Encoding) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".");
    s.push(enc.extension());
    PathBuf::from(s)
}

fn collect(dir: &Path, out: &mut Vec<(PathBuf, u64)>) -> io::Result<()> {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in rd {
        let entry = entry?;
        let ty = entry.file_type()?;
        let path = entry.path();
        if ty.is_dir() {
            if entry.file_name() != ".krate" {
                collect(&path, out)?;
            }
        } else if ty.is_file() && is_compressible(&path) {
            let len = entry.metadata()?.len();
            if len >= MIN_SIZE {
                out.push((path, len));
            }
        }
    }
    Ok(())
}

/// Writes through a temporary file and a rename, so a reader never sees a
/// partial sibling.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut temp = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.permissions(std::fs::Permissions::from_mode(0o666));
    }
    let mut tmp = temp.tempfile_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// Encoded files by the hash of their input and the encoder tag.
struct Cache {
    dir: PathBuf,
    checksums: BTreeMap<String, String>,
    used: Mutex<BTreeMap<String, String>>,
}

enum Hit {
    Linked,
    Bytes(Vec<u8>),
    NoShrink,
}

impl Cache {
    fn new(dir: &Path) -> Self {
        Cache {
            dir: dir.to_path_buf(),
            checksums: std::fs::read(dir.join("checksums.json"))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default(),
            used: Mutex::default(),
        }
    }

    fn entry(&self, data: &[u8], tag: &str) -> (String, PathBuf) {
        let name = format!("{}.{tag}", blake3::hash(data).to_hex());
        let path = self.dir.join(&name[..2]).join(&name);
        (name, path)
    }

    /// A published hard link may have been edited in place. Verify the
    /// encoded bytes before reusing them, including the no-shrink marker.
    fn get(&self, data: &[u8], tag: &str, dest: &Path, staged: bool) -> Option<Hit> {
        let (name, path) = self.entry(data, tag);
        let expected = self.checksums.get(&name)?;
        let bytes = std::fs::read(&path).ok()?;
        if blake3::hash(&bytes).to_hex().as_str() != expected {
            return None;
        }
        self.used
            .lock()
            .expect("cache set")
            .insert(name, expected.clone());
        Some(if bytes == NO_SHRINK {
            Hit::NoShrink
        } else if staged && cfg!(target_os = "macos") {
            // APFS hard links add expensive metadata work on creation and
            // deletion. We already have the verified bytes in memory.
            Hit::Bytes(bytes)
        } else if Self::link(&path, dest) {
            Hit::Linked
        } else {
            Hit::Bytes(bytes)
        })
    }

    fn link(path: &Path, dest: &Path) -> bool {
        if std::fs::hard_link(path, dest).is_ok() {
            return true;
        }
        // Linked beside the destination and renamed over it, so a reader
        // sees the old sibling or the new one, never neither.
        let Some(dir) = dest.parent() else {
            return false;
        };
        let Ok(tmp) = tempfile::Builder::new()
            .prefix(".link")
            .make_in(dir, |p| std::fs::hard_link(path, p))
        else {
            return false;
        };
        if tmp.persist(dest).is_err() {
            return false;
        }
        true
    }

    fn put(&self, data: &[u8], tag: &str, out: Option<&[u8]>) {
        let (name, path) = self.entry(data, tag);
        // A cache that cannot be written only costs the next build time.
        let bytes = out.unwrap_or(NO_SHRINK);
        if write_atomic(&path, bytes).is_ok() {
            self.used
                .lock()
                .expect("cache set")
                .insert(name, blake3::hash(bytes).to_hex().to_string());
        }
    }

    /// Removes the entries this run did not use. The caller holds the
    /// project's build lock (see `Builder::lock_path`), so no other build
    /// is writing entries meanwhile.
    fn prune(&self) {
        let used = self.used.lock().expect("cache set");
        if let Ok(bytes) = serde_json::to_vec(&*used) {
            let _ = write_atomic(&self.dir.join("checksums.json"), &bytes);
        }
        let Ok(dirs) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for d in dirs.flatten() {
            let Ok(files) = std::fs::read_dir(d.path()) else {
                continue;
            };
            let mut left = 0;
            for f in files.flatten() {
                let name = f.file_name().to_string_lossy().into_owned();
                if used.contains_key(&name) {
                    left += 1;
                } else {
                    let _ = std::fs::remove_file(f.path());
                }
            }
            if left == 0 {
                let _ = std::fs::remove_dir(d.path());
            }
        }
    }
}
