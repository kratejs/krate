//! The evaluator's public API as the IR builder uses it.

use std::sync::Arc;

use krate_eval::{
    AttrValue, BuildClock, Child, EvalContext, EvalLimits, Evaluator, Outcome, Value, attr_value,
    children, html_text, to_js_source,
};
use oxc_allocator::Allocator;
use oxc_ast::ast::{Expression, Statement};
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::SourceType;
use oxc_syntax::symbol::SymbolId;

const CLOCK: f64 = 1_765_553_445_123.0;

fn ctx() -> EvalContext {
    EvalContext::new(BuildClock::fixed(CLOCK), EvalLimits::default())
}

struct Page<'a> {
    program: &'a oxc_ast::ast::Program<'a>,
    semantic: Semantic<'a>,
}

fn parse<'a>(alloc: &'a Allocator, src: &str) -> Page<'a> {
    let src = alloc.alloc_str(src);
    let ret = Parser::new(alloc, src, SourceType::tsx()).parse();
    assert!(!ret.diagnostics.has_errors(), "parse errors in {src}");
    let program = alloc.alloc(ret.program);
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(program)
        .semantic;
    Page { program, semantic }
}

/// The expression of the last statement.
fn last_expr<'a>(page: &Page<'a>) -> &'a Expression<'a> {
    match page.program.body.last() {
        Some(Statement::ExpressionStatement(s)) => &s.expression,
        _ => panic!("last statement is not an expression"),
    }
}

/// The symbol declared with `name` in the module scope.
fn symbol(page: &Page<'_>, name: &str) -> SymbolId {
    let scoping = page.semantic.scoping();
    scoping
        .get_binding(scoping.root_scope_id(), name.into())
        .expect("binding")
}

fn json<'a>(ev: &mut Evaluator<'a, '_>, out: Outcome<'a>) -> String {
    match out {
        Outcome::Value(Value::Unknown) => "<declined: unknown>".into(),
        Outcome::Value(v) => match ev.to_json(&v, 0) {
            Ok(s) => s.unwrap_or_else(|| "undefined".into()),
            Err(d) => format!("<declined: {}>", d.reason),
        },
        Outcome::Threw(_) => "<threw>".into(),
        Outcome::Declined(d) => format!("<declined: {}>", d.reason),
    }
}

fn eval(src: &str) -> String {
    let alloc = Allocator::default();
    let page = parse(&alloc, src);
    let ctx = ctx();
    let mut ev = Evaluator::new(&ctx, &page.semantic);
    let out = ev.eval_expression(last_expr(&page));
    json(&mut ev, out)
}

#[test]
fn bindings_resolve_by_symbol_not_name() {
    let alloc = Allocator::default();
    let page = parse(
        &alloc,
        "let n; let props;\nfunction double(n) { return n * 2; }\n{ const n = 100; }\n[double(3), n + 1, props.title.toUpperCase()]",
    );
    let ctx = ctx();
    let mut ev = Evaluator::new(&ctx, &page.semantic);
    ev.bind(symbol(&page, "n"), Value::Number(5.0));
    let title = ev.object(vec![("title".into(), Value::str("hi"))]);
    ev.bind(symbol(&page, "props"), title);
    let out = ev.eval_expression(last_expr(&page));
    assert_eq!(json(&mut ev, out), "[6,6,\"HI\"]");
}

#[test]
fn unknown_symbols_decline_or_stay_unknown() {
    let alloc = Allocator::default();
    let page = parse(&alloc, "let user;\n[1, user, user ? 'a' : 'b']");
    let ctx = ctx();
    let mut ev = Evaluator::new(&ctx, &page.semantic);
    ev.mark_unknown(symbol(&page, "user"));
    assert!(matches!(
        ev.eval_expression(last_expr(&page)),
        Outcome::Declined(_)
    ));

    let page = parse(&alloc, "let user;\n[1, user]");
    let mut ev = Evaluator::new(&ctx, &page.semantic);
    ev.mark_unknown(symbol(&page, "user"));
    // A container may carry unknown parts; `known()` rejects it.
    let out = ev.eval_expression(last_expr(&page));
    let v = out.clone().value().expect("partial array");
    assert!(v.contains_unknown());
    assert!(out.known().is_none());
}

