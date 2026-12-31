//! Read-only inventory for Vue applications built with Vite.

use super::{file_exists, package_manifest, packagedeps::has_dependency};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VueInventory {
    pub framework: &'static str,
    pub mode: &'static str,
    pub can_apply: bool,
    pub vue_files: usize,
    pub sass_files: usize,
    pub vite_config: Option<&'static str>,
    pub manual: Vec<&'static str>,
}

/// Called after Next.js detection. Never evaluate config or load project code.
pub fn vue_inventory(root: &str) -> std::io::Result<Option<VueInventory>> {
    let Some(pkg) = package_manifest(root) else {
        return Ok(None);
    };
    if !has_dependency(&pkg, "vue") || !has_dependency(&pkg, "vite") {
        return Ok(None);
    }
    let (vue_files, sass_files) = source_counts(&Path::new(root).join("src"))?;
    let vite_config = [
        "vite.config.ts",
        "vite.config.js",
        "vite.config.mts",
        "vite.config.mjs",
        "vite.config.cts",
        "vite.config.cjs",
    ]
    .into_iter()
    .find(|name| file_exists(Path::new(root).join(name)));
    let mut manual = vec![
        "Port Vue templates and directives to Krate TSX. Start with one route and check hydration.",
        "Review Vite aliases, plugins and generated imports before replacing the build.",
    ];
    if has_dependency(&pkg, "pinia") {
        manual.push("Map Pinia state and subscriptions to signals with explicit cleanup.");
    }
    if has_dependency(&pkg, "vue-router") {
        manual.push("Map Vue Router routes and guards to pages and verify direct URLs.");
    }
    if sass_files > 0 {
        manual.push("Check Sass preprocessing, injected variables and scoped style boundaries.");
    }
    Ok(Some(VueInventory {
        framework: "vue-vite",
        mode: "inventory",
        can_apply: false,
        vue_files,
        sass_files,
        vite_config,
        manual,
    }))
}

fn source_counts(src: &Path) -> std::io::Result<(usize, usize)> {
    let mut counts = (0, 0);
    match src.symlink_metadata() {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(counts),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(counts),
        Err(e) => return Err(e),
    }
    let mut pending = vec![src.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = entry.path();
            if kind.is_dir() {
                if !matches!(
                    entry.file_name().to_str(),
                    Some("node_modules" | ".git" | "dist" | ".krate")
                ) {
                    pending.push(path);
                }
            } else if kind.is_file() {
                match path.extension().and_then(|ext| ext.to_str()) {
                    Some("vue") => counts.0 += 1,
                    Some("scss" | "sass") => counts.1 += 1,
                    _ => {}
                }
            }
        }
    }
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_direct_dependencies_and_do_not_follow_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let manifest = dir.path().join("package.json");
        for pkg in [
            r#"{"name":"vue","devDependencies":{"vite":"5"}}"#,
            r#"{"dependencies":{"vue":"3"}}"#,
            "invalid",
        ] {
            std::fs::write(&manifest, pkg).unwrap();
            assert!(vue_inventory(root).unwrap().is_none());
        }
        std::fs::write(&manifest, r#"{"dependencies":{"vue":"3","vite":"5"}}"#).unwrap();
        assert_eq!(vue_inventory(root).unwrap().unwrap().vue_files, 0);
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        std::fs::write(src.join("App.vue"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&src, src.join("cycle")).unwrap();
        assert_eq!(source_counts(&src).unwrap(), (1, 0));
    }
}
