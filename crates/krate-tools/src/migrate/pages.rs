//! Pages Router specifics (Go's pagesapp.go and pagesclient.go) and the
//! route segment config passes (segmentconfig.go).

use std::collections::BTreeMap;

use super::nextroutes::has_use_client_directive;
use super::types::{FileKind, ManualItem, Report, Severity};
use super::util::{fp, go_re, quote_meta, re};

re!(
    NEXT_APP_IMPORT,
    r#"(?m)^[ \t]*import[ \t]+(?:type[ \t]+)?(?:\{[^}]*\}|[A-Za-z_$][\w$]*(?:[ \t]*,[ \t]*\{[^}]*\})?)[ \t]+from[ \t]+["']next/app["'][ \t]*;?[ \t]*\r?\n?"#
);
re!(
    APP_COMPONENT_TAG,
    r#"<Component\b(?:[^>"'{}]|"[^"]*"|'[^']*'|\{[^{}]*\})*/>"#
);
re!(
    APP_PROPS_PARAM,
    r"\(\s*\{([^{}]*)\}\s*(?::\s*AppProps(?:<[^<>]*>)?)?\s*\)"
);
re!(
    APP_PROPS_WHOLE_NAME,
    r"\(\s*([A-Za-z_$][\w$]*)\s*(?::\s*AppProps(?:<[^<>]*>)?)?\s*\)"
);
re!(
    GET_INITIAL_PROPS,
    r"\bApp\.getInitialProps\b|\bgetInitialProps\b"
);
re!(COMPONENT_WORD, r"\bComponent\b");
re!(PAGE_PROPS_WORD, r"\bpageProps\b");
re!(APP_PROPS_WORD, r"\bAppProps\b");

/// Turns a Pages Router _app into a Krate root layout. Err carries the
/// reason the shape could not be translated.
pub(crate) fn pages_app_to_layout(
    src: &str,
    typescript: bool,
) -> Result<(String, Vec<String>), String> {
    if src.contains("extends App") || GET_INITIAL_PROPS.is_match(src) {
        return Err("a class _app or getInitialProps cannot become a layout".into());
    }
    let tags: Vec<_> = APP_COMPONENT_TAG.find_iter(src).collect();
    if tags.len() != 1 {
        return Err("the page element <Component {...pageProps} /> must appear exactly once (Component.getLayout and similar patterns are not translated)".into());
    }
    let (ts, te) = (tags[0].start(), tags[0].end());
    let tag = &src[ts..te];
    let mut notes = Vec::new();
    let mut repl = "{children}";
    let before = src[..ts].trim_end_matches([' ', '\t', '\r', '\n', '(']);
    for end in ["return", "=>", "?", ":", "&&", "||", "="] {
        if before.ends_with(end) {
            repl = "<>{children}</>";
            break;
        }
    }
    let mut out = format!("{}{}{}", &src[..ts], repl, &src[te..]);
    let children = if typescript {
        "({ children }: { children?: any })"
    } else {
        "({ children })"
    };
    let param = APP_PROPS_PARAM.captures(&out).map(|c| {
        let g = c.get(1).map(|m| (m.start(), m.end())).unwrap_or((0, 0));
        let whole = c.get(0).map(|m| (m.start(), m.end())).unwrap_or((0, 0));
        (whole, g)
    });
    let mut done = false;
    if let Some((whole, g)) = param {
        let fields = out[g.0..g.1].to_string();
        if fields.contains("Component") {
            let rest: Vec<&str> = fields
                .split(',')
                .map(str::trim)
                .filter(|f| !f.is_empty() && *f != "Component" && *f != "pageProps")
                .collect();
            if !rest.is_empty() {
                notes.push(format!(
                    "_app props {} are not passed to a Krate layout",
                    rest.join(", ")
                ));
            }
            out = format!("{}{}{}", &out[..whole.0], children, &out[whole.1..]);
            done = true;
        }
    }
    if !done {
        let whole = APP_PROPS_WHOLE_NAME.captures(&out).and_then(|c| {
            let w = c.get(0)?;
            let n = c.get(1)?;
            Some((w.start(), w.end(), n.as_str().to_string()))
        });
        let Some((ws, we, name)) = whole else {
            return Err("the _app parameters ({ Component, pageProps }) could not be found".into());
        };
        let destructure = go_re(&format!(
            r"\{{\s*Component\s*,\s*pageProps\s*\}}\s*=\s*{}\b\s*;?",
            quote_meta(&name)
        ));
        if !destructure.is_match(&out) {
            return Err("the _app parameters ({ Component, pageProps }) could not be found".into());
        }
        let line = go_re(&format!(
            r"(?m)^[ \t]*const\s*\{{\s*Component\s*,\s*pageProps\s*\}}\s*=\s*{}\b\s*;?[ \t]*\r?\n?",
            quote_meta(&name)
        ));
        // Go replaces the destructuring first, then splices the parameter at
        // the offsets found before; the parameter precedes the body, so the
        // offsets still hold.
        out = line.replace_all(&out, "").into_owned();
        out = format!("{}{}{}", &out[..ws], children, &out[we..]);
    }
    if COMPONENT_WORD.is_match(&out) {
        return Err(
            "_app reads Component outside the page element (for example Component.getLayout)"
                .into(),
        );
    }
    if PAGE_PROPS_WORD.is_match(&out) {
        return Err(
            "_app reads pageProps outside the page element; a Krate layout has no page props"
                .into(),
        );
    }
    if tag.contains("{...pageProps}") && tag.contains('=') {
        notes.push(format!(
            "the page element {tag} passed extra props, which a Krate layout cannot pass to its pages"
        ));
    }
    out = NEXT_APP_IMPORT.replace_all(&out, "").into_owned();
    if out.contains("next/app") {
        return Err("next/app is imported for something other than the AppProps type".into());
    }
    out = APP_PROPS_WORD
        .replace_all(&out, "{ children?: any }")
        .into_owned();
    Ok((out, notes))
}

