//! Server action discovery for list_actions and get_server_action_by_id
//! (Go's build.ListActions); the discovery itself is the build's
//! (`krate_bundler::actions`).

use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_parser::Parser;
use oxc_span::SourceType;

pub use krate_bundler::actions::{ActionInfo, list_actions};

fn source_type(path: &str) -> SourceType {
    SourceType::from_path(path)
        .unwrap_or_default()
        .with_jsx(true)
}

/// Go's packageName.
pub(super) fn package_name(spec: &str) -> String {
    let spec = spec.strip_prefix("node:").unwrap_or(spec);
    let parts: Vec<&str> = spec.split('/').collect();
    if spec.starts_with('@') && parts.len() >= 2 {
        format!("{}/{}", parts[0], parts[1])
    } else {
        parts[0].to_string()
    }
}

const STYLE_EXTS: &[&str] = &[".css", ".scss", ".sass", ".less", ".styl"];
const ASSET_EXTS: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".gif", ".svg", ".webp", ".avif", ".ico", ".woff", ".woff2", ".ttf",
    ".otf", ".mp4", ".webm", ".mp3", ".wav", ".json", ".txt",
];

impl super::service::Service {
    fn actions(&self) -> Result<Vec<ActionInfo>, String> {
        let cfg = self.config()?;
        list_actions(&self.root, Path::new(&cfg.out_dir))
    }

    /// The npm packages a module imports (Go's analyzeModule imports of
    /// kind "package"), in import order.
    fn module_packages(&self, rel: &str) -> Vec<String> {
        let Ok(src) = std::fs::read_to_string(self.root.join(rel)) else {
            return Vec::new();
        };
        let aliases: Vec<String> = self
            .config()
            .map(|c| {
                c.path_aliases
                    .0
                    .iter()
                    .map(|a| a.prefix.trim_end_matches('*').to_string())
                    .collect()
            })
            .unwrap_or_default();
        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, &src, source_type(rel)).parse();
        let mut out = Vec::new();
        for s in &ret.program.body {
            let spec = match s {
                Statement::ImportDeclaration(d) => d.source.value.as_str(),
                Statement::ExportFromDeclaration(d) => d.source.value.as_str(),
                Statement::ExportAllDeclaration(d) => d.source.value.as_str(),
                _ => continue,
            };
            let spec = spec.unwrap_or("");
            let spec = spec.split('?').next().unwrap_or(spec);
            let lower = spec.to_ascii_lowercase();
            if spec.starts_with('.')
                || STYLE_EXTS
                    .iter()
                    .chain(ASSET_EXTS)
                    .any(|e| lower.ends_with(e))
                || aliases
                    .iter()
                    .any(|a| !a.is_empty() && spec.starts_with(a.as_str()))
            {
                continue;
            }
            out.push(package_name(spec));
        }
        out
    }

    pub(super) fn list_actions_tool(&self, a: &serde_json::Value) -> super::tools::ToolResult {
        use super::tools::{error, go_map, json_result};
        use serde_json::json;
        let mut acts = match self.actions() {
            Ok(a) => a,
            Err(e) => return error(format!("scanning server actions: {e}")),
        };
        let q = super::tools::arg_str(a, "query").to_lowercase();
        if !q.is_empty() {
            acts.retain(|x| {
                format!("{} {} {}", x.export, x.source, x.id)
                    .to_lowercase()
                    .contains(&q)
            });
        }
        let (page, next) = match super::project::paginate(&acts, a, 100, 500) {
            Ok(p) => p,
            Err(e) => return super::tools::rpc_invalid(e),
        };
        json_result(go_map(vec![
            ("total", json!(acts.len())),
            ("actions", json!(page)),
            ("nextCursor", json!(next)),
            (
                "note",
                json!(
                    "every export of a file whose first statement is \"use server\" is an action, served at POST /__krate/action/<id>"
                ),
            ),
        ]))
    }

    pub(super) fn get_action_by_id(&self, a: &serde_json::Value) -> super::tools::ToolResult {
        use super::tools::{error, go_map, json_result};
        use serde_json::json;
        let id = match super::tools::require_str(a, "id") {
            Ok(i) => i,
            Err(r) => return r,
        };
        let id = id.trim();
        let id = id.strip_prefix("/__krate/action/").unwrap_or(id);
        let acts = match self.actions() {
            Ok(a) => a,
            Err(e) => return error(format!("scanning server actions: {e}")),
        };
        let Some(act) = acts.iter().find(|x| x.id == id) else {
            return error(format!(
                "no server action with id {} ({} actions in the project); call list_actions",
                super::policy::quote(id),
                acts.len()
            ));
        };
        let mut res = vec![
            ("id", json!(act.id)),
            ("export", json!(act.export)),
            ("source", json!(act.source)),
            ("endpoint", json!(format!("/__krate/action/{}", act.id))),
        ];
        let pkgs = self.module_packages(&act.source);
        if !pkgs.is_empty() {
            res.push(("usesPackages", json!(pkgs)));
        }
        if let Ok(text) = std::fs::read_to_string(self.root.join(&act.source)) {
            let pat = format!(
                r"(?m)^\s*export\s+(?:async\s+)?(?:function\*?|const|let|var)\s+{}\b",
                regex::escape(&act.export)
            );
            if let Ok(re) = regex::Regex::new(&pat)
                && let Some(m) = re.find(&text)
            {
                res.push(("line", json!(text[..m.start()].matches('\n').count() + 1)));
            }
        }
        json_result(go_map(res))
    }
}
