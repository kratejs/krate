//! The shared node_modules package resolution (Go's internal/resolver,
//! resolver.go and builtins.go): package entry files from package.json
//! `exports`, `browser`, `module`, `main` or an index file, `#imports`,
//! extension and index probing, and the memoized filesystem probes.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::SystemTime;

use krate_config::json::{self, Json};

use super::fpath;

/// The subset of package.json the resolver reads (Go's PkgJSON). The raw
/// fields are `None` when absent and keep JSON `null` as `Some(Json::Null)`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PkgJson {
    pub name: String,
    pub main: String,
    pub module: String,
    pub browser: Option<Json>,
    pub exports: Option<Json>,
    pub imports: Option<Json>,
    pub krate: Option<Json>,
}

impl PkgJson {
    /// Decodes package.json bytes the way Go's json.Unmarshal fills PkgJSON:
    /// keys match case-insensitively, the last one wins, and a value of the
    /// wrong type leaves its field unset. Invalid JSON yields the empty value.
    pub fn parse(data: &[u8]) -> PkgJson {
        let mut pkg = PkgJson::default();
        let Ok(Json::Object(pairs)) = json::parse(data) else {
            return pkg;
        };
        for (k, v) in pairs {
            let field = [
                "name", "main", "module", "browser", "exports", "imports", "krate",
            ]
            .into_iter()
            .find(|f| *f == k)
            .or_else(|| {
                [
                    "name", "main", "module", "browser", "exports", "imports", "krate",
                ]
                .into_iter()
                .find(|f| f.eq_ignore_ascii_case(&k))
            });
            let Some(field) = field else { continue };
            let set_str = |dst: &mut String| {
                if let Json::String(s) = &v {
                    *dst = s.clone();
                }
            };
            match field {
                "name" => set_str(&mut pkg.name),
                "main" => set_str(&mut pkg.main),
                "module" => set_str(&mut pkg.module),
                "browser" => pkg.browser = Some(v),
                "exports" => pkg.exports = Some(v),
                "imports" => pkg.imports = Some(v),
                _ => pkg.krate = Some(v),
            }
        }
        pkg
    }
}

/// A cached filesystem probe (Go's Stat).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stat {
    pub exists: bool,
    pub is_dir: bool,
    pub mtime: Option<SystemTime>,
    pub size: u64,
}

/// Filesystem snapshot for one build. Share via Arc and replace on rebuild.
#[derive(Debug)]
pub struct ResolutionContext {
    pub(super) enabled: bool,
    stat: RwLock<HashMap<String, Stat>>,
    pkg: RwLock<HashMap<String, Arc<PkgJson>>>,
    pub(super) imports: RwLock<HashMap<String, String>>,
    /// Raised when files change. What was looked up before is not kept after.
    generation: std::sync::atomic::AtomicU64,
}

impl Default for ResolutionContext {
    fn default() -> Self {
        Self {
            enabled: cache_enabled(),
            stat: RwLock::default(),
            pkg: RwLock::default(),
            imports: RwLock::default(),
            generation: Default::default(),
        }
    }
}
const _: fn() = || {
    fn assert<T: Send + Sync>() {}
    assert::<ResolutionContext>();
};

pub fn cache_enabled() -> bool {
    std::env::var_os("KRATE_NO_RESOLVER_CACHE").is_none_or(|v| v.is_empty())
}

pub fn stat_path(path: &str) -> Stat {
    ResolutionContext::default().stat_path(path)
}

fn stat_now(path: &str) -> Stat {
    match std::fs::metadata(path) {
        Ok(m) => Stat {
            exists: true,
            is_dir: m.is_dir(),
            mtime: m.modified().ok(),
            size: m.len(),
        },
        Err(_) => Stat::default(),
    }
}

pub fn exists(path: &str) -> bool {
    ResolutionContext::default().exists(path)
}

/// Extensions tried, in order, after an extensionless path.
pub const SOURCE_EXTENSIONS: [&str; 11] = [
    ".tsx", ".ts", ".mts", ".jsx", ".js", ".mjs", ".cjs", ".md", ".mdx", ".css", ".json",
];

