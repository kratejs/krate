use super::{FileKind, PlannedFile, Report, ast, target_path};
use oxc_ast::{AstKind, ast::*};
use oxc_span::GetSpan;
use std::collections::BTreeSet;

fn edits(src: &str, mut changes: Vec<(oxc_span::Span, String)>) -> String {
    changes.sort_by_key(|e| e.0.start);
    let mut out = src.to_owned();
    for (span, replacement) in changes.into_iter().rev() {
        out.replace_range(span.start as usize..span.end as usize, &replacement);
    }
    out
}

pub(super) fn decorative_svg(src: &str, path: &str) -> String {
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, src, ast::source_type_for(path)).parse();
    if parsed.diagnostics.has_errors() {
        return src.into();
    }
    let semantic = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    let mut icons = Vec::new();
    for stmt in &parsed.program.body {
        if let Statement::ImportDeclaration(d) = stmt
            && d.source.value.as_str().is_some_and(|s| s.ends_with(".svg"))
            && !d.import_kind.is_type()
        {
            for spec in d.specifiers.iter().flatten() {
                if let ImportDeclarationSpecifier::ImportDefaultSpecifier(i) = spec
                    && let Some(id) = i.local.symbol_id.get()
                {
                    icons.push(id);
                }
            }
        }
    }
    let mut changes = vec![];
    for (id, node) in semantic.nodes().iter_enumerated() {
        let AstKind::JSXElement(el) = node.kind() else {
            continue;
        };
        let tag = &el.opening_element;
        if el.closing_element.is_some()
            || !tag.attributes.is_empty()
            || tag.type_arguments.is_some()
        {
            continue;
        }
        let JSXElementName::IdentifierReference(name) = &tag.name else {
            continue;
        };
        let Some(reference) = name.reference_id.get() else {
            continue;
        };
        if !semantic
            .scoping()
            .get_reference(reference)
            .symbol_id()
            .is_some_and(|s| icons.contains(&s))
        {
            continue;
        }
        let labelled = semantic
            .nodes()
            .ancestor_kinds(id)
            .take_while(|a| matches!(a, AstKind::JSXElement(_) | AstKind::JSXFragment(_)))
            .any(|a| {
                let AstKind::JSXElement(p) = a else {
                    return false;
                };
                p.opening_element.attributes.iter().any(|attr| {
                    let JSXAttributeItem::Attribute(attr) = attr else {
                        return false;
                    };
                    matches!(&attr.name,JSXAttributeName::Identifier(n) if n.name == "aria-label")
                        && attr.value.is_some()
                })
            });
        if labelled {
            changes.push((el.span, format!(r#"<img src={{{}}} alt="" />"#, name.name)));
        }
    }
    edits(src, changes)
}

fn script_paths(src: &str, path: &str) -> String {
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, src, ast::source_type_for(path)).parse();
    if parsed.diagnostics.has_errors() {
        return src.into();
    }
    let semantic = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    let mut changes = vec![];
    for node in semantic.nodes().iter() {
        let AstKind::CallExpression(call) = node.kind() else {
            continue;
        };
        if !matches!(
            call.callee.span().source_text(src),
            "path.join" | "path.resolve"
        ) {
            continue;
        }
        let [Argument::Identifier(base), args @ ..] = call.arguments.as_slice() else {
            continue;
        };
        if base.name != "__dirname" {
            continue;
        }
        let depth = path.matches('/').count();
        if args.len() <= depth
            || !args[..depth]
                .iter()
                .all(|arg| matches!(arg,Argument::StringLiteral(s) if s.value==".."))
        {
            continue;
        }
        if let Argument::StringLiteral(s) = &args[depth]
            && s.value == "pages"
        {
            changes.push((s.span, "'src', 'pages'".into()));
        }
    }
    edits(src, changes)
}

pub(super) fn inspect(rep: &mut Report, report_steps: bool) {
    let Ok(data) = std::fs::read(super::join(&rep.root, "package.json")) else {
        return;
    };
    let Ok(pkg) = serde_json::from_slice::<serde_json::Value>(&data) else {
        return;
    };
    let scripts = &pkg["scripts"];
    let build = scripts["build"].as_str().unwrap_or_default();
    if report_steps
        && (build.contains("&&")
            || scripts["prebuild"].is_string()
            || scripts["postbuild"].is_string())
    {
        rep.warn("Verification runs Krate directly. Review package.json build, prebuild and postbuild commands and run required generators before verifying.".to_string());
    }
    if rep.move_aside.iter().any(|p| p == "pages") {
        for step in build.split("&&") {
            let mut fields = step.split_whitespace();
            if fields.next() != Some("node") {
                continue;
            }
            let Some(name) = fields.next() else { continue };
            let name = name.strip_prefix("./").unwrap_or(name);
            if name
                .split('/')
                .any(|part| matches!(part, "." | ".." | "node_modules" | ".git" | ".krate" | ""))
            {
                continue;
            }
            if !name.ends_with(".js") && !name.ends_with(".cjs") && !name.ends_with(".mjs") {
                continue;
            }
            if rep.files.iter().any(|f| f.target == name) {
                continue;
            }
            let Ok(path) = target_path(&rep.root, name) else {
                continue;
            };
            let Ok(src) = std::fs::read_to_string(path) else {
                continue;
            };
            let out = script_paths(&src, name);
            if out != src {
                let mut file = PlannedFile::new(FileKind::Module, name, name).with_content(out);
                file.rewrites
                    .push("updated build script paths to src/pages".into());
                rep.files.push(file);
            } else if src.contains("pages") {
                rep.warn(format!(
                    "{name} may reference the moved pages tree. Review its paths before building."
                ));
            }
        }
    }
}

pub(super) fn environment(rep: &mut Report) {
    let mut names = BTreeSet::new();

    for file in &rep.files {
        if !file.content.windows(12).any(|s| s == b"process.env.") {
            continue;
        }
        let src = file.text();

        let alloc = oxc_allocator::Allocator::default();
        let parsed =
            oxc_parser::Parser::new(&alloc, &src, ast::source_type_for(&file.target)).parse();
        if parsed.diagnostics.has_errors() {
            continue;
        }
        let semantic = oxc_semantic::SemanticBuilder::new()
            .with_build_nodes(true)
            .build(&parsed.program)
            .semantic;
        for node in semantic.nodes().iter() {
            if let AstKind::StaticMemberExpression(m) = node.kind()
                && m.object.span().source_text(&src) == "process.env"
                && m.property.name != "NODE_ENV"
            {
                names.insert(m.property.name.to_string());
            }
        }
    }
    if rep
        .files
        .iter()
        .any(|f| f.kind == FileKind::Package && f.text().contains("@krate/auth"))
    {
        rep.warn("Check AUTH_SECRET and configure AUTH_URL or AUTH_TRUST_HOST for the deployment. Verify native sign-in dependencies such as bcrypt after installation.".to_string());
    }
    if !names.is_empty() {
        rep.warn(format!("Review environment variables referenced by migrated code before verification (some may be optional): {}",names.into_iter().collect::<Vec<_>>().join(", ")));
    }
}

#[test]
fn scoped_rewrites() {
    let src = "import Logo from './logo.svg';const a=<a aria-label='home'><div><Logo /></div></a>;function X(Logo){return <a aria-label='a'><Logo /></a>} const b=<Logo />;";
    let output = decorative_svg(src, "x.tsx");
    assert_eq!(output.matches("<img").count(), 1);
    assert_eq!(output.matches("<Logo").count(), 2);
    let src = "path.join(__dirname,'..','pages','posts'); path.join(__dirname,'pages'); // path.join(__dirname,'..','pages')";
    assert_eq!(
        script_paths(src, "scripts/rss.js")
            .matches("'src', 'pages'")
            .count(),
        1
    );
}
