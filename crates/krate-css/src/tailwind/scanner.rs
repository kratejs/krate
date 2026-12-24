//! The class scanner: Go tailwind_scan.go, TailwindScanner and the scan
//! cache from tailwind.go, and collectVars from tailwind_theme_css.go.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::UNIX_EPOCH;

use krate_frontend::resolve::fpath;
use rayon::prelude::*;
use regex::bytes::Regex;

use super::gostr::{StrSet, sorted_set};
use super::legacy::is_bare_utility;

const MAX_GROUP_LEN: usize = 400;

/// TailwindScanner extracts Tailwind class names from source files.
#[derive(Clone, Debug, Default)]
pub struct TailwindScanner {
    pub session: Arc<ScanSession>,
    pub root: String,
    /// Absolute directories skipped during the scan (@source not).
    pub exclude: Vec<String>,
    /// Custom properties referenced via var(--name).
    pub var_refs: StrSet,
    /// Custom properties set in the scanned files.
    pub var_decls: StrSet,
    /// Extra hyphen-free utility names to keep.
    pub names: StrSet,
}

const SCAN_EXTS: &[&str] = &[
    ".tsx", ".jsx", ".ts", ".js", ".mdx", ".md", ".html", ".mjs", ".cjs",
];
const SCAN_SKIP_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    "dist",
    "out",
    ".krate",
    "build",
    ".next",
    "coverage",
];

/// File metadata as Go's os.FileInfo exposes it to the cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    pub size: u64,
    pub mtime: i128,
    pub is_dir: bool,
    pub is_regular: bool,
}

fn stamp(meta: &std::fs::Metadata) -> FileStamp {
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i128)
        .unwrap_or(0);
    FileStamp {
        size: meta.len(),
        mtime,
        is_dir: meta.is_dir(),
        is_regular: meta.file_type().is_file(),
    }
}

/// fsutil.WalkExt over filepath.Walk: lexical order, symlinks not followed,
/// directories named in skip pruned (the root too), files filtered by their
/// lowercased extension. An error stops the walk, as in Go.
pub fn walk_ext(
    path: &str,
    exts: &[&str],
    skip: &[&str],
    f: &mut dyn FnMut(&str, FileStamp),
) -> Result<(), ()> {
    let meta = std::fs::symlink_metadata(path).map_err(|_| ())?;
    let st = stamp(&meta);
    if st.is_dir {
        let name = fpath::base(path);
        if skip.contains(&name.as_str()) {
            return Ok(());
        }
        let mut names: Vec<String> = std::fs::read_dir(path)
            .map_err(|_| ())?
            .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<Result<_, _>>()
            .map_err(|_| ())?;
        names.sort();
        for name in names {
            walk_ext(&fpath::join2(path, &name), exts, skip, f)?;
        }
        return Ok(());
    }
    let ext = fpath::ext(path).to_lowercase();
    if !exts.contains(&ext.as_str()) {
        return Ok(());
    }
    f(path, st);
    Ok(())
}

/// What scanning one file found.
#[derive(Clone, Debug, Default)]
pub struct FileScan {
    pub tokens: Vec<String>,
    pub refs: StrSet,
    pub decls: StrSet,
}

#[derive(Debug)]
struct ScannedFile {
    hash: u64,
    names: String,
    scan: Arc<FileScan>,
}

/// Share across scanners in a build or watch session.
#[derive(Debug, Default)]
pub struct ScanSession {
    files: Mutex<HashMap<String, ScannedFile>>,
}

const _: fn() = || {
    fn assert<T: Send + Sync>() {}
    assert::<ScanSession>();
};

impl ScanSession {
    pub fn invalidate(&self, path: &str) {
        self.files.lock().unwrap().remove(path);
    }

    fn get(&self, path: &str, hash: u64, names: &str) -> Option<Arc<FileScan>> {
        let files = self.files.lock().unwrap();
        let f = files.get(path)?;
        (f.hash == hash && f.names == names).then(|| f.scan.clone())
    }

    pub fn scan_cached(&self, path: &str, names: &str) -> bool {
        std::fs::read(path).is_ok_and(|bytes| self.get(path, content_hash(&bytes), names).is_some())
    }
}

fn content_hash(data: &[u8]) -> u64 {
    use std::hash::{DefaultHasher, Hasher};
    let mut hasher = DefaultHasher::new();
    hasher.write(data);
    hasher.finish()
}

/// namesSignature identifies a set of utility names.
pub fn names_signature(names: &StrSet) -> String {
    sorted_set(names)
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join("\u{0}")
}

impl TailwindScanner {
    /// NewTailwindScanner.
    pub fn new(root: &str) -> Self {
        TailwindScanner {
            root: root.to_string(),
            ..Default::default()
        }
    }

