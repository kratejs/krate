//! Inline server actions (Go's internal/inlineaction and
//! build/inline_actions.go): a function whose body starts with
//! `"use server"` inside a module that is not itself a `"use server"`
//! module.
//!
//! Each one becomes an export (`inline_<index>[_<name>]`, Go's naming and
//! ids) of a generated action module, with the values it closes over as
//! its leading parameters and the module-level declarations it uses copied
//! in. Where it was written, the function is replaced according to who
//! reads the source:
//!
//! - [`Mode::Url`] (build-time evaluation): its endpoint URL, so a form
//!   renders `action="/__krate/action/<id>"`. One that captures values of
//!   a component that is not async is KR7001: nothing seals them per
//!   request.
//! - [`Mode::Proxy`] (client bundles): the runtime's action proxy.
//! - [`Mode::Server`] (server bundles): `__krateInlineAction(id, [values],
//!   [names], label, function)`, the function itself: called during the
//!   render, it runs there. A form reads its URL, which seals the captured
//!   values into a `k1.` token (AES-256-GCM with the action key, the id as
//!   associated data); the action endpoint opens it and passes the values
//!   first.
//!
//! The three replacements of an action have the same length (padded with
//! spaces, then the newlines of the function), so every reader of the
//! module sees the same offsets: island ids and positions agree.

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};

use krate_diag::Diagnostic;

/// How the inline actions of a module are replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode<'a> {
    /// The endpoint URL, under the base path.
    Url(&'a str),
    /// The runtime proxy, imported from the action runtime module.
    Proxy(&'a str),
    /// The sealing call of the server helper (`krate:inline-action`).
    Server,
}

/// The module the server helper is served as.
pub const HELPER_MODULE: &str = "krate:inline-action";

/// One hoisted action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub export: String,
    pub id: String,
    pub captures: Vec<String>,
    /// Some enclosing function is async (only there are captured values
    /// sealed per request).
    pub enclosing_async: bool,
    /// The directive's line and column (1-based).
    pub line: usize,
    pub col: usize,
    /// The declared name of a function declaration.
    pub name: String,
}

/// The inline actions of one module.
#[derive(Clone, Debug)]
pub struct Hoisted {
    pub actions: Vec<Action>,
    /// The generated action module (TypeScript).
    pub module: String,
    /// The module text in each mode is `rewrite`.
    edits: Vec<Edit>,
    use_client: bool,
}

#[derive(Clone, Debug)]
struct Edit {
    start: usize,
    end: usize,
    /// `const NAME = ` before the value and `;` after it.
    declared: Option<String>,
    newlines: usize,
    /// A declaration that captures nothing moves to the start of its
    /// enclosing body, where its name is already in scope (a function
    /// declaration is hoisted; the constant that replaces it is not).
    hoist_at: Option<usize>,
}

struct Candidate {
    span: Span,
    /// Where the enclosing body's statements start.
    body_at: u32,
    /// The directive's start.
    at: u32,
    enclosing_async: bool,
    name: String,
    declaration: bool,
    params: Option<Span>,
    has_params: bool,
    class_method: bool,
}

fn is_use_server(body: Option<&FunctionBody<'_>>) -> Option<u32> {
    let b = body?;
    let d = b.directives.first()?;
    (d.directive.trim().trim_matches(['"', '\'']) == "use server").then_some(d.span.start)
}

/// Finds inline actions in source order, without descending into one.
struct Finder {
    cands: Vec<Candidate>,
    asyncs: Vec<bool>,
    /// Statement starts of the enclosing function bodies.
    bodies: Vec<u32>,
    in_method: bool,
}

fn statements_start(b: &FunctionBody<'_>) -> u32 {
    b.directives.last().map_or(b.span.start + 1, |d| d.span.end)
}

impl<'a> Visit<'a> for Finder {
    fn visit_method_definition(&mut self, m: &MethodDefinition<'a>) {
        self.in_method = true;
        walk::walk_method_definition(self, m);
        self.in_method = false;
    }

