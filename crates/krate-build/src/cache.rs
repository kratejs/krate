//! The build cache (`.krate/cache/build`): compiled pages, compiled
//! modules and bundles from earlier builds, reused while what they were
//! made from is unchanged.
//!
//! ```text
//! objects/ab/<hash>.json   content-addressed records, written once
//!                          (temporary file, then rename)
//! index.json               what each page, module and bundle key maps to,
//!                          with the inputs it read
//! writer.lock              taken without waiting at the end of a build
//! ```
//!
//! A page's key is the compiler (this binary, the runtime, the lockfile,
//! the resolved config) and the page itself. Its record lists every file
//! the compilation read with the BLAKE3 digest of its contents, the image
//! sources it showed, and what it read from content collections. On the
//! next build the record is valid when every file digest is the same and
//! the collections give the same values for what it read (see
//! [`crate::content::Content::digest`]): a page that shows one entry's body
//! is rebuilt when that body changes, not when another entry's does.
//! Project files are compared by content, never by timestamp.
//!
//! Concurrency: lookups and stores run on the page workers; the index of
//! this build is behind a mutex and file digests are memoized for the
//! build. At the end, [`DiskCache::finish`] writes the index only if it
//! gets the writer lock without waiting (another process writing keeps
//! its index; this build's objects stay valid, as they are content
//! addressed). Objects no index references are retired, and deleted one
//! build later, so a reader that loaded the previous index still finds
//! every object it names.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use krate_bundler::app::CompiledPage;
use krate_bundler::{BuildCache, CachedModule, Page};
use serde::{Deserialize, Serialize};

use crate::content::{ContentProvider, Reads};
use crate::images::{Images, Job};
use crate::markdown::MarkdownEnv;

