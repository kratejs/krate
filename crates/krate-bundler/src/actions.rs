//! Server actions at build time (Go's build/actions.go and
//! bundler/action_rewrite.go): discovery of `"use server"` modules and their
//! ids, and the stand-in modules that replace them everywhere but on the
//! server. At build time an action import folds to its endpoint URL (what a
//! `<form action={save}>` renders); in client bundles it is the runtime's
//! proxy (`__krateAction(id)`), which posts to the endpoint. Server page
//! bundles hold the action itself, marked with its id and URL. The bundles
//! the endpoint runs are in `.krate/actions/`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::SourceType;
use serde::Serialize;
use sha2::{Digest, Sha256};

/// One server action (Go's ActionInfo).
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct ActionInfo {
    pub id: String,
    pub export: String,
    pub source: String,
}

/// Go's inlineaction.ID.
pub fn action_id(rel: &str, export: &str) -> String {
    let mut h = Sha256::new();
    h.update(format!("krate:action:v1:{}\0{export}", rel.replace('\\', "/")).as_bytes());
    let sum = h.finalize();
    let hex: String = sum[..9].iter().map(|b| format!("{b:02x}")).collect();
    format!("a{hex}")
}

const SKIP_DIRS: &[&str] = &["node_modules", ".git", ".krate", "dist", "public", "vendor"];

/// Whether a file is a source the action discovery reads.
pub fn is_action_source(p: &Path) -> bool {
    is_source_file(p)
        && !p
            .components()
            .any(|c| SKIP_DIRS.contains(&c.as_os_str().to_string_lossy().as_ref()))
}

fn is_source_file(p: &Path) -> bool {
    matches!(
        p.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("tsx" | "ts" | "mts" | "jsx" | "js" | "mjs" | "cjs")
    )
}

fn source_type(path: &str) -> SourceType {
    SourceType::from_path(path)
        .unwrap_or_default()
        .with_jsx(true)
}

/// Where a "use server" directive sits in a module.
enum Directive {
    First,
    Misplaced,
    None,
}

/// Go's useServerDirective: a module-level "use server" string statement.
fn module_directive(prog: &Program<'_>) -> Directive {
    for d in &prog.directives {
        if d.directive.trim() == "use server" {
            return Directive::First;
        }
    }
    for (i, s) in prog.body.iter().enumerate() {
        if let Statement::ExpressionStatement(e) = s
            && let Expression::StringLiteral(l) = &e.expression
            && l.value.as_str().unwrap_or("").trim() == "use server"
        {
            return if i == 0 && prog.directives.is_empty() {
                Directive::First
            } else {
                Directive::Misplaced
            };
        }
    }
    Directive::None
}

fn body_is_use_server(body: Option<&FunctionBody<'_>>) -> bool {
    body.is_some_and(|b| {
        b.directives
            .first()
            .is_some_and(|d| d.directive.trim().trim_matches(['"', '\'']) == "use server")
    })
}

/// Finds inline actions in source order without descending into one.
struct InlineFinder {
    names: Vec<String>,
}

impl<'a> Visit<'a> for InlineFinder {
    fn visit_function(&mut self, f: &Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
        if body_is_use_server(f.body.as_deref()) {
            let name = if f.r#type == FunctionType::FunctionDeclaration {
                f.id.as_ref()
                    .map(|i| i.name.to_string())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            self.names.push(name);
            return;
        }
        walk::walk_function(self, f, flags);
    }

    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        if matches!(&f.body, ArrowFunctionBody::FunctionBody(b) if body_is_use_server(Some(b))) {
            self.names.push(String::new());
            return;
        }
        walk::walk_arrow_function_expression(self, f);
    }
}

/// Literals, objects, arrays, templates and classes are never callable
/// (Go's neverCallable).
fn never_callable(e: &Expression<'_>) -> bool {
    match e {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::TemplateLiteral(_)
        | Expression::ObjectExpression(_)
        | Expression::ArrayExpression(_)
        | Expression::ClassExpression(_) => true,
        Expression::ParenthesizedExpression(p) => never_callable(&p.expression),
        _ => false,
    }
}

