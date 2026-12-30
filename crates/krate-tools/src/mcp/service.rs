//! The MCP tool service (Go's mcp.Service): the project root, its config
//! (reloaded when the config files change), the policy and the env.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use krate_config::Config;
use serde_json::{Value, json};

use super::tools::ToolResult;

use super::policy::Policy;

/// Reloads the project config (Go's Options.Reload).
pub type Reload = std::sync::Arc<dyn Fn() -> Result<Config, String> + Send + Sync>;

/// How the service starts (Go's mcp.Options).
#[derive(Default, Clone)]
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
#[allow(dead_code, reason = "read by the workspace tools still to port")]
pub struct WorkspaceRoot {
    pub name: String,
    pub path: PathBuf,
}

/// The tool service of one project.
#[allow(
    dead_code,
    reason = "env, verbose and roots serve the tools still to port"
)]
pub struct Service {
    pub(super) verify_runs: super::verify::Runs,
    pub(super) verify_cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) root: PathBuf,
    pub(super) policy: Policy,
    pub(super) env: BTreeMap<String, String>,
    pub(super) verbose: bool,
    pub(super) roots: Vec<WorkspaceRoot>,
    pub(super) extra_tasks: Vec<String>,
    pub(super) tools_option: String,
    cfg: RefCell<CfgState>,
    reload: Option<Reload>,
    pub(super) redactor: super::audit::Redactor,
    audit_path: String,
    /// Notifications for the server to send: (method, params).
    events: RefCell<Vec<(String, Value)>>,
    /// The progress token of the running call (null without one).
    progress: Value,
    /// Analysed source modules (Go's insightState).
    pub(super) modules: RefCell<super::analysis::ModuleCache>,
    /// The workspace symbol index (Go's workspaceIndex).
    pub(super) symbols: RefCell<super::symbols::SymbolIndex>,
    /// The `krate dev` child started by the dev_server tool.
    pub(super) dev: RefCell<Option<super::devtools::Managed>>,
    /// The dev_server command, replaced by tests.
    pub(super) dev_command_override: RefCell<Option<(PathBuf, Vec<String>)>>,
}

const CONFIG_INPUTS: &[&str] = &[
    "krate.config.ts",
    "krate.config.js",
    "krate.config.mjs",
    "krate.config.mts",
    "krate.config.json",
    "tsconfig.json",
];

