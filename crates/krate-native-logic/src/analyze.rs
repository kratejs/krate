//! What a module declares, which function owns each variable and which
//! functions capture it.

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Scoping, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Something a function reads from outside.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Cap {
    Sym(SymbolId),
    /// `this`, `arguments` and `new.target` of an outer function, for arrows.
    This(usize),
    Args(usize),
    Target(usize),
    /// A class and its prototype, for `super`.
    Class(u32),
    Proto(u32),
    /// A private name of a class, by the start of its declaration.
    Private(u32),
    /// The computed name of a field, by the start of the field: it is
    /// evaluated once, where the class is.
    Key(u32),
}

#[derive(Debug, Default)]
pub struct FnData {
    pub parent: usize,
    /// Keep the original text only where the script asks for it.
    pub source: Option<Span>,
    pub arrow: bool,
    pub is_async: bool,
    pub generator: bool,
    pub derived: bool,
    /// Where its closure is made: declarations are hoisted.
    pub made_at: u32,
    pub captures: Vec<Cap>,
    uses: BTreeSet<Cap>,
    /// `this`, `arguments` and `new.target` are read here or in an arrow.
    pub this: bool,
    pub args: bool,
    pub target: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Store {
    /// A slot of the module.
    Module(usize),
    /// A Rust variable or a slot of the coroutine.
    Local,
    /// Shared with closures and changed: a cell of the heap.
    Cell,
}

#[derive(Debug, Default)]
pub struct SymData {
    pub owner: usize,
    declared_until: u32,
    /// `let`, `const` or `class`: reading it too early is an error.
    lexical: bool,
    pub constant: bool,
    /// Where it is first named.
    first_use: Option<u32>,
    /// Whether a read may come before the declaration ran.
    pub early: bool,
    pub written: bool,
    /// Read other than as the callee of a call.
    pub as_value: bool,
    reads_source: bool,
    pub used_in: BTreeSet<usize>,
    /// The function that is always its value.
    pub direct: Option<Span>,
    /// The one function it is given anywhere.
    pub given: Option<Span>,
    /// Is given more than one, or something else.
    several: bool,
    pub import: Option<(String, String)>,
    /// A function declaration, which is made before the module runs.
    pub hoisted: bool,
    /// Of the module itself, not of a block in it.
    pub root: bool,
}

pub struct Analysis {
    pub fns: Vec<FnData>,
    /// Functions, initializers and blocks compiled as functions, by position.
    pub at: HashMap<Span, usize>,
    pub syms: BTreeMap<SymbolId, SymData>,
    pub stores: HashMap<SymbolId, Store>,
    pub vars: usize,
    /// Exported names and the symbols behind them.
    pub exports: Vec<(String, SymbolId)>,
    pub default_expr: bool,
    pub reexports: Vec<(String, String, String)>,
    /// The functions classes and private names are declared in.
    pub owners: HashMap<u32, usize>,
    /// Functions with captures that are called by name.
    pub by_name: HashSet<usize>,
}

struct Walk<'s, 'a> {
    s: &'s Scoping,
    a: Analysis,
    stack: Vec<usize>,
    /// Starts of the blocks around, where function declarations are made.
    blocks: Vec<u32>,
    classes: Vec<(u32, Vec<(String, u32)>)>,
    callee: Option<Span>,
    /// The name an assignment gives a function to.
    giving: Option<Span>,
    exported: HashSet<String>,
    var: bool,
    /// In the head of a loop over something, which gives values.
    each: bool,
    constant: bool,
    _p: std::marker::PhantomData<&'a ()>,
}

/// The initializer of a field is compiled as a part of one function per class.
/// Whether the name of a field is known only when the class is made.
pub fn runtime_key(p: &PropertyDefinition<'_>) -> bool {
    p.key.is_expression() && p.key.static_name().is_none_or(|n| n.as_str().is_none())
}

struct FindSuper(bool);
impl<'a> Visit<'a> for FindSuper {
    fn visit_super(&mut self, _: &Super) {
        self.0 = true;
    }
}

/// Whether `super` stands anywhere in a method.
pub fn uses_super(f: &Function<'_>) -> bool {
    let mut find = FindSuper(false);
    find.visit_function(f, ScopeFlags::Function);
    find.0
}

pub fn fields_span(c: &Class<'_>) -> Span {
    Span::new(c.body.span.start, c.body.span.start)
}

impl SymData {
    /// The function it has whenever it has anything: before that it is
    /// `undefined`, or reading it throws.
    pub fn only(&self) -> Option<Span> {
        self.given.filter(|_| !self.several && self.import.is_none())
    }
}

impl<'a> Walk<'_, 'a> {
    fn top(&self) -> usize {
        self.stack.last().copied().unwrap_or(0)
    }

