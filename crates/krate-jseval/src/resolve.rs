//! Module resolution: virtual files, Node built-ins, the caller's hook,
//! `@krate/*` packages (as in Go's resolve.go) and everything else through
//! oxc_resolver (relative paths with extension probing, node_modules,
//! package.json `exports`, tsconfig `paths`).

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use oxc_resolver::{ResolveError, ResolveOptions, Resolver, TsconfigDiscovery};
use serde_json::Value;

/// Node built-ins that may be imported without the `node:` prefix (Go's
/// bareBuiltinFilter).
const BARE_BUILTINS: &[&str] = &[
    "path",
    "url",
    "fs",
    "os",
    "fs/promises",
    "child_process",
    "crypto",
    "http",
    "https",
    "http2",
    "net",
    "tls",
    "dgram",
    "dns",
    "stream",
    "zlib",
    "util",
    "module",
    "assert",
    "buffer",
    "events",
    "readline",
    "worker_threads",
    "cluster",
    "vm",
    "v8",
    "perf_hooks",
    "querystring",
    "string_decoder",
    "timers",
    "tty",
    "process",
    "constants",
    "punycode",
    "async_hooks",
    "inspector",
    "repl",
    "diagnostics_channel",
];

/// The built-ins the embedded runtime implements.
pub(crate) const SHIMMED_BUILTINS: &[&str] = &["fs", "os", "path", "url"];

/// File extensions tried for extensionless relative and package imports.
const EXTENSIONS: &[&str] = &[
    ".ts", ".tsx", ".mts", ".cts", ".js", ".mjs", ".cjs", ".jsx", ".json",
];

/// The Node built-in a specifier names, if any: `node:x` always, a bare name
/// only when it is one of the built-ins Node accepts without the prefix.
pub(crate) fn builtin_name(spec: &str) -> Option<&str> {
    if let Some(rest) = spec.strip_prefix("node:") {
        return Some(rest);
    }
    BARE_BUILTINS.contains(&spec).then_some(spec)
}

/// The message thrown when code reaches a built-in the runtime lacks. Same
/// text as Go's node shim stub.
pub(crate) fn unsupported_builtin_message(name: &str) -> String {
    let avail: Vec<String> = SHIMMED_BUILTINS
        .iter()
        .map(|n| format!("node:{n}"))
        .collect();
    format!(
        "krate.config imports node:{name}, which the embedded config runtime does not provide (available: {}). Compute the value in a script and read it from the environment, or move the logic into a plugin.",
        avail.join(", ")
    )
}

/// How a specifier is being loaded, which picks the package.json conditions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImportKind {
    Import,
    Require,
}

/// The target of a resolved specifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Resolved {
    File(PathBuf),
    Builtin(String),
}

/// Caller hook consulted before the built-in resolution (Go's
/// `ResolveImport`): `(importer, specifier)` returns an optional absolute path.
pub type ResolveHook = std::sync::Arc<dyn Fn(&Path, &str) -> Option<PathBuf> + Send + Sync>;

pub(crate) struct ModuleResolver {
    import: Resolver,
    require: Resolver,
    import_plain: Resolver,
    require_plain: Resolver,
}

impl Default for ModuleResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl ModuleResolver {
    pub(crate) fn new() -> Self {
        let base = ResolveOptions {
            tsconfig: Some(TsconfigDiscovery::Auto),
            extensions: EXTENSIONS.iter().map(|s| (*s).to_string()).collect(),
            extension_alias: vec![
                (
                    ".js".into(),
                    vec![".js".into(), ".ts".into(), ".tsx".into()],
                ),
                (".jsx".into(), vec![".jsx".into(), ".tsx".into()]),
                (".mjs".into(), vec![".mjs".into(), ".mts".into()]),
                (".cjs".into(), vec![".cjs".into(), ".cts".into()]),
            ],
            condition_names: vec![
                "node".into(),
                "import".into(),
                "module".into(),
                "default".into(),
            ],
            main_fields: vec!["module".into(), "main".into()],
            ..ResolveOptions::default()
        };
        let import = Resolver::new(base.clone());
        let require = import.clone_with_options(ResolveOptions {
            condition_names: vec![
                "node".into(),
                "require".into(),
                "module".into(),
                "default".into(),
            ],
            main_fields: vec!["main".into(), "module".into()],
            ..base.clone()
        });
        let import_plain = import.clone_with_options(ResolveOptions {
            tsconfig: None,
            ..base.clone()
        });
        let require_plain = import.clone_with_options(ResolveOptions {
            tsconfig: None,
            ..require.options().clone()
        });
        Self {
            import,
            require,
            import_plain,
            require_plain,
        }
    }

