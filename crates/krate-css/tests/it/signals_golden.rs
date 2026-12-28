//! CSS signal analysis parity with Go. tests/fixtures/signals/golden.json
//! holds what Go's internal/csssignals reports (scopes, conditions,
//! triggers, panels, live text, errors and the generated stylesheets) for
//! every component of the handwritten fixtures and of every .tsx/.jsx file
//! under examples/src, packages/web/src, packages/components/src and
//! packages/base-docs-theme that mentions createCSS, keyed by repo-relative
//! path plus component name. Components are collected the way Go's
//! annotator does. Regenerate with scripts/regen-signals.sh.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use krate_css::signals::{self, Analyzer, Body, Condition, Scope, StyleMode, sanitize_token};
use krate_frontend::parse::{ParseOptions, parse};
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use serde_json::{Value, json};

fn repo_root() -> PathBuf {
    krate_diag::paths::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../.."))
        .unwrap()
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/signals")
}

fn source_files(root: &Path, filter: bool, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if !matches!(name.as_str(), "node_modules" | ".krate" | "dist" | ".git") {
                source_files(&p, filter, out);
            }
            continue;
        }
        if !(name.ends_with(".tsx") || name.ends_with(".jsx")) {
            continue;
        }
        if filter {
            match std::fs::read_to_string(&p) {
                Ok(s) if s.contains("createCSS") => {}
                _ => continue,
            }
        }
        out.push(p);
    }
}

/// A component as Go's annotator records it.
#[derive(Clone)]
struct Component<'b, 'a> {
    name: String,
    body: Body<'b, 'a>,
    stmts: Ret<'b, 'a>,
}

#[derive(Clone, Copy)]
enum Ret<'b, 'a> {
    List(&'b [Statement<'a>]),
    Expr(&'b Expression<'a>),
}

fn strip<'b, 'a>(mut e: &'b Expression<'a>) -> &'b Expression<'a> {
    loop {
        e = match e {
            Expression::ParenthesizedExpression(p) => &p.expression,
            Expression::TSAsExpression(x) => &x.expression,
            Expression::TSSatisfiesExpression(x) => &x.expression,
            Expression::TSNonNullExpression(x) => &x.expression,
            Expression::TSTypeAssertion(x) => &x.expression,
            Expression::TSInstantiationExpression(x) => &x.expression,
            _ => return e,
        }
    }
}

fn fn_component<'b, 'a>(name: &str, f: &'b Function<'a>, ts: bool) -> Component<'b, 'a> {
    let list: &'b [Statement<'a>] = match &f.body {
        Some(b) => &b.statements,
        None => &[],
    };
    Component {
        name: name.to_string(),
        body: Body::of_function(f, ts),
        stmts: Ret::List(list),
    }
}

fn arrow_component<'b, 'a>(
    name: &str,
    f: &'b ArrowFunctionExpression<'a>,
    ts: bool,
) -> Component<'b, 'a> {
    let stmts = match &f.body {
        ArrowFunctionBody::FunctionBody(b) => Ret::List(&b.statements),
        body => Ret::Expr(body.as_expression().unwrap()),
    };
    Component {
        name: name.to_string(),
        body: Body::of_arrow(f, ts),
        stmts,
    }
}

