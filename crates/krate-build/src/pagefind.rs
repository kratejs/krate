//! The docs search index for `search.engine: "pagefind"`: Pagefind's
//! index and client bundle (`<out>/pagefind/`), built in process from the
//! staged pages, with the Pagefind library the CLI uses.
//!
//! Pages are added in file order and Pagefind names its files by their
//! content, so the output is the same for every build of the same pages.
//! As with the CLI, a site whose pages mark their content with
//! `data-pagefind-body` (docs pages do) indexes only those pages; heading
//! anchors are left out of the text.

use std::path::{Path, PathBuf};

/// Pagefind settings from the docs plugin's `search.pagefind`.
#[derive(Clone, Debug)]
pub struct Options {
    /// The directory below the output (`pagefind`).
    pub subdir: String,
    pub exclude_selectors: Vec<String>,
    pub force_language: Option<String>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            subdir: "pagefind".into(),
            exclude_selectors: vec![".heading-anchor".into()],
            force_language: None,
        }
    }
}

/// An index file: its path in the bundle and its contents.
type IndexFile = (PathBuf, Vec<u8>);

/// Indexes the HTML files of a staged output and writes the bundle into
/// it. Returns the number of files written.
pub fn index(out: &Path, html_files: &[String], opts: &Options) -> Result<usize, String> {
    let files = build(read_pages(out, html_files), opts)?;
    write(out, opts, &files).map(|written| written.len())
}

pub(crate) fn publish(out: &Path, pages: Vec<(String, String)>) -> Result<Vec<PathBuf>, String> {
    let opts = Options::default();
    write(out, &opts, &build(pages, &opts)?)
}

/// An index being built on a thread of its own, from pages that are
/// final, while the build goes on. Only [`Pending::write`] touches the
/// output. Dropping it waits for the thread.
#[derive(Debug)]
pub(crate) struct Pending {
    out: PathBuf,
    opts: Options,
    thread: Option<std::thread::JoinHandle<Result<Vec<IndexFile>, String>>>,
}

impl Pending {
    /// `cache` is the file that keeps the last index, which is used again
    /// when no page changed.
    pub(crate) fn start(
        out: &Path,
        pages: Vec<(String, String)>,
        opts: Options,
        cache: Option<PathBuf>,
    ) -> Self {
        let o = opts.clone();
        let doing = krate_diag::progress::phase("search index", None);
        Pending {
            out: out.to_path_buf(),
            opts,
            thread: Some(std::thread::spawn(move || {
                let _doing = doing;
                let Some(cache) = cache else {
                    return build(pages, &o);
                };
                let key = cache_key(&pages, &o);
                if let Some(files) = load(&cache, &key) {
                    return Ok(files);
                }
                let files = build(pages, &o)?;
                // Without the record the next build makes the index again.
                let _ = store(&cache, &key, &files);
                Ok(files)
            })),
        }
    }

