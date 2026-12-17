//! Imported assets: a symlink that leads outside the project is refused,
//! assets of the project are published with the bytes that were hashed.

mod common;

use common::*;

#[test]
fn an_asset_symlinked_outside_the_project_is_refused() {
    if !runtime_built() {
        eprintln!("skipped: the runtime is not built");
        return;
    }
    let outside = project("assets-outside-target");
    write(&outside, "secret.txt", "not for publication");
    let root = project("assets-outside");
    write(
        &root,
        "src/pages/index.tsx",
        "import url from '../leak.txt';\nexport default function Page() { return <a href={url}>x</a>; }\n",
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("src/leak.txt")).unwrap();
    #[cfg(not(unix))]
    return;
    let err = build(&config(&root)).expect_err("the build must fail");
    assert!(
        err.iter()
            .any(|d| d.message.contains("outside the project")),
        "{err:?}"
    );
    let published = std::fs::read_dir(root.join("dist/assets"))
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| std::fs::read(e.path()).is_ok_and(|b| b == b"not for publication"));
    assert!(!published, "the file outside the project was published");
}

#[test]
fn a_project_asset_is_published_with_its_hashed_bytes() {
    if !runtime_built() {
        eprintln!("skipped: the runtime is not built");
        return;
    }
    let root = project("assets-inside");
    write(
        &root,
        "src/logo.svg",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import logo from '../logo.svg';\nexport default function Page() { return <img src={logo} alt=\"\"/>; }\n",
    );
    build(&config(&root)).expect("build");
    let html = read(&root, "dist/index.html");
    let start = html.find("/assets/logo-").expect("asset URL in the page");
    let url = &html[start..start + html[start..].find('"').unwrap()];
    let bytes = std::fs::read(root.join("dist").join(url.trim_start_matches('/'))).unwrap();
    assert_eq!(bytes, b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>");
    assert_eq!(url, krate_bundler::client::asset_url("logo.svg", &bytes));
}
