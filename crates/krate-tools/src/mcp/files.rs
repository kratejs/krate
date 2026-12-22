//! File tools that write (Go's mcp/files.go, tools_edit.go, patch.go,
//! imports.go and toolEditFile): create, delete, move, create_component,
//! edit_file, apply_patch and batch_edit, each staged in one transaction.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

use super::policy::{normalize, quote};
use super::service::Service;
use super::tools::{ToolResult, arg_bool, arg_str, error, text, unified_diff};
use super::tx::{Transaction, hash_string};

static IMPORT_SPEC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(\bfrom\s+|\bimport\s+|\bimport\(\s*|\brequire\(\s*)(['"])([^'"\n]+)(['"])"#)
        .expect("regex")
});
static HUNK_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^@@ -([0-9]+)(?:,([0-9]+))? \+([0-9]+)(?:,([0-9]+))? @@").expect("regex")
});

/// Go's sourceExts: the suffixes an import base may take.
pub(super) const SOURCE_EXTS: [&str; 10] = [
    "",
    ".tsx",
    ".ts",
    ".jsx",
    ".js",
    ".mjs",
    "/index.tsx",
    "/index.ts",
    "/index.jsx",
    "/index.js",
];

pub(super) fn is_editable_source_ext(rel: &str) -> bool {
    let l = rel.to_lowercase();
    l.ends_with(".ts") || l.ends_with(".tsx") || l.ends_with(".js") || l.ends_with(".jsx")
}

/// The parse errors of a source, as Go's "line:col: message" lines.
fn parse_errors(rel: &str, content: &str) -> Vec<String> {
    crate::jsxedit::index::parse_errors(rel, content)
        .into_iter()
        .map(|(l, c, m)| format!("{l}:{c}: {m}"))
        .collect()
}

/// A message when an editable source would not parse.
pub(super) fn parse_gate(rel: &str, content: &str) -> String {
    if !is_editable_source_ext(rel) {
        return String::new();
    }
    let errs = parse_errors(rel, content);
    if errs.is_empty() {
        return String::new();
    }
    format!(
        "refusing to write {rel}: it would not parse:\n{}",
        errs.join("\n")
    )
}

/// Go's validateGoSource: the parse gate after an edit.
pub(super) fn validate_source(rel: &str, content: &str) -> Result<(), String> {
    if !is_editable_source_ext(rel) {
        return Ok(());
    }
    let errs = parse_errors(rel, content);
    if errs.is_empty() {
        return Ok(());
    }
    Err(format!(
        "refusing to write {rel}: it would not parse after the edit:\n{}",
        errs.join("\n")
    ))
}

fn split_lines(s: &str) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    let s = s.replace("\r\n", "\n");
    let s = s.strip_suffix('\n').unwrap_or(&s);
    s.split('\n').map(str::to_string).collect()
}

fn is_component_name(name: &str) -> bool {
    let b = name.as_bytes();
    if b.is_empty() || !b[0].is_ascii_uppercase() {
        return false;
    }
    name.chars()
        .enumerate()
        .all(|(i, r)| r.is_ascii_alphabetic() || (r.is_ascii_digit() && i > 0))
}

fn kebab(name: &str) -> String {
    let mut b = String::new();
    for (i, r) in name.chars().enumerate() {
        if r.is_ascii_uppercase() {
            if i > 0 {
                b.push('-');
            }
            b.push(r.to_ascii_lowercase());
        } else {
            b.push(r);
        }
    }
    b
}

fn component_scaffold(name: &str, kind: &str, with_css: bool, css_rel: &str) -> String {
    let css_base = krate_config::paths::base(css_rel);
    let css_base = css_base.strip_suffix(".css").unwrap_or(&css_base);
    let class = format!("krate-{}", kebab(name));
    let mut b = String::new();
    if kind == "static" || kind == "server" {
        if kind == "static" {
            b.push_str(&format!(
                "// {name} is a static component: it renders to HTML with no client JS.\n"
            ));
        } else {
            b.push_str(&format!("// {name} is a server component: it runs on the server (SSR/ISR) and\n// ships no client JavaScript.\n"));
        }
        if with_css {
            b.push_str(&format!("import './{css_base}.css';\n\n"));
        }
        let tag = if kind == "static" { "div" } else { "section" };
        b.push_str(&format!(
            "export function {name}(props: {{ children?: any }}) {{\n"
        ));
        b.push_str(&format!(
            "  return <{tag} class=\"{class}\">{{props.children}}</{tag}>;\n}}\n"
        ));
        b.push_str(&format!("\nexport default {name};\n"));
        return b;
    }
    b.push_str("import { createSignal } from '@krate/runtime';\n");
    if with_css {
        b.push_str(&format!("import './{css_base}.css';\n"));
    }
    b.push_str(&format!(
        "\nexport function {name}(props: {{ children?: any }}) {{\n"
    ));
    b.push_str("  const [active, setActive] = createSignal(false);\n  return (\n");
    b.push_str(&format!(
        "    <div class=\"{class}\" onClick={{() => setActive(!active())}}>\n"
    ));
    b.push_str("      {props.children}\n    </div>\n  );\n}\n");
    b.push_str(&format!("\nexport default {name};\n"));
    b
}

