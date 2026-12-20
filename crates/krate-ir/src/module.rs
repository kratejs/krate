//! A parsed and analyzed module.

use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::Program;
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{SourceType, Span};
use rustc_hash::FxHashSet;

use crate::analysis::components::{DiscoverInput, discover};
use crate::analysis::reactivity::Cx;
use crate::analysis::{Components, Imports, Reactivity, TierConfig};

/// A syntax error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub span: Span,
}

/// One source module: its AST and semantic model in the page's arena, and
/// the component analysis.
pub struct Module<'a> {
    pub path: &'a str,
    /// The source the AST was parsed from (tier decorators blanked; every
    /// offset matches the original).
    pub source: &'a str,
    pub program: &'a Program<'a>,
    pub semantic: Semantic<'a>,
    pub imports: Imports<'a>,
    pub components: Components<'a>,
    reactivity: Reactivity<'a>,
    /// Start offsets of call expressions outside any function.
    module_calls: FxHashSet<u32>,
    newlines: std::sync::OnceLock<Vec<u32>>,
}

impl<'a> Module<'a> {
    /// Parses and analyzes a module. The AST lives in `alloc`.
    pub fn parse(
        alloc: &'a Allocator,
        path: &str,
        source: &str,
        config: &TierConfig,
    ) -> Result<Self, Vec<ParseError>> {
        let scan = krate_jseval::tiers::scan_tiers(Path::new(path), source);
        let (text, marks) = match scan {
            Some(s) => (s.source, s.marks),
            None => (source.to_owned(), Vec::new()),
        };
        let path = alloc.alloc_str(path);
        let text: &'a str = alloc.alloc_str(&text);
        let source_type = SourceType::from_path(path).unwrap_or_else(|_| SourceType::tsx());
        let ret = Parser::new(alloc, text, source_type).parse();
        if ret.diagnostics.has_errors() {
            return Err(ret
                .diagnostics
                .errors()
                .map(|e| ParseError {
                    message: e.message.to_string(),
                    span: e
                        .labels
                        .first()
                        .map(|l| Span::new(l.offset(), l.offset() + l.len()))
                        .unwrap_or_default(),
                })
                .collect());
        }
        let program: &'a Program<'a> = alloc.alloc(ret.program);
        let semantic = SemanticBuilder::new()
            .with_build_nodes(true)
            .build(program)
            .semantic;
        let imports = Imports::collect(program);
        let components = discover(&DiscoverInput {
            semantic: &semantic,
            imports: &imports,
            path,
            source,
            tier_marks: &marks,
            config,
        });
        let module_calls = module_level_calls(&semantic);
        Ok(Module {
            path,
            source: text,
            program,
            semantic,
            imports,
            components,
            reactivity: Reactivity::default(),
            module_calls,
            newlines: Default::default(),
        })
    }

    /// The analysis context for dependency queries.
    pub fn cx(&self) -> Cx<'_, 'a> {
        Cx {
            semantic: &self.semantic,
            imports: &self.imports,
            components: &self.components,
            reactivity: &self.reactivity,
        }
    }

    /// Start offsets of the calls that run when the module is evaluated.
    pub fn module_level_calls(&self) -> &FxHashSet<u32> {
        &self.module_calls
    }

    /// Whether a call runs when the module is evaluated (it is not inside
    /// any function).
    pub fn is_module_level_call(&self, span: Span) -> bool {
        self.module_calls.contains(&span.start)
    }

    /// 1-based column (in characters) of an offset.
    pub fn col_of(&self, offset: u32) -> usize {
        let end = (offset as usize).min(self.source.len());
        let line_start = self.source[..end].rfind('\n').map_or(0, |i| i + 1);
        self.source[line_start..end].chars().count() + 1
    }

    /// 1-based line of an offset.
    pub fn line_of(&self, offset: u32) -> usize {
        // Many component locations can refer to one large source file.
        // Index LF bytes once, preserving offsets at the newline itself.
        let lines = self.newlines.get_or_init(|| {
            self.source
                .match_indices('\n')
                .map(|(i, _)| i as u32)
                .collect()
        });
        lines.partition_point(|&i| i < offset) + 1
    }
}

fn module_level_calls(semantic: &Semantic<'_>) -> FxHashSet<u32> {
    let nodes = semantic.nodes();
    let mut out = FxHashSet::default();
    for node in nodes.iter() {
        let AstKind::CallExpression(c) = node.kind() else {
            continue;
        };
        let in_function = nodes.ancestors(node.id()).skip(1).any(|n| {
            matches!(
                n.kind(),
                AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) | AstKind::Class(_)
            )
        });
        if !in_function {
            out.insert(c.span.start);
        }
    }
    out
}
