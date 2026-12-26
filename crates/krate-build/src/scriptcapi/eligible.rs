//! What keeps an API route from running in the scriptc server, seen in its
//! source: exports that the server cannot call, and what the server does not
//! have. A route that used it would compile and then misbehave.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use krate_frontend::ImportResolver;
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_span::SourceType;

/// Modules whose helpers need the request store. The server has none.
const PACKAGES: [&str; 2] = ["@krate", "next"];
/// Properties of a request, by name.
const MEMBERS: [&str; 2] = ["cookies", "nextUrl"];
const CALLS: [&str; 6] = [
    "after",
    "revalidatePath",
    "revalidateTag",
    "cookies",
    "headers",
    "draftMode",
];

/// A reason, and its place.
#[derive(Debug)]
pub struct Finding {
    pub file: PathBuf,
    pub line: u32,
    pub column: u32,
    pub message: String,
    pub hint: String,
}

impl Finding {
    /// About a file as a whole.
    pub fn whole(file: &Path, message: String) -> Finding {
        Finding {
            file: file.to_owned(),
            line: 1,
            column: 1,
            message,
            hint: String::new(),
        }
    }
}

fn source_type(file: &Path) -> SourceType {
    let t = SourceType::from_path(file).unwrap_or_default();
    if t.is_typescript() {
        t
    } else {
        t.with_jsx(true)
    }
}

/// The HTTP methods a route exports, or why it cannot be compiled.
pub fn methods(file: &Path) -> Result<Vec<&'static str>, String> {
    let src = std::fs::read_to_string(file).map_err(|e| format!("it cannot be read: {e}"))?;
    let alloc = Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, &src, source_type(file)).parse();
    let mut names = HashSet::new();
    for s in &ret.program.body {
        match s {
            Statement::ExportDefaultDeclaration(_) => {
                return Err("it has a default export, which scriptc does not compile".into());
            }
            Statement::ExportAllDeclaration(d) if d.exported.is_none() => {
                return Err(
                    "it re-exports with `export *`, so its handlers cannot be listed".into(),
                );
            }
            Statement::ExportDeclaration(d) => match &d.declaration {
                Declaration::FunctionDeclaration(f) => {
                    names.extend(f.id.iter().map(|i| i.name.to_string()));
                }
                Declaration::VariableDeclaration(v) => names.extend(
                    (v.declarations.iter())
                        .flat_map(|d| d.id.get_binding_identifiers())
                        .map(|i| i.name.to_string()),
                ),
                _ => {}
            },
            Statement::ExportNamedDeclaration(d) => {
                names.extend(d.specifiers.iter().map(|s| s.exported.name().to_string()));
            }
            Statement::ExportFromDeclaration(d) => {
                names.extend(d.specifiers.iter().map(|s| s.exported.name().to_string()));
            }
            _ => {}
        }
    }
    let found: Vec<_> = (super::METHODS.into_iter())
        .filter(|m| names.contains(*m))
        .collect();
    if found.is_empty() {
        return Err("it exports no GET, POST or other HTTP method by name".into());
    }
    Ok(found)
}

#[derive(Default)]
struct Scan {
    /// The first thing the server does not have, by its place in the file.
    found: Option<(u32, String)>,
    imports: Vec<(u32, String)>,
}

impl Scan {
    fn set(&mut self, at: u32, what: String) {
        if self.found.as_ref().is_none_or(|(p, _)| at < *p) {
            self.found = Some((at, what));
        }
    }

    fn import(&mut self, at: u32, spec: &StringLiteral<'_>) {
        let spec = spec.value.as_str().unwrap_or_default();
        let package = spec.split('/').next().unwrap_or_default();
        if PACKAGES.contains(&package) {
            self.set(at, format!("it imports {spec}, whose helpers need Node"));
        } else {
            self.imports.push((at, spec.to_owned()));
        }
    }
}

impl<'a> Visit<'a> for Scan {
    fn visit_import_declaration(&mut self, d: &ImportDeclaration<'a>) {
        if !d.import_kind.is_type() {
            self.import(d.span.start, &d.source);
        }
    }

    fn visit_export_from_declaration(&mut self, d: &ExportFromDeclaration<'a>) {
        if !d.export_kind.is_type() {
            self.import(d.span.start, &d.source);
        }
    }

    fn visit_export_all_declaration(&mut self, d: &ExportAllDeclaration<'a>) {
        if !d.export_kind.is_type() {
            self.import(d.span.start, &d.source);
        }
    }

    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        let name = m.property.name.as_str();
        if MEMBERS.contains(&name) {
            self.set(
                m.property.span.start,
                format!("it uses request.{name}, which the scriptc server does not have"),
            );
        }
        walk::walk_static_member_expression(self, m);
    }

    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if let Expression::Identifier(id) = &c.callee
            && CALLS.contains(&id.name.as_str())
        {
            self.set(
                id.span.start,
                format!(
                    "it calls {}(), which the scriptc server does not have",
                    id.name
                ),
            );
        }
        walk::walk_call_expression(self, c);
    }
}

