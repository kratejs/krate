//! The tsconfig.json settings esbuild applies per file when Go's jseval
//! bundles: experimentalDecorators, useDefineForClassFields and target.
//!
//! esbuild uses the nearest tsconfig.json (or jsconfig.json) of the file's
//! directory, without TypeScript's files/include/exclude ownership, and
//! ignores every tsconfig for files inside a node_modules directory.
//! oxc_resolver's find_tsconfig picks the owning project the way the
//! TypeScript language service does (include/exclude, references) and fails
//! on a missing `extends`, so this module follows esbuild instead. It also
//! only needs three options, which a small JSONC reader covers.
//!
//! Lookups are cached per directory and per tsconfig file for one
//! evaluation.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use serde_json::Value;

use crate::error::ModuleMessage;

/// The class-related compiler options of a tsconfig, after `extends`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TsSettings {
    pub experimental_decorators: Option<bool>,
    pub use_define_for_class_fields: Option<bool>,
    /// Whether `target` is below ES2022 (None when unset or unrecognized).
    pub target_below_es2022: Option<bool>,
}

impl TsSettings {
    /// esbuild's ApplyExtendedConfig: set options of `base` win.
    fn apply_base(&mut self, base: &TsSettings) {
        if base.experimental_decorators.is_some() {
            self.experimental_decorators = base.experimental_decorators;
        }
        if base.use_define_for_class_fields.is_some() {
            self.use_define_for_class_fields = base.use_define_for_class_fields;
        }
        if base.target_below_es2022.is_some() {
            self.target_below_es2022 = base.target_below_es2022;
        }
    }

    /// esbuild's class field semantics for a TypeScript file: define unless
    /// useDefineForClassFields is false, or unset with a target below ES2022.
    pub fn use_define_for_class_fields(&self) -> bool {
        match self.use_define_for_class_fields {
            Some(v) => v,
            None => self.target_below_es2022 != Some(true),
        }
    }
}

enum ParseFail {
    NotFound,
    /// A directory where a file was expected.
    IsDir,
    Cycle,
    /// Unreadable or invalid; already recorded as a module message.
    Reported,
}

/// Per-evaluation tsconfig cache.
#[derive(Default)]
pub(crate) struct TsconfigCache {
    by_dir: RefCell<HashMap<PathBuf, Option<Rc<TsSettings>>>>,
    by_file: RefCell<HashMap<PathBuf, Result<Rc<TsSettings>, ()>>>,
    errors: RefCell<Vec<ModuleMessage>>,
}

/// Whether a path has a node_modules component (esbuild's
/// IsInsideNodeModules for a directory).
pub(crate) fn inside_node_modules(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, Component::Normal(n) if n == "node_modules"))
}

impl TsconfigCache {
    /// The settings that apply to `file`, None when no tsconfig does.
    pub fn for_file(&self, file: &Path) -> Option<Rc<TsSettings>> {
        let dir = file.parent()?;
        if inside_node_modules(dir) {
            return None;
        }
        self.for_dir(dir)
    }

    /// Takes the tsconfig errors recorded since the last call.
    pub fn take_errors(&self) -> Vec<ModuleMessage> {
        std::mem::take(&mut *self.errors.borrow_mut())
    }

    fn for_dir(&self, dir: &Path) -> Option<Rc<TsSettings>> {
        if let Some(hit) = self.by_dir.borrow().get(dir) {
            return hit.clone();
        }
        let own = ["tsconfig.json", "jsconfig.json"]
            .iter()
            .map(|n| dir.join(n))
            .find(|p| p.is_file());
        let found = match own {
            // A tsconfig that cannot be parsed hides the ones above it, as
            // in esbuild (where it also fails the build).
            Some(p) => self.parse_file(&p, &mut Vec::new()).ok(),
            None => dir.parent().and_then(|p| self.for_dir(p)),
        };
        self.by_dir
            .borrow_mut()
            .insert(dir.to_path_buf(), found.clone());
        found
    }

    fn record(&self, file: &Path, src: &str, offset: Option<usize>, text: String) {
        let (line, col, line_text) = match offset {
            Some(off) => crate::compile::locate(src, off),
            None => (0, 0, String::new()),
        };
        self.errors.borrow_mut().push(ModuleMessage {
            file: Some(file.to_path_buf()),
            line,
            col,
            text,
            line_text,
        });
    }