/// Go's unwrapComponentInit: an arrow or function expression, possibly
/// wrapped in memo/forwardRef/__name. `name` is the function's own name.
fn unwrap_init<'b, 'a>(
    e: &'b Expression<'a>,
    ts: bool,
) -> Option<(Option<&'b str>, Component<'b, 'a>)> {
    match strip(e) {
        Expression::ArrowFunctionExpression(a) => Some((None, arrow_component("", a, ts))),
        Expression::FunctionExpression(f) => Some((
            f.id.as_ref().map(|i| i.name.as_str()),
            fn_component("", f, ts),
        )),
        Expression::CallExpression(c) => {
            let Expression::Identifier(id) = strip(&c.callee) else {
                return None;
            };
            match id.name.as_str() {
                "forwardRef" | "memo" | "__name" => {
                    let first = c.arguments.first()?;
                    unwrap_init(first.as_expression()?, ts)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn record_vars<'b, 'a>(
    v: &'b VariableDeclaration<'a>,
    ts: bool,
    dest: &mut BTreeMap<String, Component<'b, 'a>>,
) {
    if v.declare {
        return;
    }
    for d in &v.declarations {
        let BindingPattern::BindingIdentifier(id) = &d.id else {
            continue;
        };
        let name = id.name.as_str();
        if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
            continue;
        }
        if let Some(init) = &d.init
            && let Some((_, mut c)) = unwrap_init(init, ts)
        {
            c.name = name.to_string();
            dest.insert(name.to_string(), c);
        }
    }
}

fn record_fn<'b, 'a>(
    f: &'b Function<'a>,
    ts: bool,
    dest: &mut BTreeMap<String, Component<'b, 'a>>,
) {
    if f.body.is_none() || f.declare {
        return;
    }
    let name = f.id.as_ref().map(|i| i.name.as_str()).unwrap_or("");
    dest.insert(name.to_string(), fn_component(name, f, ts));
}

fn collect_functions<'b, 'a>(
    body: &'b [Statement<'a>],
    ts: bool,
    dest: &mut BTreeMap<String, Component<'b, 'a>>,
) {
    for s in body {
        collect_function(s, ts, dest);
    }
}

fn collect_function<'b, 'a>(
    s: &'b Statement<'a>,
    ts: bool,
    dest: &mut BTreeMap<String, Component<'b, 'a>>,
) {
    match s {
        Statement::FunctionDeclaration(f) => record_fn(f, ts, dest),
        Statement::ExportDeclaration(e) => match &e.declaration {
            Declaration::FunctionDeclaration(f) => record_fn(f, ts, dest),
            Declaration::VariableDeclaration(v) => record_vars(v, ts, dest),
            _ => {}
        },
        Statement::ExportDefaultDeclaration(e) => {
            if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &e.declaration {
                record_fn(f, ts, dest);
            }
        }
        Statement::VariableDeclaration(v) => record_vars(v, ts, dest),
        Statement::ForStatement(f) => collect_function(&f.body, ts, dest),
        Statement::WhileStatement(w) => collect_function(&w.body, ts, dest),
        Statement::DoWhileStatement(w) => collect_function(&w.body, ts, dest),
        Statement::SwitchStatement(sw) => {
            for c in &sw.cases {
                collect_functions(&c.consequent, ts, dest);
            }
        }
        Statement::TryStatement(t) => {
            collect_functions(&t.block.body, ts, dest);
            if let Some(h) = &t.handler {
                collect_functions(&h.body.body, ts, dest);
            }
            if let Some(f) = &t.finalizer {
                collect_functions(&f.body, ts, dest);
            }
        }
        Statement::BlockStatement(b) => collect_functions(&b.body, ts, dest),
        _ => {}
    }
}

fn collect_members<'b, 'a>(
    body: &'b [Statement<'a>],
    ts: bool,
    dest: &mut BTreeMap<String, Component<'b, 'a>>,
) {
    for s in body {
        collect_member(s, ts, dest);
    }
}

fn collect_member<'b, 'a>(
    s: &'b Statement<'a>,
    ts: bool,
    dest: &mut BTreeMap<String, Component<'b, 'a>>,
) {
    match s {
        Statement::ExpressionStatement(e) => {
            let Expression::AssignmentExpression(a) = strip(&e.expression) else {
                return;
            };
            if a.operator != AssignmentOperator::Assign {
                return;
            }
            let AssignmentTarget::StaticMemberExpression(m) = &a.left else {
                return;
            };
            let Expression::Identifier(obj) = strip(&m.object) else {
                return;
            };
            let tag = format!("{}.{}", obj.name, m.property.name);
            if let Expression::Identifier(rhs) = strip(&a.right) {
                if let Some(c) = dest.get(rhs.name.as_str()).cloned()
                    && !dest.contains_key(&tag)
                {
                    dest.insert(tag, c);
                }
            } else if let Some((own, mut c)) = unwrap_init(&a.right, ts) {
                if dest.contains_key(&tag) {
                    return;
                }
                c.name = match own {
                    Some(n) if !n.is_empty() => n.to_string(),
                    _ => format!("{}${}", obj.name, m.property.name),
                };
                dest.insert(tag, c.clone());
                dest.entry(c.name.clone()).or_insert(c);
            }
        }
        Statement::BlockStatement(b) => collect_members(&b.body, ts, dest),
        Statement::ForStatement(f) => collect_member(&f.body, ts, dest),
        Statement::WhileStatement(w) => collect_member(&w.body, ts, dest),
        Statement::DoWhileStatement(w) => collect_member(&w.body, ts, dest),
        Statement::IfStatement(i) => {
            collect_member(&i.consequent, ts, dest);
            if let Some(a) = &i.alternate {
                collect_member(a, ts, dest);
            }
        }
        Statement::SwitchStatement(sw) => {
            for c in &sw.cases {
                collect_members(&c.consequent, ts, dest);
            }
        }
        Statement::TryStatement(t) => {
            collect_members(&t.block.body, ts, dest);
            if let Some(h) = &t.handler {
                collect_members(&h.body.body, ts, dest);
            }
            if let Some(f) = &t.finalizer {
                collect_members(&f.body, ts, dest);
            }
        }
        _ => {}
    }
}

fn strs(v: &[String]) -> Value {
    json!(v)
}

fn scope_json(s: &Scope, token: &str) -> Value {
    let r = &s.role;
    let derived: Vec<Value> = s
        .options
        .iter()
        .map(|opt| {
            json!([
                opt,
                s.radio_class(opt),
                s.checkbox_class(opt),
                s.trigger_class(opt),
                s.trigger_alt_class(opt),
                s.panel_wrapper_class(opt, false),
                s.panel_wrapper_class(opt, true),
                s.control_name(token, opt),
                s.control_id(token, opt),
                s.panel_id(token, opt),
                s.is_disabled(opt)
            ])
        })
        .collect();
    json!({
        "kind": s.kind as u8, "var": s.var, "setter": s.setter, "initial": s.initial,
        "options": strs(&s.options), "ns": s.ns, "index": s.index, "class": s.class,
        "role": {"name": r.name, "container": r.container, "trigger": r.trigger, "item": r.item,
            "panel": r.panel, "control": r.control, "orientation": r.orientation, "haspopup": r.haspopup,
            "modal": r.modal, "anchored": r.anchored, "syncSelected": r.sync_selected,
            "syncExpanded": r.sync_expanded, "needsRuntime": r.needs_runtime()},
        "label": s.label, "formName": s.form_name, "disabled": strs(&s.disabled), "anchor": s.anchor,
        "transition": s.transition, "sentinel": s.sentinel, "numMin": s.num_min, "numMax": s.num_max,
        "numStep": s.num_step, "levels": s.levels, "tree": s.tree, "root": s.root, "vars": s.vars,
        "liveText": s.live_text, "isChoiceLike": s.is_choice_like(), "scopeClass": s.scope_class(),
        "toggle": [s.checkbox_class(""), s.trigger_class(""), s.trigger_alt_class("")],
        "derived": if derived.is_empty() { Value::Null } else { Value::Array(derived) },
    })
}

fn terms_json(c: &Condition) -> Value {
    Value::Array(
        c.terms
            .iter()
            .map(|t| {
                json!(
                    t.iter()
                        .map(|at| format!(
                            "{}|{}|{}",
                            at.scope.var,
                            at.option,
                            if at.negated { "1" } else { "0" }
                        ))
                        .collect::<Vec<_>>()
                )
            })
            .collect(),
    )
}

fn cond_json(c: &Condition) -> Value {
    let scopes: Vec<String> = c.scopes.iter().map(|s| s.var.clone()).collect();
    json!({
        "class": c.class, "exprIdx": c.expr_idx, "scopes": scopes, "terms": terms_json(c),
        "owner": c.owning_scope().map(|o| o.var.clone()).unwrap_or_default(),
        "panelRole": c.panel_role(), "stackNode": c.stack_node(),
    })
}

fn jsx_name(el: &JSXElement<'_>) -> String {
    fn member(m: &JSXMemberExpression<'_>) -> String {
        let obj = match &m.object {
            JSXMemberExpressionObject::IdentifierReference(id) => id.name.to_string(),
            JSXMemberExpressionObject::MemberExpression(inner) => member(inner),
            JSXMemberExpressionObject::ThisExpression(_) => "this".into(),
        };
        format!("{}.{}", obj, m.property.name)
    }
    match &el.opening_element.name {
        JSXElementName::Identifier(id) => id.name.to_string(),
        JSXElementName::IdentifierReference(id) => id.name.to_string(),
        JSXElementName::NamespacedName(ns) => format!("{}:{}", ns.namespace.name, ns.name.name),
        JSXElementName::MemberExpression(m) => member(m),
        JSXElementName::ThisExpression(_) => "this".into(),
    }
}

/// Mirrors the Go dump's zzWalk.
fn walk(a: &Analyzer, e: &Expression<'_>, out: &mut Vec<Value>) {
    match strip(e) {
        Expression::JSXElement(el) => walk_el(a, el, out),
        Expression::JSXFragment(f) => walk_children(a, &f.children, out),
        Expression::ConditionalExpression(c) => {
            walk(a, &c.consequent, out);
            walk(a, &c.alternate, out);
        }
        Expression::LogicalExpression(l) => {
            walk(a, &l.left, out);
            walk(a, &l.right, out);
        }
        Expression::CallExpression(c) => walk_call_args(a, &c.arguments, out),
        Expression::ChainExpression(c) => {
            if let ChainElement::CallExpression(c) = &c.expression {
                walk_call_args(a, &c.arguments, out);
            }
        }
        _ => {}
    }
}

fn walk_call_args(a: &Analyzer, args: &[Argument<'_>], out: &mut Vec<Value>) {
    for arg in args {
        let Some(e) = arg.as_expression() else {
            continue;
        };
        let ret = match strip(e) {
            Expression::ArrowFunctionExpression(f) => match &f.body {
                ArrowFunctionBody::FunctionBody(b) => single_return(&b.statements),
                body => body.as_expression(),
            },
            Expression::FunctionExpression(f) => {
                f.body.as_ref().and_then(|b| single_return(&b.statements))
            }
            _ => None,
        };
        if let Some(r) = ret {
            walk(a, r, out);
        }
    }
}

fn single_return<'b, 'a>(stmts: &'b [Statement<'a>]) -> Option<&'b Expression<'a>> {
    match stmts {
        [Statement::ReturnStatement(r)] => r.argument.as_ref(),
        _ => None,
    }
}

fn walk_el(a: &Analyzer, el: &JSXElement<'_>, out: &mut Vec<Value>) {
    let mut rec = serde_json::Map::new();
    rec.insert("el".into(), json!(jsx_name(el)));
    if let Some(c) = a.parse_panel(el) {
        rec.insert("parsed".into(), terms_json(&c));
    }
    if let Some(t) = a.match_trigger(el) {
        rec.insert(
            "trigger".into(),
            json!([t.scope.var, t.option, t.stack_action]),
        );
    }
    if let Some(p) = a.match_panel(el) {
        rec.insert("panel".into(), json!(p.cond.class));
    }
    out.push(Value::Object(rec));
    walk_children(a, &el.children, out);
}

fn walk_children(a: &Analyzer, list: &[JSXChild<'_>], out: &mut Vec<Value>) {
    for c in list {
        match c {
            JSXChild::Element(e) => walk_el(a, e, out),
            JSXChild::Fragment(f) => walk_children(a, &f.children, out),
            JSXChild::ExpressionContainer(c) => {
                let Some(e) = c.expression.as_expression() else {
                    continue;
                };
                let text = a.match_text(e).map(|s| s.var.clone());
                out.push(json!({ "text": text }));
                walk(a, e, out);
            }
            JSXChild::Spread(_) => out.push(json!({ "text": null })),
            JSXChild::Text(_) => {}
        }
    }
}

fn first_return<'b, 'a>(r: Ret<'b, 'a>) -> Option<&'b Expression<'a>> {
    match r {
        Ret::Expr(e) => Some(e),
        Ret::List(l) => l.iter().find_map(|s| match s {
            Statement::ReturnStatement(r) => Some(r.argument.as_ref()),
            _ => None,
        })?,
    }
}

#[derive(serde::Deserialize, Default, Clone)]
struct PartsSpec {
    options: Option<Vec<String>>,
    #[serde(default)]
    initial: String,
    #[serde(default)]
    ns: String,
}

fn analyze_file(
    base: &Path,
    abs: &Path,
    parts: &BTreeMap<String, PartsSpec>,
    out: &mut BTreeMap<String, Value>,
) -> String {
    let rel = abs
        .strip_prefix(base)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");
    let raw = std::fs::read_to_string(abs).unwrap();
    let src = if krate_jseval::tiers::may_have_tier(&raw) {
        krate_jseval::tiers::blank_tier_decorators(abs, &raw)
    } else {
        raw
    };
    let alloc = Allocator::default();
    let parsed = parse(&alloc, abs, &src, &ParseOptions::default());
    if parsed.has_errors() {
        out.insert(rel.clone(), json!({ "parseError": true }));
        return rel;
    }
    let ts = parsed.source_type.is_typescript();
    let program = parsed.program;
    let classes: Vec<&str> = program
        .body
        .iter()
        .filter_map(|s| match s {
            Statement::ClassDeclaration(c) => c.id.as_ref().map(|i| i.name.as_str()),
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::ClassDeclaration(c) => c.id.as_ref().map(|i| i.name.as_str()),
                _ => None,
            },
            Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                    c.id.as_ref().map(|i| i.name.as_str())
                }
                _ => None,
            },
            _ => None,
        })
        .collect();
    let mut fns: BTreeMap<String, Component<'_, '_>> = BTreeMap::new();
    collect_functions(&program.body, ts, &mut fns);
    collect_members(&program.body, ts, &mut fns);
    let keys: Vec<String> = fns
        .iter()
        .filter(|(_, c)| !classes.contains(&c.name.as_str()))
        .map(|(k, _)| k.clone())
        .collect();
    out.insert(rel.clone(), json!({ "components": keys }));

    let mut seq: BTreeMap<String, usize> = BTreeMap::new();
    let mut index = |component: &str, variable: &str| -> usize {
        let k = format!("{component}\0{variable}");
        let n = match seq.get(&k) {
            Some(&n) => n,
            None => {
                let n = seq.len();
                seq.insert(k, n);
                n
            }
        };
        n * n * 1999 + n
    };
    for key in &keys {
        let c = &fns[key];
        let name = c.name.clone();
        let spec = parts
            .get(&format!("{rel}#{key}"))
            .cloned()
            .unwrap_or_default();
        let a = match &spec.options {
            Some(opts) => {
                signals::analyze_parts_in(&spec.ns, &name, c.body, &mut index, opts, &spec.initial)
            }
            None => signals::analyze_in(&spec.ns, &name, c.body, &mut index),
        };
        let mut rec = json!({
            "fnName": name, "haveAny": a.have_any(), "ok": a.ok(),
            "errors": a.errors(), "needsAria": a.needs_aria(),
        });
        if !a.have_any() {
            out.insert(format!("{rel}#{key}"), rec);
            continue;
        }
        let token = sanitize_token(key);
        let scopes: Vec<Value> = a.scopes().iter().map(|s| scope_json(s, &token)).collect();
        rec["scopes"] = if scopes.is_empty() {
            Value::Null
        } else {
            Value::Array(scopes)
        };
        rec["conditions"] = Value::Array(a.conditions().iter().map(|c| cond_json(c)).collect());
        if a.ok() {
            let mut w = Vec::new();
            if let Some(r) = first_return(c.stmts) {
                walk(&a, r, &mut w);
            }
            rec["walk"] = Value::Array(w);
            let mut conds = a.conditions();
            rec["conditionsAfterWalk"] = Value::Array(conds.iter().map(|c| cond_json(c)).collect());
            let mut sorted = a.scopes().to_vec();
            sorted.sort_by_key(|s| s.index);
            conds.sort_by(|x, y| {
                let xi = x.owning_scope().map_or(0, |s| s.index);
                let yi = y.owning_scope().map_or(0, |s| s.index);
                xi.cmp(&yi).then(x.expr_idx.cmp(&y.expr_idx))
            });
            rec["css"] = json!({
                "modern": signals::stylesheet_mode(&sorted, &conds, StyleMode::Modern),
                "legacy": signals::stylesheet_mode(&sorted, &conds, StyleMode::Legacy),
                "hybrid": signals::stylesheet_mode(&sorted, &conds, StyleMode::Hybrid),
                "reveal": signals::reveal_css(&sorted, &conds),
                "noHas": signals::no_has_fallback(&sorted, &conds),
                "live": signals::uses_live_text(&sorted),
            });
        }
        out.insert(format!("{rel}#{key}"), rec);
    }
    rel
}

