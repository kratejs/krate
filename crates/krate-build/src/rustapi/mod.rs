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

mod manifest;
pub mod scan;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use krate_diag::{Diagnostic, Severity};
use serde::{Deserialize, Serialize};

pub use manifest::STARTER;
use scan::{Route, Tree};

use crate::toolrun::{self, RunError};

macro_rules! crate_files {
    ($($name:literal),* $(,)?) => {
        &[$((concat!("src/", $name), include_str!(concat!("krate/src/", $name)))),*]
    };
}

const KRATE_MANIFEST: &str = include_str!("krate/Cargo.toml.in");
const KRATE_FILES: &[(&str, &str)] = crate_files![
    "lib.rs",
    "cookie.rs",
    "error.rs",
    "form.rs",
    "request.rs",
    "response.rs",
    "revalidate.rs",
    "server.rs",
    "state.rs",
    "values.rs",
];
/// Pins the versions of the host's own dependencies for a project without a
/// Cargo.lock, so every machine compiles the same code.
const LOCK: &str = include_str!("host.lock");

const HOST: &str = "krate-api-host";
/// The first stable release with edition 2024.
const MIN_RUST: (u32, u32) = (1, 85);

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

fn slashed(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// Writes a file unless it has that text: cargo compiles what is newer.
fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if std::fs::read(path).is_ok_and(|b| b == text.as_bytes()) {
        return Ok(());
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, text)
}

/// `file` as a path from the directory `from`: absolute when they are on
/// different drives. Both are resolved, so `..` never crosses a link.
fn relative(from: &Path, file: &Path) -> std::io::Result<String> {
    let (from, file) = (
        krate_diag::paths::canonicalize(from)?,
        krate_diag::paths::canonicalize(file)?,
    );
    let shared = from
        .components()
        .zip(file.components())
        .take_while(|(a, b)| a == b)
        .count();
    if shared == 0 {
        return Ok(slashed(&file));
    }
    let mut out = "../".repeat(from.components().count() - shared);
    let rest: PathBuf = file.components().skip(shared).collect();
    out.push_str(&slashed(&rest));
    Ok(out)
}

/// A line of generated code, by file and number, that stands for a place in
/// the user's file.
type Lines = BTreeMap<(PathBuf, i64), (PathBuf, i64, i64)>;

/// A Rust identifier for a file or folder name.
fn identifier(name: &str, taken: &mut BTreeSet<String>) -> String {
    let name = name.trim_matches(['[', ']', '.']);
    let mut id: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if id.is_empty() || id == "_" || id.starts_with(|c: char| c.is_ascii_digit()) {
        id.insert(0, '_');
    }
    if matches!(id.as_str(), "self" | "Self" | "super" | "crate") {
        id.push('_');
    }
    let mut unique = id.clone();
    let mut n = 2;
    while !taken.insert(unique.clone()) {
        unique = format!("{id}_{n}");
        n += 1;
    }
    unique
}

/// Edition 2024's keywords; a module with such a name is written `r#type`.
const KEYWORDS: &str = " abstract as async await become box break const continue do dyn else enum extern false final fn for gen if impl in let loop macro match mod move mut override priv pub ref return static struct trait true try type typeof unsafe unsized use virtual where while yield ";

fn raw(id: &str) -> String {
    if KEYWORDS.contains(&format!(" {id} ")) {
        format!("r#{id}")
    } else {
        id.to_owned()
    }
}

struct Generated {
    files: BTreeMap<PathBuf, String>,
    /// The module of each route file.
    modules: BTreeMap<PathBuf, String>,
}

