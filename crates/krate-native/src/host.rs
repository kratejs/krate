//! TypeScript host code: what the UI calls of it, and the bundles that run it.
//!
//! Host code runs in the native process and the UI calls it as async functions.
//! [`split`] follows the imports of the UI and makes
//!
//! - a stub for each host module the UI imports, and each module of the UI
//!   without the host functions that were in it;
//! - the bundles of host code, which register every function the UI uses;
//! - declarations of the stubs;
//! - the values of the functions that run while the app is built.
//!
//! The id of a function is `<module>.<export>`, or `<module>#<function>` for one
//! that was in the UI. The module is the path below the root without its ending.
//! What only host code imports is in the bundle and has no id.

pub mod bake;
mod bundle;
mod compat;
pub mod compiled;
pub mod coverage;
mod exports;
mod inline;
mod islands;
mod stub;
mod ui;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use krate_bundler::Bundler;
use krate_diag::Diagnostic;
use krate_frontend::Resolver;
use serde::Serialize;

use self::bake::{How, Outcome, Table};
pub(crate) use self::bundle::CHILD_BANNER;
use self::bundle::{Bundles, Script};
use self::exports::Export;
pub use self::exports::Kind;
use self::inline::Split;
pub(crate) use self::stub::Needs;
pub(crate) use self::ui::plain;
pub use self::ui::{CompiledImport, Used};
use self::ui::{Modules, Place, Ui};
use crate::placement::Placement;
use crate::project::{Project, SourceFile, is_compiled};

/// The runtime in the shell.
pub const QUICKJS: &str = "quickjs";
/// The module of the client of host code, in the directory of the output.
pub(crate) const CLIENT: &str = "app.js";
/// Compiled code. While an app is developed it runs on QuickJS.
pub(crate) const SCRIPTC: &str = "scriptc";

const NO_PACKAGE: &str = "KR7200";
const IMPORT_MISSING: &str = "KR7195";
const PLAIN_VALUE: &str = "KR7196";
const NOT_LITERAL: &str = "KR7240";
const NOT_CALLED: &str = "KR7241";
pub(crate) const BUILD_FAILED: &str = "KR7242";
pub(crate) const BUILD_VALUE: &str = "KR7243";
const BUILD_KIND: &str = "KR7244";

const INSTEAD_OF_IO: &str = "build functions run in a bare JavaScript VM during the build: no fetch, timers, file system or locale-dependent methods";

/// A module of host code that was cut out of one of the UI.
pub struct Unit {
    /// The module in the ids of its functions.
    id: String,
    file: SourceFile,
    split: Split,
    /// How the UI uses its build functions.
    uses: Vec<Used>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// A host function that the UI can call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Registration {
    pub id: String,
    pub kind: Kind,
    /// Where it is declared, below the root.
    pub file: String,
    pub line: usize,
    pub module: String,
    pub export: String,
    #[serde(skip_serializing_if = "is_false")]
    pub inline: bool,
    /// The runtime of the process that serves it, or empty for the shell.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub runtime: String,
    /// The module and the name the bundle imports.
    #[serde(skip)]
    pub from: String,
    #[serde(skip)]
    pub local: String,
}

/// A bundle and what it serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// `quickjs`, `node`, `bun`, `deno` or `scriptc`.
    pub runtime: String,
    pub bundle: PathBuf,
    pub map: PathBuf,
    pub registered: Vec<Registration>,
}

impl Group {
    /// The ids whose kind is known. The running host tells the others.
    pub fn ids(&self, kind: Kind) -> Vec<&str> {
        let own = self.registered.iter().filter(|r| r.kind == kind);
        own.map(|r| &*r.id).collect()
    }
}

/// A call whose value stands in the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BakedCall {
    pub file: PathBuf,
    /// The bytes of the call, in the text of the overlay or else the file.
    pub range: std::ops::Range<usize>,
    pub id: String,
    pub key: String,
}

pub struct Options<'o> {
    /// The modules to start from; the pages when it is empty.
    pub entries: Vec<PathBuf>,
    /// `.krate/native` of the project.
    pub out: PathBuf,
    pub bundler: &'o dyn Bundler,
}

