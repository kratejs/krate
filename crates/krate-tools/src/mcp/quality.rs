//! The quality tools (Go's tools_quality.go): audit_page, typecheck,
//! upgrade and migrate_nextjs.

use std::collections::BTreeMap;
use std::path::Path;

use oxc_ast::ast::{Expression, ImportDeclaration, MemberExpression};
use oxc_ast_visit::Visit;
use serde::Serialize;
use serde_json::{Value, json};

use super::pagetools::{nil_vec, truncate_text};
use super::project::paginate;
use super::service::Service;
use super::tools::{ToolResult, arg_bool, arg_str, error, go_map, json_result};

#[derive(Clone, Serialize)]
struct AuditFinding {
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
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    approximate: bool,
    message: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    hint: String,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

#[derive(Clone, Serialize)]
struct TsDiag {
    file: String,
    line: i64,
    col: i64,
    severity: String,
    code: String,
    message: String,
}

#[derive(Serialize)]
struct UpgradeStep {
    id: String,
    title: String,
    status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    detail: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    evidence: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fix: Option<Value>,
}

fn step(id: &str, title: &str, status: &str, detail: impl Into<String>) -> UpgradeStep {
    UpgradeStep {
        id: id.into(),
        title: title.into(),
        status: status.into(),
        detail: detail.into(),
        evidence: Vec::new(),
        fix: None,
    }
}

fn version_minor(v: &str) -> String {
    let v = v.trim_start_matches(['^', '~', '>', '=', 'v', ' ']);
    let parts: Vec<&str> = v.splitn(3, '.').collect();
    if parts.len() < 2 {
        return String::new();
    }
    format!("{}.{}", parts[0], parts[1])
}

/// One tsc `--pretty false` diagnostic line:
/// `file(line,col): error|warning TSnnnn: message`.
fn tsc_line(line: &str) -> Option<TsDiag> {
    let (head, rest) = line.split_once("): ")?;
    let open = head.rfind('(')?;
    let (file, pos) = (&head[..open], &head[open + 1..]);
    let (l, c) = pos.split_once(',')?;
    let (sev, rest) = rest.split_once(' ')?;
    if sev != "error" && sev != "warning" {
        return None;
    }
    let (code, msg) = rest.split_once(": ")?;
    if !code.starts_with("TS") || !code[2..].bytes().all(|b| b.is_ascii_digit()) || code.len() < 3 {
        return None;
    }
    Some(TsDiag {
        file: file.replace('\\', "/"),
        line: l.parse().ok()?,
        col: c.parse().ok()?,
        severity: sev.into(),
        code: code.into(),
        message: msg.into(),
    })
}

/// Whether a tsc error comes from a tier decorator the compiler removes
/// (Go's typecheck.isTierDiagnostic).
fn is_tier_diagnostic(code: &str, message: &str, line: &str, col: i64) -> bool {
    let t = line.trim_start_matches([' ', '\t']);
    let Some(rest) = t.strip_prefix('@') else {
        return false;
    };
    let name_len = rest.bytes().take_while(|b| b.is_ascii_lowercase()).count();
    let name = &rest[..name_len];
    if !matches!(
        name,
        "server" | "static" | "runtime" | "client" | "host" | "renderer"
    ) {
        return false;
    }
    let after = &rest[name_len..];
    if !(after.is_empty() || after.starts_with([' ', '\t']) || after == "\r") {
        return false;
    }
    let start = line.find('@').map_or(0, |i| i + 1) as i64;
    if col != start && col != start + 1 {
        return false;
    }
    match code {
        "1206" | "1212" | "1213" | "1214" => true,
        "2304" => message.contains(&format!("'{name}'")),
        _ => false,
    }
}

/// tsc's output without the tier decorator errors: (kept, dropped).
fn filter_tsc(output: &str, root: &Path) -> (String, usize) {
    let mut files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut kept = String::new();
    let mut dropped = 0;
    let mut skipping = false;
    for line in output.split_inclusive('\n') {
        if line.starts_with(' ') {
            if !skipping {
                kept.push_str(line);
            }
            continue;
        }
        skipping = false;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if let Some(d) = tsc_line(trimmed).filter(|d| d.severity == "error") {
            let lines = files.entry(d.file.clone()).or_insert_with(|| {
                let p = Path::new(&d.file);
                let abs = if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    root.join(p)
                };
                std::fs::read_to_string(abs)
                    .map(|s| s.split('\n').map(str::to_string).collect())
                    .unwrap_or_default()
            });
            let src_line = usize::try_from(d.line - 1)
                .ok()
                .and_then(|i| lines.get(i))
                .map_or("", String::as_str);
            if is_tier_diagnostic(d.code.trim_start_matches("TS"), &d.message, src_line, d.col) {
                dropped += 1;
                skipping = true;
                continue;
            }
        }
        kept.push_str(line);
    }
    (kept, dropped)
}