    fn sym(&mut self, id: SymbolId) -> &mut SymData {
        self.a.syms.entry(id).or_default()
    }

    fn declare(&mut self, id: SymbolId, until: u32) {
        let top = self.top();
        let s = self.sym(id);
        s.owner = top;
        s.declared_until = s.declared_until.max(until);
    }

    /// Notes that a variable is given the function at `span`.
    fn gives(&mut self, id: SymbolId, span: Span) {
        let s = self.sym(id);
        s.several |= s.given.is_some_and(|l| l != span);
        s.given = Some(span);
    }

    fn enter(&mut self, span: Span, data: FnData) -> usize {
        let id = self.a.fns.len();
        self.a.fns.push(FnData {
            parent: self.top(),
            ..data
        });
        self.a.at.insert(span, id);
        self.stack.push(id);
        id
    }

    /// The function whose `this` an arrow sees.
    fn receiver(&self) -> usize {
        let mut f = self.top();
        while f != 0 && self.a.fns[f].arrow {
            f = self.a.fns[f].parent;
        }
        f
    }

    fn need(&mut self, make: fn(usize) -> Cap) {
        let r = self.receiver();
        match make(r) {
            Cap::This(_) => self.a.fns[r].this = true,
            Cap::Args(_) => self.a.fns[r].args = true,
            _ => self.a.fns[r].target = true,
        }
        let top = self.top();
        if top != r {
            self.a.fns[top].uses.insert(make(r));
        }
    }

    fn reference(&mut self, id: &IdentifierReference<'a>) {
        let r = self.s.get_reference(id.reference_id());
        let Some(sym) = r.symbol_id() else {
            if id.name == "arguments" {
                self.need(Cap::Args);
            }
            return;
        };
        let (read, write) = (r.is_read(), r.is_write());
        let called = self.callee == Some(id.span);
        let giving = self.giving;
        let top = self.top();
        let s = self.sym(sym);
        s.first_use = Some(s.first_use.map_or(id.span.start, |a| a.min(id.span.start)));
        s.written |= write;
        s.several |= write && giving != Some(id.span);
        s.as_value |= read && !called;
        s.used_in.insert(top);
        self.a.fns[top].uses.insert(Cap::Sym(sym));
    }

    fn params(&mut self, p: &FormalParameters<'a>) {
        for p in &p.items {
            // A default can read or capture a later parameter. Keep those
            // bindings uninitialized until their own turn in the list.
            self.visit_binding_pattern(&p.pattern);
            for id in p.pattern.get_binding_identifiers() {
                let sym = self.sym(id.symbol_id());
                sym.lexical = true;
                sym.declared_until = p.span.end;
            }
            if let Some(i) = &p.initializer {
                self.visit_expression(i);
            }
        }
        if let Some(r) = &p.rest {
            self.visit_binding_pattern(&r.rest.argument);
            for id in r.rest.argument.get_binding_identifiers() {
                let sym = self.sym(id.symbol_id());
                sym.lexical = true;
                sym.declared_until = r.span.end;
            }
        }
    }

