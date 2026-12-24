//! Server code for the engine in the server's own process (Opon), chosen with
//! `ssr.apiRuntime`, `ssr.middlewareRuntime` and `ssr.ssrRuntime`.
//!
//! It gets bundles of its own, with their packages in them: nothing is loaded
//! from node_modules there. What the engine cannot run is found here, from the
//! modules that ended up in a bundle, and is an error that names the import and
//! its place. `export const runtime = "nodejs"` in a page, a route, the
//! middleware or an action module leaves it to Node.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use krate_diag::{Diagnostic, Severity};
use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType};
use serde::{Deserialize, Serialize};

use crate::app::AppConfig;
use crate::bundler::{BundleOutput, BundleRequest, Platform};

/// The ending of a bundle for the engine: the server runs a bundle by it
/// (krate-serve, `embedded::BUNDLE_SUFFIX`).
pub const SUFFIX: &str = ".opon.mjs";

const UNSUPPORTED: &str = "KR7160";

/// Which server code runs on the engine unless it says otherwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Embedded {
    pub api: bool,
    pub middleware: bool,
    /// Pages rendered per request, and server actions.
    pub pages: bool,
}

/// An import that a bundle for the engine keeps.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Foreign {
    pub importer: String,
    pub spec: String,
    /// `import()`: it may never run.
    pub lazy: bool,
}

/// The built-in modules of Node that the engine has, and what they export
/// (krate-serve, `embedded/js/node.js`; a test there compares the two).
#[rustfmt::skip]
pub const BUILTINS: &[(&str, &[&str])] = &[
    ("assert", &["ok", "equal", "notEqual", "strictEqual", "notStrictEqual", "fail"]),
    ("async_hooks", &["AsyncLocalStorage", "AsyncResource", "executionAsyncId", "triggerAsyncId"]),
    ("buffer", &["Buffer", "Blob", "File", "atob", "btoa", "constants"]),
    ("crypto", &["createHash", "createHmac", "createCipheriv", "createDecipheriv", "getHashes", "hash", "hkdfSync", "pbkdf2Sync", "pbkdf2", "randomBytes", "randomFillSync", "randomInt", "randomUUID", "getRandomValues", "timingSafeEqual", "webcrypto", "subtle"]),
    ("events", &["once", "EventEmitter", "defaultMaxListeners"]),
    ("module", &["createRequire", "builtinModules"]),
    ("path", PATH),
    ("path/posix", PATH),
    ("perf_hooks", &["performance"]),
    ("process", &["env", "argv", "execArgv", "version", "versions", "release", "pid", "platform", "arch", "cwd", "getBuiltinModule", "nextTick", "uptime", "hrtime", "emitWarning", "exit", "stdout", "stderr", "on", "once", "off", "addListener", "removeListener", "removeAllListeners", "listenerCount"]),
    ("querystring", &["parse", "stringify", "escape", "unescape"]),
    ("string_decoder", &["StringDecoder"]),
    ("timers", &["setTimeout", "setInterval", "setImmediate", "clearTimeout", "clearInterval", "clearImmediate"]),
    ("timers/promises", &["setTimeout", "setImmediate"]),
    ("url", &["fileURLToPath", "pathToFileURL", "URL", "URLSearchParams"]),
    ("util", &["promisify", "inspect", "format", "inherits", "deprecate", "types", "TextEncoder", "TextDecoder"]),
    ("util/types", &["isPromise", "isDate", "isRegExp", "isMap", "isSet", "isUint8Array", "isTypedArray", "isArrayBuffer", "isAnyArrayBuffer", "isNativeError"]),
];

#[rustfmt::skip]
const PATH: &[&str] = &["sep", "delimiter", "isAbsolute", "normalize", "join", "resolve", "dirname", "basename", "extname", "relative", "posix"];

/// Globals of Node and the web that the engine does not have.
const MISSING: &[&str] = &[
    "Intl",
    "WebAssembly",
    "WebSocket",
    "EventSource",
    "BroadcastChannel",
    "MessageChannel",
    "Worker",
    "CompressionStream",
    "DecompressionStream",
    "__dirname",
    "__filename",
];

/// Whether a server module asks for Node: `export const runtime = "nodejs"`, or
/// `runtime: "nodejs"` in its exported `config`.
pub fn wants_node(file: &Path) -> bool {
    std::fs::read_to_string(file).is_ok_and(|src| says_node(&src, file))
}

