//! Rust host code: what connects it to the UI, and the program that serves it.
//!
//! - `source` and `function` read the `.rs` files that the UI imports, with the
//!   modules that their types are in. `types` tells what the page sees of them.
//!   Only that is told here: whether the code is right is for rustc, which
//!   compiles the calls with the types as they are.
//! - The program is a package below `.krate/native/rusthost`. Its modules are
//!   the files below `src`, so `crate::lib::tasks` is `src/lib/tasks.rs`. API
//!   routes are a program of their own ([`krate_build::rustapi`]).

mod function;
mod serde;
mod source;
mod types;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, PoisonError};

use krate_build::cargo::modules::{Generated, write_modules};
use krate_build::cargo::{self, Host, Lines, Package};
use krate_build::rustapi::scan::Tree;
use krate_diag::Diagnostic;
use krate_native_proto::ids::sdk_ids;

use self::function::{Export, Reader};
use self::source::Sources;
use crate::app::Target;
use crate::go::{Module, Purpose};
use crate::host::compiled::{Asked, Evaluated, bake};
use crate::host::{CLIENT, CompiledImport, HostCode, Kind, module_id, specifier};
use crate::project::{Project, relative};
use crate::step::{self, Step};

/// A name that the page cannot use.
const NAMES: &str = "KR7260";
/// A function that cannot be called.
const SIGNATURE: &str = "KR7261";
/// A type that cannot be told.
const UNKNOWN: &str = "KR7262";
const COMPILE: &str = "KR7263";
const NEED_RUST: &str = "KR7264";
/// Files that are no modules of the program.
const LAYOUT: &str = "KR7265";

const PROGRAM: &str = "krate-rust-host";
const WHAT: &str = "Rust host code";
/// Before the results of build functions.
const BAKED: &str = "\u{1}krate-baked ";
/// What the wire format of the program needs.
pub const MIN_RUST: (u32, u32) = (1, 88);
/// A project may set each of these in its own Cargo.toml.
const RELEASE: &str = "strip = \"symbols\"\nlto = \"thin\"\ncodegen-units = 1\n";

/// The Rust host code of an app.
#[derive(Debug, Clone)]
pub struct RustHost {
    pub modules: Vec<Module>,
    /// The areas of the SDK it uses.
    pub areas: Vec<String>,
    root: PathBuf,
    package: Package,
    lines: Lines,
    /// The files that the last compilation read.
    inputs: Arc<Mutex<BTreeSet<PathBuf>>>,
    pub verbose: bool,
}

fn io_error(e: &std::io::Error) -> Vec<Diagnostic> {
    vec![Diagnostic::error(format!("writing the Rust host code: {e}")).with_code(COMPILE)]
}

/// The error for something that needs Rust on a machine without it.
pub fn need_rust(why: &str) -> Diagnostic {
    let message = format!("the app has Rust host code: {why}");
    let hint = "install Rust from https://rustup.rs, then open a new terminal so that cargo is on PATH; or remove the .rs imports from the UI";
    Diagnostic::new("Cargo.toml", 1, 1, message, hint, "").with_code(NEED_RUST)
}

/// The version of cargo, or what is wrong with it.
pub fn cargo_version(root: &Path) -> Result<String, String> {
    cargo::version(root, MIN_RUST, WHAT)
}