    fn field_key(&mut self, p: &PropertyDefinition<'a>) {
        if runtime_key(p) {
            let top = self.top();
            self.a.fns[top].uses.insert(Cap::Key(p.span.start));
        }
    }

    fn private(&mut self, name: &str) {
        for (_, names) in self.classes.iter().rev() {
            if let Some((_, at)) = names.iter().find(|n| n.0 == name) {
                let (top, at) = (self.top(), *at);
                self.a.fns[top].uses.insert(Cap::Private(at));
                return;
            }
        }
    }
}

impl<'a> Visit<'a> for Walk<'_, 'a> {
    fn visit_function(&mut self, f: &Function<'a>, _: ScopeFlags) {
        let declared = f.r#type == FunctionType::FunctionDeclaration;
        if let Some(id) = &f.id {
            // Later than what else is hoisted in the block, which may use it.
            let at = if declared {
                self.blocks.last().map_or(1, |b| b + 1)
            } else {
                u32::MAX
            };
            self.declare(id.symbol_id(), at);
            self.sym(id.symbol_id()).hoisted = declared;
            if f.body.is_some() {
                self.gives(id.symbol_id(), f.span);
            }
            if !declared {
                // Its own name is a variable made before the closure.
                self.sym(id.symbol_id()).declared_until = u32::MAX;
                self.sym(id.symbol_id()).constant = true;
            }
        }
        let made_at = if declared {
            self.blocks.last().copied().unwrap_or(0)
        } else {
            f.span.start
        };
        self.enter(
            f.span,
            FnData {
                is_async: f.r#async,
                generator: f.generator,
                made_at,
                ..FnData::default()
            },
        );
        self.blocks.push(f.span.start);
        self.params(&f.params);
        if let Some(b) = &f.body {
            walk::walk_function_body(self, b);
        }
        self.blocks.pop();
        self.stack.pop();
    }

    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        self.enter(
            f.span,
            FnData {
                arrow: true,
                is_async: f.r#async,
                made_at: f.span.start,
                ..FnData::default()
            },
        );
        self.blocks.push(f.span.start);
        self.params(&f.params);
        walk::walk_arrow_function_body(self, &f.body);
        self.blocks.pop();
        self.stack.pop();
    }

    fn visit_block_statement(&mut self, b: &BlockStatement<'a>) {
        self.blocks.push(b.span.start);
        walk::walk_block_statement(self, b);
        self.blocks.pop();
    }

    fn visit_switch_statement(&mut self, b: &SwitchStatement<'a>) {
        self.blocks.push(b.span.start);
        walk::walk_switch_statement(self, b);
        self.blocks.pop();
    }

    fn visit_class(&mut self, c: &Class<'a>) {
        if let Some(id) = &c.id {
            self.declare(id.symbol_id(), c.span.end);
            self.sym(id.symbol_id()).lexical = c.r#type == ClassType::ClassDeclaration;
        }
        if let Some(h) = &c.heritage {
            self.visit_expression(&h.expression);
        }
        let mut names = Vec::new();
        for e in &c.body.body {
            let key = match e {
                ClassElement::MethodDefinition(m) => &m.key,
                ClassElement::PropertyDefinition(p) => &p.key,
                _ => continue,
            };
            if let PropertyKey::PrivateIdentifier(p) = key
                && !names.iter().any(|n: &(String, u32)| n.0 == p.name.as_str()) {
                    names.push((p.name.to_string(), p.span.start));
                }
        }
        let top = self.top();
        self.a.owners.insert(c.span.start, top);
        self.a.owners.extend(names.iter().map(|n| (n.1, top)));
        self.classes.push((c.span.start, names));
        for e in &c.body.body {
            match e {
                ClassElement::MethodDefinition(m) => {
                    if m.key.is_expression() {
                        self.visit_property_key(&m.key);
                    }
                    self.visit_function(&m.value, ScopeFlags::Function);
                    if m.kind == MethodDefinitionKind::Constructor {
                        let id = self.a.at[&m.value.span];
                        self.a.fns[id].derived = c.heritage.is_some();
                    }
                }
                ClassElement::PropertyDefinition(p) if p.key.is_expression() => {
                    if runtime_key(p) {
                        self.a.owners.insert(p.span.start, top);
                    }
                    self.visit_property_key(&p.key);
                }
                _ => {}
            }
        }
        let fields = c
            .body
            .body
            .iter()
            .any(|e| matches!(e, ClassElement::PropertyDefinition(p) if !p.r#static));
        if fields {
            self.enter(
                fields_span(c),
                FnData {
                    made_at: c.span.start,
                    ..FnData::default()
                },
            );
            for e in &c.body.body {
                if let ClassElement::PropertyDefinition(p) = e
                    && !p.r#static {
                        self.field_key(p);
                        if let PropertyKey::PrivateIdentifier(k) = &p.key {
                            self.private(k.name.as_str());
                        }
                        if let Some(v) = &p.value {
                            self.visit_expression(v);
                        }
                    }
            }
            self.stack.pop();
        }
        // Static parts run once each, as functions called on the class.
        for e in &c.body.body {
            match e {
                ClassElement::PropertyDefinition(p) if p.r#static => {
                    self.enter(
                        p.span,
                        FnData {
                            made_at: c.span.start,
                            ..FnData::default()
                        },
                    );
                    self.field_key(p);
                    if let PropertyKey::PrivateIdentifier(k) = &p.key {
                        self.private(k.name.as_str());
                    }
                    if let Some(v) = &p.value {
                        self.visit_expression(v);
                    }
                    self.stack.pop();
                }
                ClassElement::StaticBlock(b) => {
                    self.enter(
                        b.span,
                        FnData {
                            made_at: c.span.start,
                            ..FnData::default()
                        },
                    );
                    self.blocks.push(b.span.start);
                    walk::walk_static_block(self, b);
                    self.blocks.pop();
                    self.stack.pop();
                }
                _ => {}
            }
        }
        self.classes.pop();
    }

    fn visit_private_field_expression(&mut self, e: &PrivateFieldExpression<'a>) {
        self.private(e.field.name.as_str());
        walk::walk_private_field_expression(self, e);
    }

    fn visit_private_in_expression(&mut self, e: &PrivateInExpression<'a>) {
        self.private(e.left.name.as_str());
        walk::walk_private_in_expression(self, e);
    }

    /// A method of an object literal that says `super` has the literal as
    /// its home, which is kept like the prototype of a class.
    fn visit_object_method_property(&mut self, p: &ObjectMethodProperty<'a>) {
        self.visit_property_key(&p.key);
        let home = uses_super(&p.value);
        if home {
            let top = self.top();
            self.a.owners.insert(p.span.start, top);
            self.classes.push((p.span.start, Vec::new()));
        }
        self.visit_function(&p.value, ScopeFlags::Function);
        if home {
            self.classes.pop();
        }
    }

    fn visit_super(&mut self, _: &Super) {
        if let Some((c, _)) = self.classes.last() {
            let (c, top) = (*c, self.top());
            self.a.fns[top].uses.insert(Cap::Class(c));
            self.a.fns[top].uses.insert(Cap::Proto(c));
        }
        self.need(Cap::This);
        self.need(Cap::Target);
    }

    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.need(Cap::This);
    }

    fn visit_new_target(&mut self, _: &NewTarget) {
        self.need(Cap::Target);
    }

    fn visit_variable_declaration(&mut self, d: &VariableDeclaration<'a>) {
        let outer = std::mem::replace(&mut self.var, d.kind == VariableDeclarationKind::Var);
        let constant = std::mem::replace(
            &mut self.constant,
            d.kind == VariableDeclarationKind::Const,
        );
        walk::walk_variable_declaration(self, d);
        self.var = outer;
        self.constant = constant;
    }

    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        // A `var` of a loop is one variable for all rounds.
        let var = std::mem::take(&mut self.var);
        let ids = d.id.get_binding_identifiers();
        for id in &ids {
            let known = self
                .a
                .syms
                .get(&id.symbol_id())
                .is_some_and(|s| s.declared_until > 0);
            self.declare(id.symbol_id(), d.span.end);
            self.sym(id.symbol_id()).lexical = !var;
            self.sym(id.symbol_id()).constant = self.constant;
            if known || var {
                // `var` more than once, or a function of the same name.
                self.sym(id.symbol_id()).written = true;
            }
        }
        if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init)
            && let Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) = init
        {
            self.gives(id.symbol_id(), init.span());
            if self.top() == 0 {
                self.sym(id.symbol_id()).direct = Some(init.span());
            }
        } else if d.init.is_some()
            || self.each
            || !matches!(d.id, BindingPattern::BindingIdentifier(_))
        {
            for id in &ids {
                self.sym(id.symbol_id()).several = true;
            }
        }
        walk::walk_variable_declarator(self, d);
        self.var = var;
    }

    fn visit_for_statement_left(&mut self, l: &ForStatementLeft<'a>) {
        let outer = std::mem::replace(&mut self.each, true);
        walk::walk_for_statement_left(self, l);
        self.each = outer;
    }

    fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
        // Parameters and what no declarator declared.
        if !self
            .a
            .syms
            .get(&id.symbol_id())
            .is_some_and(|s| s.declared_until > 0)
        {
            self.declare(id.symbol_id(), 0);
            self.sym(id.symbol_id()).several = true;
        }
    }

    fn visit_member_expression(&mut self, e: &MemberExpression<'a>) {
        walk::walk_member_expression(self, e);
        if e.static_property_name().and_then(|n| n.as_str()) != Some("toString") {
            return;
        }
        let receiver = e.object().get_inner_expression();
        if let Expression::Identifier(id) = receiver {
            if let Some(sym) = self.s.get_reference(id.reference_id()).symbol_id() {
                self.sym(sym).reads_source = true;
            }
        } else if let Some(&fid) = self.a.at.get(&receiver.span()) {
            self.a.fns[fid].source = Some(receiver.span());
        }
    }

    fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
        if let Expression::Identifier(id) = &e.callee {
            self.callee = Some(id.span);
        }
        walk::walk_call_expression(self, e);
    }

    fn visit_assignment_expression(&mut self, e: &AssignmentExpression<'a>) {
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &e.left
            && let Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) =
                &e.right
            && let Some(sym) = self.s.get_reference(id.reference_id()).symbol_id()
        {
            self.gives(sym, e.right.span());
            self.giving = Some(id.span);
        }
        walk::walk_assignment_expression(self, e);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.reference(id);
    }

    fn visit_import_declaration(&mut self, d: &ImportDeclaration<'a>) {
        let from = d.source.value.display().to_string();
        for s in d.specifiers.iter().flatten() {
            let (local, name) = match s {
                ImportDeclarationSpecifier::ImportSpecifier(s) => {
                    (&s.local, s.imported.name().to_string())
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                    (&s.local, "default".to_string())
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                    (&s.local, "*".to_string())
                }
            };
            self.declare(local.symbol_id(), 0);
            self.sym(local.symbol_id()).import = Some((from.clone(), name));
        }
    }

    fn visit_export_named_declaration(&mut self, d: &ExportNamedDeclaration<'a>) {
        for s in &d.specifiers {
            if let ModuleExportName::IdentifierReference(id) = &s.local
                && let Some(sym) = self.s.get_reference(id.reference_id()).symbol_id() {
                    let name = s.exported.name().to_string();
                    self.exported.insert(name.clone());
                    self.a.exports.push((name, sym));
                    let sym = self.sym(sym);
                    sym.as_value = true;
                    sym.used_in.insert(usize::MAX);
                }
        }
    }

    fn visit_export_from_declaration(&mut self, d: &ExportFromDeclaration<'a>) {
        for s in &d.specifiers {
            self.a.reexports.push((
                s.exported.name().to_string(),
                d.source.value.display().to_string(),
                s.local.name().to_string(),
            ));
        }
    }

    fn visit_export_declaration(&mut self, d: &ExportDeclaration<'a>) {
        walk::walk_export_declaration(self, d);
        let ids: Vec<(String, SymbolId)> = match &d.declaration {
            Declaration::VariableDeclaration(v) => v
                .declarations
                .iter()
                .flat_map(|d| d.id.get_binding_identifiers())
                .map(|i| (i.name.to_string(), i.symbol_id()))
                .collect(),
            Declaration::FunctionDeclaration(f) => {
                f.id.iter()
                    .map(|i| (i.name.to_string(), i.symbol_id()))
                    .collect()
            }
            Declaration::ClassDeclaration(c) => {
                c.id.iter()
                    .map(|i| (i.name.to_string(), i.symbol_id()))
                    .collect()
            }
            _ => Vec::new(),
        };
        for (name, sym) in ids {
            self.a.exports.push((name, sym));
            let s = self.sym(sym);
            s.as_value = true;
            s.used_in.insert(usize::MAX);
        }
    }

    fn visit_export_default_declaration(&mut self, d: &ExportDefaultDeclaration<'a>) {
        walk::walk_export_default_declaration(self, d);
        self.a.default_expr = true;
    }
}