#[test]
fn app_layout_keeps_javascript_parameters_untyped() {
    for input in [
        "function App({Component, pageProps}) { return <Component {...pageProps}/>; }",
        "function App(props) {\n  const { Component, pageProps } = props;\n  return <Component {...pageProps}/>; }",
    ] {
        let js = pages_app_to_layout(input, false).unwrap().0;
        assert!(js.contains("App({ children })"), "{js}");
        let ts = pages_app_to_layout(input, true).unwrap().0;
        assert!(ts.contains("App({ children }: { children?: any })"), "{ts}");
    }
}

re!(
    REACT_HOOK_CALL,
    r"\b(?:React\.)?use[A-Z][A-Za-z0-9_]*\s*(?:<[^>()]*>)?\s*\(|\bthis\.setState\s*\("
);
re!(JSX_MARKUP, r"<[A-Za-z][A-Za-z0-9.]*[\s/>]|</[A-Za-z]");

/// Adds "use client" to the component modules a Pages Router app's pages
/// import that use React hooks or class state.
pub(crate) fn mark_pages_router_client_modules(rep: &mut Report) {
    let mut n = 0;
    for f in rep.files.iter_mut() {
        if f.kind != FileKind::Module {
            continue;
        }
        let ext = fp::ext(&f.source).to_ascii_lowercase();
        if ext != ".tsx" && ext != ".jsx" && ext != ".js" {
            continue;
        }
        let src = f.text();
        if has_use_client_directive(&src)
            || has_use_server_directive(&src)
            || !JSX_MARKUP.is_match(&src)
            || !REACT_HOOK_CALL.is_match(&src)
        {
            continue;
        }
        f.set_text(insert_use_client(&src));
        f.rewrites.push("added \"use client\": a component of a Pages Router page that uses React hooks renders on the client, as in Next.js".into());
        n += 1;
    }
    if n > 0 {
        rep.note(format!("Pages Router: added \"use client\" to {n} component module(s) that use React hooks or state, since Next.js renders every Pages Router page on the client; without it a component under an async page fails with KR7110"));
    }
    wrap_package_hook_pages(rep, false);
}

