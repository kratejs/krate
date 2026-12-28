//! JSX expressions run once, in source order, when the element is created.

use krate_eval::{BuildClock, EvalContext, EvalLimits, Evaluator, Outcome, Value};
use oxc_allocator::Allocator;
use oxc_ast::ast::Statement;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;

fn eval_last(src: &str) -> Option<f64> {
    let alloc = Allocator::default();
    let src = alloc.alloc_str(src);
    let ret = Parser::new(&alloc, src, SourceType::tsx()).parse();
    assert!(!ret.diagnostics.has_errors());
    let program = alloc.alloc(ret.program);
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(program)
        .semantic;
    let ctx = EvalContext::new(BuildClock::fixed(0.0), EvalLimits::default());
    let mut ev = Evaluator::new(&ctx, &semantic);
    let Some(Statement::ExpressionStatement(s)) = program.body.last() else {
        panic!("expression statement");
    };
    match ev.eval_expression(&s.expression) {
        Outcome::Value(Value::Number(n)) => Some(n),
        _ => None,
    }
}

#[test]
fn element_expressions_run_at_creation() {
    // React (JS) evaluates `++n` when the element is created.
    assert_eq!(
        eval_last("(() => { let n = 0; const el = <p>{++n}</p>; return n; })()"),
        Some(1.0)
    );
    // Attributes, spreads and children run in source order, once.
    assert_eq!(
        eval_last(
            "(() => { let n = 0; const el = <a x={n = n * 10 + 1} {...{ y: (n = n * 10 + 2) }}>{n = n * 10 + 3}<b>{n = n * 10 + 4}</b></a>; return n; })()"
        ),
        Some(1234.0)
    );
}

#[test]
fn element_creation_that_throws_declines() {
    // JavaScript throws out of the element's creation: the build declines
    // rather than produce a value.
    assert_eq!(
        eval_last(
            "(() => { try { const el = <p>{(() => { throw 1; })()}</p>; return 0; } catch { return 2; } })()"
        ),
        None
    );
}
