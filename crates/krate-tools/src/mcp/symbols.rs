//! The workspace symbol index behind find_references and
//! workspace_symbols (Go's symbols.go and workspace.go). Files are parsed
//! once and re-read only when their size or mtime changes; occurrences come
//! from Go's walk over the kind-tagged AST document.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};

use super::analysis::{module_doc, pos_of};
use super::policy::glob_match;
use super::service::Service;
use super::tools::{
    ToolResult, arg_bool, arg_int, arg_str, decode_cursor, encode_cursor, error, go_map,
    json_result, require_str,
};

#[derive(Clone, Debug, Default)]
pub(super) struct Occurrence {
    pub name: String,
    /// definition, reference, import or export.
    pub kind: String,
    pub symbol_kind: String,
    pub root: String,
    pub path: String,
    pub line: usize,
    pub col: usize,
    pub source: String,
    pub exported: bool,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub(super) struct IndexStats {
    roots: usize,
    files: usize,
    parsed: usize,
    reused: usize,
    removed: usize,
    #[serde(rename = "parseErrors")]
    parse_errs: usize,
}

struct FileIndex {
    mtime: Option<std::time::SystemTime>,
    size: u64,
    occ: Vec<Occurrence>,
}

#[derive(Default)]
pub(super) struct SymbolIndex {
    files: BTreeMap<(String, String), FileIndex>,
    stats: IndexStats,
}

const IGNORE_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "dist",
    "build",
    "out",
    ".next",
    ".cache",
    "coverage",
    ".krate",
];

fn symbol_file_kind(rel: &str) -> bool {
    let low = rel.to_ascii_lowercase();
    !low.ends_with(".d.ts")
        && matches!(
            krate_config::paths::ext(&low),
            ".ts" | ".tsx" | ".js" | ".jsx"
        )
}

fn path_label(root: &str, rel: &str) -> String {
    if root.is_empty() {
        rel.to_string()
    } else {
        format!("{root}:{rel}")
    }
}

/// Lines of a file as Go's splitSearchLines makes them.
fn split_search_lines(s: &str) -> Vec<String> {
    let s = s.replace("\r\n", "\n");
    let s = s.strip_suffix('\n').unwrap_or(&s);
    if s.is_empty() {
        return Vec::new();
    }
    s.split('\n').map(str::to_string).collect()
}

fn walk_files(dir: &Path, root: &Path, out: &mut Vec<(String, std::path::PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if !IGNORE_DIRS.contains(&e.file_name().to_string_lossy().as_ref()) {
                walk_files(&p, root, out);
            }
            continue;
        }
        let Ok(rel) = p.strip_prefix(root) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if symbol_file_kind(&rel) {
            out.push((rel, p));
        }
    }
}

/// The occurrences of one file: Go's symbolCollector over its document.
fn parse_symbol_file(root: &str, rel: &str, src: &str) -> Result<Vec<Occurrence>, String> {
    let blanked = krate_jseval::tiers::blank_tier_decorators(Path::new(rel), src);
    let doc = module_doc(rel, &blanked)?;
    let mut c = Collector {
        root,
        rel,
        occ: Vec::new(),
        exported: HashSet::new(),
    };
    c.walk(&doc, None, "");
    for o in &mut c.occ {
        if o.kind == "definition" && c.exported.contains(&o.name) {
            o.exported = true;
        }
    }
    Ok(c.occ)
}

struct Collector<'a> {
    root: &'a str,
    rel: &'a str,
    occ: Vec<Occurrence>,
    exported: HashSet<String>,
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