// Route entries always run as Krate components. A package hook that would
// trigger KR8011 needs a separate component module even with "use client".
// A sibling keeps relative imports intact. Its leading underscore excludes
// it from route discovery.
pub(super) fn wrap_package_hook_pages(rep: &mut Report, app_router: bool) {
    use super::types::PlannedFile;
    use super::util::join;
    use krate_bundler::{Tier, TierAnalyzer, islands};
    let mut cfg = krate_config::Config::default_for(std::path::Path::new(&rep.root));
    cfg.load_tsconfig_paths(&rep.root, &mut Vec::new());
    let tiers = TierAnalyzer::new(krate_frontend::Resolver::from_config(&cfg), vec![]);
    for i in 0..rep.files.len() {
        let f = &rep.files[i];
        if f.kind != FileKind::Page || f.target.contains('[') {
            continue;
        }
        let ext = fp::ext(&f.target);
        if !matches!(ext, ".jsx" | ".tsx") {
            continue;
        }
        let src = f.text();
        let original = join(&rep.root, &f.source);
        let path = join(&rep.root, &f.target);
        let implicit = app_router && !has_use_client_directive(&src);
        if app_router && !(f.source.starts_with("app/") || f.source.starts_with("src/app/")) {
            continue;
        }
        if implicit {
            if !retains_preact_value(&original, &src, &tiers)
                && !retains_preact_value(&path, &src, &tiers)
            {
                continue;
            }
            if !pure_markup_page(&src) || tiers.reaches_server_only(&original) {
                rep.manual(
                    &f.source.clone(),
                    "a server page imports a value from a Preact module (KR8013)",
                    "Move the value and the JSX that consumes it into a use client component.",
                );
                continue;
            }
        } else if !REACT_HOOK_CALL.is_match(&src)
            || (app_router
                && !tiers
                    .read_module(&original)
                    .is_ok_and(|s| has_use_client_directive(&s)))
        {
            continue;
        }
        let extracted = islands::extract(&path, &src, &tiers);
        let package_hook = extracted
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "KR8011");
        if !(implicit
            || package_hook
            || (app_router
                && retains_preact_value(&path, extracted.code.as_deref().unwrap_or(&src), &tiers)))
            || tiers.reaches_server_only(&original)
            || (app_router && !implicit && tiers.module_tier(&original) != Tier::Preact)
        {
            continue;
        }
        let base = fp::base(&f.target);
        let stem = format!("_krate_{}", base.trim_end_matches(ext));
        let target = join(&fp::dir(&f.target), &stem);
        if super::relocated::helper_path_taken(rep, &target) {
            continue;
        }
        let src = if implicit {
            insert_use_client(&src)
        } else {
            src
        };
        let Some((body, head)) = split_package_page(&src, app_router) else {
            continue;
        };
        let markup = if head.is_empty() {
            "<ClientPage />".to_string()
        } else {
            format!("<>{head}<ClientPage /></>")
        };
        let spec = serde_json::to_string(&format!("./{stem}")).unwrap();
        let mut component = PlannedFile::new(FileKind::Module, "", format!("{target}{ext}"))
            .with_content(if has_use_client_directive(&body) {
                body
            } else {
                insert_use_client(&body)
            });
        let f = &mut rep.files[i];
        component.dependencies = std::mem::take(&mut f.dependencies);
        f.dependencies.push(component.target.clone());
        let reason = if package_hook { "hook" } else { "value import" };
        f.rewrites.push(format!(
            "moved the React package {reason} into a client component at {}",
            component.target
        ));
        f.set_text(format!("import ClientPage from {spec};\nexport default function Page() {{ return {markup}; }}\n"));
        rep.files.push(component);
    }
}

