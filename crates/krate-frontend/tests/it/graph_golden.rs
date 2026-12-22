//! Module discovery parity with Go. golden-graph.json and golden-route.json
//! hold what Go's bundler and build packages report for every .ts/.tsx/.js/
//! .jsx/.mjs file under tests/fixtures/graph, examples/src, packages/web/src,
//! packages/base-docs-theme and packages/components/src (keyed by repo
//! relative path); golden-walk-fixture.json holds Go's module traversal from
//! tests/fixtures/graph/walk/entries. The Rust port must produce the same
//! values from the same files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use krate_frontend::graph::{self, ImportKind, ModuleInfo, directives, route};
use krate_frontend::resolve::{Resolver, fpath};
use serde_json::{Value, json};

fn repo_root() -> PathBuf {
    krate_diag::paths::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../.."))
        .unwrap()
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/graph")
}

fn list<T: Into<Value>>(v: Vec<T>) -> Value {
    if v.is_empty() {
        Value::Null
    } else {
        Value::Array(v.into_iter().map(Into::into).collect())
    }
}

/// What Go's TestZZGraphDump records for one file.
fn graph_view(abs: &str, src: &str, parsed: &Result<ModuleInfo, Vec<String>>) -> Value {
    let mut out = serde_json::Map::new();
    out.insert(
        "useClient".into(),
        json!(graph::has_use_client_directive(src)),
    );
    out.insert("server".into(), json!(graph::has_server_directive(src)));
    out.insert("runtime".into(), json!(graph::has_runtime_directive(src)));
    out.insert("static".into(), json!(graph::has_static_directive(src)));
    out.insert(
        "client".into(),
        json!(graph::has_directive(src, directives::DIRECTIVE_CLIENT)),
    );
    out.insert(
        "classify".into(),
        json!(graph::classify_component(src, abs, &[], &[], &[], &[]).as_str()),
    );
    let tiers: Vec<Value> = graph::file_tier_sources(src, abs, &[], &[], &[], &[])
        .into_iter()
        .map(|t| json!([t.what, t.class.as_str(), t.line]))
        .collect();
    out.insert("fileTiers".into(), list(tiers));
    let info = match parsed {
        Err(_) => {
            out.insert(
                "hasUseServerDirective".into(),
                json!(src.contains("use server")),
            );
            out.insert("parseError".into(), json!(true));
            return Value::Object(out);
        }
        Ok(info) => info,
    };
    let d = &info.directives;
    out.insert(
        "hasUseServerDirective".into(),
        json!(d.has_use_server_directive),
    );
    out.insert("imports".into(), list(info.specifiers.clone()));
    let mut import_stmts = Vec::new();
    let mut reexports = Vec::new();
    for r in info.imports.iter().filter(|r| r.is_go_module_import()) {
        let bindings: Vec<_> = r.value_bindings().collect();
        let find = |k: graph::BindingKind| {
            bindings
                .iter()
                .find(|b| b.kind == k)
                .map(|b| b.local.clone())
                .unwrap_or_default()
        };
        let attrs: Vec<Value> = r.attributes.iter().map(|(k, v)| json!([k, v])).collect();
        match r.kind {
            ImportKind::Static | ImportKind::SideEffect => {
                let named: Vec<Value> = bindings
                    .iter()
                    .filter(|b| b.kind == graph::BindingKind::Named)
                    .map(|b| json!([b.imported, b.local]))
                    .collect();
                import_stmts.push(json!({
                    "source": r.specifier,
                    "default": find(graph::BindingKind::Default),
                    "namespace": find(graph::BindingKind::Namespace),
                    "named": list(named),
                    "attrs": list(attrs),
                }));
            }
            _ => {
                let named: Vec<Value> = bindings
                    .iter()
                    .filter(|b| b.kind == graph::BindingKind::Named)
                    .map(|b| json!([b.imported, b.local]))
                    .collect();
                reexports.push(json!({
                    "source": r.specifier,
                    "star": r.kind == ImportKind::ReexportAll,
                    "namespace": find(graph::BindingKind::Namespace),
                    "named": list(named),
                }));
            }
        }
    }
    out.insert("importStmts".into(), list(import_stmts));
    out.insert("reexports".into(), list(reexports));
    out.insert("exports".into(), list(info.exports.names.clone()));
    out.insert(
        "buildTimeEnvExports".into(),
        json!(info.route.build_time_env_exports),
    );
    out.insert(
        "dynamicImports".into(),
        list(info.dynamic_imports().map(String::from).collect()),
    );
    out.insert(
        "requires".into(),
        list(info.requires().map(String::from).collect()),
    );
    out.insert("useServerFile".into(), json!(d.use_server_file));
    out.insert("inlineUseServer".into(), json!(d.inline_use_server));
    let tds: Vec<Value> = d
        .tier_decls
        .iter()
        .map(|t| {
            json!([
                t.name,
                t.decorator,
                t.body,
                t.is_default,
                t.exported,
                t.line
            ])
        })
        .collect();
    out.insert("tierDecls".into(), list(tds));
    out.insert("hasDefault".into(), json!(d.has_default_export));
    out.insert("tier".into(), json!(d.module_tier));
    out.insert("renderers".into(), list(d.renderers.clone()));
    Value::Object(out)
}

