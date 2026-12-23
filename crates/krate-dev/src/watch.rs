//! The file watcher: notify events, debounced into batches.
//!
//! A batch is sent once no event arrived for the debounce window, or at
//! the latest after `MAX_WAIT_FACTOR` windows of continuous writes, so a
//! tool that writes all the time cannot hold edits back. When the OS
//! queue overflowed (or the watcher reports an error) the batch asks for a
//! rescan: the caller compares recorded input digests instead of trusting
//! the events.
//!
//! The project root is watched without recursion, and each top-level
//! directory recursively except node_modules, hidden directories and the
//! output, so watching a large node_modules costs nothing. A top-level
//! directory created later is added when it appears.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify::{EventKind, RecursiveMode, Watcher as _};

/// What changed in one debounce window.
#[derive(Debug, Default, Clone)]
pub struct Batch {
    pub paths: BTreeSet<PathBuf>,
    /// Events may have been lost: compare the recorded inputs.
    pub rescan: bool,
}

const MAX_WAIT_FACTOR: u32 = 8;

// FSEvents can deliver the same atomic replacement across two windows.
// Compare only adjacent small batches of regular source files. A rename
// changes the inode, and a same-size edit with a restored mtime still
// changes the digest. Never suppress rescans or missing files.
#[cfg(target_os = "macos")]
#[derive(Default)]
struct Recent(std::collections::HashMap<PathBuf, (u64, i64, i64, blake3::Hash)>);

#[cfg(target_os = "macos")]
impl Recent {
    fn filter(&mut self, batch: &mut Batch) {
        use std::os::unix::fs::MetadataExt;
        let last = std::mem::take(&mut self.0);
        if batch.rescan || batch.paths.len() > 64 {
            return;
        }
        batch.paths.retain(|p| {
            if !matches!(
                p.extension().and_then(|s| s.to_str()),
                Some("tsx" | "jsx" | "ts" | "js")
            ) {
                return true;
            }
            let Ok(m) = std::fs::symlink_metadata(p) else {
                return true;
            };
            if !m.is_file() || m.len() > 256 * 1024 {
                return true;
            }
            let Ok(data) = std::fs::read(p) else {
                return true;
            };
            let stamp = (m.ino(), m.ctime(), m.ctime_nsec(), blake3::hash(&data));
            self.0.insert(p.clone(), stamp);
            last.get(p) != Some(&stamp)
        });
    }
}

/// A running watcher; dropping it stops watching.
pub struct Watcher {
    inner: Arc<Mutex<notify::RecommendedWatcher>>,
    root: PathBuf,
    outside: Mutex<BTreeSet<PathBuf>>,
}

impl Watcher {
    /// Watches the directories of files a page read outside the project: a
    /// folder beside the app, a workspace package linked into node_modules.
    /// Installed packages are not watched (a lockfile change covers them).
    pub fn watch_outside<'a>(&self, files: impl IntoIterator<Item = &'a PathBuf>) {
        let mut dirs = BTreeSet::new();
        for f in files {
            if f.starts_with(&self.root) || f.components().any(|c| c.as_os_str() == "node_modules")
            {
                continue;
            }
            if let Some(d) = f.parent().filter(|d| d.is_absolute()) {
                dirs.insert(d);
            }
        }
        let mut known = self.outside.lock().expect("outside directories");
        for d in dirs {
            if !known.contains(d)
                && self
                    .inner
                    .lock()
                    .expect("watcher")
                    .watch(d, RecursiveMode::NonRecursive)
                    .is_ok()
            {
                known.insert(d.to_path_buf());
            }
        }
    }
}

enum Raw {
    Paths(Vec<PathBuf>, bool),
    Rescan,
}

/// The paths an event is about, and whether it made a directory. An edit
/// inside a directory is no edit of the directory: Windows reports both.
fn changed_paths(ev: notify::Event) -> Option<(Vec<PathBuf>, bool)> {
    use notify::event::ModifyKind;
    let mut paths = ev.paths;
    match ev.kind {
        EventKind::Access(_) => return None,
        EventKind::Modify(kind) if !matches!(kind, ModifyKind::Name(_)) => {
            paths.retain(|p| !p.is_dir());
        }
        _ => {}
    }
    // Windows does not say what kind of entry was created.
    let created_dir = matches!(ev.kind, EventKind::Create(_)) && paths.iter().any(|p| p.is_dir());
    (!paths.is_empty()).then_some((paths, created_dir))
}