/// The `mod.rs` of a folder and of those below it. Helpers and folders keep
/// their names (`crate::users::_shared`); route files are `route_<name>`.
fn write_modules(
    tree: &Tree,
    dir: &Path,
    module: &str,
    helpers_only: bool,
    out: &mut Generated,
) -> std::io::Result<String> {
    std::fs::create_dir_all(dir)?;
    let mut text = String::new();
    let mut taken = BTreeSet::new();
    let declare = |text: &mut String, id: &str, file: &Path| -> std::io::Result<()> {
        let path = relative(dir, file)?;
        let _ = writeln!(text, "#[path = {path:?}]\npub mod {};", raw(id));
        Ok(())
    };
    for (stem, file) in &tree.files {
        if helpers_only || stem.starts_with('_') {
            declare(&mut text, &identifier(stem, &mut taken), file)?;
        }
    }
    for (name, sub) in &tree.dirs {
        let id = identifier(name, &mut taken);
        let helper = helpers_only || name.starts_with('_');
        // A helper folder with a mod.rs is an ordinary module.
        if let Some((_, own)) = sub.files.iter().find(|(s, _)| helper && s == "mod") {
            declare(&mut text, &id, own)?;
            continue;
        }
        let sub_dir = dir.join(&id);
        let sub_module = format!("{module}::{}", raw(&id));
        let body = write_modules(sub, &sub_dir, &sub_module, helper, out)?;
        out.files.insert(sub_dir.join("mod.rs"), body);
        let _ = writeln!(text, "pub mod {};", raw(&id));
    }
    for (stem, file) in &tree.files {
        if !(helpers_only || stem.starts_with('_')) {
            let id = identifier(
                &format!("route_{}", stem.trim_matches(['[', ']', '.'])),
                &mut taken,
            );
            declare(&mut text, &id, file)?;
            out.modules.insert(file.clone(), format!("{module}::{id}"));
        }
    }
    Ok(text)
}

/// Writes the handler crate and the host package.
fn generate(plan: &Plan, project: &manifest::Project, name: &str) -> Result<Lines, Diagnostic> {
    let io = |e: std::io::Error| Diagnostic::error(format!("writing the Rust API host: {e}"));
    let work = work_dir(&plan.root);
    for (file, text) in KRATE_FILES {
        write(&work.join("krate").join(file), text).map_err(io)?;
    }
    write(&work.join("krate/Cargo.toml"), KRATE_MANIFEST).map_err(io)?;

    let host = work.join("host");
    let src = host.join("src");
    let mut out = Generated {
        files: BTreeMap::new(),
        modules: BTreeMap::new(),
    };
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
    remove_others(&src, &out.files);
    for (path, text) in &out.files {
        write(path, text).map_err(io)?;
    }
    let toml = project.host_manifest(name).map_err(Diagnostic::error)?;
    write(&host.join("Cargo.toml"), &toml).map_err(io)?;
    seed_lock(&host, project).map_err(io)?;
    Ok(lines)
}

/// Removes generated files of routes that are gone. Empty folders stay.
fn remove_others(dir: &Path, keep: &BTreeMap<PathBuf, String>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            remove_others(&p, keep);
        } else if !keep.contains_key(&p) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// The project's lock file is taken over when it changed; without one the
/// host keeps its own, which starts as the embedded one.
fn seed_lock(host: &Path, project: &manifest::Project) -> std::io::Result<()> {
    let (lock, mark) = (host.join("Cargo.lock"), host.join("Cargo.lock.from"));
    let text = match project.lock() {
        Some(p) => std::fs::read_to_string(p)?,
        None => LOCK.to_owned(),
    };
    let hash = blake3::hash(text.as_bytes()).to_hex().to_string();
    if lock.is_file() && std::fs::read_to_string(&mark).is_ok_and(|m| m == hash) {
        return Ok(());
    }
    std::fs::write(&lock, text)?;
    std::fs::write(&mark, hash)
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

pub enum CompileError {
    Failed(Vec<Diagnostic>),
    /// `cancel` was set: a newer edit compiles instead.
    Cancelled,
}

impl From<Diagnostic> for CompileError {
    fn from(d: Diagnostic) -> Self {
        CompileError::Failed(vec![d])
    }
}

/// `cargo 1.90.0 (...)`: its version line, or what is wrong with it.
pub fn cargo_version(root: &Path) -> Result<String, String> {
    let out = Command::new("cargo")
        .arg("--version")
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|_| "cargo was not found on PATH".to_owned())?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(format!("cargo does not run: {why}"));
    }
    let mut numbers = text
        .split_whitespace()
        .nth(1)
        .unwrap_or("")
        .split('.')
        .map(|n| n.parse::<u32>().unwrap_or(0));
    let found = (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0));
    if found < MIN_RUST {
        return Err(format!(
            "{text} is too old: Rust API routes need {}.{} or newer (rustup update stable)",
            MIN_RUST.0, MIN_RUST.1
        ));
    }
    Ok(text)
}

/// Whether the next compile starts from nothing (a minute, not a second).
/// Each profile compiles the crates for itself.
pub fn is_first_build(root: &Path, profile: Profile) -> bool {
    let dir = match profile {
        Profile::Dev => "debug",
        Profile::Release => "release",
    };
    !target_dir(root).0.join(dir).is_dir()
}

