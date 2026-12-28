//! The CSS scope API across components: a component creates a scope
//! (`createCSSChoice`, `createCSSGroup`, `createCSSFlags`,
//! `createCSSToggle`) and hands it to parts that spread
//! `{...scope.trigger(v)}`, `{...scope.panel(v)}` or `{...scope.close()}`,
//! usually through a `createScope` context.
//!
//! The source is rewritten so the server render and the browser build the
//! same zero-JS markup: the scope root is wrapped in a `display:contents`
//! element holding the closed sentinel (or a toggle's checkbox), a trigger
//! becomes its hidden radio (or checkbox) and a `<label for>` (and, in a
//! group, a second label that closes it), a panel is wrapped in the
//! element the stylesheet shows or hides, and a close part becomes a label
//! for the sentinel. The attributes come from `__krateCssScope`, which the
//! server evaluator and the client helpers both implement; the stylesheet
//! is generated from the options the render used.

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};
use serde_json::json;

use crate::islands::{apply_edits, keep_lines};

const FACTORIES: &[&str] = &[
    "createCSSChoice",
    "createCSSGroup",
    "createCSSFlags",
    "createCSSToggle",
    "createCSSRange",
];
const HELPER: &str = "$krateCssScope";
const USE_ID: &str = "$krateCssId";

/// Rewrites the scope roots and parts of a module, or None when it has
/// none.
/// `key` is the path class names are made of.
pub fn lower(path: &str, key: &str, source: &str) -> Option<String> {
    if !source.contains("@krate/runtime")
        || !(source.contains(".trigger(")
            || source.contains(".panel(")
            || source.contains(".close(")
            || source.contains(".current(")
            || FACTORIES.iter().any(|f| source.contains(f)))
    {
        return None;
    }
    let source_type = SourceType::from_path(path).ok()?;
    let mut text = source.to_owned();
    let mut changed = false;
    // Innermost parts first: a part's children are copied into the
    // markup that replaces it, so they must be rewritten already.
    for _ in 0..64 {
        match rewrite_parts(&text, source_type) {
            Some(next) => {
                text = next;
                changed = true;
            }
            None => break,
        }
    }
    if let Some(next) = rewrite_roots(key, &text, source_type) {
        text = next;
        changed = true;
    }
    // Imports are hoisted: at the end, every line keeps its number for
    // diagnostics.
    changed.then(|| {
        format!(
            "{text}\nimport {{ __krateCssScope as {HELPER} }} from \"@krate/runtime\";\nimport {{ useId as {USE_ID} }} from \"react\";\n"
        )
    })
}

fn parse<'a>(alloc: &'a Allocator, text: &'a str, st: SourceType) -> Option<Program<'a>> {
    let ret = Parser::new(alloc, text, st).parse();
    (!ret.diagnostics.has_errors()).then_some(ret.program)
}

/// The local names bound to the scope factories imported from
/// @krate/runtime, with the factory each names.
pub(crate) fn factory_imports(program: &Program<'_>) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    for s in &program.body {
        let Statement::ImportDeclaration(d) = s else {
            continue;
        };
        if d.source.value.as_str() != Some("@krate/runtime") {
            continue;
        }
        for spec in d.specifiers.iter().flatten() {
            if let ImportDeclarationSpecifier::ImportSpecifier(named) = spec
                && let Some(f) = FACTORIES
                    .iter()
                    .find(|f| **f == named.imported.name().as_str())
            {
                out.push((named.local.name.to_string(), *f));
            }
        }
    }
    out
}

fn imports_runtime(program: &Program<'_>) -> bool {
    program.body.iter().any(|s| {
        matches!(s, Statement::ImportDeclaration(d) if d.source.value.as_str() == Some("@krate/runtime"))
    })
}

/// A spread of `x.trigger(v)`, `x.panel(v)` or `x.close()` on a scope
/// handle: (attribute index, helper, handle name, argument text).
struct Part<'s> {
    index: usize,
    helper: &'static str,
    handle: &'s str,
    arg: Option<&'s str>,
}