#[test]
fn outer_constants_resolve_lazily_and_safely() {
    assert_eq!(
        eval("const items = [{ n: 'a' }, { n: 'b' }];\nitems.map((i) => i.n)"),
        "[\"a\",\"b\"]"
    );
    assert_eq!(
        eval("const rate = 0.25; function tax(x) { return x * rate; }\ntax(8)"),
        "2"
    );
    // Mutated objects are unknown.
    assert!(eval("const items = [1]; items.push(2);\nitems.length").starts_with("<declined"));
    // Reassigned bindings are unknown.
    assert!(eval("let n = 1; n = 2;\nn").starts_with("<declined"));
}

#[test]
fn lazy_state_is_not_replayed() {
    for src in [
        "const f=(()=>{const a=[]; const key=\"push\"; return ()=>a[key](1)})(); f(); f()",
        "const a=[1]; const o={slice(){return a}}; o.slice().push(2); a.length",
        "const f = (() => { let n = 0; return () => ++n; })(); f(); f()",
        "const o = (() => { let n = 0; return {get x(){return ++n}} })(); o.x; o.x",
        "const o = (() => { let n = 0; return {inc(){n += 1}, read(){return n}} })(); const a=o; a.inc(); o.read()",
        "const o = (() => { let n = 0; return {set x(v){n=v}, get x(){return n}} })(); const a=o; a.x=7; o.x",
        "const xs=[1]; const a=xs; const method=\"push\"; a[method](2); xs.length",
        "const it=[1,2].values(); it.next(); it.next().value",
    ] {
        assert!(eval(src).starts_with("<declined"), "{src}");
    }
}

#[test]
fn collection_zero_signs() {
    assert_eq!(
        eval(
            "[Object.is([...new Set([-0])][0],0), Object.is([...new Set().add(-0)][0],0), Object.is([...new Map([[-0,-0]]).keys()][0],0), Object.is(new Map().set(-0,-0).get(0),-0)]"
        ),
        "[true,true,true,true]"
    );
}

#[test]
fn limits_make_evaluation_decline() {
    for src in [
        "(() => { while (true) {} })()",
        "(() => { const f = (n) => f(n + 1); return f(0); })()",
        "'x'.repeat(2 ** 30)",
        "new Array(2 ** 31).fill(0)",
        "/(a+)+$/.test('aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa!')",
        "(() => { let s = ''; for (;;) s += 'abc'; })()",
    ] {
        let r = eval(src);
        assert!(r.starts_with("<declined"), "{src} => {r}");
    }
}

#[test]
fn build_clock_is_fixed() {
    assert_eq!(eval("Date.now()"), format!("{CLOCK}"));
    assert_eq!(
        eval("new Date().toISOString()"),
        "\"2025-12-12T15:30:45.123Z\""
    );
    assert_eq!(
        BuildClock::from_source_date_epoch(Some("1700000000")).now_ms(),
        1_700_000_000_000.0
    );
    // Invalid values fall back to the current time.
    assert!(BuildClock::from_source_date_epoch(Some("soon")).now_ms() > 1_700_000_000_000.0);
}

#[test]
fn jsx_values_keep_their_scope() {
    let alloc = Allocator::default();
    let page = parse(
        &alloc,
        "const links = [{ href: '/', label: 'Home' }, { href: '/docs', label: 'Docs' }];\nlinks.map((l) => <a href={l.href}>{l.label}</a>)",
    );
    let ctx = ctx();
    let mut ev = Evaluator::new(&ctx, &page.semantic);
    let v = ev
        .eval_expression(last_expr(&page))
        .known()
        .expect("array of JSX");
    let kids = children(&v).expect("children");
    assert_eq!(kids.len(), 2);
    let mut labels = Vec::new();
    for kid in kids {
        let Child::Jsx(j) = kid else {
            panic!("expected JSX")
        };
        let krate_eval::JsxNode::Element(el) = j.node else {
            panic!("element")
        };
        let oxc_ast::ast::JSXAttributeItem::Attribute(attr) = &el.opening_element.attributes[0]
        else {
            panic!()
        };
        let Some(oxc_ast::ast::JSXAttributeValue::ExpressionContainer(c)) = &attr.value else {
            panic!()
        };
        let e = c.expression.as_expression().expect("expression");
        let href = ev.eval_in_scope(&j.scope, e).known().expect("href");
        labels.push(href.as_str().expect("string").to_owned());
    }
    assert_eq!(labels, ["/", "/docs"]);
}

