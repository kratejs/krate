//! Publishing a build as one generation.
//!
//! A build writes into a staging directory in the project's `.krate`, or next
//! to the output directory where there is none (same filesystem either way),
//! checks it, and only then swaps it in place of the
//! previous output. Until the swap the previous output is untouched, so a
//! failed build leaves it intact, and a reader never sees HTML from one
//! build next to assets of another.
//!
//! Safety rules:
//!
//! - The output may not be, or contain, a directory the build reads (the
//!   project root, its sources, pages or public files).
//! - A previous output is only replaced when it carries the marker a Krate
//!   build writes (`.krate/publish.json`, or the older
//!   `.krate/manifest.json`), or is empty. Anything else fails with a
//!   diagnostic unless [`PublishOptions::replace_unmarked`] is set.
//! - Only files a previous build wrote are removed. `.krate/publish.json`
//!   lists them; every other file of the previous output (a `.git`
//!   directory for gh-pages, a `CNAME`, anything copied in by hand) is
//!   carried into the new generation unless the build writes a file of the
//!   same name. Without a file list (an older marker, or
//!   `replace_unmarked`) the top-level dotfiles and the names in
//!   [`PublishOptions::keep`] are carried over.
//!
//! The swap is atomic where the OS has an exchange rename (Linux
//! `renameat2(RENAME_EXCHANGE)`, macOS `renamex_np(RENAME_SWAP)`).
//! Elsewhere, and when the output is a mount point or a symlink, the
//! output is updated in place: the new files are renamed over the old
//! ones one by one, then the files the previous list names and the new one
//! does not are removed. A symlinked output is never replaced by a
//! directory.
//!
//! Concurrency: a lock file (`.krate/publish-<name>.lock` beside the output,
//! or `.krate-<name>.lock` where there is no `.krate`) serializes builds
//! into the same output for the whole generation. Once the lock is held,
//! staging directories that an interrupted build left
//! (`.<name>.next-*`, `.<name>.prev-*`) are removed: nothing else can be
//! using them. That sweep is the cleanup for a build killed by a signal,
//! so no process-wide signal handler is installed.

use std::collections::BTreeSet;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use krate_diag::Diagnostic;

/// The marker and file list of a published generation, relative to it.
pub const MARKER: &str = ".krate/publish.json";
/// The manifest earlier Krate builds wrote; also accepted as a marker.
const LEGACY_MARKER: &str = ".krate/manifest.json";

/// How a generation may replace the previous output.
#[derive(Clone, Debug, Default)]
pub struct PublishOptions {
    /// Directories the output may not be, contain, or be inside of (the
    /// project root is checked only for being or containing the output's
    /// parent chain, see [`check_target`]).
    pub protected: Vec<PathBuf>,
    /// Directories the output may not be inside of (pages and public).
    pub not_inside: Vec<PathBuf>,
    /// Replace an existing output that has no Krate marker.
    pub replace_unmarked: bool,
    /// Top-level names carried over when the previous output has no file
    /// list (dotfiles always are).
    pub keep: Vec<String>,
    /// The base path pages are served under ("" or "/docs"), for the
    /// reference check.
    pub base_path: String,
}

/// How a generation was published.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Published {
    /// There was no previous output.
    Created,
    /// Exchanged with the previous output in one atomic rename.
    Swapped,
    /// Two renames (the OS has no exchange rename).
    Renamed,
    /// Written into the existing output file by file.
    InPlace,
}

/// A generation being built.
#[derive(Debug)]
pub struct Generation {
    target: PathBuf,
    staging: PathBuf,
    opts: PublishOptions,
    published: bool,
    /// Held for the life of the generation.
    _lock: std::fs::File,
}

/// The paths a generation uses beside its target.
struct Siblings {
    parent: PathBuf,
    name: String,
}

impl Siblings {
    fn of(target: &Path) -> Result<Self, Vec<Diagnostic>> {
        let parent = target.parent().filter(|p| !p.as_os_str().is_empty());
        let (Some(parent), Some(name)) = (parent, target.file_name()) else {
            return Err(vec![Diagnostic::error(format!(
                "the output directory {} has no parent directory",
                target.display()
            ))]);
        };
        Ok(Siblings {
            parent: parent.to_path_buf(),
            name: name.to_string_lossy().into_owned(),
        })
    }

    /// In the project's `.krate`, which its .gitignore names; a build into
    /// some other directory has none.
    fn lock(&self) -> PathBuf {
        let state = self.parent.join(".krate");
        if state.is_dir() {
            state.join(format!("publish-{}.lock", self.name))
        } else {
            self.parent.join(format!(".krate-{}.lock", self.name))
        }
    }

    /// Where the staging directories go: the project's `.krate`, which its
    /// .gitignore names, so that a build leaves the work tree clean while it
    /// runs. Beside the output where there is none, or it is on another
    /// filesystem (nothing can be renamed from there).
    fn staging_dir(&self) -> PathBuf {
        let state = self.parent.join(".krate");
        if state.is_dir() && same_filesystem(&state, &self.parent) {
            state
        } else {
            self.parent.clone()
        }
    }

