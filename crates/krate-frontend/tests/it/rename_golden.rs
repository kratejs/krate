//! Compares the shadowed-name renaming with Go's renameShadowed
//! (internal/parser/tsrename.go), dumped by scripts/regen-rename.sh into
//! tests/fixtures/rename/golden.json: for each TypeScript file, the source
//! offsets whose identifier Go respells, with the final name.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use krate_frontend::parse::{ParseOptions, parse_program};
use krate_frontend::rename::{RenameReport, rename_shadowed};
use oxc_allocator::Allocator;
use oxc_ast::ast::{BindingIdentifier, IdentifierReference, JSXIdentifier};
use oxc_ast_visit::Visit;
use serde_json::Value;

fn repo_root() -> PathBuf {
    krate_diag::paths::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../.."))
        .unwrap()
}

#[derive(Default)]
struct Sites {
    src_len: usize,
    renamed: BTreeMap<u32, String>,
    src: String,
}

impl Sites {
    fn note(&mut self, start: u32, end: u32, name: &str) {
        let (s, e) = (start as usize, end as usize);
        if e <= self.src_len && self.src.get(s..e) != Some(name) {
            self.renamed.insert(start, name.to_string());
        }
    }
}

impl<'a> Visit<'a> for Sites {
    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        self.note(it.span.start, it.span.end, it.name.as_str());
    }
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.note(it.span.start, it.span.end, it.name.as_str());
    }
    fn visit_jsx_identifier(&mut self, it: &JSXIdentifier<'a>) {
        self.note(it.span.start, it.span.end, it.name.as_str());
    }
}

/// Renames one file; None when it does not parse.
fn rename_file(path: &Path) -> Option<(RenameReport, BTreeMap<u32, String>)> {
    let src = std::fs::read_to_string(path).unwrap();
    let alloc = Allocator::default();
    let opts = ParseOptions {
        rename_shadowed: Some(false),
        ..ParseOptions::default()
    };
    let (mut program, errors) = parse_program(&alloc, path, &src, &opts);
    if !errors.is_empty() {
        return None;
    }
    let report = rename_shadowed(&alloc, &mut program);
    let mut sites = Sites {
        src_len: src.len(),
        src: src.clone(),
        ..Sites::default()
    };
    sites.visit_program(&program);
    Some((report, sites.renamed))
}

/// Where Go gives up and esbuild prints the file, the expected outcome.
fn go_bail(key: &str, reason: &str) -> Option<Expect> {
    let fixture = key.rsplit('/').next().unwrap_or(key);
    if reason.contains("direct `eval`") {
        return Some(Expect::Skipped("a direct `eval`"));
    }
    if reason.contains("a `var` that crosses") {
        return Some(Expect::Skipped(
            "a `var` that crosses a binding of the same name",
        ));
    }
    if reason.contains("parameter named like its function") {
        return Some(Expect::Skipped(
            "a parameter named like its function expression",
        ));
    }
    if reason.contains("`this` at the top level") {
        return Some(Expect::Renamed(&[]));
    }
    if reason.contains("function declaration inside a block") {
        // esbuild scopes the function to its block.
        return Some(match fixture {
            "fn_in_block.ts" => Expect::Renamed(&[(79, "t3"), (90, "t3")]),
            "misc.tsx" => Expect::Renamed(&[]),
            "shadow.tsx" => Expect::Renamed(&[(366, "t2"), (620, "tab2"), (635, "tab2")]),
            _ => return None,
        });
    }
    None
}

enum Expect {
    Skipped(&'static str),
    Renamed(&'static [(u32, &'static str)]),
}

/// Rust renames these and Go does not, with the reason.
const KNOWN_DIFFS: &[(&str, u32, &str, &str)] = &[(
    "crates/krate-frontend/tests/fixtures/rename/enum_refs.ts",
    70,
    "E2",
    "Go folds `E.Green + 1` to a constant while lowering the enum",
)];

/// Builds write these and git ignores them: a fresh checkout has none, and a
/// later build writes other text than Go saw.
const GENERATED: &[&str] = &["/src/krate-env.d.ts", "/src/krate-content.d.ts"];

