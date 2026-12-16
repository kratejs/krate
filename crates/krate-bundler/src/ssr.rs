//! Server rendering of Preact islands at build time.
//!
//! Islands whose props are all known at build time are rendered once per
//! build in Node: their modules are bundled for Node with Preact and a
//! vendored preact-render-to-string, and one script renders every island
//! instance and prints the HTML by placeholder key. An island that throws
//! (a browser-only package, say) stays client-only, and so do all of them
//! when Node is missing or the script fails; the build warns.

use std::collections::BTreeMap;
use std::process::Command;

use krate_diag::{Diagnostic, Severity};

use crate::app::{AppConfig, CompiledPage, preact_alias, write_file};
use crate::bundler::{BundleRequest, Bundler, EntryPoint, FileKind, Platform};
use crate::tiers::Tier;

/// preact-render-to-string 6.8.2 (MIT), the same copy the Go compiler
/// vendors; see assets/preact-render-to-string.LICENSE.
const RENDER_TO_STRING: &str = include_str!("../assets/preact-render-to-string.js");

fn warning(msg: impl Into<String>) -> Diagnostic {
    Diagnostic::error(msg)
        .with_code("KR8008")
        .with_severity(Severity::Warning)
}

/// Renders the Preact islands of the pages; HTML by placeholder key.
pub fn render_islands(
    cfg: &AppConfig,
    pages: &[CompiledPage],
    bundler: &dyn Bundler,
    tiers: &std::sync::Arc<crate::tiers::TierAnalyzer>,
) -> Result<BTreeMap<String, String>, Vec<Diagnostic>> {
    let jobs: Vec<_> = pages
        .iter()
        .flat_map(|p| p.islands.iter())
        .filter(|u| u.island.tier == Tier::Preact && !u.key.is_empty())
        .filter_map(|u| u.props.as_ref().map(|p| (u, p)))
        .collect();
    if jobs.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut req = BundleRequest::new(Platform::Node, &cfg.root);
    req.resolve_hook = Some(std::sync::Arc::new(crate::app::AliasHook(tiers.clone())));
    req.minify = false;
    req.alias = preact_alias();
    req.jsx_import_source = Some("preact".into());
    req.define = vec![("process.env.NODE_ENV".into(), "\"production\"".into())];
    req.virtual_modules
        .insert("preact-render-to-string".into(), RENDER_TO_STRING.into());
    let mut driver = String::from(
        "import { h } from \"preact\";\nimport render from \"preact-render-to-string\";\n",
    );
    let mut ids: Vec<&str> = Vec::new();
    for (u, _) in &jobs {
        if !ids.contains(&u.island.id.as_str()) {
            ids.push(&u.island.id);
            let m = format!("krate:island/{}.tsx", u.island.id);
            req.virtual_modules
                .insert(m.clone(), u.island.source.clone());
            driver.push_str(&format!("import I_{} from {m:?};\n", u.island.id));
        }
    }
    driver.push_str("const jobs = [\n");
    for (u, props) in &jobs {
        driver.push_str(&format!(
            "  [{:?}, () => I_{}, () => ({props})],\n",
            u.key, u.island.id
        ));
    }
    driver.push_str(
        "];\nconst out = {};\nfor (const [key, C, props] of jobs) {\n  try { out[key] = render(h(C(), props())); } catch (e) { out[key] = null; }\n}\nprocess.stdout.write(JSON.stringify(out));\n",
    );
    req.virtual_modules
        .insert("krate:island-ssr".into(), driver);
    req.entries = vec![EntryPoint {
        name: "island-ssr".into(),
        module: "krate:island-ssr".into(),
    }];
    req.entry_names = "[name].mjs".into();
    req.chunk_names = "[name]-[hash].mjs".into();
    let out = match bundler.bundle(&req) {
        Ok(o) => o,
        Err(e) => {
            let mut w = vec![warning(
                "Preact islands are rendered in the browser only: their server bundle failed",
            )];
            w.extend(e.into_iter().map(|d| d.with_severity(Severity::Warning)));
            return Err(w);
        }
    };
    let dir = cfg.root.join(".krate/island-ssr");
    let _ = std::fs::remove_dir_all(&dir);
    let mut entry = None;
    for f in &out.files {
        write_file(&dir.join(&f.path), &f.contents)?;
        if matches!(f.kind, FileKind::Entry { .. }) {
            entry = Some(dir.join(&f.path));
        }
    }
    let Some(entry) = entry else {
        return Err(vec![warning("the island server bundle has no entry")]);
    };
    let run = Command::new("node")
        .arg(&entry)
        .current_dir(&cfg.root)
        .output();
    let _ = std::fs::remove_dir_all(&dir);
    let output = match run {
        Ok(o) if o.status.success() => o,
        Ok(o) => {
            return Err(vec![warning(format!(
                "Preact islands are rendered in the browser only: {}",
                String::from_utf8_lossy(&o.stderr)
                    .lines()
                    .next()
                    .unwrap_or("node failed")
            ))]);
        }
        Err(e) => {
            return Err(vec![warning(format!(
                "Preact islands are rendered in the browser only (node: {e})"
            ))]);
        }
    };
    let map: BTreeMap<String, Option<String>> = serde_json::from_slice(&output.stdout)
        .map_err(|e| vec![warning(format!("island server render: {e}"))])?;
    let mut warnings = Vec::new();
    let mut html = BTreeMap::new();
    for (k, v) in map {
        match v {
            Some(v) => {
                html.insert(k, v);
            }
            None => warnings.push(k),
        }
    }
    let _ = warnings;
    Ok(html)
}