impl Collector<'_> {
    fn push(
        &mut self,
        name: &str,
        kind: &str,
        symbol_kind: &str,
        (line, col): (usize, usize),
        source: &str,
    ) {
        self.occ.push(Occurrence {
            name: name.to_string(),
            kind: kind.into(),
            symbol_kind: symbol_kind.into(),
            root: self.root.into(),
            path: self.rel.into(),
            line,
            col,
            source: source.into(),
            exported: false,
        });
    }

    fn add(&mut self, name: &str, symbol_kind: &str, pos: (usize, usize)) {
        if !name.is_empty() && pos.0 > 0 && pos.1 > 0 {
            self.push(name, "definition", symbol_kind, pos, "");
        }
    }

    fn reference(&mut self, name: &str, pos: (usize, usize)) {
        if !name.is_empty() && pos.0 > 0 && pos.1 > 0 {
            self.push(name, "reference", "", pos, "");
        }
    }

    fn walk(&mut self, node: &Value, parent: Option<&Value>, field: &str) {
        match node {
            Value::Array(items) => items.iter().for_each(|i| self.walk(i, parent, field)),
            Value::Object(m) => {
                let pos = pos_of(node);
                match s(&node["kind"]) {
                    "ImportStmt" => {
                        let source = s(&node["source"]);
                        let mut specs = Vec::new();
                        if !s(&node["default"]).is_empty() {
                            specs.push(s(&node["default"]));
                        }
                        if !s(&node["namespace"]).is_empty() {
                            specs.push(s(&node["namespace"]));
                        }
                        for n in node["named"].as_array().into_iter().flatten() {
                            if !s(&n["local"]).is_empty() {
                                specs.push(s(&n["local"]));
                            }
                        }
                        for local in specs {
                            self.push(local, "import", "", pos, source);
                        }
                    }
                    "ExportStmt" => {
                        // Go reads lowercase keys from NamedExport pairs,
                        // whose keys are capitalised, so only `local` counts.
                        if !s(&node["local"]).is_empty() {
                            self.exported.insert(s(&node["local"]).to_string());
                        }
                        let source = s(&node["reexportSource"]);
                        for n in node["reexportNamed"].as_array().into_iter().flatten() {
                            let mut name = s(&n["remote"]);
                            if name.is_empty() {
                                name = s(&n["local"]);
                            }
                            if !name.is_empty() {
                                self.push(name, "export", "", pos, source);
                            }
                        }
                        let ns = s(&node["namespace"]);
                        if !ns.is_empty() {
                            self.push(ns, "export", "", pos, source);
                        }
                    }
                    "VarStmt" => {
                        for d in node["decls"].as_array().into_iter().flatten() {
                            let name = s(&d["name"]);
                            if !name.is_empty() && name != "{...}" {
                                let kind = match s(&d["init"]["kind"]) {
                                    "ArrowFn" if d["init"]["function"].as_bool() == Some(true) => {
                                        "function"
                                    }
                                    "ClassExpr" => "class",
                                    _ => "variable",
                                };
                                self.add(name, kind, pos);
                            }
                            for n in d["names"].as_array().into_iter().flatten() {
                                self.add(s(n), "variable", pos);
                            }
                        }
                    }
                    "FnDecl" | "ArrowFn" => self.add(s(&node["name"]), "function", pos),
                    "ClassDecl" => self.add(s(&node["name"]), "class", pos),
                    "Identifier" => {
                        let member_prop = field == "property"
                            && parent.is_some_and(|p| {
                                p["kind"] == "MemberExpr" && p["computed"].as_bool() != Some(true)
                            });
                        if !member_prop {
                            self.reference(s(&node["name"]), pos);
                        }
                    }
                    "JSXElement" => {
                        let name = s(&node["opening"]["name"]);
                        let head = name.split(['.', ':']).next().unwrap_or("");
                        if head.starts_with(|c: char| c.is_ascii_uppercase()) {
                            self.reference(head, pos);
                        }
                    }
                    _ => {}
                }
                for (key, child) in m {
                    if key != "position" {
                        self.walk(child, Some(node), key);
                    }
                }
            }
            _ => {}
        }
    }
}

