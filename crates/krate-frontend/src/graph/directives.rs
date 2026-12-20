//! Module directives and component tiers.
//!
//! Text-level ports with Go's exact semantics: bundler/clientboundary.go
//! HasUseClientDirective, bundler/servercomponents.go HasDirective and the
//! component classification, bundler/tier_conflict.go fileTierSources and
//! directiveLine. AST-level ports: inlineaction isUseServer / FirstPos /
//! HasDirective, bundler/action_diag.go isUseServerDirective,
//! bundler/tier_conflict.go bodyDirectiveTier, isRendererDirective and
//! tierDecls.

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::scope::ScopeFlags;
use serde::Serialize;

use super::util::{arrow_block, js_str};

pub const DIRECTIVE_SERVER: &str = "@server";
pub const DIRECTIVE_RUNTIME: &str = "@runtime";
pub const DIRECTIVE_STATIC: &str = "@static";
pub const DIRECTIVE_CLIENT: &str = "@client";

/// Go's ComponentClass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ComponentClass {
    Static,
    Client,
    Server,
    Runtime,
}

impl ComponentClass {
    pub fn as_str(self) -> &'static str {
        match self {
            ComponentClass::Static => "static",
            ComponentClass::Client => "client",
            ComponentClass::Server => "server",
            ComponentClass::Runtime => "runtime",
        }
    }

    /// Go's classFromTier: the class a file-level tier decorator gives.
    pub fn from_tier(tier: &str) -> Option<Self> {
        match tier {
            "static" => Some(ComponentClass::Static),
            "client" => Some(ComponentClass::Client),
            "server" => Some(ComponentClass::Server),
            "runtime" => Some(ComponentClass::Runtime),
            _ => None,
        }
    }
}