/// Go's parseActionExports, names only: every export of a module-level
/// "use server" file.
pub fn action_exports(src: &str, rel: &str) -> Result<Vec<String>, String> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, source_type(rel)).parse();
    if ret.diagnostics.has_errors() {
        return Err(format!("{rel}: the module does not parse"));
    }
    let not_fn = |what: &str, name: &str| {
        format!(
            "{rel}: server action module exports {what} {}; every export must be a function",
            serde_json::to_string(name).unwrap_or_default()
        )
    };
    let mut out: Vec<String> = Vec::new();
    let mut add = |n: String| {
        if !out.contains(&n) {
            out.push(n);
        }
    };
    for s in &ret.program.body {
        match s {
            Statement::ExportAllDeclaration(_) => {
                return Err(format!(
                    "{rel}: a \"use server\" module cannot use `export *` or `export * as`"
                ));
            }
            Statement::ExportDeclaration(d) => match &d.declaration {
                Declaration::FunctionDeclaration(f) => add(f
                    .id
                    .as_ref()
                    .map_or("default".into(), |i| i.name.to_string())),
                Declaration::VariableDeclaration(v) => {
                    for decl in &v.declarations {
                        let BindingPattern::BindingIdentifier(id) = &decl.id else {
                            return Err(format!(
                                "{rel}: server action module exports a destructured binding; every export must be a named function"
                            ));
                        };
                        // Where the module runs is no action.
                        if id.name == "runtime"
                            && matches!(
                                decl.init.as_ref().map(|e| e.get_inner_expression()),
                                Some(Expression::StringLiteral(_))
                            )
                        {
                            continue;
                        }
                        if decl.init.as_ref().is_some_and(never_callable) {
                            return Err(not_fn("non-function", &id.name));
                        }
                        add(id.name.to_string());
                    }
                }
                Declaration::ClassDeclaration(c) => {
                    let n =
                        c.id.as_ref()
                            .map(|i| i.name.to_string())
                            .unwrap_or_default();
                    return Err(not_fn("the class", &n));
                }
                Declaration::TSTypeAliasDeclaration(_) | Declaration::TSInterfaceDeclaration(_) => {
                }
                _ => {
                    return Err(format!(
                        "{rel}: server action module exports a non-function declaration"
                    ));
                }
            },
            Statement::ExportNamedDeclaration(d) => {
                if d.export_kind.is_type() {
                    continue;
                }
                for spec in d.specifiers.iter().filter(|s| !s.export_kind.is_type()) {
                    add(spec.exported.name().to_string());
                }
            }
            Statement::ExportFromDeclaration(d) => {
                if d.export_kind.is_type() {
                    continue;
                }
                for spec in d.specifiers.iter().filter(|s| !s.export_kind.is_type()) {
                    add(spec.exported.name().to_string());
                }
            }
            Statement::ExportDefaultDeclaration(d) => match &d.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                    let n =
                        c.id.as_ref()
                            .map(|i| i.name.to_string())
                            .unwrap_or_default();
                    return Err(not_fn("the class", &n));
                }
                ExportDefaultDeclarationKind::FunctionDeclaration(_) => add("default".into()),
                ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => {}
                k => {
                    if let Some(e) = k.as_expression()
                        && never_callable(e)
                    {
                        return Err(not_fn("a non-function default", "default"));
                    }
                    add("default".into());
                }
            },
            _ => {}
        }
    }
    if out.is_empty() {
        return Err(format!(
            "server action file {rel} has \"use server\" but exports no functions"
        ));
    }
    Ok(out)
}