fn says_node(src: &str, file: &Path) -> bool {
    if !src.contains("runtime") {
        return false;
    }
    let is_node = |e: &Expression<'_>| {
        let text = match e.get_inner_expression() {
            Expression::StringLiteral(s) => s.value.as_str().map(str::to_owned),
            Expression::TemplateLiteral(t) => {
                t.single_quasi().and_then(|q| q.as_str().map(str::to_owned))
            }
            _ => None,
        };
        text.is_some_and(|t| matches!(t.as_str(), "nodejs" | "node"))
    };
    let alloc = Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, src, source_type(file)).parse();
    ret.program.body.iter().any(|s| {
        let Statement::ExportDeclaration(d) = s else {
            return false;
        };
        let Declaration::VariableDeclaration(v) = &d.declaration else {
            return false;
        };
        v.declarations.iter().any(|d| {
            let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) else {
                return false;
            };
            match id.name.as_str() {
                "runtime" => is_node(init),
                "config" => match init.get_inner_expression() {
                    Expression::ObjectExpression(o) => o.properties.iter().any(|p| match p {
                        ObjectPropertyKind::ObjectProperty(p) => {
                            p.key.static_name().is_some_and(|n| n == "runtime") && is_node(&p.value)
                        }
                        _ => false,
                    }),
                    _ => false,
                },
                _ => false,
            }
        })
    })
}

fn source_type(file: &Path) -> SourceType {
    let t = SourceType::from_path(file).unwrap_or_default();
    // JSX in a .js file, as everywhere in a project.
    if t.is_typescript() {
        t
    } else {
        t.with_jsx(true)
    }
}

/// Makes a server request one for the engine.
pub(crate) fn request(cfg: &AppConfig, req: &mut BundleRequest) {
    req.platform = Platform::Embedded;
    req.external_packages = None;
    req.external
        .extend(cfg.server_external_packages.iter().cloned());
    for names in [&mut req.entry_names, &mut req.chunk_names] {
        *names = names.replace(".mjs", SUFFIX);
    }
    // The engine has the one file this reads, but no module of it.
    if let Some(helper) = req
        .virtual_modules
        .get_mut(crate::inline_actions::HELPER_MODULE)
    {
        *helper = helper.replace("import fs from \"node:fs\";\n", "").replace(
            "fs.readFileSync(",
            "process.getBuiltinModule(\"node:fs\").readFileSync(",
        );
    }
}

/// What a bundle was made for.
pub(crate) struct Owner<'a> {
    /// The name of its entry.
    pub entry: &'a str,
    /// The file that can ask for Node.
    pub file: &'a Path,
    /// It also has code for the browser in it.
    pub page: bool,
}

struct Module {
    path: PathBuf,
    /// The first owner whose bundle has it.
    owner: usize,
}

