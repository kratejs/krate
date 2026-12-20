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

/// A running watcher; dropping it stops watching.
pub struct Watcher {
    _inner: Arc<Mutex<notify::RecommendedWatcher>>,
}

enum Raw {
    Paths(Vec<PathBuf>, bool),
    Rescan,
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
    let handler = {
        let tx = tx.clone();
        move |res: notify::Result<notify::Event>| {
            let raw = match res {
                Ok(ev) if ev.need_rescan() => Raw::Rescan,
                Ok(ev) => {
                    if matches!(ev.kind, EventKind::Access(_)) {
                        return;
                    }
                    let created_dir = matches!(
                        ev.kind,
                        EventKind::Create(notify::event::CreateKind::Folder)
                    );
                    Raw::Paths(ev.paths, created_dir)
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
            loop {
                let Ok(first) = rx.recv() else { return };
                let mut batch = Batch::default();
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
                add(first, &mut batch);
                let start = Instant::now();
                loop {
                    let left = (debounce * MAX_WAIT_FACTOR).saturating_sub(start.elapsed());
                    if left.is_zero() {
                        break;
                    }
                    match rx.recv_timeout(debounce.min(left)) {
                        Ok(raw) => add(raw, &mut batch),
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
                if (batch.paths.is_empty() && !batch.rescan) || send(batch) {
                    continue;
                }
                return;
            }
        })
        .expect("watch thread");
    Ok(Watcher { _inner: watcher })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_arrive_debounced_and_ignored_dirs_stay_quiet() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        let (tx, rx) = mpsc::channel();
        let _w = start(&root, &[], vec![], Duration::from_millis(50), move |b| {
            tx.send(b).is_ok()
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        std::fs::write(root.join("node_modules/x/a.js"), "1").unwrap();
        for i in 0..5 {
            std::fs::write(root.join("src/a.ts"), format!("{i}")).unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
        let b = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(b.paths.contains(&root.join("src/a.ts")), "{b:?}");
        assert!(
            !b.paths
                .iter()
                .any(|p| p.starts_with(root.join("node_modules")))
        );
        // One batch for the burst.
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        // A directory created at the top is watched from then on.
        std::fs::create_dir_all(root.join("lib")).unwrap();
        let _ = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        std::fs::write(root.join("lib/b.ts"), "1").unwrap();
        let b = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(b.paths.contains(&root.join("lib/b.ts")), "{b:?}");
    }
}
