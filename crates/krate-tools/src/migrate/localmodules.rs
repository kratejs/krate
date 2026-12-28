//! Project-local modules reached from migrated routes (Go's
//! localmodules.go) and tsconfig path aliases (tsaliases.go).

use std::collections::VecDeque;
use std::collections::{BTreeMap, HashMap, HashSet};

use krate_config::json::Json;

use super::nextroutes::rewrite_api_server_source;
use super::packagedeps::{WalkStep, walk};
use super::tsconfig::strip_jsonc;
use super::types::{FileKind, ManualItem, PlannedFile, Report};
use super::util::{file_exists, fp, join, re};
use super::{rewrite_next_source, rewrite_relative_imports_with};

pub(crate) const MODULE_EXTS: [&str; 6] = [".tsx", ".ts", ".jsx", ".js", ".mjs", ".mts"];

re!(
    pub(crate) ANY_SPECIFIER,
    r#"(?m)(\bfrom\s*|\bimport\s*\(\s*|\bimport\s+|\brequire\s*\(\s*)(["'])([^"'\r\n]+)(["'])"#
);
re!(
    NEXT_IMPORT_SPECIFIER,
    r#"(?m)(?:\bfrom\s*|\bimport\s*\(\s*|\bimport\s+|\brequire\s*\(\s*)["']next(?:/[^"']*)?["']"#
);

pub(crate) fn is_module_source(p: &str) -> bool {
    let ext = fp::ext(p).to_ascii_lowercase();
    MODULE_EXTS.contains(&ext.as_str())
}

fn skip_module_path(p: &str) -> bool {
    p.split('/')
        .any(|s| matches!(s, "node_modules" | ".next" | ".krate" | ".git" | "dist"))
}

/// Walks the project-local modules reachable from migrated files.
pub(crate) struct LocalGraph {
    root: String,
    assets: HashMap<String, String>,
    planned: HashSet<String>,
    seen: HashSet<String>,
    queue: VecDeque<String>,
    cfg: TsAliases,
    bare: HashSet<String>,
    outside: HashSet<String>,
    pub(crate) manual: Vec<ManualItem>,
}

impl LocalGraph {
    pub(crate) fn new(rep: &Report, assets: HashMap<String, String>) -> Self {
        LocalGraph {
            root: rep.root.clone(),
            assets,
            planned: rep
                .files
                .iter()
                .filter(|f| !f.source.is_empty())
                .map(|f| f.source.clone())
                .collect(),
            seen: HashSet::new(),
            queue: VecDeque::new(),
            cfg: load_ts_aliases(&rep.root),
            bare: HashSet::new(),
            outside: HashSet::new(),
            manual: Vec::new(),
        }
    }

    fn is_file(&self, rel: &str) -> bool {
        if rel.is_empty()
            || rel == "."
            || rel == ".."
            || rel.starts_with("../")
            || skip_module_path(rel)
        {
            return false;
        }
        std::fs::metadata(join(&self.root, rel))
            .map(|m| m.is_file())
            .unwrap_or(false)
    }

    /// Resolves an extensionless or index import base to a project file.
    pub(super) fn find_file(&self, base: &str) -> String {
        let base = fp::clean(base);
        if self.is_file(&base) {
            return base;
        }
        let ext = fp::ext(&base);
        if matches!(ext, ".js" | ".jsx" | ".mjs") {
            let stem = &base[..base.len() - ext.len()];
            for e in [".ts", ".tsx", ".mts"] {
                if self.is_file(&format!("{stem}{e}")) {
                    return format!("{stem}{e}");
                }
            }
        }
        for e in MODULE_EXTS.into_iter().chain([".json"]) {
            if self.is_file(&format!("{base}{e}")) {
                return format!("{base}{e}");
            }
        }
        for e in MODULE_EXTS.into_iter().chain([".json"]) {
            if self.is_file(&format!("{base}/index{e}")) {
                return format!("{base}/index{e}");
            }
        }
        String::new()
    }