/// The areas of the SDK that sources name: `sdk::kv::get`, `use krate::sdk::kv`
/// or an id such as `"krate/kv.get"`. Too many only make the shell larger.
fn areas<'t>(texts: impl Iterator<Item = &'t str>) -> Vec<String> {
    let known: BTreeSet<&str> = sdk_ids().iter().map(|i| &*i.area).collect();
    let mut found: BTreeSet<&str> = BTreeSet::new();
    for text in texts.filter(|t| t.contains("krate")) {
        for (at, _) in text.match_indices("krate/") {
            let area = text[at + 6..].split('.').next().unwrap_or_default();
            found.extend(known.get(area));
        }
        let words = |c: char| !(c.is_alphanumeric() || c == '_');
        for part in text.match_indices("sdk").map(|(at, _)| &text[at + 3..]) {
            let Some(rest) = part.trim_start().strip_prefix("::") else {
                continue;
            };
            let rest = rest.trim_start();
            // `sdk::{db, kv}` has several, up to the end of the statement.
            let names = match rest.strip_prefix('{') {
                Some(list) => list.split(';').next().unwrap_or_default(),
                None => rest.split(words).next().unwrap_or_default(),
            };
            found.extend(names.split(words).filter_map(|n| known.get(n)));
            if rest.starts_with('*') {
                found.extend(&known);
            }
        }
    }
    found.into_iter().map(|a| a.to_owned()).collect()
}

/// The files below `src` that are modules of the program: not API routes, and
/// not other packages.
fn tree(root: &Path) -> Tree {
    fn others(tree: &mut Tree, dir: &Path) {
        tree.dirs.retain_mut(|(name, sub)| {
            let dir = dir.join(name);
            others(sub, &dir);
            !dir.join("Cargo.toml").is_file() && !sub.is_empty()
        });
    }
    let src = root.join("src");
    let mut tree = Tree::read(&src);
    others(&mut tree, &src);
    tree.dirs.retain(|(name, _)| name != "api" && name != "bin");
    // The roots of a package that is in the same directory.
    tree.files
        .retain(|(name, _)| name != "main" && name != "lib");
    tree
}

/// Whether a project has files that can be Rust host code.
pub fn has_sources(root: &Path) -> bool {
    !tree(root).is_empty()
}

/// Connects the Rust files that the UI imports: writes the program and the
/// declarations, runs the build functions, and adds the stubs and the values to
/// `code`. Without such files it does nothing and needs no Rust.
pub fn connect(
    project: &Project<'_>,
    code: &mut HostCode,
    out: &Path,
    verbose: bool,
) -> Result<Option<RustHost>, Vec<Diagnostic>> {
    if code.rust.is_empty() {
        return Ok(None);
    }
    let hidden = code.rust.iter().filter(|i| i.namespace).map(|i| {
        let name = i.file.file_name().unwrap_or_default().to_string_lossy();
        let message =
            format!("a namespace import or `export *` of {name} hides the names the UI uses");
        let hint = format!(
            "import the functions and signals by name: import {{ list, COUNT }} from \"./{name}\""
        );
        i.at.error(NAMES, message, &hint)
    });
    let hidden: Vec<Diagnostic> = hidden.collect();
    if !hidden.is_empty() {
        return Err(hidden);
    }
    cargo_version(project.root).map_err(|e| vec![need_rust(&e)])?;
    let dir = out.join("rusthost");
    let mut files = Generated::default();
    let modules = write_modules(
        &tree(project.root),
        &dir.join("src"),
        "crate",
        true,
        &mut files,
    )
    .map_err(|e| io_error(&e))?;
    let sources = Sources::new(project.root, &files.modules);
    let mut reader = Reader::new(&sources);
    let mut made = Made::default();
    let mut imports: BTreeMap<&Path, Vec<&CompiledImport>> = BTreeMap::new();
    for i in &code.rust {
        imports.entry(&i.file).or_default().push(i);
    }
    let client = out.join(CLIENT);
    let mut stubs = Vec::new();
    for (file, uses) in &imports {
        if let Some(stub) = made.module(&mut reader, project.root, file, uses, out, &client) {
            stubs.push(((*file).to_owned(), stub));
        }
    }
    let state = made.state(&sources);
    let mut errors = sources.errors.take();
    errors.append(&mut reader.errors);
    errors.append(&mut made.errors);
    if !errors.is_empty() {
        return Err(errors);
    }
    for (path, text) in &made.types {
        write_new(path, text).map_err(|e| io_error(&e))?;
    }
    code.warnings.append(&mut reader.types.warnings);
    code.overlays.extend(stubs);

    let read = files
        .modules
        .keys()
        .filter_map(|f| std::fs::read_to_string(f).ok());
    let texts: Vec<String> = read.collect();
    let package = Package::new(project.root, dir.clone(), PROGRAM, "rust-host", WHAT);
    let lib = dir.join("src").join("lib.rs");
    let (text, lines) = made.program(&modules, &lib, state);
    files.files.insert(lib, text);
    let main = "// Written by krate. Do not edit.\nfn main() -> std::process::ExitCode {\n    krate::__native::serve(krate_host::EXPORTS, krate_host::INIT)\n}\n";
    files
        .files
        .insert(dir.join("src").join("main.rs"), main.into());
    let own = cargo::Project::find(project.root, project.root);
    let own = own.map_err(|e| vec![Diagnostic::error(e).with_code(COMPILE)])?;
    let manifest = own.host_manifest(&Host {
        name: &package.name,
        lib: "krate_host",
        krate: "../../rust-api/krate",
        features: &["native"],
        sources: "the .rs files that the UI imports",
        release: RELEASE,
    });
    let manifest = manifest.map_err(|e| vec![Diagnostic::error(e).with_code(COMPILE)])?;
    package
        .write(&files.files, &manifest, &own)
        .map_err(|e| io_error(&e))?;
    let host = RustHost {
        modules: made.modules,
        areas: areas(texts.iter().map(String::as_str)),
        root: project.root.to_owned(),
        package,
        lines,
        inputs: Arc::default(),
        verbose,
    };
    let hint = "a build function runs during the build; fix the error or drop `// krate:build` to call it at run time";
    let (table, calls) = bake(project.root, &host.modules, &code.rust, hint, |asked| {
        host.evaluate(asked)
    })?;
    for (id, values) in table.0 {
        code.baked.0.entry(id).or_default().extend(values);
    }
    code.calls.extend(calls);
    Ok(Some(host))
}