    /// `<staging dir>/.<name>.<kind>-<pid>-<nanos>`: unique, on the output's
    /// filesystem.
    fn unique(&self, kind: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        self.staging_dir().join(format!(
            ".{}.{kind}-{}-{nanos}",
            self.name,
            std::process::id()
        ))
    }

    /// Staging directories of earlier builds into this target.
    fn stale(&self) -> Vec<PathBuf> {
        let prefixes = [
            format!(".{}.next-", self.name),
            format!(".{}.prev-", self.name),
        ];
        [self.parent.clone(), self.parent.join(".krate")]
            .iter()
            .filter_map(|dir| std::fs::read_dir(dir).ok())
            .flatten()
            .flatten()
            .filter(|e| {
                let n = e.file_name();
                let n = n.to_string_lossy();
                prefixes.iter().any(|p| n.starts_with(p.as_str()))
            })
            .map(|e| e.path())
            .collect()
    }
}

/// Whether a rename between two directories can work.
#[cfg(unix)]
fn same_filesystem(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let dev = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
    dev(a).is_some_and(|d| Some(d) == dev(b))
}

/// Whether a rename between two directories can work: `a`, inside `b`, is no
/// link to somewhere else.
#[cfg(not(unix))]
fn same_filesystem(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| krate_diag::paths::canonicalize(p).ok();
    real(a).zip(real(b)).is_some_and(|(a, b)| a.starts_with(b))
}

fn err(msg: impl Into<String>) -> Vec<Diagnostic> {
    vec![Diagnostic::error(msg)]
}

impl Generation {
    /// Starts a generation that will replace `target`: checks the target,
    /// takes the output lock (waiting for another build into the same
    /// output) and creates the staging directory.
    pub fn begin(target: &Path, opts: &PublishOptions) -> Result<Self, Vec<Diagnostic>> {
        let target = std::path::absolute(target).unwrap_or_else(|_| target.to_path_buf());
        let target = normalize(&target);
        check_target(&target, opts)?;
        let sib = Siblings::of(&target)?;
        std::fs::create_dir_all(&sib.parent)
            .map_err(|e| err(format!("cannot create {}: {e}", sib.parent.display())))?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(sib.lock())
            .map_err(|e| err(format!("cannot open {}: {e}", sib.lock().display())))?;
        lock.lock()
            .map_err(|e| err(format!("cannot lock {}: {e}", sib.lock().display())))?;
        // Holding the lock, no other build is using these.
        for stale in sib.stale() {
            let _ = std::fs::remove_dir_all(stale);
        }
        check_previous(&target, opts)?;
        let staging = sib.unique("next");
        std::fs::create_dir_all(&staging)
            .map_err(|e| err(format!("cannot create {}: {e}", staging.display())))?;
        Ok(Generation {
            target,
            staging,
            opts: opts.clone(),
            published: false,
            _lock: lock,
        })
    }

    /// Retire a wholly managed output under the publication lock. Leave
    /// mixed directories and symlink targets alone so a later build can
    /// still identify and preserve files the user added.
    pub fn clear_owned(target: &Path, opts: &PublishOptions) -> Result<(), Vec<Diagnostic>> {
        let generation = Self::begin(target, opts)?;
        let Previous::Directory {
            listed: Some(listed),
            symlink: false,
        } = check_previous(&generation.target, opts)?
        else {
            return Ok(());
        };
        let files = list_files(&generation.target)
            .map_err(|e| err(format!("reading {}: {e}", target.display())))?;
        if files.is_subset(&listed) {
            // Drop removes the old tree after the exchange.
            swap(&generation.staging, &generation.target)
                .ok_or_else(|| err(format!("cannot clear {}", target.display())))?;
        }
        Ok(())
    }

    /// Where the build writes.
    pub fn dir(&self) -> &Path {
        &self.staging
    }

    /// The output directory being replaced.
    pub fn target(&self) -> &Path {
        &self.target
    }

    /// Checks the staged output and swaps it in. On error nothing changes
    /// and the staging directory is removed.
    pub fn publish(self) -> Result<Published, Vec<Diagnostic>> {
        self.publish_with(|_| Ok(()))
    }

    /// [`Generation::publish`], calling `finish` on the staging directory
    /// once its file list (`.krate/publish.json`) is written and before it
    /// is swapped in: the last chance to rewrite a file the list names.
    pub fn publish_with(
        self,
        finish: impl FnOnce(&Path) -> io::Result<()>,
    ) -> Result<Published, Vec<Diagnostic>> {
        self.publish_with_files(|dir, _| finish(dir))
    }

    /// As publish_with, sharing the staged inventory with the finalizer.
    pub fn publish_with_files(
        self,
        finish: impl FnOnce(&Path, &BTreeSet<String>) -> io::Result<()>,
    ) -> Result<Published, Vec<Diagnostic>> {
        self.publish_with_generated(|_, _| Ok(()), |dir, files, ()| finish(dir, files))
    }

