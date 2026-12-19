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
//! build. The project build lock covers stores through publication.
//! Under the additional writer lock, finish retires unreferenced objects
//! and removes them after another successful generation. Failed builds
//! leave objects for the next sweep without advancing the generation.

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
const VERSION: u32 = 3;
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
    /// Build state outside the page's inputs that its record depends on
    /// (what metadata route images contribute to heads).
    page_salt: Mutex<String>,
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
    /// Forgets the file digests read so far, so the next lookup reads the
    /// files again (a dev session calls it when files change).
    pub fn forget(&self, paths: &[PathBuf]) {
        let mut d = self.digests.lock().expect("digests");
        for p in paths {
            d.remove(p);
        }
    }

    /// Drops the record this cache stored for a page: a file it read
    /// changed while it compiled, so the record may name the new digest
    /// for output made from the old contents.
    pub fn drop_page(&self, page: &Page) {
        let key = self.page_key(page);
        self.current.lock().expect("index").pages.remove(&key);
    }

    /// Forgets every file digest read so far.
    pub fn forget_all(&self) {
        self.digests.lock().expect("digests").clear();
    }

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
        let mut previous = std::fs::read(dir.join("index.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Index>(&b).ok())
            .unwrap_or_default();
        if previous.version != VERSION || previous.compiler != identity {
            previous.pages.clear();
            previous.modules.clear();
            previous.bundles.clear();
        }
        let current = Index {
            version: VERSION,
            compiler: identity.clone(),
            generation: previous.generation.saturating_add(1),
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
            page_salt: Mutex::default(),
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
            "{}\n{}\n{}",
            self.compiler,
            self.page_salt.lock().expect("page salt"),
            serde_json::to_string(page).unwrap_or_default()
        ))
    }

    /// Sets the build state every page record depends on.
    pub fn set_page_salt(&self, salt: String) {
        *self.page_salt.lock().expect("page salt") = salt;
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
        // A failed build can leave objects that never appeared in an index.
        let mut expired = Vec::new();
        if let Ok(shards) = std::fs::read_dir(self.dir.join("objects")) {
            for shard in shards.flatten() {
                if !shard.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let Ok(files) = std::fs::read_dir(shard.path()) else {
                    continue;
                };
                for file in files.flatten() {
                    let path = file.path();
                    let Some(hash) = path.file_stem().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    if live.contains(hash)
                        || blake3::Hash::from_hex(hash).is_err()
                        || path != self.object_path(hash)
                    {
                        continue;
                    }
                    if self
                        .previous
                        .retired
                        .get(hash)
                        .is_some_and(|g| *g < index.generation)
                    {
                        expired.push(path);
                    } else {
                        index.retired.insert(hash.to_owned(), index.generation);
                    }
                }
            }
        }
        let Ok(bytes) = serde_json::to_vec(&index) else {
            return;
        };
        if crate::precompress::write_atomic(&self.dir.join("index.json"), &bytes).is_ok() {
            for path in expired {
                let _ = std::fs::remove_file(path);
            }
        }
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
        // A record stored earlier in this cache's life (a dev session
        // builds a page again after an edit or an eviction) comes first.
        let stored = self.current.lock().expect("index").pages.get(&key).cloned();
        let record = match &stored {
            Some(r) => r,
            None => self.previous.pages.get(&key)?,
        };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweeps_abandoned_objects_across_identity_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let cfg = krate_config::Config::default_for(root);
        let _lock = crate::Builder::for_project(root, cfg.clone())
            .lock()
            .unwrap();
        let images = Arc::new(Images::new(root, &root.join("public"), &cfg));
        let markdown = Arc::new(MarkdownEnv::new(
            &cfg,
            root,
            Arc::new(krate_highlight::Registry::new()),
            None,
        ));
        let open =
            |id: &str| DiskCache::open(root, id.into(), None, images.clone(), markdown.clone());
        let keep = |cache: &DiskCache, text: &str| {
            let hash = cache.put_object(text.as_bytes()).unwrap();
            cache
                .current
                .lock()
                .unwrap()
                .modules
                .insert(text.into(), hash.clone());
            cache.object_path(&hash)
        };
        let first = open("one");
        let old = keep(&first, "old");
        let reused = keep(&first, "reused");
        first.finish();

        let abandoned = keep(&open("one"), "abandoned");
        let second = open("two");
        assert!(second.previous.modules.is_empty());
        second.finish();
        assert!(old.exists() && abandoned.exists());

        let interrupted = open("three");
        let writer = std::fs::File::options()
            .write(true)
            .open(first.dir.join("writer.lock"))
            .unwrap();
        writer.lock().unwrap();
        interrupted.finish();
        drop(writer);
        assert!(old.exists() && abandoned.exists());

        let third = open("three");
        keep(&third, "reused");
        third.finish();
        assert!(reused.exists());
        assert!(!old.exists() && !abandoned.exists());
    }
}
