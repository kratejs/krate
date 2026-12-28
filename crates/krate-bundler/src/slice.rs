//! A module cut down to some of its exports and what they depend on.
//!
//! Build-time evaluation of `generateStaticParams` (and of metadata) needs
//! a few exports of a page, not the page: its component, the JSX around it
//! and every import only the component uses would also load, and a module
//! that cannot run at build time (one that touches `document`, a client
//! package, a server-only file) would fail an evaluation that never reads
//! it. [`slice_module`] keeps the statements the named exports reach and
//! the import bindings they read, the port of Go's `sliceModule`.
//!
//! The cut works on the oxc AST and prints the kept statements with
//! oxc_codegen. When other top-level code could change what the kept code
//! reads (a call or an assignment at load), the module is not sliced.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use oxc_allocator::{Allocator, Vec as AVec};
use oxc_ast::ast::{
    BindingPattern, Declaration, ExportDefaultDeclarationKind, ImportDeclarationSpecifier,
    ImportOrExportKind, ModuleExportName, Program, Statement, TSType, VariableDeclarationKind,
};
use oxc_ast_visit::Visit;
use oxc_codegen::Codegen;
use oxc_parser::Parser;
use oxc_span::SourceType;

/// A module reduced to the dependency closure of some exports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleSlice {
    /// Where the slice pretends to live: beside the original, so its
    /// relative imports resolve the same way.
    pub path: PathBuf,
    /// The reduced module (TypeScript and JSX kept as written).
    pub source: String,
}

/// The module at `path` (with `source`) reduced to the closure of the
/// named exports. None when the closure cannot be isolated safely: the
/// module does not parse, an export is not a plain declaration, or other
/// top-level code could change what the closure reads. A module that
/// exports none of the names slices to an empty module.
pub fn slice_module(path: &Path, source: &str, exports: &[&str]) -> Option<ModuleSlice> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "tsx" | "ts" | "jsx" | "js" | "mts" | "mjs") {
        return None;
    }
    let alloc = Allocator::default();
    let st = SourceType::from_path(path).ok()?;
    let parsed = Parser::new(&alloc, source, st).parse();
    // A parse error leaves the program partial; slicing it would hide it.
    if parsed.diagnostics.has_errors() {
        return None;
    }
    let mut program = parsed.program;
    let name = path.file_name()?.to_string_lossy();
    let slice_path = path.with_file_name(format!(".krate-slice-{name}"));
    let keep = plan(&program, exports)?;
    let Some(keep) = keep else {
        return Some(ModuleSlice {
            path: slice_path,
            source: "export {};\n".into(),
        });
    };
    rebuild(&alloc, &mut program, &keep);
    let code = Codegen::new().build(&program).code;
    Some(ModuleSlice {
        path: slice_path,
        source: code,
    })
}

/// What a slice keeps: the statements (by index), which of them declare
/// a requested export (they stay exported), and the import bindings read.
struct Keep {
    stmts: BTreeSet<usize>,
    roots: BTreeSet<usize>,
    imports: BTreeSet<String>,
}

#[derive(Clone, Copy)]
struct Binding {
    stmt: usize,
    mutable: bool,
}

