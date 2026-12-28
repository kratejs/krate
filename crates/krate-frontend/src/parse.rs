//! Arena-backed parsing over oxc_parser and oxc_semantic.
//!
//! Go reference: internal/parser (ParseProgram, EnableTypeScript, errorAt)
//! and internal/lexer (ForFile, SplitLines).
//!
//! The AST lives in the caller's [`Allocator`]; dropping the allocator frees
//! the whole tree at once. [`parse`] returns the program together with its
//! [`Semantic`] model (scopes, symbols, references) and the syntax errors as
//! [`krate_diag::Diagnostic`] values shaped like Go parser errors.

use std::path::Path;

use krate_diag::Diagnostic;
use oxc_allocator::Allocator;
use oxc_ast::ast::Program;
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::{ParseOptions as OxcParseOptions, Parser};
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::SourceType;

pub use oxc_span::ModuleKind;

use crate::rename::{RenameReport, rename_shadowed};
use crate::source::{SourceKind, classify_source};

/// Go's cap on diagnostics collected for one file.
pub const MAX_ERRORS: usize = 100;

/// Options for [`parse`]. The defaults follow the file extension.
#[derive(Debug, Clone, Default)]
pub struct ParseOptions {
    /// Overrides the source type derived from the path.
    pub source_type: Option<SourceType>,
    /// Overrides the module goal (script, module, unambiguous, CommonJS).
    pub module_kind: Option<ModuleKind>,
    /// Skips semantic early errors (redeclarations, strict mode rules, ...).
    /// The scope and symbol tables are built either way.
    pub skip_semantic_errors: bool,
    /// Keeps `ParenthesizedExpression` nodes in the AST (oxc default: off
    /// here, as in Go, whose AST has no parentheses).
    pub preserve_parens: bool,
    /// Allows `return` at the top level.
    pub allow_return_outside_function: bool,
    /// Renames shadowed bindings as Go's TypeScript parser does (see
    /// [`crate::rename`]). `None` follows Go: on for TypeScript sources
    /// (`.ts`, `.tsx`, `.mts`, `.cts`), off for JavaScript. The pass only
    /// runs on a file that parsed without syntax errors.
    pub rename_shadowed: Option<bool>,
}

impl ParseOptions {
    fn renames(&self, st: SourceType) -> bool {
        self.rename_shadowed.unwrap_or(st.is_typescript())
    }
}

/// A parsed file. The program and the semantic model borrow the arena.
pub struct Parsed<'a> {
    pub program: &'a Program<'a>,
    pub semantic: Semantic<'a>,
    pub source_type: SourceType,
    /// Parser and semantic errors, in that order, deduplicated by position
    /// and capped at [`MAX_ERRORS`] as in Go.
    pub errors: Vec<Diagnostic>,
    /// The parser stopped early; the program is empty or partial.
    pub panicked: bool,
    /// What the shadowed-name renaming did, when it ran.
    pub rename: Option<RenameReport>,
}

impl Parsed<'_> {
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }
}

/// The source type Krate uses for a file, from its extension.
///
/// - `.tsx`: TypeScript with JSX.
/// - `.ts`, `.mts`, `.cts`: TypeScript without JSX (Go's `lexer.ForFile`
///   never opens JSX there, like tsc and esbuild).
/// - `.jsx`, `.js`, `.mjs`, `.cjs` and anything else: JavaScript with JSX,
///   as Go's lexer keeps JSX enabled for every non-TS file.
///
/// The module goal follows oxc: `.mjs`/`.mts` are modules, `.cjs`/`.cts`
/// CommonJS, and the rest unambiguous (a module only if it has import,
/// export or `import.meta`, which is also when Go's TypeScript mode turns
/// strict mode on).
pub fn source_type_for_path(path: &Path) -> SourceType {
    if let Ok(st) = SourceType::from_path(path) {
        return if st.is_javascript() {
            st.with_jsx(true)
        } else {
            st
        };
    }
    source_type_for_kind(classify_source(path).unwrap_or(SourceKind::Js))
}

/// The source type for a [`SourceKind`] when no extension is available.
pub fn source_type_for_kind(kind: SourceKind) -> SourceType {
    match kind {
        SourceKind::Tsx => SourceType::tsx(),
        SourceKind::Ts => SourceType::ts(),
        SourceKind::Jsx | SourceKind::Js => SourceType::jsx().with_unambiguous(true),
    }
}

fn resolve_source_type(path: &Path, opts: &ParseOptions) -> SourceType {
    let mut st = opts
        .source_type
        .unwrap_or_else(|| source_type_for_path(path));
    if let Some(kind) = opts.module_kind {
        st = match kind {
            ModuleKind::Script => st.with_script(true),
            ModuleKind::Module => st.with_module(true),
            ModuleKind::Unambiguous => st.with_unambiguous(true),
            ModuleKind::CommonJS => st.with_commonjs(true),
        };
    }
    st
}

