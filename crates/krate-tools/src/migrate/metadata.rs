//! Metadata (Go's metadata.go, metadata_tags.go and pagemeta.go): the type
//! imports of "next" and the head tags of a static metadata export.

use oxc_ast::ast::{Declaration, Expression, ObjectExpression, Program, Statement};

use super::nextconfig::{plain_props, prop, string_value};
use super::types::{FileKind, Report};
use super::util::{jss, re};

re!(
    METADATA_DECL,
    r"(?m)^\s*export\s+(?:(?:const|let|var)\s+(?:metadata|generateMetadata)\b|(?:async\s+)?function\s+generateMetadata\b)"
);

/// The head tags of a page module's static metadata, and whether the module
/// declares metadata at all.
pub fn page_metadata_tags(src: &[u8]) -> (String, bool) {
    let text = String::from_utf8_lossy(src);
    if !METADATA_DECL.is_match(&text) {
        return (String::new(), false);
    }
    let alloc = oxc_allocator::Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, &text, oxc_span::SourceType::tsx()).parse();
    let obj = static_metadata(&ret.program).or_else(|| static_generate_metadata(&ret.program));
    let Some(obj) = obj else {
        return (String::new(), true);
    };
    let head = page_metadata_head(obj);
    let head = head.strip_prefix("<Head>").unwrap_or(&head);
    let head = head.strip_suffix("</Head>").unwrap_or(head);
    (head.to_string(), true)
}

/// The object literal of `export const metadata = {...}`.
fn static_metadata<'b, 'a>(prog: &'b Program<'a>) -> Option<&'b ObjectExpression<'a>> {
    for stmt in &prog.body {
        let Statement::ExportDeclaration(exp) = stmt else {
            continue;
        };
        let Declaration::VariableDeclaration(vs) = &exp.declaration else {
            continue;
        };
        for d in &vs.declarations {
            if d.id
                .get_identifier_name()
                .is_none_or(|n| n.as_str() != "metadata")
            {
                continue;
            }
            return match d.init.as_ref() {
                Some(Expression::ObjectExpression(o)) => Some(o),
                _ => None,
            };
        }
    }
    None
}

fn function_return_object<'b, 'a>(body: &'b [Statement<'a>]) -> Option<&'b ObjectExpression<'a>> {
    for stmt in body {
        if let Statement::ReturnStatement(r) = stmt {
            return match r.argument.as_ref() {
                Some(Expression::ObjectExpression(o)) => Some(o),
                _ => None,
            };
        }
    }
    None
}

