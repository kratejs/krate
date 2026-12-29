//! Go migrate tests that change package state and so cannot be replayed
//! from the recorded corpus (tests/migrate_go_corpus.rs replays the rest).

use std::path::PathBuf;

use base64::Engine;
use serde_json::Value;

use super::packagedeps::test_releases;
use super::{ScanOptions, scan_next_with_options};

#[cfg(unix)]
#[test]
fn copy_fallback_does_not_publish_partial_trees_or_discard_links() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("app");
    let dst = tmp.path().join("backup");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("a.txt"), "first").unwrap();
    // Sorted traversal has already copied a.txt when it reaches the link.
    for target in ["a.txt", "missing"] {
        std::os::unix::fs::symlink(target, src.join("z-link")).unwrap();
        let error = super::move_by_copy(&src, &dst).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
        assert_eq!(std::fs::read_to_string(src.join("a.txt")).unwrap(), "first");
        assert_eq!(
            std::fs::read_link(src.join("z-link")).unwrap(),
            PathBuf::from(target)
        );
        assert!(!dst.exists());
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);
        std::fs::remove_file(src.join("z-link")).unwrap();
    }
}

#[test]
fn copy_fallback_restores_the_source_if_publication_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("app");
    let dst = tmp.path().join("backup");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("index.ts"), "original").unwrap();
    std::fs::write(&dst, "occupied").unwrap();
    assert!(super::move_by_copy(&src, &dst).is_err());
    assert_eq!(
        std::fs::read_to_string(src.join("index.ts")).unwrap(),
        "original"
    );
    assert_eq!(std::fs::read_to_string(&dst).unwrap(), "occupied");
    std::fs::remove_file(&dst).unwrap();
    super::move_by_copy(&src, &dst).unwrap();
    assert!(!src.exists());
    assert_eq!(
        std::fs::read_to_string(dst.join("index.ts")).unwrap(),
        "original"
    );
}

#[test]
fn directory_moves_never_replace_an_empty_directory() {
    for copied in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("app");
        let dst = tmp.path().join("backup");
        std::fs::create_dir(&src).unwrap();
        std::fs::write(src.join("index.ts"), "original").unwrap();
        std::fs::create_dir(&dst).unwrap();
        let moved = if copied {
            super::move_by_copy(&src, &dst)
        } else {
            super::move_tree(src.to_str().unwrap(), dst.to_str().unwrap())
        };
        assert!(moved.is_err());
        assert_eq!(
            std::fs::read_to_string(src.join("index.ts")).unwrap(),
            "original"
        );
        assert_eq!(std::fs::read_dir(&dst).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 2);
    }
}

#[cfg(unix)]
#[test]
fn moving_a_tree_preserves_a_dangling_link_at_the_destination() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("app");
    let dst = tmp.path().join("backup");
    std::fs::create_dir(&src).unwrap();
    std::os::unix::fs::symlink("missing", &dst).unwrap();
    assert!(super::move_tree(src.to_str().unwrap(), dst.to_str().unwrap()).is_err());
    assert!(src.is_dir());
    assert_eq!(std::fs::read_link(dst).unwrap(), PathBuf::from("missing"));
}

#[test]
fn interrupted_apply_before_relocation_keeps_original_stub_target() {
    use super::FileKind;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir(root.join("app")).unwrap();
    std::fs::write(root.join("app/shared.ts"), "original").unwrap();
    // The manifest is written before any tree moves. Simulate an
    // interrupted apply, then retry rollback with the original in place.
    let backup = root.join("backup");
    std::fs::create_dir(&backup).unwrap();
    let manifest = serde_json::json!({
        "version": 1, "framework": "nextjs", "created": "", "root": root,
        "moved": ["app"],
        "files": [{"target": "app/shared.ts", "kind": FileKind::Stub.as_str(), "existed": false}]
    });
    std::fs::write(backup.join("manifest.json"), manifest.to_string()).unwrap();
    super::rollback(&backup.to_string_lossy()).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("app/shared.ts")).unwrap(),
        "original"
    );
}

#[test]
fn preflight_rejects_a_directory_before_any_rewrites() {
    use super::{FileKind, PlannedFile, Report};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir(root.join("blocked")).unwrap();
    std::fs::write(root.join("other.ts"), "original").unwrap();
    let rep = Report {
        root: root.to_string_lossy().into_owned(),
        files: vec![
            PlannedFile::new(FileKind::Module, "", "blocked"),
            PlannedFile::new(FileKind::Module, "", "other.ts").with_content("replacement"),
        ],
        ..Default::default()
    };
    let opts = super::ApplyOptions {
        force: true,
        ..Default::default()
    };
    let err = super::apply(&rep, &opts).unwrap_err();
    assert!(err.contains("not a regular file"), "{err}");
    assert!(!root.join(".krate").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("other.ts")).unwrap(),
        "original"
    );
}

