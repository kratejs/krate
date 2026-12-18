//! The components a set of files exports, with their props and JSX usage
//! counts (Go's jsxedit.Components), read from the oxc AST.

use std::collections::{BTreeMap, HashMap};

use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use oxc_span::GetSpan;
use serde::Serialize;

use super::{Point, line_col_utf16};

/// One property of a component's props type.
#[derive(Debug, Clone, Serialize)]
pub struct Prop {
    pub name: String,
    #[serde(rename = "type")]
    pub typ: String,
    pub optional: bool,
    /// The values of a union of string literals.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ComponentInfo {
    pub name: String,
    /// The export name ("default" for a default export).
    pub export: String,
    pub file: String,
    pub loc: Point,
    #[serde(rename = "propsType", skip_serializing_if = "String::is_empty")]
    pub props_type: String,
    pub props: Vec<Prop>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unresolved: Vec<String>,
    pub usages: usize,
}

/// An import of a file: (specifier, default, named (local, remote),
/// namespace).
type ImportOf = (String, String, Vec<(String, String)>, String);

struct Parsed {
    comps: Vec<ComponentInfo>,
    imports: Vec<ImportOf>,
    tags: Vec<String>,
}

/// Lists the exported components of files (project-relative path to
/// source). Files that do not parse are skipped; resolve maps an import
/// specifier of a file to the file it names ("" when unknown).
pub fn components(
    files: &BTreeMap<String, String>,
    resolve: &dyn Fn(&str, &str) -> String,
) -> Vec<ComponentInfo> {
    let mut parsed: BTreeMap<&String, Parsed> = BTreeMap::new();
    let mut out: Vec<ComponentInfo> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for (path, src) in files {
        let Some(p) = parse_file(path, src) else {
            continue;
        };
        for c in &p.comps {
            index.insert(format!("{path}#{}", c.export), out.len());
            out.push(c.clone());
        }
        parsed.insert(path, p);
    }
    for (path, p) in &parsed {
        let mut bind: HashMap<String, usize> = HashMap::new();
        for c in out.iter().filter(|c| &c.file == *path) {
            bind.insert(c.name.clone(), index[&format!("{path}#{}", c.export)]);
        }
        for (spec, default, named, namespace) in &p.imports {
            let target = resolve(path, spec);
            if target.is_empty() {
                continue;
            }
            if !default.is_empty()
                && let Some(i) = index.get(&format!("{target}#default"))
            {
                bind.insert(default.clone(), *i);
            }
            for (local, remote) in named {
                if let Some(i) = index.get(&format!("{target}#{remote}")) {
                    bind.insert(local.clone(), *i);
                }
            }
            if !namespace.is_empty() {
                for c in out
                    .iter()
                    .filter(|c| c.file == target && c.export != "default")
                {
                    bind.insert(
                        format!("{namespace}.{}", c.export),
                        index[&format!("{target}#{}", c.export)],
                    );
                }
            }
        }
        for t in &p.tags {
            if let Some(i) = bind.get(t) {
                out[*i].usages += 1;
            }
        }
    }
    out
}

fn point(src: &str, off: usize) -> Point {
    let (line, col) = line_col_utf16(src, off);
    Point {
        line,
        col,
        offset: off,
    }
}

struct Decl<'a, 'b> {
    name: String,
    offset: u32,
    func: FnRef<'a, 'b>,
    /// The declarator's own type annotation (`const X: FC<P> = ...`).
    annotation: Option<&'b TSTypeAnnotation<'a>>,
}

#[derive(Clone, Copy)]
enum FnRef<'a, 'b> {
    Function(&'b Function<'a>),
    Arrow(&'b ArrowFunctionExpression<'a>),
}

fn fn_of<'a, 'b>(e: Option<&'b Expression<'a>>) -> Option<FnRef<'a, 'b>> {
    match e?.without_parentheses() {
        Expression::ArrowFunctionExpression(a) => Some(FnRef::Arrow(a)),
        Expression::FunctionExpression(f) => Some(FnRef::Function(f)),
        _ => None,
    }
}

fn add<'a, 'b>(
    decls: &mut Vec<Decl<'a, 'b>>,
    exports: &mut HashMap<String, String>,
    d: Decl<'a, 'b>,
    export: &str,
) {
    if !d.name.starts_with(|c: char| c.is_ascii_uppercase()) {
        return;
    }
    if !export.is_empty() {
        exports.insert(d.name.clone(), export.to_string());
    }
    decls.push(d);
}