/// The inline action exports of a file (Go's Hoist naming:
/// inline_<index>[_<declared name>]).
pub fn inline_exports(src: &str, rel: &str) -> Vec<String> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, source_type(rel)).parse();
    if ret.diagnostics.has_errors() {
        return Vec::new();
    }
    let mut f = InlineFinder { names: Vec::new() };
    f.visit_program(&ret.program);
    f.names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let suffix: String = name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            if suffix.is_empty() {
                format!("inline_{i}")
            } else {
                format!("inline_{i}_{suffix}")
            }
        })
        .collect()
}

/// A source file with server actions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionModule {
    pub abs: PathBuf,
    /// The path from the project root, with `/`.
    pub rel: String,
    /// Export names and action ids, in source order.
    pub exports: Vec<(String, String)>,
    /// Inline actions (functions whose body starts with "use server") of a
    /// file that is not itself a `"use server"` module.
    pub inline: bool,
}

/// Go's discoverActionSources and parseActionExports: every file with
/// server actions, sorted by path. A `"use server"` directive that is not
/// the first statement is an error.
pub fn discover(root: &Path, out_dir: &Path) -> Result<Vec<ActionModule>, String> {
    let out_abs = if out_dir.is_absolute() {
        out_dir.to_path_buf()
    } else {
        root.join(out_dir)
    };
    let mut files = Vec::new();
    walk_dir(root, &out_abs, &mut files);
    files.sort();
    let mut out = Vec::new();
    let mut misplaced = Vec::new();
    for abs in files {
        let Ok(src) = std::fs::read_to_string(&abs) else {
            continue;
        };
        crate::jsx_depth::check(&abs, &src)?;
        if !src.contains("use server") {
            continue;
        }
        let rel = abs
            .strip_prefix(root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, &src, source_type(&rel)).parse();
        let directive = if !ret.diagnostics.has_errors() {
            module_directive(&ret.program)
        } else {
            Directive::None
        };
        let (names, inline) = match directive {
            Directive::First => (action_exports(&src, &rel)?, false),
            Directive::Misplaced => {
                misplaced.push(abs.to_string_lossy().into_owned());
                continue;
            }
            Directive::None => (inline_exports(&src, &rel), true),
        };
        if names.is_empty() {
            continue;
        }
        let exports = names
            .into_iter()
            .map(|n| {
                let id = action_id(&rel, &n);
                (n, id)
            })
            .collect();
        out.push(ActionModule {
            abs,
            rel,
            exports,
            inline,
        });
    }
    if !misplaced.is_empty() {
        return Err(format!(
            "\"use server\" must be the first statement in {}",
            misplaced.join(", ")
        ));
    }
    Ok(out)
}

/// Go's ListActions: every action of the project, sorted by source and
/// export.
pub fn list_actions(root: &Path, out_dir: &Path) -> Result<Vec<ActionInfo>, String> {
    let mut out: Vec<ActionInfo> = discover(root, out_dir)?
        .into_iter()
        .flat_map(|m| {
            let source = m.rel;
            m.exports.into_iter().map(move |(export, id)| ActionInfo {
                id,
                export,
                source: source.clone(),
            })
        })
        .collect();
    out.sort_by(|a, b| (&a.source, &a.export).cmp(&(&b.source, &b.export)));
    Ok(out)
}

fn walk_dir(dir: &Path, out_abs: &Path, files: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else {
            continue;
        };
        if ft.is_dir() {
            let name = e.file_name();
            if SKIP_DIRS.contains(&name.to_string_lossy().as_ref()) || p == out_abs {
                continue;
            }
            walk_dir(&p, out_abs, files);
        } else if is_source_file(&p) {
            files.push(p);
        }
    }
}

/// The `"use server"` modules of a build, by source path: what replaces
/// their imports outside the server.
#[derive(Clone, Debug, Default)]
pub struct ActionRegistry {
    modules: BTreeMap<String, ActionModule>,
    /// Files with inline actions, by path (as written and canonical).
    inline: BTreeMap<String, std::sync::Arc<InlineModule>>,
    base_path: String,
    /// Inline actions that cannot be hoisted or sealed (KR7001).
    errors: Vec<krate_diag::Diagnostic>,
}