/// What Go's TestZZRouteDump records for one file.
fn route_view(abs: &str, src: &str, parsed: &Result<ModuleInfo, Vec<String>>) -> Value {
    let (meta, meta_fn) = route::module_metadata_exports(src);
    let (dynamic, revalidate) = route::meta_route_schedule(src);
    let mut out = serde_json::Map::new();
    out.insert("gspExportRe".into(), json!(route::gsp_export_text(src)));
    out.insert(
        "gspAnyExportRe".into(),
        json!(route::gsp_any_export_text(src)),
    );
    out.insert(
        "metadataExportRe".into(),
        json!(route::metadata_export_text(src)),
    );
    out.insert(
        "generateMetadataRe".into(),
        json!(route::generate_metadata_text(src)),
    );
    out.insert("moduleMetadata".into(), json!([meta, meta_fn]));
    out.insert(
        "mayExportMetadata".into(),
        json!(route::may_export_metadata(src)),
    );
    out.insert(
        "routeHandlerMethod".into(),
        json!(route::route_handler_method_text(src)),
    );
    out.insert(
        "nonGetMethod".into(),
        json!(route::non_get_method_export_text(src)),
    );
    out.insert(
        "defaultExportRe".into(),
        json!(route::default_export_text(src)),
    );
    out.insert(
        "generateSitemapsRe".into(),
        json!(route::generate_sitemaps_text(src)),
    );
    out.insert("metaRouteSchedule".into(), json!([dynamic, revalidate]));
    out.insert(
        "isPagesRouteHandler".into(),
        json!(route::is_pages_route_handler(abs, src)),
    );
    if let Some(v) = route::dynamic_export_text(src) {
        out.insert("dynamicExportRe".into(), json!(v));
    }
    if let Some(v) = route::revalidate_export_text(src) {
        out.insert("revalidateExportRe".into(), json!(v));
    }
    let info = match parsed {
        Err(_) => {
            out.insert("parseError".into(), json!(true));
            return Value::Object(out);
        }
        Ok(info) => info,
    };
    let r = &info.route;
    let c = &r.page_config;
    out.insert(
        "pageConfig".into(),
        json!({
            "streaming": c.streaming, "ssr": c.ssr, "isr": c.isr, "revalidate": c.revalidate,
            "lang": c.lang, "dynamicParams": c.dynamic_params,
            "hasRevalidateExport": c.has_revalidate_export, "revalidateExport": c.revalidate_export,
            "revalidateForever": c.revalidate_forever, "dynamic": c.dynamic,
            "issues": list(c.issues.iter().map(|i| i.message.clone()).collect()),
        }),
    );
    out.insert(
        "explicitRenderMode".into(),
        json!([r.render_mode.0.as_str(), r.render_mode.1, r.render_mode.2]),
    );
    out.insert("pageRevalidateExport".into(), json!(r.page_revalidate));
    out.insert(
        "maxDuration".into(),
        json!([r.max_duration.0, list(r.max_duration.1.clone())]),
    );
    out.insert(
        "hasGenerateStaticParams".into(),
        json!(r.has_generate_static_params),
    );
    Value::Object(out)
}

fn load(name: &str) -> BTreeMap<String, Value> {
    serde_json::from_str(&std::fs::read_to_string(fixtures().join(name)).unwrap()).unwrap()
}

/// Files Go's parser rejects although they are valid TypeScript, so Go has
/// no module facts to compare: `import { type as P }` (a binding named type).
const GO_PARSE_GAPS: &[&str] =
    &["crates/krate-frontend/tests/fixtures/graph/dir/import_type_as.ts"];

