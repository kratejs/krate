//! `ssr.apiRuntime: "scriptc"`: `krate build` compiles the JavaScript API routes
//! that scriptc accepts into one program, from their sources. The server runs it
//! beside itself (`krate_serve::scriptcapi`) and sends it their requests. Every
//! other route keeps running on Node, with a warning that says why.
//!
//! It writes to `.krate/scriptc-api`: `main.ts` (the routes' named imports and
//! `server.ts`), the program, and `routes.json`, which says where each route
//! runs. `krate dev` compiles nothing: all routes run on Node there.

mod eligible;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use krate_diag::{Diagnostic, Severity};
use krate_frontend::ImportResolver;
use serde::Serialize;

use crate::scriptc::{self, Document};
use crate::toolrun::{self, RunError};

const ROUTE: &str = "KR7238";
const FAILED: &str = "KR7234";
const NO_TOOLCHAIN: &str = "KR7236";
/// A blocker in the generated server.
const OWN: &str = "KR7237";
const SERVER: &str = include_str!("server.ts");

/// In the order of an Allow header.
const METHODS: [&str; 7] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];

/// `<root>/.krate/scriptc-api`.
pub fn dir(root: &Path) -> PathBuf {
    root.join(".krate").join("scriptc-api")
}

pub struct Options<'o> {
    pub root: &'o Path,
    /// The API routes: pattern (`/api/users/[id]`) and source.
    pub routes: &'o [(String, PathBuf)],
    /// `ssr.scriptcStrict`: a route that cannot be compiled is an error.
    pub strict: bool,
    pub resolver: &'o ImportResolver,
    /// The scriptc to run; the one on PATH without it.
    pub scriptc: Option<&'o Path>,
}

#[derive(Default)]
pub struct Built {
    /// How many routes the program has.
    pub routes: usize,
    pub program: Option<PathBuf>,
    pub warnings: Vec<Diagnostic>,
}

/// One entry of `routes.json`.
#[derive(Serialize)]
struct Entry {
    pattern: String,
    source: String,
    /// `scriptc`, or `node` for a route that is not compiled.
    runtime: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

#[derive(Serialize)]
struct Manifest {
    version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    program: Option<String>,
    routes: Vec<Entry>,
}

/// A route that may be compiled.
struct Route<'r> {
    pattern: &'r str,
    source: &'r Path,
    methods: Vec<&'static str>,
}

/// Removes what an earlier build made, when the runtime is another one now.
pub fn remove_output(root: &Path) {
    let _ = std::fs::remove_dir_all(dir(root));
}

/// Compiles the routes that scriptc accepts.
pub fn build(o: &Options<'_>) -> Result<Built, Vec<Diagnostic>> {
    let out = dir(o.root);
    let mut work = Work {
        o,
        out: &out,
        entries: Vec::new(),
        fallbacks: Vec::new(),
    };
    let mut routes = Vec::new();
    for (pattern, source) in o.routes {
        // It asks for Node itself.
        if krate_bundler::embedded::wants_node(source) {
            work.entry(pattern, source, Some("the route asks for Node".into()));
            continue;
        }
        match eligible::methods(source).map_err(|why| eligible::Finding::whole(source, why)) {
            Err(f) => work.fallback(pattern, source, &f),
            Ok(methods) => match eligible::finding(o.root, source, o.resolver) {
                Some(f) => work.fallback(pattern, source, &f),
                None => routes.push(Route {
                    pattern,
                    source,
                    methods,
                }),
            },
        }
    }
    let program = if routes.is_empty() {
        None
    } else {
        work.compile(&mut routes)?
    };
    if o.strict && !work.fallbacks.is_empty() {
        return Err(work
            .fallbacks
            .into_iter()
            .map(|d| {
                let hint = format!(
                    "{}; or set ssr.scriptcStrict to false to run such routes on Node",
                    d.hint.trim_end_matches('.')
                );
                d.with_severity(Severity::Error).with_hint(hint)
            })
            .collect());
    }
    for r in &routes {
        work.entry(r.pattern, r.source, None);
    }
    let name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().into_owned());
    let manifest = Manifest {
        version: 1,
        program: program.as_ref().and_then(name),
        routes: work.entries,
    };
    let json = serde_json::to_vec_pretty(&manifest).expect("a manifest is JSON");
    write(&out.join("routes.json"), &json)?;
    clean(&out, program.as_deref());
    Ok(Built {
        routes: routes.len(),
        program,
        warnings: work.fallbacks,
    })
}

