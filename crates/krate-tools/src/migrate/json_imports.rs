//! Next resolves dynamic JSON imports such as translation catalogues at
//! build time. Emit literal, lazy imports so both client and server bundles
//! resolve them relative to the source module rather than the emitted chunk.

use super::{FileKind, Report};
use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use oxc_span::{SourceType, Span};
use std::path::{Component, Path, PathBuf};

// Modules reached via symlinked parents may live outside the project.
// Never enumerate a context there, even for an otherwise safe prefix.
fn source_parent(root: &str, source: &str) -> Option<PathBuf> {
    let mut path = PathBuf::from(root);
    for part in Path::new(source).parent()?.components() {
        let Component::Normal(name) = part else {
            return None;
        };
        path.push(name);
        if !path.symlink_metadata().ok()?.is_dir() {
            return None;
        }
    }
    Some(path)
}

fn segment(s: &str) -> bool {
    !s.is_empty()
        && s != "node_modules"
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn paths(project: &Path, source_dir: &Path, prefix: &str, nested: bool) -> Option<Vec<String>> {
    // source_parent already checked the ancestry for links. Permit a
    // sibling catalogue, but never walk above the project or enumerate an
    // unnamed parent. Retain the original prefix in lazy import specifiers.
    let mut dir = source_dir.to_owned();
    let mut parts = prefix.strip_suffix('/')?.split('/').peekable();
    match parts.peek().copied()? {
        "." => {
            parts.next();
        }
        ".." => {
            while parts.next_if_eq(&"..").is_some() {
                if !dir.pop() || !dir.starts_with(project) {
                    return None;
                }
            }
        }
        _ => return None,
    }
    parts.peek()?;
    for part in parts {
        if !segment(part) {
            return None;
        }
        dir.push(part);
        if !dir.symlink_metadata().ok()?.is_dir() {
            return None;
        }
    }
    let mut subdirs = vec![(dir.clone(), prefix.to_owned())];
    let mut remaining = 4096_usize;
    if nested {
        subdirs.clear();
        for item in dir.read_dir().ok()? {
            remaining = remaining.checked_sub(1)?;
            let entry = item.ok()?;
            let name = entry.file_name().into_string().ok()?;
            if entry.file_type().ok()?.is_dir() && name != "node_modules" && !name.starts_with('.')
            {
                if !segment(&name) {
                    return None;
                }
                subdirs.push((entry.path(), format!("{prefix}{name}/")));
            }
            if subdirs.len() > 256 {
                return None;
            }
        }
    }
    let mut files = Vec::new();
    for (dir, base) in subdirs {
        for item in dir.read_dir().ok()? {
            remaining = remaining.checked_sub(1)?;
            let entry = item.ok()?;
            let name = entry.file_name().into_string().ok()?;
            if entry.file_type().ok()?.is_file()
                && !name.starts_with('.')
                && let Some(stem) = name.strip_suffix(".json")
            {
                if !segment(stem) {
                    // A partial table would silently reject a valid import.
                    return None;
                }
                files.push(format!("{base}{name}"));
            }
            if files.len() > 1024 {
                return None;
            }
        }
    }
    files.sort();
    (!files.is_empty()).then_some(files)
}

struct Imports<'s> {
    source: &'s str,
    project: &'s Path,
    dir: &'s Path,
    edits: Vec<(Span, String)>,
}

impl<'a> Visit<'a> for Imports<'_> {
    fn visit_import_expression(&mut self, expr: &ImportExpression<'a>) {
        let Expression::TemplateLiteral(t) = &expr.source else {
            return;
        };
        if expr.options.is_some()
            || expr.phase.is_some()
            || !t
                .expressions
                .iter()
                .all(|e| matches!(e, Expression::Identifier(_)))
        {
            return;
        }
        let (prefix, nested) = match t.quasis.as_slice() {
            [prefix, end] if end.value.raw == ".json" => (prefix, false),
            [prefix, separator, end] if separator.value.raw == "/" && end.value.raw == ".json" => {
                (prefix, true)
            }
            _ => return,
        };
        let Some(files) = paths(self.project, self.dir, prefix.value.raw.as_str(), nested) else {
            return;
        };
        let mut code = String::from("((path) => { switch (path) {\n");
        for file in files {
            code.push_str(&format!("case '{file}': return import('{file}');\n"));
        }
        code.push_str(
            "default: return Promise.reject(new Error('Unknown JSON module: ' + path));\n} })(",
        );
        code.push_str(t.span.source_text(self.source));
        code.push(')');
        self.edits.push((expr.span, code));
    }
}