/// strings.TrimSpace.
fn trim_space(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

/// strings.EqualFold against an ASCII pattern, including the two non-ASCII
/// runes Go folds onto ASCII letters (U+212A KELVIN SIGN, U+017F LONG S).
fn equal_fold_ascii(s: &str, pat: &str) -> bool {
    let mut it = s.chars();
    for p in pat.chars() {
        let Some(c) = it.next() else { return false };
        let ok = c.eq_ignore_ascii_case(&p)
            || (c == '\u{212A}' && p.eq_ignore_ascii_case(&'k'))
            || (c == '\u{017F}' && p.eq_ignore_ascii_case(&'s'));
        if !ok {
            return false;
        }
    }
    it.next().is_none()
}

/// Whether source opens with a `"use client"` directive (a React client
/// boundary): only the directive prologue counts, after optional comments,
/// a hashbang and other directives such as "use strict".
pub fn has_use_client_directive(source: &str) -> bool {
    let mut s = source;
    if s.starts_with("#!") {
        match s.find('\n') {
            Some(nl) => s = &s[nl + 1..],
            None => return false,
        }
    }
    loop {
        s = s.trim_start_matches([' ', '\t', '\r', '\n', '\u{FEFF}']);
        if s.starts_with("//") {
            match s.find('\n') {
                Some(nl) => {
                    s = &s[nl + 1..];
                    continue;
                }
                None => return false,
            }
        }
        if s.starts_with("/*") {
            match s[2..].find("*/") {
                Some(end) => {
                    s = &s[end + 4..];
                    continue;
                }
                None => return false,
            }
        }
        let b = s.as_bytes();
        if b.is_empty() || (b[0] != b'"' && b[0] != b'\'') {
            return false;
        }
        let q = b[0] as char;
        let Some(end) = s[1..].find(q) else {
            return false;
        };
        if &s[1..end + 1] == "use client" {
            return true;
        }
        s = s[end + 2..].trim_start_matches([' ', '\t']);
        s = s.strip_prefix(';').unwrap_or(s);
    }
}

/// Go's HasDirective: whether the first comment block, within the first
/// lines, names directive (`// @server`, `/* @runtime */`, `/** @static */`).
pub fn has_directive(source: &str, directive: &str) -> bool {
    let with_space = format!("{directive} ");
    for line in source.splitn(10, '\n') {
        let trimmed = trim_space(line);
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("//") {
            let comment = trim_space(rest);
            if equal_fold_ascii(comment, directive) {
                return true;
            }
            if comment.to_lowercase().starts_with(&with_space) {
                return true;
            }
            if comment.starts_with('@') {
                continue;
            }
            return false;
        }
        if trimmed.starts_with("/*") {
            if let Some(end) = trimmed.find("*/")
                && end > 0
            {
                let inner = if end >= 2 { &trimmed[2..end] } else { "" };
                let inner = trim_space(trim_space(inner).trim_start_matches('*'));
                if equal_fold_ascii(inner, directive) {
                    return true;
                }
                if inner.to_lowercase().starts_with(&with_space) {
                    return true;
                }
            }
            if !trimmed.contains("*/") {
                return false;
            }
            continue;
        }
        break;
    }
    false
}

pub fn has_server_directive(source: &str) -> bool {
    has_directive(source, DIRECTIVE_SERVER)
}

pub fn has_runtime_directive(source: &str) -> bool {
    has_directive(source, DIRECTIVE_RUNTIME)
}

pub fn has_static_directive(source: &str) -> bool {
    has_directive(source, DIRECTIVE_STATIC)
}

fn has_any_suffix(path: &str, kind: &str) -> bool {
    ["tsx", "ts", "jsx", "js"]
        .iter()
        .any(|e| path.ends_with(&format!(".{kind}.{e}")))
}

/// The `*.server.tsx` file convention.
pub fn is_server_component_file(path: &str) -> bool {
    has_any_suffix(path, "server")
}

/// The `*.runtime.tsx` file convention.
pub fn is_runtime_component_file(path: &str) -> bool {
    has_any_suffix(path, "runtime")
}

/// The `*.static.tsx` file convention.
pub fn is_static_component_file(path: &str) -> bool {
    has_any_suffix(path, "static")
}

/// The component name of a file path ("DataTable" for DataTable.server.tsx).
pub fn extract_component_name(file_path: &str) -> String {
    let mut base = file_path;
    if let Some(i) = base.rfind('/') {
        base = &base[i + 1..];
    }
    if let Some(i) = base.rfind('\\') {
        base = &base[i + 1..];
    }
    for ext in [".tsx", ".ts", ".jsx", ".js"] {
        if let Some(b) = base.strip_suffix(ext) {
            base = b;
            break;
        }
    }
    for s in [".server", ".runtime", ".static"] {
        base = base.strip_suffix(s).unwrap_or(base);
    }
    base.to_string()
}

/// Whether file_path lies in one of dirs (Go's isPathInDirs).
pub fn is_path_in_dirs(file_path: &str, dirs: &[String]) -> bool {
    if dirs.is_empty() {
        return false;
    }
    let normalized = file_path.replace('\\', "/");
    for dir in dirs {
        let mut d = dir.replace('\\', "/");
        if !d.ends_with('/') {
            d.push('/');
        }
        if normalized.starts_with(&d) {
            return true;
        }
        let db = d.as_bytes();
        if !d.starts_with('/') && !(db.len() > 1 && db[1] == b':') {
            d = d.strip_prefix("./").unwrap_or(&d).to_string();
            if !normalized.contains("/node_modules/") && normalized.contains(&format!("/{d}")) {
                return true;
            }
        }
        let parent = match normalized.rfind('/') {
            Some(i) => &normalized[..i + 1],
            None => normalized.as_str(),
        };
        if parent == d || (d.starts_with(parent) && normalized.starts_with(&d[..d.len() - 1])) {
            return true;
        }
    }
    false
}

/// Go's ClassifyComponent: directive, file convention, config lists, then
/// directories; client by default.
pub fn classify_component(
    source: &str,
    file_path: &str,
    server_components: &[String],
    runtime_components: &[String],
    server_dirs: &[String],
    runtime_dirs: &[String],
) -> ComponentClass {
    if has_server_directive(source) {
        return ComponentClass::Server;
    }
    if has_runtime_directive(source) {
        return ComponentClass::Runtime;
    }
    if has_static_directive(source) {
        return ComponentClass::Static;
    }
    if is_server_component_file(file_path) {
        return ComponentClass::Server;
    }
    if is_runtime_component_file(file_path) {
        return ComponentClass::Runtime;
    }
    if is_static_component_file(file_path) {
        return ComponentClass::Static;
    }
    let base = extract_component_name(file_path);
    if server_components
        .iter()
        .any(|n| *n == base || n == file_path)
    {
        return ComponentClass::Server;
    }
    if runtime_components
        .iter()
        .any(|n| *n == base || n == file_path)
    {
        return ComponentClass::Runtime;
    }
    if is_path_in_dirs(file_path, server_dirs) {
        return ComponentClass::Server;
    }
    if is_path_in_dirs(file_path, runtime_dirs) {
        return ComponentClass::Runtime;
    }
    ComponentClass::Client
}

/// Go's HasStaticReactivity: a text scan for reactive primitives and
/// `onX` event handler props.
pub fn has_static_reactivity(source: &str) -> bool {
    const INDICATORS: [&str; 7] = [
        "createSignal",
        "createEffect",
        "createMemo",
        "createResource",
        "onMount",
        "onCleanup",
        "createContext",
    ];
    if INDICATORS.iter().any(|i| source.contains(i)) {
        return true;
    }
    let b = source.as_bytes();
    let n = b.len();
    let mut i = 0;
    while i + 2 < n {
        if b[i] == b'o' && b[i + 1] == b'n' && b[i + 2].is_ascii_uppercase() {
            if i == 0 {
                return true;
            }
            if matches!(b[i - 1], b'=' | b'{' | b',' | b'\t' | b' ' | b'(') {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// A file-wide source that names a tier (Go's tierSource / FileTier).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileTier {
    /// For example "the `// @server` comment".
    pub what: String,
    pub class: ComponentClass,
    /// 1-based line in the module, 0 when unknown.
    pub line: usize,
}

/// The line of the leading comment that holds directive (Go's directiveLine).
pub fn directive_line(source: &str, directive: &str) -> usize {
    for (i, line) in source.splitn(10, '\n').enumerate() {
        if line.to_lowercase().contains(directive) && (line.contains("//") || line.contains("/*")) {
            return i + 1;
        }
    }
    0
}

/// Go's fileTierSources: the file-wide sources that name a tier.
pub fn file_tier_sources(
    source: &str,
    path: &str,
    server_components: &[String],
    runtime_components: &[String],
    server_dirs: &[String],
    runtime_dirs: &[String],
) -> Vec<FileTier> {
    let mut out = Vec::new();
    for (name, class) in [
        (DIRECTIVE_STATIC, ComponentClass::Static),
        (DIRECTIVE_SERVER, ComponentClass::Server),
        (DIRECTIVE_RUNTIME, ComponentClass::Runtime),
        (DIRECTIVE_CLIENT, ComponentClass::Client),
    ] {
        if has_directive(source, name) {
            out.push(FileTier {
                what: format!("the `// {name}` comment"),
                class,
                line: directive_line(source, name),
            });
        }
    }
    if is_server_component_file(path) {
        out.push(FileTier {
            what: "the `.server` file name".into(),
            class: ComponentClass::Server,
            line: 0,
        });
    } else if is_runtime_component_file(path) {
        out.push(FileTier {
            what: "the `.runtime` file name".into(),
            class: ComponentClass::Runtime,
            line: 0,
        });
    } else if is_static_component_file(path) {
        out.push(FileTier {
            what: "the `.static` file name".into(),
            class: ComponentClass::Static,
            line: 0,
        });
    }
    let base = extract_component_name(path);
    let in_list = |list: &[String]| list.iter().any(|n| *n == base || n == path);
    if in_list(server_components) {
        out.push(FileTier {
            what: "`serverComponents` in the config".into(),
            class: ComponentClass::Server,
            line: 0,
        });
    }
    if in_list(runtime_components) {
        out.push(FileTier {
            what: "`runtimeComponents` in the config".into(),
            class: ComponentClass::Runtime,
            line: 0,
        });
    }
    if is_path_in_dirs(path, server_dirs) {
        out.push(FileTier {
            what: "`serverDirs` in the config".into(),
            class: ComponentClass::Server,
            line: 0,
        });
    }
    if is_path_in_dirs(path, runtime_dirs) {
        out.push(FileTier {
            what: "`runtimeDirs` in the config".into(),
            class: ComponentClass::Runtime,
            line: 0,
        });
    }
    out
}

/// Strips the wrappers Go's front end does not keep: parentheses and
/// TypeScript `as`, `satisfies`, `!` and `<T>x`.
pub(crate) fn unwrap_expr<'b, 'a>(mut e: &'b Expression<'a>) -> &'b Expression<'a> {
    loop {
        e = match e {
            Expression::ParenthesizedExpression(p) => &p.expression,
            Expression::TSAsExpression(x) => &x.expression,
            Expression::TSSatisfiesExpression(x) => &x.expression,
            Expression::TSNonNullExpression(x) => &x.expression,
            Expression::TSTypeAssertion(x) => &x.expression,
            Expression::TSInstantiationExpression(x) => &x.expression,
            _ => return e,
        };
    }
}

/// A statement Go's TypeScript front end drops: type declarations,
/// `declare` forms, `import type` / `export type`, and overload signatures.
pub(crate) fn is_type_only_statement(s: &Statement<'_>) -> bool {
    match s {
        Statement::TSTypeAliasDeclaration(_)
        | Statement::TSInterfaceDeclaration(_)
        | Statement::TSExternalModuleDeclaration(_)
        | Statement::TSGlobalDeclaration(_) => true,
        Statement::TSNamespaceDeclaration(n) => n.declare,
        Statement::TSEnumDeclaration(e) => e.declare,
        Statement::VariableDeclaration(v) => v.declare,
        Statement::FunctionDeclaration(f) => f.declare || f.body.is_none(),
        Statement::ClassDeclaration(c) => c.declare,
        Statement::ImportDeclaration(d) => d.import_kind.is_type(),
        Statement::TSImportEqualsDeclaration(d) => d.import_kind.is_type(),
        Statement::ExportNamedDeclaration(d) => d.export_kind.is_type(),
        Statement::ExportFromDeclaration(d) => d.export_kind.is_type(),
        Statement::ExportDeclaration(d) => is_type_only_declaration(&d.declaration),
        Statement::ExportAllDeclaration(d) => d.export_kind.is_type(),
        _ => false,
    }
}

fn is_type_only_declaration(d: &Declaration<'_>) -> bool {
    match d {
        Declaration::TSTypeAliasDeclaration(_)
        | Declaration::TSInterfaceDeclaration(_)
        | Declaration::TSExternalModuleDeclaration(_)
        | Declaration::TSGlobalDeclaration(_) => true,
        Declaration::TSNamespaceDeclaration(n) => n.declare,
        Declaration::TSEnumDeclaration(e) => e.declare,
        Declaration::VariableDeclaration(v) => v.declare,
        Declaration::FunctionDeclaration(f) => f.declare || f.body.is_none(),
        Declaration::ClassDeclaration(c) => c.declare,
        _ => false,
    }
}

/// The leading string-literal statements of a body as Go sees them (its
/// directive prologue keeps going through parenthesized strings), skipping
/// statements Go's front end drops. `skip` reports extra dropped statements
/// (elided imports).
pub(crate) fn leading_strings<'b>(
    directives: &'b [Directive<'_>],
    stmts: &'b [Statement<'_>],
    skip: &dyn Fn(&Statement<'_>) -> bool,
) -> (Vec<&'b str>, bool) {
    let mut out: Vec<&str> = directives
        .iter()
        .map(|d| js_str(d.expression.value))
        .collect();
    let mut first_is_string = !directives.is_empty();
    let mut seen_stmt = !directives.is_empty();
    for s in stmts {
        if is_type_only_statement(s) || skip(s) {
            continue;
        }
        let lit = match s {
            Statement::ExpressionStatement(e) => match unwrap_expr(&e.expression) {
                Expression::StringLiteral(l) => Some(js_str(l.value)),
                _ => None,
            },
            _ => None,
        };
        match lit {
            Some(v) => {
                if !seen_stmt {
                    first_is_string = true;
                }
                out.push(v);
            }
            None => break,
        }
        seen_stmt = true;
    }
    (out, first_is_string)
}

/// The value of the first statement when it is a string literal (Go's
/// `body[0].(*ast.ExprStmt)` holding a string `*ast.Literal`).
pub(crate) fn first_string<'b>(
    directives: &'b [Directive<'_>],
    stmts: &'b [Statement<'_>],
    skip: &dyn Fn(&Statement<'_>) -> bool,
) -> Option<&'b str> {
    let (strings, first) = leading_strings(directives, stmts, skip);
    if first {
        strings.first().copied()
    } else {
        None
    }
}

