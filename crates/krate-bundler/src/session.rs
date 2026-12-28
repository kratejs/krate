//! What the builds of one dev session share: compiled modules, bundles and
//! rendered islands, reused by a later build when it would make the same.
//!
//! ```text
//! modules   by the key the disk cache uses: the source and every fact of
//!           other modules that compiling it reads
//! bundles   by the request, while every module the bundler loaded still
//!           gives the same code
//! renders   by the bytes of the script that renders the islands
//! ```
//!
//! A bundle is checked by its input, not by what changed. The build at hand
//! transforms the project's modules again (they are compiled by then, so
//! this costs little) and compares what the bundler would load with what it
//! loaded. An edit that leaves the code of a page's scripts as it was, one of
//! text that only the document has, keeps its bundles.
//!
//! Installed packages are not transformed: their files are compared by
//! digest, read again when a file's stamp changed. What an import resolves to
//! is not checked, so [`Session::forget_bundles`] has to be called when files
//! are added or removed.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use krate_diag::Diagnostic;
use krate_frontend::resolve::in_node_modules;
use sha2::Digest as _;

use crate::bundler::{BundleOutput, BundleRequest, Bundler, SourceTransform};
use crate::client::{AssetRoots, CompiledModule};
use crate::ssr::IslandResult;

/// Bundles kept, and the bytes of all of them.
const BUNDLES: usize = 96;
const BUNDLE_BYTES: usize = 96 << 20;
const RENDERS: usize = 64;
/// Versions kept of one module: an edit and its undo.
const MODULE_VERSIONS: usize = 2;

type Hash = [u8; 32];

fn digest_of(bytes: &[u8]) -> Hash {
    sha2::Sha256::digest(bytes).into()
}

/// What the bundler got for a file it loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Loaded {
    /// Of the file as the bundler read it.
    source: Hash,
    /// Of the code in its place, when the transform gave one.
    code: Option<Hash>,
}

#[derive(Debug)]
struct Bundle {
    name: String,
    request: String,
    loaded: BTreeMap<String, Loaded>,
    /// The package.json files the bundler may have read, with their digests.
    manifests: BTreeMap<PathBuf, Hash>,
    output: BundleOutput,
    bytes: usize,
}

/// A compiled module with the side output of compiling it.
#[derive(Clone, Debug)]
pub(crate) struct KeptModule {
    pub module: Arc<CompiledModule>,
    /// As in [`crate::cache::CachedModule`].
    pub signal_css: Option<String>,
    pub signal_nojs: Option<String>,
}

/// What tells that a file was written: its size, times and inode.
type Stamp = (u64, Option<std::time::SystemTime>, u64, i64, i64);

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let (inode, seconds, nanos) = {
        use std::os::unix::fs::MetadataExt;
        (meta.ino(), meta.ctime(), meta.ctime_nsec())
    };
    #[cfg(not(unix))]
    let (inode, seconds, nanos) = (0, 0, 0);
    Some((meta.len(), meta.modified().ok(), inode, seconds, nanos))
}

/// Whether a file was written so long ago that another write of it has other
/// times. Two writes at once can have the same.
fn settled(stamp: &Stamp) -> bool {
    const TICK: std::time::Duration = std::time::Duration::from_secs(2);
    let age = |t: std::time::SystemTime| t.elapsed().ok();
    stamp.1.and_then(age).is_some_and(|age| age > TICK)
}

