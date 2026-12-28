//! Resolver parity with Go: tests/fixtures/resolve/cases.json run through
//! the Rust port must give exactly the results Go's resolver and bundler
//! wrote to golden.json (see the "Parity" section of crates/MIGRATION_PLAN.md).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use krate_config::json::Json;
use krate_frontend::resolve::{self, Conditions, ImportResolver, Resolver, fpath};
use serde_json::{Value, json};

fn fixture_root() -> PathBuf {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/resolve");
    krate_diag::paths::canonicalize(p).unwrap()
}

fn symlinks_available(root: &Path) -> bool {
    std::fs::symlink_metadata(root.join("project/node_modules/linked"))
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn conds(name: &str) -> Conditions {
    match name {
        "clientDev" => Conditions::client(true),
        "server" => Conditions::server(false),
        "serverDev" => Conditions::server(true),
        _ => Conditions::client(false),
    }
}

fn raw_json(raw: &str) -> Option<Json> {
    if raw.is_empty() {
        return None;
    }
    krate_config::json::parse(raw.as_bytes()).ok()
}

fn has_vendor_key(raw: &str) -> bool {
    match raw_json(raw) {
        Some(Json::Object(pairs)) => pairs.iter().any(|(k, _)| k.eq_ignore_ascii_case("vendor")),
        _ => false,
    }
}

#[test]
fn resolver_matches_go_golden() {
    let root = fixture_root();
    if !symlinks_available(&root) {
        eprintln!("skipping: fixture symlinks are not checked out as symlinks");
        return;
    }
    let root_s = root.to_string_lossy().into_owned();
    let project = fpath::join2(&root_s, "project");
    let mut cfg = krate_config::Config::default();
    let mut warnings = Vec::new();
    cfg.load_tsconfig_paths(&project, &mut warnings);

    let new_resolver = |dev: bool| {
        let mut r = Resolver::from_config(&cfg);
        r.virtual_modules.insert(
            "krate/content".into(),
            fpath::join(&[&project, ".krate", "content.ts"]),
        );
        r.dev = dev;
        r
    };
    let alias_res = ImportResolver::new(resolve::config_path_aliases(&cfg), &cfg.ts_base_dir);
    let rel = |p: String| -> Value {
        if p.is_empty() {
            return json!("");
        }
        match fpath::rel(&root_s, &p) {
            Ok(r) if !r.starts_with("..") => json!(fpath::to_slash(&r)),
            _ => json!(format!("ABS:{p}")),
        }
    };
    let abs = |p: &str| fpath::join2(&root_s, &fpath::from_slash(p));

    let golden: Vec<HashMap<String, Value>> =
        serde_json::from_str(&std::fs::read_to_string(root.join("golden.json")).unwrap()).unwrap();
    assert!(golden.len() >= 100);
    let mut failures = Vec::new();
    for c in &golden {
        let s = |k: &str| c.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let dev = c.get("dev").and_then(|v| v.as_bool()).unwrap_or(false);
        let got = match s("fn").as_str() {
            "bundler" => rel(new_resolver(dev).resolve(&abs(&s("importer")), &s("spec"))),
            "bundlerNode" => {
                rel(new_resolver(dev).resolve_for_node(&abs(&s("importer")), &s("spec")))
            }
            "importResolver" => rel(alias_res.resolve(&abs(&s("importer")), &s("spec"))),
            "resolveImport" => rel(resolve::resolve_import(&abs(&s("importer")), &s("spec"))),
            "resolveAlias" => rel(alias_res.resolve_alias(&s("spec"))),
            "nodeModule" => rel(resolve::node_module_with(
                &abs(&s("dir")),
                &s("spec"),
                &conds(&s("conds")),
            )),
            "packageImport" => rel(resolve::package_import(
                &abs(&s("dir")),
                &s("spec"),
                &conds(&s("conds")),
            )),
            "file" => rel(resolve::file(&abs(&s("path")))),
            "packageDir" => rel(resolve::package_dir(&abs(&s("path")))),
            "readPkgJSON" => {
                let p = resolve::read_pkg_json(&abs(&s("path")));
                json!({"name": p.name, "main": p.main, "module": p.module,
                    "browser": p.browser.is_some(), "exports": p.exports.is_some(),
                    "imports": p.imports.is_some(), "krate": p.krate.is_some()})
            }
            "packageDirOf" => rel(resolve::package_dir_of(&abs(&s("path")))),
            "isCompiledDependency" => json!(resolve::is_compiled_dependency(&abs(&s("path")))),
            "isNodeBuiltin" => json!(resolve::is_node_builtin(&s("spec"))),
            "vendorPrefixes" => match resolve::vendor_prefixes(raw_json(&s("raw")).as_ref()) {
                // Go returns a nil slice when there is no vendor key.
                Ok(v) if v.is_empty() && !has_vendor_key(&s("raw")) => json!({"prefixes": null}),
                Ok(v) => json!({ "prefixes": v }),
                Err(e) => json!({"prefixes": null, "error": e}),
            },
            "isVendorPath" => json!(resolve::is_vendor_path(
                raw_json(&s("raw")).as_ref(),
                &s("rel")
            )),
            other => panic!("unknown fn {other}"),
        };
        // Go cannot import a file's text (`?raw`); the query stays on the path.
        if s("fn") == "bundler" && s("spec") == "./raw.txt?raw" {
            assert_eq!(got, "project/src/raw.txt?raw");
            continue;
        }
        if got != c["result"] {
            failures.push(format!("{c:?}\n   rust: {got}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        golden.len(),
        failures.join("\n")
    );
}
