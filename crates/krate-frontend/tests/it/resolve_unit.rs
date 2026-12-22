//! Ports of Go's internal/resolver tests (resolver_test.go, exports_test.go,
//! vendor_test.go, builtins_test.go).

use std::path::Path;

use krate_config::json::Json;
use krate_frontend::resolve::{self, Conditions, fpath};

fn write_file(path: &Path, content: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn temp_root() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let real = krate_diag::paths::canonicalize(dir.path()).unwrap();
    let s = real.to_string_lossy().into_owned();
    (dir, s)
}

fn base(p: &str) -> String {
    fpath::base(p)
}

#[test]
fn is_node_builtin() {
    for (spec, want) in [
        ("crypto", true),
        ("fs/promises", true),
        ("node:fs", true),
        ("node:test", true),
        ("path", true),
        ("test", false),
        ("react", false),
        ("node:", false),
        ("fs/extra", false),
        ("crypto-js", false),
    ] {
        assert_eq!(resolve::is_node_builtin(spec), want, "{spec}");
    }
}

#[test]
fn resolve_exports_import_condition() {
    let (_t, root) = temp_root();
    let pkg = Path::new(&root).join("node_modules/radix-ui");
    write_file(
        &pkg.join("package.json"),
        r#"{
		"main": "./dist/index.js",
		"module": "./dist/index.mjs",
		"exports": {
			".": {
				"import": { "default": "./dist/index.mjs" },
				"require": { "default": "./dist/index.js" }
			}
		}
	}"#,
    );
    write_file(&pkg.join("dist/index.mjs"), "export const x = 1;");
    write_file(&pkg.join("dist/index.js"), "module.exports = {};");
    let got = resolve::node_module(&root, "radix-ui");
    assert_eq!(base(&got), "index.mjs", "got {got}");
}

#[test]
fn exports_null_blocks_and_private_subpaths() {
    let (_t, root) = temp_root();
    let pkg = Path::new(&root).join("node_modules/guarded");
    write_file(
        &pkg.join("package.json"),
        r#"{"exports":{"./*":"./lib/*.js","./internal/*":null,"./x":{"browser":null,"default":"./lib/x.js"}}}"#,
    );
    write_file(&pkg.join("lib/ok.js"), "");
    write_file(&pkg.join("lib/x.js"), "");
    write_file(&pkg.join("lib/internal/secret.js"), "");
    assert_ne!(resolve::node_module(&root, "guarded/ok"), "");
    assert_eq!(resolve::node_module(&root, "guarded/internal/secret"), "");
    assert_eq!(
        resolve::node_module_with(&root, "guarded", &Conditions::client(false)),
        ""
    );
    assert_eq!(
        resolve::node_module_with(&root, "guarded/x", &Conditions::client(false)),
        ""
    );
    assert_ne!(
        resolve::node_module_with(&root, "guarded/x", &Conditions::server(false)),
        ""
    );
}