pub(super) fn adjust(rep: &mut Report) {
    for f in &mut rep.files {
        if f.kind != FileKind::Module || f.target != f.source {
            continue;
        }
        let Ok(src) = std::str::from_utf8(&f.content) else {
            continue;
        };
        if !src.contains(".json`") || !src.contains("import") {
            continue;
        }
        let Some(dir) = source_parent(&rep.root, &f.source) else {
            continue;
        };
        let alloc = oxc_allocator::Allocator::default();
        let parsed = oxc_parser::Parser::new(&alloc, src, SourceType::tsx()).parse();
        if parsed.diagnostics.has_errors() {
            continue;
        }
        let mut imports = Imports {
            source: src,
            project: Path::new(&rep.root),
            dir: &dir,
            edits: Vec::new(),
        };
        imports.visit_program(&parsed.program);
        if imports.edits.is_empty() {
            continue;
        }
        let mut src = src.to_owned();
        for (span, replacement) in imports.edits.into_iter().rev() {
            src.replace_range(span.start as usize..span.end as usize, &replacement);
        }
        f.set_text(src);
        f.rewrites
            .push("resolved local JSON templates into lazy imports of the matching files".into());
    }
}

#[test]
fn uncertain_json_contexts_are_left_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join("src/lang")).unwrap();
    for name in ["en.json", "en.usa.json"] {
        std::fs::write(root.join("src/lang").join(name), "{}").unwrap();
    }
    assert!(paths(root, &root.join("src"), "./lang/", false).is_none());
    let root_text = root.to_string_lossy();
    assert!(source_parent(&root_text, "../src/file.ts").is_none());
    assert!(source_parent(&root_text, "/src/file.ts").is_none());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("src"), root.join("link")).unwrap();
        assert!(source_parent(&root_text, "link/file.ts").is_none());
    }
}

#[test]
fn lazy_local_json_templates_match_only_regular_files_below_the_prefix() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for name in [
        "id/home.json",
        "en/home.json",
        "en/home.js",
        "en/deep/menu.json",
        "menu.json",
    ] {
        let file = root.join("src/lang").join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "{}").unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("src/lang/en"), root.join("src/lang/link")).unwrap();
    let path = "src/catalogue.ts";
    let text = r#"const one = (name: string) => import(`./lang/${name}.json`);
const two = (lang: string, name: string) => import(`./lang/${lang}/${name}.json`);
const outside = (name: string) => import(`../${name}.json`);"#;
    let mut rep = Report {
        root: root.to_string_lossy().into_owned(),
        files: vec![super::PlannedFile::new(FileKind::Module, path, path).with_content(text)],
        ..Default::default()
    };
    adjust(&mut rep);
    let code = rep.files[0].text();
    assert_eq!(code.matches("case '").count(), 3, "{code}");
    for spec in [
        "./lang/en/home.json",
        "./lang/id/home.json",
        "./lang/menu.json",
    ] {
        assert!(code.contains(&format!("return import('{spec}')")), "{code}");
    }
    assert!(code.contains("import(`../${name}.json`)"));
    let alloc = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, &code, SourceType::tsx()).parse();
    assert!(!parsed.diagnostics.has_errors());
}

#[test]
fn sibling_catalogue_imports_stay_inside_the_project() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("project");
    let dir = root.join("ui/loaders");
    std::fs::create_dir_all(&dir).unwrap();
    for path in [
        "project/ui/labels/es.json",
        "project/shared/it/menu.json",
        "outside/es.json",
    ] {
        let file = tmp.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "{}").unwrap();
    }
    let path = "ui/loaders/catalogue.ts";
    let src = r#"const labels = code => import(`../labels/${code}.json`);
const menus = (code, name) => import(`../../shared/${code}/${name}.json`);
const outside = code => import(`../../../outside/${code}.json`);"#;
    let mut rep = Report {
        root: root.to_string_lossy().into_owned(),
        files: vec![super::PlannedFile::new(FileKind::Module, path, path).with_content(src)],
        ..Default::default()
    };
    adjust(&mut rep);
    let text = rep.files[0].text();
    assert!(
        text.contains("case '../labels/es.json': return import('../labels/es.json');"),
        "{text}"
    );
    assert!(
        text.contains(
            "case '../../shared/it/menu.json': return import('../../shared/it/menu.json');"
        ),
        "{text}"
    );
    assert!(
        text.contains("import(`../../../outside/${code}.json`)"),
        "{text}"
    );
    assert!(paths(&root, &dir, "../", false).is_none());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(tmp.path().join("outside"), root.join("ui/link")).unwrap();
        assert!(paths(&root, &dir, "../link/", false).is_none());
    }
}
