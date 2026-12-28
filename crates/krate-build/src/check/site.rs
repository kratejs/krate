//! Checks over a built site: the project's check config and the pages of
//! an output directory with their weights.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use krate_config::Config;
use krate_config::checks::CheckConfig;

use super::Page;
use crate::BuildReport;

/// The project's check config. Without a `checks` key the gates are off,
/// unless `defaults` asks for the built-in rules (`krate check`).
pub fn config(config: &Config, root: &Path, defaults: bool) -> Result<CheckConfig, String> {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let root_s = root.to_string_lossy();
    let mut cfg =
        krate_config::checks::from_map(config.checks.0.as_ref(), &root_s, Some(env.clone()))
            .map_err(|e| format!("checks config: {e}"))?;
    if defaults && config.checks.0.is_none() {
        cfg = CheckConfig::default_config();
        cfg.root = root_s.into_owned();
        cfg.env = Some(env);
    }
    for m in &mut cfg.custom {
        if !m.is_empty() && !Path::new(m.as_str()).is_absolute() {
            *m = root.join(m.as_str()).to_string_lossy().into_owned();
        }
    }
    Ok(cfg)
}

fn size(p: &Path) -> i64 {
    std::fs::metadata(p).map_or(0, |m| i64::try_from(m.len()).unwrap_or(i64::MAX))
}

/// Every `index.html` of the output in directory walk order (entries by
/// name, as Go's filepath.WalkDir), skipping asset directories. Sources
/// and weights come from the build when it has the page.
pub fn pages(out: &Path, report: Option<&BuildReport>) -> Vec<Page> {
    match report {
        Some(r) => pages_of(out, &r.app.pages, &r.routes),
        None => pages_of(out, &[], &[]),
    }
}

/// [`pages`] with the build's pages and routes.
pub fn pages_of(
    out: &Path,
    built: &[krate_bundler::BuiltPage],
    routes: &[crate::BuiltRoute],
) -> Vec<Page> {
    let mut files = Vec::new();
    walk(out, out, &mut files);
    let built: BTreeMap<&str, &krate_bundler::BuiltPage> =
        built.iter().map(|p| (p.html_file.as_str(), p)).collect();
    let sources: BTreeMap<&str, &str> = routes
        .iter()
        .map(|r| (r.html_file.as_str(), r.source.as_str()))
        .collect();
    files
        .into_iter()
        .filter_map(|(rel, path)| {
            let html = std::fs::read_to_string(&path).ok()?;
            let dir = rel
                .strip_suffix("index.html")
                .unwrap_or("")
                .trim_end_matches('/');
            let route = format!("/{dir}");
            let mut page = Page {
                route,
                source: sources
                    .get(rel.as_str())
                    .map_or_else(String::new, |s| (*s).to_owned()),
                html,
                ..Page::default()
            };
            if let Some(b) = built.get(rel.as_str()) {
                let sum = |list: &[String]| list.iter().map(|s| size(&out.join(s))).sum::<i64>();
                page.js_bytes = sum(&b.scripts);
                page.hydration_bytes = b.scripts.first().map_or(0, |s| size(&out.join(s)));
                page.island_bytes = sum(&b.island_scripts);
                page.css_bytes = sum(&b.stylesheets);
            }
            Some(page)
        })
        .collect()
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name();
        let path = e.path();
        let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
        if is_dir {
            if matches!(
                name.to_str(),
                Some("chunks" | "_krate" | "node_modules" | ".krate")
            ) {
                continue;
            }
            walk(root, &path, out);
        } else if name == "index.html" {
            let rel = path
                .strip_prefix(root)
                .map(|p| {
                    p.components()
                        .map(|c| c.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .unwrap_or_default();
            out.push((rel, path));
        }
    }
}

/// A relative path with `/` separators.
pub fn site_rel(p: &Path) -> String {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}