/// Go's isUseServer on a value: `"use server"` after trimming space and
/// quotes.
pub fn is_use_server_value(v: &str) -> bool {
    trim_space(v).trim_matches(['"', '\'']) == "use server"
}

/// Go's bodyDirectiveTier on the first statement's string value.
pub fn body_directive_tier_value(v: &str) -> &'static str {
    let val = trim_space(v);
    for (needle, tier) in [
        ("@static", "static"),
        ("@server", "server"),
        ("@runtime", "runtime"),
        ("@client", "client"),
    ] {
        if val.contains(needle) {
            return tier;
        }
    }
    ""
}

/// Go's isRendererDirective on the prologue strings.
pub fn is_renderer_value(v: &str) -> bool {
    let val = trim_space(v.trim_matches(['"', '\'']));
    val == "use renderer" || val == "@renderer"
}

fn no_skip(_: &Statement<'_>) -> bool {
    false
}

/// bodyDirectiveTier of a function body.
pub fn body_directive_tier(body: &FunctionBody<'_>) -> &'static str {
    first_string(&body.directives, &body.statements, &no_skip)
        .map(body_directive_tier_value)
        .unwrap_or("")
}

/// isRendererDirective of a function body.
pub fn is_renderer_directive(body: &FunctionBody<'_>) -> bool {
    leading_strings(&body.directives, &body.statements, &no_skip)
        .0
        .into_iter()
        .any(is_renderer_value)
}

/// Whether a function body starts with "use server" (Go's isUseServer).
pub fn body_is_use_server(body: &FunctionBody<'_>) -> bool {
    first_string(&body.directives, &body.statements, &no_skip).is_some_and(is_use_server_value)
}

/// Whether the module starts with "use server" (Go's isUseServerDirective
/// on the program body). `elided` reports import statements Go's elision
/// removed.
pub fn program_is_use_server(
    program: &Program<'_>,
    elided: &dyn Fn(&Statement<'_>) -> bool,
) -> bool {
    first_string(&program.directives, &program.body, elided).is_some_and(is_use_server_value)
}

/// Whether a function anywhere starts with "use server" (an inline server
/// action), when the module itself does not (Go's inlineaction.FirstPos).
pub fn has_inline_use_server(
    program: &Program<'_>,
    elided: &dyn Fn(&Statement<'_>) -> bool,
) -> bool {
    if program_is_use_server(program, elided) {
        return false;
    }
    struct V {
        found: bool,
    }
    impl<'a> Visit<'a> for V {
        fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
            if self.found {
                return;
            }
            if let Some(b) = &it.body
                && body_is_use_server(b)
            {
                self.found = true;
                return;
            }
            walk::walk_function(self, it, flags);
        }
        fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
            if self.found {
                return;
            }
            if arrow_block(it).is_some_and(body_is_use_server) {
                self.found = true;
                return;
            }
            walk::walk_arrow_function_expression(self, it);
        }
    }
    let mut v = V { found: false };
    v.visit_program(program);
    v.found
}

/// One top-level component declaration with the tiers written on it (Go's
/// tierDecl).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TierDecl {
    pub name: String,
    /// 1-based line of the declaration.
    pub line: usize,
    /// Tier name from a decorator ("" for none).
    pub decorator: String,
    /// Tier name from a `"@tier"` string at the top of the body.
    pub body: String,
    pub is_default: bool,
    pub exported: bool,
}