/// Directory index files tried for a package path.
pub const INDEX_FILES: [&str; 7] = [
    "index.tsx",
    "index.ts",
    "index.mts",
    "index.jsx",
    "index.js",
    "index.mjs",
    "index.cjs",
];

/// The active package.json condition names besides the always-active
/// "default". Order does not matter: the package's own key order decides.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Conditions(pub Vec<String>);

impl Conditions {
    /// Conditions for code that runs in the browser.
    pub fn client(dev: bool) -> Self {
        Conditions(vec![
            "browser".into(),
            "import".into(),
            "module".into(),
            mode_condition(dev).into(),
        ])
    }

    /// Conditions for code that runs under Node-like runtimes.
    pub fn server(dev: bool) -> Self {
        Conditions(vec![
            "node".into(),
            "import".into(),
            "module".into(),
            mode_condition(dev).into(),
        ])
    }

    pub fn has(&self, name: &str) -> bool {
        name == "default" || self.0.iter().any(|n| n == name)
    }

    /// The set widened with "require" for the CJS-only fallback pass.
    pub fn with_require(&self) -> Self {
        let mut v = self.0.clone();
        v.push("require".into());
        Conditions(v)
    }
}

fn mode_condition(dev: bool) -> &'static str {
    if dev { "development" } else { "production" }
}

/// Go's ClientConditions.
pub fn client_conditions(dev: bool) -> Conditions {
    Conditions::client(dev)
}

/// Go's ServerConditions.
pub fn server_conditions(dev: bool) -> Conditions {
    Conditions::server(dev)
}

fn default_conditions() -> Conditions {
    Conditions::client(false)
}

pub fn node_module(start_dir: &str, spec: &str) -> String {
    ResolutionContext::default().node_module(start_dir, spec)
}

pub fn node_module_with(start_dir: &str, spec: &str, conds: &Conditions) -> String {
    ResolutionContext::default().node_module_with(start_dir, spec, conds)
}

/// The `vendor` list of a package.json `krate` field: package-relative path
/// prefixes of browser code bundled like an npm dependency.
pub fn vendor_prefixes(krate: Option<&Json>) -> Result<Vec<String>, String> {
    let Some(Json::Object(_)) = krate else {
        return Ok(Vec::new());
    };
    let Some(vendor) = krate.and_then(|k| go_field(k, "vendor")) else {
        return Ok(Vec::new());
    };
    let list: Vec<String> = match vendor {
        // Go decodes a null into a nil slice.
        Json::Null => Vec::new(),
        Json::Array(items) => {
            let mut out = Vec::new();
            for it in items {
                match it {
                    Json::String(s) => out.push(s.clone()),
                    Json::Null => out.push(String::new()),
                    _ => return Err(vendor_type_err()),
                }
            }
            out
        }
        _ => return Err(vendor_type_err()),
    };
    let mut out = Vec::with_capacity(list.len());
    for p in list {
        let slashed = fpath::to_slash(p.trim_matches(go_space));
        let clean = slashed.strip_prefix("./").unwrap_or(&slashed).to_string();
        if clean.is_empty()
            || clean.starts_with('/')
            || clean == ".."
            || clean.starts_with("../")
            || clean.contains("/../")
        {
            return Err(format!(
                "\"krate.vendor\" entry {} must be a path inside the package, such as \"src/engine/\"",
                krate_config::json::go_quote(&p)
            ));
        }
        out.push(clean);
    }
    Ok(out)
}

fn vendor_type_err() -> String {
    "\"krate.vendor\" must be an array of package-relative path prefixes, such as [\"src/engine/\"]"
        .into()
}

/// The value Go's struct decoding assigns to a field: the last key that
/// matches the name case-insensitively.
fn go_field<'a>(obj: &'a Json, name: &str) -> Option<&'a Json> {
    match obj {
        Json::Object(pairs) => pairs
            .iter()
            .rev()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v),
        _ => None,
    }
}

/// strings.TrimSpace's notion of space.
fn go_space(c: char) -> bool {
    c.is_whitespace()
}

/// Whether a package-relative path falls under a `krate.vendor` prefix. A
/// malformed list vendors nothing.
pub fn is_vendor_path(krate: Option<&Json>, rel: &str) -> bool {
    let Ok(prefixes) = vendor_prefixes(krate) else {
        return false;
    };
    prefixes.iter().any(|p| {
        if p.ends_with('/') {
            rel.starts_with(p.as_str())
        } else {
            rel == p || rel.starts_with(&format!("{p}/"))
        }
    })
}