/// The target directory, and whether other projects use it too.
fn target_dir(root: &Path) -> (PathBuf, bool) {
    match std::env::var_os("KRATE_RUST_API_TARGET_DIR").filter(|d| !d.is_empty()) {
        Some(d) => (root.join(d), true),
        None => (
            outside_cache(root).unwrap_or_else(|| root.join(".krate/cache/rust-api")),
            false,
        ),
    }
}

/// Where cargo's output goes for a project with "%" in its path: LLVM's
/// linker takes each one in the name of its output for a random digit, and
/// then finds no such folder. A folder of the user's cache, for this project
/// alone. None for every other project.
pub fn outside_cache(root: &Path) -> Option<PathBuf> {
    if !root.to_string_lossy().contains('%') {
        return None;
    }
    let var = |k: &str| {
        std::env::var_os(k)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let user = if cfg!(windows) {
        var("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Caches"))
    } else {
        var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|h| h.join(".cache")))
    };
    let id = blake3::hash(root.to_string_lossy().as_bytes()).to_hex();
    Some(
        user.unwrap_or_else(std::env::temp_dir)
            .join("krate")
            .join("rust-api")
            .join(&id[..16]),
    )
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
    let project = manifest::Project::find(root, &api_dir(root)).map_err(Diagnostic::error)?;
    let (target, shared) = target_dir(root);
    let name = if shared {
        // Projects that share a target directory must not share a file in it.
        let id = blake3::hash(root.to_string_lossy().as_bytes()).to_hex();
        format!("{HOST}-{}", &id[..8])
    } else {
        HOST.to_owned()
    };
    let lines = generate(plan, &project, &name)?;
    if !shared {
        limit_size(&target);
    }

    let host = work_dir(root).join("host");
    let mut cmd = Command::new("cargo");
    // From the project's root: its rust-toolchain.toml and .cargo/config.toml
    // apply. The flag wins over CARGO_TARGET_DIR.
    cmd.current_dir(root)
        .args([
            "build",
            "--message-format=json",
            "--color=never",
            "--manifest-path",
        ])
        .arg(host.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .args(["--bin", &name]);
    if profile == Profile::Release {
        cmd.arg("--release");
    }
    let limit = toolrun::timeout("KRATE_RUST_API_TIMEOUT", Duration::from_secs(1800));
    let out = match toolrun::run(cmd, "cargo build", limit, cancel) {
        Ok(o) => o,
        Err(RunError::Cancelled) => return Err(CompileError::Cancelled),
        Err(RunError::Failed(m)) => return Err(Diagnostic::error(m).into()),
    };
    let report = Report::read(&out.stdout, &name, root, &host, &lines);
    if !out.ok {
        let mut errors = report.errors;
        if errors.is_empty() {
            errors.push(Diagnostic::error(format!(
                "cargo could not build the Rust API routes:\n{}",
                cargo_errors(&out.stderr)
            )));
        }
        return Err(CompileError::Failed(errors));
    }
    let Some(exe) = report.executable else {
        return Err(Diagnostic::error("cargo named no executable for the Rust API routes").into());
    };
    let io = |e: std::io::Error| Diagnostic::error(format!("writing the Rust API host: {e}"));
    let binary = install(&exe, &output_dir(root, profile)).map_err(io)?;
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
    remove_old_hosts(&output_dir(root, profile), &binary);
    if !shared {
        record_size(&target);
    }
    Ok(Built {
        routes: manifest.routes.len(),
        binary,
        compiled: !report.fresh,
        inputs: inputs(&exe),
        warnings: report.warnings,
    })
}

/// Copies the executable beside its manifest under a name of its content: a
/// host that runs is never written to.
fn install(exe: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let hash = blake3::hash(&std::fs::read(exe)?).to_hex();
    let to = dir.join(format!(
        "host-{}{}",
        &hash[..16],
        std::env::consts::EXE_SUFFIX
    ));
    if !to.is_file() {
        let next = dir.join(format!("next-{}", std::process::id()));
        std::fs::copy(exe, &next)?;
        std::fs::rename(&next, &to)?;
    }
    Ok(to)
}

