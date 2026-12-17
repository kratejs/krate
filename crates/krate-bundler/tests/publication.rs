//! Builds publish as one generation: a failed build leaves the previous
//! output intact (pages and the assets they load), a successful one
//! replaces it whole, so a deleted route's files go with it, and no
//! staging directory is left behind.

mod common;

use std::path::Path;

use common::*;

fn staging_dirs(root: &Path) -> Vec<String> {
    std::fs::read_dir(root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".dist."))
        .collect()
}

/// The `/assets/` files a page loads exist in `dist`.
fn assets_present(root: &Path, page: &str) {
    let html = read(root, page);
    let mut n = 0;
    for part in html.split("\"/assets/").skip(1) {
        let file = &part[..part.find('"').unwrap()];
        assert!(
            root.join("dist/assets").join(file).is_file(),
            "{page} loads /assets/{file}, which is missing"
        );
        n += 1;
    }
    assert!(n > 0, "{page} loads no assets");
}

#[test]
fn failed_builds_keep_the_previous_generation() {
    if !runtime_built() {
        eprintln!("skipped: the runtime is not built");
        return;
    }
    let root = project("publication");
    let counter = r#"import { createSignal } from '@krate/runtime';
export default function Page() {
  const [n, setN] = createSignal(0);
  return <button onClick={() => setN(n() + 1)}>{n()}</button>;
}
"#;
    write(&root, "src/pages/index.tsx", counter);
    write(
        &root,
        "src/pages/about.tsx",
        &counter.replace("button", "a"),
    );
    build(&config(&root)).expect("first build");
    let first_index = read(&root, "dist/index.html");
    assets_present(&root, "dist/index.html");
    assert!(root.join("dist/about/index.html").is_file());

    // A broken page fails the whole build: nothing changes.
    std::fs::remove_file(root.join("src/pages/about.tsx")).unwrap();
    write(
        &root,
        "src/pages/index.tsx",
        &format!(
            "import '../missing-module';\n{}",
            counter.replace("n()}", "n() * 2}")
        ),
    );
    assert!(build(&config(&root)).is_err(), "the build must fail");
    assert_eq!(read(&root, "dist/index.html"), first_index);
    assets_present(&root, "dist/index.html");
    assert!(root.join("dist/about/index.html").is_file());
    assert!(staging_dirs(&root).is_empty(), "{:?}", staging_dirs(&root));

    // Fixed: the new generation replaces the old one, and the deleted
    // route is gone.
    write(
        &root,
        "src/pages/index.tsx",
        &counter.replace("n()}", "n() * 2}"),
    );
    build(&config(&root)).expect("second build");
    assert_ne!(read(&root, "dist/index.html"), first_index);
    assets_present(&root, "dist/index.html");
    assert!(!root.join("dist/about").exists(), "a stale route was left");
    assert!(staging_dirs(&root).is_empty(), "{:?}", staging_dirs(&root));
}

#[test]
fn a_page_loading_a_missing_asset_is_not_published() {
    let dir = project("publication-check");
    write(
        &dir,
        "out/index.html",
        "<script type=\"module\" src=\"/assets/a-1.js\"></script><link rel=\"stylesheet\" href=\"/assets/b-2.css\"><script src=\"/analytics.js\"></script>",
    );
    write(&dir, "out/assets/a-1.js", "");
    let missing = krate_bundler::publish::missing_references(&dir.join("out"));
    assert_eq!(
        missing,
        vec![("index.html".to_owned(), "/assets/b-2.css".to_owned())]
    );
}
