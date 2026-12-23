//! The host package's Cargo.toml: Krate's own dependencies and those of the
//! project's Cargo.toml.

use std::path::{Path, PathBuf};

use toml::{Table, Value};

/// The crates the sources can always use.
const BASE: &str = r#"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
tokio = { version = "1", features = ["fs", "io-util", "macros", "sync", "time"] }
"#;

/// Line tables are enough for a panic's file and line; a quarter of the
/// size of full debug info.
const PROFILE: &str = r#"
[dev]
debug = "line-tables-only"
[dev.package."*"]
debug = false
"#;

/// What a host package has of its own.
pub struct Host<'h> {
    pub name: &'h str,
    /// The name of its library, which has the user's modules.
    pub lib: &'h str,
    /// The roots of its library and its program below `src`, when they are not
    /// `lib.rs` and `main.rs`.
    pub roots: Option<[&'h str; 2]>,
    /// The way to the crate `krate`, and the features of it that are used.
    pub krate: &'h str,
    pub features: &'h [&'h str],
    /// The user's files, for the first line.
    pub sources: &'h str,
    /// The release profile before the user's own settings.
    pub release: &'h str,
}

/// The project's Cargo.toml, and the workspace it belongs to.
#[derive(Debug, Default)]
pub struct Project {
    /// The file itself, when there is one.
    pub path: Option<PathBuf>,
    package: Table,
    dir: PathBuf,
    workspace: Option<(PathBuf, Table)>,
}

fn read(path: &Path) -> Result<Option<Table>, String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(None);
    };
    text.parse()
        .map(Some)
        .map_err(|e: toml::de::Error| format!("{}: {e}", path.display()))
}

impl Project {
    /// `src/api/Cargo.toml`, else the project root's.
    pub fn find(root: &Path, api_dir: &Path) -> Result<Project, String> {
        for dir in [api_dir, root] {
            let path = dir.join("Cargo.toml");
            let Some(package) = read(&path)? else {
                continue;
            };
            let mut p = Project {
                path: Some(path),
                dir: dir.to_path_buf(),
                package,
                workspace: None,
            };
            for up in dir.ancestors() {
                if let Some(t) = read(&up.join("Cargo.toml"))?
                    && t.contains_key("workspace")
                {
                    p.workspace = Some((up.to_path_buf(), t));
                    break;
                }
            }
            return Ok(p);
        }
        Ok(Project::default())
    }

    /// The lock file that pins the project's versions.
    pub fn lock(&self) -> Option<PathBuf> {
        self.path.as_ref()?;
        self.workspace
            .iter()
            .map(|(d, _)| d)
            .chain([&self.dir])
            .map(|d| d.join("Cargo.lock"))
            .find(|p| p.is_file())
    }