    /// ScanClasses walks dirs and files and returns every class candidate.
    pub fn scan_classes(&mut self, dirs: &[String], files: &[String]) -> StrSet {
        let mut paths: Vec<String> = Vec::new();
        for dir in dirs {
            let _ = walk_ext(dir, SCAN_EXTS, SCAN_SKIP_DIRS, &mut |p, _| {
                paths.push(p.to_string());
            });
        }
        paths.extend(
            files
                .iter()
                .filter(|path| {
                    SCAN_EXTS.contains(&fpath::ext(path).to_lowercase().as_str())
                        && std::fs::metadata(path).is_ok_and(|m| m.file_type().is_file())
                })
                .cloned(),
        );
        // The results only fill sets, so the order of the files is free, and
        // a file that is in a directory and in the list counts once.
        paths.sort_unstable();
        paths.dedup();
        let names = names_signature(&self.names);
        let scan = |path: &String| self.scan_file(path, &names);
        // Files a watch session scanned are read and compared, which is not
        // worth waking the pool for when they are few.
        let known = paths.len() <= 256 && {
            let files = self.session.files.lock().unwrap();
            paths.iter().filter(|p| !files.contains_key(*p)).count() <= 1
        };
        let scans: Vec<Arc<FileScan>> = if known {
            paths.iter().filter_map(scan).collect()
        } else {
            paths.par_iter().filter_map(scan).collect()
        };
        let mut classes = StrSet::new();
        for scan in scans {
            add_all(&mut classes, &scan.tokens);
            add_all(&mut self.var_refs, &scan.refs);
            add_all(&mut self.var_decls, &scan.decls);
        }
        classes
    }

    /// What `path` holds; None for an excluded or unreadable file.
    fn scan_file(&self, path: &str, names: &str) -> Option<Arc<FileScan>> {
        if self
            .exclude
            .iter()
            .any(|ex| super::directives::within_path(ex, path))
        {
            return None;
        }
        let data = std::fs::read(path).ok()?;
        let hash = content_hash(&data);
        if let Some(scan) = self.session.get(path, hash, names) {
            return Some(scan);
        }
        let mut scan = FileScan {
            tokens: candidate_tokens_names(&data, Some(&self.names)),
            ..Default::default()
        };
        collect_vars_bytes(&data, &mut scan.refs, &mut scan.decls);
        let scan = Arc::new(scan);
        self.session.files.lock().unwrap().insert(
            path.to_owned(),
            ScannedFile {
                hash,
                names: names.to_owned(),
                scan: scan.clone(),
            },
        );
        Some(scan)
    }
}

/// Adds `words` to `set`, copying only new ones: files share most classes.
fn add_all<'w>(set: &mut StrSet, words: impl IntoIterator<Item = &'w String>) {
    for w in words {
        if !set.contains(w) {
            set.insert(w.clone());
        }
    }
}

/// candidateTokens extracts Tailwind-looking tokens from source text.
pub fn candidate_tokens(src: &str) -> Vec<String> {
    candidate_tokens_names(src.as_bytes(), None)
}

/// candidateTokensNames also keeps the bare words in names.
pub fn candidate_tokens_names(src: &[u8], names: Option<&StrSet>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: StrSet = StrSet::new();
    extract_candidates(src, &mut |tok: &[u8]| {
        let tok = clean_candidate(tok);
        if tok.is_empty() {
            return;
        }
        let tok = String::from_utf8_lossy(tok);
        if seen.contains(tok.as_ref()) || !looks_like_utility_names(&tok, names) {
            return;
        }
        seen.insert(tok.to_string());
        out.push(tok.into_owned());
    });
    out
}

fn is_token_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            b'-' | b'_' | b'.' | b'/' | b'%' | b'#' | b'!' | b':' | b'@' | b'*'
        )
}

fn extract_candidates(src: &[u8], emit: &mut dyn FnMut(&[u8])) {
    let n = src.len();
    let mut i = 0;
    while i < n {
        let mut c = src[i];
        if c == b'\\' && i + 1 < n && matches!(src[i + 1], b'n' | b't' | b'r') {
            i += 2;
            continue;
        }
        if !is_token_byte(c) && c != b'[' && c != b'(' {
            i += 1;
            continue;
        }
        let mut start = i;
        while i < n {
            c = src[i];
            if is_token_byte(c) {
                i += 1;
                continue;
            }
            if c == b'[' || c == b'(' {
                let Some(end) = match_group(src, i) else {
                    break;
                };
                if is_code_group(src, start, i, end) {
                    emit(&src[start..i]);
                    extract_candidates(&src[i + 1..end - 1], emit);
                    i = end;
                    start = i;
                    continue;
                }
                i = end;
                continue;
            }
            break;
        }
        if i > start {
            emit(&src[start..i]);
        } else {
            i += 1;
        }
    }
}