#[test]
fn output_helpers() {
    let alloc = Allocator::default();
    let page = parse(
        &alloc,
        "[['a', null, [1, -0, false, undefined]], true, '<b>&']",
    );
    let ctx = ctx();
    let mut ev = Evaluator::new(&ctx, &page.semantic);
    let v = ev.eval_expression(last_expr(&page)).known().expect("value");
    assert_eq!(html_text(&v).as_deref(), Some("a10&lt;b&gt;&amp;"));
    assert_eq!(attr_value(&Value::Bool(false)), Some(AttrValue::Omit));
    assert_eq!(attr_value(&Value::Bool(true)), Some(AttrValue::True));
    assert_eq!(
        attr_value(&Value::Number(1e21)),
        Some(AttrValue::Text("1e+21".into()))
    );
    assert_eq!(
        ev.to_json(&v, 0).expect("json").as_deref(),
        Some("[[\"a\",null,[1,0,false,null]],true,\"<b>&\"]")
    );

    // JS source round-trips through the evaluator and is safe in <script>.
    for src in [
        "({ a: [1, , 3], 'b-c': -0, d: NaN, e: 'x</script>', f: 10n, g: new Date(0), h: new Map([[1, 'a']]), i: new Set([1]), j: /a\\/b/gi, __proto__x: 1 })",
        "[undefined, null, -1, 1e21, '\\u2028']",
    ] {
        let page = parse(&alloc, src);
        let mut ev = Evaluator::new(&ctx, &page.semantic);
        let v = ev.eval_expression(last_expr(&page)).known().expect("value");
        let js = to_js_source(&v).expect("source");
        assert!(!js.contains("</script"), "{js}");
        let page2 = parse(&alloc, &format!("({js})"));
        let mut ev2 = Evaluator::new(&ctx, &page2.semantic);
        let v2 = ev2
            .eval_expression(last_expr(&page2))
            .known()
            .expect("re-evaluated");
        assert_eq!(to_js_source(&v2), Some(js));
    }
}

#[test]
fn context_is_shared_across_threads() {
    fn send_sync<T: Send + Sync>(_: &T) {}
    let ctx = Arc::new(ctx());
    send_sync(&ctx);
    let results: Vec<String> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..4)
            .map(|i| {
                let ctx = Arc::clone(&ctx);
                s.spawn(move || {
                    let alloc = Allocator::default();
                    let page = parse(&alloc, &format!("'abc'.replace(/b/g, '{i}') + Date.now()"));
                    let mut ev = Evaluator::new(&ctx, &page.semantic);
                    let out = ev.eval_expression(last_expr(&page));
                    json(&mut ev, out)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("thread"))
            .collect()
    });
    for (i, r) in results.iter().enumerate() {
        assert_eq!(r, &format!("\"a{i}c{CLOCK}\""));
    }
}

/// A host function: doubles its argument and reports its call site.
struct Double {
    calls: std::cell::RefCell<Vec<oxc_span::Span>>,
}

impl<'a> krate_eval::HostFunction<'a> for Double {
    fn name(&self) -> &str {
        "double"
    }