/// Windows keeps the file of a host that still runs; a later build removes it.
fn remove_old_hosts(dir: &Path, keep: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with("host-") && e.path() != keep {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Files under `dir`, in MiB.
fn size_mb(dir: &Path) -> u64 {
    fn walk(d: &Path) -> u64 {
        std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| match e.metadata() {
                Ok(m) if m.is_dir() => walk(&e.path()),
                Ok(m) => m.len(),
                Err(_) => 0,
            })
            .sum()
    }
    walk(dir) >> 20
}

const SIZE_FILE: &str = "krate-size";

/// Remembers how large the first build made the target directory.
fn record_size(target: &Path) {
    let f = target.join(SIZE_FILE);
    if !f.exists() {
        let _ = std::fs::write(f, size_mb(target).to_string());
    }
}

/// Cargo never removes what older versions of a dependency left. Once the
/// target directory has grown to twice its first size and 512 MiB more, it
/// starts over.
fn limit_size(target: &Path) {
    let first = std::fs::read_to_string(target.join(SIZE_FILE))
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok());
    if let Some(first) = first
        && size_mb(target) > first * 2 + 512
    {
        krate_diag::errln!("  > removing the old cargo output of the Rust API routes");
        let _ = std::fs::remove_dir_all(target);
    }
}

/// The files of cargo's dep-info beside the executable.
fn inputs(exe: &Path) -> BTreeSet<PathBuf> {
    let text = std::fs::read_to_string(exe.with_extension("d")).unwrap_or_default();
    let list = text.lines().next().unwrap_or("");
    let list = list.split_once(": ").map_or("", |x| x.1);
    let mut out = BTreeSet::new();
    let mut cur = String::new();
    let mut c = list.chars().peekable();
    while let Some(x) = c.next() {
        match x {
            '\\' if c.peek() == Some(&' ') => {
                cur.push(' ');
                c.next();
            }
            ' ' => {
                out.insert(clean(Path::new(&std::mem::take(&mut cur))));
            }
            x => cur.push(x),
        }
    }
    out.insert(clean(Path::new(&cur)));
    out.retain(|p| p.is_absolute() && !p.components().any(|c| c.as_os_str() == ".krate"));
    out
}

/// Resolves `.` and `..` by name.
fn clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// Cargo's own complaint (a crate that does not exist, no network) without
/// its progress lines.
fn cargo_errors(stderr: &str) -> String {
    let from = stderr.find("error").unwrap_or(0);
    let lines: Vec<&str> = stderr[from..].lines().take(40).collect();
    lines.join("\n").trim().to_owned()
}