    /// The host's manifest. Relative paths in it are made absolute: they are
    /// written from another directory.
    pub fn host_manifest(&self, host: &Host<'_>) -> Result<String, String> {
        let base: Table = BASE.parse().expect("the base dependencies");
        let mut deps = self.dependencies(self.package.get("dependencies"))?;
        for (k, v) in base {
            // A project's own choice of version and features stands.
            deps.entry(k).or_insert(v);
        }
        let features = host.features.iter().map(|f| Value::from(*f)).collect();
        let krate = Table::from_iter([
            ("path".to_owned(), Value::from(host.krate)),
            ("default-features".to_owned(), false.into()),
            ("features".to_owned(), Value::Array(features)),
        ]);
        deps.insert("krate".into(), krate.into());
        let inherited = |key: &str| {
            let own = self.package.get("package")?.get(key)?;
            match own.get("workspace") {
                Some(_) => self
                    .workspace
                    .as_ref()?
                    .1
                    .get("workspace")?
                    .get("package")?
                    .get(key)
                    .cloned(),
                None => Some(own.clone()),
            }
        };
        let edition = inherited("edition").unwrap_or_else(|| "2024".into());
        let mut package = Table::new();
        package.insert("name".into(), host.name.into());
        package.insert("version".into(), "0.0.0".into());
        package.insert("edition".into(), edition);
        package.insert("publish".into(), false.into());
        let mut lib = Table::from_iter([
            ("name".to_owned(), Value::from(host.lib)),
            ("doctest".to_owned(), false.into()),
        ]);

        let mut out = Table::new();
        if let Some([root, main]) = host.roots {
            lib.insert("path".into(), format!("src/{root}").into());
            let bin = Table::from_iter([
                ("name".to_owned(), Value::from(host.name)),
                ("path".to_owned(), format!("src/{main}").into()),
            ]);
            out.insert("bin".into(), Value::Array(vec![bin.into()]));
        }
        out.insert("package".into(), package.into());
        out.insert("lib".into(), lib.into());
        out.insert("workspace".into(), Table::new().into());
        out.insert("dependencies".into(), deps.into());
        if let Some(f) = self.package.get("features") {
            out.insert("features".into(), f.clone());
        }
        if let Some(Value::Table(targets)) = self.package.get("target") {
            let mut all = Table::new();
            for (cfg, t) in targets {
                let deps = self.dependencies(t.get("dependencies"))?;
                if !deps.is_empty() {
                    let t = Table::from_iter([("dependencies".to_owned(), Value::from(deps))]);
                    all.insert(cfg.clone(), t.into());
                }
            }
            out.insert("target".into(), all.into());
        }
        // Cargo reads these from the workspace root only.
        let (dir, top) = match &self.workspace {
            Some((d, t)) => (d, t),
            None => (&self.dir, &self.package),
        };
        let mut profile: Table = PROFILE.parse().expect("the profiles");
        if !host.release.is_empty() {
            let release: Table = host.release.parse().expect("the release profile");
            profile.insert("release".into(), release.into());
        }
        if let Some(Value::Table(own)) = top.get("profile") {
            merge(&mut profile, own);
        }
        if host.features.contains(&"native") {
            // A panic is an error of its call, which needs unwinding.
            for (_, p) in profile.iter_mut() {
                p.as_table_mut().map(|p| p.remove("panic"));
            }
        }
        out.insert("profile".into(), profile.into());
        if let Some(Value::Table(patch)) = top.get("patch") {
            let mut patch = patch.clone();
            for (_, crates) in patch.iter_mut() {
                for (_, dep) in crates.as_table_mut().into_iter().flatten() {
                    absolute(dep, dir);
                }
            }
            out.insert("patch".into(), patch.into());
        }
        let text = toml::to_string(&out).map_err(|e| e.to_string())?;
        Ok(format!(
            "# Written by krate for {}. Do not edit.\n{text}",
            host.sources
        ))
    }

    fn dependencies(&self, from: Option<&Value>) -> Result<Table, String> {
        let mut out = Table::new();
        for (name, dep) in from.and_then(Value::as_table).into_iter().flatten() {
            if name == "krate" {
                continue;
            }
            let mut dep = dep.clone();
            if dep.get("workspace").is_some() {
                dep = self.inherit(name, &dep)?;
            } else {
                absolute(&mut dep, &self.dir);
            }
            out.insert(name.clone(), dep);
        }
        Ok(out)
    }

    /// `name.workspace = true`, with what the member adds to it.
    fn inherit(&self, name: &str, member: &Value) -> Result<Value, String> {
        let shared = self.workspace.as_ref().and_then(|(dir, t)| {
            let dep = t.get("workspace")?.get("dependencies")?.get(name)?;
            Some((dir, dep.clone()))
        });
        let Some((dir, dep)) = shared else {
            return Err(format!(
                "{} takes {name} from its workspace, which does not have it",
                self.path.as_deref().unwrap_or(&self.dir).display()
            ));
        };
        let mut out = match dep {
            Value::Table(t) => t,
            version => Table::from_iter([("version".to_owned(), version)]),
        };
        for (k, v) in member.as_table().into_iter().flatten() {
            match (k.as_str(), out.get_mut(k), v) {
                ("workspace", ..) => {}
                ("features", Some(Value::Array(have)), Value::Array(more)) => {
                    have.extend(more.iter().cloned());
                }
                _ => {
                    out.insert(k.clone(), v.clone());
                }
            }
        }
        let mut out = Value::from(out);
        absolute(&mut out, dir);
        Ok(out)
    }
}

