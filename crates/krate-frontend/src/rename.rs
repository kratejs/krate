//! Renaming of shadowed bindings in TypeScript sources.
//!
//! Go reference: internal/parser/tsrename.go (renameShadowed), run by
//! lowerTypeScript at the end of ParseProgram in TypeScript mode.
//!
//! esbuild renames every nested binding whose name an enclosing scope or a
//! global the file reads already takes (`(c) => c` beside a module level `c`
//! prints as `(c2) => c2`). Go's direct TypeScript parser renames the same
//! bindings the same way, so later passes see unique names. This pass does
//! it on the oxc AST, before the semantic model is built:
//!
//! - The scope model is Go's, not oxc_semantic's: a function has a parameter
//!   scope and a body scope, `var` hoists to the body scope and joins a
//!   parameter of the same name, a `for` head and a `catch` parameter get a
//!   scope of their own, and a named class expression gets a scope for its
//!   name. Scopes without bindings do not matter.
//! - Module level bindings, globals the file reads, reserved words and names
//!   re-exported from other modules are never chosen. A nested binding takes
//!   its name, or the name with the first free number from 2.
//! - Enums and namespaces are lowered by Go before renaming into a closure
//!   whose parameter repeats their name. That parameter is modelled here; its
//!   final name is reported in [`RenameReport::closures`].
//! - Type syntax, ambient declarations and type-only imports and exports
//!   declare and read nothing.
//!
//! Where Go gives up (and esbuild prints the file instead), this pass
//! follows esbuild when the answer is clear: a function declared in a block
//! belongs to the block, and `this` at the top level changes nothing. A
//! direct `eval`, `with`, a `var` that crosses a binding of the same name,
//! and a parameter named like its function expression leave the file as is
//! ([`RenameReport::skipped`]).
//!
//! Identifiers keep their spans. A renamed shorthand property is written out
//! (`{ a }` becomes `{ a: a2 }`), and exported names stay as they were.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use oxc_allocator::{Allocator, TakeIn};
use oxc_ast::ast::*;
use oxc_ast::builder::AstBuilder;
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_span::Span;
use oxc_str::Ident;
use oxc_syntax::scope::ScopeFlags;

/// What [`rename_shadowed`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenameReport {
    /// Identifier sites respelled (declarations and references).
    pub sites: usize,
    /// Why the file was left unchanged, if it was.
    pub skipped: Option<&'static str>,
    /// The closure parameter name Go's lowering gives each enum and
    /// namespace declaration, keyed by the declaration's span: `NS2` when a
    /// module level `NS` takes `NS`.
    pub closures: Vec<(Span, String)>,
}

/// Renames shadowed bindings in `program` the way Go's TypeScript parser
/// does. Names are allocated in `alloc`; spans are kept.
pub fn rename_shadowed<'a>(alloc: &'a Allocator, program: &mut Program<'a>) -> RenameReport {
    let mut c = Collector::new();
    c.collect_type_names(program);
    c.visit_program(program);
    if let Some(reason) = c.bail {
        return RenameReport {
            skipped: Some(reason),
            ..RenameReport::default()
        };
    }
    let plan = c.assign();
    let mut report = RenameReport {
        closures: plan.closures,
        ..RenameReport::default()
    };
    if plan.spans.is_empty() {
        return report;
    }
    let mut m = Mutator {
        alloc,
        spans: plan.spans,
        sites: 0,
    };
    m.visit_program(program);
    report.sites = m.sites;
    report
}

// Words that may never be identifiers, plus those reserved in strict code
// (Go: reservedWords and strictReserved). Sorted for binary search.
const RESERVED: &[&str] = &[
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "interface",
    "let",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
];

#[inline]
fn is_reserved(name: &str) -> bool {
    RESERVED.binary_search(&name).is_ok()
}

#[derive(Default)]
struct Scope<'a> {
    parent: Option<usize>,
    /// A function body or parameter list, or the module: `var` stops here.
    function: bool,
    /// On a function body scope: its parameter scope.
    params: Option<usize>,
    names: HashMap<&'a str, usize>,
    members: Vec<usize>,
    children: Vec<usize>,
}

struct Sym<'a> {
    name: &'a str,
    renamed: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RefKind {
    Plain,
    /// `export { a }`: dropped unless the module binds `a` as a value.
    ExportNamed,
    /// `export default T` of a type name: dropped unless also a value.
    ExportDefaultType,
}

#[derive(Clone, Copy)]
enum RefSpans {
    None,
    One(Span),
    Two(Span, Span),
}

struct RefSite<'a> {
    scope: usize,
    name: &'a str,
    spans: RefSpans,
    kind: RefKind,
}

