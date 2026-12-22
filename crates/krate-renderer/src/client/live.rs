//! Values whose properties change after they are made: a resource's
//! `loading`, `error` and `state`.
//!
//! A read of such a property must stay a read in the compiled code, like a
//! call of a signal getter. The scan follows these values through a module:
//! destructuring, aliases, lists, objects, the results of functions, and
//! what the module imports and exports. What a package's function returns
//! is not known; there the names of the properties decide.

use std::collections::BTreeMap;

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_syntax::scope::ScopeFlags;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::FxHashMap;

use super::api::{is_api_source, is_hook_name};

/// Where live values are in a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Live {
    /// An object whose properties are live.
    Object,
    /// Perhaps such an object (a package made it): reads of
    /// [`LIVE_NAMES`] are live.
    Maybe,
    /// An array with known places.
    Array(Vec<Option<Live>>),
    /// An array of equal items.
    List(Box<Live>),
    Record(BTreeMap<String, Live>),
    /// A function and its result. `makes`: each call makes a new one, so a
    /// call must not be part of a live read (it would run again whenever
    /// what it made changes).
    Returns {
        result: Box<Live>,
        makes: bool,
    },
}

/// The live properties of accessors in the style of `createResource`.
const LIVE_NAMES: &[&str] = &["loading", "error", "state", "latest"];

/// Runtime functions with a live result, by package.
fn known(source: &str, name: &str) -> Option<Live> {
    let result = match name {
        "createResource" if source == "@krate/runtime" || source == "krate" => {
            Live::Array(vec![Some(Live::Object), None])
        }
        "createLoader" if source.starts_with("@krate/three") => Live::Object,
        _ => return None,
    };
    Some(Live::Returns {
        result: Box::new(result),
        makes: true,
    })
}

/// What a package exports: perhaps a function that makes a live object.
fn package_function() -> Live {
    Live::Returns {
        result: Box::new(Live::Maybe),
        makes: true,
    }
}

/// Whether a module's text can make a value the scan is sure about.
pub fn mentions_live(source: &str) -> bool {
    source.contains("createResource") || source.contains("createLoader")
}

impl Live {
    /// Whether the value is or holds a live object.
    fn holds_object(&self) -> bool {
        match self {
            Live::Object => true,
            Live::Maybe | Live::Returns { .. } => false,
            Live::Array(items) => items.iter().flatten().any(Live::holds_object),
            Live::List(item) => item.holds_object(),
            Live::Record(entries) => entries.values().any(Live::holds_object),
        }
    }

    fn index(&self, i: usize) -> Option<Live> {
        match self {
            Live::Array(items) => items.get(i).cloned().flatten(),
            Live::List(item) => Some((**item).clone()),
            Live::Maybe => Some(Live::Maybe),
            _ => None,
        }
    }

    fn key(&self, name: &str) -> Option<Live> {
        match self {
            Live::Record(entries) => entries.get(name).cloned(),
            Live::Maybe if !LIVE_NAMES.contains(&name) => Some(Live::Maybe),
            _ => name.parse().ok().and_then(|i| self.index(i)),
        }
    }

    /// Whether reading `name` of the value (None: a computed name) is a
    /// live read.
    fn live_read(&self, name: Option<&str>) -> bool {
        match self {
            Live::Object => true,
            Live::Maybe => name.is_none_or(|n| LIVE_NAMES.contains(&n)),
            _ => false,
        }
    }

    /// What either of two values may be.
    fn or(a: Option<Live>, b: Option<Live>) -> Option<Live> {
        match (a, b) {
            (Some(Live::Maybe), Some(b)) => Some(b),
            (a, b) => a.or(b),
        }
    }
}

/// The live values of a module, by symbol.
#[derive(Debug, Default)]
pub struct LiveValues {
    by_symbol: FxHashMap<SymbolId, Live>,
}

