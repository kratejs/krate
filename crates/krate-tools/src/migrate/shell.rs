//! The root layout's `<html>`/`<body>` document shell (Go's shell.go) and
//! catch-all params (catchall.go).

use super::util::{go_re, quote_meta, re};

/// Whether src parses as a TSX module (Go's parser accepts TS and JSX in
/// every file).
pub(crate) fn parses(src: &str) -> bool {
    let alloc = oxc_allocator::Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, src, oxc_span::SourceType::tsx()).parse();
    !super::util::parse_failed(&ret)
}

/// Only edit JSX tags belonging to the root document. A string or comment
/// mentioning `<html>` is not part of the shell.
pub(crate) fn strip_document_shell(src: &str) -> Option<String> {
    use oxc_ast::{
        AstKind,
        ast::{
            Expression, JSXAttributeItem, JSXAttributeName, JSXAttributeValue, JSXChild,
            JSXElement, JSXElementName,
        },
    };
    if !src.contains("<html") {
        return None;
    }
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, src, oxc_span::SourceType::tsx()).parse();
    if super::util::parse_failed(&parsed) {
        return None;
    }
    let model = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    let named = |el: &JSXElement<'_>, name: &str| matches!(&el.opening_element.name, JSXElementName::Identifier(id) if id.name == name);
    let mut roots = model.nodes().iter().filter_map(|node| match node.kind() {
        AstKind::JSXElement(el) if named(el, "html") => Some(el),
        _ => None,
    });
    let root = roots.next()?;
    if roots.next().is_some() {
        return None;
    }
    let mut attrs = String::new();
    let mut collect = |el: &JSXElement<'_>, name: &str| {
        let start = el.opening_element.span;
        let offset = start.start as usize + 1 + name.len();
        let mut text = src[offset..start.end as usize - 1].to_owned();
        for item in el.opening_element.attributes.iter().rev() {
            if let JSXAttributeItem::Attribute(attr) = item
                && matches!(&attr.name, JSXAttributeName::Identifier(id) if id.name == "suppressHydrationWarning")
            {
                // Do not remove a dynamic expression with potential side effects.
                if attr.value.is_some()
                    && !matches!(&attr.value, Some(JSXAttributeValue::ExpressionContainer(c)) if matches!(c.expression.as_expression(), Some(Expression::BooleanLiteral(_))))
                {
                    return None;
                }
                text.replace_range(
                    attr.span.start as usize - offset..attr.span.end as usize - offset,
                    "",
                );
            }
        }
        if !text.trim().is_empty() {
            attrs.push_str(&format!("<{name} {} />", text.trim()));
        }
        Some(())
    };
    let mut edits = Vec::new();
    collect(root, "html")?;
    let mut body = false;
    for child in &root.children {
        let JSXChild::Element(el) = child else {
            continue;
        };
        if named(el, "body") {
            if body {
                return None;
            }
            body = true;
            collect(el, "body")?;
            edits.push((el.opening_element.span, String::new()));
            edits.push((el.closing_element.as_ref()?.span, String::new()));
        } else if named(el, "head") {
            if !el.opening_element.attributes.is_empty() {
                return None;
            }
            if let Some(close) = &el.closing_element {
                edits.push((el.opening_element.span, "<Head>".into()));
                edits.push((close.span, "</Head>".into()));
            } else {
                edits.push((el.span, String::new()));
            }
        }
    }
    let open = if attrs.is_empty() {
        "<>".to_owned()
    } else {
        format!("<><Head>{attrs}</Head>")
    };
    edits.push((root.opening_element.span, open));
    edits.push((root.closing_element.as_ref()?.span, "</>".into()));
    edits.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
    let mut out = src.to_owned();
    for (span, replacement) in edits {
        out.replace_range(span.start as usize..span.end as usize, &replacement);
    }
    parses(&out).then_some(out)
}

#[test]
fn document_shell_keeps_comments_literals_and_nested_content() {
    let src = r#"const sample = "<body>sample</body>";
export default function Layout({children}) {
    // CSS variables live on <html>
    return <html lang="en"><head /><body className={main} suppressHydrationWarning>{children}<Script async src="/count.js" /></body></html>;
}"#;
    let out = strip_document_shell(src).unwrap();
    assert!(out.contains(r#""<body>sample</body>""#));
    assert!(out.contains("// CSS variables live on <html>"));
    assert!(out.contains(r#"<Head><html lang="en" /><body className={main} /></Head>{children}<Script async src="/count.js" />"#), "{out}");
    let head = strip_document_shell(
        "const layout = <html><head><title>Hello</title></head><body>{page}</body></html>",
    )
    .unwrap();
    assert!(head.contains("<Head><title>Hello</title></Head>{page}"));
    assert!(strip_document_shell("const sample = '<html></html>';").is_none());
    let out = strip_document_shell(r#"const layout = <html title="a suppressHydrationWarning example"><body suppressHydrationWarning={false}>{page}</body></html>"#).unwrap();
    assert!(out.contains(r#"title="a suppressHydrationWarning example""#));
    assert!(!out.contains("{false}"));
    assert!(
        strip_document_shell(
            "const x = <html><body suppressHydrationWarning={run()}>{page}</body></html>"
        )
        .is_none()
    );
}

re!(CATCH_ALL_SEGMENT, r"\[\[?\.\.\.([A-Za-z_$][\w$]*)\]\]?");

/// Adapts reads of a catch-all param in a page or layout: Krate passes the
/// matched segments joined with "/", Next passes string[].
pub(crate) fn rewrite_catch_all_params(
    src: &str,
    target: &str,
) -> (String, Vec<String>, Vec<String>) {
    let mut src = src.to_string();
    let mut rewrites = Vec::new();
    let mut manual = Vec::new();
    for m in CATCH_ALL_SEGMENT.captures_iter(target) {
        let param = &m[1];
        let name = quote_meta(param);
        let join = go_re(&format!(r#"\b{name}\s*\.join\(\s*(?:"/"|'/'|`/`)\s*\)"#));
        if join.is_match(&src) {
            src = join.replace_all(&src, regex::NoExpand(param)).into_owned();
            rewrites.push(format!(
                "catch-all param {param} is already a \"/\"-joined string in Krate: dropped its .join(\"/\")"
            ));
        }
        let array_use = go_re(&format!(
            r"(?:\bparams\??\.|\)\??\.|[^.\w$]|^){name}\s*(?:\?\.)?(?:\.\s*(?:map|join|slice|at|length|includes|filter|forEach|indexOf|every|some|reduce|find|flatMap)\b|\[)"
        ));
        if array_use.is_match(&src) {
            manual.push(format!(
                "catch-all param {param} is used as an array, but Krate passes the matched segments joined with \"/\" (\"a/b\"), not string[]; read it as {param}.split(\"/\") (an empty optional catch-all is \"\")"
            ));
        }
    }
    (src, rewrites, manual)
}
