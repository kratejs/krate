//! Shared helpers: scratch projects and builds.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use krate_bundler::{AppConfig, AppOutput, RolldownBundler, build_app};
use krate_diag::Diagnostic;

pub fn repo() -> PathBuf {
    krate_diag::paths::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .expect("repo root")
}

pub fn runtime_dist() -> PathBuf {
    repo().join("packages/runtime/dist")
}

/// Whether the runtime is built. Tests skip without it, except under
/// `KRATE_REQUIRE_E2E=1` (CI), where a missing runtime fails them.
pub fn runtime_built() -> bool {
    let built = runtime_dist().join("krate-features.json").is_file();
    if !built && std::env::var("KRATE_REQUIRE_E2E").is_ok_and(|v| v == "1") {
        panic!("KRATE_REQUIRE_E2E=1: the runtime is not built (pnpm build)");
    }
    built
}

/// Browser matrices can run the same test binary concurrently. Retain
/// its own root until the browser and the smoke reporter have finished.
pub fn browser_project(name: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(name)
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("browser project")
}

/// A fresh project directory under the test target's temp dir.
pub fn project(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("krate-bundler")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("project dir");
    dir
}

pub fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// Links a package directory into the project's node_modules.
pub fn link_package(root: &Path, name: &str, target: &Path) {
    let dst = root.join("node_modules").join(name);
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    krate_diag::paths::link_dir(target, &dst).expect("symlink");
}

pub fn config(root: &Path) -> AppConfig {
    let mut cfg = AppConfig::for_project(root, runtime_dist());
    cfg.minify = false;
    cfg
}

pub fn build(cfg: &AppConfig) -> Result<AppOutput, Vec<Diagnostic>> {
    build_app(cfg, &RolldownBundler)
}

pub fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// The content of `<div id="root">` of a built page.
pub fn root_html(html: &str) -> &str {
    let start = html.find("<div id=\"root\"").expect("root");
    let start = start + html[start..].find('>').expect("root") + 1;
    let html_end = ["<template data-krate-loading>", "<script", "</body>"]
        .iter()
        .find_map(|t| {
            html.rfind(&format!("</div>\n{t}"))
                .or_else(|| html.rfind(&format!("</div>{t}")))
        });
    let end = html_end.expect("root end");
    &html[start..end]
}

/// All JavaScript the build wrote, concatenated.
pub fn all_js(out_dir: &Path) -> String {
    let mut s = String::new();
    let mut files = Vec::new();
    collect(out_dir, &mut files);
    files.sort();
    for f in files {
        if f.extension().is_some_and(|e| e == "js") {
            s.push_str(&std::fs::read_to_string(&f).unwrap());
        }
    }
    s
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                collect(&p, out);
            } else {
                out.push(p);
            }
        }
    }
}