/// Plans the cut. None: the module cannot be sliced. Some(None): it
/// exports none of the names, so nothing of it is needed.
fn plan(program: &Program<'_>, exports: &[&str]) -> Option<Option<Keep>> {
    let body = &program.body;
    let refs: Vec<BTreeSet<String>> = body.iter().map(references).collect();
    let mut decls: BTreeMap<String, Binding> = BTreeMap::new();
    let mut imports: BTreeMap<String, usize> = BTreeMap::new();
    for (i, stmt) in body.iter().enumerate() {
        match stmt {
            Statement::ImportDeclaration(imp) => {
                for spec in imp.specifiers.iter().flatten() {
                    imports.insert(spec.local().name.to_string(), i);
                }
            }
            Statement::ExportDeclaration(ex) => declare(&ex.declaration, i, &mut decls),
            Statement::ExportDefaultDeclaration(ex) => {
                let id = match &ex.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => f.id.as_ref(),
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => c.id.as_ref(),
                    _ => None,
                };
                if let Some(id) = id {
                    decls.insert(
                        id.name.to_string(),
                        Binding {
                            stmt: i,
                            mutable: false,
                        },
                    );
                }
            }
            other => {
                if let Some(d) = other.as_declaration() {
                    declare(d, i, &mut decls);
                }
            }
        }
    }

    let mut roots = BTreeSet::new();
    for name in exports {
        match exported_decl(program, name) {
            Export::None => {}
            Export::Opaque => return None,
            Export::Decl(i) => {
                roots.insert(i);
            }
        }
    }
    if roots.is_empty() {
        return Some(None);
    }

    let mut stmts = roots.clone();
    let mut need = BTreeSet::new();
    let mut queue: VecDeque<usize> = roots.iter().copied().collect();
    while let Some(i) = queue.pop_front() {
        for name in &refs[i] {
            if imports.contains_key(name) {
                need.insert(name.clone());
            } else if let Some(d) = decls.get(name)
                && stmts.insert(d.stmt)
            {
                queue.push_back(d.stmt);
            }
        }
    }

    // Top-level code outside the closure must not touch what the closure
    // reads: declarations only run when called, anything else runs at load.
    let local: BTreeSet<&str> = decls
        .iter()
        .filter(|(_, d)| stmts.contains(&d.stmt))
        .map(|(n, _)| n.as_str())
        .collect();
    for (i, stmt) in body.iter().enumerate() {
        if stmts.contains(&i) {
            continue;
        }
        let target = match stmt {
            Statement::ExportDeclaration(ex) => Some(&ex.declaration),
            Statement::ExportDefaultDeclaration(ex)
                if matches!(
                    ex.declaration,
                    ExportDefaultDeclarationKind::FunctionDeclaration(_)
                        | ExportDefaultDeclarationKind::ClassDeclaration(_)
                        | ExportDefaultDeclarationKind::TSInterfaceDeclaration(_)
                ) =>
            {
                continue;
            }
            Statement::ExportNamedDeclaration(_)
            | Statement::ExportFromDeclaration(_)
            | Statement::ExportAllDeclaration(_)
            | Statement::ImportDeclaration(_)
            | Statement::EmptyStatement(_) => continue,
            other => other.as_declaration(),
        };
        // An initializer can mutate through a call, so it may not touch a
        // binding that can change; a const is read, not changed.
        let only_mutable = match target {
            Some(Declaration::VariableDeclaration(_)) => true,
            Some(_) => continue,
            None => false,
        };
        for name in &refs[i] {
            if local.contains(name.as_str())
                && (!only_mutable || decls.get(name).is_some_and(|d| d.mutable))
            {
                return None;
            }
        }
    }
    // A let or var in the closure may be assigned by a function that runs
    // later; only a binding nobody else mentions is safe to copy.
    for (name, d) in &decls {
        if !stmts.contains(&d.stmt) || !d.mutable {
            continue;
        }
        if (0..body.len()).any(|i| !stmts.contains(&i) && refs[i].contains(name)) {
            return None;
        }
    }
    Some(Some(Keep {
        stmts,
        roots,
        imports: need,
    }))
}

fn declare(d: &Declaration<'_>, stmt: usize, decls: &mut BTreeMap<String, Binding>) {
    match d {
        Declaration::VariableDeclaration(v) => {
            let mutable = v.kind != VariableDeclarationKind::Const;
            for decl in &v.declarations {
                for id in decl.id.get_binding_identifiers() {
                    decls.insert(id.name.to_string(), Binding { stmt, mutable });
                }
            }
        }
        Declaration::FunctionDeclaration(f) => {
            if let Some(id) = &f.id {
                decls.insert(
                    id.name.to_string(),
                    Binding {
                        stmt,
                        mutable: false,
                    },
                );
            }
        }
        Declaration::ClassDeclaration(c) => {
            if let Some(id) = &c.id {
                decls.insert(
                    id.name.to_string(),
                    Binding {
                        stmt,
                        mutable: false,
                    },
                );
            }
        }
        Declaration::TSEnumDeclaration(e) => {
            decls.insert(
                e.id.name.to_string(),
                Binding {
                    stmt,
                    mutable: false,
                },
            );
        }
        _ => {}
    }
}

enum Export {
    /// The module does not export the name.
    None,
    /// Exported by a plain declaration, the statement at this index.
    Decl(usize),
    /// Exported some other way (a list, a re-export, a destructuring).
    Opaque,
}

fn exported_decl(program: &Program<'_>, name: &str) -> Export {
    let mut found = Export::None;
    let named = |n: &ModuleExportName<'_>| n.name().as_str() == name;
    for (i, stmt) in program.body.iter().enumerate() {
        match stmt {
            Statement::ExportDeclaration(ex) => match &ex.declaration {
                Declaration::VariableDeclaration(v) => {
                    for d in &v.declarations {
                        if d.id
                            .get_binding_identifiers()
                            .iter()
                            .any(|id| id.name == name)
                        {
                            if v.declarations.len() > 1
                                || !matches!(d.id, BindingPattern::BindingIdentifier(_))
                            {
                                return Export::Opaque;
                            }
                            found = Export::Decl(i);
                        }
                    }
                }
                Declaration::FunctionDeclaration(f)
                    if f.id.as_ref().is_some_and(|id| id.name == name) =>
                {
                    found = Export::Decl(i);
                }
                _ => {}
            },
            Statement::ExportNamedDeclaration(ex) => {
                if ex.specifiers.iter().any(|s| named(&s.exported)) {
                    return Export::Opaque;
                }
            }
            Statement::ExportFromDeclaration(ex) => {
                if ex.specifiers.iter().any(|s| named(&s.exported)) {
                    return Export::Opaque;
                }
            }
            Statement::ExportAllDeclaration(_) => return Export::Opaque,
            _ => {}
        }
    }
    found
}