struct Plan {
    spans: HashMap<(u32, u32), String>,
    closures: Vec<(Span, String)>,
}

struct Collector<'a> {
    scopes: Vec<Scope<'a>>,
    syms: Vec<Sym<'a>>,
    decls: Vec<(usize, Option<Span>)>,
    refs: Vec<RefSite<'a>>,
    cur: usize,
    /// Set while walking a binding pattern: whether it hoists (`var`).
    bind: Option<bool>,
    bail: Option<&'static str>,
    /// Exported variables of the enclosing namespace bodies, which Go turns
    /// into members of the namespace object, with the body scope.
    ns_exports: Vec<(usize, HashSet<&'a str>)>,
    /// Member names of the enum whose initializers are being walked.
    enum_members: Vec<HashSet<&'a str>>,
    /// Module level names declared as types.
    type_names: HashSet<&'a str>,
    /// Names re-exported from other modules, in source order.
    reexports: Vec<Cow<'a, str>>,
    closures: Vec<(Span, usize)>,
}

impl<'a> Collector<'a> {
    fn new() -> Self {
        let root = Scope {
            function: true,
            ..Scope::default()
        };
        Self {
            scopes: vec![root],
            syms: Vec::new(),
            decls: Vec::new(),
            refs: Vec::new(),
            cur: 0,
            bind: None,
            bail: None,
            ns_exports: Vec::new(),
            enum_members: Vec::new(),
            type_names: HashSet::new(),
            reexports: Vec::new(),
            closures: Vec::new(),
        }
    }

    fn new_scope(&mut self, parent: usize, function: bool, params: Option<usize>) -> usize {
        let id = self.scopes.len();
        self.scopes.push(Scope {
            parent: Some(parent),
            function,
            params,
            ..Scope::default()
        });
        self.scopes[parent].children.push(id);
        id
    }

    fn own(&mut self, scope: usize, name: &'a str) -> usize {
        if let Some(&s) = self.scopes[scope].names.get(name) {
            return s;
        }
        let id = self.syms.len();
        self.syms.push(Sym {
            name,
            renamed: None,
        });
        let sc = &mut self.scopes[scope];
        sc.names.insert(name, id);
        sc.members.push(id);
        id
    }

    fn declare(&mut self, scope: usize, name: &'a str, hoist: bool, span: Option<Span>) {
        if name.is_empty() {
            return;
        }
        let mut s = scope;
        let mut sym = None;
        if hoist {
            // `var` belongs to the enclosing function, and joins a parameter
            // of the same name.
            while !self.scopes[s].function {
                if self.scopes[s].names.contains_key(name) {
                    self.fail("a `var` that crosses a binding of the same name");
                    return;
                }
                s = self.scopes[s]
                    .parent
                    .expect("the module scope is a function");
            }
            if let Some(p) = self.scopes[s].params {
                sym = self.scopes[p].names.get(name).copied();
            }
        }
        let sym = match sym {
            Some(sym) => sym,
            None => self.own(s, name),
        };
        self.decls.push((sym, span));
    }

    fn declare_id(&mut self, id: &BindingIdentifier<'a>, hoist: bool) {
        self.declare(self.cur, id.name.as_str(), hoist, Some(id.span));
    }

    fn add_ref(&mut self, name: &'a str, spans: RefSpans, kind: RefKind) {
        if name.is_empty() {
            return;
        }
        let scope = self.cur;
        if name == "arguments" {
            // Inside a function it is the implicit object.
            let mut t = Some(scope);
            while let Some(i) = t {
                if self.scopes[i].names.contains_key(name) {
                    break;
                }
                if self.scopes[i].function {
                    return;
                }
                t = self.scopes[i].parent;
            }
        }
        if self.enum_members.last().is_some_and(|m| m.contains(name)) {
            return;
        }
        if let Some((body, _)) = self.ns_exports.iter().rev().find(|(_, n)| n.contains(name)) {
            // A namespace member, unless a nearer scope declares the name.
            let body = *body;
            let mut t = Some(scope);
            let mut shadowed = false;
            while let Some(i) = t {
                if i == body {
                    break;
                }
                shadowed |= self.scopes[i].names.contains_key(name);
                t = self.scopes[i].parent;
            }
            if !shadowed {
                return;
            }
        }
        self.refs.push(RefSite {
            scope,
            name,
            spans,
            kind,
        });
    }

    fn fail(&mut self, why: &'static str) {
        if self.bail.is_none() {
            self.bail = Some(why);
        }
    }

