//! Lower CSS signal components before the IR and client passes share their source.

use krate_css::signals::{self, Analyzer, Body, Kind, Scope, StyleMode};
use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::*};
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{GetSpan, SourceType, Span};

use crate::islands::apply_edits;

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
        let name = scope.control_name("", opt);
        let id = scope.control_id("", opt);
        html.push_str(&format!(r#"<input class="krc-h {class}" type="{kind}" name={{{token}+{name:?}}} id={{{token}+{id:?}}}{checked}/>"#));
    }
    html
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
                self.edits.push((
                    Span::new(el.opening_element.span.end, close.span.start),
                    String::new(),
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
                            if let Some(JSXAttributeValue::StringLiteral(s)) = &a.value {
                                classes =
                                    krate_diag::escape::html(s.value.as_str().unwrap_or_default());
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
                format!(
                    r#"<label{attrs} class="{class}" htmlFor={{{token}+{target:?}}}>{body}</label>"#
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
            self.edits.push((el.span, replacement));
        } else {
            for child in &el.children {
                match child {
                    JSXChild::Element(e) => self.element(e, stack),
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
        if panel.is_some() {
            self.edits.push((Span::empty(el.span.end), "</div>".into()));
        }
    }
}

#[cfg(test)]
pub fn lower(path: &str, source: &str) -> Option<(String, String)> {
    lower_mode(path, source, StyleMode::Modern).map(|(s, css, _)| (s, css))
}

/// [`lower`] for a compat mode: the source, the stylesheet in that mode,
/// and the CSS a page without JavaScript (and without `:has()`) reveals
/// its panels with (Go's NoJSFallbackCSS; empty in modern mode, whose
/// stylesheet carries it).
pub fn lower_mode(path: &str, source: &str, mode: StyleMode) -> Option<(String, String, String)> {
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
            if named.local.name != name
                || !matches!(
                    name.as_str(),
                    "createCSSChoice"
                        | "createCSSToggle"
                        | "createCSSFlags"
                        | "createCSSRange"
                        | "createCSSGroup"
                        | "createCSSStack"
                )
            {
                return None;
            }
            named.local.symbol_id.get()
        })
        .collect();
    if constructors.is_empty() {
        return None;
    }
    let ns = crate::app::content_hash(path.as_bytes());
    let mut token = format!("$scope{ns}");
    while source.contains(&token) {
        token.push('_');
    }
    let mut edits = Vec::new();
    let mut css = String::new();
    let mut nojs = String::new();
    let mut index = 0;
    for node in semantic.nodes().iter() {
        let AstKind::Function(f) = node.kind() else {
            continue;
        };
        let (Some(name), Some(body)) = (&f.id, &f.body) else {
            continue;
        };
        let Some(Statement::ReturnStatement(ret)) = body.statements.last() else {
            continue;
        };
        let Some(Expression::JSXElement(root)) =
            ret.argument.as_ref().map(Expression::without_parentheses)
        else {
            continue;
        };
        let a = signals::analyze_in(
            &ns,
            name.name.as_str(),
            Body::of_function(f, true),
            &mut |_, _| {
                index += 1;
                index
            },
        );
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
        markup.element(root, "");
        // The scope classes and controllers go on the root element itself,
        // as in Go, when it is an intrinsic element the lowering leaves
        // alone and has no class of its own; otherwise on a wrapper.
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
            markup.edits.insert(
                0,
                (
                    Span::empty(root.span.start),
                    format!(r#"<div style={{{{display:"contents"}}}} class="{classes}">{inputs}"#),
                ),
            );
            markup
                .edits
                .push((Span::empty(root.span.end), "</div>".into()));
        }
        let mut declarations = Vec::new();
        for stmt in &body.statements {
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
        edits.extend(declarations.into_iter().map(|d| (d, String::new())));
        edits.push((
            Span::empty(ret.span.start),
            format!("const {token} = {token}Id();\n"),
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
    Some((
        format!("import {{useId as {token}Id}} from 'react';\n{body}"),
        css,
        nojs,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