/// A file with inline actions and their hoisting.
#[derive(Clone, Debug)]
pub struct InlineModule {
    pub rel: String,
    /// The file as read when the build started (the edits apply to it).
    pub source: String,
    pub hoisted: crate::inline_actions::Hoisted,
    /// The generated action module's id in the action bundle.
    pub module_id: String,
}

impl ActionRegistry {
    /// The registry of the module-level actions among `modules` (inline
    /// actions stay in their files).
    pub fn new(modules: &[ActionModule], base_path: &str) -> Self {
        let mut by_path = BTreeMap::new();
        let mut inline = BTreeMap::new();
        let mut errors = Vec::new();
        for m in modules {
            let abs = m.abs.to_string_lossy().into_owned();
            let real = krate_diag::paths::canonicalize(&m.abs)
                .ok()
                .map(|r| r.to_string_lossy().into_owned());
            if !m.inline {
                by_path.insert(abs, m.clone());
                if let Some(r) = real {
                    by_path.insert(r, m.clone());
                }
                continue;
            }
            let Ok(source) = std::fs::read_to_string(&m.abs) else {
                continue;
            };
            match crate::inline_actions::hoist(&abs, &m.rel, &source) {
                Ok(Some(hoisted)) => {
                    errors.extend(hoisted.eval_errors(&m.rel));
                    let ext = if m.rel.ends_with(".ts") || m.rel.ends_with(".mts") {
                        "ts"
                    } else {
                        "tsx"
                    };
                    let dir = m.abs.parent().unwrap_or(Path::new("/"));
                    let stem = m
                        .abs
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    // Beside its file, so imports resolve as written.
                    let module_id = dir
                        .join(format!("{stem}.__krate_inline_actions__.{ext}"))
                        .to_string_lossy()
                        .into_owned();
                    let im = std::sync::Arc::new(InlineModule {
                        rel: m.rel.clone(),
                        source,
                        hoisted,
                        module_id,
                    });
                    inline.insert(abs, im.clone());
                    if let Some(r) = real {
                        inline.insert(r, im);
                    }
                }
                Ok(None) => {}
                Err(d) => errors.extend(d),
            }
        }
        ActionRegistry {
            modules: by_path,
            inline,
            base_path: base_path.trim_end_matches('/').to_owned(),
            errors,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.modules.is_empty() && self.inline.is_empty()
    }

    /// Whether `path` is a `"use server"` module or a file with inline
    /// actions.
    pub fn has(&self, path: &str) -> bool {
        self.modules.contains_key(path) || self.inline.contains_key(path)
    }

    /// Whether an action file lies under directory `dir` (a removed
    /// directory is reported without its files).
    pub fn has_under(&self, dir: &str) -> bool {
        let dir = Path::new(dir);
        self.modules
            .keys()
            .chain(self.inline.keys())
            .any(|k| Path::new(k) != dir && Path::new(k).starts_with(dir))
    }

    /// The action ids, sorted (what a dev server compares to see whether
    /// the set changed).
    pub fn ids(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .modules()
            .into_iter()
            .flat_map(|m| m.exports.iter().map(|(_, id)| id.clone()))
            .chain(
                self.inline_modules()
                    .into_iter()
                    .flat_map(|m| m.hoisted.actions.iter().map(|a| a.id.clone())),
            )
            .collect();
        out.sort();
        out
    }

    /// Inline actions that cannot be hoisted or sealed (KR7001).
    pub fn errors(&self) -> &[krate_diag::Diagnostic] {
        &self.errors
    }

    /// The files with inline actions, each once, sorted by path.
    pub fn inline_modules(&self) -> Vec<&std::sync::Arc<InlineModule>> {
        let mut seen = std::collections::BTreeSet::new();
        let mut out: Vec<_> = self
            .inline
            .values()
            .filter(|m| seen.insert(&m.rel))
            .collect();
        out.sort_by(|a, b| a.rel.cmp(&b.rel));
        out
    }

    /// `src` (the file at `path`) with its inline actions replaced for
    /// `mode`; None when it has none, or `src` is not the file the build
    /// hoisted (already rewritten).
    pub fn inline_text(
        &self,
        path: &str,
        src: &str,
        mode: crate::inline_actions::Mode<'_>,
    ) -> Option<String> {
        let m = self.inline.get(path)?;
        (m.source == src).then(|| m.hoisted.rewrite(src, mode, &self.base_path))
    }

    /// KR7001 for the inline actions of a module an island bundles for the
    /// browser (Go's hoistIslandInlineActions): an action that captures
    /// component values has no server render to seal them in.
    pub fn island_errors(&self, path: &str, src: &str) -> Vec<krate_diag::Diagnostic> {
        let Some(m) = self.inline.get(path).filter(|m| m.source == src) else {
            return Vec::new();
        };
        m.hoisted
            .actions
            .iter()
            .filter(|a| !a.captures.is_empty())
            .take(1)
            .map(|a| {
                krate_diag::Diagnostic::error(format!(
                    "this inline server action uses {} from the component, but the component runs in a client island (it renders a React package component), so the value cannot be sealed on the server",
                    a.captures.join(", ")
                ))
                .with_code("KR7001")
                .with_span(m.rel.as_str(), a.line as i64, a.col as i64)
                .with_hint("move the action into a module whose first statement is \"use server\" and pass the values as form fields, or keep the React package component in its own \"use client\" module")
            })
            .collect()
    }

    /// The site's base path.
    pub fn base_path(&self) -> &str {
        &self.base_path
    }

    /// The action module at `path`, if it is one.
    pub fn get(&self, path: &str) -> Option<&ActionModule> {
        self.modules.get(path)
    }

    /// Go's actionURL.
    pub fn url(&self, id: &str) -> String {
        format!("{}/__krate/action/{id}", self.base_path)
    }

    /// The module that stands in for `m` at build time: every export is
    /// its endpoint URL, so `<form action={save}>` renders the URL.
    pub fn url_module(&self, m: &ActionModule) -> String {
        let mut out = String::new();
        for (name, id) in &m.exports {
            let url = serde_json::to_string(&self.url(id)).unwrap_or_default();
            export_line(&mut out, name, &url);
        }
        out
    }

    /// The module that stands in for `m` in page and island bundles: every
    /// export is the runtime's proxy, imported from `runtime` (a module
    /// that exports `__krateAction`).
    pub fn proxy_module(&self, m: &ActionModule, runtime: &str) -> String {
        let mut out = format!(
            "import {{ __krateAction as __krateActionProxy }} from {};\n",
            serde_json::to_string(runtime).unwrap_or_default()
        );
        for (name, id) in &m.exports {
            let call = format!(
                "/* @__PURE__ */ __krateActionProxy({})",
                serde_json::to_string(id).unwrap_or_default()
            );
            export_line(&mut out, name, &call);
        }
        out
    }

    /// The modules, each once, sorted by path.
    pub fn modules(&self) -> Vec<&ActionModule> {
        let mut seen = std::collections::BTreeSet::new();
        let mut out: Vec<&ActionModule> = self
            .modules
            .values()
            .filter(|m| seen.insert(&m.rel))
            .collect();
        out.sort_by(|a, b| a.rel.cmp(&b.rel));
        out
    }
}

/// Puts the proxies of the build's action modules in a bundle in place of
/// their files (page and island bundles).
pub(crate) fn add_proxies(req: &mut crate::bundler::BundleRequest, cfg: &crate::app::AppConfig) {
    let Some(reg) = cfg.actions.as_ref().filter(|r| !r.is_empty()) else {
        return;
    };
    let runtime = crate::app::action_runtime(cfg);
    for (path, m) in &reg.modules {
        req.virtual_modules
            .insert(path.clone(), reg.proxy_module(m, &runtime));
    }
}

/// The module that marks the exports of `"use server"` modules on the server.
pub(crate) const SERVER_MODULE: &str = "krate:server-action";

const SERVER_JS: &str = r#"
function reference(fn, id, bound) {
  const url = BASE + "/__krate/action/" + id;
  return Object.defineProperties(fn, {
    actionUrl: { value: url },
    $$krateAction: { value: id },
    $$krateBound: { value: bound },
    bind: {
      value(self, ...args) {
        return reference(Function.prototype.bind.call(fn, self, ...args), id, bound.concat(args));
      },
    },
    toString: { value: () => url },
  });
}

export function __krateServerActions(exports, ids) {
  for (const [name, id] of Object.entries(ids)) {
    const fn = exports[name];
    // A function another action module exported first keeps its id.
    if (typeof fn === "function" && !fn.$$krateAction && Object.isExtensible(fn)) reference(fn, id, []);
  }
}
"#;

impl ActionRegistry {
    /// Appended to the `"use server"` module at `path` in server bundles:
    /// its functions stay as written, so a server component that calls one
    /// runs it, and carry what a form or a client component needs to call
    /// them from the browser (the marks of the browser's proxies).
    pub(crate) fn server_marks(&self, path: &str) -> Option<String> {
        let m = self.modules.get(path)?;
        let file = Path::new(path).file_name()?.to_str()?;
        let ids: BTreeMap<&str, &str> = m
            .exports
            .iter()
            .map(|(name, id)| (name.as_str(), id.as_str()))
            .collect();
        Some(format!(
            "\nimport * as __krateActionExports from {};\nimport {{ __krateServerActions }} from {SERVER_MODULE:?};\n__krateServerActions(__krateActionExports, {});\n",
            serde_json::to_string(&format!("./{file}")).unwrap_or_default(),
            serde_json::to_string(&ids).unwrap_or_default(),
        ))
    }