/// Whether a bundled script reads nothing but itself: what it does is told
/// by its text. Built-ins that give no data of the machine do not count, nor
/// the `node:fs` that a render writes its result with, loaded when it is done.
fn stands_alone(bundle: &BundleOutput) -> bool {
    const PURE: &[&str] = &[
        "assert",
        "async_hooks",
        "buffer",
        "crypto",
        "events",
        "module",
        "path",
        "stream",
        "string_decoder",
        "url",
        "util",
    ];
    let pure = |name: &str| PURE.contains(&name.strip_prefix("node:").unwrap_or(name));
    bundle.files.iter().all(|f| {
        let own = |i: &String| bundle.file(i).is_some() || pure(i);
        let Ok(code) = std::str::from_utf8(&f.contents) else {
            return false;
        };
        // The bundler turns the `require` of CommonJS packages into a call of
        // `__require`, which the imports do not tell of.
        let required = |call: &str| {
            let name = call.trim_start().strip_prefix(['"', '\'']);
            name.and_then(|n| n.split(['"', '\'']).next())
                .is_some_and(pure)
        };
        f.imports.iter().all(own)
            && f.dynamic_imports.iter().all(|i| own(i) || i == "node:fs")
            && !code.contains("getBuiltinModule")
            && (!code.contains("createRequire(") || code.split("require(").skip(1).all(required))
    })
}

/// The state one dev session keeps between builds (`Send + Sync`).
#[derive(Debug, Default)]
pub struct Session {
    files: Mutex<HashMap<PathBuf, (Stamp, Hash)>>,
    bundles: Mutex<Vec<Arc<Bundle>>>,
    renders: Mutex<Vec<(Hash, Arc<BTreeMap<String, IslandResult>>)>>,
    modules: Mutex<HashMap<String, Vec<(Hash, KeptModule)>>>,
    /// The packages linked into the project, found by a walk of node_modules.
    asset_roots: Mutex<Option<AssetRoots>>,
    package_roots: Mutex<Option<Vec<String>>>,
    /// Raised by [`Session::forget_bundles`]: a bundle that was started
    /// before it is not kept.
    generation: AtomicU64,
    bundle_hits: AtomicU64,
    render_hits: AtomicU64,
}

/// How often a session had what a build asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionStats {
    pub bundle_hits: u64,
    pub render_hits: u64,
}

impl Session {
    pub fn stats(&self) -> SessionStats {
        SessionStats {
            bundle_hits: self.bundle_hits.load(Ordering::Relaxed),
            render_hits: self.render_hits.load(Ordering::Relaxed),
        }
    }

    /// These files were written. Their stamps may not tell: two writes of
    /// one size can have the same time.
    pub fn forget_files(&self, paths: &[PathBuf]) {
        let mut files = self.files.lock().expect("files");
        for p in paths {
            files.remove(p);
        }
    }

    /// Files were added or removed: imports may resolve to others.
    pub fn forget_bundles(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.bundles.lock().expect("bundles").clear();
        self.files.lock().expect("files").clear();
        *self.asset_roots.lock().expect("asset roots") = None;
        *self.package_roots.lock().expect("package roots") = None;
    }

    pub(crate) fn asset_roots(&self, find: impl FnOnce() -> AssetRoots) -> AssetRoots {
        let mut roots = self.asset_roots.lock().expect("asset roots");
        roots.get_or_insert_with(find).clone()
    }

    pub(crate) fn package_roots(&self, find: impl FnOnce() -> Vec<String>) -> Vec<String> {
        let mut roots = self.package_roots.lock().expect("package roots");
        roots.get_or_insert_with(find).clone()
    }

    /// The digest of a file, from its last read when its stamp is the same.
    fn digest(&self, path: &Path) -> Option<Hash> {
        // Before the read: a write in between gives another stamp.
        let now = stamp(path)?;
        if let Some((then, digest)) = self.files.lock().expect("files").get(path)
            && *then == now
        {
            return Some(*digest);
        }
        let digest = digest_of(&std::fs::read(path).ok()?);
        if settled(&now) {
            let mut files = self.files.lock().expect("files");
            files.insert(path.to_path_buf(), (now, digest));
        }
        Some(digest)
    }

    pub(crate) fn module(&self, path: &str, key: &str) -> Option<KeptModule> {
        let key = digest_of(key.as_bytes());
        let modules = self.modules.lock().expect("modules");
        let (_, m) = modules.get(path)?.iter().find(|(k, _)| *k == key)?;
        Some(m.clone())
    }