    /// Add final, reference-free documents after inventorying the ordinary
    /// output. The writer records only successfully created files and can
    /// pass their digests to the finalizer without rereading them.
    pub fn publish_with_generated<T>(
        mut self,
        generate: impl FnOnce(&Path, &mut BTreeSet<String>) -> io::Result<T>,
        finish: impl FnOnce(&Path, &BTreeSet<String>, T) -> io::Result<()>,
    ) -> Result<Published, Vec<Diagnostic>> {
        let mut new_files = list_files(&self.staging)
            .map_err(|e| err(format!("reading {}: {e}", self.staging.display())))?;
        let missing = missing_references_in_set(&self.staging, &new_files, &self.opts.base_path);
        if !missing.is_empty() {
            return Err(missing
                .into_iter()
                .map(|(page, url)| {
                    Diagnostic::error(format!(
                        "{page} references {url}, which the build did not write"
                    ))
                })
                .collect());
        }
        let generated = generate(&self.staging, &mut new_files)
            .map_err(|e| err(format!("writing generated pages: {e}")))?;
        new_files.insert(MARKER.to_owned());
        write_marker(&self.staging, &new_files)
            .map_err(|e| err(format!("writing the output marker: {e}")))?;
        finish(&self.staging, &new_files, generated)
            .map_err(|e| err(format!("finishing the output: {e}")))?;
        let previous = check_previous(&self.target, &self.opts)?;
        let how = match previous {
            Previous::Missing => {
                rename_retrying(&self.staging, &self.target)
                    .map_err(|e| err(format!("cannot publish {}: {e}", self.target.display())))?;
                Published::Created
            }
            Previous::Directory { listed, symlink } => {
                let swapped = if symlink {
                    None
                } else {
                    carry_over(
                        &self.target,
                        &self.staging,
                        listed.as_ref(),
                        &self.opts.keep,
                    )
                    .map_err(|e| {
                        err(format!(
                            "cannot keep the files of {}: {e}",
                            self.target.display()
                        ))
                    })?;
                    swap(&self.staging, &self.target)
                };
                match swapped {
                    Some(how) => {
                        // The staging path now holds the previous output.
                        drop(listed);
                        drop(new_files);
                        remove_tree(&self.staging);
                        how
                    }
                    None => {
                        in_place(&self.staging, &self.target, listed.as_ref(), &new_files)
                            .map_err(|e| {
                                err(format!(
                                    "cannot publish into {}: {e}",
                                    self.target.display()
                                ))
                            })?;
                        let _ = std::fs::remove_dir_all(&self.staging);
                        Published::InPlace
                    }
                }
            }
        };
        self.published = true;
        Ok(how)
    }
}

impl Drop for Generation {
    fn drop(&mut self) {
        if !self.published {
            let _ = std::fs::remove_dir_all(&self.staging);
        }
    }
}

