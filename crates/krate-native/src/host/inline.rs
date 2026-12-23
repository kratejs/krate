//! Takes the host functions out of a module of the UI.
//!
//! The UI keeps a stub in the place of each function, on the same lines. The
//! functions go to a module of their own, with the imports they use.

use std::collections::HashSet;
use std::fmt::Write as _;

use krate_diag::Diagnostic;
use krate_frontend::parse::Parsed;
use krate_jseval::tiers::TierScan;
use oxc_ast::ast::{ImportDeclaration, ImportDeclarationSpecifier, Program, Statement};
use oxc_semantic::{Scoping, Semantic, SymbolId};
use oxc_span::{GetSpan, Span};

use super::exports::{Kind, Others, Stuck, Types};
use super::stub::Needs;
use crate::placement::{HostFunc, line_of};
use crate::project::{SourceFile, names_of};
use crate::sites::{Fun, Site, collect};

const SPLIT: &str = "KR7191";
const NOT_BAKED: &str = "KR7244";

/// A host function that was in a module of the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub name: String,
    pub kind: Kind,
    /// Its values are made while the app is built.
    pub build: bool,
    /// The line of its declaration in the module of the UI.
    pub line: usize,
    pub stuck: Vec<Stuck>,
    /// The lines of its text in the new module, and in the old one.
    new_lines: std::ops::Range<usize>,
    old_line: usize,
    old_column: usize,
}

/// A module of the UI and what was in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split {
    /// The module of the UI without its host functions.
    pub ui: String,
    /// The module with the functions, for the host.
    pub host: String,
    pub moved: Vec<Moved>,
}

impl Split {
    /// The same for a position of a source map, whose lines count from zero.
    pub fn origin_of(&self, line: u32, column: u32) -> (u32, u32) {
        let new = line as usize + 1;
        let own = self.moved.iter().find(|m| m.new_lines.start == new);
        // `export ` stands before the text in the new module.
        let column = own.map_or(column, |m| column.saturating_sub(7) + m.old_column as u32);
        (self.origin(new) as u32 - 1, column)
    }

    /// The line in the module of the UI that a line of the new one is from.
    pub fn origin(&self, line: usize) -> usize {
        let own = self.moved.iter().find(|m| m.new_lines.contains(&line));
        match own {
            Some(m) => m.old_line + (line - m.new_lines.start),
            None => self.moved.first().map_or(1, |m| m.line),
        }
    }
}

/// One function on its way.
struct Piece<'f> {
    f: &'f HostFunc,
    /// The declaration without its decorator and `export`.
    own: Span,
    /// The whole of it.
    all: Span,
    kind: Kind,
    default: bool,
    stuck: Vec<Stuck>,
}