    pub(crate) fn store_module(&self, path: &str, key: &str, module: KeptModule) {
        let key = digest_of(key.as_bytes());
        let mut modules = self.modules.lock().expect("modules");
        let versions = modules.entry(path.to_owned()).or_default();
        versions.retain(|(k, _)| *k != key);
        if versions.len() >= MODULE_VERSIONS {
            versions.remove(0);
        }
        versions.push((key, module));
    }

    /// The bundle of `req`, made only when the session has none that is the
    /// same. `name` tells the bundles of a build apart.
    pub(crate) fn bundle(
        &self,
        name: &str,
        req: &BundleRequest,
        bundler: &dyn Bundler,
    ) -> Result<BundleOutput, Vec<Diagnostic>> {
        // Without a transform nothing tells what the bundler loaded.
        let Some(transform) = &req.transform else {
            return bundler.bundle(req);
        };
        let request = crate::cache::request_key(req);
        if let Some(found) = self.find(name, &request, transform.as_ref()) {
            self.bundle_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(found.output.clone());
        }
        let generation = self.generation.load(Ordering::SeqCst);
        let recorder = Arc::new(Recorder {
            inner: transform.clone(),
            loaded: Mutex::default(),
        });
        let mut recorded = req.clone();
        recorded.transform = Some(recorder.clone());
        let output = bundler.bundle(&recorded)?;
        drop(recorded);
        let loaded = std::mem::take(&mut *recorder.loaded.lock().expect("loaded"));
        if let Some(loaded) = loaded.whole()
            && output.warnings.iter().all(Diagnostic::is_warning)
        {
            self.keep(name, request, loaded, &output, generation);
        }
        Ok(output)
    }

    fn find(
        &self,
        name: &str,
        request: &str,
        transform: &dyn SourceTransform,
    ) -> Option<Arc<Bundle>> {
        let all: Vec<Arc<Bundle>> = {
            let bundles = self.bundles.lock().expect("bundles");
            let same = |b: &&Arc<Bundle>| b.name == name && b.request == request;
            bundles.iter().rev().filter(same).cloned().collect()
        };
        // What the bundler would load now, worked out once per file.
        let mut now: HashMap<&str, Option<Loaded>> = HashMap::new();
        let found = all.iter().find(|b| {
            b.loaded.iter().all(|(path, then)| {
                if is_package_file(path, then) {
                    return self.digest(Path::new(path)) == Some(then.source);
                }
                let now = now
                    .entry(path)
                    .or_insert_with(|| load_again(path, transform));
                // Code that is the same may be made from another source.
                now.as_ref().is_some_and(|now| match (now.code, then.code) {
                    (None, None) => now.source == then.source,
                    (a, b) => a == b,
                })
            }) && b
                .manifests
                .iter()
                .all(|(path, digest)| self.digest(path) == Some(*digest))
        })?;
        let mut bundles = self.bundles.lock().expect("bundles");
        if let Some(i) = bundles.iter().position(|b| Arc::ptr_eq(b, found)) {
            // Last is used last.
            let b = bundles.remove(i);
            bundles.push(b);
        }
        Some(found.clone())
    }

    fn keep(
        &self,
        name: &str,
        request: String,
        loaded: BTreeMap<String, Loaded>,
        output: &BundleOutput,
        generation: u64,
    ) {
        // A package file written while the bundler ran.
        let same = |(path, l): (&String, &Loaded)| {
            !is_package_file(path, l) || self.digest(Path::new(path)) == Some(l.source)
        };
        if !loaded.iter().all(same) {
            return;
        }
        let mut manifests = BTreeMap::new();
        let mut dirs = std::collections::BTreeSet::new();
        for path in loaded.keys() {
            let mut dir = Path::new(path).parent();
            while let Some(d) = dir.filter(|d| dirs.insert(d.to_path_buf())) {
                let manifest = d.join("package.json");
                if let Some(digest) = self.digest(&manifest) {
                    manifests.insert(manifest, digest);
                }
                dir = d.parent();
            }
        }
        let bytes = output.files.iter().map(|f| f.contents.len()).sum();
        let bundle = Arc::new(Bundle {
            name: name.to_owned(),
            request,
            loaded,
            manifests,
            output: output.clone(),
            bytes,
        });
        let mut bundles = self.bundles.lock().expect("bundles");
        if self.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        bundles.push(bundle);
        let mut total: usize = bundles.iter().map(|b| b.bytes).sum();
        while bundles.len() > BUNDLES || total > BUNDLE_BYTES && bundles.len() > 1 {
            total -= bundles.remove(0).bytes;
        }
    }