impl LiveValues {
    /// Scans a module. `imported` has the live values it imports from
    /// other project modules, by local name.
    pub fn scan(
        program: &Program<'_>,
        scoping: &Scoping,
        imported: &BTreeMap<String, Live>,
    ) -> LiveValues {
        let mut out = LiveValues::default();
        for stmt in &program.body {
            let Statement::ImportDeclaration(d) = stmt else {
                continue;
            };
            let source = d.source.value.as_str().unwrap_or("");
            let package = !source.starts_with(['.', '/', '#', '@', '~'])
                || source.starts_with('@') && !source.starts_with("@/");
            for spec in d.specifiers.iter().flatten() {
                let local = spec.local();
                let live = match spec {
                    _ if imported.contains_key(local.name.as_str()) => {
                        imported.get(local.name.as_str()).cloned()
                    }
                    ImportDeclarationSpecifier::ImportSpecifier(s) if is_api_source(source) => {
                        known(source, s.imported.name().as_str())
                    }
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(_)
                        if is_api_source(source) =>
                    {
                        let entries: BTreeMap<String, Live> = ["createResource", "createLoader"]
                            .into_iter()
                            .filter_map(|n| Some((n.to_owned(), known(source, n)?)))
                            .collect();
                        (!entries.is_empty()).then_some(Live::Record(entries))
                    }
                    _ if package && !is_api_source(source) => Some(package_function()),
                    _ => None,
                };
                if let (Some(sym), Some(live)) = (local.symbol_id.get(), live) {
                    out.by_symbol.insert(sym, live);
                }
            }
        }
        if out.by_symbol.is_empty() {
            return out;
        }
        // A function may be used before its declaration, and one function
        // may return another's result.
        for _ in 0..4 {
            let mut pass = Pass {
                values: &mut out,
                scoping,
                changed: false,
            };
            pass.visit_program(program);
            if !pass.changed {
                break;
            }
        }
        out
    }