/// A tier decorator found on a declaration: (name, tier, is_default).
pub type DecoratorTier = (String, String, bool);

/// Records one declaration: name, span start, decorator tier, body tier,
/// export default, exported.
type AddDecl<'f> = dyn FnMut(String, u32, String, &str, bool, bool) + 'f;

pub(crate) fn line_of(source: &str, off: u32) -> usize {
    let off = (off as usize).min(source.len());
    source.as_bytes()[..off]
        .iter()
        .filter(|b| **b == b'\n')
        .count()
        + 1
}

/// Go's tierDecls: top-level component declarations that carry a tier, and
/// whether the module has a default export. `decorators` are the tier
/// decorators the tier scan found (their decorators are blanked before
/// parsing).
pub fn tier_decls(
    program: &Program<'_>,
    source: &str,
    decorators: &[DecoratorTier],
) -> (Vec<TierDecl>, bool) {
    let mut default_name = String::new();
    let mut has_default = false;
    for stmt in &program.body {
        if let Statement::ExportDefaultDeclaration(d) = stmt {
            match &d.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    default_name =
                        f.id.as_ref()
                            .map(|i| i.name.to_string())
                            .unwrap_or_default()
                }
                ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                    default_name =
                        c.id.as_ref()
                            .map(|i| i.name.to_string())
                            .unwrap_or_default()
                }
                ExportDefaultDeclarationKind::Identifier(i) if default_name.is_empty() => {
                    default_name = i.name.to_string()
                }
                _ => {}
            }
            has_default = true;
        }
    }
    let deco_for = |name: &str, is_default: bool| -> String {
        decorators
            .iter()
            .find(|(n, _, d)| n == name && (*d == is_default || !name.is_empty()))
            .map(|(_, t, _)| t.clone())
            .unwrap_or_default()
    };
    let mut out: Vec<TierDecl> = Vec::new();
    let mut add = |name: String,
                   start: u32,
                   deco: String,
                   body: &str,
                   export_default: bool,
                   exported: bool| {
        if deco.is_empty() && body.is_empty() {
            return;
        }
        let is_default = export_default || (!default_name.is_empty() && name == default_name);
        out.push(TierDecl {
            name,
            line: line_of(source, start),
            decorator: deco,
            body: body.to_string(),
            is_default,
            exported,
        });
    };
    for stmt in &program.body {
        let (export_default, exported) = match stmt {
            Statement::ExportDefaultDeclaration(_) => (true, true),
            Statement::ExportDeclaration(_) => (false, true),
            _ => (false, false),
        };
        let mut handle_fn = |f: &Function<'_>| {
            let name =
                f.id.as_ref()
                    .map(|i| i.name.to_string())
                    .unwrap_or_default();
            let body = f
                .body
                .as_ref()
                .map(|b| body_directive_tier(b))
                .unwrap_or("");
            let deco = deco_for(&name, export_default);
            add(name, f.span.start, deco, body, export_default, exported);
        };
        match stmt {
            Statement::FunctionDeclaration(f) => handle_fn(f),
            Statement::ExportDefaultDeclaration(d) => match &d.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => handle_fn(f),
                ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                    let name =
                        c.id.as_ref()
                            .map(|i| i.name.to_string())
                            .unwrap_or_default();
                    let deco = deco_for(&name, true);
                    add(name, c.span.start, deco, "", true, true);
                }
                _ => {}
            },
            Statement::ExportDeclaration(d) => match &d.declaration {
                Declaration::FunctionDeclaration(f) => handle_fn(f),
                Declaration::ClassDeclaration(c) => {
                    let name =
                        c.id.as_ref()
                            .map(|i| i.name.to_string())
                            .unwrap_or_default();
                    let deco = deco_for(&name, false);
                    add(name, c.span.start, deco, "", false, true);
                }
                Declaration::VariableDeclaration(v) => var_decls(v, exported, &mut add, &deco_for),
                _ => {}
            },
            Statement::ClassDeclaration(c) => {
                let name =
                    c.id.as_ref()
                        .map(|i| i.name.to_string())
                        .unwrap_or_default();
                let deco = deco_for(&name, false);
                add(name, c.span.start, deco, "", false, false);
            }
            Statement::VariableDeclaration(v) => var_decls(v, false, &mut add, &deco_for),
            _ => {}
        }
    }
    out.sort_by_key(|d| d.line);
    (out, has_default)
}