    /// What the script in `files` prints for its islands, from `run` when no
    /// build of the session ran the same script. One that reads more than
    /// itself is always run.
    pub(crate) fn render<E>(
        &self,
        bundle: &BundleOutput,
        run: impl FnOnce() -> Result<BTreeMap<String, IslandResult>, E>,
    ) -> Result<BTreeMap<String, IslandResult>, E> {
        if !stands_alone(bundle) {
            return run();
        }
        let mut hasher = sha2::Sha256::new();
        for f in &bundle.files {
            for part in [f.path.as_bytes(), &f.contents] {
                hasher.update((part.len() as u64).to_le_bytes());
                hasher.update(part);
            }
        }
        let key: Hash = hasher.finalize().into();
        {
            let mut renders = self.renders.lock().expect("renders");
            if let Some(i) = renders.iter().position(|(k, _)| *k == key) {
                let entry = renders.remove(i);
                let found = entry.1.clone();
                renders.push(entry);
                self.render_hits.fetch_add(1, Ordering::Relaxed);
                return Ok((*found).clone());
            }
        }
        let result = run()?;
        let mut renders = self.renders.lock().expect("renders");
        if renders.len() >= RENDERS {
            renders.remove(0);
        }
        renders.push((key, Arc::new(result.clone())));
        Ok(result)
    }
}

/// Whether a loaded file is one of an installed package, taken as it is.
fn is_package_file(path: &str, loaded: &Loaded) -> bool {
    loaded.code.is_none() && in_node_modules(path)
}

/// Whether the transform reads the file, and not the bundler.
fn reads_itself(path: &str) -> bool {
    krate_frontend::resolve::data_query(path).is_some()
        || crate::rolldown_backend::is_binary_asset_ext(path)
}

/// What the bundler would load for a file (as its plugin does).
fn load_again(path: &str, transform: &dyn SourceTransform) -> Option<Loaded> {
    let source = if reads_itself(path) {
        String::new()
    } else {
        let bytes = std::fs::read(path).ok()?;
        String::from_utf8(bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(&e.into_bytes()).into_owned())
    };
    let code = match transform.transform(path, &source) {
        None => None,
        Some(Ok(code)) => Some(digest_of(code.as_bytes())),
        Some(Err(_)) => return None,
    };
    Some(Loaded {
        source: digest_of(source.as_bytes()),
        code,
    })
}

#[derive(Default)]
struct Recorded {
    files: BTreeMap<String, Loaded>,
    /// A file was read twice and had changed, or nothing tells what the
    /// bundler read.
    partial: bool,
}

impl Recorded {
    fn whole(self) -> Option<BTreeMap<String, Loaded>> {
        (!self.partial).then_some(self.files)
    }
}

/// Notes what a transform gives the bundler.
struct Recorder {
    inner: Arc<dyn SourceTransform>,
    loaded: Mutex<Recorded>,
}

