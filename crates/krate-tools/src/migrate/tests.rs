//! Go migrate tests that change package state and so cannot be replayed
//! from the recorded corpus (tests/migrate_go_corpus.rs replays the rest).

use std::path::PathBuf;

use base64::Engine;
use serde_json::Value;

use super::packagedeps::test_releases;
use super::{ScanOptions, scan_next_with_options};

fn b64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .expect("base64")
}

/// Materializes a recorded fixture, scans it and returns (Go's report with
/// paths rebased, the Rust report).
fn replay(name: &str, version: &str) -> (Value, Value) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("tests/fixtures/migrate-go/{name}.json"));
    let d: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let go_base = d["base"].as_str().unwrap().to_string();
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("fixture");
    for (rel, content) in d["files"].as_object().unwrap() {
        let p = base.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b64(content.as_str().unwrap())).unwrap();
    }
    let root = base.join(d["root"].as_str().unwrap());
    let rep = scan_next_with_options(
        &root.to_string_lossy(),
        &ScanOptions {
            krate_version: version.into(),
            krate_root: base
                .join("no-krate-checkout")
                .to_string_lossy()
                .into_owned(),
            offline: true,
            ..Default::default()
        },
    )
    .unwrap();
    let base_json = serde_json::to_string(&base.to_string_lossy().into_owned()).unwrap();
    let base_escaped = &base_json[1..base_json.len() - 1];
    let want = serde_json::to_string(&d["report"])
        .unwrap()
        .replace(&go_base, base_escaped);
    let mut want: Value = serde_json::from_str(&want).unwrap();
    if want.get("root").is_some() {
        want["root"] = Value::String(root.to_string_lossy().into_owned());
    }
    (want, serde_json::to_value(&rep).unwrap())
}

/// Go's TestMigratedImportsGetTheirOwnPackageVersions: each @krate package
/// gets its own released version, not the runtime's.
#[test]
fn migrated_imports_get_their_own_package_versions() {
    test_releases::set(vec![
        ("@krate/runtime", "runtime", "0.5.0-rc.4"),
        ("@krate/three", "three", "0.1.0"),
        ("@krate/konva", "konva", "0.2.7"),
        ("@krate/auth", "auth", "0.3.0"),
    ]);
    let (want, have) = replay(
        "TestMigratedImportsGetTheirOwnPackageVersions-1",
        "0.5.0-rc.4",
    );
    test_releases::set(vec![]);
    assert_eq!(want, have);
    let pkg = have["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["target"] == "package.json")
        .unwrap();
    let added = pkg["rewrites"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r.as_str().unwrap().contains("@krate/runtime@^0.5.0-rc.4"));
    assert!(added, "runtime range: {pkg}");
}

/// Go's TestUnresolvedKratePackages.
#[test]
fn unresolved_krate_packages_lists_what_does_not_resolve() {
    use super::types::{FileKind, PlannedFile, Report};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let rep = Report {
        root: root.clone(),
        files: vec![
            PlannedFile::new(FileKind::Config, "", "krate.config.ts")
                .with_content("import { defineConfig } from '@krate/core';"),
            PlannedFile::new(FileKind::Page, "", "src/pages/index.tsx")
                .with_content("import { signal } from '@krate/runtime';"),
        ],
        ..Default::default()
    };
    assert_eq!(
        super::unresolved_krate_packages(&rep),
        vec!["@krate/core", "@krate/runtime"]
    );
    let pkg = dir.path().join("node_modules/@krate/core");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"@krate/core","main":"index.js"}"#,
    )
    .unwrap();
    std::fs::write(pkg.join("index.js"), "export {};").unwrap();
    assert_eq!(
        super::unresolved_krate_packages(&rep),
        vec!["@krate/runtime"]
    );
    let runtime = dir.path().join("node_modules/@krate/runtime");
    std::fs::create_dir_all(runtime.join("dist")).unwrap();
    std::fs::write(
        runtime.join("package.json"),
        r#"{"name":"@krate/runtime","exports":{".":{"default":"./dist/index.js"}}}"#,
    )
    .unwrap();
    assert_eq!(
        super::unresolved_krate_packages(&rep),
        vec!["@krate/runtime"]
    );
    std::fs::write(runtime.join("dist/index.js"), "export {};").unwrap();
    assert!(super::unresolved_krate_packages(&rep).is_empty());

    let mut rep = rep;
    rep.files.push(
        PlannedFile::new(FileKind::Module, "src/a.jsx", "src/a.jsx")
            .with_content("import { motion } from '@krate/motion';"),
    );
    assert_eq!(
        super::unresolved_krate_packages(&rep),
        vec!["@krate/motion"]
    );
}

/// The middleware probe finds unguarded unsupported globals and skips
/// guarded and shadowed ones.
#[test]
fn compat_scan_reports_unguarded_unsupported_globals() {
    use super::compat::unsupported_globals;
    let src = "const a = Buffer.from('x');\nif (typeof WebSocket !== 'undefined') { new WebSocket('x'); }\nfunction f(Buffer) { return Buffer; }\n";
    let got = unsupported_globals("m.ts", src);
    assert!(got.iter().any(|g| g.starts_with("Buffer")), "{got:?}");
    assert!(!got.iter().any(|g| g == "WebSocket"), "{got:?}");
}
