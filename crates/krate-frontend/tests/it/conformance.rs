//! Parser conformance gate for Stage 2, ported from
//! packages/compiler/internal/conformance/conformance_test.go.
//!
//! Each corpus case is parsed with `krate_frontend::parse`, printed with
//! `krate_frontend::print`, and both the original and the printed source are
//! normalized through esbuild (scripts/esbuild-normalize.mjs, the same
//! options as Go's normalize()). A case passes when the normalized forms
//! match, first strictly and then with esbuild's syntax minification.
//! Must-error cases pass when there is at least one error. Positive cases
//! esbuild rejects are skipped.
//!
//! The test fails when a case from Go's baseline (testdata/baseline.json)
//! or from tests/conformance-baseline.json does not pass.
//!
//! Environment:
//! - KRATE_CONFORMANCE_UPDATE=1 rewrites tests/conformance-baseline.json.
//! - KRATE_CONFORMANCE_SUMMARY=path.json writes counts and failures.
//! - KRATE_CONFORMANCE_MARKDOWN=path.md writes the pass-rate table.
//! - KRATE_CONFORMANCE_SHOW=substr prints source, errors and output of
//!   matching cases (run with --nocapture).
//! - KRATE_REQUIRE_E2E=1 fails instead of skipping without node or esbuild.
//! - KRATE_ESBUILD=path overrides the esbuild package the script loads.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use krate_frontend::parse::{ParseOptions, parse};
use krate_frontend::print::{PrintOptions, print};
use oxc_allocator::Allocator;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
struct Case {
    id: String,
    suite: String,
    src: String,
    jsx: bool,
    negative: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Pass,
    Fail,
    Skip,
}

struct CaseResult {
    status: Status,
    reason: String,
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn corpus_dir() -> PathBuf {
    repo_root().join("packages/compiler/internal/conformance/testdata")
}

fn rust_baseline_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance-baseline.json")
}

fn walk_files(root: &Path, matches: &dyn Fn(&Path) -> bool, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(root)
        .unwrap_or_else(|e| panic!("walk {}: {e}", root.display()))
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            walk_files(&p, matches, out);
        } else if matches(&p) {
            out.push(p);
        }
    }
}

