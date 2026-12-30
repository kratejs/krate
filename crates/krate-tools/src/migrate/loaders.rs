//! Lower Pages Router data exports when a page can consume their props directly.
use super::ast::{collect_module_imports, source_type_for};
use super::nextconfig::{plain_props, prop};
use oxc_ast::ast::{
    ArrowFunctionBody, Declaration, ExportDefaultDeclarationKind, Expression, Statement,
};
use oxc_span::GetSpan;

fn result_object<'b, 'a>(
    stmts: &'b [Statement<'a>],
    props: bool,
    missing: &mut bool,
) -> Option<&'b Expression<'a>> {
    let (Statement::ReturnStatement(last), prefix) = stmts.split_last()? else {
        return None;
    };
    for stmt in prefix {
        match stmt {
            Statement::VariableDeclaration(_) | Statement::ExpressionStatement(_) => (),
            Statement::IfStatement(check) if props && check.alternate.is_none() => {
                let Statement::BlockStatement(block) = &check.consequent else {
                    return None;
                };
                if block.body.iter().all(|stmt| {
                    matches!(
                        stmt,
                        Statement::VariableDeclaration(_) | Statement::ExpressionStatement(_)
                    )
                }) {
                    continue;
                }
                let [Statement::ReturnStatement(ret)] = block.body.as_slice() else {
                    return None;
                };
                let Expression::ObjectExpression(obj) =
                    ret.argument.as_ref()?.without_parentheses()
                else {
                    return None;
                };
                if obj.properties.len() != 1
                    || !matches!(prop(obj,"notFound"),Some(Expression::BooleanLiteral(b)) if b.value)
                {
                    return None;
                }
                *missing = true;
            }
            _ => return None,
        }
    }
    last.argument.as_ref()
}

pub(super) fn adapt(src: &str, path: &str) -> Option<String> {
    if !src.contains("getStaticProps")
        || [
            "use client",
            "getServerSideProps",
            "getInitialProps",
            "redirect",
            "previewData",
            "draftMode",
            "generateStaticParams",
            "export const revalidate",
            "__kratePage",
        ]
        .iter()
        .any(|key| src.contains(key))
    {
        return None;
    }
    let typed = path.ends_with(".tsx") || path.ends_with(".ts");
    let alloc = oxc_allocator::Allocator::default();
    let program = oxc_parser::Parser::new(&alloc, src, source_type_for(path)).parse();
    if program.diagnostics.has_errors() {
        return None;
    }
    let mut edits = Vec::new();
    let mut page = None;
    let mut props = None;
    let mut no_args = true;
    let mut paths = None;
    let mut missing = false;
    for stmt in &program.program.body {
        match stmt {
            Statement::ExportDefaultDeclaration(d) => {
                let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &d.declaration else {
                    return None;
                };
                if f.generator
                    || f.params.items.len() != 1
                    || f.params.rest.is_some()
                    || f.params.items[0].initializer.is_some()
                    || f.return_type.is_some()
                    || f.type_parameters.is_some()
                {
                    return None;
                }
                let id = f.id.as_ref()?;
                let param = f.params.items[0].span();
                let body = f.body.as_ref()?.span.start as usize;
                if !src[param.start as usize..param.end as usize].starts_with('{') {
                    return None;
                }
                page = Some((d.span.start as usize, id.span.start as usize, param, body));
            }
            Statement::ExportDeclaration(d) => {
                let name = match &d.declaration {
                    Declaration::VariableDeclaration(v) if v.declarations.len() == 1 => {
                        let oxc_ast::ast::BindingPattern::BindingIdentifier(id) =
                            &v.declarations[0].id
                        else {
                            return None;
                        };
                        id.name.as_str()
                    }
                    Declaration::FunctionDeclaration(f) => f.id.as_ref()?.name.as_str(),
                    _ => continue,
                };
                let part = &src[d.span.start as usize..d.span.end as usize];
                if !matches!(name, "getStaticProps" | "getStaticPaths") {
                    continue;
                }
                let is_props = name == "getStaticProps";
                let (params, mut local, result) = match &d.declaration {
                    Declaration::VariableDeclaration(v) => {
                        let init = v.declarations[0].init.as_ref()?;
                        let Expression::ArrowFunctionExpression(arrow) = init else {
                            return None;
                        };
                        (
                            &arrow.params,
                            format!("const {name} = {};", init.span().source_text(src)),
                            match &arrow.body {
                                ArrowFunctionBody::FunctionBody(b) => {
                                    result_object(&b.statements, is_props, &mut missing)?
                                }
                                other => other.as_expression()?,
                            },
                        )
                    }
                    Declaration::FunctionDeclaration(f) if !f.generator => (
                        &f.params,
                        part.strip_prefix("export")?.trim_start().to_string(),
                        result_object(&f.body.as_ref()?.statements, is_props, &mut missing)?,
                    ),
                    _ => return None,
                };
                let mut value = result.without_parentheses();
                if let Expression::CallExpression(call) = value
                    && call.callee.span().source_text(src) == "Promise.resolve"
                    && let [arg] = call.arguments.as_slice()
                {
                    value = arg.as_expression()?.without_parentheses();
                }
                let Expression::ObjectExpression(obj) = value else {
                    return None;
                };
                let keys = plain_props(obj)
                    .map(|(key, _)| key)
                    .collect::<std::collections::BTreeSet<_>>();
                if keys.len() != obj.properties.len() {
                    return None;
                }
                if is_props {
                    if !keys.contains("props")
                        || keys
                            .iter()
                            .any(|k| !matches!(k.as_str(), "props" | "revalidate"))
                    {
                        return None;
                    }
                    props = Some(obj);
                } else {
                    if keys.len() != 2 || !keys.contains("paths") || !keys.contains("fallback") {
                        return None;
                    }
                    paths = Some((obj, part));
                }
                if params.rest.is_some() {
                    return None;
                }
                if !params.items.is_empty() {
                    if name != "getStaticProps"
                        || params.items.len() != 1
                        || params.items[0].span.source_text(src) != "{ params }"
                        || !path.contains('[')
                    {
                        return None;
                    }
                    no_args = false;
                    if typed {
                        local = local.replacen(
                            "{ params }",
                            "{ params }: { params: Record<string, string | string[]> }",
                            1,
                        );
                    }
                }
                edits.push((d.span.start as usize, d.span.end as usize, local));
            }
            _ => {}
        }
    }
    let loader = props?;
    if path.contains('[') != paths.is_some() {
        return None;
    }
    let mut exports = String::new();
    if let Some(value) = prop(loader, "revalidate") {
        let Expression::NumericLiteral(number) = value else {
            return None;
        };
        let seconds = number.span.source_text(src).parse::<u32>().ok()?;
        exports.push_str(&format!("\nexport const revalidate = {seconds};\n"));
    }
    if let Some((paths, part)) = paths {
        let dynamic = match prop(paths, "fallback")? {
            Expression::BooleanLiteral(b) if !b.value => false,
            Expression::StringLiteral(s) if s.value == "blocking" => true,
            _ => return None,
        };
        let mapping = match prop(paths,"paths")? {
            Expression::ArrayExpression(a) if a.elements.is_empty() => "result.paths",
            Expression::ArrayExpression(a) if a.elements.iter().all(|v| matches!(v, oxc_ast::ast::ArrayExpressionElement::ObjectExpression(o) if prop(o,"params").is_some())) => "result.paths.map(entry => entry.params)",
            Expression::Identifier(_) if super::jsscan::code_only(part).contains("params:") => "result.paths.map(entry => entry.params)",
            _ => return None,
        };
        exports.push_str(&format!("\nexport const dynamicParams = {dynamic};\nexport async function generateStaticParams() {{\n  const result = await getStaticPaths();\n  return {mapping};\n}}\n"));
    }
    for i in collect_module_imports(src, path)? {
        if i.specifier == "next"
            && !i.is_export
            && !i.names.is_empty()
            && i.names
                .iter()
                .all(|n| matches!(n.as_str(), "GetStaticProps" | "GetStaticPaths"))
        {
            edits.push((i.span.0, i.span.1, String::new()));
        }
    }
    let (start, id, param, body) = page?;
    let binding = &src[param.start as usize..param.end as usize];
    let input = if no_args {
        ""
    } else if typed {
        "__kratePage: { params: Record<string, string | string[]> }"
    } else {
        "__kratePage"
    };
    let args = if no_args {
        ""
    } else {
        "{ params: await __kratePage.params }"
    };
    let mut setup = format!("\n  const __kratePageData = await getStaticProps({args});");
    if missing {
        exports
            .push_str("import { notFound as __kratePageMissing } from '@krate/runtime/server';\n");
        setup.push_str("\n  if (!__kratePageData.props && __kratePageData.notFound) return __kratePageMissing();");
    }
    setup.push_str(&format!("\n  const {binding} = __kratePageData.props;\n"));
    edits.push((start, id, "export default async function ".into()));
    edits.push((param.start as usize, param.end as usize, input.into()));
    edits.push((body + 1, body + 1, setup));
    edits.sort_by_key(|e| e.0);
    let mut out = src.to_owned();
    for (a, b, replacement) in edits.into_iter().rev() {
        out.replace_range(a..b, &replacement);
    }
    out.push_str(&exports);
    collect_module_imports(&out, path)?;
    Some(out)
}