/// The host code of an app, apart from its UI.
#[derive(Debug, Default)]
pub struct HostCode {
    /// The texts the UI is built from, in the place of these files.
    pub overlays: BTreeMap<PathBuf, String>,
    /// Every function the UI can call, by its id.
    pub registered: Vec<Registration>,
    pub groups: Vec<Group>,
    pub baked: Table,
    pub calls: Vec<BakedCall>,
    /// The Go files the UI imports.
    pub go: Vec<CompiledImport>,
    /// The Rust files it imports.
    pub rust: Vec<CompiledImport>,
    pub warnings: Vec<Diagnostic>,
}

impl HostCode {
    /// Puts the values of build functions in the place of their calls, so that
    /// the prerendered pages have them, and writes the client of the stubs. The
    /// lines of the texts stay the same.
    pub fn finish(&mut self, project: &Project<'_>, out: &Path) -> Result<(), Vec<Diagnostic>> {
        if self.overlays.is_empty() && self.calls.is_empty() {
            return Ok(());
        }
        let resolver = Resolver::from_config(project.config);
        let from = project.root.join("index.ts");
        let package = resolver.try_resolve(&from.to_string_lossy(), "@krate/app");
        if package.is_none() {
            let message =
                "the UI calls host code, but @krate/app cannot be resolved from this project";
            let hint = "install it next to @krate/core: npm i @krate/app";
            let error = Diagnostic::new("package.json", 1, 1, message, hint, "");
            return Err(vec![error.with_code(NO_PACKAGE)]);
        }
        // From the end, so that the places before stay right.
        self.calls.sort_by_key(|c| std::cmp::Reverse(c.range.start));
        for c in &self.calls {
            let Some(value) = self.baked.get(&c.id, &c.key) else {
                continue;
            };
            if !self.overlays.contains_key(&c.file) {
                let text = std::fs::read_to_string(&c.file).map_err(|e| vec![io_error(&e)])?;
                self.overlays.insert(c.file.clone(), text);
            }
            if let Some(text) = self.overlays.get_mut(&c.file) {
                let lines = text[c.range.clone()].matches('\n').count();
                let new = format!("({value}{})", "\n".repeat(lines));
                text.replace_range(c.range.clone(), &new);
            }
        }
        let write = || {
            std::fs::create_dir_all(out)?;
            std::fs::write(out.join(CLIENT), stub::client(&self.baked))
        };
        write().map_err(|e| vec![io_error(&e)])
    }
}

/// The id of the module at a path below the root.
pub(crate) fn module_id(rel: &str) -> String {
    let name = rel.rfind('/').map_or(0, |n| n + 1);
    match rel[name..].rfind('.') {
        Some(dot) if dot > 0 => rel[..name + dot].to_owned(),
        _ => rel.to_owned(),
    }
}

/// A function that runs while the app is built.
struct Build {
    id: String,
    name: String,
    from: String,
    file: String,
    line: usize,
    /// The arguments of the calls, by their keys.
    calls: BTreeMap<String, Vec<serde_json::Value>>,
}

/// Splits the TypeScript host code of a project from its UI and bundles it.
pub fn split(
    project: &Project<'_>,
    placement: &Placement,
    options: &Options<'_>,
) -> Result<HostCode, Vec<Diagnostic>> {
    let resolver = Resolver::from_config(project.config);
    let mut modules = Modules::new(project.root, &resolver);
    let mut ui = Ui::new(project, placement, &resolver, options.out.join(CLIENT));
    ui.walk(&options.entries, &mut modules);
    let mut found = Collected::default();
    found.errors.append(&mut ui.errors);
    for (path, used) in &ui.hosts {
        let exports = modules.exports(path);
        found.errors.append(&mut modules.errors);
        found.host_module(&ui, placement, path, used, &exports);
    }
    for (path, unit) in &ui.units {
        found.unit(path, unit);
    }
    if !found.errors.is_empty() {
        return Err(found.errors);
    }
    let Collected {
        mut registered,
        builds,
        calls,
        mut stubs,
        types,
        ..
    } = found;
    let baked = run_builds(project, &builds, &ui.units, &resolver)?;
    registered.sort_by(|a, b| a.id.cmp(&b.id));
    stubs.append(&mut ui.overlays);
    let mut out = HostCode {
        overlays: stubs,
        baked,
        calls,
        go: ui.go,
        rust: ui.rust,
        ..HostCode::default()
    };
    let bundles = Bundles {
        project,
        bundler: options.bundler,
        resolver: &resolver,
        units: &ui.units,
    };
    // An app whose host code is all Go or Rust has no bundle.
    let has_host =
        !registered.is_empty() || placement.modules.iter().any(|m| !is_compiled(&m.path));
    if has_host {
        write_bundles(&bundles, registered, options, &mut out)?;
        write_types(&types, &options.out.join("types")).map_err(|e| vec![io_error(&e)])?;
    }
    Ok(out)
}