fn rel_slash(root: &Path, p: &Path) -> String {
    let rel = p.strip_prefix(root).unwrap();
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn load_test262(dir: &Path) -> Vec<Case> {
    let root = dir.join("test262");
    let mut files = Vec::new();
    walk_files(
        &root,
        &|p| p.extension().is_some_and(|e| e == "js"),
        &mut files,
    );
    files
        .iter()
        .map(|p| {
            let mut src = fs::read_to_string(p).unwrap();
            let mut meta = "";
            if let Some(i) = src.find("/*---")
                && let Some(j) = src[i..].find("---*/")
            {
                meta = &src[i + 5..i + j];
            }
            let neg = meta.contains("negative:");
            if meta.contains("onlyStrict") {
                src = format!("\"use strict\";\n{src}");
            }
            Case {
                id: format!("test262:{}", rel_slash(&root, p)),
                suite: if neg {
                    "test262/negative"
                } else {
                    "test262/positive"
                }
                .into(),
                src,
                jsx: false,
                negative: neg,
            }
        })
        .collect()
}

fn load_babel(dir: &Path) -> Vec<Case> {
    let root = dir.join("babel-jsx");
    let mut files = Vec::new();
    walk_files(
        &root,
        &|p| p.file_name().is_some_and(|n| n == "input.js"),
        &mut files,
    );
    files
        .iter()
        .map(|p| {
            let rel = rel_slash(&root, p.parent().unwrap());
            let neg = rel.starts_with("errors/");
            Case {
                id: format!("babel-jsx:{rel}"),
                suite: if neg {
                    "babel-jsx/negative"
                } else {
                    "babel-jsx/positive"
                }
                .into(),
                src: fs::read_to_string(p).unwrap(),
                jsx: true,
                negative: neg,
            }
        })
        .collect()
}

/// Reads `=== name` / `=== name !` headers, each followed by one case.
fn load_handwritten(path: &Path, suite: &str, jsx: bool) -> Vec<Case> {
    let text = fs::read_to_string(path).unwrap();
    let mut cases = Vec::new();
    let mut cur: Option<Case> = None;
    let mut body: Vec<&str> = Vec::new();
    let flush = |cur: &mut Option<Case>, body: &mut Vec<&str>, cases: &mut Vec<Case>| {
        if let Some(mut c) = cur.take() {
            c.src = body.join("\n") + "\n";
            cases.push(c);
        }
        body.clear();
    };
    for line in text.trim_end_matches('\n').split('\n') {
        if let Some(rest) = line.strip_prefix("=== ") {
            flush(&mut cur, &mut body, &mut cases);
            let mut name = rest.trim();
            let mut neg = false;
            if let Some(n) = name.strip_suffix(" !") {
                neg = true;
                name = n.trim();
            }
            cur = Some(Case {
                id: format!("{suite}:{name}"),
                suite: format!("{suite}/{}", if neg { "negative" } else { "positive" }),
                src: String::new(),
                jsx,
                negative: neg,
            });
            continue;
        }
        body.push(line);
    }
    flush(&mut cur, &mut body, &mut cases);
    cases
}

fn load_cases() -> Vec<Case> {
    let dir = corpus_dir();
    let mut cases = load_test262(&dir);
    cases.extend(load_babel(&dir));
    cases.extend(load_handwritten(
        &dir.join("handwritten/jsx.txt"),
        "jsx-handwritten",
        true,
    ));
    cases.extend(load_handwritten(
        &dir.join("handwritten/es.txt"),
        "es-handwritten",
        false,
    ));
    cases.sort_by(|a, b| a.id.cmp(&b.id));
    cases
}

/// Krate's side: parse with the frontend API, print without errors.
struct Printed {
    printed: String,
    errors: Vec<String>,
    panic: Option<String>,
}

fn krate_parse(c: &Case) -> Printed {
    // Go parses every case with one JSX-enabled parser; a .js path gives
    // the same source type here (JavaScript, JSX, unambiguous goal).
    let path = if c.jsx { "input.jsx" } else { "input.js" };
    let run = catch_unwind(AssertUnwindSafe(|| {
        let alloc = Allocator::default();
        let p = parse(&alloc, path, &c.src, &ParseOptions::default());
        let errors: Vec<String> = p.errors.iter().map(|d| d.to_string()).collect();
        let printed = if errors.is_empty() {
            print(p.program, &PrintOptions::default())
        } else {
            String::new()
        };
        (printed, errors)
    }));
    match run {
        Ok((printed, errors)) => Printed {
            printed,
            errors,
            panic: None,
        },
        Err(e) => Printed {
            printed: String::new(),
            errors: Vec::new(),
            panic: Some(
                e.downcast_ref::<String>()
                    .cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_else(|| "panic".into()),
            ),
        },
    }
}

#[derive(Serialize)]
struct NormItem<'a> {
    src: &'a str,
    jsx: bool,
    #[serde(rename = "minifySyntax")]
    minify_syntax: bool,
}

#[derive(Deserialize)]
struct NormOutput {
    esbuild: String,
    results: Vec<NormResult>,
}

#[derive(Deserialize, Clone)]
struct NormResult {
    code: Option<String>,
    error: Option<String>,
}

impl NormResult {
    fn get(&self) -> Result<&str, &str> {
        match (&self.code, &self.error) {
            (_, Some(e)) => Err(e),
            (Some(c), None) => Ok(c),
            (None, None) => Err("no output"),
        }
    }
}

enum NormError {
    /// node or esbuild is not available.
    Unavailable(String),
    Failed(String),
}