/// What Go's build.New does to the config it is given, which the MCP
/// service shares: the markdown root is the project and an imported
/// Tailwind turns Tailwind on.
fn normalize_config(root: &Path, cfg: &mut Config) {
    cfg.markdown.root = root.to_string_lossy().into_owned();
    if !cfg.tailwind.enabled
        && !cfg.tailwind.enabled_set
        && krate_css::project_uses_tailwind(root, Path::new(&cfg.out_dir))
    {
        cfg.tailwind.enabled = true;
    }
}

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
        let mut cfg = opts.config.unwrap_or_default();
        normalize_config(&opts.root, &mut cfg);
        let redactor = super::audit::Redactor::new(&opts.env, &policy.redact);
        let audit_path = policy.audit_log_path();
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
            redactor,
            audit_path,
            events: RefCell::new(Vec::new()),
            progress: Value::Null,
            modules: RefCell::default(),
            symbols: RefCell::default(),
            dev: RefCell::default(),
            dev_command_override: RefCell::default(),
            verify_runs: Default::default(),
            verify_cancel: Default::default(),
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
            Ok(mut c) => {
                normalize_config(&self.root, &mut c);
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

    /// The tool itself, without Go's reg wrapper.
    fn dispatch(&mut self, name: &str, args: &serde_json::Value) -> super::tools::ToolResult {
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
            "get_config" => self.get_config(args),
            "list_api_routes" => self.list_api_routes(args),
            "list_collections" => self.list_collections(args),
            "list_middleware" => self.list_middleware(args),
            "list_routes" => self.list_routes(args),
            "read_page" => self.read_page(args),
            "build" => self.build_tool(args),
            "explain" => self.explain(args),
            "impact" => self.impact(args),
            "list_changes" | "get_history" => self.list_changes(args),
            "git_diff" => self.git_diff(args),
            "create_page" => self.create_page(args),
            "read_content" => self.read_content(args),
            "create_content" => self.create_content(args),
            "edit_content" => self.edit_content(args),
            "get_diagnostics" => self.get_diagnostics(args),
            "apply_fix" => self.apply_fix(args),
            "format_file" => self.format_file(args),
            "run_task" => self.run_task(args),
            "list_actions" => self.list_actions_tool(args),
            "get_server_action_by_id" => self.get_action_by_id(args),
            "explain_page" => self.explain_page(args),
            "why_hydrated" => self.why_hydrated(args),
            "list_islands" => self.list_islands(args),
            "why_in_bundle" => self.why_in_bundle(args),
            "get_page_metadata" => self.get_page_metadata(args),
            "get_rendered_html" => self.get_rendered_html(args),
            "render_preview" => self.render_preview(args),
            "find_references" => self.find_references(args),
            "get_project_metadata" => self.get_project_metadata(args),
            "env_check" => self.env_check(args),
            "bundle_report" => self.bundle_report(args),
            "compat_check" => self.compat_check(args),
            "list_components" => self.list_components(args),
            "audit_page" => self.audit_page(args),
            "typecheck" => self.typecheck(args),
            "upgrade" => self.upgrade(args),
            "migrate_nextjs" => self.migrate_nextjs(args),
            "migrate_verify" => self.migrate_verify(args),
            "search_docs" => self.search_docs(args),
            "verify_layout" | "page_vision" | "verify_recheck" => self.verify_tool(name, args),
            "page_check" => self.browser_tool(args, false),
            "browser_eval" => self.browser_tool(args, true),
            "workspace_symbols" => self.workspace_symbols(args),
            "dev_server_status" => self.dev_server_status(args),
            "get_errors" => self.get_errors(args),
            "get_logs" => self.get_logs(args),
            "dev_server" => self.dev_server(args),
            other => super::tools::error(format!(
                "{other} is not implemented by krate-rs yet (ported tools: {})",
                super::tools::PORTED.join(", ")
            )),
        }
    }

    /// A tool call, wrapped as Go's reg wraps it: the config is refreshed,
    /// a reload failure is noted and the project root is scrubbed.
    pub fn call(&mut self, name: &str, args: &Value, progress: &Value) -> ToolResult {
        self.refresh_config();
        self.progress = progress.clone();
        let mut res = self.dispatch(name, args);
        self.progress = Value::Null;
        let warn = self.config_warning();
        if !warn.is_empty()
            && let Some(Value::String(t)) = res.content.first_mut().and_then(|c| c.get_mut("text"))
        {
            *t = format!("{warn}{t}");
        }
        for c in &mut res.content {
            if let Some(Value::String(t)) = c.get_mut("text") {
                *t = self.scrub_root(t);
            }
        }
        if let Some(sv) = &res.structured {
            let clean = self.scrub_root(&sv.to_string());
            if let Ok(v) = serde_json::from_str(&clean) {
                res.structured = Some(v);
            }
        }
        res
    }

    /// Go's scrubRoot: the absolute root becomes ".".
    pub(super) fn scrub_root(&self, text: &str) -> String {
        let root = self.root.to_string_lossy();
        if root.is_empty() || root == "/" {
            return text.to_string();
        }
        let fwd = root.replace('\\', "/");
        let escaped = root.replace('\\', "\\\\");
        let mut t = text.replace(&format!("{escaped}\\\\"), "");
        t = t.replace(&format!("{root}\\"), "");
        t = t.replace(&format!("{root}/"), "");
        t = t.replace(&format!("{fwd}/"), "");
        t = t.replace(&escaped, ".");
        t = t.replace(root.as_ref(), ".");
        if fwd != root {
            t = t.replace(&fwd, ".");
        }
        t
    }

    /// Go's reportProgress.
    #[allow(dead_code, reason = "build, check and search tools still to port")]
    pub(super) fn report_progress(&self, progress: f64, total: f64, message: &str) {
        if self.progress.is_null() {
            return;
        }
        let mut p = json!({ "progressToken": self.progress, "progress": progress, "total": total });
        if !message.is_empty() {
            p["message"] = message.into();
        }
        self.events
            .borrow_mut()
            .push(("notifications/progress".into(), p));
    }

    /// Go's logMessage.
    pub(super) fn log_message(&self, level: &str, message: &str) {
        self.events.borrow_mut().push((
            "notifications/message".into(),
            json!({ "level": level, "logger": "krate", "data": { "message": message } }),
        ));
    }

    pub(super) fn take_events(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.events.borrow_mut())
    }

    pub(super) fn redact(&self, text: &str) -> String {
        self.redactor.redact(text)
    }

    /// Go's recordAudit for one tool call.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn audit_call(
        &self,
        tool: &str,
        client: &str,
        remote: bool,
        read_only: bool,
        args: &Value,
        res: &ToolResult,
        took: std::time::Duration,
    ) {
        let mut rec = super::audit::Record {
            event: "tool_call".into(),
            tool: tool.into(),
            client: client.into(),
            remote,
            read_only,
            apply: args["apply"] == true,
            status: "ok".into(),
            duration_ms: took.as_millis() as i64,
            ..Default::default()
        };
        // Rejected browser arguments can include URLs containing secrets.
        if !matches!(tool, "verify_layout" | "page_vision" | "verify_recheck") {
            rec.args = super::audit::audit_args(args);
            rec.paths = super::audit::audit_paths(args);
        }

        if let Some(e) = &res.rpc {
            rec.status = "error".into();
            rec.error = e.message.clone();
        } else if res.is_error {
            rec.status = "error".into();
            rec.error = res
                .content
                .first()
                .and_then(|c| c["text"].as_str())
                .unwrap_or("")
                .to_string();
        }
        self.record_audit(rec);
    }

    pub(super) fn record_audit(&self, rec: super::audit::Record) {
        self.audit_sink().record(rec);
    }

    /// Where audit records go.
    pub(super) fn audit_sink(&self) -> super::audit::Sink {
        super::audit::Sink {
            path: if self.audit_path.is_empty() {
                None
            } else {
                Some(self.root.join(&self.audit_path))
            },
            redactor: self.redactor.clone(),
        }
    }

    /// Go's toolProfile.
    pub(super) fn tool_profile(&self) -> &'static str {
        let mut p = self.tools_option.trim();
        if p.is_empty() {
            p = self.policy.tools.trim();
        }
        if p == "all" { "all" } else { "core" }
    }

    /// Go's allowedTasks.
    pub(super) fn allowed_tasks(&self) -> std::collections::BTreeSet<String> {
        let mut allowed = std::collections::BTreeSet::new();
        if self.policy.read_only_mode {
            return allowed;
        }
        let from_policy: Vec<&str> = self.policy.allow_tasks.iter().map(|t| t.trim()).collect();
        if from_policy.is_empty() {
            allowed.insert("build".to_string());
            allowed.insert("check".to_string());
        }
        for t in from_policy
            .into_iter()
            .chain(self.extra_tasks.iter().map(|t| t.trim()))
        {
            if !t.is_empty() {
                allowed.insert(t.to_string());
            }
        }
        allowed
    }

    /// Go's hiddenTools: (profile, gated), each sorted.
    pub(super) fn hidden_tools(&self, catalog: &Value) -> (Vec<String>, Vec<String>) {
        let mut profile = Vec::new();
        if self.tool_profile() == "core" {
            let next = crate::migrate::is_next_project(&self.root.to_string_lossy());
            for name in catalog["outsideCore"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, _)| k)
            {
                if name == "migrate_nextjs" && next {
                    continue;
                }
                profile.push(name.clone());
            }
        }
        let allowed = self.allowed_tasks();
        let mut gated: Vec<String> = catalog["gatedTools"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, task)| !allowed.contains(task.as_str().unwrap_or("")))
            .map(|(k, _)| k.clone())
            .collect();
        profile.sort();
        gated.sort();
        (profile, gated)
    }

    /// Go's instructions.
    pub(super) fn instructions(
        &self,
        catalog: &Value,
        profile: &[String],
        gated: &[String],
    ) -> String {
        let mut b = catalog["baseInstructions"]
            .as_str()
            .unwrap_or("")
            .to_string();
        if self.tool_profile() == "core"
            && crate::migrate::is_next_project(&self.root.to_string_lossy())
        {
            b.push_str(" This project has a Next.js setup: migrate_nextjs plans the move to Krate (preflight summary, route inventory, manual items) and writes nothing.");
        }
        if !gated.is_empty() {
            let tasks: std::collections::BTreeSet<&str> = gated
                .iter()
                .filter_map(|n| catalog["gatedTools"][n].as_str())
                .collect();
            let list: Vec<&str> = tasks.into_iter().collect();
            b.push_str(&format!(
                " Not enabled in this project (they run project code): {}. If a task needs one, say so to the user, who can enable it with krate mcp --allow-tasks {} or allowTasks in .krate/mcp.json.",
                gated.join(", "),
                list.join(",")
            ));
        }
        if !profile.is_empty() {
            b.push_str(&format!(
                " Also available with krate mcp --tools all: {}.",
                profile.join(", ")
            ));
        }
        b
    }
}