// A server page may be lifted only when it is a static composition of
// imported components and values. Never move data loading or local logic.
fn pure_markup_page(src: &str) -> bool {
    use oxc_ast::{AstKind, ast::*};
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, src, oxc_span::SourceType::tsx()).parse();
    if parsed.diagnostics.has_errors() || !parsed.program.directives.is_empty() {
        return false;
    }
    let mut imports = std::collections::HashSet::new();
    let mut page = false;
    for stmt in &parsed.program.body {
        match stmt {
            Statement::ImportDeclaration(d) => {
                let Some(specs) = &d.specifiers else {
                    return false;
                };
                for s in specs {
                    let ImportDeclarationSpecifier::ImportSpecifier(i) = s else {
                        return false;
                    };
                    imports.insert(i.local.name.as_str());
                }
            }
            Statement::ExportDefaultDeclaration(d) => {
                let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &d.declaration else {
                    return false;
                };
                let Some(body) = &f.body else { return false };
                let [Statement::ReturnStatement(ret)] = body.statements.as_slice() else {
                    return false;
                };
                page = !f.r#async
                    && !f.generator
                    && f.params.items.is_empty()
                    && f.params.rest.is_none()
                    && body.directives.is_empty()
                    && ret.argument.as_ref().is_some_and(|e| {
                        matches!(
                            e.without_parentheses(),
                            Expression::JSXElement(_) | Expression::JSXFragment(_)
                        )
                    });
            }
            _ => return false,
        }
    }
    let semantic = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    page && semantic.nodes().iter().all(|n| match n.kind() {
        AstKind::JSXExpressionContainer(c) => match &c.expression {
            JSXExpression::Identifier(i) => imports.contains(i.name.as_str()),
            JSXExpression::StringLiteral(_)
            | JSXExpression::NumericLiteral(_)
            | JSXExpression::BooleanLiteral(_) => true,
            _ => false,
        },
        AstKind::JSXSpreadAttribute(_) | AstKind::JSXSpreadChild(_) => false,
        _ => true,
    })
}

#[test]
fn implicit_client_page_requires_plain_markup() {
    assert!(pure_markup_page(
        "import {A, data} from './ui'; export default function Page(){return <A data={data}/>;}"
    ));
    assert!(!pure_markup_page(
        "export default function Page(){return <div>{process.env.SECRET}</div>;}"
    ));
    assert!(!pure_markup_page(
        "export default function Page(){log();return <div/>;}"
    ));
}

// KR8013: a named value imported from a local Preact module (e.g. a
// notification helper) may still be needed after JSX islands were removed.
// Render-only imports are already pruned. Package and type imports stay out.
fn retains_preact_value(path: &str, source: &str, tiers: &krate_bundler::TierAnalyzer) -> bool {
    use krate_frontend::{
        graph::{BindingKind, ImportKind, module_info},
        resolve::in_node_modules,
    };
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, source, oxc_span::SourceType::tsx()).parse();
    !parsed.diagnostics.has_errors()
        && module_info(&parsed.program, source, path)
            .imports
            .iter()
            .any(|edge| {
                edge.kind == ImportKind::Static
                    && !edge.type_only
                    && !edge.elided
                    && edge.value_bindings().any(|b| {
                        b.kind == BindingKind::Named
                            && b.imported.starts_with(|c: char| c.is_ascii_lowercase())
                    })
                    && tiers.resolve(path, &edge.specifier).is_some_and(|target| {
                        !in_node_modules(&target)
                            && krate_bundler::tiers::is_script(&target)
                            && (tiers.module_tier(&target) == krate_bundler::Tier::Preact
                                || tiers
                                    .read_module(&target)
                                    .is_ok_and(|text| react_icon_data(&text, &target)))
                    })
            })
}