    fn parse_file(
        &self,
        file: &Path,
        visited: &mut Vec<PathBuf>,
    ) -> Result<Rc<TsSettings>, ParseFail> {
        let file = krate_diag::paths::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
        if visited.contains(&file) {
            return Err(ParseFail::Cycle);
        }
        if let Some(hit) = self.by_file.borrow().get(&file) {
            return hit.clone().map_err(|()| ParseFail::Reported);
        }
        let src = match crate::host::read_text(&file) {
            Ok(s) => s,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Err(ParseFail::NotFound);
            }
            Err(_) if file.is_dir() => return Err(ParseFail::IsDir),
            Err(e) => {
                self.record(&file, "", None, format!("Cannot read file: {e}"));
                self.by_file.borrow_mut().insert(file, Err(()));
                return Err(ParseFail::Reported);
            }
        };
        let json = match parse_jsonc(&src) {
            Ok(v) => v,
            Err((off, msg)) => {
                self.record(&file, &src, Some(off), msg);
                self.by_file.borrow_mut().insert(file, Err(()));
                return Err(ParseFail::Reported);
            }
        };
        visited.push(file.clone());
        let dir = file.parent().unwrap_or(Path::new("/")).to_path_buf();
        let mut out = TsSettings::default();
        match json.get("extends") {
            Some(Value::String(s)) => {
                if let Some(base) = self.extends(&dir, s, visited) {
                    out.apply_base(&base);
                }
            }
            Some(Value::Array(items)) => {
                for s in items.iter().filter_map(Value::as_str) {
                    if let Some(base) = self.extends(&dir, s, visited) {
                        out.apply_base(&base);
                    }
                }
            }
            _ => {}
        }
        visited.pop();
        if let Some(co) = json.get("compilerOptions") {
            if let Some(b) = co.get("experimentalDecorators").and_then(Value::as_bool) {
                out.experimental_decorators = Some(b);
            }
            if let Some(b) = co.get("useDefineForClassFields").and_then(Value::as_bool) {
                out.use_define_for_class_fields = Some(b);
            }
            if let Some(t) = co.get("target").and_then(Value::as_str) {
                match t.to_ascii_lowercase().as_str() {
                    "es3" | "es5" | "es6" | "es2015" | "es2016" | "es2017" | "es2018"
                    | "es2019" | "es2020" | "es2021" => out.target_below_es2022 = Some(true),
                    "es2022" | "es2023" | "es2024" | "es2025" | "esnext" => {
                        out.target_below_es2022 = Some(false);
                    }
                    _ => {}
                }
            }
        }
        let out = Rc::new(out);
        self.by_file.borrow_mut().insert(file, Ok(out.clone()));
        Ok(out)
    }

    /// Resolves and parses one `extends` entry the way esbuild does. A base
    /// that is missing or forms a cycle only warns in esbuild: it is skipped.
    fn extends(
        &self,
        dir: &Path,
        spec: &str,
        visited: &mut Vec<PathBuf>,
    ) -> Option<Rc<TsSettings>> {
        let is_package = !spec.starts_with('/')
            && !spec.starts_with("./")
            && !spec.starts_with("../")
            && spec != "."
            && spec != ".."
            && !Path::new(spec).is_absolute();
        if is_package {
            return self.extends_package(dir, spec, visited);
        }
        let mut file = spec.to_string();
        // TypeScript (and esbuild) read "." and ".." as their tsconfig.json.
        if file == "." || file == ".." {
            file.push_str("/tsconfig.json");
        }
        let path = crate::resolve::clean(&dir.join(&file));
        match self.parse_file(&path, visited) {
            Ok(s) => Some(s),
            Err(ParseFail::NotFound | ParseFail::IsDir) if !file.ends_with(".json") => {
                let with_json = PathBuf::from(format!("{}.json", path.display()));
                if !path.is_file() && with_json.is_file() {
                    self.parse_file(&with_json, visited).ok()
                } else {
                    None
                }
            }
            Err(_) => None,
        }
    }

    fn extends_package(
        &self,
        dir: &Path,
        spec: &str,
        visited: &mut Vec<PathBuf>,
    ) -> Option<Rc<TsSettings>> {
        let (pkg_name, subpath) = split_package(spec);
        let mut current = Some(dir);
        while let Some(cur) = current {
            current = cur.parent();
            if cur.file_name().is_some_and(|n| n == "node_modules") {
                continue;
            }
            let pkg_dir = cur.join("node_modules").join(pkg_name);
            let mut join = cur.join("node_modules").join(spec);
            if let Ok(data) = crate::host::read_text(pkg_dir.join("package.json"))
                && let Ok(pj) = serde_json::from_str::<Value>(&data)
            {
                if let Some(ts) = pj.get("tsconfig").and_then(Value::as_str) {
                    join = pkg_dir.join(ts);
                }
                if let Some(exports) = pj.get("exports")
                    && let Some(target) = exports_target(exports, &subpath)
                {
                    match self.parse_file(&crate::resolve::clean(&pkg_dir.join(target)), visited) {
                        Ok(s) => return Some(s),
                        Err(ParseFail::NotFound) => {}
                        Err(_) => return None,
                    }
                }
            }
            for candidate in [
                join.join("tsconfig.json"),
                join.clone(),
                PathBuf::from(format!("{}.json", join.display())),
            ] {
                match self.parse_file(&candidate, visited) {
                    Ok(s) => return Some(s),
                    Err(ParseFail::NotFound | ParseFail::IsDir) => {}
                    Err(_) => return None,
                }
            }
        }
        None
    }
}