fn io_error(e: &std::io::Error) -> Diagnostic {
    Diagnostic::error(format!("writing the host code: {e}")).with_code("KR7192")
}

/// The declarations of one stub.
struct Declarations {
    module: PathBuf,
    id: String,
    exports: Vec<Export>,
    baked: BTreeSet<String>,
}

#[derive(Default)]
struct Collected {
    registered: Vec<Registration>,
    builds: Vec<Build>,
    calls: Vec<BakedCall>,
    stubs: BTreeMap<PathBuf, String>,
    types: Vec<Declarations>,
    errors: Vec<Diagnostic>,
}

impl Collected {
    /// Takes what the UI imports of a host module, and makes its stub.
    fn host_module(
        &mut self,
        ui: &Ui<'_>,
        placement: &Placement,
        path: &Path,
        used: &ui::Imported,
        exports: &[Export],
    ) {
        let rel = ui.shown(path);
        let id = module_id(&rel);
        let funcs = placement
            .module(path)
            .map(|m| &m.funcs[..])
            .unwrap_or_default();
        let builds = funcs.iter().filter(|f| f.build);
        let baked: BTreeSet<String> = builds.map(|f| f.name.clone()).collect();
        if let Some(at) = used.all.as_ref().filter(|_| !baked.is_empty()) {
            let message = format!(
                "{id} has build functions, which a namespace import or `export *` hides from the compiler"
            );
            let hint = "import the build functions by name and call them directly";
            self.errors.push(at.error(NOT_CALLED, message, hint));
        }
        for (name, at) in &used.names {
            match exports.iter().find(|e| e.name == *name) {
                None => {
                    let can = exports.iter().filter(|e| e.kind != Kind::Value);
                    let can: Vec<&str> = can.map(|e| &*e.name).collect();
                    let can = if can.is_empty() {
                        "(none)".into()
                    } else {
                        can.join(", ")
                    };
                    let message = format!("{rel} has no export named {name} (host module {id})");
                    let hint = format!(
                        "export {name} from the host module, or import a name it exports: {can}"
                    );
                    self.errors.push(at.error(IMPORT_MISSING, message, &hint));
                }
                Some(e) if e.kind == Kind::Value => {
                    let message = format!(
                        "{name} from host module {id} is a plain value, which the UI cannot read across the host boundary"
                    );
                    let hint = "export a function that returns the value, or create it with hostSignal() from @krate/app/host if it changes";
                    self.errors.push(at.error(PLAIN_VALUE, message, hint));
                }
                Some(_) => {}
            }
        }
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let f = SourceFile {
            path: path.to_owned(),
            rel: rel.clone(),
            text,
        };
        let wanted = |e: &&Export| {
            e.kind != Kind::Value && (used.all.is_some() || used.names.contains_key(&e.name))
        };
        for e in exports.iter().filter(wanted) {
            let name = &e.name;
            let line =
                e.at.map_or(1, |at| crate::placement::line_of(&f.text, at as usize));
            let from = path.to_string_lossy().into_owned();
            let full = format!("{id}.{name}");
            if baked.contains(name) {
                if e.kind == Kind::Func {
                    self.build(full, name, from, &rel, line, path, &used.uses);
                } else {
                    let message = format!(
                        "build function {name} is a {}, which cannot be baked",
                        e.kind.as_str()
                    );
                    let hint = "a build function is a plain function that returns one value";
                    self.errors.push(f.at_line(line, BUILD_KIND, message, hint));
                }
                continue;
            }
            let stuck = e.stuck.iter().map(|p| exports::stuck_error(&f, name, p));
            self.errors.extend(stuck);
            self.registered.push(Registration {
                id: full,
                kind: e.kind,
                file: rel.clone(),
                line,
                module: id.clone(),
                export: name.clone(),
                inline: false,
                runtime: String::new(),
                from,
                local: name.clone(),
            });
        }
        self.stubs.insert(
            path.to_owned(),
            stub::module(&id, exports, &baked, &ui.client_for(path)),
        );
        self.types.push(Declarations {
            module: path.to_owned(),
            id,
            exports: exports.to_vec(),
            baked,
        });
    }

