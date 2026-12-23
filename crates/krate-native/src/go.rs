//! Go host code: what connects it to the UI, and the program that serves it.
//!
//! Only the type checker of Go knows what a Go function takes and returns. So
//! `krate` carries a small Go program as source (`gobind/`), which is built once
//! with the user's own toolchain and tells what the UI can call.

mod toolchain;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use krate_diag::Diagnostic;
use serde::{Deserialize, Serialize};

pub use self::toolchain::{Go, need_go};
use crate::app::Target;
use crate::host::bake::{self, Table};
use crate::host::{
    BUILD_FAILED, BUILD_VALUE, BakedCall, CLIENT, GoImport, HostCode, Kind, Used, check_call,
    specifier,
};
use crate::project::Project;
pub(crate) use crate::step::program;
use crate::step::{self, Step};

/// The Go module of the native host, which the generated code imports.
pub const NATIVE_MODULE: &str = "github.com/kratejs/krate/packages/native";

const NAMESPACE: &str = "KR7201";
const NO_MODULE: &str = "KR7202";
const GO_BUILD: &str = "KR7203";
const NEED_GO: &str = "KR7212";
const EVALUATOR: &str = "KR7245";

/// The program that reads host code, file by file.
const PROGRAM: [(&str, &str); 8] = [
    ("go.mod", include_str!("../gobind/go.mod")),
    ("analyze.go", include_str!("../gobind/analyze.go")),
    ("gobind.go", include_str!("../gobind/gobind.go")),
    ("gogen.go", include_str!("../gobind/gogen.go")),
    ("load.go", include_str!("../gobind/load.go")),
    ("main.go", include_str!("../gobind/main.go")),
    ("mapper.go", include_str!("../gobind/mapper.go")),
    ("tsgen.go", include_str!("../gobind/tsgen.go")),
];

/// The program that calls build functions.
const BAKE: &str = include_str!("go/bake.go.txt");

/// A generated Go package that registers functions of the app.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Glue {
    pub import_path: String,
    pub dir: PathBuf,
    pub file: PathBuf,
}

/// A Go file or package that the UI imports.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Module {
    pub id: String,
    /// The file, as the UI's imports have it.
    pub import: PathBuf,
    /// What the UI gets in the place of the file, and its declarations.
    pub stub: PathBuf,
    pub dts: PathBuf,
    /// The names the UI imports.
    pub host: Vec<String>,
    /// The ids by kind.
    pub funcs: Vec<String>,
    pub streams: Vec<String>,
    pub signals: Vec<String>,
    /// The names of the functions that run while the app is built.
    pub build: Vec<String>,
}

/// The Go host code of an app.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoHost {
    pub glue: Vec<Glue>,
    pub modules: Vec<Module>,
    /// The areas of the SDK it imports.
    pub areas: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Request<'r> {
    root: &'r Path,
    out_dir: &'r Path,
    imports: Vec<Import<'r>>,
}

#[derive(Serialize)]
struct Import<'r> {
    file: &'r Path,
    names: &'r [String],
    from: &'r str,
    line: i64,
    col: i64,
}

