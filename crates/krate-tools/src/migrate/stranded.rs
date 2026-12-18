//! Imports of files the migration moves aside (Go's stranded.go) and
//! references from elsewhere in the workspace (outsiderefs.go).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::gojson::go_quote;
use super::localmodules::{MODULE_EXTS, load_ts_aliases, relative_specifier};
use super::packagedeps::{WalkStep, walk};
use super::skip_dir;
use super::types::{FileKind, ManualItem, PlannedFile, Report, Severity};
use super::util::{file_exists, fp, join, re};

re!(
    STRANDED_SPECIFIER,
    r#"(\bfrom\s*|\bimport\s*\(\s*|\bimport\s+|\brequire\s*\(\s*|\b(?:vi|jest)\.(?:mock|doMock|unmock|importActual|requireActual)\s*\(\s*)(["'])([^"'\r\n]+)(["'])"#
);
re!(
    MOVED_PATH_LITERAL,
    "[\"'`]((?:\\./)?[A-Za-z0-9_@()\\[\\].-]+/[^\"'`\\s$*{}]+\\.[A-Za-z0-9]+)[\"'`]"
);
re!(IMPORTS_PROXY_NAME, r"\bproxy\b");
re!(IMPORTS_CONFIG_NAME, r"\bconfig\b");

fn stranded_script_ext(ext: &str) -> bool {
    matches!(
        ext,
        ".ts" | ".tsx" | ".js" | ".jsx" | ".mjs" | ".cjs" | ".mts" | ".cts"
    )
}

/// Go's path.Clean on a slash path.
fn clean(p: &str) -> String {
    fp::clean(p)
}

