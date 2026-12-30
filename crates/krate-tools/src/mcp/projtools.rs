//! Project overview tools (Go's tools_project.go): get_project_metadata,
//! env_check, bundle_report and compat_check.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use oxc_ast::ast::{Expression, MemberExpression};
use oxc_ast_visit::Visit;
use serde::Serialize;
use serde_json::{Value, json};

use super::htmlinfo::parse_html_info;
use super::pagetools::nil_vec;
use super::project::{clamp_int, paginate};
use super::service::Service;
use super::tools::{ToolResult, error, go_map, json_result, require_str};

const BUILTIN_ENV: &[&str] = &[
    "NODE_ENV",
    "MODE",
    "DEV",
    "PROD",
    "BASE_URL",
    "SSR",
    "KRATE_ENV",
    "PORT",
    "HOME",
    "PATH",
    "PWD",
    "CI",
    "TZ",
    "LANG",
    "HOSTNAME",
];

fn is_script_file(p: &str) -> bool {
    matches!(
        krate_config::paths::ext(&p.to_ascii_lowercase()),
        ".tsx" | ".ts" | ".mts" | ".jsx" | ".js" | ".mjs" | ".cjs"
    )
}

/// The variable a `.env` line declares (`[export ]NAME=`), if any.
fn env_decl_name(line: &str) -> Option<&str> {
    let t = line.trim_start();
    let t = t
        .strip_prefix("export")
        .filter(|r| r.starts_with(char::is_whitespace))
        .map_or(t, str::trim_start);
    let end = t
        .char_indices()
        .find(|(i, c)| !(c.is_ascii_alphanumeric() || *c == '_') || (*i == 0 && c.is_ascii_digit()))
        .map_or(t.len(), |(i, _)| i);
    if end == 0 {
        return None;
    }
    t[end..].trim_start().starts_with('=').then(|| &t[..end])
}

/// Reads of `process.env.X`, `process.env["X"]` and `import.meta.env.X`:
/// (name, byte offset).
fn env_reads(rel: &str, src: &str) -> Vec<(String, u32)> {
    struct V(Vec<(String, u32)>);
    fn is_env_object(e: &Expression<'_>) -> bool {
        match e.without_parentheses() {
            Expression::StaticMemberExpression(m) => {
                m.property.name == "env"
                    && (matches!(&m.object, Expression::Identifier(id) if id.name == "process")
                        || matches!(&m.object, Expression::ImportMeta(_)))
            }
            _ => false,
        }
    }
    impl<'a> Visit<'a> for V {
        fn visit_member_expression(&mut self, m: &MemberExpression<'a>) {
            match m {
                MemberExpression::StaticMemberExpression(s) if is_env_object(&s.object) => {
                    self.0.push((s.property.name.to_string(), s.span.start));
                }
                MemberExpression::ComputedMemberExpression(c) if is_env_object(&c.object) => {
                    if let Expression::StringLiteral(l) = &c.expression
                        && let Some(v) = l.value.as_str()
                    {
                        // Go's pattern only matches process.env[...].
                        if matches!(&c.object, Expression::StaticMemberExpression(o) if matches!(&o.object, Expression::Identifier(_)))
                        {
                            self.0.push((v.to_string(), c.span.start));
                        }
                    }
                }
                _ => {}
            }
            oxc_ast_visit::walk::walk_member_expression(self, m);
        }
    }
    let alloc = oxc_allocator::Allocator::default();
    let st = oxc_span::SourceType::from_path(rel)
        .unwrap_or_default()
        .with_module(true);
    let st = if st.is_typescript() && rel.ends_with(".ts") {
        st
    } else {
        st.with_jsx(true)
    };
    let ret = oxc_parser::Parser::new(&alloc, src, st).parse();
    let mut v = V(Vec::new());
    v.visit_program(&ret.program);
    v.0.sort_by_key(|x| x.1);
    v.0
}

#[derive(Serialize)]
struct Decl {
    name: String,
    files: Vec<String>,
    public: bool,
    #[serde(rename = "secretLike")]
    secret_like: bool,
    used: bool,
}

