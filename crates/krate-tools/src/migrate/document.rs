//! A static Pages Router document can become the outermost layout. Keep
//! the original _app as a separate component so its providers and bindings
//! stay inside the document, and let the regular import pass relocate it.

use super::{FileKind, PlannedFile, Report, fp, join};
use oxc_ast::ast::{
    ExportDefaultDeclarationKind, Expression, ImportDeclarationSpecifier, JSXChild, JSXElement,
    JSXElementName, Statement,
};

pub(super) fn plan(root: &str, prefix: &str, source: &str, rep: &mut Report) -> Option<()> {
    let ext = fp::ext(source);
    if source != format!("{prefix}/_document{ext}")
        || super::relocated::helper_path_taken(rep, "src/pages/_krate_app")
    {
        return None;
    }
    let mut layouts = rep
        .files
        .iter_mut()
        .filter(|f| f.target.starts_with("src/pages/_layout."));
    let app = layouts.next()?;
    let app_ext = fp::ext(&app.source);
    let target = format!("src/pages/_krate_app{app_ext}");
    if layouts.next().is_some()
        || app.kind != FileKind::Layout
        || app.source != format!("{prefix}/_app{app_ext}")
    {
        return None;
    }
    let src = std::fs::read_to_string(join(root, source)).ok()?;
    let body = layout(&src, matches!(app_ext, ".tsx" | ".ts"))?;
    let mut document = PlannedFile::new(FileKind::Layout, source, &app.target).with_content(body);
    document
        .rewrites
        .push("converted static _document markup to a layout around _app".into());
    app.kind = FileKind::Asset;
    app.target = target;
    rep.files.push(document);
    Some(())
}

fn static_native(child: &JSXChild<'_>) -> bool {
    match child {
        JSXChild::Text(_) => true,
        JSXChild::Element(el) => {
            matches!(&el.opening_element.name, JSXElementName::Identifier(id)
                if !matches!(id.name.as_str(), "html" | "head" | "body" | "script"))
                && el.children.iter().all(static_native)
        }
        _ => false,
    }
}