/// Runs one batch through the esbuild normalizer script.
fn normalize_batch(items: &[NormItem<'_>]) -> Result<NormOutput, NormError> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/esbuild-normalize.mjs");
    let mut child = Command::new("node")
        .arg(&script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| NormError::Unavailable(format!("cannot run node: {e}")))?;
    let input = serde_json::to_vec(&serde_json::json!({ "items": items })).unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let out = child
        .wait_with_output()
        .map_err(|e| NormError::Failed(e.to_string()))?;
    // A normalizer that exits early closes stdin: report its exit first.
    let written = writer.join().unwrap();
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("Cannot find module") || stderr.contains("ERR_MODULE_NOT_FOUND") {
            return Err(NormError::Unavailable(format!(
                "esbuild not found: {}",
                stderr
                    .lines()
                    .find(|l| l.contains("Cannot find module"))
                    .unwrap_or("")
                    .trim()
            )));
        }
        return Err(NormError::Failed(format!("normalizer failed: {stderr}")));
    }
    written.map_err(|e| NormError::Failed(format!("write to normalizer: {e}")))?;
    let parsed: NormOutput = serde_json::from_slice(&out.stdout)
        .map_err(|e| NormError::Failed(format!("normalizer output: {e}")))?;
    if parsed.results.len() != items.len() {
        return Err(NormError::Failed(
            "normalizer returned the wrong count".into(),
        ));
    }
    Ok(parsed)
}

fn short(s: &str, n: usize) -> String {
    let s = s.replace('\n', "\\n");
    if s.len() <= n {
        return s;
    }
    let mut end = n;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Where two strings first differ, as in Go's firstDiff.
fn first_diff(a: &str, b: &str) -> String {
    let i = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    let lo = i.saturating_sub(20);
    let cut = |s: &str| -> String {
        if lo > s.len() {
            return String::new();
        }
        let lo = floor_boundary(s, lo);
        let hi = floor_boundary(s, i + 40);
        s[lo..hi].to_string()
    };
    format!("want ...{}... got ...{}...", cut(a), cut(b))
}

#[derive(Serialize, Default, Clone, Copy)]
struct SuiteStats {
    pass: usize,
    fail: usize,
    skip: usize,
}

impl SuiteStats {
    fn rate(&self) -> f64 {
        if self.pass + self.fail == 0 {
            0.0
        } else {
            100.0 * self.pass as f64 / (self.pass + self.fail) as f64
        }
    }
}

#[derive(Serialize)]
struct Failure {
    id: String,
    reason: String,
}

#[derive(Serialize)]
struct Summary {
    suites: BTreeMap<String, SuiteStats>,
    total: SuiteStats,
    #[serde(rename = "passRate")]
    pass_rate: f64,
    failures: Vec<Failure>,
    /// Cases passing in Rust that are not in Go's baseline.
    #[serde(rename = "extraPasses")]
    extra_passes: Vec<String>,
}

fn table(s: &Summary) -> String {
    let mut b =
        String::from("| Suite | Pass | Fail | Skip | Pass rate |\n|---|---:|---:|---:|---:|\n");
    for (n, st) in &s.suites {
        b.push_str(&format!(
            "| {n} | {} | {} | {} | {:.1}% |\n",
            st.pass,
            st.fail,
            st.skip,
            st.rate()
        ));
    }
    b.push_str(&format!(
        "| **total** | {} | {} | {} | {:.1}% |\n",
        s.total.pass, s.total.fail, s.total.skip, s.pass_rate
    ));
    b
}

#[derive(Serialize, Deserialize, Default)]
struct Baseline {
    passing: Vec<String>,
}

fn read_baseline(path: &Path) -> Option<BTreeSet<String>> {
    let text = fs::read_to_string(path).ok()?;
    let bl: Baseline =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
    Some(bl.passing.into_iter().collect())
}

fn parallel_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(16);
    let chunk = items.len().div_ceil(workers).max(1);
    std::thread::scope(|s| {
        let handles: Vec<_> = items
            .chunks(chunk)
            .map(|part| s.spawn(|| part.iter().map(&f).collect::<Vec<_>>()))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    })
}