impl SourceTransform for Recorder {
    fn transform(&self, path: &str, source: &str) -> Option<Result<String, Vec<Diagnostic>>> {
        let out = self.inner.transform(path, source);
        let code = match &out {
            None => None,
            Some(Ok(code)) => Some(digest_of(code.as_bytes())),
            // The bundle fails.
            Some(Err(_)) => return out,
        };
        let loaded = Loaded {
            source: digest_of(source.as_bytes()),
            code,
        };
        let mut all = self.loaded.lock().expect("loaded");
        all.partial |= code.is_none() && reads_itself(path);
        if let Some(before) = all.files.get(path) {
            all.partial |= *before != loaded;
        } else {
            all.files.insert(path.to_owned(), loaded);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundler::Platform;

    /// Loads files as the bundler's plugin does; the bundle is their code.
    struct Fake {
        files: Vec<PathBuf>,
        runs: AtomicU64,
        /// Called once the files are loaded.
        then: Box<dyn Fn() + Send + Sync>,
    }

    impl Bundler for Fake {
        fn bundle(&self, req: &BundleRequest) -> Result<BundleOutput, Vec<Diagnostic>> {
            self.runs.fetch_add(1, Ordering::Relaxed);
            let mut contents = Vec::new();
            for f in &self.files {
                let source = std::fs::read_to_string(f).unwrap();
                let transform = req.transform.as_ref().unwrap();
                match transform.transform(&f.to_string_lossy(), &source) {
                    Some(code) => contents.extend(code?.into_bytes()),
                    None => contents.extend(source.into_bytes()),
                }
            }
            (self.then)();
            Ok(BundleOutput {
                files: vec![file("a.js", &contents, &[], &[])],
                ..Default::default()
            })
        }
    }

    fn file(
        path: &str,
        contents: &[u8],
        imports: &[&str],
        dynamic: &[&str],
    ) -> crate::bundler::OutputFile {
        let own = |all: &[&str]| all.iter().map(|s| (*s).to_owned()).collect();
        crate::bundler::OutputFile {
            path: path.into(),
            contents: contents.to_vec(),
            kind: crate::bundler::FileKind::Asset,
            imports: own(imports),
            dynamic_imports: own(dynamic),
            modules: Vec::new(),
            names: String::new(),
        }
    }

    /// Project files without what follows `//`; packages as they are.
    struct Uncomment;

    impl SourceTransform for Uncomment {
        fn transform(&self, path: &str, source: &str) -> Option<Result<String, Vec<Diagnostic>>> {
            let code = source.split("//").next().unwrap_or_default();
            (!in_node_modules(path)).then(|| Ok(code.to_owned()))
        }
    }

    struct Project {
        _dir: tempfile::TempDir,
        own: PathBuf,
        package: PathBuf,
        manifest: PathBuf,
        req: BundleRequest,
    }

    fn project() -> Project {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (own, package) = (root.join("own.js"), root.join("node_modules/p/index.js"));
        let manifest = root.join("node_modules/p/package.json");
        std::fs::create_dir_all(package.parent().unwrap()).unwrap();
        std::fs::write(&own, "one // a").unwrap();
        std::fs::write(&package, "pack1").unwrap();
        std::fs::write(&manifest, "{}").unwrap();
        let mut req = BundleRequest::new(Platform::Browser, root);
        req.transform = Some(Arc::new(Uncomment));
        Project {
            _dir: dir,
            own,
            package,
            manifest,
            req,
        }
    }

    impl Project {
        fn bundler(&self, then: impl Fn() + Send + Sync + 'static) -> Fake {
            Fake {
                files: vec![self.own.clone(), self.package.clone()],
                runs: AtomicU64::new(0),
                then: Box::new(then),
            }
        }
    }

    #[test]
    fn a_bundle_is_made_again_only_when_what_it_loads_changed() {
        let p = project();
        let bundler = p.bundler(|| {});
        let s = Session::default();
        let text = |name: &str| {
            let out = s.bundle(name, &p.req, &bundler).unwrap();
            let runs = bundler.runs.load(Ordering::Relaxed);
            (
                String::from_utf8(out.files[0].contents.clone()).unwrap(),
                runs,
            )
        };
        assert_eq!(text("client"), ("one pack1".into(), 1));
        assert_eq!(text("client"), ("one pack1".into(), 1));
        assert_eq!(text("islands"), ("one pack1".into(), 2), "another bundle");
        // Another source with the same code.
        std::fs::write(&p.own, "one // b").unwrap();
        assert_eq!(text("client"), ("one pack1".into(), 2));
        std::fs::write(&p.own, "two // b").unwrap();
        assert_eq!(text("client"), ("two pack1".into(), 3));
        // An undo finds the one before.
        std::fs::write(&p.own, "one // a").unwrap();
        assert_eq!(text("client"), ("one pack1".into(), 3));
        // A package file of the same size, told of or not.
        std::fs::write(&p.package, "pack2").unwrap();
        s.forget_files(std::slice::from_ref(&p.package));
        assert_eq!(text("client"), ("one pack2".into(), 4));
        std::fs::write(&p.package, "longer").unwrap();
        assert_eq!(text("client"), ("one longer".into(), 5));
        std::fs::write(&p.manifest, r#"{"sideEffects":false}"#).unwrap();
        assert_eq!(text("client"), ("one longer".into(), 6));
        // What imports resolve to may have changed.
        s.forget_bundles();
        assert_eq!(text("client"), ("one longer".into(), 7));
        std::fs::remove_file(&p.package).unwrap();
        let key = crate::cache::request_key(&p.req);
        assert!(s.find("client", &key, &Uncomment).is_none());
    }

    #[test]
    fn a_bundle_of_files_that_changed_meanwhile_is_not_kept() {
        let p = project();
        let s = Arc::new(Session::default());
        let kept = |bundler: Fake| {
            s.bundle("client", &p.req, &bundler).unwrap();
            s.bundle("client", &p.req, &bundler).unwrap();
            bundler.runs.load(Ordering::Relaxed) == 1
        };
        let package = p.package.clone();
        let n = AtomicU64::new(0);
        assert!(!kept(p.bundler(move || {
            let n = n.fetch_add(1, Ordering::Relaxed);
            std::fs::write(&package, format!("written while it runs {n}")).unwrap();
        })));
        let session = s.clone();
        assert!(!kept(p.bundler(move || session.forget_bundles())));
        assert!(kept(p.bundler(|| {})));
    }

    #[test]
    fn islands_render_once_unless_they_read_more_than_their_script() {
        let s = Session::default();
        let runs = std::cell::Cell::new(0);
        let render = |files: Vec<crate::bundler::OutputFile>| {
            let out = BundleOutput {
                files,
                ..Default::default()
            };
            let run = || -> Result<_, ()> {
                runs.set(runs.get() + 1);
                Ok(BTreeMap::new())
            };
            s.render(&out, run).unwrap();
            runs.get()
        };
        let entry = |code: &[u8]| file("e.mjs", code, &["c.mjs"], &["node:fs"]);
        let chunk = || file("c.mjs", b"chunk", &[], &[]);
        assert_eq!(render(vec![entry(b"1"), chunk()]), 1);
        assert_eq!(render(vec![entry(b"1"), chunk()]), 1);
        assert_eq!(render(vec![entry(b"2"), chunk()]), 2);
        let reads = || file("c.mjs", b"chunk", &["node:fs"], &[]);
        assert_eq!(render(vec![entry(b"1"), reads()]), 3);
        assert_eq!(render(vec![entry(b"1"), reads()]), 4);
        // Packages of CommonJS modules.
        let require = |name: &str| {
            let code =
                format!("const __require = createRequire(import.meta.url); __require({name})");
            file("c.mjs", code.as_bytes(), &["node:module"], &[])
        };
        assert_eq!(render(vec![entry(b"1"), require("\"util\"")]), 5);
        assert_eq!(render(vec![entry(b"1"), require("\"util\"")]), 5);
        for (i, name) in ["\"fs\"", "name"].into_iter().enumerate() {
            let before = 5 + 2 * i;
            assert_eq!(render(vec![entry(b"1"), require(name)]), before + 1);
            assert_eq!(render(vec![entry(b"1"), require(name)]), before + 2);
        }
        // A failure is tried again.
        let out = BundleOutput::default();
        assert_eq!(s.render(&out, || Err("no node")).unwrap_err(), "no node");
        assert!(s.render(&out, || Ok::<_, ()>(BTreeMap::new())).is_ok());
    }
}
