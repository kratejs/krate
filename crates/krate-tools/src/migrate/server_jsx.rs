//! Next sometimes uses a module-level "use server" on a component. Krate
//! gives such exports action URLs. Recover a component only when its shape
//! and its use in the route both establish that it is rendered as JSX.

use super::localmodules::{MODULE_EXTS, load_ts_aliases, relative_specifier};
use super::{FileKind, Report, fp, is_module_source};
use krate_frontend::graph::imports::ImportKind;
use oxc_ast::{AstKind, ast::*};
use oxc_span::{SourceType, Span};
use std::collections::{BTreeMap, HashMap, HashSet};

fn jsx(e: &Expression<'_>) -> bool {
    matches!(
        e.without_parentheses(),
        Expression::JSXElement(_) | Expression::JSXFragment(_)
    )
}

fn returns_jsx(body: &FunctionBody<'_>) -> bool {
    matches!(body.statements.last(), Some(Statement::ReturnStatement(r)) if r.argument.as_ref().is_some_and(jsx))
}

// Be conservative about actions. Require a single async component export,
// and never strip the directive from a mixed module.
fn component(src: &str) -> Option<(String, Span)> {
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, src, SourceType::tsx()).parse();
    if parsed.diagnostics.has_errors() {
        return None;
    }
    let [directive] = parsed.program.directives.as_slice() else {
        return None;
    };
    if directive.directive != "use server" {
        return None;
    }
    let mut name = None;
    for stmt in &parsed.program.body {
        let export = match stmt {
            Statement::ImportDeclaration(_)
            | Statement::EmptyStatement(_)
            | Statement::TSTypeAliasDeclaration(_)
            | Statement::TSInterfaceDeclaration(_) => continue,
            Statement::ExportDeclaration(d) => match &d.declaration {
                Declaration::FunctionDeclaration(f)
                    if f.r#async && !f.generator && returns_jsx(f.body.as_ref()?) =>
                {
                    f.id.as_ref()?.name.as_str()
                }
                Declaration::VariableDeclaration(v) if v.kind == VariableDeclarationKind::Const => {
                    let [decl] = v.declarations.as_slice() else {
                        return None;
                    };
                    let Expression::ArrowFunctionExpression(f) =
                        decl.init.as_ref()?.without_parentheses()
                    else {
                        return None;
                    };
                    if !f.r#async
                        || !match &f.body {
                            ArrowFunctionBody::FunctionBody(b) => returns_jsx(b),
                            other => jsx(other.as_expression()?),
                        }
                    {
                        return None;
                    }
                    decl.id.get_binding_identifier()?.name.as_str()
                }
                _ => return None,
            },
            Statement::ExportDefaultDeclaration(d) => {
                let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &d.declaration else {
                    return None;
                };
                if !f.r#async || f.generator || !returns_jsx(f.body.as_ref()?) {
                    return None;
                }
                "default"
            }
            _ => return None,
        };
        if name.is_some()
            || (export != "default" && !export.starts_with(|c: char| c.is_ascii_uppercase()))
        {
            return None;
        }
        name = Some(export.to_owned());
    }
    Some((name?, directive.span))
}