    fn visit_function(&mut self, f: &Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
        let method = std::mem::take(&mut self.in_method);
        if let Some(at) = is_use_server(f.body.as_deref()) {
            let declaration = f.r#type == FunctionType::FunctionDeclaration;
            self.cands.push(Candidate {
                span: f.span,
                body_at: self.bodies.last().copied().unwrap_or(0),
                at,
                enclosing_async: self.asyncs.iter().any(|a| *a),
                name: if declaration {
                    f.id.as_ref()
                        .map(|i| i.name.to_string())
                        .unwrap_or_default()
                } else {
                    String::new()
                },
                declaration,
                params: Some(f.params.span),
                has_params: !f.params.items.is_empty() || f.params.rest.is_some(),
                class_method: method,
            });
            return;
        }
        self.asyncs.push(f.r#async);
        self.bodies
            .push(f.body.as_deref().map_or(f.span.start, statements_start));
        walk::walk_function(self, f, flags);
        self.bodies.pop();
        self.asyncs.pop();
    }

    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        let body = match &f.body {
            ArrowFunctionBody::FunctionBody(b) => Some(&**b),
            _ => None,
        };
        if let Some(at) = is_use_server(body) {
            self.cands.push(Candidate {
                span: f.span,
                body_at: self.bodies.last().copied().unwrap_or(0),
                at,
                enclosing_async: self.asyncs.iter().any(|a| *a),
                name: String::new(),
                declaration: false,
                params: Some(f.params.span),
                has_params: !f.params.items.is_empty() || f.params.rest.is_some(),
                class_method: false,
            });
            return;
        }
        self.asyncs.push(f.r#async);
        self.bodies
            .push(body.map_or(f.span.start, statements_start));
        walk::walk_arrow_function_expression(self, f);
        self.bodies.pop();
        self.asyncs.pop();
    }
}

/// The values a function reads from outside it, by kind.
struct Free<'s> {
    scoping: &'s Scoping,
    span: Span,
    root: oxc_syntax::scope::ScopeId,
    /// Captured bindings of enclosing functions, in first-use order.
    captures: Vec<String>,
    /// Module-level symbols it uses.
    module: Vec<oxc_syntax::symbol::SymbolId>,
    uses_this: bool,
    /// Depth of nested non-arrow functions (`this` is theirs).
    fn_depth: usize,
}

