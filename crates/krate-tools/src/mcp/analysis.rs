//! Static source analysis shared by explain_page, why_hydrated,
//! why_in_bundle, list_islands and env_check (Go's analysis.go). It reads
//! sources only (no build), follows local imports with the bundler's
//! extension and tsconfig-alias rules, and classifies each module's
//! component tier with the documented priority: decorator, leading
//! directive, file name, config lists, directories, async, default client.
//!
//! Modules are read through Go's kind-tagged AST document
//! (`krate_frontend::astdoc`), so the reasons and positions are the ones
//! Go's walk finds.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::rc::Rc;

use serde::Serialize;
use serde_json::Value;

use super::service::Service;

#[derive(Clone, Debug, Serialize)]
pub(super) struct ImportRef {
    pub spec: String,
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub resolved: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub line: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct HydrationReason {
    pub kind: String,
    pub name: String,
    pub file: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub line: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub col: usize,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Clone, Debug)]
pub(super) struct JsxUse {
    pub tag: String,
    pub directive: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(super) struct ModuleInfo {
    pub path: String,
    pub tier: String,
    #[serde(rename = "tierSource")]
    pub tier_source: String,
    #[serde(rename = "useClient", skip_serializing_if = "std::ops::Not::not")]
    pub use_client: bool,
    #[serde(rename = "useServer", skip_serializing_if = "std::ops::Not::not")]
    pub use_server: bool,
    pub bytes: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub imports: Vec<ImportRef>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<HydrationReason>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exports: Vec<String>,
    #[serde(rename = "parseError", skip_serializing_if = "String::is_empty")]
    pub parse_error: String,
    /// Whether the module parsed as a script (Go's Exports is nil
    /// otherwise, and explain_page shows null).
    #[serde(skip)]
    pub parsed: bool,
    #[serde(skip)]
    pub jsx: Vec<JsxUse>,
    /// Local binding to the import specifier it came from.
    #[serde(skip)]
    pub local_of: HashMap<String, String>,
}

impl ModuleInfo {
    /// Whether the module has code that needs the browser. A client:*
    /// directive on a child only defers that child.
    pub fn interactive(&self) -> bool {
        self.reasons
            .iter()
            .any(|r| r.kind == "hook" || r.kind == "event-handler")
    }
}

/// Analysed modules cached by size and mtime.
#[derive(Default)]
pub(super) struct ModuleCache {
    entries: HashMap<String, (u64, Option<std::time::SystemTime>, Rc<ModuleInfo>)>,
}

const HOOK_NAMES: &[&str] = &[
    "useState",
    "useReducer",
    "useEffect",
    "useLayoutEffect",
    "useInsertionEffect",
    "useRef",
    "useMemo",
    "useCallback",
    "useContext",
    "useId",
    "useSyncExternalStore",
    "useTransition",
    "useDeferredValue",
    "useImperativeHandle",
    "useEffectEvent",
    "useOptimistic",
    "useActionState",
    "useFormStatus",
    "createSignal",
    "createEffect",
    "createMemo",
    "createReducer",
    "createEffectDeps",
    "createMemoDeps",
    "createCallbackDeps",
];

const BROWSER_GLOBALS: &[&str] = &[
    "window",
    "document",
    "localStorage",
    "sessionStorage",
    "navigator",
];

pub(super) const MAX_GRAPH_MODULES: usize = 400;

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

pub(super) fn pos_of(m: &Value) -> (usize, usize) {
    let p = &m["position"];
    (
        p["line"].as_u64().unwrap_or(0) as usize,
        p["col"].as_u64().unwrap_or(0) as usize,
    )
}

/// Visits every object of the document, parents before children.
pub(super) fn walk(v: &Value, f: &mut dyn FnMut(&Value)) {
    match v {
        Value::Object(m) => {
            f(v);
            for c in m.values() {
                if c.is_object() || c.is_array() {
                    walk(c, f);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|c| walk(c, f)),
        _ => {}
    }
}

fn unquote_spec(s: &str) -> String {
    let t = s.trim();
    let b = t.as_bytes();
    if b.len() >= 2 && matches!(b[0], b'\'' | b'"' | b'`') {
        return t[1..t.len() - 1].to_string();
    }
    t.to_string()
}

/// An import specifier reduced to its npm package name.
pub(super) fn package_name(spec: &str) -> String {
    let spec = spec.strip_prefix("node:").unwrap_or(spec);
    let parts: Vec<&str> = spec.split('/').collect();
    if spec.starts_with('@') && parts.len() >= 2 {
        return format!("{}/{}", parts[0], parts[1]);
    }
    parts[0].to_string()
}

/// A `// @server`-style tier comment from the first comment lines.
fn leading_directive(src: &str) -> &'static str {
    for line in src.split('\n') {
        let t = line.trim();
        if t.is_empty() || t.starts_with("\"use ") || t.starts_with("'use ") {
            continue;
        }
        if let Some(rest) = t.strip_prefix("//") {
            match rest.trim() {
                "@server" => return "server",
                "@static" => return "static",
                "@runtime" => return "runtime",
                "@client" => return "client",
                _ => continue,
            }
        }
        if t.starts_with("/*") || t.starts_with('*') {
            continue;
        }
        return "";
    }
    ""
}

fn file_name_tier(base: &str) -> &'static str {
    ["server", "runtime", "static"]
        .into_iter()
        .find(|t| base.contains(&format!(".{t}.")))
        .unwrap_or("")
}

/// A declaration's tier, ignoring `host` (native host code, not a tier).
fn tier_name(v: &Value) -> String {
    match s(v) {
        "host" => String::new(),
        t => t.to_string(),
    }
}

/// The Go AST document of a module: Ok(doc) or the first parse error.
pub(super) fn module_doc(rel: &str, src: &str) -> Result<Value, String> {
    let alloc = oxc_allocator::Allocator::default();
    let ext = krate_config::paths::ext(rel).to_ascii_lowercase();
    let st = match ext.as_str() {
        ".ts" | ".mts" | ".cts" => oxc_span::SourceType::ts(),
        ".tsx" => oxc_span::SourceType::tsx(),
        _ => oxc_span::SourceType::jsx().with_module(true),
    };
    let ret = oxc_parser::Parser::new(&alloc, src, st).parse();
    if let Some(e) = ret.diagnostics.first() {
        return Err(e.to_string());
    }
    Ok(krate_frontend::astdoc::encode_program(&ret.program, src))
}

impl Service {
    fn config_tier(&self, rel: &str) -> &'static str {
        let Ok(cfg) = self.config() else { return "" };
        let base = krate_config::paths::base(rel);
        let base = base
            .strip_suffix(krate_config::paths::ext(rel))
            .unwrap_or(&base)
            .to_string();
        let matches = |list: &[String]| {
            list.iter().any(|e| {
                let e = e.trim().replace('\\', "/");
                !e.is_empty()
                    && (e == base
                        || e == rel
                        || rel.ends_with(&format!("/{}", e.strip_prefix("./").unwrap_or(&e))))
            })
        };
        let in_dir = |list: &[String]| {
            list.iter().any(|d| {
                let d = d.replace('\\', "/");
                let d = d.strip_prefix("./").unwrap_or(&d).trim_matches('/');
                !d.is_empty() && (rel == d || rel.starts_with(&format!("{d}/")))
            })
        };
        if matches(&cfg.server_components) {
            "server"
        } else if matches(&cfg.runtime_components) {
            "runtime"
        } else if in_dir(&cfg.server_dirs) {
            "server"
        } else if in_dir(&cfg.runtime_dirs) {
            "runtime"
        } else {
            ""
        }
    }

