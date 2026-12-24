//! Which functions of a chunk are replaced by their ports.

use krate_native_logic::compile::compile_with;
use krate_native_logic::direct::{Chosen, Names, Port};
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use std::collections::{BTreeMap, HashMap};

fn choose(names: &Names) -> Chosen {
    krate_native_logic::direct::choose(names, &BTreeMap::new(), |_| "")
}

const SIGNALS: &str = "is a signal#createSignal\nis b signal#createEffect\nis p signal#pending\n";

#[test]
fn functions_are_known_by_their_names() {
    let c = choose(&Names::parse(SIGNALS));
    assert_eq!(c.ports["a"], Port::First("signals::create_signal"));
    assert_eq!(c.ports["b"], Port::Whole("signals::create_effect"));
    assert!(c.without.is_empty());
    // Without the signals of the runtime there is nothing to be direct on.
    assert!(
        choose(&Names::parse("is b signal#createEffect\n"))
            .ports
            .is_empty()
    );
}

#[test]
fn code_of_a_port_in_another_function_keeps_all_of_it_compiled() {
    let names = format!("{SIGNALS}is x router#navigate\nhas x signal#newEffectState\n");
    let c = choose(&Names::parse(&names));
    assert!(c.ports.is_empty());
    assert!(
        c.without
            .contains("signal#newEffectState is in router#navigate")
    );
}

#[test]
fn a_port_needs_what_it_calls() {
    let c = choose(&Names::parse(&format!("{SIGNALS}is r client#region\n")));
    assert!(!c.ports.contains_key("r"));
    assert!(
        c.without
            .iter()
            .any(|w| w.ends_with("is not a function of its own"))
    );
}

#[test]
fn parts_that_call_each_other_go_together() {
    // An adopted element is made by a compiled function when it is unusual.
    let names = format!(
        "{SIGNALS}is v dom#adoptValue\nis g dom#adoptRegion\nis t dom#retrack\nis x dom#insertAt\n"
    );
    let c = choose(&Names::parse(&names));
    assert!(!c.ports.contains_key("v") && !c.ports.contains_key("x"));
    assert!(c.ports.contains_key("t") && c.ports.contains_key("a"));
    let c = choose(&Names::parse(&format!(
        "{names}is b dom#buildElement\nis p dom#applyProps\nis c dom#appendChild\n\
         is d dom#setAttr\nis e events#krateOn\n"
    )));
    assert_eq!(c.ports["v"], Port::Whole("adopt::adopt_value"));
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
    // The names of a module are one text.
    assert!(plain.contains("replaced") && plain.contains("direct: None"));
    assert!(!direct.contains("replaced") && direct.contains("kept"));
    assert!(direct.contains("direct::signals::create_effect("));
    assert!(direct.contains("(\"signal#pending\", 0)"));
    assert!(!direct.contains("unsafe"));
}

#[test]
fn another_runtime_keeps_its_own_functions() {
    let of = |src: &str| choose(&Names::parse(&format!("{SIGNALS}is t dom#retrack\n{src}")));
    let hash = |what: &str| {
        let l = krate_native_logic::direct::SOURCES
            .lines()
            .find(|l| l.contains(&format!(" {what} ")));
        l.and_then(|l| l.split(' ').nth(2))
            .expect("a hash")
            .to_string()
    };
    let ours = format!(
        "src signal#createEffect {}\nsrc dom#retrack {}\n",
        hash("signal#createEffect"),
        hash("dom#retrack")
    );
    assert_eq!(of(&ours).ports.len(), 3);
    // What is tied to nodes stays compiled, the signals do not depend on it.
    let nodes = of("src dom#disposeNode 000000000000\n");
    assert!(nodes.ports.contains_key("a") && !nodes.ports.contains_key("t"));
    // Everything needs the signals.
    for src in [
        "src signal#untrack 000000000000\n",
        "src signal#brandNew 1\n",
    ] {
        let c = of(src);
        assert!(
            c.ports.is_empty() && c.without.len() == 1,
            "{:?}",
            c.without
        );
    }
}