fn layout(src: &str, ts: bool) -> Option<String> {
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, src, oxc_span::SourceType::tsx()).parse();
    if super::util::parse_failed(&parsed) || !parsed.program.directives.is_empty() {
        return None;
    }
    let [
        Statement::ImportDeclaration(import),
        Statement::ExportDefaultDeclaration(export),
    ] = parsed.program.body.as_slice()
    else {
        return None;
    };
    if import.source.value != "next/document" || !import.import_kind.is_value() {
        return None;
    }
    let bindings = import.specifiers.as_ref()?;
    for name in ["Html", "Head", "Main", "NextScript"] {
        if !bindings.iter().any(|s| {
            matches!(s, ImportDeclarationSpecifier::ImportSpecifier(i)
            if i.import_kind.is_value() && i.imported.name() == name && i.local.name == name)
        }) {
            return None;
        }
    }
    let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &export.declaration else {
        return None;
    };
    if f.r#async || f.generator || !f.params.items.is_empty() || f.params.rest.is_some() {
        return None;
    }
    let [Statement::ReturnStatement(ret)] = f.body.as_ref()?.statements.as_slice() else {
        return None;
    };
    let Expression::JSXElement(html) = ret.argument.as_ref()?.without_parentheses() else {
        return None;
    };
    let named = |el: &JSXElement<'_>, name: &str| matches!(&el.opening_element.name, JSXElementName::IdentifierReference(id) if id.name == name);
    let visible =
        |child: &&JSXChild<'_>| !matches!(child, JSXChild::Text(t) if t.value.trim().is_empty());
    let children = html.children.iter().filter(visible).collect::<Vec<_>>();
    let [JSXChild::Element(head), JSXChild::Element(body)] = children.as_slice() else {
        return None;
    };
    if !named(html, "Html")
        || html.span.source_text(src).contains('{')
        || !named(head, "Head")
        || !head.opening_element.attributes.is_empty()
        || !head.children.iter().filter(visible).all(|child| {
            matches!(child, JSXChild::Element(el)
                if matches!(&el.opening_element.name, JSXElementName::Identifier(id)
                    if matches!(id.name.as_str(), "link" | "meta" | "title")))
                && static_native(child)
        })
        || !matches!(&body.opening_element.name, JSXElementName::Identifier(id) if id.name == "body")
    {
        return None;
    }
    let nodes = body.children.iter().filter(visible).collect::<Vec<_>>();
    let [
        before @ ..,
        JSXChild::Element(main),
        JSXChild::Element(script),
    ] = nodes.as_slice()
    else {
        return None;
    };
    if !before.iter().all(|child| static_native(child))
        || !named(main, "Main")
        || !named(script, "NextScript")
        || [main, script]
            .iter()
            .any(|el| !el.opening_element.attributes.is_empty() || !el.children.is_empty())
    {
        return None;
    }
    let open = html
        .opening_element
        .span
        .source_text(src)
        .replacen("<Html", "<html", 1);
    let inner = &src[html.opening_element.span.end as usize..main.span.start as usize];
    let props = if ts {
        "({ children }: { children?: any })"
    } else {
        "({ children })"
    };
    let raw = format!(
        "import {{ Head }} from '@krate/runtime';\nimport KrateApp from './_app';\nexport default function Layout{props} {{ return ({open}{inner}<KrateApp>{{children}}</KrateApp></body></html>); }}\n"
    );
    super::shell::strip_document_shell(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = r#"
        import { Html, Head, Main, NextScript } from 'next/document';
        export default function Document() {
          return <Html lang="en"><Head><link href="/a.css" rel="stylesheet"/></Head>
            <body className="light"><svg><filter id="film"/></svg>
              <Main/><NextScript/>
            </body></Html>
        }
    "#;

    #[test]
    fn pages_document_retains_static_shell_and_wraps_existing_app() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let pages = dir.path().join("pages");
        std::fs::create_dir(&pages).unwrap();
        std::fs::write(pages.join("_document.js"), DOC).unwrap();
        std::fs::write(pages.join("_app.jsx"), "export default function App({Component,pageProps}) {return <section><Component {...pageProps}/></section>}").unwrap();
        let scan = || {
            let mut rep = Report {
                root: root.into(),
                ..Default::default()
            };
            super::super::scan_next_pages(root, pages.to_str().unwrap(), "pages", &mut rep);
            super::super::link_relative_imports(&mut rep);
            rep
        };
        let report = scan();
        assert!(report.manual.is_empty(), "{:?}", report.manual);
        let layout = report
            .files
            .iter()
            .find(|f| f.kind == FileKind::Layout)
            .unwrap()
            .text();
        for expected in [
            "<html lang=\"en\"",
            "<body className=\"light\"",
            "<link href=",
            "<svg>",
            "./_krate_app",
            "import { Head } from '@krate/runtime'",
            "<KrateApp>{children}</KrateApp>",
        ] {
            assert!(layout.contains(expected), "{expected}: {layout}");
        }
        assert!(!layout.contains("NextScript"));
        assert!(
            report
                .files
                .iter()
                .any(|f| f.target == "src/pages/_krate_app.jsx"
                    && f.text().contains("<section>{children}</section>"))
        );
        let existing = dir.path().join("src/pages/_krate_app.mts");
        std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
        std::fs::write(&existing, "export default 1;").unwrap();
        assert!(scan().manual.iter().any(|m| m.reason.contains("_document")));
        std::fs::remove_file(existing).unwrap();
        std::fs::write(
            pages.join("_krate_app.tsx"),
            "export default function Page(){ return null }",
        )
        .unwrap();
        assert!(scan().manual.iter().any(|m| m.reason.contains("_document")));
    }

    #[test]
    fn leaves_dynamic_or_nonstandard_documents_for_manual_review() {
        for src in [
            DOC.replace("lang=\"en\"", "lang={locale}"),
            DOC.replace("<svg>", "<svg {...props}>"),
            DOC.replace("<Main/>", "<Main/><Main/>"),
            DOC.replace("<Main/>", "<Banner/><Main/>"),
            DOC.replace("<NextScript/>", "<NextScript nonce=\"x\"/>"),
            DOC.replace("next/document", "./document"),
            DOC.replace("return <Html", "setup(); return <Html"),
        ] {
            assert!(layout(&src, true).is_none(), "{src}");
        }
    }
}
