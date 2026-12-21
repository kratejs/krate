//! Write batched HTML, compressed siblings and change digests together.
//! Overflow and pages requiring the asset checker follow the ordinary path.
use crate::precompress::{self, Encoding, Report};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, Write};
use std::path::Path;
use std::sync::Mutex;

const BLOCK: usize = 8 * 1024 * 1024;
const LIMIT: usize = 1536 * 1024 * 1024;

#[derive(Debug, Default)]
pub(crate) struct Queue {
    pending: Mutex<Pending>,
    pub(crate) pipeline: Option<crate::stream::Pipeline>,
}

#[derive(Debug, Default)]
struct Pending {
    bytes: usize,
    blocks: Vec<Block>,
}

// Keep the bodies contiguous. Dropping a block releases its pages together
// instead of leaving a million small allocations interleaved with digests.
#[derive(Debug)]
struct Block {
    text: String,
    pages: Vec<(String, std::ops::Range<usize>)>,
}

impl Queue {
    pub fn push(&self, file: &str, html: &str) -> bool {
        if !file.ends_with(".html")
            || html.contains("/assets/")
            || file.contains('\\')
            || file
                .split('/')
                .any(|s| matches!(s, "" | "." | ".." | ".krate"))
        {
            return false;
        }
        if let Some(pipe) = &self.pipeline
            && html.len() <= 16384
        {
            pipe.submit(file, html.as_bytes());
            return true;
        }
        let mut pending = self.pending.lock().expect("pending pages");
        if html.len() > BLOCK {
            return false;
        }
        let new_block = pending
            .blocks
            .last()
            .is_none_or(|b| b.text.len() + html.len() > BLOCK || b.pages.len() >= 8192);
        let cost = file.len() + 96 + if new_block { BLOCK } else { 0 };
        if cost > LIMIT - pending.bytes {
            return false;
        }
        pending.bytes += cost;
        if new_block {
            pending.blocks.push(Block {
                text: String::with_capacity(BLOCK),
                pages: Vec::new(),
            });
        }
        let block = pending.blocks.last_mut().expect("allocated block");
        let start = block.text.len();
        block.text.push_str(html);
        block.pages.push((file.to_owned(), start..block.text.len()));
        true
    }

    pub fn flush(
        &self,
        root: &Path,
        inventory: &mut BTreeSet<String>,
        mut sizes: Option<&mut HashMap<String, usize>>,
        report: &mut Option<Report>,
        br: bool,
        gz: bool,
    ) -> io::Result<BTreeMap<String, blake3::Hash>> {
        let pending = std::mem::take(&mut *self.pending.lock().expect("pending pages"));
        let count: usize = pending.blocks.iter().map(|b| b.pages.len()).sum();
        if count == 0 {
            return Ok(BTreeMap::new());
        }
        let jobs = pending
            .blocks
            .iter()
            .map(|b| b.pages.len())
            .max()
            .unwrap_or(1);
        // The small HTML encoder uses a tight Brotli window. For larger
        // files retain the conservative compression memory policy.
        let small = pending
            .blocks
            .iter()
            .all(|b| b.pages.iter().all(|(_, range)| range.len() <= 16 * 1024));
        let threads = if small {
            crate::static_threads("KRATE_PRECOMPRESS_THREADS", jobs)
        } else {
            precompress::precompress_threads(
                jobs,
                pending.blocks.iter().map(|b| b.text.len() as u64).sum(),
            )
        };
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("krate-write-{i}"))
            .build()
            .map_err(io::Error::other)?;
        let mut known = BTreeMap::new();
        let measure = sizes.is_some();
        if let Some(sizes) = &mut sizes {
            sizes.reserve(count);
        }
        for Block { text, mut pages } in pending.blocks {
            pages.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            let results = pool.install(|| {
                pages
                    .into_par_iter()
                    .map(|(file, range)| {
                        let html = &text[range];
                        let path = root.join(&file);
                        if let Some(dir) = path.parent() {
                            std::fs::create_dir_all(dir)?;
                        }
                        let data = html.as_bytes();
                        let mut hashes = vec![(file.clone(), write(&path, data)?)];
                        let mut encoded = 0;
                        if data.len() as u64 >= precompress::MIN_SIZE {
                            for (enabled, enc) in [(br, Encoding::Brotli), (gz, Encoding::Gzip)] {
                                if !enabled {
                                    continue;
                                }
                                encoded += 1;
                                let bytes = enc.encode(&path, data)?;
                                if bytes.len() < data.len() {
                                    let name = format!("{file}.{}", enc.extension());
                                    hashes.push((
                                        name,
                                        write(&precompress::sibling_path(&path, enc), &bytes)?,
                                    ));
                                }
                            }
                        }
                        Ok((
                            file,
                            measure.then(|| crate::summary::gzip_bytes(data)),
                            hashes,
                            encoded,
                        ))
                    })
                    .collect::<io::Result<Vec<_>>>()
            })?;
            for (file, size, hashes, encoded) in results {
                if let (Some(sizes), Some(size)) = (&mut sizes, size) {
                    sizes.insert(file, size);
                }
                if let Some(r) = report {
                    r.encoded += encoded;
                    r.written += hashes.len() - 1;
                }
                for (name, hash) in hashes {
                    inventory.insert(name.clone());
                    known.insert(name, hash);
                }
            }
        }
        Ok(known)
    }
}

fn write(path: &Path, bytes: &[u8]) -> io::Result<blake3::Hash> {
    std::fs::File::create_new(path)?.write_all(bytes)?;
    Ok(blake3::hash(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_and_asset_references_use_the_regular_writer() {
        let q = Queue::default();
        assert!(!q.push(
            "x.html",
            r#"<script src="/app/assets/missing.js"></script>"#
        ));
        assert!(!q.push("../outside.html", "body"));
        assert!(q.push("p/index.html", "body"));
        q.pending.lock().unwrap().bytes = LIMIT;
        assert!(!q.push("second.html", "body"));
    }

    #[test]
    fn queued_bytes_match_all_files_and_never_overwrite() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut sizes = HashMap::new();
        let mut files = BTreeSet::new();
        let mut report = Some(Report::default());
        let q = Queue::default();
        let body = "<main>hello page</main>".repeat(100);
        assert!(q.push("p/index.html", &body));
        let known = q
            .flush(root, &mut files, Some(&mut sizes), &mut report, true, true)
            .unwrap();
        assert_eq!(files.len(), 3);
        assert_eq!(known.len(), 3);
        assert_eq!(report.as_ref().unwrap().written, 2);
        for f in &files {
            assert_eq!(
                known[f],
                blake3::hash(&std::fs::read(root.join(f)).unwrap())
            );
        }
        assert_eq!(
            sizes["p/index.html"],
            crate::summary::gzip_bytes(body.as_bytes())
        );
        assert!(q.push("p/index.html", "replacement"));
        assert!(
            q.flush(root, &mut files, Some(&mut sizes), &mut report, true, true)
                .is_err()
        );
        assert_eq!(
            std::fs::read_to_string(root.join("p/index.html")).unwrap(),
            body
        );
    }
}
