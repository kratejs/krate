//! Build-time JavaScript on Node, for modules the embedded engine cannot
//! run (one that calls `fetch`, or loads Node built-ins Opon does not
//! provide), as Go falls back to a Node process.
//!
//! The entry is bundled for Node (packages stay external, so they load
//! from the project's node_modules) into a work directory of its own
//! under `.krate`, run with the build's `process.env`, and its result is
//! read from a file named on the command line. Run under the same
//! deadline and process-group rules as the island render (see
//! [`crate::ssr`]).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use crate::app::write_file;
use crate::bundler::{BundleRequest, Bundler, EntryPoint, FileKind, Platform};
use crate::tiers::TierAnalyzer;

/// Whether `node` runs here.
pub fn available() -> bool {
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| {
        std::process::Command::new("node")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    })
}

/// Whether an embedded engine failure is one Node would not have: the
/// module uses the Fetch API or a Node built-in Opon lacks.
pub fn needs_node(err: &str) -> bool {
    // A module initializer reports a ReferenceError and stack. The
    // metadata driver can forward just the message.
    let message = err.lines().next().unwrap_or_default();
    matches!(
        message.strip_prefix("ReferenceError: ").unwrap_or(message),
        "Response is not defined" | "Request is not defined" | "Headers is not defined"
    ) || message.contains("module 'fs/promises' does not provide an export named")
        || err.contains("fetch is not defined")
        || err.contains("'fetch' is not defined")
        || err.contains("which the embedded config runtime does not provide")
        || err.contains("node:")
        || err.contains("Node built-in")
}

#[test]
fn missing_node_globals_retry_only_recognized_references() {
    assert!(needs_node(
        "ReferenceError: Response is not defined\n    at module.js:1"
    ));
    assert!(needs_node("Headers is not defined"));
    assert!(needs_node(
        "SyntaxError: The requested module 'fs/promises' does not provide an export named 'readFile'"
    ));
    assert!(!needs_node(
        "SyntaxError: The requested module 'app' does not provide an export named 'readFile'"
    ));
    assert!(!needs_node("ReferenceError: MyResponse is not defined"));
    assert!(!needs_node("TypeError: Request is not defined"));
}

/// What a Node evaluation needs.
pub struct NodeEval<'a> {
    pub root: &'a Path,
    pub runtime_dist: &'a Path,
    pub tiers: Option<Arc<TierAnalyzer>>,
    /// `process.env` of the script.
    pub env: &'a BTreeMap<String, String>,
    pub bundler: &'a dyn Bundler,
}

impl NodeEval<'_> {
    /// Bundles `source` (an entry that imports project modules; it resolves
    /// from `dir`) and runs it. The entry must default-export an async
    /// function whose JSON-serializable result is returned.
    pub fn run(&self, dir: &Path, source: &str) -> Result<serde_json::Value, String> {
        self.run_with_modules(dir, source, &[])
    }

    /// Supply build-time implementations shared with the embedded engine.
    pub fn run_with_modules(
        &self,
        dir: &Path,
        source: &str,
        modules: &[(&str, &str)],
    ) -> Result<serde_json::Value, String> {
        if !available() {
            return Err("Node.js is not installed (it runs this module at build time)".into());
        }
        let entry_id = dir
            .join("__krate_node_entry.tsx")
            .to_string_lossy()
            .into_owned();
        let mut req = BundleRequest::new(Platform::Node, self.root);
        req.minify = false;
        req.entry_names = "[name].mjs".into();
        req.chunk_names = "chunks/[name]-[hash].mjs".into();
        req.jsx_import_source = Some("@krate/runtime/server".into());
        req.self_resolve = crate::app::runtime_self_resolve(self.runtime_dist);
        req.external_packages = Some(vec!["@krate/runtime".into()]);
        if let Some(t) = &self.tiers {
            req.resolve_hook = Some(Arc::new(crate::app::AliasHook::new(t.clone())));
        }
        let driver = format!(
            "import run from {entry_id:?};\nconst {{ writeFileSync }} = await import(\"node:fs\");\ntry {{\n  const value = await run();\n  writeFileSync(process.argv[2], JSON.stringify({{ value: value === undefined ? null : value }}));\n}} catch (e) {{\n  writeFileSync(process.argv[2], JSON.stringify({{ error: String((e && e.message) || e) }}));\n}}\nprocess.exit(0);\n"
        );
        for &(name, code) in modules {
            req.virtual_modules.insert(name.into(), code.into());
        }
        req.virtual_modules.insert(entry_id, source.to_owned());
        req.virtual_modules.insert("krate:node-eval".into(), driver);
        req.entries = vec![EntryPoint {
            name: "node-eval".into(),
            module: "krate:node-eval".into(),
        }];
        let out = self.bundler.bundle(&req).map_err(|d| {
            d.first()
                .map(|d| d.message.clone())
                .unwrap_or_else(|| "bundling failed".into())
        })?;
        let work = crate::ssr::work_dir(self.root).map_err(|e| e.to_string())?;
        let mut script = None;
        for f in &out.files {
            let path = work.path().join(&f.path);
            write_file(&path, &f.contents)
                .map_err(|d| d.first().map(|d| d.message.clone()).unwrap_or_default())?;
            if matches!(f.kind, FileKind::Entry { .. }) {
                script = Some(path);
            }
        }
        let script = script.ok_or("the Node bundle has no entry")?;
        let result_file = work.path().join("result.json");
        let mut cmd = std::process::Command::new("node");
        cmd.arg(&script).arg(&result_file);
        crate::ssr::run_bounded_env(cmd, self.root, crate::ssr::deadline(), self.env)?;
        let bytes = std::fs::read(&result_file).map_err(|e| format!("no result ({e})"))?;
        #[derive(serde::Deserialize)]
        struct Outcome {
            value: Option<serde_json::Value>,
            error: Option<String>,
        }
        let o: Outcome = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        match (o.value, o.error) {
            (_, Some(e)) => Err(e),
            (Some(v), None) => Ok(v),
            (None, None) => Ok(serde_json::Value::Null),
        }
    }
}