pub(super) fn adjust(rep: &mut Report) {
    let candidates: Vec<_> = rep
        .files
        .iter()
        .enumerate()
        .filter_map(|(i, f)| {
            if !f.kind.is(&[FileKind::Module, FileKind::Asset]) || !is_module_source(&f.target) {
                return None;
            }
            let src = std::str::from_utf8(&f.content).ok()?;
            if !src.contains("use server") {
                return None;
            }
            component(src).map(|(name, span)| (i, name, span))
        })
        .collect();
    if candidates.is_empty() {
        return;
    }
    let aliases = load_ts_aliases(&rep.root);
    let paths: HashMap<_, _> = rep
        .files
        .iter()
        .enumerate()
        .map(|(i, f)| (f.target.as_str(), i))
        .collect();
    let resolve = |file: &str, spec: &str| {
        let bases = if spec.starts_with('.') {
            vec![fp::join(&[&fp::dir(file), spec])]
        } else {
            aliases.candidates(spec).0
        };
        bases.into_iter().find_map(|p| {
            paths.get(p.as_str()).copied().or_else(|| {
                // Match LocalGraph::find_file for TypeScript imports with
                // runtime extensions, including callers using an action.
                let ext = fp::ext(&p);
                if matches!(ext, ".js" | ".jsx" | ".mjs") {
                    let stem = &p[..p.len() - ext.len()];
                    for extension in [".ts", ".tsx", ".mts"] {
                        if let Some(&index) = paths.get(format!("{stem}{extension}").as_str()) {
                            return Some(index);
                        }
                    }
                }
                MODULE_EXTS
                    .iter()
                    .map(|e| format!("{p}{e}"))
                    .chain(MODULE_EXTS.iter().map(|e| format!("{p}/index{e}")))
                    .find_map(|s| paths.get(s.as_str()).copied())
            })
        })
    };
    let mut imports = HashMap::<usize, Vec<_>>::new();
    let mut exports = HashMap::new();
    let mut stars = HashMap::<usize, Vec<usize>>::new();
    let mut client_entries = HashSet::new();
    for (i, f) in rep.files.iter().enumerate() {
        if !is_module_source(&f.target) {
            continue;
        }
        let Ok(src) = std::str::from_utf8(&f.content) else {
            continue;
        };
        let alloc = oxc_allocator::Allocator::default();
        let parsed = oxc_parser::Parser::new(&alloc, src, SourceType::tsx()).parse();
        if parsed.diagnostics.has_errors() {
            continue;
        }
        let info = krate_frontend::graph::module_info(&parsed.program, src, &f.target);
        exports.insert(i, info.exports.names);
        if parsed
            .program
            .directives
            .iter()
            .any(|d| d.directive == "use client")
        {
            client_entries.insert(i);
        }
        // Do not bypass directives, side effects, explicit overrides,
        // import attributes, or stars whose exports we cannot inspect.
        let pure_stars = parsed.program.directives.is_empty()
            && parsed.program.body.iter().all(|s| {
                matches!(
                    s,
                    Statement::EmptyStatement(_) | Statement::ExportAllDeclaration(_)
                )
            })
            && info
                .imports
                .iter()
                .all(|d| d.bindings.is_empty() && d.attributes.is_empty());
        let mut targets = pure_stars.then(Vec::new);
        for import in info.imports {
            if let Some(target) = resolve(&f.target, &import.specifier) {
                if let Some(ts) = &mut targets
                    && !import.type_only
                {
                    ts.push(target);
                }
                imports.entry(target).or_default().push((i, import));
            } else {
                targets = None;
            }
        }
        if let Some(ts) = targets
            && ts.len() > 1
        {
            stars.insert(i, ts);
        }
    }
    let mut mixed = HashSet::new();
    let mut entries = BTreeMap::new();
    let mut directives = Vec::new();
    for (i, name, span) in candidates {
        let mut seen = HashSet::new();
        let mut routes = Vec::new();
        let mut todo = vec![(i, name)];
        let mut safe = true;
        while let Some((module, exported)) = todo.pop() {
            if client_entries.contains(&module) {
                safe = false;
                break;
            }
            if !seen.insert((module, exported.clone())) {
                continue;
            }
            for (user, import) in imports.get(&module).into_iter().flatten() {
                if import.type_only || import.elided {
                    continue;
                }
                if import.kind == ImportKind::ReexportAll && import.bindings.is_empty() {
                    if exported != "default" && !exports[user].contains(&exported) {
                        todo.push((*user, exported.clone()));
                    }
                    continue;
                }
                if matches!(import.kind, ImportKind::Require | ImportKind::Dynamic) {
                    safe = false;
                }
                for b in import.value_bindings() {
                    if b.imported == "*" {
                        safe = false;
                    }
                    if b.imported != exported {
                        continue;
                    }
                    if import.kind == ImportKind::ReexportNamed {
                        todo.push((*user, b.local.clone()));
                    } else {
                        let file = &rep.files[*user];
                        if file.kind.is(&[FileKind::Layout, FileKind::Page])
                            && (file.source.starts_with("app/")
                                || file.source.starts_with("src/app/"))
                            && let Some(pos) = jsx_entry(&file.text(), &b.local)
                        {
                            routes.push((*user, pos));
                        } else {
                            safe = false;
                        }
                    }
                }
            }
        }
        if !safe || routes.is_empty() {
            continue;
        }
        mixed.extend(seen.into_iter().map(|(k, _)| k).filter(|k| *k != i));
        directives.push((i, span));
        rep.files[i].rewrites.push(
            "kept the async JSX component on the server without registering it as an action".into(),
        );
        for (index, pos) in routes {
            if let Some(offset) = pos {
                entries.insert(index, offset);
            }
        }
    }
    // A browser importing another name from the same barrel cannot load
    // its server-only branch. Point the named imports at their definitions.
    let mut edits = BTreeMap::<usize, Vec<_>>::new();
    for barrel in mixed {
        let Some(targets) = stars.get(&barrel) else {
            continue;
        };
        for (user, import) in imports.get(&barrel).into_iter().flatten() {
            if import.kind != ImportKind::Static
                || import.type_only
                || import.bindings.is_empty()
                || !import.attributes.is_empty()
            {
                continue;
            }
            let dir = fp::dir(&rep.files[*user].target);
            let lines: Option<Vec<_>> = import
                .bindings
                .iter()
                .map(|b| {
                    if b.type_only || b.local != b.imported || b.imported == "default" {
                        return None;
                    }
                    let mut choices = targets
                        .iter()
                        .filter(|t| exports.get(t).is_some_and(|n| n.contains(&b.imported)));
                    let target = *choices.next()?;
                    if choices.next().is_some() {
                        return None;
                    }
                    let rel = relative_specifier(&dir, &rep.files[target].target, "./module");
                    Some(format!(
                        "import {{ {} }} from {};",
                        b.imported,
                        serde_json::to_string(&rel).ok()?
                    ))
                })
                .collect();
            if let Some(lines) = lines {
                edits.entry(*user).or_default().push((
                    import.start as usize,
                    import.end as usize,
                    lines.join("\n"),
                ));
            }
        }
    }
    // All spans refer to the original source. A route can wrap several
    // providers, and imports are legal after its declaration.
    for &i in edits.keys() {
        rep.files[i].rewrites.push(
            "split imports through a barrel that re-exports both server and client components"
                .into(),
        );
    }
    // The provider itself can import its client through the same barrel.
    // Apply the directive last, so it cannot shift a later import's span.
    for (i, span) in directives {
        edits.entry(i).or_default().push((
            span.start as usize,
            span.end as usize,
            "import 'server-only';".to_owned(),
        ));
    }
    for (index, offset) in entries {
        edits
            .entry(index)
            .or_default()
            .push((offset, offset, "async ".to_owned()));
        rep.files[index].rewrites.push(
            "made the route entry async to render its server component and track request data"
                .into(),
        );
    }
    for (i, mut changes) in edits {
        let f = &mut rep.files[i];
        let mut src = f.text();
        changes.sort();
        for (start, end, replacement) in changes.into_iter().rev() {
            src.replace_range(start..end, &replacement);
        }
        f.set_text(src);
    }
}

