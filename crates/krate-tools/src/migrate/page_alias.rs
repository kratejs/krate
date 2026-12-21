//! A page can forward another page's default export. The renderer needs
//! a local entry component. Keep the real component in its own module so
//! its imports, client boundary and module state are shared by both routes.

use super::{FileKind, Report, fp};
use oxc_ast::ast::Statement;
use oxc_span::SourceType;

fn wrap(src: &str, ts: bool) -> Option<String> {
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, src, SourceType::tsx()).parse();
    if parsed.diagnostics.has_errors() || !parsed.program.directives.is_empty() {
        return None;
    }
    let [Statement::ExportFromDeclaration(d)] = parsed.program.body.as_slice() else {
        return None;
    };
    if !d.export_kind.is_value() || d.with_clause.is_some() {
        return None;
    }
    let mut component = false;
    let mut metadata = false;
    for s in &d.specifiers {
        if !s.export_kind.is_value() || s.local.name() != s.exported.name() {
            return None;
        }
        match s.local.name().as_ref() {
            "default" => component = true,
            "metadata" => metadata = true,
            _ => return None,
        }
    }
    if !component {
        return None;
    }
    let from = d.source.span.source_text(src);
    let meta = if metadata {
        format!("export {{ metadata }} from {from};\n")
    } else {
        String::new()
    };
    let props = if ts {
        "props: React.ComponentProps<typeof TargetPage>"
    } else {
        "props"
    };
    let mut out = src.to_owned();
    out.replace_range(d.span.start as usize..d.span.end as usize,
        &format!("import TargetPage from {from};\n{meta}export default function Page({props}) {{ return <TargetPage {{...props}} />; }}"));
    Some(out)
}

pub(super) fn adjust(rep: &mut Report) {
    for file in &mut rep.files {
        if file.kind != FileKind::Page || !matches!(fp::ext(&file.target), ".tsx" | ".jsx" | ".js")
        {
            continue;
        }
        if let Some(src) = wrap(&file.text(), file.target.ends_with(".tsx")) {
            file.set_text(src);
            file.rewrites
                .push("wrapped a forwarded default export as a page component".into());
        }
    }
}

#[test]
fn only_pure_page_forwarders_are_wrapped() {
    let src = "// shared\nexport {default, metadata} from './other/page';";
    let out = wrap(src, false).unwrap();
    assert!(out.starts_with("// shared\nimport TargetPage"));
    assert!(out.contains("export { metadata } from './other/page'"));
    assert!(out.contains("<TargetPage {...props} />"));
    assert!(wrap("export { other as default } from './other'", false).is_none());
    assert!(wrap("export { metadata } from './other'", false).is_none());
    assert!(wrap("'use client'; export {default} from './other'", true).is_none());
    assert!(wrap("log(); export {default} from './other'", true).is_none());
}

#[test]
fn forwarded_entries_depend_on_the_final_route_file() {
    use super::PlannedFile;
    let mut rep = Report {
        files: vec![
            PlannedFile::new(FileKind::Page, "app/page.tsx", "src/pages/index.tsx")
                .with_content("export {default, metadata} from './topic/page';"),
            PlannedFile::new(FileKind::Page, "app/topic/page.tsx", "src/pages/topic.tsx"),
            PlannedFile::new(
                FileKind::MetadataRoute,
                "app/twitter-image.tsx",
                "src/pages/twitter-image.tsx",
            )
            .with_content("export { default, alt, size } from './opengraph-image';"),
            PlannedFile::new(
                FileKind::MetadataRoute,
                "app/opengraph-image.tsx",
                "src/pages/opengraph-image.tsx",
            ),
        ],
        ..Report::default()
    };
    adjust(&mut rep);
    super::link_relative_imports(&mut rep);
    assert!(rep.manual.is_empty());
    assert!(
        rep.files[0]
            .text()
            .contains("import TargetPage from './topic'")
    );
    assert_eq!(rep.files[0].dependencies, ["src/pages/topic.tsx"]);
    assert_eq!(rep.files[2].dependencies, ["src/pages/opengraph-image.tsx"]);
}
