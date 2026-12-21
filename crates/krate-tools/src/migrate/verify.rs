//! Post-migration verification (Go's build.VerifyMigration): build the
//! migrated project, run its quality gates and diff the built routes
//! against the plan.

use std::collections::{BTreeMap, BTreeSet};

use krate_build::check;
use krate_build::routes::PageKind;
use krate_build::{BuildOptions, Builder};
use serde::Serialize;

use super::types::{FileKind, Route};
use super::util::fp;

/// The evidence verify_migration produces.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationVerification {
    pub root: String,
    #[serde(rename = "buildOk")]
    pub build_ok: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub build_error: String,
    #[serde(rename = "checkOk")]
    pub check_ok: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub check_error: String,
    pub expected_routes: Option<Vec<String>>,
    pub actual_routes: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing_routes: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extra_routes: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing_targets: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<check::Finding>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub findings_by_severity: BTreeMap<String, usize>,
}

impl MigrationVerification {
    /// Whether the app built, passed checks, kept every route and target.
    pub fn ok(&self) -> bool {
        self.build_ok
            && self.check_ok
            && self.missing_routes.is_empty()
            && self.extra_routes.is_empty()
            && self.missing_targets.is_empty()
    }
}

/// routetypes.Normalize.
fn normalize(p: &str) -> String {
    if p.is_empty() || p == "." || p == "index" {
        return "/".into();
    }
    let mut p = if p.starts_with('/') {
        p.to_string()
    } else {
        format!("/{p}")
    };
    if p.len() > 1 {
        p = p.trim_end_matches('/').to_string();
        if p.is_empty() {
            p = "/".into();
        }
    }
    p
}

fn push(v: &mut Option<Vec<String>>, s: String) {
    v.get_or_insert_with(Vec::new).push(s);
}

