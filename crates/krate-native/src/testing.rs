//! `krate native test`: the files that test a running app, and the run of them
//! with the test runner of Node. Each test starts a shell of its own.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use krate_bundler::{BundleRequest, Bundler, EntryPoint, Platform, RolldownBundler, ScriptOptions};
use krate_diag::Diagnostic;
use rayon::prelude::*;
use regex::Regex;

use crate::project::relative;

const ENDINGS: [&str; 4] = [
    ".native.test.ts",
    ".native.test.mts",
    ".native.test.js",
    ".native.test.mjs",
];
const NOT_TESTS: [&str; 3] = ["node_modules", "dist", "dist-native"];
/// What the driver of `@krate/app` reads.
const SHELL_VAR: &str = "KRATE_TEST_SHELL";
const APP_VAR: &str = "KRATE_TEST_APP";
/// The oldest Node with the test runner that the driver needs.
const NODE: (u32, u32) = (20, 10);

fn is_test(name: &str) -> bool {
    ENDINGS.iter().any(|e| name.ends_with(e))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (path, name) = (entry.path(), entry.file_name());
        let name = name.to_string_lossy();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            if !name.starts_with('.') && !NOT_TESTS.contains(&&*name) {
                walk(&path, out);
            }
        } else if is_test(&name) {
            out.push(path);
        }
    }
}

/// A glob as an expression for a whole path. `*` and `?` stay in one segment
/// and `**` does not; `**/` also stands for no directory.
fn glob(pattern: &str) -> Option<Regex> {
    let mut out = String::from("^");
    let mut rest = pattern;
    while let Some(c) = rest.chars().next() {
        let (part, len) = if rest.starts_with("**/") {
            ("(?:.*/)?".to_owned(), 3)
        } else if rest.starts_with("**") {
            (".*".to_owned(), 2)
        } else {
            let part = match c {
                '*' => "[^/]*".to_owned(),
                '?' => "[^/]".to_owned(),
                c => regex::escape(c.encode_utf8(&mut [0; 4])),
            };
            (part, c.len_utf8())
        };
        out.push_str(&part);
        rest = &rest[len..];
    }
    Regex::new(&(out + "$")).ok()
}

/// The test files of a project. A pattern is a file, a directory, a glob, or a
/// part of a path below the root.
pub fn find(root: &Path, patterns: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut all = Vec::new();
    walk(root, &mut all);
    let mut chosen: BTreeSet<PathBuf> = BTreeSet::new();
    if patterns.is_empty() {
        chosen.extend(all.iter().cloned());
    }
    for pattern in patterns {
        let path = krate_diag::paths::native(root.join(pattern));
        let slashes = pattern.replace('\\', "/");
        let slashes = slashes.trim_start_matches("./");
        let matched: Vec<PathBuf> = if path.is_file() {
            vec![path]
        } else if path.is_dir() {
            all.iter()
                .filter(|p| p.starts_with(&path))
                .cloned()
                .collect()
        } else if pattern.contains(['*', '?']) {
            let glob = glob(slashes);
            let fits = |p: &&PathBuf| {
                let rel = relative(root, p);
                let name = rel.rsplit('/').next().unwrap_or(&rel);
                let text = if slashes.contains('/') { &rel } else { name };
                glob.as_ref().is_some_and(|g| g.is_match(text))
            };
            all.iter().filter(fits).cloned().collect()
        } else {
            let has = |p: &&PathBuf| relative(root, p).contains(slashes);
            all.iter().filter(has).cloned().collect()
        };
        if matched.is_empty() {
            return Err(format!(
                "no test file matches {pattern:?}. Test files are named *.native.test.ts (or .mts, .js, .mjs); run `krate native test --list` to see what is found"
            ));
        }
        chosen.extend(matched);
    }
    if chosen.is_empty() {
        return Err("no test files found. Create one named *.native.test.ts, for example tests/app.native.test.ts (see https://kratejs.com/docs/native/testing/)".into());
    }
    Ok(chosen.into_iter().collect())
}

