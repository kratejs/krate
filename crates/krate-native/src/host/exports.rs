//! The exports of a host module, how the UI calls each, and the parameters
//! that cannot travel to it.

use std::collections::{HashMap, HashSet};

use krate_frontend::parse::Parsed;
use krate_jseval::tiers::TierScan;
use oxc_ast::ast::{
    BindingPattern, Declaration, ExportDefaultDeclarationKind, Expression, FormalParameters,
    ImportDeclarationSpecifier, Program, Statement, TSSignature, TSType, TSTypeName,
    VariableDeclarator,
};
use serde::Serialize;

use crate::project::SourceFile;
use crate::sites::is_host_mark;

const HOST_PACKAGE: &str = "@krate/app/host";
const HOST_SIGNAL: &str = "hostSignal";

/// How the UI uses an export of host code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Func,
    /// A generator, read as an async iterable.
    Stream,
    /// Made by `hostSignal()`.
    Signal,
    /// Only known when the host runs. The UI treats it as a function.
    Auto,
    /// A plain value, which the UI cannot read.
    Value,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Func => "func",
            Self::Stream => "stream",
            Self::Signal => "signal",
            Self::Auto => "auto",
            Self::Value => "value",
        }
    }
}

/// A parameter whose type says that it is no data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stuck {
    /// The name, or `(destructured)`.
    pub name: String,
    pub at: u32,
    pub why: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    /// `default` for the default export.
    pub name: String,
    pub kind: Kind,
    /// The place of its declaration, or none for one of another module.
    pub at: Option<u32>,
    pub stuck: Vec<Stuck>,
}

/// What a name of the module is bound to.
#[derive(Clone)]
struct Local {
    kind: Kind,
    at: u32,
    stuck: Vec<Stuck>,
}

/// What this module asks about others.
pub trait Others {
    /// The exports of the module behind a specifier.
    fn exports(&mut self, specifier: &str) -> Vec<Export>;
    /// Whether that module declares a class of this name.
    fn has_class(&mut self, specifier: &str, name: &str) -> bool;
}

struct Module<'o> {
    /// The local names of `hostSignal`, and of the namespace it is in.
    signals: HashSet<String>,
    namespaces: HashSet<String>,
    types: Types,
    others: &'o mut dyn Others,
}