/// Builds a migrated project, runs its quality gates and diffs the built
/// route inventory against the plan.
pub fn verify_migration(root: &str, expected: &[Route]) -> Result<MigrationVerification, String> {
    let abs = fp::abs(root);
    let cfg = krate_config::load::load_with(&abs, &Default::default())
        .0
        .map_err(|e| format!("load migrated config: {e}"))?;
    let mut ver = MigrationVerification {
        root: root.to_string(),
        ..Default::default()
    };
    let mut expected_pages = BTreeSet::new();
    let mut expected_all = BTreeSet::new();
    for route in expected {
        let want = normalize(&route.route);
        expected_all.insert(want.clone());
        if route.kind == FileKind::Api.as_str() {
            if !super::util::exists(fp::join(&[root, &route.target])) {
                ver.missing_targets.push(route.target.clone());
            }
            continue;
        }
        expected_pages.insert(want.clone());
        push(&mut ver.expected_routes, want);
    }
    if let Some(v) = ver.expected_routes.as_mut() {
        v.sort();
    }
    ver.missing_targets.sort();
    let builder = Builder::for_project(&abs, cfg.clone());
    let report = match builder.build(&BuildOptions {
        skip_checks: true,
        ..Default::default()
    }) {
        Ok(r) if r.succeeded() => r,
        Ok(r) => {
            ver.build_error = first_error(&r.diagnostics);
            return Ok(ver);
        }
        Err(f) => {
            ver.build_error = first_error(&f.diagnostics);
            return Ok(ver);
        }
    };
    ver.build_ok = true;
    let mut actual = BTreeSet::new();
    let mut order = Vec::new();
    for r in report
        .routes
        .iter()
        .filter(|r| !matches!(r.kind, PageKind::Status(_)))
    {
        let want = normalize(&r.path);
        if actual.insert(want.clone()) {
            order.push(want);
        }
    }
    // Static GET routes produce files, not HTML pages. Only accept a route
    // that the builder actually emitted and published at its public path.
    for url in &report.static_routes {
        if builder
            .out_dir()
            .join(url.trim_start_matches('/'))
            .is_file()
        {
            let want = normalize(url);
            if actual.insert(want.clone()) {
                order.push(want);
            }
        }
    }
    // Source routes, as Go's RouteList adds them for pages the manifest
    // does not list.
    let scan = krate_build::routes::scan(&builder.pages_dir());
    for r in scan
        .routes
        .iter()
        .filter(|r| !matches!(r.kind, PageKind::Status(_)))
    {
        let want = normalize(&r.pattern);
        if actual.insert(want.clone()) {
            order.push(want);
        }
    }
    let mut actual_sorted = order.clone();
    actual_sorted.sort();
    for a in actual_sorted {
        push(&mut ver.actual_routes, a);
    }
    for route in &expected_pages {
        if !actual.iter().any(|b| route_matches(route, b)) {
            ver.missing_routes.push(route.clone());
        }
    }
    for route in &actual {
        if !expected_all.iter().any(|e| route_matches(e, route)) {
            ver.extra_routes.push(route.clone());
        }
    }
    ver.missing_routes.sort();
    ver.extra_routes.sort();
    // A page can have valid HTML and still fail before hydration. Inspect
    // emitted browser modules only, after tree shaking and alias resolution.
    for file in report
        .app
        .client
        .files
        .iter()
        .chain(report.app.islands.iter().flat_map(|b| &b.files))
    {
        if file.path.ends_with(".js") || file.path.ends_with(".mjs") {
            // The build drops its byte buffers before precompression.
            let source = match std::fs::read_to_string(builder.out_dir().join(&file.path)) {
                Ok(s) => s,
                Err(e) => {
                    ver.check_error = format!("cannot verify browser module {}: {e}", file.path);
                    return Ok(ver);
                }
            };
            if let Some(spec) = browser_server_import(&source) {
                let kind = if spec == "server-only" {
                    "server marker"
                } else {
                    "Node module"
                };
                ver.check_error = format!(
                    "{} imports {kind} {spec:?} in browser code. Move the dependency to a server module or a build-time data step.",
                    file.path
                );
                return Ok(ver);
            }
        }
    }
    let mut ccfg =
        check::site::config(&cfg, std::path::Path::new(&abs), true).map_err(|e| e.to_string())?;
    if !ccfg.active {
        ver.check_ok = true;
        return Ok(ver);
    }
    let mut pages = check::site::pages(&builder.out_dir(), Some(&report));
    ccfg.routes = check::route_set(&pages);
    let findings = match check::run(&ccfg, &mut pages) {
        Ok(f) => f,
        Err(e) => {
            ver.check_error = e.to_string();
            return Ok(ver);
        }
    };
    for f in &findings {
        *ver.findings_by_severity
            .entry(f.severity.to_string())
            .or_default() += 1;
    }
    let failing = check::failing(&findings, ccfg.fail_on);
    let (errs, _) = check::counts(&findings);
    ver.findings = findings;
    if failing {
        ver.check_error = format!("quality checks failed ({errs} error(s))");
        return Ok(ver);
    }
    ver.check_ok = true;
    Ok(ver)
}

fn browser_server_import(source: &str) -> Option<String> {
    use oxc_ast::ast::Statement;
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, source, oxc_span::SourceType::mjs()).parse();
    for statement in &parsed.program.body {
        let spec = match statement {
            Statement::ImportDeclaration(d) => &d.source,
            Statement::ExportFromDeclaration(d) => &d.source,
            Statement::ExportAllDeclaration(d) => &d.source,
            _ => continue,
        };
        if let Some(name) = spec
            .value
            .as_str()
            .filter(|s| *s == "server-only" || krate_frontend::resolve::is_node_builtin(s))
        {
            return Some(name.to_owned());
        }
    }
    None
}

