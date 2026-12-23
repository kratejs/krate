//! Which functions of a chunk are replaced by their ports.

use krate_native_logic::compile::compile_with;
use krate_native_logic::direct::{Names, Port, choose};
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use std::collections::HashMap;

const SIGNALS: &str = "is a signal#createSignal\nis b signal#createEffect\nis p signal#pending\n";

#[test]
fn functions_are_known_by_their_names() {
    let c = choose(&Names::parse(SIGNALS));
    assert_eq!(c.ports["a"], Port::First("signals::create_signal"));
    assert_eq!(c.ports["b"], Port::Whole("signals::create_effect"));
    assert!(c.without.is_empty());
    // Without the signals of the runtime there is nothing to be direct on.
    assert!(choose(&Names::parse("is b signal#createEffect\n")).ports.is_empty());
}

#[test]
fn code_of_a_port_in_another_function_keeps_all_of_it_compiled() {
    let names = format!("{SIGNALS}is x router#navigate\nhas x signal#disposeEffect\n");
    let c = choose(&Names::parse(&names));
    assert!(c.ports.is_empty());
    assert!(c.without.contains("signal#disposeEffect is in router#navigate"));
}

#[test]
fn a_port_needs_what_it_calls() {
    let c = choose(&Names::parse(&format!("{SIGNALS}is r client#region\n")));
    assert!(!c.ports.contains_key("r"));
    assert!(c.without.iter().any(|w| w.starts_with("client#region needs")));
}

#[test]
fn a_replaced_function_is_not_compiled() {
    let source = "let p = [];\n\
        function a(x, o) { return [() => x, v => { x = v; p.push('kept') }]; }\n\
        function b(f) { p.push('replaced'); f(); }\n\
        export { a, b };";
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::mjs()).parse();
    let s = SemanticBuilder::new()
        .build(&parsed.program)
        .semantic
        .into_scoping();
    let names = Names::parse(SIGNALS);
    let of = |n| compile_with(&parsed.program, &s, source, "m.js", &HashMap::new(), n).code;
    let (plain, direct) = (of(None), of(Some(&names)));
    assert!(plain.contains("\"replaced\"") && plain.contains("direct: None"));
    assert!(!direct.contains("\"replaced\"") && direct.contains("\"kept\""));
    assert!(direct.contains("direct::signals::create_effect("));
    assert!(direct.contains("(\"signal#pending\", 0)"));
    assert!(!direct.contains("unsafe"));
}
