//! Lower CSS signal components before the IR and client passes share their source.

use krate_css::signals::{self, Analyzer, Body, Kind, Scope, StyleMode};
use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::*};
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};

use crate::islands::{apply_edits, keep_lines};

fn controllers(scope: &Scope, token: &str) -> String {
    let mut html = String::new();
    for opt in &scope.options {
        let (kind, class, selected) = if scope.is_choice_like() {
            ("radio", scope.radio_class(opt), *opt == scope.initial)
        } else {
            (
                "checkbox",
                scope.checkbox_class(opt),
                scope.kind == Kind::Toggle && scope.initial == "true",
            )
        };
        let checked = if selected { " defaultChecked" } else { "" };
        let id = scope.control_id("", opt);
        // The author's name submits the option; the generated one only
        // groups the radios.
        let name = if scope.form_name.is_empty() {
            format!("{{{token}+{:?}}}", scope.control_name("", opt))
        } else {
            format!(
                "{{{}}} value={{{}}}",
                js_string(&scope.form_name),
                js_string(opt)
            )
        };
        let disabled = if scope.is_disabled(opt) {
            " disabled"
        } else {
            ""
        };
        html.push_str(&format!(r#"<input class="krc-h {class}" type="{kind}" name={name} id={{{token}+{id:?}}}{checked}{disabled}/>"#));
    }
    html
}

fn js_string(s: &str) -> String {
    serde_json::Value::from(s).to_string()
}

struct Markup<'s> {
    analysis: &'s Analyzer,
    source: &'s str,
    token: &'s str,
    edits: Vec<(Span, String)>,
}

impl Markup<'_> {
    fn element(&mut self, el: &JSXElement<'_>, stack: &str) {
        let panel = self.analysis.match_panel(el);
        // `{...stack.current()}`: the element's content is live text.
        for attr in &el.opening_element.attributes {
            if let JSXAttributeItem::SpreadAttribute(sp) = attr
                && self.analysis.is_stack_spread(&sp.argument)
                && self.analysis.match_text(&sp.argument).is_some()
                && let Some(close) = &el.closing_element
            {
                let class = el.opening_element.attributes.iter().find_map(|a| match a {
                    JSXAttributeItem::Attribute(a)
                        if a.name.as_identifier().is_some_and(|id| {
                            matches!(id.name.as_str(), "class" | "className")
                        }) =>
                    {
                        Some(a)
                    }
                    _ => None,
                });
                match class.and_then(|a| a.value.as_ref()) {
                    None => self.edits.push((sp.span, r#"class="krc-live""#.into())),
                    Some(JSXAttributeValue::StringLiteral(v)) => {
                        let v = v.value.as_str().unwrap_or_default();
                        self.edits.push((sp.span, String::new()));
                        self.edits.push((
                            class.unwrap().span,
                            format!("class={:?}", format!("{v} krc-live")),
                        ));
                    }
                    Some(JSXAttributeValue::ExpressionContainer(c)) => {
                        let e = c.span.source_text(self.source);
                        self.edits.push((sp.span, String::new()));
                        self.edits.push((
                            class.unwrap().span,
                            format!(
                                r#"class={{[{}, "krc-live"].join(" ")}}"#,
                                &e[1..e.len() - 1]
                            ),
                        ));
                    }
                    Some(_) => return,
                }
                let inner = Span::new(el.opening_element.span.end, close.span.start);
                self.edits.push((
                    inner,
                    keep_lines(inner.source_text(self.source), String::new()),
                ));
                return;
            }
        }
        let stack = if let Some(p) = &panel {
            for attr in &el.opening_element.attributes {
                match attr {
                    JSXAttributeItem::Attribute(a)
                        if a.name.as_identifier().is_some_and(|id| {
                            matches!(id.name.as_str(), "showIf" | "visibleIf")
                        }) =>
                    {
                        self.edits.push((a.span, String::new()));
                    }
                    JSXAttributeItem::SpreadAttribute(sp)
                        if self.analysis.is_stack_spread(&sp.argument) =>
                    {
                        self.edits.push((sp.span, String::new()));
                    }
                    _ => {}
                }
            }
            self.edits.push((
                Span::empty(el.span.start),
                format!("<div class={:?}>", p.cond.class),
            ));
            p.cond.stack_node()
        } else {
            stack
        };
        if let Some(t) = self.analysis.match_trigger(el)
            && let Some(close) = &el.closing_element
        {
            let scope = &t.scope;
            let body =
                &self.source[el.opening_element.span.end as usize..close.span.start as usize];
            let mut attrs = String::new();
            let mut classes = String::new();
            // A class written as an expression, kept beside the trigger's.
            let mut class_expr: Option<&str> = None;
            for attr in &el.opening_element.attributes {
                if let JSXAttributeItem::SpreadAttribute(sp) = attr
                    && self.analysis.is_stack_spread(&sp.argument)
                {
                    continue;
                }
                if let JSXAttributeItem::Attribute(a) = attr
                    && let Some(id) = a.name.as_identifier()
                {
                    match id.name.as_str() {
                        "onClick" | "type" => continue,
                        "class" | "className" => {
                            match &a.value {
                                Some(JSXAttributeValue::StringLiteral(s)) => {
                                    classes = krate_diag::escape::html(
                                        s.value.as_str().unwrap_or_default(),
                                    );
                                }
                                Some(JSXAttributeValue::ExpressionContainer(c)) => {
                                    if let Some(e) = c.expression.as_expression() {
                                        class_expr = Some(e.span().source_text(self.source));
                                    }
                                }
                                _ => {}
                            }
                            continue;
                        }
                        _ => {}
                    }
                }
                attrs.push(' ');
                attrs.push_str(attr.span().source_text(self.source));
            }
            let label = |opt: &str, class: String| {
                let target = scope.control_id("", opt);
                let token = self.token;
                let class = if classes.is_empty() {
                    class
                } else {
                    format!("{classes} {class}")
                };
                let class = match class_expr {
                    Some(e) => format!("class={{[({e}), {class:?}].filter(Boolean).join(\" \")}}"),
                    None => format!("class=\"{class}\""),
                };
                let disabled = if scope.is_disabled(opt) {
                    " aria-disabled=\"true\""
                } else {
                    ""
                };
                format!(
                    r#"<label{attrs} {class}{disabled} htmlFor={{{token}+{target:?}}}>{body}</label>"#
                )
            };
            let replacement = match t.stack_action.as_str() {
                dir @ ("inc" | "dec") => {
                    let mut nodes = format!(r#"<span class="{}-st-{dir}">"#, scope.class);
                    for i in 0..scope.options.len() {
                        let j = if dir == "inc" {
                            (i + 1).min(scope.options.len() - 1)
                        } else {
                            i.saturating_sub(1)
                        };
                        let opt = &scope.options[j];
                        nodes.push_str(&label(opt, scope.trigger_class(opt)));
                    }
                    nodes.push_str("</span>");
                    nodes
                }
                "pop" => {
                    let opt = scope.tree.get(stack).unwrap_or(&scope.root);
                    label(opt, scope.trigger_class(opt))
                }
                _ => {
                    let mut node = label(&t.option, scope.trigger_class(&t.option));
                    if scope.kind == Kind::Group && !t.option.is_empty() {
                        node.push_str(&label("", scope.trigger_alt_class(&t.option)));
                    }
                    node
                }
            };
            self.edits.push((
                el.span,
                keep_lines(el.span.source_text(self.source), replacement),
            ));
        } else {
            self.children(&el.children, stack);
        }
        if panel.is_some() {
            self.edits.push((Span::empty(el.span.end), "</div>".into()));
        }
    }

    fn children(&mut self, children: &[JSXChild<'_>], stack: &str) {
        for child in children {
            match child {
                JSXChild::Element(e) => self.element(e, stack),
                JSXChild::Fragment(f) => self.children(&f.children, stack),
                JSXChild::ExpressionContainer(c)
                    if c.expression
                        .as_expression()
                        .is_some_and(|e| self.analysis.match_text(e).is_some()) =>
                {
                    self.edits
                        .push((c.span, r#"<span class="krc-live"/>"#.into()));
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
pub fn lower(path: &str, source: &str) -> Option<(String, String)> {
    lower_mode(path, path, source, StyleMode::Modern).map(|(s, css, _)| (s, css))
}

const FACTORIES: &[&str] = &[
    "createCSSChoice",
    "createCSSToggle",
    "createCSSFlags",
    "createCSSRange",
    "createCSSGroup",
    "createCSSStack",
];

/// A function the CSS signal passes treat as a component: a function
/// declaration or expression with a name, an arrow or function bound to a
/// variable (through `memo`, `forwardRef` and parentheses), or the default
/// export (Go's annotator registers the same set).
struct Component<'a> {
    /// The name in messages: an anonymous default export is named after
    /// its file, as Go names it.
    name: String,
    /// The name krate-ir knows the component by ("" for an anonymous
    /// default export).
    key: String,
    span: Span,
    stmts: &'a [Statement<'a>],
    body: Body<'a, 'a>,
}

fn components<'a>(semantic: &Semantic<'a>, path: &str) -> Vec<Component<'a>> {
    let mut out = Vec::new();
    for node in semantic.nodes().iter() {
        let (span, own, stmts, body) = match node.kind() {
            AstKind::Function(f) => {
                let Some(b) = &f.body else { continue };
                (
                    f.span,
                    f.id.as_ref().map(|i| i.name.as_str()),
                    &b.statements[..],
                    Body::of_function(f, true),
                )
            }
            AstKind::ArrowFunctionExpression(a) => {
                // An expression body declares nothing.
                let ArrowFunctionBody::FunctionBody(b) = &a.body else {
                    continue;
                };
                (a.span, None, &b.statements[..], Body::of_arrow(a, true))
            }
            _ => continue,
        };
        // JSX names components with a capital (hooks and helpers never
        // render as one).
        let Some(key) = component_key(semantic, node.id(), span, own)
            .filter(|k| !k.starts_with(|c: char| c.is_ascii_lowercase()))
        else {
            continue;
        };
        let name = if key.is_empty() {
            default_export_name(semantic, path)
        } else {
            key.clone()
        };
        out.push(Component {
            name,
            key,
            span,
            stmts,
            body,
        });
    }
    out
}

/// The name a function is bound to, "" for an anonymous default export,
/// None when it is not a component.
fn component_key(
    semantic: &Semantic<'_>,
    id: oxc_syntax::node::NodeId,
    span: Span,
    own: Option<&str>,
) -> Option<String> {
    let nodes = semantic.nodes();
    let mut child = span;
    let mut cur = id;
    loop {
        let parent = nodes.parent_id(cur);
        if parent == cur {
            break;
        }
        match nodes.kind(parent) {
            AstKind::ParenthesizedExpression(_)
            | AstKind::TSAsExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::TSNonNullExpression(_)
            | AstKind::TSTypeAssertion(_) => {}
            AstKind::CallExpression(c) => {
                let wrapper = match c.callee.without_parentheses() {
                    Expression::Identifier(i) => i.name.as_str(),
                    Expression::StaticMemberExpression(m) => m.property.name.as_str(),
                    _ => "",
                };
                if !matches!(wrapper, "memo" | "forwardRef" | "__name")
                    || c.arguments.first().map(GetSpan::span) != Some(child)
                {
                    break;
                }
            }
            AstKind::VariableDeclarator(d) => {
                return match &d.id {
                    BindingPattern::BindingIdentifier(b)
                        if d.init.as_ref().map(GetSpan::span) == Some(child) =>
                    {
                        Some(b.name.to_string())
                    }
                    _ => None,
                };
            }
            AstKind::ExportDefaultDeclaration(_) => return Some(own.unwrap_or("").to_owned()),
            _ => break,
        }
        child = nodes.kind(parent).span();
        cur = parent;
    }
    own.filter(|_| child == span).map(str::to_owned)
}

/// Go's name for an anonymous default export: the file name in Pascal
/// case, made unique among the module's own names.
fn default_export_name(semantic: &Semantic<'_>, path: &str) -> String {
    let base = std::path::Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let mut name = String::new();
    let mut upper = true;
    for c in base.chars() {
        if c.is_alphanumeric() {
            let c = if upper {
                upper = false;
                c.to_uppercase().next().unwrap_or(c)
            } else {
                c
            };
            if c.is_ascii() {
                name.push(c);
            }
        } else {
            upper = true;
        }
    }
    if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
        name.insert_str(0, "Page");
    }
    while semantic
        .scoping()
        .get_root_binding(name.as_str().into())
        .is_some()
    {
        name.push_str("Default");
    }
    name
}

fn stmt_has_return(s: &Statement<'_>) -> bool {
    let any = |l: &[Statement<'_>]| l.iter().any(stmt_has_return);
    match s {
        Statement::ReturnStatement(_) => true,
        Statement::BlockStatement(b) => any(&b.body),
        Statement::IfStatement(i) => {
            stmt_has_return(&i.consequent) || i.alternate.as_ref().is_some_and(stmt_has_return)
        }
        Statement::ForStatement(f) => stmt_has_return(&f.body),
        Statement::ForInStatement(f) => stmt_has_return(&f.body),
        Statement::ForOfStatement(f) => stmt_has_return(&f.body),
        Statement::WhileStatement(w) => stmt_has_return(&w.body),
        Statement::DoWhileStatement(w) => stmt_has_return(&w.body),
        Statement::LabeledStatement(l) => stmt_has_return(&l.body),
        Statement::SwitchStatement(sw) => sw.cases.iter().any(|c| any(&c.consequent)),
        Statement::TryStatement(t) => {
            any(&t.block.body)
                || t.handler.as_ref().is_some_and(|h| any(&h.body.body))
                || t.finalizer.as_ref().is_some_and(|f| any(&f.body))
        }
        _ => false,
    }
}

/// Every return of a body, outside nested functions.
fn returns<'a>(stmts: &'a [Statement<'a>], out: &mut Vec<&'a ReturnStatement<'a>>) {
    for s in stmts {
        match s {
            Statement::ReturnStatement(r) => out.push(r),
            Statement::BlockStatement(b) => returns(&b.body, out),
            Statement::IfStatement(i) => {
                returns(std::slice::from_ref(&i.consequent), out);
                if let Some(a) = &i.alternate {
                    returns(std::slice::from_ref(a), out);
                }
            }
            Statement::ForStatement(f) => returns(std::slice::from_ref(&f.body), out),
            Statement::ForInStatement(f) => returns(std::slice::from_ref(&f.body), out),
            Statement::ForOfStatement(f) => returns(std::slice::from_ref(&f.body), out),
            Statement::WhileStatement(w) => returns(std::slice::from_ref(&w.body), out),
            Statement::DoWhileStatement(w) => returns(std::slice::from_ref(&w.body), out),
            Statement::LabeledStatement(l) => returns(std::slice::from_ref(&l.body), out),
            Statement::SwitchStatement(sw) => {
                for c in &sw.cases {
                    returns(&c.consequent, out);
                }
            }
            Statement::TryStatement(t) => {
                returns(&t.block.body, out);
                if let Some(h) = &t.handler {
                    returns(&h.body.body, out);
                }
                if let Some(f) = &t.finalizer {
                    returns(&f.body, out);
                }
            }
            _ => {}
        }
    }
}

/// What a component renders, as Go's `lowerRenderReturn` finds it.
enum Render<'a> {
    /// The first top-level return, with no return before it.
    Single(&'a ReturnStatement<'a>),
    /// Returns inside statements before the first top-level one (early
    /// returns): every return of the body renders, and `at` is the first
    /// statement holding one.
    Guarded {
        at: Span,
        main: Option<&'a ReturnStatement<'a>>,
    },
}

impl Render<'_> {
    /// Where Go reports the component's CSS errors.
    fn at(&self) -> Span {
        match self {
            Render::Single(r) => r.span,
            Render::Guarded { at, .. } => *at,
        }
    }
}

fn render<'a>(stmts: &'a [Statement<'a>]) -> Option<Render<'a>> {
    let mut guard = None;
    for s in stmts {
        if let Statement::ReturnStatement(r) = s {
            return Some(match guard {
                None => Render::Single(r),
                Some(at) => Render::Guarded { at, main: Some(r) },
            });
        }
        if guard.is_none() && stmt_has_return(s) {
            guard = Some(s.span());
        }
    }
    guard.map(|at| Render::Guarded { at, main: None })
}

/// A CSS signal error of a component, reported when the component renders
/// (Go reports them while it builds a rendered instance).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignalError {
    /// The component's name as krate-ir knows it ("" for an anonymous
    /// default export).
    pub component: String,
    pub diagnostic: krate_diag::Diagnostic,
}

fn line_col(source: &str, offset: u32) -> (i64, i64) {
    let before = &source[..(offset as usize).min(source.len())];
    let line = before.matches('\n').count() as i64 + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) as i64 + 1;
    (line, col)
}

/// The CSS signal errors of a module, which Go makes build errors: a
/// component whose `createCSS*` state is used where it cannot compile to
/// CSS (with each reason), and an event handler on a CSS trigger, which
/// would be dropped because the trigger becomes a `<label>`.
pub fn check(path: &str, source: &str) -> Vec<SignalError> {
    if !source.contains("@krate/runtime") {
        return Vec::new();
    }
    let has_factory = FACTORIES.iter().any(|f| source.contains(f));
    if !has_factory && !source.contains(".trigger(") && !source.contains(".close(") {
        return Vec::new();
    }
    let alloc = Allocator::default();
    let Ok(st) = SourceType::from_path(path) else {
        return Vec::new();
    };
    let parsed = Parser::new(&alloc, source, st).parse();
    if parsed.diagnostics.has_errors() {
        return Vec::new();
    }
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    let factories = crate::scope_parts::factory_imports(&parsed.program);
    let comps = components(&semantic, path);
    let mut out: Vec<SignalError> = Vec::new();
    let mut push = |component: &str, at: u32, message: String| {
        let (line, col) = line_col(source, at);
        let e = SignalError {
            component: component.to_owned(),
            diagnostic: krate_diag::Diagnostic::error(message).with_span(path, line, col),
        };
        if !out.contains(&e) {
            out.push(e);
        }
    };
    // A scope held as a handle (`const tab = createCSSChoice(..)`) takes
    // its options from the parts that use it (Go analyzes it with them;
    // here scope_parts lowers it), so only destructured scopes are
    // analyzed alone.
    let destructured = |stmts: &[Statement<'_>]| {
        stmts.iter().any(|s| {
            let Statement::VariableDeclaration(d) = s else {
                return false;
            };
            d.declarations.iter().any(|d| {
                !matches!(d.id, BindingPattern::BindingIdentifier(_))
                    && matches!(d.init.as_ref().map(|e| e.without_parentheses()),
                        Some(Expression::CallExpression(c)) if matches!(c.callee.without_parentheses(),
                            Expression::Identifier(f) if factories.iter().any(|(l, _)| l == f.name.as_str())))
            })
        })
    };
    let mut analyses = Vec::with_capacity(comps.len());
    for c in &comps {
        let a = (has_factory && !factories.is_empty() && destructured(c.stmts))
            .then(|| render(c.stmts))
            .flatten()
            .map(|r| {
                let a = signals::analyze(&c.name, c.body, &mut |_, _| 0);
                if a.have_any() && !a.ok() {
                    let at = r.at().start;
                    let (line, _) = line_col(source, at);
                    for reason in a.errors() {
                        push(
                            &c.key,
                            at,
                            format!(
                                "createCSS* in {}:{line}: {reason}. Replace it with createSignal to use client JS, or restructure so the state is only read in showIf panels and written by onClick triggers.",
                                c.name
                            ),
                        );
                    }
                }
                a
            });
        analyses.push(a);
    }
    // Handlers on triggers: a scope part's (`{...s.trigger(v)}`,
    // `{...s.close()}`) keeps none; a setter trigger keeps its onClick.
    for node in semantic.nodes().iter() {
        let AstKind::JSXElement(el) = node.kind() else {
            continue;
        };
        let JSXElementName::Identifier(tag) = &el.opening_element.name else {
            continue;
        };
        if !tag.name.starts_with(|c: char| c.is_ascii_lowercase()) {
            continue;
        }
        let Some(ci) = semantic.nodes().ancestor_ids(node.id()).find_map(|id| {
            let span = semantic.nodes().kind(id).span();
            comps.iter().position(|c| c.span == span)
        }) else {
            continue;
        };
        let part = el.opening_element.attributes.iter().any(|a| {
            let JSXAttributeItem::SpreadAttribute(sp) = a else {
                return false;
            };
            let Expression::CallExpression(call) = sp.argument.without_parentheses() else {
                return false;
            };
            let Expression::StaticMemberExpression(m) = call.callee.without_parentheses() else {
                return false;
            };
            matches!(m.property.name.as_str(), "trigger" | "close")
                && matches!(m.object.without_parentheses(), Expression::Identifier(h)
                    if crate::scope_parts::is_handle(&semantic, h, &factories))
        });
        let keep = if part {
            ""
        } else if analyses[ci]
            .as_ref()
            .is_some_and(|a| a.ok() && a.match_trigger(el).is_some())
        {
            "onClick"
        } else {
            continue;
        };
        let (line, _) = line_col(source, el.span.start);
        for attr in &el.opening_element.attributes {
            let JSXAttributeItem::Attribute(a) = attr else {
                continue;
            };
            let JSXAttributeName::Identifier(id) = &a.name else {
                continue;
            };
            let name = id.name.as_str();
            let b = name.as_bytes();
            if b.len() > 2 && name.starts_with("on") && b[2].is_ascii_uppercase() && name != keep {
                push(
                    &comps[ci].key,
                    a.span.start,
                    format!(
                        "{name} on a CSS trigger at line {line} would be dropped: a trigger compiles to a <label> that only reacts to a click. Remove the handler, move it to another element, or use createSignal for client JS"
                    ),
                );
            }
        }
    }
    out
}

/// [`lower`] for a compat mode: the source, the stylesheet in that mode,
/// and the CSS a page without JavaScript (and without `:has()`) reveals
/// its panels with (Go's NoJSFallbackCSS; empty in modern mode, whose
/// stylesheet carries it).
pub fn lower_mode(
    path: &str,
    key: &str,
    source: &str,
    mode: StyleMode,
) -> Option<(String, String, String)> {
    if !source.contains("createCSS") {
        return None;
    }
    let alloc = Allocator::default();
    let parsed = Parser::new(&alloc, source, SourceType::from_path(path).ok()?).parse();
    if parsed.diagnostics.has_errors() {
        return None;
    }
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    let constructors: Vec<_> = parsed
        .program
        .body
        .iter()
        .filter_map(|s| {
            let Statement::ImportDeclaration(import) = s else {
                return None;
            };
            (import.source.value.as_str() == Some("@krate/runtime")).then_some(import)
        })
        .flat_map(|import| import.specifiers.iter().flatten())
        .filter_map(|spec| {
            let ImportDeclarationSpecifier::ImportSpecifier(named) = spec else {
                return None;
            };
            let name = named.imported.name();
            if named.local.name != name || !FACTORIES.contains(&name.as_str()) {
                return None;
            }
            named.local.symbol_id.get()
        })
        .collect();
    if constructors.is_empty() {
        return None;
    }
    let ns = crate::app::content_hash(key.as_bytes());
    let mut token = format!("$scope{ns}");
    while source.contains(&token) {
        token.push('_');
    }
    let mut edits = Vec::new();
    let mut css = String::new();
    let mut nojs = String::new();
    let mut index = 0;
    for c in components(&semantic, path) {
        let Some(render) = render(c.stmts) else {
            continue;
        };
        // The JSX the component renders: an element or a fragment.
        let main = match &render {
            Render::Single(r) | Render::Guarded { main: Some(r), .. } => {
                r.argument.as_ref().map(Expression::without_parentheses)
            }
            Render::Guarded { main: None, .. } => None,
        };
        if matches!(render, Render::Single(_))
            && !matches!(
                main,
                Some(Expression::JSXElement(_) | Expression::JSXFragment(_))
            )
        {
            continue;
        }
        let a = signals::analyze_in(&ns, &c.name, c.body, &mut |_, _| {
            index += 1;
            index
        });
        if !a.ok() || !a.have_any() {
            continue;
        }
        let mut markup = Markup {
            analysis: &a,
            source,
            token: &token,
            edits: Vec::new(),
        };
        let classes = a
            .scopes()
            .iter()
            .map(|s| s.class.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let inputs = a
            .scopes()
            .iter()
            .map(|s| controllers(s, &token))
            .collect::<String>();
        let anchor = format!(r#"<div style={{{{display:"contents"}}}} class="{classes}">{inputs}"#);
        match main {
            Some(Expression::JSXElement(root)) => markup.element(root, ""),
            Some(Expression::JSXFragment(f)) => markup.children(&f.children, ""),
            _ => {}
        }
        match (&render, main) {
            (Render::Single(_), Some(Expression::JSXElement(root))) => {
                // The scope classes and controllers go on the root element
                // itself, as in Go, when it is an intrinsic element the
                // lowering leaves alone and has no class of its own;
                // otherwise on a wrapper.
                let open = &root.opening_element;
                let own_root = root.closing_element.is_some()
                    && matches!(&open.name, JSXElementName::Identifier(n)
                        if n.name.starts_with(|c: char| c.is_ascii_lowercase()))
                    && !open.attributes.iter().any(|a| match a {
                        JSXAttributeItem::SpreadAttribute(_) => true,
                        JSXAttributeItem::Attribute(a) => a
                            .name
                            .as_identifier()
                            .is_some_and(|id| matches!(id.name.as_str(), "class" | "className")),
                    })
                    && !markup
                        .edits
                        .iter()
                        .any(|(s, _)| s.start < open.span.end && s.end >= root.span.start);
                if own_root {
                    markup.edits.push((
                        Span::empty(open.name.span().end),
                        format!(r#" class="{classes}""#),
                    ));
                    // Before an edit of the first child, at the same offset.
                    markup.edits.insert(0, (Span::empty(open.span.end), inputs));
                } else {
                    // First: an edit replacing the root starts at the same offset.
                    markup
                        .edits
                        .insert(0, (Span::empty(root.span.start), anchor));
                    markup
                        .edits
                        .push((Span::empty(root.span.end), "</div>".into()));
                }
            }
            (Render::Single(_), Some(root)) => {
                markup
                    .edits
                    .insert(0, (Span::empty(root.span().start), anchor));
                markup
                    .edits
                    .push((Span::empty(root.span().end), "</div>".into()));
            }
            (Render::Single(_), None) => continue,
            (Render::Guarded { .. }, _) => {
                // Go renders the early returns as one conditional inside
                // the anchor: every return gets it.
                let mut all = Vec::new();
                returns(c.stmts, &mut all);
                for r in all {
                    match r.argument.as_ref().map(Expression::without_parentheses) {
                        Some(e @ (Expression::JSXElement(_) | Expression::JSXFragment(_))) => {
                            markup
                                .edits
                                .insert(0, (Span::empty(e.span().start), anchor.clone()));
                            markup
                                .edits
                                .push((Span::empty(e.span().end), "</div>".into()));
                        }
                        Some(e) => {
                            let e = e.span();
                            markup
                                .edits
                                .push((e, format!("{anchor}{{{}}}</div>", e.source_text(source))));
                        }
                        None => markup.edits.push((
                            Span::new(r.span.start, r.span.end),
                            format!("return {anchor}</div>;"),
                        )),
                    }
                }
            }
        }
        let mut declarations = Vec::new();
        for stmt in c.stmts {
            if let Statement::VariableDeclaration(d) = stmt
                && let [decl] = d.declarations.as_slice()
                && let Some(Expression::CallExpression(call)) = &decl.init
                && let Expression::Identifier(id) = &call.callee
                && let Some(sym) = id
                    .reference_id
                    .get()
                    .and_then(|r| semantic.scoping().get_reference(r).symbol_id())
                && constructors.contains(&sym)
            {
                declarations.push(d.span);
            }
        }
        if declarations.len() != a.scopes().len() {
            continue;
        }
        // Keep the original declarations if any use would survive lowering.
        if semantic.scoping().symbol_ids().any(|sym| {
            declarations
                .iter()
                .any(|d| d.contains_inclusive(semantic.scoping().symbol_span(sym)))
                && semantic.scoping().get_resolved_references(sym).any(|r| {
                    let span = semantic.nodes().kind(r.node_id()).span();
                    !markup.edits.iter().any(|(s, _)| s.contains_inclusive(span))
                })
        }) {
            continue;
        }
        edits.extend(
            declarations
                .into_iter()
                .map(|d| (d, keep_lines(d.source_text(source), String::new()))),
        );
        // The id hook runs before anything renders (no newline: lines stay
        // where they were for diagnostics).
        edits.push((
            Span::empty(render.at().start),
            format!("const {token} = {token}Id(); "),
        ));
        edits.extend(markup.edits);
        let conditions = a.conditions();
        css.push_str(&signals::stylesheet_mode(a.scopes(), &conditions, mode));
        match mode {
            StyleMode::Legacy => nojs.push_str(&signals::reveal_css(a.scopes(), &conditions)),
            StyleMode::Hybrid => nojs.push_str(&signals::no_has_fallback(a.scopes(), &conditions)),
            StyleMode::Modern => {}
        }
    }
    if edits.is_empty() {
        return None;
    }
    let body = apply_edits(source, Span::new(0, source.len() as u32), &edits);
    // Imports are hoisted: at the end, every line keeps its number for
    // diagnostics.
    Some((
        format!("{body}\nimport {{useId as {token}Id}} from 'react';\n"),
        css,
        nojs,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_takes_a_form_name_and_disabled_options() {
        let src = r#"import { createCSSChoice } from '@krate/runtime';
export function Plan() {
  const [plan, setPlan] = createCSSChoice('free', { options: ['free', 'pro'], name: 'plan', disabled: ['pro'] });
  return <div><button onClick={() => setPlan('free')}>f</button><button onClick={() => setPlan('pro')}>p</button><p showIf={plan() === 'pro'}>x</p></div>;
}"#;
        let (text, _) = lower("page.tsx", src).unwrap();
        assert!(text.contains(r#"name={"plan"} value={"free"}"#), "{text}");
        assert!(text.contains(r#"name={"plan"} value={"pro"}"#), "{text}");
        assert_eq!(text.matches(" disabled/>").count(), 1, "{text}");
        assert_eq!(
            text.matches(r#" aria-disabled="true""#).count(),
            1,
            "{text}"
        );
    }

    #[test]
    fn only_erase_consumed_runtime_signals() {
        let page = r#"import {createCSSToggle} from '@krate/runtime';
function Toggle(){const [on,set]=createCSSToggle(false);return <div><button onClick={()=>set(!on())}>toggle</button><p showIf={on()}>yes</p></div>}"#;
        let (text, css) = lower("page.tsx", page).unwrap();
        assert!(text.contains("<label") && text.contains("type=\"checkbox\""));
        assert!(!text.contains("showIf") && !text.contains("onClick"));
        // The root element carries the scope class and the controllers.
        assert!(
            text.contains(r#"<div class="krc"#) && !text.contains("display:\"contents\""),
            "{text}"
        );
        assert!(!text.contains(r#"class=" "#), "{text}");
        assert!(css.contains(":has("));
        assert!(lower("page.tsx", &page.replace("@krate/runtime", "custom")).is_none());
        assert!(
            lower(
                "page.tsx",
                &page.replace("Toggle()", "Toggle(createCSSToggle)")
            )
            .is_none()
        );
        let provider = r#"import { createCSSChoice } from '@krate/runtime';
function Root(){ const tab = createCSSChoice(''); return <Ctx.Provider value={tab}><div/></Ctx.Provider>; }"#;
        assert!(lower("page.tsx", provider).is_none());
    }
    #[test]
    fn a_trigger_keeps_a_class_written_as_an_expression() {
        // The Toggle component's button: its own class must survive
        // becoming the scope's label.
        let page = r#"import {createCSSToggle} from '@krate/runtime';
function Toggle(props){const [on,set]=createCSSToggle(false);return <button class={"krate-toggle" + (props.class ? " " + props.class : "")} data-size="md" onClick={()=>set(!on())}>{props.children}</button>}"#;
        let (text, _) = lower("page.tsx", page).unwrap();
        assert!(
            text.contains(r#"class={[("krate-toggle" + (props.class ? " " + props.class : "")), "#),
            "{text}"
        );
        assert!(text.contains(r#".filter(Boolean).join(" ")}"#), "{text}");
        let literal = page.replace(
            r#"class={"krate-toggle" + (props.class ? " " + props.class : "")}"#,
            r#"class="krate-toggle""#,
        );
        let (text, _) = lower("page.tsx", &literal).unwrap();
        assert!(text.contains(r#"class="krate-toggle krc"#), "{text}");
    }
    #[test]
    fn a_stack_in_spread_form() {
        let page = r#"import { createCSSStack } from '@krate/runtime';
function Menu() {
  const [stack, { pop }] = createCSSStack(['home']);
  return (
    <nav>
      <p>At {stack.current()}</p>
      <b class="n" {...stack.current()}>?</b>
      <button type="button" {...stack.trigger('a')}>A</button>
      <div {...stack.panel('a')}>
        <button {...stack.trigger('b')}>B</button>
        <button onClick={() => pop()}>Back</button>
      </div>
      <div {...stack.panel('b')}>
        <button onClick={() => pop()}>Back</button>
        <button {...stack.close()}>Home</button>
      </div>
    </nav>
  );
}"#;
        let (text, css) = lower("menu.tsx", page).expect("lowered");
        assert!(!text.contains("stack."), "{text}");
        assert!(
            text.contains(r#"<p>At <span class="krc-live"/></p>"#),
            "{text}"
        );
        assert!(text.contains(r#"<b class="n krc-live" ></b>"#), "{text}");
        for node in ["home", "a", "b"] {
            assert!(
                text.contains(&format!(r#"-r-{node}" type="radio""#)),
                "{text}"
            );
        }
        // pop() in panel b returns to a, its parent; close() to the root.
        let back_in_b = text.rfind("-t-a\"").unwrap();
        let home = text.rfind("-t-home\"").unwrap();
        assert!(
            back_in_b > text.find("-p-b\"").unwrap() && home > back_in_b,
            "{text}"
        );
        assert!(css.contains("-r-b:checked) ."), "{css}");
    }

    fn messages(path: &str, src: &str) -> Vec<(String, String, i64)> {
        check(path, src)
            .into_iter()
            .map(|e| (e.component, e.diagnostic.message, e.diagnostic.line))
            .collect()
    }

    // Go's enterCSSScope: a component whose state cannot compile fails
    // with each reason, named by component and return line.
    #[test]
    fn analysis_failures_are_errors_with_gos_text() {
        let src = r#"import { createCSSToggle, createCSSFlags } from "@krate/runtime";

function Bad() {
  const [on, set] = createCSSToggle(false);
  const x = on();
  return <div><button onClick={() => set(!on())}>t</button><p showIf={on()}>{x}</p></div>;
}
const Arrow = () => {
  const [on, set] = createCSSToggle(false);
  const y = on();
  return <p showIf={on()}>{y}</p>;
};
export default () => {
  const [on] = createCSSToggle(false);
  return on() ? <b /> : <i />;
};
export function useHook() { const [on] = createCSSToggle(false); return on; }
export function Multi(props: { children?: any }) {
  const open = createCSSFlags<string>([], { as: 'accordion' });
  return <Ctx.Provider value={open}><div>{props.children}</div></Ctx.Provider>;
}
"#;
        let got = messages("src/pages/index.tsx", src);
        assert_eq!(got.len(), 3, "{got:#?}");
        assert_eq!(got[0].0, "Bad");
        assert_eq!(
            got[0].1,
            "createCSS* in Bad:6: the state is assigned to a variable; only showIf panels and onClick triggers are supported. Replace it with createSignal to use client JS, or restructure so the state is only read in showIf panels and written by onClick triggers."
        );
        assert_eq!(got[0].2, 6);
        assert_eq!(got[1].0, "Arrow");
        assert!(
            got[1].1.starts_with("createCSS* in Arrow:11: "),
            "{}",
            got[1].1
        );
        // An anonymous default export is named after its file, as in Go;
        // krate-ir knows it as "".
        assert_eq!(got[2].0, "");
        assert!(
            got[2]
                .1
                .starts_with("createCSS* in Index:15: component return value must be JSX."),
            "{}",
            got[2].1
        );
    }

    // Go's rejectDroppedHandlers: a trigger becomes a <label>, so other
    // handlers would be dropped; a scope part keeps none, not even onClick.
    #[test]
    fn handlers_on_triggers_are_errors() {
        let setter = r#"import { createCSSChoice } from "@krate/runtime";
export default function Page() {
  const [size, setSize] = createCSSChoice('s', ['s', 'm']);
  return (<main>
    <button onClick={() => setSize('m')} onMouseEnter={() => console.log(1)}>M</button>
    <p showIf={size() === 'm'}>m</p>
  </main>);
}"#;
        let got = messages("p.tsx", setter);
        assert_eq!(got.len(), 1, "{got:#?}");
        assert_eq!(
            got[0].1,
            "onMouseEnter on a CSS trigger at line 5 would be dropped: a trigger compiles to a <label> that only reacts to a click. Remove the handler, move it to another element, or use createSignal for client JS"
        );
        for extra in ["onMouseEnter", "onClick"] {
            let handle = format!(
                r#"import {{ createCSSChoice }} from "@krate/runtime";
export default function Page() {{
  const size = createCSSChoice('s', ['s', 'm']);
  return (<main>
    <button {{...size.trigger('m')}} {extra}={{() => console.log(1)}}>M</button>
    <p {{...size.panel('m')}}>m</p>
  </main>);
}}"#
            );
            let got = messages("p.tsx", &handle);
            assert_eq!(got.len(), 1, "{extra}: {got:#?}");
            assert!(got[0].1.starts_with(&format!(
                "{extra} on a CSS trigger at line 5 would be dropped"
            )));
        }
    }

    #[test]
    fn valid_components_have_no_errors() {
        let ok = r#"import { createCSSToggle } from "@krate/runtime";
function Good() {
  const [on, set] = createCSSToggle(false);
  return <div><button onClick={() => set(!on())}>t</button><p showIf={on()}>x</p></div>;
}"#;
        assert!(check("p.tsx", ok).is_empty());
        assert!(check("p.tsx", "export const A = () => <b onClick={() => 1} />;").is_empty());
    }

    // Go lowers arrow components, fragment roots and early returns too.
    #[test]
    fn arrows_fragments_and_early_returns_are_lowered() {
        let src = r#"import { createCSSToggle } from '@krate/runtime';
import { memo } from 'react';
const Good = () => {
  const [on, set] = createCSSToggle(false);
  return <div><button onClick={() => set(!on())}>t</button><p showIf={on()}>yes</p></div>;
};
function Frag() {
  const [on, set] = createCSSToggle(false);
  return <><button onClick={() => set(!on())}>f</button><p showIf={on()}>frag</p></>;
}
const Guard = memo(function Guard(props: { hide?: boolean }) {
  const [on, set] = createCSSToggle(false);
  if (props.hide) return null;
  return <section><button onClick={() => set(!on())}>g</button><p showIf={on()}>guard</p></section>;
});
export default function P() { return <main><Good /><Frag /><Guard /></main>; }"#;
        let (text, css) = lower("page.tsx", src).expect("lowered");
        assert!(!text.contains("createCSSToggle(false)"), "{text}");
        assert!(
            !text.contains("showIf") && !text.contains("onClick"),
            "{text}"
        );
        assert_eq!(text.matches("<label").count(), 3, "{text}");
        // The fragment and the guarded component render in an anchor; the
        // guard's null branch gets one too (Go wraps the whole conditional).
        assert_eq!(text.matches("display:\"contents\"").count(), 3, "{text}");
        assert!(
            text.contains("if (props.hide) return <div style="),
            "{text}"
        );
        assert_eq!(css.matches(":has(").count() > 0, true);
        // Every line keeps its number.
        assert_eq!(
            text.lines().position(|l| l.starts_with("export default")),
            src.lines().position(|l| l.starts_with("export default"))
        );
    }
}