/// The names a statement reads as bindings (an over-approximation: a local
/// that shadows a top-level name counts). Type positions are skipped; they
/// never load anything.
fn references(stmt: &Statement<'_>) -> BTreeSet<String> {
    struct Refs(BTreeSet<String>);
    impl<'a> Visit<'a> for Refs {
        fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
            self.0.insert(it.name.to_string());
        }
        fn visit_ts_type(&mut self, _: &TSType<'a>) {}
    }
    let mut r = Refs(BTreeSet::new());
    if let Statement::ImportDeclaration(_) = stmt {
        return r.0;
    }
    r.visit_statement(stmt);
    r.0
}

/// Keeps the planned statements, the needed import bindings, and the
/// export keyword only on the requested exports.
fn rebuild<'a>(alloc: &'a Allocator, program: &mut Program<'a>, keep: &Keep) {
    let body = std::mem::replace(&mut program.body, AVec::new_in(&alloc));
    let mut imports = AVec::new_in(&alloc);
    let mut rest = AVec::new_in(&alloc);
    for (i, stmt) in body.into_iter().enumerate() {
        match stmt {
            Statement::ImportDeclaration(mut imp) => {
                if imp.import_kind == ImportOrExportKind::Type {
                    continue;
                }
                let Some(specs) = imp.specifiers.as_mut() else {
                    continue;
                };
                specs.retain(|s: &ImportDeclarationSpecifier<'_>| {
                    keep.imports.contains(s.local().name.as_str())
                        && !matches!(s, ImportDeclarationSpecifier::ImportSpecifier(s) if s.import_kind == ImportOrExportKind::Type)
                });
                if !specs.is_empty() {
                    imports.push(Statement::ImportDeclaration(imp));
                }
            }
            _ if !keep.stmts.contains(&i) => {}
            _ if keep.roots.contains(&i) => rest.push(stmt),
            Statement::ExportDeclaration(ex) => rest.push(Statement::from(ex.unbox().declaration)),
            Statement::ExportDefaultDeclaration(ex) => match ex.unbox().declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    rest.push(Statement::FunctionDeclaration(f));
                }
                ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                    rest.push(Statement::ClassDeclaration(c));
                }
                _ => {}
            },
            other => rest.push(other),
        }
    }
    imports.extend(rest);
    program.body = imports;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slice(src: &str) -> Option<String> {
        slice_module(
            Path::new("/p/pages/[a].tsx"),
            src,
            &["generateStaticParams"],
        )
        .map(|s| s.source)
    }

    #[test]
    fn keeps_only_the_closure_of_the_export() {
        let out = slice(
            r#"import './side.css';
import { Chart } from 'client-only-chart';
import { list, type Item } from '../data';
import { a, b } from './util';
const ids = list().map((x: Item) => x.id);
let counter = 0;
export async function generateStaticParams() { return ids.map((id) => ({ a: a(id) })); }
export default function Page() { counter++; return <Chart value={b()} />; }
"#,
        )
        .unwrap();
        assert!(out.contains("import { list } from \"../data\""), "{out}");
        assert!(out.contains("import { a } from \"./util\""), "{out}");
        assert!(!out.contains("side.css"), "{out}");
        assert!(!out.contains("Chart"), "{out}");
        assert!(!out.contains("counter"), "{out}");
        assert!(
            out.contains("export async function generateStaticParams"),
            "{out}"
        );
    }

    #[test]
    fn the_page_component_may_read_the_closure() {
        let out = slice(
            "const posts = [{ slug: 'a' }];\nexport function generateStaticParams() { return posts.map((p) => ({ a: p.slug })); }\nexport default function Post() { return <p>{posts.length}</p>; }\n",
        )
        .unwrap();
        assert!(out.contains("const posts"), "{out}");
        assert!(!out.contains("Post"), "{out}");
    }

    #[test]
    fn unexports_helpers_and_keeps_jsx_and_types() {
        let out = slice(
            "export const base: string[] = ['x'];\nexport function generateStaticParams() { return base.map((a) => ({ a })); }\nexport default () => <p />;\n",
        )
        .unwrap();
        assert!(out.contains("const base: string[]"), "{out}");
        assert!(!out.contains("export const base"), "{out}");
    }

    #[test]
    fn refuses_code_that_changes_the_closure_at_load() {
        assert_eq!(
            slice(
                "const xs = [];\nxs.push('a');\nexport function generateStaticParams() { return xs.map((a) => ({ a })); }\n"
            ),
            None
        );
        assert_eq!(
            slice(
                "let n = 1;\nexport function bump() { n++; }\nexport function generateStaticParams() { return [{ a: String(n) }]; }\n"
            ),
            None
        );
        assert_eq!(
            slice("function g() { return [] }\nexport { g as generateStaticParams };\n"),
            None
        );
        assert_eq!(slice("export function generateStaticParams( {\n"), None);
    }

    #[test]
    fn a_module_without_the_export_slices_to_nothing() {
        assert_eq!(
            slice("import 'x';\nexport default function P() { return <p />; }\n").as_deref(),
            Some("export {};\n")
        );
    }
}