/// Fixes project files that stay in place but import a file the migration
/// moves aside.
pub(crate) fn rewrite_stranded_imports(abs: &str, rep: &mut Report) {
    if rep.move_aside.is_empty() {
        return;
    }
    let trees = rep.move_aside.clone();
    let moved = |rel: &str| {
        trees
            .iter()
            .any(|t| rel == t || rel.starts_with(&format!("{t}/")))
    };
    let mut kept = HashSet::new();
    let mut planned = HashSet::new();
    let mut replacement: HashMap<String, usize> = HashMap::new();
    for (i, f) in rep.files.iter().enumerate() {
        if f.kind == FileKind::Stub {
            kept.insert(f.target.clone());
            continue;
        }
        if f.source.is_empty() {
            continue;
        }
        planned.insert(f.source.clone());
        if !replacement.contains_key(&f.source) && f.source != f.target {
            replacement.insert(f.source.clone(), i);
        }
    }
    let aliases = load_ts_aliases(abs);
    let resolve = |dir: &str, spec: &str| -> String {
        let bases: Vec<String> = if spec.starts_with("./") || spec.starts_with("../") {
            vec![fp::join(&[dir, spec])]
        } else {
            aliases.candidates(spec).0
        };
        for base in bases {
            let base = clean(&base);
            if base == "." || base == ".." || base.starts_with("../") {
                continue;
            }
            let mut tries = vec![base.clone()];
            tries.extend(MODULE_EXTS.iter().map(|e| format!("{base}{e}")));
            tries.extend(MODULE_EXTS.iter().map(|e| format!("{base}/index{e}")));
            let e = fp::ext(&base);
            if matches!(e, ".js" | ".jsx" | ".mjs") {
                let stem = &base[..base.len() - e.len()];
                tries.extend([".ts", ".tsx", ".mts"].iter().map(|x| format!("{stem}{x}")));
            }
            for t in tries {
                if std::fs::metadata(join(abs, &t))
                    .map(|m| m.is_file())
                    .unwrap_or(false)
                {
                    return t;
                }
            }
        }
        String::new()
    };
    let mut importers = Vec::new();
    walk(abs, &mut |rel, name, is_dir| {
        if is_dir {
            return if skip_dir(name) || moved(rel) {
                WalkStep::Skip
            } else {
                WalkStep::Continue
            };
        }
        if stranded_script_ext(&fp::ext(rel).to_ascii_lowercase())
            && !planned.contains(rel)
            && !moved(rel)
        {
            importers.push(rel.to_string());
        }
        WalkStep::Continue
    });
    importers.sort();
    let mut alias_proxy = BTreeSet::new();
    let mut new_files = Vec::new();
    let mut infos = Vec::new();
    let mut manual_all = Vec::new();
    for importer in importers {
        let Ok(data) = std::fs::read(join(abs, &importer)) else {
            continue;
        };
        let src = String::from_utf8_lossy(&data).into_owned();
        let dir = fp::dir(&importer);
        let mut rewrites = Vec::new();
        let mut manual = Vec::new();
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        let specs: Vec<(usize, usize, usize)> = STRANDED_SPECIFIER
            .captures_iter(&src)
            .filter_map(|c| {
                let g = c.get(3)?;
                Some((c.get(0)?.start(), g.start(), g.end()))
            })
            .collect();
        for &(m0, s, e) in &specs {
            let spec = &src[s..e];
            let hit = resolve(&dir, spec);
            if hit.is_empty() || !moved(&hit) || kept.contains(&hit) {
                continue;
            }
            let Some(&idx) = replacement.get(&hit) else {
                manual.push(ManualItem::new(
                    &importer,
                    format!("{importer} imports {spec}, which is not migrated and moves to the backup ({hit})"),
                    "restore the file from the backup or point the import at a file the migrated app has",
                ));
                continue;
            };
            let target = &rep.files[idx];
            let new_spec = relative_specifier(&dir, &target.target, spec);
            if new_spec == spec {
                continue;
            }
            if target.kind == FileKind::Middleware {
                let clause = import_clause(&src, m0);
                if IMPORTS_PROXY_NAME.is_match(clause) && fp::base(&hit).starts_with("proxy.") {
                    alias_proxy.insert(idx);
                }
                if IMPORTS_CONFIG_NAME.is_match(clause) {
                    manual.push(ManualItem::new(
                        &importer,
                        format!("{importer} imports config from {spec}, but the generated {} applies the matcher itself and does not export config", target.target),
                        "drop the config import, or read the matcher from the original file in the backup",
                    ));
                }
            }
            rewrites.push(format!(
                "import {spec} -> {new_spec} ({hit} moved to {})",
                target.target
            ));
            edits.push((s, e, new_spec));
        }
        for c in MOVED_PATH_LITERAL.captures_iter(&src) {
            let Some(g) = c.get(1) else { continue };
            let in_import = specs
                .iter()
                .any(|&(_, s, e)| g.start() >= s && g.end() <= e);
            let lit = g.as_str();
            let rel = clean(lit);
            if in_import || !moved(&rel) || kept.contains(&rel) {
                continue;
            }
            let Some(&idx) = replacement.get(&rel) else {
                manual.push(ManualItem::new(
                    &importer,
                    format!("{importer} refers to the path {}, which is inside a Next route tree that moves to the backup", go_quote(lit)),
                    "point it at the file's new location under src/ (migrated app files are copied to src/migrated/)",
                ));
                continue;
            };
            let target = rep.files[idx].target.clone();
            let to = if lit.starts_with("./") {
                format!("./{target}")
            } else {
                target.clone()
            };
            rewrites.push(format!(
                "path {} -> {} ({rel} moved to {target})",
                go_quote(lit),
                go_quote(&to)
            ));
            edits.push((g.start(), g.end(), to));
        }
        manual_all.extend(manual);
        if rewrites.is_empty() {
            continue;
        }
        edits.sort_by_key(|e| e.0);
        let mut out = String::new();
        let mut last = 0;
        for (s, e, text) in &edits {
            out.push_str(&src[last..*s]);
            out.push_str(text);
            last = *e;
        }
        out.push_str(&src[last..]);
        infos.push(format!(
            "{importer}: {} import(s) of moved files now point at their new location",
            rewrites.len()
        ));
        let mut f = PlannedFile::new(FileKind::Module, &importer, &importer).with_content(out);
        f.orig = Some(data);
        f.rewrites = rewrites;
        new_files.push(f);
    }
    rep.manual.extend(manual_all);
    rep.files.extend(new_files);
    rep.info.extend(infos);
    for idx in alias_proxy {
        let mw = &mut rep.files[idx];
        if mw.text().contains("export { middleware as proxy }") {
            continue;
        }
        mw.content.extend_from_slice(b"\n// Kept so files that import proxy from the old proxy module keep working.\nexport { middleware as proxy };\n");
        mw.rewrites.push(
            "exported middleware under the name proxy for importers of the old proxy file".into(),
        );
    }
}

