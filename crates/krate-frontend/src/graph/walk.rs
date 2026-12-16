//! The module graph from entry files: Go's Bundle traversal (bundler.go
//! resolveModule and resolveModuleImports). Preorder depth first, one visit
//! per absolute path, so cycles end at the first repeat. A `?query` import
//! (`?raw`, `?url`) resolves its path but is not followed; non-source files
//! (CSS, JSON, Markdown, assets) and the Krate client runtime are leaves.
//! Like Go, packages under node_modules are followed.

use std::collections::HashMap;
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_span::SourceType;
use serde::Serialize;

use super::{ModuleInfo, module_info};
use crate::resolve::{Resolver, fpath, is_bare_specifier, split_import_query};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NodeKind {
    /// A JS/TS module that was parsed.
    Source,
    /// Not parsed: a non-source file or the Krate client runtime.
    Leaf,
    ReadError,
    ParseError,
}

/// One import of a module and where it resolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Edge {
    /// The specifier as written (with any `?query`).
    pub specifier: String,
    /// Absolute path, or "" when no rule resolves it.
    pub resolved: String,
    /// A package or baseUrl specifier (not relative, absolute, URL or `#`).
    pub bare: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleNode {
    pub path: String,
    pub kind: NodeKind,
    pub edges: Vec<Edge>,
    pub info: Option<ModuleInfo>,
    /// Parser messages for a ParseError node.
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleGraph {
    /// Modules in visit order.
    pub modules: Vec<ModuleNode>,
    #[serde(skip)]
    index: HashMap<String, usize>,
}

impl ModuleGraph {
    pub fn get(&self, path: &str) -> Option<&ModuleNode> {
        self.index.get(path).map(|i| &self.modules[*i])
    }

    /// Imports no rule resolves: (importer, specifier).
    pub fn unresolved(&self) -> Vec<(&str, &str)> {
        self.modules
            .iter()
            .flat_map(|m| {
                m.edges
                    .iter()
                    .filter(|e| e.resolved.is_empty())
                    .map(move |e| (m.path.as_str(), e.specifier.as_str()))
            })
            .collect()
    }

    /// Bare (package) imports: (importer, specifier, resolved path or "").
    pub fn bare_imports(&self) -> Vec<(&str, &str, &str)> {
        self.modules
            .iter()
            .flat_map(|m| {
                m.edges
                    .iter()
                    .filter(|e| e.bare)
                    .map(move |e| (m.path.as_str(), e.specifier.as_str(), e.resolved.as_str()))
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphOptions {
    /// Follow imports that resolve under node_modules (Go does).
    pub follow_node_modules: bool,
}

impl Default for GraphOptions {
    fn default() -> Self {
        GraphOptions {
            follow_node_modules: true,
        }
    }
}

fn is_source_ext(path: &str) -> bool {
    matches!(
        fpath::ext(path).to_ascii_lowercase().as_str(),
        ".tsx" | ".ts" | ".mts" | ".cts" | ".jsx" | ".js" | ".mjs" | ".cjs"
    )
}

fn is_krate_runtime(path: &str) -> bool {
    fpath::to_slash(path).contains("/node_modules/@krate/runtime/")
}

/// The source type a path parses with (JSX allowed in JavaScript files).
pub(crate) fn source_type_for(path: &str) -> SourceType {
    match SourceType::from_path(path) {
        Ok(st) if st.is_javascript() => st.with_jsx(true),
        Ok(st) => st,
        Err(_) => SourceType::jsx().with_unambiguous(true),
    }
}

/// Parses one module (tier decorators blanked first) and discovers its
/// imports, exports and directives. Err holds the parser messages.
pub fn parse_module(path: &str, source: &str) -> Result<ModuleInfo, Vec<String>> {
    let text = if krate_jseval::tiers::may_have_tier(source) {
        krate_jseval::tiers::blank_tier_decorators(Path::new(path), source)
    } else {
        source.to_string()
    };
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, &text, source_type_for(path)).parse();
    if ret.fatal_error || ret.diagnostics.has_errors() {
        let mut errs: Vec<String> = ret.diagnostics.errors().map(|e| e.to_string()).collect();
        if errs.is_empty() {
            errs.push("fatal parse error".into());
        }
        return Err(errs);
    }
    Ok(module_info(&ret.program, source, path))
}

/// Walks the module graph from entries (absolute paths), resolving each
/// import with resolver. Entries share one visited set.
pub fn discover_graph(entries: &[String], resolver: &Resolver, opts: GraphOptions) -> ModuleGraph {
    let mut graph = ModuleGraph::default();
    let mut stack: Vec<String> = entries.iter().rev().map(|e| fpath::clean(e)).collect();
    while let Some(path) = stack.pop() {
        if graph.index.contains_key(&path) {
            continue;
        }
        let mut node = ModuleNode {
            path: path.clone(),
            kind: NodeKind::Source,
            edges: Vec::new(),
            info: None,
            errors: Vec::new(),
        };
        let mut next = Vec::new();
        if !is_source_ext(&path)
            || is_krate_runtime(&path)
            || (!opts.follow_node_modules && crate::resolve::in_node_modules(&path))
        {
            node.kind = NodeKind::Leaf;
        } else {
            match std::fs::read(&path) {
                Err(e) => {
                    node.kind = NodeKind::ReadError;
                    node.errors.push(e.to_string());
                }
                Ok(bytes) => {
                    let source = String::from_utf8_lossy(&bytes).into_owned();
                    match parse_module(&path, &source) {
                        Err(errs) => {
                            node.kind = NodeKind::ParseError;
                            node.errors = errs;
                        }
                        Ok(info) => {
                            for spec in &info.specifiers {
                                let (base, query) = match split_import_query(spec) {
                                    Some((b, _)) => (b, true),
                                    None => (spec.as_str(), false),
                                };
                                let resolved = resolver.try_resolve(&path, base);
                                if let Some(file) = &resolved
                                    && !query
                                {
                                    next.push(fpath::clean(file));
                                }
                                node.edges.push(Edge {
                                    specifier: spec.clone(),
                                    resolved: resolved.unwrap_or_default(),
                                    bare: is_bare_specifier(base),
                                });
                            }
                            node.info = Some(info);
                        }
                    }
                }
            }
        }
        graph.index.insert(path, graph.modules.len());
        graph.modules.push(node);
        stack.extend(next.into_iter().rev());
    }
    graph
}