/// The package directory of a file under node_modules, or "".
pub fn package_dir_of(path: &str) -> String {
    let norm = fpath::to_slash(path);
    let Some(i) = norm.rfind("/node_modules/") else {
        return String::new();
    };
    let head = &norm[..i + "/node_modules/".len()];
    let rest = &norm[head.len()..];
    let parts: Vec<&str> = rest.split('/').collect();
    let n = if rest.starts_with('@') { 2 } else { 1 };
    if parts.len() < n {
        return String::new();
    }
    fpath::from_slash(&format!("{head}{}", parts[..n].join("/")))
}

/// Bounded process-wide cache for standalone `read_pkg_json` calls,
/// validated against `(mtime, size)` so edits on disk are never stale.
const MAX_PKG_JSON_CACHE: usize = 512;

type PkgCacheEntry = (Option<(Option<SystemTime>, u64)>, Arc<PkgJson>);

fn global_pkg_cache() -> &'static RwLock<HashMap<String, PkgCacheEntry>> {
    static CACHE: OnceLock<RwLock<HashMap<String, PkgCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(RwLock::default)
}

pub fn read_pkg_json(pkg_dir: &str) -> Arc<PkgJson> {
    if !cache_enabled() {
        return ResolutionContext::default().read_pkg_json(pkg_dir);
    }
    let p = fpath::join2(pkg_dir, "package.json");
    let stamp = std::fs::metadata(&p)
        .ok()
        .map(|m| (m.modified().ok(), m.len()));
    if let Some((cached_stamp, pkg)) = global_pkg_cache().read().unwrap().get(&p)
        && *cached_stamp == stamp
    {
        return pkg.clone();
    }
    let pkg = Arc::new(match std::fs::read(&p) {
        Ok(data) => PkgJson::parse(&data),
        Err(_) => PkgJson::default(),
    });
    let mut guard = global_pkg_cache().write().unwrap();
    if guard.len() >= MAX_PKG_JSON_CACHE {
        guard.clear();
    }
    guard.insert(p, (stamp, pkg.clone()));
    pkg
}

pub fn package_import(importer_dir: &str, spec: &str, conds: &Conditions) -> String {
    ResolutionContext::default().package_import(importer_dir, spec, conds)
}

pub fn node_module_dir(start_dir: &str, spec: &str) -> String {
    ResolutionContext::default().node_module_dir(start_dir, spec)
}

/// Node's PATTERN_KEY_COMPARE: whether a is a better match than b.
fn pattern_key_less(a: &str, b: &str) -> bool {
    let (ai, bi) = (a.find('*'), b.find('*'));
    if ai != bi {
        return ai.map_or(-1, |i| i as i64) > bi.map_or(-1, |i| i as i64);
    }
    if a.len() != b.len() {
        return a.len() > b.len();
    }
    a < b
}

/// Keys of a JSON object in source order (first occurrence) and the values
/// (last occurrence wins). A non-object yields nothing.
fn ordered_object(v: &Json) -> (Vec<String>, HashMap<&str, &Json>) {
    let mut keys = Vec::new();
    let mut vals: HashMap<&str, &Json> = HashMap::new();
    if let Json::Object(pairs) = v {
        for (k, v) in pairs {
            if vals.insert(k.as_str(), v).is_none() {
                keys.push(k.clone());
            }
        }
    }
    (keys, vals)
}

/// Walks a target: a string is the answer, an array is tried in order and an
/// object is scanned in key order for the first active condition. An explicit
/// null blocks the path.
fn pick_target(raw: Option<&Json>, conds: &Conditions) -> Option<String> {
    match raw? {
        Json::String(s) => Some(s.clone()),
        Json::Array(items) => items.iter().find_map(|el| pick_target(Some(el), conds)),
        obj @ Json::Object(_) => {
            let (keys, m) = ordered_object(obj);
            for k in keys {
                if !conds.has(&k) {
                    continue;
                }
                let v = m[k.as_str()];
                if matches!(v, Json::Null) {
                    return None;
                }
                if let Some(s) = pick_target(Some(v), conds) {
                    return Some(s);
                }
            }
            None
        }
        _ => None,
    }
}

