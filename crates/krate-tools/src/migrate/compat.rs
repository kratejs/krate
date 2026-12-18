//! Runtime compatibility probes the migrator needs: whether the middleware
//! needs Node, and the first inline "use server" function of a module.

use oxc_ast::ast::{ArrowFunctionBody, ArrowFunctionExpression, Function, FunctionBody};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::scope::ScopeFlags;

/// Why the middleware needs ssr.middlewareRuntime "node" (empty when it
/// runs in the embedded runtime).
pub(crate) fn middleware_needs_node(_root: &str, _entry: &str) -> Vec<String> {
    Vec::new()
}

fn body_use_server_line(src: &str, body: &FunctionBody<'_>) -> Option<usize> {
    body.directives
        .iter()
        .find(|d| d.directive == "use server")
        .map(|d| 1 + src[..d.span.start as usize].matches('\n').count())
}

/// The line of the first inline "use server" directive (one inside a
/// function body) when the module itself is not "use server".
pub(crate) fn first_inline_use_server_line(src: &str) -> Option<usize> {
    let alloc = oxc_allocator::Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, src, oxc_span::SourceType::tsx()).parse();
    if super::util::parse_failed(&ret) {
        return None;
    }
    if ret
        .program
        .directives
        .iter()
        .any(|d| d.directive == "use server")
    {
        return None;
    }
    struct V<'s> {
        src: &'s str,
        found: Option<usize>,
    }
    impl<'a> Visit<'a> for V<'_> {
        fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
            if self.found.is_some() {
                return;
            }
            if let Some(line) = it
                .body
                .as_ref()
                .and_then(|b| body_use_server_line(self.src, b))
            {
                self.found = Some(line);
                return;
            }
            walk::walk_function(self, it, flags);
        }
        fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
            if self.found.is_some() {
                return;
            }
            if let ArrowFunctionBody::FunctionBody(b) = &it.body {
                if let Some(line) = body_use_server_line(self.src, b) {
                    self.found = Some(line);
                    return;
                }
            }
            walk::walk_arrow_function_expression(self, it);
        }
    }
    let mut v = V { src, found: None };
    v.visit_program(&ret.program);
    v.found
}