/// Whether an argument can be repeated in the rewritten markup (it is
/// read, not run).
fn simple_arg(e: &Expression<'_>) -> bool {
    match e.without_parentheses() {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::Identifier(_) => true,
        Expression::TemplateLiteral(t) => t.expressions.is_empty(),
        Expression::StaticMemberExpression(m) => simple_arg(&m.object),
        Expression::TSAsExpression(a) => simple_arg(&a.expression),
        Expression::TSNonNullExpression(a) => simple_arg(&a.expression),
        Expression::TSSatisfiesExpression(a) => simple_arg(&a.expression),
        _ => false,
    }
}

/// Whether a binding holds a scope handle: it is initialized by a scope
/// factory, a context read (`Ctx.use()`, `useContext(Ctx)`, `use(Ctx)`).
pub(crate) fn is_handle(
    semantic: &Semantic<'_>,
    id: &IdentifierReference<'_>,
    factories: &[(String, &str)],
) -> bool {
    let scoping = semantic.scoping();
    let Some(sym) = id
        .reference_id
        .get()
        .and_then(|r| scoping.get_reference(r).symbol_id())
    else {
        return false;
    };
    let decl = scoping.symbol_declaration(sym);
    let oxc_ast::AstKind::VariableDeclarator(d) = semantic.nodes().kind(decl) else {
        return false;
    };
    let Some(Expression::CallExpression(call)) = d.init.as_ref().map(|e| e.without_parentheses())
    else {
        return false;
    };
    match call.callee.without_parentheses() {
        Expression::StaticMemberExpression(m) => {
            matches!(m.property.name.as_str(), "use" | "useContext")
        }
        Expression::Identifier(f) => {
            matches!(f.name.as_str(), "useContext" | "use")
                || factories.iter().any(|(l, _)| l == f.name.as_str())
        }
        _ => false,
    }
}

fn part_of<'s>(
    el: &JSXElement<'_>,
    text: &'s str,
    semantic: &Semantic<'_>,
    factories: &[(String, &str)],
) -> Option<Part<'s>> {
    for (index, attr) in el.opening_element.attributes.iter().enumerate() {
        let JSXAttributeItem::SpreadAttribute(s) = attr else {
            continue;
        };
        let Expression::CallExpression(call) = s.argument.without_parentheses() else {
            continue;
        };
        let Expression::StaticMemberExpression(m) = call.callee.without_parentheses() else {
            continue;
        };
        let helper = match m.property.name.as_str() {
            "trigger" => "trigger",
            "panel" => "panel",
            "close" => "close",
            "current" => "current",
            _ => continue,
        };
        let Expression::Identifier(handle) = m.object.without_parentheses() else {
            continue;
        };
        if !is_handle(semantic, handle, factories) {
            continue;
        }
        let arg = match call.arguments.first() {
            None => None,
            Some(a) => {
                let e = a.as_expression()?;
                if !simple_arg(e) {
                    return None;
                }
                Some(e.span().source_text(text))
            }
        };
        let handle = &text[handle.span.start as usize..handle.span.end as usize];
        return Some(Part {
            index,
            helper,
            handle,
            arg,
        });
    }
    None
}

