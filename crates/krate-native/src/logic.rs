//! The page scripts of an app as a library, for the native renderer:
//! `app/logic.json` and `app/logic/<library>`, built by the cargo of the
//! developer from the crates that `krate-native-logic` writes and the runtime
//! that this program carries.
//!
//! All of it is in `.krate/native/logic` of the project, with a target
//! directory of its own: cargo mixes up the crates of two workspaces that
//! share one.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

use krate_config::native::NativeConfig;
use krate_diag::Diagnostic;
use krate_native_embed::{Archive, Packer};
use krate_native_logic::plan::{self, Budget, Judged, Keep, Plan, Runs};
use krate_native_logic::project::{self, Runtime, Written};
use serde_json::json;

use crate::app::{Build, Target};
use crate::package::tree::Tree;
use crate::step::{self, Step};

/// What `native.scripts.compile` is when the config says nothing. It becomes
/// `auto` when the native renderer loads compiled scripts.
pub const DEFAULT: &str = "never";
/// The list of the pages, in the app.
pub const MANIFEST: &str = "logic.json";
/// The directory of the library, in the app and beside an installed program.
pub const DIR: &str = "logic";
/// The package and library that `krate-native-logic` writes.
const CRATE: &str = "krate_app_logic";
const FAILED: &str = "KR7310";
const INSTALL: &str =
    "install Rust from https://rustup.rs, or set native.scripts.compile to \"never\"";

const PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/logic-runtime.gz"));

/// The manifests of the packed crates. Every dependency is a path, so a build
/// needs no registry and no network.
const MANIFESTS: &[(&str, &str)] = &[
    (
        "krate-js-rt",
        "[features]\ndom = [\"dep:krate-logic-abi\"]\n\n[dependencies]\nregress = { path = \"../vendor/regress\", default-features = false, features = [\"std\", \"utf16\"] }\nsmallvec = { path = \"../vendor/smallvec\" }\nthin-vec = { path = \"../vendor/thin-vec\" }\nnum-bigint = { path = \"../vendor/num-bigint\" }\nunicode-normalization = { path = \"../vendor/unicode-normalization\" }\nkrate-logic-abi = { path = \"../krate-logic-abi\", optional = true }\n",
    ),
    ("krate-logic-abi", ""),
    (
        "vendor/regress",
        "[features]\nstd = [\"memchr/std\"]\nutf16 = []\n\n[dependencies]\nmemchr = { path = \"../memchr\", default-features = false }\n",
    ),
    (
        "vendor/memchr",
        "[features]\nalloc = []\nstd = [\"alloc\"]\n",
    ),
    ("vendor/smallvec", ""),
    ("vendor/thin-vec", "[features]\ndefault = [\"std\"]\nstd = []\n"),
    (
        "vendor/num-bigint",
        "[features]\ndefault = [\"std\"]\nstd = [\"num-integer/std\", \"num-traits/std\"]\n\n[dependencies]\nnum-integer = { path = \"../num-integer\", default-features = false, features = [\"i128\"] }\nnum-traits = { path = \"../num-traits\", default-features = false, features = [\"i128\"] }\n",
    ),
    (
        "vendor/num-integer",
        "[features]\nstd = [\"num-traits/std\"]\ni128 = []\n\n[dependencies]\nnum-traits = { path = \"../num-traits\", default-features = false }\n",
    ),
    ("vendor/num-traits", "[features]\nstd = []\ni128 = []\n"),
    (
        "vendor/unicode-normalization",
        "[features]\ndefault = [\"std\"]\nstd = []\n\n[dependencies]\ntinyvec = { path = \"../tinyvec\", features = [\"alloc\"] }\n",
    ),
    ("vendor/tinyvec", "[features]\nalloc = []\n"),
];

/// One build of the library of an app.
pub struct Scripts<'a> {
    /// The project.
    pub root: &'a Path,
    pub native: &'a NativeConfig,
    /// The built site.
    pub dist: PathBuf,
    /// The app directory that gets `logic.json` and `logic/`.
    pub app: &'a Path,
    pub target: &'a Target,
    /// Where cargo and rustc are looked for, or `PATH` and `~/.cargo/bin`.
    pub tools: Option<OsString>,
    pub verbose: bool,
}

