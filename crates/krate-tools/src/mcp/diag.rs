//! check, get_diagnostics, apply_fix, format_file and run_task (Go's
//! toolCheck, toolGetDiagnostics, finding_locator.go, tools_edit.go's
//! formatter and tools_task.go).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use krate_build::check::Finding;
use krate_config::checks::Severity;

use super::service::Service;
use super::tools::{ToolResult, arg_bool, arg_str, error, go_map, json_result, text};

/// One check finding as the tools show it (Go's check view).
#[derive(Serialize)]
struct FindingView {
    rule: String,
    category: String,
    severity: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    route: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    file: String,
    #[serde(skip_serializing_if = "is_zero")]
    line: i64,
    #[serde(skip_serializing_if = "is_zero")]
    col: i64,
    message: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    hint: String,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// Go's codemodView.
#[derive(Serialize, Clone)]
struct CodemodView {
    code: String,
    tool: String,
    file: String,
    #[serde(skip_serializing_if = "is_zero")]
    line: i64,
    #[serde(skip_serializing_if = "is_zero")]
    col: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    from: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    to: String,
}

/// Go's diagnosticView.
#[derive(Serialize)]
struct DiagnosticView {
    id: String,
    code: String,
    source: String,
    severity: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    file: String,
    #[serde(skip_serializing_if = "is_zero")]
    line: i64,
    #[serde(skip_serializing_if = "is_zero")]
    col: i64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    approximate: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    route: String,
    message: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    hint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    fix: Option<CodemodView>,
}

/// Go's findingTags: the source tags a finding without a position points
/// at, in the order the checks report them.
fn finding_tag(rule: &str) -> Option<&'static str> {
    Some(match rule {
        "a11y/img-alt" | "perf/image-dims" => r"<(?:img|Image)\b",
        "a11y/form-label" => r"<(?:input|select|textarea)\b",
        "a11y/button-name" => r"<button\b",
        "a11y/link-name" => r"<(?:a|Link)\b",
        _ => return None,
    })
}

/// Go's findingLocator: the nth tag of a rule in a file.
pub(super) struct Locator<'s> {
    pub(super) root: &'s Path,
    pub(super) seen: HashMap<String, usize>,
}

impl Locator<'_> {
    pub(super) fn next(&mut self, rule: &str, file: &str) -> Option<(i64, i64)> {
        let re = regex::Regex::new(finding_tag(rule)?).ok()?;
        if file.is_empty() {
            return None;
        }
        let n = self.seen.entry(format!("{rule}\0{file}")).or_insert(0);
        let i = *n;
        *n += 1;
        let text = std::fs::read_to_string(self.root.join(file)).ok()?;
        let at = re.find_iter(&text).nth(i)?.start();
        let line = text[..at].matches('\n').count() as i64 + 1;
        let col = (at as i64) - text[..at].rfind('\n').map_or(-1, |p| p as i64);
        Some((line, col))
    }
}

/// Go's matchRoutePattern.
pub(super) fn match_route_pattern(pattern: &str, p: &str) -> bool {
    if pattern == "/" || pattern.is_empty() {
        return p.trim_matches('/').is_empty();
    }
    let ps: Vec<&str> = pattern.trim_matches('/').split('/').collect();
    let us: Vec<&str> = p.trim_matches('/').split('/').collect();
    for (i, seg) in ps.iter().enumerate() {
        if seg.starts_with("[[...") || seg.starts_with("[...") {
            return i < us.len() || seg.starts_with("[[...");
        }
        if i >= us.len() {
            return false;
        }
        if seg.starts_with('[') && seg.ends_with(']') {
            continue;
        }
        if *seg != us[i] {
            return false;
        }
    }
    ps.len() == us.len()
}

/// Go's pageRef.
#[derive(Clone, Debug, Default)]
pub(super) struct PageRef {
    pub route: String,
    pub source: String,
    pub mode: String,
    pub params: Vec<String>,
}