impl<'a> Visit<'a> for Free<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        let Some(r) = id.reference_id.get() else {
            return;
        };
        let r = self.scoping.get_reference(r);
        if !r.flags().is_value() {
            return;
        }
        let Some(sym) = r.symbol_id() else { return };
        let d = self.scoping.symbol_span(sym);
        if d.start >= self.span.start && d.end <= self.span.end {
            return;
        }
        if self.scoping.symbol_scope_id(sym) == self.root {
            if !self.module.contains(&sym) {
                self.module.push(sym);
            }
        } else if !self.captures.iter().any(|c| c == id.name.as_str()) {
            self.captures.push(id.name.to_string());
        }
    }

    fn visit_this_expression(&mut self, _: &ThisExpression) {
        if self.fn_depth == 0 {
            self.uses_this = true;
        }
    }

    fn visit_function(&mut self, f: &Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
        let outer = self.span.start < f.span.start;
        if outer {
            self.fn_depth += 1;
        }
        walk::walk_function(self, f, flags);
        if outer {
            self.fn_depth -= 1;
        }
    }

    fn visit_ts_type_annotation(&mut self, _: &TSTypeAnnotation<'a>) {}
    fn visit_ts_type_reference(&mut self, _: &TSTypeReference<'a>) {}
}

/// Whether a module's first statement is `"use client"`.
fn use_client(prog: &Program<'_>) -> bool {
    prog.directives
        .first()
        .is_some_and(|d| d.directive.trim() == "use client")
}

fn module_use_server(prog: &Program<'_>) -> bool {
    prog.directives
        .iter()
        .any(|d| d.directive.trim() == "use server")
}

fn line_col(src: &str, at: usize) -> (usize, usize) {
    let at = at.min(src.len());
    let line = src[..at].matches('\n').count() + 1;
    let col = src[src[..at].rfind('\n').map_or(0, |i| i + 1)..at]
        .chars()
        .count()
        + 1;
    (line, col)
}

fn kr7001(rel: &str, src: &str, at: u32, msg: &str, hint: &str) -> Diagnostic {
    let (line, col) = line_col(src, at as usize);
    Diagnostic::error(msg)
        .with_code("KR7001")
        .with_span(rel, line as i64, col as i64)
        .with_hint(hint)
}

/// Hoists the inline actions of `src` (the file at `abs`, `rel` from the
/// project root). None when it has none, does not parse, or is itself a
/// `"use server"` module.
pub fn hoist(abs: &str, rel: &str, src: &str) -> Result<Option<Hoisted>, Vec<Diagnostic>> {
    if !src.contains("use server") {
        return Ok(None);
    }
    let alloc = Allocator::default();
    let st = SourceType::from_path(abs)
        .unwrap_or_else(|_| SourceType::tsx())
        .with_jsx(true);
    let ret = Parser::new(&alloc, src, st).parse();
    if ret.diagnostics.has_errors() || module_use_server(&ret.program) {
        return Ok(None);
    }
    let prog = &ret.program;
    let program_at = ret.program.directives.last().map_or(0, |d| d.span.end);
    let mut f = Finder {
        cands: Vec::new(),
        asyncs: Vec::new(),
        bodies: vec![program_at],
        in_method: false,
    };
    f.visit_program(prog);
    if f.cands.is_empty() {
        return Ok(None);
    }
    if let Some(c) = f.cands.iter().find(|c| c.class_method) {
        return Err(vec![kr7001(
            rel,
            src,
            c.at,
            "a \"use server\" directive inside a class method is not supported",
            "move the function into a module whose first statement is \"use server\", export it, and import it here",
        )]);
    }
    let semantic = SemanticBuilder::new().build(prog).semantic;
    let scoping = semantic.scoping();
    let root = scoping.root_scope_id();
    // Top-level statements, with the symbols they declare.
    let stmts: Vec<Span> = prog.body.iter().map(|s| s.span()).collect();
    let stmt_of = |sym: oxc_syntax::symbol::SymbolId| -> Option<usize> {
        let d = scoping.symbol_span(sym);
        stmts
            .iter()
            .position(|s| d.start >= s.start && d.end <= s.end)
    };
    let free_of = |span: Span| -> Free<'_> {
        Free {
            scoping,
            span,
            root,
            captures: Vec::new(),
            module: Vec::new(),
            uses_this: false,
            fn_depth: 0,
        }
    };
    let mut actions = Vec::new();
    let mut needed = std::collections::BTreeSet::new();
    let mut edits = Vec::new();
    let mut texts = Vec::new();
    for (i, c) in f.cands.iter().enumerate() {
        let mut v = free_of(c.span);
        visit_span(prog, c.span, &mut v);
        if v.uses_this {
            return Err(vec![kr7001(
                rel,
                src,
                c.at,
                "an inline \"use server\" function cannot use \"this\"",
                "pass what you need through a local variable the function closes over",
            )]);
        }
        let mut captures = v.captures;
        captures.retain(|n| *n != c.name);
        // Module-level declarations it uses move with it, transitively.
        let mut queue: Vec<oxc_syntax::symbol::SymbolId> = v.module;
        while let Some(sym) = queue.pop() {
            let Some(idx) = stmt_of(sym) else { continue };
            if !needed.insert(idx) {
                continue;
            }
            let s = stmts[idx];
            if f.cands
                .iter()
                .any(|o| o.span.start >= s.start && o.span.end <= s.end)
            {
                return Err(vec![kr7001(
                    rel,
                    src,
                    c.at,
                    &format!(
                        "an inline \"use server\" function uses {:?}, which contains the function itself",
                        scoping.symbol_name(sym)
                    ),
                    "move the shared value out of the component into its own declaration",
                )]);
            }
            let mut more = free_of(s);
            visit_span(prog, s, &mut more);
            queue.extend(more.module);
        }
        let suffix: String = c
            .name
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '_' {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        let export = if suffix.is_empty() {
            format!("inline_{i}")
        } else {
            format!("inline_{i}_{suffix}")
        };
        let (line, col) = line_col(src, c.at as usize);
        let id = crate::actions::action_id(rel, &export);
        // The function with the captured values as its first parameters.
        let mut text = src[c.span.start as usize..c.span.end as usize].to_owned();
        if !captures.is_empty()
            && let Some(p) = c.params
        {
            let at = (p.start - c.span.start) as usize;
            let list = captures.join(", ");
            if text[at..].starts_with('(') {
                let sep = if c.has_params { ", " } else { "" };
                text.insert_str(at + 1, &format!("{list}{sep}"));
            } else {
                let end = (p.end - c.span.start) as usize;
                let bare = text[at..end].to_owned();
                text.replace_range(at..end, &format!("({list}, {bare})"));
            }
        }
        texts.push(format!("export const {export} = {text};\n"));
        let replaced = &src[c.span.start as usize..c.span.end as usize];
        let declared = (c.declaration && !c.name.is_empty() && !is_default_export(prog, c.span))
            .then(|| c.name.clone());
        edits.push(Edit {
            start: c.span.start as usize,
            end: c.span.end as usize,
            hoist_at: (declared.is_some() && captures.is_empty()).then_some(c.body_at as usize),
            declared,
            newlines: replaced.matches('\n').count(),
        });
        actions.push(Action {
            export,
            id,
            captures,
            enclosing_async: c.enclosing_async,
            line,
            col,
            name: c.name.clone(),
        });
    }
    let mut module = String::from("\"use server\";\n");
    for idx in needed {
        module.push_str(&statement_text(&prog.body[idx], src));
        module.push('\n');
    }
    for t in texts {
        module.push_str(&t);
    }
    Ok(Some(Hoisted {
        actions,
        module,
        edits,
        use_client: use_client(prog),
    }))
}

fn is_default_export(prog: &Program<'_>, span: Span) -> bool {
    prog.body.iter().any(|s| {
        matches!(s, Statement::ExportDefaultDeclaration(d)
            if matches!(&d.declaration, ExportDefaultDeclarationKind::FunctionDeclaration(f) if f.span == span))
    })
}

/// Visits the node of `prog` that has `span` (a function or a top-level
/// statement).
fn visit_span<'a>(prog: &Program<'a>, span: Span, v: &mut Free<'_>) {
    struct At<'v, 's> {
        span: Span,
        v: &'v mut Free<'s>,
        done: bool,
    }
    impl<'a> Visit<'a> for At<'_, '_> {
        fn visit_statement(&mut self, s: &Statement<'a>) {
            if self.done {
                return;
            }
            if s.span() == self.span {
                self.done = true;
                self.v.visit_statement(s);
                return;
            }
            walk::walk_statement(self, s);
        }
        fn visit_function(&mut self, f: &Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
            if self.done {
                return;
            }
            if f.span == self.span {
                self.done = true;
                walk::walk_function(self.v, f, flags);
                return;
            }
            walk::walk_function(self, f, flags);
        }
        fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
            if self.done {
                return;
            }
            if f.span == self.span {
                self.done = true;
                walk::walk_arrow_function_expression(self.v, f);
                return;
            }
            walk::walk_arrow_function_expression(self, f);
        }
    }
    let mut at = At {
        span,
        v,
        done: false,
    };
    at.visit_program(prog);
}