/// Removes a directory tree, its files in parallel (a previous output
/// has thousands). Errors are ignored: what is left is swept by a later
/// build.
fn remove_tree(dir: &Path) {
    use rayon::prelude::*;
    // Do not retain millions of absolute paths while replacing a site.
    let unlink = |files: &mut Vec<PathBuf>| {
        let remove = |f: &PathBuf| {
            let _ = std::fs::remove_file(f);
        };
        if files.len() < 32 {
            files.iter().for_each(remove);
        } else {
            files.par_iter().for_each(remove);
        }
        files.clear();
    };
    let mut files = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    let mut levels = vec![0];
    let mut i = 0;
    let mut end = 1;
    while i < dirs.len() {
        if i == end {
            // Keep each small subtree hot while removing its files and
            // directory together. Avoid contending on one parent from
            // every logical CPU or retaining all the descendant paths.
            if dirs.len() - i >= 256 {
                remove_siblings(&dirs[i..]);
                break;
            }
            levels.push(i);
            end = dirs.len();
        }
        if let Ok(rd) = std::fs::read_dir(&dirs[i]) {
            for e in rd.flatten() {
                match e.file_type() {
                    Ok(t) if t.is_dir() => dirs.push(e.path()),
                    _ => files.push(e.path()),
                }
                if files.len() == 8192 {
                    unlink(&mut files);
                }
            }
        }
        i += 1;
    }
    unlink(&mut files);
    // A parent must wait for
    // every child. The breadth-first walk recorded the start of each level.
    for start in levels.into_iter().rev() {
        for d in &dirs[start..end] {
            let _ = std::fs::remove_dir(d);
        }
        end = start;
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Threads for file system work over a whole output.
fn file_workers() -> usize {
    let mut workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(6);
    for key in ["KRATE_BUILD_THREADS", "RAYON_NUM_THREADS"] {
        if let Some(n) = std::env::var(key)
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|n| *n > 0)
        {
            workers = workers.min(n);
        }
    }
    workers
}

fn remove_siblings(dirs: &[PathBuf]) {
    let workers = file_workers();
    let clear = |paths: &[PathBuf]| {
        for path in paths {
            let _ = std::fs::remove_dir_all(path);
        }
    };
    std::thread::scope(|scope| {
        let mut chunks = dirs.chunks(dirs.len().div_ceil(workers));
        let first = chunks.next().unwrap();
        for chunk in chunks {
            if std::thread::Builder::new()
                .name("krate-clean".into())
                .spawn_scoped(scope, move || clear(chunk))
                .is_err()
            {
                clear(chunk);
            }
        }
        clear(first);
    });
}

/// What is at the output path.
enum Previous {
    Missing,
    /// An empty, marked or (with `replace_unmarked`) any directory. With a
    /// file list, the files the build that wrote it published.
    Directory {
        listed: Option<BTreeSet<String>>,
        symlink: bool,
    },
}

fn check_previous(target: &Path, opts: &PublishOptions) -> Result<Previous, Vec<Diagnostic>> {
    let meta = match std::fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Previous::Missing),
        Err(e) => return Err(err(format!("cannot read {}: {e}", target.display()))),
    };
    let symlink = meta.file_type().is_symlink();
    if !target.is_dir() {
        return Err(vec![
            Diagnostic::error(format!(
                "the output path {} exists and is not a directory",
                target.display()
            ))
            .with_hint("set outDir to a directory the build may own"),
        ]);
    }
    // Current builds write both markers. Only a genuinely absent inventory
    // permits the legacy fallback, which cannot identify unlisted user files.
    let marker = target.join(MARKER);
    let metadata = std::fs::symlink_metadata(&marker);
    if !matches!(&metadata, Err(e) if e.kind() == io::ErrorKind::NotFound) {
        if metadata.is_ok_and(|m| m.is_file())
            && let Some(listed) = read_marker(target)
        {
            return Ok(Previous::Directory {
                listed: Some(listed),
                symlink,
            });
        }
        if !opts.replace_unmarked {
            return Err(vec![
                Diagnostic::error(format!(
                    "the output inventory {} is invalid or unreadable; the output was left as it is",
                    marker.display()
                ))
                .with_code("KR8020")
                .with_hint("restore the inventory or choose a new output directory; --replace-out-dir can discard unlisted files"),
            ]);
        }
    }
    let empty = std::fs::read_dir(target)
        .map(|mut d| d.next().is_none())
        .unwrap_or(false);
    if empty || target.join(LEGACY_MARKER).is_file() || opts.replace_unmarked {
        return Ok(Previous::Directory {
            listed: None,
            symlink,
        });
    }
    Err(vec![
        Diagnostic::error(format!(
            "the output directory {} has files but was not written by a Krate build; it was left as it is",
            target.display()
        ))
        .with_code("KR8020")
        .with_hint(
            "point outDir at a new or empty directory, or pass --replace-out-dir to let the build replace it (dotfiles are kept)",
        ),
    ])
}

/// Refuses an output that would replace a directory the build reads.
pub fn check_target(target: &Path, opts: &PublishOptions) -> Result<(), Vec<Diagnostic>> {
    let out = resolve(target);
    let refuse = |what: &Path, how: &str| {
        vec![
            Diagnostic::error(format!(
                "the output directory {} {how} {}; publishing would delete it",
                target.display(),
                what.display()
            ))
            // Go's code for an outDir that holds the project's sources.
            .with_code("KR8350")
            .with_hint("set outDir (or --out-dir) to a directory of its own, such as dist"),
        ]
    };
    if out.parent().is_none() {
        return Err(refuse(&out, "is the filesystem root, which contains"));
    }
    for p in &opts.protected {
        let p = resolve(p);
        if out == p {
            return Err(refuse(&p, "is"));
        }
        if p.starts_with(&out) {
            return Err(refuse(&p, "contains"));
        }
    }
    for p in &opts.not_inside {
        let p = resolve(p);
        if out.starts_with(&p) {
            return Err(refuse(&p, "is inside"));
        }
    }
    Ok(())
}

/// The real path of `p`: the longest existing prefix canonicalized (symlinks
/// resolved), the rest normalized.
fn resolve(p: &Path) -> PathBuf {
    let abs = normalize(&std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()));
    let mut rest = Vec::new();
    let mut cur = abs.as_path();
    loop {
        if let Ok(real) = krate_diag::paths::canonicalize(cur) {
            let mut out = real;
            for c in rest.iter().rev() {
                out.push(c);
            }
            return out;
        }
        match (cur.parent(), cur.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                cur = parent;
            }
            _ => return abs,
        }
    }
}

/// `.` and `..` removed lexically.
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// Every file under `dir`, relative, with `/`.
fn list_files(dir: &Path) -> io::Result<BTreeSet<String>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeSet<String>) -> io::Result<()> {
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            let ty = e.file_type()?;
            let p = e.path();
            if ty.is_dir() {
                walk(base, &p, out)?;
            } else {
                out.insert(rel(base, &p));
            }
        }
        Ok(())
    }
    let mut out = BTreeSet::new();
    walk(dir, dir, &mut out)?;
    Ok(out)
}