fn redact_task_output(text: &str) -> String {
    let mut t = text.to_string();
    for (k, v) in std::env::vars() {
        if v.len() < 4 {
            continue;
        }
        let up = k.to_uppercase();
        if ["SECRET", "TOKEN", "PASSWORD", "API_KEY", "PRIVATE_KEY"]
            .iter()
            .any(|w| up.contains(w))
        {
            t = t.replace(&v, "[redacted]");
        }
    }
    t
}

/// Go's gatedRefusal.
pub(super) fn gated_refusal(tool: &str, task: &str, why: &str) -> String {
    format!(
        "{tool} is off in this project because it {why}. Do not work around this: tell the user it is unavailable and continue with the other tools. The user can enable it by adding {} to allowTasks in .krate/mcp.json or by starting the server with krate mcp --allow-tasks {task}.",
        super::policy::quote(task)
    )
}

impl Service {
    /// Go's findPage: a route (pattern or concrete path) or a source path.
    pub(super) fn find_page(&self, target: &str) -> Result<PageRef, String> {
        if target.is_empty() {
            return Err("provide route (e.g. /about) or source".into());
        }
        let cfg = self.config()?;
        let routes = super::pages::route_list(&self.root, &cfg)?;
        let norm = super::pages::normalize_route(target);
        let to_ref = |r: &super::pages::RouteSummary| PageRef {
            route: r.route.clone(),
            source: r.source.clone(),
            mode: r.mode.clone(),
            params: r.params.clone(),
        };
        let slash = target.replace('\\', "/");
        if let Some(r) = routes
            .iter()
            .find(|r| r.route == norm || (!r.source.is_empty() && r.source == slash))
        {
            return Ok(to_ref(r));
        }
        let mut cands: Vec<&super::pages::RouteSummary> = routes
            .iter()
            .filter(|r| match_route_pattern(&r.route, &norm))
            .collect();
        cands.sort_by_key(|r| r.params.len());
        match cands.first() {
            Some(r) => Ok(to_ref(r)),
            None => Err(format!(
                "no route matches {}; call list_routes to see the routes",
                super::policy::quote(target)
            )),
        }
    }

    /// Go's CheckSite after a build: the findings and the fail-on level.
    pub(super) fn check_site(
        &self,
        report: Option<&krate_build::BuildReport>,
        out_dir: &Path,
    ) -> Result<(Vec<Finding>, Severity), String> {
        let loaded = self.config()?;
        let mut cfg = krate_build::check::site::config(&loaded, &self.root, true)?;
        let mut pages = krate_build::check::site::pages(out_dir, report);
        cfg.routes = krate_build::check::route_set(&pages);
        let findings = krate_build::check::run(&cfg, &mut pages)?;
        Ok((findings, cfg.fail_on))
    }

    pub(super) fn check(&self, _a: &Value) -> ToolResult {
        self.log_message("info", "running quality checks");
        let run = match self.run_build() {
            Ok(r) => r,
            Err(f) => return error(format!("build failed: {}\n\n{}", f.msg, f.out)),
        };
        let (findings, fail_on) = match self.check_site(Some(&run.report), &run.out_dir) {
            Ok(v) => v,
            Err(e) => return error(format!("running checks: {e}")),
        };
        let (errors, warnings) = krate_build::check::counts(&findings);
        let views: Vec<FindingView> = findings
            .iter()
            .map(|f| FindingView {
                rule: f.rule.clone(),
                category: f.category.clone(),
                severity: f.severity.to_string(),
                route: f.route.clone(),
                file: f.file.replace('\\', "/"),
                line: f.line,
                col: f.col,
                message: f.message.clone(),
                hint: f.hint.clone(),
            })
            .collect();
        json_result(go_map(vec![
            ("errors", json!(errors)),
            ("warnings", json!(warnings)),
            ("failOn", json!(fail_on.to_string())),
            (
                "failing",
                json!(krate_build::check::failing(&findings, fail_on)),
            ),
            ("findings", serde_json::to_value(&views).unwrap_or_default()),
        ]))
    }