/// Writes a text, but not over the same one: editors look at the time of files.
fn write_new(path: &Path, text: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, text)
}

/// What is made of the modules.
#[derive(Default)]
struct Made {
    modules: Vec<Module>,
    /// The functions and signals by their ids.
    exports: BTreeMap<String, Export>,
    /// The declarations by their files.
    types: Vec<(PathBuf, String)>,
    errors: Vec<Diagnostic>,
}

impl Made {
    /// Reads a file that the UI imports. Gives its stub.
    fn module(
        &mut self,
        reader: &mut Reader<'_, '_>,
        root: &Path,
        file: &Path,
        uses: &[&CompiledImport],
        out: &Path,
        client: &Path,
    ) -> Option<String> {
        let rel = relative(root, file);
        let Some(module) = reader.sources.module_of(file) else {
            if reader.sources.errors.borrow().is_empty() {
                let message = format!("{rel} is no host code: it is not a module of the program");
                let hint = "Rust host code is below src, but not in src/api, which has the API routes, in src/bin, or in a folder with a Cargo.toml of its own";
                self.errors.push(uses[0].at.error(LAYOUT, message, hint));
            }
            return None;
        };
        let id = module_id(&rel);
        // What the page has of the module, and for the editor all that it could.
        let mut used: Vec<Export> = Vec::new();
        let mut seen = HashSet::new();
        for (i, name) in uses
            .iter()
            .flat_map(|i| i.names.iter().map(move |n| (i, n)))
        {
            if !seen.insert(name.as_str()) {
                continue;
            }
            match reader.export(&module, name) {
                Ok(e) => used.push(e),
                Err(Some(d)) => self.errors.push(*d),
                Err(None) => {
                    let can = reader.names(&module);
                    let can = if can.is_empty() {
                        "(none)".into()
                    } else {
                        can.join(", ")
                    };
                    let message = format!("{rel} has no public function or signal named {name}");
                    let hint = format!("import a name it has: {can}");
                    self.errors.push(i.at.error(NAMES, message, &hint));
                }
            }
        }
        let quiet = reader.types.warnings.len();
        let mut all: Vec<Export> = Vec::new();
        for name in reader.names(&module) {
            if !seen.contains(name.as_str())
                && let Ok(e) = reader.export(&module, &name)
            {
                all.push(e);
            }
        }
        // Nothing uses them yet.
        reader.types.warnings.truncate(quiet);
        used.sort_by(|a, b| a.name.cmp(&b.name));
        let from = file.parent().unwrap_or(file);
        let stub = stub(&id, &used, &specifier(from, client));
        let full = |kind: Kind| -> Vec<String> {
            let own = used.iter().filter(|e| e.kind == kind);
            own.map(|e| format!("{id}.{}", e.name)).collect()
        };
        let types = out.join("types").join(format!("{id}.rs.d.ts"));
        let types = krate_diag::paths::native(types);
        self.modules.push(Module {
            id: id.clone(),
            import: file.to_owned(),
            stub: PathBuf::new(),
            dts: types.clone(),
            host: used.iter().map(|e| e.name.clone()).collect(),
            funcs: full(Kind::Func),
            streams: full(Kind::Stream),
            signals: full(Kind::Signal),
            build: used
                .iter()
                .filter(|e| e.build)
                .map(|e| e.name.clone())
                .collect(),
        });
        let listed: Vec<&Export> = used.iter().chain(&all).collect();
        self.types.push((types, declarations(reader, listed)));
        for e in used {
            self.exports.insert(format!("{id}.{}", e.name), e);
        }
        Some(stub)
    }