type VarDecl<'a, 'b> = (
    String,
    Option<&'b Expression<'a>>,
    Option<&'b TSTypeAnnotation<'a>>,
);

fn var_decls<'a, 'b>(v: &'b VariableDeclaration<'a>) -> Vec<VarDecl<'a, 'b>> {
    v.declarations
        .iter()
        .filter_map(|d| match &d.id {
            BindingPattern::BindingIdentifier(id) => Some((
                id.name.to_string(),
                d.init.as_ref(),
                d.type_annotation.as_deref(),
            )),
            _ => None,
        })
        .collect()
}

fn parse_file(path: &str, src: &str) -> Option<Parsed> {
    let alloc = oxc_allocator::Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, src, oxc_span::SourceType::tsx()).parse();
    if !ret.diagnostics.is_empty() {
        return None;
    }
    let prog = &ret.program;
    let mut decls: Vec<Decl> = Vec::new();
    let mut exports: HashMap<String, String> = HashMap::new();
    let mut imports = Vec::new();
    for st in &prog.body {
        match st {
            Statement::FunctionDeclaration(f) => {
                if let Some(id) = &f.id {
                    add(
                        &mut decls,
                        &mut exports,
                        Decl {
                            name: id.name.to_string(),
                            offset: f.span.start,
                            func: FnRef::Function(f),
                            annotation: None,
                        },
                        "",
                    );
                }
            }
            Statement::VariableDeclaration(v) => {
                for (name, init, ann) in var_decls(v) {
                    if let Some(func) = fn_of(init) {
                        add(
                            &mut decls,
                            &mut exports,
                            Decl {
                                name,
                                offset: v.span.start,
                                func,
                                annotation: ann,
                            },
                            "",
                        );
                    }
                }
            }
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        let n = id.name.to_string();
                        add(
                            &mut decls,
                            &mut exports,
                            Decl {
                                name: n.clone(),
                                offset: e.span.start,
                                func: FnRef::Function(f),
                                annotation: None,
                            },
                            &n,
                        );
                    }
                }
                Declaration::VariableDeclaration(v) => {
                    for (name, init, ann) in var_decls(v) {
                        if let Some(func) = fn_of(init) {
                            let n = name.clone();
                            add(
                                &mut decls,
                                &mut exports,
                                Decl {
                                    name,
                                    offset: e.span.start,
                                    func,
                                    annotation: ann,
                                },
                                &n,
                            );
                        }
                    }
                }
                _ => {}
            },
            Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        add(
                            &mut decls,
                            &mut exports,
                            Decl {
                                name: id.name.to_string(),
                                offset: e.span.start,
                                func: FnRef::Function(f),
                                annotation: None,
                            },
                            "default",
                        );
                    }
                }
                other => {
                    if let Some(Expression::Identifier(id)) =
                        other.as_expression().map(Expression::without_parentheses)
                    {
                        exports.insert(id.name.to_string(), "default".into());
                    }
                }
            },
            Statement::ExportNamedDeclaration(e) => {
                for s in &e.specifiers {
                    exports.insert(s.local.name().to_string(), s.exported.name().to_string());
                }
            }
            Statement::ImportDeclaration(i) => {
                if i.import_kind.is_type() {
                    continue;
                }
                let mut default = String::new();
                let mut ns = String::new();
                let mut named = Vec::new();
                for s in i.specifiers.iter().flatten() {
                    match s {
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(d) => {
                            default = d.local.name.to_string()
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(n) => {
                            ns = n.local.name.to_string()
                        }
                        ImportDeclarationSpecifier::ImportSpecifier(s) => {
                            if !s.import_kind.is_type() {
                                named.push((
                                    s.local.name.to_string(),
                                    s.imported.name().to_string(),
                                ));
                            }
                        }
                    }
                }
                let spec = i.source.value.as_str().unwrap_or("").to_string();
                imports.push((spec, default, named, ns));
            }
            _ => {}
        }
    }
    let types = TypeDecls::of(prog);
    let mut comps = Vec::new();
    for d in &decls {
        let Some(export) = exports.get(&d.name) else {
            continue;
        };
        if !renders_jsx(d.func) {
            continue;
        }
        let mut c = ComponentInfo {
            name: d.name.clone(),
            export: export.clone(),
            file: path.to_string(),
            loc: point(src, d.offset as usize),
            props_type: String::new(),
            props: Vec::new(),
            unresolved: Vec::new(),
            usages: 0,
        };
        if let Some(ty) = props_type_of(d) {
            c.props_type = text(src, ty.span()).trim().to_string();
            let (props, unresolved) = types.members_of(src, ty, 0);
            c.props = props;
            c.unresolved = unresolved;
        }
        comps.push(c);
    }
    struct Tags<'s>(Vec<String>, &'s str);
    impl<'a> Visit<'a> for Tags<'_> {
        fn visit_jsx_opening_element(&mut self, o: &JSXOpeningElement<'a>) {
            self.0.push(text(self.1, o.name.span()).to_string());
            oxc_ast_visit::walk::walk_jsx_opening_element(self, o);
        }
    }
    let mut tags = Tags(Vec::new(), src);
    tags.visit_program(prog);
    Some(Parsed {
        comps,
        imports,
        tags: tags.0,
    })
}

