//! The tool implementations. Results keep Go's shapes: a map result has
//! its keys sorted (Go's encoding of maps), a struct result its fields in
//! declaration order; JSON results are pretty-printed text plus the same
//! value as structuredContent.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value, json};

use super::policy::{Policy, glob_match};
use super::{INVALID_PARAMS, RpcError};
use crate::jsxedit;

/// Tools callable though Go hides them from the default listing.
pub const HIDDEN: &[&str] = &["jsx_inspect", "jsx_edit", "list_components"];

/// The tools krate-rs answers; the rest return a tool error naming them.
pub const PORTED: &[&str] = &[
    "list_files",
    "read_file",
    "read_files",
    "search_project",
    "explain_diagnostic",
    "apply_safe_fixes",
    "check",
    "jsx_inspect",
    "jsx_edit",
    "undo",
];

const LIST_IGNORE: &[&str] = &[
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
const MAX_LIST_FILES: usize = 2000;
const DEFAULT_SEARCH_LIMIT: i64 = 50;
const MAX_SEARCH_LIMIT: i64 = 500;
const MAX_SEARCH_FILE_BYTES: u64 = 1 << 20;
const MAX_READ_BYTES: usize = 512 * 1024;

/// A tool's result.
pub struct ToolResult {
    pub content: Vec<Value>,
    pub structured: Option<Value>,
    pub is_error: bool,
}

impl ToolResult {
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("content".into(), Value::Array(self.content.clone()));
        m.insert("isError".into(), self.is_error.into());
        if let Some(s) = &self.structured {
            let s = if s.is_object() {
                s.clone()
            } else {
                json!({ "result": s })
            };
            m.insert("structuredContent".into(), s);
        }
        Value::Object(m)
    }
}

fn text(t: impl Into<String>) -> ToolResult {
    ToolResult {
        content: vec![json!({"type": "text", "text": t.into()})],
        structured: None,
        is_error: false,
    }
}

fn error(t: impl Into<String>) -> ToolResult {
    ToolResult {
        is_error: true,
        ..text(t)
    }
}

/// Pretty JSON text and the value as structured content.
fn json_result(v: Value) -> ToolResult {
    let t = serde_json::to_string_pretty(&v).unwrap_or_default();
    ToolResult {
        content: vec![json!({"type": "text", "text": t})],
        structured: Some(v),
        is_error: false,
    }
}

