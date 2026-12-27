//! Several modules in one realm: import bindings read the exports of the
//! modules they are linked to, and code runs in its own module.

use krate_eval::{BuildClock, EvalContext, EvalLimits, Evaluator, ModuleId, Outcome, Value};
use oxc_allocator::Allocator;
use oxc_ast::ast::{Expression, Program, Statement};
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::SourceType;

fn ctx() -> EvalContext {
    EvalContext::new(BuildClock::fixed(0.0), EvalLimits::default())
}

fn parse<'a>(alloc: &'a Allocator, src: &str) -> (&'a Program<'a>, Semantic<'a>) {
    let src = alloc.alloc_str(src);
    let ret = Parser::new(alloc, src, SourceType::tsx()).parse();
    assert!(!ret.diagnostics.has_errors(), "parse errors in {src}");
    let program = alloc.alloc(ret.program);
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(program)
        .semantic;
    (program, semantic)
}

fn last_expr<'a>(p: &'a Program<'a>) -> &'a Expression<'a> {
    match p.body.last() {
        Some(Statement::ExpressionStatement(s)) => &s.expression,
        _ => panic!("last statement is not an expression"),
    }
}

/// Evaluates the last expression of the first module, with the others
/// linked by their specifier (`./name` for module `name`).
fn run(modules: &[(&str, &str)]) -> String {
    let alloc = Allocator::default();
    let parsed: Vec<_> = modules.iter().map(|(_, s)| parse(&alloc, s)).collect();
    let ctx = ctx();
    let mut ev = Evaluator::new(&ctx, &parsed[0].1);
    for p in &parsed[1..] {
        ev.add_module(&p.1);
    }
    for from in 0..modules.len() {
        for (to, (name, _)) in modules.iter().enumerate() {
            ev.link(
                ModuleId(from as u32),
                &format!("./{name}"),
                ModuleId(to as u32),
            );
        }
    }
    ev.set_module(ModuleId(0));
    let out = ev.eval_expression(last_expr(parsed[0].0));
    match out {
        Outcome::Value(Value::Unknown) => "<unknown>".into(),
        Outcome::Value(v) => match ev.to_json(&v, 0) {
            Ok(s) => s.unwrap_or_else(|| "undefined".into()),
            Err(d) => format!("<declined: {}>", d.reason),
        },
        Outcome::Threw(_) => "<threw>".into(),
        Outcome::Declined(d) => format!("<declined: {}>", d.reason),
    }
}