    fn collect_type_names(&mut self, program: &Program<'a>) {
        for st in &program.body {
            let decl = match st {
                Statement::ExportDeclaration(e) => &e.declaration,
                _ => match st.as_declaration() {
                    Some(d) => d,
                    None => continue,
                },
            };
            match decl {
                Declaration::TSTypeAliasDeclaration(t) => {
                    self.type_names.insert(t.id.name.as_str());
                }
                Declaration::TSInterfaceDeclaration(t) => {
                    self.type_names.insert(t.id.name.as_str());
                }
                _ => {}
            }
        }
    }

    /// Walks a function: parameters in a scope of their own, then the body
    /// in another. `self_name` is a function expression's own name.
    fn function_scopes(
        &mut self,
        self_name: Option<&BindingIdentifier<'a>>,
        params: Option<&FormalParameters<'a>>,
        body: impl FnOnce(&mut Self),
    ) {
        let outer = self.cur;
        let saved_bind = self.bind.take();
        let saved_enum = std::mem::take(&mut self.enum_members);
        let args = self.new_scope(outer, true, None);
        if let Some(id) = self_name {
            self.declare(args, id.name.as_str(), false, Some(id.span));
            let clash = params.is_some_and(|p| {
                p.items.iter().any(|it| {
                    matches!(&it.pattern, BindingPattern::BindingIdentifier(b) if b.name == id.name)
                })
            });
            if clash {
                self.fail("a parameter named like its function expression");
            }
        }
        self.cur = args;
        if let Some(p) = params {
            self.bind = Some(false);
            self.visit_formal_parameters(p);
            self.bind = None;
        }
        let inner = self.new_scope(args, true, Some(args));
        self.cur = inner;
        body(self);
        self.cur = outer;
        self.bind = saved_bind;
        self.enum_members = saved_enum;
    }

    /// The closure Go lowers an enum or namespace into: its parameter repeats
    /// the name, and `body` runs in the closure body.
    fn closure(&mut self, decl: Span, name: &'a str, body: impl FnOnce(&mut Self, usize)) {
        let outer = self.cur;
        let saved_bind = self.bind.take();
        let args = self.new_scope(outer, true, None);
        let param = self.own(args, name);
        self.closures.push((decl, param));
        let inner = self.new_scope(args, true, Some(args));
        self.cur = inner;
        body(self, inner);
        self.cur = outer;
        self.bind = saved_bind;
    }

    fn pattern(&mut self, p: &BindingPattern<'a>, hoist: Option<bool>) {
        let saved = self.bind;
        self.bind = hoist;
        self.visit_binding_pattern(p);
        self.bind = saved;
    }

    fn namespace(&mut self, ns: &TSNamespaceDeclaration<'a>) {
        if ns.declare || !namespace_has_values(ns) {
            return;
        }
        self.declare_id(&ns.id, false);
        self.closure(ns.span, ns.id.name.as_str(), |c, inner| match &ns.body {
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(nested) => c.namespace(nested),
            TSNamespaceDeclarationBody::TSModuleBlock(block) => {
                let mut exported = HashSet::new();
                for st in &block.body {
                    if let Statement::ExportDeclaration(e) = st
                        && let Declaration::VariableDeclaration(v) = &e.declaration
                        && !v.declare
                    {
                        for d in &v.declarations {
                            for id in d.id.get_binding_identifiers() {
                                exported.insert(id.name.as_str());
                            }
                        }
                    }
                }
                c.ns_exports.push((inner, exported));
                for st in &block.body {
                    match st {
                        Statement::ExportDeclaration(e) => match &e.declaration {
                            // Assigned to the namespace object: no binding.
                            Declaration::VariableDeclaration(v) => {
                                if v.declare {
                                    continue;
                                }
                                for d in &v.declarations {
                                    c.pattern(&d.id, None);
                                    if let Some(init) = &d.init {
                                        c.visit_expression(init);
                                    }
                                }
                            }
                            other => c.visit_declaration(other),
                        },
                        _ => c.visit_statement(st),
                    }
                }
                c.ns_exports.pop();
            }
        });
    }