/// One rewrite pass over the parts whose children hold no other part.
fn rewrite_parts(text: &str, st: SourceType) -> Option<String> {
    let alloc = Allocator::default();
    let program = parse(&alloc, text, st)?;
    if !imports_runtime(&program) {
        return None;
    }
    let factories = factory_imports(&program);
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&program)
        .semantic;
    let mut parts: Vec<(Span, String)> = Vec::new();
    for node in semantic.nodes().iter() {
        // `{scope.current()}` as a child: live text the stylesheet fills in.
        if let oxc_ast::AstKind::JSXExpressionContainer(c) = node.kind()
            && matches!(
                semantic.nodes().parent_kind(node.id()),
                oxc_ast::AstKind::JSXElement(_) | oxc_ast::AstKind::JSXFragment(_)
            )
            && let Some(Expression::CallExpression(call)) = c
                .expression
                .as_expression()
                .map(|e| e.without_parentheses())
            && call.arguments.is_empty()
            && let Expression::StaticMemberExpression(m) = call.callee.without_parentheses()
            && m.property.name == "current"
            && let Expression::Identifier(handle) = m.object.without_parentheses()
            && is_handle(&semantic, handle, &factories)
        {
            let h = handle.span.source_text(text);
            parts.push((
                c.span,
                keep_lines(
                    c.span.source_text(text),
                    format!("<span {{...{h}.$live()}}></span>"),
                ),
            ));
            continue;
        }
        let oxc_ast::AstKind::JSXElement(el) = node.kind() else {
            continue;
        };
        let Some(part) = part_of(el, text, &semantic, &factories) else {
            continue;
        };
        parts.push((
            el.span,
            keep_lines(el.span.source_text(text), markup(el, &part, text)),
        ));
    }
    if parts.is_empty() {
        return None;
    }
    // Only the innermost: a part inside another is rewritten first.
    let spans: Vec<Span> = parts.iter().map(|(s, _)| *s).collect();
    let edits: Vec<(Span, String)> = parts
        .into_iter()
        .filter(|(s, _)| {
            !spans
                .iter()
                .any(|o| o != s && s.start <= o.start && o.end <= s.end)
        })
        .collect();
    Some(apply_edits(text, Span::new(0, text.len() as u32), &edits))
}

fn is_event(name: &str) -> bool {
    name.len() > 2 && name.starts_with("on") && name.as_bytes()[2].is_ascii_uppercase()
}

/// The markup that replaces a part.
fn markup(el: &JSXElement<'_>, part: &Part<'_>, text: &str) -> String {
    let h = part.handle;
    let arg = part.arg.unwrap_or("undefined");
    let slot = el.opening_element.name.span().source_text(text) == "Slot";
    let is_label = !slot && matches!(part.helper, "trigger" | "close");
    let takes_class = !slot && part.helper != "panel";
    let mut rest = String::new();
    let mut class = "undefined".to_owned();
    for (i, attr) in el.opening_element.attributes.iter().enumerate() {
        if i == part.index {
            continue;
        }
        if let JSXAttributeItem::Attribute(a) = attr
            && let JSXAttributeName::Identifier(id) = &a.name
        {
            let name = id.name.as_str();
            if is_label && (name == "type" || name == "href" || is_event(name)) {
                continue;
            }
            if takes_class && (name == "class" || name == "className") {
                class = match &a.value {
                    Some(JSXAttributeValue::StringLiteral(s)) => {
                        s.span.source_text(text).to_owned()
                    }
                    Some(JSXAttributeValue::ExpressionContainer(c)) => c
                        .expression
                        .as_expression()
                        .map_or("undefined".into(), |e| {
                            format!("({})", e.span().source_text(text))
                        }),
                    _ => "undefined".into(),
                };
                continue;
            }
        }
        rest.push(' ');
        rest.push_str(attr.span().source_text(text));
    }
    let kids = el.closing_element.as_ref().map_or("", |c| {
        &text[el.opening_element.span.end as usize..c.span.start as usize]
    });
    match part.helper {
        "trigger" if slot => format!(
            "<>{{{h}.$radio({arg}) && <input {{...{h}.$radio({arg})}} />}}<Slot{rest} {{...{h}.$label({arg}, true)}}>{kids}</Slot></>"
        ),
        "close" if slot => format!("<Slot{rest} {{...{h}.$close(true)}}>{kids}</Slot>"),
        "trigger" => format!(
            "<>{{{h}.$radio({arg}) && <input {{...{h}.$radio({arg})}} />}}<label {{...{h}.$label({arg})}}{rest} class={{{h}.$cls({arg}, {class})}}>{kids}</label>{{{h}.$alt({arg}) && <label {{...{h}.$alt({arg})}}{rest} class={{{h}.$altCls({arg}, {class})}}>{kids}</label>}}</>"
        ),
        "close" => format!(
            "<label {{...{h}.$close()}}{rest} class={{{h}.$closeCls({class})}}>{kids}</label>"
        ),
        // Live text: the element's content is the scope's current option,
        // from the stylesheet.
        "current" => {
            let tag = el.opening_element.name.span().source_text(text);
            format!("<{tag}{rest} {{...{h}.$live({class})}}></{tag}>")
        }
        _ => {
            let tag = el.opening_element.name.span().source_text(text);
            let inner = if el.closing_element.is_some() {
                format!("<{tag} {{...{h}.$panel({arg})}}{rest}>{kids}</{tag}>")
            } else {
                format!("<{tag} {{...{h}.$panel({arg})}}{rest} />")
            };
            // An option only a panel uses gets its input here.
            format!(
                "<>{{{h}.$own({arg}) && <input {{...{h}.$own({arg})}} />}}<div class={{{h}.$wrap({arg})}}>{inner}</div></>"
            )
        }
    }
}