/// A top-level statement copied into the generated module, without its
/// `export` (the module sits beside its file, so imports stay as written).
fn statement_text(s: &Statement<'_>, src: &str) -> String {
    let text = |sp: Span| src[sp.start as usize..sp.end as usize].to_owned();
    match s {
        Statement::ExportDeclaration(d) => text(d.declaration.span()),
        Statement::ExportDefaultDeclaration(d) => text(d.declaration.span()),
        _ => text(s.span()),
    }
}

impl Hoisted {
    /// Whether the module starts with `"use client"` (no inline action may
    /// be declared there).
    pub fn use_client(&self) -> bool {
        self.use_client
    }

    /// The module text with its inline actions replaced for `mode`.
    /// `base` is the site's base path (for the endpoint URLs).
    pub fn rewrite(&self, src: &str, mode: Mode<'_>, base: &str) -> String {
        let url = |id: &str| {
            serde_json::to_string(&format!(
                "{}/__krate/action/{id}",
                base.trim_end_matches('/')
            ))
            .unwrap_or_default()
        };
        // (position, end, text): replacements and insertions, applied in
        // source order.
        let mut ops: Vec<(usize, usize, String)> = Vec::new();
        for (e, a) in self.edits.iter().zip(&self.actions) {
            let id = serde_json::to_string(&a.id).unwrap_or_default();
            let names = serde_json::to_string(&a.captures).unwrap_or_default();
            let mut label = if a.name.is_empty() {
                "an inline server action".to_owned()
            } else {
                a.name.clone()
            };
            label.push_str(&format!(" ({}:{}:{})", a.export, a.line, a.col));
            // The server's text holds the function, so its newlines too.
            let values = [
                url(&a.id),
                format!("/* @__PURE__ */ __krateActionProxy({id})"),
                format!(
                    "__krateInlineAction({id}, [{}], {names}, {}, {})",
                    a.captures.join(", "),
                    serde_json::to_string(&label).unwrap_or_default(),
                    &src[e.start..e.end]
                ),
            ];
            let wrap = |v: &str| match &e.declared {
                Some(n) => format!("const {n} = {v};"),
                None => v.to_owned(),
            };
            let (pick, newlines) = match mode {
                Mode::Url(_) => (&values[0], e.newlines),
                Mode::Proxy(_) => (&values[1], e.newlines),
                Mode::Server => (&values[2], 0),
            };
            let width = wrap(&values[2])
                .len()
                .max(e.newlines + wrap(&values[0]).len().max(wrap(&values[1]).len()));
            let mut r = wrap(pick);
            r.push_str(&" ".repeat(width - newlines - r.len()));
            let lines = "\n".repeat(newlines);
            match e.hoist_at {
                Some(top) => {
                    ops.push((top, top, r));
                    ops.push((e.start, e.end, lines));
                }
                None => ops.push((e.start, e.end, r + &lines)),
            }
        }
        ops.sort_by_key(|(start, end, _)| (*start, *end));
        let mut out = String::with_capacity(src.len() + 256);
        let mut at = 0;
        for (start, end, text) in ops {
            out.push_str(&src[at..start]);
            out.push_str(&text);
            at = end;
        }
        out.push_str(&src[at..]);
        // Imports go last: they are hoisted, and the offsets stay the same.
        match mode {
            Mode::Proxy(runtime) => out.push_str(&format!(
                "\nimport {{ __krateAction as __krateActionProxy }} from {};\n",
                serde_json::to_string(runtime).unwrap_or_default()
            )),
            Mode::Server => out.push_str(&format!(
                "\nimport {{ __krateInlineAction }} from {HELPER_MODULE:?};\n"
            )),
            Mode::Url(_) => {}
        }
        out
    }