    fn assign(self) -> Plan {
        let Collector {
            scopes,
            mut syms,
            decls,
            refs,
            reexports,
            closures,
            ..
        } = self;
        // Barrel files and module-only files have no nested scopes or closures,
        // so no binding can shadow an enclosing scope.
        if scopes.len() == 1 && closures.is_empty() {
            return Plan {
                spans: HashMap::new(),
                closures: Vec::new(),
            };
        }
        let mut taken: HashMap<Cow<'a, str>, u32> = HashMap::with_capacity(scopes[0].members.len());
        let root_names = &scopes[0].names;
        let mut found = Vec::with_capacity(refs.len());
        for r in &refs {
            let dropped = match r.kind {
                RefKind::Plain => false,
                RefKind::ExportNamed | RefKind::ExportDefaultType => {
                    !root_names.contains_key(r.name)
                }
            };
            if dropped {
                found.push(None);
                continue;
            }
            let mut sym = None;
            let mut s = Some(r.scope);
            while let (Some(i), None) = (s, sym) {
                sym = scopes[i].names.get(r.name).copied();
                s = scopes[i].parent;
            }
            if sym.is_none() {
                taken.insert(Cow::Borrowed(r.name), 1);
            }
            found.push(sym);
        }
        for &m in &scopes[0].members {
            taken.insert(Cow::Borrowed(syms[m].name), 1);
        }
        let mut names = NameScopes {
            list: vec![NameScope {
                parent: None,
                counts: taken,
            }],
        };
        // Each name re-exported from another module also takes a name.
        for n in &reexports {
            names.unused(0, n.clone());
        }
        let mut any_renamed = false;
        let mut stack: Vec<(usize, usize)> =
            scopes[0].children.iter().rev().map(|&c| (c, 0)).collect();
        while let Some((s, outer)) = stack.pop() {
            let mut here = outer;
            if !scopes[s].members.is_empty() {
                here = names.push(outer);
                for &m in &scopes[s].members {
                    if let Some(renamed) = names.unused(here, Cow::Borrowed(syms[m].name)) {
                        syms[m].renamed = Some(renamed);
                        any_renamed = true;
                    }
                }
            }
            for &c in scopes[s].children.iter().rev() {
                stack.push((c, here));
            }
        }

        let mut spans = HashMap::new();
        if any_renamed {
            for (sym, span) in decls {
                if let (Some(name), Some(span)) = (&syms[sym].renamed, span) {
                    spans.insert((span.start, span.end), name.clone());
                }
            }
            for (r, sym) in refs.iter().zip(found) {
                if let Some(name) = sym.and_then(|s| syms[s].renamed.as_ref()) {
                    match r.spans {
                        RefSpans::None => {}
                        RefSpans::One(sp) => {
                            spans.insert((sp.start, sp.end), name.clone());
                        }
                        RefSpans::Two(sp1, sp2) => {
                            spans.insert((sp1.start, sp1.end), name.clone());
                            spans.insert((sp2.start, sp2.end), name.clone());
                        }
                    }
                }
            }
        }
        let closures = closures
            .into_iter()
            .map(|(span, s)| {
                let sym = &syms[s];
                (
                    span,
                    sym.renamed.clone().unwrap_or_else(|| sym.name.to_owned()),
                )
            })
            .collect();
        Plan { spans, closures }
    }
}

struct NameScope<'a> {
    parent: Option<usize>,
    counts: HashMap<Cow<'a, str>, u32>,
}

struct NameScopes<'a> {
    list: Vec<NameScope<'a>>,
}

impl<'a> NameScopes<'a> {
    fn push(&mut self, parent: usize) -> usize {
        self.list.push(NameScope {
            parent: Some(parent),
            counts: HashMap::new(),
        });
        self.list.len() - 1
    }

    fn lookup(&self, at: usize, name: &str) -> (bool, bool) {
        let mut s = Some(at);
        while let Some(i) = s {
            if self.list[i].counts.contains_key(name) {
                return (true, i == at);
            }
            s = self.list[i].parent;
        }
        if is_reserved(name) {
            return (true, at == 0);
        }
        (false, false)
    }

    /// Picks `name`, or `name` followed by the first free number from 2, and
    /// marks it taken. Returns `Some(new_name)` only when renamed.
    fn unused(&mut self, at: usize, name: Cow<'a, str>) -> Option<String> {
        let (used, here) = self.lookup(at, &name);
        if !used {
            self.list[at].counts.insert(name, 1);
            return None;
        }
        let mut tries = if here {
            self.list[at]
                .counts
                .get(name.as_ref())
                .copied()
                .unwrap_or(1)
        } else {
            1
        };
        let out = loop {
            tries += 1;
            let cand = format!("{name}{tries}");
            if !self.lookup(at, &cand).0 {
                if here {
                    self.list[at].counts.insert(name, tries);
                }
                break cand;
            }
        };
        self.list[at].counts.insert(Cow::Owned(out.clone()), 1);
        Some(out)
    }
}

/// Whether a namespace has runtime content, so that Go emits it.
fn namespace_has_values(ns: &TSNamespaceDeclaration<'_>) -> bool {
    match &ns.body {
        TSNamespaceDeclarationBody::TSNamespaceDeclaration(n) => {
            !n.declare && namespace_has_values(n)
        }
        TSNamespaceDeclarationBody::TSModuleBlock(b) => b.body.iter().any(statement_has_values),
    }
}

