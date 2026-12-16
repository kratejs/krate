//! Krate tier decorators, the port of Go's tsstrip/tiers.go.
//!
//! `@server`, `@static`, `@runtime` and `@client` classify a component where
//! it is declared. `@host` (and `@build`) mark native host code: recorded on
//! the declaration like a tier, they never set the module tier and may sit on
//! an async function. `@renderer` marks a renderer boundary component: it is
//! recorded, never sets a tier, and cannot sit on an async function or a
//! class. They are compile-time syntax (JS has no decorators on functions or
//! consts, and `static` is reserved), so they are blanked before compiling.
//! Blanking replaces them with spaces, so every offset stays put.
//!
//! The text alone cannot tell a decorator from the same line in a template
//! literal, JSX text or a class body. Each candidate is rewritten to an
//! identifier of the same length and the file is parsed with oxc: only a
//! real decorator comes back as a top-level expression statement.

use std::collections::HashSet;
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    BindingPattern, Declaration, ExportDefaultDeclarationKind, Expression,
    ImportDeclarationSpecifier, ImportOrExportKind, Program, Statement,
};
use oxc_parser::Parser;
use oxc_span::GetSpan;

/// The tier decorator names, without the `@`.
pub const TIER_NAMES: [&str; 7] = [
    "server", "static", "runtime", "client", "host", "build", "renderer",
];

/// Diagnostic code of a misplaced tier decorator (Go's CodeTierDecorator).
pub const CODE_TIER_DECORATOR: &str = "KR7115";
/// Diagnostic code of a misplaced `@renderer` (Go's CodeRendererTier).
pub const CODE_RENDERER_TIER: &str = "KR7117";

/// One confirmed tier decorator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TierMark {
    /// The decorator name without `@` ("server", "host", "renderer", ...).
    pub tier: String,
    /// Byte offset of the `@`.
    pub start: usize,
    /// Byte offset past the name.
    pub end: usize,
    /// 1-based line of the `@`.
    pub line: u32,
    /// 1-based byte column of the `@`.
    pub col: u32,
    /// The declared name; empty for an anonymous default export.
    pub name: String,
    /// Whether the declaration is `export default`.
    pub is_default: bool,
}

/// A tier decorator in a place it cannot apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TierError {
    pub line: u32,
    pub col: u32,
    pub message: String,
    pub hint: String,
    /// CODE_TIER_DECORATOR or CODE_RENDERER_TIER.
    pub code: &'static str,
    /// The source line of the decorator, without its line ending.
    pub line_text: String,
}

/// The tier decorators of one source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TierScan {
    /// The source with the confirmed decorators replaced by spaces.
    pub source: String,
    pub marks: Vec<TierMark>,
    /// The tier of the whole file ("" for none): that of the default export,
    /// or of the only exported component.
    pub module_tier: String,
    pub errors: Vec<TierError>,
}

/// Cheap test for a tier decorator, which spares most files the scan.
pub fn may_have_tier(src: &str) -> bool {
    src.match_indices('@')
        .any(|(i, _)| TIER_NAMES.iter().any(|t| src[i + 1..].starts_with(t)))
}

/// Whether Go's bundle plugin leaves a file alone: any path containing
/// "node_modules". (Go's jseval blanks those too, through its own loader.)
pub fn skipped_by_bundle_plugin(path: &Path) -> bool {
    path.to_string_lossy().contains("node_modules")
}

/// `src` with its tier decorators replaced by spaces, or unchanged.
pub fn blank_tier_decorators(path: &Path, src: &str) -> String {
    match scan_tiers(path, src) {
        Some(s) => s.source,
        None => src.to_string(),
    }
}

/// The tier a decorator gives the whole file ("" for none).
pub fn module_tier(path: &Path, src: &str) -> String {
    scan_tiers(path, src)
        .map(|s| s.module_tier)
        .unwrap_or_default()
}