    /// Takes the functions that were in a module of the UI.
    fn unit(&mut self, path: &str, unit: &Unit) {
        let f = &unit.file;
        for m in &unit.split.moved {
            let id = format!("{}#{}", unit.id, m.name);
            if m.build {
                self.build(
                    id,
                    &m.name,
                    path.to_owned(),
                    &f.rel,
                    m.line,
                    &f.path,
                    &unit.uses,
                );
                continue;
            }
            let stuck = m.stuck.iter().map(|p| exports::stuck_error(f, &m.name, p));
            self.errors.extend(stuck);
            self.registered.push(Registration {
                id,
                kind: m.kind,
                file: f.rel.clone(),
                line: m.line,
                module: unit.id.clone(),
                export: m.name.clone(),
                inline: true,
                runtime: String::new(),
                from: path.to_owned(),
                local: m.name.clone(),
            });
        }
    }

    /// Takes a build function and the calls of it in the UI.
    #[allow(clippy::too_many_arguments)]
    fn build(
        &mut self,
        id: String,
        name: &str,
        from: String,
        file: &str,
        line: usize,
        root_of: &Path,
        uses: &[Used],
    ) {
        let mut calls = BTreeMap::new();
        for u in uses.iter().filter(|u| u.what.name == name) {
            match check_call(name, u) {
                Ok(arguments) => {
                    let key = bake::key(arguments);
                    calls.insert(key.clone(), arguments.to_vec());
                    self.calls.push(BakedCall {
                        file: called_in(&u.at, root_of, file),
                        range: u.what.range.clone(),
                        id: id.clone(),
                        key,
                    });
                }
                Err(e) => self.errors.push(*e),
            }
        }
        self.builds.push(Build {
            id,
            name: name.to_owned(),
            from,
            file: file.to_owned(),
            line,
            calls,
        });
    }
}

/// The file of a place, given that `known` is at `rel` below the root.
fn called_in(at: &Place, known: &Path, rel: &str) -> PathBuf {
    let mut root = known.to_owned();
    for _ in rel.split('/') {
        root.pop();
    }
    krate_diag::paths::native(root.join(&at.file))
}

/// The arguments of a call of a build function, which must be literals.
pub(crate) fn check_call<'u>(
    name: &str,
    u: &'u Used,
) -> Result<&'u [serde_json::Value], Box<Diagnostic>> {
    match &u.what.how {
        How::Called(arguments) => Ok(arguments),
        How::Computed(n) => Err(Box::new(u.at.error(
            NOT_LITERAL,
            format!("argument {n} of the call to build function {name} is not a literal"),
            "build functions run once during the build, so every argument must be a literal (string, number, boolean, null, or an array or object of those)",
        ))),
        How::Mentioned => Err(Box::new(u.at.error(
            NOT_CALLED,
            format!("{name} is a build function and must be called directly"),
            &format!("its value is looked up by the literal arguments of each call: write {name}(...) where the value is needed"),
        ))),
    }
}