    /// Whether `src/_state.rs` makes the shared state.
    fn state(&mut self, sources: &Sources<'_>) -> bool {
        let Some(module) = sources.module(&vec!["_state".into()]) else {
            return false;
        };
        let init = module.items.iter().find_map(|i| match i {
            syn::Item::Fn(f) if f.sig.ident == "init" => Some(f),
            _ => None,
        });
        let Some(f) = init else { return false };
        let right = source::is_public(&f.vis)
            && f.sig.asyncness.is_some()
            && f.sig.inputs.is_empty()
            && f.sig.generics.params.is_empty();
        if !right {
            let message = "init in src/_state.rs has another form".to_owned();
            let hint = "write `pub async fn init() -> krate::Result<State>`";
            let error = source::at(&module.file, f.sig.ident.span(), SIGNATURE, message, hint);
            self.errors.push(error);
        }
        right
    }

    /// The library of the program: the modules and the table of what the page
    /// can use. Each line of the table leads back to its function.
    fn program(&self, modules: &str, file: &Path, state: bool) -> (String, Lines) {
        let mut out =
            String::from("// Written by krate from the .rs files below src. Do not edit.\n\n");
        out.push_str(modules);
        out.push_str("\n#[rustfmt::skip]\n#[allow(clippy::all)]\npub static EXPORTS: ::krate::__native::Exports = &[\n");
        let mut lines = Lines::new();
        for (id, e) in &self.exports {
            let _ = writeln!(out, "    ({id:?}, {}),", glue(e));
            let line = i64::try_from(out.lines().count()).unwrap_or(0);
            lines.insert((file.to_owned(), line), e.at.clone());
        }
        out.push_str("];\n\npub static INIT: ::core::option::Option<::krate::__native::Init> = ");
        out.push_str(if state {
            "::core::option::Option::Some(|| ::std::boxed::Box::pin(::krate::__native::init(crate::_state::init)));\n"
        } else {
            "::core::option::Option::None;\n"
        });
        (out, lines)
    }
}