fn jsx_entry(src: &str, name: &str) -> Option<Option<usize>> {
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, src, SourceType::tsx()).parse();
    if parsed.diagnostics.has_errors()
        || parsed
            .program
            .directives
            .iter()
            .any(|d| d.directive == "use client")
    {
        return None;
    }
    let entry = parsed.program.body.iter().find_map(|s| {
        let Statement::ExportDefaultDeclaration(d) = s else {
            return None;
        };
        let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &d.declaration else {
            return None;
        };
        (!f.generator && f.return_type.is_none()).then_some(f)
    })?;
    let semantic = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    let scope = semantic.scoping();
    let sym = scope.get_root_binding(name.into())?;
    let mut tag = false;
    for r in scope.get_resolved_references(sym).filter(|r| r.is_value()) {
        match semantic.nodes().parent_kind(r.node_id()) {
            AstKind::JSXOpeningElement(el) if entry.span.contains_inclusive(el.span) => tag = true,
            AstKind::JSXClosingElement(el) if entry.span.contains_inclusive(el.span) => (),
            _ => return None,
        }
    }
    tag.then_some((!entry.r#async).then_some(entry.span.start as usize))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migrate::PlannedFile;

    const PROVIDER: &str = r#"'use server';
import { cookies } from 'next/headers';
import { Client } from './client';
export const Locale = async ({ children }) => {
  const locale = (await cookies()).get('locale')?.value ?? 'en';
  return <Client locale={locale}>{children}</Client>;
};"#;
    const LAYOUT: &str = r#"import { Locale, Client } from '@/lang';
export default function Layout({children}) {return <Locale><Client>{children}</Client></Locale>;}"#;

    const BARREL: &str = "export * from './server'; export * from './client';";

    fn migrate(provider: &str, layout: &str) -> Report {
        migrate_with_barrel(provider, layout, BARREL)
    }

    fn migrate_with_barrel(provider: &str, layout: &str, barrel: &str) -> Report {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("tsconfig.json"),
            r#"{"compilerOptions":{"paths":{"@/*":["./src/*"]}}}"#,
        )
        .unwrap();
        let module = |path: &str, src: &str| {
            PlannedFile::new(FileKind::Module, path, path).with_content(src)
        };
        let mut rep = Report {
            root: tmp.path().to_string_lossy().into_owned(),
            files: vec![
                module("src/lang/server.tsx", provider),
                PlannedFile::new(
                    FileKind::Layout,
                    "src/app/layout.tsx",
                    "src/pages/_layout.tsx",
                )
                .with_content(layout),
                module("src/lang/index.ts", barrel),
                module(
                    "src/lang/client.tsx",
                    "'use client'; export function useLocale(){return 'en'} export function Client({children}){return children}",
                ),
                module(
                    "src/ui/button.tsx",
                    "'use client'; import {useLocale} from '@/lang'; export const Button = () => <b>{useLocale()}</b>;",
                ),
            ],
            ..Default::default()
        };
        adjust(&mut rep);
        rep
    }

    #[test]
    fn cookie_provider_and_client_hook_from_one_barrel() {
        let rep = migrate(PROVIDER, LAYOUT);
        assert!(rep.files[0].text().starts_with("import 'server-only';"));
        assert!(rep.files[0].text().contains("(await cookies()).get("));
        let layout = rep.files[1].text();
        assert!(
            layout.contains("export default async function Layout"),
            "{layout}"
        );
        assert!(
            layout.contains("import { Locale } from \"../lang/server\";"),
            "{layout}"
        );
        let button = rep.files[4].text();
        assert!(
            button.contains("import { useLocale } from \"../lang/client\";"),
            "{button}"
        );
    }

    #[test]
    fn provider_can_import_its_client_through_the_same_barrel() {
        let provider = PROVIDER.replace("from './client'", "from '@/lang'");
        let rep = migrate(&provider, LAYOUT);
        assert_eq!(
            rep.files[0].text(),
            PROVIDER
                .replace("'use server';", "import 'server-only';")
                .replace("'./client'", "\"./client\"")
        );
    }

    #[test]
    fn one_async_entry_with_multiple_uses_and_a_late_import() {
        let rep = migrate(
            PROVIDER,
            r#"export default function Layout() { return <Locale><Other /></Locale>; }
import { Locale } from '@/lang';
import { Locale as Other } from '@/lang/server';"#,
        );
        assert_eq!(
            rep.files[1].text(),
            r#"export default async function Layout() { return <Locale><Other /></Locale>; }
import { Locale } from "../lang/server";
import { Locale as Other } from '@/lang/server';"#
        );
    }

    #[test]
    fn leaves_barrels_with_other_semantics_alone() {
        for extra in [
            "initialize();",
            "import './effect';",
            "export * from 'pkg';",
            "export const Client = () => null;",
        ] {
            let rep = migrate_with_barrel(PROVIDER, LAYOUT, &format!("{extra} {BARREL}"));
            assert!(
                rep.files[1]
                    .text()
                    .starts_with("import { Locale, Client } from '@/lang';")
            );
            assert!(rep.files[4].text().contains("from '@/lang'"));
        }
        for extra in ["'use client';", "export const Locale = () => null;"] {
            let rep = migrate_with_barrel(PROVIDER, LAYOUT, &format!("{extra} {BARREL}"));
            assert_eq!(rep.files[0].text(), PROVIDER);
            assert_eq!(rep.files[1].text(), LAYOUT);
        }
    }

    #[test]
    fn actions_mixed_modules_and_client_entries_keep_the_directive() {
        for (provider, layout) in [
            (
                format!("{PROVIDER} export async function save(){{}}"),
                LAYOUT.to_owned(),
            ),
            (PROVIDER.to_owned(), format!("'use client'; {LAYOUT}")),
            (
                PROVIDER.to_owned(),
                format!(
                    "{LAYOUT} import {{Locale as call}} from '@/lang/server.js'; export const save = call;"
                ),
            ),
            (
                PROVIDER.to_owned(),
                format!("{LAYOUT} export const Nested = () => <Locale />;"),
            ),
            (
                PROVIDER.to_owned(),
                format!("{LAYOUT} export const action = Locale;"),
            ),
            (
                PROVIDER.replace(
                    "return <Client locale={locale}>{children}</Client>;",
                    "return locale;",
                ),
                LAYOUT.to_owned(),
            ),
        ] {
            let rep = migrate(&provider, &layout);
            assert_eq!(rep.files[0].text(), provider);
            assert_eq!(rep.files[1].text(), layout);
        }
    }
}
