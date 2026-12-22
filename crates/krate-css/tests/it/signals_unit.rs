//! Port of Go internal/csssignals/csssignals_test.go, plus API checks.

use krate_css::signals::{
    self, Analyzer, Body, CLASS_PREFIX, HIDDEN_CLASS, Kind, StyleMode, can_be_label, known_role,
    sanitize_token,
};
use krate_frontend::parse::{ParseOptions, parse};
use oxc_allocator::Allocator;
use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind, Expression, Function, Statement};

const TAB_SRC: &str = r#"export default function Tabs() {
	const [tab, setTab] = createCSSChoice('overview');
	return (
		<div class="tabs">
			<button onClick={() => setTab('overview')}>Overview</button>
			<button onClick={() => setTab('features')}>Features</button>
			<div showIf={tab() === 'overview'}>Overview content</div>
			<div showIf={tab() === 'features'}>Features content</div>
		</div>
	);
}"#;

/// The first function declaration of a program (exported or not).
fn component<'b, 'a>(body: &'b [Statement<'a>]) -> &'b Function<'a> {
    for s in body {
        match s {
            Statement::FunctionDeclaration(f) => return f,
            Statement::ExportDeclaration(e) => {
                if let Declaration::FunctionDeclaration(f) = &e.declaration {
                    return f;
                }
            }
            Statement::ExportDefaultDeclaration(e) => {
                if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &e.declaration {
                    return f;
                }
            }
            _ => {}
        }
    }
    panic!("no component function found");
}

/// Parses src as TSX and analyzes its first function with sequential
/// indices.
fn with_analysis<R>(src: &str, f: impl FnOnce(&Analyzer, &Function<'_>) -> R) -> R {
    let alloc = Allocator::default();
    let parsed = parse(&alloc, "c.tsx", src, &ParseOptions::default());
    assert!(!parsed.has_errors(), "parse errors: {:?}", parsed.errors);
    let func = component(&parsed.program.body);
    let name = func.id.as_ref().map(|i| i.name.as_str()).unwrap_or("");
    let mut next = 0;
    let a = signals::analyze(name, Body::of_function(func, true), &mut |_, _| {
        let i = next;
        next += 1;
        i
    });
    f(&a, func)
}

#[test]
fn analyze_choice_options() {
    with_analysis(TAB_SRC, |a, _| {
        assert!(a.ok(), "errors = {:?}", a.errors());
        let s = &a.scopes()[0];
        assert_eq!(s.kind, Kind::Choice);
        assert_eq!(s.options, ["overview", "features"]);
        assert_eq!(s.class, format!("{CLASS_PREFIX}0"));
    });
}

#[test]
fn stylesheet_choice_well_formed() {
    with_analysis(TAB_SRC, |a, _| {
        let css = signals::stylesheet(a.scopes(), &[]);
        assert!(
            !css.contains("display:none},"),
            "base rule joined to the next by a dangling comma:\n{css}"
        );
        assert!(
            css.contains(".krc0-r-overview:checked"),
            "missing radio rule:\n{css}"
        );
        assert!(
            css.contains("display:contents"),
            "panels should be toggled via display:contents wrapper:\n{css}"
        );
    });
}

// Declared options are kept when the call site supplies other part values;
// the call site still picks the initial value among them.
#[test]
fn analyze_parts_keeps_declared_options() {
    let src = "function Plan(props) {
	const s = createCSSChoice('a', { options: ['a', 'b', 'c'] });
	return <div>{props.children}</div>;
}";
    let alloc = Allocator::default();
    let parsed = parse(&alloc, "c.tsx", src, &ParseOptions::default());
    let func = component(&parsed.program.body);
    let a = signals::analyze_parts(
        "Plan",
        Body::of_function(func, true),
        &mut |_, _| 0,
        &["a".to_string(), "x".to_string()],
        "b",
    );
    assert!(a.ok(), "errors: {:?}", a.errors());
    let s = &a.scopes()[0];
    assert_eq!(s.options.join(","), "a,b,c");
    assert_eq!(s.initial, "b");
}

#[test]
fn no_declaration_is_not_an_error() {
    with_analysis("function P() { return <div />; }", |a, _| {
        assert!(!a.have_any());
        assert!(!a.ok());
        assert!(a.errors().is_empty());
        assert!(a.scopes().is_empty());
        assert_eq!(signals::stylesheet(a.scopes(), &[]), "");
    });
}

/// The builder-facing matchers on oxc nodes.
#[test]
fn matchers_on_oxc_nodes() {
    with_analysis(TAB_SRC, |a, func| {
        let body = &func.body.as_ref().unwrap().statements;
        let Some(Statement::ReturnStatement(ret)) = body.last() else {
            panic!("no return");
        };
        let Some(Expression::JSXElement(root)) = ret.argument.as_ref() else {
            panic!("not jsx");
        };
        let els: Vec<_> = root
            .children
            .iter()
            .filter_map(|c| match c {
                oxc_ast::ast::JSXChild::Element(e) => Some(e),
                _ => None,
            })
            .collect();
        let t = a.match_trigger(els[1]).expect("trigger");
        assert_eq!(
            (t.scope.var.as_str(), t.option.as_str()),
            ("tab", "features")
        );
        assert!(a.match_panel(els[1]).is_none());
        let p = a.match_panel(els[2]).expect("panel");
        assert_eq!(p.cond.class, "krc0-p-overview");
        // Registered during analysis already: the same condition comes back.
        assert!(std::rc::Rc::ptr_eq(&p.cond, &a.conditions()[0]));
        assert_eq!(a.conditions().len(), 2);
        assert!(a.parse_panel(els[3]).is_some_and(|c| c.class.is_empty()));
        assert!(a.scope_by_var("tab").is_some());
        assert!(!a.needs_aria());
    });
}

#[test]
fn constants_and_helpers() {
    assert_eq!(HIDDEN_CLASS, "krc-h");
    assert!(signals::HIDDEN_CSS.starts_with(".krc-h{"));
    assert!(can_be_label("button") && !can_be_label("section"));
    assert!(known_role("tabs") && !known_role("tabz"));
    assert_eq!(sanitize_token("Foo Bar!"), "foo-bar");
    assert_eq!(sanitize_token("!!"), "x");
    assert_eq!(signals::encode_index(0), "0");
    assert_eq!(signals::encode_index(61), "Z");
    assert_eq!(signals::encode_index(62), "10");
    assert_eq!(StyleMode::parse(" Legacy "), StyleMode::Legacy);
    assert_eq!(signals::parse_style_mode("x"), StyleMode::Modern);
    assert!(StyleMode::Hybrid.needs_shim() && !StyleMode::Modern.needs_shim());
    assert_eq!(
        signals::COMPAT_MODERN_PREFIX,
        "@supports selector(:has(*)){/*krate:modern*/"
    );
}