/// A line-anchored `@tier` candidate: offsets of `@`, past the name, and the
/// name (Go's tierRe).
struct Candidate {
    at: usize,
    end: usize,
    tier: &'static str,
}

fn candidates(src: &str) -> Vec<Candidate> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut line_start = 0;
    loop {
        let mut i = line_start;
        if src[i..].starts_with('\u{feff}') {
            i += 3;
        }
        while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
            i += 1;
        }
        if i < b.len()
            && b[i] == b'@'
            && let Some(tier) = TIER_NAMES.iter().find(|t| src[i + 1..].starts_with(*t))
        {
            let end = i + 1 + tier.len();
            let ok = match b.get(end) {
                None | Some(b' ' | b'\t' | b'\n') => true,
                Some(b'\r') => matches!(b.get(end + 1), None | Some(b'\n')),
                _ => false,
            };
            if ok {
                out.push(Candidate { at: i, end, tier });
            }
        }
        match src[line_start..].find('\n') {
            Some(j) => line_start += j + 1,
            None => break,
        }
    }
    out
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

fn is_ident_byte(c: u8) -> bool {
    c == b'_' || c == b'$' || c.is_ascii_alphanumeric()
}

fn is_word(c: u8) -> bool {
    c == b'_' || c.is_ascii_alphanumeric()
}

/// Consumes `word` followed by at least one space (`word\s+`).
fn word_spaces(s: &[u8], i: usize, word: &str) -> Option<usize> {
    if !s[i..].starts_with(word.as_bytes()) {
        return None;
    }
    let mut j = i + word.len();
    if j >= s.len() || !is_space(s[j]) {
        return None;
    }
    while j < s.len() && is_space(s[j]) {
        j += 1;
    }
    Some(j)
}

/// Consumes `word\b`.
fn word_boundary(s: &[u8], i: usize, word: &str) -> Option<usize> {
    if !s[i..].starts_with(word.as_bytes()) {
        return None;
    }
    let j = i + word.len();
    (j >= s.len() || !is_word(s[j])).then_some(j)
}

fn skip_spaces(s: &[u8], mut i: usize) -> usize {
    while i < s.len() && is_space(s[i]) {
        i += 1;
    }
    i
}

/// `[A-Za-z_$][\w$]*` at i, possibly empty.
fn ident(s: &[u8], i: usize) -> &str {
    if i >= s.len() || !(s[i].is_ascii_alphabetic() || s[i] == b'_' || s[i] == b'$') {
        return "";
    }
    let mut j = i + 1;
    while j < s.len() && is_ident_byte(s[j]) {
        j += 1;
    }
    std::str::from_utf8(&s[i..j]).unwrap_or("")
}

/// Go's classDeclRe: `^(?:export\s+)?(?:default\s+)?(?:abstract\s+)?class\b`.
fn is_class_decl(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    if let Some(j) = word_spaces(b, i, "export") {
        i = j;
    }
    if let Some(j) = word_spaces(b, i, "default") {
        i = j;
    }
    if let Some(j) = word_spaces(b, i, "abstract") {
        i = j;
    }
    word_boundary(b, i, "class").is_some()
}

/// Go's exportDefaultExprRe: `^export\s+default\b`.
fn is_export_default(s: &str) -> bool {
    let b = s.as_bytes();
    word_spaces(b, 0, "export").is_some_and(|i| word_boundary(b, i, "default").is_some())
}

/// The parts of Go's declRe that scanTiers reads.
struct Decl {
    is_default: bool,
    is_async: bool,
    name: String,
}

