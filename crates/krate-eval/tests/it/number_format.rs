//! Numbers formatted for `en-US` against Node's own output, over fixed edge
//! cases and a spread of magnitudes, digits and options.

use krate_eval::{BuildClock, EvalContext, EvalLimits, Evaluator, Outcome, Value};
use oxc_allocator::Allocator;
use oxc_ast::ast::Statement;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;

/// Prints `[source, result]` pairs, one JSON array.
const CASES: &str = r#"
const nums = ["-0", "0", "0/0", "1/0", "-1/0", "5e-324", "1.7976931348623157e308", "1e21", "-1e21", "123456789012345680000",
  "0.1+0.2", "1.005", "-1.005", "1.015", "8.345", "0.0005", "0.00049999", "-0.0001", "999.9995", "999999.9999", "9.5", "-9.5",
  "999", "1000", "-1000", "12345.678", "2**53", "2**53+2", "4.35", "0.000001", "1e-7"];
for (let i = 0; i <= 40; i++) nums.push(String(i / 2), String(-i / 8), String(i / 1000 + 0.0005), String(i / 100 + 0.005));
// A fixed linear congruential generator: the same values in every run.
let seed = 42;
const next = () => (seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648;
for (let i = 0; i < 1500; i++) {
  const x = (next() - 0.5) * 10 ** Math.floor(next() * 40 - 15);
  nums.push(String(x), String(Number(x.toFixed(Math.floor(next() * 8)))));
}
const options = [""];
for (const min of [undefined, 0, 2, 20]) for (const max of [undefined, 0, 1, 2, 6, 20]) for (const g of [undefined, true, false]) {
  if (min > max) continue;
  const o = [min !== undefined && `minimumFractionDigits: ${min}`, max !== undefined && `maximumFractionDigits: ${max}`, g !== undefined && `useGrouping: ${g}`];
  options.push(`, { ${o.filter(Boolean).join(", ")} }`);
}
const out = [];
nums.forEach((n, i) => {
  // Every number without options, each with a few of them, the first with all.
  const some = i < 60 ? options : ["", options[i % options.length], options[(i * 7) % options.length]];
  for (const o of some) out.push(i % 2 ? `(${n}).toLocaleString("en-US"${o})` : `new Intl.NumberFormat("en-US"${o}).format(${n})`);
});
out.push(`[1234.5, 2].map(new Intl.NumberFormat("en-US").format).join("|")`, `Intl.NumberFormat("en-US").format(1e6)`);
process.stdout.write(JSON.stringify(out.map((src) => [src, (0, eval)(src)])));
"#;

fn eval(src: &str) -> Option<String> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, SourceType::mjs()).parse();
    assert!(!ret.diagnostics.has_errors(), "{src}");
    let program = alloc.alloc(ret.program);
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(program)
        .semantic;
    let ctx = EvalContext::new(BuildClock::fixed(0.0), EvalLimits::default());
    let mut ev = Evaluator::new(&ctx, &semantic);
    let Some(Statement::ExpressionStatement(s)) = program.body.first() else {
        panic!("{src}");
    };
    match ev.eval_expression(&s.expression) {
        Outcome::Value(Value::String(s)) => Some(s.as_str().to_owned()),
        _ => None,
    }
}

#[test]
fn en_us_numbers_are_nodes() {
    let out = match std::process::Command::new("node")
        .args(["-e", CASES])
        .output()
    {
        Ok(o) => o,
        Err(e) if std::env::var("KRATE_REQUIRE_E2E").is_ok_and(|v| v == "1") => {
            panic!("node: {e}")
        }
        Err(_) => {
            eprintln!("skipped: node is not installed");
            return;
        }
    };
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let cases: Vec<(String, String)> = serde_json::from_slice(&out.stdout).unwrap();
    assert!(cases.len() > 10_000, "{}", cases.len());
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(src, node)| {
            let got = eval(src);
            (got.as_ref() != Some(node)).then(|| format!("{src}: {got:?}, Node gives {node:?}"))
        })
        .take(20)
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn other_number_formats_decline() {
    for src in [
        "(1234.5).toLocaleString()",
        "(1234.5).toLocaleString('de-DE')",
        "(1234.5).toLocaleString(['en-US'])",
        "(1234.5).toLocaleString('en-US', { style: 'percent' })",
        "(1234.5).toLocaleString('en-US', { useGrouping: 'min2' })",
        "(1234.5).toLocaleString('en-US', { maximumFractionDigits: 30 })",
        "(1234.5).toLocaleString('en-US', { minimumFractionDigits: 3, maximumFractionDigits: 2 })",
        "(12n).toLocaleString('en-US')",
        "[1234.5].toLocaleString('en-US')",
        "new Intl.NumberFormat().format(1)",
        "new Intl.NumberFormat('en-US').format('12')",
        "new Intl.NumberFormat('en-US').resolvedOptions().locale",
        "new Intl.DateTimeFormat('en-US').format(0)",
        "new Date(0).toLocaleString('en-US')",
        "new Date(0).toLocaleDateString('en-US')",
    ] {
        assert_eq!(eval(src), None, "{src}");
    }
}