// A clean source archive has no installed package for tier analysis.
fn react_icon_data(src: &str, path: &str) -> bool {
    src.contains("@heroicons/react")
        && JSX_MARKUP.is_match(src)
        && super::ast::collect_module_imports(src, path).is_some_and(|imports| {
            imports.iter().any(|i| {
                !i.is_type_only
                    && !i.is_export
                    && i.specifier.starts_with("@heroicons/react/")
                    && i.names
                        .iter()
                        .any(|name| name.ends_with("Icon") && src.contains(&format!("<{name}")))
            })
        })
}

#[test]
fn detects_react_icon_values_before_install() {
    assert!(react_icon_data(
        "import {SunIcon} from '@heroicons/react/24/solid'; export const data={icon:<SunIcon/>}",
        "data.js"
    ));
    assert!(!react_icon_data(
        "// import {SunIcon} from '@heroicons/react/24/solid';\nexport const data={icon:<SunIcon/>}",
        "data.js"
    ));
}

// Leave prop forwarding, async components and extra exports to the author.
fn split_package_page(src: &str, app_router: bool) -> Option<(String, &str)> {
    use oxc_ast::ast::{
        ExportDefaultDeclarationKind, Expression, JSXChild, JSXElementName, Statement,
    };
    if src.contains("use server")
        || src.contains("getInitialProps")
        || src.contains("next/")
        || src.contains("@krate/runtime/server")
    {
        return None;
    }
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, src, oxc_span::SourceType::tsx()).parse();
    if parsed.diagnostics.has_errors() {
        return None;
    }
    if app_router
        && !parsed
            .program
            .directives
            .iter()
            .any(|d| d.directive == "use client")
    {
        return None;
    }
    let mut body = None;
    for stmt in &parsed.program.body {
        match stmt {
            Statement::TSTypeAliasDeclaration(_)
            | Statement::TSInterfaceDeclaration(_)
            | Statement::FunctionDeclaration(_)
                if app_router => {}
            Statement::ImportDeclaration(_)
            | Statement::VariableDeclaration(_)
            | Statement::EmptyStatement(_) => {}
            Statement::ExportDefaultDeclaration(d) if body.is_none() => {
                let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &d.declaration else {
                    return None;
                };
                if f.r#async || f.generator || !f.params.items.is_empty() || f.params.rest.is_some()
                {
                    return None;
                }
                body = Some(&f.body.as_ref()?.statements);
            }
            _ => return None,
        }
    }
    let body = body?;
    // The Preact shim supplies Image and Link during prerender and hydration.
    // Keep a literal, unconditional Head on the route. Other implicit tags
    // are unsafe to move because a failed prerender can leave an empty shell.
    let semantic = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    let tags = krate_jseval::implicit_jsx_tags(&semantic);
    if tags.is_empty() || (app_router && tags.iter().all(|t| matches!(*t, "Image" | "Link"))) {
        return Some((src.to_owned(), ""));
    }
    let (Statement::ReturnStatement(ret), setup) = body.split_last()? else {
        return None;
    };
    if tags.len() != 1
        || !tags.contains("Head")
        || setup.iter().any(|s| {
            !matches!(
                s,
                Statement::VariableDeclaration(_)
                    | Statement::ExpressionStatement(_)
                    | Statement::FunctionDeclaration(_)
                    | Statement::EmptyStatement(_)
            )
        })
    {
        return None;
    }
    let Expression::JSXFragment(fragment) = ret.argument.as_ref()?.without_parentheses() else {
        return None;
    };
    let JSXChild::Element(head) = fragment
        .children
        .iter()
        .find(|c| !matches!(c, JSXChild::Text(t) if t.value.trim().is_empty()))?
    else {
        return None;
    };
    let JSXElementName::IdentifierReference(name) = &head.opening_element.name else {
        return None;
    };
    if name.name != "Head" || !head.opening_element.attributes.is_empty()
        || semantic.scoping().get_reference(name.reference_id.get()?).symbol_id().is_some()
        || !head.children.iter().all(|child| match child {
            JSXChild::Text(t) => t.value.trim().is_empty(),
            JSXChild::Element(e) => matches!(&e.opening_element.name, JSXElementName::Identifier(id) if matches!(id.name.as_str(), "title" | "meta" | "link"))
                && e.children.iter().all(|t| matches!(t, JSXChild::Text(_))),
            _ => false,
        }) {
        return None;
    }
    let range = head.span.start as usize..head.span.end as usize;
    let literal = &src[range.clone()];
    let mut client = src.to_owned();
    client.replace_range(range, "");
    if literal.contains('{') || client.contains("<Head") {
        return None;
    }
    Some((client, literal))
}