pub fn file(candidate: &str) -> String {
    ResolutionContext::default().file(candidate)
}

/// Splits a package specifier into name and subpath.
pub(crate) fn split_spec(spec: &str) -> (String, String) {
    let spec = spec.trim_matches(go_space);
    if spec.is_empty() {
        return (String::new(), String::new());
    }
    if spec.starts_with('@') {
        let parts: Vec<&str> = spec.splitn(3, '/').collect();
        if parts.len() < 2 || parts[1].is_empty() {
            return (String::new(), String::new());
        }
        let pkg = format!("{}/{}", parts[0], parts[1]);
        let sub = parts.get(2).map(|s| s.to_string()).unwrap_or_default();
        return (pkg, sub);
    }
    let parts: Vec<&str> = spec.splitn(2, '/').collect();
    if parts[0].is_empty() {
        return (String::new(), String::new());
    }
    (
        parts[0].to_string(),
        parts.get(1).map(|s| s.to_string()).unwrap_or_default(),
    )
}

pub fn package_dir(pkg_dir: &str) -> String {
    ResolutionContext::default().package_dir(pkg_dir)
}

pub fn is_compiled_dependency(path: &str) -> bool {
    ResolutionContext::default().is_compiled_dependency(path)
}

/// Node built-ins that resolve from a bare specifier. Prefix-only modules
/// (node:test, node:sqlite, node:sea) are left out.
pub const NODE_BUILTINS: &[&str] = &[
    "assert",
    "assert/strict",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "console",
    "constants",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "dns/promises",
    "domain",
    "events",
    "fs",
    "fs/promises",
    "http",
    "http2",
    "https",
    "inspector",
    "inspector/promises",
    "module",
    "net",
    "os",
    "path",
    "path/posix",
    "path/win32",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "readline/promises",
    "repl",
    "stream",
    "stream/consumers",
    "stream/promises",
    "stream/web",
    "string_decoder",
    "sys",
    "timers",
    "timers/promises",
    "tls",
    "trace_events",
    "tty",
    "url",
    "util",
    "util/types",
    "v8",
    "vm",
    "wasi",
    "worker_threads",
    "zlib",
];

/// Whether spec names a Node built-in, as node:<name> or as a bare name Node
/// also accepts.
pub fn is_node_builtin(spec: &str) -> bool {
    if let Some(rest) = spec.strip_prefix("node:") {
        return !rest.is_empty();
    }
    NODE_BUILTINS.binary_search(&spec).is_ok()
}