#[derive(Serialize)]
struct Loc {
    file: String,
    line: usize,
}

#[derive(Serialize)]
struct Use {
    name: String,
    locations: Vec<Loc>,
    declared: bool,
    #[serde(rename = "setInShell")]
    set_in_shell: bool,
    #[serde(
        rename = "inClientTierCode",
        skip_serializing_if = "std::ops::Not::not"
    )]
    client_tier: bool,
    public: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    issue: String,
}

#[derive(Clone, Serialize)]
struct RouteCost {
    route: String,
    mode: String,
    #[serde(rename = "jsBytes")]
    js_bytes: u64,
    #[serde(rename = "jsGzipBytes")]
    js_gzip: u64,
    #[serde(rename = "cssBytes")]
    css_bytes: u64,
    #[serde(rename = "htmlBytes")]
    html_bytes: u64,
    #[serde(rename = "totalBytes")]
    total: u64,
    scripts: usize,
    #[serde(rename = "overBudget", skip_serializing_if = "Vec::is_empty")]
    over: Vec<String>,
}

#[derive(Clone, Serialize)]
struct Asset {
    file: String,
    #[serde(rename = "type")]
    typ: String,
    bytes: u64,
    #[serde(rename = "gzipBytes")]
    gzip: u64,
    routes: usize,
}

/// Go's excerpt: about n bytes around the first query term, snapped to
/// word boundaries.
pub(super) fn excerpt(text: &str, query: &str, n: usize) -> String {
    if text.is_empty() {
        return String::new();
    }
    let lower = text.to_lowercase();
    let idx = query
        .to_lowercase()
        .split_whitespace()
        .filter_map(|t| lower.find(t))
        .min();
    let is_space = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r');
    let b = text.as_bytes();
    let Some(idx) = idx else {
        if text.len() > n {
            let mut cut = n;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            return format!("{}...", text[..cut].trim());
        }
        return text.trim().to_string();
    };
    let mut start = idx.saturating_sub(n / 2);
    while start > 0 && !is_space(b[start - 1]) {
        start -= 1;
    }
    let mut end = (start + n).min(text.len());
    while end < text.len() && !is_space(b[end]) {
        end += 1;
    }
    let mut out = text[start..end].trim().to_string();
    if start > 0 {
        out = format!("...{out}");
    }
    if end < text.len() {
        out.push_str("...");
    }
    out
}

fn is_pkg_char(c: u8) -> bool {
    matches!(c, b'-' | b'_' | b'/' | b'@' | b'0'..=b'9' | b'a'..=b'z')
}

impl Service {
    fn public_env_name(&self, name: &str) -> bool {
        self.config()
            .map(|c| {
                c.public_env_prefixes()
                    .iter()
                    .any(|p| name.starts_with(p.as_str()))
            })
            .unwrap_or(false)
    }

    /// A dependency's manifest, found the way Node finds it (walking up).
    fn installed_package(&self, pkg: &str) -> Option<Value> {
        let mut dir = Some(self.root.as_path());
        while let Some(d) = dir {
            if let Ok(data) = std::fs::read(d.join("node_modules").join(pkg).join("package.json"))
                && let Ok(v) = serde_json::from_slice::<Value>(&data)
                && v.is_object()
            {
                return Some(v);
            }
            dir = d.parent();
        }
        None
    }

    pub(super) fn installed_version(&self, pkg: &str) -> String {
        self.installed_package(pkg)
            .and_then(|p| p["version"].as_str().map(str::to_string))
            .unwrap_or_default()
    }

    pub(super) fn env_check(&self, a: &Value) -> ToolResult {
        if self.policy.is_invalid() {
            return error("the project policy file is malformed; fix .krate/mcp.json");
        }
        let mut declared: BTreeMap<String, Decl> = BTreeMap::new();
        let mut entries: Vec<_> = std::fs::read_dir(&self.root)
            .map(|rd| rd.flatten().collect())
            .unwrap_or_default();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let n = e.file_name().to_string_lossy().into_owned();
            if e.path().is_dir() || !(n == ".env" || n.starts_with(".env.")) {
                continue;
            }
            let Ok(data) = std::fs::read(e.path()) else {
                continue;
            };
            if data.len() > 1 << 20 {
                continue;
            }
            // Only the names are kept; values are never read into a result.
            for line in String::from_utf8_lossy(&data).lines() {
                if let Some(name) = env_decl_name(line) {
                    let d = declared.entry(name.to_string()).or_insert_with(|| Decl {
                        name: name.to_string(),
                        files: Vec::new(),
                        public: self.public_env_name(name),
                        secret_like: super::audit::secret_env_key(name),
                        used: false,
                    });
                    d.files.push(n.clone());
                }
            }
        }