/// Parses `source` and builds its semantic model.
///
/// Semantic early errors are checked only when the parse itself succeeded,
/// so a syntax error is not followed by noise from a partial tree.
pub fn parse<'a>(
    alloc: &'a Allocator,
    path: impl AsRef<Path>,
    source: &'a str,
    opts: &ParseOptions,
) -> Parsed<'a> {
    let path = path.as_ref();
    let source_type = resolve_source_type(path, opts);
    let ret = Parser::new(alloc, source, source_type)
        .with_options(oxc_options(opts))
        .parse();
    let panicked = ret.fatal_error;
    let file = path.to_string_lossy();
    let mut errors = ErrorSink::new(&file, source);
    errors.extend(ret.diagnostics.errors());
    let parse_ok = errors.list.is_empty();

    let program: &'a mut Program<'a> = alloc.alloc(ret.program);
    let rename = (parse_ok && opts.renames(source_type)).then(|| rename_shadowed(alloc, program));
    let program: &'a Program<'a> = program;
    let built = SemanticBuilder::new()
        .with_check_syntax_error(parse_ok && !opts.skip_semantic_errors)
        .build(program);
    if parse_ok && !opts.skip_semantic_errors {
        errors.extend(built.diagnostics.errors());
    }
    Parsed {
        program,
        semantic: built.semantic,
        source_type: program.source_type,
        errors: errors.list,
        panicked,
        rename,
    }
}

/// Parses without semantic analysis and returns the owned program, for
/// callers that mutate the tree and run `SemanticBuilder` themselves. The
/// shadowed-name renaming runs as in [`parse`]; callers that need its
/// report turn it off and call [`rename_shadowed`] themselves.
pub fn parse_program<'a>(
    alloc: &'a Allocator,
    path: impl AsRef<Path>,
    source: &'a str,
    opts: &ParseOptions,
) -> (Program<'a>, Vec<Diagnostic>) {
    let path = path.as_ref();
    let source_type = resolve_source_type(path, opts);
    let ret = Parser::new(alloc, source, source_type)
        .with_options(oxc_options(opts))
        .parse();
    let file = path.to_string_lossy();
    let mut errors = ErrorSink::new(&file, source);
    errors.extend(ret.diagnostics.errors());
    let mut program = ret.program;
    if errors.list.is_empty() && opts.renames(source_type) {
        rename_shadowed(alloc, &mut program);
    }
    (program, errors.list)
}

fn oxc_options(opts: &ParseOptions) -> OxcParseOptions {
    OxcParseOptions {
        preserve_parens: opts.preserve_parens,
        allow_return_outside_function: opts.allow_return_outside_function,
        // Go validates regular expression bodies (early errors).
        parse_regular_expression: true,
        ..OxcParseOptions::default()
    }
}

struct ErrorSink<'s> {
    file: &'s str,
    source: &'s str,
    seen: Vec<u32>,
    list: Vec<Diagnostic>,
}

impl<'s> ErrorSink<'s> {
    fn new(file: &'s str, source: &'s str) -> Self {
        Self {
            file,
            source,
            seen: Vec::new(),
            list: Vec::new(),
        }
    }

    fn extend<'d>(&mut self, errs: impl Iterator<Item = &'d OxcDiagnostic>) {
        for e in errs {
            if self.list.len() >= MAX_ERRORS {
                return;
            }
            let off = error_offset(e);
            // Go keeps one error per token offset.
            if let Some(off) = off {
                if self.seen.contains(&off) {
                    continue;
                }
                self.seen.push(off);
            }
            self.list.push(to_diagnostic(
                self.file,
                self.source,
                e,
                off.map(|o| o as usize),
            ));
        }
    }
}

/// The primary label, else the last one: oxc lists related sites ("declared
/// here", "opened here") before the offending one.
fn error_offset(e: &OxcDiagnostic) -> Option<u32> {
    let labels = &e.labels;
    labels
        .iter()
        .find(|l| l.primary())
        .or_else(|| labels.last())
        .map(|l| l.offset())
}

/// Converts an oxc error into the Go diagnostic shape: `file:line:col`,
/// a lowercase message, the source line, and oxc's help text as the hint.
pub fn to_diagnostic(
    file: &str,
    source: &str,
    e: &OxcDiagnostic,
    off: Option<usize>,
) -> Diagnostic {
    let message = go_style_message(&e.message);
    let hint = e.help.as_deref().unwrap_or("").to_string();
    match off {
        Some(off) => {
            let loc = locate(source, off);
            Diagnostic::new(file, loc.line, loc.col, message, hint, loc.text).with_code("KR1001")
        }
        // Go reports position-less errors at 1:1.
        None => {
            let first = split_lines(source).next().unwrap_or("").to_string();
            Diagnostic::new(file, 1, 1, message, hint, first).with_code("KR1001")
        }
    }
}

