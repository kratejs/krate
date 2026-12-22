//! Custom rules (`checks.custom`): JS/TS modules exporting a check
//! function, run in embedded QuickJS. A module exports
//! `default function check(page, krate)` (or a named `check`) returning
//! `{ rule, message, severity?, line?, col?, hint? }` findings. Each worker
//! thread loads each module once and runs it over its share of the pages.

use std::path::Path;
use std::sync::Arc;

use krate_config::checks::{CheckConfig, Severity};
use krate_jseval::{Options, Session};
use serde::Deserialize;

use super::{Finding, Page};

const DRIVER_JS: &str = r#"
globalThis.__krateCheck = function (pageJSON, metaJSON) {
  try {
    var mod = globalThis.__krateCheckRule || {};
    var fn = (mod.default && (typeof mod.default === 'function' ? mod.default : mod.default.check)) || mod.check;
    if (typeof fn !== 'function') return JSON.stringify({ skip: true });
    var page = JSON.parse(pageJSON);
    var out = fn(page, { root: JSON.parse(metaJSON).root });
    if (out && typeof out.then === 'function') return JSON.stringify({ error: 'async check rules are not supported' });
    return JSON.stringify({ findings: out || [] });
  } catch (e) {
    return JSON.stringify({ error: (e && e.message) || String(e) });
  }
};
"#;

#[derive(Deserialize, Default)]
struct Reply {
    #[serde(default)]
    skip: bool,
    #[serde(default)]
    error: String,
    #[serde(default)]
    findings: Vec<RawFinding>,
}

#[derive(Deserialize, Default)]
struct RawFinding {
    #[serde(default)]
    rule: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    severity: String,
    #[serde(default)]
    line: i64,
    #[serde(default)]
    col: i64,
    #[serde(default)]
    hint: String,
}

fn base(p: &str) -> String {
    Path::new(p)
        .file_name()
        .map_or_else(|| p.to_owned(), |n| n.to_string_lossy().into_owned())
}

fn open(module: &str, cfg: &CheckConfig) -> Result<Session, String> {
    if !Path::new(module).exists() {
        return Err(format!("custom check rule not found at {module}"));
    }
    let spec = serde_json::to_string(module).unwrap_or_default();
    let name = base(module);
    let opts = Options {
        source: format!(
            "import * as __m from {spec};\nglobalThis.__krateCheckRule = __m;\n{DRIVER_JS}\nglobalThis.__krateEvalResult = true;\n"
        ),
        resolve_dir: Path::new(&cfg.root).to_path_buf(),
        sourcefile: Some("__krate_check_entry.js".into()),
        env: cfg.env.clone().unwrap_or_default().into_iter().collect(),
        await_jobs: true,
        node_shims: true,
        console: Some(Arc::new(move |level, line| match level {
            krate_jseval::ConsoleLevel::Log => krate_diag::errln!("  [check:{name}] {line}"),
            _ => krate_diag::errln!("  \x1b[33m[check:{name}]\x1b[0m {line}"),
        })),
        ..Default::default()
    };
    Session::open(&opts, Vec::new())
        .map(|(s, _)| s)
        .map_err(|e| format!("bundling custom check rule:\n{e}"))
}

fn page_json(p: &Page) -> String {
    serde_json::json!({
        "route": p.route,
        "source": p.source,
        "html": p.html,
        "jsBytes": p.js_bytes,
        "hydrationBytes": p.hydration_bytes,
        "islandBytes": p.island_bytes,
        "cssBytes": p.css_bytes,
    })
    .to_string()
}

fn call(s: &Session, module: &str, meta: &str, p: &Page) -> Result<Vec<Finding>, String> {
    let json = s
        .call("__krateCheck", &[page_json(p), meta.to_owned()])
        .map_err(|e| e.to_string())?;
    let reply: Reply =
        serde_json::from_str(&json).map_err(|e| format!("decoding rule result: {e}"))?;
    if reply.skip {
        return Ok(Vec::new());
    }
    if !reply.error.is_empty() {
        return Err(reply.error);
    }
    Ok(reply
        .findings
        .into_iter()
        .filter(|f| !f.message.is_empty())
        .map(|f| Finding {
            rule: if f.rule.is_empty() {
                format!("custom/{}", base(module))
            } else {
                f.rule
            },
            category: "custom".into(),
            severity: match Severity::parse(&f.severity) {
                Severity::Off => Severity::Error,
                s => s,
            },
            route: p.route.clone(),
            file: p.source.clone(),
            line: f.line,
            col: f.col,
            message: f.message,
            hint: f.hint,
        })
        .collect())
}

/// Runs the custom rules over the pages. On a failure it returns what ran
/// and the first error (Go reports both).
#[allow(clippy::type_complexity)]
pub fn run(cfg: &CheckConfig, pages: &[Page]) -> Result<Vec<Finding>, (Vec<Finding>, String)> {
    let mods = cfg.custom_modules();
    if mods.is_empty() || pages.is_empty() {
        return Ok(Vec::new());
    }
    let meta = serde_json::json!({ "root": cfg.root, "version": "" }).to_string();
    let workers = std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .clamp(1, 8)
        .min(pages.len());
    let chunk = pages.len().div_ceil(workers);
    // Each worker returns (task index, findings) and its first error.
    let results: Vec<(Vec<(usize, Vec<Finding>)>, Option<String>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = pages
            .chunks(chunk)
            .enumerate()
            .map(|(w, part)| {
                let mods = &mods;
                let meta = &meta;
                std::thread::Builder::new()
                    .stack_size(8 << 20)
                    .spawn_scoped(scope, move || {
                        let mut out = Vec::new();
                        let mut first: Option<String> = None;
                        for (r, module) in mods.iter().enumerate() {
                            let session = match open(module, cfg) {
                                Ok(s) => s,
                                Err(e) => {
                                    first.get_or_insert(e);
                                    continue;
                                }
                            };
                            for (i, p) in part.iter().enumerate() {
                                let task = r * pages.len() + w * chunk + i;
                                match call(&session, module, meta, p) {
                                    Ok(fs) => out.push((task, fs)),
                                    Err(e) => {
                                        first.get_or_insert(format!(
                                            "custom check rule {}: {e}",
                                            base(module)
                                        ));
                                    }
                                }
                            }
                        }
                        (out, first)
                    })
                    .expect("spawning a check worker")
            })
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| (Vec::new(), Some("a check worker panicked".into())))
            })
            .collect()
    });
    let mut all: Vec<(usize, Vec<Finding>)> = Vec::new();
    let mut err = None;
    for (fs, e) in results {
        all.extend(fs);
        if err.is_none() {
            err = e;
        }
    }
    all.sort_by_key(|(t, _)| *t);
    let findings = all.into_iter().flat_map(|(_, f)| f).collect();
    match err {
        Some(e) => Err((findings, e)),
        None => Ok(findings),
    }
}