/// Where the bundler writes the names of the chunks of a project.
pub fn names_dir(root: &Path) -> PathBuf {
    crate::Code::dir_of(root).join("names")
}

/// The triple of the shell of a target.
fn triple(target: &Target) -> &'static str {
    match (&*target.os, &*target.arch) {
        ("darwin", "arm64") => "aarch64-apple-darwin",
        ("darwin", _) => "x86_64-apple-darwin",
        ("windows", "arm64") => "aarch64-pc-windows-msvc",
        ("windows", _) => "x86_64-pc-windows-msvc",
        (_, "arm64") => "aarch64-unknown-linux-gnu",
        _ => "x86_64-unknown-linux-gnu",
    }
}

/// The file name of the library of a target.
fn library(target: &Target) -> String {
    match &*target.os {
        "windows" => format!("{CRATE}.dll"),
        "darwin" => format!("lib{CRATE}.dylib"),
        _ => format!("lib{CRATE}.so"),
    }
}

/// Why there is no library: what was found, and what to do.
struct Missing {
    why: String,
    hint: String,
}

impl Missing {
    fn new(why: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            hint: hint.into(),
        }
    }
}

struct Toolchain {
    cargo: PathBuf,
    path: OsString,
}

impl<'a> Scripts<'a> {
    /// For the app directory `app` of a build of `built`, whose site is in `dist`
    /// of it.
    pub fn of(
        root: &'a Path,
        native: &'a NativeConfig,
        built: &Path,
        app: &'a Path,
        options: &'a Build,
    ) -> Self {
        Self {
            root,
            native,
            dist: built.join("dist"),
            app,
            target: &options.target,
            tools: None,
            verbose: options.verbose,
        }
    }

    /// Builds the library when the config asks for it. Gives what to tell.
    pub fn build(&self) -> Result<Vec<String>, Vec<Diagnostic>> {
        // Of an earlier build of the same directory.
        let _ = std::fs::remove_file(self.app.join(MANIFEST));
        let _ = std::fs::remove_dir_all(self.app.join(DIR));
        let mode = match &*self.native.scripts.compile {
            "" => DEFAULT,
            mode => mode,
        };
        if mode == "never" {
            return Ok(Vec::new());
        }
        let work = crate::Code::dir_of(self.root).join(DIR);
        let failed = |e: io::Error| {
            let message = format!("compiling the page scripts: {e}");
            vec![Diagnostic::error(message).with_code(FAILED)]
        };
        let mut plan = plan::plan(&self.dist, &plan::platform()).map_err(failed)?;
        // KRATE_LOGIC=plain compiles the runtime as the JavaScript it is, to
        // tell a fault of its direct code from any other.
        if std::env::var("KRATE_LOGIC").as_deref() != Ok("plain") {
            plan.read_names(&names_dir(self.root));
        }
        let mut notes = self.budget(&mut plan);
        // Which pages left compiled code for a member it lacks, and why.
        for page in plan.pages.values() {
            if let Runs::Engine(why) = &page.runs {
                for said in why.iter().filter(|w| w.contains("compiled pages lack")) {
                    let note = format!("{said}: its pages run on the script engine");
                    if !notes.contains(&note) {
                        notes.push(note);
                    }
                }
            }
        }
        notes.extend(plan.warnings.iter().map(|w| {
            format!("warning: {w}; compiled anyway, as it may be a property of your own")
        }));
        let made = self.toolchain(&work).map_err(failed)?.and_then(|tools| {
            match self.cargo_build(&tools, &work, &mut plan, &mut notes, mode == "always") {
                Ok(made) => Ok(made),
                Err(e) => Err(Missing::new(
                    e,
                    "--verbose shows all of it; an error in the generated code is a bug of Krate",
                )),
            }
        });
        match made {
            Ok(Some(built)) => {
                self.install(&built, &plan).map_err(failed)?;
                notes.push(summary(&plan));
            }
            Ok(None) => notes
                .push("no page can run compiled scripts, so the app has no library of them".into()),
            Err(m) if mode == "always" => {
                let message = format!("the page scripts could not be compiled: {}", m.why);
                let error = Diagnostic::error(message)
                    .with_code(FAILED)
                    .with_hint(m.hint);
                return Err(vec![error]);
            }
            Err(m) => notes.push(format!(
                "the page scripts were not compiled and run on the script engine: {}\n    {}",
                m.why, m.hint
            )),
        }
        Ok(notes)
    }

