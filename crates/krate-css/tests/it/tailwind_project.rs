//! End-to-end Tailwind parity on whole projects: the build's sequence
//! (projectUsesTailwind, processCSSDirectives per page stylesheet,
//! tailwindCSS, the global-sheet directive pass and minification) run on a
//! project and compared with the Go dump of the same sequence
//! (scripts/tailwind_zz_project_test.go.txt, scripts/regen-tailwind.sh).
//!
//! The committed goldens cover examples/ and packages/web. Another project
//! is compared with
//!   KRATE_TW_PROJECT=<dir> KRATE_TW_PROJECT_OUT=<go dump> \
//!     cargo test -p krate-css --test it tailwind_project::external -- --ignored
//! after `KRATE_TW_PROJECT=<dir> KRATE_TW_PROJECT_OUT=<go dump> scripts/regen-tailwind.sh`.
//! KRATE_TW_FORCE=1 (on both runs) turns Tailwind on for a project that does
//! not use it, to compare and time the scanner there.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use krate_css::tailwind::config::{TailwindOptions, reset_generate_memo};
use krate_css::tailwind::*;
use krate_css::tw_shared::{absolutize_source_paths, with_properties_fallback};
use krate_css::{minify, remove_duplicate_declarations};
use krate_frontend::resolve::fpath;
use serde_json::{Value, json};

const SKIP: &[&str] = &[
    "node_modules",
    ".git",
    ".krate",
    "dist",
    "out",
    "build",
    ".next",
    "coverage",
    "public",
];
const SOURCE_EXTS: &[&str] = &[
    ".tsx", ".jsx", ".ts", ".js", ".mdx", ".md", ".html", ".mjs", ".cjs",
];

fn walk(root: &str, out_dir: &str, keep: &dyn Fn(&str) -> bool) -> Vec<String> {
    let out_abs = if !out_dir.is_empty() && !fpath::is_abs(out_dir) {
        fpath::join2(root, out_dir)
    } else {
        out_dir.to_string()
    };
    fn rec(
        path: &str,
        root: &str,
        out_abs: &str,
        keep: &dyn Fn(&str) -> bool,
        acc: &mut Vec<String>,
    ) {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        if meta.is_dir() {
            let name = fpath::base(path);
            if path != root && (SKIP.contains(&name.as_str()) || path == out_abs) {
                return;
            }
            let Ok(rd) = std::fs::read_dir(path) else {
                return;
            };
            let mut names: Vec<String> = rd
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            for n in names {
                rec(&fpath::join2(path, &n), root, out_abs, keep, acc);
            }
            return;
        }
        if meta.file_type().is_file() && keep(path) {
            acc.push(path.to_string());
        }
    }
    let mut acc = Vec::new();
    rec(root, root, &out_abs, keep, &mut acc);
    acc.sort();
    acc
}

/// walkProjectCSS + projectUsesTailwind (internal/build/tailwindwarn.go).
fn project_uses_tailwind(root: &str, out_dir: &str) -> bool {
    let out_abs = if !out_dir.is_empty() && !fpath::is_abs(out_dir) {
        let wd = std::env::current_dir().unwrap();
        fpath::join2(&wd.to_string_lossy(), out_dir)
    } else {
        out_dir.to_string()
    };
    fn rec(path: &str, root: &str, out_abs: &str) -> Option<bool> {
        let meta = std::fs::symlink_metadata(path).ok()?;
        if meta.is_dir() {
            let name = fpath::base(path);
            if path != root
                && (matches!(name.as_str(), "node_modules" | ".git" | ".krate") || path == out_abs)
            {
                return Some(false);
            }
            let mut names: Vec<String> = std::fs::read_dir(path)
                .ok()?
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            for n in names {
                if rec(&fpath::join2(path, &n), root, out_abs) == Some(true) {
                    return Some(true);
                }
            }
            return Some(false);
        }
        if !path.ends_with(".css") {
            return Some(false);
        }
        let data = std::fs::read(path).ok()?;
        Some(!tailwind_directive_use(&String::from_utf8_lossy(&data)).is_empty())
    }
    rec(root, root, &out_abs) == Some(true)
}