    /// Module-wide errors are independent of which pages use this file.
    pub fn eval_errors(&self, rel: &str) -> Vec<Diagnostic> {
        if self.use_client
            && let Some(a) = self.actions.first()
        {
            let (l, c) = (a.line as i64, a.col as i64);
            return vec![Diagnostic::error("inline \"use server\" functions are not allowed in a \"use client\" module")
                .with_code("KR7001")
                .with_span(rel, l, c)
                .with_hint("move the function into a server component, or into a module whose first statement is \"use server\", and import it")];
        }
        Vec::new()
    }

    /// Only a static render lacks a request in which to seal captures.
    pub(crate) fn static_errors(&self, rel: &str) -> Vec<Diagnostic> {
        self.actions
            .iter()
            .filter(|a| !a.captures.is_empty() && !a.enclosing_async)
            .map(|a| {
                let (l, c) = (a.line as i64, a.col as i64);
                Diagnostic::error(format!(
                    "this inline server action uses {} from a component that renders at build time, so the value cannot be sealed per request",
                    a.captures.join(", ")
                ))
                .with_code("KR7001")
                .with_span(rel, l, c)
                .with_hint("make the component async (a server component), or move the action into a module whose first statement is \"use server\" and pass the values as form fields")
            })
            .collect()
    }
}

