//! Prints a program back to source with oxc_codegen.
//!
//! Go reference: internal/astprint (Print). Unlike Go's printer, which drops
//! type syntax, this keeps TypeScript and JSX as parsed.

use oxc_allocator::{Allocator, CloneIn};
use oxc_ast::ast::{BigIntLiteral, Program};
use oxc_ast_visit::{Visit, VisitMut};
use oxc_codegen::{Codegen, CodegenOptions, CommentOptions};

/// Options for [`print`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrintOptions {
    /// Removes whitespace.
    pub minify: bool,
    /// Keeps comments (normal, JSDoc, annotations such as `#__PURE__`, and
    /// legal comments inline). Without it every comment is dropped.
    pub comments: bool,
    /// Prefers single quotes for strings.
    pub single_quote: bool,
    /// Prints BigInt literals as written (`0x1Fn`, `1_000n`), like Go's
    /// printer and esbuild. oxc_codegen alone prints the base-10 value.
    pub raw_bigints: bool,
}

impl Default for PrintOptions {
    fn default() -> Self {
        Self {
            minify: false,
            comments: true,
            single_quote: false,
            raw_bigints: true,
        }
    }
}

impl PrintOptions {
    /// Minified output without comments.
    pub fn minified() -> Self {
        Self {
            minify: true,
            comments: false,
            single_quote: false,
            raw_bigints: true,
        }
    }
}

/// Prints `program` as source text.
pub fn print(program: &Program<'_>, opts: &PrintOptions) -> String {
    let comments = if opts.comments {
        CommentOptions::default()
    } else {
        CommentOptions::disabled()
    };
    let options = CodegenOptions {
        minify: opts.minify,
        single_quote: opts.single_quote,
        comments,
        ..CodegenOptions::default()
    };
    if opts.raw_bigints && has_respelled_bigint(program) {
        // The AST keeps BigInt values in base 10, which later passes rely
        // on, so only a scratch copy gets the source spelling.
        let alloc = Allocator::default();
        let mut copy = program.clone_in(&alloc);
        RawBigInts.visit_program(&mut copy);
        return Codegen::new().with_options(options).build(&copy).code;
    }
    Codegen::new().with_options(options).build(program).code
}

/// The source spelling of a BigInt without its `n`, when it differs from
/// the base-10 value.
fn respelled<'a>(lit: &BigIntLiteral<'a>) -> Option<&'a str> {
    let raw = lit.raw?.as_str().strip_suffix('n')?;
    (raw != lit.value.as_str()).then_some(raw)
}

fn has_respelled_bigint(program: &Program<'_>) -> bool {
    struct Find(bool);
    impl<'a> Visit<'a> for Find {
        fn visit_big_int_literal(&mut self, it: &BigIntLiteral<'a>) {
            self.0 |= respelled(it).is_some();
        }
    }
    let mut f = Find(false);
    f.visit_program(program);
    f.0
}

struct RawBigInts;

impl<'a> VisitMut<'a> for RawBigInts {
    fn visit_big_int_literal(&mut self, it: &mut BigIntLiteral<'a>) {
        if let Some(raw) = respelled(it) {
            it.value = raw.into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{ParseOptions, parse};
    use oxc_allocator::Allocator;

    fn reprint(path: &str, src: &str, opts: &PrintOptions) -> String {
        let alloc = Allocator::default();
        let p = parse(&alloc, path, src, &ParseOptions::default());
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        print(p.program, opts)
    }

    #[test]
    fn round_trips_to_a_fixed_point() {
        let src = "// lead\nimport { h } from \"k\";\n/** doc */\nexport function App<T>(props: { x: T }) {\n  const f = /* @__PURE__ */ g();\n  return <div class=\"a\" {...props}>{props.x as any}<>t</></div>;\n}\n";
        let once = reprint("a.tsx", src, &PrintOptions::default());
        let twice = reprint("a.tsx", &once, &PrintOptions::default());
        assert_eq!(once, twice);
        assert!(once.contains("/** doc */"));
        assert!(once.contains("/* @__PURE__ */"));
        // Type parameters print with a trailing comma in .tsx.
        assert!(once.contains("function App<T,>(props: {"), "{once}");
        assert!(once.contains("<>t</>"));
    }

    #[test]
    fn keeps_bigint_spelling() {
        let src = "x = 0x1Fn + 1_000n + 0o7n + -5n;\n";
        let out = reprint("a.js", src, &PrintOptions::default());
        assert_eq!(out, "x = 0x1Fn + 1_000n + 0o7n + -5n;\n");
        let canonical = PrintOptions {
            raw_bigints: false,
            ..PrintOptions::default()
        };
        assert_eq!(
            reprint("a.js", src, &canonical),
            "x = 31n + 1000n + 7n + -5n;\n"
        );
    }

    #[test]
    fn minifies_and_drops_comments() {
        let src = "/** doc */\nconst a = 'x' ;\nfunction f ( b ) { return b + 1 }\n";
        let out = reprint("a.js", src, &PrintOptions::minified());
        assert_eq!(out, "const a=`x`;function f(b){return b+1}");
        let out = reprint(
            "a.js",
            src,
            &PrintOptions {
                comments: false,
                single_quote: true,
                ..PrintOptions::default()
            },
        );
        assert!(!out.contains("doc"));
        assert!(out.contains("'x'"));
    }
}
