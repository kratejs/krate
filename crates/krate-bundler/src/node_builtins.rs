//! Node built-ins in browser code. Server code of a page can import one, and
//! the browser bundle drops that code when nothing there uses it; so a
//! built-in is a module without side effects here, one per importer, and only
//! one that is still in the bundle is an error, at the import that needs it.

use std::collections::BTreeSet;

use krate_diag::Diagnostic;
use oxc_ast::ast::{ImportDeclarationSpecifier, Statement};

const PREFIX: &str = "\0krate:node-builtin:";

/// The module id of the built-in `spec` as `importer` imports it.
pub(crate) fn id(spec: &str, importer: &str) -> String {
    format!("{PREFIX}{spec}?{importer}")
}

/// The built-in and the importer of such a module id.
fn parts(id: &str) -> Option<(&str, &str)> {
    id.strip_prefix(PREFIX)?.split_once('?')
}

/// The module that imports a built-in, of its module id.
pub(crate) fn importer(id: &str) -> Option<&str> {
    parts(id).map(|(_, importer)| importer)
}

/// The specifiers a module imports for what they do: `import "./init"`.
pub(crate) fn effect_imports(path: &str, code: &str) -> Vec<String> {
    krate_frontend::with_allocator(|alloc| {
        let st = crate::islands::source_type(path);
        let ret = oxc_parser::Parser::new(alloc, code, st).parse();
        ret.program
            .body
            .iter()
            .filter_map(|s| match s {
                Statement::ImportDeclaration(d) if d.specifiers.is_none() => {
                    d.source.value.as_str().map(str::to_owned)
                }
                _ => None,
            })
            .collect()
    })
}

/// The module: a value for each name the importer takes.
pub(crate) fn module(id: &str, read: impl Fn(&str) -> Option<String>) -> Option<String> {
    let (spec, importer) = parts(id)?;
    let names = read(importer).map_or_else(BTreeSet::new, |s| names(importer, &s, spec));
    let value = format!("/* @__PURE__ */ Object({spec:?})");
    let mut out = format!("export default {value};\n");
    for (i, name) in names.iter().filter(|n| *n != "default").enumerate() {
        out.push_str(&format!(
            "const v{i} = {value};\nexport {{ v{i} as {name} }};\n"
        ));
    }
    Some(out)
}

/// The error for a built-in the browser bundle still uses. `project` is the
/// project's module that leads to it, which imports it or a package that does.
pub(crate) fn error(
    id: &str,
    project: Option<&str>,
    read: impl Fn(&str) -> Option<String>,
) -> Option<Diagnostic> {
    let (spec, importer) = parts(id)?;
    let file = project.unwrap_or(importer);
    let package = (file != importer).then(|| package_of(importer)).flatten();
    let source = read(file).unwrap_or_default();
    let wanted = package.unwrap_or(spec);
    let (mut line, mut col, mut text) = (0, 0, "");
    for (i, l) in source.lines().enumerate() {
        let at = l.match_indices(wanted).map(|(at, _)| at).find(|&at| {
            let after = l[at + wanted.len()..].chars().next();
            l[..at].ends_with(['"', '\'']) && matches!(after, Some('"' | '\'' | '/'))
        });
        if let Some(at) = at {
            (line, col, text) = (i as i64 + 1, l[..at].chars().count() as i64, l);
            break;
        }
    }
    let through = package.map_or_else(String::new, |p| format!(" ({p} imports it)"));
    let mut d = Diagnostic::error(format!(
        "could not resolve {spec:?}{through}: Node built-ins do not exist in the browser, and code that runs there uses it"
    ))
    .with_code("KR8009")
    .with_span(file, line, col)
    .with_hint("move the code that needs Node into a server component, an API route or a server action and pass its result as props, or keep what the browser uses in a module of its own; in the browser crypto.subtle stands for crypto");
    d.source = text.trim_end_matches('\r').to_owned();
    Some(d)
}

/// The name of the package a file is installed in.
fn package_of(path: &str) -> Option<&str> {
    let dir = "node_modules/";
    let rest = &path[path.replace('\\', "/").rfind(dir)? + dir.len()..];
    let mut ends = rest.match_indices(['/', '\\']).map(|(i, _)| i);
    let first = ends.next()?;
    let end = if rest.starts_with('@') {
        ends.next()?
    } else {
        first
    };
    Some(&rest[..end])
}

/// The names a module imports from `spec`, and the members it reads of the
/// whole module.
fn names(path: &str, source: &str, spec: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    krate_frontend::with_allocator(|alloc| {
        let st = crate::islands::source_type(path);
        let ret = oxc_parser::Parser::new(alloc, source, st).parse();
        for stmt in &ret.program.body {
            match stmt {
                Statement::ImportDeclaration(d) if d.source.value == spec => {
                    for s in d.specifiers.iter().flatten() {
                        match s {
                            ImportDeclarationSpecifier::ImportSpecifier(s) => {
                                out.insert(s.imported.name().to_string());
                            }
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {}
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                                out.extend(members(source, s.local.name.as_str()));
                            }
                        }
                    }
                }
                Statement::ExportFromDeclaration(d) if d.source.value == spec => {
                    out.extend(d.specifiers.iter().map(|s| s.local.name().to_string()));
                }
                _ => {}
            }
        }
    });
    out.retain(|n| oxc_syntax::identifier::is_identifier_name(n));
    out
}

/// `X` of every `ns.X` in the text.
fn members(source: &str, ns: &str) -> BTreeSet<String> {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    source
        .match_indices(ns)
        .filter(|(at, _)| !source[..*at].ends_with(word))
        .filter_map(|(at, _)| {
            let rest = source[at + ns.len()..].strip_prefix('.')?;
            let end = rest.find(|c| !word(c)).unwrap_or(rest.len());
            (end > 0).then(|| rest[..end].to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_builtin_has_what_its_importer_takes() {
        let source = "import fs, { readFile as read } from 'node:fs';\nimport * as c from \"node:fs\";\nexport { stat } from 'node:fs';\nread(c.constants);\n";
        let id = id("node:fs", "/p/a.ts");
        let read = |p: &str| (p == "/p/a.ts").then(|| source.to_owned());
        let module = module(&id, read).unwrap();
        for name in ["default", "readFile", "stat", "constants"] {
            let named = format!(" as {name} }}");
            assert!(module.contains(&named) || name == "default", "{module}");
        }
        let d = error(&id, Some("/p/a.ts"), read).unwrap();
        assert_eq!((d.file.as_str(), d.line, d.col), ("/p/a.ts", 1, 38));
        assert_eq!(super::module("/p/a.ts", read), None);
        let id = super::id("fs", "/p/node_modules/@a/b/c/d.js");
        let read = |_: &str| Some("let x;\nimport { e } from '@a/b/c';\n".to_owned());
        let d = error(&id, Some("/p/a.ts"), read).unwrap();
        assert_eq!((d.file.as_str(), d.line, d.col), ("/p/a.ts", 2, 19));
        assert!(d.message.contains("(@a/b imports it)"), "{}", d.message);
    }
}