/// The text from the import keyword before pos up to pos.
fn import_clause(src: &str, pos: usize) -> &str {
    match src[..pos].rfind("import") {
        Some(start) if pos - start <= 600 => &src[start..pos],
        _ => "",
    }
}

re!(OUTSIDE_REF_SPEC, r#"["'(](\.{1,2}/[^"'()\s?#]+)"#);
re!(
    DEFAULT_EXPORT,
    r"(?m)^\s*export\s+default\b|export\s*\{[^}]*\bas\s+default\b"
);

fn outside_ref_ext(ext: &str) -> bool {
    matches!(
        ext,
        ".css"
            | ".scss"
            | ".sass"
            | ".less"
            | ".ts"
            | ".tsx"
            | ".js"
            | ".jsx"
            | ".mjs"
            | ".cjs"
            | ".mts"
            | ".cts"
            | ".html"
    )
}

/// The nearest ancestor of dir that declares a pnpm or package.json
/// workspace, or "".
pub(crate) fn workspace_root(dir: &str) -> String {
    let mut d = fp::dir(dir);
    while d != fp::dir(&d) {
        if file_exists(join(&d, "pnpm-workspace.yaml")) {
            return d;
        }
        if let Ok(data) = std::fs::read_to_string(join(&d, "package.json")) {
            if data.contains("\"workspaces\"") {
                return d;
            }
        }
        d = fp::dir(&d);
    }
    String::new()
}

/// Reports files elsewhere in the workspace that point into a route tree
/// Apply moves aside; the old path keeps a stub.
pub(crate) fn warn_outside_references(abs: &str, tree: &str, rep: &mut Report) {
    let ws_root = workspace_root(abs);
    if ws_root.is_empty() {
        return;
    }
    let tree_abs = join(abs, tree);
    let mut in_tree = HashSet::new();
    walk(&tree_abs, &mut |rel, _, is_dir| {
        if !is_dir {
            in_tree.insert(join(&tree_abs, rel));
        }
        WalkStep::Continue
    });
    if in_tree.is_empty() {
        return;
    }
    let new_path: HashMap<String, String> = rep
        .files
        .iter()
        .filter(|f| !f.source.is_empty())
        .map(|f| (join(abs, &f.source), f.target.clone()))
        .collect();
    let mut refs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut count = 0;
    let abs_rel = fp::rel(&ws_root, abs).unwrap_or_default();
    walk(&ws_root, &mut |rel, name, is_dir| {
        if is_dir {
            if matches!(
                name,
                "node_modules" | "dist" | ".next" | ".git" | ".krate" | "build" | ".turbo"
            ) || rel == abs_rel
            {
                return WalkStep::Skip;
            }
            return WalkStep::Continue;
        }
        if !outside_ref_ext(&fp::ext(rel).to_ascii_lowercase()) {
            return WalkStep::Continue;
        }
        count += 1;
        if count > 5000 {
            return WalkStep::Stop;
        }
        let p = join(&ws_root, rel);
        let Ok(data) = std::fs::read(&p) else {
            return WalkStep::Continue;
        };
        let text = String::from_utf8_lossy(&data);
        for c in OUTSIDE_REF_SPEC.captures_iter(&text) {
            let Some(g) = c.get(1) else { continue };
            let hit = resolve_in_tree(&fp::dir(&p), g.as_str(), &in_tree);
            if hit.is_empty() {
                continue;
            }
            let line = 1 + text[..g.start()].matches('\n').count();
            refs.entry(hit).or_default().push(format!("{rel}:{line}"));
        }
        WalkStep::Continue
    });
    for (hit, mut r) in refs {
        r.sort();
        let moved = new_path.get(&hit).cloned().unwrap_or_default();
        plan_outside_stub(abs, &hit, &r, &moved, rep);
    }
}

fn plan_outside_stub(abs: &str, hit: &str, refs: &[String], moved: &str, rep: &mut Report) {
    let old = fp::rel(abs, hit).unwrap_or_default();
    let ext = fp::ext(&old).to_ascii_lowercase();
    let why = if refs.len() > 1 {
        format!("{} (+{} more)", refs[0], refs.len() - 1)
    } else {
        refs[0].clone()
    };
    let moved_content: Vec<u8> = if moved.is_empty() {
        Vec::new()
    } else {
        rep.files
            .iter()
            .rev()
            .find(|f| f.target == moved)
            .map(|f| f.content.clone())
            .unwrap_or_default()
    };
    let rel = if moved.is_empty() {
        String::new()
    } else {
        relative_specifier(&fp::dir(&old), moved, &old)
    };
    if !moved.is_empty() && ext == ".css" {
        let mut f = PlannedFile::new(FileKind::Stub, "", &old).with_content(format!(
            "/* Kept so {} keeps working; the file moved to {moved}. */\n@import '{rel}';\n",
            refs[0]
        ));
        f.rewrites.push(format!("stub that imports {moved}"));
        rep.files.push(f);
        rep.note(format!(
            "kept {old} as a stub that imports the moved file, because {why} references it"
        ));
        return;
    }
    if !moved.is_empty()
        && matches!(
            ext.as_str(),
            ".ts" | ".tsx" | ".js" | ".jsx" | ".mjs" | ".mts"
        )
    {
        let mut spec = rel.clone();
        if matches!(ext.as_str(), ".ts" | ".tsx" | ".jsx") {
            let e = fp::ext(&spec).to_string();
            spec.truncate(spec.len() - e.len());
        }
        let mut body = format!(
            "// Kept so {} keeps working; the module moved to {moved}.\nexport * from '{spec}';\n",
            refs[0]
        );
        if DEFAULT_EXPORT.is_match(&String::from_utf8_lossy(&moved_content)) {
            body.push_str(&format!("export {{ default }} from '{spec}';\n"));
        }
        let mut f = PlannedFile::new(FileKind::Stub, "", &old).with_content(body);
        f.rewrites.push(format!("stub that re-exports {moved}"));
        rep.files.push(f);
        rep.note(format!(
            "kept {old} as a stub that re-exports the moved file, because {why} references it"
        ));
        return;
    }
    let Ok(data) = std::fs::read(hit) else {
        rep.manual(
            &old,
            format!(
                "{why} references {old}, which is outside this project and moves to the backup"
            ),
            "copy the file to where the other package expects it",
        );
        return;
    };
    let mut f = PlannedFile::new(FileKind::Stub, "", &old).with_content(data);
    f.rewrites.push(format!("copy kept for {}", refs[0]));
    rep.files.push(f);
    rep.manual.push(ManualItem {
        source: old.clone(),
        reason: format!("{why} references {old} from outside this project; a copy stays at the old path and the migrated app does not use it"),
        hint: "point the reference at a file the migrated app also uses, or keep the copy in sync by hand".into(),
        severity: Severity::Advisory,
    });
}

fn resolve_in_tree(dir: &str, spec: &str, in_tree: &HashSet<String>) -> String {
    let base = fp::join(&[dir, spec]);
    if in_tree.contains(&base) {
        return base;
    }
    for ext in [".ts", ".tsx", ".js", ".jsx", ".mjs", ".css"] {
        let a = format!("{base}{ext}");
        if in_tree.contains(&a) {
            return a;
        }
        let b = fp::join(&[&base, &format!("index{ext}")]);
        if in_tree.contains(&b) {
            return b;
        }
    }
    String::new()
}