    /// Applies the size budget, and tells what it did.
    fn budget(&self, plan: &mut Plan) -> Vec<String> {
        let config = &self.native.scripts;
        let mut budget = Budget::default();
        if config.max_size > 0 {
            budget.max_script = usize::try_from(config.max_size)
                .unwrap_or(usize::MAX)
                .saturating_mul(1024);
        }
        budget.overrides = config
            .overrides
            .iter()
            .map(|(name, on)| {
                let keep = if on == "engine" {
                    Keep::Engine
                } else {
                    Keep::Compiled
                };
                (name.clone(), keep)
            })
            .collect();
        let names: BTreeSet<&str> = plan.scripts.keys().map(|k| plan::script_name(k)).collect();
        let mut notes: Vec<String> = budget
            .overrides
            .keys()
            .filter(|name| !names.contains(&***name))
            .map(|name| format!("native.scripts.overrides.{name}: no script has this name"))
            .collect();
        notes.extend(plan::budget(plan, &budget).iter().map(reason));
        notes
    }

    /// The cargo that can build for the target, or why none can.
    fn toolchain(&self, work: &Path) -> io::Result<Result<Toolchain, Missing>> {
        let path = self.tools.clone().unwrap_or_else(default_path);
        let (Some(cargo), Some(rustc)) = (
            step::program_in("cargo", &path),
            step::program_in("rustc", &path),
        ) else {
            return Ok(Err(Missing::new("cargo was not found", INSTALL)));
        };
        let mut version = Command::new(&rustc);
        version.arg("--version").env("PATH", &path);
        let said = step::run(&Step::quiet(), &mut version, None, false)?;
        let said = String::from_utf8_lossy(&said.stdout).into_owned();
        let needed = env!("CARGO_PKG_RUST_VERSION");
        if !new_enough(&said, needed) {
            let why = format!(
                "Rust {needed} or newer is needed, and {} says {:?}",
                rustc.display(),
                said.trim()
            );
            return Ok(Err(Missing::new(why, "rustup update stable")));
        }
        let tools = Toolchain { cargo, path };
        // An empty library tells in a second what a whole build would tell
        // after minutes: no linker, or no standard library for the target. It
        // changes each time, so that it is linked each time.
        let probe = work.join("probe");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        write_changed(
            &probe.join("Cargo.toml"),
            b"[package]\nname = \"probe\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[lib]\npath = \"lib.rs\"\ncrate-type = [\"cdylib\"]\n\n[workspace]\n",
        )?;
        write_changed(
            &probe.join("lib.rs"),
            format!(
                "#[unsafe(no_mangle)]\npub extern \"C\" fn probe() -> u128 {{\n    {now}\n}}\n"
            )
            .as_bytes(),
        )?;
        let mut cargo = self.cargo(&tools, work, &probe);
        let out = step::run(&Step::quiet(), &mut cargo, None, false)?;
        if out.ok {
            return Ok(Ok(tools));
        }
        Ok(Err(explain(&out.text, triple(self.target))))
    }

    /// `cargo build --release` of the workspace in `dir` for the target.
    fn cargo(&self, tools: &Toolchain, work: &Path, dir: &Path) -> Command {
        let triple = triple(self.target);
        let mut cargo = Command::new(&tools.cargo);
        cargo.current_dir(dir).env("PATH", &tools.path);
        cargo.args(["build", "--release", "--offline", "--color", "never"]);
        cargo.args(["--target", triple, "--target-dir"]);
        cargo.arg(work.join("target"));
        // As the shells of the releases: nothing to install on a new system.
        if self.target.os == "windows" {
            cargo.args([
                "--config",
                &format!("target.{triple}.rustflags=[\"-C\",\"target-feature=+crt-static\"]"),
            ]);
        }
        if self.target.os == "darwin" {
            cargo.env("MACOSX_DEPLOYMENT_TARGET", "12.0");
        }
        cargo
    }