/// The first use of something the server does not have, in a route or in a
/// module of the project that it imports.
pub fn finding(root: &Path, file: &Path, resolver: &ImportResolver) -> Option<Finding> {
    let mut seen = HashSet::new();
    let mut next = vec![file.to_owned()];
    while let Some(file) = next.pop() {
        if !seen.insert(file.clone()) {
            continue;
        }
        let Ok(src) = std::fs::read_to_string(&file) else {
            continue;
        };
        let alloc = Allocator::default();
        let ret = oxc_parser::Parser::new(&alloc, &src, source_type(&file)).parse();
        let mut scan = Scan::default();
        scan.visit_program(&ret.program);
        if let Some((at, message)) = scan.found {
            let before = &src[..at as usize];
            let column = before.rsplit('\n').next().unwrap_or_default();
            return Some(Finding {
                line: before.matches('\n').count() as u32 + 1,
                column: column.chars().count() as u32 + 1,
                message,
                hint: String::new(),
                file,
            });
        }
        for (_, spec) in scan.imports.iter().rev() {
            let to = resolver.resolve(&file.to_string_lossy(), spec);
            let path = PathBuf::from(&to);
            if !to.is_empty()
                && path.starts_with(root)
                && !krate_frontend::resolve::in_node_modules(&to)
                && path.is_file()
            {
                next.push(path);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a directory");
        for (name, text) in files {
            let file = dir.path().join(name);
            std::fs::create_dir_all(file.parent().expect("a parent")).expect("a directory");
            std::fs::write(file, text).expect("a file");
        }
        dir
    }

    #[test]
    fn what_the_server_does_not_have_is_found_with_its_place() {
        let get = "export function GET(request: any) {\n  ";
        let cases = [
            (
                "import { x } from '@krate/runtime';\nexport function GET() {}".into(),
                1,
                "@krate/runtime",
            ),
            (
                "import { NextResponse } from 'next/server';\n".into(),
                1,
                "next/server",
            ),
            (
                format!("{get}return request.cookies;\n}}"),
                2,
                "request.cookies",
            ),
            (
                format!("{get}return request.nextUrl.pathname;\n}}"),
                2,
                "request.nextUrl",
            ),
            (format!("{get}after(() => {{}});\n}}"), 2, "after()"),
            (
                format!("{get}revalidatePath('/x');\n}}"),
                2,
                "revalidatePath()",
            ),
            (format!("{get}return headers();\n}}"), 2, "headers()"),
        ];
        for (text, line, what) in cases {
            let dir = site(&[("src/api/r.ts", &text)]);
            let file = dir.path().join("src/api/r.ts");
            let f = finding(dir.path(), &file, &ImportResolver::default()).expect(what);
            assert_eq!(f.line, line, "{what}");
            assert!(f.message.contains(what), "{}", f.message);
        }
    }

    #[test]
    fn modules_of_the_project_are_read_too() {
        let dir = site(&[
            (
                "src/api/r.ts",
                "import { h } from '../lib/a';\nexport function GET() { return h; }",
            ),
            ("src/lib/a.ts", "export { h } from './b.js';"),
            (
                "src/lib/b.ts",
                "export const h = 1;\nexport const f = (r: any) => r.nextUrl;",
            ),
        ]);
        let r = dir.path().join("src/api/r.ts");
        let f = finding(dir.path(), &r, &ImportResolver::default()).expect("a finding");
        assert!(f.file.ends_with("src/lib/b.ts") && f.line == 2, "{f:?}");
    }

    #[test]
    fn a_route_of_web_standards_is_fine() {
        let dir = site(&[(
            "src/api/r.ts",
            "import type { NextRequest } from 'next/server';\nimport { createHash } from 'node:crypto';\nexport const GET = (request: Request) => Response.json({ c: request.headers.get('cookie') });\nasync function add() { return new Response(); }\nexport { add as POST };",
        )]);
        let r = dir.path().join("src/api/r.ts");
        let found = finding(dir.path(), &r, &ImportResolver::default());
        assert!(found.is_none(), "{found:?}");
        assert_eq!(methods(&r), Ok(vec!["GET", "POST"]));
    }

    #[test]
    fn routes_without_handlers_by_name() {
        for (text, why) in [
            ("export default () => {}", "default export"),
            ("export * from './x'", "export *"),
            ("export const x = 1", "no GET"),
        ] {
            let dir = site(&[("r.ts", text)]);
            let e = methods(&dir.path().join("r.ts")).expect_err(why);
            assert!(e.contains(why), "{e}");
        }
    }
}