/// Go's declRe: `^(export\s+)?(default\s+)?(async\s+)?(?:function\s*\*?\s*(ident)?|class\b\s*(ident)?|(?:const|let|var)\s+(ident))`.
fn match_decl(s: &str) -> Option<Decl> {
    let b = s.as_bytes();
    let mut i = 0;
    if let Some(j) = word_spaces(b, i, "export") {
        i = j;
    }
    let mut is_default = false;
    if let Some(j) = word_spaces(b, i, "default") {
        i = j;
        is_default = true;
    }
    let mut is_async = false;
    if let Some(j) = word_spaces(b, i, "async") {
        i = j;
        is_async = true;
    }
    let name = if b[i..].starts_with(b"function") {
        let mut j = skip_spaces(b, i + "function".len());
        if j < b.len() && b[j] == b'*' {
            j += 1;
        }
        j = skip_spaces(b, j);
        ident(b, j).to_string()
    } else if let Some(j) = word_boundary(b, i, "class") {
        ident(b, skip_spaces(b, j)).to_string()
    } else {
        let j = ["const", "let", "var"]
            .iter()
            .find_map(|w| word_spaces(b, i, w))?;
        let n = ident(b, j);
        if n.is_empty() {
            return None;
        }
        n.to_string()
    };
    Some(Decl {
        is_default,
        is_async,
        name,
    })
}

/// Moves past whitespace, comments and other decorators.
fn skip_decorator_trivia(src: &str, mut i: usize) -> usize {
    let b = src.as_bytes();
    while i < b.len() {
        match b[i] {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'/' if b.get(i + 1) == Some(&b'/') => match src[i..].find('\n') {
                Some(j) => i += j,
                None => return b.len(),
            },
            b'/' if b.get(i + 1) == Some(&b'*') => match src[i..].find("*/") {
                Some(j) => i += j + 2,
                None => return b.len(),
            },
            b'@' => {
                i += 1;
                while i < b.len() && (is_ident_byte(b[i]) || b[i] == b'.') {
                    i += 1;
                }
                if i < b.len() && b[i] == b'(' {
                    i = skip_parens(b, i);
                }
            }
            _ => return i,
        }
    }
    i
}

fn skip_parens(b: &[u8], mut i: usize) -> usize {
    let mut depth = 0i32;
    while i < b.len() {
        match b[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    i
}

fn line_of(src: &str, off: usize) -> u32 {
    1 + src.as_bytes()[..off.min(src.len())]
        .iter()
        .filter(|&&c| c == b'\n')
        .count() as u32
}

fn line_text(src: &str, line: u32) -> String {
    src.split('\n')
        .nth(line.saturating_sub(1) as usize)
        .unwrap_or("")
        .trim_end_matches('\r')
        .to_string()
}

fn binding_name<'a>(p: &'a BindingPattern<'a>) -> Option<&'a str> {
    p.get_binding_identifier().map(|id| id.name.as_str())
}

/// Names a top-level statement binds (Go's collectBound).
fn collect_bound(stmt: &Statement<'_>, bound: &mut HashSet<String>) {
    let add_decl = |d: &Declaration<'_>, bound: &mut HashSet<String>| match d {
        Declaration::FunctionDeclaration(f) => {
            if let Some(id) = &f.id {
                bound.insert(id.name.to_string());
            }
        }
        Declaration::ClassDeclaration(c) => {
            if let Some(id) = &c.id {
                bound.insert(id.name.to_string());
            }
        }
        Declaration::VariableDeclaration(v) => {
            for d in &v.declarations {
                if let Some(n) = binding_name(&d.id) {
                    bound.insert(n.to_string());
                }
            }
        }
        _ => {}
    };
    match stmt {
        Statement::ImportDeclaration(imp) if imp.import_kind != ImportOrExportKind::Type => {
            for s in imp.specifiers.iter().flatten() {
                let local = match s {
                    ImportDeclarationSpecifier::ImportSpecifier(s) => &s.local,
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => &s.local,
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => &s.local,
                };
                bound.insert(local.name.to_string());
            }
        }
        Statement::ExportDeclaration(e) => add_decl(&e.declaration, bound),
        Statement::ExportDefaultDeclaration(e) => match &e.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                if let Some(id) = &f.id {
                    bound.insert(id.name.to_string());
                }
            }
            ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                if let Some(id) = &c.id {
                    bound.insert(id.name.to_string());
                }
            }
            _ => {}
        },
        other => {
            if let Some(d) = other.as_declaration() {
                add_decl(d, bound);
            }
        }
    }
}