#[test]
fn adapts_data_exports_without_evaluating_them() {
    let src = "export default function Page({ posts }: Props) { return <main>{posts.length}</main> }\nexport const getStaticProps: GetStaticProps<Props> = async () => {return {props: { posts: [] }, revalidate: 60}}";
    let body = adapt(src, "pages/blog.tsx").unwrap();
    assert!(
        body.contains("await getStaticProps()") && body.contains("export const revalidate = 60")
    );
    assert!(adapt(&src.replace("props:", "redirect:"), "pages/blog.tsx").is_none());
    assert!(
        adapt(
            &src.replace("revalidate: 60", "revalidate: ttl /* revalidate: 60 */"),
            "pages/blog.tsx"
        )
        .is_none()
    );
    assert!(
        adapt(
            &src.replace("props: { posts: [] }", "...other /* props: */"),
            "pages/blog.tsx"
        )
        .is_none()
    );
    let dynamic = format!(
        "{src}\nexport const getStaticPaths = async () => ({{paths: [{{params: {{id:'x'}}}}],fallback:false}})"
    );
    assert!(
        adapt(&dynamic, "pages/[id].tsx")
            .unwrap()
            .contains("generateStaticParams")
    );
}

#[test]
fn migrate_conditional_lookup_with_blocking_paths() {
    let source = r#"export default function Ticket({name}: Props) { return <div>{name}</div> }
export const getStaticProps = async ({ params }) => {
    let name;
    if (params) { const user = await lookup(params.id); name = user.name; }
    return {props: {name}, revalidate: 5};
};
export const getStaticPaths = async () => Promise.resolve({paths: [], fallback: 'blocking'});"#;
    let path = "pages/tickets/[id].tsx";
    let out = adapt(source, path).unwrap();
    assert!(out.contains("export const dynamicParams = true"));
    assert!(out.contains("const user = await lookup(params.id)"));
    assert!(adapt(&source.replace("name = user.name;", "return user;"), path).is_none());
}