#[test]
fn conformance() {
    let cases = load_cases();
    assert!(!cases.is_empty(), "empty corpus");

    let parsed = parallel_map(&cases, krate_parse);

    // Normalize everything a positive case may need in one node process:
    // original and printed source, strict and with syntax minification.
    let mut items = Vec::new();
    let mut slots: Vec<Option<[usize; 4]>> = Vec::with_capacity(cases.len());
    for (c, p) in cases.iter().zip(&parsed) {
        if c.negative {
            slots.push(None);
            continue;
        }
        let base = items.len();
        for (src, minify_syntax) in [
            (c.src.as_str(), false),
            (p.printed.as_str(), false),
            (c.src.as_str(), true),
            (p.printed.as_str(), true),
        ] {
            items.push(NormItem {
                src,
                jsx: c.jsx,
                minify_syntax,
            });
        }
        slots.push(Some([base, base + 1, base + 2, base + 3]));
    }
    let norm = match normalize_batch(&items) {
        Ok(n) => n,
        Err(NormError::Unavailable(msg)) => {
            if std::env::var("KRATE_REQUIRE_E2E").as_deref() == Ok("1") {
                panic!("conformance needs node and esbuild: {msg}");
            }
            eprintln!("skipping conformance: {msg}");
            return;
        }
        Err(NormError::Failed(msg)) => panic!("{msg}"),
    };
    eprintln!(
        "conformance: {} cases, esbuild {} via node",
        cases.len(),
        norm.esbuild
    );

    let results: Vec<CaseResult> = cases
        .iter()
        .zip(&parsed)
        .zip(&slots)
        .map(|((c, p), slot)| judge(c, p, slot.map(|s| s.map(|i| &norm.results[i]))))
        .collect();

    if let Ok(sub) = std::env::var("KRATE_CONFORMANCE_SHOW")
        && !sub.is_empty()
    {
        for (c, p) in cases.iter().zip(&parsed) {
            if c.id.contains(&sub) {
                println!(
                    "case {}\n--- source\n{}\n--- errors: {:?}\n--- printed\n{}",
                    c.id, c.src, p.errors, p.printed
                );
            }
        }
    }

    let go_baseline = read_baseline(&corpus_dir().join("baseline.json"))
        .expect("Go baseline packages/compiler/internal/conformance/testdata/baseline.json");

    let mut summary = Summary {
        suites: BTreeMap::new(),
        total: SuiteStats::default(),
        pass_rate: 0.0,
        failures: Vec::new(),
        extra_passes: Vec::new(),
    };
    for (c, r) in cases.iter().zip(&results) {
        let st = summary.suites.entry(c.suite.clone()).or_default();
        match r.status {
            Status::Pass => {
                st.pass += 1;
                summary.total.pass += 1;
                if !go_baseline.contains(&c.id) {
                    summary.extra_passes.push(c.id.clone());
                }
            }
            Status::Fail => {
                st.fail += 1;
                summary.total.fail += 1;
                summary.failures.push(Failure {
                    id: c.id.clone(),
                    reason: r.reason.clone(),
                });
            }
            Status::Skip => {
                st.skip += 1;
                summary.total.skip += 1;
            }
        }
    }
    summary.pass_rate = summary.total.rate();
    let tbl = table(&summary);
    eprintln!("parser conformance (skips excluded from pass rate)\n{tbl}");
    for f in &summary.failures {
        eprintln!("fail: {}: {}", f.id, f.reason);
    }
    if !summary.extra_passes.is_empty() {
        eprintln!(
            "{} case(s) pass in Rust but not in Go's baseline:\n  {}",
            summary.extra_passes.len(),
            summary.extra_passes.join("\n  ")
        );
    }

    if let Ok(p) = std::env::var("KRATE_CONFORMANCE_SUMMARY")
        && !p.is_empty()
    {
        let mut b = serde_json::to_string_pretty(&summary).unwrap();
        b.push('\n');
        fs::write(&p, b).unwrap();
    }
    if let Ok(p) = std::env::var("KRATE_CONFORMANCE_MARKDOWN")
        && !p.is_empty()
    {
        fs::write(&p, format!("### Parser conformance (Rust)\n\n{tbl}")).unwrap();
    }

    let by_id: std::collections::HashMap<&str, &CaseResult> = cases
        .iter()
        .zip(&results)
        .map(|(c, r)| (c.id.as_str(), r))
        .collect();
    let mut problems = Vec::new();

    // The Stage 2 exit gate: every case Go passes must pass.
    for id in &go_baseline {
        match by_id.get(id.as_str()) {
            None => problems.push(format!("Go baseline case missing from corpus: {id}")),
            Some(r) if r.status != Status::Pass => {
                problems.push(format!("Go baseline case fails: {id}: {}", r.reason))
            }
            _ => {}
        }
    }

    if std::env::var("KRATE_CONFORMANCE_UPDATE").as_deref() == Ok("1") {
        let passing: Vec<String> = cases
            .iter()
            .zip(&results)
            .filter(|(_, r)| r.status == Status::Pass)
            .map(|(c, _)| c.id.clone())
            .collect();
        let mut b = serde_json::to_string_pretty(&Baseline { passing }).unwrap();
        b.push('\n');
        fs::write(rust_baseline_path(), b).unwrap();
        eprintln!("Rust baseline rewritten: {} passing", summary.total.pass);
    } else {
        let base = read_baseline(&rust_baseline_path()).unwrap_or_else(|| {
            panic!(
                "missing {}; create it with KRATE_CONFORMANCE_UPDATE=1",
                rust_baseline_path().display()
            )
        });
        for id in &base {
            match by_id.get(id.as_str()) {
                None => problems.push(format!(
                    "Rust baseline case missing from corpus: {id} (re-baseline with KRATE_CONFORMANCE_UPDATE=1)"
                )),
                Some(r) if r.status != Status::Pass => {
                    problems.push(format!("regression: {id}: {}", r.reason))
                }
                _ => {}
            }
        }
        let known: HashSet<&str> = base.iter().map(String::as_str).collect();
        let fixed: Vec<&str> = cases
            .iter()
            .zip(&results)
            .filter(|(c, r)| r.status == Status::Pass && !known.contains(c.id.as_str()))
            .map(|(c, _)| c.id.as_str())
            .collect();
        if !fixed.is_empty() {
            eprintln!(
                "{} newly passing case(s); run with KRATE_CONFORMANCE_UPDATE=1 to record them:\n  {}",
                fixed.len(),
                fixed.join("\n  ")
            );
        }
    }

    problems.sort();
    problems.dedup();
    assert!(
        problems.is_empty(),
        "{} conformance problem(s):\n{}",
        problems.len(),
        problems.join("\n")
    );
}