/// Splits the inline host functions `funcs` out of a module. `id` names the
/// module in the ids of host functions.
pub fn split(
    f: &SourceFile,
    (id, client): (&str, &str),
    funcs: &[HostFunc],
    parsed: &Parsed<'_>,
    tiers: Option<&TierScan>,
    others: &mut dyn Others,
) -> Result<Split, Vec<Diagnostic>> {
    let sites = collect(parsed.program, tiers);
    let names_in = names_of(parsed.program);
    let types = Types::of(parsed.program);
    let mut errors = Vec::new();
    let mut names = HashSet::new();
    let mut pieces: Vec<Piece<'_>> = Vec::new();
    let mut sorted: Vec<&HostFunc> = funcs.iter().collect();
    sorted.sort_by_key(|f| f.range.start);
    for func in sorted {
        let start = func.range.start as u32;
        // One inside of another goes with it.
        if pieces.last().is_some_and(|p| start < p.all.end) {
            continue;
        }
        let mut refuse = |code, message: String, hint: &str| {
            errors.push(f.at_line(func.line, code, message, hint));
        };
        let name = &func.name;
        if name.is_empty() || name == "default" {
            refuse(
                SPLIT,
                "an anonymous default-exported host function cannot be split out of the UI module"
                    .into(),
                "give the function a name, or move it to a `.host.ts` module",
            );
            continue;
        }
        if !names.insert(name) {
            refuse(
                SPLIT,
                format!(
                    "two inline host functions named {name} in one module share the host id {id}#{name}"
                ),
                "rename one of them",
            );
            continue;
        }
        let site = sites.iter().find(|s| s.range.start == start);
        let Some((own, default)) = site.and_then(|s| declaration(parsed.program, &names_in, s))
        else {
            refuse(
                SPLIT,
                format!("cannot split host function {name} out of the UI module"),
                "declare it alone, with `function` or `const name = async () => { ... }`",
            );
            continue;
        };
        let site = site.expect("found above");
        let (generator, params) = match site.fun {
            Fun::Function(f) => (f.generator, &f.params),
            Fun::Arrow(f) => (false, &f.params),
        };
        if func.build && (generator || default) {
            let why = if default {
                "a default export"
            } else {
                "a generator"
            };
            refuse(
                NOT_BAKED,
                format!("build function {name} is {why}, which cannot be baked"),
                "a build function is a named function that returns one value",
            );
            continue;
        }
        pieces.push(Piece {
            f: func,
            own,
            all: site.range,
            kind: if generator { Kind::Stream } else { Kind::Func },
            default,
            stuck: types.stuck(params, others),
        });
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(cut(f, (id, client), &pieces, parsed.program, &names_in))
}

/// The declaration of a site by itself, and whether it is the default export.
fn declaration(
    program: &Program<'_>,
    semantic: &Semantic<'_>,
    site: &Site<'_>,
) -> Option<(Span, bool)> {
    let end = site.range.end;
    let own = match site.fun {
        Fun::Function(f) if f.is_declaration() => Span::new(f.span.start, end),
        // A binding: from its `const`, which must have no other.
        fun => {
            let inside = |v: &oxc_ast::ast::VariableDeclaration<'_>| {
                v.span.contains_inclusive(fun.span())
                    && v.declarations.len() == 1
                    && v.declarations[0]
                        .init
                        .as_ref()
                        .is_some_and(|i| i.get_inner_expression().span() == fun.span())
            };
            let mut nodes = semantic.nodes().iter();
            let span = nodes.find_map(|n| match n.kind() {
                oxc_ast::AstKind::VariableDeclaration(v) if inside(v) => Some(v.span),
                _ => None,
            })?;
            Span::new(span.start, end.max(span.end))
        }
    };
    let default = site.top && program.body.iter().any(
        |s| matches!(s, Statement::ExportDefaultDeclaration(e) if e.span.contains_inclusive(own)),
    );
    Some((own, default))
}

fn text(of: &str, span: Span) -> &str {
    &of[span.start as usize..span.end as usize]
}