/// One batch: what comes until nothing did for the debounce window. None once
/// the watcher has stopped.
fn gather(
    first: Raw,
    rx: &mpsc::Receiver<Raw>,
    debounce: Duration,
    add: impl Fn(Raw, &mut Batch),
) -> Option<Batch> {
    let mut batch = Batch::default();
    add(first, &mut batch);
    let start = Instant::now();
    loop {
        let left = (debounce * MAX_WAIT_FACTOR).saturating_sub(start.elapsed());
        if left.is_zero() {
            return Some(batch);
        }
        match rx.recv_timeout(debounce.min(left)) {
            Ok(raw) => add(raw, &mut batch),
            Err(mpsc::RecvTimeoutError::Timeout) => return Some(batch),
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

/// Directories at the top of the project that are never watched.
pub fn skipped_top(name: &str) -> bool {
    name.starts_with('.') || name == "node_modules" || name == "target" || name == "dist"
}

/// Starts watching `root` (and the `extra` directories, without
/// recursion). Batches go to `send`; it returns false to stop.
pub fn start(
    root: &Path,
    extra: &[PathBuf],
    ignore: Vec<PathBuf>,
    debounce: Duration,
    send: impl Fn(Batch) -> bool + Send + 'static,
) -> notify::Result<Watcher> {
    let (tx, rx) = mpsc::channel::<Raw>();
    let root = root.to_path_buf();
    let project = root.clone();
    let handler = {
        let tx = tx.clone();
        move |res: notify::Result<notify::Event>| {
            let raw = match res {
                Ok(ev) if ev.need_rescan() => Raw::Rescan,
                Ok(ev) => {
                    let Some((paths, created_dir)) = changed_paths(ev) else {
                        return;
                    };
                    Raw::Paths(paths, created_dir)
                }
                Err(_) => Raw::Rescan,
            };
            let _ = tx.send(raw);
        }
    };
    let watcher = Arc::new(Mutex::new(notify::recommended_watcher(handler)?));
    {
        let mut w = watcher.lock().expect("watcher");
        w.watch(&root, RecursiveMode::NonRecursive)?;
        if let Ok(rd) = std::fs::read_dir(&root) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let p = e.path();
                if e.file_type().is_ok_and(|t| t.is_dir())
                    && !skipped_top(&name)
                    && !ignore.iter().any(|i| p.starts_with(i))
                {
                    w.watch(&p, RecursiveMode::Recursive)?;
                }
            }
        }
        for d in extra {
            let _ = w.watch(d, RecursiveMode::NonRecursive);
        }
    }
    let w2 = watcher.clone();
    let ignore2 = ignore.clone();
    std::thread::Builder::new()
        .name("krate-dev-watch".into())
        .spawn(move || {
            let ignored = |p: &Path| {
                ignore2.iter().any(|i| p.starts_with(i))
                    || p.strip_prefix(&root)
                        .ok()
                        .and_then(|r| r.components().next())
                        .is_some_and(|c| {
                            let n = c.as_os_str().to_string_lossy();
                            // Top-level dotfiles (.env) count; hidden build
                            // directories, lockfiles and node_modules do not.
                            n == "node_modules"
                                || n == ".git"
                                || n == ".krate"
                                || n.starts_with(".krate-")
                        })
            };
            #[cfg(target_os = "macos")]
            let mut recent = Recent::default();
            loop {
                let Ok(first) = rx.recv() else { return };
                let add = |raw: Raw, batch: &mut Batch| match raw {
                    Raw::Rescan => batch.rescan = true,
                    Raw::Paths(paths, created_dir) => {
                        for p in paths {
                            if ignored(&p) {
                                continue;
                            }
                            if created_dir
                                && p.parent() == Some(root.as_path())
                                && !skipped_top(
                                    &p.file_name().unwrap_or_default().to_string_lossy(),
                                )
                            {
                                let _ = w2
                                    .lock()
                                    .expect("watcher")
                                    .watch(&p, RecursiveMode::Recursive);
                                // Files written before the watch was
                                // added are found by the rescan.
                                batch.rescan = true;
                            }
                            batch.paths.insert(p);
                        }
                    }
                };
                let Some(batch) = gather(first, &rx, debounce, add) else {
                    return;
                };
                #[cfg(target_os = "macos")]
                let mut batch = batch;
                #[cfg(target_os = "macos")]
                recent.filter(&mut batch);
                if (batch.paths.is_empty() && !batch.rescan) || send(batch) {
                    continue;
                }
                return;
            }
        })
        .expect("watch thread");
    Ok(Watcher {
        inner: watcher,
        root: project,
        outside: Mutex::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn duplicate_notifications_do_not_hide_edits_or_deletes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("card.tsx");
        let mut recent = Recent::default();
        let mut delivered = |rescan| {
            let mut b = Batch {
                paths: BTreeSet::from([path.clone()]),
                rescan,
            };
            recent.filter(&mut b);
            b.paths.contains(&path)
        };
        std::fs::write(&path, "one").unwrap();
        assert!(delivered(false));
        assert!(!delivered(false));
        std::fs::write(&path, "two").unwrap();
        assert!(delivered(false));
        assert!(delivered(true));
        std::fs::remove_file(&path).unwrap();
        assert!(delivered(false));
    }

    #[test]
    fn an_edit_in_a_directory_is_not_one_of_the_directory() {
        use notify::event::{CreateKind, ModifyKind, RenameMode};
        let t = tempfile::tempdir().unwrap();
        let (dir, file) = (t.path().to_path_buf(), t.path().join("a.css"));
        std::fs::write(&file, "a").unwrap();
        let paths = |kind, p: &PathBuf| changed_paths(notify::Event::new(kind).add_path(p.clone()));
        let edit = EventKind::Modify(ModifyKind::Any);
        assert_eq!(paths(edit, &dir), None);
        assert_eq!(paths(edit, &file), Some((vec![file.clone()], false)));
        let renamed = EventKind::Modify(ModifyKind::Name(RenameMode::To));
        assert_eq!(paths(renamed, &dir), Some((vec![dir.clone()], false)));
        let created = EventKind::Create(CreateKind::Any);
        assert_eq!(paths(created, &dir), Some((vec![dir.clone()], true)));
        assert_eq!(paths(created, &file), Some((vec![file.clone()], false)));
    }

    #[test]
    fn a_burst_is_one_batch() {
        let (tx, rx) = mpsc::channel();
        for i in 0..5 {
            let paths = vec![PathBuf::from(format!("{i}.ts"))];
            tx.send(Raw::Paths(paths, false)).unwrap();
        }
        let add = |raw: Raw, batch: &mut Batch| match raw {
            Raw::Paths(paths, _) => batch.paths.extend(paths),
            Raw::Rescan => batch.rescan = true,
        };
        // They are all there: only the end of the burst takes its time.
        let first = rx.recv().unwrap();
        let batch = gather(first, &rx, Duration::from_secs(1), add).unwrap();
        assert_eq!(batch.paths.len(), 5, "{batch:?}");
        drop(tx);
        assert!(gather(Raw::Rescan, &rx, Duration::from_secs(1), add).is_none());
    }

    #[test]
    fn edits_arrive_and_ignored_dirs_stay_quiet() {
        let t = tempfile::tempdir().unwrap();
        let root = krate_diag::paths::canonicalize(t.path()).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        let (tx, rx) = mpsc::channel();
        let _w = start(&root, &[], vec![], Duration::from_millis(50), move |b| {
            tx.send(b).is_ok()
        })
        .unwrap();
        // How many batches a write makes is up to the system and its load.
        let until = |what: &str, came: &dyn Fn(&Batch) -> bool| {
            let mut all = BTreeSet::new();
            loop {
                let b = rx
                    .recv_timeout(Duration::from_secs(120))
                    .unwrap_or_else(|e| panic!("{what}: {e}: {all:?}"));
                all.extend(b.paths.iter().cloned());
                if came(&b) {
                    return all;
                }
            }
        };
        // Written first, so it would be told of first.
        std::fs::write(root.join("node_modules/x/a.js"), "1").unwrap();
        std::fs::write(root.join("src/a.ts"), "1").unwrap();
        let file = root.join("src/a.ts");
        let seen = until("an edit", &|b| b.paths.contains(&file));
        let modules = root.join("node_modules");
        assert!(!seen.iter().any(|p| p.starts_with(&modules)), "{seen:?}");
        // A directory created at the top is watched by the time its batch
        // comes, which asks to look for what was written there before.
        std::fs::create_dir_all(root.join("lib")).unwrap();
        until("a directory", &|b| b.rescan);
        std::fs::write(root.join("lib/b.ts"), "1").unwrap();
        let file = root.join("lib/b.ts");
        until("an edit in it", &|b| b.paths.contains(&file));
    }
}