#[test]
fn named_default_and_namespace_imports() {
    let out = run(&[
        (
            "page",
            "import fmt, { twice, LIMIT as max } from './lib';\nimport * as ns from './lib';\n[fmt(2), twice(max), ns.LIMIT, Object.keys(ns)]",
        ),
        (
            "lib",
            "export const LIMIT = 10;\nexport function twice(n) { return n * 2; }\nexport default (n) => `#${n}`;",
        ),
    ]);
    assert_eq!(out, r##"["#2",20,10,["LIMIT","default","twice"]]"##);
}

#[test]
fn imported_functions_resolve_names_in_their_module() {
    // `scale` in lib is not the page's `scale`.
    let out = run(&[
        (
            "page",
            "import { apply } from './lib';\nconst scale = 100;\napply((x) => x + scale)",
        ),
        (
            "lib",
            "const scale = 3;\nexport function apply(f) { return f(scale); }",
        ),
    ]);
    assert_eq!(out, "103");
}

#[test]
fn reexports_and_star_exports() {
    let out = run(&[
        (
            "page",
            "import { a, b, c, all } from './index';\n[a, b, c, all.b]",
        ),
        (
            "index",
            "export { a } from './one';\nexport * from './two';\nexport * as all from './two';\nimport { c as local } from './one';\nexport { local as c };",
        ),
        ("one", "export const a = 1;\nexport const c = 'c';"),
        ("two", "export const b = 2;"),
    ]);
    assert_eq!(out, r#"[1,2,"c",2]"#);
}

#[test]
fn unlinked_and_missing_imports_are_unknown() {
    assert_eq!(run(&[("page", "import { x } from 'pkg';\nx")]), "<unknown>");
    // A name the linked module does not export.
    assert_eq!(
        run(&[
            ("page", "import { nope } from './lib';\nnope"),
            ("lib", "export const yes = 1;")
        ]),
        "<unknown>"
    );
}

#[test]
fn module_state_is_not_folded_when_mutated() {
    let out = run(&[
        ("page", "import { count, bump } from './lib';\ncount"),
        (
            "lib",
            "export let count = 0;\nexport function bump() { count++; }",
        ),
    ]);
    assert_eq!(out, "<unknown>");
}

#[test]
fn server_globals() {
    // Code evaluated at build time runs where the server renderer runs.
    let out = run(&[
        (
            "page",
            "import { log } from './log';\n[log('x'), typeof window]",
        ),
        (
            "log",
            "export function log(m) { if (typeof window === 'undefined') return 'server'; window.__log = m; }",
        ),
    ]);
    assert_eq!(out, r#"["server","undefined"]"#);
    assert_eq!(run(&[("page", "window.innerWidth")]), "<threw>");
}

#[test]
fn import_cycles_do_not_hang() {
    let out = run(&[
        ("page", "import { a } from './x';\na"),
        ("x", "import { b } from './y';\nexport const a = b;"),
        ("y", "import { a } from './x';\nexport const b = a;"),
    ]);
    assert!(out.starts_with('<'), "{out}");
}

#[test]
fn sorting_a_copy_keeps_the_data() {
    let data = r#"export default { "rows": [{ "id": "b", "n": 2 }, { "id": "a", "n": 1 }] };"#;
    let page =
        "import data from './data.json';\nimport './view';\ndata.rows.find((r) => r.id === 'a')!.n";
    // Another module sorts a filtered copy: the data keeps its values.
    let copy = "import data from './data.json';\nexport function rows() { return data.rows.filter((r) => r.n > 0).sort((x, y) => x.n - y.n); }";
    assert_eq!(
        run(&[("page", page), ("view", copy), ("data.json", data)]),
        "1"
    );
    // Sorting the data itself in place does not fold it.
    let in_place = "import data from './data.json';\nexport function rows() { return data.rows.sort((x, y) => x.n - y.n); }";
    let out = run(&[("page", page), ("view", in_place), ("data.json", data)]);
    assert!(out.starts_with('<'), "{out}");
    // A module constant stays known beside a helper that sorts a copy of
    // its argument.
    let lib = "import data from './data.json';\nexport const rows = data.rows.filter((r) => r.n > 1);\nexport function median(v) { const s = v.slice().sort((a, b) => a - b); return s[s.length >> 1]; }";
    let page_lib = "import { rows } from './lib';\nrows.length";
    assert_eq!(
        run(&[("page", page_lib), ("lib", lib), ("data.json", data)]),
        "1"
    );
}

#[test]
fn a_function_returning_part_of_the_data_keeps_it_known() {
    let json = r#"export default { "apps": [{ "id": "a", "r": { "x": 1 } }, { "id": "b", "native": true, "r": { "x": 2 } }] };"#;
    let data = "import raw from './data.json';\nexport const sites = raw.apps;\nexport const migrated = sites.filter((s) => !s.native);\nexport function result(id: string, t: string) { const app = (raw.apps as any[]).find((a) => a.id === id); return app.r[t]; }";
    let fig = "import { result } from './data';\nexport const y = result('a', 'x');";
    let page = "import { migrated } from './data';\nimport './fig';\nmigrated.length";
    assert_eq!(
        run(&[
            ("page", page),
            ("data", data),
            ("fig", fig),
            ("data.json", json)
        ]),
        "1"
    );
}

#[test]
fn passing_a_literal_constant_keeps_its_module_known() {
    let json = r#"export default { "apps": [{ "id": "a" }, { "id": "b", "native": true }] };"#;
    let data = "import raw from './data.json';\nexport const migrated = raw.apps.filter((s) => !s.native);\nexport function result(id, t, p) { return raw.apps.find((a) => a.id === id); }\nexport const STANDARD = 'x';";
    // The constant goes to a function the linker cannot see into.
    let fig = "import { result, STANDARD } from './data';\nexport function at(id) { return result(id, 'next', STANDARD); }";
    let page = "import { migrated } from './data';\nimport './fig';\nmigrated.length";
    assert_eq!(
        run(&[
            ("page", page),
            ("data", data),
            ("fig", fig),
            ("data.json", json)
        ]),
        "1"
    );
}

#[test]
fn passing_data_to_an_imported_function_that_keeps_it() {
    let json = r#"export default { "apps": [{ "id": "a", "n": 3 }, { "id": "b", "n": 1 }, { "id": "c", "n": 2 }] };"#;
    let data = "import raw from './data.json';\nexport const apps = raw.apps.filter((s) => s.n > 0);\nexport function median(values) { const v = values.slice().sort((a, b) => a - b); return v[v.length >> 1]; }";
    let util = "export function bump(values) { values.push(0); return values.length; }";
    let page = "import { apps } from './data';\nimport './fig';\napps.length";
    // median copies before sorting: the data stays known.
    let fig = "import { apps, median } from './data';\nexport const m = median(apps.map((s) => s.n));\nexport const k = median(apps);";
    assert_eq!(
        run(&[
            ("page", page),
            ("data", data),
            ("fig", fig),
            ("data.json", json),
            ("util", util),
        ]),
        "3"
    );
    // bump changes its argument: the data is no longer folded.
    let fig = "import { apps } from './data';\nimport { bump } from './util';\nexport const k = bump(apps);";
    let out = run(&[
        ("page", page),
        ("data", data),
        ("fig", fig),
        ("data.json", json),
        ("util", util),
    ]);
    assert!(out.starts_with('<'), "{out}");
}

#[test]
fn imported_callbacks_cannot_mutate_folded_rows() {
    for (helper, call) in [
        (
            "export const each = null",
            "data.rows.slice().sort((x,y) => {x.seen = y.seen = true; return 0})",
        ),
        (
            "export const each = xs => xs.slice().sort((x,y) => {x.seen = y.seen = true; return 0})",
            "each(data.rows)",
        ),
        (
            "export const each = (xs, f) => Array.from(xs, f)",
            "each(data.rows, r => {r.seen = true})",
        ),
        (
            "export const each = (xs, f) => xs.forEach(f)",
            "each(data.rows, r => {r.seen = true})",
        ),
        (
            "export const each = (xs, f) => xs.slice().sort(f)",
            "each(data.rows, (x, y) => {x.seen = y.seen = true; return 0})",
        ),
        (
            "export const each = (xs, f) => f(xs[0])",
            "each(data.rows, r => {r.seen = true})",
        ),
    ] {
        let view = format!("import data from './data'; import {{ each }} from './helper'; {call};");
        let out = run(&[
            (
                "page",
                "import data from './data'; import './view'; data.rows[0].seen",
            ),
            ("view", &view),
            ("helper", helper),
            ("data", "export default {rows:[{seen:false},{seen:false}]}"),
        ]);
        assert!(out.starts_with('<'), "{helper}: {out}");
    }
}

#[test]
fn filtered_length_survives_aggregation_of_projected_ids() {
    let out = run(&[
        (
            "page",
            "import {visible} from './data'; import './summary'; visible.length",
        ),
        (
            "raw",
            r#"export default JSON.parse('{"rows":[{"id":"a"},{"id":"b","hidden":true}]}')"#,
        ),
        (
            "data",
            "import raw from './raw'; export const rows = raw.rows; export const visible = rows.filter(s => !s.hidden && !s.private);",
        ),
        (
            "summary",
            "import {visible} from './data'; function weight(ids) { const avg = pick => ids.reduce((n,id) => n + pick(id), 0) / ids.length; return avg(id => id.length) } export const total = weight(visible.map(s => s.id));",
        ),
    ]);
    assert_eq!(out, "1");
}

#[test]
fn private_reducer_with_mutating_projection_invalidates_rows() {
    let out = run(&[
        (
            "page",
            "import rows from './data'; import './summary'; rows[0].visible",
        ),
        ("data", "export default [{visible:true}]"),
        (
            "summary",
            "import rows from './data'; function count(xs) { const avg = pick => xs.reduce((n,x) => n + pick(x), 0); return avg(x => { x.visible = false; return 0 }) } count(rows);",
        ),
    ]);
    assert!(out.starts_with('<'), "{out}");
}

#[test]
fn typescript_enums_namespaces_and_private_fields() {
    let lib = "export enum Color { Red = 'red', Green = 'green' }\nexport const enum Num { A = 1, B = A * 2, C }\nexport namespace Geo { export const PI2 = Math.PI * 2; export function area(r) { return Math.PI * r * r; } }\nexport function counter() { let n = 0; return { inc: () => ++n, get value() { return n; } }; }\nexport const items = [3, 1, 2].map((x) => ({ id: x, label: `item-${x}` }));\nexport class Box { #v; static count = 0; constructor(v) { this.#v = v; Box.count++; } get v() { return this.#v; } }";
    let page = "import { Color, Num, Geo, items, Box } from './lib';\n(() => { const b = new Box(42); new Box('x'); return [Color.Red, Num.B, Num.C, Num[2], Geo.PI2.toFixed(3), Geo.area(1).toFixed(2), items.map((i) => i.label).join(','), b.v, Box.count, Object.keys(b)]; })()";
    assert_eq!(
        run(&[("page", page), ("lib", lib)]),
        r#"["red",2,3,"B","6.283","3.14","item-3,item-1,item-2",42,2,[]]"#
    );
}

#[test]
fn deep_forwarding_and_star_cycles_resolve_the_same_binding() {
    let alloc = Allocator::default();
    let (page, semantic) = parse(&alloc, "import {x} from './next'; x");
    let chain: Vec<_> = (0..1024)
        .map(|i| {
            let src = match i {
                1023 => "export const x=42;",
                500 => "export * from './back'; export * from './next';",
                _ if i % 2 == 0 => "export {x} from './next';",
                _ => "export * from './next';",
            };
            parse(&alloc, src)
        })
        .collect();
    let context = ctx();
    let mut ev = Evaluator::new(&context, &semantic);
    for (i, (_, sem)) in chain.iter().enumerate() {
        let to = ev.add_module(sem);
        ev.link(ModuleId(i as u32), "./next", to);
    }
    ev.link(ModuleId(501), "./back", ModuleId(1));
    ev.set_module(ModuleId(0));
    assert!(matches!(
        ev.eval_expression(last_expr(page)),
        Outcome::Value(Value::Number(42.0))
    ));
}

/// A module that keeps its values on `globalThis`, so copies of it share
/// them, makes them on a new page; what other code put there is not known.
#[test]
fn values_kept_on_the_global_object_are_made_on_a_new_page() {
    let shared = "function shared(key, make) { const all = (globalThis.__all ||= {}); if (!(key in all)) all[key] = make(); return all[key]; }\nexport const [n, name] = shared('pair', () => [1, 'one']);\nexport const again = shared('pair', () => [2, 'two'])[1];\n";
    assert_eq!(
        run(&[
            ("page", "import { n, name } from './shared'; [n, name]"),
            ("shared", shared)
        ]),
        r#"[1,"one"]"#
    );
    assert_eq!(run(&[("page", "globalThis.other")]), "<unknown>");
    assert_eq!(run(&[("page", "typeof globalThis.Math.max")]), "\"function\"");
}

/// Functions and getters of an object literal are what they are, whatever
/// else the module writes to. One that keeps data is not.
#[test]
fn records_of_functions_are_known_next_to_unrelated_writes() {
    let view = "const seen = {};\nexport function note(k) { seen[k] = 1; }\nexport const view = { get text() { return 'a'; }, make: (n) => n + 1 };\n";
    assert_eq!(
        run(&[
            ("page", "import { view } from './view'; [view.text, view.make(1)]"),
            ("view", view)
        ]),
        r#"["a",2]"#
    );
    let counter = "const counter = { get n() { return this.k ?? 0; }, inc() { this.k = 1; } }; counter.inc(); counter.n";
    assert_eq!(
        run(&[("page", counter)]),
        "<declined: property of unknown value>"
    );
}

/// The data of a module (`meta`) next to a helper that another module passes
/// more of that data to.
fn data_next_to(helper: &str) -> String {
    run(&[
        (
            "page",
            "import { meta } from './data';\nimport { LABEL } from './label';\n[meta.runs, typeof LABEL]",
        ),
        (
            "label",
            "import { sizes, show } from './data';\nexport const LABEL = show(sizes('a').js);",
        ),
        (
            "data",
            &format!(
                "import run from './run';\nexport const meta = run.meta;\nexport function sizes(id) {{ return run.sites.find((s) => s.id === id).bytes; }}\nexport const show = {helper};"
            ),
        ),
        (
            "run",
            "export default { meta: { runs: 3 }, sites: [{ id: 'a', bytes: { js: 232911 } }] };",
        ),
    ])
}

#[test]
fn formatting_helpers_keep_the_data_they_are_passed_known() {
    for helper in [
        r#"(n) => String(Math.round(n)).replace(/\B(?=(\d{3})+$)/g, ",") + " KB""#,
        "(n) => `${n}`.replaceAll('1', `one`)",
        "(n) => JSON.stringify({ n }, null, 2)",
        "(n) => new Date(n).toISOString()",
        "(n) => String(n).match(/2/g).length + ''",
        "(n) => `${n},1`.split(',').map(Number).join()",
    ] {
        assert_eq!(data_next_to(helper), r#"[3,"string"]"#, "{helper}");
    }
}

#[test]
fn totals_and_the_best_row_keep_the_rows_known() {
    let rows = "export const rows = [{ n: 1 }, { n: 3 }];\nexport const count = rows.length;";
    let run = |body: &str| {
        run(&[
            (
                "page",
                "import { rows } from './data';\nimport { x } from './stats';\n[rows[1].n, typeof x]",
            ),
            (
                "stats",
                &format!(
                    "import {{ rows }} from './data';\nfunction f() {{ {body} }}\nexport const x = f();"
                ),
            ),
            ("data", rows),
        ])
    };
    for body in [
        "let sum = 0; for (const r of rows) sum += r.n; return sum;",
        "let best = rows[0]; for (const r of rows) if (r.n > best.n) best = r; return best.n;",
        "let n = rows[0].n; n++; n -= 4; return n;",
    ] {
        assert_eq!(run(body), r#"[3,"number"]"#, "{body}");
    }
    for body in [
        "let best = rows[0]; best = rows[1]; best.n = 9; return 1;",
        "let best; (best = rows[1]).n = 9; return 1;",
        "let best = rows[1]; (best ??= {}).n = 9; return 1;",
        "let best = rows[1]; best.n++; return 1;",
    ] {
        let out = run(body);
        assert!(!out.starts_with("[3"), "{body}: {out}");
    }
}

#[test]
fn functions_imported_for_after_the_render_change_nothing_in_it() {
    let run = |user: &str| {
        run(&[
            (
                "page",
                "import { rows } from './data';\nimport './user';\n[rows[0].n]",
            ),
            ("user", user),
            ("barrel", "export { draw } from './draw';"),
            (
                "draw",
                "import { rows } from './data';\nexport function draw(ctx) { const row = rows[0]; ctx.paint(row); row.n = 5; }",
            ),
            ("data", "export const rows = [{ n: 1 }];"),
        ])
    };
    for user in [
        "import { onMount } from 'x';\nimport { draw } from './draw';\nexport function C() { onMount(() => draw(1)); }",
        "import { draw } from './barrel';\nlet made: ReturnType<typeof draw>;\nexport function C() { return <p onClick={() => draw(1)} />; }",
    ] {
        assert_eq!(run(user), "[1]", "{user}");
    }
    for user in [
        "import { draw } from './draw';\nexport function C() { draw(1); }",
        "import { onMount } from 'x';\nimport { draw } from './barrel';\nexport function C() { onMount(() => draw(1)); draw(2); }",
        "import * as all from './draw';\nexport function C() { all.draw(1); }",
    ] {
        let out = run(user);
        assert!(!out.starts_with("[1"), "{user}: {out}");
    }
}

#[test]
fn naming_data_in_a_type_keeps_it_known() {
    let out = run(&[
        (
            "page",
            "import { rows } from './data';\nimport './user';\n[rows[0].n]",
        ),
        (
            "user",
            "import * as all from './data';\nimport { rows, make } from './data';\ntype Row = (typeof rows)[number];\nlet made: ReturnType<typeof make> | undefined;\ntype Rows = typeof all.rows;",
        ),
        (
            "data",
            "export const rows = [{ n: 1 }];\nexport function make() { return rows; }",
        ),
    ]);
    assert_eq!(out, "[1]");
}

#[test]
fn helpers_that_may_write_to_their_argument_make_the_data_unknown() {
    for helper in [
        "(n) => 'x'.replace(/x/, n)",
        "(n) => { n.count = 1; return 'x'; }",
        "(n) => new Counter(n).text",
        "(n) => JSON.stringify(n, globalThis.replacer)",
    ] {
        let out = data_next_to(helper);
        assert!(!out.starts_with("[3"), "{helper}: {out}");
    }
}
