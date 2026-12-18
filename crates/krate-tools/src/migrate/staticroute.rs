//! Route handler classification (Go's staticroute.go).

use oxc_ast::ast::{Declaration, Statement};

use super::is_intercepting_segment;
use super::util::{fp, re};

#[derive(Default, Debug, Clone, Copy)]
pub(crate) struct RouteHandlerInfo {
    pub has_get: bool,
    pub has_non_get: bool,
    pub force_static: bool,
    pub force_dynamic: bool,
    pub has_gsp: bool,
}

re!(
    ROUTE_HANDLER_DYNAMIC,
    r#"(?m)^\s*export\s+const\s+dynamic\s*(?::[^=]+)?=\s*["'](auto|force-dynamic|force-static|error)["']"#
);
re!(
    ROUTE_HANDLER_GSP,
    r"(?m)^\s*export\s+(?:async\s+)?(?:function\s*\*?|const|let|var)\s+generateStaticParams\b"
);

/// Whether a route.ts handler is GET-only, opts into force-static or
/// force-dynamic, and exports generateStaticParams.
pub(crate) fn classify_next_route_handler(src: &str) -> RouteHandlerInfo {
    let mut info = RouteHandlerInfo::default();
    if let Some(m) = ROUTE_HANDLER_DYNAMIC.captures(src) {
        match &m[1] {
            "force-static" => info.force_static = true,
            "force-dynamic" => info.force_dynamic = true,
            _ => {}
        }
    }
    info.has_gsp = ROUTE_HANDLER_GSP.is_match(src);
    let alloc = oxc_allocator::Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, src, oxc_span::SourceType::tsx()).parse();
    let mut record = |name: &str| match name {
        "GET" => info.has_get = true,
        "POST" | "PUT" | "PATCH" | "DELETE" => info.has_non_get = true,
        "generateStaticParams" => info.has_gsp = true,
        _ => {}
    };
    for stmt in &ret.program.body {
        match stmt {
            Statement::ExportDefaultDeclaration(_) => record("POST"),
            Statement::ExportDeclaration(exp) => match &exp.declaration {
                Declaration::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        record(id.name.as_str());
                    }
                }
                Declaration::VariableDeclaration(v) => {
                    for d in &v.declarations {
                        for id in d.id.get_binding_identifiers() {
                            record(id.name.as_str());
                        }
                    }
                }
                _ => {}
            },
            Statement::ExportNamedDeclaration(exp) => {
                for spec in &exp.specifiers {
                    record(&spec.exported.name().to_string());
                }
            }
            Statement::ExportFromDeclaration(exp) => {
                for spec in &exp.specifiers {
                    record(&spec.exported.name().to_string());
                }
            }
            _ => {}
        }
    }
    info
}

/// The public URL of a migrated src/pages/**/route.* target.
pub(crate) fn static_handler_route(target: &str) -> String {
    let rel = target.strip_prefix("src/pages/").unwrap_or(target);
    let rel = rel.strip_suffix(fp::ext(rel)).unwrap_or(rel);
    let mut parts: Vec<&str> = rel
        .split('/')
        .filter(|seg| {
            !(seg.is_empty()
                || seg.starts_with('@')
                || (seg.starts_with('(') && seg.ends_with(')') && !is_intercepting_segment(seg)))
        })
        .collect();
    if parts.last() == Some(&"route") {
        parts.pop();
    }
    if parts.is_empty() {
        "/".into()
    } else {
        format!("/{}", parts.join("/"))
    }
}
