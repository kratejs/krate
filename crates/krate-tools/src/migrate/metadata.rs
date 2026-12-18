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
                {
                    if static_metadata_object(obj) {
                        return Some(obj);
                    }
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
                    if let Some(obj) = body.and_then(|b| function_return_object(b)) {
                        if static_metadata_object(obj) {
                            return Some(obj);
                        }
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