    /// Writes the bundle into the output and returns its files.
    pub(crate) fn write(mut self) -> Result<Vec<PathBuf>, String> {
        let files = match self.thread.take().map(std::thread::JoinHandle::join) {
            Some(Ok(files)) => files?,
            _ => return Err("pagefind panicked".into()),
        };
        write(&self.out, &self.opts, &files)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn read_pages(out: &Path, html_files: &[String]) -> Vec<(String, String)> {
    html_files
        .iter()
        .filter_map(|f| {
            let html = std::fs::read_to_string(out.join(f)).ok()?;
            Some((f.clone(), html))
        })
        .collect()
}

fn write(out: &Path, opts: &Options, files: &[IndexFile]) -> Result<Vec<PathBuf>, String> {
    let dir = out.join(&opts.subdir);
    files
        .iter()
        .map(|(name, contents)| {
            let dest = dir.join(name);
            crate::precompress::write_atomic(&dest, contents).map_err(|e| e.to_string())?;
            Ok(dest)
        })
        .collect()
}

/// Everything the index depends on: this compiler (with the Pagefind it
/// links), the options and the pages.
fn cache_key(pages: &[(String, String)], opts: &Options) -> String {
    let mut h = blake3::Hasher::new();
    crate::cache::hash_compiler(&mut h);
    h.update(format!("{opts:?}").as_bytes());
    for (file, html) in pages {
        h.update(&(file.len() as u64).to_le_bytes());
        h.update(file.as_bytes());
        h.update(blake3::hash(html.as_bytes()).as_bytes());
    }
    h.finalize().to_hex().to_string()
}

/// The start of a cache file, one line of JSON. The contents of the files
/// follow in order.
#[derive(serde::Serialize, serde::Deserialize)]
struct Header {
    key: String,
    /// BLAKE3 of the file names and lengths, and of the contents.
    checksum: String,
    files: Vec<(PathBuf, usize)>,
}

impl Header {
    fn checksum(files: &[(PathBuf, usize)], contents: &[u8]) -> String {
        let mut h = blake3::Hasher::new();
        h.update(format!("{files:?}").as_bytes());
        h.update(contents);
        h.finalize().to_hex().to_string()
    }
}

fn store(cache: &Path, key: &str, files: &[IndexFile]) -> std::io::Result<()> {
    let contents: Vec<u8> = files.iter().flat_map(|(_, c)| c).copied().collect();
    let files: Vec<(PathBuf, usize)> = files.iter().map(|(p, c)| (p.clone(), c.len())).collect();
    let header = Header {
        key: key.to_owned(),
        checksum: Header::checksum(&files, &contents),
        files,
    };
    let mut bytes = serde_json::to_vec(&header)?;
    bytes.push(b'\n');
    bytes.extend_from_slice(&contents);
    crate::precompress::write_atomic(cache, &bytes)
}

/// The files kept for `key`, unless the record is another's or damaged.
fn load(cache: &Path, key: &str) -> Option<Vec<IndexFile>> {
    let bytes = std::fs::read(cache).ok()?;
    let end = bytes.iter().position(|b| *b == b'\n')?;
    let header: Header = serde_json::from_slice(&bytes[..end]).ok()?;
    let mut rest = &bytes[end + 1..];
    if header.key != key || header.checksum != Header::checksum(&header.files, rest) {
        return None;
    }
    let mut files = Vec::with_capacity(header.files.len());
    for (name, len) in header.files {
        let (contents, after) = rest.split_at_checked(len)?;
        files.push((name, contents.to_vec()));
        rest = after;
    }
    Some(files)
}

#[cfg(feature = "pagefind")]
fn build(pages: Vec<(String, String)>, opts: &Options) -> Result<Vec<IndexFile>, String> {
    use pagefind::api::PagefindIndex;
    use pagefind::options::PagefindServiceConfig;

    let builder =
        PagefindServiceConfig::builder().exclude_selectors(opts.exclude_selectors.clone());
    let config = match &opts.force_language {
        Some(lang) => builder.force_language(lang.clone()).build(),
        None => builder.build(),
    };
    // Pagefind is async and spawns blocking tasks: it runs on a runtime
    // of its own, on a thread that is not one of the build's workers.
    let files = std::thread::scope(|s| {
        s.spawn(|| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            rt.block_on(async {
                let mut index = PagefindIndex::new(Some(config)).map_err(|e| e.to_string())?;
                for (file, html) in pages {
                    index
                        .add_html_file(Some(file), None, html)
                        .await
                        .map_err(|e| e.to_string())?;
                }
                index.get_files().await.map_err(|e| e.to_string())
            })
        })
        .join()
        .unwrap_or_else(|_| Err("pagefind panicked".into()))
    })?;
    Ok(files
        .into_iter()
        .map(|f| (f.filename, f.contents))
        .collect())
}

/// Without the `pagefind` feature the index is not built.
#[cfg(not(feature = "pagefind"))]
fn build(_pages: Vec<(String, String)>, _opts: &Options) -> Result<Vec<IndexFile>, String> {
    Err("this build of Krate has no Pagefind indexer (the pagefind feature)".into())
}

#[cfg(all(test, feature = "pagefind"))]
mod tests {
    use super::*;

    #[test]
    fn the_index_is_kept_until_a_page_changes() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let cache = dir.path().join("cache/pagefind.bin");
        std::fs::create_dir_all(&out).unwrap();
        let page = |text: &str| {
            let html = format!("<html lang=\"en\"><body><h1>{text}</h1></body></html>");
            std::fs::write(out.join("index.html"), html).unwrap();
        };
        let run = || {
            let pages = vec!["index.html".to_owned()];
            let p = Pending::start(
                &out,
                read_pages(&out, &pages),
                Options::default(),
                Some(cache.clone()),
            );
            let mut files = p.write().unwrap();
            files.sort();
            let read = |f: PathBuf| (f.clone(), std::fs::read(f).unwrap());
            files.into_iter().map(read).collect::<Vec<_>>()
        };
        page("alpha");
        let first = run();
        assert!(first.iter().any(|(f, _)| f.ends_with("pagefind.js")));
        let record = std::fs::read(&cache).unwrap();
        assert_eq!(run(), first);
        assert_eq!(std::fs::read(&cache).unwrap(), record);
        // A damaged record is not used.
        let mut damaged = record.clone();
        *damaged.last_mut().unwrap() ^= 1;
        std::fs::write(&cache, damaged).unwrap();
        assert_eq!(run(), first);
        page("beta");
        assert_ne!(run(), first);
        assert_ne!(std::fs::read(&cache).unwrap(), record);
    }
}