    /// The source of [`SERVER_MODULE`].
    pub(crate) fn server_source(&self) -> String {
        format!(
            "const BASE = {};\n{SERVER_JS}",
            serde_json::to_string(&self.base_path).unwrap_or_default()
        )
    }
}

/// The Preact and React islands a server bundle renders keep the proxies:
/// their code is the browser's.
pub(crate) fn add_island_proxies(
    req: &mut crate::bundler::BundleRequest,
    cfg: &crate::app::AppConfig,
) {
    let Some(reg) = cfg.actions.as_ref().filter(|r| !r.is_empty()) else {
        return;
    };
    let runtime = crate::app::action_runtime(cfg);
    for (path, m) in &reg.modules {
        for ctx in ["preact", "react"] {
            req.virtual_modules.insert(
                format!("{path}?krate-ctx={ctx}"),
                reg.proxy_module(m, &runtime),
            );
        }
    }
}

fn export_line(out: &mut String, name: &str, value: &str) {
    use std::fmt::Write;
    if name == "default" {
        let _ = writeln!(out, "export default {value};");
    } else if is_identifier(name) {
        let _ = writeln!(out, "export const {name} = {value};");
    } else {
        // A string export name (`export { a as "x-y" }`).
        let n = out.len();
        let quoted = serde_json::to_string(name).unwrap_or_default();
        let _ = writeln!(
            out,
            "const __krate_{n} = {value};\nexport {{ __krate_{n} as {quoted} }};"
        );
    }
}

fn is_identifier(s: &str) -> bool {
    let mut c = s.chars();
    c.next()
        .is_some_and(|f| f.is_alphabetic() || f == '_' || f == '$')
        && c.all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '$')
}