#[derive(Deserialize)]
struct Line {
    reason: String,
    target: Option<TargetName>,
    executable: Option<PathBuf>,
    #[serde(default)]
    fresh: bool,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct TargetName {
    name: String,
}

#[derive(Deserialize)]
struct Message {
    message: String,
    level: String,
    #[serde(default)]
    spans: Vec<Span>,
    #[serde(default)]
    children: Vec<Message>,
}

#[derive(Clone, Deserialize)]
struct Span {
    file_name: String,
    line_start: i64,
    column_start: i64,
    is_primary: bool,
    label: Option<String>,
    #[serde(default)]
    text: Vec<SpanText>,
    expansion: Option<Box<Expansion>>,
}

#[derive(Clone, Deserialize)]
struct SpanText {
    text: String,
}

#[derive(Clone, Deserialize)]
struct Expansion {
    span: Span,
}

/// Cargo's messages, with rustc's as diagnostics at the user's files.
#[derive(Default)]
struct Report {
    executable: Option<PathBuf>,
    fresh: bool,
    errors: Vec<Diagnostic>,
    warnings: Vec<Diagnostic>,
}

impl Report {
    fn read(stdout: &str, name: &str, root: &Path, host: &Path, lines: &Lines) -> Report {
        let mut out = Report {
            fresh: true,
            ..Report::default()
        };
        let mut seen = BTreeSet::new();
        for l in stdout.lines().filter(|l| l.starts_with('{')) {
            let Ok(l) = serde_json::from_str::<Line>(l) else {
                continue;
            };
            match (l.reason.as_str(), l.message) {
                ("compiler-artifact", _) => {
                    out.fresh &= l.fresh;
                    if l.executable.is_some() && l.target.is_some_and(|t| t.name == name) {
                        out.executable = l.executable;
                    }
                }
                ("compiler-message", Some(m)) => {
                    let error = m.level.starts_with("error");
                    if !error && m.level != "warning" {
                        continue;
                    }
                    let Some(d) = diagnostic(&m, root, host, lines) else {
                        continue;
                    };
                    if !seen.insert((d.file.clone(), d.line, d.col, d.message.clone())) {
                        continue;
                    }
                    if error {
                        out.errors.push(d);
                    } else if !d.file.is_empty() {
                        out.warnings.push(d.with_severity(Severity::Warning));
                    }
                }
                _ => {}
            }
        }
        out
    }
}

/// None for rustc's closing lines ("aborting due to 2 previous errors").
fn diagnostic(m: &Message, root: &Path, host: &Path, lines: &Lines) -> Option<Diagnostic> {
    if m.spans.is_empty()
        && (m.message.starts_with("aborting due")
            || m.message.contains("warning emitted")
            || m.message.contains("warnings emitted"))
    {
        return None;
    }
    let krate_dir = root.join(".krate");
    // The place in a user's file: the span itself, the macro call it came
    // from, or the handler a generated line calls.
    let place = |s: &Span| -> Option<Diagnostic> {
        let mut at = Some(s.clone());
        while let Some(s) = at {
            let file = clean(&host.join(&s.file_name));
            if let Some((f, line, col)) = lines.get(&(file.clone(), s.line_start)) {
                let src = std::fs::read_to_string(f).unwrap_or_default();
                return Some(
                    Diagnostic::default()
                        .with_span(f.to_string_lossy(), *line, *col)
                        .with_source(src.lines().nth(*line as usize - 1).unwrap_or("")),
                );
            }
            if file.starts_with(root) && !file.starts_with(&krate_dir) {
                return Some(
                    Diagnostic::default()
                        .with_span(file.to_string_lossy(), s.line_start, s.column_start)
                        .with_source(s.text.first().map_or("", |t| &t.text)),
                );
            }
            at = s.expansion.map(|e| e.span);
        }
        None
    };
    let primary = m.spans.iter().find(|s| s.is_primary);
    let mut d = primary
        .and_then(place)
        .or_else(|| m.spans.iter().find_map(place))
        .or_else(|| m.children.iter().flat_map(|c| &c.spans).find_map(place))
        .unwrap_or_else(|| match primary {
            // A path dependency outside the project, or a crate's own code.
            Some(s) => Diagnostic::default().with_span(
                clean(&host.join(&s.file_name)).to_string_lossy(),
                s.line_start,
                s.column_start,
            ),
            None => Diagnostic::default(),
        });
    d.message = match primary.and_then(|s| s.label.as_deref()) {
        Some(l) if !m.message.contains(l) => format!("{}: {l}", m.message),
        _ => m.message.clone(),
    };
    let notes: Vec<&str> = m
        .children
        .iter()
        .filter(|c| c.level == "help" || c.level == "note")
        .map(|c| c.message.as_str())
        .filter(|t| !t.starts_with("for more information") && !t.contains("on by default"))
        .take(3)
        .collect();
    d.hint = notes.join("\n        ");
    if m.message.starts_with("linking with") || m.message.starts_with("linker `") {
        // What the linker said, without the command, which fills a screen.
        for l in m.children.iter().flat_map(|c| c.message.lines()) {
            let l = l.trim();
            if !l.is_empty() && !l.starts_with('"') && !l.starts_with("some arguments are omitted")
            {
                d.message.push_str("\n  ");
                d.message.push_str(l);
            }
        }
        d.hint = if m.message.ends_with("not found") {
            "Rust needs a C linker: gcc or clang on Linux, `xcode-select --install` on macOS, the C++ Build Tools of Visual Studio on Windows".into()
        } else {
            String::new()
        };
    }
    // A handler is called from another module, so what it takes and returns
    // is seen there too.
    if let Some(name) = m
        .message
        .strip_prefix("type `")
        .and_then(|r| r.strip_suffix("` is private"))
    {
        d.message.clone_from(&m.message);
        d.hint = format!(
            "a handler's types are public like the handler: write `pub` before `{name}` where it is defined"
        );
    }
    Some(d)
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
        let lines = generate(&p, &manifest::Project::default(), HOST).unwrap();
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
        generate(&p, &manifest::Project::default(), HOST).unwrap();
        assert!(!src.join("match/mod.rs").exists());
    }

