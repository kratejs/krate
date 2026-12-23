//! API routes written in Rust: `src/api/*.rs` compiled with the user's cargo
//! into a host that the server runs beside itself (`krate_serve::apihost`).
//!
//! - [`plan`] finds the routes and checks them; it is quick, so `krate dev`
//!   knows the routes before anything is compiled.
//! - [`compile`] writes `.krate/rust-api/krate` (the handler crate) and
//!   `.krate/rust-api/host` (a package whose modules are the route files, by
//!   `#[path]`), runs cargo and copies the executable to
//!   `.krate/rust-api/<profile>/host-<hash>` with a `routes.json`.
//!
//! Cargo runs every time: only it knows about `include_str!`, `env!` and
//! path dependencies. Its target directory is `.krate/cache/rust-api`.

pub mod scan;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use krate_diag::Diagnostic;
use serde::{Deserialize, Serialize};

use scan::{Route, Tree};

use crate::cargo::modules::{Generated, write_modules};
use crate::cargo::{self, Host, Lines, Package, Project, slashed};
pub use crate::cargo::{CompileError, STARTER};
use crate::toolrun::{self, RunError};

const HOST: &str = "krate-api-host";
const WHAT: &str = "Rust API routes";
/// The first stable release with edition 2024.
const MIN_RUST: (u32, u32) = (1, 85);

/// The version of cargo, or what is wrong with it.
pub fn cargo_version(root: &Path) -> Result<String, String> {
    cargo::version(root, MIN_RUST, WHAT)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// `krate dev`: compiles fast.
    Dev,
    /// `krate build`.
    Release,
}

impl Profile {
    fn dir(self) -> &'static str {
        match self {
            Profile::Dev => "dev",
            Profile::Release => "release",
        }
    }
}

/// One entry of `routes.json`; its place in the list is the number the host
/// knows it by.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteEntry {
    /// `/api/users/[id]`.
    pub pattern: String,
    /// Empty for `ANY`.
    pub methods: Vec<String>,
    /// The source, relative to the project.
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_duration: Option<u64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Manifest {
    /// The executable, beside this file.
    pub binary: String,
    pub routes: Vec<RouteEntry>,
}

/// `<root>/.krate/rust-api`.
pub fn work_dir(root: &Path) -> PathBuf {
    root.join(".krate").join("rust-api")
}

/// Where a profile's `routes.json` and executable are.
pub fn output_dir(root: &Path, profile: Profile) -> PathBuf {
    work_dir(root).join(profile.dir())
}

pub fn manifest_path(root: &Path, profile: Profile) -> PathBuf {
    output_dir(root, profile).join("routes.json")
}

pub fn api_dir(root: &Path) -> PathBuf {
    root.join("src").join("api")
}

pub fn load_manifest(root: &Path, profile: Profile) -> Option<Manifest> {
    serde_json::from_slice(&std::fs::read(manifest_path(root, profile)).ok()?).ok()
}

/// The route files of a project (doctor, the API route list).
pub fn route_files(root: &Path) -> Vec<(String, PathBuf)> {
    Tree::read(&api_dir(root)).route_files()
}

/// Whether an edit of this file may change the host.
pub fn is_source(root: &Path, p: &Path) -> bool {
    let api = api_dir(root);
    p.extension().is_some_and(|e| e == "rs")
        // A folder that was moved or removed, which may be all an event says.
        || (p.starts_with(&api) && (p.is_dir() || !p.exists()))
        || [root, &api].iter().any(|d| {
            p.parent() == Some(d)
                && p.file_name()
                    .is_some_and(|n| n == "Cargo.toml" || n == "Cargo.lock")
        })
}

/// The routes of a project, checked.
#[derive(Debug)]
pub struct Plan {
    root: PathBuf,
    tree: Tree,
    pub routes: Vec<Route>,
    has_init: bool,
}