/// A map with its keys sorted, as Go encodes map[string]any.
fn go_map(entries: Vec<(&str, Value)>) -> Value {
    let mut e = entries;
    e.sort_by(|a, b| a.0.cmp(b.0));
    Value::Object(e.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn arg_str(a: &Value, k: &str) -> String {
    a.get(k).and_then(|v| v.as_str()).unwrap_or("").to_owned()
}

fn arg_bool(a: &Value, k: &str, d: bool) -> bool {
    a.get(k).and_then(|v| v.as_bool()).unwrap_or(d)
}

fn arg_int(a: &Value, k: &str, d: i64) -> i64 {
    match a.get(k) {
        Some(Value::Number(n)) => n.as_f64().map_or(d, |f| f as i64),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(d),
        _ => d,
    }
}

fn arg_list(a: &Value, k: &str) -> Vec<String> {
    match a.get(k) {
        Some(Value::Array(v)) => v
            .iter()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect(),
        Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

fn encode_cursor(offset: usize) -> String {
    if offset == 0 {
        return String::new();
    }
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(offset.to_string())
}

fn decode_cursor(c: &str) -> Result<usize, String> {
    if c.is_empty() {
        return Ok(0);
    }
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(c)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or_else(|| "invalid cursor".to_owned())
}

fn is_binary(data: &[u8]) -> bool {
    if data.is_empty() {
        return false;
    }
    let probe = &data[..data.len().min(8192)];
    probe.contains(&0) || std::str::from_utf8(probe).is_err()
}

fn language_for(p: &str) -> &'static str {
    let ext = p.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "ts" => "typescript",
        "tsx" => "tsx",
        "js" => "javascript",
        "jsx" => "jsx",
        "css" => "css",
        "json" => "json",
        "md" => "markdown",
        "mdx" => "mdx",
        "html" => "html",
        "yaml" | "yml" => "yaml",
        "go" => "go",
        "svg" => "svg",
        _ => "text",
    }
}

fn sha256_hex(s: &str) -> String {
    use sha2::Digest as _;
    let d = sha2::Sha256::digest(s.as_bytes());
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// The line-oriented unified diff Go's tools show.
pub fn unified_diff(path: &str, old: &str, new: &str) -> String {
    if old == new {
        return "(no changes)\n".into();
    }
    let split = |s: &str| -> Vec<String> {
        if s.is_empty() {
            return Vec::new();
        }
        let s = s.replace("\r\n", "\n");
        let s = s.strip_suffix('\n').unwrap_or(&s);
        s.split('\n').map(str::to_owned).collect()
    };
    let (o, n) = (split(old), split(new));
    let mut prefix = 0;
    while prefix < o.len() && prefix < n.len() && o[prefix] == n[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < o.len() - prefix
        && suffix < n.len() - prefix
        && o[o.len() - 1 - suffix] == n[n.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let oh = &o[prefix..o.len() - suffix];
    let nh = &n[prefix..n.len() - suffix];
    let mut b = if old.is_empty() {
        format!("--- /dev/null\n+++ {path}\n")
    } else {
        format!("--- a/{path}\n+++ b/{path}\n")
    };
    b.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        prefix + 1,
        oh.len(),
        prefix + 1,
        nh.len()
    ));
    for l in oh {
        b.push_str(&format!("-{l}\n"));
    }
    for l in nh {
        b.push_str(&format!("+{l}\n"));
    }
    b
}

/// Files staged for one write: their old and new text.
struct Transaction {
    files: Vec<(String, String, String, bool)>,
}

impl Transaction {
    fn diff(&self) -> String {
        self.files
            .iter()
            .map(|(rel, old, new, _)| unified_diff(rel, old, new))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The tool service of one project.
pub struct Service {
    root: PathBuf,
    policy: Policy,
}

impl Service {
    pub fn new(root: PathBuf) -> Service {
        Service {
            policy: Policy::load(&root),
            root,
        }
    }

    pub fn call(&mut self, name: &str, args: &Value) -> ToolResult {
        match name {
            "list_files" => self.list_files(args),
            "read_file" => self.read_file(args),
            "read_files" => self.read_files(args),
            "search_project" => self.search_project(args),
            "explain_diagnostic" => explain_diagnostic(args),
            "apply_safe_fixes" => self.apply_safe_fixes(args),
            "check" => self.check(args),
            "jsx_inspect" => self.jsx_inspect(args),
            "jsx_edit" => self.jsx_edit(args),
            "undo" => self.undo(),
            other => error(format!(
                "{other} is not implemented by krate-rs yet (ported tools: {})",
                PORTED.join(", ")
            )),
        }
    }

    pub fn read_resource(&self, params: &Value) -> Result<Value, RpcError> {
        let uri = arg_str(params, "uri");
        Err(RpcError::new(
            INVALID_PARAMS,
            format!("resource {uri} is not served by krate-rs yet"),
        ))
    }

    /// A project-relative path resolved inside the root.
    fn resolve(&self, p: &str) -> Result<(PathBuf, String), String> {
        let rel = crate::paths::clean_slash(p.trim_start_matches("./"));
        if rel.starts_with("..") || Path::new(&rel).is_absolute() {
            return Err(format!("path {p:?} is outside the project"));
        }
        let rel = if rel == "." { String::new() } else { rel };
        Ok((self.root.join(&rel), rel))
    }

    fn walk(&self, base: &Path, recursive: bool, out: &mut Vec<String>) -> bool {
        let Ok(rd) = std::fs::read_dir(base) else {
            return false;
        };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
            if is_dir {
                if LIST_IGNORE.contains(&e.file_name().to_string_lossy().as_ref()) || !recursive {
                    continue;
                }
                if self.walk(&p, recursive, out) {
                    return true;
                }
            } else {
                if out.len() >= MAX_LIST_FILES {
                    return true;
                }
                out.push(crate::paths::rel_slash(&self.root, &p));
            }
        }
        false
    }

    fn list_files(&self, a: &Value) -> ToolResult {
        let dir = arg_str(a, "dir");
        let glob = arg_str(a, "glob");
        let recursive = arg_bool(a, "recursive", true);
        let include_denied = arg_bool(a, "includeDenied", false);
        let offset = match decode_cursor(&arg_str(a, "cursor")) {
            Ok(o) => o,
            Err(e) => return error(e),
        };
        let mut limit = arg_int(a, "limit", 500);
        if limit <= 0 {
            limit = 500;
        }
        let limit = (limit as usize).min(MAX_LIST_FILES);
        let base = if dir.is_empty() {
            self.root.clone()
        } else {
            match self.resolve(&dir) {
                Ok((abs, _)) => abs,
                Err(e) => return error(e),
            }
        };
        let mut all = Vec::new();
        let truncated = self.walk(&base, recursive, &mut all);
        let mut files: Vec<String> = all
            .into_iter()
            .filter(|rel| include_denied || !self.policy.denied(rel))
            .filter(|rel| glob.is_empty() || glob_match(&glob, rel))
            .collect();
        files.sort();
        let total = files.len();
        let offset = offset.min(total);
        let end = (offset + limit).min(total);
        let page = files[offset..end].to_vec();
        json_result(go_map(vec![
            ("files", json!(page)),
            ("count", json!(page.len())),
            ("total", json!(total)),
            ("truncated", json!(truncated || end < total)),
            (
                "nextCursor",
                json!(if end < total {
                    encode_cursor(end)
                } else {
                    String::new()
                }),
            ),
        ]))
    }

    fn read_file(&self, a: &Value) -> ToolResult {
        let target = arg_str(a, "path");
        if target.is_empty() {
            return error("provide path (project-relative)");
        }
        let (abs, rel) = match self.resolve(&target) {
            Ok(r) => r,
            Err(e) => return error(e),
        };
        if self.policy.denied(&rel) {
            return error(format!(
                "refusing to read {rel}: it {}",
                self.policy.denied_reason(&rel)
            ));
        }
        let data = match std::fs::read(&abs) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return error(format!("file not found: {rel}"));
            }
            Err(e) => return error(format!("reading {rel}: {e}")),
        };
        if is_binary(&data) {
            return json_result(go_map(vec![
                ("path", json!(rel)),
                ("root", json!("")),
                ("binary", json!(true)),
                ("bytes", json!(data.len())),
                ("message", json!("binary file; content not returned")),
            ]));
        }
        let mut content = String::from_utf8_lossy(&data).into_owned();
        let truncated = content.len() > MAX_READ_BYTES;
        if truncated {
            let mut cut = MAX_READ_BYTES;
            while !content.is_char_boundary(cut) {
                cut -= 1;
            }
            content.truncate(cut);
        }
        json_result(go_map(vec![
            ("path", json!(rel)),
            ("root", json!("")),
            ("language", json!(language_for(&rel))),
            ("bytes", json!(data.len())),
            ("truncated", json!(truncated)),
            ("content", json!(content)),
        ]))
    }

    fn read_files(&self, a: &Value) -> ToolResult {
        #[derive(Serialize)]
        struct FileView {
            path: String,
            #[serde(skip_serializing_if = "String::is_empty")]
            root: String,
            #[serde(skip_serializing_if = "String::is_empty")]
            language: String,
            #[serde(skip_serializing_if = "is_zero")]
            bytes: usize,
            #[serde(skip_serializing_if = "std::ops::Not::not")]
            truncated: bool,
            #[serde(skip_serializing_if = "String::is_empty")]
            content: String,
            #[serde(skip_serializing_if = "String::is_empty")]
            error: String,
        }
        fn is_zero(n: &usize) -> bool {
            *n == 0
        }
        let mut paths = arg_list(a, "paths");
        let one = arg_str(a, "path");
        if !one.is_empty() {
            paths.insert(0, one);
        }
        if paths.is_empty() {
            return error("provide path or paths");
        }
        let mut files = Vec::new();
        for p in paths {
            let mut v = FileView {
                path: p.clone(),
                root: String::new(),
                language: String::new(),
                bytes: 0,
                truncated: false,
                content: String::new(),
                error: String::new(),
            };
            match self.resolve(&p) {
                Err(e) => v.error = e,
                Ok((abs, rel)) => {
                    v.path.clone_from(&rel);
                    if self.policy.denied(&rel) {
                        v.error =
                            format!("refusing to read: it {}", self.policy.denied_reason(&rel));
                    } else {
                        match std::fs::read(&abs) {
                            Err(_) => v.error = "file not found".into(),
                            Ok(d) if is_binary(&d) => {
                                v.bytes = d.len();
                                v.error = "binary file; content not returned".into();
                            }
                            Ok(d) => {
                                v.language = language_for(&rel).into();
                                v.bytes = d.len();
                                let mut c = String::from_utf8_lossy(&d).into_owned();
                                if c.len() > MAX_READ_BYTES {
                                    let mut cut = MAX_READ_BYTES;
                                    while !c.is_char_boundary(cut) {
                                        cut -= 1;
                                    }
                                    c.truncate(cut);
                                    v.truncated = true;
                                }
                                v.content = c;
                            }
                        }
                    }
                }
            }
            files.push(serde_json::to_value(v).unwrap_or_default());
        }
        json_result(go_map(vec![
            ("count", json!(files.len())),
            ("files", Value::Array(files)),
        ]))
    }

    fn search_project(&self, a: &Value) -> ToolResult {
        let query = arg_str(a, "query");
        if query.is_empty() {
            return error("provide query");
        }
        let offset = match decode_cursor(&arg_str(a, "cursor")) {
            Ok(o) => o,
            Err(e) => return error(e),
        };
        let mut limit = arg_int(a, "limit", DEFAULT_SEARCH_LIMIT);
        if limit <= 0 {
            limit = DEFAULT_SEARCH_LIMIT;
        }
        let limit = limit.min(MAX_SEARCH_LIMIT) as usize;
        let context = arg_int(a, "context", 2).clamp(0, 10) as usize;
        let glob = arg_str(a, "glob");
        let mut pattern = if arg_bool(a, "regex", false) {
            query.clone()
        } else {
            regex::escape(&query)
        };
        if !arg_bool(a, "caseSensitive", false) {
            pattern = format!("(?i){pattern}");
        }
        let re = match regex::Regex::new(&pattern) {
            Ok(r) => r,
            Err(e) => return error(format!("invalid search pattern: {e}")),
        };
        let mut all = Vec::new();
        self.walk(&self.root, true, &mut all);
        #[derive(Serialize)]
        struct Match {
            path: String,
            line: usize,
            col: usize,
            text: String,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            context: Vec<String>,
        }
        let mut matches: Vec<Match> = Vec::new();
        let mut truncated = false;
        'files: for rel in all {
            if self.policy.denied(&rel) || !glob.is_empty() && !glob_match(&glob, &rel) {
                continue;
            }
            let p = self.root.join(&rel);
            if std::fs::metadata(&p).map_or(true, |m| m.len() > MAX_SEARCH_FILE_BYTES) {
                continue;
            }
            let Ok(data) = std::fs::read(&p) else {
                continue;
            };
            if is_binary(&data) {
                continue;
            }
            let Ok(s) = std::str::from_utf8(&data) else {
                continue;
            };
            let lines: Vec<&str> = s.split('\n').map(|l| l.trim_end_matches('\r')).collect();
            for (i, line) in lines.iter().enumerate() {
                for m in re.find_iter(line) {
                    if matches.len() >= offset + limit {
                        truncated = true;
                        break 'files;
                    }
                    let start = i.saturating_sub(context);
                    let end = (i + context + 1).min(lines.len());
                    matches.push(Match {
                        path: rel.clone(),
                        line: i + 1,
                        col: m.start() + 1,
                        text: (*line).to_owned(),
                        context: lines[start..end].iter().map(|l| (*l).to_owned()).collect(),
                    });
                }
            }
        }
        let page: Vec<Value> = matches
            .into_iter()
            .skip(offset)
            .map(|m| serde_json::to_value(m).unwrap_or_default())
            .collect();
        let next = if truncated {
            encode_cursor(offset + page.len())
        } else {
            String::new()
        };
        json_result(go_map(vec![
            ("query", json!(query)),
            ("count", json!(page.len())),
            ("matches", Value::Array(page)),
            ("truncated", json!(truncated)),
            ("nextCursor", json!(next)),
        ]))
    }

    fn apply_safe_fixes(&self, a: &Value) -> ToolResult {
        let codes = arg_list(a, "codes");
        let filters = arg_list(a, "paths");
        let plan = match crate::fix::plan_with_codes(&self.root, &codes) {
            Ok(p) => p,
            Err(e) => return error(format!("planning safe fixes: {e}")),
        };
        let apply = arg_bool(a, "apply", false);
        let mut skipped = plan.skipped.clone();
        let mut tx = Transaction { files: Vec::new() };
        let selected: Vec<&String> = plan
            .files
            .keys()
            .filter(|rel| {
                filters.is_empty()
                    || filters
                        .iter()
                        .any(|f| glob_match(f, rel) || rel.starts_with(f.as_str()))
            })
            .collect();
        for rel in &selected {
            if !self.policy.writable(rel) {
                skipped.push(crate::fix::Skipped {
                    file: (*rel).clone(),
                    reason: self.policy.denied_reason(rel),
                });
                continue;
            }
            let current = std::fs::read_to_string(self.root.join(rel)).unwrap_or_default();
            tx.files
                .push(((*rel).clone(), current, plan.files[*rel].clone(), true));
        }
        let changes: Vec<&crate::fix::Change> = plan
            .changes
            .iter()
            .filter(|c| selected.contains(&&c.file))
            .collect();
        if tx.files.is_empty() {
            if changes.is_empty() {
                return text("No safe fixes available.");
            }
            let mut b = String::from("No writable safe fixes available.");
            for s in &skipped {
                b.push_str(&format!("\n  {}: {}", s.file, s.reason));
            }
            return text(b);
        }
        let mut out = match self.finish(&tx, apply, "safe fixes") {
            Ok(t) => t,
            Err(e) => return error(e),
        };
        let mut b = String::new();
        if !changes.is_empty() {
            b.push_str("\nCodemods:\n");
            for c in &changes {
                b.push_str(&format!(
                    "  {} {}:{}:{} {:?} -> {:?}\n",
                    c.code, c.file, c.line, c.col, c.from, c.to
                ));
            }
        }
        if !skipped.is_empty() {
            b.push_str("\nSkipped files:\n");
            for s in &skipped {
                b.push_str(&format!("  {}: {}\n", s.file, s.reason));
            }
        }
        if !b.is_empty() {
            out.push_str(&b);
        }
        text(out)
    }

    /// The dry-run text, or writes the files and returns the applied text.
    fn finish(&self, tx: &Transaction, apply: bool, label: &str) -> Result<String, String> {
        let diff = tx.diff();
        if !apply {
            return Ok(format!("Dry run (apply: true to {label}).\n\n{diff}"));
        }
        self.commit(tx)?;
        Ok(format!(
            "Applied {label} ({} file(s)).\n\n{diff}",
            tx.files.len()
        ))
    }

    /// Writes a transaction, keeping a backup under
    /// `.krate/mcp/transactions/<id>` for undo.
    fn commit(&self, tx: &Transaction) -> Result<String, String> {
        let id = format!(
            "{:x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
        let dir = self.root.join(".krate/mcp/transactions").join(&id);
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("creating transaction directory: {e}"))?;
        let mut meta = Vec::new();
        for (rel, old, new, existed) in &tx.files {
            let abs = self.root.join(rel);
            let current = std::fs::read_to_string(&abs).unwrap_or_default();
            if *existed && current != *old {
                return Err(format!(
                    "{rel} changed since it was read; refresh and retry"
                ));
            }
            std::fs::write(dir.join(format!("backup-{}", sha256_hex(rel))), old)
                .map_err(|e| format!("backing up {rel}: {e}"))?;
            meta.push(json!({ "path": rel, "existed": *existed && abs.exists(), "sha256": sha256_hex(new) }));
        }
        for (rel, _, new, _) in &tx.files {
            let abs = self.root.join(rel);
            if let Some(d) = abs.parent() {
                std::fs::create_dir_all(d).map_err(|e| format!("writing {rel}: {e}"))?;
            }
            crate::fix::write_keeping_mode(&abs, new).map_err(|e| format!("writing {rel}: {e}"))?;
        }
        std::fs::write(
            dir.join("meta.json"),
            serde_json::to_string_pretty(&json!({ "id": id, "files": meta })).unwrap_or_default(),
        )
        .map_err(|e| format!("writing the transaction record: {e}"))?;
        Ok(id)
    }

    fn undo(&self) -> ToolResult {
        let base = self.root.join(".krate/mcp/transactions");
        let Ok(rd) = std::fs::read_dir(&base) else {
            return error("nothing to undo");
        };
        let mut ids: Vec<String> = rd
            .flatten()
            .filter(|e| e.path().join("meta.json").exists() && !e.path().join("undone").exists())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        ids.sort();
        let Some(id) = ids.pop() else {
            return error("nothing to undo");
        };
        let dir = base.join(&id);
        let meta: Value = std::fs::read_to_string(dir.join("meta.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        for f in meta["files"].as_array().into_iter().flatten() {
            let rel = f["path"].as_str().unwrap_or_default();
            let abs = self.root.join(rel);
            let now = std::fs::read_to_string(&abs).unwrap_or_default();
            if sha256_hex(&now) != f["sha256"].as_str().unwrap_or_default() {
                return error(format!("{rel} changed after the edit; undo refused"));
            }
            if f["existed"].as_bool() == Some(true) {
                let old = std::fs::read_to_string(dir.join(format!("backup-{}", sha256_hex(rel))))
                    .unwrap_or_default();
                if let Err(e) = crate::fix::write_keeping_mode(&abs, &old) {
                    return error(format!("restoring {rel}: {e}"));
                }
            } else {
                let _ = std::fs::remove_file(&abs);
            }
        }
        let _ = std::fs::write(dir.join("undone"), "");
        text(format!("Undid transaction {id}"))
    }

    fn check(&self, _a: &Value) -> ToolResult {
        let loaded =
            match krate_config::cli::load_command(&krate_config::cli::Invocation::from_process(
                vec!["check".into(), self.root.to_string_lossy().into_owned()],
            )) {
                Ok(l) => l,
                Err(e) => return error(format!("loading the config: {e}")),
            };
        let builder = krate_build::Builder::for_project(&self.root, loaded.config.clone());
        let report = match builder.build(&krate_build::BuildOptions {
            skip_checks: true,
            ..Default::default()
        }) {
            Ok(r) => r,
            Err(f) => {
                return error(format!(
                    "build failed:\n{}",
                    krate_diag::format_diagnostics(&f.diagnostics)
                ));
            }
        };
        let mut cfg = match krate_build::check::site::config(&loaded.config, &self.root, true) {
            Ok(c) => c,
            Err(e) => return error(e),
        };
        let mut pages = krate_build::check::site::pages(&builder.out_dir(), Some(&report));
        cfg.routes = krate_build::check::route_set(&pages);
        let findings = match krate_build::check::run(&cfg, &mut pages) {
            Ok(f) => f,
            Err(e) => return error(e),
        };
        let (errors, warnings) = krate_build::check::counts(&findings);
        json_result(go_map(vec![
            (
                "findings",
                serde_json::to_value(&findings).unwrap_or_default(),
            ),
            ("errors", json!(errors)),
            ("warnings", json!(warnings)),
            (
                "failing",
                json!(krate_build::check::failing(&findings, cfg.fail_on)),
            ),
        ]))
    }

    fn jsx_location(a: &Value) -> Result<(String, usize, usize), String> {
        let mut file = arg_str(a, "file");
        if file.is_empty() {
            file = arg_str(a, "path");
        }
        let (line, col) = (arg_int(a, "line", 0), arg_int(a, "col", 0));
        if file.is_empty() || line <= 0 || col <= 0 {
            return Err("provide file, line and col (1-based; the location of the opening tag's `<`, as data-krate-src gives it)".into());
        }
        Ok((file, line as usize, col as usize))
    }

    fn jsx_inspect(&self, a: &Value) -> ToolResult {
        let (file, line, col) = match Self::jsx_location(a) {
            Ok(x) => x,
            Err(e) => return error(e),
        };
        let (abs, rel) = match self.resolve(&file) {
            Ok(r) => r,
            Err(e) => return error(e),
        };
        if self.policy.denied(&rel) {
            return error(format!(
                "refusing to read {rel}: it {}",
                self.policy.denied_reason(&rel)
            ));
        }
        let src = match std::fs::read_to_string(&abs) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return error(format!("file not found: {rel}"));
            }
            Err(e) => return error(format!("reading {rel}: {e}")),
        };
        let f = match jsxedit::File::parse(&rel, &src) {
            Ok(f) => f,
            Err(e) => return error(e),
        };
        match jsxedit::inspect(&f, line, col) {
            Err(e) => error(e),
            Ok(inn) => {
                let mut v = serde_json::to_value(&inn).unwrap_or_default();
                if let Value::Object(m) = &mut v {
                    m.insert("sha256".into(), json!(sha256_hex(&src)));
                }
                json_result(v)
            }
        }
    }

    fn jsx_edit(&self, a: &Value) -> ToolResult {
        let (file, line, col) = match Self::jsx_location(a) {
            Ok(x) => x,
            Err(e) => return error(e),
        };
        let ops = match jsxedit::decode_ops(a.get("ops").unwrap_or(&Value::Null)) {
            Ok(o) => o,
            Err(e) => return error(e),
        };
        let apply = arg_bool(a, "apply", false);
        let expected = arg_str(a, "expectedSha256");
        let (abs, rel) = match self.resolve(&file) {
            Ok(r) => r,
            Err(e) => return error(e),
        };
        if !self.policy.writable(&rel) {
            return error(format!(
                "refusing to write {rel}: it {}",
                self.policy.denied_reason(&rel)
            ));
        }
        let src = match std::fs::read_to_string(&abs) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return error(format!("file not found: {rel}"));
            }
            Err(e) => return error(format!("reading {rel}: {e}")),
        };
        if !expected.is_empty() && sha256_hex(&src) != expected {
            return error(format!(
                "{rel} changed since it was read; refresh and retry"
            ));
        }
        let root = self.root.clone();
        let env = jsxedit::Env {
            exists: Some(std::sync::Arc::new(move |p: &str| root.join(p).exists())),
        };
        let res = match jsxedit::edit(&rel, &src, line, col, &ops, env) {
            Ok(r) => r,
            Err(e) => return error(e),
        };
        let mut tx = Transaction { files: Vec::new() };
        for p in &res.order {
            let old = if *p == rel {
                src.clone()
            } else {
                std::fs::read_to_string(self.root.join(p)).unwrap_or_default()
            };
            tx.files
                .push((p.clone(), old, res.files[p].clone(), *p == rel));
        }
        let diff = tx.diff();
        let mut out: Vec<(&str, Value)> = vec![
            ("applied", json!(false)),
            ("files", json!(res.order)),
            ("diff", json!(diff)),
        ];
        if !apply && arg_bool(a, "includeSources", false) {
            out.push(("sources", json!(res.files)));
        }
        if let Some(l) = res.loc {
            out.push(("loc", serde_json::to_value(l).unwrap_or_default()));
        }
        let mut t = format!("Dry run (apply: true to write).\n\n{diff}");
        if apply {
            let id = match self.commit(&tx) {
                Ok(id) => id,
                Err(e) => return error(e),
            };
            out[0].1 = json!(true);
            out.push(("transaction", json!(id)));
            t = format!(
                "Applied the JSX edit ({} file(s)); undo reverts it.\n\n{diff}",
                tx.files.len()
            );
        }
        if let Some(l) = res.loc {
            t.push_str(&format!(
                "\nThe element now starts at {rel}:{}:{}.",
                l.line, l.col
            ));
        }
        ToolResult {
            content: vec![json!({"type": "text", "text": t})],
            structured: Some(go_map(out)),
            is_error: false,
        }
    }
}

