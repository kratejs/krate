//! Project tools (Go's mcp/tools_project.go): get_config, list_api_routes
//! and list_collections, with Go's pagination.

use std::collections::BTreeMap;
use std::path::Path;

use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind, Statement};
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::service::Service;
use super::tools::{ToolResult, arg_bool, arg_int, arg_str, error, json_result};

const HTTP_METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

/// Go's clampInt.
pub(super) fn clamp_int(a: &Value, key: &str, def: i64, max: i64) -> i64 {
    let mut n = arg_int(a, key, def);
    if n <= 0 {
        n = def;
    }
    n.min(max)
}

/// Go's paginate: a page of items and the cursor of the next one.
pub(super) fn paginate<T: Clone>(
    items: &[T],
    a: &Value,
    def: i64,
    max: i64,
) -> Result<(Vec<T>, String), String> {
    let offset = super::tools::decode_cursor(&arg_str(a, "cursor"))?;
    let limit = clamp_int(a, "limit", def, max) as usize;
    let offset = offset.min(items.len());
    let end = (offset + limit).min(items.len());
    let next = if end < items.len() {
        super::tools::encode_cursor(end)
    } else {
        String::new()
    };
    Ok((items[offset..end].to_vec(), next))
}

#[derive(Serialize, Clone)]
pub(super) struct ApiRoute {
    route: String,
    file: String,
    language: &'static str,
    methods: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    params: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    shadowed: bool,
}