/// Reads `src/api`. None without `.rs` routes. `others` are the routes other
/// languages serve: pattern (`[id]` or Go's `{id}`) and file.
pub fn plan(root: &Path, others: &[(String, PathBuf)]) -> Result<Option<Plan>, Vec<Diagnostic>> {
    let tree = Tree::read(&api_dir(root));
    let files = tree.route_files();
    if files.is_empty() {
        return Ok(None);
    }
    let mut errors = Vec::new();
    let mut routes: Vec<Route> = Vec::new();
    let mut taken: BTreeMap<String, &Path> = BTreeMap::new();
    for (pattern, file) in others {
        taken.insert(scan::shape(pattern), file);
    }
    for (pattern, file) in &files {
        let rel = |p: &Path| slashed(p.strip_prefix(root).unwrap_or(p));
        if let Some(first) = taken.insert(scan::shape(pattern), file) {
            errors.push(
                Diagnostic::error(format!(
                    "{} and {} both serve {pattern}",
                    rel(first),
                    rel(file)
                ))
                .with_span(file.to_string_lossy(), 1, 1)
                .with_hint("one file serves a route, with a function for each method: remove or rename one of them"),
            );
            continue;
        }
        let route = std::fs::read_to_string(file)
            .map_err(|e| Diagnostic::error(format!("reading {}: {e}", rel(file))))
            .and_then(|src| scan::route(pattern.clone(), file, &src));
        match route {
            Ok(r) => routes.push(r),
            Err(e) => errors.push(e),
        }
    }
    let mut has_init = false;
    if let Some((_, state)) = tree.files.iter().find(|(s, _)| s == "_state")
        && let Ok(src) = std::fs::read_to_string(state)
        && let Some(f) = scan::top_level(&src)
            .functions
            .iter()
            .find(|f| f.name == "init")
    {
        has_init = f.public && f.is_async && !f.has_args;
        if !has_init {
            errors.push(Diagnostic::new(
                state.to_string_lossy(),
                f.line,
                f.col,
                "init in src/api/_state.rs has another form",
                "write `pub async fn init() -> krate::Result<State>`",
                src.lines().nth(f.line as usize - 1).unwrap_or(""),
            ));
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    routes.sort_by(|a, b| a.pattern.cmp(&b.pattern));
    Ok(Some(Plan {
        root: root.to_path_buf(),
        tree,
        routes,
        has_init,
    }))
}

impl Plan {
    pub fn entries(&self) -> Vec<RouteEntry> {
        self.routes
            .iter()
            .map(|r| RouteEntry {
                pattern: r.pattern.clone(),
                methods: r
                    .handlers
                    .iter()
                    .map(|h| method(&h.name).to_owned())
                    .collect(),
                file: slashed(r.file.strip_prefix(&self.root).unwrap_or(&r.file)),
                max_duration: r.max_duration,
            })
            .collect()
    }
}

/// Removes what a build left when the project has no Rust routes any more.
pub fn remove_output(root: &Path, profile: Profile) {
    // First: Windows keeps the executable of a host that still runs.
    let _ = std::fs::remove_file(manifest_path(root, profile));
    let _ = std::fs::remove_dir_all(output_dir(root, profile));
}

fn method(handler: &str) -> &str {
    if handler == "ANY" { "" } else { handler }
}

fn package(root: &Path) -> Package {
    Package::new(root, work_dir(root).join("host"), HOST, "rust-api", WHAT)
}

/// Writes the handler crate and the host package.
fn generate(plan: &Plan, project: &Project, package: &Package) -> Result<Lines, Diagnostic> {
    let io = |e: std::io::Error| Diagnostic::error(format!("writing the Rust API host: {e}"));
    let src = package.dir.join("src");
    let mut out = Generated::default();
    let modules = write_modules(&plan.tree, &src, "crate", false, &mut out).map_err(io)?;
    let mut lib = String::from(
        "// Written by krate from src/api. Do not edit.\n#![allow(non_snake_case)]\n\nuse krate::__private as host;\n\n",
    );
    lib.push_str(&modules);
    let mut lines = Lines::new();
    let lib_path = src.join("lib.rs");
    lib.push_str("\npub static ROUTES: &[host::Route] = &[\n");
    for r in &plan.routes {
        let _ = writeln!(
            lib,
            "    // {}\n    &[",
            r.pattern.replace(['\r', '\n'], " ")
        );
        let module = &out.modules[&r.file];
        for h in &r.handlers {
            let call = match (h.is_async, h.has_args) {
                (true, true) => "async1",
                (true, false) => "async0",
                (false, true) => "sync1",
                (false, false) => "sync0",
            };
            let _ = writeln!(
                lib,
                "        ({:?}, |r, w| host::{call}({module}::{}, r, w)),",
                method(&h.name),
                h.name
            );
            lines.insert(
                (lib_path.clone(), lib.lines().count() as i64),
                (r.file.clone(), h.line, h.col),
            );
        }
        lib.push_str("    ],\n");
    }
    lib.push_str("];\n\npub static INIT: Option<host::Init> = ");
    lib.push_str(if plan.has_init {
        "Some(|| Box::pin(host::init(crate::_state::init)));\n"
    } else {
        "None;\n"
    });
    out.files.insert(lib_path, lib);
    out.files.insert(
        src.join("main.rs"),
        "// Written by krate. Do not edit.\nfn main() -> std::process::ExitCode {\n    krate::__private::serve(krate_api::ROUTES, krate_api::INIT)\n}\n".into(),
    );
    let toml = project.host_manifest(&Host {
        name: &package.name,
        lib: "krate_api",
        roots: None,
        krate: "../krate",
        features: &["api"],
        sources: "src/api/*.rs",
        release: "",
    });
    let toml = toml.map_err(Diagnostic::error)?;
    package.write(&out.files, &toml, project).map_err(io)?;
    Ok(lines)
}

/// A compiled host.
#[derive(Debug)]
pub struct Built {
    pub routes: usize,
    pub binary: PathBuf,
    /// False when cargo had nothing to do.
    pub compiled: bool,
    /// Every file of the project and its path dependencies that was compiled
    /// or included.
    pub inputs: BTreeSet<PathBuf>,
    pub warnings: Vec<Diagnostic>,
}

/// Whether the next compile starts from nothing (a minute, not a second).
/// Each profile compiles the crates for itself.
pub fn is_first_build(root: &Path, profile: Profile) -> bool {
    package(root).is_first_build(profile == Profile::Release, None)
}

/// Compiles the plan's host for `profile` and writes its `routes.json`.
pub fn compile(
    plan: &Plan,
    profile: Profile,
    cancel: Option<&AtomicBool>,
) -> Result<Built, CompileError> {
    let root = &plan.root;
    if let Err(e) = cargo_version(root) {
        return Err(
            Diagnostic::error(format!("the routes in src/api/*.rs need cargo: {e}"))
                .with_span(plan.routes[0].file.to_string_lossy(), 1, 1)
                .with_hint("install Rust from https://rustup.rs")
                .into(),
        );
    }
    let project = Project::find(root, &api_dir(root)).map_err(Diagnostic::error)?;
    let package = package(root);
    let lines = generate(plan, &project, &package)?;
    let cmd = package.command(profile == Profile::Release, None);
    let limit = toolrun::timeout("KRATE_RUST_API_TIMEOUT", Duration::from_secs(1800));
    let out = match toolrun::run(cmd, "cargo build", limit, cancel) {
        Ok(o) => o,
        Err(RunError::Cancelled) => return Err(CompileError::Cancelled),
        Err(RunError::Failed(m)) => return Err(Diagnostic::error(m).into()),
    };
    let (exe, report) = package
        .finish(out.ok, &out.stdout, &out.stderr, &lines)
        .map_err(CompileError::Failed)?;
    let io = |e: std::io::Error| Diagnostic::error(format!("writing the Rust API host: {e}"));
    let binary = cargo::install(&exe, &output_dir(root, profile)).map_err(io)?;
    let manifest = Manifest {
        binary: binary
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        routes: plan.entries(),
    };
    let text = serde_json::to_string_pretty(&manifest).unwrap_or_default();
    let path = manifest_path(root, profile);
    let next = path.with_extension("json.next");
    std::fs::write(&next, text)
        .and_then(|()| std::fs::rename(&next, &path))
        .map_err(io)?;
    cargo::remove_old_hosts(&output_dir(root, profile), &binary);
    Ok(Built {
        routes: manifest.routes.len(),
        binary,
        compiled: !report.fresh,
        inputs: cargo::inputs(&exe),
        warnings: report.warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let root = krate_diag::paths::canonicalize(t.path()).unwrap();
        for (rel, text) in files {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        (t, root)
    }

    const GET: &str = "pub async fn GET() -> &'static str { \"\" }\n";

    #[test]
    fn routes_follow_the_files() {
        let (_t, root) = project(&[
            ("src/api/index.rs", GET),
            ("src/api/users/index.rs", GET),
            (
                "src/api/users/[id].rs",
                "pub const MAX_DURATION: u64 = 9;\npub fn PUT(r: krate::Request) {}\npub fn ANY() {}\n",
            ),
            ("src/api/files/[...path].rs", GET),
            ("src/api/_db.rs", "pub fn GET() {}"),
            ("src/api/_lib/x.rs", ""),
            ("src/api/hello.ts", ""),
        ]);
        let p = plan(
            &root,
            &[("/api/hello".into(), root.join("src/api/hello.ts"))],
        )
        .unwrap()
        .unwrap();
        let got: Vec<_> = p
            .entries()
            .into_iter()
            .map(|e| (e.pattern, e.methods.join(","), e.max_duration))
            .collect();
        assert_eq!(
            got,
            [
                ("/api".to_owned(), "GET".to_owned(), None),
                ("/api/files/[...path]".into(), "GET".into(), None),
                ("/api/users".into(), "GET".into(), None),
                ("/api/users/[id]".into(), "PUT,".into(), Some(9)),
            ]
        );
        assert_eq!(p.entries()[3].file, "src/api/users/[id].rs");
        let (_t, root) = project(&[("src/api/_db.rs", GET), ("src/api/a.ts", "")]);
        assert!(plan(&root, &[]).unwrap().is_none());
    }

    #[test]
    fn two_files_for_one_route_are_an_error() {
        let (_t, root) = project(&[
            ("src/api/users.rs", GET),
            ("src/api/users/index.rs", GET),
            ("src/api/posts/[id].rs", GET),
            ("src/api/tags/[a].rs", GET),
        ]);
        let api = root.join("src/api");
        let others = [
            ("/api/posts/[slug]".to_owned(), api.join("posts/[slug].ts")),
            ("/api/tags/{b}".to_owned(), api.join("tags/[b].go")),
        ];
        let e = plan(&root, &others).unwrap_err();
        let messages: Vec<_> = e.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "src/api/posts/[slug].ts and src/api/posts/[id].rs both serve /api/posts/[id]",
                "src/api/tags/[b].go and src/api/tags/[a].rs both serve /api/tags/[a]",
                "src/api/users.rs and src/api/users/index.rs both serve /api/users",
            ]
        );
    }

    #[test]
    fn state_needs_an_async_init() {
        let (_t, root) = project(&[
            ("src/api/a.rs", GET),
            (
                "src/api/_state.rs",
                "pub struct S;\npub fn init() -> S { S }\n",
            ),
        ]);
        let e = plan(&root, &[]).unwrap_err();
        assert_eq!((e[0].line, e[0].col), (2, 8));
        assert!(e[0].hint.contains("pub async fn init()"));
    }

    #[test]
    fn modules_mirror_the_folders() {
        let (_t, root) = project(&[
            ("src/api/type.rs", GET),
            ("src/api/my-route.rs", GET),
            ("src/api/_db.rs", ""),
            ("src/api/_lib/one.rs", ""),
            ("src/api/_own/mod.rs", ""),
            ("src/api/_own/part.rs", ""),
            ("src/api/match/[id]/_h.rs", ""),
            ("src/api/match/[id]/index.rs", GET),
        ]);
        let p = plan(&root, &[]).unwrap().unwrap();
        let lines = generate(&p, &Project::default(), &package(&root)).unwrap();
        let src = work_dir(&root).join("host/src");
        let read = |f: &str| std::fs::read_to_string(src.join(f)).unwrap();
        let lib = read("lib.rs");
        for want in [
            "#[path = \"../../../../src/api/_db.rs\"]\npub mod _db;",
            "pub mod _lib;",
            "#[path = \"../../../../src/api/_own/mod.rs\"]\npub mod _own;",
            "pub mod r#match;",
            "pub mod route_type;",
            "(\"GET\", |r, w| host::async0(crate::route_my_route::GET, r, w)),",
            "host::async0(crate::r#match::id::route_index::GET, r, w)",
            "INIT: Option<host::Init> = None;",
        ] {
            assert!(lib.contains(want), "missing {want}:\n{lib}");
        }
        assert!(read("_lib/mod.rs").contains("src/api/_lib/one.rs\"]\npub mod one;"));
        assert!(
            read("match/id/mod.rs")
                .contains("#[path = \"../../../../../../src/api/match/[id]/_h.rs\"]\npub mod _h;")
        );
        // Each handler's line leads back to its file.
        for ((file, n), (user, line, _)) in &lines {
            let text = std::fs::read_to_string(file).unwrap();
            assert!(text.lines().nth(*n as usize - 1).unwrap().contains("::GET"));
            assert!(user.starts_with(root.join("src/api")));
            assert_eq!(*line, 1);
        }
        // A removed route leaves nothing behind.
        std::fs::remove_dir_all(root.join("src/api/match")).unwrap();
        let p = plan(&root, &[]).unwrap().unwrap();
        generate(&p, &Project::default(), &package(&root)).unwrap();
        assert!(!src.join("match/mod.rs").exists());
    }
}
