//! Oxc AST helpers for framework migrations: accurate JS/TS/JSX/TSX module
//! specifier rewriting, import/export inspection, and exact source location
//! lookup for manual migration items.

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, CallExpression, Declaration, Directive, ExportAllDeclaration, ExportDeclaration,
    ExportFromDeclaration, ExportNamedDeclaration, Expression, ImportDeclaration,
    ImportDeclarationSpecifier, ImportExpression, JSXOpeningElement, Statement,
};
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};

/// A single import or re-export statement extracted from an Oxc AST.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModuleImport {
    pub specifier: String,
    pub is_export: bool,
    pub is_type_only: bool,
    pub is_star: bool,
    pub namespace: Option<String>,
    pub names: Vec<String>,
    pub span: (usize, usize),
    pub source_span: (usize, usize),
}

/// Choose a permissive Oxc `SourceType` for a source path.
pub(crate) fn source_type_for(path: &str) -> SourceType {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".ts") || lower.ends_with(".mts") || lower.ends_with(".cts") {
        SourceType::ts()
    } else if lower.ends_with(".js") || lower.ends_with(".mjs") || lower.ends_with(".cjs") {
        SourceType::jsx()
    } else {
        SourceType::tsx()
    }
}

/// Collects top-level import and re-export declarations from `src` using Oxc.
/// Returns `None` if parsing produced diagnostics (falls back to regex).
pub(crate) fn collect_module_imports(src: &str, path_hint: &str) -> Option<Vec<ModuleImport>> {
    let alloc = Allocator::default();
    let parsed = Parser::new(&alloc, src, source_type_for(path_hint)).parse();
    if !parsed.diagnostics.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for stmt in &parsed.program.body {
        match stmt {
            Statement::ImportDeclaration(d) => out.push(from_import_decl(d)),
            Statement::ExportFromDeclaration(d) => out.push(from_export_from(d)),
            Statement::ExportAllDeclaration(d) => out.push(from_export_all(d)),
            _ => {}
        }
    }
    Some(out)
}

fn from_import_decl(d: &ImportDeclaration<'_>) -> ModuleImport {
    let mut names = Vec::new();
    let mut namespace = None;
    let is_type_only = d.import_kind.is_type();
    if let Some(specs) = &d.specifiers {
        for spec in specs {
            match spec {
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                    if !is_type_only {
                        names.push("default".to_string());
                    }
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => {
                    if !is_type_only {
                        namespace = Some(ns.local.name.to_string());
                    }
                }
                ImportDeclarationSpecifier::ImportSpecifier(s) => {
                    if !is_type_only && !s.import_kind.is_type() {
                        names.push(s.imported.name().to_string());
                    }
                }
            }
        }
    }
    ModuleImport {
        specifier: d.source.value.as_str().unwrap_or("").to_string(),
        is_export: false,
        is_type_only,
        is_star: false,
        namespace,
        names,
        span: (d.span.start as usize, d.span.end as usize),
        source_span: (d.source.span.start as usize, d.source.span.end as usize),
    }
}

fn from_export_from(d: &ExportFromDeclaration<'_>) -> ModuleImport {
    let is_type_only = d.export_kind.is_type();
    let mut names = Vec::new();
    for spec in &d.specifiers {
        if !is_type_only && !spec.export_kind.is_type() {
            names.push(spec.local.name().to_string());
        }
    }
    ModuleImport {
        specifier: d.source.value.as_str().unwrap_or("").to_string(),
        is_export: true,
        is_type_only,
        is_star: false,
        namespace: None,
        names,
        span: (d.span.start as usize, d.span.end as usize),
        source_span: (d.source.span.start as usize, d.source.span.end as usize),
    }
}

fn from_export_all(d: &ExportAllDeclaration<'_>) -> ModuleImport {
    let is_type_only = d.export_kind.is_type();
    ModuleImport {
        specifier: d.source.value.as_str().unwrap_or("").to_string(),
        is_export: true,
        is_type_only,
        is_star: !is_type_only,
        namespace: d.exported.as_ref().map(|e| e.name().to_string()),
        names: Vec::new(),
        span: (d.span.start as usize, d.span.end as usize),
        source_span: (d.source.span.start as usize, d.source.span.end as usize),
    }
}

struct SpecifierCollector<'a> {
    target: &'a str,
    spans: Vec<Span>,
}