    /// Records a resolved project file and returns the path an import should
    /// point at.
    fn register(&mut self, p: &str) -> Option<String> {
        if let Some(t) = self.assets.get(p) {
            return Some(t.clone());
        }
        if self.planned.contains(p) {
            return None;
        }
        if is_module_source(p) && self.seen.insert(p.to_string()) {
            self.queue.push_back(p.to_string());
        }
        Some(p.to_string())
    }

    /// The fallback for relative imports that are not app assets.
    pub(crate) fn resolve_relative(&mut self, source_dir: &str, spec: &str) -> Option<String> {
        let base = fp::join(&[source_dir, spec]);
        let p = self.find_file(&base);
        if p.is_empty() {
            return None;
        }
        self.register(&p)
    }

    /// Queues modules imported through tsconfig paths and repoints alias
    /// imports of app files copied under src/migrated.
    pub(crate) fn rewrite_alias(
        &mut self,
        src: &str,
        label: &str,
        target_dir: &str,
    ) -> (String, Vec<String>) {
        let mut rewrites = Vec::new();
        let out = ANY_SPECIFIER
            .replace_all(src, |c: &regex::Captures| {
                let whole = c[0].to_string();
                let (prefix, quote, spec, suffix) = (&c[1], &c[2], &c[3], &c[4]);
                if spec.starts_with('.') || spec.starts_with('/') || spec.contains(':') || spec == "next" || spec.starts_with("next/") {
                    return whole;
                }
                let (cands, outside) = self.cfg.candidates(spec);
                for cand in cands {
                    let p = self.find_file(&cand);
                    if p.is_empty() {
                        continue;
                    }
                    match self.register(&p) {
                        Some(to) if to != p => {
                            let rel = relative_specifier(target_dir, &to, spec);
                            rewrites.push(format!("import {spec} -> {rel}"));
                            return format!("{prefix}{quote}{rel}{suffix}");
                        }
                        _ => return whole,
                    }
                }
                if outside && self.outside.insert(spec.to_string()) {
                    self.manual.push(ManualItem::new(
                        label,
                        format!("tsconfig path alias for {spec} resolves outside the project root, so its next/* imports were not rewritten"),
                        "migrate that package by hand",
                    ));
                }
                self.note_workspace_package(spec, label);
                whole
            })
            .into_owned();
        (out, rewrites)
    }

    /// Reports a bare import that resolves to a symlinked workspace package
    /// whose sources import next/*.
    fn note_workspace_package(&mut self, spec: &str, label: &str) {
        let parts: Vec<&str> = spec.split('/').collect();
        let name = if spec.starts_with('@') && parts.len() >= 2 {
            format!("{}/{}", parts[0], parts[1])
        } else {
            parts[0].to_string()
        };
        if !self.bare.insert(name.clone()) {
            return;
        }
        let mut dir = self.root.clone();
        loop {
            let link = fp::join(&[&dir, "node_modules", &name]);
            if let Ok(st) = std::fs::symlink_metadata(&link) {
                if !st.file_type().is_symlink() {
                    return;
                }
                let Ok(real) = krate_diag::paths::canonicalize(&link) else {
                    return;
                };
                let real = real.to_string_lossy().into_owned();
                if krate_frontend::resolve::in_node_modules(&real) {
                    return;
                }
                let files = workspace_next_imports(&real);
                if !files.is_empty() {
                    let (shown, more) = if files.len() > 3 {
                        (&files[..3], ", ...")
                    } else {
                        (&files[..], "")
                    };
                    self.manual.push(ManualItem::new(
                        label,
                        format!(
                            "workspace package {name} imports next/* in {} file(s) ({}{more}); it is outside this project and was not rewritten",
                            files.len(),
                            shown.join(", ")
                        ),
                        "migrate the package's next/* imports by hand",
                    ));
                }
                return;
            }
            let parent = fp::dir(&dir);
            if parent == dir {
                return;
            }
            dir = parent;
        }
    }