/// What Rust knows about a file and Go does not.
const ON_PURPOSE: &[(&str, &str)] = &[
    // `export { generateStaticParams }` of a function in the file.
    (
        "crates/krate-frontend/tests/fixtures/graph/route/gsp_list.ts",
        "hasGenerateStaticParams",
    ),
];

/// Compares Rust views of every file in a golden map against it. base is the
/// directory the keys are relative to.
fn compare(
    golden: &BTreeMap<String, Value>,
    base: &Path,
    view: fn(&str, &str, &Result<ModuleInfo, Vec<String>>) -> Value,
) -> Vec<String> {
    let mut failures = Vec::new();
    for (rel, want) in golden {
        if !rel.ends_with(".d.ts") && !crate::recorded::as_recorded(base, rel) {
            continue;
        }
        let abs = base.join(rel).to_string_lossy().into_owned();
        // The Go corpus used generated declarations, including the combined
        // env + content form. An unbuilt checkout has none and running a
        // different compiler locally can replace them. Pin these inputs.
        let src = match rel.as_str() {
            "examples/src/krate-content.d.ts" => {
                include_str!("../fixtures/graph/generated/examples.txt").to_owned()
            }
            "packages/web/src/krate-content.d.ts" => {
                include_str!("../fixtures/graph/generated/web.txt").to_owned()
            }
            "examples/src/krate-env.d.ts" => concat!(
                include_str!("../fixtures/graph/generated/env.txt"),
                include_str!("../fixtures/graph/generated/examples.txt")
            )
            .to_owned(),
            "packages/web/src/krate-env.d.ts" => concat!(
                include_str!("../fixtures/graph/generated/env.txt"),
                include_str!("../fixtures/graph/generated/web.txt")
            )
            .to_owned(),
            _ => std::fs::read_to_string(&abs).unwrap(),
        };
        let parsed = graph::parse_module(&abs, &src);
        if GO_PARSE_GAPS.contains(&rel.as_str()) {
            assert_eq!(want.get("parseError"), Some(&json!(true)), "{rel}");
            assert!(parsed.is_ok(), "{rel} should parse");
            continue;
        }
        let got = view(&abs, &src, &parsed);
        if &got != want {
            let (Value::Object(g), Value::Object(w)) = (&got, want) else {
                unreachable!()
            };
            let mut keys: Vec<&String> = g.keys().chain(w.keys()).collect();
            keys.sort();
            keys.dedup();
            for k in keys {
                if g.get(k) != w.get(k) && !ON_PURPOSE.contains(&(rel.as_str(), k.as_str())) {
                    failures.push(format!(
                        "{rel} {k}:\n    go:   {}\n    rust: {}",
                        w.get(k).unwrap_or(&Value::Null),
                        g.get(k).unwrap_or(&Value::Null)
                    ));
                }
            }
        }
    }
    failures
}

#[test]
fn graph_matches_go_golden() {
    let golden = load("golden-graph.json");
    assert!(golden.len() >= 250, "{} files", golden.len());
    let failures = compare(&golden, &repo_root(), graph_view);
    assert!(
        failures.is_empty(),
        "{} differences:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn route_exports_match_go_golden() {
    let golden = load("golden-route.json");
    assert!(golden.len() >= 250, "{} files", golden.len());
    let failures = compare(&golden, &repo_root(), route_view);
    assert!(
        failures.is_empty(),
        "{} differences:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Go's traversal (TestZZGraphWalk) as the same JSON shape.
fn walk_view(graph: &graph::ModuleGraph, base: &str) -> Value {
    let rel = |p: &str| -> String {
        if p.is_empty() {
            return String::new();
        }
        fpath::to_slash(&fpath::rel(base, p).unwrap_or_else(|_| p.to_string()))
    };
    let nodes: Vec<Value> = graph
        .modules
        .iter()
        .map(|m| {
            let mut o = serde_json::Map::new();
            o.insert("path".into(), json!(rel(&m.path)));
            match m.kind {
                graph::NodeKind::Leaf => {
                    o.insert("leaf".into(), json!(true));
                }
                graph::NodeKind::ReadError => {
                    o.insert("error".into(), json!("read"));
                }
                graph::NodeKind::ParseError => {
                    o.insert("error".into(), json!("parse"));
                }
                graph::NodeKind::Source => {
                    let edges: Vec<Value> = m
                        .edges
                        .iter()
                        .map(|e| json!([e.specifier, rel(&e.resolved)]))
                        .collect();
                    o.insert("edges".into(), list(edges));
                }
            }
            Value::Object(o)
        })
        .collect();
    Value::Array(nodes)
}

/// Walks every entry under entries_dir on its own, as the Go dump does.
fn walk_all(project: &str, entries_dir: &Path, base: &str) -> BTreeMap<String, Value> {
    let mut cfg = krate_config::Config::default();
    cfg.load_tsconfig_paths(project, &mut Vec::new());
    let mut out = BTreeMap::new();
    let mut entries: Vec<PathBuf> = walk_files(entries_dir);
    entries.sort();
    for e in entries {
        let resolver = Resolver::from_config(&cfg);
        let entry = e.to_string_lossy().into_owned();
        let g = graph::discover_graph(
            std::slice::from_ref(&entry),
            &resolver,
            graph::GraphOptions::default(),
        );
        out.insert(
            fpath::to_slash(&fpath::rel(base, &entry).unwrap()),
            walk_view(&g, base),
        );
    }
    out
}

fn walk_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if !matches!(name.as_str(), "node_modules" | ".krate" | "dist" | ".git") {
                out.extend(walk_files(&p));
            }
        } else if matches!(fpath::ext(&name), ".ts" | ".tsx" | ".js" | ".jsx" | ".mjs") {
            out.push(p);
        }
    }
    out
}