/// tsc diagnostics and the lines that are not part of one.
fn parse_tsc(out: &str) -> (Vec<TsDiag>, Vec<String>) {
    let mut diags: Vec<TsDiag> = Vec::new();
    let mut other = Vec::new();
    for line in out.split('\n') {
        let line = line.trim_end_matches('\r');
        if let Some(d) = tsc_line(line) {
            diags.push(d);
        } else if !line.trim().is_empty() {
            match diags.last_mut() {
                Some(last) if line.starts_with(' ') => {
                    last.message.push('\n');
                    last.message.push_str(line.trim());
                }
                _ => other.push(line.to_string()),
            }
        }
    }
    (diags, other)
}

/// `krate` followed by quotes, commas or spaces and then `word`.
fn runs_krate(line: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(i) = line[from..].find("krate").map(|i| i + from) {
        let rest = &line[i + 5..];
        let gap = rest
            .bytes()
            .take_while(|b| {
                matches!(
                    b,
                    b'"' | b'\'' | b',' | b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c
                )
            })
            .count();
        if gap > 0 && rest[gap..].starts_with(word) {
            let after = rest[gap + word.len()..].bytes().next();
            if !after.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return true;
            }
        }
        from = i + 5;
    }
    false
}

/// Lines of a tailwind config that use Node APIs: require calls, imports of
/// node: or fs/path/os/child_process, and `process.` reads.
fn node_api_lines(rel: &str, src: &str) -> Vec<usize> {
    struct V(Vec<u32>);
    impl<'a> Visit<'a> for V {
        fn visit_call_expression(&mut self, c: &oxc_ast::ast::CallExpression<'a>) {
            if matches!(&c.callee, Expression::Identifier(id) if id.name == "require") {
                self.0.push(c.span.start);
            }
            oxc_ast_visit::walk::walk_call_expression(self, c);
        }
        fn visit_import_declaration(&mut self, i: &ImportDeclaration<'a>) {
            let s = i.source.value.as_str().unwrap_or("");
            if s.starts_with("node:") || matches!(s, "fs" | "path" | "os" | "child_process") {
                self.0.push(i.source.span.start);
            }
        }
        fn visit_member_expression(&mut self, m: &MemberExpression<'a>) {
            if matches!(m.object(), Expression::Identifier(id) if id.name == "process") {
                self.0.push(m.object().span_start());
            }
            oxc_ast_visit::walk::walk_member_expression(self, m);
        }
    }
    let alloc = oxc_allocator::Allocator::default();
    let st = oxc_span::SourceType::from_path(rel).unwrap_or_default();
    let ret = oxc_parser::Parser::new(&alloc, src, st).parse();
    let mut v = V(Vec::new());
    v.visit_program(&ret.program);
    let mut lines: Vec<usize> =
        v.0.iter()
            .map(|o| src[..*o as usize].matches('\n').count() + 1)
            .collect();
    lines.sort_unstable();
    lines.dedup();
    lines
}

trait SpanStart {
    fn span_start(&self) -> u32;
}

impl SpanStart for Expression<'_> {
    fn span_start(&self) -> u32 {
        oxc_span::GetSpan::span(self).start
    }
}