    pub(super) fn get_diagnostics(&self, a: &Value) -> ToolResult {
        let built = self.run_build();
        let mut views: Vec<DiagnosticView> = Vec::new();
        let mut seen = HashSet::new();
        let mut add = |v: DiagnosticView, views: &mut Vec<DiagnosticView>| {
            let key = format!(
                "{}\0{}\0{}:{}\0{}",
                v.code, v.file, v.line, v.col, v.message
            );
            if seen.insert(key) {
                views.push(v);
            }
        };
        if let Err(f) = &built {
            for d in f
                .diags
                .iter()
                .filter(|d| d.severity == krate_diag::Severity::Error)
            {
                let file = match Path::new(&d.file).strip_prefix(&self.root) {
                    Ok(r) => r.to_string_lossy().replace('\\', "/"),
                    Err(_) => d.file.clone(),
                };
                let code = if d.code.0.is_empty() {
                    "compile".to_string()
                } else {
                    d.code.0.clone()
                };
                add(
                    DiagnosticView {
                        id: format!("{code}:{file}:{}:{}", d.line, d.col),
                        code,
                        source: "build".into(),
                        severity: "error".into(),
                        file,
                        line: d.line,
                        col: d.col,
                        approximate: false,
                        route: String::new(),
                        message: d.message.clone(),
                        hint: d.hint.clone(),
                        fix: None,
                    },
                    &mut views,
                );
            }
        }
        let check_enabled = arg_bool(a, "check", true);
        let route_filter = arg_str(a, "route");
        if !route_filter.is_empty()
            && let Err(e) = self.find_page(&route_filter)
        {
            return error(e);
        }
        if check_enabled && let Ok(run) = &built {
            match self.check_site(Some(&run.report), &run.out_dir) {
                Err(e) => add(
                    DiagnosticView {
                        id: "check:error".into(),
                        code: "check".into(),
                        source: "check".into(),
                        severity: "error".into(),
                        file: String::new(),
                        line: 0,
                        col: 0,
                        approximate: false,
                        route: String::new(),
                        message: format!("running checks: {e}"),
                        hint: String::new(),
                        fix: None,
                    },
                    &mut views,
                ),
                Ok((findings, _)) => {
                    let mut locate = Locator {
                        root: &self.root,
                        seen: HashMap::new(),
                    };
                    for f in findings {
                        if !route_filter.is_empty() && f.route != route_filter {
                            continue;
                        }
                        let file = f.file.replace('\\', "/");
                        let (mut line, mut col, mut approx) = (f.line, f.col, false);
                        if line == 0 {
                            if let Some((l, c)) = locate.next(&f.rule, &file) {
                                (line, col, approx) = (l, c, true);
                            } else {
                                (line, col) = (0, 0);
                            }
                        }
                        add(
                            DiagnosticView {
                                id: format!("{}:{file}:{line}:{col}", f.rule),
                                code: f.rule.clone(),
                                source: "check".into(),
                                severity: f.severity.to_string(),
                                file,
                                line,
                                col,
                                approximate: approx,
                                route: f.route.clone(),
                                message: f.message.clone(),
                                hint: f.hint.clone(),
                                fix: None,
                            },
                            &mut views,
                        );
                    }
                }
            }
        }
        let mut ids: HashMap<String, usize> = HashMap::new();
        for v in views.iter_mut() {
            let n = ids.entry(v.id.clone()).or_insert(0);
            *n += 1;
            if *n > 1 {
                v.id = format!("{}#{n}", v.id);
            }
        }
        let mut codemods = Vec::new();
        if let Ok(plan) = crate::fix::plan_with_codes(&self.root, &[]) {
            let mut by_key = HashMap::new();
            for c in &plan.changes {
                let m = CodemodView {
                    code: c.code.clone(),
                    tool: "apply_safe_fixes".into(),
                    file: c.file.clone(),
                    line: c.line as i64,
                    col: c.col as i64,
                    from: c.from.clone(),
                    to: c.to.clone(),
                };
                by_key.insert(
                    format!("{}\0{}\0{}:{}", m.code, m.file, m.line, m.col),
                    m.clone(),
                );
                codemods.push(m);
            }
            for v in views.iter_mut() {
                let key = format!("{}\0{}\0{}:{}", v.code, v.file, v.line, v.col);
                v.fix = by_key.get(&key).cloned();
            }
        }
        let build_errors = views.iter().filter(|v| v.source == "build").count();
        let check_errors = views
            .iter()
            .filter(|v| v.source != "build" && v.severity == "error")
            .count();
        let check_warnings = views.len() - build_errors - check_errors;
        let summary = if built.is_err() {
            format!(
                "The build fails with {build_errors} error(s) (source \"build\"); quality checks did not run."
            )
        } else if check_enabled {
            format!(
                "The build passes. Quality checks (source \"check\": a11y, SEO, performance) report {check_errors} error(s) and {check_warnings} warning(s); they are separate from the build and only matter if the task is about them or check must pass."
            )
        } else {
            "The build passes.".to_string()
        };
        let output = match &built {
            Ok(r) => r.log.trim().to_string(),
            Err(f) => f.out.trim().to_string(),
        };
        json_result(go_map(vec![
            ("ok", json!(built.is_ok())),
            ("summary", json!(summary)),
            (
                "counts",
                go_map(vec![
                    ("buildErrors", json!(build_errors)),
                    ("checkErrors", json!(check_errors)),
                    ("checkWarnings", json!(check_warnings)),
                ]),
            ),
            ("count", json!(views.len())),
            (
                "diagnostics",
                serde_json::to_value(&views).unwrap_or_default(),
            ),
            (
                "codemods",
                serde_json::to_value(&codemods).unwrap_or_default(),
            ),
            ("output", json!(output)),
        ]))
    }

