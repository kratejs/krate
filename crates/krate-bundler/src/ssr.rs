//! Server rendering of Preact islands at build time.
//!
//! Islands whose props are all known at build time are rendered once per
//! build in Node: their modules are bundled for Node with Preact and a
//! vendored preact-render-to-string, and one script renders every island
//! instance and writes the HTML by placeholder key to a result file. An
//! island that throws (a browser-only package, say) stays client-only with
//! a warning naming its error, and so do all of them when Node is missing,
//! the script fails or it runs past its deadline.
//!
//! Protocol: the result goes to a file named on the command line, never
//! to stdout, so whatever a package prints cannot corrupt it. The script
//! exits as soon as the file is written (a timer a package left running
//! cannot keep it alive), and the build kills it at the deadline
//! (`KRATE_ISLAND_SSR_TIMEOUT` seconds, 60 by default).
//!
//! Trust: the islands are the project's own components and the packages
//! it installed. Rendering them runs that code in Node with the user's
//! privileges, as running any of the project's build scripts would; it is
//! not sandboxed. The child gets a minimal environment (PATH and the
//! platform's temp and system directories, NODE_ENV=production): build
//! secrets in the parent's environment are not passed to it.

use std::collections::BTreeMap;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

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
) -> Result<IslandHtml, Vec<Diagnostic>> {
    let jobs: Vec<_> = pages
        .iter()
        .flat_map(|p| p.islands.iter())
        .filter(|u| u.island.tier == Tier::Preact && !u.key.is_empty())
        .filter_map(|u| u.props.as_ref().map(|p| (u, p)))
        .collect();
    if jobs.is_empty() {
        return Ok(IslandHtml::default());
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
        "];\nconst out = {};\nfor (const [key, C, props] of jobs) {\n  try { out[key] = { html: render(h(C(), props())) }; } catch (e) { out[key] = { error: String(e && e.message || e) }; }\n}\nconst { writeFileSync } = await import(\"node:fs\");\nwriteFileSync(process.argv[2], JSON.stringify(out));\nprocess.exit(0);\n",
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
    let result_file = dir.join("result.json");
    let run = run_node(&entry, &result_file, &cfg.root, deadline());
    let result = std::fs::read(&result_file);
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(msg) = run {
        return Err(vec![warning(format!(
            "Preact islands are rendered in the browser only: {msg}"
        ))]);
    }
    let result = result.map_err(|e| {
        vec![warning(format!(
            "Preact islands are rendered in the browser only: no result ({e})"
        ))]
    })?;
    let map: BTreeMap<String, IslandResult> = serde_json::from_slice(&result)
        .map_err(|e| vec![warning(format!("island server render: {e}"))])?;
    let mut html = BTreeMap::new();
    let mut warnings = Vec::new();
    for (key, r) in map {
        match (r.html, r.error) {
            (Some(h), _) => {
                html.insert(key, h);
            }
            (None, err) => {
                let (id, module) = jobs
                    .iter()
                    .find(|(u, _)| u.key == key)
                    .map(|(u, _)| (u.island.id.as_str(), u.island.module.as_str()))
                    .unwrap_or(("", ""));
                warnings.push(
                    warning(format!(
                        "island {id} is rendered in the browser only: it threw on the server ({})",
                        err.unwrap_or_else(|| "unknown error".into())
                    ))
                    .with_span(module, 0, 0),
                );
            }
        }
    }
    Ok(IslandHtml { html, warnings })
}

/// Rendered islands by placeholder key, and a warning for each island that
/// could not be rendered.
#[derive(Debug, Default)]
pub struct IslandHtml {
    pub html: BTreeMap<String, String>,
    pub warnings: Vec<Diagnostic>,
}

#[derive(serde::Deserialize)]
struct IslandResult {
    html: Option<String>,
    error: Option<String>,
}

/// How long the render may take.
fn deadline() -> Duration {
    let secs = std::env::var("KRATE_ISLAND_SSR_TIMEOUT")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(60);
    Duration::from_secs(secs)
}

/// The environment the render runs with: enough for Node to start and
/// find its temp directory, nothing else.
const PASSED_ENV: &[&str] = &[
    "PATH",
    "SYSTEMROOT",
    "SystemRoot",
    "WINDIR",
    "TEMP",
    "TMP",
    "TMPDIR",
];

/// Runs `node script out`, killing it at the deadline. stdout and stdin
/// are not used; the first stderr line explains a failure.
fn run_node(
    script: &std::path::Path,
    out: &std::path::Path,
    cwd: &std::path::Path,
    limit: Duration,
) -> Result<(), String> {
    let mut cmd = Command::new("node");
    cmd.arg(script)
        .arg(out)
        .current_dir(cwd)
        .env_clear()
        .env("NODE_ENV", "production")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    for k in PASSED_ENV {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    let mut child = cmd.spawn().map_err(|e| format!("node: {e}"))?;
    // stderr is read on a thread so a chatty child cannot block on a full
    // pipe while the build waits for it.
    let stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut e) = stderr {
            let _ = std::io::Read::read_to_string(&mut e, &mut s);
        }
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) if start.elapsed() >= limit => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!(
                    "the island render did not finish in {}s and was stopped",
                    limit.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => break Err(format!("node: {e}")),
        }
    };
    let err = reader.join().unwrap_or_default();
    match status? {
        st if st.success() => Ok(()),
        _ => Err(err.lines().next().unwrap_or("node failed").to_owned()),
    }
}