    /// Rewrites every queued module and returns the planned files.
    pub(crate) fn drain(&mut self) -> Vec<PlannedFile> {
        let mut modules = Vec::new();
        while let Some(p) = self.queue.pop_front() {
            let Ok(data) = std::fs::read(join(&self.root, &p)) else {
                continue;
            };
            let text = String::from_utf8_lossy(&data).into_owned();
            let (mut src, mut rewrites, mut manual) = rewrite_next_source(&text, FileKind::Module);
            if src.contains("next/server") {
                let (s, r, m) = rewrite_api_server_source(&src);
                src = s;
                rewrites.extend(r);
                manual.extend(m);
            }
            let assets = self.assets.clone();
            let (s, rel_rewrites, _, _) = rewrite_relative_imports_with(
                &src,
                &p,
                &p,
                &assets,
                Some(&mut |dir: &str, spec: &str| self.resolve_relative(dir, spec)),
            );
            let (s, alias_rewrites) = self.rewrite_alias(&s, &p, &fp::dir(&p));
            rewrites.extend(rel_rewrites);
            rewrites.extend(alias_rewrites);
            for m in manual {
                self.manual
                    .push(ManualItem::new(&p, m, "review this file after migration"));
            }
            let mut f = PlannedFile::new(FileKind::Module, &p, &p).with_content(s);
            f.orig = Some(data);
            f.rewrites = rewrites;
            modules.push(f);
        }
        modules
    }
}

/// The import path from a directory to a project file, without the
/// extension unless the original specifier had one.
pub(crate) fn relative_specifier(from_dir: &str, to: &str, orig_spec: &str) -> String {
    let Ok(mut rel) = fp::rel(from_dir, to) else {
        return orig_spec.to_string();
    };
    if fp::ext(orig_spec).is_empty() {
        let ext = fp::ext(&rel).to_string();
        if matches!(
            ext.to_ascii_lowercase().as_str(),
            ".tsx" | ".ts" | ".jsx" | ".js" | ".mjs" | ".mts" | ".mdx" | ".md"
        ) {
            rel.truncate(rel.len() - ext.len());
        }
    }
    if !rel.starts_with('.') {
        rel = format!("./{rel}");
    }
    rel
}

/// Source files under dir that import next or next/*; the walk is bounded.
fn workspace_next_imports(dir: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut count = 0;
    walk(dir, &mut |rel, name, is_dir| {
        if is_dir {
            return if matches!(name, "node_modules" | "dist" | ".next" | ".git" | "build") {
                WalkStep::Skip
            } else {
                WalkStep::Continue
            };
        }
        count += 1;
        if count > 3000 {
            return WalkStep::Stop;
        }
        if !is_module_source(rel) {
            return WalkStep::Continue;
        }
        if let Ok(data) = std::fs::read(join(dir, rel))
            && NEXT_IMPORT_SPECIFIER.is_match(&String::from_utf8_lossy(&data))
        {
            found.push(rel.to_string());
        }
        WalkStep::Continue
    });
    found.sort();
    found
}

/// Drops in-place modules the rewrite passes left byte for byte unchanged.
pub(crate) fn prune_unchanged_modules(rep: &mut Report) {
    rep.files.retain(|f| {
        !(f.kind == FileKind::Module && f.orig.as_deref() == Some(f.content.as_slice()))
    });
}

/// The import aliases of tsconfig.json (or jsconfig.json).
#[derive(Clone, Debug, Default)]
pub(crate) struct TsAliases {
    root: String,
    base_url: String,
    paths_at: String,
    /// compilerOptions.paths in file order (Go iterates a map; ties between
    /// equally long prefixes resolve in file order here).
    paths: Vec<(String, Vec<String>)>,
}

struct TsLayer {
    base_url: String,
    paths: Option<Vec<(String, Vec<String>)>>,
    dir: String,
}

pub(crate) fn load_ts_aliases(root: &str) -> TsAliases {
    let mut a = TsAliases {
        root: root.to_string(),
        ..Default::default()
    };
    for name in ["tsconfig.json", "jsconfig.json"] {
        let path = join(root, name);
        if !file_exists(&path) {
            continue;
        }
        let (mut base_url, mut paths_dir) = (String::new(), String::new());
        let mut paths = Vec::new();
        for layer in read_ts_chain(&path, 0) {
            if !layer.base_url.is_empty() {
                base_url = layer.base_url;
            }
            if let Some(p) = layer.paths {
                paths = p;
                paths_dir = layer.dir;
            }
        }
        a.paths = paths;
        a.paths_at = if base_url.is_empty() {
            paths_dir
        } else {
            base_url.clone()
        };
        a.base_url = base_url;
        return a;
    }
    a
}