#[test]
fn pages_router_package_hooks_need_a_separate_client_component() {
    use super::types::PlannedFile;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let lib = root.join("node_modules/fake-print");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(
        lib.join("package.json"),
        r#"{"name":"fake-print","main":"index.js","peerDependencies":{"react":"*"}}"#,
    )
    .unwrap();
    std::fs::write(
        lib.join("index.js"),
        "export function usePrint(){return () => {}}",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("pages")).unwrap();
    let page = "import { usePrint } from 'fake-print'; export default function Home(){const print = usePrint(); return <button onClick={print}>Print</button>}";
    let migrate = |src: &str| {
        std::fs::write(root.join("pages/index.jsx"), src).unwrap();
        let mut rep = Report {
            root: root.to_string_lossy().to_string(),
            ..Default::default()
        };
        rep.files.push(
            PlannedFile::new(FileKind::Page, "pages/index.jsx", "src/pages/index.jsx")
                .with_content(src),
        );
        mark_pages_router_client_modules(&mut rep);
        rep.files
    };
    let files = migrate(page);
    assert_eq!(files.len(), 2);
    assert!(files[0].text().contains("return <ClientPage />"));
    assert_eq!(files[1].target, "src/pages/_krate_index.jsx");
    assert_eq!(files[1].text(), insert_use_client(page));
    let with_head = page
        .replace(
            "return <button",
            "return <><Head><title>Print</title></Head><button",
        )
        .replace("</button>", "</button></>");
    let split = migrate(&with_head);
    assert_eq!(split.len(), 2);
    assert!(
        split[0]
            .text()
            .contains("<Head><title>Print</title></Head><ClientPage />")
    );
    assert!(!split[1].text().contains("<Head>"));
    for excluded in [
        with_head.replace("<title>Print", "<title>{label}"),
        with_head.replace("return <>", "if (hidden) return null; return <>"),
        with_head.replace("<title>Print</title>", "<link href={path} />"),
        page.replace("Home()", "Home(props)"),
        page.replace("default function", "default async function"),
        page.replace("fake-print", "react"),
        format!("import 'node:fs'; {page}"),
        format!("{page} export const metadata = {{}}"),
    ] {
        assert_eq!(migrate(&excluded).len(), 1, "{excluded}");
    }
    std::fs::create_dir_all(root.join("src/pages")).unwrap();
    std::fs::write(root.join("src/pages/_krate_index.ts"), "existing").unwrap();
    assert_eq!(migrate(page).len(), 1);
}