/// Port of Go's runCase given the parse and the normalized forms
/// [original strict, printed strict, original minified, printed minified].
fn judge(c: &Case, p: &Printed, norm: Option<[&NormResult; 4]>) -> CaseResult {
    let fail = |reason: String| CaseResult {
        status: Status::Fail,
        reason,
    };
    if let Some(msg) = &p.panic {
        return fail(format!("panic: {msg}"));
    }
    if c.negative {
        return if p.errors.is_empty() {
            fail("accepted invalid syntax".into())
        } else {
            CaseResult {
                status: Status::Pass,
                reason: String::new(),
            }
        };
    }
    let [want, got, want_min, got_min] = norm.expect("positive case without normalization");
    let want = match want.get() {
        Ok(w) => w,
        Err(e) => {
            return CaseResult {
                status: Status::Skip,
                reason: format!("esbuild rejects original: {}", short(e, 80)),
            };
        }
    };
    if let Some(e) = p.errors.first() {
        return fail(format!("parse error: {}", short(e, 160)));
    }
    let got = match got.get() {
        Ok(g) => g,
        Err(e) => return fail(format!("printed output invalid: {}", short(e, 80))),
    };
    if got != want {
        // Braces, empty statements and key quoting are style, not a
        // miscompile: retry with esbuild's syntax normalization.
        match (want_min.get(), got_min.get()) {
            (Ok(w2), Ok(g2)) if w2 == g2 => {}
            _ => return fail(format!("shape mismatch: {}", first_diff(want, got))),
        }
    }
    CaseResult {
        status: Status::Pass,
        reason: String::new(),
    }
}