    /// One project source file, analysed; cached by size and mtime.
    pub(super) fn analyze_module(&self, rel: &str) -> Result<Rc<ModuleInfo>, String> {
        let (abs, rel) = self.resolve_project_path(rel)?;
        if self.policy.denied(&rel) {
            return Err(format!(
                "refusing to read {rel}: it {}",
                self.policy.denied_reason(&rel)
            ));
        }
        let meta = std::fs::metadata(&abs).map_err(|e| super::files::go_read_err(&e, &abs))?;
        let size = meta.len();
        let mtime = meta.modified().ok();
        if let Some((sz, mt, info)) = self.modules.borrow().entries.get(&rel)
            && *sz == size
            && *mt == mtime
        {
            return Ok(info.clone());
        }
        let max = if self.policy.max_file_bytes > 0 {
            self.policy.max_file_bytes as u64
        } else {
            2 << 20
        };
        if size > max {
            return Err(format!("{rel} is larger than the read limit"));
        }
        let data = std::fs::read(&abs).map_err(|e| super::files::go_read_err(&e, &abs))?;
        let mut mi = self.parse_module(&rel, &String::from_utf8_lossy(&data));
        mi.bytes = size;
        let mi = Rc::new(mi);
        self.modules
            .borrow_mut()
            .entries
            .insert(rel, (size, mtime, mi.clone()));
        Ok(mi)
    }