#[derive(Default, Clone)]
struct PageInfo {
    dirs: Option<TailwindDirectives>,
    extras: Vec<String>,
}

struct Builder {
    root: String,
    opts: TailwindOptions,
    pages: BTreeMap<String, PageInfo>,
}

impl Builder {
    fn parse_tailwind_directives(&self, css_text: &str) -> Option<TailwindDirectives> {
        if !css_text.contains('@') && !css_text.contains("var(") {
            return None;
        }
        let mut d = TailwindDirectives::new(&self.root);
        d.add(css_text, &self.root);
        Some(d)
    }

    /// processCSSDirectives with Tailwind enabled and no page context.
    fn process_css_directives(&self, css_text: &str) -> (String, PageInfo) {
        let mut info = PageInfo {
            dirs: self.parse_tailwind_directives(css_text),
            ..Default::default()
        };
        let css_text = strip_tailwind_directives(css_text);
        if !css_text.contains("@apply") && !css_text.contains("@variant") {
            return (css_text, info);
        }
        let mut opts = self.opts.clone();
        opts.source_files.clear();
        let mut g = TailwindGenerator::new();
        g.merge_config(Some(&load_tailwind_config_with_options(&self.root, &opts)));
        let mut dirs = scan_tailwind_directives(&self.root, &opts);
        dirs.merge_from(info.dirs.as_ref());
        dirs.apply_to(&mut g.theme);
        g.theme.live_vars = dirs.live_vars(&g.theme);
        let (out, _) = g.expand_apply(&css_text);
        info.extras = split_top_level_blocks(&g.keyframes_css());
        (out, info)
    }

    fn set_tailwind_page(&mut self, page: &str, info: PageInfo) {
        if info.dirs.is_none() && info.extras.is_empty() {
            self.pages.remove(page);
            return;
        }
        self.pages.insert(page.to_string(), info);
    }
}

fn split_top_level_blocks(text: &str) -> Vec<String> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let (mut depth, mut start) = (0i64, 0);
    for i in 0..b.len() {
        match b[i] {
            b'{' => depth += 1,
            b'}' => {
                if depth > 0 {
                    depth -= 1;
                }
                if depth == 0 {
                    let blk = text[start..i + 1].trim();
                    if !blk.is_empty() {
                        out.push(blk.to_string());
                    }
                    start = i + 1;
                }
            }
            _ => {}
        }
    }
    out
}

fn append_missing_blocks(sheet: &str, blocks: &[String]) -> String {
    let mut sheet = sheet.to_string();
    let mut seen = std::collections::HashSet::new();
    let compact: String = sheet.split_whitespace().collect();
    for blk in blocks {
        let head = &blk[..blk.find('{').map_or(0, |i| i + 1)];
        let key: String = head.split_whitespace().collect();
        if seen.contains(&key) || compact.contains(&key) {
            continue;
        }
        seen.insert(key);
        if !sheet.is_empty() && !sheet.ends_with('\n') {
            sheet.push('\n');
        }
        sheet.push_str(blk);
        sheet.push('\n');
    }
    sheet
}

fn rel(base: &str, root: &str, p: &str) -> String {
    if !base.is_empty()
        && let Ok(r) = fpath::rel(base, p)
        && !r.starts_with("..")
    {
        return fpath::to_slash(&r);
    }
    if let Ok(r) = fpath::rel(root, p)
        && !r.starts_with("..")
    {
        return format!("<root>/{}", fpath::to_slash(&r));
    }
    p.to_string()
}

fn strs(v: Vec<String>) -> Value {
    if v.is_empty() { Value::Null } else { json!(v) }
}