fn statement_has_values(st: &Statement<'_>) -> bool {
    let decl = match st {
        Statement::ExportDeclaration(e) => &e.declaration,
        Statement::ExportNamedDeclaration(e) => return e.export_kind.is_value(),
        Statement::ImportDeclaration(i) => return i.import_kind.is_value(),
        Statement::EmptyStatement(_) => return false,
        _ => match st.as_declaration() {
            Some(d) => d,
            None => return true,
        },
    };
    match decl {
        Declaration::TSTypeAliasDeclaration(_) | Declaration::TSInterfaceDeclaration(_) => false,
        Declaration::TSNamespaceDeclaration(n) => !n.declare && namespace_has_values(n),
        Declaration::TSExternalModuleDeclaration(_) | Declaration::TSGlobalDeclaration(_) => false,
        Declaration::VariableDeclaration(v) => !v.declare,
        Declaration::FunctionDeclaration(f) => !f.declare && f.body.is_some(),
        Declaration::ClassDeclaration(c) => !c.declare,
        Declaration::TSEnumDeclaration(e) => !e.declare,
        Declaration::TSImportEqualsDeclaration(i) => i.import_kind.is_value(),
    }
}

/// The root identifier of a JSX tag that reads a binding, with its span:
/// `<Item>` or `<ns.item>`, not an HTML or custom element (Go: tag).
fn jsx_tag_root<'a>(name: &JSXElementName<'a>) -> Option<(&'a str, Span)> {
    let (root, span, dotted) = match name {
        JSXElementName::Identifier(j) => (j.name.as_str(), j.span, false),
        JSXElementName::IdentifierReference(r) => (r.name.as_str(), r.span, false),
        JSXElementName::MemberExpression(m) => {
            let mut obj = &m.object;
            loop {
                match obj {
                    JSXMemberExpressionObject::MemberExpression(inner) => obj = &inner.object,
                    JSXMemberExpressionObject::IdentifierReference(r) => {
                        break (r.name.as_str(), r.span, true);
                    }
                    JSXMemberExpressionObject::ThisExpression(_) => return None,
                }
            }
        }
        JSXElementName::NamespacedName(_) | JSXElementName::ThisExpression(_) => return None,
    };
    if root.contains(['-', ':']) {
        return None;
    }
    if !dotted && root.chars().next().is_some_and(char::is_lowercase) {
        return None;
    }
    Some((root, span))
}

