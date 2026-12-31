//! The build cache (`.krate/cache/build`): compiled pages, compiled
//! modules and bundles from earlier builds, reused while what they were
//! made from is unchanged.
//!
//! ```text
//! packs/<name>.pack        content-addressed records, one append-only
//!                          file per build (see [`crate::packs`])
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
//! Under the additional writer lock, finish retires unreferenced packs
//! and removes them after another successful generation. Failed builds
//! leave packs for the next sweep without advancing the generation.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use krate_bundler::app::CompiledPage;
use krate_bundler::{BuildCache, CachedModule, Page};
use serde::{Deserialize, Serialize};

use crate::content::{ContentProvider, Reads};
use crate::images::{Images, Job};
use crate::markdown::MarkdownEnv;
use crate::overlay::Overlays;
use crate::packs::{Object, Packs, Segments};

/// Bump when the record format or what records mean changes.
const VERSION: u32 = 7;
const MISSING: &str = "missing";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct PageRecord {
    object: Object,
    /// (path, digest) of every file read.
    inputs: Vec<(String, String)>,
    reads: Reads,
    reads_digest: String,
    images: Vec<Job>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct BundleRecord {
    object: Object,
    inputs: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Index {
    version: u32,
    compiler: String,
    pages: BTreeMap<String, PageRecord>,
    modules: BTreeMap<String, Object>,
    bundles: BTreeMap<String, BundleRecord>,
    segments: Segments,
    /// Packs no longer referenced, and the build that dropped them.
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
    packs: Packs,
    compiler: String,
    previous: Index,
    current: Mutex<Index>,
    digests: Mutex<HashMap<PathBuf, Option<String>>>,
    content: Option<Arc<ContentProvider>>,
    images: Arc<Images>,
    markdown: Arc<MarkdownEnv>,
    overlays: Option<Arc<Overlays>>,
    builtin_inputs: Mutex<BTreeMap<String, BTreeSet<String>>>,
    // A missing lazy import has no file digest to invalidate when it appears.
    unresolved_importers: Mutex<BTreeSet<PathBuf>>,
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
    ///
    /// Records this cache stored that read one of them go too. Digests are
    /// taken when a record is stored, so a file written after the build read
    /// it has the new digest there, for output made from the old contents.
    pub fn forget(&self, paths: &[PathBuf]) {
        let mut d = self.digests.lock().expect("digests");
        for p in paths {
            d.remove(p);
        }
        drop(d);
        let changed = |(input, _): &(String, String)| paths.iter().any(|p| p == Path::new(input));
        let mut current = self.current.lock().expect("index");
        current.pages.retain(|_, r| !r.inputs.iter().any(changed));
        current.bundles.retain(|_, r| !r.inputs.iter().any(changed));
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
        overlays: Option<Arc<Overlays>>,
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
            previous.segments.clear();
        }
        let packs = Packs::open(
            dir.join("packs"),
            previous.segments.clone(),
            previous
                .pages
                .values()
                .map(|r| &r.object)
                .chain(previous.modules.values())
                .chain(previous.bundles.values().map(|r| &r.object)),
        );
        let current = Index {
            version: VERSION,
            compiler: identity.clone(),
            generation: previous.generation.saturating_add(1),
            ..Default::default()
        };
        DiskCache {
            dir,
            packs,
            compiler: identity,
            previous,
            current: Mutex::new(current),
            digests: Mutex::default(),
            content,
            images,
            markdown,
            overlays,
            builtin_inputs: Mutex::default(),
            unresolved_importers: Mutex::default(),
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
        let text = self.overlays.as_ref().and_then(|o| o.get(path));
        let d = text.map_or_else(|| file_digest(path), |t| Some(digest_str(&t)));
        self.digests
            .lock()
            .expect("digests")
            .insert(path.to_path_buf(), d.clone());
        d
    }

    /// The digest of a file as read before, if it was. None for a file an
    /// overlay stands in for: that one is not the file's.
    pub(crate) fn known_digest(&self, path: &Path) -> Option<blake3::Hash> {
        if self
            .overlays
            .as_ref()
            .is_some_and(|o| o.get(path).is_some())
        {
            return None;
        }
        let all = self.digests.lock().expect("digests");
        blake3::Hash::from_hex(all.get(path)?.as_ref()?).ok()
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

    fn read_object<T: for<'de> Deserialize<'de>>(&self, object: &Object) -> Option<T> {
        serde_json::from_slice(&self.packs.get(object)?).ok()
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
        // On Unix a child forked by another thread can hold a duplicate
        // until exec. Release the lock explicitly even on an early return.
        struct Writer(std::fs::File);
        impl Drop for Writer {
            fn drop(&mut self) {
                let _ = self.0.unlock();
            }
        }
        let _writer = Writer(lock);
        let mut current = self.current.lock().expect("index");
        let index = &mut *current;
        let mut live: Vec<&mut Object> = index
            .pages
            .values_mut()
            .map(|r| &mut r.object)
            .chain(index.modules.values_mut())
            .chain(index.bundles.values_mut().map(|r| &mut r.object))
            .collect();
        let Some(segments) = self.packs.finish(&mut live) else {
            return;
        };
        index.segments = segments;
        // A failed build can leave packs that never appeared in an index.
        let referenced: BTreeSet<&str> = index.segments.values().map(String::as_str).collect();
        let mut expired = Vec::new();
        for (name, path) in self.packs.files() {
            if referenced.contains(name.as_str()) {
                continue;
            }
            let retired = self.previous.retired.get(&name);
            if retired.is_some_and(|g| *g < index.generation) {
                expired.push(path);
            } else {
                index.retired.insert(name, index.generation);
            }
        }
        let written = crate::precompress::write_atomic_with(&self.dir.join("index.json"), |w| {
            serde_json::to_writer(w, &*index).map_err(std::io::Error::other)
        });
        if written.is_ok() {
            for path in expired {
                let _ = std::fs::remove_file(path);
            }
            // Records of versions before the packs, one file each.
            let _ = std::fs::remove_dir_all(self.dir.join("objects"));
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
            self.read_object(&record.object)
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
        let mut unresolved = compiled
            .diagnostics
            .iter()
            .filter(|d| d.code.as_str() == "KR1002")
            .peekable();
        if unresolved.peek().is_some() {
            self.unresolved_importers
                .lock()
                .expect("importers")
                .extend(unresolved.map(|d| PathBuf::from(&d.file)));
            return;
        }
        let Ok(bytes) = serde_json::to_vec(compiled) else {
            return;
        };
        let Some(object) = self.packs.put(&bytes) else {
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
        let m: CachedModule = self.read_object(object)?;
        self.current
            .lock()
            .expect("index")
            .modules
            .insert(key, *object);
        self.stats.lock().expect("stats").module_hits += 1;
        Some(m)
    }

    fn store_module(&self, path: &str, source: &str, module: &CachedModule) {
        let key = digest_str(&format!("{}\n{path}\n{source}", self.compiler));
        let Ok(bytes) = serde_json::to_vec(module) else {
            return;
        };
        if let Some(object) = self.packs.put(&bytes) {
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
        let out = self.read_object(&record.object)?;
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
        {
            let unresolved = self.unresolved_importers.lock().expect("importers");
            if !unresolved.is_empty()
                && output
                    .watch_files
                    .iter()
                    .any(|f| unresolved.contains(Path::new(f)))
            {
                return;
            }
        }
        let Ok(bytes) = serde_json::to_vec(output) else {
            return;
        };
        let Some(object) = self.packs.put(&bytes) else {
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

/// Adds the compiler itself to `h`: its version and binary (by size and
/// modification time; hashing a debug binary would cost more than the
/// build it saves).
pub(crate) fn hash_compiler(h: &mut blake3::Hasher) {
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
}

/// What every record of a build depends on: this compiler binary, the
/// runtime it builds against, the installed packages (lockfiles and
/// package.json) and the resolved configuration.
pub fn identity(root: &Path, runtime_dist: &Path, config: &krate_config::Config) -> String {
    let mut h = blake3::Hasher::new();
    h.update(&VERSION.to_le_bytes());
    hash_compiler(&mut h);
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

/// Why the project's build cache should be cleared: another compiler wrote
/// it, or its index cannot be read. None when it is usable or missing. A
/// build with such a cache works (it starts over), but what the other
/// compiler left takes up space.
pub fn stale(root: &Path) -> Option<String> {
    let dir = root.join(".krate/cache/build");
    #[derive(Deserialize)]
    struct Stamp {
        krate: String,
    }
    if let Ok(data) = std::fs::read(dir.join("stamp.json"))
        && let Ok(stamp) = serde_json::from_slice::<Stamp>(&data)
    {
        return Some(format!(
            "it holds entries of krate v{} written in Go",
            stamp.krate
        ));
    }
    #[derive(Deserialize)]
    struct Head {
        version: u32,
    }
    match serde_json::from_slice::<Head>(&std::fs::read(dir.join("index.json")).ok()?) {
        Ok(h) if h.version == VERSION => None,
        Ok(h) => Some(format!(
            "cache format {}, this version uses {VERSION}",
            h.version
        )),
        Err(_) => Some("its index cannot be read".into()),
    }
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
    fn a_cache_of_another_compiler_is_stale() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join(".krate/cache/build");
        assert_eq!(stale(t.path()), None);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(stale(t.path()), None);
        let index = |text: &str| std::fs::write(dir.join("index.json"), text).unwrap();
        index(
            &serde_json::to_string(&Index {
                version: VERSION,
                ..Default::default()
            })
            .unwrap(),
        );
        assert_eq!(stale(t.path()), None);
        index(r#"{"version":1,"compiler":""}"#);
        assert!(stale(t.path()).unwrap().contains("cache format 1"));
        index("{");
        assert!(stale(t.path()).unwrap().contains("cannot be read"));
        std::fs::write(dir.join("stamp.json"), r#"{"krate":"0.5.0","schema":"9"}"#).unwrap();
        assert!(stale(t.path()).unwrap().contains("v0.5.0"));
    }

    /// A page's file is written after the page was compiled and before its
    /// record is stored: the record names the new file for the old page.
    #[test]
    fn a_record_of_a_file_that_changed_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let cfg = krate_config::Config::default_for(root);
        let images = Arc::new(Images::new(root, &root.join("public"), &cfg));
        let registry = Arc::new(krate_highlight::Registry::new());
        let markdown = Arc::new(MarkdownEnv::new(&cfg, root, registry, None));
        let cache = DiskCache::open(root, "one".into(), None, images, markdown, None);
        let source = root.join("index.tsx");
        std::fs::write(&source, "new").unwrap();
        let page = Page {
            route: "/".into(),
            slug: "index".into(),
            source: source.clone(),
            layouts: Vec::new(),
            errors: Vec::new(),
            html_file: "index.html".into(),
            props: None,
            pattern: None,
        };
        let key = cache.page_key(&page);
        let record = PageRecord {
            inputs: cache
                .page_inputs(&page, &[source.to_string_lossy().into_owned()].into())
                .0,
            ..Default::default()
        };
        assert!(cache.inputs_valid(&record.inputs));
        let stored = || cache.current.lock().unwrap().pages.contains_key(&key);
        cache
            .current
            .lock()
            .unwrap()
            .pages
            .insert(key.clone(), record);
        cache.forget(&[root.join("other.tsx")]);
        assert!(stored());
        cache.forget(&[source]);
        assert!(!stored());
    }

    #[test]
    fn sweeps_abandoned_packs_across_identity_changes() {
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
        let open = |id: &str| {
            DiskCache::open(
                root,
                id.into(),
                None,
                images.clone(),
                markdown.clone(),
                None,
            )
        };
        let keep = |cache: &DiskCache, text: &str| {
            let object = cache.packs.put(text.as_bytes()).unwrap();
            let index = &mut cache.current.lock().unwrap().modules;
            index.insert(text.into(), object);
        };
        let files = |cache: &DiskCache| -> BTreeSet<String> {
            cache.packs.files().into_iter().map(|(n, _)| n).collect()
        };
        let legacy = root.join(".krate/cache/build/objects/ab");
        std::fs::create_dir_all(&legacy).unwrap();
        let first = open("one");
        keep(&first, "old");
        first.finish();
        assert!(!legacy.exists());
        let old = files(&first);
        assert_eq!(old.len(), 1);

        // Never indexed: a build that failed after storing it.
        let failed = open("one");
        keep(&failed, "abandoned");
        drop(failed);
        let second = open("two");
        assert!(second.previous.modules.is_empty());
        second.finish();
        let abandoned = files(&second);
        assert!(abandoned.is_superset(&old) && abandoned.len() == 2);

        // Without the writer lock nothing is swept or indexed.
        let interrupted = open("three");
        let writer = std::fs::File::options()
            .write(true)
            .open(first.dir.join("writer.lock"))
            .unwrap();
        writer.lock().unwrap();
        interrupted.finish();
        writer.unlock().unwrap();
        drop(writer);
        assert_eq!(files(&interrupted), abandoned);

        let third = open("three");
        keep(&third, "kept");
        third.finish();
        let left = files(&third);
        assert_eq!(left.len(), 1);
        assert!(left.is_disjoint(&abandoned));
        let object = open("three").previous.modules["kept"];
        assert_eq!(third.packs.get(&object).unwrap(), b"kept");
    }
}
