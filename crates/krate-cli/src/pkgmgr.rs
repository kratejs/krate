//! The project's package manager and what it installed.

use std::path::Path;

use serde_json::Value;

/// A project file's JSON (None when missing or invalid).
fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// The project's package.json, or why it cannot be used.
pub fn manifest(root: &Path) -> Result<Value, String> {
    let path = root.join("package.json");
    match std::fs::read_to_string(&path) {
        Ok(t) => serde_json::from_str(t.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("package.json: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("no package.json in {}", root.display()))
        }
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The package manager a project uses: package.json's `packageManager`,
/// else the nearest lock file (a workspace package finds its workspace's),
/// else npm.
pub fn detect(root: &Path) -> &'static str {
    const NAMES: [&str; 4] = ["npm", "pnpm", "yarn", "bun"];
    const LOCKS: [(&str, &str); 6] = [
        ("pnpm-lock.yaml", "pnpm"),
        ("bun.lock", "bun"),
        ("bun.lockb", "bun"),
        ("yarn.lock", "yarn"),
        ("package-lock.json", "npm"),
        ("npm-shrinkwrap.json", "npm"),
    ];
    let named = read_json(&root.join("package.json"))
        .and_then(|v| v.get("packageManager")?.as_str().map(str::to_owned));
    if let Some(name) = named.as_deref().and_then(|p| p.split('@').next())
        && let Some(known) = NAMES.iter().find(|n| **n == name)
    {
        return known;
    }
    root.ancestors()
        .find_map(|d| {
            LOCKS
                .iter()
                .find(|(file, _)| d.join(file).exists())
                .map(|(_, pm)| *pm)
        })
        .unwrap_or("npm")
}

/// The arguments that add packages to the project.
pub fn add_args(pm: &str, root: &Path, specs: &[String], dev: bool) -> Vec<String> {
    let mut args: Vec<&str> = match (pm, dev) {
        ("npm", false) => vec!["install", "--save-prod"],
        ("npm", true) => vec!["install", "--save-dev"],
        ("bun", true) => vec!["add", "-d"],
        (_, true) => vec!["add", "-D"],
        (_, false) => vec!["add"],
    };
    // pnpm refuses to add to the workspace root without being told to.
    if pm == "pnpm" && root.join("pnpm-workspace.yaml").exists() {
        args.push("-w");
    }
    args.into_iter()
        .map(str::to_owned)
        .chain(specs.iter().cloned())
        .collect()
}

/// The @krate/* packages under node_modules with their versions, by name.
pub fn installed(root: &Path) -> Vec<(String, String)> {
    let Ok(dir) = std::fs::read_dir(root.join("node_modules/@krate")) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = dir
        .flatten()
        .filter_map(|e| {
            let v = read_json(&e.path().join("package.json"))?;
            let version = v.get("version")?.as_str().filter(|v| !v.is_empty())?;
            let name = v.get("name").and_then(Value::as_str).map_or_else(
                || format!("@krate/{}", e.file_name().to_string_lossy()),
                str::to_owned,
            );
            Some((name, version.to_owned()))
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_package_manager_comes_from_the_manifest_then_the_lock_file() {
        let t = tempfile::tempdir().unwrap();
        let app = t.path().join("apps/web");
        std::fs::create_dir_all(&app).unwrap();
        let put = |p: &Path, text: &str| std::fs::write(p, text).unwrap();
        put(&t.path().join("yarn.lock"), "");
        assert_eq!(detect(&app), "yarn");
        put(&app.join("bun.lock"), "");
        assert_eq!(detect(&app), "bun");
        put(
            &app.join("package.json"),
            "\u{feff}{\"packageManager\":\"pnpm@11.9.0+sha512.x\"}",
        );
        assert_eq!(detect(&app), "pnpm");
        put(&app.join("package.json"), r#"{"packageManager":"other@1"}"#);
        assert_eq!(detect(&app), "bun");
    }

    #[test]
    fn packages_are_added_the_way_each_manager_wants() {
        let t = tempfile::tempdir().unwrap();
        let args = |pm, dev| add_args(pm, t.path(), &["x@1".into()], dev).join(" ");
        assert_eq!(args("npm", false), "install --save-prod x@1");
        assert_eq!(args("npm", true), "install --save-dev x@1");
        assert_eq!(args("pnpm", false), "add x@1");
        assert_eq!(args("yarn", true), "add -D x@1");
        assert_eq!(args("bun", true), "add -d x@1");
        std::fs::write(t.path().join("pnpm-workspace.yaml"), "").unwrap();
        assert_eq!(args("pnpm", true), "add -D -w x@1");
        assert_eq!(args("yarn", false), "add x@1");
    }
}
