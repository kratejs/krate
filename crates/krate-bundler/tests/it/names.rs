//! The names a native build asks for beside the chunks.

use krate_bundler::{BundleRequest, Bundler, EntryPoint, Platform, RolldownBundler};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// A page with functions of a runtime, one of them used once.
fn request(dir: &std::path::Path) -> BundleRequest {
    let runtime = dir.join("node_modules/@krate/runtime/dist");
    std::fs::create_dir_all(&runtime).expect("a directory");
    let signal = "const pendingEffects = [];\n\
        // \u{e9}: a position after wide text\n\
        function once(x) { try { pendingEffects.push(x, '\u{e9}'); } finally { console.log(x); } }\n\
        export function createEffect(fn) { once(fn); once(1); return fn(); }\n\
        export function untrack(fn) { return createEffect(fn) + createEffect(() => 1); }\n";
    std::fs::write(runtime.join("signal.js"), signal).expect("written");
    let page = "import { createEffect, untrack } from './node_modules/@krate/runtime/dist/signal.js';\n\
        window.a = [createEffect(() => 2), untrack(() => 3), untrack];\n";
    std::fs::write(dir.join("page.js"), page).expect("written");
    let mut req = BundleRequest::new(Platform::Browser, dir.to_path_buf());
    req.minify = true;
    req.entries = vec![EntryPoint {
        name: "page".into(),
        module: dir.join("page.js").to_string_lossy().into_owned(),
    }];
    req
}

#[test]
fn chunks_are_the_same_and_have_names_beside_them() {
    let tmp = tempfile::tempdir().expect("a directory");
    let req = request(tmp.path());
    let before = RolldownBundler.bundle(&req).expect("bundles");
    krate_bundler::names::write_to(tmp.path().join("names"));
    let after = RolldownBundler.bundle(&req).expect("bundles");
    assert_eq!(before.files.len(), after.files.len());
    for (a, b) in before.files.iter().zip(&after.files) {
        assert_eq!((&a.path, &a.contents), (&b.path, &b.contents));
    }
    assert!(before.files.iter().all(|f| f.names.is_empty()));
    // Server chunks use a different extension. Their private maps must stay private too.
    let mut server = request(tmp.path());
    server.entry_names = "[name].server.mjs".into();
    let output = RolldownBundler.bundle(&server).expect("server chunk");
    assert!(output.file("page.server.mjs").is_some());
    assert!(output.file("page.server.mjs.map").is_none());
    let text = &after.entry("page").expect("the page").names;
    let found: BTreeSet<&str> = text
        .lines()
        .filter(|l| l.starts_with("is "))
        .filter_map(|l| l.split(' ').nth(2))
        .collect();
    assert!(
        text.lines().any(|l| l.starts_with("src signal#once ")),
        "{text}"
    );
    for want in [
        "signal#createEffect",
        "signal#pendingEffects",
        "signal#untrack",
    ] {
        assert!(found.contains(want), "{want} in\n{text}");
    }
}

/// JavaScript of a TypeScript module.
fn javascript(path: &Path, source: &str) -> String {
    let allocator = oxc_allocator::Allocator::default();
    let kind = oxc_span::SourceType::from_path(path).expect("a module");
    let mut program = oxc_parser::Parser::new(&allocator, source, kind)
        .parse()
        .program;
    let scoping = oxc_semantic::SemanticBuilder::new()
        .with_enum_eval(true)
        .build(&program)
        .semantic
        .into_scoping();
    let options = oxc_transformer::TransformOptions::default();
    let done = oxc_transformer::Transformer::new(&allocator, path, &options)
        .build_with_scoping(scoping, &mut program);
    assert!(!done.diagnostics.has_errors(), "{}", path.display());
    oxc_codegen::Codegen::new().build(&program).code
}

/// Compiled pages have Rust versions of functions of the runtime
/// (`krate-js-rt/src/direct`). When this fails, look at whether the Rust still
/// does what the changed function does; then run it with KRATE_DIRECT_UPDATE=1.
#[test]
fn the_ports_follow_their_sources() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let list = root.join("crates/krate-native-logic/src/direct_sources.txt");
    let old = std::fs::read_to_string(&list).expect("the list");
    let mut modules: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut hashes = |module: &str| {
        let made = modules.entry(module.to_string()).or_insert_with(|| {
            let path = match module {
                "client" => root.join("crates/krate-renderer/src/client/prelude.js"),
                m => root.join(format!("packages/runtime/src/{m}.ts")),
            };
            let source = std::fs::read_to_string(&path).expect("a source of the runtime");
            krate_bundler::names::hashes(&javascript(&path, &source))
        });
        made.clone()
    };
    // What the build of the runtime makes of it, and what stands for functions
    // of features that a site does not use. Without a build the old ones stay.
    let dist = root.join("packages/runtime/dist");
    let built = |module: &str| {
        let text = std::fs::read_to_string(dist.join(format!("{module}.js"))).ok()?;
        Some(krate_bundler::names::hashes(&text))
    };
    let lean = krate_bundler::names::left_out(&dist);
    let line = |part: &str, what: &str, hash: &str| {
        let (module, name) = what.split_once('#').expect("a module and a name");
        let mut out = format!("{part} {what} {hash}");
        let kept = old.lines().find(|l| l.split(' ').nth(1) == Some(what));
        let Some(of_dist) = built(module).filter(|_| module != "client") else {
            let kept = kept.into_iter().flat_map(|l| l.split(' ').skip(3));
            kept.for_each(|h| out.push_str(&format!(" {h}")));
            return out + "\n";
        };
        if let Some(h) = of_dist.get(name).filter(|h| *h != hash) {
            out.push_str(&format!(" {h}"));
        }
        if let Some(h) = lean.get(what).filter(|h| Some(*h) != of_dist.get(name)) {
            out.push_str(&format!(" -{h}"));
        }
        out + "\n"
    };
    // Every function and variable of the signals is in the list.
    let mut new = String::new();
    for (name, hash) in hashes("signal") {
        new.push_str(&line("signals", &format!("signal#{name}"), &hash));
    }
    for l in old.lines().filter(|l| !l.starts_with("signals ")) {
        let [part, what, ..] = l.split(' ').collect::<Vec<_>>()[..] else {
            panic!("a line of the list: {l}");
        };
        let (module, name) = what.split_once('#').expect("a module and a name");
        let hash = hashes(module)
            .get(name)
            .cloned()
            .unwrap_or_else(|| "gone".into());
        new.push_str(&line(part, what, &hash));
    }
    if std::env::var_os("KRATE_DIRECT_UPDATE").is_some() {
        assert!(dist.is_dir(), "build packages/runtime first");
        std::fs::write(&list, &new).expect("written");
        return;
    }
    let changed: Vec<&str> = new
        .lines()
        .filter(|l| !old.lines().any(|o| o == *l))
        .collect();
    assert!(
        changed.is_empty() && new.len() == old.len(),
        "changed: {changed:#?}"
    );
}