#[derive(Default, Debug, Clone)]
struct PatchHunk {
    old_start: usize,
    old_count: usize,
    new_count: usize,
    lines: Vec<String>,
}

#[derive(Default, Debug, Clone)]
struct PatchFile {
    old_path: String,
    new_path: String,
    hunks: Vec<PatchHunk>,
}

impl PatchFile {
    fn delete_only(&self) -> bool {
        self.new_path.is_empty()
    }
    fn create_only(&self) -> bool {
        self.old_path.is_empty()
    }
    fn rename(&self) -> bool {
        !self.old_path.is_empty() && !self.new_path.is_empty() && self.old_path != self.new_path
    }
}

fn patch_header_path(raw: &str) -> String {
    let raw = raw.trim();
    let raw = raw.split('\t').next().unwrap_or("").trim();
    if raw == "/dev/null" || raw.is_empty() {
        return String::new();
    }
    let raw = raw.replace('\\', "/");
    let raw = if raw.starts_with("a/") || raw.starts_with("b/") {
        raw[2..].to_string()
    } else {
        raw
    };
    raw.strip_prefix("./").unwrap_or(&raw).to_string()
}

fn parse_unified_patch(text: &str) -> Result<Vec<PatchFile>, String> {
    let norm = text.replace("\r\n", "\n");
    let mut files = Vec::new();
    let mut current: Option<PatchFile> = None;
    let mut hunk: Option<PatchHunk> = None;
    fn flush_file(
        files: &mut Vec<PatchFile>,
        current: &mut Option<PatchFile>,
        hunk: &mut Option<PatchHunk>,
    ) {
        if let (Some(h), Some(c)) = (hunk.take(), current.as_mut()) {
            c.hunks.push(h);
        }
        if let Some(c) = current.take()
            && !(c.old_path.is_empty() && c.new_path.is_empty())
        {
            files.push(c);
        }
    }
    let num = |s: Option<regex::Match<'_>>, d: usize| {
        s.and_then(|m| m.as_str().parse().ok()).unwrap_or(d)
    };
    for line in norm.split('\n') {
        if line.starts_with("diff --git ") {
            flush_file(&mut files, &mut current, &mut hunk);
        } else if let Some(rest) = line.strip_prefix("--- ") {
            flush_file(&mut files, &mut current, &mut hunk);
            current = Some(PatchFile {
                old_path: patch_header_path(rest),
                ..Default::default()
            });
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            let Some(c) = current.as_mut() else {
                return Err("patch has a +++ header without a --- header".into());
            };
            c.new_path = patch_header_path(rest);
        } else if line.starts_with("@@ ") {
            let Some(c) = current.as_mut() else {
                return Err("patch has a hunk without file headers".into());
            };
            if let Some(h) = hunk.take() {
                c.hunks.push(h);
            }
            let Some(m) = HUNK_HEADER.captures(line) else {
                return Err(format!("invalid hunk header: {}", quote(line)));
            };
            hunk = Some(PatchHunk {
                old_start: num(m.get(1), 0),
                old_count: num(m.get(2), 1),
                new_count: num(m.get(4), 1),
                lines: Vec::new(),
            });
        } else if let Some(h) = hunk.as_mut() {
            if line.is_empty()
                || line.starts_with("\\ No newline at end of file")
                || line.starts_with("index ")
                || line.starts_with("new file mode ")
                || line.starts_with("deleted file mode ")
            {
                continue;
            }
            if !matches!(line.as_bytes()[0], b' ' | b'+' | b'-') {
                return Err(format!(
                    "invalid hunk line (expected space, +, or -): {}",
                    quote(line)
                ));
            }
            h.lines.push(line.to_string());
        }
    }
    flush_file(&mut files, &mut current, &mut hunk);
    if files.is_empty() {
        return Err("patch contains no file changes".into());
    }
    Ok(files)
}

fn apply_file_patch(original: &str, p: &PatchFile) -> Result<String, String> {
    if p.create_only() && !original.is_empty() {
        return Err(format!(
            "patch creates {} but the file already exists",
            p.new_path
        ));
    }
    if p.delete_only() && original.is_empty() {
        return Err(format!(
            "patch deletes {} but the file is empty or missing",
            p.old_path
        ));
    }
    if p.rename() && original.is_empty() {
        return Err(format!(
            "patch renames {} but the source is missing",
            p.old_path
        ));
    }
    let had_trailing = original.ends_with('\n');
    let old = split_lines(original);
    let mut out: Vec<String> = Vec::new();
    let mut cursor = 0usize;
    for h in &p.hunks {
        let start = h.old_start.saturating_sub(1);
        if start < cursor || start > old.len() {
            return Err(format!(
                "hunk starts at line {} outside the file",
                h.old_start
            ));
        }
        out.extend_from_slice(&old[cursor..start]);
        cursor = start;
        let (mut old_seen, mut new_seen) = (0, 0);
        for line in &h.lines {
            let body = &line[1..];
            match line.as_bytes()[0] {
                b' ' => {
                    if cursor >= old.len() || old[cursor] != body {
                        return Err(format!("context mismatch at line {}", cursor + 1));
                    }
                    out.push(body.to_string());
                    cursor += 1;
                    old_seen += 1;
                    new_seen += 1;
                }
                b'-' => {
                    if cursor >= old.len() || old[cursor] != body {
                        return Err(format!("removal mismatch at line {}", cursor + 1));
                    }
                    cursor += 1;
                    old_seen += 1;
                }
                _ => {
                    out.push(body.to_string());
                    new_seen += 1;
                }
            }
        }
        if old_seen != h.old_count || new_seen != h.new_count {
            return Err(format!(
                "hunk line counts do not match the header (old {old_seen}/{}, new {new_seen}/{})",
                h.old_count, h.new_count
            ));
        }
    }
    out.extend_from_slice(&old[cursor..]);
    let mut result = out.join("\n");
    if !out.is_empty() && (had_trailing || p.create_only()) {
        result.push('\n');
    }
    Ok(result)
}