        let mut files: Vec<String> = [
            "middleware.ts",
            "middleware.js",
            "krate.config.ts",
            "krate.config.js",
            "krate.config.mjs",
            "tailwind.config.ts",
            "tailwind.config.js",
        ]
        .map(String::from)
        .to_vec();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for r in ["src", "api", "server", "lib", "app", "pages", "src/api"] {
            let Ok((abs, _)) = self.resolve_project_path(r) else {
                continue;
            };
            let mut found = Vec::new();
            collect_scripts(&abs, &mut found);
            for p in found {
                let rel = self.rel_to_root(&p);
                if !rel.is_empty() && seen.insert(rel.clone()) {
                    files.push(rel);
                }
            }
        }
        let mut uses: BTreeMap<String, Use> = BTreeMap::new();
        let mut scanned = 0;
        for rel in &files {
            if self.policy.denied(rel) {
                continue;
            }
            let Ok((abs, _)) = self.resolve_project_path(rel) else {
                continue;
            };
            let Ok(meta) = std::fs::metadata(&abs) else {
                continue;
            };
            if meta.len() > 1 << 20 {
                continue;
            }
            let Ok(data) = std::fs::read(&abs) else {
                continue;
            };
            let text = String::from_utf8_lossy(&data);
            let reads = env_reads(rel, &text);
            if reads.is_empty() {
                continue;
            }
            scanned += 1;
            let client_tier = rel.starts_with("src/")
                && !rel.starts_with("src/api/")
                && self.analyze_module(rel).is_ok_and(|m| m.tier == "client");
            for (name, off) in reads {
                if BUILTIN_ENV.contains(&name.as_str()) {
                    continue;
                }
                let u = uses.entry(name.clone()).or_insert_with(|| Use {
                    declared: declared.contains_key(&name),
                    set_in_shell: std::env::var_os(&name).is_some(),
                    public: self.public_env_name(&name),
                    name: name.clone(),
                    locations: Vec::new(),
                    client_tier: false,
                    issue: String::new(),
                });
                if u.locations.len() < 10 {
                    let line = text[..off as usize].matches('\n').count() + 1;
                    u.locations.push(Loc {
                        file: rel.clone(),
                        line,
                    });
                }
                if client_tier {
                    u.client_tier = true;
                }
            }
        }
        let (mut missing, mut exposure, mut client_read) = (Vec::new(), Vec::new(), Vec::new());
        let mut use_list = Vec::new();
        for (name, mut u) in uses {
            if let Some(d) = declared.get_mut(&name) {
                d.used = true;
            }
            if !u.declared && !u.set_in_shell {
                u.issue = "used but not declared in any .env file and not set in the shell".into();
                missing.push(name);
            } else if u.public && super::audit::secret_env_key(&name) {
                u.issue = "secret-like name with the KRATE_PUBLIC_ prefix: its value is inlined into client JavaScript".into();
                exposure.push(name);
            } else if u.client_tier && !u.public {
                u.issue = "read in client-tier code without the KRATE_PUBLIC_ prefix: undefined in the browser (fine only for build-time use)".into();
                client_read.push(name);
            }
            use_list.push(u);
        }
        let mut unused = Vec::new();
        let mut decls = Vec::new();
        for (name, mut d) in declared {
            d.files.sort();
            d.files.dedup();
            if !d.used {
                unused.push(name);
            }
            decls.push(serde_json::to_value(&d).unwrap_or(Value::Null));
        }
        let (page, next) = match paginate(&decls, a, 100, 500) {
            Ok(p) => p,
            Err(e) => return super::tools::rpc_invalid(e),
        };
        json_result(go_map(vec![
            ("filesScanned", json!(scanned)),
            ("declared", json!(page)),
            ("declaredNext", json!(next)),
            ("used", nil_vec(&use_list)),
            ("missing", nil_vec(&missing)),
            ("unused", nil_vec(&unused)),
            ("secretExposure", nil_vec(&exposure)),
            ("clientTierReads", nil_vec(&client_read)),
            (
                "note",
                json!(
                    "only variable names are reported; values are never read into the result. Vars set in the shell count as provided."
                ),
            ),
        ]))
    }

    pub(super) fn bundle_report(&self, a: &Value) -> ToolResult {
        let out = self.out_dir_abs();
        if !out.exists() {
            return error("no build output; run the build tool first");
        }
        let mut assets: Vec<Asset> = Vec::new();
        let mut totals: BTreeMap<String, u64> = BTreeMap::new();
        let mut stack = vec![out.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                let rel = p
                    .strip_prefix(&out)
                    .map(|r| r.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                if p.is_dir() {
                    if rel != ".krate" {
                        stack.push(p);
                    }
                    continue;
                }
                let typ = match krate_config::paths::ext(&rel.to_ascii_lowercase()) {
                    ".js" | ".mjs" => "js",
                    ".css" => "css",
                    ".html" => "html",
                    _ => continue,
                };
                let Ok(meta) = e.metadata() else { continue };
                *totals.entry(format!("{typ}Bytes")).or_default() += meta.len();
                assets.push(Asset {
                    file: rel,
                    typ: typ.into(),
                    bytes: meta.len(),
                    gzip: 0,
                    routes: 0,
                });
            }
        }
        let cfg = self.config().ok();
        let chk = cfg
            .as_ref()
            .and_then(|c| krate_build::check::site::config(c, &self.root, false).ok())
            .unwrap_or_default();
        let routes = cfg
            .as_ref()
            .and_then(|c| super::pages::route_list(&self.root, c).ok())
            .unwrap_or_default();
        let mut usage: BTreeMap<String, usize> = BTreeMap::new();
        let mut costs: Vec<RouteCost> = Vec::new();
        for r in &routes {
            let Ok((data, _)) = self.read_built(&r.route, 4 << 20) else {
                continue;
            };
            let info = parse_html_info(&String::from_utf8_lossy(&data));
            let (as_, t) = self.page_assets(&info, data.len());
            let g = |k: &str| t.get(k).copied().unwrap_or(0);
            let mut rc = RouteCost {
                route: r.route.clone(),
                mode: r.mode.clone(),
                js_bytes: g("jsBytes"),
                js_gzip: g("jsGzip"),
                css_bytes: g("cssBytes"),
                html_bytes: g("htmlBytes"),
                total: 0,
                scripts: info.scripts.len(),
                over: Vec::new(),
            };
            rc.total = rc.js_bytes + rc.css_bytes + rc.html_bytes;
            let jb = chk.js_budget_bytes;
            if jb > 0 && rc.js_bytes as i64 > jb {
                rc.over.push(format!("js {} > budget {jb}", rc.js_bytes));
            }
            let rb = chk.route_budget_bytes;
            if rb > 0 && rc.total as i64 > rb {
                rc.over
                    .push(format!("route total {} > budget {rb}", rc.total));
            }
            for x in as_ {
                *usage.entry(x.path).or_default() += 1;
            }
            costs.push(rc);
        }
        assets.sort_by_key(|x| std::cmp::Reverse(x.bytes));
        let top_n = clamp_int(a, "topAssets", 15, 100) as usize;
        let mut top = Vec::new();
        for x in assets.iter().filter(|x| x.typ != "html") {
            if top.len() >= top_n {
                break;
            }
            let mut x = x.clone();
            let abs = out.join(&x.file);
            if x.bytes <= 8 << 20
                && let Ok(data) = std::fs::read(&abs)
            {
                x.gzip = super::pagetools::gzip_size(&data);
            }
            x.routes = usage.get(&self.rel_to_root(&abs)).copied().unwrap_or(0);
            top.push(x);
        }
        for x in assets.iter().filter(|x| x.typ != "html") {
            *totals.entry(format!("{}Count", x.typ)).or_default() += 1;
        }
        costs.sort_by_key(|c| std::cmp::Reverse(c.js_gzip));
        let (page, next) = match paginate(&costs, a, 25, 500) {
            Ok(p) => p,
            Err(e) => return super::tools::rpc_invalid(e),
        };
        let over_all: Vec<&String> = costs
            .iter()
            .filter(|c| !c.over.is_empty())
            .map(|c| &c.route)
            .collect();
        json_result(go_map(vec![
            ("totals", json!(totals)),
            ("largestAssets", nil_vec(&top)),
            ("routes", json!(page)),
            ("routeCount", json!(costs.len())),
            ("nextCursor", json!(next)),
            (
                "budgets",
                go_map(vec![
                    ("jsBytes", json!(chk.js_budget_bytes)),
                    ("hydrationBytes", json!(chk.hydration_budget_bytes)),
                    ("islandBytes", json!(chk.island_budget_bytes)),
                    ("routeBytes", json!(chk.route_budget_bytes)),
                ]),
            ),
            ("routesOverBudget", json!(over_all)),
            (
                "note",
                json!(
                    "routes are sorted by gzip JS size; budgets come from checks.budget in the config (0 = off). Hydration and island budgets are enforced by the check tool."
                ),
            ),
        ]))
    }

    pub(super) fn compat_check(&self, a: &Value) -> ToolResult {
        let pkg = match require_str(a, "package") {
            Ok(p) => p.trim().to_string(),
            Err(r) => return r,
        };
        if pkg.contains([' ', '\t', '\\']) || pkg.contains("..") || pkg.starts_with('/') {
            return error("package must be an npm package name");
        }
        let mut out: Vec<(&str, Value)> = vec![("package", json!(pkg))];
        let mut evidence: Vec<String> = Vec::new();
        let (mut verdict, mut confidence) = ("unknown", "low");
        match self.installed_package(&pkg) {
            Some(pj) => {
                out.push(("installed", json!(pj["version"].as_str().unwrap_or(""))));
                let typ = pj["type"].as_str().unwrap_or("");
                let module = pj["module"].as_str().unwrap_or("");
                let has_exports = !pj["exports"].is_null();
                let mut info = vec![
                    ("module", json!(typ == "module" || !module.is_empty())),
                    ("hasExports", json!(has_exports)),
                ];
                let peers = pj["peerDependencies"].as_object();
                if let Some(p) = peers.filter(|p| !p.is_empty()) {
                    let sorted: BTreeMap<&String, &Value> = p.iter().collect();
                    info.push(("peerDependencies", json!(sorted)));
                }
                out.push(("package_json", go_map(info)));
                let peer_react = peers.is_some_and(|p| p.contains_key("react"));
                let dep_react = pj["dependencies"]
                    .as_object()
                    .is_some_and(|p| p.contains_key("react"));
                let native = pj["gypfile"].as_bool() == Some(true)
                    || pj["os"].as_array().is_some_and(|o| !o.is_empty());
                if native {
                    (verdict, confidence) = ("unsupported-in-browser", "medium");
                    evidence.push("native addon or OS-restricted package (gypfile/os field): it cannot run in the browser or the embedded runtime; use it only from a Node API route or action".into());
                } else if peer_react || dep_react {
                    (verdict, confidence) = ("island", "medium");
                    evidence.push("depends on React: Krate bundles compiled React packages into an isolated Preact island (see react-compatibility, Compiled React packages)".into());
                    let v = self.installed_version("preact");
                    if v.is_empty() {
                        evidence.push("preact is not installed in the project; islands resolve it from the Krate runtime, add preact only if the build asks for it".into());
                    } else {
                        evidence.push(format!("preact {v} is installed; islands need >= 10.20.0"));
                        out.push(("preact", json!(v)));
                    }
                } else {
                    (verdict, confidence) = ("plain-package", "medium");
                    evidence.push(
                        "no React dependency: bundles as ordinary JavaScript where it is imported"
                            .into(),
                    );
                }
                if typ != "module" && module.is_empty() && !has_exports {
                    evidence.push("CommonJS-only entry: usable, but not tree-shakeable".into());
                }
            }
            None => {
                out.push(("installed", Value::Null));
                evidence
                    .push("not found in node_modules; install it to inspect its metadata".into());
            }
        }
        let needle = pkg.to_lowercase();
        let mut mentions = Vec::new();
        for d in super::docs::docs() {
            let low = d.markdown.to_lowercase();
            let lb = low.as_bytes();
            let mut found = false;
            let mut from = 0;
            while let Some(i) = low[from..].find(&needle).map(|i| i + from) {
                let before = i == 0 || !is_pkg_char(lb[i - 1]);
                let end = i + needle.len();
                let after = end >= lb.len() || !is_pkg_char(lb[end]);
                if before && after {
                    found = true;
                    break;
                }
                from = i + 1;
            }
            if !found {
                continue;
            }
            let title = krate_markdown::frontmatter::parse(d.markdown)
                .0
                .and_then(|m| m.get("title").and_then(|t| t.as_str().map(str::to_string)))
                .unwrap_or_else(|| path_to_title(&d.slug));
            mentions.push(
                json!({"slug": d.slug, "title": title, "excerpt": excerpt(d.markdown, &pkg, 220)}),
            );
            if mentions.len() >= 6 {
                break;
            }
        }
        if !mentions.is_empty() {
            evidence.push(format!(
                "documented in {} framework doc page(s); read them with krate://docs/<slug>",
                mentions.len()
            ));
            if verdict == "unknown" {
                (verdict, confidence) = ("documented", "medium");
            } else {
                confidence = "high";
            }
        }
        out.push(("verdict", json!(verdict)));
        out.push(("confidence", json!(confidence)));
        out.push(("evidence", json!(evidence)));
        out.push(("docs", json!(mentions)));
        out.push((
            "note",
            json!("advisory: derived from the package's metadata and the compatibility docs, not from running it. Verify by importing it in a page and running build."),
        ));
        json_result(go_map(out))
    }

    pub(super) fn get_project_metadata(&self, _a: &Value) -> ToolResult {
        let cfg = match self.config() {
            Ok(c) => c,
            Err(e) => return error(e),
        };
        let mut out: Vec<(&str, Value)> = vec![
            ("root", json!(".")),
            (
                "rootName",
                json!(
                    self.root
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default()
                ),
            ),
            ("krateCompiler", json!(env!("CARGO_PKG_VERSION"))),
            ("configFile", json!(self.config_file_name())),
            ("packageManager", json!(self.package_manager())),
        ];
        if let Ok(data) = std::fs::read(self.root.join("package.json"))
            && let Ok(p) = serde_json::from_slice::<Value>(&data)
            && p.is_object()
        {
            let scripts: Vec<&String> = p["scripts"]
                .as_object()
                .map(|m| {
                    let mut k: Vec<&String> = m.keys().collect();
                    k.sort();
                    k
                })
                .unwrap_or_default();
            out.push((
                "package",
                go_map(vec![
                    ("name", json!(p["name"].as_str().unwrap_or(""))),
                    ("version", json!(p["version"].as_str().unwrap_or(""))),
                    ("type", json!(p["type"].as_str().unwrap_or(""))),
                    ("scripts", json!(scripts)),
                ]),
            ));
            let mut all: BTreeMap<String, String> = BTreeMap::new();
            for key in ["dependencies", "devDependencies"] {
                for (k, v) in p[key].as_object().into_iter().flatten() {
                    all.insert(k.clone(), v.as_str().unwrap_or("").to_string());
                }
            }
            let mut fw = serde_json::Map::new();
            for (name, range) in &all {
                if name.starts_with("@krate/")
                    || matches!(
                        name.as_str(),
                        "krate" | "react" | "preact" | "tailwindcss" | "typescript" | "react-dom"
                    )
                {
                    fw.insert(
                        name.clone(),
                        go_map(vec![
                            ("installed", json!(self.installed_version(name))),
                            ("range", json!(range)),
                        ]),
                    );
                }
            }
            out.push(("frameworkPackages", Value::Object(fw)));
        }
        if let Some(v) = tool_version("node", "--version") {
            out.push(("node", json!(v)));
        }
        out.push((
            "directories",
            go_map(vec![
                ("out", json!(self.rel_to_root(&self.out_dir_abs()))),
                ("pages", json!(self.rel_to_root(Path::new(&cfg.pages_dir)))),
                (
                    "public",
                    json!(self.rel_to_root(Path::new(&cfg.public_dir))),
                ),
            ]),
        ));
        out.push(("output", json!(cfg.output)));
        out.push(("runtime", json!(cfg.runtime)));
        if let Ok(routes) = super::pages::route_list(&self.root, &cfg) {
            let mut modes: BTreeMap<String, usize> = BTreeMap::new();
            for r in &routes {
                *modes.entry(r.mode.clone()).or_default() += 1;
            }
            out.push((
                "routes",
                go_map(vec![
                    ("byMode", json!(modes)),
                    ("count", json!(routes.len())),
                ]),
            ));
        }
        out.push(("apiRoutes", json!(self.scan_api_routes().len())));
        if let Ok(acts) = super::actions::list_actions(&self.root, &self.out_dir_abs()) {
            out.push(("serverActions", json!(acts.len())));
        }
        if let Some(mw) = self.scan_middleware() {
            out.push(("middleware", json!(mw.file)));
        }
        let cols: Vec<String> = self.content_collections().into_keys().collect();
        out.push(("collections", json!(cols)));
        let plugins: Vec<&String> = cfg.plugins.iter().map(|p| &p.name).collect();
        out.push(("plugins", json!(plugins)));
        let manifest = self.out_dir_abs().join(".krate").join("manifest.json");
        let built = match std::fs::metadata(&manifest).and_then(|m| m.modified()) {
            Ok(t) => go_map(vec![("at", json!(rfc3339_utc(t))), ("built", json!(true))]),
            Err(_) => go_map(vec![("built", json!(false))]),
        };
        out.push(("build", built));
        let dev = match self.find_dev_server() {
            Some(rec) => go_map(vec![
                ("pid", rec["pid"].clone()),
                ("running", json!(true)),
                ("url", rec["url"].clone()),
            ]),
            None => go_map(vec![("running", json!(false))]),
        };
        out.push(("devServer", dev));
        let pol = go_map(vec![
            ("allowedTasks", json!(self.allowed_tasks())),
            ("readOnlyMode", json!(self.policy.read_only_mode)),
            ("writeRoots", nil_vec(&self.policy.write_roots)),
        ]);
        out.push(("mcpPolicy", pol));
        json_result(go_map(out))
    }

    /// The project's live dev server record, trusted only when the process
    /// answers on a loopback address (Go's findDevServer).
    pub(super) fn find_dev_server(&self) -> Option<Value> {
        dev_record(&self.root)
    }
}

