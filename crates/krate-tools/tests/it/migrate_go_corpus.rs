//! Replays the projects Go's internal/migrate tests scan (196 scans from
//! 154 tests, recorded with the fixture tree, the options and Go's report)
//! and requires the Rust plan to equal Go's: every report field and every
//! planned file's content.
//!
//! The fixtures were recorded by running `go test ./internal/migrate` on a
//! copy of the Go package whose ScanNextWithOptions dumps each call; paths
//! under the test's temp directory are stored relative to it.

use std::path::{Path, PathBuf};

use base64::Engine;
use krate_tools::migrate::{ScanOptions, scan_next_with_options};
use serde_json::Value;

fn b64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .expect("base64")
}

/// Fixtures Go's test changes package state for (the release table), so a
/// recorded scan cannot replay them; a unit test covers each instead.
const NOT_REPLAYABLE: [&str; 1] = ["TestMigratedImportsGetTheirOwnPackageVersions-1"];

/// Replaces every occurrence of `from` in the strings of v.
fn rebase(v: &mut Value, from: &str, to: &str) {
    match v {
        Value::String(s) => {
            if s.contains(from) {
                *s = s.replace(from, to);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| rebase(x, from, to)),
        Value::Object(o) => o.values_mut().for_each(|x| rebase(x, from, to)),
        _ => {}
    }
}

/// Text the two config evaluators word differently: a path printed relative
/// to each test's working directory, and QuickJS's ReferenceError (Go's
/// engine quotes the name).
fn normalize(v: &mut Value, rel_path: &regex::Regex, quoted_ref: &regex::Regex) {
    match v {
        Value::String(s) => {
            let t = rel_path.replace_all(s, "@base/");
            let t = quoted_ref.replace_all(&t, "ReferenceError: $1 is not defined");
            *s = t.into_owned();
        }
        Value::Array(a) => a
            .iter_mut()
            .for_each(|x| normalize(x, rel_path, quoted_ref)),
        Value::Object(o) => o
            .values_mut()
            .for_each(|x| normalize(x, rel_path, quoted_ref)),
        _ => {}
    }
}

/// The first path where a and b differ.
fn first_diff(a: &Value, b: &Value, path: &str) -> Option<String> {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let mut keys: Vec<&String> = x.keys().chain(y.keys()).collect();
            keys.sort();
            keys.dedup();
            for k in keys {
                let p = format!("{path}.{k}");
                match (x.get(k), y.get(k)) {
                    (Some(u), Some(v)) => {
                        if let Some(d) = first_diff(u, v, &p) {
                            return Some(d);
                        }
                    }
                    (u, v) => return Some(format!("{p}: go {u:?} rust {v:?}")),
                }
            }
            None
        }
        (Value::Array(x), Value::Array(y)) => {
            for (i, (u, v)) in x.iter().zip(y).enumerate() {
                if let Some(d) = first_diff(u, v, &format!("{path}[{i}]")) {
                    return Some(d);
                }
            }
            (x.len() != y.len()).then(|| format!("{path}: go {} items, rust {}", x.len(), y.len()))
        }
        _ => (a != b).then(|| format!("{path}: go {a} rust {b}")),
    }
}