/// Runs the build's Tailwind sequence on root; the JSON has the shape of
/// the Go dump. The second value is the scan+generate time in ms.
fn project_dump(root: &str, base: &str) -> (Value, f64) {
    let root = fpath::clean(&std::path::absolute(root).unwrap().to_string_lossy());
    let mut res = serde_json::Map::new();
    let (cfg, _) = krate_config::load_with(&root, &krate_config::LoadOptions::default());
    let cfg = match cfg {
        Ok(c) => c,
        Err(e) => {
            res.insert("config_error".into(), json!(e.to_string()));
            return (Value::Object(res), 0.0);
        }
    };
    let uses = project_uses_tailwind(&root, &cfg.out_dir);
    res.insert("uses_tailwind".into(), json!(uses));
    let tw = &cfg.tailwind;
    let force = std::env::var("KRATE_TW_FORCE").is_ok_and(|v| v == "1");
    let enabled = force || tw.enabled || (!tw.enabled_set && uses);
    res.insert("enabled".into(), json!(enabled));
    if !enabled {
        return (Value::Object(res), 0.0);
    }
    let mut b = Builder {
        root: root.clone(),
        opts: TailwindOptions {
            scan_dirs: tw.scan_dirs.clone(),
            content_overrides: tw.content.clone(),
            preflight: tw.preflight,
            preflight_set: tw.preflight_set,
            strict: tw.strict,
            dark_mode: tw.dark_mode.clone(),
            execute_config: tw.execute_config,
            source_files: Vec::new(),
            scan_session: Default::default(),
        },
        pages: BTreeMap::new(),
    };
    let mut pages = Vec::new();
    for p in walk(&root, &cfg.out_dir, &|p| p.ends_with(".css")) {
        let Ok(data) = std::fs::read(&p) else {
            continue;
        };
        let text = absolutize_source_paths(&String::from_utf8_lossy(&data), &fpath::dir(&p));
        let (o, info) = b.process_css_directives(&text);
        pages.push(json!({
            "path": rel(base, &root, &p),
            "out": o,
            "min": minify(&o),
            "extras": strs(info.extras.clone()),
        }));
        b.set_tailwind_page(&p, info);
    }
    res.insert("pages".into(), Value::Array(pages));
    let sources = walk(&root, &cfg.out_dir, &|p| {
        SOURCE_EXTS.contains(&fpath::ext(p).to_lowercase().as_str())
    });

    reset_generate_memo();
    let start = Instant::now();
    let mut opts = b.opts.clone();
    opts.source_files = sources
        .iter()
        .filter(|f| !fpath::to_slash(f).contains("/node_modules/"))
        .cloned()
        .collect();
    let tw_cfg = load_tailwind_config_with_options(&root, &opts);
    let mut d = TailwindDirectives::new(&root);
    let mut extras = Vec::new();
    for info in b.pages.values() {
        if let Some(pd) = &info.dirs {
            d.merge_from(Some(pd));
        }
        extras.extend(info.extras.iter().cloned());
    }
    d.merge_from(Some(&scan_tailwind_directives(&root, &opts)));
    let r = generate_tailwind_directives(&root, Some(&tw_cfg), &opts, Some(&mut d));
    let elapsed = start.elapsed().as_secs_f64() * 1000.0;
    let mut sheet = append_missing_blocks(&r.css, &extras);
    if !extras.is_empty() {
        sheet = with_properties_fallback(&sheet);
    }
    res.insert(
        "source_files".into(),
        json!(
            opts.source_files
                .iter()
                .map(|f| rel(base, &root, f))
                .collect::<Vec<_>>()
        ),
    );
    res.insert("scan_dirs".into(), strs(opts.scan_dirs.clone()));
    res.insert("content".into(), strs(opts.content_overrides.clone()));
    res.insert("preflight".into(), json!(opts.preflight));
    res.insert("raw".into(), json!(r.css));
    res.insert("unknown".into(), strs(r.unknown));
    res.insert("dropped".into(), strs(r.dropped));
    res.insert("warnings".into(), strs(r.warnings));
    res.insert("extras".into(), strs(extras));
    res.insert("sheet".into(), json!(sheet));
    let (global, _) = b.process_css_directives(&sheet);
    res.insert("min".into(), json!(minify(&global)));
    res.insert(
        "dedupe".into(),
        json!(remove_duplicate_declarations(&global)),
    );
    res.insert("global".into(), json!(global));
    (Value::Object(res), elapsed)
}

