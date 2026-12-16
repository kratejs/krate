//! Runs `krate config` in process on every fixture under tests/fixtures and
//! compares exit code, stdout and stderr with expected.json, which
//! scripts/gen-golden.mjs generated from the Go CLI.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use krate_config::cli::{Invocation, run_config};
use krate_config::json::{self, Json};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

fn field<'a>(v: &'a Json, key: &str) -> &'a Json {
    v.get(key).unwrap_or(&Json::Null)
}

fn string_field(v: &Json, key: &str) -> String {
    field(v, key).as_str().unwrap_or("").to_string()
}

/// Lines of a thrown error's stack trace ("    at ..."), which depend on the
/// JavaScript engine's bundling and are not compared.
fn drop_stack(s: &str) -> String {
    s.split('\n')
        .filter(|l| !l.starts_with("    at "))
        .collect::<Vec<_>>()
        .join("\n")
}

struct Case {
    name: String,
    dir: PathBuf,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    /// Known differences from Go, described in case.json "known".
    normalize_stack: bool,
}

fn load_case(dir: &Path) -> Case {
    let name = dir.file_name().unwrap().to_string_lossy().into_owned();
    let mut args = vec!["config".to_string()];
    let mut env = BTreeMap::new();
    let mut normalize_stack = false;
    if let Ok(raw) = std::fs::read(dir.join("case.json")) {
        let spec = json::parse(&raw).expect("case.json");
        if let Json::Array(a) = field(&spec, "args") {
            args.extend(a.iter().filter_map(|v| v.as_str().map(String::from)));
        }
        if let Json::Object(pairs) = field(&spec, "env") {
            for (k, v) in pairs {
                env.insert(k.clone(), v.as_str().unwrap_or("").to_string());
            }
        }
        normalize_stack = matches!(field(&spec, "normalizeStack"), Json::Bool(true));
    }
    Case {
        name,
        dir: dir.to_path_buf(),
        args,
        env,
        normalize_stack,
    }
}

#[test]
fn golden_fixtures_match_go() {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(fixtures())
        .expect("fixtures")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    assert!(
        dirs.len() >= 25,
        "expected at least 25 fixtures, found {}",
        dirs.len()
    );
    let mut failures = Vec::new();
    for dir in &dirs {
        let case = load_case(dir);
        let root = case.dir.to_string_lossy().into_owned();
        let mut env = case.env.clone();
        if let Ok(p) = std::env::var("PATH") {
            env.insert("PATH".into(), p);
        }
        if let Ok(h) = std::env::var("HOME") {
            env.insert("HOME".into(), h);
        }
        env.insert("PWD".into(), root.clone());
        let out = run_config(&Invocation {
            args: case.args.clone(),
            cwd: root.clone(),
            env,
        });
        let raw = std::fs::read(case.dir.join("expected.json")).expect("expected.json");
        let want = json::parse(&raw).expect("expected.json parses");
        let redact = |s: &str| s.split(root.as_str()).collect::<Vec<_>>().join("$ROOT");
        let mut got_stderr = redact(&out.stderr);
        let mut want_stderr = string_field(&want, "stderr");
        if case.normalize_stack {
            got_stderr = drop_stack(&got_stderr);
            want_stderr = drop_stack(&want_stderr);
        }
        let want_code = match field(&want, "code") {
            Json::Number(n) => n.parse::<i32>().unwrap_or(-1),
            _ => -1,
        };
        let got_stdout = redact(&out.stdout);
        let want_stdout = string_field(&want, "stdout");
        if out.code != want_code || got_stdout != want_stdout || got_stderr != want_stderr {
            failures.push(format!(
                "{}:\n  exit: go {want_code} rust {}\n  stdout equal: {}\n  stderr go:   {want_stderr:?}\n  stderr rust: {got_stderr:?}{}",
                case.name,
                out.code,
                got_stdout == want_stdout,
                if got_stdout == want_stdout {
                    String::new()
                } else {
                    format!("\n  stdout go:   {want_stdout:?}\n  stdout rust: {got_stdout:?}")
                }
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} fixtures differ from Go:\n{}",
        failures.len(),
        dirs.len(),
        failures.join("\n")
    );
}