/// Lists the exports of a module by their names.
pub fn exports(
    parsed: &Parsed<'_>,
    tiers: Option<&TierScan>,
    others: &mut dyn Others,
) -> Vec<Export> {
    let program = parsed.program;
    let mut module = Module {
        signals: HashSet::new(),
        namespaces: HashSet::new(),
        types: Types::of(program),
        others,
    };
    module.find_signals(program);
    // `@client` on a function of a host module takes it out.
    let marks = tiers.map_or(&[][..], |t| &t.marks);
    let left_out = |name: &str| {
        marks
            .iter()
            .any(|m| m.name == name && !is_host_mark(&m.tier))
    };
    let mut locals: HashMap<String, Local> = HashMap::new();
    for statement in &program.body {
        match statement {
            Statement::ExportDeclaration(e) => module.declare(&e.declaration, &mut locals),
            Statement::ExportDefaultDeclaration(e) => {
                if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &e.declaration
                    && let Some(id) = &f.id
                {
                    let local = module.function(f.generator, &f.params, f.span.start);
                    locals.insert(id.name.to_string(), local);
                }
            }
            other => {
                if let Some(d) = other.as_declaration() {
                    module.declare(d, &mut locals);
                }
            }
        }
    }
    let mut out: Vec<Export> = Vec::new();
    let mut add = |name: &str, local: Option<Local>| {
        if out.iter().any(|e| e.name == name) {
            return;
        }
        let local = local.map(|l| (l.kind, Some(l.at), l.stuck));
        let (kind, at, stuck) = local.unwrap_or((Kind::Auto, None, Vec::new()));
        out.push(Export {
            name: name.to_owned(),
            kind,
            at,
            stuck,
        });
    };
    for statement in &program.body {
        match statement {
            Statement::ExportDeclaration(e) => {
                for name in declared(&e.declaration) {
                    if !left_out(name) {
                        add(name, locals.get(name).cloned());
                    }
                }
            }
            Statement::ExportDefaultDeclaration(e) => {
                add(
                    "default",
                    module.default(&e.declaration, e.span.start, &locals),
                );
            }
            Statement::ExportNamedDeclaration(e) if !e.export_kind.is_type() => {
                for s in e.specifiers.iter().filter(|s| !s.export_kind.is_type()) {
                    let local = locals.get(&*s.local.name());
                    add(&s.exported.name(), local.cloned());
                }
            }
            Statement::ExportFromDeclaration(e) if !e.export_kind.is_type() => {
                for s in e.specifiers.iter().filter(|s| !s.export_kind.is_type()) {
                    add(&s.exported.name(), None);
                }
            }
            Statement::ExportAllDeclaration(e) if !e.export_kind.is_type() => {
                if let Some(name) = &e.exported {
                    let value = Local {
                        kind: Kind::Value,
                        at: e.span.start,
                        stuck: Vec::new(),
                    };
                    add(&name.name(), Some(value));
                } else if let Some(from) = e.source.value.as_str() {
                    for e in module.others.exports(from) {
                        if e.name != "default" {
                            let local = Local {
                                kind: e.kind,
                                at: 0,
                                stuck: Vec::new(),
                            };
                            add(&e.name, Some(local));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The names a declaration exports.
fn declared<'d>(d: &'d Declaration<'_>) -> Vec<&'d str> {
    match d {
        Declaration::FunctionDeclaration(f) => f.id.iter().map(|id| &*id.name).collect(),
        Declaration::ClassDeclaration(c) => c.id.iter().map(|id| &*id.name).collect(),
        Declaration::TSEnumDeclaration(e) => vec![&*e.id.name],
        Declaration::VariableDeclaration(v) => {
            let names = v.declarations.iter().map(|d| match &d.id {
                BindingPattern::BindingIdentifier(id) => Some(&*id.name),
                _ => None,
            });
            names.flatten().collect()
        }
        _ => Vec::new(),
    }
}

impl Module<'_> {
    fn find_signals(&mut self, program: &Program<'_>) {
        for statement in &program.body {
            let Statement::ImportDeclaration(import) = statement else {
                continue;
            };
            if import.source.value.as_str() != Some(HOST_PACKAGE) {
                continue;
            }
            for s in import.specifiers.iter().flatten() {
                let local = s.local().name.to_string();
                match s {
                    ImportDeclarationSpecifier::ImportSpecifier(s)
                        if s.imported.name() == HOST_SIGNAL =>
                    {
                        self.signals.insert(local);
                    }
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {
                        self.namespaces.insert(local);
                    }
                    _ => {}
                }
            }
        }
    }

    fn function(&mut self, generator: bool, params: &FormalParameters<'_>, at: u32) -> Local {
        Local {
            kind: if generator { Kind::Stream } else { Kind::Func },
            at,
            stuck: self.types.stuck(params, self.others),
        }
    }

    fn expression(&mut self, e: &Expression<'_>, at: u32) -> Local {
        let kind = match e.get_inner_expression() {
            Expression::ArrowFunctionExpression(f) => return self.function(false, &f.params, at),
            Expression::FunctionExpression(f) => {
                return self.function(f.generator, &f.params, at);
            }
            Expression::CallExpression(c) if self.makes_signal(&c.callee) => Kind::Signal,
            Expression::ObjectExpression(_)
            | Expression::ArrayExpression(_)
            | Expression::TemplateLiteral(_)
            | Expression::ClassExpression(_) => Kind::Value,
            other if other.is_literal() => Kind::Value,
            _ => Kind::Auto,
        };
        Local {
            kind,
            at,
            stuck: Vec::new(),
        }
    }

    fn makes_signal(&self, callee: &Expression<'_>) -> bool {
        match callee.get_inner_expression() {
            Expression::Identifier(id) => self.signals.contains(&*id.name),
            Expression::StaticMemberExpression(m) => {
                let of = m.object.get_identifier_reference();
                m.property.name == HOST_SIGNAL
                    && of.is_some_and(|id| self.namespaces.contains(&*id.name))
            }
            _ => false,
        }
    }

    fn variable(&mut self, d: &VariableDeclarator<'_>) -> Option<(String, Local)> {
        let BindingPattern::BindingIdentifier(id) = &d.id else {
            return None;
        };
        let local = match &d.init {
            Some(init) => self.expression(init, id.span.start),
            None => Local {
                kind: Kind::Auto,
                at: id.span.start,
                stuck: Vec::new(),
            },
        };
        Some((id.name.to_string(), local))
    }

    fn declare(&mut self, d: &Declaration<'_>, locals: &mut HashMap<String, Local>) {
        let value = |at| Local {
            kind: Kind::Value,
            at,
            stuck: Vec::new(),
        };
        match d {
            Declaration::FunctionDeclaration(f) => {
                if let (Some(id), Some(_)) = (&f.id, &f.body) {
                    let local = self.function(f.generator, &f.params, f.span.start);
                    locals.insert(id.name.to_string(), local);
                }
            }
            Declaration::VariableDeclaration(v) => {
                locals.extend(v.declarations.iter().filter_map(|d| self.variable(d)));
            }
            Declaration::ClassDeclaration(c) => {
                if let Some(id) = &c.id {
                    locals.insert(id.name.to_string(), value(c.span.start));
                }
            }
            Declaration::TSEnumDeclaration(e) => {
                locals.insert(e.id.name.to_string(), value(e.span.start));
            }
            _ => {}
        }
    }

    fn default(
        &mut self,
        d: &ExportDefaultDeclarationKind<'_>,
        at: u32,
        locals: &HashMap<String, Local>,
    ) -> Option<Local> {
        match d {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                Some(self.function(f.generator, &f.params, f.span.start))
            }
            ExportDefaultDeclarationKind::ClassDeclaration(_) => Some(Local {
                kind: Kind::Value,
                at,
                stuck: Vec::new(),
            }),
            other => {
                let e = other.as_expression()?;
                match e.get_inner_expression() {
                    Expression::Identifier(id) => locals.get(&*id.name).cloned(),
                    e => Some(self.expression(e, at)),
                }
            }
        }
    }
}

/// The types a module knows by name.
#[derive(Default)]
pub struct Types {
    classes: HashSet<String>,
    /// Interfaces, aliases and enums.
    plain: HashSet<String>,
    /// Imported names and where they are from.
    imported: HashMap<String, String>,
}

impl Types {
    pub fn of(program: &Program<'_>) -> Self {
        let mut all = Self::default();
        for statement in &program.body {
            if let Statement::ImportDeclaration(import) = statement {
                let from = import.source.value.as_str().unwrap_or_default();
                for s in import.specifiers.iter().flatten() {
                    let name = s.local().name.to_string();
                    all.imported.insert(name, from.to_owned());
                }
            }
            let declaration = match statement {
                Statement::ExportDeclaration(e) => Some(&e.declaration),
                other => other.as_declaration(),
            };
            match declaration {
                Some(Declaration::ClassDeclaration(c)) => {
                    all.classes
                        .extend(c.id.iter().map(|id| id.name.to_string()));
                }
                Some(Declaration::TSInterfaceDeclaration(d)) => {
                    all.plain.insert(d.id.name.to_string());
                }
                Some(Declaration::TSTypeAliasDeclaration(d)) => {
                    all.plain.insert(d.id.name.to_string());
                }
                Some(Declaration::TSEnumDeclaration(d)) => {
                    all.plain.insert(d.id.name.to_string());
                }
                _ => {}
            }
        }
        all
    }

    pub fn has_class(&self, name: &str) -> bool {
        self.classes.contains(name)
    }

    /// The parameters that are surely no data.
    pub fn stuck(&self, params: &FormalParameters<'_>, others: &mut dyn Others) -> Vec<Stuck> {
        let mut out = Vec::new();
        for p in &params.items {
            let Some(annotation) = &p.type_annotation else {
                continue;
            };
            if let Some(why) = self.problem(&annotation.type_annotation, others) {
                let (name, at) = match &p.pattern {
                    BindingPattern::BindingIdentifier(id) => (id.name.to_string(), id.span.start),
                    _ => ("(destructured)".to_owned(), p.span.start),
                };
                out.push(Stuck { name, at, why });
            }
        }
        out
    }

    /// Why a type is no data, if that is sure.
    fn problem(&self, t: &TSType<'_>, others: &mut dyn Others) -> Option<String> {
        match t {
            TSType::TSFunctionType(_) => Some("a function type".into()),
            TSType::TSConstructorType(_) => Some("a constructor type".into()),
            TSType::TSUnionType(u) => u.types.iter().find_map(|t| self.problem(t, others)),
            TSType::TSIntersectionType(i) => i.types.iter().find_map(|t| self.problem(t, others)),
            TSType::TSParenthesizedType(p) => self.problem(&p.type_annotation, others),
            TSType::TSTypeOperatorType(o) => self.problem(&o.type_annotation, others),
            TSType::TSArrayType(a) => self.problem(&a.element_type, others),
            TSType::TSTypeLiteral(l) => l.members.iter().find_map(|m| match m {
                TSSignature::TSMethodSignature(_) => Some("a function type".into()),
                TSSignature::TSPropertySignature(p) => {
                    let t = p.type_annotation.as_ref()?;
                    self.problem(&t.type_annotation, others)
                }
                _ => None,
            }),
            TSType::TSTypeReference(r) => {
                let TSTypeName::IdentifierReference(id) = &r.type_name else {
                    return None;
                };
                let name = &*id.name;
                // These hold what they name, and are data themselves.
                let holders = [
                    "Array",
                    "ReadonlyArray",
                    "Map",
                    "Set",
                    "Record",
                    "Partial",
                    "Readonly",
                    "Required",
                ];
                if holders.contains(&name)
                    && let Some(of) = &r.type_arguments
                {
                    return of.params.iter().find_map(|t| self.problem(t, others));
                }
                if self.classes.contains(name) {
                    return Some(format!("an instance of the class {name}"));
                }
                if self.plain.contains(name) {
                    return None;
                }
                if let Some(from) = self.imported.get(name) {
                    return others
                        .has_class(from, name)
                        .then(|| format!("an instance of the class {name}"));
                }
                match name {
                    "Function" => Some("a function type".into()),
                    _ if is_dom_type(name) => Some(format!("the DOM type {name}")),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

fn is_dom_type(name: &str) -> bool {
    const NAMES: [&str; 20] = [
        "Node",
        "Element",
        "Document",
        "Window",
        "EventTarget",
        "Event",
        "UIEvent",
        "MouseEvent",
        "KeyboardEvent",
        "PointerEvent",
        "FocusEvent",
        "InputEvent",
        "TouchEvent",
        "WheelEvent",
        "DragEvent",
        "ClipboardEvent",
        "CustomEvent",
        "SubmitEvent",
        "HTMLElement",
        "SVGElement",
    ];
    NAMES.contains(&name) || name.starts_with("HTML") && name.ends_with("Element")
}

/// Says that a parameter cannot travel, in the file it is in.
pub fn stuck_error(f: &SourceFile, function: &str, p: &Stuck) -> krate_diag::Diagnostic {
    let message = format!(
        "parameter {} of host function {function} is {}, which cannot cross the host boundary",
        p.name, p.why
    );
    let hint = "arguments are sent as data (strings, numbers, booleans, arrays, plain objects, Date, Map, Set, bytes): pass the plain values you need instead, for example an id or the element's value";
    f.at(p.at, "KR7190", message, hint)
}