fn var_decls(
    v: &VariableDeclaration<'_>,
    exported: bool,
    add: &mut AddDecl<'_>,
    deco_for: &dyn Fn(&str, bool) -> String,
) {
    for d in &v.declarations {
        let BindingPattern::BindingIdentifier(id) = &d.id else {
            continue;
        };
        let body = match d.init.as_ref().map(unwrap_expr) {
            Some(Expression::ArrowFunctionExpression(a)) => {
                arrow_block(a).map(body_directive_tier).unwrap_or("")
            }
            Some(Expression::FunctionExpression(f)) => f
                .body
                .as_ref()
                .map(|b| body_directive_tier(b))
                .unwrap_or(""),
            _ => "",
        };
        let name = id.name.to_string();
        let deco = deco_for(&name, false);
        add(name, v.span.start, deco, body, false, exported);
    }
}

/// Names of top-level functions (declarations and const arrow/function
/// expressions) whose prologue holds "use renderer" or "@renderer".
pub fn renderer_functions(program: &Program<'_>) -> Vec<String> {
    let mut out = Vec::new();
    for stmt in &program.body {
        let decl_fn = |f: &Function<'_>, out: &mut Vec<String>| {
            if let Some(b) = &f.body
                && is_renderer_directive(b)
            {
                out.push(
                    f.id.as_ref()
                        .map(|i| i.name.to_string())
                        .unwrap_or_default(),
                );
            }
        };
        let vars = |v: &VariableDeclaration<'_>, out: &mut Vec<String>| {
            for d in &v.declarations {
                let BindingPattern::BindingIdentifier(id) = &d.id else {
                    continue;
                };
                let hit = match d.init.as_ref().map(unwrap_expr) {
                    Some(Expression::ArrowFunctionExpression(a)) => {
                        arrow_block(a).is_some_and(is_renderer_directive)
                    }
                    Some(Expression::FunctionExpression(f)) => {
                        f.body.as_ref().is_some_and(|b| is_renderer_directive(b))
                    }
                    _ => false,
                };
                if hit {
                    out.push(id.name.to_string());
                }
            }
        };
        match stmt {
            Statement::FunctionDeclaration(f) => decl_fn(f, &mut out),
            Statement::VariableDeclaration(v) => vars(v, &mut out),
            Statement::ExportDeclaration(d) => match &d.declaration {
                Declaration::FunctionDeclaration(f) => decl_fn(f, &mut out),
                Declaration::VariableDeclaration(v) => vars(v, &mut out),
                _ => {}
            },
            Statement::ExportDefaultDeclaration(d) => {
                if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &d.declaration {
                    decl_fn(f, &mut out);
                }
            }
            _ => {}
        }
    }
    out
}

/// Module-level directive facts.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Directives {
    /// A `"use client"` directive prologue (text level).
    pub use_client: bool,
    /// `// @server`, `// @runtime`, `// @static`, `// @client` comments.
    pub server_comment: bool,
    pub runtime_comment: bool,
    pub static_comment: bool,
    pub client_comment: bool,
    /// The module's first statement is "use server".
    pub use_server_file: bool,
    /// Some function body starts with "use server" (module is not).
    pub inline_use_server: bool,
    /// Go's inlineaction.HasDirective: the text mentions "use server" and
    /// the module or a function starts with it. (Go also counts a module
    /// that does not parse; there is no ModuleInfo for one.)
    pub has_use_server_directive: bool,
    pub tier_decls: Vec<TierDecl>,
    /// Top-level functions with a renderer directive.
    pub renderers: Vec<String>,
    /// The tier a decorator gives the whole file ("" for none).
    pub module_tier: String,
    /// The module has an `export default` statement.
    pub has_default_export: bool,
}