    pub(super) fn apply_fix(&self, a: &Value) -> ToolResult {
        let mut target = arg_str(a, "path");
        if target.is_empty() {
            target = arg_str(a, "route");
        }
        let find = arg_str(a, "find");
        if target.is_empty() || find.is_empty() {
            return error("provide path/route and find/replace for the fix");
        }
        self.edit_file(&json!({
            "route": target,
            "find": find,
            "replace": arg_str(a, "replace"),
            "expectedSha256": arg_str(a, "expectedSha256"),
            "apply": arg_bool(a, "apply", false),
        }))
    }

    /// Go's projectFormatter: prettier, else biome, from node_modules/.bin.
    fn project_formatter(&self, rel: &str) -> Option<(std::path::PathBuf, Vec<String>)> {
        let cands = [
            (
                "prettier",
                vec!["--stdin-filepath".to_string(), rel.to_string()],
            ),
            (
                "biome",
                vec!["format".to_string(), format!("--stdin-file-path={rel}")],
            ),
        ];
        for (name, args) in cands {
            let name = if cfg!(windows) {
                format!("{name}.cmd")
            } else {
                name.to_string()
            };
            let c = self.root.join("node_modules/.bin").join(name);
            if c.exists() {
                return Some((c, args));
            }
        }
        None
    }