/// A generateMetadata return object when every value is static.
fn static_generate_metadata<'b, 'a>(prog: &'b Program<'a>) -> Option<&'b ObjectExpression<'a>> {
    for stmt in &prog.body {
        let Statement::ExportDeclaration(exp) = stmt else {
            continue;
        };
        match &exp.declaration {
            Declaration::FunctionDeclaration(f) => {
                if f.id
                    .as_ref()
                    .is_none_or(|id| id.name.as_str() != "generateMetadata")
                {
                    continue;
                }
                if let Some(obj) = f
                    .body
                    .as_ref()
                    .and_then(|b| function_return_object(&b.statements))
                    && static_metadata_object(obj)
                {
                    return Some(obj);
                }
            }
            Declaration::VariableDeclaration(vs) => {
                for d in &vs.declarations {
                    if d.id
                        .get_identifier_name()
                        .is_none_or(|n| n.as_str() != "generateMetadata")
                    {
                        continue;
                    }
                    let body = match d.init.as_ref() {
                        Some(Expression::ArrowFunctionExpression(a)) => match &a.body {
                            oxc_ast::ast::ArrowFunctionBody::FunctionBody(b) => Some(&b.statements),
                            _ => None,
                        },
                        Some(Expression::FunctionExpression(f)) => {
                            f.body.as_ref().map(|b| &b.statements)
                        }
                        _ => None,
                    };
                    if let Some(obj) = body.and_then(|b| function_return_object(b))
                        && static_metadata_object(obj)
                    {
                        return Some(obj);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn static_metadata_object(obj: &ObjectExpression<'_>) -> bool {
    !super::nextconfig::has_spread_or_computed(obj)
        && plain_props(obj).all(|(_, v)| static_metadata_value(v))
}

fn static_metadata_value(e: &Expression<'_>) -> bool {
    match e {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_) => true,
        Expression::ArrayExpression(a) => a
            .elements
            .iter()
            .all(|el| el.as_expression().is_some_and(static_metadata_value)),
        Expression::ObjectExpression(o) => static_metadata_object(o),
        _ => false,
    }
}

/// Static page metadata as a `<Head>` element ("" when nothing is safe).
fn page_metadata_head(obj: &ObjectExpression<'_>) -> String {
    let mut tags = Vec::new();
    let title = metadata_title(obj);
    if !title.is_empty() {
        tags.push(format!("<title>{}</title>", jsx_text(&title)));
    }
    for (key, name) in [
        ("description", "description"),
        ("themeColor", "theme-color"),
        ("robots", "robots"),
    ] {
        if let Some(s) = prop(obj, key)
            .and_then(string_value)
            .filter(|s| !s.is_empty())
        {
            tags.push(meta_tag("name", name, &s));
        }
    }
    let kw = prop(obj, "keywords")
        .map(keywords_value)
        .unwrap_or_default();
    if !kw.is_empty() {
        tags.push(meta_tag("name", "keywords", &kw));
    }
    if let Some(s) = prop(obj, "alternates")
        .and_then(as_object)
        .and_then(|o| prop(o, "canonical"))
        .and_then(string_value)
        .filter(|s| !s.is_empty())
    {
        tags.push(format!(
            "<link rel=\"canonical\" href=\"{}\" />",
            jsx_text(&s)
        ));
    }
    let icon = prop(obj, "icons").map(icon_value).unwrap_or_default();
    if !icon.is_empty() {
        tags.push(format!(
            "<link rel=\"icon\" href=\"{}\" />",
            jsx_text(&icon)
        ));
    }
    if let Some(og) = prop(obj, "openGraph").and_then(as_object) {
        for (key, name) in [
            ("title", "og:title"),
            ("description", "og:description"),
            ("type", "og:type"),
            ("url", "og:url"),
            ("siteName", "og:site_name"),
        ] {
            if let Some(s) = prop(og, key)
                .and_then(string_value)
                .filter(|s| !s.is_empty())
            {
                tags.push(meta_tag("property", name, &s));
            }
        }
        if let Some(s) = prop(og, "locale")
            .and_then(string_value)
            .filter(|s| !s.is_empty())
        {
            tags.push(meta_tag("property", "og:locale", &s.replace('_', "-")));
        }
        let img = prop(og, "images").map(first_image_url).unwrap_or_default();
        if !img.is_empty() {
            tags.push(meta_tag("property", "og:image", &img));
        }
    }
    if let Some(tw) = prop(obj, "twitter").and_then(as_object) {
        for (key, name) in [
            ("card", "twitter:card"),
            ("site", "twitter:site"),
            ("creator", "twitter:creator"),
            ("title", "twitter:title"),
            ("description", "twitter:description"),
        ] {
            if let Some(s) = prop(tw, key)
                .and_then(string_value)
                .filter(|s| !s.is_empty())
            {
                tags.push(meta_tag("name", name, &s));
            }
        }
        let img = prop(tw, "images").map(first_image_url).unwrap_or_default();
        if !img.is_empty() {
            tags.push(meta_tag("name", "twitter:image", &img));
        }
    }
    if tags.is_empty() {
        return String::new();
    }
    format!("<Head>{}</Head>", tags.concat())
}

fn as_object<'b, 'a>(e: &'b Expression<'a>) -> Option<&'b ObjectExpression<'a>> {
    match e {
        Expression::ObjectExpression(o) => Some(o),
        _ => None,
    }
}

fn metadata_title(obj: &ObjectExpression<'_>) -> String {
    match prop(obj, "title") {
        Some(Expression::StringLiteral(s)) => jss(s.value),
        Some(Expression::ObjectExpression(t)) => {
            let s = prop(t, "default")
                .and_then(string_value)
                .unwrap_or_default();
            if s.is_empty() {
                prop(t, "absolute")
                    .and_then(string_value)
                    .unwrap_or_default()
            } else {
                s
            }
        }
        _ => String::new(),
    }
}

fn first_image_url(e: &Expression<'_>) -> String {
    match e {
        Expression::StringLiteral(s) => jss(s.value),
        Expression::ArrayExpression(a) => a
            .elements
            .first()
            .and_then(|el| el.as_expression())
            .map(first_image_url)
            .unwrap_or_default(),
        Expression::ObjectExpression(o) => {
            prop(o, "url").and_then(string_value).unwrap_or_default()
        }
        _ => String::new(),
    }
}

fn keywords_value(e: &Expression<'_>) -> String {
    match e {
        Expression::StringLiteral(s) => jss(s.value),
        Expression::ArrayExpression(a) => a
            .elements
            .iter()
            .filter_map(|el| el.as_expression().and_then(string_value))
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    }
}

fn icon_value(e: &Expression<'_>) -> String {
    match e {
        Expression::StringLiteral(s) => jss(s.value),
        Expression::ObjectExpression(o) => {
            for key in ["icon", "shortcut", "apple"] {
                let s = prop(o, key).map(first_image_url).unwrap_or_default();
                if !s.is_empty() {
                    return s;
                }
            }
            String::new()
        }
        _ => String::new(),
    }
}

fn meta_tag(attr: &str, name: &str, content: &str) -> String {
    format!(
        "<meta {attr}=\"{}\" content=\"{}\" />",
        jsx_text(name),
        jsx_text(content)
    )
}

/// Go's html.EscapeString plus braces, for JSX text and attributes.
fn jsx_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '\'' => out.push_str("&#39;"),
            '"' => out.push_str("&#34;"),
            '{' => out.push_str("&#123;"),
            '}' => out.push_str("&#125;"),
            c => out.push(c),
        }
    }
    out
}

re!(
    NEXT_METADATA_TYPE_IMPORT,
    r#"(?m)^([ \t]*import[ \t]+(?:type[ \t]+)?\{[^}]*\}[ \t]*from[ \t]+)(["'])next["']"#
);

fn metadata_type_name(n: &str) -> bool {
    matches!(
        n,
        "Metadata" | "ResolvingMetadata" | "MetadataRoute" | "ResolvingViewport" | "Viewport"
    )
}

/// Points the Metadata type imports of "next" at @krate/runtime/server.
pub(crate) fn rewrite_metadata_types(rep: &mut Report) {
    for f in rep.files.iter_mut() {
        if !f.kind.is(&[
            FileKind::Page,
            FileKind::Layout,
            FileKind::Asset,
            FileKind::Module,
            FileKind::MetadataRoute,
            FileKind::StaticRoute,
            FileKind::NotFound,
            FileKind::Forbidden,
            FileKind::Unauthorized,
            FileKind::Error,
        ]) {
            continue;
        }
        let src = f.text();
        if !src.contains("\"next\"") && !src.contains("'next'") {
            continue;
        }
        let mut changed = false;
        let out = NEXT_METADATA_TYPE_IMPORT
            .replace_all(&src, |c: &regex::Captures| {
                let stmt = &c[0];
                let (Some(open), Some(end)) = (stmt.find('{'), stmt.find('}')) else {
                    return stmt.to_string();
                };
                if end < open {
                    return stmt.to_string();
                }
                let mut specs = Vec::new();
                for spec in stmt[open + 1..end].split(',') {
                    let spec = spec.trim();
                    let spec = spec.strip_prefix("type ").unwrap_or(spec).trim();
                    let name = spec.find(" as ").map_or(spec, |i| spec[..i].trim());
                    if !name.is_empty() && !metadata_type_name(name) {
                        return stmt.to_string();
                    }
                    if !spec.is_empty() {
                        specs.push(spec);
                    }
                }
                changed = true;
                let lead = &c[1];
                let indent = &lead[..lead.len() - lead.trim_start_matches([' ', '\t']).len()];
                let q = &c[2];
                format!(
                    "{indent}import type {{ {} }} from {q}@krate/runtime/server{q}",
                    specs.join(", ")
                )
            })
            .into_owned();
        if changed {
            f.set_text(out);
            f.rewrites.push(
                "rewrote the Metadata type imports from \"next\" to @krate/runtime/server".into(),
            );
        }
    }
}

// ImageResponse accepts inline styles. Keep the whole attribute when any
// utility is unknown, conditional, or would overwrite an existing style.
fn image_style(classes: &str) -> Option<String> {
    let mut props = std::collections::BTreeMap::new();
    for token in classes.split_ascii_whitespace() {
        let (key, value) = match token {
            "flex" => ("display", "'flex'"),
            "flex-col" => ("flexDirection", "'column'"),
            "flex-row" => ("flexDirection", "'row'"),
            "flex-none" => {
                props.insert("flexGrow", "0".to_owned());
                ("flexShrink", "0")
            }
            "items-center" => ("alignItems", "'center'"),
            "justify-center" => ("justifyContent", "'center'"),
            "justify-between" => ("justifyContent", "'space-between'"),
            "h-full" => ("height", "'100%'"),
            "w-full" => ("width", "'100%'"),
            "bg-black" => ("backgroundColor", "'#000000'"),
            "bg-white" => ("backgroundColor", "'#ffffff'"),
            "text-black" => ("color", "'#000000'"),
            "text-white" => ("color", "'#ffffff'"),
            "border" => ("borderWidth", "1"),
            "border-neutral-700" => ("borderColor", "'#404040'"),
            "rounded-3xl" => ("borderRadius", "24"),
            "font-bold" => ("fontWeight", "700"),
            "text-6xl" => ("fontSize", "60"),
            _ => {
                let (prefix, dimension) = token.split_once('-')?;
                let key = match prefix {
                    "w" => "width",
                    "h" => "height",
                    "mt" => "marginTop",
                    "mb" => "marginBottom",
                    "p" => "padding",
                    "gap" => "gap",
                    _ => return None,
                };
                let number = if let Some(px) = dimension
                    .strip_prefix('[')
                    .and_then(|s| s.strip_suffix("px]"))
                {
                    px.parse::<u16>().ok()?
                } else {
                    dimension.parse::<u16>().ok()?.checked_mul(4)?
                };
                if props.insert(key, number.to_string()).is_some() {
                    return None;
                }
                continue;
            }
        };
        if props.insert(key, value.to_owned()).is_some() {
            return None;
        }
    }
    let body = props
        .into_iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!("style={{{{{body}}}}}"))
}

pub(super) fn image_response_styles(rep: &mut Report) {
    use oxc_ast::{
        AstKind,
        ast::{JSXAttributeItem, JSXAttributeName, JSXAttributeValue},
    };
    let mut manual = Vec::new();
    for file in &mut rep.files {
        if !matches!(
            file.kind,
            FileKind::Module | FileKind::MetadataRoute | FileKind::Api
        ) {
            continue;
        }
        let src = file.text();
        if !src.contains("@krate/runtime/og") || !src.contains("tw=") {
            continue;
        }
        let alloc = oxc_allocator::Allocator::default();
        let parsed =
            oxc_parser::Parser::new(&alloc, &src, super::ast::source_type_for(&file.target))
                .parse();
        if parsed.diagnostics.has_errors() {
            continue;
        }
        let semantic = oxc_semantic::SemanticBuilder::new()
            .with_build_nodes(true)
            .build(&parsed.program)
            .semantic;
        let mut edits = vec![];
        let mut unsupported = false;
        let mut constructors = Vec::new();
        for stmt in &parsed.program.body {
            if let Statement::ImportDeclaration(import) = stmt
                && import.source.value.as_str() == Some("@krate/runtime/og")
                && import.import_kind.is_value()
            {
                for spec in import.specifiers.iter().flatten() {
                    if let oxc_ast::ast::ImportDeclarationSpecifier::ImportSpecifier(i) = spec
                        && i.imported.name() == "ImageResponse"
                        && i.import_kind.is_value()
                        && let Some(symbol) = i.local.symbol_id.get()
                    {
                        constructors.push(symbol);
                    }
                }
            }
        }
        for (id, node) in semantic.nodes().iter_enumerated() {
            let AstKind::JSXOpeningElement(el) = node.kind() else {
                continue;
            };
            if !matches!(&el.name, oxc_ast::ast::JSXElementName::Identifier(_)) {
                continue;
            }
            let mut tw = None;
            let mut conflict = false;
            for item in &el.attributes {
                let JSXAttributeItem::Attribute(a) = item else {
                    conflict = true;
                    continue;
                };
                let JSXAttributeName::Identifier(n) = &a.name else {
                    continue;
                };
                match n.name.as_str() {
                    "tw" => tw = Some(a),
                    "style" => conflict = true,
                    _ => {}
                }
            }
            let Some(a) = tw else { continue };
            let in_image = semantic.nodes().ancestor_kinds(id).any(|ancestor| {
                use oxc_span::GetSpan;
                let AstKind::NewExpression(call) = ancestor else {
                    return false;
                };
                let Expression::Identifier(name) = &call.callee else {
                    return false;
                };
                call.arguments
                    .first()
                    .is_some_and(|arg| arg.span().contains_inclusive(el.span))
                    && name
                        .reference_id
                        .get()
                        .and_then(|r| semantic.scoping().get_reference(r).symbol_id())
                        .is_some_and(|s| constructors.contains(&s))
            });
            if in_image {
                if !conflict
                    && let Some(JSXAttributeValue::StringLiteral(lit)) = &a.value
                    && let Some(style) = lit.value.as_str().and_then(image_style)
                {
                    edits.push((a.span, style));
                } else {
                    unsupported = true;
                }
            }
        }
        if !edits.is_empty() {
            let mut body = src.to_string();
            for (span, style) in edits.into_iter().rev() {
                body.replace_range(span.start as usize..span.end as usize, &style);
            }
            file.set_text(body);
            file.rewrites.push("converted ImageResponse tw utilities to inline styles with default spacing and colors".into());
        }
        if unsupported {
            manual.push(file.source.clone());
        }
    }
    for source in manual {
        rep.manual(
            &source,
            "ImageResponse does not support this tw attribute",
            "Replace the utilities with an inline style object and review the generated image.",
        );
    }
}

#[test]
fn image_styles_are_all_or_nothing() {
    assert_eq!(
        image_style("flex h-[160px] mt-12").unwrap(),
        "style={{display: 'flex', height: 160, marginTop: 48}}"
    );
    assert!(image_style("flex dark:bg-white").is_none());
    assert!(image_style("h-full h-32").is_none());
}

#[test]
fn migrate_styles_only_inside_imported_image_constructor() {
    use super::types::PlannedFile;
    let src = r#"import { ImageResponse as Image } from '@krate/runtime/og';
const header = <div tw="flex"/>;
function other(Image) { return new Image(<div tw="flex"/>) }
const image = new Image((<div tw="flex"/>), { other: <div tw="flex"/> });"#;
    let mut report = Report {
        files: vec![PlannedFile::new(FileKind::Module, "og.tsx", "og.tsx").with_content(src)],
        ..Default::default()
    };
    image_response_styles(&mut report);
    assert_eq!(
        report.files[0].text(),
        src.replace(
            r#"((<div tw="flex"/>)"#,
            "((<div style={{display: 'flex'}}/>)"
        )
    );
}