impl<'r> Import<'r> {
    fn of(i: &'r GoImport) -> Self {
        Self {
            file: &i.file,
            names: &i.names,
            from: &i.at.file,
            line: i.at.line,
            col: i.at.column,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Response {
    glue: Vec<Glue>,
    modules: Vec<Module>,
    areas: Vec<String>,
    diagnostics: Vec<Problem>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Problem {
    file: String,
    line: i64,
    col: i64,
    message: String,
    hint: String,
    source: String,
    code: String,
}

fn indented(text: &str) -> String {
    format!("    {}", text.replace('\n', "\n    "))
}

/// An error of a go command, with its line and what it wrote.
fn failed(what: &str, line: &str, text: &str) -> Diagnostic {
    let detail = indented(&format!("$ {line}\n{text}"));
    let hint = "run the command in the project to see all of its output";
    Diagnostic::new("go.mod", 1, 1, format!("{what}:\n{detail}"), hint, "").with_code(GO_BUILD)
}

fn io_error(e: &std::io::Error) -> Vec<Diagnostic> {
    let message = format!("writing the Go host code: {e}");
    vec![Diagnostic::error(message).with_code(GO_BUILD)]
}

/// Writes a text, but not over the same one: Go and editors look at the time of
/// files. Tells whether it was another one.
fn write_new(path: &Path, text: &str) -> std::io::Result<bool> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, text)?;
    Ok(true)
}

/// Whether the project has what the generated code needs of its module.
fn check_module(root: &Path) -> Result<(), Box<Diagnostic>> {
    let error = |message: String, hint: String| {
        Box::new(Diagnostic::new("go.mod", 1, 1, message, hint, "").with_code(NO_MODULE))
    };
    let Ok(go_mod) = std::fs::read_to_string(root.join("go.mod")) else {
        return Err(error(
            "the UI imports Go host code, but the project has no go.mod".into(),
            format!("run go mod init <module> in the project, then go get {NATIVE_MODULE}"),
        ));
    };
    if toolchain::required(&go_mod, NATIVE_MODULE).0.is_none() {
        return Err(error(
            format!("go.mod does not require {NATIVE_MODULE}, which the generated Go host needs"),
            format!("run go get {NATIVE_MODULE}"),
        ));
    }
    Ok(())
}

/// Connects the Go files that the UI imports: writes their glue and their
/// declarations, runs their build functions, and adds the stubs and the values
/// to `code`. Without such files it needs no Go and does nothing.
pub fn connect(
    project: &Project<'_>,
    code: &mut HostCode,
    out: &Path,
    verbose: bool,
) -> Result<Option<(Go, GoHost)>, Vec<Diagnostic>> {
    if code.go.is_empty() {
        return Ok(None);
    }
    let hidden = code.go.iter().filter(|i| i.namespace).map(|i| {
        let name = i.file.file_name().unwrap_or_default().to_string_lossy();
        let message =
            format!("a namespace import or `export *` of {name} hides the names the UI uses");
        let hint = format!(
            "import the functions and signals by name: import {{ List, Count }} from \"./{name}\""
        );
        i.at.error(NAMESPACE, message, &hint)
    });
    let hidden: Vec<Diagnostic> = hidden.collect();
    if !hidden.is_empty() {
        return Err(hidden);
    }
    if step::program("go").is_none() {
        let why =
            "the UI imports Go host code, which is type-checked and compiled with the Go toolchain";
        return Err(vec![need_go(why)]);
    }
    check_module(project.root).map_err(|e| vec![*e])?;
    let go = Go::find(project.root, verbose).map_err(|e| vec![*e])?;
    let host = go.bind(project.root, &code.go, out)?;
    for m in host
        .modules
        .iter()
        .filter(|m| !m.stub.as_os_str().is_empty())
    {
        let stub = std::fs::read_to_string(&m.stub).map_err(|e| io_error(&e))?;
        let from = m.import.parent().unwrap_or(&m.import);
        let client = serde_json::Value::from(specifier(from, &out.join(CLIENT)));
        let stub = stub.replacen("\"@krate/app\"", &client.to_string(), 1);
        code.overlays.insert(m.import.clone(), stub);
    }
    let (table, calls) = go.bake(project.root, &host, &code.go, out)?;
    for (id, values) in table.0 {
        code.baked.0.entry(id).or_default().extend(values);
    }
    code.calls.extend(calls);
    Ok(Some((go, host)))
}

/// What a Go host is built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose<'p> {
    /// With what a stack trace needs.
    Develop,
    /// For a debugger: not optimised, and with the real paths of the files.
    Debug,
    /// Without symbols, and with a profile of how the app is used when there is one.
    Release(Option<&'p Path>),
}

impl Go {
    /// The program that reads host code, built when this toolchain has not done
    /// that yet. It has to be the toolchain of the project, because each one
    /// reads only what it has written itself.
    fn program(&self, out: &Path) -> Result<PathBuf, Vec<Diagnostic>> {
        let dir = out.join("gobind");
        let mut new = false;
        for (name, text) in PROGRAM {
            new |= write_new(&dir.join(name), text).map_err(|e| io_error(&e))?;
        }
        let program = dir.join(format!("gobind{}", std::env::consts::EXE_SUFFIX));
        let stamp = dir.join("built-by");
        let by = format!("{} {}/{}\n", self.version, self.os, self.arch);
        let same = std::fs::read_to_string(&stamp).is_ok_and(|s| s == by);
        if same && !new && program.is_file() {
            return Ok(program);
        }
        let _ = std::fs::remove_file(&stamp);
        let mut build = self.command();
        build.args(["build", "-mod=mod", "-trimpath", "-o"]);
        build.arg(&program).arg(".");
        build.current_dir(&dir).env("PWD", &dir);
        build.env("GOWORK", "off").env("CGO_ENABLED", "0");
        if self.version.starts_with("go1") {
            build.env("GOTOOLCHAIN", &self.version);
        }
        let step = Step {
            label: "Preparing the Go bindings",
            note: "first run only",
            doing: "preparing the Go bindings",
            lazy: true,
            ..Step::default()
        };
        let what = "building the program that reads Go host code failed";
        let line = step::line_of(&build);
        match step::run(&step, &mut build, None, self.verbose) {
            Ok(done) if done.ok => {}
            Ok(done) => return Err(vec![failed(what, &line, &done.text)]),
            Err(e) => return Err(vec![failed(what, &line, &e.to_string())]),
        }
        std::fs::write(&stamp, by).map_err(|e| io_error(&e))?;
        Ok(program)
    }

    /// Reads the Go files with the type checker and writes what connects them.
    fn bind(
        &self,
        root: &Path,
        imports: &[GoImport],
        out: &Path,
    ) -> Result<GoHost, Vec<Diagnostic>> {
        let program = self.program(out)?;
        let request = Request {
            root,
            out_dir: out,
            imports: imports.iter().map(Import::of).collect(),
        };
        let request = serde_json::to_vec(&request)
            .map_err(|e| vec![Diagnostic::error(e.to_string()).with_code(GO_BUILD)])?;
        // It runs `go list` itself, so it gets the environment of a go command.
        let mut run = Command::new(&program);
        let as_go = self.command();
        for (name, value) in as_go.get_envs() {
            if let Some(value) = value {
                run.env(name, value);
            }
        }
        run.current_dir(root);
        let step = Step {
            label: "Reading the Go host code",
            note: "first build can take a few minutes",
            doing: "reading the Go host code",
            lazy: true,
            ..Step::default()
        };
        let what = "reading the Go host code failed";
        let error = |text: &str| vec![failed(what, "gobind", text)];
        let done = match step::run(&step, &mut run, Some(&request), self.verbose) {
            Ok(done) if done.ok => done,
            Ok(done) => return Err(error(&done.text)),
            Err(e) => return Err(error(&e.to_string())),
        };
        let answer: Response =
            serde_json::from_slice(&done.stdout).map_err(|e| error(&e.to_string()))?;
        if answer.diagnostics.is_empty() {
            return Ok(GoHost {
                glue: answer.glue,
                modules: answer.modules,
                areas: answer.areas,
            });
        }
        let all = answer.diagnostics.into_iter().map(|p| {
            Diagnostic::new(&p.file, p.line, p.col, p.message, p.hint, &p.source)
                .with_code(&*p.code)
        });
        Err(all.collect())
    }

    /// Runs the build functions with the arguments of the UI's calls.
    fn bake(
        &self,
        root: &Path,
        host: &GoHost,
        imports: &[GoImport],
        out: &Path,
    ) -> Result<(Table, Vec<BakedCall>), Vec<Diagnostic>> {
        let mut errors = Vec::new();
        let mut calls = Vec::new();
        // The first use of each call is where its error is shown.
        let mut asked: BTreeMap<(String, String), &Used> = BTreeMap::new();
        for i in imports {
            let Some(module) = host.modules.iter().find(|m| m.import == i.file) else {
                continue;
            };
            for used in i
                .uses
                .iter()
                .filter(|u| module.build.contains(&u.what.name))
            {
                let name = &used.what.name;
                match check_call(name, used) {
                    Ok(arguments) => {
                        let (id, key) = (format!("{}.{name}", module.id), bake::key(arguments));
                        calls.push(BakedCall {
                            file: krate_diag::paths::native(root.join(&used.at.file)),
                            range: used.what.range.clone(),
                            id: id.clone(),
                            key: key.clone(),
                        });
                        asked.entry((id, key)).or_insert(used);
                    }
                    Err(e) => errors.push(*e),
                }
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        let mut table = Table::default();
        if asked.is_empty() {
            return Ok((table, calls));
        }
        let outcomes = self.evaluate(host, &asked, root, out)?;
        for (((id, key), used), outcome) in asked.into_iter().zip(outcomes) {
            let call = format!("{id}({})", &key[1..key.len() - 1]);
            if !outcome.err.is_empty() {
                let message = format!(
                    "build function {call} failed: {} ({})",
                    outcome.err, outcome.code
                );
                let hint = "a build function runs during the build; fix the error or drop //krate:build to call it at run time";
                errors.push(used.at.error(BUILD_FAILED, message, hint));
                continue;
            }
            let json = outcome.ok.map_or("null".into(), |v| v.get().to_owned());
            match bake::refused(&json) {
                None => table.set(&id, &key, json),
                Some(why) => {
                    let message =
                        format!("the result of build function {call} cannot be baked: {why}");
                    let hint = "return less or plainer data";
                    errors.push(used.at.error(BUILD_VALUE, message, hint));
                }
            }
        }
        if errors.is_empty() {
            Ok((table, calls))
        } else {
            Err(errors)
        }
    }

    /// Calls the functions in a Go program that links the glue, so that values
    /// go through the same conversion as in the running app.
    fn evaluate(
        &self,
        host: &GoHost,
        asked: &BTreeMap<(String, String), &Used>,
        root: &Path,
        out: &Path,
    ) -> Result<Vec<Evaluated>, Vec<Diagnostic>> {
        let source = BAKE.replacen("//imports\n", &host.imports(), 1).replacen(
            "//glue\n",
            &host.registers("\t"),
            1,
        );
        let dir = out.join("bake");
        write_new(&dir.join("main.go"), &source).map_err(|e| io_error(&e))?;
        // The key of a call is the list of its arguments, with numbers as
        // JavaScript writes them: Go takes no 2.0 for an integer.
        let calls: Vec<String> = asked
            .keys()
            .map(|(id, key)| {
                format!(
                    "{{\"id\":{},\"args\":{key}}}",
                    serde_json::Value::from(&**id)
                )
            })
            .collect();
        let input = format!("[{}]", calls.join(","));
        let mut run = self.command();
        run.arg("run").arg(package(root, &dir));
        let step = Step {
            label: "Compiling the build function evaluator",
            note: "first build can take a few minutes",
            doing: "compiling the build function evaluator",
            lazy: true,
            ..Step::default()
        };
        let line = step::line_of(&run);
        let error = |text: &str| {
            let what = "go run of the build function evaluator failed";
            let mut d = failed(what, &line, &first_lines(text, 20));
            d.hint = "the packages the UI imports must compile; run go build ./... in the project for the full output".into();
            vec![d.with_code(EVALUATOR)]
        };
        let done = step::run(&step, &mut run, Some(input.as_bytes()), self.verbose)
            .map_err(|e| error(&e.to_string()))?;
        if !done.ok {
            return Err(error(&done.text));
        }
        let all: Vec<Evaluated> =
            serde_json::from_slice(&done.stdout).map_err(|e| error(&e.to_string()))?;
        if all.len() != asked.len() {
            return Err(error("it answered another number of calls"));
        }
        Ok(all)
    }

    /// Compiles the program that serves the Go host code of the app, for a
    /// system and a processor by Go's names.
    pub fn compile(
        &self,
        host: &GoHost,
        out: &Path,
        to: &Path,
        target: &Target,
        purpose: Purpose<'_>,
    ) -> Result<(), Vec<Diagnostic>> {
        let (os, arch) = (&*target.os, &*target.arch);
        let dir = out.join("gohost");
        write_new(&dir.join("main.go"), &host.main()).map_err(|e| io_error(&e))?;
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| io_error(&e))?;
        }
        let mut build = self.command();
        // Names each package as it is compiled.
        build.args(["build", "-v"]);
        match purpose {
            Purpose::Develop => build.arg("-trimpath"),
            Purpose::Debug => build.arg("-gcflags=all=-N -l"),
            Purpose::Release(_) => build.args(["-trimpath", "-ldflags=-s -w"]),
        };
        if let Purpose::Release(Some(profile)) = purpose {
            let mut flag = std::ffi::OsString::from("-pgo=");
            flag.push(profile);
            build.arg(flag);
        }
        build.arg("-o").arg(to).arg(package(&self.root, &dir));
        build.env("GOOS", os).env("GOARCH", arch);
        if (os, arch) != (&*self.os, &*self.arch) {
            build.env("CGO_ENABLED", "0");
        }
        let step = Step {
            label: &format!("Compiling the Go host ({os}/{arch})"),
            note: if to.exists() {
                ""
            } else {
                "first build can take a few minutes"
            },
            doing: "compiling the Go host",
            unit: "packages",
            counted: Some(|line| is_package(line).then_some(line)),
            lazy: false,
        };
        let what = "go build of the Go host failed";
        let line = step::line_of(&build);
        let text = match step::run(&step, &mut build, None, self.verbose) {
            Ok(done) if done.ok => return Ok(()),
            Ok(done) => done.text,
            Err(e) => e.to_string(),
        };
        let mut d = failed(what, &line, &text);
        let not_there = [
            "no required module provides package",
            "missing go.sum entry",
            "cannot find module providing package",
        ];
        d.hint = if not_there.iter().any(|m| text.contains(m)) {
            format!(
                "run go mod tidy in the project, and go get {NATIVE_MODULE} if go.mod does not require it"
            )
        } else {
            "the packages the UI imports must compile for the target; run go build ./... in the project for the full output".into()
        };
        Err(vec![d])
    }
}

impl Go {
    /// Compiles a worker of the app, which is a program of the project.
    pub fn compile_worker(
        &self,
        name: &str,
        package: &str,
        to: &Path,
        target: &Target,
    ) -> Result<(), Vec<Diagnostic>> {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| io_error(&e))?;
        }
        let mut build = self.command();
        build.args(["build", "-v", "-o"]).arg(to).arg(package);
        build
            .env("CGO_ENABLED", "0")
            .env("GOOS", &target.os)
            .env("GOARCH", &target.arch);
        let step = Step {
            label: &format!("Compiling the {name} worker"),
            doing: "compiling a worker",
            unit: "packages",
            counted: Some(|line| is_package(line).then_some(line)),
            lazy: true,
            ..Step::default()
        };
        let line = step::line_of(&build);
        let text = match step::run(&step, &mut build, None, self.verbose) {
            Ok(done) if done.ok => return Ok(()),
            Ok(done) => done.text,
            Err(e) => e.to_string(),
        };
        let what = format!("building the {name} worker ({package}) failed");
        let mut d = failed(&what, &line, &text);
        d.hint = "the package must be a main package that calls worker.Serve".into();
        Err(vec![d])
    }
}