impl<'a> Visit<'a> for SpecifierCollector<'_> {
    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        if it.source.value.as_str() == Some(self.target) {
            self.spans.push(it.source.span);
        }
    }

    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'a>) {
        if it.source.value.as_str() == Some(self.target) {
            self.spans.push(it.source.span);
        }
    }

    fn visit_export_all_declaration(&mut self, it: &ExportAllDeclaration<'a>) {
        if it.source.value.as_str() == Some(self.target) {
            self.spans.push(it.source.span);
        }
    }

    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        if let Expression::StringLiteral(lit) = &it.source
            && lit.value.as_str() == Some(self.target)
        {
            self.spans.push(lit.span);
        }
        oxc_ast_visit::walk::walk_import_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::Identifier(id) = &it.callee
            && id.name.as_str() == "require"
            && let Some(Argument::StringLiteral(lit)) = it.arguments.first()
            && lit.value.as_str() == Some(self.target)
        {
            self.spans.push(lit.span);
        }
        oxc_ast_visit::walk::walk_call_expression(self, it);
    }
}

/// Replaces module specifier string literals in `import`, `export ... from`,
/// dynamic `import(...)`, and `require(...)` calls using Oxc so comments and
/// unrelated string literals are never modified. Falls back to literal
/// replacement only when the source fails to parse.
pub(crate) fn replace_module_specifier(src: &str, module: &str, replacement: &str) -> String {
    if !src.contains(module) {
        return src.to_string();
    }
    let alloc = Allocator::default();
    let parsed = Parser::new(&alloc, src, SourceType::tsx()).parse();
    if !parsed.diagnostics.is_empty() {
        let mut s = src.to_string();
        for q in ["\"", "'"] {
            s = s.replace(&format!("{q}{module}{q}"), &format!("{q}{replacement}{q}"));
        }
        return s;
    }
    let mut collector = SpecifierCollector {
        target: module,
        spans: Vec::new(),
    };
    collector.visit_program(&parsed.program);
    if collector.spans.is_empty() {
        return src.to_string();
    }
    collector.spans.sort_by_key(|s| s.start);
    collector.spans.dedup();
    let mut out = src.to_string();
    for span in collector.spans.into_iter().rev() {
        let start = span.start as usize;
        let end = span.end as usize;
        if end > out.len() || start + 2 > end {
            continue;
        }
        let quote = &out[start..start + 1];
        if quote == "\"" || quote == "'" {
            out.replace_range(start..end, &format!("{quote}{replacement}{quote}"));
        }
    }
    out
}

/// Converts a byte offset into a 1-based `(line, column)` pair.
pub(crate) fn line_col_at(src: &str, byte_offset: usize) -> (usize, usize) {
    let offset = byte_offset.min(src.len());
    let prefix = &src[..offset];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let col = match prefix.rfind('\n') {
        Some(nl) => prefix[nl + 1..].chars().count() + 1,
        None => prefix.chars().count() + 1,
    };
    (line, col)
}

/// A resolved 1-based source location for a manual migration item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SourceLocation {
    pub line: usize,
    pub column: usize,
}

struct ReasonLocator<'a> {
    target_module: Option<&'a str>,
    target_directive: Option<&'a str>,
    target_ident: Option<&'a str>,
    target_jsx: Option<&'a str>,
    found: Option<u32>,
}

impl<'a> ReasonLocator<'a> {
    fn record(&mut self, offset: u32) {
        if self.found.is_none() {
            self.found = Some(offset);
        }
    }

    fn matches_module(&self, spec: Option<&str>) -> bool {
        let (Some(m), Some(s)) = (self.target_module, spec) else {
            return false;
        };
        s == m || s.starts_with(&format!("{m}/"))
    }
}

impl<'a> Visit<'a> for ReasonLocator<'_> {
    fn visit_directive(&mut self, it: &Directive<'a>) {
        if let Some(dir) = self.target_directive
            && it.directive.as_str() == dir
        {
            self.record(it.span.start);
        }
    }

    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        if self.matches_module(it.source.value.as_str()) {
            self.record(it.span.start);
        }
    }

    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'a>) {
        if self.matches_module(it.source.value.as_str()) {
            self.record(it.span.start);
        }
        if let Some(ident) = self.target_ident {
            for s in &it.specifiers {
                if s.exported.name().as_str() == ident {
                    self.record(it.span.start);
                }
            }
        }
    }

    fn visit_export_declaration(&mut self, it: &ExportDeclaration<'a>) {
        if let Some(ident) = self.target_ident {
            match &it.declaration {
                Declaration::FunctionDeclaration(f) => {
                    if f.id.as_ref().is_some_and(|id| id.name.as_str() == ident) {
                        self.record(it.span.start);
                    }
                }
                Declaration::VariableDeclaration(v) => {
                    for d in &v.declarations {
                        if let oxc_ast::ast::BindingPattern::BindingIdentifier(id) = &d.id
                            && id.name.as_str() == ident
                        {
                            self.record(it.span.start);
                        }
                    }
                }
                _ => {}
            }
        }
        oxc_ast_visit::walk::walk_export_declaration(self, it);
    }

    fn visit_export_named_declaration(&mut self, it: &ExportNamedDeclaration<'a>) {
        if let Some(ident) = self.target_ident {
            for s in &it.specifiers {
                if s.exported.name().as_str() == ident {
                    self.record(it.span.start);
                }
            }
        }
    }

    fn visit_jsx_opening_element(&mut self, it: &JSXOpeningElement<'a>) {
        if let Some(tag) = self.target_jsx
            && match &it.name {
                oxc_ast::ast::JSXElementName::Identifier(id) => id.name.as_str() == tag,
                oxc_ast::ast::JSXElementName::IdentifierReference(id) => id.name.as_str() == tag,
                _ => false,
            }
        {
            self.record(it.span().start);
        }
        oxc_ast_visit::walk::walk_jsx_opening_element(self, it);
    }
}