#[cfg(unix)]
#[test]
fn default_backup_refuses_a_linked_parent() {
    use super::{FileKind, PlannedFile, Report};
    let tmp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), tmp.path().join(".krate")).unwrap();
    let rep = Report {
        root: tmp.path().to_string_lossy().into_owned(),
        files: vec![PlannedFile::new(FileKind::Module, "", "new.ts")],
        ..Default::default()
    };
    let err = super::apply(&rep, &Default::default()).unwrap_err();
    assert!(err.contains("symbolic link"), "{err}");
    assert!(!tmp.path().join("new.ts").exists());
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn targets_reject_mixed_separators_and_symlinked_modules() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_string_lossy();
    assert!(super::target_path(&root, r"src\..\..\shared.ts").is_err());
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), tmp.path().join("src")).unwrap();
        assert!(super::target_path(&root, "src/module.ts").is_err());
        std::os::unix::fs::symlink(outside.path().join("missing"), tmp.path().join("entry.ts"))
            .unwrap();
        assert!(super::target_path(&root, "entry.ts").is_err());
    }
}

#[test]
fn backup_cannot_be_reused_and_rollback_restores_original_tree() {
    use super::{ApplyOptions, FileKind, PlannedFile, Report};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir(root.join("app")).unwrap();
    std::fs::write(root.join("app/shared.ts"), "original").unwrap();
    std::fs::write(root.join("catalogue.ts"), "before").unwrap();
    let rep = Report {
        root: root.to_string_lossy().into_owned(),
        move_aside: vec!["app".into()],
        files: vec![
            PlannedFile::new(FileKind::Module, "catalogue.ts", "catalogue.ts")
                .with_content("after"),
            PlannedFile::new(FileKind::Stub, "", "app/shared.ts").with_content("stub"),
        ],
        ..Default::default()
    };
    let opts = ApplyOptions {
        force: true,
        backup_dir: "backup".into(),
    };
    let applied = super::apply(&rep, &opts).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("app/shared.ts")).unwrap(),
        "stub"
    );
    assert!(super::apply(&rep, &opts).is_err());
    super::rollback(&applied.backup_dir).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("app/shared.ts")).unwrap(),
        "original"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("catalogue.ts")).unwrap(),
        "before"
    );
}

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
    let base_json = serde_json::to_string(&base.to_string_lossy().replace('\\', "/")).unwrap();
    let base_escaped = &base_json[1..base_json.len() - 1];
    let want = serde_json::to_string(&d["report"])
        .unwrap()
        .replace(&go_base, base_escaped);
    let mut want: Value = serde_json::from_str(&want).unwrap();
    if want.get("root").is_some() {
        want["root"] = Value::String(root.to_string_lossy().replace('\\', "/"));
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

#[test]
fn plans_generator_and_prerequisites_without_leaking_values() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("app")).unwrap();
    std::fs::write(
        root.join("app/page.tsx"),
        "export default function Page(){return <p>{process.env.POSTGRES_URL}</p>}",
    )
    .unwrap();
    std::fs::write(root.join(".env"), "POSTGRES_URL=private-fixture").unwrap();
    std::fs::write(root.join("package.json"),r#"{"scripts":{"build":"next build"},"dependencies":{"next":"15","next-contentlayer2":"0.5","contentlayer2":"0.5","next-auth":"5"}}"#).unwrap();
    let version = env!("CARGO_PKG_VERSION");
    let rep = scan_next_with_options(
        root.to_str().unwrap(),
        &ScanOptions {
            offline: true,
            check_prerequisites: true,
            krate_version: version.into(),
            ..Default::default()
        },
    )
    .unwrap();
    let pkg = rep
        .files
        .iter()
        .find(|f| f.target == "package.json")
        .unwrap();
    let v: Value = serde_json::from_slice(&pkg.content).unwrap();
    assert_eq!(v["scripts"]["build"], "contentlayer2 build && krate build");
    assert!(rep.warnings.iter().any(|w| w.contains("POSTGRES_URL")));
    assert!(
        !serde_json::to_string(&rep)
            .unwrap()
            .contains("private-fixture")
    );
    for key in ["@krate/runtime", "@krate/auth"] {
        assert_ne!(v["dependencies"][key], "^0.1.0");
        assert!(v["dependencies"][key].is_string());
    }
}

#[test]
fn migrate_removes_orphaned_next_plugins_but_keeps_live_imports() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("app")).unwrap();
    std::fs::write(
        root.join("app/page.tsx"),
        "export default function Page(){return <p/>}",
    )
    .unwrap();
    std::fs::write(root.join("package.json"),r#"{"scripts":{"build":"next build"},"dependencies":{"next":"15","next-contentlayer2":"0.5","contentlayer2":"0.5","@next/mdx":"15","@next/bundle-analyzer":"15"}}"#).unwrap();
    std::fs::write(
        root.join("next.config.js"),
        "const analyze = require('@next/bundle-analyzer'); module.exports={}",
    )
    .unwrap();
    std::fs::write(
        root.join("tools.mjs"),
        "import mdx from '@next/mdx'; console.log(mdx)",
    )
    .unwrap();
    let rep = scan_next_with_options(
        root.to_str().unwrap(),
        &ScanOptions {
            clean_next_plugins: true,
            offline: true,
            ..Default::default()
        },
    )
    .unwrap();
    let f = rep
        .files
        .iter()
        .find(|f| f.target == "package.json")
        .unwrap();
    let pkg: Value = serde_json::from_slice(&f.content).unwrap();
    assert!(pkg["dependencies"]["@next/mdx"].is_string());
    assert!(pkg["dependencies"]["@next/bundle-analyzer"].is_null());
    assert!(pkg["dependencies"]["next-contentlayer2"].is_null());
    assert!(pkg["dependencies"]["contentlayer2"].is_string());
}
