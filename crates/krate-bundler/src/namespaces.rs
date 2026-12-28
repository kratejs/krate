//! `import * as K from '@krate/runtime'`: the members a module uses are read
//! as named imports (`K.createSignal` is `K_createSignal`), which is what
//! the compilers know the runtime's names by. The namespace itself stays
//! only for code that uses it as a value (`K[name]`, `use(K)`).

use std::collections::BTreeMap;

use oxc_ast::AstKind;
use oxc_ast::ast::{ImportDeclarationSpecifier, Statement};
use oxc_span::GetSpan;

/// The module with its uses of the runtime's namespace named; None when it
/// has none.
pub(crate) fn name_members(path: &str, source: &str) -> Option<String> {
    if !source.contains("* as ") || !source.contains("@krate/runtime") {
        return None;
    }
    krate_frontend::with_allocator(|alloc| {
        let st = crate::islands::source_type(path);
        let ret = oxc_parser::Parser::new(alloc, source, st).parse();
        if ret.diagnostics.has_errors() {
            return None;
        }
        let semantic = oxc_semantic::SemanticBuilder::new()
            .with_build_nodes(true)
            .build(&ret.program)
            .semantic;
        let nodes = semantic.nodes();
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        for stmt in &ret.program.body {
            let Statement::ImportDeclaration(d) = stmt else {
                continue;
            };
            if d.source.value.as_str() != Some("@krate/runtime") || d.import_kind.is_type() {
                continue;
            }
            let Some([ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns)]) =
                d.specifiers.as_ref().map(|s| s.as_slice())
            else {
                continue;
            };
            let Some(symbol) = ns.local.symbol_id.get() else {
                continue;
            };
            let mut names: BTreeMap<String, String> = BTreeMap::new();
            let mut whole = false;
            for reference in semantic.scoping().get_resolved_references(symbol) {
                if reference.is_type() {
                    continue;
                }
                let id = reference.node_id();
                let (span, member) = match nodes.parent_kind(id) {
                    AstKind::StaticMemberExpression(m)
                        if !m.optional && m.object.span() == nodes.kind(id).span() =>
                    {
                        (m.span, m.property.name.as_str())
                    }
                    AstKind::JSXMemberExpression(m) => (m.span, m.property.name.as_str()),
                    _ => {
                        whole = true;
                        continue;
                    }
                };
                let name = names
                    .entry(member.to_owned())
                    .or_insert_with(|| local_name(source, ns.local.name.as_str(), member));
                let (start, end) = (span.start as usize, span.end as usize);
                let lines = "\n".repeat(source[start..end].matches('\n').count());
                edits.push((start, end, format!("{name}{lines}")));
            }
            if names.is_empty() {
                continue;
            }
            let named: Vec<String> = names.iter().map(|(m, l)| format!("{m} as {l}")).collect();
            let mut import = format!("import {{ {} }} from \"@krate/runtime\";", named.join(", "));
            if whole {
                import.push_str(&format!(
                    " import * as {} from \"@krate/runtime\";",
                    ns.local.name
                ));
            }
            edits.push((d.span.start as usize, d.span.end as usize, import));
        }
        if edits.is_empty() {
            return None;
        }
        edits.sort_by_key(|e| e.0);
        let mut out = source.to_owned();
        for (start, end, text) in edits.into_iter().rev() {
            out.replace_range(start..end, &text);
        }
        Some(out)
    })
}

/// A name the module does not use, a component's by its first letter.
fn local_name(source: &str, namespace: &str, member: &str) -> String {
    let mut name = format!("{namespace}_{member}");
    if member.starts_with(|c: char| c.is_ascii_uppercase())
        && !name.starts_with(|c: char| c.is_ascii_uppercase())
    {
        name = format!("{}{}", name[..1].to_ascii_uppercase(), &name[1..]);
        if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
            name.insert(0, 'K');
        }
    }
    while source.contains(&name) {
        name.push('_');
    }
    name
}

#[cfg(test)]
mod tests {
    use super::name_members;

    #[test]
    fn members_become_named_imports() {
        let source = "import * as k from '@krate/runtime';\nconst [n] = k.createSignal(0);\nconst f = (k) => k.createSignal(1);\nlet t: k.Signal;\nexport default () => <k.Show when={n()}><i/></k.Show>;\n";
        assert_eq!(
            name_members("a.tsx", source).unwrap(),
            "import { Show as K_Show, createSignal as k_createSignal } from \"@krate/runtime\";\nconst [n] = k_createSignal(0);\nconst f = (k) => k.createSignal(1);\nlet t: k.Signal;\nexport default () => <K_Show when={n()}><i/></K_Show>;\n"
        );
    }

    #[test]
    fn a_namespace_used_as_a_value_stays() {
        let out = name_members(
            "a.ts",
            "import * as K from '@krate/runtime';\nexport const v = K.untrack(() => K['batch']);\n",
        );
        assert_eq!(
            out.unwrap(),
            "import { untrack as K_untrack } from \"@krate/runtime\"; import * as K from \"@krate/runtime\";\nexport const v = K_untrack(() => K['batch']);\n"
        );
        for same in [
            "import * as K from '@krate/runtime';\nexport const all = K;\n",
            "import * as K from './runtime';\nexport const v = K.x;\n",
        ] {
            assert_eq!(name_members("a.ts", same), None);
        }
    }
}