fn explain_diagnostic(a: &Value) -> ToolResult {
    let code = arg_str(a, "code").trim().to_uppercase();
    let query = arg_str(a, "query").trim().to_lowercase();
    if code.is_empty() && query.is_empty() {
        return error("provide code (e.g. KR7115) or query (words from the message)");
    }
    #[derive(Serialize)]
    struct View {
        code: String,
        title: String,
        explanation: String,
        #[serde(rename = "safeFix", skip_serializing_if = "String::is_empty")]
        safe_fix: String,
        docs: String,
    }
    let safe = |c: &str| match c {
        "KR5002" => "lowercase event handler names",
        "KR5005" => "ignored form default values",
        "KR5007" => "contentEditable onChange",
        "KR7125" => "tsconfig baseUrl/paths mismatch",
        _ => "",
    };
    let mk = |i: &krate_diag::CodeInfo| View {
        code: i.code.into(),
        title: i.title.into(),
        explanation: i.explanation.into(),
        safe_fix: match safe(i.code) {
            "" => String::new(),
            f => format!(
                "apply_safe_fixes with codes [\"{}\"] rewrites this ({f})",
                i.code
            ),
        },
        docs: format!(
            "krate://docs/reference/diagnostics (section {})",
            i.code.to_lowercase()
        ),
    };
    if !code.is_empty() {
        if let Some(info) = krate_diag::lookup(&code) {
            return json_result(go_map(vec![
                ("match", serde_json::to_value(mk(info)).unwrap_or_default()),
                (
                    "next",
                    json!(format!(
                        "run get_diagnostics (or get_errors on a running dev server) to see where {code} occurs, then fix the file:line it names"
                    )),
                ),
            ]));
        }
        let prefix: String = code.chars().take(4).collect();
        let near: Vec<String> = krate_diag::codes()
            .iter()
            .filter(|i| i.code.starts_with(&prefix))
            .take(8)
            .map(|i| format!("{} {}", i.code, i.title))
            .collect();
        if near.is_empty() {
            return error(format!(
                "no registered diagnostic {code}; search with query, or see krate://docs/reference/diagnostics"
            ));
        }
        return error(format!(
            "no registered diagnostic {code}. Codes in the same range: {}",
            near.join("; ")
        ));
    }
    let matches: Vec<View> = krate_diag::codes()
        .iter()
        .filter(|i| {
            let hay = format!("{} {} {}", i.code, i.title, i.explanation).to_lowercase();
            query.split_whitespace().all(|w| hay.contains(w))
        })
        .map(mk)
        .collect();
    let total = matches.len();
    let offset = decode_cursor(&arg_str(a, "cursor")).unwrap_or(0).min(total);
    let mut limit = arg_int(a, "limit", 10);
    if limit <= 0 {
        limit = 10;
    }
    let end = (offset + (limit.min(50) as usize)).min(total);
    let page: Vec<Value> = matches[offset..end]
        .iter()
        .map(|v| serde_json::to_value(v).unwrap_or_default())
        .collect();
    json_result(go_map(vec![
        ("total", json!(total)),
        ("matches", Value::Array(page)),
        (
            "nextCursor",
            json!(if end < total {
                encode_cursor(end)
            } else {
                String::new()
            }),
        ),
    ]))
}