fn decl_names(d: &Declaration<'_>) -> Vec<String> {
    match d {
        Declaration::FunctionDeclaration(f) => {
            vec![
                f.id.as_ref()
                    .map(|i| i.name.to_string())
                    .unwrap_or_default(),
            ]
        }
        Declaration::ClassDeclaration(c) => {
            vec![
                c.id.as_ref()
                    .map(|i| i.name.to_string())
                    .unwrap_or_default(),
            ]
        }
        Declaration::VariableDeclaration(v) => v
            .declarations
            .iter()
            .filter_map(|d| binding_name(&d.id).map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// The export statements in Go's shape: whether it is a default export, its
/// local name (`export default P`), and the names it exports.
struct ExportInfo {
    is_default: bool,
    local: String,
    names: Vec<String>,
}

fn exports_of(prog: &Program<'_>) -> Vec<ExportInfo> {
    let mut out = Vec::new();
    for stmt in &prog.body {
        match stmt {
            Statement::ExportDefaultDeclaration(e) => {
                let (local, names) = match &e.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => (
                        String::new(),
                        vec![
                            f.id.as_ref()
                                .map(|i| i.name.to_string())
                                .unwrap_or_default(),
                        ],
                    ),
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => (
                        String::new(),
                        vec![
                            c.id.as_ref()
                                .map(|i| i.name.to_string())
                                .unwrap_or_default(),
                        ],
                    ),
                    // Go's parser drops `export default interface`.
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => continue,
                    other => match other.as_expression().map(Expression::without_parentheses) {
                        Some(Expression::Identifier(id)) => (id.name.to_string(), Vec::new()),
                        _ => (String::new(), Vec::new()),
                    },
                };
                out.push(ExportInfo {
                    is_default: true,
                    local,
                    names,
                });
            }
            Statement::ExportDeclaration(e) => out.push(ExportInfo {
                is_default: false,
                local: String::new(),
                names: decl_names(&e.declaration),
            }),
            Statement::ExportNamedDeclaration(e) => out.push(ExportInfo {
                is_default: false,
                local: String::new(),
                names: e
                    .specifiers
                    .iter()
                    .map(|s| s.local.name().to_string())
                    .collect(),
            }),
            _ => {}
        }
    }
    out
}

/// The function of the `export default <component expression>` statement
/// starting on `line` (Go's inlineDefaultComponent): Some(Some(async)) for
/// an inline function, Some(None) for a higher-order component application.
fn inline_default_component(prog: &Program<'_>, src: &str, line: u32) -> Option<Option<bool>> {
    for stmt in &prog.body {
        let Statement::ExportDefaultDeclaration(e) = stmt else {
            continue;
        };
        if line_of(src, e.span.start as usize) != line {
            continue;
        }
        let mut expr = e.declaration.as_expression()?.without_parentheses();
        if matches!(expr, Expression::Identifier(_)) {
            return None;
        }
        while let Expression::CallExpression(call) = expr {
            let Expression::Identifier(id) = call.callee.without_parentheses() else {
                return None;
            };
            let first = call.arguments.first()?.as_expression()?;
            if id.name != "memo" && id.name != "forwardRef" {
                return Some(None);
            }
            expr = first.without_parentheses();
            if matches!(expr, Expression::Identifier(_)) {
                return Some(None);
            }
        }
        return match expr {
            Expression::ArrowFunctionExpression(f) => Some(Some(f.r#async)),
            Expression::FunctionExpression(f) if !f.generator => Some(Some(f.r#async)),
            _ => None,
        };
    }
    None
}

const RENDERER_ASYNC_MSG: &str = "@renderer cannot be used on an async component";
const RENDERER_ASYNC_HINT: &str = "a renderer component runs in the browser, which async components never do; make it synchronous and load data in a parent or inside onMount";

/// Finds the tier decorators in `src`. None when there are none, or when the
/// file does not parse (the real compile then reports it).
pub fn scan_tiers(path: &Path, src: &str) -> Option<TierScan> {
    if !may_have_tier(src) {
        return None;
    }
    let cands = candidates(src);
    if cands.is_empty() {
        return None;
    }
    let mut marked = src.as_bytes().to_vec();
    for c in &cands {
        marked[c.at] = b'$';
        if matches!(marked.get(c.end), Some(b' ' | b'\t')) {
            marked[c.end] = b';';
        }
    }
    let marked = String::from_utf8(marked).ok()?;
    let allocator = Allocator::default();
    let source_type = crate::compile::source_type_for(path).with_module(true);
    let parsed = Parser::new(&allocator, &marked, source_type).parse();
    if parsed.diagnostics.has_errors() {
        return None;
    }
    let prog = parsed.program;
    let mut top: HashSet<(String, u32)> = HashSet::new();
    let mut bound: HashSet<String> = HashSet::new();
    for stmt in &prog.body {
        collect_bound(stmt, &mut bound);
        if let Statement::ExpressionStatement(es) = stmt
            && let Expression::Identifier(id) = &es.expression
        {
            top.insert((id.name.to_string(), line_of(src, id.span().start as usize)));
        }
    }

    let mut s = TierScan {
        source: String::new(),
        marks: Vec::new(),
        module_tier: String::new(),
        errors: Vec::new(),
    };
    for c in &cands {
        let line = line_of(src, c.at);
        let col = (c.at - src[..c.at].rfind('\n').map_or(0, |i| i + 1) + 1) as u32;
        let mut m = TierMark {
            tier: c.tier.to_string(),
            start: c.at,
            end: c.end,
            line,
            col,
            name: String::new(),
            is_default: false,
        };
        if !top.contains(&(format!("${}", c.tier), line)) {
            continue;
        }
        let mut fail = |msg: String, hint: String| {
            s.errors.push(TierError {
                line,
                col,
                message: msg,
                hint,
                code: if c.tier == "renderer" {
                    CODE_RENDERER_TIER
                } else {
                    CODE_TIER_DECORATOR
                },
                line_text: line_text(src, line),
            });
        };
        let rest = skip_decorator_trivia(src, c.end);
        let after = &src[rest..];
        // A file that binds the same name (`import { client } from "./x"`)
        // can mean a real class decorator. Only a class can take one, so
        // anything else carrying the tier name is a tier decorator.
        if bound.contains(c.tier) && is_class_decl(after) {
            continue;
        }
        let tier = c.tier;
        let Some(decl) = match_decl(after) else {
            if is_export_default(after) {
                if let Some(func) = inline_default_component(&prog, src, line_of(src, rest)) {
                    // `export default () => ...`, `export default memo(...)`,
                    // `export default withX(Inner)`: the file's default
                    // component, so the mark gives the file tier only.
                    let is_async = func == Some(true);
                    if is_async && tier == "renderer" {
                        fail(RENDERER_ASYNC_MSG.into(), RENDERER_ASYNC_HINT.into());
                        continue;
                    }
                    if is_async && !matches!(tier, "runtime" | "host" | "build" | "renderer") {
                        fail(
                            format!("@{tier} cannot be used on an async component"),
                            "an async component always renders per request; use @runtime or make it synchronous".into(),
                        );
                        continue;
                    }
                    m.is_default = true;
                    s.marks.push(m);
                    continue;
                }
                fail(
                    format!("@{tier} cannot be placed on `export default` of this expression"),
                    format!(
                        "put the decorator on a function, or name the component and export it by name: `@{tier}` above `const View = ...;` then `export default View;`"
                    ),
                );
            } else {
                fail(
                    format!("@{tier} must be placed on a function, class or const declaration"),
                    format!(
                        "put it on the line above the component, e.g. `@{tier}` then `export default function Stats() {{}}`"
                    ),
                );
            }
            continue;
        };
        m.is_default = decl.is_default;
        m.name = if decl.name == "extends" {
            String::new()
        } else {
            decl.name
        };
        if tier == "renderer" {
            if is_class_decl(after) {
                fail(
                    "@renderer must be placed on a function or const component, not a class".into(),
                    "write the renderer component as a function, e.g. `@renderer` then `export function Canvas(props) { ... }`".into(),
                );
                continue;
            }
            if decl.is_async {
                fail(RENDERER_ASYNC_MSG.into(), RENDERER_ASYNC_HINT.into());
                continue;
            }
            s.marks.push(m);
            continue;
        }
        if decl.is_async && !matches!(tier, "runtime" | "host" | "build") {
            fail(
                format!("@{tier} cannot be used on an async component"),
                "an async component always renders per request; use @runtime or make it synchronous".into(),
            );
            continue;
        }
        let conflicts: Vec<String> = s
            .marks
            .iter()
            .filter(|p| p.tier != "renderer" && p.name == m.name && p.is_default == m.is_default)
            .map(|p| p.tier.clone())
            .collect();
        for prev in conflicts {
            fail(
                format!("conflicting tier decorators @{prev} and @{tier} on one declaration"),
                "keep one of them".into(),
            );
        }
        s.marks.push(m);
    }
    if s.marks.is_empty() && s.errors.is_empty() {
        return None;
    }

    let exports = exports_of(&prog);
    let mut default_name = String::new();
    let mut has_default = false;
    let mut components = 0;
    for e in &exports {
        if e.is_default {
            has_default = true;
            default_name = e.local.clone();
        }
        for n in &e.names {
            if e.is_default {
                default_name = n.clone();
            } else if n.starts_with(|c: char| c.is_ascii_uppercase()) {
                components += 1;
            }
        }
    }
    let is_exported = |name: &str| exports.iter().any(|e| e.names.iter().any(|n| n == name));
    let mut sole: Option<usize> = None;
    for m in &s.marks {
        if matches!(m.tier.as_str(), "host" | "build" | "renderer") {
            continue;
        }
        let is_default =
            m.is_default || (has_default && !m.name.is_empty() && m.name == default_name);
        let is_sole = !has_default && components == 1 && is_exported(&m.name);
        if is_default || is_sole {
            s.module_tier = m.tier.clone();
            sole = Some(m.start);
        }
    }
    for m in &s.marks {
        if m.tier == "runtime" && sole != Some(m.start) {
            s.errors.push(TierError {
                line: m.line,
                col: m.col,
                message: "@runtime must be on the default export or the only exported component"
                    .into(),
                hint: format!(
                    "a runtime component is bundled per file; move {} into its own module",
                    m.name
                ),
                code: CODE_TIER_DECORATOR,
                line_text: line_text(src, m.line),
            });
        }
    }

    let mut blank = src.as_bytes().to_vec();
    for m in &s.marks {
        for b in &mut blank[m.start..m.end] {
            *b = b' ';
        }
    }
    s.source = String::from_utf8(blank).unwrap_or_else(|_| src.to_string());
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tier(src: &str) -> String {
        module_tier(Path::new("a.tsx"), src)
    }

    // Go's TestTierDecoratorForms.
    #[test]
    fn decorator_forms() {
        let cases = [
            (
                "same line",
                "@static export default function P() { return <p/>; }\n",
                "static",
            ),
            (
                "anonymous default",
                "@static\nexport default function () { return <p/>; }\n",
                "static",
            ),
            (
                "default by name",
                "@server\nfunction P() { return <p/>; }\nexport default P;\n",
                "server",
            ),
            (
                "sole component export",
                "@runtime\nexport const Live = () => <p/>;\nexport const config = {};\n",
                "runtime",
            ),
            (
                "not exported",
                "@server\nfunction Helper() { return <p/>; }\nexport default function P() { return <Helper/>; }\n",
                "",
            ),
            (
                "named next to a default",
                "@server\nexport function A() { return <p/>; }\nexport default function P() { return <A/>; }\n",
                "",
            ),
            (
                "comment between",
                "@client // interactive\n/** Docs. */\nexport default function P() { return <p/>; }\n",
                "client",
            ),
            (
                "other decorator between",
                "@server\n@log({ a: 1 })\nexport default class Box {}\nfunction log(o: any) { return (c: any) => c; }\n",
                "server",
            ),
            (
                "crlf",
                "@server\r\nexport default function P() { return <p/>; }\r\n",
                "server",
            ),
            (
                "async runtime",
                "@runtime\nexport default async function P() { return <p/>; }\n",
                "runtime",
            ),
        ];
        for (name, src, want) in cases {
            assert_eq!(tier(src), want, "{name}");
            let blanked = blank_tier_decorators(Path::new("a.tsx"), src);
            assert_eq!(blanked.len(), src.len(), "{name}");
            assert!(
                !blanked.contains(&format!("@{want}")) || want.is_empty(),
                "{name}"
            );
        }
    }

    #[test]
    fn blanks_keep_offsets_and_lines() {
        let src = "@server\nexport function helper() { return 1; }\n";
        let out = blank_tier_decorators(Path::new("a.ts"), src);
        assert_eq!(out, "       \nexport function helper() { return 1; }\n");
        let s = scan_tiers(Path::new("a.ts"), src).unwrap();
        assert_eq!(
            s.marks,
            vec![TierMark {
                tier: "server".into(),
                start: 0,
                end: 7,
                line: 1,
                col: 1,
                name: "helper".into(),
                is_default: false,
            }]
        );
    }

    #[test]
    fn declaration_kinds() {
        let p = Path::new("a.tsx");
        let s = scan_tiers(
            p,
            "@client\nconst Counter = () => <b/>;\n@static\nexport class Box {}\n@host\nexport async function readDb() { return 1; }\n@server export default function () { return <p/>; }\n",
        )
        .unwrap();
        let got: Vec<(&str, &str, bool)> = s
            .marks
            .iter()
            .map(|m| (m.tier.as_str(), m.name.as_str(), m.is_default))
            .collect();
        assert_eq!(
            got,
            [
                ("client", "Counter", false),
                ("static", "Box", false),
                ("host", "readDb", false),
                ("server", "", true),
            ]
        );
        assert_eq!(s.module_tier, "server");
        assert!(s.errors.is_empty(), "{:?}", s.errors);
        assert!(!s.source.contains('@'));
    }

    #[test]
    fn bom_and_crlf() {
        let src = "\u{feff}@server\r\nexport function f() { return 1; }\r\n";
        let s = scan_tiers(Path::new("a.ts"), src).unwrap();
        assert_eq!(s.marks[0].start, 3);
        assert_eq!(s.marks[0].name, "f");
        assert_eq!(
            s.source,
            "\u{feff}       \r\nexport function f() { return 1; }\r\n"
        );
    }

    #[test]
    fn not_a_decorator_is_kept() {
        let p = Path::new("a.tsx");
        let tpl = "export const s = `\n@server\nfunction x() {}\n`;\n";
        assert_eq!(blank_tier_decorators(p, tpl), tpl);
        let jsx = "export const el = <pre>\n@client\n</pre>;\n";
        assert_eq!(blank_tier_decorators(p, jsx), jsx);
        let class_body =
            "export class A {\n  @server\n  m() {}\n}\nfunction server(..._a: any[]) {}\n";
        assert_eq!(blank_tier_decorators(p, class_body), class_body);
        // A bound name on a class is a real decorator.
        let real = "import { client } from './c';\n@client\nexport class Box {}\n";
        assert_eq!(blank_tier_decorators(p, real), real);
        // Mid-line text is never a candidate.
        let mid = "export const a = 1; @server\n";
        assert_eq!(blank_tier_decorators(p, mid), mid);
        assert!(scan_tiers(p, "export const x = '@serverless';\n").is_none());
    }

    #[test]
    fn errors() {
        let p = Path::new("a.tsx");
        let s = scan_tiers(p, "@static\nexport async function P() { return <p/>; }\n").unwrap();
        assert_eq!(
            s.errors[0].message,
            "@static cannot be used on an async component"
        );
        assert_eq!(s.errors[0].code, CODE_TIER_DECORATOR);
        assert!(s.marks.is_empty());
        let s = scan_tiers(p, "@renderer\nexport class C {}\n").unwrap();
        assert_eq!(s.errors[0].code, CODE_RENDERER_TIER);
        let s = scan_tiers(p, "@server\nlet x;\n@server\n x = 1;\n").unwrap();
        assert_eq!(
            s.errors[0].message,
            "@server must be placed on a function, class or const declaration"
        );
        assert_eq!(s.errors[0].line, 3);
        let s = scan_tiers(p, "@server\n@client\nexport function A() {}\n").unwrap();
        assert!(
            s.errors[0]
                .message
                .starts_with("conflicting tier decorators @server and @client")
        );
        let s = scan_tiers(
            p,
            "@runtime\nexport function A() { return <p/>; }\nexport function B() { return <p/>; }\n",
        )
        .unwrap();
        assert_eq!(
            s.errors[0].message,
            "@runtime must be on the default export or the only exported component"
        );
        let s = scan_tiers(p, "@server\nexport default memo(() => <p/>);\n").unwrap();
        assert_eq!(s.module_tier, "server");
        let s = scan_tiers(p, "@static\nexport default async () => <p/>;\n").unwrap();
        assert_eq!(s.errors.len(), 1);
        let s = scan_tiers(p, "@static\nexport default 1 + 2;\n").unwrap();
        assert!(
            s.errors[0]
                .message
                .contains("`export default` of this expression")
        );
    }

    // Go's renderer_test.go cases.
    #[test]
    fn renderer() {
        let p = Path::new("a.tsx");
        let forms = [
            (
                "@renderer\nexport function Canvas() { return <div/>; }\n",
                "Canvas",
                "",
            ),
            (
                "@renderer\nexport const Canvas = () => <div/>;\n",
                "Canvas",
                "",
            ),
            (
                "@renderer\nexport default function Canvas() { return <div/>; }\n",
                "Canvas",
                "",
            ),
            (
                "@renderer export default function () { return <div/>; }\n",
                "",
                "",
            ),
            (
                "@renderer\n@client\nexport default function Canvas() { return <div/>; }\n",
                "Canvas",
                "client",
            ),
        ];
        for (src, decl, file_tier) in forms {
            let s = scan_tiers(p, src).unwrap();
            assert_eq!(s.module_tier, file_tier, "{src}");
            assert!(
                s.marks
                    .iter()
                    .any(|m| m.tier == "renderer" && m.name == decl),
                "{src}"
            );
            assert!(!s.source.contains("@renderer"), "{src}");
        }
        let s = scan_tiers(
            p,
            "@renderer\nexport async function Canvas() { return <div/>; }\n",
        )
        .unwrap();
        assert_eq!(s.errors[0].message, RENDERER_ASYNC_MSG);
        assert_eq!(s.errors[0].code, CODE_RENDERER_TIER);
        let s = scan_tiers(p, "@renderer\nexport class Canvas {}\n").unwrap();
        assert!(s.errors[0].message.contains("not a class"));
        let user = "import { renderer } from './deco';\n@renderer\nexport class Canvas {}\n";
        assert_eq!(blank_tier_decorators(p, user), user);
    }

    #[test]
    fn unparsable_file_is_left_alone() {
        let src = "@server\nexport function f( {\n";
        assert_eq!(blank_tier_decorators(Path::new("a.ts"), src), src);
    }
}