    pub(super) fn format_file(&self, a: &Value) -> ToolResult {
        let mut target = arg_str(a, "path");
        if target.is_empty() {
            target = arg_str(a, "route");
        }
        if target.is_empty() {
            return error("provide path");
        }
        let apply = arg_bool(a, "apply", false);
        let expected = arg_str(a, "expectedSha256");
        let (abs, rel) = match self.resolve_edit_target(&target) {
            Ok(v) => v,
            Err(e) => return error(e),
        };
        let data = match std::fs::read(&abs) {
            Ok(d) => String::from_utf8_lossy(&d).into_owned(),
            Err(e) => {
                return error(format!(
                    "reading {rel}: {}",
                    super::files::go_read_err(&e, &abs)
                ));
            }
        };
        let lower = rel.to_ascii_lowercase();
        if ![".ts", ".tsx", ".js", ".jsx"]
            .iter()
            .any(|e| lower.ends_with(e))
        {
            return error(format!(
                "no formatter for {rel} (supported: .tsx, .ts, .jsx, .js)"
            ));
        }
        let Some((bin, args)) = self.project_formatter(&rel) else {
            return error(
                "no formatter found for this project: install prettier or @biomejs/biome, then retry. Krate does not format source itself.",
            );
        };
        if !self.allowed_tasks().contains("format") {
            return error(gated_refusal(
                "format_file",
                "format",
                "runs the project's formatter, which loads project config",
            ));
        }
        let out = {
            use std::io::Write;
            let child = Command::new(&bin)
                .args(&args)
                .current_dir(&self.root)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn();
            let mut child = match child {
                Ok(c) => c,
                Err(e) => return error(format!("formatting {rel} failed: {e}\n")),
            };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(data.as_bytes());
            }
            match child.wait_with_output() {
                Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
                Ok(o) => {
                    return error(format!(
                        "formatting {rel} failed: exit status {}\n{}",
                        o.status.code().unwrap_or(-1),
                        String::from_utf8_lossy(&o.stderr).trim()
                    ));
                }
                Err(e) => return error(format!("formatting {rel} failed: {e}\n")),
            }
        };
        if out == data {
            return text(format!("{rel} is already formatted"));
        }
        let mut tx = super::tx::Transaction::new(&self.root, &self.policy);
        if let Err(e) = tx.stage_write(&abs, &rel, &out, &expected) {
            return error(e);
        }
        match self.finish(&tx, apply, "format") {
            Ok(t) => text(t),
            Err(e) => error(e),
        }
    }

    pub(super) fn package_manager(&self) -> &'static str {
        let has = |f: &str| self.root.join(f).exists();
        if has("pnpm-lock.yaml") {
            "pnpm"
        } else if has("bun.lockb") || has("bun.lock") {
            "bun"
        } else if has("yarn.lock") {
            "yarn"
        } else {
            "npm"
        }
    }

    pub(super) fn run_task(&self, a: &Value) -> ToolResult {
        let task = arg_str(a, "task");
        if task.is_empty() {
            return error("provide task (build, check, test, or typecheck)");
        }
        if self.policy.read_only_mode {
            return error("run_task is disabled by readOnlyMode in .krate/mcp.json");
        }
        if !self.allowed_tasks().contains(&task) {
            return error(format!(
                "task {task} is not in allowTasks in .krate/mcp.json"
            ));
        }
        self.log_message("info", &format!("running task {task}"));
        match task.as_str() {
            "build" => match self.run_build() {
                Ok(r) => json_result(go_map(vec![
                    ("task", json!(task)),
                    ("ok", json!(true)),
                    ("output", json!(r.log.trim())),
                ])),
                Err(f) => error(format!("build failed: {}\n\n{}", f.msg, f.out)),
            },
            "check" => self.check(a),
            "test" | "typecheck" => {
                let pm = self.package_manager();
                let mut cmd = if cfg!(windows) {
                    let mut c = Command::new("cmd");
                    c.args(["/C", pm]);
                    c
                } else {
                    Command::new(pm)
                };
                cmd.args(["run", &task]).current_dir(&self.root);
                let res = super::history::output_with_timeout_combined(
                    &mut cmd,
                    Duration::from_secs(300),
                );
                let (ok, out, err) = match res {
                    Ok(o) => (true, o, String::new()),
                    Err((e, _)) if e == "not found" => {
                        return error(format!("{pm} is not installed; cannot run {task}"));
                    }
                    Err((e, o)) => (false, o, e),
                };
                let mut t = redact_task_output(&out);
                if t.len() > 1 << 20 {
                    let mut cut = 1 << 20;
                    while !t.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    t.truncate(cut);
                    t.push_str("\n... (truncated)");
                }
                if !ok {
                    return error(format!("{task} failed: {err}\n\n{t}"));
                }
                json_result(go_map(vec![
                    ("task", json!(task)),
                    ("ok", json!(true)),
                    ("output", json!(t)),
                ]))
            }
            _ => error(format!("unsupported task: {task}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_patterns_match_like_go() {
        assert!(match_route_pattern("/", "/"));
        assert!(match_route_pattern("/blog/[slug]", "/blog/a"));
        assert!(!match_route_pattern("/blog/[slug]", "/blog/a/b"));
        assert!(match_route_pattern("/docs/[...rest]", "/docs/a/b"));
        assert!(!match_route_pattern("/docs/[...rest]", "/docs"));
        assert!(match_route_pattern("/docs/[[...rest]]", "/docs"));
    }
}
