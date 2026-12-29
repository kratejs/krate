//! Expose closed, single-use component maps to normal JSX island extraction.
use super::{FileKind, Report, ast};
use oxc_ast::{AstKind, ast::*};
use oxc_span::GetSpan;

pub(super) fn adjust(report: &mut Report) {
    for file in &mut report.files {
        if !matches!(
            file.kind,
            FileKind::Page | FileKind::Layout | FileKind::Module
        ) || !file.target.ends_with("x")
        {
            continue;
        }
        let src = file.text();
        if let Some(output) = expand(&src, &file.target) {
            file.set_text(output);
            file.rewrites
                .push("resolved a local component registry to explicit JSX branches".into());
        }
    }
}

fn expand(src: &str, path: &str) -> Option<String> {
    if !src.contains('[') || !src.contains("const") || !src.contains('<') {
        return None;
    }
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, src, ast::source_type_for(path)).parse();
    if parsed.diagnostics.has_errors() {
        return None;
    }
    let semantic = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    let scope = semantic.scoping();
    let symbol = |id: &IdentifierReference<'_>| {
        id.reference_id
            .get()
            .and_then(|r| scope.get_reference(r).symbol_id())
    };
    let mut imports = std::collections::BTreeSet::new();
    for stmt in &parsed.program.body {
        if let Statement::ImportDeclaration(d) = stmt
            && d.import_kind.is_value()
        {
            for spec in d.specifiers.iter().flatten() {
                if let Some(id) = spec.local().symbol_id.get() {
                    imports.insert(id);
                }
            }
        }
    }
    for stmt in &parsed.program.body {
        let Statement::VariableDeclaration(v) = stmt else {
            continue;
        };
        let [decl] = v.declarations.as_slice() else {
            continue;
        };
        let Some(Expression::ObjectExpression(obj)) = &decl.init else {
            continue;
        };
        if v.kind != VariableDeclarationKind::Const
            || obj.properties.is_empty()
            || obj.properties.len() > 8
        {
            continue;
        }
        let Some(owner) = decl
            .id
            .get_binding_identifier()
            .and_then(|id| id.symbol_id.get())
        else {
            continue;
        };
        let mut refs = scope.get_resolved_references(owner);
        let Some(r) = refs.next() else { continue };
        if refs.next().is_some() {
            continue;
        }
        let AstKind::ComputedMemberExpression(m) = semantic.nodes().parent_kind(r.node_id()) else {
            continue;
        };
        if m.optional || !matches!(&m.object,Expression::Identifier(i) if symbol(i)==Some(owner)) {
            continue;
        }
        let Some(parts) = obj
            .properties
            .iter()
            .map(|p| {
                let ObjectPropertyKind::ObjectProperty(prop) = p else {
                    return None;
                };
                let Expression::Identifier(value) = &prop.value else {
                    return None;
                };
                let key = prop.key.static_name()?.as_str()?.to_owned();
                if !matches!(
                    prop.key,
                    PropertyKey::StaticIdentifier(_) | PropertyKey::StaticStringLiteral(_)
                ) || key == "__proto__"
                    || !imports.contains(&symbol(value)?)
                    || !value.name.starts_with(|c: char| c.is_ascii_uppercase())
                {
                    return None;
                }
                Some((key, value.name.to_string(), symbol(value)?))
            })
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        if parts
            .iter()
            .map(|(key, _, _)| key)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != parts.len()
        {
            continue;
        }
        for node in semantic.nodes().iter() {
            let AstKind::VariableDeclaration(local) = node.kind() else {
                continue;
            };
            let [binding] = local.declarations.as_slice() else {
                continue;
            };
            if local.kind != VariableDeclarationKind::Const
                || binding.init.as_ref().map(GetSpan::span) != Some(m.span)
            {
                continue;
            }
            let tag = binding.id.get_binding_identifier()?;
            let id = tag.symbol_id.get()?;
            let mut tags = semantic.nodes().iter_enumerated().filter_map(|(idx, n)| {
                let AstKind::JSXElement(el) = n.kind() else {
                    return None;
                };
                let JSXElementName::IdentifierReference(name) = &el.opening_element.name else {
                    return None;
                };
                (symbol(name) == Some(id)).then_some((idx, el))
            });
            let (idx, el) = tags.next()?;
            if tags.next().is_some()
                || el.span.size() > 16384
                || el.span.start < local.span.end
                || v.span.end > local.span.start
            {
                return None;
            }
            let open = el.opening_element.name.span();
            let close = el.closing_element.as_ref().map(|c| c.name.span());
            if !scope.get_resolved_references(id).all(|r| {
                let span = semantic.nodes().kind(r.node_id()).span();
                span == open || Some(span) == close
            }) {
                return None;
            }
            let mut branches = String::new();
            for (key, name, import) in parts {
                if scope.find_binding(
                    semantic.nodes().get_node(idx).scope_id(),
                    name.as_str().into(),
                ) != Some(import)
                {
                    return None;
                }
                let mut jsx = el.span.source_text(src).to_string();
                for span in close.into_iter().chain([open]) {
                    jsx.replace_range(
                        (span.start - el.span.start) as usize..(span.end - el.span.start) as usize,
                        &name,
                    );
                }
                branches.push_str(&format!(
                    "{} === {} ? ({jsx}) : ",
                    tag.name,
                    serde_json::to_string(&key).ok()?
                ));
            }
            branches.push_str("(() => { throw new Error('Unknown component registry key') })()");
            let nested = matches!(
                semantic.nodes().parent_kind(idx),
                AstKind::JSXElement(_) | AstKind::JSXFragment(_)
            );
            let mut out = src.to_owned();
            out.replace_range(
                el.span.start as usize..el.span.end as usize,
                &if nested {
                    format!("{{{branches}}}")
                } else {
                    format!("({branches})")
                },
            );
            out.replace_range(
                m.span.start as usize..m.span.end as usize,
                &format!("({})", m.expression.span().source_text(src)),
            );
            out.replace_range(v.span.start as usize..v.span.end as usize, "");
            if out.len() > src.len() + 65536 {
                return None;
            }
            ast::collect_module_imports(&out, path)?;
            return Some(out);
        }
    }
    None
}

#[test]
fn migrate_local_component_choices_are_lazy_and_scope_safe() {
    let src = "import A from './a'; import B from './b'; const layouts={A, alt:B}; export function View(){const Layout=layouts[select()];return <main><Layout value={read()}>hi</Layout></main>}";
    let out = expand(src, "page.tsx").unwrap();
    assert_eq!(out.matches("select()").count(), 1);
    assert!(out.contains("<A value={read()}>hi</A>") && out.contains("<B value={read()}>hi</B>"));
    for bad in [
        src.replace("View()", "View(A)"),
        src.replace("return <main>", "log(Layout);return <main>"),
        src.replace("{A, alt:B}", "{A,...other}"),
    ] {
        assert!(expand(&bad, "page.tsx").is_none());
    }
}