/// The server helper behind `__krateInlineAction` (Go's
/// inlineActionHelperJS), for the site's base path.
pub fn helper_source(base: &str) -> String {
    format!(
        "const BASE = {};\n{HELPER_JS}",
        serde_json::to_string(base.trim_end_matches('/')).unwrap_or_default()
    )
}

const HELPER_JS: &str = r#"import { createCipheriv, createHash, randomBytes } from "node:crypto";
import fs from "node:fs";
import path from "node:path";

const MAX_URL_TOKEN = 3500;
let sealKey = null;

function actionSecret() {
  let secret = process.env.KRATE_ACTION_SECRET || "";
  if (!secret && !globalThis[Symbol.for("krate.action.deployed")]) {
    const dir = process.env.KRATE_ACTION_DIR || path.join(process.env.KRATE_ROOT || process.cwd(), ".krate", "actions");
    for (const d of [dir, path.join(process.cwd(), "dist", ".krate", "actions")]) {
      try { secret = JSON.parse(fs.readFileSync(path.join(d, "manifest.json"), "utf8")).key || ""; } catch {}
      if (secret) break;
    }
  }
  if (!secret) {
    throw new Error("inline server actions need an encryption key: set KRATE_ACTION_SECRET, or run the server from a build whose .krate/actions/manifest.json holds one");
  }
  return secret;
}

function key() {
  if (!sealKey) sealKey = createHash("sha256").update("krate-inline-action\0" + actionSecret()).digest();
  return sealKey;
}

function describe(v) {
  if (typeof v === "function") return "a function";
  if (typeof v === "symbol") return "a symbol";
  if (typeof v === "number") return "the number " + v;
  if (v && typeof v.then === "function") return "a Promise (await it before the action is declared)";
  const proto = v && Object.getPrototypeOf(v);
  return (proto && proto.constructor && proto.constructor.name) ? "a " + proto.constructor.name + " instance" : "a non-plain object";
}

function encode(v, where, seen) {
  if (v === null || typeof v === "string" || typeof v === "boolean") return v;
  if (typeof v === "number") {
    if (!Number.isFinite(v)) throw new TypeError(where + ", which is " + describe(v));
    return v;
  }
  if (v === undefined) return { $: "u" };
  if (typeof v === "bigint") return { $: "n", v: v.toString() };
  if (v instanceof Date) return { $: "d", v: Number.isNaN(v.getTime()) ? null : v.toISOString() };
  if (v instanceof RegExp) return { $: "r", s: v.source, f: v.flags };
  if (v instanceof URL) return { $: "url", v: v.href };
  if (v instanceof URLSearchParams) return { $: "sp", v: v.toString() };
  if (v instanceof String || v instanceof Number || v instanceof Boolean) return encode(v.valueOf(), where, seen);
  if (typeof v === "function" || typeof v === "symbol") throw new TypeError(where + ", which is " + describe(v));
  if (seen.has(v)) throw new TypeError(where + ", which is circular");
  seen.add(v);
  try {
    if (v instanceof Error) {
      const p = {};
      for (const k of Object.keys(v)) p[k] = encode(v[k], where + "." + k, seen);
      return { $: "e", n: v.name || "Error", m: v.message || "", p };
    }
    if (v instanceof Map) return { $: "m", v: [...v.entries()].map(([ek, ev], i) => [encode(ek, where + ".key[" + i + "]", seen), encode(ev, where + ".val[" + i + "]", seen)]) };
    if (v instanceof Set) return { $: "s", v: [...v.values()].map((x, i) => encode(x, where + "[" + i + "]", seen)) };
    const tag = v[Symbol.toStringTag];
    if (typeof tag === "string" && tag.startsWith("Temporal.") && typeof v.toString === "function") {
      return { $: "tm", t: tag.slice(9), v: v.toString() };
    }
    if (Array.isArray(v)) return v.map((x, i) => encode(x, where + "[" + i + "]", seen));
    const proto = Object.getPrototypeOf(v);
    if (proto !== Object.prototype && proto !== null) {
      if (typeof v.toJSON === "function") return encode(v.toJSON(), where, seen);
      throw new TypeError(where + ", which is " + describe(v));
    }
    const out = {};
    for (const k of Object.keys(v)) out[k] = encode(v[k], where + "." + k, seen);
    return Object.prototype.hasOwnProperty.call(out, "$") ? { $: "o", v: out } : out;
  } finally {
    seen.delete(v);
  }
}