impl<'a> Visit<'a> for Collector<'a> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.add_ref(it.name.as_str(), RefSpans::One(it.span), RefKind::Plain);
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        if let Some(hoist) = self.bind {
            self.declare_id(it, hoist);
        }
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if it.declare {
            return;
        }
        let hoist = it.kind == VariableDeclarationKind::Var;
        for d in &it.declarations {
            self.pattern(&d.id, Some(hoist));
            if let Some(init) = &d.init {
                self.visit_expression(init);
            }
        }
    }

    fn visit_function(&mut self, it: &Function<'a>, _flags: ScopeFlags) {
        let Some(body) = &it.body else { return };
        if it.declare {
            return;
        }
        let mut self_name = None;
        if let Some(id) = &it.id {
            if it.r#type == FunctionType::FunctionDeclaration {
                // A function in a block belongs to the block, as in esbuild.
                self.declare_id(id, false);
            } else {
                self_name = Some(id);
            }
        }
        self.function_scopes(self_name, Some(&it.params), |c| c.visit_function_body(body));
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.function_scopes(None, Some(&it.params), |c| match &it.body {
            ArrowFunctionBody::FunctionBody(b) => c.visit_function_body(b),
            body => {
                if let Some(e) = body.as_expression() {
                    c.visit_expression(e);
                }
            }
        });
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        if it.declare {
            return;
        }
        let outer = self.cur;
        let saved_bind = self.bind.take();
        if let Some(id) = &it.id {
            if it.r#type == ClassType::ClassExpression {
                self.cur = self.new_scope(outer, false, None);
            }
            self.declare_id(id, false);
        }
        self.visit_decorators(&it.decorators);
        if let Some(h) = &it.heritage {
            self.visit_expression(&h.expression);
        }
        for el in &it.body.body {
            match el {
                ClassElement::StaticBlock(b) => {
                    self.function_scopes(None, None, |c| c.visit_statements(&b.body));
                }
                ClassElement::MethodDefinition(m) => {
                    if m.r#type == MethodDefinitionType::TSAbstractMethodDefinition {
                        continue;
                    }
                    self.visit_decorators(&m.decorators);
                    self.visit_property_key(&m.key);
                    self.visit_function(&m.value, ScopeFlags::empty());
                }
                ClassElement::PropertyDefinition(p) => {
                    if p.declare || p.r#type == PropertyDefinitionType::TSAbstractPropertyDefinition
                    {
                        continue;
                    }
                    self.visit_decorators(&p.decorators);
                    self.visit_property_key(&p.key);
                    if let Some(v) = &p.value {
                        self.visit_expression(v);
                    }
                }
                ClassElement::AccessorProperty(p) => {
                    if p.r#type == AccessorPropertyType::TSAbstractAccessorProperty {
                        continue;
                    }
                    self.visit_decorators(&p.decorators);
                    self.visit_property_key(&p.key);
                    if let Some(v) = &p.value {
                        self.visit_expression(v);
                    }
                }
                ClassElement::TSIndexSignature(_) => {}
            }
        }
        self.cur = outer;
        self.bind = saved_bind;
    }

    fn visit_block_statement(&mut self, it: &BlockStatement<'a>) {
        let outer = self.cur;
        self.cur = self.new_scope(outer, false, None);
        self.visit_statements(&it.body);
        self.cur = outer;
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        let outer = self.cur;
        self.cur = self.new_scope(outer, false, None);
        walk::walk_for_statement(self, it);
        self.cur = outer;
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        let outer = self.cur;
        self.cur = self.new_scope(outer, false, None);
        walk::walk_for_in_statement(self, it);
        self.cur = outer;
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        let outer = self.cur;
        self.cur = self.new_scope(outer, false, None);
        walk::walk_for_of_statement(self, it);
        self.cur = outer;
    }

    fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
        self.visit_expression(&it.discriminant);
        let outer = self.cur;
        self.cur = self.new_scope(outer, false, None);
        for case in &it.cases {
            if let Some(t) = &case.test {
                self.visit_expression(t);
            }
            self.visit_statements(&case.consequent);
        }
        self.cur = outer;
    }

    fn visit_catch_clause(&mut self, it: &CatchClause<'a>) {
        let outer = self.cur;
        self.cur = self.new_scope(outer, false, None);
        if let Some(p) = &it.param {
            self.pattern(&p.pattern, Some(false));
        }
        self.visit_block_statement(&it.body);
        self.cur = outer;
    }

    fn visit_with_statement(&mut self, _it: &WithStatement<'a>) {
        self.fail("a `with` statement");
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::Identifier(id) = &it.callee
            && id.name == "eval"
        {
            self.fail("a direct `eval`");
        }
        self.visit_expression(&it.callee);
        self.visit_arguments(&it.arguments);
    }

    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        if it.import_kind.is_type() {
            return;
        }
        let Some(specs) = &it.specifiers else { return };
        for s in specs {
            match s {
                ImportDeclarationSpecifier::ImportSpecifier(s) => {
                    if s.import_kind.is_value() {
                        self.declare_id(&s.local, false);
                    }
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                    self.declare_id(&s.local, false)
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                    self.declare_id(&s.local, false);
                }
            }
        }
    }

    fn visit_export_named_declaration(&mut self, it: &ExportNamedDeclaration<'a>) {
        if it.export_kind.is_type() {
            return;
        }
        for s in &it.specifiers {
            if s.export_kind.is_type() {
                continue;
            }
            if let ModuleExportName::IdentifierReference(r) = &s.local {
                self.add_ref(r.name.as_str(), RefSpans::One(r.span), RefKind::ExportNamed);
            }
        }
    }

    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'a>) {
        if it.export_kind.is_type() {
            return;
        }
        for s in &it.specifiers {
            if s.export_kind.is_value() {
                self.reexports.push(Cow::Owned(s.local.name().to_string()));
            }
        }
    }

    fn visit_export_all_declaration(&mut self, it: &ExportAllDeclaration<'a>) {
        if it.export_kind.is_value()
            && let Some(name) = &it.exported
        {
            self.reexports.push(Cow::Owned(name.name().to_string()));
        }
    }

    fn visit_export_default_declaration(&mut self, it: &ExportDefaultDeclaration<'a>) {
        match &it.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                self.visit_function(f, ScopeFlags::empty());
            }
            ExportDefaultDeclarationKind::ClassDeclaration(c) => self.visit_class(c),
            ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => {}
            other => {
                if let Some(e) = other.as_expression() {
                    match e {
                        Expression::Identifier(id)
                            if self.type_names.contains(id.name.as_str()) =>
                        {
                            self.add_ref(
                                id.name.as_str(),
                                RefSpans::One(id.span),
                                RefKind::ExportDefaultType,
                            );
                        }
                        _ => self.visit_expression(e),
                    }
                }
            }
        }
    }

    fn visit_ts_export_assignment(&mut self, it: &TSExportAssignment<'a>) {
        self.visit_expression(&it.expression);
        // Lowered to `module.exports = ...`.
        self.add_ref("module", RefSpans::None, RefKind::Plain);
    }

    fn visit_ts_import_equals_declaration(&mut self, it: &TSImportEqualsDeclaration<'a>) {
        if it.import_kind.is_type() {
            return;
        }
        // Lowered to `const id = require(...)` or `const id = A.B`.
        self.declare_id(&it.id, false);
        match &it.module_reference {
            TSModuleReference::ExternalModuleReference(_) => {
                self.add_ref("require", RefSpans::None, RefKind::Plain);
            }
            TSModuleReference::IdentifierReference(r) => self.visit_identifier_reference(r),
            TSModuleReference::QualifiedName(q) => {
                let mut left = &q.left;
                loop {
                    match left {
                        TSTypeName::QualifiedName(inner) => left = &inner.left,
                        TSTypeName::IdentifierReference(r) => {
                            self.visit_identifier_reference(r);
                            break;
                        }
                        TSTypeName::ThisExpression(_) => break,
                    }
                }
            }
        }
    }

    fn visit_ts_enum_declaration(&mut self, it: &TSEnumDeclaration<'a>) {
        if it.declare {
            return;
        }
        self.declare_id(&it.id, false);
        let members: HashSet<&'a str> = it
            .body
            .members
            .iter()
            .filter_map(|m| match &m.id {
                TSEnumMemberName::Identifier(n) => Some(n.name.as_str()),
                TSEnumMemberName::String(s) | TSEnumMemberName::ComputedString(s) => {
                    s.value.as_str()
                }
                TSEnumMemberName::ComputedTemplateString(_) => None,
            })
            .collect();
        self.closure(it.span, it.id.name.as_str(), |c, _| {
            c.enum_members.push(members);
            for m in &it.body.members {
                if let Some(init) = &m.initializer {
                    c.visit_expression(init);
                }
            }
            c.enum_members.pop();
        });
    }

    fn visit_ts_namespace_declaration(&mut self, it: &TSNamespaceDeclaration<'a>) {
        self.namespace(it);
    }

    fn visit_ts_external_module_declaration(&mut self, _it: &TSExternalModuleDeclaration<'a>) {}
    fn visit_ts_global_declaration(&mut self, _it: &TSGlobalDeclaration<'a>) {}
    fn visit_ts_type_alias_declaration(&mut self, _it: &TSTypeAliasDeclaration<'a>) {}
    fn visit_ts_interface_declaration(&mut self, _it: &TSInterfaceDeclaration<'a>) {}
    fn visit_ts_type(&mut self, _it: &TSType<'a>) {}
    fn visit_ts_type_annotation(&mut self, _it: &TSTypeAnnotation<'a>) {}
    fn visit_ts_type_parameter_declaration(&mut self, _it: &TSTypeParameterDeclaration<'a>) {}
    fn visit_ts_type_parameter_instantiation(&mut self, _it: &TSTypeParameterInstantiation<'a>) {}
    fn visit_ts_this_parameter(&mut self, _it: &TSThisParameter<'a>) {}

    fn visit_jsx_element(&mut self, it: &JSXElement<'a>) {
        let open = &it.opening_element;
        if let Some((root, span)) = jsx_tag_root(&open.name) {
            let spans = match it
                .closing_element
                .as_ref()
                .and_then(|close| jsx_tag_root(&close.name))
            {
                Some((_, s)) => RefSpans::Two(span, s),
                None => RefSpans::One(span),
            };
            self.add_ref(root, spans, RefKind::Plain);
        }
        self.visit_jsx_attribute_items(&open.attributes);
        self.visit_jsx_children(&it.children);
    }
}

/// Writes the chosen names into the tree.
struct Mutator<'a> {
    alloc: &'a Allocator,
    spans: HashMap<(u32, u32), String>,
    sites: usize,
}

impl<'a> Mutator<'a> {
    fn new_name(&mut self, span: Span) -> Option<Ident<'a>> {
        let name = self.spans.get(&(span.start, span.end))?;
        self.sites += 1;
        Some(Ident::from_str_in(name, &self.alloc))
    }

    fn renames(&self, span: Span) -> bool {
        self.spans.contains_key(&(span.start, span.end))
    }
}

fn binding_name<'b, 'a>(p: &'b BindingPattern<'a>) -> Option<&'b BindingIdentifier<'a>> {
    match p {
        BindingPattern::BindingIdentifier(b) => Some(b),
        BindingPattern::AssignmentPattern(a) => binding_name(&a.left),
        _ => None,
    }
}

impl<'a> VisitMut<'a> for Mutator<'a> {
    fn visit_binding_identifier(&mut self, it: &mut BindingIdentifier<'a>) {
        if let Some(n) = self.new_name(it.span) {
            it.name = n;
        }
    }

    fn visit_identifier_reference(&mut self, it: &mut IdentifierReference<'a>) {
        if let Some(n) = self.new_name(it.span) {
            it.name = n;
        }
    }

    fn visit_jsx_identifier(&mut self, it: &mut JSXIdentifier<'a>) {
        if let Some(n) = self.new_name(it.span) {
            it.name = n.into();
        }
    }

    fn visit_object_property(&mut self, it: &mut ObjectProperty<'a>) {
        walk_mut::walk_object_property(self, it);
        if it.shorthand
            && let (PropertyKey::StaticIdentifier(k), Expression::Identifier(v)) =
                (&it.key, &it.value)
            && k.name != v.name
        {
            it.shorthand = false;
        }
    }

    fn visit_binding_property(&mut self, it: &mut BindingProperty<'a>) {
        walk_mut::walk_binding_property(self, it);
        if it.shorthand
            && let (PropertyKey::StaticIdentifier(k), Some(v)) = (&it.key, binding_name(&it.value))
            && k.name != v.name
        {
            it.shorthand = false;
        }
    }

    fn visit_assignment_target_property(&mut self, it: &mut AssignmentTargetProperty<'a>) {
        let original = match it {
            AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(p)
                if self.renames(p.binding.span) =>
            {
                Some(p.binding.name)
            }
            _ => None,
        };
        walk_mut::walk_assignment_target_property(self, it);
        let Some(key) = original else { return };
        // `{ a } = o` becomes `{ a: a2 } = o`.
        let b = AstBuilder::new(self.alloc);
        let AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(p) =
            it.take_in(&self.alloc)
        else {
            unreachable!("matched above");
        };
        let p = p.unbox();
        let id = p.binding;
        let binding = match p.init {
            Some(init) => {
                let target =
                    AssignmentTarget::new_assignment_target_identifier(id.span, id.name, &b);
                AssignmentTargetMaybeDefault::new_assignment_target_with_default(
                    p.span, target, init, &b,
                )
            }
            None => {
                AssignmentTargetMaybeDefault::new_assignment_target_identifier(id.span, id.name, &b)
            }
        };
        let name = PropertyKey::new_static_identifier(id.span, key, &b);
        *it = AssignmentTargetProperty::new_assignment_target_property_property(
            p.span, name, binding, &b,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{ParseOptions, parse};
    use crate::print::{PrintOptions, print};

    fn renamed(path: &str, src: &str) -> String {
        let alloc = Allocator::default();
        let p = parse(&alloc, path, src, &ParseOptions::default());
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        print(p.program, &PrintOptions::default())
    }

    #[test]
    fn renames_shadowing_params() {
        let out = renamed(
            "a.ts",
            "const x = 1;\nexport const f = (x: number) => x + 1;\n",
        );
        assert!(out.contains("(x2: number) => x2 + 1"), "{out}");
    }

    #[test]
    fn writes_out_shorthand_properties() {
        let src = "const a = 1;\nexport function f(o: any) {\n  let a;\n  ({ a } = o);\n  const { a: b, ...r } = o;\n  return { a, b, r };\n}\nexport function g({ a = 1 }) { return a; }\n";
        let out = renamed("a.ts", src);
        assert!(
            out.contains("({a: a2} = o)") || out.contains("({ a: a2 } = o)"),
            "{out}"
        );
        assert!(out.contains("a: a2,") || out.contains("a: a2 }"), "{out}");
        assert!(out.contains("a: a2 = 1"), "{out}");
    }

    #[test]
    fn leaves_javascript_alone() {
        let out = renamed("a.js", "const x = 1;\nexport const f = (x) => x;\n");
        assert!(out.contains("(x) => x"), "{out}");
    }

    #[test]
    fn skips_direct_eval() {
        let alloc = Allocator::default();
        let src = "const x = 1;\nexport function f(x: number) { return eval('x'); }\n";
        let opts = ParseOptions {
            rename_shadowed: Some(false),
            ..ParseOptions::default()
        };
        let (mut program, errs) = crate::parse::parse_program(&alloc, "a.ts", src, &opts);
        assert!(errs.is_empty());
        let r = rename_shadowed(&alloc, &mut program);
        assert_eq!(r.skipped, Some("a direct `eval`"));
        assert_eq!(r.sites, 0);
    }

    #[test]
    fn reports_closure_names() {
        let alloc = Allocator::default();
        let src = "export namespace NS { export const v = 1; }\nexport enum E { A }\n";
        let opts = ParseOptions {
            rename_shadowed: Some(false),
            ..ParseOptions::default()
        };
        let (mut program, _) = crate::parse::parse_program(&alloc, "a.ts", src, &opts);
        let r = rename_shadowed(&alloc, &mut program);
        let names: Vec<_> = r.closures.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(names, ["NS2", "E2"]);
    }
}