/// Calls the build functions with every list of arguments the UI has.
fn run_builds(
    project: &Project<'_>,
    builds: &[Build],
    units: &BTreeMap<String, Unit>,
    resolver: &Resolver,
) -> Result<Table, Vec<Diagnostic>> {
    let mut table = Table::default();
    let requests: Vec<(&Build, &String, &Vec<serde_json::Value>)> = builds
        .iter()
        .flat_map(|b| b.calls.iter().map(move |(key, a)| (b, key, a)))
        .collect();
    let Some((first, ..)) = requests.first() else {
        return Ok(table);
    };
    let error = |b: &Build, code, message: String, hint: &str| {
        Diagnostic::new(&b.file, b.line as i64, 1, message, hint, "").with_code(code)
    };
    let calls: Vec<bake::Call<'_>> = requests
        .iter()
        .map(|(b, _, arguments)| bake::Call {
            id: &b.id,
            from: &b.from,
            name: &b.name,
            arguments,
        })
        .collect();
    let modules = units
        .iter()
        .map(|(id, u)| (id.clone(), u.split.host.clone()));
    let aliases = resolver.clone();
    let hook = move |importer: &Path, specifier: &str| {
        aliases.matches_path_alias(specifier)?;
        let path = aliases.try_resolve(&importer.to_string_lossy(), specifier)?;
        Some(PathBuf::from(path))
    };
    let outcomes =
        bake::run(project.root, &calls, &modules.collect(), Arc::new(hook)).map_err(|e| {
            vec![error(
                first,
                BUILD_FAILED,
                format!("cannot run the build functions: {e}"),
                INSTEAD_OF_IO,
            )]
        })?;
    let mut errors = Vec::new();
    for ((b, key, _), outcome) in requests.into_iter().zip(outcomes) {
        let call = format!("{}({})", b.name, &key[1..key.len() - 1]);
        match outcome {
            Outcome::Ok(json) => match bake::refused(&json) {
                None => table.set(&b.id, key, json),
                Some(why) => errors.push(error(
                    b,
                    BUILD_VALUE,
                    format!("the result of build function {call} cannot be baked: {why}"),
                    "return less or plainer data",
                )),
            },
            Outcome::Err(why) => errors.push(error(
                b,
                BUILD_FAILED,
                format!("build function {call} failed: {why}"),
                INSTEAD_OF_IO,
            )),
            Outcome::Bad(why) => errors.push(error(
                b,
                BUILD_VALUE,
                format!("the result of build function {call} cannot be baked: {why}"),
                "return plain data: strings, finite numbers, booleans, null, arrays and plain objects",
            )),
        }
    }
    if errors.is_empty() {
        Ok(table)
    } else {
        Err(errors)
    }
}

/// The record of the bundles that other tools read.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Manifest<'m> {
    version: u32,
    bundle: &'m str,
    source_map: &'m str,
    target: &'m str,
    registered: &'m [Registration],
    externals: BTreeSet<&'m str>,
    groups: Vec<ManifestGroup<'m>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestGroup<'m> {
    runtime: &'m str,
    bundle: String,
    source_map: String,
    ids: Vec<&'m str>,
}