#[test]
fn app_router_splits_only_static_preact_client_entries() {
    use super::types::PlannedFile;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let lib = root.join("node_modules/fake-alerts");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(
        lib.join("package.json"),
        r#"{"name":"fake-alerts","main":"index.js","peerDependencies":{"react":"*"}}"#,
    )
    .unwrap();
    std::fs::write(lib.join("index.js"), "export function useAlert(){return 2} export function notify(){} export function Bell(){return null}").unwrap();
    std::fs::create_dir_all(root.join("app")).unwrap();
    std::fs::create_dir_all(root.join("src/pages")).unwrap();
    std::fs::write(
        root.join("alerts.ts"),
        "export { notify } from 'fake-alerts'",
    )
    .unwrap();
    std::fs::write(root.join("private.ts"), "import 'node:fs';").unwrap();
    let migrate = |src: &str| {
        std::fs::write(root.join("app/page.tsx"), src).unwrap();
        let mut rep = Report {
            root: root.to_string_lossy().to_string(),
            ..Default::default()
        };
        rep.files.push(
            PlannedFile::new(FileKind::Page, "app/page.tsx", "src/pages/index.tsx").with_content(
                src.replace("../alerts", "../../alerts")
                    .replace("../private", "../../private"),
            ),
        );
        wrap_package_hook_pages(&mut rep, true);
        rep.files
    };
    let page = r#""use client";
import { useAlert } from 'fake-alerts';
type Count = number;
export default function Inbox() {
    const n: Count = useAlert();
    return <Link href="/all"><Image src="/mail.png" alt="Mail"/>{n}</Link>
}"#;
    let files = migrate(page);
    assert_eq!(files.len(), 2);
    assert!(files[0].text().contains("return <ClientPage />"));
    assert_eq!(files[1].text(), page);
    let with_value = r#""use client";
import { useState } from 'react';
import { Bell } from 'fake-alerts';
import {notify} from '../alerts';
export default function Inbox() {
    const [n] = useState(1);
    return <><Bell /><button onClick={send}>{n}</button></>
}
function send(){notify()}"#;
    assert_eq!(migrate(with_value).len(), 2);
    for excluded in [
        page.replace("\"use client\";", ""),
        page.replace("Inbox()", "Inbox(props)"),
        page.replace("default function", "default async function"),
        page.replace("type Count", "export type Count"),
        page.replace("<Image ", "<Script "),
        format!("{page}\nimport '../private';"),
        with_value
            .replace(
                "import {notify} from '../alerts';",
                "import type {notify} from '../alerts';",
            )
            .replace("notify()", ""),
    ] {
        assert_eq!(migrate(&excluded).len(), 1, "{excluded}");
    }
    std::fs::write(root.join("src/pages/_krate_index.jsx"), "occupied").unwrap();
    assert_eq!(migrate(page).len(), 1);
}

/// Whether src starts with a "use server" directive (comments and blank
/// lines may precede it).
pub(crate) fn has_use_server_directive(src: &str) -> bool {
    for line in src.split('\n') {
        let t = line.trim();
        if t.is_empty() || t.starts_with("//") || t.starts_with("/*") || t.starts_with('*') {
            continue;
        }
        return t.starts_with("\"use server\"") || t.starts_with("'use server'");
    }
    false
}

/// Puts the directive first, below a #! line.
pub(crate) fn insert_use_client(src: &str) -> String {
    if src.starts_with("#!")
        && let Some(i) = src.find('\n')
    {
        return format!("{}\"use client\";\n{}", &src[..=i], &src[i + 1..]);
    }
    format!("\"use client\";\n{src}")
}

re!(
    DROP_ROUTE_CONFIG,
    r#"(?m)^export\s+const\s+(runtime|maxDuration|preferredRegion)\s*=\s*("[^"\n]*"|'[^'\n]*'|\d+|\[[^\]\n]*\])\s*(?:as\s+const\s*)?;?[ \t]*\r?\n?"#
);

pub(crate) const DROPPED_CONFIG_PREFIX: &str = "dropped route segment config ";