/// The errors of what the engine cannot run. Warnings go to the console.
pub(crate) fn check(
    cfg: &AppConfig,
    out: &BundleOutput,
    owners: &[Owner<'_>],
) -> Result<(), Vec<Diagnostic>> {
    let modules = modules_of(out, owners);
    let mut found = Vec::new();
    let mut told = BTreeSet::new();
    let runtime = krate_diag::paths::canonicalize(&cfg.runtime_dist).ok();
    let of_runtime = |path: &Path| {
        path.starts_with(&cfg.runtime_dist) || runtime.as_ref().is_some_and(|r| path.starts_with(r))
    };
    for f in &out.foreign {
        let importer = krate_frontend::resolve::file_of_module(&f.importer);
        let Some(m) = modules.get(importer) else {
            // Left out of the bundle.
            continue;
        };
        // The runtime does without them when it has to.
        if of_runtime(&m.path) || !told.insert((importer.to_owned(), f.spec.clone())) {
            continue;
        }
        let Some(source) = Source::read(&m.path) else {
            continue;
        };
        let owner = &owners[m.owner];
        let builtin = f.spec.strip_prefix("node:").unwrap_or(&f.spec);
        let known = BUILTINS.iter().find(|(name, _)| *name == builtin);
        let Some((_, names)) = known else {
            let what = if f.spec.ends_with(".node") {
                format!("{:?} is a native addon", f.spec)
            } else if krate_frontend::resolve::is_node_builtin(&f.spec) {
                format!("{:?} needs Node", f.spec)
            } else {
                format!("the package {:?} is not in the bundle", f.spec)
            };
            let mut d = source.at(cfg, source.specifier(&f.spec), &what, owner);
            // A package may only try it: then it finds out when it runs.
            if f.lazy && krate_frontend::resolve::in_node_modules(importer) {
                d = d.with_severity(Severity::Warning);
            }
            found.push(d);
            continue;
        };
        for (at, name) in source.uses(&f.spec) {
            if !names.contains(&name.as_str()) && name != "default" {
                let what = format!("{name} of {:?} needs Node", f.spec);
                found.push(source.at(cfg, at, &what, owner));
            }
        }
    }
    for m in modules.values() {
        let own = !krate_frontend::resolve::in_node_modules(&m.path.to_string_lossy());
        if own
            && !of_runtime(&m.path)
            && let Some(source) = Source::read(&m.path)
        {
            globals(cfg, &source, &owners[m.owner], &mut found);
        }
    }
    decorators(cfg, out, owners, &modules, &mut found);
    found.sort_by(|a, b| (&a.file, a.line, a.col).cmp(&(&b.file, b.line, b.col)));
    let (warnings, errors): (Vec<_>, Vec<_>) = found
        .into_iter()
        .partition(|d| d.severity == Severity::Warning);
    if !warnings.is_empty() {
        krate_diag::err!("{}", krate_diag::report::for_terminal(&cfg.root, &warnings));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// The files that are in the bundles, by path.
fn modules_of(out: &BundleOutput, owners: &[Owner<'_>]) -> BTreeMap<String, Module> {
    let mut modules = BTreeMap::new();
    for (owner, o) in owners.iter().enumerate() {
        let mut seen = BTreeSet::new();
        let mut stack: Vec<&str> = out
            .entry(o.entry)
            .map(|e| e.path.as_str())
            .into_iter()
            .collect();
        while let Some(path) = stack.pop() {
            if !seen.insert(path) {
                continue;
            }
            let Some(f) = out.file(path) else { continue };
            stack.extend(
                f.imports
                    .iter()
                    .chain(&f.dynamic_imports)
                    .map(String::as_str),
            );
            for id in &f.modules {
                let file = krate_frontend::resolve::file_of_module(id);
                if Path::new(file).is_absolute() {
                    modules.entry(file.to_owned()).or_insert_with(|| Module {
                        path: file.into(),
                        owner,
                    });
                }
            }
        }
    }
    modules
}

/// Decorators the bundler left in: the engine evaluates and forgets them.
fn decorators(
    cfg: &AppConfig,
    out: &BundleOutput,
    owners: &[Owner<'_>],
    modules: &BTreeMap<String, Module>,
    found: &mut Vec<Diagnostic>,
) {
    for f in &out.files {
        let left = std::str::from_utf8(&f.contents).is_ok_and(|code| {
            f.path.ends_with(".mjs") && first_decorator(code, SourceType::mjs()).is_some()
        });
        if !left {
            continue;
        }
        let mut place = None;
        for id in &f.modules {
            let Some(m) = modules.get(krate_frontend::resolve::file_of_module(id)) else {
                continue;
            };
            if let Some(source) = Source::read(&m.path)
                && let Some(at) = first_decorator(&source.text, source_type(&m.path))
            {
                place = Some((source, at, &owners[m.owner]));
                break;
            }
        }
        let what = "decorators are not run by the embedded engine";
        found.push(match place {
            Some((source, at, owner)) => source.at(cfg, at, what, owner),
            None => Diagnostic::error(format!("{}: {what}", f.path)).with_code(UNSUPPORTED),
        });
    }
}

fn first_decorator(code: &str, kind: SourceType) -> Option<u32> {
    struct First(Option<u32>);
    impl<'a> Visit<'a> for First {
        fn visit_decorator(&mut self, d: &Decorator<'a>) {
            self.0 = Some(self.0.map_or(d.span.start, |at| at.min(d.span.start)));
        }
    }
    if !code.contains('@') {
        return None;
    }
    let alloc = Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, code, kind).parse();
    let mut first = First(None);
    first.visit_program(&ret.program);
    first.0
}

/// Globals the engine does not have, in the project's own code.
fn globals(cfg: &AppConfig, source: &Source, owner: &Owner<'_>, found: &mut Vec<Diagnostic>) {
    let locale = ["toLocaleString", "toLocaleDateString", "toLocaleTimeString"];
    if !MISSING
        .iter()
        .chain(&locale)
        .any(|n| source.text.contains(n))
    {
        return;
    }
    let alloc = Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, &source.text, source_type(&source.path)).parse();
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&ret.program)
        .semantic;
    let mut names: BTreeMap<String, u32> = BTreeMap::new();
    for (name, references) in semantic.scoping().root_unresolved_references() {
        let name: &str = name.as_ref();
        if !MISSING.contains(&name) {
            continue;
        }
        let mut asked = false;
        let mut first = None;
        for r in references {
            let reference = semantic.scoping().get_reference(*r);
            if reference.is_type() {
                continue;
            }
            let node = reference.node_id();
            // `typeof X` looks before it uses it.
            asked |= matches!(
                semantic.nodes().parent_kind(node),
                AstKind::UnaryExpression(u) if u.operator == UnaryOperator::Typeof
            );
            let at = semantic.nodes().get_node(node).kind().span().start;
            first = Some(first.map_or(at, |f: u32| f.min(at)));
        }
        if let Some(at) = first.filter(|_| !asked) {
            names.insert(name.to_owned(), at);
        }
    }
    for (name, at) in names {
        // What a page does with the others is mostly for the browser.
        if owner.page && name != "Intl" {
            continue;
        }
        let d = source.at(
            cfg,
            at,
            &format!("{name} is not there on the embedded engine"),
            owner,
        );
        found.push(if owner.page {
            d.with_severity(Severity::Warning)
        } else {
            d
        });
    }
    let member = semantic.nodes().iter().find_map(|n| match n.kind() {
        AstKind::StaticMemberExpression(m) if locale.contains(&m.property.name.as_str()) => {
            Some((m.property.span.start, m.property.name.to_string()))
        }
        _ => None,
    });
    if let Some((at, name)) = member {
        let what = format!(
            "{name}() ignores its locale on the embedded engine, which has no Intl: numbers and dates come out plain"
        );
        found.push(
            source
                .at(cfg, at, &what, owner)
                .with_severity(Severity::Warning),
        );
    }
}

struct Source {
    path: PathBuf,
    text: String,
}

impl Source {
    fn read(path: &Path) -> Option<Source> {
        Some(Source {
            path: path.to_path_buf(),
            text: std::fs::read_to_string(path).ok()?,
        })
    }

    /// Where the quoted specifier is first.
    fn specifier(&self, spec: &str) -> u32 {
        ['"', '\'', '`']
            .iter()
            .filter_map(|q| self.text.find(&format!("{q}{spec}{q}")))
            .min()
            .unwrap_or(0) as u32
    }

    fn at(&self, cfg: &AppConfig, at: u32, what: &str, owner: &Owner<'_>) -> Diagnostic {
        let before = &self.text[..(at as usize).min(self.text.len())];
        let line = before.matches('\n').count();
        let col = before.rsplit('\n').next().unwrap_or("").chars().count();
        let rel = |p: &Path| {
            let p = p.strip_prefix(&cfg.root).unwrap_or(p);
            p.to_string_lossy().replace('\\', "/")
        };
        Diagnostic::error(what)
            .with_code(UNSUPPORTED)
            .with_span(
                self.path.to_string_lossy().into_owned(),
                line as i64 + 1,
                col as i64 + 1,
            )
            .with_source(self.text.lines().nth(line).unwrap_or_default().to_owned())
            .with_hint(format!(
                "add export const runtime = \"nodejs\" to {} to run it in Node, or do without it",
                rel(owner.file)
            ))
    }

    /// The names this module takes from a built-in, with their places.
    fn uses(&self, spec: &str) -> Vec<(u32, String)> {
        let alloc = Allocator::default();
        let ret = oxc_parser::Parser::new(&alloc, &self.text, source_type(&self.path)).parse();
        let semantic = SemanticBuilder::new()
            .with_build_nodes(true)
            .build(&ret.program)
            .semantic;
        let mut uses = Uses {
            spec,
            semantic: &semantic,
            found: Vec::new(),
        };
        uses.visit_program(&ret.program);
        uses.found
    }
}

struct Uses<'s, 'a> {
    spec: &'s str,
    semantic: &'s Semantic<'a>,
    found: Vec<(u32, String)>,
}

impl<'a> Uses<'_, 'a> {
    fn is_required(&self, e: &Expression<'a>) -> bool {
        matches!(e.get_inner_expression(), Expression::CallExpression(c)
            if matches!(&c.callee, Expression::Identifier(i) if i.name.ends_with("require"))
                && matches!(c.arguments.first(), Some(Argument::StringLiteral(s))
                    if s.value.as_str() == Some(self.spec)))
    }

    /// What is read of a variable that holds the module.
    fn members(&mut self, id: &BindingIdentifier<'a>) {
        let Some(symbol) = id.symbol_id.get() else {
            return;
        };
        for r in self.semantic.scoping().get_resolved_references(symbol) {
            if let AstKind::StaticMemberExpression(m) =
                self.semantic.nodes().parent_kind(r.node_id())
            {
                self.found
                    .push((m.property.span.start, m.property.name.to_string()));
            }
        }
    }

    fn pattern(&mut self, p: &BindingPattern<'a>) {
        match p {
            BindingPattern::BindingIdentifier(id) => self.members(id),
            BindingPattern::ObjectPattern(o) => {
                for p in &o.properties {
                    let name = p.key.static_name();
                    if let Some(name) = name.as_ref().and_then(|n| n.as_str()) {
                        self.found.push((p.span.start, name.to_owned()));
                    }
                }
            }
            _ => {}
        }
    }
}

impl<'a> Visit<'a> for Uses<'_, 'a> {
    fn visit_import_declaration(&mut self, d: &ImportDeclaration<'a>) {
        if d.source.value.as_str() != Some(self.spec) || d.import_kind.is_type() {
            return;
        }
        for s in d.specifiers.iter().flatten() {
            match s {
                ImportDeclarationSpecifier::ImportSpecifier(s) if !s.import_kind.is_type() => {
                    self.found
                        .push((s.span.start, s.imported.name().to_string()));
                    if s.imported.name() == "default" {
                        self.members(&s.local);
                    }
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => self.members(&s.local),
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => self.members(&s.local),
                _ => {}
            }
        }
    }

    fn visit_export_from_declaration(&mut self, d: &ExportFromDeclaration<'a>) {
        if d.source.value.as_str() == Some(self.spec) && !d.export_kind.is_type() {
            for s in &d.specifiers {
                self.found.push((s.span.start, s.local.name().to_string()));
            }
        }
    }

    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if d.init.as_ref().is_some_and(|e| self.is_required(e)) {
            self.pattern(&d.id);
        }
        walk::walk_variable_declarator(self, d);
    }

    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        if self.is_required(&m.object) {
            self.found
                .push((m.property.span.start, m.property.name.to_string()));
        }
        walk::walk_static_member_expression(self, m);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modules_that_ask_for_node() {
        let node = |src: &str| says_node(src, Path::new("a.ts"));
        assert!(node("export const runtime = 'nodejs';"));
        assert!(node("export const runtime = \"nodejs\" as const;"));
        assert!(node(
            "export const config = { matcher: [], runtime: `nodejs` };"
        ));
        for src in [
            "const runtime = 'nodejs';",
            "export const runtime = 'edge';",
            "// export const runtime = 'nodejs'\nexport const x = 1;",
        ] {
            assert!(!node(src), "{src}");
        }
    }

    #[test]
    fn names_taken_from_a_built_in() {
        let uses = |text: &str| {
            let s = Source {
                path: "a.ts".into(),
                text: text.into(),
            };
            let names = s.uses("crypto").into_iter().map(|(_, n)| n);
            names.collect::<Vec<_>>().join(",")
        };
        assert_eq!(
            uses("import { a, type B, c as d } from 'crypto'; d;"),
            "a,c"
        );
        assert_eq!(uses("import x from 'crypto'; x.a(); x.b;"), "a,b");
        assert_eq!(
            uses("import * as x from 'crypto'; { const x = 1; } x.a;"),
            "a"
        );
        assert_eq!(uses("const { a, b: c } = require('crypto');"), "a,b");
        assert_eq!(
            uses("var x = __require('crypto'); x.a; require('crypto').b;"),
            "a,b"
        );
        assert_eq!(uses("import x from 'other'; x.a;"), "");
    }

    #[test]
    fn decorators_are_found() {
        let at = |src| first_decorator(src, SourceType::ts());
        assert_eq!(at("class A { @b c() {} }"), Some(10));
        assert_eq!(at("const a = '@b'; // @c"), None);
    }
}