impl Service {
    /// Go's grepProjectFiles: `rel:line` of each matching line.
    fn grep_files(
        &self,
        files: &[String],
        max: usize,
        matches: &dyn Fn(&str) -> bool,
    ) -> Vec<String> {
        let mut hits = Vec::new();
        for rel in files {
            let Ok((abs, _)) = self.resolve_project_path(rel) else {
                continue;
            };
            let Ok(meta) = std::fs::metadata(&abs) else {
                continue;
            };
            if meta.is_dir() || meta.len() > 512 << 10 || self.policy.denied(rel) {
                continue;
            }
            let Ok(data) = std::fs::read(&abs) else {
                continue;
            };
            for (i, line) in String::from_utf8_lossy(&data).split('\n').enumerate() {
                if matches(line) && hits.len() < max {
                    hits.push(format!("{rel}:{}", i + 1));
                }
            }
        }
        hits
    }

    fn ops_files(&self) -> Vec<String> {
        let mut files: Vec<String> = [
            "package.json",
            "Dockerfile",
            "docker-compose.yml",
            "docker-compose.yaml",
            "Procfile",
            "netlify.toml",
            "vercel.json",
            ".devcontainer/devcontainer.json",
        ]
        .map(String::from)
        .to_vec();
        for dir in [".github/workflows", "scripts", ".gitlab"] {
            let Ok((abs, _)) = self.resolve_project_path(dir) else {
                continue;
            };
            let mut stack = vec![abs];
            let mut found = Vec::new();
            while let Some(d) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&d) else {
                    continue;
                };
                for e in rd.flatten() {
                    if e.path().is_dir() {
                        stack.push(e.path());
                    } else {
                        found.push(e.path());
                    }
                }
            }
            found.sort();
            files.extend(
                found
                    .iter()
                    .map(|p| self.rel_to_root(p))
                    .filter(|r| !r.is_empty()),
            );
        }
        files
    }

    pub(super) fn upgrade(&self, a: &Value) -> ToolResult {
        let apply = arg_bool(a, "apply", false);
        let run_build = arg_bool(a, "build", true);
        let to = version_minor(env!("CARGO_PKG_VERSION"));
        let mut steps = Vec::new();
        let mut installed: BTreeMap<&str, String> = BTreeMap::new();
        for pkg in ["@krate/core", "@krate/runtime", "@krate/components"] {
            let v = self.installed_version(pkg);
            if !v.is_empty() {
                installed.insert(pkg, v);
            }
        }
        let from = installed.get("@krate/core").cloned().unwrap_or_default();
        let minors: std::collections::BTreeSet<String> =
            installed.values().map(|v| version_minor(v)).collect();
        let st = if installed.is_empty() {
            step(
                "versions",
                "Keep @krate/core, @krate/runtime and @krate/components on one minor",
                "info",
                "no @krate/* packages found in node_modules; install dependencies first",
            )
        } else if minors.len() > 1 {
            let mut s = step(
                "versions",
                "Keep @krate/core, @krate/runtime and @krate/components on one minor",
                "action",
                "the packages are on different minors",
            );
            s.evidence = installed.iter().map(|(k, v)| format!("{k}@{v}")).collect();
            s.fix = Some(go_map(vec![
                (
                    "command",
                    json!(format!(
                        "{} add @krate/core@latest @krate/runtime@latest @krate/components@latest",
                        self.package_manager()
                    )),
                ),
                ("runBy", json!("you (changes dependencies)")),
            ]));
            s
        } else {
            step(
                "versions",
                "Keep @krate/core, @krate/runtime and @krate/components on one minor",
                "ok",
                format!(
                    "all installed @krate/* packages are on {}",
                    version_minor(&from)
                ),
            )
        };
        steps.push(st);

        let plan = crate::fix::plan_with_codes(&self.root, &[]);
        let mut st = step(
            "safe-fixes",
            "tsconfig baseUrl and conservative codemods (krate fix)",
            "",
            "",
        );
        let mut pending_changes = 0;
        match &plan {
            Err(e) => {
                st.status = "manual".into();
                st.detail = e.clone();
            }
            Ok(p) if p.changes.is_empty() => {
                st.status = "ok".into();
                st.detail = "krate fix has nothing to change".into();
            }
            Ok(p) => {
                pending_changes = p.changes.len();
                st.status = "action".into();
                st.detail = format!(
                    "{} safe rewrite(s) in {} file(s)",
                    p.changes.len(),
                    p.files.len()
                );
                st.evidence = p
                    .changes
                    .iter()
                    .take(8)
                    .map(|c| format!("{} {}:{}:{}", c.code, c.file, c.line, c.col))
                    .collect();
                st.fix = Some(go_map(vec![
                    ("args", json!({"apply": true})),
                    ("tool", json!("apply_safe_fixes")),
                ]));
            }
        }
        if let Ok(p) = &plan
            && !p.skipped.is_empty()
        {
            st.evidence.push(format!(
                "{} file(s) skipped (parse errors)",
                p.skipped.len()
            ));
        }
        steps.push(st);

        if let Ok(data) = std::fs::read(self.root.join("package.json"))
            && let Ok(pj) = serde_json::from_slice::<Value>(&data)
        {
            let tw = format!(
                "{}{}",
                pj["dependencies"]["tailwindcss"].as_str().unwrap_or(""),
                pj["devDependencies"]["tailwindcss"].as_str().unwrap_or("")
            );
            if !tw.is_empty() {
                let mut s = step(
                    "tailwind",
                    "Tailwind output follows v4",
                    "manual",
                    "rings, shadows, blurs and colours render differently and a CSS reset is added; rename the classes or set tailwind.preflight: false",
                );
                s.evidence = vec![format!("tailwindcss {tw}")];
                steps.push(s);
            }
        }
        let ops = self.ops_files();
        let containers: Vec<String> = [
            "Dockerfile",
            "docker-compose.yml",
            "docker-compose.yaml",
            ".devcontainer/devcontainer.json",
        ]
        .map(String::from)
        .to_vec();
        let hits = self.grep_files(&containers, 5, &|l| runs_krate(l, "dev"));
        if !hits.is_empty() {
            let mut s = step(
                "dev-host",
                "krate dev binds 127.0.0.1",
                "manual",
                "a container or devcontainer runs krate dev: it is no longer reachable from outside; add --host 0.0.0.0",
            );
            s.evidence = hits;
            steps.push(s);
        }
        let hits = self.grep_files(&ops, 8, &|l| runs_krate(l, "start"));
        if !hits.is_empty() {
            let mut s = step(
                "start-no-build",
                "krate start no longer builds",
                "manual",
                "run krate build first, or use krate serve (build then serve)",
            );
            s.evidence = hits;
            steps.push(s);
        }
        for n in [
            "tailwind.config.ts",
            "tailwind.config.js",
            "tailwind.config.mjs",
            "tailwind.config.cjs",
        ] {
            let Ok(src) = std::fs::read_to_string(self.root.join(n)) else {
                continue;
            };
            if self.policy.denied(n) || src.len() > 512 << 10 {
                continue;
            }
            let h: Vec<String> = node_api_lines(n, &src)
                .into_iter()
                .take(5)
                .map(|l| format!("{n}:{l}"))
                .collect();
            if !h.is_empty() {
                let mut s = step(
                    "tailwind-sandbox",
                    "tailwind.config runs in the config sandbox",
                    "manual",
                    "the config uses Node APIs the sandbox may not provide; check the API subset in the upgrade guide",
                );
                s.evidence = h;
                steps.push(s);
            }
        }
        let hits = self.grep_files(&ops, 8, &|l| l.contains("dist/manifest.json"));
        if !hits.is_empty() {
            let mut s = step(
                "manifest-path",
                "Manifest moved to dist/.krate/manifest.json",
                "action",
                "scripts read dist/manifest.json, which no longer exists",
            );
            s.evidence = hits;
            s.fix = Some(
                json!({"edit": "replace dist/manifest.json with dist/.krate/manifest.json in the files listed"}),
            );
            steps.push(s);
        }
        let hits = self.grep_files(&ops, 8, &|l| {
            l.contains("node_modules/@krate/core/bin/krate")
        });
        if !hits.is_empty() {
            let mut s = step(
                "bin-krate",
                "@krate/core/bin/krate is gone",
                "action",
                "use krate, npx krate or node_modules/.bin/krate",
            );
            s.evidence = hits;
            steps.push(s);
        }
        if run_build {
            self.report_progress(0.0, 1.0, "building to find new hard errors");
            let mut s = step(
                "build-errors",
                "Errors that 0.4 let through",
                "ok",
                "the project builds",
            );
            if let Err(f) = self.run_build() {
                s.status = "action".into();
                s.detail = format!(
                    "the build fails with {} diagnostic(s); use explain_diagnostic on each code",
                    f.diags.len()
                );
                for d in f.diags.iter().take(8) {
                    let mut file = d.file.clone();
                    let rel = self.rel_to_root(Path::new(&file));
                    if !rel.is_empty() {
                        file = rel;
                    }
                    let code = if d.code.is_empty() {
                        "no-code".to_string()
                    } else {
                        d.code.to_string()
                    };
                    let first = d.message.split('\n').next().unwrap_or("");
                    s.evidence.push(format!(
                        "{code} {}:{} {first}",
                        file.replace('\\', "/"),
                        d.line
                    ));
                }
                if f.diags.is_empty() {
                    s.evidence
                        .push(f.msg.split('\n').next().unwrap_or("").to_string());
                }
                s.fix = Some(json!({"tool": "get_diagnostics"}));
            }
            steps.push(s);
        }
        steps.push(step("server-hardening", "Server hardening changes", "info", "middleware runs on more URLs and proxy headers are read differently; see krate://docs/guides/upgrading (Server behaviour changes)"));
        let pending = steps
            .iter()
            .filter(|s| s.status == "action" || s.status == "manual")
            .count();
        let mut res = vec![
            ("from", json!(from)),
            ("to", json!(to)),
            ("steps", json!(steps)),
            ("pending", json!(pending)),
            ("guide", json!("krate://docs/guides/upgrading")),
        ];
        if !from.is_empty() && !to.is_empty() && version_minor(&from) == to {
            res.push(("note", json!("the installed packages already match this compiler's minor version; the steps below are still worth checking")));
        }
        if apply {
            if pending_changes == 0 {
                res.push((
                    "applied",
                    json!("nothing to apply: no safe codemods are pending"),
                ));
            } else {
                let r = self.apply_safe_fixes(&json!({"apply": true}));
                if r.rpc.is_some() || r.is_error {
                    return r;
                }
                res.push((
                    "applied",
                    json!("applied the safe codemods as one transaction (undo restores them)"),
                ));
                if let Some(t) = r.content.first().and_then(|c| c["text"].as_str()) {
                    res.push(("applyResult", json!(truncate_text(t, 4000).0)));
                }
            }
        } else {
            res.push(("dryRun", json!(true)));
            res.push(("hint", json!("pass apply: true to run the safe codemods; dependency and script changes are listed for you to make")));
        }
        json_result(go_map(res))
    }

    pub(super) fn typecheck(&self, a: &Value) -> ToolResult {
        if self.policy.read_only_mode {
            return error("typecheck is disabled by readOnlyMode in .krate/mcp.json");
        }
        if !self.allowed_tasks().contains("typecheck") {
            return error(super::diag::gated_refusal(
                "typecheck",
                "typecheck",
                "runs the project's TypeScript compiler",
            ));
        }
        let mut tsc = None;
        let mut dir = Some(self.root.as_path());
        while let Some(d) = dir {
            let p = d.join("node_modules/typescript/bin/tsc");
            if p.exists() {
                tsc = Some(p);
                break;
            }
            dir = d.parent();
        }
        let Some(tsc) = tsc else {
            return error(
                "typescript is not installed in this project (npm install -D typescript)",
            );
        };
        let typed: Vec<krate_build::site::TypedRoute> = self
            .config()
            .ok()
            .and_then(|c| super::pages::route_list(&self.root, &c).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|r| krate_build::site::TypedRoute {
                pattern: r.route,
                source: r.source,
                mode: r.mode,
            })
            .collect();
        let content = self.root.join(".krate/types/content.d.ts").exists();
        if let Err(e) = krate_build::write_route_types(&self.root, &typed, content) {
            return error(format!("generating route types: {e}"));
        }
        self.report_progress(0.0, 1.0, "running tsc");
        let out = match std::process::Command::new("node")
            .arg(&tsc)
            .args(["--noEmit", "--pretty", "false"])
            .current_dir(&self.root)
            .output()
        {
            Ok(o) => o,
            Err(e) => return error(format!("running tsc: {e}")),
        };
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let (kept, dropped) = filter_tsc(&text, &self.root);
        self.report_progress(1.0, 1.0, "tsc complete");
        let (mut diags, other) = parse_tsc(&kept);
        let errors = diags.iter().filter(|d| d.severity == "error").count();
        let warnings = diags.iter().filter(|d| d.severity == "warning").count();
        let f = arg_str(a, "file").replace('\\', "/");
        if !f.is_empty() {
            diags.retain(|d| d.file == f);
        }
        let (page, next) = match paginate(&diags, a, 50, 500) {
            Ok(p) => p,
            Err(e) => return super::tools::rpc_invalid(e),
        };
        json_result(go_map(vec![
            ("ok", json!(errors == 0)),
            ("errors", json!(errors)),
            ("warnings", json!(warnings)),
            ("ignoredTierDiagnostics", json!(dropped)),
            ("diagnostics", json!(page)),
            ("nextCursor", json!(next)),
            ("other", nil_vec(&other)),
            (
                "note",
                json!(
                    "tsc --noEmit after generating route types; errors about tier decorators (@server, @client) that the compiler removes are filtered out"
                ),
            ),
        ]))
    }

    pub(super) fn migrate_nextjs(&self, a: &Value) -> ToolResult {
        let opts = crate::migrate::ScanOptions {
            no_update_package: !arg_bool(a, "updatePackage", true),
            krate_version: env!("CARGO_PKG_VERSION").into(),
            ..Default::default()
        };
        let rep = match crate::migrate::scan_next_with_options(&self.root.to_string_lossy(), &opts)
        {
            Ok(r) => r,
            Err(e) => return error(format!("scanning for a Next.js project: {e}")),
        };
        let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
        let mut overwrites = 0;
        let files: Vec<Value> = rep
            .files
            .iter()
            .map(|f| {
                let kind = serde_json::to_value(f.kind).unwrap_or(Value::Null);
                *kinds
                    .entry(kind.as_str().unwrap_or("").to_string())
                    .or_default() += 1;
                if f.overwrites {
                    overwrites += 1;
                }
                let mut m = serde_json::Map::new();
                m.insert("kind".into(), kind);
                if !f.source.is_empty() {
                    m.insert("source".into(), json!(f.source));
                }
                m.insert("target".into(), json!(f.target));
                if f.conflict {
                    m.insert("conflict".into(), json!(true));
                }
                if f.overwrites {
                    m.insert("overwrites".into(), json!(true));
                }
                if !f.rewrites.is_empty() {
                    m.insert("rewrites".into(), json!(f.rewrites));
                }
                Value::Object(m)
            })
            .collect();
        let (fpage, fnext) = match paginate(&files, a, 60, 400) {
            Ok(p) => p,
            Err(e) => return super::tools::rpc_invalid(e),
        };
        let pf = rep
            .preflight
            .clone()
            .unwrap_or_else(|| crate::migrate::compute_preflight(&rep));
        let rv = serde_json::to_value(&rep).unwrap_or(Value::Null);
        json_result(go_map(vec![
            ("framework", rv["framework"].clone()),
            ("detected", rv["detected"].clone()),
            (
                "preflightText",
                json!(crate::migrate::format_preflight(&pf)),
            ),
            (
                "preflight",
                serde_json::to_value(&pf).unwrap_or(Value::Null),
            ),
            ("fileCount", json!(files.len())),
            ("byKind", json!(kinds)),
            ("overwrites", json!(overwrites)),
            ("files", json!(fpage)),
            ("nextCursor", json!(fnext)),
            ("routes", rv["routes"].clone()),
            ("manual", rv["manual"].clone()),
            ("warnings", rv["warnings"].clone()),
            (
                "apply",
                json!(
                    "this tool only plans. Apply with `krate migrate nextjs --apply` (backs up every overwritten file; `krate migrate rollback <dir>` reverts), then run build and get_diagnostics."
                ),
            ),
            ("guide", json!("krate://docs/guides/migrating-from-nextjs")),
        ]))
    }

    pub(super) fn audit_page(&self, a: &Value) -> ToolResult {
        let category = arg_str(a, "category");
        if !matches!(
            category.as_str(),
            "" | "all" | "a11y" | "seo" | "perf" | "links"
        ) {
            return error("category must be one of: all, a11y, seo, perf, links");
        }
        let severity = arg_str(a, "severity");
        if !matches!(severity.as_str(), "" | "all" | "error" | "warning") {
            return error("severity must be one of: all, error, warning");
        }
        let route = arg_str(a, "route");
        if !route.is_empty()
            && let Err(e) = self.find_page(&route)
        {
            return error(e);
        }
        self.report_progress(0.0, 1.0, "running quality checks");
        // The checks read the page records of a build (sources, weights).
        let run = match self.run_build() {
            Ok(r) => r,
            Err(f) => {
                return error(format!(
                    "running checks: build failed: {}\n\n{}",
                    f.msg, f.out
                ));
            }
        };
        let (findings, fail_on) = match self.check_site(Some(&run.report), &run.out_dir) {
            Ok(v) => v,
            Err(e) => return error(format!("running checks: {e}")),
        };
        self.report_progress(1.0, 1.0, "checks complete");
        let mut kept = Vec::new();
        let mut matched = Vec::new();
        let mut by_cat: BTreeMap<String, usize> = BTreeMap::new();
        let mut by_rule: BTreeMap<String, usize> = BTreeMap::new();
        let mut locate = super::diag::Locator {
            root: &self.root,
            seen: std::collections::HashMap::new(),
        };
        for f in &findings {
            let sev = f.severity.to_string();
            let mut cat = f.category.clone();
            if (f.rule.starts_with("links") || f.rule.contains("link")) && category == "links" {
                cat = "links".into();
            }
            if !category.is_empty()
                && category != "all"
                && cat != category
                && f.category != category
            {
                continue;
            }
            if !severity.is_empty() && severity != "all" && !sev.eq_ignore_ascii_case(&severity) {
                continue;
            }
            if !route.is_empty() && f.route != route {
                continue;
            }
            *by_cat.entry(f.category.clone()).or_default() += 1;
            *by_rule.entry(f.rule.clone()).or_default() += 1;
            matched.push(f.clone());
            let file = f.file.replace('\\', "/");
            let (mut line, mut col, mut approx) = (f.line, f.col, false);
            if line == 0 {
                (line, col, approx) = match locate.next(&f.rule, &file) {
                    Some((l, c)) => (l, c, true),
                    None => (0, 0, false),
                };
            }
            kept.push(AuditFinding {
                rule: f.rule.clone(),
                category: f.category.clone(),
                severity: sev,
                route: f.route.clone(),
                file,
                line,
                col,
                approximate: approx,
                message: f.message.clone(),
                hint: f.hint.clone(),
            });
        }
        let (errs, warns) = krate_build::check::counts(&matched);
        let (page, next) = match paginate(&kept, a, 30, 300) {
            Ok(p) => p,
            Err(e) => return super::tools::rpc_invalid(e),
        };
        json_result(go_map(vec![
            ("total", json!(kept.len())),
            ("errors", json!(errs)),
            ("warnings", json!(warns)),
            ("failOn", json!(fail_on.to_string())),
            (
                "failing",
                json!(krate_build::check::failing(&findings, fail_on)),
            ),
            ("byCategory", json!(by_cat)),
            ("byRule", json!(by_rule)),
            ("findings", json!(page)),
            ("nextCursor", json!(next)),
            ("knownRules", json!(krate_build::check::known_rule_ids())),
            (
                "note",
                json!(
                    "file:line:col point into the source when the rule can locate it; route-level findings have only a route"
                ),
            ),
        ]))
    }
}