/// Removes runtime, maxDuration and preferredRegion exports that only steer
/// Vercel, reporting each removal; live references and API-route values
/// Krate reads are kept.
pub(crate) fn drop_segment_config(src: &str, kind: FileKind) -> (String, Vec<String>) {
    let mut notes = Vec::new();
    let out = DROP_ROUTE_CONFIG.replace_all(src, |c: &regex::Captures| {
        let line = c[0].to_string();
        let (name, value) = (&c[1], &c[2]);
        if name == "maxDuration" && kind == FileKind::Api {
            if value.parse::<i64>().is_ok() {
                notes.push(format!("kept export const maxDuration = {value}: Krate reads it as this route's request timeout in seconds (default 30)"));
            }
            return line;
        }
        if name == "runtime" && kind == FileKind::Api {
            match value.trim_matches(['"', '\'']) {
                "nodejs" => {
                    notes.push(format!("kept export const runtime = {value}: Krate serves this route from the Node sidecar"));
                    return line;
                }
                "edge" | "experimental-edge" => {
                    notes.push(format!("kept export const runtime = {value}: Krate keeps this route on its embedded runtime and fails the build if it uses a global that runtime lacks (Buffer, __dirname, ...)"));
                    return line;
                }
                _ => {}
            }
        }
        if identifier_used_elsewhere(src, name, &line) {
            return line;
        }
        notes.push(format!(
            "{DROPPED_CONFIG_PREFIX}{name} = {value}: {}",
            segment_config_reason(name)
        ));
        String::new()
    });
    (out.into_owned(), notes)
}

fn segment_config_reason(name: &str) -> &'static str {
    match name {
        "runtime" => "Krate pages have no per-page runtime; only API routes read it",
        "maxDuration" => {
            "only API routes have a request timeout in Krate, so a page's maxDuration has no effect"
        }
        _ => "Krate deploys to the target you choose, not to a Vercel region",
    }
}

/// Whether name appears in code outside the declaration line.
pub(crate) fn identifier_used_elsewhere(src: &str, name: &str, decl: &str) -> bool {
    let re = go_re(&format!(r"\b{name}\b"));
    let rest = src.replacen(decl, "", 1);
    rest.split('\n').any(|ln| {
        let t = ln.trim();
        !(t.starts_with("//") || t.starts_with('*') || t.starts_with("/*")) && re.is_match(ln)
    })
}

pub(crate) const FETCH_CACHE_MANUAL: &str =
    "route segment config fetchCache has no Krate equivalent and was left in place";

/// One warning per dropped segment config kind and one manual item for
/// fetchCache.
pub(crate) fn aggregate_segment_config(rep: &mut Report) {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for f in &rep.files {
        for r in &f.rewrites {
            if let Some(rest) = r.strip_prefix(DROPPED_CONFIG_PREFIX) {
                let name = rest.split_once(" = ").map(|(a, _)| a).unwrap_or(rest);
                *counts.entry(name.to_string()).or_default() += 1;
            }
        }
    }
    for (n, c) in &counts {
        match n.as_str() {
            "runtime" => rep.warn(format!("dropped export const runtime from {c} files: Krate pages have no per-page runtime")),
            "maxDuration" => rep.warn(format!("dropped export const maxDuration from {c} non-API files: only API routes have a request timeout in Krate")),
            "preferredRegion" => rep.warn(format!("dropped export const preferredRegion from {c} files: region placement is a property of where you deploy Krate")),
            _ => {}
        }
    }
    let mut files = Vec::new();
    rep.manual.retain(|m| {
        if m.reason == FETCH_CACHE_MANUAL {
            files.push(m.source.clone());
            false
        } else {
            true
        }
    });
    if !files.is_empty() {
        files.sort();
        let list = if files.len() > 8 {
            format!("{} and {} more", files[..8].join(", "), files.len() - 8)
        } else {
            files.join(", ")
        };
        rep.manual.push(ManualItem {
            source: files[0].clone(),
            reason: format!(
                "route segment config fetchCache is not read by Krate ({} files: {list})",
                files.len()
            ),
            hint: "set the cache option on each fetch call (cache: 'no-store' or next: { revalidate }) where the segment default mattered".into(),
            severity: Severity::Advisory,
        });
    }
}