    /// Writes the crates and builds them. `None` when no page is compiled.
    fn cargo_build(
        &self,
        tools: &Toolchain,
        work: &Path,
        plan: &mut Plan,
        notes: &mut Vec<String>,
        always: bool,
    ) -> Result<Option<PathBuf>, String> {
        let shown = |e: io::Error| e.to_string();
        unpack(&work.join("runtime")).map_err(shown)?;
        let crates = work.join("crates");
        let runtime = Path::new("../../runtime/krate-js-rt");
        loop {
            if !plan
                .pages
                .values()
                .any(|p| !matches!(p.runs, Runs::Engine(_)))
            {
                return Ok(None);
            }
            let before = generated(&crates);
            let written = project::write(plan, &crates, &Runtime::Path(runtime)).map_err(shown)?;
            forget(&work.join("target"), &before, &written);
            if !written.throwing.is_empty() {
                // Code that would throw where the engine does not is no option.
                let mut moved = false;
                for script in &written.throwing {
                    let why = format!("{script} has code that is not compiled yet");
                    notes.push(format!("{why}, so its pages run on the script engine"));
                    moved |= stays(plan, script, &why);
                }
                if moved {
                    continue;
                }
                return Err(written.unsupported.join("\n"));
            }
            for why in &written.without {
                let note = format!("{why}, so that part of the runtime is compiled as JavaScript");
                // The build may go through here again.
                if !notes.contains(&note) {
                    notes.push(note);
                }
            }
            let (bytes, seconds) = plan::estimate(written.javascript);
            let note = format!(
                "{} KB of JavaScript; a first build takes about {seconds}s and makes about {} MB",
                written.javascript / 1000,
                bytes.div_ceil(1_000_000)
            );
            let label = format!(
                "Compiling the page scripts ({}/{})",
                self.target.os, self.target.arch
            );
            let step = Step {
                label: &label,
                note: &note,
                doing: "compiling the page scripts",
                unit: "crates",
                counted: Some(|line| line.trim_start().strip_prefix("Compiling ")),
                lazy: true,
            };
            let mut cargo = self.cargo(tools, work, &crates);
            // Every script that does not compile is named in one run.
            cargo.args(["-p", CRATE, "--keep-going"]);
            let out = step::run(&step, &mut cargo, None, self.verbose).map_err(shown)?;
            if out.ok {
                break;
            }
            let broken = broken(&crates, &out.text, &written, plan);
            if always && !broken.is_empty() {
                let all: Vec<&str> = broken.iter().map(|b| &*b.1).collect();
                return Err(all.join("\n"));
            }
            let mut moved = false;
            for (script, why) in &broken {
                notes.push(format!("{why}, so its pages run on the script engine"));
                moved |= stays(plan, script, why);
            }
            if !moved {
                let lines: Vec<&str> = out.text.lines().collect();
                let last = lines[lines.len().saturating_sub(30)..].join("\n");
                return Err(format!("cargo failed:\n{last}"));
            }
        }
        let built = work
            .join("target")
            .join(triple(self.target))
            .join("release")
            .join(library(self.target));
        Ok(Some(built))
    }

    /// Puts the library and the list of the pages into the app.
    fn install(&self, built: &Path, plan: &Plan) -> io::Result<()> {
        let dir = self.app.join(DIR);
        std::fs::create_dir_all(&dir)?;
        let name = library(self.target);
        std::fs::copy(built, dir.join(&name))?;
        let pages: BTreeMap<&str, serde_json::Value> = plan
            .pages
            .iter()
            .map(|(path, page)| {
                let runs = match &page.runs {
                    Runs::Compiled => json!("compiled"),
                    Runs::Beside(scripts) => json!({ "beside": scripts }),
                    Runs::Engine(why) => json!({ "engine": why }),
                };
                (&**path, runs)
            })
            .collect();
        let manifest = json!({ "version": 1, "library": name, "pages": pages });
        let text = serde_json::to_string_pretty(&manifest)? + "\n";
        std::fs::write(self.app.join(MANIFEST), text)
    }
}

/// [`plan::stay`], and whether any page left compiled code by it.
fn stays(plan: &mut Plan, script: &str, why: &str) -> bool {
    let moved = plan
        .pages
        .values()
        .any(|p| !matches!(p.runs, Runs::Engine(_)) && p.reaches.contains(script));
    plan::stay(plan, script, why);
    moved
}