fn failed(message: String) -> Vec<Diagnostic> {
    vec![Diagnostic::error(message).with_code(FAILED)]
}

fn write(file: &Path, data: &[u8]) -> Result<(), Vec<Diagnostic>> {
    file.parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(file, data))
        .map_err(|e| {
            vec![Diagnostic::error(format!(
                "writing {}: {e}",
                file.display()
            ))]
        })
}

/// Removes the programs of earlier builds. A running one cannot be removed on
/// Windows; the next build does.
fn clean(out: &Path, keep: Option<&Path>) {
    let _ = std::fs::remove_dir_all(out.join("check"));
    for e in std::fs::read_dir(out).into_iter().flatten().flatten() {
        let old = e.file_name().to_string_lossy().starts_with("server-");
        if old && Some(&*e.path()) != keep {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

struct Work<'w> {
    o: &'w Options<'w>,
    out: &'w Path,
    entries: Vec<Entry>,
    fallbacks: Vec<Diagnostic>,
}

impl Work<'_> {
    fn entry(&mut self, pattern: &str, source: &Path, reason: Option<String>) {
        self.entries.push(Entry {
            pattern: pattern.to_owned(),
            source: self.rel(source),
            runtime: if reason.is_some() { "node" } else { "scriptc" },
            reason,
        });
    }

    fn rel(&self, p: &Path) -> String {
        let p = p.strip_prefix(self.o.root).unwrap_or(p);
        p.to_string_lossy().replace('\\', "/")
    }

    /// Leaves a route to Node, for what was found in its code.
    fn fallback(&mut self, pattern: &str, source: &Path, f: &eligible::Finding) {
        let mut message = format!(
            "API route {pattern} runs on Node, not scriptc: {}",
            f.message
        );
        if f.file != source {
            let _ = write!(message, " (imported by {})", self.rel(source));
        }
        let hint = if f.hint.is_empty() {
            "move that out of the route, or add export const runtime = \"nodejs\" to it"
        } else {
            &*f.hint
        };
        let line = scriptc::source_line(&f.file, f.line);
        let (file, at) = (self.rel(&f.file), (f.line.max(1), f.column.max(1)));
        self.fallbacks.push(
            Diagnostic::new(&*file, at.0.into(), at.1.into(), message, hint, &*line)
                .with_code(ROUTE)
                .with_severity(Severity::Warning),
        );
        self.entry(pattern, source, Some(f.message.clone()));
    }

    /// Checks the routes and compiles those without a blocker, which stay in
    /// the list.
    fn compile(&mut self, routes: &mut Vec<Route<'_>>) -> Result<Option<PathBuf>, Vec<Diagnostic>> {
        let tool = self.tool()?;
        write(
            &self.out.join("package.json"),
            b"{\n  \"private\": true,\n  \"type\": \"module\"\n}\n",
        )?;
        let main = self.out.join("main.ts");
        write(&main, entry_source(self.out, routes).as_bytes())?;
        let mut said = self.coverage(&tool, &main)?;
        if !said.success {
            // One at a time, to see which they are; then the others together.
            let check = self.out.join("check").join("route.ts");
            let dir = self.out.join("check");
            let mut good = Vec::new();
            for r in routes.drain(..) {
                write(&check, check_source(&dir, &r).as_bytes())?;
                let said = self.coverage(&tool, &check)?;
                if said.success {
                    good.push(r);
                    continue;
                }
                let (first, _) = self.blocker(&said, &check).unwrap_or_else(|| {
                    let why = "scriptc rejects it and does not say where".to_owned();
                    (eligible::Finding::whole(r.source, why), false)
                });
                self.fallback(r.pattern, r.source, &first);
            }
            *routes = good;
            if routes.is_empty() {
                return Ok(None);
            }
            write(&main, entry_source(self.out, routes).as_bytes())?;
            said = self.coverage(&tool, &main)?;
        }
        if !said.success {
            let Some((f, own)) = self.blocker(&said, &main) else {
                return Err(failed("scriptc rejects the API routes together".into()));
            };
            let line = scriptc::source_line(&f.file, f.line);
            let (file, at) = (self.rel(&f.file), (f.line.max(1), f.column.max(1)));
            return Err(vec![
                Diagnostic::new(
                    &*file,
                    at.0.into(),
                    at.1.into(),
                    f.message,
                    &*f.hint,
                    &*line,
                )
                .with_code(if own { OWN } else { "KR7235" }),
            ]);
        }
        // A new name each time: a server that runs keeps its program.
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let program = self
            .out
            .join(format!("server-{stamp}{}", std::env::consts::EXE_SUFFIX));
        let mut c = Command::new(&tool);
        c.current_dir(self.out).arg("build").arg(&main).arg("-o");
        c.arg(&program)
            .args(["--strip", "--optimization", "release"]);
        let done = self.run(c, "scriptc build")?;
        if !done.ok || !program.is_file() {
            let text = format!("{}{}", done.stdout, done.stderr);
            return Err(failed(format!("scriptc build failed:\n{}", text.trim())));
        }
        Ok(Some(program))
    }

    fn tool(&self) -> Result<PathBuf, Vec<Diagnostic>> {
        if let Some(t) = self.o.scriptc {
            return Ok(t.to_owned());
        }
        let missing = |message: String, hint: &str| {
            let message = format!("ssr.apiRuntime \"scriptc\": {message}");
            vec![Diagnostic::new("krate.config", 1, 1, message, hint, "").with_code(NO_TOOLCHAIN)]
        };
        let tool = toolrun::program("scriptc")
            .ok_or_else(|| missing("scriptc was not found on PATH".into(), scriptc::INSTALL))?;
        if let Some((linker, hint)) = scriptc::missing_linker(false) {
            let message = format!("{linker} was not found on PATH; scriptc links with it");
            return Err(missing(message, &hint));
        }
        Ok(tool)
    }

    fn run(&self, c: Command, what: &str) -> Result<toolrun::Output, Vec<Diagnostic>> {
        let limit = toolrun::timeout("KRATE_SCRIPTC_TIMEOUT", Duration::from_secs(600));
        toolrun::run(c, what, limit, None).map_err(|e| match e {
            RunError::Failed(why) => failed(why),
            RunError::Cancelled => failed(format!("{what} was stopped")),
        })
    }

    fn coverage(&self, tool: &Path, entry: &Path) -> Result<Document, Vec<Diagnostic>> {
        let mut c = Command::new(tool);
        c.current_dir(self.out).arg("coverage").arg(entry);
        c.args(["--print=diagnostics", "--fail-on=blockers"]);
        let done = self.run(c, "scriptc coverage")?;
        // It ends with an error when it found something, too.
        scriptc::document(&done.stdout).map_err(|why| {
            if done.ok {
                failed(format!("scriptc: {why}"))
            } else {
                let text = format!("{}{}", done.stdout, done.stderr);
                failed(format!("scriptc coverage failed:\n{}", text.trim()))
            }
        })
    }

    /// The first error, and whether it is in the generated file.
    fn blocker(&self, said: &Document, entry: &Path) -> Option<(eligible::Finding, bool)> {
        let r = said
            .diagnostics
            .iter()
            .find(|r| r.counts() && r.severity != "warning")?;
        // Its paths have links and the short names of Windows resolved.
        let real = |p: &Path| krate_diag::paths::canonicalize(p).unwrap_or_else(|_| p.to_owned());
        let file = real(&self.out.join(&r.file));
        let own = file == real(entry);
        let file = match file.strip_prefix(real(self.o.root)) {
            Ok(below) => self.o.root.join(below),
            Err(_) => file,
        };
        let hint = if r.hint.is_empty() {
            "see https://scriptc.dev/docs/limitations".to_owned()
        } else {
            r.hint.clone()
        };
        let f = eligible::Finding {
            file,
            line: r.line,
            column: r.column,
            message: format!("scriptc {}: {}", r.code, r.message),
            hint,
        };
        Some((f, own))
    }
}

fn js(s: &str) -> String {
    serde_json::Value::from(s).to_string()
}

/// How a module in `dir` imports `file`.
fn import_path(dir: &Path, file: &Path) -> String {
    let (mut from, mut to) = (dir.components().peekable(), file.components().peekable());
    while from.peek().is_some() && from.peek() == to.peek() {
        (from.next(), to.next());
    }
    let mut out: Vec<String> = from.map(|_| "..".to_owned()).collect();
    out.extend(to.map(|c| c.as_os_str().to_string_lossy().into_owned()));
    let out = out.join("/");
    if out.starts_with('.') {
        out
    } else {
        format!("./{out}")
    }
}

/// The dynamic parts of a pattern as a TypeScript array: their name, which part
/// of the path after `/api` they are, and 0 for `[id]`, 1 for `[...rest]`, 2 for
/// `[[...rest]]`.
fn params(pattern: &str) -> String {
    let segments = pattern.trim_start_matches("/api").split('/');
    let all = segments
        .filter(|s| !s.is_empty())
        .enumerate()
        .filter_map(|(i, s)| {
            let inner = |a: &str, b: &str| s.strip_prefix(a)?.strip_suffix(b).map(str::to_owned);
            let (name, kind) = inner("[[...", "]]")
                .map(|n| (n, 2))
                .or_else(|| inner("[...", "]").map(|n| (n, 1)))
                .or_else(|| inner("[", "]").map(|n| (n, 0)))?;
            Some(format!(
                "{{ name: {}, index: {i}, kind: {kind} }}",
                js(&name)
            ))
        });
    format!("[{}]", all.collect::<Vec<_>>().join(", "))
}

fn allow(methods: &[&str]) -> String {
    let has = |m: &str| methods.contains(&m);
    METHODS
        .into_iter()
        .filter(|m| has(m) || *m == "OPTIONS" || (*m == "HEAD" && has("GET")))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The imports and the table of the routes. Imports have names: scriptc does not
/// compile default ones.
fn table(dir: &Path, routes: &[Route<'_>]) -> String {
    let (mut imports, mut rows) = (String::new(), String::new());
    for (i, r) in routes.iter().enumerate() {
        let names: Vec<String> = (r.methods.iter())
            .map(|m| format!("{m} as r{i}_{m}"))
            .collect();
        let _ = writeln!(
            imports,
            "import {{ {} }} from {};",
            names.join(", "),
            js(&import_path(dir, r.source))
        );
        let _ = writeln!(
            rows,
            "const route{i} = addRoute({}, {}, {});",
            js(r.pattern),
            params(r.pattern),
            js(&allow(&r.methods))
        );
        for m in &r.methods {
            let _ = writeln!(
                rows,
                "route{i}.handlers.set({}, r{i}_{m} as unknown as Handler);",
                js(m)
            );
        }
    }
    format!(
        "{imports}
type Ctx = any;
type Handler = (request: Request, ctx: Ctx) => Response | Promise<Response>;
type PSpec = {{ name: string; index: number; kind: number }};
type Route = {{ params: PSpec[]; handlers: Map<string, Handler>; allow: string }};

const routes = new Map<string, Route>();
function addRoute(pattern: string, params: PSpec[], allow: string): Route {{
  const route: Route = {{ params, handlers: new Map<string, Handler>(), allow }};
  routes.set(pattern, route);
  return route;
}}

{rows}
"
    )
}

fn entry_source(dir: &Path, routes: &[Route<'_>]) -> String {
    format!(
        "// Generated by krate build for ssr.apiRuntime \"scriptc\". Do not edit.
import {{ createServer }} from 'node:http';
import type {{ IncomingMessage, ServerResponse }} from 'node:http';
{}{SERVER}",
        table(dir, routes)
    )
}

/// A program that calls each handler of a route, for a check of it alone.
fn check_source(dir: &Path, r: &Route<'_>) -> String {
    let route = Route {
        pattern: r.pattern,
        source: r.source,
        methods: r.methods.clone(),
    };
    format!(
        "// Generated by krate build. Do not edit.
{}
const probe = new Request('http://localhost/');
for (const route of routes.values()) {{
  for (const handler of route.handlers.values()) {{
    handler(probe, {{ params: {{}} }});
  }}
}}
",
        table(dir, &[route])
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_params_and_methods_of_a_route() {
        assert_eq!(params("/api/hello"), "[]");
        assert_eq!(
            params("/api/users/[id]/[...rest]"),
            "[{ name: \"id\", index: 1, kind: 0 }, { name: \"rest\", index: 2, kind: 1 }]"
        );
        assert_eq!(
            params("/api/[[...all]]"),
            "[{ name: \"all\", index: 0, kind: 2 }]"
        );
        assert_eq!(allow(&["GET", "POST"]), "GET, HEAD, POST, OPTIONS");
        assert_eq!(allow(&["DELETE"]), "DELETE, OPTIONS");
    }

    #[test]
    fn modules_are_imported_by_a_relative_path() {
        let p = |d: &str, f: &str| import_path(Path::new(d), Path::new(f));
        assert_eq!(
            p("/a/.krate/x", "/a/src/api/[id].ts"),
            "../../src/api/[id].ts"
        );
        assert_eq!(p("/a", "/a/b.ts"), "./b.ts");
    }

    /// A stand-in for scriptc: it finds a blocker in the lines of a route that
    /// say so, and its programs run their source on Node.
    #[cfg(unix)]
    const STAND_IN: &str = r#"#!/usr/bin/env node
const fs = require('fs'), path = require('path');
const [cmd, entry, ...rest] = process.argv.slice(2);
fs.appendFileSync(path.join(path.dirname(process.argv[1]), 'log'), cmd + ' ' + path.basename(entry) + '\n');
if (cmd === 'coverage') {
  const diagnostics = [];
  for (const [, m] of fs.readFileSync(entry, 'utf8').matchAll(/from "([^"]+)"/g)) {
    const file = path.join(path.dirname(entry), m);
    fs.readFileSync(file, 'utf8').split('\n').forEach((l, i) => {
      const c = l.indexOf('blocker');
      if (c >= 0) diagnostics.push({ code: 'SC9', severity: 'error', scope: 'reached', file, line: i + 1, column: c + 1, message: 'not yet', hint: 'rewrite it' });
    });
  }
  console.log('checking\n' + JSON.stringify({ schema: 'scriptc-diagnostics', schemaVersion: 1, success: !diagnostics.length, diagnostics }));
  process.exit(diagnostics.length ? 1 : 0);
}
fs.writeFileSync(rest[rest.indexOf('-o') + 1], '#!/bin/sh\n', { mode: 0o755 });
"#;

    #[cfg(unix)]
    #[test]
    fn routes_scriptc_rejects_stay_on_node() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("a directory");
        let root = tmp.path().join("site");
        let tool = tmp.path().join("scriptc");
        std::fs::write(&tool, STAND_IN).expect("a stand-in");
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).expect("a mode");
        let files = [
            (
                "good",
                "export function GET() { return new Response('a'); }",
            ),
            (
                "bad",
                "export function GET() {\n  return new Response('blocker');\n}",
            ),
            (
                "cookie",
                "import { cookies } from '@krate/runtime/server';\nexport function GET() {}",
            ),
            (
                "node",
                "export const runtime = 'nodejs';\nexport function GET() {}",
            ),
            ("all", "export default function () {}"),
        ];
        let mut routes = Vec::new();
        for (name, text) in files {
            let file = root.join(format!("src/api/{name}.ts"));
            write(&file, text.as_bytes()).expect("a route");
            routes.push((format!("/api/{name}"), file));
        }
        let resolver = ImportResolver::default();
        let options = |strict| Options {
            root: &root,
            routes: &routes,
            strict,
            resolver: &resolver,
            scriptc: Some(&tool),
        };
        let built = build(&options(false)).expect("a build");
        assert_eq!(built.routes, 1);
        let program = built.program.expect("a program");
        let said: Vec<(String, i64, bool)> = (built.warnings.iter())
            .map(|d| (d.file.clone(), d.line, d.is_warning()))
            .collect();
        let at = |f: &str, l| (format!("src/api/{f}.ts"), l, true);
        assert_eq!(said, [at("cookie", 1), at("all", 1), at("bad", 2)]);
        assert!(built.warnings.iter().all(|d| d.code.as_str() == ROUTE));

        let read = || std::fs::read_to_string(dir(&root).join("routes.json")).expect("a manifest");
        let m: serde_json::Value = serde_json::from_str(&read()).expect("JSON");
        assert_eq!(
            m["program"],
            *program.file_name().unwrap().to_string_lossy()
        );
        let runs = |p: &str| {
            let all = m["routes"].as_array().expect("routes");
            let r = all.iter().find(|r| r["pattern"] == p).expect("a route");
            r["runtime"].as_str().unwrap_or_default().to_owned()
        };
        assert_eq!(runs("/api/good"), "scriptc");
        for p in ["/api/bad", "/api/cookie", "/api/node", "/api/all"] {
            assert_eq!(runs(p), "node", "{p}");
        }
        let main = std::fs::read_to_string(dir(&root).join("main.ts")).expect("an entry");
        assert!(main.contains("import { GET as r0_GET } from \"../../src/api/good.ts\";"));
        assert!(!main.contains("bad.ts"));

        // A strict build stops, and a route scriptc cannot take needs no scriptc.
        let errors = build(&options(true)).err().expect("errors");
        assert_eq!(errors.len(), 3);
        assert!(errors.iter().all(|d| !d.is_warning()));
        let only = [routes[3].clone()];
        let none = build(&Options {
            routes: &only,
            scriptc: Some(Path::new("/nowhere")),
            ..options(true)
        });
        assert_eq!(none.expect("a build").routes, 0);
        assert!(!program.exists());
    }
}