    /// The bindings that are or hold a live object.
    pub fn objects(&self) -> impl Iterator<Item = SymbolId> + '_ {
        self.by_symbol
            .iter()
            .filter(|(_, l)| l.holds_object())
            .map(|(s, _)| *s)
    }

    /// Whether a property read (`object.name`) is live.
    pub fn is_live_read(
        &self,
        scoping: &Scoping,
        object: &Expression<'_>,
        name: Option<&str>,
    ) -> bool {
        !self.by_symbol.is_empty()
            && self.of(scoping, object).is_some_and(|l| l.live_read(name))
            && !self.makes_one(scoping, object)
    }

    /// Whether evaluating `e` makes a new live object.
    fn makes_one(&self, scoping: &Scoping, e: &Expression<'_>) -> bool {
        let mut r = Returned::new(self, scoping);
        r.visit_expression(e);
        r.makes
    }

    /// Whether an expression gives a live object, or a value that holds one.
    pub fn gives_object(&self, scoping: &Scoping, e: &Expression<'_>) -> bool {
        !self.by_symbol.is_empty() && self.of(scoping, e).is_some_and(|l| l.holds_object())
    }

    /// Whether destructuring `init` with `pat` reads live properties.
    pub fn pattern_reads(
        &self,
        scoping: &Scoping,
        pat: &BindingPattern<'_>,
        init: &Expression<'_>,
    ) -> bool {
        !self.by_symbol.is_empty()
            && self
                .of(scoping, init)
                .is_some_and(|l| pattern_reads(pat, &l))
    }

    /// Whether a callee is `createResource` itself.
    pub fn makes_resource(&self, scoping: &Scoping, callee: &Expression<'_>) -> bool {
        self.of(scoping, callee)
            .is_some_and(|l| Some(l) == known("@krate/runtime", "createResource"))
    }

    fn of(&self, scoping: &Scoping, e: &Expression<'_>) -> Option<Live> {
        match e.without_parentheses() {
            Expression::Identifier(id) => {
                let sym = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
                self.by_symbol.get(&sym).cloned()
            }
            Expression::StaticMemberExpression(m) => {
                self.of(scoping, &m.object)?.key(m.property.name.as_str())
            }
            Expression::ComputedMemberExpression(m) => {
                let object = self.of(scoping, &m.object)?;
                match m.expression.without_parentheses() {
                    Expression::NumericLiteral(n) => object.index(n.value as usize),
                    Expression::StringLiteral(s) => object.key(s.value.as_str()?),
                    _ => match object {
                        Live::List(item) => Some(*item),
                        Live::Array(items) => items.into_iter().fold(None, Live::or),
                        _ => None,
                    },
                }
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(c) => self.of_call(scoping, c),
                ChainElement::StaticMemberExpression(m) => {
                    self.of(scoping, &m.object)?.key(m.property.name.as_str())
                }
                _ => None,
            },
            Expression::CallExpression(c) => self.of_call(scoping, c),
            Expression::NewExpression(n) => match self.of(scoping, &n.callee)? {
                l if l == package_function() => Some(Live::Maybe),
                _ => None,
            },
            Expression::ArrowFunctionExpression(f) => {
                let mut r = Returned::new(self, scoping);
                walk::walk_arrow_function_body(&mut r, &f.body);
                if let Some(e) = f.body.as_expression() {
                    r.live = self.of(scoping, e);
                }
                r.function()
            }
            Expression::FunctionExpression(f) => self.of_function(scoping, f),
            Expression::ArrayExpression(a) => {
                let mut items = Vec::with_capacity(a.elements.len());
                for el in &a.elements {
                    match el {
                        ArrayExpressionElement::SpreadElement(_) => return None,
                        el => items.push(el.as_expression().and_then(|e| self.of(scoping, e))),
                    }
                }
                items
                    .iter()
                    .any(Option::is_some)
                    .then_some(Live::Array(items))
            }
            Expression::ObjectExpression(o) => {
                let mut entries = BTreeMap::new();
                for p in &o.properties {
                    match p {
                        ObjectPropertyKind::ObjectProperty(p) => {
                            if let Some(name) = p.key.static_name()
                                && let Some(name) = name.as_str()
                                && let Some(live) = self.of(scoping, &p.value)
                            {
                                entries.insert(name.to_owned(), live);
                            }
                        }
                        ObjectPropertyKind::SpreadProperty(s) => {
                            if let Some(Live::Record(more)) = self.of(scoping, &s.argument) {
                                entries.extend(more);
                            }
                        }
                        ObjectPropertyKind::MethodProperty(_) => {}
                    }
                }
                (!entries.is_empty()).then_some(Live::Record(entries))
            }
            Expression::ConditionalExpression(c) => Live::or(
                self.of(scoping, &c.consequent),
                self.of(scoping, &c.alternate),
            ),
            Expression::LogicalExpression(l) => {
                Live::or(self.of(scoping, &l.left), self.of(scoping, &l.right))
            }
            _ => None,
        }
    }

    fn of_call(&self, scoping: &Scoping, c: &CallExpression<'_>) -> Option<Live> {
        let name = match c.callee.without_parentheses() {
            Expression::Identifier(id) => id.name.as_str(),
            Expression::StaticMemberExpression(m) => m.property.name.as_str(),
            _ => "",
        };
        // A hook's result is read through a getter already.
        if is_hook_name(name) {
            return None;
        }
        // `ids.map((id) => createResource(...)[0])`
        if name == "map"
            && let Some(f) = c.arguments.first().and_then(|a| a.as_expression())
            && let Some(Live::Returns { result, .. }) = self.of(scoping, f)
        {
            return Some(Live::List(result));
        }
        if let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() {
            let object = self.of(scoping, &m.object);
            if matches!(name, "filter" | "slice" | "toReversed" | "toSorted")
                && let Some(o @ Live::List(_)) = object
            {
                return Some(o);
            }
            // A method of a package's namespace or of its default export.
            if object == Some(package_function()) {
                return Some(Live::Maybe);
            }
        }
        match self.of(scoping, &c.callee)? {
            Live::Returns { result, .. } => Some(*result),
            Live::Maybe => Some(Live::Maybe),
            _ => None,
        }
    }

    fn of_function(&self, scoping: &Scoping, f: &Function<'_>) -> Option<Live> {
        if f.r#async || f.generator {
            return None;
        }
        let mut r = Returned::new(self, scoping);
        walk::walk_function_body(&mut r, f.body.as_ref()?);
        r.function()
    }
}