/// Splits `@scope/name/sub` or `name/sub` into the package name and "./sub"
/// (or ".").
fn split_package(spec: &str) -> (&str, String) {
    let mut idx = spec.find('/');
    if spec.starts_with('@')
        && let Some(i) = idx
    {
        idx = spec[i + 1..].find('/').map(|j| i + 1 + j);
    }
    match idx {
        Some(i) => (&spec[..i], format!(".{}", &spec[i..])),
        None => (spec, ".".to_string()),
    }
}

/// A simplified package.json `exports` lookup for a tsconfig: an exact
/// subpath key, with TypeScript's require conditions.
fn exports_target<'v>(exports: &'v Value, subpath: &str) -> Option<&'v str> {
    let entry = match exports {
        Value::Object(m) if m.keys().any(|k| k.starts_with('.')) => m.get(subpath)?,
        other if subpath == "." => other,
        _ => return None,
    };
    pick_condition(entry)
}

fn pick_condition(v: &Value) -> Option<&str> {
    match v {
        Value::String(s) => Some(s),
        Value::Object(m) => ["node", "require", "default"]
            .iter()
            .filter_map(|c| m.get(*c))
            .find_map(pick_condition),
        _ => None,
    }
}

/// Parses tsconfig JSON: comments and trailing commas are allowed. Returns
/// the byte offset and text of a syntax error.
pub(crate) fn parse_jsonc(src: &str) -> Result<Value, (usize, String)> {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let bytes = src.as_bytes();
    let mut out = bytes.to_vec();
    let mut i = 0;
    // Offset of the last comma outside strings and comments, cleared by any
    // other significant byte.
    let mut last_comma: Option<usize> = None;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                last_comma = None;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    out[i] = b' ';
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let end = src[i + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |j| i + 2 + j + 2);
                for b in &mut out[i..end] {
                    if *b != b'\n' {
                        *b = b' ';
                    }
                }
                i = end;
            }
            b',' => {
                last_comma = Some(i);
                i += 1;
            }
            b'}' | b']' => {
                if let Some(c) = last_comma.take() {
                    out[c] = b' ';
                }
                i += 1;
            }
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            _ => {
                last_comma = None;
                i += 1;
            }
        }
    }
    let cleaned = String::from_utf8(out).map_err(|_| (0, "invalid UTF-8".to_string()))?;
    serde_json::from_str(&cleaned).map_err(|e| {
        let off = offset_of(&cleaned, e.line(), e.column());
        (off, e.to_string())
    })
}

fn offset_of(src: &str, line: usize, col: usize) -> usize {
    let start: usize = src
        .split_inclusive('\n')
        .take(line.saturating_sub(1))
        .map(str::len)
        .sum();
    (start + col.saturating_sub(1)).min(src.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonc() {
        let v = parse_jsonc("{\n // c\n \"a\": [1, 2,], /* x */ \"b\": \"//no\",\n}\n").unwrap();
        assert_eq!(v["a"][1], 2);
        assert_eq!(v["b"], "//no");
        assert!(parse_jsonc("{ \"a\": true").is_err());
    }

    #[test]
    fn package_split() {
        assert_eq!(split_package("@a/b/c.json"), ("@a/b", "./c.json".into()));
        assert_eq!(split_package("pkg"), ("pkg", ".".into()));
        assert_eq!(split_package("pkg/x"), ("pkg", "./x".into()));
    }

    #[test]
    fn extends_chain_and_node_modules() {
        let dir = tempfile::tempdir().unwrap();
        let root = krate_diag::paths::canonicalize(dir.path()).unwrap();
        let w = |rel: &str, body: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        };
        w(
            "tsconfig.json",
            r#"{ "extends": ["./base", "@s/cfg"], "compilerOptions": { "target": "ES2020" } }"#,
        );
        w(
            "base.json",
            r#"{ "compilerOptions": { "useDefineForClassFields": true } }"#,
        );
        w(
            "node_modules/@s/cfg/package.json",
            r#"{ "name": "@s/cfg" }"#,
        );
        w(
            "node_modules/@s/cfg/tsconfig.json",
            r#"{ "compilerOptions": { "experimentalDecorators": true } }"#,
        );
        w(
            "node_modules/pkg/tsconfig.json",
            r#"{ "compilerOptions": { "experimentalDecorators": false } }"#,
        );
        w("sub/jsconfig.json", r#"{ "compilerOptions": {} }"#);
        let cache = TsconfigCache::default();
        let s = cache.for_file(&root.join("a.ts")).unwrap();
        assert_eq!(s.experimental_decorators, Some(true));
        assert_eq!(s.target_below_es2022, Some(true));
        assert!(s.use_define_for_class_fields());
        assert!(
            cache
                .for_file(&root.join("node_modules/pkg/a.ts"))
                .is_none()
        );
        let sub = cache.for_file(&root.join("sub/x/a.ts")).unwrap();
        assert_eq!(sub.experimental_decorators, None);
        assert!(cache.take_errors().is_empty());
    }
}