/// The descriptor of a scope: its kind, class and the `as` preset's ARIA
/// surface, as a JavaScript object literal.
fn descriptor(key: &str, at: u32, factory: &str, call: &CallExpression<'_>) -> (String, String) {
    use krate_css::signals::{Kind, preset_role};
    let kind = match factory {
        "createCSSRange" => Kind::Range,
        "createCSSGroup" => Kind::Group,
        "createCSSFlags" => Kind::Flags,
        "createCSSToggle" => Kind::Toggle,
        _ => Kind::Choice,
    };
    let mut as_ = String::new();
    let mut label = "undefined".to_owned();
    let (mut name, mut disabled) = (String::new(), Vec::new());
    let (mut min, mut max, mut step) = ("0".to_owned(), "10".to_owned(), "1".to_owned());
    if let Some(Expression::ObjectExpression(o)) = call
        .arguments
        .get(1)
        .and_then(|a| a.as_expression())
        .map(|e| e.without_parentheses())
    {
        for p in &o.properties {
            if let ObjectPropertyKind::ObjectProperty(p) = p
                && let Some(key) = p.key.static_name()
            {
                match key.as_str().unwrap_or_default() {
                    "as" => {
                        if let Expression::StringLiteral(s) = p.value.without_parentheses() {
                            as_ = s.value.as_str().unwrap_or_default().to_owned();
                        }
                    }
                    "label" => label = "__LABEL__".into(),
                    "name" => {
                        if let Expression::StringLiteral(s) = p.value.without_parentheses() {
                            name = s.value.as_str().unwrap_or_default().to_owned();
                        }
                    }
                    "disabled" => {
                        if let Expression::ArrayExpression(a) = p.value.without_parentheses() {
                            disabled = a
                                .elements
                                .iter()
                                .filter_map(|e| match e.as_expression()?.without_parentheses() {
                                    Expression::StringLiteral(s) => {
                                        Some(s.value.as_str()?.to_owned())
                                    }
                                    Expression::NumericLiteral(n) => Some(n.value.to_string()),
                                    _ => None,
                                })
                                .collect();
                        }
                    }
                    k @ ("min" | "max" | "step") => {
                        let v = match p.value.without_parentheses() {
                            Expression::NumericLiteral(n) => n.value.to_string(),
                            _ => String::new(),
                        };
                        *match k {
                            "min" => &mut min,
                            "max" => &mut max,
                            _ => &mut step,
                        } = v;
                    }
                    _ => {}
                }
            }
        }
    }
    let initial = match call
        .arguments
        .first()
        .and_then(|a| a.as_expression())
        .map(|e| e.without_parentheses())
    {
        Some(Expression::StringLiteral(s)) => json!(s.value.as_str()),
        Some(Expression::NumericLiteral(n)) => json!(n.value.to_string()),
        Some(Expression::BooleanLiteral(b)) => json!(b.value.to_string()),
        _ => json!(""),
    };
    let role = preset_role(kind, &as_);
    let class = format!(
        "krc{}",
        &crate::app::content_hash(format!("{key}:{at}").as_bytes())[..8]
    );
    let kind_name = match kind {
        Kind::Range => "range",
        Kind::Group => "group",
        Kind::Flags => "flags",
        Kind::Toggle => "toggle",
        _ => "choice",
    };
    let options = if kind == Kind::Range {
        krate_css::signals::range_options(&min, &max, &step).unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut d = json!({
        "o": options,
        "k": kind_name,
        "c": class,
        "as": as_,
        "kz": role.name,
        "tr": role.trigger,
        "it": role.item,
        "pr": role.panel,
        "hp": role.haspopup,
        "se": role.sync_expanded,
        "m": role.modal,
        "nr": role.needs_runtime(),
        "i": initial,
    });
    if !name.is_empty() {
        d["n"] = json!(name);
    }
    if !disabled.is_empty() {
        d["d"] = json!(disabled);
    }
    (d.to_string(), label)
}

/// The props a scope root's call site sets for the initial state:
/// `defaultValue`, `value`, `defaultOpen`.
fn props_arg(f: &Function<'_>, text: &str) -> String {
    let Some(param) = f.params.items.first() else {
        return "undefined".into();
    };
    match &param.pattern {
        BindingPattern::BindingIdentifier(id) => id.name.to_string(),
        BindingPattern::ObjectPattern(o) => {
            let mut fields = Vec::new();
            for p in &o.properties {
                if let Some(key) = p.key.static_name()
                    && let Some(key) = key.as_str().map(str::to_owned)
                    && matches!(key.as_str(), "defaultValue" | "value" | "defaultOpen")
                {
                    let local = match &p.value {
                        BindingPattern::BindingIdentifier(id) => id.name.to_string(),
                        BindingPattern::AssignmentPattern(a) => match &a.left {
                            BindingPattern::BindingIdentifier(id) => id.name.to_string(),
                            _ => continue,
                        },
                        _ => continue,
                    };
                    fields.push(format!("{key}: {local}"));
                }
            }
            let _ = text;
            format!("{{{}}}", fields.join(", "))
        }
        _ => "undefined".into(),
    }
}

/// Wraps each scope factory call in `__krateCssScope` and the returned
/// markup of the component that makes it in the scope root.
fn rewrite_roots(key: &str, text: &str, st: SourceType) -> Option<String> {
    let alloc = Allocator::default();
    let program = parse(&alloc, text, st)?;
    let factories = factory_imports(&program);
    if factories.is_empty() {
        return None;
    }
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&program)
        .semantic;
    let mut edits: Vec<(Span, String)> = Vec::new();
    for node in semantic.nodes().iter() {
        let oxc_ast::AstKind::Function(f) = node.kind() else {
            continue;
        };
        let Some(body) = &f.body else { continue };
        for stmt in &body.statements {
            let Statement::VariableDeclaration(d) = stmt else {
                continue;
            };
            for decl in &d.declarations {
                let BindingPattern::BindingIdentifier(handle) = &decl.id else {
                    continue;
                };
                let Some(Expression::CallExpression(call)) =
                    decl.init.as_ref().map(|e| e.without_parentheses())
                else {
                    continue;
                };
                let Expression::Identifier(callee) = &call.callee else {
                    continue;
                };
                let Some((_, factory)) = factories.iter().find(|(l, _)| l == callee.name.as_str())
                else {
                    continue;
                };
                let (d, label) = descriptor(key, call.span.start, factory, call);
                let label = if label == "__LABEL__" {
                    label_expr(call, text)
                } else {
                    label
                };
                let props = props_arg(f, text);
                // useId is a declaration of its own (the form hooks take).
                let token = format!("{USE_ID}{}", call.span.start);
                edits.push((
                    Span::empty(stmt.span().start),
                    format!("const {token} = {USE_ID}(); "),
                ));
                edits.push((Span::empty(call.span.start), format!("{HELPER}(")));
                edits.push((
                    Span::empty(call.span.end),
                    format!(", {d}, {token}, {props}, {label})"),
                ));
                let h = handle.name.as_str();
                for s in &body.statements {
                    if let Statement::ReturnStatement(r) = s
                        && let Some(arg) = &r.argument
                        && matches!(
                            arg.without_parentheses(),
                            Expression::JSXElement(_) | Expression::JSXFragment(_)
                        )
                    {
                        let span = arg.without_parentheses().span();
                        edits.push((
                            Span::empty(span.start),
                            format!(
                                "<div {{...{h}.$root()}}>{{{h}.$sentinel() && <input {{...{h}.$sentinel()}} />}}"
                            ),
                        ));
                        edits.push((Span::empty(span.end), "</div>".into()));
                    }
                }
            }
        }
    }
    if edits.is_empty() {
        return None;
    }
    Some(apply_edits(text, Span::new(0, text.len() as u32), &edits))
}