pub(super) fn go_read_err(e: &std::io::Error, abs: &Path) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => {
            format!("open {}: no such file or directory", abs.display())
        }
        _ => e.to_string(),
    }
}

impl Service {
    /// A project-relative target as (abs, rel), refusing absolute paths,
    /// NUL bytes and paths outside the root (Go's resolveProjectPath).
    pub(super) fn resolve_project_path(&self, target: &str) -> Result<(PathBuf, String), String> {
        if target.is_empty() {
            return Err("empty path".into());
        }
        if Path::new(target).is_absolute() || target.contains('\0') {
            return Err(format!("invalid path: {target}"));
        }
        let clean = krate_config::paths::clean(&target.replace('\\', "/"));
        if clean == ".." || clean.starts_with("../") {
            return Err(format!("invalid path (outside the project): {target}"));
        }
        let abs = if clean == "." {
            self.root.clone()
        } else {
            self.root.join(&clean)
        };
        // A symlink must not lead out of the project.
        if let (Ok(real_root), Some(real)) = (
            krate_diag::paths::canonicalize(&self.root),
            deepest_real(&abs),
        ) && !real.starts_with(&real_root)
        {
            return Err(format!("invalid path (outside the project): {target}"));
        }
        let rel = if clean == "." { ".".to_string() } else { clean };
        Ok((abs, rel))
    }

    /// A tool target: "/route" through the page routes, else a project path;
    /// either must be writable (Go's resolveEditTarget).
    pub(super) fn resolve_edit_target(&self, target: &str) -> Result<(PathBuf, String), String> {
        if target.is_empty() {
            return Err("empty route".into());
        }
        let (abs, rel) = if target.starts_with('/') {
            self.resolve_source(target)?
        } else {
            self.resolve_project_path(target)?
        };
        if !self.policy.writable(&rel) {
            return Err(format!(
                "refusing to edit {rel}: it {}",
                self.policy.denied_reason(&rel)
            ));
        }
        Ok((abs, rel))
    }

    /// The page source of a route (Go's PageDetail lookup).
    pub(super) fn resolve_source(&self, route: &str) -> Result<(PathBuf, String), String> {
        let cfg = self.config()?;
        let d = super::pages::page_detail(&self.root, &cfg, route, "")?;
        Ok((d.source_path, d.source))
    }