impl ResolutionContext {
    /// The cached stat of path; negative results are cached too.
    pub fn stat_path(&self, path: &str) -> Stat {
        if !self.enabled {
            return stat_now(path);
        }
        if let Some(s) = self.stat.read().unwrap().get(path) {
            return *s;
        }
        let generation = self.generation();
        let s = stat_now(path);
        self.keep(&self.stat, generation, path.to_string(), s);
        s
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Keeps what was looked up since `generation`, unless files changed.
    pub(super) fn keep<V>(
        &self,
        map: &RwLock<HashMap<String, V>>,
        generation: u64,
        key: String,
        value: V,
    ) {
        let mut map = map.write().unwrap();
        // With the map locked: a change raises it before it clears the map.
        if self.generation() == generation {
            map.insert(key, value);
        }
    }

    /// Files changed: what is being looked up now is not kept.
    pub(super) fn changed(&self) {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// Looks at every file again.
    pub(super) fn forget(&self) {
        self.changed();
        self.stat.write().unwrap().clear();
        self.pkg.write().unwrap().clear();
        self.imports.write().unwrap().clear();
    }

    /// Whether a lookup found `path`, or for a directory a file in it, in
    /// another state than `there`.
    pub(super) fn saw_otherwise(&self, path: &std::path::Path, there: bool) -> bool {
        let stat = self.stat.read().unwrap();
        if there {
            let path = fpath::clean(&path.to_string_lossy());
            return stat.get(&path).is_some_and(|s| !s.exists);
        }
        stat.iter()
            .any(|(p, s)| s.exists && std::path::Path::new(p).starts_with(path))
    }

    /// Whether a file or directory exists at path.
    pub fn exists(&self, path: &str) -> bool {
        self.stat_path(path).exists
    }

    /// Resolves a bare npm specifier ("pkg", "@scope/pkg", "@scope/pkg/sub") by
    /// walking up from start_dir to node_modules/pkg. Returns the entry file's
    /// absolute path, or "" when nothing matches.
    pub fn node_module(&self, start_dir: &str, spec: &str) -> String {
        self.node_module_with(start_dir, spec, &default_conditions())
    }

    /// node_module with an explicit condition set for `exports`.
    pub fn node_module_with(&self, start_dir: &str, spec: &str, conds: &Conditions) -> String {
        let (pkg, sub) = split_spec(spec);
        if pkg.is_empty() {
            return String::new();
        }
        let selfref = self.self_reference(start_dir, &pkg, &sub, conds);
        if !selfref.is_empty() {
            return selfref;
        }
        // Follow symlinks first: pnpm keeps a package's own dependencies next to
        // its real directory in the virtual store.
        let mut dir = fpath::eval_symlinks(start_dir).unwrap_or_else(|_| start_dir.to_string());
        loop {
            let mut base = fpath::join(&[&dir, "node_modules", &pkg]);
            let s = self.stat_path(&base);
            if s.exists && s.is_dir {
                // A linked workspace package is project source: resolve through
                // the link so it is not taken for a compiled dependency.
                if !pkg.starts_with("@krate/")
                    && let Ok(real) = fpath::eval_symlinks(&base)
                    && real != base
                    && !fpath::to_slash(&real).contains("/node_modules/")
                {
                    base = real;
                }
                return self.resolve_package(&base, &sub, conds);
            }
            let parent = fpath::dir(&dir);
            if parent == dir {
                break;
            }
            dir = parent;
        }
        String::new()
    }

    /// The memoized package.json of a package directory.
    pub fn read_pkg_json(&self, pkg_dir: &str) -> Arc<PkgJson> {
        let p = fpath::join2(pkg_dir, "package.json");
        if self.enabled
            && let Some(c) = self.pkg.read().unwrap().get(&p)
        {
            return c.clone();
        }
        let generation = self.generation();
        let pkg = Arc::new(match std::fs::read(&p) {
            Ok(data) => PkgJson::parse(&data),
            Err(_) => PkgJson::default(),
        });
        if self.enabled {
            self.keep(&self.pkg, generation, p, pkg.clone());
        }
        pkg
    }

    /// A package importing itself by name through `exports` (Node's
    /// self-reference), from the nearest package.json above start_dir.
    fn self_reference(&self, start_dir: &str, pkg: &str, sub: &str, conds: &Conditions) -> String {
        let mut dir = start_dir.to_string();
        loop {
            if self.stat_path(&fpath::join2(&dir, "package.json")).exists {
                let pj = self.read_pkg_json(&dir);
                if pj.name != pkg || pj.exports.is_none() {
                    return String::new();
                }
                return self.resolve_package(&dir, sub, conds);
            }
            let parent = fpath::dir(&dir);
            if parent == dir || fpath::base(&dir) == "node_modules" {
                return String::new();
            }
            dir = parent;
        }
    }

    /// Resolves a package.json `imports` specifier ("#util") for a file in
    /// importer_dir against the nearest enclosing package.json, or "".
    pub fn package_import(&self, importer_dir: &str, spec: &str, conds: &Conditions) -> String {
        let mut dir = importer_dir.to_string();
        loop {
            if self.exists(&fpath::join2(&dir, "package.json")) {
                let pkg = self.read_pkg_json(&dir);
                let Some(imports) = pkg.imports.as_ref() else {
                    return String::new();
                };
                let (keys, m) = ordered_object(imports);
                let mut best = String::new();
                let mut mid = String::new();
                if m.contains_key(spec) && !spec.contains('*') {
                    best = spec.to_string();
                } else {
                    for pattern in &keys {
                        let Some(star) = pattern.find('*') else {
                            continue;
                        };
                        if !spec.starts_with(&pattern[..star])
                            || !spec.ends_with(&pattern[star + 1..])
                            || spec.len() < pattern.len() - 1
                        {
                            continue;
                        }
                        if best.is_empty() || pattern_key_less(pattern, &best) {
                            best = pattern.clone();
                            mid = spec[star..spec.len() - (pattern.len() - star - 1)].to_string();
                        }
                    }
                }
                if best.is_empty() {
                    return String::new();
                }
                for cs in [conds.clone(), conds.with_require()] {
                    let Some(target) = pick_target(m.get(best.as_str()).copied(), &cs) else {
                        continue;
                    };
                    if target.is_empty() {
                        continue;
                    }
                    let target = target.replace('*', &mid);
                    if target.starts_with('.') {
                        let f = self.resolve_file(&fpath::join2(&dir, &target));
                        if !f.is_empty() {
                            return f;
                        }
                        continue;
                    }
                    let f = self.node_module_with(&dir, &target, conds);
                    if !f.is_empty() {
                        return f;
                    }
                }
                return String::new();
            }
            if fpath::dir(&dir) == dir {
                return String::new();
            }
            dir = fpath::dir(&dir);
        }
    }

    /// Go's NodeModuleDir: node_module, kept for the plugin API.
    pub fn node_module_dir(&self, start_dir: &str, spec: &str) -> String {
        self.node_module(start_dir, spec)
    }

    /// Resolves a package directory (and optional subpath) to a file: `exports`
    /// first, then `browser`, `module`, `main`, then an index file.
    fn resolve_package(&self, pkg_dir: &str, sub: &str, conds: &Conditions) -> String {
        let pkg = self.read_pkg_json(pkg_dir);
        if let Some(exports) = pkg.exports.as_ref() {
            let file = self.resolve_exports(pkg_dir, exports, sub, conds);
            if !file.is_empty() {
                return file;
            }
        }

        // Without a matching `exports`, a client build reads `browser`: a string
        // replaces the entry, an object replaces single files.
        let mut browser_entry = String::new();
        let mut browser_map: Option<&Json> = None;
        if conds.has("browser")
            && let Some(b) = pkg.browser.as_ref()
        {
            match b {
                Json::String(s) => browser_entry = s.clone(),
                Json::Object(pairs) if !pairs.is_empty() => browser_map = Some(b),
                _ => {}
            }
        }
        let mapped = |file: String| -> String {
            let Some(map) = browser_map else {
                return file;
            };
            let Ok(rel) = fpath::rel(pkg_dir, &file) else {
                return file;
            };
            let rel = format!("./{}", fpath::to_slash(&rel));
            let stem = rel[..rel.len() - fpath::ext(&rel).len()].to_string();
            for key in [rel.as_str(), stem.as_str()] {
                if let Some(Json::String(to)) = map.get(key)
                    && !to.is_empty()
                {
                    let repl = self.resolve_file(&fpath::join2(pkg_dir, to));
                    if !repl.is_empty() {
                        return repl;
                    }
                }
            }
            file
        };

        if !sub.is_empty() {
            let candidate = fpath::join2(pkg_dir, &fpath::from_slash(sub));
            let file = self.resolve_file(&candidate);
            if !file.is_empty() {
                return mapped(file);
            }
            return String::new();
        }

        for field in [
            browser_entry.as_str(),
            pkg.module.as_str(),
            pkg.main.as_str(),
        ] {
            if field.is_empty() {
                continue;
            }
            let file = self.resolve_file(&fpath::join2(pkg_dir, field));
            if !file.is_empty() {
                return mapped(file);
            }
        }
        self.resolve_file(pkg_dir)
    }

    /// Resolves a subpath against `exports` (Node's algorithm), with a last
    /// "require" pass for CJS-only packages.
    fn resolve_exports(
        &self,
        pkg_dir: &str,
        exports: &Json,
        sub: &str,
        conds: &Conditions,
    ) -> String {
        let file = self.resolve_exports_with(pkg_dir, exports, sub, conds);
        if !file.is_empty() {
            return file;
        }
        self.resolve_exports_with(pkg_dir, exports, sub, &conds.with_require())
    }

    fn resolve_exports_with(
        &self,
        pkg_dir: &str,
        exports: &Json,
        sub: &str,
        conds: &Conditions,
    ) -> String {
        let (keys, m) = ordered_object(exports);
        if !keys.iter().any(|k| k.starts_with('.')) {
            // A string, array or bare conditions object describes the root only.
            if !sub.is_empty() {
                return String::new();
            }
            return self.target_file(pkg_dir, Some(exports), "", conds);
        }
        let key = if sub.is_empty() {
            ".".to_string()
        } else {
            format!("./{sub}")
        };
        if let Some(raw) = m.get(key.as_str())
            && !key.contains('*')
        {
            return self.target_file(pkg_dir, Some(raw), "", conds);
        }
        let mut best_key = String::new();
        let mut best_mid = String::new();
        for pattern in &keys {
            let Some(star) = pattern.find('*') else {
                continue;
            };
            let (prefix, suffix) = (&pattern[..star], &pattern[star + 1..]);
            if key.len() < pattern.len() - 1 || !key.starts_with(prefix) || !key.ends_with(suffix) {
                continue;
            }
            if best_key.is_empty() || pattern_key_less(pattern, &best_key) {
                best_key = pattern.clone();
                best_mid = key[prefix.len()..key.len() - suffix.len()].to_string();
            }
        }
        if best_key.is_empty() {
            return String::new();
        }
        self.target_file(pkg_dir, m.get(best_key.as_str()).copied(), &best_mid, conds)
    }

    /// Resolves an exports/imports target to a file under pkg_dir; mid replaces
    /// `*` for pattern keys.
    fn target_file(
        &self,
        pkg_dir: &str,
        raw: Option<&Json>,
        mid: &str,
        conds: &Conditions,
    ) -> String {
        let Some(target) = pick_target(raw, conds) else {
            return String::new();
        };
        if target.is_empty() {
            return String::new();
        }
        let target = if !mid.is_empty() || target.contains('*') {
            target.replace('*', mid)
        } else {
            target
        };
        self.resolve_file(&fpath::join2(pkg_dir, &target))
    }

    /// Go's File: the path as given, with a source extension, or as a directory
    /// index; "" when none exists.
    pub fn file(&self, candidate: &str) -> String {
        self.resolve_file(candidate)
    }

    pub(crate) fn resolve_file(&self, candidate: &str) -> String {
        let candidate = fpath::clean(candidate);
        // Exact file, then path plus extension, then a directory index, so
        // Button.tsx beats a Button/ directory.
        let s = self.stat_path(&candidate);
        if s.exists && !s.is_dir {
            return candidate;
        }
        for ext in SOURCE_EXTENSIONS {
            let p = format!("{candidate}{ext}");
            if self.exists(&p) {
                return p;
            }
        }
        if s.exists && s.is_dir {
            for idx in INDEX_FILES {
                let p = fpath::join2(&candidate, idx);
                if self.exists(&p) {
                    return p;
                }
            }
        }
        String::new()
    }

    /// A package directory's entry file with the default (client) conditions.
    pub fn package_dir(&self, pkg_dir: &str) -> String {
        self.resolve_package(pkg_dir, "", &default_conditions())
    }

    /// Whether path is a file of a compiled third-party package under
    /// node_modules (not project or Krate source).
    pub fn is_compiled_dependency(&self, path: &str) -> bool {
        let norm = fpath::to_slash(path);
        let Some(i) = norm.rfind("/node_modules/") else {
            return false;
        };
        let head = &norm[..i + "/node_modules/".len()];
        let rest = &norm[head.len()..];
        let parts: Vec<&str> = rest.split('/').collect();
        let n = if rest.starts_with('@') { 2 } else { 1 };
        if parts.len() <= n {
            return !rest.starts_with("@krate/");
        }
        let pkg_dir = fpath::from_slash(&format!("{head}{}", parts[..n].join("/")));
        let pkg = self.read_pkg_json(&pkg_dir);
        if is_vendor_path(pkg.krate.as_ref(), &parts[n..].join("/")) {
            return true;
        }
        if rest.starts_with("@krate/") || pkg.krate.is_some() {
            return false;
        }
        match fpath::ext(&norm).to_ascii_lowercase().as_str() {
            ".tsx" | ".ts" | ".mts" | ".cts" => norm.ends_with(".d.ts"),
            _ => true,
        }
    }
}