fn text(src: &str, span: oxc_span::Span) -> &str {
    &src[span.start as usize..span.end as usize]
}

fn renders_jsx(f: FnRef<'_, '_>) -> bool {
    struct Finder(bool);
    impl<'a> Visit<'a> for Finder {
        fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {
            self.0 = true;
        }
        fn visit_jsx_fragment(&mut self, _: &JSXFragment<'a>) {
            self.0 = true;
        }
    }
    let mut v = Finder(false);
    match f {
        FnRef::Function(f) => v.visit_function(f, oxc_syntax::scope::ScopeFlags::empty()),
        FnRef::Arrow(a) => v.visit_arrow_function_expression(a),
    }
    v.0
}

/// The props type: the type argument of the declarator's annotation
/// (`FC<P>`), else the first parameter's annotation.
fn props_type_of<'a, 'b>(d: &Decl<'a, 'b>) -> Option<&'b TSType<'a>> {
    if let Some(ann) = d.annotation
        && let TSType::TSTypeReference(r) = &ann.type_annotation
        && let Some(args) = &r.type_arguments
        && let Some(first) = args.params.first()
    {
        return Some(first);
    }
    let params = match d.func {
        FnRef::Function(f) => &f.params,
        FnRef::Arrow(a) => &a.params,
    };
    params
        .items
        .first()
        .and_then(|p| p.type_annotation.as_deref())
        .map(|t| &t.type_annotation)
}

/// The file's interfaces and type aliases by name.
struct TypeDecls<'a, 'b> {
    interfaces: HashMap<String, &'b TSInterfaceDeclaration<'a>>,
    aliases: HashMap<String, &'b TSTypeAliasDeclaration<'a>>,
}

impl<'a, 'b> TypeDecls<'a, 'b> {
    fn of(prog: &'b Program<'a>) -> Self {
        let mut t = TypeDecls {
            interfaces: HashMap::new(),
            aliases: HashMap::new(),
        };
        for st in &prog.body {
            let decl = match st {
                Statement::ExportDeclaration(e) => Some(&e.declaration),
                other => other.as_declaration(),
            };
            match decl {
                Some(Declaration::TSInterfaceDeclaration(i)) => {
                    t.interfaces.entry(i.id.name.to_string()).or_insert(i);
                }
                Some(Declaration::TSTypeAliasDeclaration(a)) => {
                    t.aliases.entry(a.id.name.to_string()).or_insert(a);
                }
                _ => {}
            }
        }
        t
    }

    /// The members of a named interface or object alias of the file.
    fn named(&self, src: &str, name: &str, depth: usize) -> Option<(Vec<Prop>, Vec<String>)> {
        if let Some(i) = self.interfaces.get(name) {
            let mut props = Vec::new();
            let mut unresolved = Vec::new();
            for h in &i.extends {
                let (p, u) = self.heritage(src, h, depth + 1);
                props.extend(p);
                unresolved.extend(u);
            }
            props.extend(object_members(src, &i.body.body));
            return Some((props, unresolved));
        }
        let a = self.aliases.get(name)?;
        Some(self.members_of(src, &a.type_annotation, depth + 1))
    }