function seal(id, values, names, label) {
  const encoded = values.map((v, i) => {
    try {
      return encode(v, '"' + names[i] + '"', new Set());
    } catch (e) {
      throw new TypeError(label + ' captures ' + e.message + ". Only strings, numbers, booleans, null, undefined, bigint, Date, and plain objects and arrays of those can be captured; read anything else inside the action.");
    }
  });
  const iv = randomBytes(12);
  const cipher = createCipheriv("aes-256-gcm", key(), iv);
  cipher.setAAD(Buffer.from(id));
  const body = Buffer.concat([cipher.update(JSON.stringify(encoded), "utf8"), cipher.final()]);
  const token = "k1." + Buffer.concat([iv, body, cipher.getAuthTag()]).toString("base64url");
  if (token.length > MAX_URL_TOKEN) {
    throw new RangeError(label + " closes over " + token.length + " bytes of data; capture ids and look the rest up inside the action");
  }
  return token;
}

export function __krateInlineAction(id, values, names, label, action) {
  let url;
  let bound;
  // Sealed when a form or a client component takes the action: a call
  // during the render reads the values as they are.
  function sealed() {
    if (url !== undefined) return;
    const list = [];
    let to = BASE + "/__krate/action/" + id;
    if (values.length > 0) {
      const token = seal(id, values, names, label);
      list.push(token);
      to += "?__krate_args=" + encodeURIComponent(JSON.stringify([token]));
    }
    bound = list;
    url = to;
  }
  return Object.defineProperties(action, {
    actionUrl: { get() { sealed(); return url; } },
    $$krateAction: { value: id },
    $$krateBound: { get() { sealed(); return bound; } },
    bind: {
      value() {
        throw new Error(label + ": .bind() is not supported on an inline server action; capture the value in the enclosing function instead");
      },
    },
    toString: { value() { sealed(); return url; } },
  });
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"import { greet } from '../lib/greet';
const PREFIX = "project:";
export default async function Project({ params }: any) {
  const { id } = await params;
  const owner = { name: "ada" };
  async function rename(formData: FormData) {
    'use server';
    return { key: PREFIX + id, owner, name: String(formData.get("name")), hi: greet("x") };
  }
  return <article>
    <form action={rename}><button>Rename</button></form>
    <form action={async () => { 'use server'; return { out: true }; }}><button>Out</button></form>
  </article>;
}
"#;

    #[test]
    fn hoists_with_captures_and_module_bindings() {
        let h = hoist("/p/src/pages/project.tsx", "src/pages/project.tsx", PAGE)
            .unwrap()
            .unwrap();
        let names: Vec<&str> = h.actions.iter().map(|a| a.export.as_str()).collect();
        assert_eq!(names, ["inline_0_rename", "inline_1"]);
        assert_eq!(h.actions[0].captures, ["id", "owner"]);
        assert!(h.actions[0].enclosing_async);
        assert!(h.actions[1].captures.is_empty());
        assert_eq!(
            h.actions[0].id,
            crate::actions::action_id("src/pages/project.tsx", "inline_0_rename")
        );
        assert!(h.module.starts_with("\"use server\";\n"), "{}", h.module);
        assert!(
            h.module.contains("import { greet } from '../lib/greet';"),
            "{}",
            h.module
        );
        assert!(
            h.module.contains("const PREFIX = \"project:\";"),
            "{}",
            h.module
        );
        assert!(
            h.module.contains("export const inline_0_rename = async function rename(id, owner, formData: FormData)"),
            "{}",
            h.module
        );
        assert!(
            h.module.contains("export const inline_1 = async () => {"),
            "{}",
            h.module
        );
        // The names the discovery lists agree.
        assert_eq!(
            crate::actions::inline_exports(PAGE, "src/pages/project.tsx"),
            names
        );
    }

    #[test]
    fn every_mode_keeps_the_offsets() {
        let h = hoist("/p/src/pages/project.tsx", "src/pages/project.tsx", PAGE)
            .unwrap()
            .unwrap();
        let url = h.rewrite(PAGE, Mode::Url("/docs"), "/docs");
        let proxy = h.rewrite(PAGE, Mode::Proxy("/rt/actions.js"), "/docs");
        let server = h.rewrite(PAGE, Mode::Server, "/docs");
        let at = |s: &str| s.find("<article>").unwrap();
        assert_eq!(at(&url), at(&proxy));
        assert_eq!(at(&url), at(&server));
        for s in [&url, &proxy, &server] {
            let before = &s[..at(s)];
            assert_eq!(
                before.matches('\n').count(),
                PAGE[..at(PAGE)].matches('\n').count()
            );
        }
        assert_eq!(url.matches('\n').count(), PAGE.matches('\n').count());
        let id = &h.actions[0].id;
        assert!(
            url.contains(&format!("const rename = \"/docs/__krate/action/{id}\";")),
            "{url}"
        );
        assert!(
            proxy.contains("__krateActionProxy(")
                && proxy.contains("import { __krateAction as __krateActionProxy }"),
            "{proxy}"
        );
        assert!(
            server.contains(&format!("const rename = __krateInlineAction(\"{id}\", [id, owner], [\"id\",\"owner\"], \"rename (inline_0_rename:")),
            "{server}"
        );
        // The function itself, which a call during the render runs.
        assert!(server.contains(", async function rename(formData: FormData)"));
        assert!(!proxy.contains("'use server'"), "{proxy}");
        assert!(h.eval_errors("p.tsx").is_empty());
    }

    #[test]
    fn a_declaration_after_its_use_is_in_scope() {
        let src = "export default function A() {\n  return <form action={out} />;\n  async function out() { 'use server'; return 1; }\n}\n";
        let h = hoist("/p/a.tsx", "a.tsx", src).unwrap().unwrap();
        let url = h.rewrite(src, Mode::Url(""), "");
        let id = &h.actions[0].id;
        assert!(
            url.starts_with(&format!(
                "export default function A() {{const out = \"/__krate/action/{id}\";"
            )),
            "{url}"
        );
        assert!(!url.contains("use server"), "{url}");
        let proxy = h.rewrite(src, Mode::Proxy("/rt.js"), "");
        assert_eq!(url.find("return"), proxy.find("return"));
    }

    #[test]
    fn captures_in_a_sync_component_and_use_client_are_kr7001() {
        let sync = "export default function P({ id }: { id: string }) {\n  return <form action={async () => { 'use server'; return id; }} />;\n}\n";
        let h = hoist("/p/a.tsx", "a.tsx", sync).unwrap().unwrap();
        assert!(h.eval_errors("a.tsx").is_empty());
        let e = h.static_errors("a.tsx");
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].code.as_str(), "KR7001");
        let client = "\"use client\";\nexport default function P() {\n  return <form action={async () => { 'use server'; }} />;\n}\n";
        let h = hoist("/p/b.tsx", "b.tsx", client).unwrap().unwrap();
        assert_eq!(h.eval_errors("b.tsx").len(), 1);
        let this =
            "export function P() { async function x() { 'use server'; return this; } return x; }\n";
        assert!(hoist("/p/c.tsx", "c.tsx", this).is_err());
        // A "use server" module has no inline actions.
        assert!(
            hoist(
                "/p/d.ts",
                "d.ts",
                "\"use server\";\nexport async function a() { 'use server'; }\n"
            )
            .unwrap()
            .is_none()
        );
    }
}