#[test]
fn browser_server_import_checks_emitted_static_dependencies() {
    assert_eq!(
        browser_server_import(r#"import f from"fs";"#).as_deref(),
        Some("fs")
    );
    assert!(browser_server_import("export * from 'node:fs/promises'").is_some());
    assert_eq!(
        browser_server_import("import 'server-only';").as_deref(),
        Some("server-only")
    );
    assert!(browser_server_import("import './server-only';").is_none());
    assert!(browser_server_import(r#"import './fs.js'; const text = "import 'fs'";"#).is_none());
}

fn first_error(diags: &[krate_diag::Diagnostic]) -> String {
    // Bundling and image errors put the reason below the headline. Keep
    // the full first error without appending other diagnostics or source.
    diags
        .iter()
        .find(|d| !d.is_warning() && !d.message.trim().is_empty())
        .map(|d| d.to_string().trim().to_owned())
        .unwrap_or_else(|| "the build failed".into())
}

#[test]
fn verification_preserves_the_first_failure_and_its_details() {
    use krate_diag::{Diagnostic, Severity};
    let warning = Diagnostic::error("unrelated warning").with_severity(Severity::Warning);
    let error = Diagnostic::error("bundling entry:\nCould not resolve a module\n")
        .with_span("robots.ts", 3, 2)
        .with_code("KR7130");
    assert_eq!(
        first_error(&[warning, error, Diagnostic::error("second failure")]),
        "robots.ts:3:2: [KR7130] bundling entry:\nCould not resolve a module"
    );
    assert_eq!(first_error(&[]), "the build failed");
}

/// A compact human-readable summary; false when the migration did not verify.
pub fn format_migration_verification(ver: &MigrationVerification) -> (String, bool) {
    let label = |ok: bool, detail: &str| -> String {
        if ok {
            "ok".into()
        } else if detail.is_empty() {
            "failed".into()
        } else {
            format!("failed: {detail}")
        }
    };
    let mut b = format!("migration verification: {}\n", ver.root);
    b.push_str(&format!(
        "  build: {}\n",
        label(ver.build_ok, &ver.build_error)
    ));
    b.push_str(&format!(
        "  check: {}\n",
        label(ver.check_ok, &ver.check_error)
    ));
    let n = |v: &Option<Vec<String>>| v.as_ref().map_or(0, Vec::len);
    b.push_str(&format!(
        "  routes: {} expected, {} built\n",
        n(&ver.expected_routes),
        n(&ver.actual_routes)
    ));
    if !ver.missing_routes.is_empty() {
        b.push_str(&format!(
            "  missing routes: {}\n",
            ver.missing_routes.join(", ")
        ));
    }
    if !ver.extra_routes.is_empty() {
        b.push_str(&format!(
            "  extra routes: {}\n",
            ver.extra_routes.join(", ")
        ));
    }
    if !ver.missing_targets.is_empty() {
        b.push_str(&format!(
            "  missing targets: {}\n",
            ver.missing_targets.join(", ")
        ));
    }
    if !ver.findings_by_severity.is_empty() {
        b.push_str("  findings:");
        for (k, v) in &ver.findings_by_severity {
            b.push_str(&format!(" {k}={v}"));
        }
        b.push('\n');
    }
    (b, ver.ok())
}

/// Whether a concrete built route fits an expected route pattern.
pub(crate) fn route_matches(pattern: &str, actual: &str) -> bool {
    let pattern = normalize(pattern);
    let actual = normalize(actual);
    if pattern == actual {
        return true;
    }
    if !pattern.contains('[') {
        return false;
    }
    if pattern == "/" {
        return actual == "/";
    }
    let ps: Vec<&str> = pattern.trim_matches('/').split('/').collect();
    let as_: Vec<&str> = actual.trim_matches('/').split('/').collect();
    for (i, seg) in ps.iter().enumerate() {
        if seg.starts_with("[[...") && seg.ends_with("]]") {
            return i <= as_.len();
        }
        if seg.starts_with("[...") && seg.ends_with(']') {
            return as_.len() > i;
        }
        if seg.starts_with('[') && seg.ends_with(']') {
            if i >= as_.len() {
                return false;
            }
            continue;
        }
        if i >= as_.len() || *seg != as_[i] {
            return false;
        }
    }
    ps.len() == as_.len()
}
