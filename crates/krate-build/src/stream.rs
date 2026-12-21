//! Overlap rendering and compression with a small number of disk writers.
//! Files stay in a private sibling directory until every page succeeds.
use crate::precompress::{self, Encoding, Report};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, Write};
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    mpsc::{SyncSender, sync_channel},
};
use std::thread::JoinHandle;

#[derive(Debug)]
struct Job {
    name: String,
    html: Box<[u8]>,
    compressed: [Option<Vec<u8>>; 2],
    size: Option<usize>,
}

struct Record {
    name: String,
    digest: blake3::Hash,
    siblings: [Option<blake3::Hash>; 2],
    size: Option<usize>,
    encoded: bool,
}

const CODECS: [Encoding; 2] = [Encoding::Brotli, Encoding::Gzip];
type Worker = JoinHandle<io::Result<Vec<Record>>>;

#[derive(Debug)]
pub(crate) struct Pipeline {
    tx: Option<SyncSender<Job>>,
    workers: Vec<Worker>,
    dir: tempfile::TempDir,
    enabled: [bool; 2],
    measure: bool,
    error: Mutex<Option<io::Error>>,
}

impl Pipeline {
    pub fn new(staging: &Path, n: usize, enabled: [bool; 2], measure: bool) -> io::Result<Self> {
        // Use the generation's unique prefix so interrupted builds are swept
        // by the existing output lock and stale-generation recovery.
        let prefix = format!("{}-pages-", staging.file_name().unwrap().to_string_lossy());
        let dir = tempfile::Builder::new()
            .prefix(&prefix)
            .tempdir_in(staging.parent().unwrap())?;
        // A batch of ready documents keeps disks busy during the next
        // compile. Small HTML only, with at most two smaller siblings.
        let (tx, rx) = sync_channel::<Job>(8192);
        let rx = Arc::new(Mutex::new(rx));
        let mut pipeline = Self {
            tx: Some(tx),
            workers: Vec::new(),
            dir,
            enabled,
            measure,
            error: Mutex::default(),
        };
        for i in 0..n {
            let rx = rx.clone();
            let root = Writer::new(pipeline.dir.path())?;
            pipeline.workers.push(
                std::thread::Builder::new()
                    .name(format!("krate-disk-{i}"))
                    .spawn(move || {
                        let mut records = Vec::new();
                        loop {
                            let job = rx.lock().expect("disk queue").recv();
                            let Ok(job) = job else { break };
                            let path = Path::new(&job.name);
                            root.ensure_parent(path)?;
                            let digest = root.write(path, &job.html)?;
                            let mut siblings = [None; 2];
                            for (i, bytes) in job.compressed.into_iter().enumerate() {
                                if let Some(data) = bytes {
                                    siblings[i] = Some(root.write(
                                        &precompress::sibling_path(path, CODECS[i]),
                                        &data,
                                    )?);
                                }
                            }
                            records.push(Record {
                                name: job.name,
                                digest,
                                siblings,
                                size: job.size,
                                encoded: job.html.len() as u64 >= precompress::MIN_SIZE,
                            });
                        }
                        Ok(records)
                    })?,
            );
        }
        Ok(pipeline)
    }

    pub fn submit(&self, file: &str, data: &[u8]) {
        let mut compressed = [None, None];
        if data.len() as u64 >= precompress::MIN_SIZE {
            for (i, enc) in CODECS.iter().enumerate() {
                if self.enabled[i] {
                    match enc.encode(Path::new(file), data) {
                        Ok(bytes) if bytes.len() < data.len() => compressed[i] = Some(bytes),
                        Ok(_) => (),
                        Err(e) => {
                            *self.error.lock().expect("encoder") = Some(e);
                            return;
                        }
                    }
                }
            }
        }
        let size = self.measure.then(|| crate::summary::gzip_bytes(data));
        // A disconnected receiver means a writer failed. finish joins
        // every writer and returns its original error before publication.
        let _ = self.tx.as_ref().unwrap().send(Job {
            name: file.into(),
            html: data.into(),
            compressed,
            size,
        });
    }