/// FNV-1a of a text, whatever its line ends.
fn text_hash(text: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (i, &b) in text.iter().enumerate() {
        if b == b'\r' && text.get(i + 1) == Some(&b'\n') {
            continue;
        }
        h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
    format!("{h:016x}")
}

struct Counts {
    files: usize,
    compared: usize,
    renamed_files: usize,
    renamed_sites: usize,
    go_unsupported: usize,
    bails: usize,
}

/// `sources` has the hashes of the files as Go saw them: one edited since has
/// no expected result.
fn check(golden: &Path, base: &Path, sources: &BTreeMap<String, String>) -> Counts {
    let want: BTreeMap<String, Value> =
        serde_json::from_str(&std::fs::read_to_string(golden).unwrap()).unwrap();
    let mut failures = Vec::new();
    let mut known_seen = 0;
    let mut counts = Counts {
        files: want.len(),
        compared: 0,
        renamed_files: 0,
        renamed_sites: 0,
        go_unsupported: 0,
        bails: 0,
    };
    for (key, v) in &want {
        if GENERATED.iter().any(|g| key.ends_with(g)) {
            continue;
        }
        let path = base.join(key);
        if sources.get(key).is_some_and(|h| {
            std::fs::read(&path).map_or(true, |text| *h != text_hash(&text))
        }) {
            continue;
        }
        let got = rename_file(&path);
        if let Some(err) = v.get("error").and_then(Value::as_str) {
            if v["stage"] == "parse" {
                // Go's parser rejects it (decorators, enum names reused).
                counts.go_unsupported += 1;
                continue;
            }
            counts.bails += 1;
            let Some(expect) = go_bail(key, err) else {
                failures.push(format!("{key}: unexpected Go error {err}"));
                continue;
            };
            let Some((report, renamed)) = got else {
                failures.push(format!("{key}: Rust parse failed"));
                continue;
            };
            match expect {
                Expect::Skipped(why) => {
                    if report.skipped != Some(why) || !renamed.is_empty() {
                        failures.push(format!("{key}: want skipped ({why}), got {report:?}"));
                    }
                }
                Expect::Renamed(list) => {
                    let want: BTreeMap<u32, String> =
                        list.iter().map(|(o, n)| (*o, n.to_string())).collect();
                    if renamed != want || report.skipped.is_some() {
                        failures.push(format!("{key}: want {want:?}, got {renamed:?}"));
                    }
                }
            }
            continue;
        }
        let Some((report, renamed)) = got else {
            failures.push(format!("{key}: Rust parse failed, Go parsed it"));
            continue;
        };
        counts.compared += 1;
        if report.skipped.is_some() {
            failures.push(format!("{key}: Rust skipped: {report:?}"));
            continue;
        }
        let mut want_map = BTreeMap::new();
        for (off, name) in v["renamed"].as_object().unwrap() {
            let off: u32 = off.parse().unwrap();
            match name {
                // Lowering placed two nodes here: the declaration of an enum
                // or namespace and its closure parameter.
                Value::Array(names) => {
                    assert_eq!(names.len(), 2);
                    assert!(!renamed.contains_key(&off), "{key}:{off}");
                    assert!(
                        report.closures.iter().any(|(span, n)| span.start <= off
                            && off < span.end
                            && n == names[1].as_str().unwrap()),
                        "{key}:{off}"
                    );
                }
                _ => {
                    want_map.insert(off, name.as_str().unwrap().to_string());
                }
            }
        }
        for (k, off, expected, _) in KNOWN_DIFFS {
            if *k == key {
                assert!(want_map.insert(*off, (*expected).into()).is_none());
                known_seen += 1;
            }
        }
        if !want_map.is_empty() {
            counts.renamed_files += 1;
            counts.renamed_sites += want_map.len();
        }
        if renamed != want_map {
            let mut lines = Vec::new();
            for (o, n) in &want_map {
                if renamed.get(o) != Some(n) {
                    lines.push(format!("  @{o}: go {n}, rust {:?}", renamed.get(o)));
                }
            }
            for (o, n) in &renamed {
                if !want_map.contains_key(o) {
                    lines.push(format!("  @{o}: go -, rust {n}"));
                }
            }
            failures.push(format!("{key}:\n{}", lines.join("\n")));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} files differ from Go:\n{}",
        failures.len(),
        want.len(),
        failures
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    if golden.starts_with(repo_root()) {
        assert_eq!(
            known_seen,
            KNOWN_DIFFS.len(),
            "known differences not exercised"
        );
    }
    counts
}

#[test]
fn rename_matches_go_golden() {
    let repo = repo_root();
    let golden = repo.join("crates/krate-frontend/tests/fixtures/rename/golden.json");
    let sources = std::fs::read_to_string(golden.with_file_name("sources.json")).unwrap();
    let c = check(&golden, &repo, &serde_json::from_str(&sources).unwrap());
    eprintln!(
        "rename golden: {} files, {} compared, {} with renames ({} sites), {} Go bails, {} Go parse errors",
        c.files, c.compared, c.renamed_files, c.renamed_sites, c.bails, c.go_unsupported
    );
    assert!(
        c.compared > 200 && c.renamed_sites > 250,
        "too few renamed sites: {}",
        c.renamed_sites
    );
    let fixtures = std::fs::read_dir(repo.join("crates/krate-frontend/tests/fixtures/rename"))
        .unwrap()
        .filter(|e| {
            let p = e.as_ref().unwrap().path();
            matches!(p.extension().and_then(|x| x.to_str()), Some("ts" | "tsx"))
        })
        .count();
    assert!(fixtures >= 40, "{fixtures} handwritten cases");
}

/// Checks a golden dumped from another tree: KRATE_RENAME_EXTRA_GOLDEN is
/// the golden and KRATE_RENAME_EXTRA_BASE the directory its keys are
/// relative to (see scripts/regen-rename.sh).
#[test]
#[ignore]
fn rename_matches_extra_golden() {
    let golden = std::env::var("KRATE_RENAME_EXTRA_GOLDEN").unwrap();
    let base = PathBuf::from(std::env::var("KRATE_RENAME_EXTRA_BASE").unwrap());
    let c = check(Path::new(&golden), &base, &BTreeMap::new());
    eprintln!(
        "extra rename golden: {} files, {} compared, {} with renames ({} sites), {} Go bails, {} Go parse errors",
        c.files, c.compared, c.renamed_files, c.renamed_sites, c.bails, c.go_unsupported
    );
}