/// What calls a function. It names no types: rustc takes them from the
/// function, so nothing here can be another type than what was written.
fn glue(e: &Export) -> String {
    const HOST: &str = "::krate::__native";
    if e.kind == Kind::Signal {
        return format!("{HOST}::Export::Signal(|| {}.__values())", e.path);
    }
    let mut read = String::new();
    let mut given: Vec<String> = Vec::new();
    match e.ctx {
        Some(true) => given.push("&c".into()),
        Some(false) => given.push("c".into()),
        None => read.push_str("let _ = c; "),
    }
    for (n, p) in e.params.iter().enumerate() {
        let name = if p.name.is_empty() {
            format!("argument {}", n + 1)
        } else {
            p.name.clone()
        };
        let _ = write!(read, "let a{n} = a.next({name:?})?; ");
        given.push(format!("a{n}"));
    }
    let call = format!("{}({})", e.path, given.join(", "));
    let wait = if e.is_async { ".await" } else { "" };
    let run = match (e.kind, e.is_async) {
        (Kind::Stream, _) => format!(
            "let s = ::krate::__open!({call}{wait})?; ::core::result::Result::Ok({HOST}::values(s, |v| ::krate::__reply!(v)))"
        ),
        (_, true) => format!("::krate::__reply!({call}{wait})"),
        (_, false) => format!("{HOST}::blocking(move || ::krate::__reply!({call})).await"),
    };
    // Generated code is part of the user's `cargo check`, without warnings.
    let taken = if e.params.is_empty() { "a" } else { "mut a" };
    let kind = if e.kind == Kind::Stream {
        "Stream"
    } else {
        "Func"
    };
    format!(
        "{HOST}::Export::{kind}(|c, {taken}| ::std::boxed::Box::pin(async move {{ {read}a.end()?; {run} }}))"
    )
}

/// Words that cannot name something in a module of JavaScript.
const RESERVED: &str = " arguments await break case catch class const continue debugger default delete do else enum eval export extends false finally for function if implements import in instanceof interface let new null package private protected public return static super switch this throw true try typeof var void while with yield ";

fn is_reserved(name: &str) -> bool {
    RESERVED.contains(&format!(" {name} "))
}

/// Exports a value by its name, also when that is a word of the language.
fn exported(name: &str, value: impl Fn(&str) -> String) -> String {
    if is_reserved(name) {
        let own = format!("{name}_");
        format!("{}export {{ {own} as {name} }};\n", value(&own))
    } else {
        format!("export {}", value(name))
    }
}

const LAZY_SIGNAL: &str = "const __krateSig = (name) => {
  let s;
  const get = () => (s ??= __krateSignal(name));
  const f = () => get()();
  f.subscribe = (fn) => get().subscribe(fn);
  return f;
};
";

/// The module that the UI gets in the place of the file.
fn stub(id: &str, exports: &[Export], client: &str) -> String {
    let mut needs = crate::host::Needs::default();
    let mut body = String::new();
    for e in exports {
        let full = serde_json::Value::from(format!("{id}.{}", e.name));
        let arguments: Vec<String> = (0..e.params.len()).map(|n| format!("a{n}")).collect();
        let list = arguments.join(", ");
        let with = if list.is_empty() {
            "(opts)".to_owned()
        } else {
            format!("({list}, opts)")
        };
        let value = match e.kind {
            Kind::Signal => {
                needs.signal = true;
                format!("__krateSig({full})")
            }
            _ if e.build => {
                needs.baked = true;
                format!("(...a) => __krateBaked({full}, a)")
            }
            Kind::Stream => {
                needs.stream = true;
                format!("{with} => __krateStream({full}, [{list}], opts)")
            }
            _ => {
                needs.call = true;
                format!("{with} => __krateCall({full}, [{list}], opts)")
            }
        };
        body += &exported(&e.name, |name| format!("const {name} = {value};\n"));
    }
    let lazy = if needs.signal { LAZY_SIGNAL } else { "" };
    format!(
        "// generated: host stub for {id}\n{}{lazy}{body}",
        needs.import(client)
    )
}

