//! `showIf={test}` on an element: the element renders only while the test
//! is truthy, as Go's compiler lowers it (a `hidden` attribute would lose
//! to author CSS such as `.note { display: block }`). CSS signal panels
//! keep their own lowering (see `signals`), which runs first.

use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{GetSpan, SourceType, Span};

use crate::islands::apply_edits;

/// The module with each `showIf` element as a conditional, or None.
pub fn lower(path: &str, source: &str) -> Option<String> {
    if !source.contains("showIf") {
        return None;
    }
    let st = SourceType::from_path(path).ok()?;
    let mut text = source.to_owned();
    let mut changed = false;
    for _ in 0..64 {
        match pass(&text, st) {
            Some(next) => {
                text = next;
                changed = true;
            }
            None => break,
        }
    }
    changed.then_some(text)
}

/// Rewrites the `showIf` elements that hold no other.
fn pass(text: &str, st: SourceType) -> Option<String> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, text, st).parse();
    if ret.diagnostics.has_errors() {
        return None;
    }
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&ret.program)
        .semantic;
    let nodes = semantic.nodes();
    let mut found: Vec<(Span, String)> = Vec::new();
    for node in nodes.iter() {
        let AstKind::JSXElement(el) = node.kind() else {
            continue;
        };
        let Some((index, test)) =
            el.opening_element
                .attributes
                .iter()
                .enumerate()
                .find_map(|(i, a)| match a {
                    JSXAttributeItem::Attribute(a)
                        if a.name.as_identifier().is_some_and(|n| n.name == "showIf") =>
                    {
                        Some((i, a))
                    }
                    _ => None,
                })
        else {
            continue;
        };
        let cond = match &test.value {
            Some(JSXAttributeValue::ExpressionContainer(c)) => match c.expression.as_expression() {
                Some(e) => e.span().source_text(text).to_owned(),
                None => continue,
            },
            Some(JSXAttributeValue::StringLiteral(s)) => s.span.source_text(text).to_owned(),
            // `showIf` alone is true.
            None => "true".into(),
            _ => continue,
        };
        // The element without the attribute.
        let attr = el.opening_element.attributes[index].span();
        let element = format!(
            "{}{}",
            &text[el.span.start as usize..attr.start as usize],
            &text[attr.end as usize..el.span.end as usize]
        );
        let child = matches!(
            nodes.parent_kind(node.id()),
            AstKind::JSXElement(_) | AstKind::JSXFragment(_)
        );
        let lowered = if child {
            format!("{{({cond}) ? {element} : null}}")
        } else {
            format!("(({cond}) ? {element} : null)")
        };
        found.push((el.span, lowered));
    }
    if found.is_empty() {
        return None;
    }
    let spans: Vec<Span> = found.iter().map(|(s, _)| *s).collect();
    let edits: Vec<(Span, String)> = found
        .into_iter()
        .filter(|(s, _)| {
            !spans
                .iter()
                .any(|o| o != s && s.start <= o.start && o.end <= s.end)
        })
        .collect();
    Some(apply_edits(text, Span::new(0, text.len() as u32), &edits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_if_becomes_a_conditional() {
        let src = "export const A = (p) => <main><p id=\"m\" showIf={p.n > 0}>x<b showIf={p.b}>y</b></p></main>;\nexport const B = (p) => <i showIf={p.ok}/>;";
        let out = lower("a.tsx", src).unwrap();
        assert_eq!(
            out,
            "export const A = (p) => <main>{(p.n > 0) ? <p id=\"m\" >x{(p.b) ? <b >y</b> : null}</p> : null}</main>;\nexport const B = (p) => ((p.ok) ? <i /> : null);"
        );
        assert!(lower("a.tsx", "export const C = () => <i/>;").is_none());
    }
}