fn rel(base: &Path, p: &Path) -> String {
    p.strip_prefix(base)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

fn write_marker(dir: &Path, files: &BTreeSet<String>) -> io::Result<()> {
    use std::io::Write;
    #[derive(serde::Serialize)]
    struct Marker<'a> {
        version: u32,
        files: &'a BTreeSet<String>,
    }
    let path = dir.join(MARKER);
    std::fs::create_dir_all(path.parent().unwrap_or(dir))?;
    let mut writer = std::io::BufWriter::new(std::fs::File::create(path)?);
    serde_json::to_writer_pretty(&mut writer, &Marker { files, version: 1 })?;
    writer.write_all(b"\n")?;
    writer.flush()
}

/// The file list of a published generation.
fn read_marker(dir: &Path) -> Option<BTreeSet<String>> {
    #[derive(serde::Deserialize)]
    struct Marker {
        files: BTreeSet<String>,
    }
    // Parse straight into the sorted inventory. A JSON Value plus a
    // second copy of every path is expensive on large replacements.
    let text = std::fs::read(dir.join(MARKER)).ok()?;
    // Derived structs also accept arrays. Only an object can mark an output.
    if text.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return None;
    }
    serde_json::from_slice::<Marker>(&text)
        .ok()
        .map(|m| m.files)
}

/// Keep the original reachable even if staging is discarded or interrupted.
fn stage_kept(from: &Path, to: &Path) -> io::Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.is_dir() {
        std::fs::create_dir(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            stage_kept(&entry.path(), &to.join(entry.file_name()))?;
        }
        return std::fs::set_permissions(to, meta.permissions());
    }
    if meta.is_symlink() {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(std::fs::read_link(from)?, to);
        #[cfg(windows)]
        {
            use std::os::windows::fs::{FileTypeExt, symlink_dir, symlink_file};
            let link = if meta.file_type().is_symlink_dir() {
                symlink_dir
            } else {
                symlink_file
            };
            return link(std::fs::read_link(from)?, to);
        }
    }
    std::fs::hard_link(from, to).or_else(|e| {
        if meta.is_file() {
            std::fs::copy(from, to).map(|_| ())
        } else {
            Err(e)
        }
    })
}

/// Stages the files of the previous output that no build wrote in the
/// staging directory, unless the new build wrote the same path.
fn carry_over(
    old: &Path,
    staging: &Path,
    listed: Option<&BTreeSet<String>>,
    keep: &[String],
) -> io::Result<()> {
    match listed {
        Some(listed) => carry_unlisted(old, old, staging, listed),
        None => {
            for e in std::fs::read_dir(old)? {
                let e = e?;
                let name = e.file_name().to_string_lossy().into_owned();
                let dotfile = name.starts_with('.') && name != ".krate";
                if dotfile || keep.iter().any(|k| k.trim_matches('/') == name) {
                    let to = staging.join(&name);
                    if std::fs::symlink_metadata(&to).is_err() {
                        stage_kept(&e.path(), &to)?;
                    }
                }
            }
            Ok(())
        }
    }
}

fn carry_unlisted(
    base: &Path,
    dir: &Path,
    staging: &Path,
    listed: &BTreeSet<String>,
) -> io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let p = e.path();
        let r = rel(base, &p);
        if r == ".krate" || r.starts_with(".krate/") {
            continue;
        }
        let to = staging.join(&r);
        if e.file_type()?.is_dir() {
            let prefix = format!("{r}/");
            let has_listed = listed
                .range(prefix.clone()..)
                .next()
                .is_some_and(|f| f.starts_with(&prefix));
            if !has_listed && std::fs::symlink_metadata(&to).is_err() {
                stage_kept(&p, &to)?;
            } else {
                carry_unlisted(base, &p, staging, listed)?;
            }
        } else if !listed.contains(&r) && std::fs::symlink_metadata(&to).is_err() {
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            stage_kept(&p, &to)?;
        }
    }
    Ok(())
}

/// Exchanges `staging` and `target` atomically: None when the OS or the
/// filesystem cannot (the caller updates in place).
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn swap(staging: &Path, target: &Path) -> Option<Published> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, staging, CWD, target, RenameFlags::EXCHANGE)
        .ok()
        .map(|()| Published::Swapped)
}

/// Without an exchange rename: the previous output moved aside and the
/// staging directory moved in, retried while a file is busy (Windows).
#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn swap(staging: &Path, target: &Path) -> Option<Published> {
    let sib = Siblings::of(target).ok()?;
    let prev = sib.unique("prev");
    rename_retrying(target, &prev).ok()?;
    if rename_retrying(staging, target).is_err() {
        let _ = std::fs::rename(&prev, target);
        return None;
    }
    // The caller removes `staging`: put the previous output there.
    let _ = std::fs::rename(&prev, staging);
    Some(Published::Renamed)
}