/// The declarations of a module for the editor.
fn declarations(reader: &Reader<'_, '_>, mut exports: Vec<&Export>) -> String {
    exports.sort_by(|a, b| a.name.cmp(&b.name));
    let (mut options, mut signals) = (false, false);
    let mut texts = Vec::new();
    for e in exports {
        let result = e.result.as_deref();
        let line = if e.kind == Kind::Signal {
            signals = true;
            let t = result.unwrap_or("unknown");
            // Until the host has sent the first value.
            exported(&e.name, |name| {
                format!("declare const {name}: ReadonlyHostSignal<{t}, {t} | undefined>;\n")
            })
        } else {
            let mut params = parameters(e);
            if !e.build {
                options = true;
                params.push("opts?: CallOptions".into());
            }
            let of = result.unwrap_or("void");
            let result = match e.kind {
                Kind::Stream => format!("AsyncIterable<{}>", result.unwrap_or("null")),
                _ if e.build => of.to_owned(),
                _ => format!("Promise<{of}>"),
            };
            let params = params.join(", ");
            exported(&e.name, |name| {
                format!("declare function {name}({params}): {result};\n")
            })
        };
        texts.push(types::comment(&e.docs) + &line);
    }
    let (types, texts) = reader.types.finish(&texts);
    let mut names = Vec::new();
    if options {
        names.push("CallOptions");
    }
    if signals {
        names.push("ReadonlyHostSignal");
    }
    let mut out = String::from("// generated: types of the host stub; calls are async\n");
    if !names.is_empty() {
        let _ = writeln!(
            out,
            "import type {{ {} }} from \"@krate/app\";",
            names.join(", ")
        );
    }
    format!("{out}\n{types}{}", texts.concat())
}

/// The parameters in TypeScript. An `Option` at the end may be left out.
fn parameters(e: &Export) -> Vec<String> {
    let mut taken: BTreeSet<String> = BTreeSet::from(["opts".into()]);
    let optional = e.params.iter().rev();
    let optional = optional.take_while(|p| p.ty.ends_with(" | null")).count();
    let first = e.params.len() - optional;
    let each = e.params.iter().enumerate().map(|(n, p)| {
        let mut name = if p.name.is_empty() {
            format!("arg{n}")
        } else {
            p.name.clone()
        };
        while is_reserved(&name) || !taken.insert(name.clone()) {
            name.push('_');
        }
        let mark = if n >= first { "?" } else { "" };
        format!("{name}{mark}: {}", p.ty)
    });
    each.collect()
}

/// The name of a target for rustc.
fn triple(target: &Target) -> String {
    let arch = match &*target.arch {
        "arm64" => "aarch64",
        "amd64" => "x86_64",
        other => other,
    };
    let rest = match &*target.os {
        "darwin" => "apple-darwin",
        "windows" => "pc-windows-msvc",
        _ => "unknown-linux-gnu",
    };
    format!("{arch}-{rest}")
}

impl RustHost {
    /// The functions that the page can call: not those that ran while the app
    /// was built.
    pub fn served(&self) -> Vec<&str> {
        crate::go::served(&self.modules)
    }

    /// Whether a running app has something to call.
    pub fn serves(&self) -> bool {
        let read = |m: &Module| !m.streams.is_empty() || !m.signals.is_empty();
        !self.served().is_empty() || self.modules.iter().any(read)
    }

    pub fn ids(&self, kind: Kind) -> Vec<&str> {
        crate::go::ids(&self.modules, kind)
    }