fn match_group(src: &[u8], i: usize) -> Option<usize> {
    let mut stack: Vec<u8> = Vec::new();
    let limit = (i + MAX_GROUP_LEN).min(src.len());
    let mut j = i;
    while j < limit {
        let c = src[j];
        match c {
            b'[' => stack.push(b']'),
            b'(' => stack.push(b')'),
            b']' | b')' => {
                if stack.last() != Some(&c) {
                    return None;
                }
                stack.pop();
                if stack.is_empty() {
                    return Some(j + 1);
                }
            }
            b'\'' | b'"' | b'`' => {
                let mut k = j + 1;
                while k < limit && src[k] != c {
                    if matches!(src[k], b' ' | b'\n' | b'\t' | b'\r') {
                        return None;
                    }
                    if src[k] == b'\\' {
                        k += 1;
                    }
                    k += 1;
                }
                if k >= limit {
                    return None;
                }
                j = k;
            }
            b' ' | b'\n' | b'\t' | b'\r' | b'{' | b'}' | b';' => return None,
            _ => {}
        }
        j += 1;
    }
    None
}

fn is_code_group(src: &[u8], start: usize, open: usize, end: usize) -> bool {
    let inner = &src[open + 1..end - 1];
    let prev = if open > start { src[open - 1] } else { 0 };
    if src[open] == b'(' {
        return prev != b'-' && prev != b'/';
    }
    if open == start || prev == b'-' || prev == b':' || prev == b'/' || prev == b'@' {
        if !inner.is_empty() && matches!(inner[0], b'"' | b'\'' | b'`') {
            return open == start;
        }
        return false;
    }
    true
}

fn clean_candidate(mut tok: &[u8]) -> &[u8] {
    while tok.first() == Some(&b'.') {
        tok = &tok[1..];
    }
    while tok.last() == Some(&b'.') {
        tok = &tok[..tok.len() - 1];
    }
    tok
}

/// splitCandidate splits a candidate at depth-0 colons.
pub fn split_candidate(tok: &str) -> (Vec<&str>, &str) {
    let b = tok.as_bytes();
    let mut variants = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    let mut quote = 0u8;
    for (i, &c) in b.iter().enumerate() {
        if quote != 0 {
            if c == quote {
                quote = 0;
            }
            continue;
        }
        match c {
            b'\'' | b'"' | b'`' => {
                if depth > 0 {
                    quote = c;
                }
            }
            b'[' | b'(' => depth += 1,
            b']' | b')' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            b':' => {
                if depth == 0 {
                    variants.push(&tok[start..i]);
                    start = i + 1;
                }
            }
            _ => {}
        }
    }
    (variants, &tok[start..])
}

/// looksLikeUtilityNames reports whether a token has the shape of a utility.
pub fn looks_like_utility_names(tok: &str, names: Option<&StrSet>) -> bool {
    if tok.is_empty() || tok.len() > 300 {
        return false;
    }
    if tok.ends_with('-') || tok.ends_with(':') || tok.starts_with("--") {
        return false;
    }
    let b = tok.as_bytes();
    let mut depth = 0i64;
    let mut quote = 0u8;
    for &c in b {
        if quote != 0 {
            if c == quote {
                quote = 0;
            }
            continue;
        }
        match c {
            b'\'' | b'"' | b'`' => {
                if depth > 0 {
                    quote = c;
                }
            }
            b'[' | b'(' => depth += 1,
            b']' | b')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    if depth != 0 || quote != 0 {
        return false;
    }
    let (variants, base) = split_candidate(tok);
    if variants.iter().any(|v| v.is_empty()) {
        return false;
    }
    let base = base.strip_suffix('!').unwrap_or(base);
    let mut base = base.strip_prefix('!').unwrap_or(base);
    if base.is_empty() {
        return false;
    }
    if base.starts_with('[') {
        return base.ends_with(']') && base.contains(':');
    }
    if let Some(r) = base.strip_prefix('-') {
        base = r;
        if base.is_empty() || !base.as_bytes()[0].is_ascii_lowercase() {
            return false;
        }
    }
    if base.contains('-') {
        return true;
    }
    if let Some(name) = base.strip_prefix("@container")
        && (name.is_empty() || (name.starts_with('/') && name.len() > 1))
    {
        return true;
    }
    is_bare_utility(base) || names.is_some_and(|n| n.contains(base))
}

static VAR_REF_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?-u)(?:var\([\t\n\f\r ]*|\()--([A-Za-z0-9_-]+)").unwrap());
static VAR_DECL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("(?-u)(?:^|[\\t\\n\\f\\r \"'`\\[;{])--([A-Za-z0-9_-]+)(?:[\\t\\n\\f\\r ]*:|[\"'`][\\t\\n\\f\\r ]*[:,)])").unwrap()
});

/// collectVars records the custom properties text reads and sets.
pub fn collect_vars(text: &str, refs: &mut StrSet, decls: &mut StrSet) {
    collect_vars_bytes(text.as_bytes(), refs, decls);
}

fn collect_vars_bytes(text: &[u8], refs: &mut StrSet, decls: &mut StrSet) {
    if !crate::goutil::contains(text, b"--") {
        return;
    }
    for m in VAR_REF_RE.captures_iter(text) {
        refs.insert(String::from_utf8_lossy(&m[1]).into_owned());
    }
    for m in VAR_DECL_RE.captures_iter(text) {
        decls.insert(String::from_utf8_lossy(&m[1]).into_owned());
    }
}