/// Go parser messages start lowercase and carry no trailing period.
fn go_style_message(msg: &str) -> String {
    let msg = msg.trim().trim_end_matches('.');
    let mut chars = msg.chars();
    match (chars.next(), chars.next()) {
        (Some(c), Some(n)) if c.is_ascii_uppercase() && !n.is_ascii_uppercase() => {
            let mut s = String::with_capacity(msg.len());
            s.push(c.to_ascii_lowercase());
            s.push_str(&msg[1..]);
            s
        }
        _ => msg.to_string(),
    }
}

/// A 1-based position and the text of its line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub line: i64,
    /// 1-based column in UTF-16 code units, as the Go lexer counts.
    pub col: i64,
    pub text: String,
}

/// Locates byte offset `off` using the Go lexer's line terminators
/// (`\r\n`, `\n`, `\r`, U+2028, U+2029).
pub fn locate(source: &str, off: usize) -> Location {
    let mut off = off.min(source.len());
    while !source.is_char_boundary(off) {
        off -= 1;
    }
    let mut line = 1i64;
    let mut start = 0usize;
    let bytes = source.as_bytes();
    let mut i = 0usize;
    while i < off {
        match bytes[i] {
            b'\n' => {
                i += 1;
                line += 1;
                start = i;
            }
            b'\r' => {
                i += 1;
                if i < bytes.len() && bytes[i] == b'\n' {
                    i += 1;
                }
                line += 1;
                start = i;
            }
            0xE2 if i + 2 < bytes.len()
                && bytes[i + 1] == 0x80
                && (bytes[i + 2] == 0xA8 || bytes[i + 2] == 0xA9) =>
            {
                i += 3;
                line += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    // An offset inside a CRLF pair stays on the line before it.
    let start = start.min(off);
    let col = source[start..off].encode_utf16().count() as i64 + 1;
    let text = split_lines(&source[start..])
        .next()
        .unwrap_or("")
        .to_string();
    Location { line, col, text }
}

/// Splits like Go's `lexer.SplitLines`, without terminators.
pub fn split_lines(src: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(src);
    std::iter::from_fn(move || {
        let s = rest?;
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'\n' => {
                    rest = Some(&s[i + 1..]);
                    return Some(&s[..i]);
                }
                b'\r' => {
                    let skip = if b.get(i + 1) == Some(&b'\n') { 2 } else { 1 };
                    rest = Some(&s[i + skip..]);
                    return Some(&s[..i]);
                }
                0xE2 if i + 2 < b.len()
                    && b[i + 1] == 0x80
                    && (b[i + 2] == 0xA8 || b[i + 2] == 0xA9) =>
                {
                    rest = Some(&s[i + 3..]);
                    return Some(&s[..i]);
                }
                _ => i += 1,
            }
        }
        rest = None;
        Some(s)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxc_ast::ast::{Expression, Statement};
    use oxc_semantic::SymbolFlags;

    fn st(path: &str) -> SourceType {
        source_type_for_path(Path::new(path))
    }

    #[test]
    fn maps_extensions_to_source_types() {
        let tsx = st("a.tsx");
        assert!(tsx.is_typescript() && tsx.is_jsx() && tsx.is_unambiguous());
        for p in ["a.ts", "a.mts", "a.cts"] {
            let t = st(p);
            assert!(t.is_typescript() && !t.is_jsx(), "{p}");
        }
        assert!(st("a.mts").is_module());
        assert!(st("a.cts").is_commonjs());
        for p in ["a.js", "a.jsx", "a.mjs", "a.cjs", "a.unknown"] {
            let t = st(p);
            assert!(t.is_javascript() && t.is_jsx(), "{p}");
        }
        assert!(st("a.mjs").is_module());
        assert!(st("a.cjs").is_commonjs());
        assert!(st("a.js").is_unambiguous());
    }

    #[test]
    fn parses_tsx_generics_and_arrows() {
        let alloc = Allocator::default();
        let src = "import { h } from 'k';\n\
                   const id = <T,>(x: T): T => x;\n\
                   function map<A, B>(xs: A[], f: (a: A) => B): B[] { return xs.map(f); }\n\
                   export const App = () => <div class=\"a\">{map([1], (n) => n + 1)}</div>;\n";
        let p = parse(&alloc, "app.tsx", src, &ParseOptions::default());
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        assert!(p.source_type.is_module());
        assert_eq!(p.program.body.len(), 4);
        let Statement::VariableDeclaration(v) = &p.program.body[1] else {
            panic!("expected a variable declaration");
        };
        let init = v.declarations[0].init.as_ref().unwrap();
        let Expression::ArrowFunctionExpression(arrow) = init else {
            panic!("expected an arrow");
        };
        assert!(arrow.type_parameters.is_some());
    }

    #[test]
    fn jsx_follows_go_file_rules() {
        let src = "const a = <b>hi</b>;\n";
        for (path, ok) in [
            ("a.tsx", true),
            ("a.jsx", true),
            ("a.js", true),
            ("a.mjs", true),
            ("a.cjs", true),
            ("a.ts", false),
            ("a.mts", false),
            ("a.cts", false),
        ] {
            let alloc = Allocator::default();
            let p = parse(&alloc, path, src, &ParseOptions::default());
            assert_eq!(p.errors.is_empty(), ok, "{path}: {:?}", p.errors);
        }
        // `<T>x` is a type assertion in .ts, not JSX.
        let alloc = Allocator::default();
        let p = parse(
            &alloc,
            "a.ts",
            "let n = <number>x;",
            &ParseOptions::default(),
        );
        assert!(p.errors.is_empty(), "{:?}", p.errors);
    }

    #[test]
    fn queries_scopes_and_symbols() {
        let alloc = Allocator::default();
        let src = "const a = 1;\nfunction f(b) { let c = a + b; return c; }\nf(a);\nundef;\n";
        let p = parse(&alloc, "x.js", src, &ParseOptions::default());
        assert!(p.errors.is_empty());
        let scoping = p.semantic.scoping();
        let root = scoping.root_scope_id();
        let a = scoping
            .get_binding(root, "a".into())
            .expect("a bound at top level");
        assert!(scoping.symbol_flags(a).contains(SymbolFlags::ConstVariable));
        assert_eq!(scoping.get_resolved_reference_ids(a).len(), 2);
        let f = scoping.get_binding(root, "f".into()).expect("f bound");
        assert!(scoping.symbol_flags(f).is_function());
        assert!(scoping.get_binding(root, "c".into()).is_none());
        let c = scoping
            .symbol_ids()
            .find(|&s| scoping.symbol_name(s) == "c")
            .expect("c declared");
        assert_ne!(scoping.symbol_scope_id(c), root);
        assert!(scoping.root_unresolved_references().contains_key("undef"));
    }

    #[test]
    fn reports_go_shaped_diagnostics() {
        let alloc = Allocator::default();
        let src = "const ok = 1;\nlet x = (1 + ;\n";
        let p = parse(&alloc, "src/page.tsx", src, &ParseOptions::default());
        assert_eq!(p.errors.len(), 1, "{:?}", p.errors);
        let d = &p.errors[0];
        assert_eq!(d.file, "src/page.tsx");
        assert_eq!((d.line, d.col), (2, 14));
        assert_eq!(d.source, "let x = (1 + ;");
        assert!(
            d.message.starts_with(|c: char| c.is_lowercase()),
            "{}",
            d.message
        );
        assert!(!d.message.ends_with('.'));
    }

    #[test]
    fn reports_semantic_early_errors() {
        let alloc = Allocator::default();
        let src = "let a;\nlet a;\n";
        let p = parse(&alloc, "x.js", src, &ParseOptions::default());
        assert_eq!(p.errors.len(), 1, "{:?}", p.errors);
        assert_eq!((p.errors[0].line, p.errors[0].col), (2, 5));
        let skip = ParseOptions {
            skip_semantic_errors: true,
            ..ParseOptions::default()
        };
        let alloc = Allocator::default();
        assert!(parse(&alloc, "x.js", src, &skip).errors.is_empty());
    }

    #[test]
    fn strict_mode_follows_module_goal() {
        let src = "with (o) {}\n";
        let alloc = Allocator::default();
        assert!(
            parse(&alloc, "a.js", src, &ParseOptions::default())
                .errors
                .is_empty()
        );
        let alloc = Allocator::default();
        assert!(
            !parse(&alloc, "a.mjs", src, &ParseOptions::default())
                .errors
                .is_empty()
        );
        let alloc = Allocator::default();
        let src = "export {};\nwith (o) {}\n";
        assert!(
            !parse(&alloc, "a.js", src, &ParseOptions::default())
                .errors
                .is_empty()
        );
    }

    #[test]
    fn locates_with_go_line_terminators_and_utf16_columns() {
        let src = "a\r\nb\u{2028}\u{1F600}x\rlast";
        let off = src.find('x').unwrap();
        let loc = locate(src, off);
        assert_eq!((loc.line, loc.col), (3, 3));
        assert_eq!(loc.text, "\u{1F600}x");
        let loc = locate(src, src.len());
        assert_eq!((loc.line, loc.col, loc.text.as_str()), (4, 5, "last"));
        let lines: Vec<_> = split_lines(src).collect();
        assert_eq!(lines, ["a", "b", "\u{1F600}x", "last"]);
    }
}