fn pattern_reads(pat: &BindingPattern<'_>, live: &Live) -> bool {
    match pat {
        BindingPattern::BindingIdentifier(_) => false,
        BindingPattern::AssignmentPattern(a) => pattern_reads(&a.left, live),
        BindingPattern::ArrayPattern(a) => a.elements.iter().enumerate().any(|(i, el)| {
            el.as_binding_pattern()
                .zip(live.index(i))
                .is_some_and(|(p, l)| pattern_reads(p, &l))
        }),
        BindingPattern::ObjectPattern(o) => o.properties.iter().any(|p| {
            let name = p.key.static_name();
            let name = name.as_ref().and_then(|n| n.as_str());
            live.live_read(name)
                || name
                    .and_then(|n| live.key(n))
                    .is_some_and(|l| pattern_reads(&p.value, &l))
        }),
    }
}

/// What the `return`s of a function give, and whether it makes a live
/// object (nested functions excluded).
struct Returned<'v> {
    values: &'v LiveValues,
    scoping: &'v Scoping,
    live: Option<Live>,
    makes: bool,
}

impl<'v> Returned<'v> {
    fn new(values: &'v LiveValues, scoping: &'v Scoping) -> Self {
        Returned {
            values,
            scoping,
            live: None,
            makes: false,
        }
    }

    fn function(self) -> Option<Live> {
        Some(Live::Returns {
            result: Box::new(self.live?),
            makes: self.makes,
        })
    }
}

impl<'a> Visit<'a> for Returned<'_> {
    fn visit_return_statement(&mut self, r: &ReturnStatement<'a>) {
        if let Some(e) = &r.argument {
            let live = self.values.of(self.scoping, e);
            self.live = Live::or(self.live.take(), live);
            self.visit_expression(e);
        }
    }
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        let callee = self.values.of(self.scoping, &c.callee);
        // `ids.map(make)` calls it too.
        let passed = c
            .arguments
            .iter()
            .filter_map(|a| a.as_expression())
            .filter_map(|e| self.values.of(self.scoping, e));
        self.makes |= callee
            .into_iter()
            .chain(passed)
            .any(|l| matches!(l, Live::Returns { makes: true, .. }));
        walk::walk_call_expression(self, c);
    }
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_class(&mut self, _: &Class<'a>) {}
}

/// One pass over the module's declarations.
struct Pass<'v> {
    values: &'v mut LiveValues,
    scoping: &'v Scoping,
    changed: bool,
}

impl Pass<'_> {
    fn bind(&mut self, pat: &BindingPattern<'_>, live: Live) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                if let Some(sym) = id.symbol_id.get()
                    && self.values.by_symbol.get(&sym) != Some(&live)
                {
                    self.values.by_symbol.insert(sym, live);
                    self.changed = true;
                }
            }
            BindingPattern::AssignmentPattern(a) => self.bind(&a.left, live),
            BindingPattern::ArrayPattern(a) => {
                for (i, el) in a.elements.iter().enumerate() {
                    if let (Some(p), Some(l)) = (el.as_binding_pattern(), live.index(i)) {
                        self.bind(p, l);
                    }
                }
            }
            BindingPattern::ObjectPattern(o) => {
                for p in &o.properties {
                    if let Some(name) = p.key.static_name()
                        && let Some(l) = name.as_str().and_then(|n| live.key(n))
                    {
                        self.bind(&p.value, l);
                    }
                }
            }
        }
    }
}