    pub fn finish(
        mut self,
        root: &Path,
        inventory: &mut BTreeSet<String>,
        mut sizes: Option<&mut HashMap<String, usize>>,
        report: &mut Option<Report>,
        known: &mut BTreeMap<String, blake3::Hash>,
    ) -> io::Result<()> {
        self.tx.take();
        if let Some(e) = self.error.lock().expect("encoder").take() {
            return Err(e);
        }
        let enabled = self.enabled.iter().filter(|&&v| v).count();
        while let Some(worker) = self.workers.pop() {
            let records = worker
                .join()
                .map_err(|_| io::Error::other("disk worker panicked"))??;
            for r in records {
                if let (Some(map), Some(size)) = (&mut sizes, r.size) {
                    map.insert(r.name.clone(), size);
                }
                if let Some(rep) = report {
                    rep.encoded += if r.encoded { enabled } else { 0 };
                    rep.written += r.siblings.iter().flatten().count();
                }
                for (i, hash) in r.siblings.into_iter().enumerate() {
                    if let Some(hash) = hash {
                        let name = format!("{}.{}", r.name, CODECS[i].extension());
                        inventory.insert(name.clone());
                        known.insert(name, hash);
                    }
                }
                inventory.insert(r.name.clone());
                known.insert(r.name, r.digest);
            }
        }
        merge(self.dir.path(), root)
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.tx.take();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

// Queue::push accepts only relative paths without parent components.
// Resolve them from the private directory once per writer so each file
// creation avoids a repeated walk from the filesystem root.
struct Writer {
    root: std::path::PathBuf,
    #[cfg(unix)]
    dir: std::fs::File,
}

impl Writer {
    fn new(root: &Path) -> io::Result<Self> {
        Ok(Self {
            root: root.to_owned(),
            #[cfg(unix)]
            dir: std::fs::File::open(root)?,
        })
    }

    fn ensure_parent(&self, path: &Path) -> io::Result<()> {
        let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
            return Ok(());
        };
        #[cfg(unix)]
        if rustix::fs::mkdirat(&self.dir, parent, rustix::fs::Mode::from_raw_mode(0o777)).is_ok() {
            return Ok(());
        }
        // Handles the first nested path and races between siblings.
        std::fs::create_dir_all(self.root.join(parent))
    }

    fn write(&self, path: &Path, data: &[u8]) -> io::Result<blake3::Hash> {
        #[cfg(unix)]
        let mut file = {
            use rustix::fs::{Mode, OFlags, openat};
            std::fs::File::from(openat(
                &self.dir,
                path,
                OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o666),
            )?)
        };
        #[cfg(not(unix))]
        let mut file = std::fs::File::create_new(self.root.join(path))?;
        file.write_all(data)?;
        Ok(blake3::hash(data))
    }
}

// Move entire subtrees when possible. A collision must abort this generation.
fn merge(src: &Path, dst: &Path) -> io::Result<()> {
    for item in std::fs::read_dir(src)? {
        let item = item?;
        let target = dst.join(item.file_name());
        match std::fs::symlink_metadata(&target) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => std::fs::rename(item.path(), target)?,
            Err(e) => return Err(e),
            Ok(meta) if meta.is_dir() && item.file_type()?.is_dir() => {
                merge(&item.path(), &target)?
            }
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("conflicting output {}", target.display()),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workers_publish_complete_trees_with_matching_digests() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("stage");
        std::fs::create_dir_all(root.join("r")).unwrap();
        std::fs::write(root.join("r/other.txt"), b"keep").unwrap();
        let pipe = Pipeline::new(&root, 2, [true, true], true).unwrap();
        let html = "hello there ".repeat(150);
        for i in 0..42 {
            pipe.submit(&format!("r/{i}/index.html"), html.as_bytes());
        }
        assert!(!root.join("r/0").exists());
        let mut inventory = BTreeSet::new();
        let mut sizes = HashMap::new();
        let mut report = Some(Report::default());
        let mut known = BTreeMap::new();
        pipe.finish(
            &root,
            &mut inventory,
            Some(&mut sizes),
            &mut report,
            &mut known,
        )
        .unwrap();
        assert_eq!(inventory.len(), 126);
        assert_eq!(sizes.len(), 42);
        assert_eq!(report.unwrap().written, 84);
        assert_eq!(std::fs::read(root.join("r/other.txt")).unwrap(), b"keep");
        for name in inventory {
            assert_eq!(
                known[&name],
                blake3::hash(&std::fs::read(root.join(name)).unwrap())
            );
        }
    }

    #[test]
    fn writer_error_and_early_drop_remove_only_private_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("stage");
        std::fs::create_dir(&root).unwrap();
        let pipe = Pipeline::new(&root, 2, [false, false], false).unwrap();
        pipe.submit("duplicate.html", b"x");
        pipe.submit("duplicate.html", b"y");
        let e = pipe
            .finish(
                &root,
                &mut BTreeSet::new(),
                None,
                &mut None,
                &mut BTreeMap::new(),
            )
            .unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        let pipe = Pipeline::new(&root, 2, [false, false], false).unwrap();
        pipe.submit("unused.html", b"never published");
        drop(pipe);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 1);
    }
}