/// The scripts whose crates cargo stopped on, each with what to tell: the
/// place in the JavaScript and what rustc said about its Rust.
fn broken(crates: &Path, output: &str, written: &Written, plan: &Plan) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, script) in &written.scripts {
        if !output.contains(&format!("could not compile `{name}`")) {
            continue;
        }
        let mut said = "cargo stopped on it";
        let mut place = None;
        for line in output.lines().map(str::trim_start) {
            if line.starts_with("error") {
                said = line;
            } else if let Some(at) = line.strip_prefix("--> ")
                && let Some(at) = at
                    .strip_prefix(&**name)
                    .and_then(|at| at.strip_prefix(['/', '\\']))
                    .and_then(|at| at.strip_prefix("lib.rs:"))
            {
                let mut numbers = at.split(':').map_while(|n| n.parse::<usize>().ok());
                place = numbers.next().zip(numbers.next());
                break;
            }
        }
        if place.is_none() {
            said = "cargo stopped on it";
        }
        let source = plan.scripts.get(script);
        let construct = place
            .and_then(|(line, column)| {
                let rust = std::fs::read_to_string(crates.join(name).join("lib.rs")).ok()?;
                let at = marked(&rust, line, column)?;
                described(source?, at)
            })
            .unwrap_or_default();
        out.push((
            script.clone(),
            format!("{script}{construct} does not compile as Rust ({said})"),
        ));
    }
    out
}

/// The offset in the script of the last mark before `line` and `column` of
/// the Rust, both counted from one.
fn marked(rust: &str, line: usize, column: usize) -> Option<usize> {
    let mut end = 0;
    for (n, text) in rust.split_inclusive('\n').enumerate() {
        if n + 1 == line {
            end += text
                .char_indices()
                .nth(column.saturating_sub(1))
                .map_or(text.len(), |c| c.0);
            break;
        }
        end += text.len();
    }
    let before = rust.get(..end)?;
    let after = &before[before.rfind("/*@")? + 3..];
    after.split_once("*/")?.0.parse().ok()
}

/// The line and column of an offset of a script, and how the code there
/// starts.
fn described(source: &str, at: usize) -> Option<String> {
    let (before, after) = source.split_at_checked(at)?;
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next()?.chars().count() + 1;
    let code: String = after
        .chars()
        .take_while(|c| *c != '\n')
        .take(60)
        .collect();
    Some(format!(" line {line} column {column}, `{code}`,"))
}

/// Why a script stays on the engine or does not, for people.
fn reason(j: &Judged) -> String {
    let (bytes, seconds) = plan::estimate(j.bytes);
    let (bytes, seconds) = (bytes - plan::estimate(0).0, seconds - plan::estimate(0).1);
    let size = format!(
        "{} ({} KiB, about {seconds}s to compile and {:.1} MB of library, {} of {} pages)",
        j.script,
        j.bytes / 1024,
        bytes as f64 / 1e6,
        j.pages,
        j.of
    );
    let name = plan::script_name(&j.script);
    match (j.engine, j.asked) {
        (true, true) => format!("{size} stays on the script engine, as native.scripts says"),
        (true, false) => format!(
            "{size} stays on the script engine with the pages that use it: it is large and few pages use it (native.scripts.overrides.{name}: \"compiled\" changes that)"
        ),
        (false, true) => format!("{size} is compiled, as native.scripts says"),
        (false, false) => format!(
            "{size} is large and compiled, because many pages use it (native.scripts.overrides.{name}: \"engine\" changes that)"
        ),
    }
}

/// How many pages run how.
fn summary(plan: &Plan) -> String {
    let engine = plan
        .pages
        .values()
        .filter(|p| matches!(p.runs, Runs::Engine(_)))
        .count();
    let total = plan.pages.len();
    format!(
        "compiled scripts: {} of {total} pages, {engine} on the script engine",
        total - engine
    )
}

/// `PATH` with the directory of rustup, which programs started from a desktop
/// do not have in it.
fn default_path() -> OsString {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join(".cargo")));
    let all = std::env::split_paths(&path).chain(home.map(|h| h.join("bin")));
    std::env::join_paths(all).unwrap_or(path)
}