#[test]
fn walk_matches_go_golden() {
    let golden = load("golden-walk-fixture.json");
    let root = repo_root();
    let base = root.to_string_lossy().into_owned();
    let project = krate_diag::paths::canonicalize(fixtures().join("walk")).unwrap();
    let got = walk_all(&project.to_string_lossy(), &project.join("entries"), &base);
    assert_eq!(got.len(), golden.len());
    for (k, want) in &golden {
        assert_eq!(got.get(k), Some(want), "walk from {k}");
    }
}

/// Compares Rust with Go dumps of any corpus without committing them:
/// KRATE_GRAPH_PARITY=<base>|<graph.json>|<route.json>[|<walk.json>|<project>|<entries>]
/// Prints counts and the first differences.
#[test]
fn external_parity() {
    let Ok(spec) = std::env::var("KRATE_GRAPH_PARITY") else {
        return;
    };
    let parts: Vec<&str> = spec.split('|').collect();
    let base = Path::new(parts[0]);
    let read = |p: &str| -> BTreeMap<String, Value> {
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    };
    let g = read(parts[1]);
    let r = read(parts[2]);
    let gf = compare(&g, base, graph_view);
    let rf = compare(&r, base, route_view);
    let files_g: std::collections::BTreeSet<&str> =
        gf.iter().map(|f| f.split(' ').next().unwrap()).collect();
    let files_r: std::collections::BTreeSet<&str> =
        rf.iter().map(|f| f.split(' ').next().unwrap()).collect();
    println!(
        "PARITY graph: {} files, {} differ ({} fields); route: {} files, {} differ ({} fields)",
        g.len(),
        files_g.len(),
        gf.len(),
        r.len(),
        files_r.len(),
        rf.len()
    );
    for f in gf.iter().chain(rf.iter()).take(40) {
        println!("{f}");
    }
    if parts.len() >= 6 {
        let w = read(parts[3]);
        let got = walk_all(parts[4], Path::new(parts[5]), parts[0]);
        let mut same = 0;
        let mut nodes = 0;
        for (k, want) in &w {
            nodes += want.as_array().map_or(0, |a| a.len());
            if got.get(k) == Some(want) {
                same += 1;
            } else {
                let empty = vec![];
                let ga = got.get(k).and_then(|v| v.as_array()).unwrap_or(&empty);
                let wa = want.as_array().unwrap();
                let first = ga
                    .iter()
                    .zip(wa.iter())
                    .position(|(a, b)| a != b)
                    .unwrap_or(ga.len().min(wa.len()));
                println!(
                    "WALK {k}: rust {} nodes, go {} nodes, first difference at {first}:\n    go:   {}\n    rust: {}",
                    ga.len(),
                    wa.len(),
                    wa.get(first).unwrap_or(&Value::Null),
                    ga.get(first).unwrap_or(&Value::Null)
                );
            }
        }
        println!(
            "PARITY walk: {} entries ({nodes} nodes), {same} identical",
            w.len()
        );
    }
}