    /// The module sources of the project a move or delete can affect.
    pub(super) fn module_files(&self) -> Vec<String> {
        let mut out = Vec::new();
        fn walk(svc: &Service, dir: &Path, rel: &str, out: &mut Vec<String>) {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return;
            };
            let mut entries: Vec<_> = rd.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let name = e.file_name().to_string_lossy().into_owned();
                let r = if rel.is_empty() {
                    name.clone()
                } else {
                    format!("{rel}/{name}")
                };
                let ft = e.file_type().ok();
                if ft.is_some_and(|t| t.is_dir()) {
                    if !matches!(
                        name.as_str(),
                        "node_modules" | ".git" | ".krate" | "dist" | "out"
                    ) {
                        walk(svc, &e.path(), &r, out);
                    }
                    continue;
                }
                let ext = krate_config::paths::ext(&name).to_string();
                if matches!(
                    ext.as_str(),
                    ".ts" | ".tsx" | ".js" | ".jsx" | ".mjs" | ".mdx"
                ) && !svc.policy.denied(&r)
                {
                    out.push(r);
                }
            }
        }
        walk(self, &self.root, "", &mut out);
        out
    }

    pub(super) fn rel_to_root(&self, abs: &Path) -> String {
        match abs.strip_prefix(&self.root) {
            Ok(r) => {
                let s = r.to_string_lossy().replace('\\', "/");
                if s.is_empty() { ".".into() } else { s }
            }
            Err(_) => String::new(),
        }
    }

    /// The project file an import resolves to: (kind, rel) (Go's
    /// resolveImport).
    pub(super) fn resolve_import(&self, from_rel: &str, spec: &str) -> (String, String) {
        let spec = spec.split('?').next().unwrap_or(spec);
        let ext = krate_config::paths::ext(spec).to_ascii_lowercase();
        let mut kind = if matches!(ext.as_str(), ".css" | ".scss" | ".sass" | ".less" | ".styl") {
            "style"
        } else if matches!(
            ext.as_str(),
            ".svg"
                | ".png"
                | ".jpg"
                | ".jpeg"
                | ".gif"
                | ".webp"
                | ".avif"
                | ".ico"
                | ".woff"
                | ".woff2"
                | ".json"
                | ".md"
                | ".mdx"
                | ".txt"
        ) {
            "asset"
        } else {
            ""
        }
        .to_string();
        let or_kind = |k: &str, d: &str| {
            if k.is_empty() {
                d.to_string()
            } else {
                k.to_string()
            }
        };
        let try_base = |base: &str| -> String {
            for e in SOURCE_EXTS {
                let cand = format!("{base}{e}");
                if let Ok((abs, rel)) = self.resolve_project_path(&cand)
                    && abs.is_file()
                {
                    return rel;
                }
            }
            String::new()
        };
        if spec.starts_with('.') {
            let base = krate_config::paths::join2(&krate_config::paths::dir(from_rel), spec);
            let r = try_base(&base);
            if !r.is_empty() {
                return (or_kind(&kind, "local"), r);
            }
            return (or_kind(&kind, "unresolved"), String::new());
        }
        if let Ok(cfg) = self.config() {
            let base_dir = if cfg.ts_base_url.is_empty() {
                self.root.clone()
            } else {
                PathBuf::from(&cfg.ts_base_url)
            };
            for a in krate_frontend::resolve::config_path_aliases(&cfg) {
                let prefix = a.prefix.trim_end_matches('*');
                if prefix.is_empty() || !spec.starts_with(prefix) {
                    continue;
                }
                if a.prefix == prefix && spec != prefix {
                    continue;
                }
                let rest = &spec[prefix.len()..];
                for t in &a.targets {
                    let target = t.replacen('*', rest, 1);
                    let abs = if Path::new(&target).is_absolute() {
                        PathBuf::from(&target)
                    } else {
                        base_dir.join(&target)
                    };
                    let rel = self.rel_to_root(&abs);
                    if rel.is_empty() {
                        continue;
                    }
                    let r = try_base(&rel);
                    if !r.is_empty() {
                        return (or_kind(&kind, "local"), r);
                    }
                }
                return (or_kind(&kind, "unresolved"), String::new());
            }
        }
        kind = or_kind(&kind, "package");
        (kind, String::new())
    }

    /// The project modules that import target.
    pub(super) fn importers_of(&self, target: &str) -> Vec<String> {
        let mut out = Vec::new();
        for file in self.module_files() {
            if file == target {
                continue;
            }
            let Ok(data) = std::fs::read_to_string(self.root.join(&file)) else {
                continue;
            };
            if IMPORT_SPEC
                .captures_iter(&data)
                .any(|m| self.resolve_import(&file, &m[3]).1 == target)
            {
                out.push(file);
            }
        }
        out
    }

    /// The import rewrites a move from `from` to `to` needs, by file.
    fn rewrites_for_move(&self, from: &str, to: &str, moved: &str) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for file in self.module_files() {
            if file == from {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(self.root.join(&file)) else {
                continue;
            };
            let next = IMPORT_SPEC
                .replace_all(&text, |m: &regex::Captures| {
                    if self.resolve_import(&file, &m[3]).1 != from {
                        return m[0].to_string();
                    }
                    format!(
                        "{}{}{}{}",
                        &m[1],
                        &m[2],
                        self.spec_for(&file, &m[3], from, to),
                        &m[4]
                    )
                })
                .into_owned();
            if next != text {
                out.insert(file, next);
            }
        }
        if krate_config::paths::dir(from) != krate_config::paths::dir(to) {
            let next = IMPORT_SPEC
                .replace_all(moved, |m: &regex::Captures| {
                    if !m[3].starts_with('.') {
                        return m[0].to_string();
                    }
                    let resolved = self.resolve_import(from, &m[3]).1;
                    if resolved.is_empty() {
                        return m[0].to_string();
                    }
                    format!(
                        "{}{}{}{}",
                        &m[1],
                        &m[2],
                        self.spec_for(to, &m[3], &resolved, &resolved),
                        &m[4]
                    )
                })
                .into_owned();
            if next != moved {
                out.insert(to.to_string(), next);
            }
        }
        out
    }

    fn spec_for(&self, importer: &str, old: &str, was: &str, target: &str) -> String {
        let (spec, query) = match old.split_once('?') {
            Some((s, q)) => (s, Some(q)),
            None => (old, None),
        };
        let spec_ext = krate_config::paths::ext(spec);
        let keep_ext = !spec_ext.is_empty() && was.ends_with(spec_ext);
        let target_ext = krate_config::paths::ext(target);
        let mut bare = target[..target.len() - target_ext.len()].to_string();
        let was_bare = &was[..was.len() - krate_config::paths::ext(was).len()];
        let was_index = was_bare.ends_with("/index") && !spec.ends_with("/index") && !keep_ext;
        if was_index {
            bare = bare.strip_suffix("/index").unwrap_or(&bare).to_string();
        }
        if keep_ext {
            bare = target.to_string();
        }
        let mut out = String::new();
        if !spec.starts_with('.') {
            out = self.alias_spec(spec, &bare);
        }
        if out.is_empty() {
            let Ok(rel) = krate_config::paths::rel(&krate_config::paths::dir(importer), &bare)
            else {
                return old.to_string();
            };
            out = if rel.starts_with('.') {
                rel
            } else {
                format!("./{rel}")
            };
        }
        if let Some(q) = query {
            out = format!("{out}?{q}");
        }
        out
    }

    fn alias_spec(&self, spec: &str, bare: &str) -> String {
        let Ok(cfg) = self.config() else {
            return String::new();
        };
        let base_dir = if cfg.ts_base_url.is_empty() {
            self.root.clone()
        } else {
            PathBuf::from(&cfg.ts_base_url)
        };
        for a in krate_frontend::resolve::config_path_aliases(&cfg) {
            let prefix = a.prefix.trim_end_matches('*');
            if prefix.is_empty() || !spec.starts_with(prefix) {
                continue;
            }
            for t in &a.targets {
                let Some((head, _)) = t.split_once('*') else {
                    continue;
                };
                let abs = if Path::new(head).is_absolute() {
                    PathBuf::from(head)
                } else {
                    base_dir.join(head)
                };
                let root = self.rel_to_root(&abs);
                if root == "." {
                    return format!("{prefix}{bare}");
                }
                if let Some(rest) = bare.strip_prefix(&format!("{}/", root.trim_end_matches('/'))) {
                    return format!("{prefix}{rest}");
                }
            }
        }
        String::new()
    }

    pub(super) fn create_file(&self, a: &Value) -> ToolResult {
        let (target, content, apply) = (
            arg_str(a, "path"),
            arg_str(a, "content"),
            arg_bool(a, "apply", false),
        );
        if target.is_empty() {
            return error("provide path");
        }
        let (abs, rel) = match self.resolve_edit_target(&target) {
            Ok(x) => x,
            Err(e) => return error(e),
        };
        if abs.exists() {
            return error(format!(
                "file already exists: {rel} (use edit_file to modify it)"
            ));
        }
        let gate = parse_gate(&rel, &content);
        if !gate.is_empty() {
            return error(gate);
        }
        let diff = unified_diff(&rel, "", &content);
        if !apply {
            return text(format!(
                "Dry run (would create {rel}; apply: true to write).\n\n{diff}"
            ));
        }
        let mut tx = Transaction::new(&self.root, &self.policy);
        if let Err(e) = tx
            .stage_write(&abs, &rel, &content, "")
            .and_then(|_| tx.commit())
        {
            return error(e);
        }
        text(format!("Created {rel}\n\n{diff}"))
    }

    pub(super) fn delete_file(&self, a: &Value) -> ToolResult {
        let (target, apply) = (arg_str(a, "path"), arg_bool(a, "apply", false));
        if target.is_empty() {
            return error("provide path");
        }
        let (abs, rel) = match self.resolve_edit_target(&target) {
            Ok(x) => x,
            Err(e) => return error(e),
        };
        let Ok(meta) = std::fs::metadata(&abs) else {
            return error(format!("file not found: {rel}"));
        };
        if meta.is_dir() {
            return error(format!(
                "refusing to delete a directory: {rel} (files only)"
            ));
        }
        let importers = self.importers_of(&rel);
        let warning = if importers.is_empty() {
            String::new()
        } else {
            format!(
                "\n\nWarning: still imported by {}; those imports will break.",
                importers.join(", ")
            )
        };
        if !apply {
            return text(format!(
                "Dry run (would delete {rel}; apply: true to delete).{warning}"
            ));
        }
        let mut tx = Transaction::new(&self.root, &self.policy);
        if let Err(e) = tx.stage_delete(&abs, &rel, "").and_then(|_| tx.commit()) {
            return error(e);
        }
        text(format!("Deleted {rel}"))
    }

    pub(super) fn move_file(&self, a: &Value) -> ToolResult {
        let (from, to, apply) = (
            arg_str(a, "from"),
            arg_str(a, "to"),
            arg_bool(a, "apply", false),
        );
        if from.is_empty() || to.is_empty() {
            return error("provide from and to");
        }
        let (from_abs, from_rel) = match self.resolve_edit_target(&from) {
            Ok(x) => x,
            Err(e) => return error(e),
        };
        let (to_abs, to_rel) = match self.resolve_edit_target(&to) {
            Ok(x) => x,
            Err(e) => return error(e),
        };
        if !from_abs.exists() {
            return error(format!("source not found: {from_rel}"));
        }
        if to_abs.exists() {
            return error(format!("destination already exists: {to_rel}"));
        }
        let data = match std::fs::read(&from_abs) {
            Ok(d) => String::from_utf8_lossy(&d).into_owned(),
            Err(e) => {
                return error(format!(
                    "reading {from_rel}: {}",
                    go_read_err(&e, &from_abs)
                ));
            }
        };
        let rewrites = self.rewrites_for_move(&from_rel, &to_rel, &data);
        let updated: Vec<String> = rewrites.keys().filter(|f| **f != to_rel).cloned().collect();
        let summary = if updated.is_empty() {
            String::new()
        } else {
            format!("\n\nImports updated in: {}", updated.join(", "))
        };
        if !apply {
            let mut preview =
                format!("Dry run (would move {from_rel} -> {to_rel}; apply: true to move).");
            if !updated.is_empty() {
                preview.push_str(&format!(
                    "\n\nWould update imports in: {}",
                    updated.join(", ")
                ));
            }
            return text(preview);
        }
        let mut tx = Transaction::new(&self.root, &self.policy);
        let moved = rewrites
            .get(&to_rel)
            .cloned()
            .unwrap_or_else(|| data.clone());
        if let Err(e) = tx.stage_write(&to_abs, &to_rel, &moved, "") {
            return error(e);
        }
        if let Err(e) = tx.stage_delete(&from_abs, &from_rel, &hash_string(&data)) {
            return error(e);
        }
        for file in &updated {
            let (abs, rel) = match self.resolve_edit_target(file) {
                Ok(x) => x,
                Err(e) => return error(format!("cannot update imports in {file}: {e}")),
            };
            if let Err(e) = tx.stage_write(&abs, &rel, &rewrites[file], "") {
                return error(e);
            }
        }
        if let Err(e) = tx.commit() {
            return error(e);
        }
        text(format!("Moved {from_rel} -> {to_rel}{summary}"))
    }

    pub(super) fn create_component(&self, a: &Value) -> ToolResult {
        let (name, mut kind, mut dir) = (arg_str(a, "name"), arg_str(a, "kind"), arg_str(a, "dir"));
        let (with_css, apply) = (arg_bool(a, "withCss", false), arg_bool(a, "apply", false));
        if name.is_empty() {
            return error("provide name (PascalCase, e.g. StatusBadge)");
        }
        if !is_component_name(&name) {
            return error(format!(
                "invalid component name {}: use PascalCase letters/digits",
                quote(&name)
            ));
        }
        if kind.is_empty() {
            kind = "client".into();
        }
        if !matches!(kind.as_str(), "client" | "static" | "server") {
            return error("kind must be one of: client, static, server");
        }
        if dir.is_empty() {
            dir = "src/components".into();
        }
        let base = dir.replace('\\', "/");
        let base = base.trim_end_matches('/');
        let k = kebab(&name);
        let (tsx_rel, css_rel) = (format!("{base}/{k}/{k}.tsx"), format!("{base}/{k}/{k}.css"));
        let (tsx_abs, tsx_rel_n) = match self.resolve_edit_target(&tsx_rel) {
            Ok(x) => x,
            Err(e) => return error(e),
        };
        if tsx_abs.exists() {
            return error(format!("component already exists: {tsx_rel_n}"));
        }
        let src = component_scaffold(&name, &kind, with_css, &css_rel);
        let gate = parse_gate(&tsx_rel_n, &src);
        if !gate.is_empty() {
            return error(gate);
        }
        let diff = unified_diff(&tsx_rel_n, "", &src);
        if !apply {
            return text(format!(
                "Dry run (would create {tsx_rel_n}; apply: true to write).\n\n{diff}"
            ));
        }
        let mut tx = Transaction::new(&self.root, &self.policy);
        if let Err(e) = tx.stage_write(&tsx_abs, &tsx_rel_n, &src, "") {
            return error(e);
        }
        let mut created = vec![tsx_rel_n.clone()];
        if with_css {
            let (css_abs, css_rel_n) = match self.resolve_edit_target(&css_rel) {
                Ok(x) => x,
                Err(e) => return error(e),
            };
            if let Err(e) = tx.stage_write(
                &css_abs,
                &css_rel_n,
                &format!(".krate-{k} {{\n  /* styles */\n}}\n"),
                "",
            ) {
                return error(e);
            }
            created.push(css_rel_n);
        }
        if let Err(e) = tx.commit() {
            return error(e);
        }
        text(format!("Created {}\n\n{diff}", created.join(", ")))
    }

    pub(super) fn edit_file(&self, a: &Value) -> ToolResult {
        let mut target = arg_str(a, "path");
        if target.is_empty() {
            target = arg_str(a, "route");
        }
        if target.is_empty() {
            return error(
                "provide path (a project-relative file like src/pages/about.tsx) or route (a page route like /about)",
            );
        }
        let (content, find, replace) = (
            arg_str(a, "content"),
            arg_str(a, "find"),
            arg_str(a, "replace"),
        );
        let replace_all = arg_bool(a, "replaceAll", false);
        let expected = arg_str(a, "expectedSha256");
        let expected_mtime = a
            .get("expectedMtime")
            .and_then(|v| v.as_f64())
            .map_or(0, |f| f as i64);
        let apply = arg_bool(a, "apply", false);
        if content.is_empty() && find.is_empty() {
            return error("provide content (full replace) or find+replace (targeted edit)");
        }
        if !content.is_empty() && !find.is_empty() {
            return error("provide either content or find, not both");
        }
        let (abs, rel) = match self.resolve_edit_target(&target) {
            Ok(x) => x,
            Err(e) => return error(e),
        };
        let (original, exists) = match std::fs::read(&abs) {
            Ok(d) => {
                let o = String::from_utf8_lossy(&d).into_owned();
                if !expected.is_empty() && hash_string(&o) != expected {
                    return error(format!(
                        "{rel} changed since it was read; refresh and retry"
                    ));
                }
                if expected_mtime != 0 {
                    let mtime = std::fs::metadata(&abs)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map_or(-1, |d| d.as_secs() as i64);
                    if mtime != expected_mtime {
                        return error(format!(
                            "{rel} changed since it was read; refresh and retry"
                        ));
                    }
                }
                (o, true)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if !find.is_empty() {
                    return error(format!(
                        "cannot find+replace on a file that does not exist: {rel}"
                    ));
                }
                if !expected.is_empty() || expected_mtime != 0 {
                    return error(format!(
                        "{rel} does not exist but an expected version was supplied"
                    ));
                }
                (String::new(), false)
            }
            Err(e) => return error(format!("reading {rel}: {e}")),
        };
        let mut out = if !content.is_empty() {
            content
        } else {
            let matches = original.matches(&find).count();
            if matches == 0 {
                return error(format!("find text not found in {rel}"));
            }
            if matches > 1 && !replace_all {
                return error(format!(
                    "{} matches {matches} places in {rel}; narrow the find text or pass replaceAll: true",
                    quote(&find)
                ));
            }
            original.replace(&find, &replace)
        };
        if exists && original.contains("\r\n") && out != original {
            out = out.replace('\n', "\r\n");
        }
        if let Err(e) = validate_source(&rel, &out) {
            return error(e);
        }
        let mut tx = Transaction::new(&self.root, &self.policy);
        if let Err(e) = tx.stage_write(&abs, &rel, &out, &expected) {
            return error(e);
        }
        let diff = tx.diff();
        if !apply {
            if !exists {
                return text(format!(
                    "Dry run (would create {rel}; apply: true to write).\n\n{diff}"
                ));
            }
            return text(format!("Dry run (apply: true to write).\n\n{diff}"));
        }
        if let Err(e) = tx.commit() {
            return error(e);
        }
        let verb = if exists { "Updated" } else { "Created" };
        text(format!("{verb} {rel}\n\n{diff}"))
    }

    pub(super) fn apply_patch(&self, a: &Value) -> ToolResult {
        let patch = arg_str(a, "patch");
        if patch.is_empty() {
            return error("provide patch (a unified diff)");
        }
        let apply = arg_bool(a, "apply", false);
        let expected = a.get("expected").cloned().unwrap_or(Value::Null);
        let expected_hash = |rel: &str| {
            expected
                .get(rel)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        let files = match parse_unified_patch(&patch) {
            Ok(f) => f,
            Err(e) => return error(e),
        };
        let mut tx = Transaction::new(&self.root, &self.policy);
        for pf in &files {
            let res: Result<(), String> = (|| {
                if pf.create_only() {
                    let (abs, rel) = self.resolve_edit_target(&pf.new_path)?;
                    if abs.exists() {
                        return Err(format!("patch creates {rel} but it already exists"));
                    }
                    let new = apply_file_patch("", pf).map_err(|e| format!("{rel}: {e}"))?;
                    validate_source(&rel, &new)?;
                    return tx.stage_write(&abs, &rel, &new, "");
                }
                if pf.delete_only() {
                    let (abs, rel) = self.resolve_edit_target(&pf.old_path)?;
                    return tx.stage_delete(&abs, &rel, &expected_hash(&rel));
                }
                if pf.rename() {
                    let (old_abs, old_rel) = self.resolve_edit_target(&pf.old_path)?;
                    let (new_abs, new_rel) = self.resolve_edit_target(&pf.new_path)?;
                    if new_abs.exists() {
                        return Err(format!("patch moves to {new_rel} but it already exists"));
                    }
                    let data = std::fs::read(&old_abs)
                        .map_err(|e| format!("reading {old_rel}: {}", go_read_err(&e, &old_abs)))?;
                    let data = String::from_utf8_lossy(&data).into_owned();
                    let h = expected_hash(&old_rel);
                    if !h.is_empty() && hash_string(&data) != h {
                        return Err(format!(
                            "{old_rel} changed since it was read; refresh and retry"
                        ));
                    }
                    let new = apply_file_patch(&data, pf).map_err(|e| format!("{old_rel}: {e}"))?;
                    validate_source(&new_rel, &new)?;
                    tx.stage_write(&new_abs, &new_rel, &new, "")?;
                    return tx.stage_delete(&old_abs, &old_rel, &hash_string(&data));
                }
                let (abs, rel) = self.resolve_edit_target(&pf.old_path)?;
                let data = std::fs::read(&abs)
                    .map_err(|e| format!("reading {rel}: {}", go_read_err(&e, &abs)))?;
                let new = apply_file_patch(&String::from_utf8_lossy(&data), pf)
                    .map_err(|e| format!("{rel}: {e}"))?;
                validate_source(&rel, &new)?;
                tx.stage_write(&abs, &rel, &new, &expected_hash(&rel))
            })();
            if let Err(e) = res {
                return error(e);
            }
        }
        match self.finish(&tx, apply, "apply patch") {
            Ok(t) => text(t),
            Err(e) => error(e),
        }
    }

    pub(super) fn batch_edit(&self, a: &Value) -> ToolResult {
        let Some(raw) = a
            .get("edits")
            .and_then(|v| v.as_array())
            .filter(|v| !v.is_empty())
        else {
            return error("provide edits (a non-empty array)");
        };
        let apply = arg_bool(a, "apply", false);
        let mut tx = Transaction::new(&self.root, &self.policy);
        for (i, item) in raw.iter().enumerate() {
            if !item.is_object() {
                return error(format!("edits[{i}] must be an object"));
            }
            let m = item;
            let mut target = arg_str(m, "path");
            if target.is_empty() {
                target = arg_str(m, "route");
            }
            if target.is_empty() {
                return error(format!("edits[{i}] needs path"));
            }
            let expected = arg_str(m, "expectedSha256");
            let op = arg_str(m, "op");
            let mut to = arg_str(m, "to");
            if to.is_empty() {
                to = arg_str(m, "moveTo");
            }
            if op == "move" && to.is_empty() {
                return error(format!("edits[{i}] move needs to/moveTo"));
            }
            let res: Result<(), String> = (|| {
                if op == "delete" || arg_bool(m, "delete", false) {
                    let (abs, rel) = self.resolve_edit_target(&target)?;
                    return tx.stage_delete(&abs, &rel, &expected);
                }
                if !to.is_empty() || op == "move" {
                    let (from_abs, from_rel) = self.resolve_edit_target(&target)?;
                    let (to_abs, to_rel) = self.resolve_edit_target(&to)?;
                    if to_abs.exists() {
                        return Err(format!("destination already exists: {to_rel}"));
                    }
                    let data = std::fs::read(&from_abs).map_err(|e| {
                        format!("reading {from_rel}: {}", go_read_err(&e, &from_abs))
                    })?;
                    let data = String::from_utf8_lossy(&data).into_owned();
                    if !expected.is_empty() && hash_string(&data) != expected {
                        return Err(format!(
                            "{from_rel} changed since it was read; refresh and retry"
                        ));
                    }
                    validate_source(&to_rel, &data)?;
                    tx.stage_write(&to_abs, &to_rel, &data, "")?;
                    return tx.stage_delete(&from_abs, &from_rel, &hash_string(&data));
                }
                let (abs, rel) = self.resolve_edit_target(&target)?;
                if op != "create"
                    && let Some(prev) = tx.staged(&rel).map(str::to_string)
                {
                    let out = batch_edit_content(m, &prev, &rel, i)?;
                    validate_source(&rel, &out)?;
                    return tx.restage(&rel, &out);
                }
                let original = match std::fs::read(&abs) {
                    Ok(d) => {
                        if op == "create" {
                            return Err(format!("file already exists: {rel}"));
                        }
                        String::from_utf8_lossy(&d).into_owned()
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                    Err(e) => return Err(format!("reading {rel}: {e}")),
                };
                let mut out = batch_edit_content(m, &original, &rel, i)?;
                if original.contains("\r\n") && out != original {
                    out = out.replace('\n', "\r\n");
                }
                validate_source(&rel, &out)?;
                tx.stage_write(&abs, &rel, &out, &expected)
            })();
            if let Err(e) = res {
                return error(e);
            }
        }
        match self.finish(&tx, apply, "batch edit") {
            Ok(t) => text(t),
            Err(e) => error(e),
        }
    }
}

fn batch_edit_content(m: &Value, original: &str, rel: &str, i: usize) -> Result<String, String> {
    let content = arg_str(m, "content");
    if !content.is_empty() {
        return Ok(content);
    }
    let find = arg_str(m, "find");
    if find.is_empty() {
        return Err(format!("edits[{i}] needs content or find+replace"));
    }
    let matches = original.matches(&find).count();
    if matches == 0 {
        return Err(format!("find text not found in {rel}"));
    }
    if matches > 1 && !arg_bool(m, "replaceAll", false) {
        return Err(format!(
            "{} matches {matches} places in {rel}; pass replaceAll: true or narrow the find text",
            quote(&find)
        ));
    }
    Ok(original.replace(&find, &arg_str(m, "replace")))
}

/// The real path of the longest existing prefix of p, with the rest kept.
fn deepest_real(p: &Path) -> Option<PathBuf> {
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    let mut probe = p.to_path_buf();
    loop {
        if let Ok(real) = krate_diag::paths::canonicalize(&probe) {
            let mut out = real;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return Some(out);
        }
        rest.push(probe.file_name()?.to_owned());
        if !probe.pop() {
            return None;
        }
    }
}

#[allow(dead_code)]
fn _norm(s: &str) -> String {
    normalize(s)
}