/// `path = "../lib"` seen from `dir`.
fn absolute(dep: &mut Value, dir: &Path) {
    if let Some(Value::String(p)) = dep.get_mut("path") {
        *p = dir.join(&*p).to_string_lossy().replace('\\', "/");
    }
}

fn merge(into: &mut Table, from: &Table) {
    for (k, v) in from {
        match (into.get_mut(k), v) {
            (Some(Value::Table(a)), Value::Table(b)) => merge(a, b),
            _ => {
                into.insert(k.clone(), v.clone());
            }
        }
    }
}

/// The Cargo.toml `krate doctor --fix` writes, for rust-analyzer, `cargo
/// add` and `cargo clippy`.
pub const STARTER: &str = r#"# The crates your API routes (src/api/*.rs) use: `cargo add <crate>`.
# rust-analyzer and cargo find the routes through [lib]; Krate writes that
# file when it builds, so run `krate build` or `krate dev` first.
[package]
name = "api-routes"
version = "0.0.0"
edition = "2024"
publish = false

[lib]
path = ".krate/rust-api/host/src/lib.rs"

[dependencies]
krate = { path = ".krate/rust-api/krate" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
tokio = { version = "1", features = ["fs", "io-util", "macros", "sync", "time"] }
"#;

/// The same for the uses of Rust that a project has. Cargo knows one library in
/// a package, so with both the API routes are an example.
pub fn starter(api: bool, native: bool) -> String {
    if !native {
        return STARTER.to_owned();
    }
    let (uses, features, routes) = if api {
        (
            "API routes (src/api/*.rs) and the host code of the app",
            "features = [\"native\"]",
            "\n[[example]]\nname = \"api-routes\"\npath = \".krate/rust-api/host/src/lib.rs\"\ncrate-type = [\"lib\"]\n",
        )
    } else {
        (
            "the host code of the app",
            "default-features = false, features = [\"native\"]",
            "",
        )
    };
    let head = format!(
        "# The crates that {uses} use: `cargo add <crate>`.\n# rust-analyzer and cargo find the sources through [lib]; Krate writes that\n# file when it builds, so run `krate native build` or `krate native dev` first.\n"
    );
    let (_, rest) = STARTER.split_once("[package]").unwrap_or_default();
    let rest = rest
        .replace("\"api-routes\"", "\"host-code\"")
        .replace(
            ".krate/rust-api/host/src/lib.rs\"\n",
            &format!(".krate/native/rusthost/src/krate-host.rs\"\n{routes}"),
        )
        .replace(
            "{ path = \".krate/rust-api/krate\" }",
            &format!("{{ path = \".krate/rust-api/krate\", {features} }}"),
        );
    format!("{head}[package]{rest}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: Host<'_> = Host {
        name: "host",
        lib: "krate_api",
        roots: None,
        krate: "../krate",
        features: &["api"],
        sources: "src/api/*.rs",
        release: "",
    };

    #[test]
    fn a_project_without_a_manifest_gets_the_base() {
        let m: Table = Project::default()
            .host_manifest(&HOST)
            .unwrap()
            .parse()
            .unwrap();
        let deps = m["dependencies"].as_table().unwrap();
        assert_eq!(
            deps.keys().collect::<Vec<_>>(),
            ["krate", "serde", "serde_json", "tokio"]
        );
        assert_eq!(m["package"]["edition"].as_str(), Some("2024"));
        assert!(m["workspace"].as_table().unwrap().is_empty());
        assert_eq!(
            m["profile"]["dev"]["package"]["*"]["debug"].as_bool(),
            Some(false)
        );
        let starter: Table = STARTER.parse().unwrap();
        assert_eq!(
            starter["dependencies"].as_table().unwrap().len(),
            deps.len()
        );
    }

    #[test]
    fn a_starter_for_each_use_of_rust() {
        assert_eq!(starter(true, false), STARTER);
        let read = |api| -> Table { starter(api, true).parse().unwrap() };
        for m in [read(false), read(true)] {
            let lib = m["lib"]["path"].as_str();
            assert_eq!(lib, Some(".krate/native/rusthost/src/krate-host.rs"));
            assert_eq!(m["package"]["name"].as_str(), Some("host-code"));
            let features = &m["dependencies"]["krate"]["features"];
            assert_eq!(features[0].as_str(), Some("native"));
        }
        assert!(!read(false).contains_key("example"));
        let both = read(true);
        let routes = &both["example"][0]["path"];
        assert_eq!(routes.as_str(), Some(".krate/rust-api/host/src/lib.rs"));
    }

    #[test]
    fn a_workspace_member_is_merged() {
        let t = tempfile::tempdir().unwrap();
        let top = krate_diag::paths::canonicalize(t.path()).unwrap();
        let root = top.join("apps/web");
        std::fs::create_dir_all(root.join("src/api")).unwrap();
        std::fs::write(
            top.join("Cargo.toml"),
            "[workspace]\nmembers = [\"apps/*\"]\n[workspace.package]\nedition = \"2021\"\n[workspace.dependencies]\nshared = { path = \"libs/shared\", features = [\"a\"] }\nuuid = \"1\"\n[profile.dev]\nopt-level = 1\n[patch.crates-io]\nfoo = { path = \"libs/foo\" }\n",
        )
        .unwrap();
        std::fs::write(top.join("Cargo.lock"), "").unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"web\"\nedition.workspace = true\n[dependencies]\nkrate = { path = \".krate/rust-api/krate\" }\nshared = { workspace = true, features = [\"b\"] }\nuuid.workspace = true\nlocal = { path = \"../local\" }\ntokio = { version = \"1.40\", features = [\"full\"] }\n[target.'cfg(unix)'.dependencies]\nnix = \"0.30\"\n[features]\nx = []\n",
        )
        .unwrap();
        let p = Project::find(&root, &root.join("src/api")).unwrap();
        assert_eq!(p.lock(), Some(top.join("Cargo.lock")));
        let m: Table = p.host_manifest(&HOST).unwrap().parse().unwrap();
        let slash = |p: PathBuf| p.to_string_lossy().replace('\\', "/");
        let deps = &m["dependencies"];
        assert_eq!(m["package"]["edition"].as_str(), Some("2021"));
        assert_eq!(deps["krate"]["path"].as_str(), Some("../krate"));
        assert_eq!(
            deps["shared"]["path"].as_str().unwrap(),
            slash(top.join("libs/shared"))
        );
        assert_eq!(deps["shared"]["features"].as_array().unwrap().len(), 2);
        assert_eq!(deps["uuid"]["version"].as_str(), Some("1"));
        assert_eq!(
            deps["local"]["path"].as_str().unwrap(),
            slash(root.join("../local"))
        );
        assert_eq!(deps["tokio"]["version"].as_str(), Some("1.40"));
        assert!(m["target"]["cfg(unix)"]["dependencies"]["nix"].is_str());
        assert_eq!(m["profile"]["dev"]["opt-level"].as_integer(), Some(1));
        assert_eq!(
            m["profile"]["dev"]["debug"].as_str(),
            Some("line-tables-only")
        );
        assert_eq!(
            m["patch"]["crates-io"]["foo"]["path"].as_str().unwrap(),
            slash(top.join("libs/foo"))
        );
        std::fs::write(
            root.join("Cargo.toml"),
            "[dependencies]\nnope.workspace = true\n",
        )
        .unwrap();
        let p = Project::find(&root, &root.join("src/api")).unwrap();
        assert!(p.host_manifest(&HOST).unwrap_err().contains("nope"));
    }
}