/// Writes the staged files over the output one by one, then removes the
/// files the previous generation listed that the new one does not have.
fn in_place(
    staging: &Path,
    target: &Path,
    listed: Option<&BTreeSet<String>>,
    new_files: &BTreeSet<String>,
) -> io::Result<()> {
    for f in new_files {
        let to = target.join(f);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if to.is_dir() {
            std::fs::remove_dir_all(&to)?;
        }
        rename_retrying(&staging.join(f), &to)?;
    }
    if let Some(listed) = listed {
        for old in listed.difference(new_files) {
            let p = target.join(old);
            match std::fs::remove_file(&p) {
                Ok(()) => remove_empty_parents(target, &p),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

fn remove_empty_parents(root: &Path, file: &Path) {
    let mut dir = file.parent();
    while let Some(d) = dir {
        if d == root || !d.starts_with(root) || std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

/// A rename, retried a few times when the OS reports the file busy (a
/// scanner or an open handle on Windows).
fn rename_retrying(from: &Path, to: &Path) -> io::Result<()> {
    let mut delay = Duration::from_millis(20);
    for _ in 0..5 {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && cfg!(windows) => {
                std::thread::sleep(delay);
                delay *= 2;
            }
            Err(e) => return Err(e),
        }
    }
    std::fs::rename(from, to)
}

/// Scripts and stylesheets under `/assets/` (the build's own output) that
/// the staged pages load but the staged output lacks: (page, URL). Other
/// URLs may be served by something else and are not checked.
pub fn missing_references(dir: &Path) -> Vec<(String, String)> {
    missing_references_under(dir, "")
}

/// [`missing_references`] using an already-collected set of staged files:
/// avoids walking the output directory twice and replaces per-reference
/// `stat()` syscalls with in-memory set lookups.
fn missing_references_in_set(
    dir: &Path,
    files: &BTreeSet<String>,
    base_path: &str,
) -> Vec<(String, String)> {
    let base = base_path.trim_end_matches('/');
    let html_files: Vec<&String> = files
        .iter()
        .filter(|rel| !rel.starts_with(".krate/") && rel.ends_with(".html"))
        .collect();
    let check_one = |rel: &String| -> Vec<(String, String)> {
        let Ok(html) = std::fs::read_to_string(dir.join(rel)) else {
            return Vec::new();
        };
        let mut missing = Vec::new();
        for url in local_asset_urls(&html, base) {
            let path = url.split(['?', '#']).next().unwrap_or("");
            let path = path.strip_prefix(base).unwrap_or(path);
            let target = path.trim_start_matches('/');
            if !files.contains(target) {
                missing.push((rel.clone(), url));
            }
        }
        missing
    };
    if html_files.len() < 256 {
        return html_files.into_iter().flat_map(check_one).collect();
    }
    // Scoped threads: publication must not start the global Rayon pool,
    // which would outlive it.
    let chunk = html_files.len().div_ceil(file_workers());
    std::thread::scope(|scope| {
        let check_one = &check_one;
        let running: Vec<_> = html_files
            .chunks(chunk)
            .map(|files| {
                scope.spawn(move || -> Vec<(String, String)> {
                    files.iter().flat_map(|rel| check_one(rel)).collect()
                })
            })
            .collect();
        running
            .into_iter()
            .flat_map(|t| t.join().expect("checking references"))
            .collect()
    })
}

/// [`missing_references`] for pages served under a base path ("/docs"):
/// `/docs/assets/x.js` is the file `assets/x.js`.
pub fn missing_references_under(dir: &Path, base_path: &str) -> Vec<(String, String)> {
    let Ok(files) = list_files(dir) else {
        return Vec::new();
    };
    missing_references_in_set(dir, &files, base_path)
}

/// `src`/`href` values of a page that name a `.js`, `.mjs` or `.css` file
/// under `<base>/assets/`.
fn local_asset_urls(html: &str, base: &str) -> Vec<String> {
    let assets = format!("{base}/assets/");
    let mut out = Vec::new();
    for attr in ["src=\"", "href=\"", "data-krate-page=\""] {
        let mut rest = html;
        while let Some(i) = rest.find(attr) {
            rest = &rest[i + attr.len()..];
            let Some(end) = rest.find('"') else { break };
            let url = &rest[..end];
            let path = url.split(['?', '#']).next().unwrap_or("");
            if path.starts_with(&assets)
                && (path.ends_with(".js") || path.ends_with(".mjs") || path.ends_with(".css"))
                && !out.iter().any(|u| u == url)
            {
                out.push(url.to_owned());
            }
            rest = &rest[end..];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, text: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn publish(target: &Path, files: &[(&str, &str)], opts: &PublishOptions) -> Published {
        let g = Generation::begin(target, opts).unwrap_or_else(|e| panic!("{e:#?}"));
        for (f, t) in files {
            write(&g.dir().join(f), t);
        }
        g.publish().unwrap_or_else(|e| panic!("{e:#?}"))
    }

    fn opts(root: &Path) -> PublishOptions {
        PublishOptions {
            protected: vec![root.to_path_buf(), root.join("src")],
            not_inside: vec![root.join("src/pages"), root.join("public")],
            ..Default::default()
        }
    }

    fn project() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("src/pages/index.tsx"), "page");
        write(&t.path().join("public/a.txt"), "a");
        t
    }

    #[test]
    fn refuses_outputs_that_hold_the_project() {
        let t = project();
        let root = t.path();
        for bad in [
            root.to_path_buf(),
            root.join("src"),
            root.join("src/pages"),
            root.join("src/pages/out"),
            root.join("public/dist"),
            root.join("x/../src"),
            root.parent().unwrap().to_path_buf(),
            PathBuf::from("/"),
        ] {
            let e = Generation::begin(&bad, &opts(root)).expect_err(&bad.display().to_string());
            assert!(
                e[0].message.contains("publishing would delete it"),
                "{bad:?}: {e:#?}"
            );
            // Go's code for an outDir holding the sources.
            assert_eq!(e[0].code.as_str(), "KR8350");
        }
        assert_eq!(
            std::fs::read_to_string(root.join("src/pages/index.tsx")).unwrap(),
            "page"
        );
        // A symlink to the project is the project.
        #[cfg(unix)]
        {
            let link = root.parent().unwrap().join(format!(
                "{}-link",
                root.file_name().unwrap().to_string_lossy()
            ));
            std::os::unix::fs::symlink(root, &link).unwrap();
            let e = Generation::begin(&link, &opts(root));
            let _ = std::fs::remove_file(&link);
            assert!(e.is_err());
        }
        assert!(Generation::begin(&root.join("dist"), &opts(root)).is_ok());
    }

    #[test]
    fn cleanup_removes_wide_and_nested_siblings() {
        let t = project();
        let old = t.path().join("previous");
        write(&old.join("index.html"), "old");
        for n in 0..300 {
            write(&old.join(format!("r/{n}/a/b/index.html")), "old");
        }
        write(&t.path().join("other"), "keep");
        remove_tree(&old);
        assert!(!old.exists());
        assert!(t.path().join("other").is_file());
    }

    #[test]
    fn malformed_inventory_does_not_authorize_replacement() {
        let t = project();
        let out = t.path().join("dist");
        write(&out.join(LEGACY_MARKER), "{}");
        write(&out.join("CNAME"), "example.com");
        let mut o = opts(t.path());
        assert!(Generation::begin(&out, &o).is_ok());
        for text in [
            r#"[["a"]]"#,
            r#"{"files":["index.html",null]}"#,
            r#"{"files":{}}"#,
        ] {
            write(&out.join(MARKER), text);
            assert!(read_marker(&out).is_none());
            let e = Generation::begin(&out, &o).expect_err("invalid inventory");
            assert_eq!(e[0].code.as_str(), "KR8020");
        }
        assert_eq!(
            std::fs::read_to_string(out.join("CNAME")).unwrap(),
            "example.com"
        );
        o.replace_unmarked = true;
        assert!(Generation::begin(&out, &o).is_ok());
        write(&out.join(MARKER), r#" {"version":1,"files":["b","a"]}"#);
        assert_eq!(
            read_marker(&out).unwrap().into_iter().collect::<Vec<_>>(),
            ["a", "b"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn dangling_inventory_link_does_not_authorize_legacy_replacement() {
        let t = project();
        let out = t.path().join("dist");
        write(&out.join(LEGACY_MARKER), "{}");
        std::os::unix::fs::symlink("absent", out.join(MARKER)).unwrap();
        assert!(Generation::begin(&out, &opts(t.path())).is_err());
    }

    #[test]
    fn refuses_to_replace_an_unmarked_directory() {
        let t = project();
        let out = t.path().join("dist");
        write(&out.join("notes.txt"), "mine");
        let e = Generation::begin(&out, &opts(t.path())).expect_err("unmarked");
        assert!(
            e[0].message.contains("not written by a Krate build"),
            "{e:#?}"
        );
        assert_eq!(
            std::fs::read_to_string(out.join("notes.txt")).unwrap(),
            "mine"
        );
        // Allowed: the dotfiles are kept, the rest replaced.
        write(&out.join(".git/HEAD"), "ref");
        let mut o = opts(t.path());
        o.replace_unmarked = true;
        publish(&out, &[("index.html", "new")], &o);
        assert!(!out.join("notes.txt").exists());
        assert_eq!(
            std::fs::read_to_string(out.join(".git/HEAD")).unwrap(),
            "ref"
        );
        // An empty directory is fine.
        let empty = t.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        publish(&empty, &[("index.html", "x")], &opts(t.path()));
    }

    #[test]
    fn failed_swap_preserves_unlisted_files() {
        let t = project();
        let out = t.path().join("dist");
        let o = opts(t.path());
        publish(&out, &[("index.html", "old")], &o);
        write(&out.join(".git/HEAD"), "ref");
        write(&out.join("CNAME"), "example.com");
        for listed in [read_marker(&out), None] {
            let fail = || -> io::Result<()> {
                let g = Generation::begin(&out, &o).unwrap();
                carry_over(&out, g.dir(), listed.as_ref(), &["CNAME".into()])?;
                assert!(g.dir().join(".git/HEAD").exists());
                Err(io::Error::other("injected swap failure"))
            };
            assert_eq!(fail().unwrap_err().to_string(), "injected swap failure");
            assert_eq!(
                std::fs::read_to_string(out.join(".git/HEAD")).unwrap(),
                "ref"
            );
            assert_eq!(
                std::fs::read_to_string(out.join("CNAME")).unwrap(),
                "example.com"
            );
        }
    }

    #[test]
    fn protects_configured_public_tree() {
        let t = project();
        let mut cfg = crate::app::AppConfig::for_project(t.path(), "runtime");
        cfg.public_dir = Some(t.path().join("static/public"));
        for path in ["static", "static/public", "static/public/out"] {
            assert!(check_target(&t.path().join(path), &cfg.publish_options()).is_err());
        }
    }

    #[test]
    fn keeps_files_no_build_wrote() {
        let t = project();
        let out = t.path().join("dist");
        let o = opts(t.path());
        assert_eq!(
            publish(&out, &[("index.html", "1"), ("old/index.html", "1")], &o),
            Published::Created
        );
        write(&out.join(".git/HEAD"), "ref");
        write(&out.join("CNAME"), "example.com");
        write(&out.join("old/extra.txt"), "mine");
        write(&out.join("index.html.bak"), "mine");
        let how = publish(&out, &[("index.html", "2"), ("CNAME", "build")], &o);
        if cfg!(target_os = "linux") {
            assert_eq!(how, Published::Swapped);
        }
        let files = list_files(&out).unwrap();
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        assert_eq!(
            files,
            [
                ".git/HEAD",
                ".krate/publish.json",
                "CNAME",
                "index.html",
                "index.html.bak",
                "old/extra.txt"
            ]
        );
        // The build wins for a path it writes; the stale route is gone.
        assert_eq!(std::fs::read_to_string(out.join("CNAME")).unwrap(), "build");
        assert_eq!(
            std::fs::read_to_string(out.join("index.html")).unwrap(),
            "2"
        );
        let sib = Siblings::of(&out).unwrap();
        assert!(sib.stale().is_empty());
    }

    #[test]
    fn a_project_is_staged_in_its_state_directory() {
        let t = project();
        let (out, o) = (t.path().join("dist"), opts(t.path()));
        write(&t.path().join(".krate/build.lock"), "");
        let left = [".dist.next-1-2", ".krate/.dist.next-1-2"].map(|d| t.path().join(d));
        for dir in &left {
            write(&dir.join("x"), "x");
        }
        let names = || -> BTreeSet<String> {
            let entries = std::fs::read_dir(t.path()).unwrap();
            entries
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        };
        let before: BTreeSet<String> = names()
            .into_iter()
            .filter(|n| !n.starts_with(".dist"))
            .collect();
        for text in ["1", "2"] {
            let g = Generation::begin(&out, &o).unwrap();
            assert!(left.iter().all(|d| !d.exists()));
            assert!(g.dir().starts_with(t.path().join(".krate")));
            write(&g.dir().join("index.html"), text);
            let mut now = names();
            now.remove("dist");
            assert_eq!(now, before, "the project directory shows no trace");
            g.publish().unwrap();
            assert_eq!(
                std::fs::read_to_string(out.join("index.html")).unwrap(),
                text
            );
        }
        assert!(Siblings::of(&out).unwrap().stale().is_empty());
    }

    #[test]
    fn sweeps_stale_staging_and_updates_symlinked_outputs_in_place() {
        let t = project();
        let o = opts(t.path());
        let real = t.path().join("real-dist");
        publish(&real, &[("index.html", "1"), ("gone.html", "1")], &o);
        write(&real.join("keep.txt"), "mine");
        let stale = t.path().join(".dist.next-1-2");
        write(&stale.join("x"), "x");
        #[cfg(unix)]
        {
            let link = t.path().join("dist");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert_eq!(
                publish(&link, &[("index.html", "2")], &o),
                Published::InPlace
            );
            assert!(
                std::fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(
                std::fs::read_to_string(real.join("index.html")).unwrap(),
                "2"
            );
            assert!(!real.join("gone.html").exists());
            assert_eq!(
                std::fs::read_to_string(real.join("keep.txt")).unwrap(),
                "mine"
            );
            assert!(!stale.exists());
        }
    }

    #[test]
    fn concurrent_generations_serialize() {
        let t = project();
        let out = t.path().join("dist");
        let o = opts(t.path());
        std::thread::scope(|s| {
            for i in 0..4 {
                let (out, o) = (&out, &o);
                s.spawn(move || {
                    let g = Generation::begin(out, o).unwrap();
                    let text = format!("{i}");
                    write(&g.dir().join("index.html"), &text);
                    write(&g.dir().join("assets/a.js"), &text);
                    std::thread::sleep(Duration::from_millis(20));
                    g.publish().unwrap();
                });
            }
        });
        let a = std::fs::read_to_string(out.join("index.html")).unwrap();
        let b = std::fs::read_to_string(out.join("assets/a.js")).unwrap();
        assert_eq!(a, b);
        let sib = Siblings::of(&out).unwrap();
        assert!(sib.stale().is_empty());
    }

    #[test]
    fn base_path_references() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        write(
            &d.join("index.html"),
            "<script type=\"module\" src=\"/docs/assets/a.js\"></script><link href=\"/docs/assets/b.css\">",
        );
        write(&d.join("assets/a.js"), "");
        assert_eq!(
            missing_references_under(d, "/docs"),
            vec![("index.html".to_owned(), "/docs/assets/b.css".to_owned())]
        );
    }
}