/// Locates the best 1-based `(line, column)` in `src` for a manual item reason.
pub(crate) fn locate_reason_in_source(
    src: &str,
    path_hint: &str,
    reason: &str,
) -> Option<SourceLocation> {
    let target_module = [
        "next/navigation",
        "next/headers",
        "next/server",
        "next/cache",
        "next/dynamic",
        "next/script",
        "next/router",
        "next/error",
        "next/legacy/image",
        "next/image",
        "next/font",
        "next/root-params",
        "next-intl/server",
        "next-intl",
        "next-auth",
        "framer-motion",
        "react-konva",
        "@react-three/fiber",
        "lenis",
    ]
    .into_iter()
    .find(|m| reason.contains(m));

    let target_directive = if reason.contains("\"use cache\"") {
        Some("use cache")
    } else if reason.contains("\"use server\"") {
        Some("use server")
    } else {
        None
    };

    let target_ident = [
        "getStaticProps",
        "getServerSideProps",
        "getStaticPaths",
        "generateMetadata",
        "withRouter",
        "draftMode",
    ]
    .into_iter()
    .find(|id| reason.contains(id));

    let target_jsx = if reason.contains("<Image>") || reason.contains("<Image ") {
        Some("Image")
    } else if reason.contains("<NextIntlClientProvider>") {
        Some("NextIntlClientProvider")
    } else {
        None
    };

    if target_module.is_none()
        && target_directive.is_none()
        && target_ident.is_none()
        && target_jsx.is_none()
    {
        return None;
    }

    let alloc = Allocator::default();
    let parsed = Parser::new(&alloc, src, source_type_for(path_hint)).parse();
    let mut locator = ReasonLocator {
        target_module,
        target_directive,
        target_ident,
        target_jsx,
        found: None,
    };
    locator.visit_program(&parsed.program);
    if let Some(offset) = locator.found {
        let (line, column) = line_col_at(src, offset as usize);
        return Some(SourceLocation { line, column });
    }

    // Fallback for CSS files (e.g. `@plugin`) or non-JS files.
    if reason.contains("@plugin")
        && let Some(idx) = src.find("@plugin")
    {
        let (line, column) = line_col_at(src, idx);
        return Some(SourceLocation { line, column });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_module_specifier_ignores_comments_and_strings() {
        let src = r#"// import { cookies } from "next/headers";
import {
  cookies,
  headers as hdrs,
} from "next/headers";
export { cookies } from 'next/headers';
export default function Page() {
  const note = "next/headers";
  return <p>Use "next/headers" carefully</p>;
}
"#;
        let out = replace_module_specifier(src, "next/headers", "@krate/runtime/server");
        assert!(out.contains(r#"// import { cookies } from "next/headers";"#));
        assert!(out.contains(r#"from "@krate/runtime/server";"#));
        assert!(out.contains(r#"from '@krate/runtime/server';"#));
        assert!(out.contains(r#"const note = "next/headers";"#));
        assert!(out.contains(r#"<p>Use "next/headers" carefully</p>"#));
    }

    #[test]
    fn collect_module_imports_handles_multiline_and_type_imports() {
        let src = r#"import type { Foo } from "framer-motion";
import {
  motion,
  type Variants,
  AnimatePresence as AP,
} from "framer-motion";
export * from "@react-three/drei";
"#;
        let imports = collect_module_imports(src, "page.tsx").unwrap();
        assert_eq!(imports.len(), 3);
        assert!(imports[0].is_type_only);
        assert!(imports[0].names.is_empty());
        assert_eq!(imports[1].specifier, "framer-motion");
        assert_eq!(imports[1].names, vec!["motion", "AnimatePresence"]);
        assert!(imports[2].is_star);
        assert_eq!(imports[2].specifier, "@react-three/drei");
    }

    #[test]
    fn locate_reason_finds_exact_lines() {
        let src = "import React from 'react';\n\nexport async function getStaticProps() {\n  return { props: {} };\n}\n";
        let loc = locate_reason_in_source(src, "pages/posts.tsx", "getStaticProps is not migrated")
            .unwrap();
        assert_eq!(loc, SourceLocation { line: 3, column: 1 });
    }
}