    /// Resolves `spec` imported from the file `importer`. The flag is true
    /// when oxc_resolver found the file (esbuild's own resolver in Go), the
    /// only files esbuild applies a tsconfig to: virtual files and files
    /// from the hook or the @krate/* lookup (Go plugins) get none.
    pub(crate) fn resolve(
        &self,
        importer: &Path,
        spec: &str,
        kind: ImportKind,
        virtual_files: &HashMap<PathBuf, String>,
        hook: Option<&ResolveHook>,
    ) -> Result<(Resolved, bool), String> {
        let dir = importer.parent().unwrap_or(Path::new("/"));
        let stripped = spec
            .strip_prefix(r"\\?\UNC\")
            .map(|u| format!(r"\\{u}"))
            .or_else(|| spec.strip_prefix(r"\\?\").map(str::to_owned));
        let spec = stripped.as_deref().unwrap_or(spec);
        if Path::new(spec).is_absolute() {
            let p = clean(Path::new(spec));
            if virtual_files.contains_key(&p) {
                return Ok((Resolved::File(p), false));
            }
            if p.is_file() {
                return Ok((Resolved::File(p), true));
            }
        }
        if let Some(name) = builtin_name(spec) {
            return Ok((Resolved::Builtin(name.to_string()), false));
        }
        if let Some(hook) = hook
            && let Some(p) = hook(importer, spec)
        {
            return Ok((Resolved::File(p), false));
        }
        if spec.starts_with("@krate/")
            && let Some(p) = resolve_krate_entry_opt(dir, spec)?
        {
            return Ok((Resolved::File(p), false));
        }
        if is_relative(spec) || Path::new(spec).is_absolute() {
            let base = clean(&dir.join(spec));
            if let Some(p) = probe_virtual(&base, virtual_files) {
                return Ok((Resolved::File(p), false));
            }
        }
        let (r, plain) = match kind {
            ImportKind::Import => (&self.import, &self.import_plain),
            ImportKind::Require => (&self.require, &self.require_plain),
        };
        let res = r.resolve_file(importer, spec).or_else(|e| match e {
            // A tsconfig that cannot be read must not break resolution
            // of files it does not alias.
            ResolveError::NotFound(_) => Err(e),
            _ => plain.resolve_file(importer, spec),
        });
        match res {
            Ok(r) => Ok((Resolved::File(r.into_path_buf()), true)),
            Err(e) => Err(describe_resolve_error(spec, &e)),
        }
    }
}

fn describe_resolve_error(spec: &str, e: &ResolveError) -> String {
    // esbuild's text, which Go's jseval reports as is.
    match e {
        ResolveError::NotFound(_) => format!("Could not resolve \"{spec}\""),
        other => format!("Could not resolve \"{spec}\": {other}"),
    }
}

fn is_relative(spec: &str) -> bool {
    spec == "." || spec == ".." || spec.starts_with("./") || spec.starts_with("../")
}

fn probe_virtual(base: &Path, virtual_files: &HashMap<PathBuf, String>) -> Option<PathBuf> {
    if virtual_files.is_empty() {
        return None;
    }
    if virtual_files.contains_key(base) {
        return Some(base.to_path_buf());
    }
    let s = base.as_os_str().to_string_lossy();
    for ext in EXTENSIONS {
        let p = PathBuf::from(format!("{s}{ext}"));
        if virtual_files.contains_key(&p) {
            return Some(p);
        }
    }
    for ext in EXTENSIONS {
        let p = base.join(format!("index{ext}"));
        if virtual_files.contains_key(&p) {
            return Some(p);
        }
    }
    None
}

/// Lexically cleans a path (Go's filepath.Clean, without touching the disk),
/// stripping Windows extended-length verbatim prefixes (`\\?\`, `\\?\UNC\`)
/// so `canonicalize()` paths match virtual files and `oxc_resolver` lookups.
pub(crate) fn clean(p: &Path) -> PathBuf {
    let owned;
    let p = match p.to_str() {
        Some(s) if s.starts_with(r"\\?\UNC\") => {
            owned = PathBuf::from(format!(r"\\{}", &s[8..]));
            owned.as_path()
        }
        Some(s) if s.starts_with(r"\\?\") => {
            owned = PathBuf::from(&s[4..]);
            owned.as_path()
        }
        _ => p,
    };
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// Resolves a `@krate/<name>[/<sub>]` specifier from `dir` the way config
/// evaluation does (Go's `jseval.ResolveKratePackage`), so callers can check
/// up front that it will work.
pub fn resolve_krate_package(dir: &Path, spec: &str) -> Result<PathBuf, String> {
    match resolve_krate_entry_opt(dir, spec)? {
        Some(p) => Ok(p),
        None => Resolver::new(ResolveOptions {
            extensions: EXTENSIONS.iter().map(|s| (*s).to_string()).collect(),
            condition_names: vec!["import".into(), "default".into()],
            main_fields: vec!["module".into(), "main".into()],
            ..ResolveOptions::default()
        })
        .resolve(dir, spec)
        .map(|r| r.into_path_buf())
        .map_err(|e| format!("cannot resolve {spec:?}: {e}")),
    }
}

/// Go's resolveKrateEntry. Returns Ok(None) for a subpath the package's
/// `exports` does not list literally (a pattern such as "./*"), which the
/// general resolver then handles.
fn resolve_krate_entry_opt(base: &Path, spec: &str) -> Result<Option<PathBuf>, String> {
    let parts: Vec<&str> = spec.splitn(3, '/').collect();
    if parts.len() < 2 || parts[0] != "@krate" || parts[1].is_empty() {
        return Err(format!(
            "cannot resolve {spec:?}: not a @krate package specifier"
        ));
    }
    let pkg = format!("{}/{}", parts[0], parts[1]);
    let sub = parts.get(2).copied().unwrap_or("");
    let mut dir = Some(base);
    while let Some(d) = dir {
        let candidate = d.join("node_modules").join(&pkg);
        if candidate.is_dir() {
            return resolve_package_entry(&candidate, &pkg, sub);
        }
        dir = d.parent();
    }
    Err(format!(
        "cannot resolve {spec:?} from {}: run your package manager install (e.g. `npm install`)",
        base.display()
    ))
}

fn resolve_package_entry(pkg_dir: &Path, pkg: &str, sub: &str) -> Result<Option<PathBuf>, String> {
    let data = crate::host::read_text(pkg_dir.join("package.json"))
        .map_err(|e| format!("cannot resolve {pkg:?}: reading package.json: {e}"))?;
    let json: Value = serde_json::from_str(&data)
        .map_err(|e| format!("cannot resolve {pkg:?}: parsing package.json: {e}"))?;
    let exports = json.get("exports");
    let mut entry = exports.map(|e| exports_entry(e, sub)).unwrap_or_default();
    if entry.is_empty() && !sub.is_empty() && exports.is_some() {
        return Ok(None);
    }
    if entry.is_empty() && !sub.is_empty() {
        entry = format!("./{sub}");
    }
    for field in ["module", "main"] {
        if entry.is_empty()
            && let Some(s) = json.get(field).and_then(Value::as_str)
        {
            entry = s.to_string();
        }
    }
    if entry.is_empty() {
        entry = "index.js".into();
    }
    let resolved = resolve_to_file(&pkg_dir.join(&entry)).ok_or_else(|| {
        format!(
            "cannot resolve {pkg:?}: {} not found",
            pkg_dir.join(&entry).display()
        )
    })?;
    Ok(Some(
        krate_diag::paths::canonicalize(&resolved).unwrap_or(resolved),
    ))
}

/// Go's exportsEntry: the entry for a subpath from package.json `exports`.
fn exports_entry(raw: &Value, sub: &str) -> String {
    let m = match raw {
        Value::String(s) => {
            return if sub.is_empty() {
                s.clone()
            } else {
                String::new()
            };
        }
        Value::Object(m) => m,
        _ => return String::new(),
    };
    let key = if sub.is_empty() {
        ".".to_string()
    } else {
        format!("./{sub}")
    };
    if let Some(v) = m.get(&key) {
        return pick_entry(v);
    }
    if sub.is_empty() && !m.keys().any(|k| k.starts_with('.')) {
        return pick_entry(raw);
    }
    String::new()
}

/// Go's pickEntry: a string, or the first of import/default/require/module.
fn pick_entry(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Object(m) => ["import", "default", "require", "module"]
            .iter()
            .filter_map(|c| m.get(*c))
            .map(pick_entry)
            .find(|e| !e.is_empty())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// Go's resolveToFile: the path itself, with an extension, or an index file.
fn resolve_to_file(base: &Path) -> Option<PathBuf> {
    let base = clean(base);
    let s = base.as_os_str().to_string_lossy().into_owned();
    let exts = [".js", ".mjs", ".cjs", ".ts", ".tsx"];
    std::iter::once(base.clone())
        .chain(exts.iter().map(|e| PathBuf::from(format!("{s}{e}"))))
        .chain(exts.iter().map(|e| base.join(format!("index{e}"))))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exports_entry_cases() {
        let e = json!({".": {"types": "./a.d.ts", "import": "./a.js", "require": "./a.cjs"}, "./server": "./s.js"});
        assert_eq!(exports_entry(&e, ""), "./a.js");
        assert_eq!(exports_entry(&e, "server"), "./s.js");
        assert_eq!(exports_entry(&e, "missing"), "");
        assert_eq!(exports_entry(&json!({"import": "./i.js"}), ""), "./i.js");
        assert_eq!(exports_entry(&json!("./only.js"), ""), "./only.js");
        assert_eq!(
            exports_entry(
                &json!({".": {"node": {"import": "./n.js"}, "default": "./d.js"}}),
                ""
            ),
            "./d.js"
        );
    }

    #[test]
    fn builtins() {
        assert_eq!(builtin_name("node:path"), Some("path"));
        assert_eq!(builtin_name("fs/promises"), Some("fs/promises"));
        assert_eq!(builtin_name("lodash"), None);
        assert!(unsupported_builtin_message("child_process").contains("node:child_process"));
    }

    #[test]
    fn clean_paths() {
        assert_eq!(clean(Path::new("/a/b/../c/./d")), PathBuf::from("/a/c/d"));
    }
}
