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
    "md",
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
/// Window size (log2) upper bound. 22 is brotli's default and covers files
/// up to 4 MiB with full back references; smaller files use a tighter window
/// so each compressor does not allocate a 4 MiB ring buffer unnecessarily.
const BROTLI_LGWIN: u32 = 22;
// Brotli 9 uses a different match finder at lgwin <= 16. On short
// HTML the allocation and initialization dominate the actual encoding.
// Window 17 retains full matches without the large default window.
const BROTLI_MIN_LGWIN: u32 = 17;
/// Default upper bound on concurrent precompress workers for large sites:
/// precompress runs after intermediate build structures are dropped and
/// scales `lgwin` to each file's size, so scaling up to 6 threads on large
/// outputs keeps RSS below the compile peak while cutting compression time.
const DEFAULT_MAX_PRECOMPRESS_THREADS: usize = 6;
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
    fn tag(self, path: &Path, len: usize) -> String {
        match self {
            Encoding::Brotli => {
                format!("br{}w{}", brotli_quality(path), brotli_lgwin(len))
            }
            Encoding::Gzip => format!("gz{GZIP_LEVEL}"),
        }
    }

    pub fn encode(self, path: &Path, data: &[u8]) -> io::Result<Vec<u8>> {
        match self {
            Encoding::Brotli => {
                let lgwin = brotli_lgwin(data.len());
                let params = brotli::enc::BrotliEncoderParams {
                    quality: brotli_quality(path) as i32,
                    lgwin: lgwin as i32,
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

/// Choose a window covering the input within our encoder bounds.
fn brotli_lgwin(len: usize) -> u32 {
    let needed = len.saturating_add(16).next_power_of_two().trailing_zeros();
    needed.clamp(BROTLI_MIN_LGWIN, BROTLI_LGWIN)
}

/// Scales precompression worker count with both file count and total
/// uncompressed payload size so tiny outputs run inline on 1 thread while
/// large sites scale out.
pub(crate) fn precompress_threads(file_count: usize, total_bytes: u64) -> usize {
    let cap = file_count.max(1);
    if let Some(configured) = std::env::var("KRATE_PRECOMPRESS_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
    {
        return configured.min(cap).max(1);
    }
    let avail = std::thread::available_parallelism()
        .map_or(DEFAULT_MAX_PRECOMPRESS_THREADS, |n| n.get())
        .min(DEFAULT_MAX_PRECOMPRESS_THREADS);
    let target = adaptive_precompress_target(file_count, total_bytes);
    target.min(avail).min(cap).max(1)
}

fn adaptive_precompress_target(file_count: usize, total_bytes: u64) -> usize {
    if file_count <= 2 || total_bytes < 64 * 1024 {
        1
    } else if file_count <= 16 || total_bytes < 512 * 1024 {
        2
    } else if total_bytes < 8 * 1024 * 1024 {
        4
    } else {
        DEFAULT_MAX_PRECOMPRESS_THREADS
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
    encode_dir(out_dir, opts, None, Vec::new)
}

/// A new staging tree has no readers until the generation is published.
/// Avoid a temporary file and rename for each newly created sibling. Also
/// returns the digests of the sources and siblings, by relative path, so
/// publication does not read them again. `late` is called once the files
/// already there are encoded: it adds files to the output and returns them.
pub(crate) fn precompress_staged(
    out_dir: &Path,
    opts: &Options,
    late: impl FnOnce() -> Vec<PathBuf>,
) -> io::Result<(Report, Digests)> {
    let digests = Mutex::default();
    let report = encode_dir(out_dir, opts, Some(&digests), late)?;
    Ok((report, digests.into_inner().expect("digests")))
}

/// Digests of output files, by path relative to the output, with `/`.
pub(crate) type Digests = BTreeMap<String, blake3::Hash>;

fn encode_dir(
    out_dir: &Path,
    opts: &Options,
    digests: Option<&Mutex<Digests>>,
    late: impl FnOnce() -> Vec<PathBuf>,
) -> io::Result<Report> {
    let staged = digests.is_some();
    let mut encodings = Vec::new();
    if opts.brotli {
        encodings.push(Encoding::Brotli);
    }
    if opts.gzip {
        encodings.push(Encoding::Gzip);
    }
    if encodings.is_empty() {
        late();
        return Ok(Report::default());
    }
    let mut files = Vec::new();
    collect(out_dir, &mut files)?;
    let cache = opts.cache_dir.as_deref().map(Cache::new);
    let written = AtomicUsize::new(0);
    let hits = AtomicUsize::new(0);
    let encoded = AtomicUsize::new(0);
    let doing = krate_diag::progress::phase("compression", Some(0));
    let process = |(path, _): &(PathBuf, u64)| -> io::Result<()> {
        let _item = doing.item(path.strip_prefix(out_dir).unwrap_or(path).display());
        let data = std::fs::read(path)?;
        let digest = blake3::hash(&data);
        let hash = cache.as_ref().map(|_| digest.to_hex());
        let record = |path: &Path, digest: blake3::Hash| {
            if let Some(all) = digests {
                let rel = path.strip_prefix(out_dir).unwrap_or(path);
                let rel = rel.to_string_lossy().replace('\\', "/");
                all.lock().expect("digests").insert(rel, digest);
            }
        };
        record(path, digest);
        for &enc in &encodings {
            let tag = enc.tag(path, data.len());
            let sibling = sibling_path(path, enc);
            let mut fresh = false;
            let out = match (&cache, &hash) {
                (Some(c), Some(h)) => match c.get_by_hash(h.as_str(), &tag, &sibling, staged) {
                    Some(hit) => {
                        hits.fetch_add(1, Ordering::Relaxed);
                        match hit {
                            Hit::Linked(digest) => {
                                record(&sibling, digest);
                                continue;
                            }
                            Hit::Bytes(bytes) => Some(bytes),
                            Hit::NoShrink => None,
                        }
                    }
                    None => {
                        encoded.fetch_add(1, Ordering::Relaxed);
                        let out = enc.encode(path, &data)?;
                        let out = (out.len() < data.len()).then_some(out);
                        fresh = true;
                        out
                    }
                },
                _ => {
                    encoded.fetch_add(1, Ordering::Relaxed);
                    let out = enc.encode(path, &data)?;
                    (out.len() < data.len()).then_some(out)
                }
            };
            match &out {
                Some(bytes) => {
                    if write_sibling(&sibling, bytes, staged)? {
                        written.fetch_add(1, Ordering::Relaxed);
                    }
                }
                None => match std::fs::remove_file(&sibling) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                },
            }
            let digest = out.as_deref().map(blake3::hash);
            if let Some(digest) = digest {
                record(&sibling, digest);
            }
            if fresh && let (Some(c), Some(h)) = (&cache, &hash) {
                let encoded = out.as_deref().zip(digest);
                c.put_by_hash(h.as_str(), &tag, encoded, &sibling);
            }
        }
        Ok(())
    };
    doing.expect(files.len());
    encode_files(files, &process)?;
    let mut added = Vec::new();
    for path in late() {
        add_compressible(path, &mut added)?;
    }
    doing.expect(added.len());
    encode_files(added, &process)?;
    if let Some(c) = &cache {
        c.prune();
    }
    Ok(Report {
        written: written.into_inner(),
        cache_hits: hits.into_inner(),
        encoded: encoded.into_inner(),
    })
}

fn encode_files(
    mut files: Vec<(PathBuf, u64)>,
    process: &(impl Fn(&(PathBuf, u64)) -> io::Result<()> + Sync),
) -> io::Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    // Largest first, so the slowest encodes do not trail at the end.
    files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let total_bytes: u64 = files.iter().map(|(_, len)| *len).sum();
    let work = || -> io::Result<()> { files.par_iter().try_for_each(process) };
    // Small documents use narrow Brotli windows. Bound ordinary
    // project workers more conservatively than the static batch path.
    let threads = if files.len() >= 32
        && files
            .iter()
            .all(|(p, n)| *n <= 16 * 1024 && p.extension().is_some_and(|ext| ext == "html"))
        && std::env::var_os("KRATE_PRECOMPRESS_THREADS").is_none()
    {
        std::thread::available_parallelism()
            .map_or(1, |n| n.get().min(DEFAULT_MAX_PRECOMPRESS_THREADS))
    } else {
        precompress_threads(files.len(), total_bytes)
    };

    if threads <= 1 {
        for item in &files {
            process(item)?;
        }
    } else if rayon::current_thread_index().is_some() {
        work()?;
    } else {
        match rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("krate-precompress-{i}"))
            .build()
        {
            Ok(pool) => pool.install(work)?,
            Err(_) => work()?,
        }
    }
    Ok(())
}

/// Writes an encoded file unless it is there already.
fn write_sibling(sibling: &Path, bytes: &[u8], staged: bool) -> io::Result<bool> {
    if staged {
        match std::fs::File::create_new(sibling) {
            Ok(mut f) => {
                f.write_all(bytes)?;
                return Ok(true);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
    }
    if std::fs::read(sibling).ok().as_deref() == Some(bytes) {
        return Ok(false);
    }
    write_atomic(sibling, bytes)?;
    Ok(true)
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
        } else if ty.is_file() {
            add_compressible(path, out)?;
        }
    }
    Ok(())
}

fn add_compressible(path: PathBuf, out: &mut Vec<(PathBuf, u64)>) -> io::Result<()> {
    if is_compressible(&path) {
        let len = std::fs::metadata(&path)?.len();
        if len >= MIN_SIZE {
            out.push((path, len));
        }
    }
    Ok(())
}

/// Writes through a temporary file and a rename, so a reader never sees a
/// partial sibling.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_temp(path, |f| f.write_all(bytes))
}

/// [`write_atomic`] for content produced as it is written, so a large
/// index is never in memory as text.
pub(crate) fn write_atomic_with(
    path: &Path,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    write_temp(path, |f| {
        let mut w = io::BufWriter::with_capacity(256 * 1024, f);
        write(&mut w)?;
        w.flush()
    })
}

fn write_temp(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> io::Result<()>,
) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut temp = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.permissions(std::fs::Permissions::from_mode(0o666));
    }
    let mut tmp = temp.tempfile_in(dir)?;
    write(tmp.as_file_mut())?;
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
    /// The entry is the sibling now; its digest.
    Linked(blake3::Hash),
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

    fn entry_by_hash(&self, hex_hash: &str, tag: &str) -> (String, PathBuf) {
        let name = format!("{hex_hash}.{tag}");
        let path = self.dir.join(&name[..2]).join(&name);
        (name, path)
    }

    /// A published hard link may have been edited in place. Verify the
    /// encoded bytes before reusing them, including the no-shrink marker.
    fn get_by_hash(&self, hex_hash: &str, tag: &str, dest: &Path, staged: bool) -> Option<Hit> {
        let (name, path) = self.entry_by_hash(hex_hash, tag);
        let expected = self.checksums.get(&name)?;
        let bytes = std::fs::read(&path).ok()?;
        let digest = blake3::hash(&bytes);
        if digest.to_hex().as_str() != expected {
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
            Hit::Linked(digest)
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

    /// Keeps an encoding (None: the input does not shrink). The file just
    /// written beside its source becomes the entry too, as a hard link: a
    /// second copy would cost an inode and a disk block per file.
    fn put_by_hash(
        &self,
        hex_hash: &str,
        tag: &str,
        encoded: Option<(&[u8], blake3::Hash)>,
        sibling: &Path,
    ) {
        let (name, path) = self.entry_by_hash(hex_hash, tag);
        // A cache that cannot be written only costs the next build time.
        let (bytes, digest) = encoded.unwrap_or_else(|| (NO_SHRINK, blake3::hash(NO_SHRINK)));
        // APFS hard links add expensive metadata work.
        let link = || {
            encoded.is_some()
                && !cfg!(target_os = "macos")
                && (std::fs::hard_link(sibling, &path).is_ok()
                    || path
                        .parent()
                        .is_some_and(|shard| std::fs::create_dir_all(shard).is_ok())
                        && std::fs::hard_link(sibling, &path).is_ok())
        };
        // An entry already there failed its checksum: replace it.
        if link() || write_atomic(&path, bytes).is_ok() {
            self.used
                .lock()
                .expect("cache set")
                .insert(name, digest.to_hex().to_string());
        }
    }

    /// Removes the entries this run did not use. The caller holds the
    /// project's build lock (see `Builder::lock_path`), so no other build
    /// is writing entries meanwhile.
    fn prune(&self) {
        let used = self.used.lock().expect("cache set");
        let _ = write_atomic_with(&self.dir.join("checksums.json"), |w| {
            serde_json::to_writer(w, &*used).map_err(io::Error::other)
        });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_files_are_encoded_and_stay_cached() {
        let dir = tempfile::tempdir().unwrap();
        let text = "text to compress ".repeat(200);
        let opts = Options {
            brotli: true,
            gzip: true,
            cache_dir: Some(dir.path().join("cache")),
        };
        let run = |name: &str| {
            let out = dir.path().join(name);
            std::fs::create_dir_all(&out).unwrap();
            std::fs::write(out.join("a.js"), format!("a {text}")).unwrap();
            let (report, digests) = precompress_staged(&out, &opts, || {
                let late = ["late.js", "late.bin"].map(|n| out.join(n));
                for p in &late {
                    std::fs::write(p, format!("late {text}")).unwrap();
                }
                late.to_vec()
            })
            .unwrap();
            (report, digests.into_keys().collect::<Vec<_>>())
        };
        let (first, files) = run("one");
        assert_eq!((first.encoded, first.written), (4, 4));
        assert_eq!(
            files,
            [
                "a.js",
                "a.js.br",
                "a.js.gz",
                "late.js",
                "late.js.br",
                "late.js.gz"
            ]
        );
        let (second, again) = run("two");
        assert_eq!((second.encoded, second.cache_hits), (0, 4));
        assert_eq!(again, files);
    }

    #[test]
    fn brotli_lgwin_scales_with_input_size() {
        assert_eq!(brotli_lgwin(0), BROTLI_MIN_LGWIN);
        assert_eq!(brotli_lgwin(512), BROTLI_MIN_LGWIN);
        assert_eq!(brotli_lgwin(1024), 17);
        assert_eq!(brotli_lgwin(10_000), 17);
        assert_eq!(brotli_lgwin(131_057), 18);
        assert_eq!(brotli_lgwin(100_000), 17);
        assert_eq!(brotli_lgwin(10_000_000), BROTLI_LGWIN);
        // Every window covers the full input length.
        for len in [1, 1008, 1009, 1024, 16_368, 16_384, 65_536, 1_000_000] {
            let lgwin = brotli_lgwin(len);
            assert!((1usize << lgwin) - 16 >= len, "len={len} lgwin={lgwin}");
        }
    }

    #[test]
    fn precompress_threads_bounded_by_files() {
        assert_eq!(precompress_threads(0, 0), 1);
        assert_eq!(precompress_threads(1, 1024), 1);
        assert_eq!(adaptive_precompress_target(2, 500_000), 1);
        assert_eq!(adaptive_precompress_target(10, 32 * 1024), 1);
        assert_eq!(adaptive_precompress_target(10, 200 * 1024), 2);
        assert_eq!(adaptive_precompress_target(40, 2 * 1024 * 1024), 4);
        assert_eq!(
            adaptive_precompress_target(200, 16 * 1024 * 1024),
            DEFAULT_MAX_PRECOMPRESS_THREADS
        );
    }
}
