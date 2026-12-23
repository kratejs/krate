//! The Rolldown backend: virtual modules, transforms, code splitting,
//! content-hashed names and determinism.

use std::sync::Arc;

use krate_bundler::{
    BundleRequest, Bundler, EntryPoint, FileKind, Platform, RolldownBundler, ScriptForm,
    ScriptOptions, SourceTransform,
};
use krate_diag::Diagnostic;

fn request() -> BundleRequest {
    let mut req = BundleRequest::new(Platform::Browser, std::env::temp_dir());
    req.virtual_modules.insert(
        "v:shared".into(),
        "export const shared = (x) => 'shared:' + x;\nexport const unused = 'UNUSED_EXPORT';"
            .into(),
    );
    req.virtual_modules.insert(
        "v:a".into(),
        "import { shared } from 'v:shared';\ndocument.title = shared('a');".into(),
    );
    req.virtual_modules.insert(
        "v:b".into(),
        "import { shared } from 'v:shared';\nimport('v:lazy').then((m) => m.run(shared('b')));"
            .into(),
    );
    req.virtual_modules.insert(
        "v:lazy".into(),
        "export function run(x) { console.log(x); }".into(),
    );
    req.entries = vec![
        EntryPoint {
            name: "a".into(),
            module: "v:a".into(),
        },
        EntryPoint {
            name: "b".into(),
            module: "v:b".into(),
        },
    ];
    req
}

#[test]
fn splits_shared_code_and_hashes_names() {
    let out = RolldownBundler.bundle(&request()).expect("bundles");
    let a = out.entry("a").expect("entry a");
    let b = out.entry("b").expect("entry b");
    assert!(
        a.path.starts_with("assets/a-") && a.path.ends_with(".js"),
        "{}",
        a.path
    );
    // The shared module is one chunk both entries import.
    assert_eq!(a.imports.len(), 1, "{:?}", a.imports);
    assert_eq!(a.imports, b.imports);
    let shared = out.file(&a.imports[0]).expect("shared chunk");
    let shared_code = String::from_utf8_lossy(&shared.contents);
    assert!(shared_code.contains("shared:"));
    assert!(!shared_code.contains("UNUSED_EXPORT"), "tree-shaken");
    // The lazy module is a dynamic chunk.
    assert_eq!(b.dynamic_imports.len(), 1);
    assert!(matches!(
        out.file(&b.dynamic_imports[0]).unwrap().kind,
        FileKind::Chunk { dynamic: true }
    ));
    assert_eq!(
        out.static_closure(&a.path),
        vec![a.path.clone(), a.imports[0].clone()]
    );
}

#[test]
fn output_is_deterministic() {
    let first = RolldownBundler.bundle(&request()).expect("bundles");
    for _ in 0..3 {
        assert_eq!(RolldownBundler.bundle(&request()).expect("bundles"), first);
    }
    // Also from inside a rayon pool of any size.
    for n in [1, 2, 8] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .build()
            .unwrap();
        let out = pool.install(|| RolldownBundler.bundle(&request()).expect("bundles"));
        assert_eq!(out, first, "{n} threads");
    }
}

struct Upper;

impl SourceTransform for Upper {
    fn transform(&self, path: &str, source: &str) -> Option<Result<String, Vec<Diagnostic>>> {
        if path.ends_with(".fail.js") {
            return Some(Err(vec![Diagnostic::error("nope")]));
        }
        path.ends_with(".up.js")
            .then(|| Ok(source.replace("lower", "UPPER")))
    }
}

#[test]
fn transforms_source_files_and_reports_errors() {
    let dir = std::env::temp_dir().join(format!("krate-bundler-backend-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = krate_diag::paths::canonicalize(dir).unwrap();
    let file = dir.join("mod.up.js");
    std::fs::write(&file, "export const v = 'lower';").unwrap();
    std::fs::write(dir.join("bad.fail.js"), "export {}").unwrap();
    let mut req = BundleRequest::new(Platform::Browser, &dir);
    req.minify = false;
    req.transform = Some(Arc::new(Upper));
    req.virtual_modules.insert(
        "v:e".into(),
        format!(
            "import {{ v }} from {:?};\nconsole.log(v);",
            file.to_string_lossy()
        ),
    );
    req.entries = vec![EntryPoint {
        name: "e".into(),
        module: "v:e".into(),
    }];
    let out = RolldownBundler.bundle(&req).expect("bundles");
    let code = String::from_utf8_lossy(&out.entry("e").unwrap().contents).into_owned();
    assert!(code.contains("UPPER"), "{code}");
    assert_eq!(out.watch_files, vec![file.to_string_lossy().into_owned()]);

    req.virtual_modules.insert(
        "v:e".into(),
        format!("import {:?};", dir.join("bad.fail.js").to_string_lossy()),
    );
    let err = RolldownBundler.bundle(&req).expect_err("fails");
    assert!(err.iter().any(|d| d.message.contains("nope")), "{err:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The host code of a native app: one script for a runtime of its own, with a
/// source map and the graph of its modules.
#[test]
fn a_script_for_a_runtime_of_its_own() {
    let dir = tempfile::tempdir().expect("a directory");
    let root = krate_diag::paths::canonicalize(dir.path()).expect("a path");
    std::fs::write(
        root.join("dep.ts"),
        "export const dep: number = globalThis.start ** 3;\n",
    )
    .expect("written");
    let mut req = BundleRequest::new(Platform::Node, &root);
    let inline = root.join("page.host.ts").to_string_lossy().into_owned();
    req.virtual_modules.insert(
        inline.clone(),
        "import { dep } from './dep';\nexport const f = (o?: { n: number }) => o?.n ?? dep;\n"
            .into(),
    );
    let entry =
        format!("import {{ f }} from {inline:?};\nimport 'node:fs';\nglobalThis.out = f;\n");
    req.virtual_modules.insert("krate:entry".into(), entry);
    req.entries = vec![EntryPoint {
        name: "host".into(),
        module: "krate:entry".into(),
    }];
    req.entry_names = "[name].js".into();
    req.minify = false;
    req.single_file = true;
    let script = |form| ScriptOptions {
        form,
        target: "es2019".into(),
        conditions: vec!["import".into(), "default".into()],
        main_fields: Some(vec!["module".into(), "main".into()]),
        banner: "// first".into(),
    };
    for (form, import) in [
        (ScriptForm::Module, "import \"node:fs\""),
        (ScriptForm::Enclosed, ""),
        (ScriptForm::CommonJs, "require(\"node:fs\")"),
    ] {
        req.script = Some(script(form));
        let out = RolldownBundler.bundle(&req).expect("bundles");
        let file = out.entry("host").expect("the script");
        let code = String::from_utf8_lossy(&file.contents);
        assert!(code.starts_with("// first"), "{code}");
        assert!(
            !code.contains("??") && !code.contains("?."),
            "for es2019: {code}"
        );
        assert!(code.contains(import), "{code}");
        let module = form == ScriptForm::Module;
        assert_eq!(code.contains("import \"node:fs\""), module, "{code}");
        let map = out.file("host.js.map").expect("a source map");
        let map: serde_json::Value = serde_json::from_slice(&map.contents).expect("json");
        let sources = map["sources"].as_array().expect("sources");
        assert!(
            sources
                .iter()
                .any(|s| s.as_str().is_some_and(|s| s.ends_with("dep.ts")))
        );
        let dep = root.join("dep.ts").to_string_lossy().into_owned();
        assert_eq!(out.graph[&inline], [dep]);
        assert_eq!(out.graph["krate:entry"], [inline.clone(), "node:fs".into()]);
    }
}
