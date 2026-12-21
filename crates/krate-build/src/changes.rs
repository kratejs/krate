//! `<out>/.krate/changes.json`: what a build added, changed and removed
//! in the output, compared with the previous build of the project
//! (`.krate/cache/outputs.json` holds the digests of the files it
//! published). A deploy or a running server reads it to see whether
//! anything it serves at startup changed.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// The report's name inside the output.
pub const FILE: &str = ".krate/changes.json";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub version: u32,
    /// No previous build to compare with: everything is added.
    pub baseline: bool,
    pub out_dir: String,
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
    pub unchanged: usize,
    /// A file read when a server starts (`.krate/`, the manifest) changed.
    pub startup_changed: bool,
    pub startup_files: Vec<String>,
    pub restart_required: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    version: u32,
    /// Output (relative to the project) to file to digest.
    outputs: BTreeMap<String, BTreeMap<String, String>>,
}

fn state_path(root: &Path) -> std::path::PathBuf {
    root.join(".krate/cache/outputs.json")
}

/// The output directory as the report names it: relative to the project
/// when inside it, with `/`.
pub fn out_rel(root: &Path, out: &Path) -> String {
    out.strip_prefix(root)
        .unwrap_or(out)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Digests of the files of a staged output (paths `<out_rel>/<file>`),
/// without the report itself. Files are hashed in parallel.
pub fn hash_output(staging: &Path, out_rel: &str) -> io::Result<BTreeMap<String, String>> {
    use rayon::prelude::*;
    let mut files = Vec::new();
    let mut stack = vec![staging.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir)? {
            let e = e?;
            let p = e.path();
            if e.file_type()?.is_dir() {
                stack.push(p);
                continue;
            }
            let rel = p
                .strip_prefix(staging)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            if rel != FILE {
                files.push((rel, p));
            }
        }
    }
    files
        .par_iter()
        .map(|(rel, p)| {
            let bytes = std::fs::read(p)?;
            Ok((
                format!("{out_rel}/{rel}"),
                blake3::hash(&bytes).to_hex().to_string(),
            ))
        })
        .collect()
}

/// Reuse the publication inventory. Limit transient paths and digest
/// buffers to a batch even when there are millions of compression siblings.
pub(crate) fn hash_inventory(
    staging: &Path,
    out_rel: &str,
    files: &std::collections::BTreeSet<String>,
    mut known: BTreeMap<String, blake3::Hash>,
) -> io::Result<BTreeMap<String, String>> {
    use rayon::prelude::*;
    let mut iter = files.iter().filter(|s| s.as_str() != FILE).peekable();
    let mut current = BTreeMap::new();
    loop {
        // Consume hashes as we build the final map. The two complete
        // inventories must not coexist at the end of a large build.
        let mut pending = Vec::new();
        for rel in iter.by_ref().take(8192) {
            if let Some(hash) = known.remove(rel) {
                current.insert(format!("{out_rel}/{rel}"), hash.to_hex().to_string());
            } else {
                pending.push(rel);
            }
        }
        // Avoid starting the global Rayon pool just to hash two metadata
        // files. Deferred pages already supplied their own digests.
        let read = |rel: &String| -> io::Result<_> {
            let hash = blake3::hash(&std::fs::read(staging.join(rel))?);
            Ok((format!("{out_rel}/{rel}"), hash.to_hex().to_string()))
        };
        let hashes: io::Result<Vec<_>> = if pending.len() < 16 {
            pending.into_iter().map(read).collect()
        } else {
            pending.into_par_iter().map(read).collect()
        };
        current.extend(hashes?);
        if iter.peek().is_none() {
            return Ok(current);
        }
    }
}

// A replacement build already holds the new digest map. Stream the
// previous one so its entire JSON representation never coexists with it.
fn read_state(path: &Path) -> Option<State> {
    let file = std::fs::File::open(path).ok()?;
    let state: State = serde_json::from_reader(io::BufReader::new(file)).ok()?;
    (state.version == 1).then_some(state)
}

/// The report for `current` against the project's previous output.
pub fn report(root: &Path, out_rel: &str, current: &BTreeMap<String, String>) -> Report {
    let previous = read_state(&state_path(root)).and_then(|mut s| s.outputs.remove(out_rel));
    let baseline = previous.is_none();
    let previous = previous.unwrap_or_default();
    let (mut added, mut changed, mut removed) = (Vec::new(), Vec::new(), Vec::new());
    let mut unchanged = 0;
    for (p, d) in current {
        match previous.get(p) {
            None => added.push(p.clone()),
            Some(old) if old != d => changed.push(p.clone()),
            Some(_) => unchanged += 1,
        }
    }
    for p in previous.keys() {
        if !current.contains_key(p) {
            removed.push(p.clone());
        }
    }
    let startup = |p: &String| {
        p.strip_prefix(&format!("{out_rel}/"))
            .is_some_and(|sub| sub.starts_with(".krate/") || sub == "manifest.json")
    };
    let startup_files: Vec<String> = added
        .iter()
        .chain(&changed)
        .chain(&removed)
        .filter(|p| startup(p))
        .cloned()
        .collect();
    let startup_changed = !baseline && !startup_files.is_empty();
    Report {
        version: 1,
        baseline,
        out_dir: out_rel.to_owned(),
        added,
        changed,
        removed,
        unchanged,
        startup_changed,
        startup_files,
        restart_required: startup_changed,
    }
}

impl Report {
    pub fn to_json(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).unwrap_or_default();
        s.push('\n');
        s
    }
}

/// Remembers the published output for the next report.
pub fn save(root: &Path, out_rel: &str, current: BTreeMap<String, String>) -> io::Result<()> {
    let path = state_path(root);
    let mut state = read_state(&path).unwrap_or_default();
    state.version = 1;
    state.outputs.insert(out_rel.to_owned(), current);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let bytes = serde_json::to_vec(&state).map_err(io::Error::other)?;
    crate::precompress::write_atomic(&path, &bytes)
}