    fn call(
        &self,
        cx: &mut krate_eval::HostCall<'a, '_, '_>,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, krate_eval::Abort<'a>> {
        self.calls.borrow_mut().push(cx.span());
        match args.first() {
            Some(Value::Number(n)) => Ok(Value::Number(n * 2.0)),
            Some(f) if cx.is_callable(f) => cx.call(f, Value::Undefined, &[]),
            _ => Err(cx.decline("not a number")),
        }
    }
}

#[test]
fn host_functions() {
    let alloc = Allocator::default();
    let page = parse(
        &alloc,
        "let double;\nconst cfg = { n: 4 };\nfunction Card() {}\n<Card />;\n[double(cfg.n), double(() => 'cb'), typeof double, cfg.n]",
    );
    let ctx = ctx();
    let mut ev = Evaluator::new(&ctx, &page.semantic);
    let host = std::rc::Rc::new(Double {
        calls: Default::default(),
    });
    let f = ev.host_function(host.clone());
    ev.bind(symbol(&page, "double"), f);
    // Without this, passing `cfg` to an unknown function could mutate it.
    ev.mark_pure_callee(symbol(&page, "double"));
    let out = ev.eval_expression(last_expr(&page));
    assert_eq!(json(&mut ev, out), "[8,\"cb\",\"function\",4]");
    let calls = host.calls.borrow();
    assert_eq!(calls.len(), 2);
    assert!(calls.iter().all(|s| !s.is_empty()));

    // A function used as a JSX tag stays foldable.
    let Some(Statement::ExpressionStatement(s)) = page.program.body.get(3) else {
        panic!("tag statement")
    };
    let Expression::JSXElement(el) = &s.expression else {
        panic!("jsx")
    };
    let oxc_ast::ast::JSXElementName::IdentifierReference(tag) = &el.opening_element.name else {
        panic!("tag")
    };
    let env_value = ev
        .eval_expression(&s.expression)
        .known()
        .expect("jsx value");
    let scope = env_value
        .as_object()
        .and_then(|o| o.jsx())
        .expect("jsx")
        .scope;
    let card = ev.read_reference(&scope, tag).known().expect("component");
    assert!(card.as_object().and_then(|o| o.function_node()).is_some());
}

#[test]
fn shared_output_limits() {
    use krate_eval::{
        OutputBudget, children_with_budget, html_text_with_budget, to_js_source_with_budget,
    };
    let alloc = Allocator::default();
    let page = parse(
        &alloc,
        "(() => {let a='x'; for(let i=0;i<40;i++) a=[a,a]; return a})()",
    );
    let ctx = ctx();
    let mut ev = Evaluator::new(&ctx, &page.semantic);
    let tree = ev.eval_expression(last_expr(&page)).value().unwrap();
    let small = || OutputBudget::new(100, 1000);
    assert!(children_with_budget(&tree, &mut small()).is_none());
    assert!(ev.to_json_with_budget(&tree, 0, &mut small()).is_err());
    assert!(to_js_source_with_budget(&tree, &mut small()).is_none());

    let v = Value::str("<");
    let mut budget = OutputBudget::new(3, 15);
    assert_eq!(html_text_with_budget(&v, &mut budget).unwrap(), "&lt;");
    assert_eq!(
        to_js_source_with_budget(&v, &mut budget).unwrap(),
        r#""\u003c""#
    );
    assert_eq!(
        ev.to_json_with_budget(&v, 0, &mut budget).unwrap().unwrap(),
        r#""<""#
    );
    assert!(budget.visit().is_none());
    assert!(budget.emit(1).is_none());
    assert!(
        ev.to_json_with_budget(&v, 0, &mut OutputBudget::new(2, 2))
            .is_err()
    );
    assert!(to_js_source_with_budget(&v, &mut OutputBudget::new(2, 7)).is_none());
}

/// A host constructor: `new Base(x)` sets `this.tag = x`.
struct Base;

impl<'a> krate_eval::HostFunction<'a> for Base {
    fn name(&self) -> &str {
        "Base"
    }