    fn parse_module(&self, rel: &str, src: &str) -> ModuleInfo {
        let mut mi = ModuleInfo {
            path: rel.to_string(),
            tier: "client".into(),
            tier_source: "default".into(),
            ..Default::default()
        };
        let ext = krate_config::paths::ext(rel).to_ascii_lowercase();
        if !matches!(
            ext.as_str(),
            ".ts" | ".tsx" | ".js" | ".jsx" | ".mjs" | ".mts" | ".cjs" | ".cts"
        ) {
            mi.tier = "none".into();
            mi.tier_source = "not a script".into();
            return mi;
        }
        // Tier decorators are removed before parsing, as the build does;
        // the file-level tier is read from the source.
        let path = Path::new(rel);
        let deco_tier = krate_jseval::tiers::module_tier(path, src);
        let doc = match module_doc(rel, &krate_jseval::tiers::blank_tier_decorators(path, src)) {
            Ok(d) => d,
            Err(e) => {
                mi.parse_error = e;
                return mi;
            }
        };

        let mut decl_tiers = Vec::new();
        let mut default_tier = String::new();
        let mut async_default = false;
        let mut exports = BTreeSet::new();
        for st in doc["body"].as_array().into_iter().flatten() {
            match s(&st["kind"]) {
                "ExprStmt" => {
                    let lit = &st["expression"];
                    if lit["kind"] == "Literal" {
                        match s(&lit["value"]) {
                            "use client" => mi.use_client = true,
                            "use server" => mi.use_server = true,
                            _ => {}
                        }
                    }
                }
                "ImportStmt" => {
                    let spec = unquote_spec(s(&st["source"]));
                    let mut r = ImportRef {
                        spec: spec.clone(),
                        kind: String::new(),
                        resolved: String::new(),
                        line: pos_of(st).0,
                        names: Vec::new(),
                    };
                    let d = s(&st["default"]);
                    if !d.is_empty() {
                        r.names.push(d.to_string());
                        mi.local_of.insert(d.to_string(), spec.clone());
                    }
                    let ns = s(&st["namespace"]);
                    if !ns.is_empty() {
                        r.names.push(format!("* as {ns}"));
                        mi.local_of.insert(ns.to_string(), spec.clone());
                    }
                    for n in st["named"].as_array().into_iter().flatten() {
                        let local = s(&n["local"]).to_string();
                        r.names.push(local.clone());
                        mi.local_of.insert(local, spec.clone());
                    }
                    (r.kind, r.resolved) = self.resolve_import(rel, &spec);
                    mi.imports.push(r);
                }
                "ExportStmt" => {
                    let is_default = st["default"].as_bool().unwrap_or(false);
                    let src = s(&st["reexportSource"]);
                    if !src.is_empty() {
                        let spec = unquote_spec(src);
                        let (kind, resolved) = self.resolve_import(rel, &spec);
                        mi.imports.push(ImportRef {
                            spec,
                            kind,
                            resolved,
                            line: pos_of(st).0,
                            names: Vec::new(),
                        });
                    }
                    // Go reads `remote` here, but its NamedExport keys are
                    // capitalised, so Go lists "" for `export { a }`; the
                    // exported names are listed instead.
                    for n in st["named"].as_array().into_iter().flatten() {
                        exports.insert(s(&n["Remote"]).to_string());
                    }
                    let decl = &st["declaration"];
                    match s(&decl["kind"]) {
                        "" => {}
                        "FnDecl" => {
                            let name = s(&decl["name"]);
                            if is_default {
                                default_tier = tier_name(&decl["tier"]);
                                async_default = decl["async"].as_bool().unwrap_or(false);
                                exports.insert("default".into());
                            } else if !name.is_empty() {
                                exports.insert(name.to_string());
                            }
                            let t = tier_name(&decl["tier"]);
                            if !t.is_empty() {
                                decl_tiers.push(t);
                            }
                        }
                        "VarStmt" => {
                            for d in decl["decls"].as_array().into_iter().flatten() {
                                let n = s(&d["name"]);
                                if !n.is_empty() {
                                    exports.insert(n.to_string());
                                }
                                let t = tier_name(&d["tier"]);
                                if !t.is_empty() {
                                    decl_tiers.push(t);
                                }
                            }
                        }
                        _ => {
                            if is_default {
                                exports.insert("default".into());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        mi.exports = exports.into_iter().collect();
        mi.parsed = true;

        if default_tier.is_empty() {
            default_tier = deco_tier;
        }
        if !default_tier.is_empty() {
            mi.tier = default_tier;
            mi.tier_source = "decorator".into();
        } else if decl_tiers.len() == 1 && mi.exports.len() == 1 {
            mi.tier = decl_tiers.remove(0);
            mi.tier_source = "decorator".into();
        } else {
            let base = krate_config::paths::base(rel);
            let d = leading_directive(src);
            let t = file_name_tier(&base);
            let c = self.config_tier(rel);
            if !d.is_empty() {
                mi.tier = d.into();
                mi.tier_source = format!("directive (// @{d})");
            } else if !t.is_empty() {
                mi.tier = t.into();
                mi.tier_source = format!("file name (*.{t})");
            } else if !c.is_empty() {
                mi.tier = c.into();
                mi.tier_source = "krate.config (serverComponents/runtimeComponents or dirs)".into();
            } else if async_default {
                mi.tier = "runtime".into();
                mi.tier_source = "async component".into();
            } else if mi.use_server {
                mi.tier = "server".into();
                mi.tier_source = "\"use server\" actions module".into();
            }
        }

        let reason =
            |kind: &str, name: &str, line: usize, col: usize, detail: String| HydrationReason {
                kind: kind.into(),
                name: name.into(),
                file: rel.to_string(),
                line,
                col,
                detail,
            };
        let mut reasons = Vec::new();
        let mut jsx = Vec::new();
        walk(&doc, &mut |n| {
            let (line, col) = pos_of(n);
            match s(&n["kind"]) {
                "CallExpr" => {
                    let callee = &n["callee"];
                    let name = match s(&callee["kind"]) {
                        "Identifier" => s(&callee["name"]),
                        "MemberExpr" => s(&callee["property"]["name"]),
                        _ => "",
                    };
                    if HOOK_NAMES.contains(&name) {
                        reasons.push(reason("hook", name, line, col, String::new()));
                    }
                }
                "JSXOpening" => {
                    let tag = s(&n["name"]);
                    let first = tag.bytes().next();
                    let lower = first.is_some_and(|b| b.is_ascii_lowercase()) && !tag.contains('.');
                    let mut directive = String::new();
                    for a in n["attributes"].as_array().into_iter().flatten() {
                        let name = s(&a["name"]);
                        let (mut al, mut ac) = pos_of(a);
                        if al == 0 {
                            (al, ac) = (line, col);
                        }
                        let b = name.as_bytes();
                        if name.starts_with("client:") {
                            directive = name.to_string();
                            reasons.push(reason(
                                "island-directive",
                                name,
                                al,
                                ac,
                                format!("on <{tag}>"),
                            ));
                        } else if lower
                            && b.len() > 2
                            && name.starts_with("on")
                            && b[2].is_ascii_uppercase()
                        {
                            reasons.push(reason(
                                "event-handler",
                                name,
                                al,
                                ac,
                                format!("on <{tag}>"),
                            ));
                        }
                    }
                    if first.is_some_and(|b| b.is_ascii_uppercase()) || tag.contains('.') {
                        jsx.push(JsxUse {
                            tag: tag.to_string(),
                            directive,
                        });
                    }
                }
                "Identifier" => {
                    let name = s(&n["name"]);
                    if BROWSER_GLOBALS.contains(&name) {
                        reasons.push(reason("browser-api", name, line, col, String::new()));
                    }
                }
                _ => {}
            }
        });
        // Go sorts by line only, after a walk in map order; column order
        // makes ties deterministic.
        reasons.sort_by_key(|r| (r.line, r.col));
        mi.reasons = reasons;
        mi.jsx = jsx;
        mi
    }

    /// The _layout files that wrap a page source, outermost first.
    pub(super) fn layout_chain(&self, page_rel: &str) -> Vec<String> {
        let Ok(cfg) = self.config() else {
            return Vec::new();
        };
        let pages_rel = self.rel_to_root(Path::new(&cfg.pages_dir));
        if pages_rel.is_empty() || !page_rel.starts_with(&format!("{pages_rel}/")) {
            return Vec::new();
        }
        let mut out = Vec::new();
        let check = |d: &str, out: &mut Vec<String>| {
            for ext in [".tsx", ".jsx", ".ts", ".js"] {
                let cand = krate_config::paths::join2(d, &format!("_layout{ext}"));
                if let Ok((abs, _)) = self.resolve_project_path(&cand)
                    && abs.exists()
                {
                    out.push(cand);
                    return;
                }
            }
        };
        let mut dir = pages_rel.clone();
        check(&dir, &mut out);
        let inner = &page_rel[pages_rel.len() + 1..];
        for seg in krate_config::paths::dir(inner).split('/') {
            if seg == "." || seg.is_empty() {
                continue;
            }
            dir = krate_config::paths::join2(&dir, seg);
            check(&dir, &mut out);
        }
        out
    }

    /// The project modules reachable from entries by static imports, with
    /// the shortest import chain to each.
    pub(super) fn build_module_graph(&self, entries: &[String]) -> ModuleGraph {
        let mut g = ModuleGraph {
            entry: entries.last().cloned().unwrap_or_default(),
            ..Default::default()
        };
        let mut queue = std::collections::VecDeque::new();
        for e in entries {
            if g.modules.contains_key(e) {
                continue;
            }
            let Ok(mi) = self.analyze_module(e) else {
                continue;
            };
            g.modules.insert(e.clone(), mi);
            g.order.push(e.clone());
            g.parent.insert(e.clone(), String::new());
            queue.push_back(e.clone());
        }
        while let Some(cur) = queue.pop_front() {
            let imports = g.modules[&cur].imports.clone();
            for imp in imports {
                match imp.kind.as_str() {
                    "package" => g
                        .packages
                        .entry(package_name(&imp.spec))
                        .or_default()
                        .push(cur.clone()),
                    "local" => {
                        if g.modules.contains_key(&imp.resolved) {
                            continue;
                        }
                        if g.modules.len() >= MAX_GRAPH_MODULES {
                            g.truncated = true;
                            continue;
                        }
                        let Ok(mi) = self.analyze_module(&imp.resolved) else {
                            continue;
                        };
                        g.modules.insert(imp.resolved.clone(), mi);
                        g.parent.insert(imp.resolved.clone(), cur.clone());
                        g.order.push(imp.resolved.clone());
                        queue.push_back(imp.resolved);
                    }
                    _ => {}
                }
            }
        }
        for v in g.packages.values_mut() {
            v.sort();
            v.dedup();
        }
        g
    }
}

#[derive(Default)]
pub(super) struct ModuleGraph {
    pub entry: String,
    pub modules: HashMap<String, Rc<ModuleInfo>>,
    pub parent: HashMap<String, String>,
    pub order: Vec<String>,
    pub packages: BTreeMap<String, Vec<String>>,
    pub truncated: bool,
}

impl ModuleGraph {
    /// The import chain from an entry to module, entry first.
    pub fn chain(&self, module: &str) -> Vec<String> {
        let mut rev = Vec::new();
        let mut seen = BTreeSet::new();
        let mut cur = module.to_string();
        while !cur.is_empty() && seen.insert(cur.clone()) {
            rev.push(cur.clone());
            cur = self.parent.get(&cur).cloned().unwrap_or_default();
        }
        rev.reverse();
        rev
    }
}