/// Whether `rustc --version` names `needed` (as `1.98`) or a newer one.
fn new_enough(said: &str, needed: &str) -> bool {
    let numbers = |v: &str| -> Option<(u32, u32)> {
        let mut parts = v.split(['.', '-']);
        Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
    };
    let has = said.split_whitespace().nth(1).and_then(numbers);
    has.is_some_and(|has| Some(has) >= numbers(needed))
}

/// What the output of a failed probe means.
fn explain(output: &str, triple: &str) -> Missing {
    if output.contains("E0463") || output.contains("can't find crate for") {
        return Missing::new(
            format!("Rust has no standard library for {triple}"),
            format!("rustup target add {triple}"),
        );
    }
    let linker = if triple.contains("windows") {
        "install the Build Tools of Visual Studio with \"Desktop development with C++\""
    } else if triple.contains("apple") {
        "install the Xcode command line tools: xcode-select --install"
    } else {
        "install a C compiler, which links: apt install build-essential, dnf install gcc"
    };
    if output.contains("linker") || output.contains("linking with") {
        // The error of rustc, and what the linker itself said.
        let said: Vec<&str> = output
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("error:") || l.starts_with("= note: error"))
            .filter(|l| !l.starts_with("error: could not compile"))
            .take(3)
            .collect();
        let why = format!("cannot link for {triple} ({})", said.join("; "));
        let hint = format!(
            "{linker}. For another system than this one, set CARGO_TARGET_{}_LINKER to a cross linker, or build there",
            triple.to_uppercase().replace('-', "_")
        );
        return Missing::new(why, hint);
    }
    let lines: Vec<&str> = output.lines().collect();
    let last = lines[lines.len().saturating_sub(8)..].join("\n");
    Missing::new(format!("cargo cannot build for {triple}:\n{last}"), INSTALL)
}

/// Writes a file only when it changes, so that cargo leaves the rest alone.
fn write_changed(path: &Path, data: &[u8]) -> io::Result<()> {
    if std::fs::read(path).is_ok_and(|old| old == data) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, data)
}

/// Writes the packed crates into `to`.
pub fn unpack(to: &Path) -> io::Result<()> {
    let mut all = Vec::new();
    flate2::read::GzDecoder::new(PACK).read_to_end(&mut all)?;
    let mut rest = &all[..];
    let damaged = || io::Error::other("the runtime in this program is damaged");
    let line = |rest: &mut &[u8]| -> io::Result<String> {
        let end = rest.iter().position(|b| *b == b'\n').ok_or_else(damaged)?;
        let text = String::from_utf8_lossy(&rest[..end]).into_owned();
        *rest = &rest[end + 1..];
        Ok(text)
    };
    let mut files = BTreeSet::new();
    while !rest.is_empty() {
        let name = line(&mut rest)?;
        let len: usize = line(&mut rest)?.parse().map_err(|_| damaged())?;
        let (data, after) = rest.split_at_checked(len).ok_or_else(damaged)?;
        rest = after;
        write_changed(&to.join(&name), data)?;
        files.insert(to.join(name));
    }
    for (dir, more) in MANIFESTS {
        let name = dir.rsplit('/').next().unwrap_or(dir);
        let version = env!("CARGO_PKG_VERSION");
        let text = format!(
            "[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"{}\"\n\n{more}",
            match name {
                "smallvec" | "num-integer" | "unicode-normalization" | "tinyvec" => "2018",
                "memchr" | "num-bigint" | "num-traits" => "2021",
                _ => "2024",
            }
        );
        let path = to.join(dir).join("Cargo.toml");
        write_changed(&path, text.as_bytes())?;
        files.insert(path);
    }
    // A file of another release would still be compiled.
    remove_others(to, &files)
}

fn remove_others(dir: &Path, keep: &BTreeSet<PathBuf>) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            remove_others(&entry.path(), keep)?;
        } else if !keep.contains(&entry.path()) {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// The crates of scripts that were written before.
fn generated(crates: &Path) -> Vec<String> {
    let all = std::fs::read_dir(crates).into_iter().flatten().flatten();
    all.map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("js_"))
        .collect()
}

