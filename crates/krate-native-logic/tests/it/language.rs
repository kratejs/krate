//! What the generated code does for corners of the language. The behaviour is
//! checked by `tests/js`, which needs a build of its own.

use crate::rust;

#[test]
fn only_functions_read_as_source_keep_their_text() {
    let o = rust(
        "export const show = () => f['toString'](); function f() { /* source */ } \
         export function other(f) { return f.toString() }",
    );
    assert!(
        o.code
            .contains(r#".with_source("function f() { /* source */ }")"#)
    );
    assert_eq!(o.code.matches(".with_source(").count(), 1);
    let o = rust("export const text = (x => x + 1).toString();");
    assert!(o.code.contains(r#".with_source("x => x + 1")"#));
    let o = rust("let f = () => 1; f = () => 2; export const t = f.toString();");
    assert!(!o.code.contains(".with_source("));
}

#[test]
fn early_reads_are_checked() {
    let o = rust("export function f() { x; let x = 1; return x }");
    assert!(o.code.contains("cx.ready("), "{}", o.code);
    let o = rust("export function f() { let x = 1; return () => x }");
    assert!(!o.code.contains("cx.ready("), "{}", o.code);
}

#[test]
fn a_method_is_read_before_arguments_that_can_change_it() {
    let o = rust("export function f(o, g) { return o.m(g()) }");
    assert!(o.code.contains("cx.invoke("), "{}", o.code);
    let o = rust("export function f(o, a) { return o.m(a, 1) }");
    assert!(o.code.contains("cx.call_method("), "{}", o.code);
}

#[test]
fn loops_and_patterns_close_their_iterators() {
    let o = rust("export function f(a) { for (const x of a) return x }");
    assert!(o.code.contains("cx.close(&it)"), "{}", o.code);
    let o = rust("export function f(a) { const [x = 1] = a; return x }");
    assert!(o.code.contains("cx.close(&it"), "{}", o.code);
    // Names alone get their values from the runtime, which closes it.
    let o = rust("export function f(a) { const [x] = a; return x }");
    assert!(o.code.contains("cx.pull::<1>("), "{}", o.code);
    let o = rust("export async function f(a) { for await (const x of a) break }");
    assert!(o.code.contains("cx.iter_return("), "{}", o.code);
}

#[test]
fn this_of_a_derived_constructor_is_checked() {
    let o = rust("export class A extends B { constructor() { this.x = 1; super() } }");
    assert!(o.code.contains("cx.ready(cell("), "{}", o.code);
}

#[test]
fn super_in_a_static_part_is_the_parent_class() {
    let o = rust("export class A extends B { static f() { return super.g() } }");
    let body = o.code.split("cx.super_get(cell(").nth(1).unwrap_or_default();
    // The first capture is the class, the second its prototype.
    assert!(body.starts_with("env[0]"), "{}", o.code);
}

#[test]
fn a_module_variable_set_before_anything_runs_needs_no_check() {
    let o = rust("function f() { return a } const a = new Map(); export const x = f();");
    assert!(!o.code.contains("cx.ready("), "{}", o.code);
    let o = rust("function f() { return a } f(); const a = 1; export const x = a;");
    assert!(o.code.contains("cx.ready("), "{}", o.code);
}

/// What is always a number is read as one, across calls by name; what may be
/// something else is not.
#[test]
fn kinds_of_variables_are_known() {
    let typed = |source: &str| {
        let code = rust(source).code;
        (code.contains("as_n("), code.contains("cx.add_values"))
    };
    let sum = "function add(a, b) { return a + b } export const x = add(1, 2);";
    assert_eq!(typed(sum), (true, false));
    // Given to somebody, called with too little, and with something else.
    for more in ["export const f = add;", "add(1);", "add('a', 1);", "add(...[1]);"] {
        assert!(typed(&format!("{sum} {more}")).1, "{more}");
    }
    assert!(typed("export function f() { let n = 0; for (;;) n++; }").0);
    assert!(!typed("export function f(g) { g(n); var n = 0; n++; }").0);
}