pub(super) fn dev_record(root: &Path) -> Option<Value> {
    let data = std::fs::read(root.join(".krate").join("dev-server.json")).ok()?;
    let rec: Value = serde_json::from_slice(&data).ok()?;
    let port = rec["port"].as_u64().filter(|p| *p > 0 && *p <= 65535)?;
    let host = match rec["host"].as_str().unwrap_or("") {
        "" | "localhost" | "0.0.0.0" | "::" => "127.0.0.1".to_string(),
        h => h.trim_matches(['[', ']']).to_string(),
    };
    let ip: std::net::IpAddr = host.parse().ok()?;
    if !ip.is_loopback() {
        return None;
    }
    let status = http_get(
        std::net::SocketAddr::new(ip, port as u16),
        "/__krate/status",
    )?;
    (status.0 == 200).then_some(rec)
}

impl Service {
    pub(super) fn list_components(&self, a: &Value) -> ToolResult {
        let query = super::tools::arg_str(a, "query").to_lowercase();
        let with_pages = super::tools::arg_bool(a, "pages", false);
        let cfg = self.config().ok();
        let rel_of = |p: &str| {
            if p.is_empty() {
                String::new()
            } else {
                self.rel_to_root(Path::new(p))
            }
        };
        let pages_rel = cfg
            .as_ref()
            .map(|c| rel_of(&c.pages_dir))
            .unwrap_or_default();
        let out_rel = cfg.as_ref().map(|c| rel_of(&c.out_dir)).unwrap_or_default();
        let mut files: BTreeMap<String, String> = BTreeMap::new();
        for rel in self.module_files() {
            if !matches!(krate_config::paths::ext(&rel), ".tsx" | ".jsx") {
                continue;
            }
            if !out_rel.is_empty()
                && out_rel != "."
                && (rel == out_rel || rel.starts_with(&format!("{out_rel}/")))
            {
                continue;
            }
            match std::fs::read(self.root.join(&rel)) {
                Ok(d) if d.len() <= MAX_COMPONENT_FILE => {
                    files.insert(rel, String::from_utf8_lossy(&d).into_owned());
                }
                _ => {}
            }
        }
        let resolve = |from: &str, spec: &str| {
            let (_, r) = self.resolve_import(from, spec);
            if files.contains_key(&r) {
                r
            } else {
                String::new()
            }
        };
        let all = crate::jsxedit::components(&files, &resolve);
        let mut list: Vec<Value> = Vec::new();
        let mut rows: Vec<(String, usize, Value)> = Vec::new();
        for c in all {
            let page = !pages_rel.is_empty()
                && pages_rel != "."
                && c.file.starts_with(&format!("{pages_rel}/"));
            if page && !with_pages {
                continue;
            }
            if !query.is_empty()
                && !c.name.to_lowercase().contains(&query)
                && !c.file.to_lowercase().contains(&query)
            {
                continue;
            }
            let mut v = serde_json::to_value(&c).unwrap_or(Value::Null);
            if page && let Some(m) = v.as_object_mut() {
                m.insert("page".into(), json!(true));
            }
            rows.push((c.file.clone(), c.loc.offset, v));
        }
        rows.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
        list.extend(rows.into_iter().map(|r| r.2));
        json_result(go_map(vec![
            ("components", json!(list)),
            ("count", json!(list.len())),
        ]))
    }
}