/// Whether evaluating `e` runs no code of the module and reads no variable.
fn calls_nothing(e: &Expression<'_>) -> bool {
    match e {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_) => true,
        Expression::TemplateLiteral(t) => t.expressions.is_empty(),
        Expression::UnaryExpression(u) => calls_nothing(&u.argument),
        Expression::ArrayExpression(a) => a
            .elements
            .iter()
            .all(|e| e.as_expression().is_some_and(calls_nothing)),
        Expression::ObjectExpression(o) => o.properties.iter().all(|p| {
            matches!(p, ObjectPropertyKind::ObjectProperty(p)
                if p.key.static_name().is_some() && calls_nothing(&p.value))
        }),
        // An empty collection, the usual state of a module.
        Expression::NewExpression(n) => {
            n.arguments.is_empty()
                && matches!(&n.callee, Expression::Identifier(i)
                    if matches!(i.name.as_str(), "Map" | "Set" | "WeakMap" | "WeakSet"))
        }
        _ => false,
    }
}

/// Where the first statement of the module starts that may run a function of
/// it: before that, no function can see a variable that is not set yet.
fn quiet_until(program: &Program<'_>) -> u32 {
    let quiet = |d: &VariableDeclaration<'_>| {
        d.declarations.iter().all(|d| {
            matches!(d.id, BindingPattern::BindingIdentifier(_))
                && d.init.as_ref().is_none_or(calls_nothing)
        })
    };
    program
        .body
        .iter()
        .find(|s| match s {
            Statement::FunctionDeclaration(_) | Statement::ImportDeclaration(_) => false,
            Statement::VariableDeclaration(d) => !quiet(d),
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::FunctionDeclaration(_) => false,
                Declaration::VariableDeclaration(d) => !quiet(d),
                _ => true,
            },
            _ => true,
        })
        .map_or(u32::MAX, |s| s.span().start)
}