/// Makes a bundle for each runtime that has functions.
fn write_bundles(
    bundles: &Bundles<'_>,
    all: Vec<Registration>,
    options: &Options<'_>,
    out: &mut HostCode,
) -> Result<(), Vec<Diagnostic>> {
    let native = bundles.project.config.native.as_ref();
    let host = native.map(|n| &n.host);
    let default = match host.map(|h| &*h.runtime) {
        None | Some("") => QUICKJS,
        Some(runtime) => runtime,
    };
    let islands: BTreeMap<String, String> = host
        .map(|h| {
            h.islands
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default();
    let mut of_runtime = if islands.is_empty() || all.is_empty() {
        BTreeMap::from([(default.to_owned(), all)])
    } else {
        // Node resolves more than any other runtime does.
        let graph = bundles.make(&all, "node")?.graph;
        let shown = |id: &str| bundles.shown(id);
        let (of_runtime, warnings) =
            islands::assign(bundles.project, all, default, &islands, &graph, shown)?;
        out.warnings.extend(warnings);
        of_runtime
    };
    of_runtime.entry(default.to_owned()).or_default();
    let mut jobs: Vec<(&str, &str, Vec<Registration>)> = Vec::new();
    for (runtime, own) in &of_runtime {
        if runtime == SCRIPTC {
            // A release compiles the second one.
            jobs.push((QUICKJS, QUICKJS, own.clone()));
            jobs.push((SCRIPTC, SCRIPTC, own.clone()));
        } else {
            jobs.push((runtime, runtime, own.clone()));
        }
    }
    let mut errors = Vec::new();
    let mut graph = islands::Graph::new();
    for (name, runtime, own) in jobs {
        match bundles.make(&own, runtime) {
            Ok(script) => {
                if runtime == QUICKJS {
                    errors.extend(bundles.builtin_errors(&script.graph));
                    out.warnings.extend(bundles.missing_apis(&script.graph));
                    graph.clone_from(&script.graph);
                }
                let group = write_group(name, own, &script, &options.out);
                out.groups.push(group.map_err(|e| vec![io_error(&e)])?);
            }
            Err(e) => errors.extend(e),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    // Compiled code has the ids of the bundle that stands in for it.
    let real = out.groups.iter().filter(|g| g.runtime != SCRIPTC);
    let mut registered: Vec<Registration> = real.flat_map(|g| g.registered.clone()).collect();
    registered.sort_by(|a, b| a.id.cmp(&b.id));
    out.registered = registered;
    let name = |p: &Path| {
        p.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    let in_shell = out.groups.iter().any(|g| g.runtime == QUICKJS);
    let externals = graph.values().flatten().filter(|i| !graph.contains_key(*i));
    let manifest = Manifest {
        version: 1,
        bundle: if in_shell { "host.js" } else { "" },
        source_map: if in_shell { "host.js.map" } else { "" },
        target: "es2020",
        registered: &out.registered,
        externals: externals.map(|e| &**e).collect(),
        groups: out
            .groups
            .iter()
            .map(|g| ManifestGroup {
                runtime: &g.runtime,
                bundle: name(&g.bundle),
                source_map: name(&g.map),
                ids: g.registered.iter().map(|r| &*r.id).collect(),
            })
            .collect(),
    };
    let json = serde_json::to_string_pretty(&manifest).unwrap_or_default() + "\n";
    std::fs::write(options.out.join("host/manifest.json"), json).map_err(|e| vec![io_error(&e)])
}

/// Bundles a worker for Node, Bun or Deno into a file with its map next to it.
pub fn bundle_worker(
    project: &Project<'_>,
    bundler: &dyn Bundler,
    module: &Path,
    runtime: &str,
    to: &Path,
) -> Result<(), Vec<Diagnostic>> {
    let resolver = Resolver::from_config(project.config);
    let units = BTreeMap::new();
    let bundles = Bundles {
        project,
        bundler,
        resolver: &resolver,
        units: &units,
    };
    let script = bundles.worker(&module.to_string_lossy(), runtime);
    let script = script.map_err(|mut errors| {
        for e in &mut errors {
            e.message = e.message.replacen("host bundle:", "worker:", 1);
            e.hint = format!("a worker is bundled as one ES module for {runtime}: fix the error, or install the package it imports");
        }
        errors
    })?;
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let write = || {
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let code = format!("{}//# sourceMappingURL={name}.map\n", script.code);
        std::fs::write(to, code)?;
        std::fs::write(to.with_file_name(format!("{name}.map")), &script.map)
    };
    write().map_err(|e| vec![io_error(&e)])
}

fn write_group(
    runtime: &str,
    mut registered: Vec<Registration>,
    script: &Script,
    out: &Path,
) -> std::io::Result<Group> {
    let shell = runtime == QUICKJS;
    let dir = out.join("host");
    let dir = if shell { dir } else { dir.join(runtime) };
    let bundle = dir.join(if shell { "host.js" } else { "host.mjs" });
    let map = dir.join(if shell { "host.js.map" } else { "host.mjs.map" });
    std::fs::create_dir_all(&dir)?;
    let mut code = script.code.clone();
    if !shell {
        code.push_str("//# sourceMappingURL=host.mjs.map\n");
    }
    std::fs::write(&bundle, code)?;
    std::fs::write(&map, &script.map)?;
    if !shell && runtime != SCRIPTC {
        for r in &mut registered {
            r.runtime = runtime.to_owned();
        }
    }
    Ok(Group {
        runtime: runtime.to_owned(),
        bundle,
        map,
        registered,
    })
}

/// Writes the declarations of the stubs, which mirror the tree of the project.
fn write_types(all: &[Declarations], dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    for d in all {
        let file = krate_diag::paths::native(dir.join(format!("{}.d.ts", d.id)));
        let parent = file.parent().unwrap_or(dir);
        std::fs::create_dir_all(parent)?;
        let module = specifier(parent, &d.module);
        std::fs::write(&file, stub::types(&module, &d.exports, &d.baked))?;
    }
    Ok(())
}

/// The specifier of a module as a file in `from` imports it.
pub(crate) fn specifier(from: &Path, to: &Path) -> String {
    let (from, to): (Vec<_>, Vec<_>) = (from.components().collect(), to.components().collect());
    let shared = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let up = from[shared..].iter().map(|_| "..".to_owned());
    let down = to[shared..]
        .iter()
        .map(|c| c.as_os_str().to_string_lossy().into_owned());
    let path = up.chain(down).collect::<Vec<_>>().join("/");
    let endings = [".ts", ".tsx", ".mts"];
    let bare = endings.iter().find_map(|e| path.strip_suffix(e));
    let path = bare.unwrap_or(&path);
    if path.starts_with('.') {
        path.to_owned()
    } else {
        format!("./{path}")
    }
}