/// Compares the fields of two dumps; returns the differing keys with sizes.
fn compare(got: &Value, want: &Value) -> Vec<String> {
    let mut diffs = Vec::new();
    let empty = serde_json::Map::new();
    let g = got.as_object().unwrap_or(&empty);
    let w = want.as_object().unwrap_or(&empty);
    let mut keys: Vec<&String> = g.keys().chain(w.keys()).collect();
    keys.sort();
    keys.dedup();
    for k in keys {
        if k == "elapsed_ms" {
            continue;
        }
        let (gv, wv) = (
            g.get(k).unwrap_or(&Value::Null),
            w.get(k).unwrap_or(&Value::Null),
        );
        if gv != wv {
            diffs.push(format!(
                "{k}: go {} bytes, rust {} bytes",
                wv.to_string().len(),
                gv.to_string().len()
            ));
        }
    }
    diffs
}

fn first_diff(a: &str, b: &str) -> String {
    let i = a
        .bytes()
        .zip(b.bytes())
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()));
    let lo = i.saturating_sub(120);
    format!(
        "at byte {i}:\n  go:   {:?}\n  rust: {:?}",
        a.get(lo..(i + 120).min(a.len())).unwrap_or(""),
        b.get(lo..(i + 120).min(b.len())).unwrap_or("")
    )
}

fn check(root: &str, golden: &str, base: &str, show: bool) -> (f64, f64) {
    let mut want: Value = serde_json::from_str(&std::fs::read_to_string(golden).unwrap()).unwrap();
    let (mut got, elapsed) = project_dump(root, base);
    // Builds write these and git ignores them: a fresh checkout has none.
    for v in [&mut got, &mut want] {
        if let Some(files) = v.get_mut("source_files").and_then(Value::as_array_mut) {
            files.retain(|f| {
                let f = f.as_str().unwrap_or("");
                !f.ends_with("/krate-env.d.ts") && !f.ends_with("/krate-content.d.ts")
            });
        }
    }
    let diffs = compare(&got, &want);
    if !diffs.is_empty() {
        let mut msg = diffs.join("\n");
        if show {
            for k in ["raw", "sheet", "global", "min"] {
                if let (Some(g), Some(w)) = (got[k].as_str(), want[k].as_str())
                    && g != w
                {
                    msg.push_str(&format!("\n{k} {}", first_diff(w, g)));
                }
            }
        }
        panic!("{root}: differs from Go:\n{msg}");
    }
    (elapsed, want["elapsed_ms"].as_f64().unwrap_or(0.0))
}

fn repo_dir() -> String {
    fpath::clean(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .to_string_lossy(),
    )
}

fn fixture(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/tailwind/projects")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

#[test]
fn examples_matches_go() {
    let repo = repo_dir();
    check(
        &fpath::join2(&repo, "examples"),
        &fixture("examples.json"),
        &repo,
        true,
    );
}

#[test]
fn web_matches_go() {
    let repo = repo_dir();
    check(
        &fpath::join2(&repo, "packages/web"),
        &fixture("web.json"),
        &repo,
        true,
    );
}

/// Compares a project outside the repository with its Go dump. Prints only
/// match/mismatch, the differing keys with sizes and the timings, so the
/// output never carries project content unless KRATE_TW_SHOW=1.
#[test]
#[ignore]
fn external() {
    let (Ok(root), Ok(out)) = (
        std::env::var("KRATE_TW_PROJECT"),
        std::env::var("KRATE_TW_PROJECT_OUT"),
    ) else {
        panic!("set KRATE_TW_PROJECT and KRATE_TW_PROJECT_OUT");
    };
    let show = std::env::var("KRATE_TW_SHOW").is_ok_and(|v| v == "1");
    let (rust_ms, go_ms) = check(&root, &out, &repo_dir(), show);
    eprintln!("match; scan+generate: rust {rust_ms:.1} ms, go {go_ms:.1} ms");
}