/// The HTTP methods a TS/JS module exports by name; None when it has a
/// default export and no named method, or does not parse (Go's
/// tsHTTPMethods).
fn ts_http_methods(path: &str, src: &str) -> Option<Vec<String>> {
    let alloc = oxc_allocator::Allocator::default();
    let ty = oxc_span::SourceType::from_path(path)
        .unwrap_or_default()
        .with_typescript(true)
        .with_jsx(true);
    let ret = oxc_parser::Parser::new(&alloc, src, ty).parse();
    if ret.diagnostics.has_errors() {
        return None;
    }
    let mut ms = Vec::new();
    let mut has_default = false;
    let is_method = |n: &str| HTTP_METHODS.contains(&n);
    for st in &ret.program.body {
        match st {
            Statement::ExportDefaultDeclaration(d) => {
                has_default = true;
                let _ = matches!(
                    d.declaration,
                    ExportDefaultDeclarationKind::FunctionDeclaration(_)
                );
            }
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id
                        && is_method(&id.name)
                    {
                        ms.push(id.name.to_string());
                    }
                }
                Declaration::VariableDeclaration(v) => {
                    for d in &v.declarations {
                        for id in d.id.get_binding_identifiers() {
                            if is_method(&id.name) {
                                ms.push(id.name.to_string());
                            }
                        }
                    }
                }
                _ => {}
            },
            Statement::ExportNamedDeclaration(e) => {
                for s in &e.specifiers {
                    let name = s.exported.name();
                    if name == "default" {
                        has_default = true;
                    } else if is_method(name.as_ref()) {
                        ms.push(name.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    if has_default && ms.is_empty() {
        return None;
    }
    ms.sort();
    ms.dedup();
    Some(ms)
}

/// Whether the file or a folder above it is a helper (`_name`).
fn has_helper(dir: &Path, file: &Path) -> bool {
    file.strip_prefix(dir).is_ok_and(|r| {
        r.components()
            .any(|c| c.as_os_str().to_string_lossy().starts_with('_'))
    })
}

/// The handlers of a Rust route file; none when `ANY` takes the rest.
fn rust_http_methods(src: &str) -> Vec<String> {
    let mut ms: Vec<String> = krate_build::rustapi::scan::top_level(src)
        .functions
        .into_iter()
        .filter(|f| f.public)
        .map(|f| f.name)
        .collect();
    if ms.iter().any(|m| m == "ANY") {
        return Vec::new();
    }
    ms.retain(|m| HTTP_METHODS.contains(&m.as_str()));
    ms.sort();
    ms
}

/// Go's goHandlerRe: `func GET(` ... at the start of a line.
fn go_http_methods(src: &str) -> Vec<String> {
    let mut ms: Vec<String> = src
        .lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("func")?;
            if !rest.starts_with(char::is_whitespace) {
                return None;
            }
            let rest = rest.trim_start();
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphabetic())
                .collect();
            let after = rest[name.len()..].trim_start();
            (after.starts_with('(') && HTTP_METHODS.contains(&name.as_str())).then_some(name)
        })
        .collect();
    ms.sort();
    ms.dedup();
    ms
}

impl Service {
    /// Go's scanAPIRoutes.
    pub(super) fn scan_api_routes(&self) -> Vec<ApiRoute> {
        let Ok(cfg) = self.config() else {
            return Vec::new();
        };
        let g = cfg.effective_go();
        let dirs = if g.api_dirs.is_empty() {
            vec!["src/api".to_string()]
        } else {
            g.api_dirs.clone()
        };
        let mut out = Vec::new();
        for dir in dirs {
            let dir = dir.replace('\\', "/").trim_matches('/').to_string();
            let Ok((abs, _)) = self.resolve_project_path(&dir) else {
                continue;
            };
            let mut files = Vec::new();
            walk_files(&abs, &mut files);
            for p in files {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let ext = p
                    .extension()
                    .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                    .unwrap_or_default();
                if name.starts_with('_') || name.ends_with(".d.ts") || name.ends_with("_test.go") {
                    continue;
                }
                let language = match ext.as_str() {
                    ".ts" | ".tsx" | ".js" | ".mjs" => "typescript",
                    ".go" => "go",
                    // Folders of helper modules start with "_" too.
                    ".rs" if !has_helper(&abs, &p) => "rust",
                    _ => continue,
                };
                let rel = crate::paths::rel_slash(&self.root, &p);
                let inner = p
                    .strip_prefix(&abs)
                    .map(|r| r.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                let inner = &inner[..inner.len() - ext.len().min(inner.len())];
                let mut route = format!("/api/{inner}");
                if let Some(r) = route.strip_suffix("/index") {
                    route = r.to_string();
                }
                if route == "/api/index" {
                    route = "/api".into();
                }
                let params = route_params(&route);
                let mut r = ApiRoute {
                    route,
                    file: rel,
                    language,
                    methods: vec!["ALL".into()],
                    params,
                    shadowed: false,
                };
                if let Ok(data) = std::fs::read_to_string(&p)
                    && data.len() < 2 << 20
                {
                    if language == "go" {
                        let ms = go_http_methods(&data);
                        if !ms.is_empty() {
                            r.methods = ms;
                        }
                    } else if language == "rust" {
                        let ms = rust_http_methods(&data);
                        if !ms.is_empty() {
                            r.methods = ms;
                        }
                    } else if let Some(ms) = ts_http_methods(&name, &data)
                        && !ms.is_empty()
                    {
                        r.methods = ms;
                    }
                }
                out.push(r);
            }
        }
        out.sort_by(|a, b| a.route.cmp(&b.route));
        let go_at: std::collections::HashSet<String> = out
            .iter()
            .filter(|r| r.language == "go")
            .map(|r| r.route.clone())
            .collect();
        for r in &mut out {
            if r.language != "go" && go_at.contains(&r.route) {
                r.shadowed = true;
            }
        }
        out
    }

    pub(super) fn list_api_routes(&self, a: &Value) -> ToolResult {
        let mut routes = self.scan_api_routes();
        let q = arg_str(a, "query").to_lowercase();
        if !q.is_empty() {
            routes.retain(|r| {
                format!("{} {}", r.route, r.file)
                    .to_lowercase()
                    .contains(&q)
            });
        }
        let (page, next) = match paginate(&routes, a, 100, 500) {
            Ok(p) => p,
            Err(e) => return super::tools::rpc_invalid(e),
        };
        json_result(json!({
            "total": routes.len(),
            "routes": page,
            "nextCursor": next,
            "note": "methods are read from named exports (TypeScript) func GET/POST/... (Go) or pub fn GET/POST/... (Rust); ALL means a default export, Handler or ANY serves every method",
        }))
    }

    /// Go's contentDir: a collection's directory inside the project.
    pub(super) fn content_dir(&self, name: &str) -> Result<(std::path::PathBuf, String), String> {
        let cols = self.content_collections();
        let Some(c) = cols.get(name).filter(|c| !c.dir.is_empty()) else {
            return Err(format!(
                "no collection named {}",
                super::policy::quote(name)
            ));
        };
        let rel = krate_config::paths::clean(&c.dir.replace('\\', "/"));
        if Path::new(&c.dir).is_absolute() || rel == ".." || rel.starts_with("../") {
            return Err(format!(
                "content collection {} escapes the project: {}",
                super::policy::quote(name),
                c.dir
            ));
        }
        if self.policy.denied(&rel) {
            return Err(format!(
                "content collection {} is denied: it {}",
                super::policy::quote(name),
                self.policy.denied_reason(&rel)
            ));
        }
        Ok((self.root.join(&rel), rel))
    }

    pub(super) fn list_collections(&self, a: &Value) -> ToolResult {
        let cfg = match self.config() {
            Ok(c) => c,
            Err(e) => return error(e),
        };
        let configured: std::collections::HashSet<String> = cfg
            .content
            .0
            .as_ref()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        let mut cols = Vec::new();
        for (name, c) in self.content_collections() {
            let mut e = Map::new();
            e.insert("name".into(), name.clone().into());
            e.insert("dir".into(), c.dir.replace('\\', "/").into());
            e.insert(
                "source".into(),
                if configured.contains(&name) {
                    "krate.config"
                } else {
                    "plugin"
                }
                .into(),
            );
            let mut entries = 0;
            let mut sample = Vec::new();
            match self.content_dir(&name) {
                Err(err) => {
                    e.insert("error".into(), err.into());
                }
                Ok((abs, _)) => {
                    let files = super::resources::walk_content_files(&abs);
                    entries = files.len();
                    sample = files
                        .iter()
                        .take(5)
                        .map(|f| match f.rfind('.') {
                            Some(i) if !f[i..].contains('/') => f[..i].to_string(),
                            _ => f.clone(),
                        })
                        .collect();
                }
            }
            e.insert("entries".into(), entries.into());
            if !sample.is_empty() {
                e.insert("sampleSlugs".into(), sample.into());
            }
            let schema: Vec<Value> = c
                .schema
                .iter()
                .map(|(fname, f)| {
                    let mut m =
                        json!({ "name": fname, "type": f.ty.name(), "required": f.required });
                    if !f.values.is_empty() {
                        m["enum"] = f.values.clone().into();
                    }
                    m
                })
                .collect();
            if !schema.is_empty() {
                e.insert("schema".into(), schema.into());
            }
            cols.push(Value::Object(e));
        }
        let (page, next) = match paginate(&cols, a, 50, 200) {
            Ok(p) => p,
            Err(e) => return super::tools::rpc_invalid(e),
        };
        json_result(json!({ "total": cols.len(), "collections": page, "nextCursor": next }))
    }

    /// Go's configFileName.
    pub(super) fn config_file_name(&self) -> String {
        [
            "krate.config.ts",
            "krate.config.mts",
            "krate.config.js",
            "krate.config.mjs",
            "krate.config.json",
        ]
        .into_iter()
        .find(|n| self.root.join(n).exists())
        .unwrap_or("")
        .to_string()
    }

    fn rel_to_root_str(&self, p: &str) -> String {
        Path::new(p)
            .strip_prefix(&self.root)
            .map(|r| {
                let s = r.to_string_lossy().replace('\\', "/");
                if s.is_empty() { ".".into() } else { s }
            })
            .unwrap_or_default()
    }

    /// Go's relativizeConfigValue.
    fn relativize(&self, v: &Value) -> Value {
        match v {
            Value::String(s) if Path::new(s).is_absolute() => {
                let rel = self.rel_to_root_str(s);
                if rel.is_empty() {
                    Path::new(s)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default()
                        .into()
                } else {
                    rel.into()
                }
            }
            Value::Array(a) => Value::Array(a.iter().map(|x| self.relativize(x)).collect()),
            other => other.clone(),
        }
    }

    pub(super) fn get_config(&self, a: &Value) -> ToolResult {
        let cfg = match self.config() {
            Ok(c) => c,
            Err(e) => return error(e),
        };
        let resolved: Value = serde_json::from_str(&cfg.to_json()).unwrap_or(Value::Null);
        let mut def = krate_config::Config::go_default();
        def.resolve(&self.root.to_string_lossy());
        let defaults: Value = serde_json::from_str(&def.to_json()).unwrap_or(Value::Null);
        let (mut flat_r, mut flat_d) = (BTreeMap::new(), BTreeMap::new());
        flatten_json("", &resolved, &mut flat_r);
        flatten_json("", &defaults, &mut flat_d);
        let file = self.config_file_name();
        let prefix = arg_str(a, "prefix");
        let only_set = arg_bool(a, "onlyChanged", false);
        let mut entries = Vec::new();
        for (k, val) in &flat_r {
            if !prefix.is_empty() && !k.starts_with(&prefix) {
                continue;
            }
            let dv = flat_d.get(k).cloned().unwrap_or(Value::Null);
            let mut src = "default".to_string();
            if *val != dv {
                src = if file.is_empty() {
                    "krate.config".into()
                } else {
                    file.clone()
                };
                if k.starts_with("pathAliases") || k == "tsBaseDir" {
                    src = format!("tsconfig.json or {src}");
                }
            }
            if only_set && src == "default" {
                continue;
            }
            let val = if super::audit::sensitive_arg_key(k) {
                Value::String("[REDACTED]".into())
            } else {
                val.clone()
            };
            let mut e = Map::new();
            e.insert("key".into(), k.clone().into());
            e.insert("value".into(), self.relativize(&val));
            let changed = src != "default";
            e.insert("source".into(), src.into());
            let d = self.relativize(&dv);
            if changed && !d.is_null() {
                e.insert("default".into(), d);
            }
            entries.push(Value::Object(e));
        }
        let (page, next) = match paginate(&entries, a, 100, 500) {
            Ok(p) => p,
            Err(e) => return super::tools::rpc_invalid(e),
        };
        let env_names: Vec<&str> = ["KRATE_ENV", "NODE_ENV", "PORT", "KRATE_SERVE_PORT"]
            .into_iter()
            .filter(|n| std::env::var_os(n).is_some())
            .collect();
        json_result(json!({
            "configFile": file,
            "total": entries.len(),
            "entries": page,
            "nextCursor": next,
            "environmentOverrides": if env_names.is_empty() { Value::Null } else { env_names.into() },
            "note": "source is the config file when a value differs from the built-in default, otherwise default; CLI flags and environment overrides are applied on top and listed by name only",
        }))
    }
}

/// Go's flattenJSON: dotted keys down to non-object values; an empty
/// object stays as a leaf.
fn flatten_json(prefix: &str, v: &Value, out: &mut BTreeMap<String, Value>) {
    match v {
        Value::Object(m) if !(m.is_empty() && !prefix.is_empty()) => {
            for (k, c) in m {
                let key = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten_json(&key, c, out);
            }
        }
        _ => {
            out.insert(prefix.to_string(), v.clone());
        }
    }
}

/// Go's paramRe over an API route: `[name]` and `[...name]`.
fn route_params(route: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = route;
    while let Some(i) = rest.find('[') {
        let after = &rest[i + 1..];
        let Some(j) = after.find(']') else { break };
        let inner = after[..j].trim_start_matches("...");
        if !after[..j].is_empty() && !inner.is_empty() {
            out.push(inner.to_string());
        }
        rest = &after[j + 1..];
    }
    out
}

fn walk_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            if e.file_name() != "node_modules" {
                walk_files(&p, out);
            }
        } else {
            out.push(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_routes_are_read_like_the_compiler_reads_them() {
        let src = "// pub fn PUT() {}\npub async fn POST(r: Request) {}\npub fn GET() {}\nfn DELETE() {}\nfn help() {}\n";
        assert_eq!(rust_http_methods(src), ["GET", "POST"]);
        assert!(rust_http_methods("pub fn GET() {}\npub fn ANY() {}\n").is_empty());
        let api = Path::new("/p/src/api");
        assert!(has_helper(api, &api.join("_lib/mail.rs")));
        assert!(!has_helper(api, &api.join("users/[id].rs")));
    }
}
