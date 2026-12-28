//! `krate plugin add <package> [dir]`: installs a plugin package and prints
//! the config that registers it. krate.config.ts belongs to the project and
//! may hold any logic, so it is not edited.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::Value;

use crate::cli::{C_BOLD, C_CYAN, C_GREEN, C_RED, C_RESET, C_YELLOW, Cli, fail};
use crate::{pkgmgr, proc};

pub fn run(cli: &Cli) -> ExitCode {
    match (cli.args.get(1).map(String::as_str), cli.args.get(2)) {
        (Some("add"), Some(spec)) => add(cli, spec),
        (None | Some("add"), _) => {
            krate_diag::errln!("{C_YELLOW}Usage:{C_RESET} krate plugin add <package> [dir]");
            ExitCode::FAILURE
        }
        (Some(other), _) => {
            krate_diag::errln!("{C_RED}Unknown plugin subcommand:{C_RESET} {other}");
            krate_diag::errln!("Available: add");
            ExitCode::FAILURE
        }
    }
}

fn add(cli: &Cli, spec: &str) -> ExitCode {
    let dir = cli.args.get(3).map_or(".", String::as_str);
    let root = match cli.project_dir_at(dir, "Error") {
        Ok(r) => r,
        Err(code) => return code,
    };
    let pm = pkgmgr::detect(&root);
    krate_diag::outln!("{C_BOLD}{C_CYAN}  Installing {spec} with {pm}...{C_RESET}");
    let before = dependencies(&root);
    let args = pkgmgr::add_args(pm, &root, &[spec.to_owned()], false);
    let limit = krate_build::goapi::timeout("KRATE_INSTALL_TIMEOUT", Duration::from_secs(30 * 60));
    match proc::run(&root, pm, &args, limit) {
        Ok(status) if status.success() => {}
        Ok(status) => return fail("Install failed", format!("{pm} ended with {status}")),
        Err(e) => return fail("Install failed", e),
    }
    // What a path, a git URL or a tarball is called shows in package.json.
    let name = dependencies(&root)
        .into_iter()
        .find(|d| !before.contains(d))
        .unwrap_or_else(|| package_name(spec).to_owned());
    if is_go_plugin(&root.join("node_modules").join(&name)) {
        krate_diag::errln!(
            "\n{C_RED}  {name} is a Go binary plugin (runtime: \"go\").{C_RESET} This version of Krate does not build or run those, so its hooks would never be called."
        );
        krate_diag::errln!(
            "  Use a JavaScript or TypeScript plugin instead (see https://krate.js.org/docs/features/plugins/), and remove the package with `{pm} {} {name}`.",
            if pm == "npm" { "uninstall" } else { "remove" }
        );
        return ExitCode::FAILURE;
    }
    krate_diag::outln!(
        "\n{C_BOLD}{C_GREEN}  Installed.{C_RESET} Add this to {C_CYAN}krate.config.ts{C_RESET}:\n"
    );
    krate_diag::outln!("{}", snippet(&name));
    krate_diag::outln!("\n  Then run {C_CYAN}krate build{C_RESET}.");
    ExitCode::SUCCESS
}

fn dependencies(root: &Path) -> Vec<String> {
    let manifest = pkgmgr::manifest(root).unwrap_or_default();
    manifest
        .get("dependencies")
        .and_then(Value::as_object)
        .map(|d| d.keys().cloned().collect())
        .unwrap_or_default()
}

/// The package a spec names: "@scope/x@^1.2" is "@scope/x".
fn package_name(spec: &str) -> &str {
    match spec.char_indices().skip(1).find(|(_, c)| *c == '@') {
        Some((at, _)) => &spec[..at],
        None => spec,
    }
}

/// The config that registers a plugin. The name of its factory is a guess.
fn snippet(package: &str) -> String {
    let ident = identifier(package);
    format!(
        "import {{ {ident} }} from '{package}';\n\nexport default defineConfig({{\n  // ...your existing config\n  plugins: [\n    {ident}(),\n  ],\n}});"
    )
}

/// "@scope/my-plugin" as "myPlugin".
fn identifier(package: &str) -> String {
    let base = package.rsplit('/').next().unwrap_or(package);
    let mut out = String::new();
    for word in base.split(|c: char| !c.is_alphanumeric()) {
        let mut chars = word.chars();
        if out.is_empty() {
            out = word.to_lowercase();
        } else if let Some(c) = chars.next() {
            out.extend(c.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        return "plugin".into();
    }
    out
}

/// Whether an installed package is a plugin compiled from Go.
fn is_go_plugin(package: &Path) -> bool {
    fn files(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => out.push(s.clone()),
            Value::Object(o) => o.values().for_each(|v| files(v, out)),
            Value::Array(a) => a.iter().for_each(|v| files(v, out)),
            _ => {}
        }
    }
    let manifest = pkgmgr::manifest(package).unwrap_or_default();
    let mut entries = vec!["index.js".to_owned()];
    for key in ["main", "module", "exports"] {
        if let Some(v) = manifest.get(key) {
            files(v, &mut entries);
        }
    }
    let entries: std::collections::BTreeSet<PathBuf> =
        entries.iter().map(|e| package.join(e)).collect();
    entries.iter().any(|p| {
        std::fs::read_to_string(p).is_ok_and(|s| krate_build::plugins::describes_go_plugin(&s))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_identifiers() {
        for (spec, name, ident) in [
            ("@scope/my-plugin@^1.2", "@scope/my-plugin", "myPlugin"),
            ("krate_plugin.rss", "krate_plugin.rss", "kratePluginRss"),
            ("Seo@latest", "Seo", "seo"),
            ("3d", "3d", "plugin"),
        ] {
            assert_eq!(package_name(spec), name);
            assert_eq!(identifier(name), ident);
        }
        assert!(snippet("@a/b-c").starts_with("import { bC } from '@a/b-c';\n"));
    }

    #[test]
    fn go_plugins_are_recognised() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins");
        assert!(is_go_plugin(&repo.join("krate-plugin-demo-go")));
        assert!(!is_go_plugin(&repo.join("krate-plugin-demo")));
        let t = tempfile::tempdir().unwrap();
        let put = |f: &str, text: &str| std::fs::write(t.path().join(f), text).unwrap();
        put("package.json", r#"{"exports":{".":{"import":"./p.mjs"}}}"#);
        put("p.mjs", "export const p = () => ({ runtime : 'node' });");
        assert!(!is_go_plugin(t.path()));
        put(
            "p.mjs",
            "export const p = () => defineGoPlugin({ name: 'x' });",
        );
        assert!(is_go_plugin(t.path()));
    }
}
