//! The MCP tool service (Go's mcp.Service): the project root, its config
//! (reloaded when the config files change), the policy and the env.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use krate_config::Config;

use super::policy::Policy;

/// Reloads the project config (Go's Options.Reload).
pub type Reload = Box<dyn Fn() -> Result<Config, String>>;

/// How the service starts (Go's mcp.Options).
#[derive(Default)]
pub struct Options {
    pub root: PathBuf,
    pub extra_roots: Vec<(String, PathBuf)>,
    pub config: Option<Config>,
    pub env: BTreeMap<String, String>,
    pub verbose: bool,
    pub allow_tasks: Vec<String>,
    pub tools: String,
    pub reload: Option<Reload>,
}

struct CfgState {
    cfg: Rc<Config>,
    stamp: String,
    err: Option<String>,
}

/// One workspace root: "" names the project itself.
#[derive(Clone)]
pub struct WorkspaceRoot {
    pub name: String,
    pub path: PathBuf,
}

/// The tool service of one project.
pub struct Service {
    pub(super) root: PathBuf,
    pub(super) policy: Policy,
    pub(super) env: BTreeMap<String, String>,
    pub(super) verbose: bool,
    pub(super) roots: Vec<WorkspaceRoot>,
    pub(super) extra_tasks: Vec<String>,
    pub(super) tools_option: String,
    cfg: RefCell<CfgState>,
    reload: Option<Reload>,
}

const CONFIG_INPUTS: &[&str] = &[
    "krate.config.ts",
    "krate.config.js",
    "krate.config.mjs",
    "krate.config.mts",
    "krate.config.json",
    "tsconfig.json",
];

/// Go's configStamp: the size and mtime of each config input.
fn config_stamp(root: &Path, cfg: &Config) -> String {
    let mut names: Vec<String> = CONFIG_INPUTS.iter().map(|s| s.to_string()).collect();
    names.extend(cfg.extends.0.iter().filter(|e| e.starts_with('.')).cloned());
    let mut b = String::new();
    for name in names {
        let Ok(md) = std::fs::metadata(root.join(&name)) else {
            continue;
        };
        let nanos = md
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        b.push_str(&format!("{name}:{}:{nanos};", md.len()));
    }
    b
}

impl Service {
    pub fn new(opts: Options) -> Service {
        let policy = Policy::load(&opts.root);
        let mut roots = vec![WorkspaceRoot {
            name: String::new(),
            path: opts.root.clone(),
        }];
        let mut seen = std::collections::HashSet::new();
        for (name, path) in &opts.extra_roots {
            let path = path.to_string_lossy().trim().to_string();
            if path.is_empty() {
                continue;
            }
            let path = std::path::absolute(&path).unwrap_or_else(|_| PathBuf::from(&path));
            let mut name = name.trim().to_string();
            if name.is_empty() {
                name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
            }
            if name.is_empty() || !seen.insert(name.clone()) {
                continue;
            }
            roots.push(WorkspaceRoot { name, path });
        }
        let cfg = opts.config.unwrap_or_default();
        let stamp = config_stamp(&opts.root, &cfg);
        Service {
            policy,
            env: opts.env,
            verbose: opts.verbose,
            roots,
            extra_tasks: opts.allow_tasks,
            tools_option: opts.tools,
            cfg: RefCell::new(CfgState {
                cfg: Rc::new(cfg),
                stamp,
                err: None,
            }),
            reload: opts.reload,
            root: opts.root,
        }
    }

    /// Reloads the config when its files changed (Go's refreshConfig).
    pub(super) fn refresh_config(&self) {
        let Some(reload) = &self.reload else {
            return;
        };
        let stamp = {
            let st = self.cfg.borrow();
            let stamp = config_stamp(&self.root, &st.cfg);
            if stamp == st.stamp {
                return;
            }
            stamp
        };
        let mut st = self.cfg.borrow_mut();
        st.stamp = stamp;
        match reload() {
            Ok(c) => {
                st.err = None;
                st.cfg = Rc::new(c);
            }
            Err(e) => st.err = Some(e),
        }
    }

    /// The current project config.
    pub(super) fn config(&self) -> Result<Rc<Config>, String> {
        Ok(self.cfg.borrow().cfg.clone())
    }

    /// Go's configWarning: set when the last reload failed.
    pub(super) fn config_warning(&self) -> String {
        match &self.cfg.borrow().err {
            Some(e) => format!(
                "Warning: the project config failed to reload, so this result uses the last config that loaded: {e}\n\n"
            ),
            None => String::new(),
        }
    }

    pub fn call(&mut self, name: &str, args: &serde_json::Value) -> super::tools::ToolResult {
        match name {
            "list_files" => self.list_files(args),
            "read_file" => self.read_file(args),
            "read_files" => self.read_files(args),
            "search_project" => self.search_project(args),
            "explain_diagnostic" => super::tools::explain_diagnostic(args),
            "apply_safe_fixes" => self.apply_safe_fixes(args),
            "check" => self.check(args),
            "jsx_inspect" => self.jsx_inspect(args),
            "jsx_edit" => self.jsx_edit(args),
            "undo" => self.undo(args),
            "create_file" => self.create_file(args),
            "delete_file" => self.delete_file(args),
            "move_file" => self.move_file(args),
            "create_component" => self.create_component(args),
            "edit_file" => self.edit_file(args),
            "apply_patch" => self.apply_patch(args),
            "batch_edit" => self.batch_edit(args),
            other => super::tools::error(format!(
                "{other} is not implemented by krate-rs yet (ported tools: {})",
                super::tools::PORTED.join(", ")
            )),
        }
    }
}