/// What came of a call in the evaluator.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Evaluated {
    ok: Option<Box<serde_json::value::RawValue>>,
    code: String,
    err: String,
}

/// Whether a line of `go build -v` is the name of a package.
fn is_package(line: &str) -> bool {
    let part = |c: char| c.is_ascii_alphanumeric() || "_./~-".contains(c);
    !line.is_empty() && line.chars().all(part)
}

fn first_lines(text: &str, n: usize) -> String {
    let mut lines: Vec<&str> = text.lines().take(n + 1).collect();
    if lines.len() > n {
        lines[n] = "...";
    }
    lines.join("\n")
}

/// A directory of the project as Go names a package there.
fn package(root: &Path, dir: &Path) -> String {
    format!("./{}", crate::project::relative(root, dir))
}

/// Above the package of a generated program. The junctions of Windows, which
/// pnpm links packages with, are links then, as they were before Go 1.23.
const DEBUG: &str = "//go:debug winsymlink=0\n//go:debug winreadlinkvolume=0\n\n";

impl GoHost {
    /// The ids of a kind, sorted.
    pub fn ids<'h>(&'h self, kind: Kind) -> Vec<&'h str> {
        let of_kind = |m: &'h Module| match kind {
            Kind::Stream => &m.streams,
            Kind::Signal => &m.signals,
            _ => &m.funcs,
        };
        let ids = self.modules.iter().flat_map(of_kind);
        let mut all: Vec<&str> = ids.map(|id| &**id).collect();
        all.sort_unstable();
        all
    }

    /// The functions that the page can call: not those that ran while the app
    /// was built.
    pub fn served(&self) -> Vec<&str> {
        let mut all = Vec::new();
        for m in &self.modules {
            let ran: Vec<String> = m.build.iter().map(|b| format!("{}.{b}", m.id)).collect();
            all.extend(m.funcs.iter().filter(|id| !ran.contains(id)));
        }
        all.into_iter().map(|id| &**id).collect()
    }

    fn imports(&self) -> String {
        let line = |(n, g): (usize, &Glue)| {
            format!("\tglue{n} {}\n", serde_json::Value::from(&*g.import_path))
        };
        self.glue.iter().enumerate().map(line).collect()
    }

    fn registers(&self, indent: &str) -> String {
        let line = |n| format!("{indent}glue{n}.Register(r)\n");
        (0..self.glue.len()).map(line).collect()
    }

    /// The program of the Go host.
    fn main(&self) -> String {
        format!(
            "// Code generated by krate. DO NOT EDIT.\n\n{DEBUG}package main\n\nimport (\n{}\n\t\"{NATIVE_MODULE}/gohost\"\n\t\"{NATIVE_MODULE}/scheme\"\n)\n\nfunc main() {{\n\tgohost.Serve(func(r *scheme.Registry) {{\n{}\t}})\n}}\n",
            self.imports(),
            self.registers("\t\t")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_that_name_a_package() {
        for line in ["internal/abi", "github.com/x/y-z", "a.com/~b"] {
            assert!(is_package(line), "{line}");
        }
        for line in [
            "",
            "# a/b",
            "go: downloading a v1",
            "./main.go:1:2: undefined: x",
        ] {
            assert!(!is_package(line), "{line}");
        }
    }

    #[test]
    fn the_program_of_a_host() {
        let glue = |path: &str| Glue {
            import_path: path.into(),
            dir: PathBuf::new(),
            file: PathBuf::new(),
        };
        let host = GoHost {
            glue: vec![
                glue("app/.krate/native/glue/a"),
                glue("app/.krate/native/glue/b"),
            ],
            ..GoHost::default()
        };
        let main = host.main();
        assert!(
            main.contains("\tglue1 \"app/.krate/native/glue/b\"\n"),
            "{main}"
        );
        assert!(main.contains("\t\tglue0.Register(r)\n\t\tglue1.Register(r)\n\t})\n"));
        assert_eq!(first_lines("a\nb\nc", 2), "a\nb\n...");
        assert_eq!(first_lines("a\nb", 2), "a\nb");
    }
}