    /// The files that the last compilation read: those of the project, of its
    /// path dependencies, and what they include.
    pub fn inputs(&self) -> BTreeSet<PathBuf> {
        let inputs = self.inputs.lock();
        inputs.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The text that connects the files, for a digest of what is compiled.
    pub fn glue(&self) -> Option<Vec<u8>> {
        std::fs::read(self.package.dir.join("src").join("lib.rs")).ok()
    }

    /// Whether the standard library for a target is there. Without it the
    /// errors of rustc are about something else.
    fn check_target(&self, triple: &str) -> Result<(), Vec<Diagnostic>> {
        let mut ask = Command::new("rustc");
        ask.args(["--print", "target-libdir", "--target", triple]);
        ask.current_dir(&self.root);
        let out = step::run(&Step::quiet(), &mut ask, None, false);
        let there = out.is_ok_and(|o| {
            let dir = String::from_utf8_lossy(&o.stdout).trim().to_owned();
            o.ok && Path::new(&dir).is_dir()
        });
        if there {
            return Ok(());
        }
        let message = format!(
            "the Rust host code cannot be compiled for {triple}: the target is not installed"
        );
        let hint = format!(
            "run `rustup target add {triple}`; it also needs a linker for that system, so building on the system itself is simpler"
        );
        let error = Diagnostic::new("--target", 1, 1, message, hint, "");
        Err(vec![error.with_code(NEED_RUST)])
    }

    /// Compiles the program. Gives the file that cargo made.
    fn build(&self, target: &Target, purpose: Purpose<'_>) -> Result<PathBuf, Vec<Diagnostic>> {
        let other = *target != Target::default();
        let triple = other.then(|| triple(target));
        if let Some(triple) = &triple {
            self.check_target(triple)?;
        }
        let release = matches!(purpose, Purpose::Release(_));
        let first = self.package.is_first_build(release, triple.as_deref());
        let mut cmd = self.package.command(release, triple.as_deref());
        if purpose == Purpose::Debug {
            cmd.env("CARGO_PROFILE_DEV_DEBUG", "true");
        }
        let step = Step {
            label: &if other {
                format!("Compiling the Rust host ({}/{})", target.os, target.arch)
            } else {
                "Compiling the Rust host".into()
            },
            note: if first {
                "first build can take a few minutes"
            } else {
                ""
            },
            doing: "compiling the Rust host",
            unit: "crates",
            counted: Some(|line| {
                let name = line.trim_start().strip_prefix("Compiling ")?;
                Some(name.split(' ').next().unwrap_or(name))
            }),
            lazy: !first,
        };
        let done = step::run(&step, &mut cmd, None, self.verbose);
        let done = done.map_err(|e| vec![need_rust(&format!("running cargo: {e}"))])?;
        let stdout = String::from_utf8_lossy(&done.stdout);
        let made = self
            .package
            .finish(done.ok, &stdout, &done.text, &self.lines);
        match made {
            Ok((program, _)) => {
                let read = cargo::inputs(&program);
                *self.inputs.lock().unwrap_or_else(PoisonError::into_inner) = read;
                Ok(program)
            }
            Err(mut errors) => {
                for e in &mut errors {
                    self.explain(e, triple.as_deref());
                }
                Err(errors)
            }
        }
    }

    /// Gives an error of the compiler its code, and the words of this side to
    /// what it says of generated code.
    fn explain(&self, e: &mut Diagnostic, triple: Option<&str>) {
        if e.code.is_empty() {
            e.code = COMPILE.into();
        }
        if let Ok(below) = Path::new(&e.file).strip_prefix(&self.root) {
            e.file = below.to_string_lossy().replace('\\', "/");
        }
        let glue = ["Reply<", "`reply`", "`open`", "__values", "Args"];
        if glue.iter().any(|g| e.message.contains(g)) {
            e.hint = format!(
                "a value for the page derives Serialize, and a parameter Deserialize (use krate::prelude::*)\n        {}",
                e.hint
            );
        }
        if let Some(triple) = triple
            && ["linking with", "linker `"]
                .iter()
                .any(|l| e.message.starts_with(l))
        {
            e.hint = format!(
                "a linker for {triple} is needed: set `linker` for it in .cargo/config.toml, or build on that system"
            );
        }
    }

    /// Compiles the program for the page and writes it to `to`.
    pub fn compile(
        &self,
        to: &Path,
        target: &Target,
        purpose: Purpose<'_>,
    ) -> Result<(), Vec<Diagnostic>> {
        let program = self.build(target, purpose)?;
        let write = || {
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir)?;
            }
            // A program that runs cannot be written to, but it can be replaced.
            let next = to.with_extension("next");
            std::fs::copy(&program, &next)?;
            std::fs::rename(&next, to)
        };
        write().map_err(|e| io_error(&e))
    }

    /// Runs the functions of the build in the program itself, so that their
    /// values go through the same conversion as those of a running app.
    fn evaluate(&self, asked: &Asked<'_>) -> Result<Vec<Evaluated>, Vec<Diagnostic>> {
        let program = self.build(&Target::default(), Purpose::Develop)?;
        let mut run = Command::new(&program);
        run.arg("--krate-bake")
            .current_dir(&self.root)
            .env("KRATE_DEV", "1");
        let step = Step {
            label: "Running the build functions",
            doing: "running the build functions",
            lazy: true,
            ..Step::default()
        };
        let error = |text: &str| {
            let message = format!("the build functions in Rust did not run:\n    {text}");
            let hint = "a build function runs in a program of its own; what it prints is above";
            vec![
                Diagnostic::error(message)
                    .with_code(COMPILE)
                    .with_hint(hint),
            ]
        };
        let input = crate::host::compiled::calls(asked);
        let done = step::run(&step, &mut run, Some(input.as_bytes()), self.verbose)
            .map_err(|e| error(&e.to_string()))?;
        let stdout = String::from_utf8_lossy(&done.stdout);
        let baked = stdout.lines().rev().find_map(|l| l.strip_prefix(BAKED));
        let baked = baked.ok_or_else(|| error(&done.text))?;
        serde_json::from_str(baked).map_err(|e| error(&e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_that_sources_name() {
        let of = |text: &str| areas([text].into_iter()).join(" ");
        assert_eq!(of("use krate::sdk::kv;\nkv::get(1)"), "kv");
        assert_eq!(of("use krate::{Result, sdk::{db, kv as store}};"), "db kv");
        assert_eq!(of("krate::sdk::dialog::confirm(a)"), "dialog");
        assert_eq!(of("sdk::call(\"krate/media.policy\", ())"), "media");
        assert_eq!(of("use krate::prelude::*; let db = pool(); db.query()"), "");
    }

    #[test]
    fn the_sdk_of_host_code_has_the_ids_of_the_shell() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../krate-build/src/rustapi/krate/src/native/sdk");
        // For pages and workers only: a permission is nothing that host code
        // needs, it is in no view, and it is no worker.
        let not = ["permission.query", "window.thisView", "worker.emit"];
        let mut missing: BTreeSet<&str> = sdk_ids().iter().map(|i| &*i.id).collect();
        for file in std::fs::read_dir(dir).expect("the sources").flatten() {
            let text = std::fs::read_to_string(file.path()).expect("a text");
            let area = file.path().file_stem().expect("a name").to_owned();
            if area == "mod" || area == "client" {
                continue;
            }
            for id in text.split('"').filter(|t| t.starts_with("krate/")) {
                let known = krate_native_proto::ids::lookup(id);
                let known = known.unwrap_or_else(|| panic!("no operation {id}"));
                assert_eq!(*known.area, *area, "{id}");
                missing.remove(id);
            }
        }
        let not: BTreeSet<String> = not.iter().map(|n| format!("krate/{n}")).collect();
        assert!(missing.iter().copied().eq(&not), "{missing:?}");
    }

    #[test]
    fn targets_as_rustc_names_them() {
        let of = |t| triple(&Target::parse(t).expect("a target"));
        assert_eq!(of("linux/amd64"), "x86_64-unknown-linux-gnu");
        assert_eq!(of("darwin/arm64"), "aarch64-apple-darwin");
        assert_eq!(of("windows/arm64"), "aarch64-pc-windows-msvc");
    }

    #[test]
    fn names_that_are_words_of_the_language() {
        let value = |name: &str| format!("const {name} = 1;\n");
        assert_eq!(exported("add", value), "export const add = 1;\n");
        assert_eq!(
            exported("delete", value),
            "const delete_ = 1;\nexport { delete_ as delete };\n"
        );
    }
}