    fn call(
        &self,
        cx: &mut krate_eval::HostCall<'a, '_, '_>,
        _: &[Value<'a>],
    ) -> Result<Value<'a>, krate_eval::Abort<'a>> {
        Err(cx.decline("Base called without new"))
    }

    fn is_constructor(&self) -> bool {
        true
    }

    fn construct(
        &self,
        cx: &mut krate_eval::HostCall<'a, '_, '_>,
        args: &[Value<'a>],
        new_target: &Value<'a>,
    ) -> Result<Value<'a>, krate_eval::Abort<'a>> {
        let this = cx.object_for(new_target)?;
        cx.set(
            &this,
            "tag",
            args.first().cloned().unwrap_or(Value::Undefined),
        )?;
        Ok(this)
    }
}

#[test]
fn host_constructors() {
    let alloc = Allocator::default();
    let page = parse(
        &alloc,
        "let Base;\nclass Sub extends Base { y = this.tag * 10; constructor(x) { super(x + 1); this.z = 3; } get() { return this.tag + this.hello(); } }\nconst s = new Sub(1);\nconst b = new Base(5);\n[s.tag, s.y, s.z, s.get(), s instanceof Sub, s instanceof Base, b.tag, b.hello(), typeof Base]",
    );
    let ctx = ctx();
    let mut ev = Evaluator::new(&ctx, &page.semantic);
    let base = ev.host_function(std::rc::Rc::new(Base));
    let hello = ev.host_function(std::rc::Rc::new(Double {
        calls: Default::default(),
    }));
    let proto = ev.object(vec![("hello".into(), hello)]);
    ev.set_property(&base, "prototype", proto)
        .value()
        .expect("prototype set");
    ev.bind(symbol(&page, "Base"), base.clone());
    let out = ev.eval_expression(last_expr(&page));
    // `hello()` passes no number: the host declines.
    assert_eq!(json(&mut ev, out), "<declined: not a number>");

    let page = parse(
        &alloc,
        "let Base;\nclass Sub extends Base { y = this.tag * 10; constructor(x) { super(x + 1); this.z = 3; } }\nconst s = new Sub(1);\n[s.tag, s.y, s.z, s instanceof Sub, s instanceof Base, new Base(5).tag, typeof Base]",
    );
    let mut ev = Evaluator::new(&ctx, &page.semantic);
    let base = ev.host_function(std::rc::Rc::new(Base));
    let proto = ev.object(Vec::new());
    ev.set_property(&base, "prototype", proto)
        .value()
        .expect("prototype set");
    ev.bind(symbol(&page, "Base"), base.clone());
    let out = ev.eval_expression(last_expr(&page));
    assert_eq!(json(&mut ev, out), "[2,20,3,true,true,5,\"function\"]");
    // Not a constructor: `new` throws a TypeError.
    let f = ev.host_function(std::rc::Rc::new(Double {
        calls: Default::default(),
    }));
    assert!(matches!(ev.construct_value(&f, &[]), Outcome::Threw(_)));
    let made = ev.construct_value(&base, &[Value::Number(7.0)]).known();
    let tag = made.and_then(|o| ev.get_property(&o, "tag").known());
    assert!(matches!(tag, Some(Value::Number(n)) if n == 7.0));
}

#[test]
fn large_sorts_use_only_verified_keys() {
    let rows = (0..300)
        .map(|i| format!("{{data:{{date:'D{i:03}'}},n:{},i:{i}}}", i % 2))
        .collect::<Vec<_>>()
        .join(",");
    let sorted = |compare: &str| eval(&format!("[{rows}].sort({compare}).slice(0,3).map(x=>x.i)"));
    assert_eq!(sorted("(a,b)=>a.n-b.n"), "[0,2,4]");
    assert_eq!(sorted("(a,b)=>b.n-a.n"), "[1,3,5]");
    assert_eq!(
        sorted("(a,b)=>a.data.date < b.data.date ? 1 : -1"),
        "[299,298,297]"
    );
    for cmp in [
        "(a,b)=>a.n < b.n ? 1 : -1", // ties make this inconsistent
        "(a,b)=>a.n-b.i",
        "(a,b)=>a.n-(b.n++)",
        "async (a,b)=>a.i-b.i",
        "(a,b)=>a.data.date-b.data.date",
    ] {
        assert!(sorted(cmp).starts_with("<declined:"), "{cmp}");
    }
}

#[test]
fn unknown_walk_handles_cycles_and_shared_rows() {
    let alloc = Allocator::default();
    let ctx = ctx();
    for (tail, unknown) in [("1", false), ("user", true)] {
        let page = parse(
            &alloc,
            &format!("let user; (()=>{{const a=[];a.push(a);return [a,a,{tail}]}})()"),
        );
        let mut ev = Evaluator::new(&ctx, &page.semantic);
        ev.mark_unknown(symbol(&page, "user"));
        let value = ev
            .eval_expression(last_expr(&page))
            .value()
            .expect("cyclic result");
        assert_eq!(value.contains_unknown(), unknown);
    }
}
