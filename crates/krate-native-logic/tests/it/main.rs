//! The compiler over the language cases: `tests/js` has what Node prints next
//! to each, and `tools` of the trial runs the compiled ones against it.

use krate_native_logic::compile::{Exports, Output, compile, exports};
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use std::collections::HashMap;

fn rust(source: &str) -> Output {
    compile_as(source, SourceType::mjs())
}

fn compile_as(source: &str, ty: SourceType) -> Output {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, ty).parse();
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let s = SemanticBuilder::new()
        .build(&parsed.program)
        .semantic
        .into_scoping();
    let e: HashMap<String, Exports> = [(
        "m.js".to_string(),
        exports(&parsed.program, &s, "crate".to_string()),
    )]
    .into();
    compile(&parsed.program, &s, source, "m.js", &e)
}

#[test]
fn script_and_module_top_level_receivers_differ() {
    for source in ["this.x;", "(() => this.x)();"] {
        let script = compile_as(source, SourceType::script());
        let module = rust(source);
        assert!(script.unsupported.is_empty() && module.unsupported.is_empty());
        assert!(script.code.contains("V::Obj(cx.global())"));
        assert!(!module.code.contains("V::Obj(cx.global())"));
    }
}

#[test]
fn language_cases_compile_whole() {
    for (name, source) in [
        ("language", include_str!("../js/language.js")),
        ("builtins", include_str!("../js/builtins.js")),
        ("async", include_str!("../js/async.js")),
    ] {
        let o = rust(source);
        assert!(o.unsupported.is_empty(), "{name}: {:?}", o.unsupported);
        assert!(!o.code.contains("unsafe"));
    }
}

/// An index that a pattern only reads stays a number.
#[test]
fn patterns_leave_what_they_read() {
    let code = |target: &str| {
        rust(&format!("export function f(a) {{ let i = 0; {target}; return i * 2 }}")).code
    };
    assert!(code("[a[i], a[i + 1]] = a").contains("as_n(v"));
    assert!(code("({ x: a[i] } = a)").contains("as_n(v"));
    for t in [
        "[i] = a",
        "[...i] = a",
        "[i = 1] = a",
        "[[i]] = a",
        "({ i } = a)",
        "({ x: i = 2 } = a)",
        "({ ...i } = a)",
    ] {
        assert!(!code(t).contains("as_n(v"), "{t}");
    }
}

/// Reads and writes with nothing between them that a script could notice go to
/// the runtime at once, and others do not.
#[test]
fn properties_one_after_the_other_are_one_run() {
    let runs = |source: &str| {
        let o = rust(source);
        assert!(o.unsupported.is_empty(), "{:?}", o.unsupported);
        o.code.matches("static R").count()
    };
    assert_eq!(runs("export class A { constructor(x) { this.x = x; this.a = this.b = null } }"), 1);
    assert_eq!(runs("export function f(a, b) { a.x = b.x, b.y = a, a.z = 1, a.w = b.w; return a }"), 1);
    assert_eq!(runs("export function f({ a, b = 1, c, d, e, f, g, h }) { return a + b + h }"), 1);
    // Too few to pay.
    assert_eq!(runs("export function f(a) { a.x = 1; a.y = 2 }"), 0);
    assert_eq!(runs("export function f({ a, b = 1 }) { return a + b }"), 0);
    // A call, or a variable that a setter can change.
    assert_eq!(runs("export function f(a, g) { a.x = 1; a.y = 2; a.z = g(); a.v = 3; a.w = 1 }"), 0);
    assert_eq!(runs("let v = 0; export function f(a) { a.x = v; a.y = v; a.z = v; a.w = v; a.u = v } export function g(n) { v = n }"), 0);
    assert_eq!(runs("export function f({ a = g(), b, c, d, e, f, h, i }) { return a + b } const g = () => 1;"), 0);
    // The object is another one after the first write.
    assert_eq!(runs("export function f(a, b) { a.x = 1; a.y = 2; a = b; a.y = 1; a.x = 1 }"), 0);
}

#[test]
fn functions_of_the_module_are_called_directly() {
    let o = rust("function f(a) { return a } export const x = f(1);");
    assert!(
        o.code.contains("f1(cx, &[], V::Undef, &[V::Num(1.0f64)])"),
        "{}",
        o.code
    );
    let o = rust("function f(a) { return a } f = null; export const x = f(1);");
    assert!(!o.code.contains("f1(cx, &[], V::Undef"), "{}", o.code);
}

/// A function that is called directly checks the stack: endless recursion of
/// it would else end the program.
#[test]
fn directly_called_functions_guard_the_stack() {
    let o = rust("export function f(n) { return f(n + 1) }");
    let of = |name: &str| {
        let head = format!("fn {name}1<'g>(");
        o.code.split(&head).nth(1).expect("the function")
    };
    // The code is in one of the three forms, behind the guard; the calls by
    // name and through a value both go there.
    assert!(
        of("d").lines().nth(1) == Some("cx.check_stack()?;"),
        "{}",
        o.code
    );
    for name in ["f", "c"] {
        let line = of(name).lines().next().unwrap_or_default();
        assert!(line.contains("{ d1(cx, "), "{line}");
    }
}

#[test]
fn functions_take_what_they_use() {
    let o = rust("export function f(a, b) { return b } export function g(...a) { return a }");
    assert!(o.code.contains("fn d1<'g>(cx: Cx<'g>, p0: In<'g>, p1: In<'g>) -> Out<'g>"), "{}", o.code);
    assert!(o.code.contains("fn d2<'g>(cx: Cx<'g>, args: &[V<'g>]) -> Out<'g>"), "{}", o.code);
}

#[test]
fn captures_are_copied_unless_they_change() {
    let o = rust("export function f(a) { return () => a }");
    assert!(o.code.contains("return Ok(env[0])"), "{}", o.code);
    let o = rust("export function f(a) { a = 1; return () => a }");
    assert!(
        o.code.contains("return Ok(cell(env[0]).v.get())"),
        "{}",
        o.code
    );
}

#[test]
fn what_is_not_compiled_is_said() {
    let o = rust("export function f(o) { with (o) { x } }");
    assert_eq!(o.unsupported.len(), 1);
}

#[test]
fn tables_of_constants_are_parsed() {
    let o = rust("export const t = [{a:1,b:\"x\",c:!0},{a:-2,b:`y`,c:!1}];");
    assert!(o.code.contains("json_parse(cx, "), "{}", o.code);
    assert!(o.code.contains(r#"\"b\":\"y\""#), "{}", o.code);
    // Small ones in a function, and what has a variable or a prototype, are built.
    for built in [
        "export function f() { return [1,2,3,4,5,6,7,8,9] }",
        "const v = 1; export const t = [v,2,3,4,5,6,7,8,9];",
        "export const t = {__proto__:null,a:1,b:2,c:3,d:4,e:5,f:6,g:7,h:8};",
        "export const t = [1,2,3,4,5,6,7,8,,9];",
    ] {
        let o = rust(built);
        assert!(!o.code.contains("json_parse"), "{built}: {}", o.code);
    }
}

mod direct;
mod plan;
mod language;
mod web;