/// The directory of server action bundles and their manifest, relative to
/// the output directory (server-only, like the other `.krate` output).
pub const ACTIONS_DIR: &str = ".krate/actions";

/// Go's minActionSecretLen and actionSecretEnv.
const MIN_SECRET_LEN: usize = 16;
const SECRET_ENV: &str = "KRATE_ACTION_SECRET";

/// One entry of `.krate/actions/manifest.json` (Go's actionEntry).
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct ManifestEntry {
    pub id: String,
    pub export: String,
    /// The bundle, relative to the actions directory.
    pub file: String,
    pub source: String,
    /// A hoisted inline action; `captures` names the sealed values it
    /// receives first.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub inline: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub captures: Vec<String>,
}

/// Bundles every `"use server"` module into `.krate/actions` and
/// writes the manifest the server's action endpoint reads. The key that
/// seals bound arguments is in the manifest unless `KRATE_ACTION_SECRET`
/// supplies it (Go's prepareActions).
pub fn build_action_bundles(
    cfg: &crate::app::AppConfig,
    compiler: &std::sync::Arc<crate::client::ClientCompiler>,
    bundler: &dyn crate::bundler::Bundler,
    tiers: &std::sync::Arc<crate::tiers::TierAnalyzer>,
) -> Result<Vec<ManifestEntry>, Vec<krate_diag::Diagnostic>> {
    use krate_diag::Diagnostic;
    let dir = cfg.out_dir.join(ACTIONS_DIR);
    let Some(reg) = cfg.actions.as_ref().filter(|r| !r.is_empty()) else {
        if cfg.publish {
            let _ = std::fs::remove_dir_all(&dir);
        }
        return Ok(Vec::new());
    };
    let _ = std::fs::remove_dir_all(&dir);
    let mods = reg.modules();
    let names: Vec<String> = mods
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let stem = Path::new(&m.rel)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let stem: String = stem
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '-'
                    }
                })
                .collect();
            format!("{stem}{i}")
        })
        .collect();
    let inline = reg.inline_modules();
    let inline_names: Vec<String> = (0..inline.len()).map(|i| format!("inline{i}")).collect();
    // Each entry with its module, the file it is from, and whether the engine
    // in the server runs it.
    let runs_here = |file: &Path| cfg.embedded.pages && !crate::embedded::wants_node(file);
    let files: Vec<PathBuf> = inline.iter().map(|m| cfg.root.join(&m.rel)).collect();
    let mut list: Vec<(&String, String, &Path, bool)> = Vec::new();
    for (m, name) in mods.iter().zip(&names) {
        let module = m.abs.to_string_lossy().into_owned();
        list.push((name, module, &m.abs, runs_here(&m.abs)));
    }
    for ((m, name), file) in inline.iter().zip(&inline_names).zip(&files) {
        list.push((name, m.module_id.clone(), file, runs_here(file)));
    }
    let mut paths: BTreeMap<String, String> = BTreeMap::new();
    for here in [false, true] {
        let group: Vec<_> = list.iter().filter(|e| e.3 == here).collect();
        if group.is_empty() {
            continue;
        }
        let mut req = crate::server::server_request(cfg, compiler);
        req.resolve_hook = Some(std::sync::Arc::new(crate::app::AliasHook::new(
            tiers.clone(),
        )));
        req.entry_names = "[name]-[hash].mjs".into();
        if here {
            crate::embedded::request(cfg, &mut req);
        }
        for m in &inline {
            req.virtual_modules
                .insert(m.module_id.clone(), m.hoisted.module.clone());
        }
        for (name, module, _, _) in &group {
            req.entries.push(crate::bundler::EntryPoint {
                name: (*name).clone(),
                module: module.clone(),
            });
        }
        let cache_name = if here {
            "server-actions-opon"
        } else {
            "server-actions"
        };
        let out = crate::app::bundle_cached(cfg, cache_name, &req, bundler, compiler)?;
        if here {
            let owners: Vec<_> = group
                .iter()
                .map(|(name, _, file, _)| crate::embedded::Owner {
                    entry: name,
                    file,
                    page: false,
                })
                .collect();
            crate::embedded::check(cfg, &out, &owners)?;
        }
        for f in &out.files {
            let contents = crate::app::server_file(cfg, &f.path, &f.contents);
            crate::app::write_file(&dir.join(&f.path), &contents)?;
        }
        for (name, ..) in &group {
            if let Some(e) = out.entry(name) {
                paths.insert((*name).clone(), e.path.clone());
            }
        }
    }
    let mut entries = Vec::new();
    for (m, name) in mods.iter().zip(&names) {
        let file = paths.get(name).ok_or_else(|| {
            vec![Diagnostic::error(format!(
                "no server action bundle for {}",
                m.rel
            ))]
        })?;
        for (export, id) in &m.exports {
            entries.push(ManifestEntry {
                id: id.clone(),
                export: export.clone(),
                file: file.clone(),
                source: m.rel.clone(),
                inline: false,
                captures: Vec::new(),
            });
        }
    }
    for (m, name) in inline.iter().zip(&inline_names) {
        let file = paths.get(name).ok_or_else(|| {
            vec![Diagnostic::error(format!(
                "no server action bundle for the inline actions of {}",
                m.rel
            ))]
        })?;
        for a in &m.hoisted.actions {
            entries.push(ManifestEntry {
                id: a.id.clone(),
                export: a.export.clone(),
                file: file.clone(),
                source: m.rel.clone(),
                inline: true,
                captures: a.captures.clone(),
            });
        }
    }
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    let mut manifest = serde_json::json!({ "actions": entries });
    let from_env = std::env::var(SECRET_ENV)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    if let Some(v) = &from_env
        && v.len() < MIN_SECRET_LEN
    {
        return Err(vec![Diagnostic::error(format!(
            "{SECRET_ENV} must be at least {MIN_SECRET_LEN} characters"
        ))]);
    }
    if from_env.is_none() {
        manifest["key"] = action_key(&cfg.root)
            .map_err(|e| vec![Diagnostic::error(e)])?
            .into();
    }
    let path = dir.join("manifest.json");
    crate::app::write_file(
        &path,
        serde_json::to_string_pretty(&manifest)
            .unwrap_or_default()
            .as_bytes(),
    )?;
    #[cfg(unix)]
    if from_env.is_none() {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(entries)
}