impl SymbolIndex {
    /// Re-stats every root and reparses only changed files.
    fn refresh(&mut self, roots: &[(String, std::path::PathBuf)]) {
        let mut stats = IndexStats {
            roots: roots.len(),
            ..Default::default()
        };
        let mut seen = HashSet::new();
        for (name, path) in roots {
            let mut files = Vec::new();
            walk_files(path, path, &mut files);
            for (rel, abs) in files {
                let Ok(meta) = std::fs::metadata(&abs) else {
                    continue;
                };
                let key = (name.clone(), rel.clone());
                seen.insert(key.clone());
                let mtime = meta.modified().ok();
                if let Some(f) = self.files.get(&key)
                    && f.mtime == mtime
                    && f.size == meta.len()
                {
                    stats.reused += 1;
                    continue;
                }
                let Ok(data) = std::fs::read(&abs) else {
                    continue;
                };
                let occ = match parse_symbol_file(name, &rel, &String::from_utf8_lossy(&data)) {
                    Ok(o) => {
                        stats.parsed += 1;
                        o
                    }
                    Err(_) => {
                        stats.parse_errs += 1;
                        Vec::new()
                    }
                };
                self.files.insert(
                    key,
                    FileIndex {
                        mtime,
                        size: meta.len(),
                        occ,
                    },
                );
            }
        }
        let before = self.files.len();
        self.files.retain(|k, _| seen.contains(k));
        stats.removed = before - self.files.len();
        stats.files = self.files.len();
        self.stats = stats;
    }

    /// All occurrences, sorted by root, path, line and column.
    fn snapshot(&self) -> (Vec<Occurrence>, IndexStats) {
        let mut out: Vec<Occurrence> = self
            .files
            .values()
            .flat_map(|f| f.occ.iter().cloned())
            .collect();
        out.sort_by(|a, b| {
            (&a.root, &a.path, a.line, a.col).cmp(&(&b.root, &b.path, b.line, b.col))
        });
        (out, self.stats)
    }
}

#[derive(Serialize)]
struct SymbolMatch {
    path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    root: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    kind: String,
    #[serde(rename = "importedFrom", skip_serializing_if = "String::is_empty")]
    imported_from: String,
    line: usize,
    col: usize,
    text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    context: Vec<String>,
}

#[derive(Serialize)]
struct SymbolView {
    name: String,
    kind: String,
    path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    root: String,
    line: usize,
    col: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    exported: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    text: String,
}

impl Service {
    fn index_roots(&self) -> Vec<(String, std::path::PathBuf)> {
        self.roots
            .iter()
            .map(|r| (r.name.clone(), r.path.clone()))
            .collect()
    }

    fn refreshed_symbols(&self) -> (Vec<Occurrence>, IndexStats) {
        let mut idx = self.symbols.borrow_mut();
        idx.refresh(&self.index_roots());
        idx.snapshot()
    }

    fn workspace_path(&self, root: &str) -> std::path::PathBuf {
        self.roots
            .iter()
            .find(|r| r.name == root)
            .map_or_else(|| self.root.clone(), |r| r.path.clone())
    }

    fn symbol_match(&self, occ: &Occurrence, context: i64) -> SymbolMatch {
        let mut m = SymbolMatch {
            path: path_label(&occ.root, &occ.path),
            root: occ.root.clone(),
            kind: occ.kind.clone(),
            imported_from: occ.source.clone(),
            line: occ.line,
            col: occ.col,
            text: String::new(),
            context: Vec::new(),
        };
        let abs = self.workspace_path(&occ.root).join(&occ.path);
        let Ok(data) = std::fs::read(&abs) else {
            return m;
        };
        let lines = split_search_lines(&String::from_utf8_lossy(&data));
        if occ.line > 0 && occ.line <= lines.len() {
            m.text = lines[occ.line - 1].clone();
            let start = (occ.line as i64 - 1 - context).max(0) as usize;
            let end = ((occ.line as i64 + context) as usize).min(lines.len());
            m.context = lines[start..end].to_vec();
        }
        m
    }