/// The first differing path between two JSON values.
fn diff(path: &str, a: &Value, b: &Value) -> Option<String> {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for k in x.keys().chain(y.keys()) {
                let (va, vb) = (
                    x.get(k).unwrap_or(&Value::Null),
                    y.get(k).unwrap_or(&Value::Null),
                );
                if let Some(d) = diff(&format!("{path}.{k}"), va, vb) {
                    return Some(d);
                }
            }
            None
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => x
            .iter()
            .zip(y)
            .enumerate()
            .find_map(|(i, (va, vb))| diff(&format!("{path}[{i}]"), va, vb)),
        _ if a == b => None,
        _ => Some(format!("{path}:\n  go:   {b}\n  rust: {a}")),
    }
}

/// Checks a golden produced by regen-signals.sh. Returns (files,
/// components, components with CSS signals, compiling components).
fn check(
    golden: &Path,
    base: &Path,
    fixture_roots: &[PathBuf],
    roots: &[PathBuf],
    filter: bool,
) -> [usize; 4] {
    let mut want: BTreeMap<String, Value> =
        serde_json::from_str(&std::fs::read_to_string(golden).unwrap()).unwrap();
    // Entries are named after their file: `a.tsx` and `a.tsx#Component`.
    want.retain(|k, _| {
        let file = k.split('#').next().unwrap_or("");
        file.is_empty() || crate::recorded::as_recorded(base, file)
    });
    if let Some(files) = want.get_mut("#files").and_then(Value::as_array_mut) {
        files.retain(|f| crate::recorded::as_recorded(base, f.as_str().unwrap_or("")));
    }
    let parts: BTreeMap<String, PartsSpec> =
        serde_json::from_str(&std::fs::read_to_string(fixtures().join("parts.json")).unwrap())
            .unwrap();
    let mut got = BTreeMap::new();
    let mut files = Vec::new();
    for r in fixture_roots {
        let mut list = Vec::new();
        source_files(r, false, &mut list);
        for f in list {
            files.push(analyze_file(base, &f, &parts, &mut got));
        }
    }
    for r in roots {
        let mut list = Vec::new();
        source_files(r, filter, &mut list);
        list.retain(|f| {
            let file = f.strip_prefix(base).unwrap_or(f).to_string_lossy();
            crate::recorded::as_recorded(base, &file.replace('\\', "/"))
        });
        for f in list {
            files.push(analyze_file(base, &f, &parts, &mut got));
        }
    }
    files.sort();
    assert_eq!(json!(files), want["#files"], "file list differs from Go");

    let mut failures = Vec::new();
    let mut counts = [files.len(), 0, 0, 0];
    let mut known_seen = Vec::new();
    for (k, v) in &want {
        if k.starts_with('#') {
            continue;
        }
        if k.contains('#') {
            counts[1] += 1;
            counts[2] += usize::from(v["haveAny"] == json!(true));
            counts[3] += usize::from(v["ok"] == json!(true));
        }
        match got.get(k) {
            None => failures.push(format!("{k}: missing in Rust")),
            Some(g) => {
                let d = diff(k, g, v);
                if KNOWN_DIFFS.iter().any(|(kk, _)| kk == k) {
                    assert!(d.is_some(), "{k} now matches Go: drop it from KNOWN_DIFFS");
                    known_seen.push(k.clone());
                } else if let Some(d) = d {
                    failures.push(d);
                }
            }
        }
    }
    for k in got.keys() {
        if !want.contains_key(k) {
            failures.push(format!("{k}: only in Rust"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} entries differ from Go:\n{}",
        failures.len(),
        want.len(),
        failures
            .iter()
            .take(25)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    if fixture_roots.is_empty() {
        return counts;
    }
    assert_eq!(
        known_seen.len(),
        KNOWN_DIFFS.len(),
        "known differences not exercised"
    );
    counts
}

/// Entries known to differ from Go, with the reason. The shadow.tsx cases
/// match since krate-frontend renames shadowing bindings as Go does.
const KNOWN_DIFFS: &[(&str, &str)] = &[];

#[test]
fn signals_match_go_golden() {
    let repo = repo_root();
    let roots: Vec<PathBuf> = [
        "examples/src",
        "packages/web/src",
        "packages/components/src",
        "packages/primitives/src",
        "packages/base-docs-theme",
    ]
    .iter()
    .map(|r| repo.join(r))
    .collect();
    let counts = check(
        &fixtures().join("golden.json"),
        &repo,
        &[fixtures()],
        &roots,
        true,
    );
    eprintln!(
        "signals golden: {} files, {} components, {} with CSS signals, {} compile",
        counts[0], counts[1], counts[2], counts[3]
    );
    assert!(counts[2] >= 40, "too few CSS signal components: {counts:?}");
}

#[test]
fn signals_units_match_go() {
    let want: Value =
        serde_json::from_str(&std::fs::read_to_string(fixtures().join("golden.json")).unwrap())
            .unwrap();
    for pair in want["#units"]["sanitize"].as_array().unwrap() {
        let (input, out) = (pair[0].as_str().unwrap(), pair[1].as_str().unwrap());
        assert_eq!(sanitize_token(input), out, "sanitize_token({input:?})");
    }
    for row in want["#units"]["modes"].as_array().unwrap() {
        let m = StyleMode::parse(row[0].as_str().unwrap());
        assert_eq!(m.as_str(), row[1].as_str().unwrap());
        assert_eq!(
            if m.needs_shim() { "1" } else { "0" },
            row[2].as_str().unwrap()
        );
    }
}

/// Checks a golden for other apps: KRATE_SIGNALS_EXTRA_GOLDEN names the
/// golden, KRATE_SIGNALS_EXTRA_BASE the directory keys are relative to and
/// KRATE_SIGNALS_EXTRA_ROOTS the colon-separated roots. With
/// KRATE_SIGNALS_EXTRA_ALL set, every .tsx/.jsx file is checked, not only
/// those mentioning createCSS (pair it with KRATE_ZZ_SIGNALS_ALL in Go).
#[test]
#[ignore]
fn signals_match_extra_golden() {
    let golden = std::env::var("KRATE_SIGNALS_EXTRA_GOLDEN").unwrap();
    let base = PathBuf::from(std::env::var("KRATE_SIGNALS_EXTRA_BASE").unwrap());
    let roots: Vec<PathBuf> = std::env::var("KRATE_SIGNALS_EXTRA_ROOTS")
        .unwrap()
        .split(':')
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect();
    let all = std::env::var_os("KRATE_SIGNALS_EXTRA_ALL").is_some();
    let counts = check(Path::new(&golden), &base, &[], &roots, !all);
    eprintln!(
        "extra golden: {} files, {} components, {} with CSS signals, {} compile",
        counts[0], counts[1], counts[2], counts[3]
    );
}