pub fn analyze<'a>(program: &Program<'a>, s: &Scoping) -> Analysis {
    let mut w = Walk {
        s,
        a: Analysis {
            fns: vec![FnData::default()],
            at: HashMap::new(),
            syms: BTreeMap::new(),
            stores: HashMap::new(),
            vars: 0,
            exports: Vec::new(),
            default_expr: false,
            reexports: Vec::new(),
            owners: HashMap::new(),
            by_name: HashSet::new(),
        },
        stack: vec![0],
        blocks: vec![0],
        classes: Vec::new(),
        callee: None,
        giving: None,
        exported: HashSet::new(),
        var: false,
        each: false,
        constant: false,
        _p: std::marker::PhantomData,
    };
    for d in &program.body {
        w.visit_statement(d);
    }
    let mut a = w.a;
    // Function declarations of the module that nothing assigns to.
    for d in &program.body {
        let f = match d {
            Statement::FunctionDeclaration(f) => f,
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::FunctionDeclaration(f) => f,
                _ => continue,
            },
            _ => continue,
        };
        if let (Some(id), Some(_)) = (&f.id, &f.body)
            && let Some(s) = a.syms.get_mut(&id.symbol_id()) {
                s.direct = Some(f.span);
            }
    }
    for s in a.syms.values_mut() {
        if s.written {
            s.direct = None;
        }
        // A use can precede the declaration, and later assignments can
        // change what the name denotes. Resolve it after the whole walk.
        if s.reads_source
            && let Some(span) = s.only()
            && let Some(&fid) = a.at.get(&span)
        {
            a.fns[fid].source = Some(span);
        }
    }
    let root = s.root_scope_id();
    for (id, d) in &mut a.syms {
        d.root = d.owner == 0 && s.symbol_scope_id(*id) == root;
    }
    // Uses reach the owner through every function in between.
    let owner_of = |a: &Analysis, c: &Cap| match c {
        Cap::Sym(s) => a.syms.get(s).map_or(0, |s| s.owner),
        Cap::This(f) | Cap::Args(f) | Cap::Target(f) => *f,
        Cap::Class(c) | Cap::Proto(c) | Cap::Private(c) | Cap::Key(c) => a.owners.get(c).copied().unwrap_or(0),
    };
    for f in (1..a.fns.len()).rev() {
        let uses: Vec<Cap> = a.fns[f].uses.iter().copied().collect();
        for c in uses {
            let owner = owner_of(&a, &c);
            let is_module = matches!(c, Cap::Sym(s) if a.syms.get(&s).is_some_and(|s| s.root));
            if owner == f || is_module {
                continue;
            }
            a.fns[f].captures.push(c);
            let p = a.fns[f].parent;
            // Names of classes end at the function the class is in, which
            // has them too: `compile` declares them where the class is.
            a.fns[p].uses.insert(c);
        }
    }
    a.by_name = a
        .syms
        .values()
        .filter_map(|s| a.at.get(&s.only()?).copied())
        .collect();
    let quiet = quiet_until(program);
    for (id, s) in &mut a.syms {
        let inner = s.used_in.iter().any(|f| *f != s.owner);
        // A closure that is made before the declaration ran, or a name that
        // stands before it.
        let before = s.used_in.iter().any(|f| {
            let mut f = *f;
            if f == s.owner || f == usize::MAX {
                return false;
            }
            while a.fns[f].parent != s.owner && f != 0 {
                f = a.fns[f].parent;
            }
            a.fns[f].made_at < s.declared_until
        });
        // Of the module's variables, those declared before anything can run
        // are never read too early, wherever their names stand.
        s.early = s.lexical
            && !(s.root && s.declared_until <= quiet)
            && (before || s.first_use.is_some_and(|u| u < s.declared_until));
        let store = if s.root {
            if inner || s.hoisted {
                a.vars += 1;
                Store::Module(a.vars - 1)
            } else {
                Store::Local
            }
        } else if !inner {
            Store::Local
        } else {
            // A copy is enough when nothing writes it after the closure.
            if s.written || before {
                Store::Cell
            } else {
                Store::Local
            }
        };
        a.stores.insert(*id, store);
    }
    a
}