    pub(super) fn find_references(&self, a: &Value) -> ToolResult {
        let symbol = match require_str(a, "symbol") {
            Ok(s) => s,
            Err(r) => return r,
        };
        let root = arg_str(a, "root");
        let glob = arg_str(a, "glob");
        let include_def = arg_bool(a, "includeDefinition", true);
        let limit = arg_int(a, "limit", 100).max(0) as usize;
        let context = arg_int(a, "context", 1);
        let (occs, stats) = self.refreshed_symbols();
        let keep = |o: &Occurrence| {
            o.name == symbol
                && (root.is_empty() || o.root == root)
                && (glob.is_empty() || glob_match(&glob, &o.path))
        };
        let mut hits = Vec::new();
        let mut truncated = false;
        for o in occs.iter().filter(|o| keep(o)) {
            if !include_def && o.kind == "definition" {
                continue;
            }
            if hits.len() >= limit {
                truncated = true;
                break;
            }
            hits.push(self.symbol_match(o, context));
        }
        let defs: Vec<SymbolMatch> = occs
            .iter()
            .filter(|o| o.kind == "definition" && keep(o))
            .map(|o| self.symbol_match(o, 0))
            .collect();
        json_result(go_map(vec![
            ("symbol", json!(symbol)),
            ("count", json!(hits.len())),
            ("references", super::pagetools::nil_vec(&hits)),
            ("definitions", json!(defs)),
            ("truncated", json!(truncated)),
            ("index", json!(stats)),
        ]))
    }

    pub(super) fn workspace_symbols(&self, a: &Value) -> ToolResult {
        self.report_progress(0.0, 1.0, "indexing workspace");
        let (occs, stats) = self.refreshed_symbols();
        let query = arg_str(a, "query").trim().to_string();
        let kind = arg_str(a, "kind").trim().to_ascii_lowercase();
        let root = arg_str(a, "root");
        let glob = arg_str(a, "glob");
        let offset = match decode_cursor(&arg_str(a, "cursor")) {
            Ok(o) => o,
            Err(e) => return error(e),
        };
        let mut limit = arg_int(a, "limit", 200);
        if limit <= 0 {
            limit = 200;
        }
        let limit = limit.min(1000) as usize;
        let q = query.to_lowercase();
        let mut symbols: Vec<&Occurrence> = occs
            .iter()
            .filter(|o| {
                o.kind == "definition"
                    && (kind.is_empty() || o.symbol_kind.eq_ignore_ascii_case(&kind))
                    && (root.is_empty() || o.root == root)
                    && (glob.is_empty() || glob_match(&glob, &o.path))
                    && (q.is_empty() || o.name.to_lowercase().contains(&q))
            })
            .collect();
        let rank = |name: &str| {
            let n = name.to_lowercase();
            if n == q {
                0
            } else if n.starts_with(&q) {
                1
            } else {
                2
            }
        };
        symbols.sort_by(|a, b| {
            let r = if q.is_empty() {
                std::cmp::Ordering::Equal
            } else {
                rank(&a.name).cmp(&rank(&b.name))
            };
            r.then_with(|| a.name.cmp(&b.name))
                .then_with(|| path_label(&a.root, &a.path).cmp(&path_label(&b.root, &b.path)))
                .then_with(|| a.line.cmp(&b.line))
        });
        let total = symbols.len();
        let offset = offset.min(total);
        let end = (offset + limit).min(total);
        let page: Vec<SymbolView> = symbols[offset..end]
            .iter()
            .map(|o| SymbolView {
                name: o.name.clone(),
                kind: o.symbol_kind.clone(),
                path: path_label(&o.root, &o.path),
                root: o.root.clone(),
                line: o.line,
                col: o.col,
                exported: o.exported,
                text: self.symbol_match(o, 0).text,
            })
            .collect();
        let roots: Vec<Value> = self
            .roots
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let mut v = serde_json::Map::new();
                if !r.name.is_empty() {
                    v.insert("name".into(), json!(r.name));
                }
                v.insert("path".into(), json!(r.path.to_string_lossy()));
                if i == 0 {
                    v.insert("primary".into(), json!(true));
                }
                Value::Object(v)
            })
            .collect();
        self.report_progress(1.0, 1.0, "workspace index ready");
        json_result(go_map(vec![
            ("count", json!(page.len())),
            ("symbols", json!(page)),
            ("total", json!(total)),
            ("truncated", json!(end < total)),
            (
                "nextCursor",
                json!(if end < total {
                    encode_cursor(end)
                } else {
                    String::new()
                }),
            ),
            ("roots", json!(roots)),
            ("index", json!(stats)),
        ]))
    }
}
