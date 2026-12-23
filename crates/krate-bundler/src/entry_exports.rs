//! Pages and layouts that only name their component: `export { default } from
//! '../screens/Home'`, `export { Home as default } from ...`, and an import
//! that is exported again. The build reads such a module as one that renders
//! the component, so whatever the component is (an island, an async server
//! component, a class), it is one there too.

use krate_frontend::resolve::fpath;
use oxc_ast::ast::{
    ExportDefaultDeclarationKind, ExportSpecifier, ImportDeclarationSpecifier, Statement,
};
use oxc_span::GetSpan;

use crate::tiers::TierAnalyzer;

/// The names of the generated import and component.
const IMPORTED: &str = "KrateEntryView";
const COMPONENT: &str = "KrateEntry";

/// The default export of an entry that another module declares.
struct Reexport {
    source: String,
    /// The name it has in `source`.
    imported: String,
    /// The text to replace, and what stays of it.
    span: (usize, usize),
    rest: String,
}

/// `source` with a component of its own in place of the default export it
/// takes from another module. None when it declares its default export.
pub(crate) fn own_component(path: &str, source: &str, tiers: &TierAnalyzer) -> Option<String> {
    // TSX is not read in a .ts file (the route scan says so).
    if !names_default(source) || matches!(fpath::ext(path), ".ts" | ".mts" | ".cts") {
        return None;
    }
    let found = krate_frontend::with_allocator(|alloc| {
        let st = crate::islands::source_type(path);
        let ret = oxc_parser::Parser::new(alloc, source, st).parse();
        if ret.diagnostics.has_errors() {
            return None;
        }
        find(&ret.program.body, source)
    })?;
    let target = tiers.resolve(path, &found.source)?;
    if !crate::tiers::is_script(&target) {
        return None;
    }
    let (module, name) = crate::islands::resolve_reexport(tiers, &target, &found.imported);
    let declared = tiers.read_module(&module).unwrap_or_default();
    let project = !krate_frontend::resolve::in_node_modules(&module);
    let is_async = if project && crate::islands::async_export(&module, &declared, &name) {
        "async "
    } else {
        ""
    };
    // The entry runs where the component does.
    let class = match crate::app::component_class(&module, &declared) {
        class @ ("server" | "runtime") if project => format!("/* @{class} */ "),
        _ => String::new(),
    };
    let import = match found.imported.as_str() {
        "default" => IMPORTED.to_owned(),
        name if oxc_syntax::identifier::is_identifier_name(name) => {
            format!("{{ {name} as {IMPORTED} }}")
        }
        name => format!("{{ {name:?} as {IMPORTED} }}"),
    };
    // On the lines it replaces, so the others keep their numbers.
    let (start, end) = found.span;
    let lines = "\n".repeat(source[start..end].matches('\n').count());
    Some(format!(
        "{class}{}{}import {import} from {:?}; export default {is_async}function {COMPONENT}(props) {{ return <{IMPORTED} {{...props}} />; }}{lines}{}",
        &source[..start],
        found.rest,
        found.source,
        &source[end..]
    ))
}

/// Where a `.ts` page names a component of another module as its own, if it
/// does: [`own_component`] cannot write TSX there.
pub fn borrowed_component(source: &str) -> Option<usize> {
    if !names_default(source) {
        return None;
    }
    krate_frontend::with_allocator(|alloc| {
        let ret = oxc_parser::Parser::new(alloc, source, oxc_span::SourceType::ts()).parse();
        (!ret.diagnostics.has_errors())
            .then(|| find(&ret.program.body, source))?
            .map(|found| found.span.0)
    })
}

/// Whether the text may export as default something it does not declare.
fn names_default(source: &str) -> bool {
    source.contains("default") && (source.contains("import") || source.contains("from"))
}