#[test]
fn node_module_unscoped() {
    let (_t, root) = temp_root();
    let pkg = Path::new(&root).join("node_modules/formslib");
    write_file(&pkg.join("package.json"), r#"{"main": "dist/main.js"}"#);
    write_file(&pkg.join("dist/main.js"), "export const x = 1;");
    let got = resolve::node_module(&root, "formslib");
    let want = fpath::join(&[&root, "node_modules", "formslib", "dist", "main.js"]);
    assert_eq!(got, want);
}

#[test]
fn workspace_symlink_resolves_to_real_source_path() {
    let (_t, root) = temp_root();
    let ws = Path::new(&root).join("packages/ui");
    write_file(
        &ws.join("package.json"),
        r#"{"name":"ui","exports":{".":"./src/index.tsx"}}"#,
    );
    write_file(&ws.join("src/index.tsx"), "export const x = 1");
    let app = Path::new(&root).join("apps/web");
    std::fs::create_dir_all(app.join("node_modules")).unwrap();
    krate_diag::paths::link_dir(&ws, app.join("node_modules/ui")).unwrap();
    let got = resolve::node_module(&app.to_string_lossy(), "ui");
    let want = krate_diag::paths::canonicalize(ws.join("src/index.tsx")).unwrap();
    assert_eq!(got, want.to_string_lossy());
    assert!(!resolve::is_compiled_dependency(&got));
}

fn raw(s: &str) -> Option<Json> {
    if s.is_empty() {
        None
    } else {
        Some(krate_config::json::parse(s.as_bytes()).unwrap())
    }
}

#[test]
fn vendor_prefixes() {
    let cases: &[(&str, &[&str], bool)] = &[
        ("", &[], false),
        (r#""./krate.config.ts""#, &[], false),
        (r#"{"plugin":"x"}"#, &[], false),
        (
            r#"{"vendor":["src/engine/","./lib/x.js"]}"#,
            &["src/engine/", "lib/x.js"],
            false,
        ),
        (r#"{"vendor":"src/engine/"}"#, &[], true),
        (r#"{"vendor":["../outside/"]}"#, &[], true),
        (r#"{"vendor":["/abs/"]}"#, &[], true),
        (r#"{"vendor":[""]}"#, &[], true),
    ];
    for (r, want, want_err) in cases {
        let got = resolve::vendor_prefixes(raw(r).as_ref());
        assert_eq!(got.is_err(), *want_err, "{r}: {got:?}");
        if let Ok(v) = got {
            assert_eq!(v, *want, "{r}");
        }
    }
}

#[test]
fn krate_vendor_is_compiled_dependency() {
    let (_t, root) = temp_root();
    let pkg = Path::new(&root).join("node_modules/@krate/three");
    write_file(
        &pkg.join("package.json"),
        r#"{"name":"@krate/three","krate":{"vendor":["src/engine/"]},"exports":{".":"./src/index.ts","./engine":"./src/engine/index.ts"}}"#,
    );
    write_file(
        &pkg.join("src/index.ts"),
        "export { Canvas } from './Canvas';",
    );
    write_file(
        &pkg.join("src/Canvas.tsx"),
        "import { createRoot } from '@krate/three/engine';",
    );
    write_file(
        &pkg.join("src/engine/index.ts"),
        "export function createRoot() {}",
    );
    let other = Path::new(&root).join("node_modules/lib");
    write_file(
        &other.join("package.json"),
        r#"{"name":"lib","krate":{"vendor":["dist/"]}}"#,
    );

    let s = |p: &Path| {
        krate_diag::paths::native(p)
            .to_string_lossy()
            .into_owned()
    };
    let engine = s(&pkg.join("src/engine/index.ts"));
    assert!(resolve::is_compiled_dependency(&engine));
    assert!(!resolve::is_compiled_dependency(&s(
        &pkg.join("src/Canvas.tsx")
    )));
    assert!(resolve::is_compiled_dependency(
        &s(&other.join("dist/a.ts"))
    ));
    assert!(!resolve::is_compiled_dependency(
        &s(&other.join("src/a.ts"))
    ));
    assert_eq!(
        resolve::node_module(&s(&pkg.join("src")), "@krate/three/engine"),
        engine
    );
}

#[test]
fn rebuild_replaces_negative_probes() {
    let (_temp, root) = temp_root();
    let from = fpath::join2(&root, "entry.ts");
    let path = fpath::join2(&root, "late.ts");
    let old = resolve::Resolver::new();
    assert_eq!(old.try_resolve(&from, "./late"), None);
    assert!(old.import_resolver().resolve(&from, "./late").is_empty());
    write_file(Path::new(&path), "export {}");
    let new = resolve::Resolver::new();
    assert_eq!(new.try_resolve(&from, "./late"), Some(path.clone()));
    assert_eq!(new.import_resolver().resolve(&from, "./late"), path);
}

#[test]
fn shared_resolution_is_concurrent() {
    let (_temp, root) = temp_root();
    let from = fpath::join2(&root, "entry.ts");
    let path = fpath::join2(&root, "node_modules/pkg/index.ts");
    write_file(Path::new(&path), "export {}");
    let context = std::sync::Arc::new(resolve::ResolutionContext::default());
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let resolver = resolve::Resolver::with_context(context.clone());
                assert_eq!(resolver.try_resolve(&from, "pkg"), Some(path.clone()));
                assert_eq!(resolver.import_resolver().resolve(&from, "pkg"), path);
            });
        }
    });
}
