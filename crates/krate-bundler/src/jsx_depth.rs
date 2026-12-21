//! Preflight unusually large JSX trees during the existing project source
//! scan, before the recursive parser and transforms run on ordinary stacks.

use oxc_allocator::Allocator;
use oxc_ast::ast::{JSXElement, JSXFragment};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::SourceType;
use std::path::Path;

const MAX_DEPTH: usize = 2048;

#[derive(Default)]
struct Depth {
    depth: usize,
    exceeded: bool,
}

impl Depth {
    fn descend(&mut self, visit: impl FnOnce(&mut Self)) {
        if self.depth == MAX_DEPTH {
            self.exceeded = true;
        } else if !self.exceeded {
            self.depth += 1;
            visit(self);
            self.depth -= 1;
        }
    }
}

impl<'a> Visit<'a> for Depth {
    fn visit_jsx_element(&mut self, el: &JSXElement<'a>) {
        self.descend(|v| walk::walk_jsx_element(v, el));
    }

    fn visit_jsx_fragment(&mut self, frag: &JSXFragment<'a>) {
        self.descend(|v| walk::walk_jsx_fragment(v, frag));
    }
}

pub(crate) fn check(path: &Path, source: &str) -> Result<(), String> {
    // Every element or fragment starts with '<'. A chain of self-closing
    // elements nested in attributes can have no closing tags at all.
    // Only the AST walk below decides depth.
    if source.len() < MAX_DEPTH * 5 || source.match_indices('<').nth(MAX_DEPTH).is_none() {
        return Ok(());
    }
    let st = SourceType::from_path(path).unwrap_or_else(|_| SourceType::tsx());
    // Action discovery enables JSX even for .ts and .mts sources.
    if !st.is_jsx() && !st.is_javascript() && !source.contains("use server") {
        return Ok(());
    }
    let exceeded = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("krate-jsx-depth".into())
            .stack_size(128 << 20)
            .spawn_scoped(scope, || {
                let alloc = Allocator::default();
                let parsed = Parser::new(&alloc, source, st.with_jsx(true)).parse();
                let mut depth = Depth::default();
                depth.visit_program(&parsed.program);
                depth.exceeded
            })
            .map_err(|e| format!("checking JSX nesting in {}: {e}", path.display()))?
            .join()
            .map_err(|_| format!("could not check JSX nesting in {}", path.display()))
    })?;
    if exceeded {
        return Err(format!(
            "{}: JSX nesting exceeds {MAX_DEPTH} levels. Split the tree into smaller components.",
            path.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_self_closing_elements_nested_in_attributes() {
        let nested = |levels: usize| {
            format!(
                "const x={} <Leaf/> {}",
                "<X child={".repeat(levels),
                "}/>".repeat(levels)
            )
        };
        let page = Path::new("page.tsx");
        check(page, &nested(MAX_DEPTH - 1)).unwrap();
        let deep = nested(MAX_DEPTH);
        assert!(check(page, &deep).unwrap_err().contains("JSX nesting"));
        let action = format!("'use server'; {deep}");
        assert!(
            check(Path::new("action.ts"), &action)
                .unwrap_err()
                .contains("JSX nesting")
        );
    }

    #[test]
    fn rejects_deep_elements_and_fragments_but_allows_siblings_and_text() {
        let p = Path::new("page.tsx");
        for (open, close) in [("<div>", "</div>"), ("<>", "</>")] {
            let src = format!("const x={}hello{}", open.repeat(4000), close.repeat(4000));
            assert!(check(p, &src).unwrap_err().contains("JSX nesting"));
        }
        check(
            p,
            &format!("const x=<div>{}</div>", "<i>ok</i>".repeat(5000)),
        )
        .unwrap();
        check(p, &format!("const x='{}'", "</div>".repeat(5000))).unwrap();
    }
}