    fn heritage(
        &self,
        src: &str,
        h: &TSInterfaceHeritage<'_>,
        depth: usize,
    ) -> (Vec<Prop>, Vec<String>) {
        if depth > 4 {
            return (Vec::new(), Vec::new());
        }
        let name = text(src, h.type_name.span());
        match self.named(src, name, depth) {
            Some(x) if h.type_arguments.is_none() || !name.contains('.') => x,
            _ => (Vec::new(), vec![text(src, h.span).trim().to_string()]),
        }
    }

    /// The props of a type: object literals, and intersections and unions
    /// of them and of this file's interfaces and aliases.
    fn members_of(&self, src: &str, ty: &TSType<'_>, depth: usize) -> (Vec<Prop>, Vec<String>) {
        let mut props = Vec::new();
        let mut unresolved = Vec::new();
        if depth > 4 {
            return (props, unresolved);
        }
        match ty {
            TSType::TSTypeLiteral(l) => props.extend(object_members(src, &l.members)),
            TSType::TSIntersectionType(t) => {
                for x in &t.types {
                    let (p, u) = self.members_of(src, x, depth);
                    props.extend(p);
                    unresolved.extend(u);
                }
            }
            TSType::TSUnionType(t) => {
                for x in &t.types {
                    let (p, u) = self.members_of(src, x, depth);
                    props.extend(p);
                    unresolved.extend(u);
                }
            }
            TSType::TSParenthesizedType(p) => {
                return self.members_of(src, &p.type_annotation, depth);
            }
            TSType::TSTypeReference(r) => {
                let full = text(src, r.span).trim().to_string();
                let simple = match &r.type_name {
                    TSTypeName::IdentifierReference(id) => Some(id.name.as_str()),
                    _ => None,
                };
                match simple.and_then(|n| self.named(src, n, depth)) {
                    Some((p, u)) => {
                        props.extend(p);
                        unresolved.extend(u);
                    }
                    None => unresolved.push(full),
                }
            }
            other => {
                let t = text(src, other.span()).trim();
                if t.starts_with(|c: char| c == '_' || c == '$' || c.is_ascii_alphabetic()) {
                    unresolved.push(t.to_string());
                }
            }
        }
        (props, unresolved)
    }
}

fn object_members(src: &str, members: &[TSSignature<'_>]) -> Vec<Prop> {
    let mut out = Vec::new();
    for m in members {
        match m {
            TSSignature::TSPropertySignature(p) => {
                let name = match &p.key {
                    PropertyKey::StaticIdentifier(id) => id.name.to_string(),
                    PropertyKey::StaticStringLiteral(s) => {
                        s.value.as_str().unwrap_or("").to_string()
                    }
                    other => text(src, other.span()).to_string(),
                };
                let (typ, options) = match &p.type_annotation {
                    Some(t) => {
                        let ty = &t.type_annotation;
                        (text(src, ty.span()).trim().to_string(), string_union(ty))
                    }
                    None => (String::new(), Vec::new()),
                };
                if !name.is_empty() {
                    out.push(Prop {
                        name,
                        typ,
                        optional: p.optional,
                        options,
                    });
                }
            }
            TSSignature::TSMethodSignature(ms) => {
                let name = match &ms.key {
                    PropertyKey::StaticIdentifier(id) => id.name.to_string(),
                    other => text(src, other.span()).to_string(),
                };
                let start = ms.params.span.start as usize;
                let typ = src[start..ms.span.end as usize]
                    .trim()
                    .trim_end_matches([';', ','])
                    .trim()
                    .to_string();
                out.push(Prop {
                    name,
                    typ,
                    optional: ms.optional,
                    options: Vec::new(),
                });
            }
            _ => {}
        }
    }
    out
}

/// The values of a union of string literals (empty otherwise).
fn string_union(ty: &TSType<'_>) -> Vec<String> {
    let lit = |t: &TSType<'_>| match t {
        TSType::TSLiteralType(l) => match &l.literal {
            TSLiteral::StringLiteral(s) => s.value.as_str().map(str::to_string),
            _ => None,
        },
        _ => None,
    };
    match ty {
        TSType::TSUnionType(u) => u
            .types
            .iter()
            .map(lit)
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default(),
        other => lit(other).into_iter().collect(),
    }
}