fn cut(
    f: &SourceFile,
    (id, client): (&str, &str),
    pieces: &[Piece<'_>],
    program: &Program<'_>,
    semantic: &Semantic<'_>,
) -> Split {
    // The text with its decorators: the UI keeps those of other functions.
    let source = &*f.text;
    let uses = Uses::of(semantic, pieces);
    let mut needs = Needs::default();
    let mut edits: Vec<(Span, String)> = Vec::new();
    for p in pieces {
        let name = &p.f.name;
        let value = needs.function(&format!("{id}#{name}"), p.kind, p.f.build);
        let before = if p.f.exported && !p.default {
            "export "
        } else {
            ""
        };
        let after = if p.default {
            format!(" export default {name};")
        } else {
            String::new()
        };
        edits.push((p.all, format!("{before}const {name} = {value};{after}")));
    }
    // What the functions use of the imports, and what is left to the UI.
    let mut host = format!("// generated from {}\n", f.rel);
    for statement in &program.body {
        let Statement::ImportDeclaration(import) = statement else {
            continue;
        };
        if let Some(own) = narrowed(source, import, |s| uses.moved.contains(&s)) {
            let _ = writeln!(host, "{own}");
            let names = import.specifiers.as_ref().map_or(0, |s| s.len());
            let kept = narrowed(source, import, |s| {
                uses.left.contains(&s) || !uses.moved.contains(&s)
            });
            let still = import
                .specifiers
                .iter()
                .flatten()
                .filter(|s| {
                    let symbol = s.local().symbol_id();
                    uses.left.contains(&symbol) || !uses.moved.contains(&symbol)
                })
                .count();
            if still < names {
                edits.push((import.span, kept.unwrap_or_default()));
            }
        }
    }
    let mut moved = Vec::new();
    for p in pieces {
        let from = line_of(&host, host.len());
        // Without the types of the UI file nothing changes: it stays TypeScript.
        let body = text(source, p.own).trim_end();
        let _ = writeln!(host, "export {body}");
        moved.push(Moved {
            name: p.f.name.clone(),
            kind: p.kind,
            build: p.f.build,
            line: p.f.line,
            stuck: p.stuck.clone(),
            new_lines: from..line_of(&host, host.len()),
            old_line: line_of(source, p.own.start as usize),
            old_column: column_of(source, p.own.start as usize),
        });
    }
    edits.sort_by_key(|(span, _)| span.start);
    let mut ui = String::with_capacity(source.len());
    let mut at = 0;
    for (span, new) in edits {
        ui.push_str(&source[at..span.start as usize]);
        ui.push_str(&new);
        // Everything below stays on its line.
        ui.extend(text(source, span).chars().filter(|c| *c == '\n'));
        at = span.end as usize;
    }
    ui.push_str(&source[at..]);
    if !ui.ends_with('\n') {
        ui.push('\n');
    }
    ui.push_str(&needs.import(client));
    Split { ui, host, moved }
}

/// The column of a byte, in the units of source maps.
fn column_of(text: &str, at: usize) -> usize {
    let line = text[..at].rfind('\n').map_or(0, |n| n + 1);
    text[line..at].encode_utf16().count()
}

/// The imported names that the functions use, and those the rest does.
struct Uses {
    moved: HashSet<SymbolId>,
    left: HashSet<SymbolId>,
}

impl Uses {
    fn of(semantic: &Semantic<'_>, pieces: &[Piece<'_>]) -> Self {
        let scoping: &Scoping = semantic.scoping();
        let mut all = Self {
            moved: HashSet::new(),
            left: HashSet::new(),
        };
        for (_, &symbol) in scoping.get_bindings(scoping.root_scope_id()) {
            for r in scoping.get_resolved_references(symbol) {
                let at = semantic.nodes().get_node(r.node_id()).kind().span();
                let inside = pieces.iter().any(|p| p.all.contains_inclusive(at));
                if inside {
                    all.moved.insert(symbol);
                } else {
                    all.left.insert(symbol);
                }
            }
        }
        all
    }
}

/// An import with some of its names, or none when it has none of them.
fn narrowed(
    source: &str,
    import: &ImportDeclaration<'_>,
    keep: impl Fn(SymbolId) -> bool,
) -> Option<String> {
    let kept = |s: &&ImportDeclarationSpecifier<'_>| keep(s.local().symbol_id());
    let (mut parts, mut named) = (Vec::new(), Vec::new());
    for s in import.specifiers.iter().flatten().filter(kept) {
        let written = text(source, s.span());
        match s {
            ImportDeclarationSpecifier::ImportSpecifier(_) => named.push(written),
            _ => parts.push(written.to_owned()),
        }
    }
    if !named.is_empty() {
        parts.push(format!("{{ {} }}", named.join(", ")));
    }
    if parts.is_empty() {
        return None;
    }
    let kind = if import.import_kind.is_type() {
        "type "
    } else {
        ""
    };
    // From the name of the module on, with its attributes.
    let rest = text(source, Span::new(import.source.span.start, import.span.end));
    let rest = rest.trim_end_matches(';');
    Some(format!("import {kind}{} from {rest};", parts.join(", ")))
}