fn read_ts_chain(path: &str, depth: usize) -> Vec<TsLayer> {
    if depth > 5 {
        return Vec::new();
    }
    let Ok(data) = std::fs::read(path) else {
        return Vec::new();
    };
    let clean = strip_jsonc(&String::from_utf8_lossy(&data));
    let Ok(cfg) = krate_config::json::parse(clean.as_bytes()) else {
        return Vec::new();
    };
    if !matches!(cfg, Json::Object(_)) {
        return Vec::new();
    }
    let dir = fp::dir(path);
    let mut out = Vec::new();
    let parents: Vec<String> = match cfg.get("extends") {
        Some(Json::String(s)) => vec![s.clone()],
        Some(Json::Array(a)) if a.iter().all(|v| v.as_str().is_some()) => a
            .iter()
            .filter_map(|v| v.as_str())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    };
    for p in parents {
        if !p.starts_with('.') {
            continue;
        }
        let mut r = fp::join(&[&dir, &p]);
        if fp::ext(&r) != ".json" {
            r.push_str(".json");
        }
        out.extend(read_ts_chain(&r, depth + 1));
    }
    let opts = cfg.get("compilerOptions");
    let base_url = opts
        .and_then(|o| o.get("baseUrl"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let paths = match opts.and_then(|o| o.get("paths")) {
        Some(Json::Object(pairs)) => {
            let mut m: BTreeMap<String, usize> = BTreeMap::new();
            let mut list: Vec<(String, Vec<String>)> = Vec::new();
            for (k, v) in pairs {
                let targets: Vec<String> = match v {
                    Json::Array(a) => a
                        .iter()
                        .filter_map(|x| x.as_str())
                        .map(str::to_string)
                        .collect(),
                    _ => Vec::new(),
                };
                if let Some(&i) = m.get(k) {
                    list[i].1 = targets;
                } else {
                    m.insert(k.clone(), list.len());
                    list.push((k.clone(), targets));
                }
            }
            Some(list)
        }
        _ => None,
    };
    out.push(TsLayer {
        base_url: if base_url.is_empty() {
            String::new()
        } else {
            fp::join(&[&dir, base_url])
        },
        paths,
        dir,
    });
    out
}

impl TsAliases {
    /// Project-relative import bases for spec, best match first; the flag
    /// reports an alias that points beyond the project root.
    pub(crate) fn candidates(&self, spec: &str) -> (Vec<String>, bool) {
        let mut out = Vec::new();
        let mut outside = false;
        let mut add = |abs: String| {
            let Ok(rel) = fp::rel(&self.root, &abs) else {
                return;
            };
            if rel == ".." || rel.starts_with("../") {
                outside = true;
                return;
            }
            out.push(rel);
        };
        let mut best: Option<(&str, String, usize)> = None;
        for (key, _) in &self.paths {
            let best_len = best.as_ref().map_or(-1i64, |b| b.2 as i64);
            match key.find('*') {
                None => {
                    if key == spec && key.len() as i64 > best_len {
                        best = Some((key, String::new(), key.len()));
                    }
                }
                Some(star) => {
                    let (pre, suf) = (&key[..star], &key[star + 1..]);
                    if spec.len() >= pre.len() + suf.len()
                        && spec.starts_with(pre)
                        && spec.ends_with(suf)
                        && pre.len() as i64 > best_len
                    {
                        best = Some((
                            key,
                            spec[pre.len()..spec.len() - suf.len()].to_string(),
                            pre.len(),
                        ));
                    }
                }
            }
        }
        if let Some((key, star, _)) = best
            && let Some((_, targets)) = self.paths.iter().find(|(k, _)| k == key)
        {
            for t in targets {
                add(fp::join(&[&self.paths_at, &t.replacen('*', &star, 1)]));
            }
        }
        if !self.base_url.is_empty() {
            add(fp::join(&[&self.base_url, spec]));
        }
        (out, outside)
    }
}