fn label_expr(call: &CallExpression<'_>, text: &str) -> String {
    if let Some(Expression::ObjectExpression(o)) = call
        .arguments
        .get(1)
        .and_then(|a| a.as_expression())
        .map(|e| e.without_parentheses())
    {
        for p in &o.properties {
            if let ObjectPropertyKind::ObjectProperty(p) = p
                && p.key
                    .static_name()
                    .is_some_and(|k| k.as_str() == Some("label"))
                && simple_arg(&p.value)
            {
                return format!("({})", p.value.span().source_text(text));
            }
        }
    }
    "undefined".into()
}

/// The stylesheet of the scopes a page's render used, and whether one of
/// them needs the keyboard and ARIA enhancer.
pub fn stylesheet(uses: &[krate_ir::CssScopeUse]) -> (String, bool) {
    use krate_css::signals::{Kind, parts_scope};
    use std::rc::Rc;
    if uses.is_empty() {
        return (String::new(), false);
    }
    let scopes: Vec<Rc<krate_css::signals::Scope>> = uses
        .iter()
        .map(|u| {
            let kind = match u.kind.as_str() {
                "range" => Kind::Range,
                "group" => Kind::Group,
                "flags" => Kind::Flags,
                "toggle" => Kind::Toggle,
                _ => Kind::Choice,
            };
            let mut s = parts_scope(kind, &u.class, &u.as_, &u.label, &u.initial, &u.options);
            s.live_text = u.live;
            s.disabled = u.disabled.clone();
            Rc::new(s)
        })
        .collect();
    let aria = scopes.iter().any(|s| s.role.needs_runtime());
    (krate_css::signals::stylesheet(&scopes, &[]), aria)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABS: &str = r#"import { createScope, createCSSChoice } from '@krate/runtime';
const Ctx = createScope<string>();
export function Tabs(props: { defaultValue?: string; children?: any }) {
  const tab = createCSSChoice<string>('', { as: 'tabs' });
  return <Ctx.Provider value={tab}><div class="t">{props.children}</div></Ctx.Provider>;
}
export function Trigger(props: { value?: string; children?: any; class?: string }) {
  const tab = Ctx.use();
  return <button class={"tr" + (props.class ? " " + props.class : "")} type="button" onClick={() => 1} {...tab.trigger(props.value)}>{props.children}</button>;
}
export function Content(props: { value?: string; children?: any }) {
  const tab = Ctx.use();
  return <div class="c" {...tab.panel(props.value)}>{props.children}</div>;
}
"#;

    #[test]
    fn slotted_trigger_keeps_one_child_and_its_handlers() {
        let input = TABS
            .replace("<button ", "<Slot ")
            .replace("</button>", "</Slot>");
        let out = lower("tabs.tsx", "tabs.tsx", &input).expect("rewritten");
        assert!(out.contains("tab.$label(props.value, true)"), "{out}");
        assert!(out.contains("onClick={() => 1}"), "{out}");
        assert!(!out.contains("tab.$alt("), "{out}");
        assert_eq!(out.matches("<Slot ").count(), 1);
    }

    #[test]
    fn parts_and_roots_are_rewritten() {
        let out = lower("tabs.tsx", "tabs.tsx", TABS).expect("rewritten");
        assert!(out.contains("__krateCssScope as $krateCssScope"), "{out}");
        assert!(
            out.contains("$krateCssScope(createCSSChoice<string>('', { as: 'tabs' }), {"),
            "{out}"
        );
        assert!(out.contains("\"kz\":\"tabs\""), "{out}");
        assert!(out.contains("<div {...tab.$root()}>"), "{out}");
        assert!(
            out.contains(
                "<label {...tab.$label(props.value)} class={tab.$cls(props.value, (\"tr\""
            ),
            "{out}"
        );
        assert!(
            !out.contains("onClick") && !out.contains("type=\"button\""),
            "{out}"
        );
        assert!(
            out.contains(
                "<div class={tab.$wrap(props.value)}><div {...tab.$panel(props.value)} class=\"c\">"
            ),
            "{out}"
        );
        // A panel renders its option's radio when no trigger did.
        assert!(
            out.contains(
                "{tab.$own(props.value) && <input {...tab.$own(props.value)} />}<div class={tab.$wrap"
            ),
            "{out}"
        );
        assert!(
            !out.contains(".trigger(") && !out.contains(".panel("),
            "{out}"
        );
        // The result parses.
        let alloc = Allocator::default();
        assert!(parse(&alloc, &out, SourceType::tsx()).is_some(), "{out}");
    }

    #[test]
    fn nested_parts_and_other_spreads() {
        let src = r#"import { createScope } from '@krate/runtime';
const Ctx = createScope();
const other = { trigger: () => ({}) };
export function A(props) {
  const s = Ctx.use();
  return <div {...s.panel('a')}><button {...s.close()}>x</button><i {...other.trigger()} /></div>;
}"#;
        let out = lower("a.tsx", "a.tsx", src).expect("rewritten");
        assert!(
            out.contains("<label {...s.$close()} class={s.$closeCls(undefined)}>x</label>"),
            "{out}"
        );
        assert!(out.contains("{...other.trigger()}"), "{out}");
        let alloc = Allocator::default();
        assert!(parse(&alloc, &out, SourceType::tsx()).is_some(), "{out}");
    }

    #[test]
    fn a_range_in_spread_form() {
        let src = r#"import { createCSSRange } from '@krate/runtime';
export default function Level() {
  const level = createCSSRange(1, { min: 0, max: 3, step: 1 });
  return <section><p>Level {level.current()} of 3</p><b class="x" {...level.current()}>?</b>
    <button type="button" {...level.trigger(2)}>2</button></section>;
}
"#;
        let out = lower("level.tsx", "level.tsx", src).unwrap();
        assert!(
            out.contains(r#""o":["0","1","2","3"]"#) && out.contains(r#""k":"range""#),
            "{out}"
        );
        assert!(
            out.contains("Level <span {...level.$live()}></span> of 3"),
            "{out}"
        );
        assert!(out.contains(r#"<b {...level.$live("x")}></b>"#), "{out}");
        assert!(
            out.contains("{level.$radio(2) && <input {...level.$radio(2)} />}<label"),
            "{out}"
        );
        assert!(
            !out.contains(".current(") && !out.contains(".trigger("),
            "{out}"
        );
        let alloc = Allocator::default();
        assert!(parse(&alloc, &out, SourceType::tsx()).is_some(), "{out}");
        // The stylesheet fills the bar and shows the current option.
        let (css, _) = stylesheet(&[krate_ir::CssScopeUse {
            class: "krcr".into(),
            kind: "range".into(),
            initial: "1".into(),
            options: ["0", "1", "2", "3"].map(String::from).to_vec(),
            live: true,
            ..Default::default()
        }]);
        assert!(
            css.contains(".krcr:has(.krcr-r-2:checked) .krc-fill{width:66.7%}"),
            "{css}"
        );
        assert!(css.contains(".krc-live::after"), "{css}");
    }

    #[test]
    fn modules_without_scopes_are_left_alone() {
        assert!(lower("a.tsx", "a.tsx", "export const a = 1;").is_none());
        assert!(lower("a.tsx", "a.tsx", "import {x} from '@krate/runtime';\nconst o = {}; export const A = () => <b {...o.trigger()} />;").is_none());
    }
}