fn find(body: &[Statement<'_>], source: &str) -> Option<Reexport> {
    // The module and exported name behind an imported binding.
    let import_of = |local: &str| {
        for s in body {
            let Statement::ImportDeclaration(d) = s else {
                continue;
            };
            for s in d.specifiers.iter().flatten() {
                if s.local().name != local || d.import_kind.is_type() {
                    continue;
                }
                let imported = match s {
                    ImportDeclarationSpecifier::ImportSpecifier(s) if !s.import_kind.is_type() => {
                        s.imported.name().to_string()
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => "default".to_owned(),
                    _ => return None,
                };
                return Some((d.source.value.as_str()?.to_owned(), imported));
            }
        }
        None
    };
    // `export { a, b as default }` without the default.
    let split = |specifiers: &[ExportSpecifier<'_>]| {
        let at = specifiers
            .iter()
            .position(|s| s.exported.name() == "default" && !s.export_kind.is_type())?;
        let others: Vec<&str> = specifiers
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != at)
            .map(|(_, s)| &source[s.span.start as usize..s.span.end as usize])
            .collect();
        let others = (!others.is_empty()).then(|| format!("export {{ {} }}", others.join(", ")));
        Some((specifiers[at].local.name().to_string(), others))
    };
    for stmt in body {
        let ((from, imported), rest) = match stmt {
            Statement::ExportDefaultDeclaration(d) => {
                let ExportDefaultDeclarationKind::Identifier(id) = &d.declaration else {
                    return None;
                };
                (import_of(id.name.as_str())?, String::new())
            }
            Statement::ExportNamedDeclaration(d) if !d.export_kind.is_type() => {
                let Some((local, others)) = split(&d.specifiers) else {
                    continue;
                };
                let rest = others.map(|o| format!("{o}; ")).unwrap_or_default();
                (import_of(&local)?, rest)
            }
            Statement::ExportFromDeclaration(d) if !d.export_kind.is_type() => {
                let Some((local, others)) = split(&d.specifiers) else {
                    continue;
                };
                let from = d.source.value.as_str()?;
                let rest = others.map(|o| format!("{o} from {from:?}; "));
                ((from.to_owned(), local), rest.unwrap_or_default())
            }
            _ => continue,
        };
        let span = stmt.span();
        return Some(Reexport {
            source: from,
            imported,
            span: (span.start as usize, span.end as usize),
            rest,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(files: &[(&str, &str)], entry: &str) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let file = dir.path().join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        let tiers = TierAnalyzer::new(Default::default(), vec![]);
        let path = dir.path().join("page.tsx").to_string_lossy().into_owned();
        own_component(&path, entry, &tiers)
    }

    const HOME: (&str, &str) = ("Home.tsx", "export default function Home() {}");

    #[test]
    fn the_component_of_another_module() {
        let out = read(
            &[HOME],
            "const a = 1;\nexport {\n  default,\n  meta,\n} from './Home';\nconst b = 2;\n",
        );
        assert_eq!(
            out.unwrap(),
            "const a = 1;\nexport { meta } from \"./Home\"; import KrateEntryView from \"./Home\"; export default function KrateEntry(props) { return <KrateEntryView {...props} />; }\n\n\n\nconst b = 2;\n"
        );
        let out = read(
            &[
                ("a.tsx", "async function A() {}\nexport { A };"),
                ("i.ts", "export * from './a';"),
            ],
            "export { A as default } from './i';",
        );
        assert!(
            out.as_deref().unwrap().starts_with(
                "import { A as KrateEntryView } from \"./i\"; export default async function"
            ),
            "{out:?}"
        );
        let imported = "import Home from './Home';\nexport default Home;";
        assert!(
            read(&[HOME], imported)
                .unwrap()
                .contains("<KrateEntryView {...props} />")
        );
        let named =
            "import { default as X } from './Home';\nexport { X as default, y };\nconst y = 1;";
        assert!(
            read(&[HOME], named)
                .unwrap()
                .contains("export { y }; import KrateEntryView")
        );
        let server = (
            "Home.tsx",
            "// @server\nexport default async function Home() {}",
        );
        assert!(
            read(&[server], imported)
                .unwrap()
                .starts_with("/* @server */ import Home")
        );
    }

    #[test]
    fn a_component_of_its_own_stays() {
        for own in [
            "import x from './Home';\nexport default function Page() { return x; }",
            "import x from './Home';\nconst Page = () => x;\nexport default Page;",
            "import type { default as T } from './Home';\nexport { x as y } from './Home';",
            "export { default as Home } from './Home';",
            "export { default } from './missing';",
        ] {
            assert_eq!(read(&[HOME], own), None, "{own}");
        }
    }
}
