//! What the generated code does for corners of the language. The behaviour is
//! checked by `tests/js`, which needs a build of its own.

use crate::rust;

#[test]
fn functions_that_call_by_name_check_the_stack() {
    let o = rust("function f(a) { return f(a) } export const x = f;");
    assert!(o.code.contains("cx.stack()?;"), "{}", o.code);
    let o = rust("export function f(a) { return a }");
    assert!(!o.code.contains("cx.stack()?;"), "{}", o.code);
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
    let o = rust("export function f(a) { const [x] = a; return x }");
    assert!(o.code.contains("cx.close(&it"), "{}", o.code);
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