/// The project's action key (`.krate/action-key`), created on first use
/// (Go's actionSecret).
fn action_key(root: &Path) -> Result<String, String> {
    let path = root.join(".krate").join("action-key");
    if let Ok(v) = std::fs::read_to_string(&path)
        && v.trim().len() >= MIN_SECRET_LEN
    {
        return Ok(v.trim().to_owned());
    }
    let mut buf = [0u8; 32];
    getrandom::fill(&mut buf).map_err(|e| format!("creating the action key: {e}"))?;
    let key: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::create_dir_all(path.parent().unwrap_or(root))
        .map_err(|e| format!("writing the action key: {e}"))?;
    std::fs::write(&path, format!("{key}\n"))
        .map_err(|e| format!("writing the action key: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_inline_names_follow_go() {
        assert_eq!(action_id("src/a.ts", "save").len(), 19);
        assert!(action_id("src/a.ts", "save").starts_with('a'));
        let src = "export default function Page() {\n  async function save(f) { 'use server'; }\n  return <form action={async () => { 'use server'; }} />;\n}\n";
        assert_eq!(inline_exports(src, "p.tsx"), ["inline_0_save", "inline_1"]);
        let mods = "'use server';\nexport async function a() {}\nexport const b = async () => {};\nexport { a as c };\n";
        assert_eq!(action_exports(mods, "m.ts").unwrap(), ["a", "b", "c"]);
        assert!(action_exports("'use server';\nexport const x = 1;\n", "m.ts").is_err());
    }
}