fn replay(fixture: &Path, scratch: &Path) -> Result<(), String> {
    let d: Value = serde_json::from_slice(&std::fs::read(fixture).unwrap()).unwrap();
    let go_base = d["base"].as_str().unwrap().to_string();
    let base = scratch.join(fixture.file_stem().unwrap());
    let base_s = base.to_string_lossy().replace('\\', "/");
    std::fs::create_dir_all(&base).unwrap();
    for (rel, content) in d["files"].as_object().unwrap() {
        let p = base.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b64(content.as_str().unwrap())).unwrap();
    }
    for (rel, target) in d["links"].as_object().unwrap() {
        let p = base.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let t = target.as_str().unwrap().replace(&go_base, &base_s);
        krate_diag::paths::link_dir(t, &p).unwrap();
    }
    // Go found a Krate checkout only where it recorded one; elsewhere the
    // replay points at a path that has none, so the test binary's own
    // location never matters.
    let checkout = d["checkout"].as_str().unwrap();
    let krate_root = match checkout.strip_prefix("@base/") {
        Some(rel) => base.join(rel).to_string_lossy().into_owned(),
        None if checkout.is_empty() => base
            .join("no-krate-checkout")
            .to_string_lossy()
            .into_owned(),
        None => checkout.to_string(),
    };
    let opts = ScanOptions {
        no_update_package: d["opts"]["noUpdatePackage"].as_bool().unwrap(),
        krate_version: d["opts"]["krateVersion"].as_str().unwrap().to_string(),
        krate_root,
        offline: true,
        ..Default::default()
    };
    let root = base.join(d["root"].as_str().unwrap());
    let got = scan_next_with_options(&root.to_string_lossy(), &opts);
    let go_err = d["error"].as_str().unwrap().replace(&go_base, &base_s);
    let rep = match got {
        Err(e) if !go_err.is_empty() => {
            return if e == go_err {
                Ok(())
            } else {
                Err(format!("error: go {go_err:?} rust {e:?}"))
            };
        }
        Err(e) => return Err(format!("rust failed: {e}")),
        Ok(_) if !go_err.is_empty() => return Err(format!("go failed ({go_err}), rust planned")),
        Ok(r) => r,
    };
    let mut want = d["report"].clone();
    rebase(&mut want, &go_base, &base_s);
    let mut have = serde_json::to_value(&rep).unwrap();
    let rel_path = regex::Regex::new(r"(?:\.\./)+[^\s\x22]*?/Test[A-Za-z0-9]+?(?:-\d+)?/").unwrap();
    let quoted_ref = regex::Regex::new(r"ReferenceError: '([^']+)' is not defined").unwrap();
    normalize(&mut want, &rel_path, &quoted_ref);
    normalize(&mut have, &rel_path, &quoted_ref);
    // No relative path leads from one Windows drive to another.
    rebase(&mut want, &format!("{base_s}/"), "@base/");
    rebase(&mut have, &format!("{base_s}/"), "@base/");
    if let Some(diff) = first_diff(&want, &have, "report") {
        return Err(diff);
    }
    for f in &rep.files {
        // The Rust helper has the same exports and is written so that the
        // build can run it, which Go's text did not allow.
        if f.target == "src/migrated/next-router.ts" {
            continue;
        }
        let want = b64(d["contents"][&f.target].as_str().unwrap_or(""));
        let text_norm = |b: &[u8]| -> Vec<u8> {
            match std::str::from_utf8(b) {
                Ok(s) => {
                    let mut v = Value::String(s.replace(&go_base, &base_s));
                    normalize(&mut v, &rel_path, &quoted_ref);
                    rebase(&mut v, &format!("{base_s}/"), "@base/");
                    v.as_str().unwrap_or("").as_bytes().to_vec()
                }
                Err(_) => b.to_vec(),
            }
        };
        let want = text_norm(&want);
        let content = text_norm(&f.content);
        if want != content {
            let (w, h) = (
                String::from_utf8_lossy(&want),
                String::from_utf8_lossy(&content),
            );
            let line = w
                .lines()
                .zip(h.lines())
                .position(|(a, b)| a != b)
                .unwrap_or(0);
            return Err(format!(
                "content of {}: first differing line {}:\n  go:   {:?}\n  rust: {:?}",
                f.target,
                line + 1,
                w.lines().nth(line).unwrap_or(""),
                h.lines().nth(line).unwrap_or("")
            ));
        }
    }
    Ok(())
}

#[test]
fn rust_plans_equal_the_go_test_corpus() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/migrate-go");
    let mut fixtures: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    fixtures.sort();
    assert_eq!(fixtures.len(), 196, "fixture count");
    let scratch = tempfile::tempdir().unwrap();
    let only = std::env::var("MIGRATE_FIXTURE").unwrap_or_default();
    let mut failures = Vec::new();
    for f in &fixtures {
        let name = f.file_stem().unwrap().to_string_lossy().into_owned();
        if (!only.is_empty() && !name.contains(&only)) || NOT_REPLAYABLE.contains(&name.as_str()) {
            continue;
        }
        if let Err(e) = replay(f, scratch.path()) {
            failures.push(format!("{name}: {e}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} fixtures differ from Go:\n{}",
        failures.len(),
        fixtures.len(),
        failures.join("\n")
    );
}