impl<'a> Visit<'a> for Pass<'_> {
    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        walk::walk_variable_declarator(self, d);
        if let Some(live) = d
            .init
            .as_ref()
            .and_then(|e| self.values.of(self.scoping, e))
        {
            self.bind(&d.id, live);
        }
    }

    fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
        walk::walk_function(self, f, flags);
        if let Some(id) = &f.id
            && let Some(sym) = id.symbol_id.get()
            && let Some(live) = self.values.of_function(self.scoping, f)
            && self.values.by_symbol.get(&sym) != Some(&live)
        {
            self.values.by_symbol.insert(sym, live);
            self.changed = true;
        }
    }

    /// `list.map((item) => ...)`: the callback gets the list's items.
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(m) = c.callee.without_parentheses()
            && matches!(m.property.name.as_str(), "map" | "filter" | "forEach")
            && let Some(item) = match self.values.of(self.scoping, &m.object) {
                Some(Live::List(item)) => Some(*item),
                Some(Live::Array(items)) => items.into_iter().fold(None, Live::or),
                _ => None,
            }
        {
            let params = match c.arguments.first().and_then(|a| a.as_expression()) {
                Some(Expression::ArrowFunctionExpression(f)) => Some(&f.params),
                Some(Expression::FunctionExpression(f)) => Some(&f.params),
                _ => None,
            };
            if let Some(first) = params.and_then(|p| p.items.first()) {
                self.bind(&first.pattern, item);
            }
        }
        walk::walk_call_expression(self, c);
    }
}

/// The live values a module exports, by name (`default` for the default
/// export), and its re-exports, to be followed by the caller.
pub fn live_exports(
    path: &str,
    source: &str,
    imported: &BTreeMap<String, Live>,
) -> BTreeMap<String, Live> {
    let mut out = BTreeMap::new();
    krate_frontend::with_allocator(|alloc| {
        let st =
            oxc_span::SourceType::from_path(path).unwrap_or_else(|_| oxc_span::SourceType::tsx());
        let ret = oxc_parser::Parser::new(alloc, source, st).parse();
        if ret.diagnostics.has_errors() {
            return;
        }
        let semantic = oxc_semantic::SemanticBuilder::new()
            .build(&ret.program)
            .semantic;
        let scoping = semantic.scoping();
        let values = LiveValues::scan(&ret.program, scoping, imported);
        if values.by_symbol.is_empty() {
            return;
        }
        let root = scoping.root_scope_id();
        let of_name = |name: &str| {
            let sym = scoping.get_binding(root, name.into())?;
            values.by_symbol.get(&sym).cloned()
        };
        for stmt in &ret.program.body {
            match stmt {
                Statement::ExportDeclaration(e) => {
                    let names: Vec<String> = match &e.declaration {
                        Declaration::VariableDeclaration(d) => d
                            .declarations
                            .iter()
                            .flat_map(|d| d.id.get_binding_identifiers())
                            .map(|id| id.name.to_string())
                            .collect(),
                        Declaration::FunctionDeclaration(f) => {
                            f.id.iter().map(|id| id.name.to_string()).collect()
                        }
                        _ => Vec::new(),
                    };
                    for name in names {
                        if let Some(live) = of_name(&name) {
                            out.insert(name, live);
                        }
                    }
                }
                Statement::ExportNamedDeclaration(e) => {
                    for s in &e.specifiers {
                        if let Some(live) = of_name(s.local.name().as_str()) {
                            out.insert(s.exported.name().to_string(), live);
                        }
                    }
                }
                Statement::ExportDefaultDeclaration(e) => {
                    let live = match &e.declaration {
                        ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                            values.of_function(scoping, f)
                        }
                        d => d.as_expression().and_then(|e| values.of(scoping, e)),
                    };
                    if let Some(live) = live {
                        out.insert("default".to_owned(), live);
                    }
                }
                _ => {}
            }
        }
    });
    out
}