    #[test]
    fn compiler_messages_point_at_the_user_file() {
        let (_t, root) = project(&[("src/api/a.rs", GET)]);
        let host = root.join(".krate/rust-api/host");
        let api = root.join("src/api/a.rs");
        let lines = Lines::from([((host.join("src/lib.rs"), 9), (api.clone(), 1, 14))]);
        let message = |file: &str, line: i64, text: &str| {
            serde_json::json!({ "reason": "compiler-message", "message": {
                "message": text, "level": "error", "children": [
                    { "message": "try this", "level": "help" },
                    { "message": "for more information", "level": "help" },
                ],
                "spans": [{ "file_name": file, "line_start": line, "column_start": 3, "is_primary": true, "label": "expected `u32`", "text": [{ "text": "  x" }] }],
            }})
            .to_string()
        };
        let out = [
            "   not json".to_owned(),
            message("src/../../../../src/api/a.rs", 4, "mismatched types"),
            message("src/../../../../src/api/a.rs", 4, "mismatched types"),
            message("src/lib.rs", 9, "a handler cannot return `X`"),
            message("src/lib.rs", 9, "type `Input` is private"),
            r#"{"reason":"compiler-message","message":{"message":"aborting due to 2 previous errors","level":"error"}}"#.into(),
            r#"{"reason":"compiler-artifact","target":{"name":"krate-api-host"},"executable":"/t/krate-api-host","fresh":false}"#.into(),
        ]
        .join("\n");
        let r = Report::read(&out, HOST, &root, &host, &lines);
        assert_eq!(r.errors.len(), 3);
        assert_eq!(r.errors[2].message, "type `Input` is private");
        assert!(r.errors[2].hint.contains("write `pub` before `Input`"));
        assert_eq!(Path::new(&r.errors[0].file), api);
        assert_eq!((r.errors[0].line, r.errors[0].col), (4, 3));
        assert_eq!(r.errors[0].message, "mismatched types: expected `u32`");
        assert_eq!(r.errors[0].hint, "try this");
        assert_eq!((r.errors[1].line, r.errors[1].col), (1, 14));
        assert_eq!(
            r.executable.as_deref(),
            Some(Path::new("/t/krate-api-host"))
        );
        assert!(!r.fresh);
    }

    #[test]
    fn a_percent_sign_moves_the_cargo_output() {
        assert_eq!(outside_cache(Path::new("/p/app")), None);
        let a = outside_cache(Path::new("/p/50% app")).unwrap();
        assert!(a.is_absolute() && !a.starts_with("/p"), "{a:?}");
        assert_ne!(a, outside_cache(Path::new("/p/60% app")).unwrap());
    }

    #[test]
    fn linker_errors_keep_what_the_linker_said() {
        let m = |message: &str, note: &str| {
            let m = serde_json::json!({ "message": message, "level": "error", "children": [{ "message": note, "level": "note" }] });
            let m: Message = serde_json::from_value(m).unwrap();
            diagnostic(&m, Path::new("/p"), Path::new("/p/h"), &Lines::new()).unwrap()
        };
        let d = m(
            "linking with `cc` failed: exit status: 1",
            " \"cc\" \"-m64\" \"x.o\"\n some arguments are omitted. use `--verbose`\n rust-lld: error: undefined symbol: x\n",
        );
        assert_eq!(
            d.message,
            "linking with `cc` failed: exit status: 1\n  rust-lld: error: undefined symbol: x"
        );
        let d = m(
            "linker `cc` not found",
            "No such file or directory (os error 2)",
        );
        assert!(d.hint.contains("C linker"));
    }

    #[test]
    fn dep_info_lists_the_inputs() {
        let (_t, root) = project(&[]);
        let exe = root.join("host.exe");
        let a = root.join("my app/src/api/a.rs");
        let line = format!(
            "{}: {} {}",
            exe.display(),
            a.to_string_lossy().replace(' ', "\\ "),
            root.join(".krate/x/lib.rs").display()
        );
        std::fs::write(root.join("host.d"), line).unwrap();
        assert_eq!(inputs(&exe), BTreeSet::from([a]));
    }

    #[test]
    fn the_target_directory_starts_over_when_it_grew() {
        let (_t, root) = project(&[("t/krate-size", "0"), ("t/lib", "x")]);
        limit_size(&root.join("t"));
        assert!(root.join("t/lib").exists());
        let f = std::fs::File::create(root.join("t/big")).unwrap();
        f.set_len(600 << 20).unwrap();
        limit_size(&root.join("t"));
        assert!(!root.join("t").exists());
    }
}