const MAX_COMPONENT_FILE: usize = 2 << 20;

/// A plain HTTP/1.0 GET on a loopback address: (status, body).
pub(super) fn http_get(addr: std::net::SocketAddr, path: &str) -> Option<(u16, String)> {
    use std::io::{Read, Write};
    let timeout = std::time::Duration::from_secs(3);
    let mut s = std::net::TcpStream::connect_timeout(&addr, timeout).ok()?;
    s.set_read_timeout(Some(timeout)).ok()?;
    s.set_write_timeout(Some(timeout)).ok()?;
    write!(
        s,
        "GET {path} HTTP/1.0\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut buf = Vec::new();
    s.take(4 << 20).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let code = head.split_whitespace().nth(1)?.parse().ok()?;
    Some((code, body.to_string()))
}

/// A time as RFC 3339 in UTC, to the second.
fn rfc3339_utc(t: std::time::SystemTime) -> String {
    let secs = t
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// A doc title from its path when the frontmatter has none (Go's
/// PathToTitle).
pub(super) fn path_to_title(path: &str) -> String {
    let base = path
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .replace(['-', '_'], " ");
    let mut c = base.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn tool_version(name: &str, arg: &str) -> Option<String> {
    let out = std::process::Command::new(name)
        .arg(arg)
        .output()
        .or_else(|e| {
            if cfg!(windows) && e.kind() == std::io::ErrorKind::NotFound {
                std::process::Command::new("cmd")
                    .args(["/C", name, arg])
                    .output()
            } else {
                Err(e)
            }
        })
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

fn collect_scripts(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        if p.is_dir() {
            if !matches!(
                e.file_name().to_string_lossy().as_ref(),
                "node_modules" | ".git" | ".krate" | "dist"
            ) {
                collect_scripts(&p, out);
            }
        } else if is_script_file(&p.to_string_lossy()) {
            out.push(p);
        }
    }
}