/// Bump when the record format or what records mean changes.
const VERSION: u32 = 2;
const MISSING: &str = "missing";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct PageRecord {
    object: String,
    /// (path, digest) of every file read.
    inputs: Vec<(String, String)>,
    reads: Reads,
    reads_digest: String,
    images: Vec<Job>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct BundleRecord {
    object: String,
    inputs: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Index {
    version: u32,
    compiler: String,
    pages: BTreeMap<String, PageRecord>,
    modules: BTreeMap<String, String>,
    bundles: BTreeMap<String, BundleRecord>,
    /// Objects no longer referenced, and the build that dropped them.
    retired: BTreeMap<String, u64>,
    generation: u64,
}

/// What a build did with the cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub page_hits: usize,
    pub page_misses: usize,
    pub module_hits: usize,
    pub bundle_hits: usize,
}

/// The cache of one build (`Send + Sync`).
#[derive(Debug)]
pub struct DiskCache {
    dir: PathBuf,
    compiler: String,
    previous: Index,
    current: Mutex<Index>,
    digests: Mutex<HashMap<PathBuf, Option<String>>>,
    content: Option<Arc<ContentProvider>>,
    images: Arc<Images>,
    markdown: Arc<MarkdownEnv>,
    builtin_inputs: Mutex<BTreeMap<String, BTreeSet<String>>>,
    stats: Mutex<Stats>,
}

/// The digest of a file's contents (None when it cannot be read).
fn file_digest(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(blake3::hash(&bytes).to_hex().to_string())
}

fn digest_str(s: &str) -> String {
    blake3::hash(s.as_bytes()).to_hex().to_string()
}

impl DiskCache {
    /// Opens the cache of a project. `identity` names everything every
    /// record depends on (see [`identity`]).
    pub fn open(
        root: &Path,
        identity: String,
        content: Option<Arc<ContentProvider>>,
        images: Arc<Images>,
        markdown: Arc<MarkdownEnv>,
    ) -> Self {
        let dir = root.join(".krate/cache/build");
        let previous = std::fs::read(dir.join("index.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Index>(&b).ok())
            .filter(|i| i.version == VERSION && i.compiler == identity)
            .unwrap_or_default();
        let current = Index {
            version: VERSION,
            compiler: identity.clone(),
            generation: previous.generation + 1,
            retired: previous.retired.clone(),
            ..Default::default()
        };
        DiskCache {
            dir,
            compiler: identity,
            previous,
            current: Mutex::new(current),
            digests: Mutex::default(),
            content,
            images,
            markdown,
            builtin_inputs: Mutex::default(),
            stats: Mutex::default(),
        }
    }

    pub fn stats(&self) -> Stats {
        *self.stats.lock().expect("stats")
    }

    fn digest(&self, path: &Path) -> Option<String> {
        if let Some(d) = self.digests.lock().expect("digests").get(path) {
            return d.clone();
        }
        let d = file_digest(path);
        self.digests
            .lock()
            .expect("digests")
            .insert(path.to_path_buf(), d.clone());
        d
    }

    pub(crate) fn record_builtin_input(&self, page: &Page, path: &Path) {
        self.builtin_inputs
            .lock()
            .expect("builtin inputs")
            .entry(page.html_file.clone())
            .or_default()
            .insert(path.to_string_lossy().into_owned());
    }

    fn inputs_valid(&self, inputs: &[(String, String)]) -> bool {
        inputs
            .iter()
            .all(|(p, d)| self.digest(Path::new(p)).as_deref().unwrap_or(MISSING) == d)
    }

    fn object_path(&self, hash: &str) -> PathBuf {
        self.dir
            .join("objects")
            .join(&hash[..2])
            .join(format!("{hash}.json"))
    }

    /// Writes a record (once: its name is its content's digest).
    fn put_object(&self, bytes: &[u8]) -> Option<String> {
        let hash = blake3::hash(bytes).to_hex().to_string();
        let path = self.object_path(&hash);
        if !path.is_file() {
            std::fs::create_dir_all(path.parent()?).ok()?;
            crate::precompress::write_atomic(&path, bytes).ok()?;
        }
        Some(hash)
    }

    fn get_object<T: for<'de> Deserialize<'de>>(&self, hash: &str) -> Option<T> {
        let bytes = std::fs::read(self.object_path(hash)).ok()?;
        if blake3::hash(&bytes).to_hex().as_str() != hash {
            return None;
        }
        serde_json::from_slice(&bytes).ok()
    }

    fn page_key(&self, page: &Page) -> String {
        digest_str(&format!(
            "{}\n{}",
            self.compiler,
            serde_json::to_string(page).unwrap_or_default()
        ))
    }

    fn content_digest(&self, reads: &Reads) -> String {
        match &self.content {
            Some(c) => c.content.digest(reads),
            None => digest_str(&format!("{reads:?}")),
        }
    }

    /// Writes the index when no other process holds the writer lock, and
    /// deletes objects retired by an earlier build.
    pub fn finish(&self) {
        if std::fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let Ok(lock) = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join("writer.lock"))
        else {
            return;
        };
        if lock.try_lock().is_err() {
            return;
        }
        let mut index = self.current.lock().expect("index").clone();
        let live: BTreeSet<String> = index
            .pages
            .values()
            .map(|r| r.object.clone())
            .chain(index.modules.values().cloned())
            .chain(index.bundles.values().map(|r| r.object.clone()))
            .collect();
        // Objects the previous index used that this one does not are
        // retired now; those retired before this build go.
        let before: BTreeSet<String> = self
            .previous
            .pages
            .values()
            .map(|r| r.object.clone())
            .chain(self.previous.modules.values().cloned())
            .chain(self.previous.bundles.values().map(|r| r.object.clone()))
            .collect();
        let generation = index.generation;
        index.retired.retain(|h, _| !live.contains(h));
        for h in before.difference(&live) {
            index.retired.entry(h.clone()).or_insert(generation);
        }
        let expired: Vec<String> = index
            .retired
            .iter()
            .filter(|(_, g)| **g < generation)
            .map(|(h, _)| h.clone())
            .collect();
        for h in &expired {
            let _ = std::fs::remove_file(self.object_path(h));
            index.retired.remove(h);
        }
        if let Ok(bytes) = serde_json::to_vec(&index) {
            let _ = crate::precompress::write_atomic(&self.dir.join("index.json"), &bytes);
        }
        let _ = lock.unlock();
    }

    /// Files a page read, with the image sources and local images of its
    /// Markdown modules.
    fn page_inputs(
        &self,
        page: &Page,
        inputs: &BTreeSet<String>,
    ) -> (Vec<(String, String)>, Vec<Job>) {
        let mut files = self
            .builtin_inputs
            .lock()
            .expect("builtin inputs")
            .remove(&page.html_file)
            .unwrap_or_default();
        files.extend(inputs.iter().cloned());
        for i in inputs {
            if krate_bundler::sources::is_markdown(i) {
                for f in self.markdown.module_inputs(Path::new(i)) {
                    files.insert(f.to_string_lossy().into_owned());
                }
            }
        }
        let jobs = self.images.jobs_of(&page.source.to_string_lossy());
        for j in &jobs {
            files.insert(Images::job_path(j).to_string_lossy().into_owned());
        }
        let digests = files
            .into_iter()
            .map(|f| {
                let d = self.digest(Path::new(&f)).unwrap_or_else(|| MISSING.into());
                (f, d)
            })
            .collect();
        (digests, jobs)
    }
}

impl BuildCache for DiskCache {
    fn page(&self, page: &Page) -> Option<CompiledPage> {
        let key = self.page_key(page);
        let record = self.previous.pages.get(&key)?;
        let hit = self.inputs_valid(&record.inputs)
            && self.content_digest(&record.reads) == record.reads_digest;
        let compiled: Option<CompiledPage> = if hit {
            self.get_object(&record.object)
        } else {
            None
        };
        let compiled = compiled?;
        self.images
            .replay(&page.source.to_string_lossy(), &record.images);
        self.current
            .lock()
            .expect("index")
            .pages
            .insert(key, record.clone());
        Some(compiled)
    }

    fn store_page(&self, page: &Page, compiled: &CompiledPage, inputs: &BTreeSet<String>) {
        let Ok(bytes) = serde_json::to_vec(compiled) else {
            return;
        };
        let Some(object) = self.put_object(&bytes) else {
            return;
        };
        let (inputs, images) = self.page_inputs(page, inputs);
        let reads = self
            .content
            .as_ref()
            .map(|c| c.reads(&page.html_file))
            .unwrap_or_default();
        let record = PageRecord {
            object,
            inputs,
            reads_digest: self.content_digest(&reads),
            reads,
            images,
        };
        self.current
            .lock()
            .expect("index")
            .pages
            .insert(self.page_key(page), record);
    }

    fn module(&self, path: &str, source: &str) -> Option<CachedModule> {
        let key = digest_str(&format!("{}\n{path}\n{source}", self.compiler));
        let object = self.previous.modules.get(&key)?;
        let m: CachedModule = self.get_object(object)?;
        self.current
            .lock()
            .expect("index")
            .modules
            .insert(key, object.clone());
        self.stats.lock().expect("stats").module_hits += 1;
        Some(m)
    }

    fn store_module(&self, path: &str, source: &str, module: &CachedModule) {
        let key = digest_str(&format!("{}\n{path}\n{source}", self.compiler));
        let Ok(bytes) = serde_json::to_vec(module) else {
            return;
        };
        if let Some(object) = self.put_object(&bytes) {
            self.current
                .lock()
                .expect("index")
                .modules
                .insert(key, object);
        }
    }

    fn bundle(&self, name: &str, request: &str) -> Option<krate_bundler::BundleOutput> {
        let key = digest_str(&format!("{}\n{name}\n{request}", self.compiler));
        let record = self.previous.bundles.get(&key)?;
        if !self.inputs_valid(&record.inputs) {
            return None;
        }
        let out = self.get_object(&record.object)?;
        self.current
            .lock()
            .expect("index")
            .bundles
            .insert(key, record.clone());
        self.stats.lock().expect("stats").bundle_hits += 1;
        Some(out)
    }

    fn store_bundle(&self, name: &str, request: &str, output: &krate_bundler::BundleOutput) {
        let key = digest_str(&format!("{}\n{name}\n{request}", self.compiler));
        let Ok(bytes) = serde_json::to_vec(output) else {
            return;
        };
        let Some(object) = self.put_object(&bytes) else {
            return;
        };
        let inputs = output
            .watch_files
            .iter()
            .filter_map(|f| Some((f.clone(), self.digest(Path::new(f))?)))
            .collect();
        self.current
            .lock()
            .expect("index")
            .bundles
            .insert(key, BundleRecord { object, inputs });
    }
}

/// What every record of a build depends on: this compiler binary, the
/// runtime it builds against, the installed packages (lockfiles and
/// package.json) and the resolved configuration.
pub fn identity(root: &Path, runtime_dist: &Path, config: &krate_config::Config) -> String {
    let mut h = blake3::Hasher::new();
    h.update(&VERSION.to_le_bytes());
    // The compiler itself: its version and binary (by size and
    // modification time; hashing a debug binary would cost more than the
    // build it saves).
    h.update(env!("CARGO_PKG_VERSION").as_bytes());
    if let Ok(exe) = std::env::current_exe()
        && let Ok(meta) = std::fs::metadata(&exe)
    {
        h.update(&meta.len().to_le_bytes());
        if let Ok(t) = meta.modified()
            && let Ok(d) = t.duration_since(std::time::UNIX_EPOCH)
        {
            h.update(&d.as_nanos().to_le_bytes());
        }
    }
    for f in [
        runtime_dist.join("krate-features.json"),
        root.join("package.json"),
        root.join("pnpm-lock.yaml"),
        root.join("package-lock.json"),
        root.join("yarn.lock"),
        root.join("bun.lock"),
    ] {
        h.update(f.to_string_lossy().as_bytes());
        h.update(file_digest(&f).unwrap_or_default().as_bytes());
    }
    h.update(runtime_dist.to_string_lossy().as_bytes());
    h.update(format!("{config:?}").as_bytes());
    h.update(root.to_string_lossy().as_bytes());
    h.finalize().to_hex().to_string()
}

/// Whether the cache is turned off (`KRATE_NO_BUILD_CACHE` set to a
/// value).
pub fn disabled() -> bool {
    std::env::var("KRATE_NO_BUILD_CACHE").is_ok_and(|v| !v.is_empty())
}