/// Node, when it is there and new enough.
pub fn node() -> Result<PathBuf, String> {
    let (major, minor) = NODE;
    let program = crate::go::program("node").ok_or_else(|| {
        format!("krate native test runs tests with Node.js ({major}.{minor} or newer), which is not on PATH. Install Node.js")
    })?;
    let out = Command::new(&program).arg("--version").output();
    let out = out.map_err(|e| format!("{} --version: {e}", program.display()))?;
    let version = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    match parse_version(&version) {
        Some(v) if v >= NODE => Ok(program),
        Some(_) => Err(format!(
            "krate native test needs Node.js {major}.{minor} or newer for its test runner; {} is {version}. Install a newer Node.js",
            program.display()
        )),
        None => Err(format!("cannot read the Node.js version from {version:?}")),
    }
}

fn parse_version(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.trim_start_matches('v').split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// What keeps tests from opening windows here.
pub fn check_display() -> Result<(), String> {
    let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if !cfg!(target_os = "linux") || set("DISPLAY") || set("WAYLAND_DISPLAY") {
        return Ok(());
    }
    Err("no display: the tests open real windows and this session has neither $DISPLAY nor $WAYLAND_DISPLAY. On a headless machine run: xvfb-run -a krate native test".into())
}

/// The map of a test with the real paths of its sources, for the stacks that
/// Node prints.
fn absolute_map(json: &str, out: &Path) -> String {
    let Ok(mut map) = serde_json::from_str::<serde_json::Value>(json) else {
        return json.to_owned();
    };
    for source in map["sources"].as_array_mut().into_iter().flatten() {
        if let Some(path) = source.as_str() {
            let path = krate_diag::paths::native(out.join(path));
            *source = krate_diag::paths::file_url(crate::host::plain(&path)).into();
        }
    }
    map.to_string()
}

/// Bundles each test file into `to`, where packages are still imports.
pub fn bundle(root: &Path, files: &[PathBuf], to: &Path) -> Result<Vec<PathBuf>, Vec<Diagnostic>> {
    let io = |e: std::io::Error| vec![Diagnostic::error(format!("writing the tests: {e}"))];
    match std::fs::remove_dir_all(to) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(e)),
        _ => {}
    }
    let one = |file: &PathBuf| {
        let mut request = BundleRequest::new(Platform::Node, root);
        request.entries = vec![EntryPoint {
            name: "test".into(),
            module: file.to_string_lossy().into_owned(),
        }];
        request.external_packages = Some(Vec::new());
        request.external = vec!["node:*".into()];
        request.minify = false;
        request.single_file = true;
        request.entry_names = "[name].js".into();
        request.script = Some(ScriptOptions {
            target: "es2022".into(),
            conditions: ["node", "import", "default"].map(String::from).to_vec(),
            ..ScriptOptions::default()
        });
        let made = RolldownBundler.bundle(&request)?;
        let text = |name: &str| {
            let file = made.file(name).map(|f| f.contents.clone());
            file.and_then(|c| String::from_utf8(c).ok())
        };
        let (code, map) = (text("test.js").unwrap_or_default(), text("test.js.map"));
        let rel = relative(root, &file.with_extension("mjs"));
        let path = krate_diag::paths::native(to.join(rel.trim_start_matches(['/', '.'])));
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let map = absolute_map(&map.unwrap_or_default(), &root.join("out"));
        std::fs::create_dir_all(path.parent().unwrap_or(to)).map_err(io)?;
        std::fs::write(&path, format!("{code}\n//# sourceMappingURL={name}.map\n")).map_err(io)?;
        std::fs::write(path.with_file_name(format!("{name}.map")), map).map_err(io)?;
        Ok(path)
    };
    let made: Vec<Result<PathBuf, Vec<Diagnostic>>> = files.par_iter().map(one).collect();
    let mut errors = Vec::new();
    let mut out = Vec::new();
    for m in made {
        match m {
            Ok(path) => out.push(path),
            Err(e) => errors.extend(e),
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

/// A run of bundled tests.
pub struct Run<'r> {
    pub root: &'r Path,
    pub node: &'r Path,
    pub shell: &'r Path,
    pub app: &'r Path,
    pub tests: &'r [PathBuf],
    /// Runs the tests with names that match.
    pub grep: &'r str,
    /// The files that run at a time.
    pub workers: usize,
}

impl Run<'_> {
    pub fn command(&self) -> Command {
        let mut command = Command::new(self.node);
        command.args(["--test", "--enable-source-maps", "--test-reporter=spec"]);
        command.arg(format!("--test-concurrency={}", self.workers.max(1)));
        if !self.grep.is_empty() {
            command.arg(format!("--test-name-pattern={}", self.grep));
        }
        command.args(self.tests).current_dir(self.root);
        command.env(SHELL_VAR, self.shell).env(APP_VAR, self.app);
        command.env("KRATE_TEST", "1");
        command
    }

    pub fn start(&self) -> std::io::Result<ExitStatus> {
        self.command().status()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        let fits = |g: &str, p: &str| glob(g).is_some_and(|g| g.is_match(p));
        assert!(fits("tests/**/*.native.test.ts", "tests/a.native.test.ts"));
        assert!(fits(
            "tests/**/*.native.test.ts",
            "tests/b/c/a.native.test.ts"
        ));
        assert!(!fits("tests/*.ts", "tests/b/a.ts"));
        assert!(fits("a?.ts", "a\u{e9}.ts") && !fits("a?.ts", "a/.ts"));
        assert!(fits("**", "x/y") && !fits("a.ts", "abts"));
    }

    #[test]
    fn versions_of_node() {
        assert_eq!(parse_version("v22.11.0"), Some((22, 11)));
        assert!(parse_version("v20.9.1").is_some_and(|v| v < NODE));
        assert_eq!(parse_version("nope"), None);
    }

    #[test]
    fn patterns_choose_test_files() {
        let dir = tempfile::tempdir().expect("a directory");
        let root = dir.path();
        for f in [
            "tests/a.native.test.ts",
            "tests/deep/b.native.test.mjs",
            "src/c.native.test.ts",
            "src/c.test.ts",
            "node_modules/x/d.native.test.ts",
            ".krate/e.native.test.ts",
        ] {
            let path = root.join(f);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
            std::fs::write(path, "").expect("written");
        }
        let found = |patterns: &[&str]| {
            let patterns: Vec<String> = patterns.iter().map(|p| (*p).to_owned()).collect();
            let files = find(root, &patterns)?;
            let names = files.iter().map(|p| relative(root, p));
            Ok::<_, String>(names.collect::<Vec<_>>().join(" "))
        };
        let all = "src/c.native.test.ts tests/a.native.test.ts tests/deep/b.native.test.mjs";
        assert_eq!(found(&[]).as_deref(), Ok(all));
        assert_eq!(
            found(&["tests/deep"]).as_deref(),
            Ok("tests/deep/b.native.test.mjs")
        );
        assert_eq!(found(&["src/c.test.ts"]).as_deref(), Ok("src/c.test.ts"));
        assert_eq!(
            found(&["a.native", "*.mjs"]).as_deref(),
            Ok("tests/a.native.test.ts tests/deep/b.native.test.mjs")
        );
        for pattern in [
            "./tests/**/*.mjs",
            r".\tests\**\*.mjs",
            "./tests/deep/b.native",
        ] {
            assert_eq!(
                found(&[pattern]).as_deref(),
                Ok("tests/deep/b.native.test.mjs")
            );
        }
        assert!(found(&["nothing"]).is_err_and(|e| e.contains("\"nothing\"")));
    }
}
