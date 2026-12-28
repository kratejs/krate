//! Preserve explicit Tailwind scan roots and standalone styling exports
//! when a Next application moves into the Krate source tree.
use super::localmodules::{load_ts_aliases, relative_specifier};
use super::{FileKind, LocalGraph, PlannedFile, Report, fp, join, re};
use oxc_ast::ast::*;
use oxc_span::{GetSpan, SourceType, Span};
use std::collections::HashMap;

re!(
    SOURCE,
    r#"(?m)^([ \t]*@source[ \t]+)(["'])(\.{1,2}/[a-zA-Z0-9_./-]+)(["'])([ \t]*;)"#
);

fn sources(css: &str, from: &str, to: &str, root: &str) -> String {
    SOURCE
        .replace_all(css, |c: &regex::Captures| {
            let old = fp::join(&[&fp::dir(from), &c[3]]);
            if c[2] != c[4]
                || old == "."
                || old == ".."
                || old.starts_with("../")
                || !std::path::Path::new(&join(root, &old)).is_dir()
            {
                return c[0].to_string();
            }
            let dir = fp::dir(to);
            // Route trees move to pages, their supporting modules to migrated.
            let targets = match old.as_str() {
                "app" | "src/app" | "pages" | "src/pages" => vec![
                    "src/pages".to_string(),
                    format!("src/migrated/{}", old.trim_start_matches("src/")),
                ],
                _ => vec![old],
            };
            targets
                .iter()
                .map(|t| {
                    format!(
                        "{}{}{}{}{}",
                        &c[1],
                        &c[2],
                        relative_specifier(&dir, t, &c[3]),
                        &c[4],
                        &c[5]
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .into_owned()
}

// Only extract cva("...", { ... }) with a closed literal tree. Reject
// references, spreads, getters, computed properties and function calls.
fn literal_tree(o: &ObjectExpression<'_>) -> bool {
    o.properties.iter().all(|p| match p {
        ObjectPropertyKind::ObjectProperty(p)
            if super::nextconfig::key_name(&p.key).is_some() && !p.shorthand =>
        {
            match &p.value {
                Expression::StringLiteral(_) => true,
                Expression::ObjectExpression(inner) => literal_tree(inner),
                _ => false,
            }
        }
        _ => false,
    })
}

fn candidate(text: &str) -> Option<(String, Span)> {
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, text, SourceType::tsx()).parse();
    if parsed.diagnostics.has_errors() {
        return None;
    }
    let mut has_cva = false;
    let mut found = None;
    let mut exports = Vec::new();
    // A route importing only the helper will no longer load the component.
    // Leave its imports and top-level execution intact if splitting could
    // discard a stylesheet, registration or other module initialization.
    for stmt in &parsed.program.body {
        match stmt {
            Statement::ImportDeclaration(d) => {
                let specifiers = d.specifiers.as_ref()?;
                let source = d.source.value.as_str()?;
                let path = source.split(['?', '#']).next()?;
                if specifiers.is_empty()
                    || matches!(
                        fp::ext(path).to_ascii_lowercase().as_str(),
                        ".css" | ".pcss" | ".scss" | ".sass" | ".less" | ".styl"
                    )
                {
                    return None;
                }
                if source == "class-variance-authority" && d.import_kind.is_value() {
                    has_cva |= specifiers.iter().any(|s| {
                        matches!(s, ImportDeclarationSpecifier::ImportSpecifier(_))
                            && s.span().source_text(text) == "cva"
                    });
                }
            }
            Statement::ExportNamedDeclaration(d)
                if d.export_kind.is_value() && d.specifiers.len() > 1 =>
            {
                exports.extend(d.specifiers.iter().map(|s| s.span.source_text(text)));
            }
            Statement::VariableDeclaration(d)
                if d.kind == VariableDeclarationKind::Const && d.declarations.len() == 1 =>
            {
                let decl = &d.declarations[0];
                let name = decl.id.span().source_text(text);
                if found.is_some() || !name.ends_with("Variants") || decl.type_annotation.is_some()
                {
                    return None;
                }
                let Some(Expression::CallExpression(call)) = &decl.init else {
                    return None;
                };
                if call.callee.span().source_text(text) != "cva" || call.type_arguments.is_some() {
                    return None;
                }
                let [Argument::StringLiteral(_), Argument::ObjectExpression(opts)] =
                    call.arguments.as_slice()
                else {
                    return None;
                };
                if !literal_tree(opts) {
                    return None;
                }
                found = Some((name.to_owned(), d.span));
            }
            Statement::FunctionDeclaration(_)
            | Statement::EmptyStatement(_)
            | Statement::TSTypeAliasDeclaration(_)
            | Statement::TSInterfaceDeclaration(_) => {}
            _ => return None,
        }
    }
    let (name, span) = found?;
    (has_cva && exports.contains(&name.as_str())).then_some((name, span))
}

// The new import is extensionless. Check all the frontend's candidates,
// including a directory at the stem and files created by this same plan.
pub(super) fn helper_path_taken(rep: &Report, stem: &str) -> bool {
    use krate_frontend::resolve::SOURCE_EXTENSIONS;
    let occupied = |path: &str| {
        !matches!(std::fs::symlink_metadata(join(&rep.root, path)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    };
    occupied(stem)
        || SOURCE_EXTENSIONS
            .iter()
            .any(|ext| occupied(&format!("{stem}{ext}")))
        || rep.files.iter().any(|p| {
            p.target.strip_prefix(stem).is_some_and(|suffix| {
                suffix.is_empty() || suffix.starts_with('/') || SOURCE_EXTENSIONS.contains(&suffix)
            })
        })
}

// Next accepts project-root /public image imports and jsconfig stylesheet
// aliases. Both become explicit imports relative to the relocated module.
// Only rewrite static import declarations naming ordinary files in the tree.
fn asset_file(root: &str, rel: &str) -> bool {
    let mut path = std::path::PathBuf::from(root);
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        if part.is_empty()
            || part.starts_with('.')
            || part == "node_modules"
            || !part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.@".contains(&c))
        {
            return false;
        }
        path.push(part);
        let Ok(meta) = path.symlink_metadata() else {
            return false;
        };
        if parts.peek().is_none() {
            return meta.is_file();
        }
        if !meta.is_dir() {
            return false;
        }
    }
    false
}

fn asset_imports(rep: &mut Report) {
    let root = &rep.root;
    let mut aliases = None;
    for file in &mut rep.files {
        if !super::localmodules::is_module_source(&file.target) || file.source.is_empty() {
            continue;
        }
        let mut text = file.text();
        if !["/public/", ".css", ".scss", ".sass"]
            .iter()
            .any(|p| text.contains(p))
        {
            continue;
        }
        let alloc = oxc_allocator::Allocator::default();
        let ty = krate_frontend::parse::source_type_for_path(std::path::Path::new(&file.target));
        let parsed = oxc_parser::Parser::new(&alloc, &text, ty).parse();
        if parsed.diagnostics.has_errors() {
            continue;
        }
        let mut edits = Vec::new();
        for stmt in &parsed.program.body {
            let Statement::ImportDeclaration(d) = stmt else {
                continue;
            };
            let Some(spec) = d.source.value.as_str() else {
                continue;
            };
            let ext = fp::ext(spec).to_ascii_lowercase();
            let path = if spec.starts_with("/public/")
                && matches!(
                    ext.as_str(),
                    ".png" | ".jpg" | ".jpeg" | ".webp" | ".gif" | ".avif"
                ) {
                spec[1..].to_owned()
            } else if !spec.starts_with(['.', '/'])
                && matches!(ext.as_str(), ".css" | ".scss" | ".sass")
            {
                let cfg = aliases.get_or_insert_with(|| load_ts_aliases(root));
                let (paths, outside) = cfg.candidates(spec);
                if outside || paths.len() != 1 {
                    continue;
                }
                paths[0].clone()
            } else {
                continue;
            };
            if !asset_file(root, &path) {
                continue;
            }
            let rel = relative_specifier(&fp::dir(&file.target), &path, spec);
            edits.push((d.source.span, serde_json::to_string(&rel).unwrap()));
            file.rewrites.push(format!("import {spec} -> {rel}"));
        }
        if !edits.is_empty() {
            for (span, replacement) in edits.into_iter().rev() {
                text.replace_range(span.start as usize..span.end as usize, &replacement);
            }
            file.set_text(text);
        }
    }
}

pub(super) fn adjust(rep: &mut Report) {
    asset_imports(rep);
    for file in &mut rep.files {
        if file.source.ends_with(".css")
            && file.target != file.source
            && file.text().contains("@source")
        {
            let text = sources(&file.text(), &file.source, &file.target, &rep.root);
            if text != file.text() {
                file.set_text(text);
                file.rewrites
                    .push("rebase Tailwind @source directories".into());
            }
        }
    }
    let mut helpers = HashMap::new();
    for (i, f) in rep.files.iter().enumerate() {
        let Some(base) = f.target.strip_suffix(".tsx") else {
            continue;
        };
        if f.kind != FileKind::Module || !f.text().contains("class-variance-authority") {
            continue;
        }
        let Some((name, span)) = candidate(&f.text()) else {
            continue;
        };
        let stem = format!("{base}.variants");
        if helper_path_taken(rep, &stem) {
            continue;
        }
        let target = format!("{stem}.ts");
        helpers.insert(f.target.clone(), (i, name, span, target));
    }
    if helpers.is_empty() {
        return;
    }
    let graph = LocalGraph::new(rep, HashMap::new());
    let aliases = load_ts_aliases(&rep.root);
    let mut used = std::collections::BTreeSet::new();
    for f in &mut rep.files {
        let mut text = f.text();
        if helpers.contains_key(&f.target)
            || !text.contains("Variants")
            || !super::is_module_source(&f.target)
        {
            continue;
        }
        let alloc = oxc_allocator::Allocator::default();
        let parsed = oxc_parser::Parser::new(&alloc, &text, SourceType::tsx()).parse();
        if parsed.diagnostics.has_errors() {
            continue;
        }
        let mut edits = Vec::new();
        for stmt in &parsed.program.body {
            let Statement::ImportDeclaration(d) = stmt else {
                continue;
            };
            let Some(spec) = d.source.value.as_str() else {
                continue;
            };
            let Some([single @ ImportDeclarationSpecifier::ImportSpecifier(_)]) =
                d.specifiers.as_ref().map(|s| s.as_slice())
            else {
                continue;
            };
            let dir = fp::dir(&f.target);
            let paths = if spec.starts_with('.') {
                vec![fp::join(&[&dir, spec])]
            } else {
                aliases.candidates(spec).0
            };
            let Some(path) = paths
                .iter()
                .map(|p| graph.find_file(p))
                .find(|p| !p.is_empty())
            else {
                continue;
            };
            let Some((_, name, _, target)) = helpers.get(&path) else {
                continue;
            };
            if single.span().source_text(&text) != name {
                continue;
            }
            let rel = relative_specifier(&dir, target, "./helper");
            edits.push((d.source.span, serde_json::to_string(&rel).unwrap()));
            used.insert(path);
        }
        if edits.is_empty() {
            continue;
        }
        for (span, replacement) in edits.into_iter().rev() {
            text.replace_range(span.start as usize..span.end as usize, &replacement);
        }
        f.set_text(text);
        f.rewrites
            .push("import static cva helper outside the component island".into());
    }
    for path in used {
        let (i, name, span, target) = helpers.remove(&path).unwrap();
        let f = &mut rep.files[i];
        let mut text = f.text();
        let module = format!(
            "import {{ cva }} from \"class-variance-authority\";\nexport {}\n",
            span.source_text(&text)
        );
        let rel = relative_specifier(&fp::dir(&path), &target, "./helper");
        text.replace_range(
            span.start as usize..span.end as usize,
            &format!(
                "import {{ {name} }} from {};",
                serde_json::to_string(&rel).unwrap()
            ),
        );
        f.set_text(text);
        f.rewrites.push(format!("extract {name} to {target}"));
        rep.files
            .push(PlannedFile::new(FileKind::Module, "", target).with_content(module));
    }
}

#[test]
fn only_closed_named_variants_are_extractable() {
    let s = r#"import {Tag as Primitive} from "ui/tag"; import {cva, type VariantProps} from "class-variance-authority"; const tagVariants=cva("a",{variant:{x:"b"}}); function Tag(){return <Primitive/>} export {Tag,tagVariants}"#;
    assert!(candidate(s).is_some());
    for expr in ["captured", "...values", "fn()", "{[key]:'x'}", "{...opts}"] {
        assert!(candidate(&s.replace("\"b\"", expr)).is_none());
    }
    for effect in [
        "import './tag.css';",
        "import styles from './tag.module.css?inline';",
        "import './setup';",
        "import {} from './setup';",
        "register(Tag);",
        "const subscription = subscribe();",
        "globalThis.Tag = Tag;",
        "class Init { static { register(Tag); } }",
    ] {
        assert!(candidate(&format!("{s}\n{effect}")).is_none(), "{effect}");
    }
}

#[test]
fn rebase_only_local_source_directories() {
    let tmp = tempfile::tempdir().unwrap();
    for dir in ["src", "app"] {
        std::fs::create_dir(tmp.path().join(dir)).unwrap();
    }
    let css =
        "@source \"../src\";\n@source '../app';\n@source inline('hidden');\n@source '../missing';";
    let result = sources(
        css,
        "app/global.css",
        "src/migrated/app/global.css",
        tmp.path().to_str().unwrap(),
    );
    assert_eq!(
        result,
        "@source \"../..\";\n@source '../../pages';\n@source '.';\n@source inline('hidden');\n@source '../missing';"
    );
}

#[test]
fn extract_only_unambiguous_imports_and_keep_existing_files() {
    let tmp = tempfile::tempdir().unwrap();
    let component = r#"import {cva} from "class-variance-authority"; const tagVariants=cva("a",{variant:{x:"b"}}); function Tag(){} export {Tag,tagVariants}"#;
    std::fs::write(tmp.path().join("tag.tsx"), component).unwrap();
    let mut rep = Report {
        root: tmp.path().to_string_lossy().into_owned(),
        ..Default::default()
    };
    rep.files.push(
        PlannedFile::new(FileKind::Module, "tag.tsx", "tag.tsx").with_content(component.to_owned()),
    );
    for import in [
        "import {tagVariants} from './tag'",
        "import {Tag, tagVariants} from './tag'",
    ] {
        rep.files.push(
            PlannedFile::new(FileKind::Page, "page.tsx", "page.tsx")
                .with_content(import.to_owned()),
        );
    }
    for ext in ["ts", "tsx", "js", "cjs", "json"] {
        let variants = tmp.path().join(format!("tag.variants.{ext}"));
        std::fs::write(&variants, "existing").unwrap();
        adjust(&mut rep);
        assert_eq!(rep.files.len(), 3);
        std::fs::remove_file(variants).unwrap();
    }
    let dir = tmp.path().join("tag.variants");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("index.ts"), "existing").unwrap();
    adjust(&mut rep);
    assert_eq!(rep.files.len(), 3);
    std::fs::remove_dir_all(dir).unwrap();
    rep.files
        .push(PlannedFile::new(FileKind::Module, "", "tag.variants.tsx"));
    adjust(&mut rep);
    assert_eq!(rep.files.len(), 4);
    rep.files.pop();
    adjust(&mut rep);
    assert_eq!(rep.files.len(), 4);
    assert!(rep.files[0].text().contains("./tag.variants"));
    assert!(rep.files[1].text().contains("./tag.variants"));
    assert!(!rep.files[2].text().contains("./tag.variants"));
    assert!(rep.files[3].text().contains("export const tagVariants"));
}

#[test]
fn relocate_only_project_asset_imports() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::write(
        root.join("jsconfig.json"),
        r#"{"compilerOptions":{"paths":{"*":["./*"]}}}"#,
    )
    .unwrap();
    for name in ["public/img/hero.png", "styles/theme.scss", "outside.png"] {
        let p = root.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("public/img"), root.join("public/link")).unwrap();
    let js = r#"import hero from "/public/img/hero.png";
import "styles/theme.scss";
import missing from "/public/missing.png";
import outside from "/public/../outside.png";
import link from "/public/link/hero.png";
const message = 'import hero from "/public/img/hero.png"';
export default function Page() { return <img src={hero} />; }"#;
    let mut rep = Report {
        root: root.to_string_lossy().into_owned(),
        files: vec![
            PlannedFile::new(FileKind::Page, "app/page.js", "src/pages/index.js").with_content(js),
        ],
        ..Default::default()
    };
    asset_imports(&mut rep);
    let expected = js
        .replacen("/public/img/hero.png", "../../public/img/hero.png", 1)
        .replace("styles/theme.scss", "../../styles/theme.scss");
    assert_eq!(rep.files[0].text(), expected);
}