/// Removes what cargo keeps of crates that are gone: chunks have a hash in
/// their names, so each change of a script would leave its old build behind.
fn forget(target: &Path, before: &[String], written: &Written) {
    let gone: Vec<&String> = before
        .iter()
        .filter(|c| !written.crates.contains(c))
        .collect();
    if gone.is_empty() {
        return;
    }
    let is_gone = |name: &str| {
        let name = name.strip_prefix("lib").unwrap_or(name);
        gone.iter().any(|g| {
            name.strip_prefix(&***g)
                .is_some_and(|rest| rest.starts_with(['-', '.']))
        })
    };
    for triple in std::fs::read_dir(target).into_iter().flatten().flatten() {
        // Newer Cargo groups the outputs and fingerprints by package.
        // Match the entire generated name so similarly named chunks survive.
        let build = triple.path().join("release/build");
        for name in &gone {
            let _ = std::fs::remove_dir_all(build.join(name));
        }
        for below in ["release/deps", "release/.fingerprint", "release"] {
            let all = std::fs::read_dir(triple.path().join(below));
            for entry in all.into_iter().flatten().flatten() {
                if is_gone(&entry.file_name().to_string_lossy()) {
                    // Only room on the disk: what stays does no harm.
                    let _ = std::fs::remove_dir_all(entry.path())
                        .or_else(|_| std::fs::remove_file(entry.path()));
                }
            }
        }
    }
}

/// Adds what [`Scripts::build`] put into `app` to the archive of a release.
pub fn add(app: &Path, pack: &mut Packer) -> io::Result<()> {
    let Ok(list) = std::fs::read(app.join(MANIFEST)) else {
        return Ok(());
    };
    pack.add(MANIFEST, &list)?;
    for entry in std::fs::read_dir(app.join(DIR))? {
        let entry = entry?;
        let name = format!("{DIR}/{}", entry.file_name().to_string_lossy());
        pack.add(&name, &std::fs::read(entry.path())?)?;
    }
    Ok(())
}

/// For an installed app: takes the library out of the archive of a release and
/// puts it beside the program, where the signature of the system covers it and
/// nothing has to be written at a start. Gives the names that were moved.
pub fn beside(archive: &Archive, to: &mut Tree) -> io::Result<BTreeSet<String>> {
    let moved: BTreeSet<String> = archive
        .names()
        .filter(|n| n.split_once('/').is_some_and(|(dir, _)| dir == DIR))
        .map(str::to_owned)
        .collect();
    for name in &moved {
        to.program(name, archive.read(name)?);
    }
    Ok(moved)
}

/// Without an identity, macOS refuses to load any library into an app with the
/// hardened runtime unless the app says it may.
pub fn entitlement_without_identity(nested: &[PathBuf]) -> Option<&'static str> {
    let ours = |p: &PathBuf| {
        p.parent()
            .is_some_and(|d| d.ends_with(Path::new("Resources").join(DIR)))
    };
    nested
        .iter()
        .any(ours)
        .then_some("com.apple.security.cs.disable-library-validation")
}

/// An app for both processors of a Mac needs the library for both. When only
/// one could be built, neither has it: the engine runs all pages of both.
pub fn only_of_both(arm: &mut Tree, intel: &mut Tree) {
    let name = format!("{DIR}/lib{CRATE}.dylib");
    if arm.get(&name).is_some() != intel.get(&name).is_some() {
        arm.remove(&name);
        intel.remove(&name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_of_rustc() {
        assert!(new_enough("rustc 1.99.0 (b940084d7 2026-09-28)", "1.98"));
        assert!(new_enough("rustc 1.98.0-nightly", "1.98"));
        assert!(!new_enough("rustc 1.97.1", "1.98"));
        assert!(!new_enough("", "1.98"));
    }

    #[test]
    fn what_a_failed_probe_means() {
        let m = explain(
            "error[E0463]: can't find crate for `core`",
            "aarch64-apple-darwin",
        );
        assert_eq!(m.hint, "rustup target add aarch64-apple-darwin");
        let m = explain(
            "error: linker `cc` not found\n  |",
            "x86_64-unknown-linux-gnu",
        );
        assert!(
            m.why.contains("linker `cc` not found") && m.hint.contains("build-essential"),
            "{}",
            m.why
        );
    }
}
