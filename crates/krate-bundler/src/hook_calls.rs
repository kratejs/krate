//! Custom hooks called inline in a component's returned JSX
//! (`<span>{useCount().n}</span>`) are hoisted into a declaration before
//! the `return` (`const __krateHook0 = useCount();`), where the client
//! compiler reads a custom hook's result through a getter, so the markup
//! follows it. Inline, the compiled code read the member of the getter
//! itself. Rules of hooks make the hoist safe: a hook call is
//! unconditional and runs once per render either way.
//!
//! A custom hook is a `useX` function of the module or an import from a
//! local module (a package's hooks are not compiled to getters).

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};

use crate::islands::apply_edits;

/// The module with its inline custom hook calls hoisted, or None.
pub fn lower(path: &str, source: &str) -> Option<String> {
    if !source.contains("use") || !source.contains("return") {
        return None;
    }
    let st = SourceType::from_path(path).ok()?;
    if !st.is_jsx() {
        return None;
    }
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, source, st).parse();
    if ret.diagnostics.has_errors() {
        return None;
    }
    let program = ret.program;
    let semantic = SemanticBuilder::new().build(&program).semantic;
    let scoping = semantic.scoping();
    let mut local_imports = Vec::new();
    for stmt in &program.body {
        if let Statement::ImportDeclaration(d) = stmt
            && d.source
                .value
                .as_str()
                .is_some_and(|s| s.starts_with('.') || s.starts_with('/'))
        {
            for spec in d.specifiers.iter().flatten() {
                if let Some(sym) = spec.local().symbol_id.get() {
                    local_imports.push(sym);
                }
            }
        }
    }
    let mut v = Hoist {
        scoping,
        local_imports: &local_imports,
        source,
        edits: Vec::new(),
        n: 0,
    };
    v.visit_program(&program);
    if v.edits.is_empty() {
        return None;
    }
    Some(apply_edits(
        source,
        Span::new(0, source.len() as u32),
        &v.edits,
    ))
}

struct Hoist<'s> {
    scoping: &'s Scoping,
    local_imports: &'s [oxc_syntax::symbol::SymbolId],
    source: &'s str,
    edits: Vec<(Span, String)>,
    n: usize,
}

fn is_hook_name(n: &str) -> bool {
    n.strip_prefix("use")
        .and_then(|r| r.chars().next())
        .is_some_and(|c| c.is_ascii_uppercase())
}

fn is_component_name(n: &str) -> bool {
    n.starts_with(|c: char| c.is_ascii_uppercase())
}

impl Hoist<'_> {
    fn custom_hook(&self, call: &CallExpression<'_>) -> bool {
        let Expression::Identifier(id) = call.callee.without_parentheses() else {
            return false;
        };
        if !is_hook_name(id.name.as_str()) {
            return false;
        }
        let Some(sym) = id
            .reference_id
            .get()
            .and_then(|r| self.scoping.get_reference(r).symbol_id())
        else {
            return false;
        };
        self.local_imports.contains(&sym)
            || self
                .scoping
                .symbol_flags(sym)
                .contains(oxc_syntax::symbol::SymbolFlags::Function)
    }

    /// Hoists the inline custom hook calls of the top-level returns of a
    /// component body.
    fn body(&mut self, body: &FunctionBody<'_>) {
        for stmt in &body.statements {
            let Statement::ReturnStatement(r) = stmt else {
                continue;
            };
            let Some(arg) = &r.argument else {
                continue;
            };
            let mut calls = Calls {
                hoist: self,
                found: Vec::new(),
                depth: 0,
            };
            calls.visit_expression(arg);
            let found = calls.found;
            if found.is_empty() {
                continue;
            }
            let mut decls = String::new();
            for span in found {
                let name = format!("__krateHook{}", self.n);
                self.n += 1;
                decls.push_str(&format!(
                    "const {name} = {}; ",
                    &self.source[span.start as usize..span.end as usize]
                ));
                self.edits.push((span, name));
            }
            // On the return's own line: no line moves.
            self.edits
                .push((Span::new(r.span.start, r.span.start), decls));
        }
    }
}

/// The outermost custom hook calls of an expression, outside functions.
struct Calls<'h, 's> {
    hoist: &'h Hoist<'s>,
    found: Vec<Span>,
    depth: usize,
}

impl<'a> Visit<'a> for Calls<'_, '_> {
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if self.depth == 0 && self.hoist.custom_hook(c) {
            self.found.push(c.span());
            return;
        }
        walk::walk_call_expression(self, c);
    }
    fn visit_function(&mut self, f: &Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
        self.depth += 1;
        walk::walk_function(self, f, flags);
        self.depth -= 1;
    }
    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        self.depth += 1;
        walk::walk_arrow_function_expression(self, f);
        self.depth -= 1;
    }
}

impl<'a> Visit<'a> for Hoist<'_> {
    fn visit_function(&mut self, f: &Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
        if let (Some(id), Some(body)) = (&f.id, &f.body)
            && (is_component_name(id.name.as_str()) || is_hook_name(id.name.as_str()))
        {
            self.body(body);
        }
        walk::walk_function(self, f, flags);
    }
    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &d.id
            && (is_component_name(id.name.as_str()) || is_hook_name(id.name.as_str()))
            && let Some(Expression::ArrowFunctionExpression(a)) =
                d.init.as_ref().map(|e| e.without_parentheses())
            && let ArrowFunctionBody::FunctionBody(body) = &a.body
        {
            self.body(body);
        }
        walk::walk_variable_declarator(self, d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_custom_hooks_are_hoisted() {
        let src = "import { useCount } from './count';\nimport { useState } from 'react';\nexport function Reader() {\n  const [a] = useState(0);\n  return <span onClick={() => useCount()}>{useCount().n}{a}</span>;\n}\n";
        let out = lower("a.tsx", src).unwrap();
        assert!(
            out.contains("  const __krateHook0 = useCount(); return <span onClick={() => useCount()}>{__krateHook0.n}{a}</span>;"),
            "{out}"
        );
        assert_eq!(out.lines().count(), src.lines().count());
    }

    #[test]
    fn package_hooks_and_plain_functions_stay() {
        let src = "import { useThing } from 'pkg';\nfunction helper() { return useThing().x; }\nexport function A() { return <b>{useThing().x}</b>; }\n";
        assert!(lower("a.tsx", src).is_none());
    }
}
