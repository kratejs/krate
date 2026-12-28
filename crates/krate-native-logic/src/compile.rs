//! Writes the Rust of a module.
//!
//! Every function becomes a Rust function over `krate_js_rt` values. The
//! module's variables that functions share are slots of the module; other
//! captured variables are copied into the closure, or are cells of the heap
//! when they change. Functions of the module that are never replaced are
//! called directly, over module borders too.

use crate::analyze::{Analysis, Cap, Store, analyze, fields_span, runtime_key, uses_super};
use crate::direct::{FUNS, Names, Port, choose};
use crate::types::{Known, Types, infer};
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Scoping, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::{ScopeFlags, ScopeId};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

mod callbacks;
mod runs;

impl<'a> Compiler<'_, 'a> {
    /// The functions at the top that name `sym` anywhere in them. An empty
    /// name is the module itself, or an export.
    fn named_in(&self, sym: SymbolId, tops: &[(&str, SymbolId, Span)]) -> BTreeSet<String> {
        let used = self.a.syms.get(&sym).map(|s| &s.used_in);
        let up = |mut f: usize| {
            while f < self.a.fns.len() && self.a.fns[f].parent != 0 {
                f = self.a.fns[f].parent;
            }
            let by = tops.iter().find(|t| self.a.at.get(&t.2) == Some(&f));
            by.map_or("", |t| t.0).to_string()
        };
        used.into_iter().flatten().map(|f| up(*f)).collect()
    }

    /// Chooses the ports of the module, and gives what they need to know of
    /// it as Rust: `None` when it has none.
    fn choose_ports(&mut self, program: &Program<'a>, names: &Names) -> String {
        // The functions at the top, and who names them.
        let tops: Vec<(&str, SymbolId, Span)> = program
            .body
            .iter()
            .filter_map(|s| match s {
                Statement::FunctionDeclaration(f) => {
                    let id = f.id.as_ref()?;
                    Some((id.name.as_str(), id.symbol_id(), f.span))
                }
                _ => None,
            })
            .collect();
        let mut callers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (name, sym, _) in &tops {
            callers.insert(name.to_string(), self.named_in(*sym, &tops));
        }
        for s in &program.body {
            let Statement::VariableDeclaration(v) = s else {
                continue;
            };
            for d in &v.declarations {
                let BindingPattern::BindingIdentifier(id) = &d.id else {
                    continue;
                };
                if names.is.contains_key(id.name.as_str()) {
                    let by = self.named_in(id.symbol_id(), &tops);
                    callers.insert(id.name.to_string(), by);
                }
            }
        }
        let text = |name: &str| {
            let top = tops.iter().find(|t| t.0 == name);
            top.map_or("", |t| t.2.source_text(self.source))
        };
        let chosen = choose(names, &callers, text);
        self.without = chosen.without.iter().cloned().collect();
        self.direct = chosen.ports.len();
        if chosen.ports.is_empty() {
            return "None".into();
        }
        let (mut vars, mut fns) = (String::new(), String::new());
        for s in &program.body {
            let f = match s {
                Statement::FunctionDeclaration(f) => f,
                Statement::VariableDeclaration(v) => {
                    for d in &v.declarations {
                        let BindingPattern::BindingIdentifier(id) = &d.id else {
                            continue;
                        };
                        if let Some(what) = names.is.get(id.name.as_str())
                            && let Some(Store::Module(i)) = self.a.stores.get(&id.symbol_id())
                        {
                            let _ = write!(vars, "({what:?}, {i}), ");
                        }
                    }
                    continue;
                }
                _ => continue,
            };
            let Some(id) = &f.id else { continue };
            let fid = self.a.at[&f.span];
            if let Some(p) = chosen.ports.get(id.name.as_str()) {
                self.ports.insert(fid, *p);
            }
            if let Some(what) = names.is.get(id.name.as_str())
                && FUNS.iter().any(|f| f.0 == what)
            {
                let _ = write!(fns, "({what:?}, f{fid}), ");
            }
        }
        format!("Some(&krate_js_rt::direct::DirectInfo {{ vars: &[{vars}], fns: &[{fns}] }})")
    }
}

/// What importing modules need to know.
#[derive(Clone, Debug)]
pub struct Export {
    pub slot: usize,
    /// The Rust function to call instead of the value.
    pub direct: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Exports {
    /// How Rust names the module: `crate::work` or the name of its crate.
    pub path: String,
    pub names: BTreeMap<String, Export>,
}

#[derive(Debug, Default)]
pub struct Output {
    pub code: String,
    pub unsupported: Vec<String>,
    pub functions: usize,
    /// Functions that are direct code, and why others are not.
    pub direct: usize,
    pub without: Vec<String>,
}

impl Output {
    /// Of a script the compiler stopped on.
    pub(crate) fn failed(why: &(dyn std::any::Any + Send)) -> Self {
        let why = why
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| why.downcast_ref::<&str>().copied())
            .unwrap_or_default();
        Output {
            unsupported: vec![format!("the compiler stopped: {why}")],
            ..Output::default()
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Ty {
    Val,
    Num,
    Bool,
    /// A value known to be a string.
    Str,
}

struct Ex {
    s: String,
    t: Ty,
}

fn ex(s: impl Into<String>, t: Ty) -> Ex {
    Ex { s: s.into(), t }
}

impl Ex {
    fn v(self) -> String {
        match self.t {
            Ty::Val | Ty::Str => self.s,
            Ty::Num => format!("V::Num({})", self.s),
            Ty::Bool => format!("V::Bool({})", self.s),
        }
    }
}

enum Ctl {
    Target {
        id: usize,
        labels: Vec<String>,
        continues: bool,
        plain: bool,
    },
    Try {
        id: usize,
        jumps: Vec<(usize, bool)>,
    },
}

/// Where an iterator that may have to be closed is.
enum Iter {
    /// A Rust variable.
    Local(String),
    /// A slot of the coroutine.
    Heap(usize),
    /// Of `for await`: its slot, and one for a result.
    Async(usize, usize),
}

/// The number `krate_js_rt::bigint` has for an operator.
fn operator(op: BinaryOperator) -> Option<u8> {
    use BinaryOperator as B;
    Some(match op {
        B::Subtraction => 0,
        B::Multiplication => 1,
        B::Division => 2,
        B::Remainder => 3,
        B::Exponential => 4,
        B::BitwiseOR => 5,
        B::BitwiseXOR => 6,
        B::BitwiseAnd => 7,
        B::ShiftLeft => 8,
        B::ShiftRight => 9,
        B::ShiftRightZeroFill => 10,
        _ => return None,
    })
}

/// Whether running `e` can change anything a method lookup before it saw.
fn inert(e: &Expression<'_>) -> bool {
    match e {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::Identifier(_)
        | Expression::ThisExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_) => true,
        Expression::TemplateLiteral(t) => t.expressions.is_empty(),
        Expression::ParenthesizedExpression(p) => inert(&p.expression),
        Expression::ArrayExpression(a) => a
            .elements
            .iter()
            .all(|e| e.as_expression().is_some_and(inert)),
        Expression::ObjectExpression(o) => o.properties.iter().all(|p| {
            matches!(p, ObjectPropertyKind::ObjectProperty(p) if p.key.static_name().is_some() && inert(&p.value))
        }),
        _ => false,
    }
}

/// The variables an expression reads itself, not in functions it makes.
#[derive(Default)]
struct Named(Vec<oxc_syntax::reference::ReferenceId>);
impl<'a> Visit<'a> for Named {
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.0.push(id.reference_id());
    }
}

/// The function being written.
struct Fun {
    id: usize,
    co: bool,
    is_async: bool,
    generator: bool,
    /// Slots of the coroutine in use.
    slots: usize,
    sym_slots: HashMap<SymbolId, usize>,
    env: HashMap<Cap, usize>,
    ctl: Vec<Ctl>,
    this: String,
}

pub struct Compiler<'c, 'a> {
    script: bool,
    s: &'c Scoping,
    a: Analysis,
    source: &'a str,
    url: String,
    names: Vec<String>,
    name_ids: HashMap<String, usize>,
    ics: usize,
    shapes: usize,
    /// How many runs there are (`runs.rs`), and their statics.
    runs: (usize, String),
    out: String,
    count: usize,
    f: Fun,
    links: &'c HashMap<String, Exports>,
    unsupported: Vec<String>,
    without: Vec<String>,
    direct: usize,
    class: Vec<(u32, Vec<(String, u32)>)>,
    /// Functions that are static parts of classes, where `super` is the
    /// parent class and not its prototype.
    statics: std::collections::HashSet<usize>,
    /// Functions that have a port in Rust, by number.
    ports: HashMap<usize, Port>,
    types: Types,
    /// The methods that have one function in the module, by name.
    methods: HashMap<String, usize>,
}

/// Whether running `it` can pause the function around it.
struct Pauses(bool);
impl<'a> Visit<'a> for Pauses {
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_await_expression(&mut self, _: &AwaitExpression<'a>) {
        self.0 = true;
    }
    fn visit_yield_expression(&mut self, _: &YieldExpression<'a>) {
        self.0 = true;
    }
    fn visit_for_of_statement(&mut self, s: &ForOfStatement<'a>) {
        self.0 |= s.r#await;
        walk::walk_for_of_statement(self, s);
    }
}
fn pauses(e: &Expression<'_>) -> bool {
    let mut p = Pauses(false);
    p.visit_expression(e);
    p.0
}
fn pauses_in(s: &Statement<'_>) -> bool {
    let mut p = Pauses(false);
    p.visit_statement(s);
    p.0
}

/// Whether evaluating `e` may change a variable or a property.
struct Writes(bool);
impl<'a> Visit<'a> for Writes {
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    fn visit_assignment_expression(&mut self, _: &AssignmentExpression<'a>) {
        self.0 = true;
    }
    fn visit_update_expression(&mut self, _: &UpdateExpression<'a>) {
        self.0 = true;
    }
    fn visit_call_expression(&mut self, _: &CallExpression<'a>) {
        self.0 = true;
    }
    fn visit_new_expression(&mut self, _: &NewExpression<'a>) {
        self.0 = true;
    }
    fn visit_tagged_template_expression(&mut self, _: &TaggedTemplateExpression<'a>) {
        self.0 = true;
    }
    // Others run meanwhile.
    fn visit_await_expression(&mut self, _: &AwaitExpression<'a>) {
        self.0 = true;
    }
    fn visit_yield_expression(&mut self, _: &YieldExpression<'a>) {
        self.0 = true;
    }
    fn visit_unary_expression(&mut self, u: &UnaryExpression<'a>) {
        self.0 |= u.operator == UnaryOperator::Delete;
        walk::walk_unary_expression(self, u);
    }
}
fn writes(e: &Expression<'_>) -> bool {
    let mut w = Writes(false);
    w.visit_expression(e);
    w.0
}

/// The code of a number as it is, else of a value, to bind it to a name.
fn raw(e: Ex) -> (String, Ty) {
    match e.t {
        Ty::Num => (e.s, Ty::Num),
        _ => (e.v(), Ty::Val),
    }
}

/// Whether evaluating it can do nothing but give a value.
fn quiet(e: &Expression<'_>) -> bool {
    matches!(
        e,
        Expression::Identifier(_)
            | Expression::ThisExpression(_)
            | Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
    )
}

fn rust_str(s: &str) -> String {
    format!("{s:?}")
}

fn rust_num(n: f64) -> String {
    if n.is_nan() {
        "f64::NAN".into()
    } else if n.is_infinite() {
        "f64::INFINITY".into()
    } else {
        format!("{n:?}f64")
    }
}

impl<'c, 'a> Compiler<'c, 'a> {
    fn todo(&mut self, what: &str, at: Span) -> Ex {
        self.unsupported.push(format!("{what} at {}", at.start));
        let e = self.q(&format!(
            "cx.type_error::<V>({})",
            rust_str(&format!("not compiled: {what}"))
        ));
        ex(e, Ty::Val)
    }

    fn id(&mut self) -> usize {
        self.count += 1;
        self.count
    }

    /// The name in the table of the module.
    fn name(&mut self, s: &str) -> String {
        format!("A[{}]", self.name_id(s))
    }

    fn name_id(&mut self, s: &str) -> usize {
        let n = self.names.len();
        let i = *self.name_ids.entry(s.to_string()).or_insert(n);
        if i == n {
            self.names.push(s.to_string());
        }
        i
    }

    fn atom(&mut self, s: &str) -> String {
        format!("{}.a()", self.name(s))
    }

    fn js_str(&mut self, s: oxc_str_like::JsText<'_>) -> Ex {
        match s.0 {
            Some(t) => ex(format!("cx.lit(&{})", self.name(t)), Ty::Str),
            None => self.todo("a string with half a surrogate pair", Span::default()),
        }
    }

    fn ic(&mut self) -> String {
        self.ics += 1;
        format!("&I[{}]", self.ics - 1)
    }

    /// `?`, or its form in a `try` block.
    fn q(&self, s: &str) -> String {
        for c in self.f.ctl.iter().rev() {
            if let Ctl::Try { id, .. } = c {
                return format!("t!('t{id}, {s})");
            }
        }
        format!("e!({s})")
    }

    // Variables.

    fn slot(&mut self) -> usize {
        self.f.slots += 1;
        self.f.slots - 1
    }

    fn cap_env(&mut self, c: Cap) -> Option<String> {
        self.f.env.get(&c).map(|i| format!("env[{i}]"))
    }

    fn place(&mut self, sym: SymbolId) -> (Store, String) {
        let store = self.a.stores.get(&sym).copied().unwrap_or(Store::Local);
        if let Store::Module(i) = store {
            return (store, format!("m.vars[{i}]"));
        }
        if let Some(e) = self.cap_env(Cap::Sym(sym)) {
            return (store, e);
        }
        if self.f.co {
            let i = match self.f.sym_slots.get(&sym) {
                Some(i) => *i,
                None => {
                    let i = self.slot();
                    self.f.sym_slots.insert(sym, i);
                    i
                }
            };
            return (store, format!("co.slots[{i}]"));
        }
        (store, format!("v{}", sym.index()))
    }

    /// Whether the variable holds `Empty` until its declaration runs.
    fn early(&self, sym: SymbolId) -> bool {
        self.a.syms.get(&sym).is_some_and(|s| s.early)
    }

    fn read_sym(&mut self, sym: SymbolId) -> String {
        if let Some((from, name)) = self.a.syms.get(&sym).and_then(|s| s.import.clone()) {
            return self.read_import(&from, &name);
        }
        let v = self.peek_sym(sym);
        if self.early(sym) {
            self.q(&format!("cx.ready({v})"))
        } else {
            v
        }
    }

    /// The value without that check.
    fn peek_sym(&mut self, sym: SymbolId) -> String {
        let in_env = self.f.env.contains_key(&Cap::Sym(sym));
        let co = self.f.co;
        match self.place(sym) {
            (Store::Module(i), _) => format!("m.v({i})"),
            (Store::Local, p) if in_env || !co => p,
            (Store::Local, p) => format!("{p}.get()"),
            (Store::Cell, p) if in_env || !co => format!("cell({p}).v.get()"),
            (Store::Cell, p) => format!("cell({p}.get()).v.get()"),
        }
    }

    fn write_sym(&mut self, sym: SymbolId, v: &str) -> String {
        let in_env = self.f.env.contains_key(&Cap::Sym(sym));
        let co = self.f.co;
        match self.place(sym) {
            (Store::Module(i), _) => format!("m.s({i}, {v})"),
            (Store::Local, p) if in_env || !co => format!("{p} = {v}"),
            (Store::Local, p) => format!("{p}.set({v})"),
            (Store::Cell, p) if in_env || !co => format!("cell({p}).v.set({v})"),
            (Store::Cell, p) => format!("cell({p}.get()).v.set({v})"),
        }
    }

    /// Makes the variable, with a value.
    fn declare(&mut self, sym: SymbolId, v: &str) -> String {
        let co = self.f.co;
        match self.place(sym) {
            (Store::Module(_), _) => String::new(),
            (Store::Local, p) if !co => format!("let mut {p}: V<'g> = {v};\n"),
            (Store::Local, p) => format!("{p}.set({v});\n"),
            (Store::Cell, p) if !co => format!("let {p} = cx.var({v});\n"),
            (Store::Cell, p) => format!("{p}.set(cx.var({v}));\n"),
        }
    }

    fn read_import(&mut self, from: &str, name: &str) -> String {
        let Some((path, slot)) = self.link(from, name) else {
            if name == "*"
                && let Some(url) = crate::site::resolve(&self.url, from)
                && let Some(l) = self.links.get(&url)
            {
                return format!("cx.namespace(&{}::MOD)", l.path);
            }
            return self
                .todo(&format!("import {name} from {from}"), Span::default())
                .s;
        };
        format!("cx.module(&{path}::MOD).v({})", slot.slot)
    }

    fn link(&self, from: &str, name: &str) -> Option<(String, Export)> {
        let url = crate::site::resolve(&self.url, from)?;
        let l = self.links.get(&url)?;
        Some((l.path.clone(), l.names.get(name)?.clone()))
    }

    /// What a closure gets of the variables around it.
    fn capture(&mut self, c: Cap) -> String {
        if let Some(e) = self.cap_env(c) {
            return e;
        }
        match c {
            Cap::Sym(s) => {
                let (_, p) = self.place(s);
                if self.f.co { format!("{p}.get()") } else { p }
            }
            Cap::This(_) => self.f.this.clone(),
            Cap::Args(_) => "arguments".into(),
            Cap::Target(_) => "target".into(),
            Cap::Class(n) => format!("class{n}"),
            Cap::Proto(n) => format!("proto{n}"),
            Cap::Private(n) => format!("private{n}"),
            Cap::Key(n) => format!("key{n}"),
        }
    }

    fn this(&mut self) -> String {
        let mut f = self.f.id;
        while f != 0 && self.a.fns[f].arrow {
            f = self.a.fns[f].parent;
        }
        if f == 0 {
            // A top-level arrow inherits the script or module receiver.
            return if self.script { "V::Obj(cx.global())" } else { "V::Undef" }.into();
        }
        let p = self.capture(Cap::This(f));
        if self.a.fns[f].derived {
            // Not set until `super` was called.
            self.q(&format!("cx.ready(cell({p}).v.get())"))
        } else {
            p
        }
    }

    fn receiver(&self) -> usize {
        let mut f = self.f.id;
        while f != 0 && self.a.fns[f].arrow {
            f = self.a.fns[f].parent;
        }
        f
    }

    // Functions.

    fn closure(
        &mut self,
        fid: usize,
        name: &str,
        params: usize,
        kind: &str,
        body: impl FnOnce(&mut Self) -> String,
    ) -> String {
        let caps = self.a.fns[fid].captures.clone();
        let env: Vec<String> = caps.iter().map(|c| self.capture(*c)).collect();
        let n = self.function(fid, name, params, kind, body);
        format!("cx.func(&{n}, &[{}])", env.join(", "))
    }

    /// Writes the function and gives the name of its description.
    fn function(
        &mut self,
        fid: usize,
        name: &str,
        params: usize,
        kind: &str,
        body: impl FnOnce(&mut Self) -> String,
    ) -> String {
        let source = self.a.fns[fid].source.map_or_else(String::new, |span| {
            format!(".with_source({})", rust_str(span.source_text(self.source)))
        });
        if let Some(Port::Whole(port)) = self.ports.get(&fid) {
            let _ = writeln!(
                self.out,
                "fn f{fid}<'g>(cx: Cx<'g>, _: &[V<'g>], this: V<'g>, args: &[V<'g>]) -> R<'g> {{\nkrate_js_rt::direct::{port}(cx, cx.module(&MOD), this, args)\n}}\nstatic F{fid}: FnInfo = FnInfo::new({}, f{fid}, {params}, FnKind::{kind}){source};",
                rust_str(name)
            );
            return format!("F{fid}");
        }
        let d = &self.a.fns[fid];
        let (co, generator, is_async, derived) = (
            d.is_async || d.generator,
            d.generator,
            d.is_async,
            d.derived,
        );
        let (args, target, arrow) = (d.args, d.target, d.arrow);
        let env = d
            .captures
            .iter()
            .enumerate()
            .map(|(i, c)| (*c, i))
            .collect();
        let f = Fun {
            id: fid,
            co,
            is_async,
            generator,
            slots: 0,
            sym_slots: HashMap::new(),
            env,
            ctl: Vec::new(),
            this: if derived {
                "this".into()
            } else if co {
                "co.this".into()
            } else {
                "this".into()
            },
        };
        let outer = std::mem::replace(&mut self.f, f);
        let mut pre = String::new();
        if args && !arrow {
            pre.push_str(if co {
                "let arguments = co.s(0);\n"
            } else {
                "let arguments = krate_js_rt::ops::arguments(cx, args);\n"
            });
            if co {
                self.f.slots = 1;
            }
        }
        if target && !arrow {
            pre.push_str("let target = cx.new_target.replace(V::Undef);\n");
        }
        if derived {
            pre.push_str("let this = cx.var(V::Empty);\n");
        }
        let body = body(self);
        let quiet = if co || body.contains("args") || pre.contains("args") {
            ""
        } else {
            ".quiet()"
        };
        if let Some(Port::First(port)) = self.ports.get(&fid) {
            let _ = writeln!(
                pre,
                "if let Some(r) = krate_js_rt::direct::{port}(cx, cx.module(&MOD), args) {{ return r; }}"
            );
        }
        let end = if derived {
            "cx.ready(cell(this).v.get())"
        } else {
            "Ok(V::Undef)"
        };
        let slots = self.f.slots;
        self.f = outer;
        // Where it comes from, for whoever reads a profile.
        let from = self
            .a
            .at
            .iter()
            .find(|x| *x.1 == fid)
            .map_or("", |x| x.0.source_text(self.source));
        let from: String = from
            .chars()
            .take(100)
            .map(|c| if c.is_ascii_graphic() { c } else { ' ' })
            .collect();
        let mut w = format!("// {from}\n");
        let sig = "cx: Cx<'g>, env: &[V<'g>], this: V<'g>, args: &[V<'g>]";
        // Unused bindings of `m` cost nothing.
        let m = "let m = cx.module(&MOD);\n";
        let m = if body.contains("m.") || body.contains("(m,") {
            m
        } else {
            ""
        };
        if co {
            let start = match (is_async, generator) {
                (true, true) => "start_async_generator",
                (true, false) => "start_async",
                _ => "start_generator",
            };
            let mut call = format!("cx.{start}({slots}, env, this, args, f{fid}_body)");
            if body.contains("co.begin(cx)") {
                call = format!("{{ let made = {call}; cx.begun(made) }}");
            }
            let _ = write!(
                w,
                "fn f{fid}<'g>({sig}) -> R<'g> {{ {call} }}\n\
                 fn f{fid}_body<'g>(cx: Cx<'g>, co: &'g Co<'g>) -> Fut<'g> {{ fut(async move {{\n\
                 let (env, args) = (&co.env, &co.args);\n{}{m}{pre}{body}{end}\n}}) }}\n\
                 fn c{fid}<'g>(cx: Cx<'g>, me: &'g Obj<'g>, this: In<'g>, args: &[V<'g>]) -> Out<'g> {{ \
                 Out::of(f{fid}(cx, me.env(), this.v(), args)) }}\n",
                if args && !arrow {
                    "co.set(0, krate_js_rt::ops::arguments(cx, args));\n"
                } else {
                    ""
                }
            );
        } else {
            // Without captures it is called directly, past the count of calls.
            let guard = if self.a.fns[fid].captures.is_empty() || self.a.by_name.contains(&fid) {
                "cx.check_stack()?;\n"
            } else {
                ""
            };
            let _ = write!(
                w,
                "{}",
                forms(fid, &format!("{guard}{m}{pre}{body}{end}"))
            );
        }
        let kind = if generator && is_async {
            "AsyncGenerator"
        } else if generator {
            "Generator"
        } else if is_async {
            "Async"
        } else {
            kind
        };
        let _ = writeln!(
            w,
            "static F{fid}: FnInfo = FnInfo::fast({}, c{fid}, {params}, FnKind::{kind}){quiet}{source};",
            rust_str(name)
        );
        self.out.push_str(&w);
        format!("F{fid}")
    }

    fn params(&mut self, p: &FormalParameters<'a>, scope: Option<ScopeId>) -> String {
        let mut out = String::new();
        // Everything of the scope that is not a plain parameter.
        let mut plain = Vec::new();
        for (i, q) in p.items.iter().enumerate() {
            if let (BindingPattern::BindingIdentifier(id), None) = (&q.pattern, &q.initializer) {
                if self.early(id.symbol_id()) {
                    continue;
                }
                plain.push(id.symbol_id());
                let d = self.declare(id.symbol_id(), &format!("arg(args, {i})"));
                out.push_str(&d);
            }
        }
        if let Some(s) = scope {
            out.push_str(&self.declare_scope(s, &plain));
        }
        for (i, q) in p.items.iter().enumerate() {
            if matches!(
                (&q.pattern, &q.initializer),
                (BindingPattern::BindingIdentifier(id), None) if !self.early(id.symbol_id())
            ) {
                continue;
            }
            let mut v = format!("arg(args, {i})");
            if let Some(init) = &q.initializer {
                let name = pattern_name(&q.pattern);
                let init = self.named(init, &name).v();
                v = format!("(match {v} {{ V::Undef => {init}, v => v }})");
            }
            let b = self.bind(&q.pattern, &v);
            out.push_str(&b);
        }
        if let Some(r) = &p.rest {
            let b = self.bind(
                &r.rest.argument,
                &format!("rest(cx, args, {})", p.items.len()),
            );
            out.push_str(&b);
        }
        // Parameters of a generator run at the call. Those that can do
        // something need the body to stop after them.
        let can_act = p.items.iter().any(|q| {
            !matches!(
                (&q.pattern, &q.initializer),
                (BindingPattern::BindingIdentifier(_), None)
            )
        }) || p
            .rest
            .as_ref()
            .is_some_and(|r| !matches!(r.rest.argument, BindingPattern::BindingIdentifier(_)));
        if self.f.generator && can_act {
            out.push_str("if let Some(r) = co.begin(cx).await { return r; }\n");
        }
        out
    }

    fn func_body(&mut self, f: &Function<'a>) -> String {
        let mut out = self.params(&f.params, f.scope_id.get());
        if let Some(b) = &f.body {
            let h = self.hoist(&b.statements);
            out.push_str(&h);
            out.push_str(&self.stmts(&b.statements));
        }
        out
    }

    fn arrow_body(&mut self, f: &ArrowFunctionExpression<'a>) -> String {
        let mut out = self.params(&f.params, f.scope_id.get());
        match &f.body {
            ArrowFunctionBody::FunctionBody(b) => {
                let h = self.hoist(&b.statements);
                out.push_str(&h);
                out.push_str(&self.stmts(&b.statements));
            }
            b => {
                if let Some(e) = b.as_expression() {
                    let e = self.expr(e).v();
                    let _ = writeln!(out, "return Ok({e});");
                }
            }
        }
        out
    }

    fn count_params(p: &FormalParameters<'a>) -> usize {
        p.items
            .iter()
            .take_while(|p| p.initializer.is_none())
            .count()
    }

    fn func_expr(&mut self, f: &Function<'a>, name: &str, kind: &str) -> String {
        let fid = self.a.at[&f.span];
        let own =
            f.id.as_ref()
                .filter(|_| f.r#type == FunctionType::FunctionExpression);
        let own = own.filter(|i| {
            self.a
                .syms
                .get(&i.symbol_id())
                .is_some_and(|s| !s.used_in.is_empty())
        });
        let name = f.id.as_ref().map_or(name, |i| i.name.as_str()).to_string();
        let n = Self::count_params(&f.params);
        let Some(own) = own else {
            return self.closure(fid, &name, n, kind, |c| c.func_body(f));
        };
        let sym = own.symbol_id();
        if let Some(Store::Module(i)) = self.a.stores.get(&sym) {
            // Only its own body can name it, so one slot serves all of them.
            let i = *i;
            let e = self.closure(fid, &name, n, kind, |c| c.func_body(f));
            return format!("{{ let f = {e}; m.s({i}, f); f }}");
        }
        let d = self.declare(sym, "V::Empty");
        let e = self.closure(fid, &name, n, kind, |c| c.func_body(f));
        let w = self.write_sym(sym, "f");
        format!("{{ {d}let f = {e}; {w}; f }}")
    }

    /// An expression that a name is given to.
    fn named(&mut self, e: &Expression<'a>, name: &str) -> Ex {
        match e {
            Expression::ArrowFunctionExpression(f) => {
                let fid = self.a.at[&f.span];
                let n = Self::count_params(&f.params);
                ex(
                    self.closure(fid, name, n, "Arrow", |c| c.arrow_body(f)),
                    Ty::Val,
                )
            }
            Expression::FunctionExpression(f) => ex(self.func_expr(f, name, "Function"), Ty::Val),
            Expression::ClassExpression(c) => ex(self.class(c, name), Ty::Val),
            Expression::ParenthesizedExpression(p) => self.named(&p.expression, name),
            _ => self.expr(e),
        }
    }

    // Scopes.

    /// Makes the variables of a block; functions in it may use them before
    /// their declarations run.
    fn declare_scope(&mut self, scope: ScopeId, except: &[SymbolId]) -> String {
        let mut out = String::new();
        let mut ids: Vec<SymbolId> = self.s.get_bindings(scope).values().copied().collect();
        ids.sort_by_key(|i| i.index());
        for id in ids {
            let mine = self
                .a
                .syms
                .get(&id)
                .is_some_and(|s| s.owner == self.f.id && s.import.is_none());
            if mine && !except.contains(&id) {
                let v = if self.early(id) { "V::Empty" } else { "V::Undef" };
                let d = self.declare(id, v);
                out.push_str(&d);
            }
        }
        out
    }

    /// Function declarations, which exist from the start of the block.
    fn hoist(&mut self, body: &[Statement<'a>]) -> String {
        let mut out = String::new();
        for s in body {
            if let Statement::FunctionDeclaration(f) = s
                && let Some(id) = &f.id
            {
                let e = self.func_expr(f, "", "Function");
                let w = self.write_sym(id.symbol_id(), &e);
                let _ = writeln!(out, "{w};");
            }
        }
        out
    }

    fn block(&mut self, body: &[Statement<'a>], scope: Option<ScopeId>) -> String {
        let mut out = String::from("{\n");
        if let Some(s) = scope {
            out.push_str(&self.declare_scope(s, &[]));
        }
        out.push_str(&self.hoist(body));
        out.push_str(&self.stmts(body));
        out.push_str("}\n");
        out
    }

    // Leaving blocks.

    fn leave(&mut self, target: usize, continues: bool) -> String {
        for c in self.f.ctl.iter_mut().rev() {
            match c {
                Ctl::Target { id, .. } if *id == target => {
                    return format!("break '{}{target};\n", if continues { "c" } else { "l" });
                }
                Ctl::Try { id, jumps } => {
                    if !jumps.contains(&(target, continues)) {
                        jumps.push((target, continues));
                    }
                    return format!(
                        "break 't{id} Flow::Jump({});\n",
                        target * 2 + continues as usize
                    );
                }
                _ => {}
            }
        }
        String::new()
    }

    fn jump(&mut self, label: Option<&str>, continues: bool) -> String {
        let target = self.f.ctl.iter().rev().find_map(|c| match c {
            Ctl::Target {
                id,
                labels,
                continues: loops,
                plain,
            } => {
                let fits = match label {
                    Some(l) => labels.iter().any(|x| x == l),
                    None => *plain && (!continues || *loops),
                };
                fits.then_some(*id)
            }
            Ctl::Try { .. } => None,
        });
        match target {
            Some(t) => self.leave(t, continues),
            None => String::new(),
        }
    }

    fn give_back(&mut self, v: &str) -> String {
        for c in self.f.ctl.iter().rev() {
            if let Ctl::Try { id, .. } = c {
                return format!("break 't{id} Flow::Return({v});\n");
            }
        }
        if self.a.fns[self.f.id].derived {
            return format!(
                "return Ok(match {v} {{ v @ V::Obj(_) => v, V::Undef => cx.ready(cell(this).v.get())?, _ => return cx.type_error(\"Derived constructors may only return an object or undefined\") }});\n"
            );
        }
        format!("return Ok({v});\n")
    }

    /// Goes on after a block that caught, as `flow` says.
    fn follow(&mut self, jumps: &[(usize, bool)], throw: &str) -> String {
        let mut out = format!("match flow {{\nFlow::Next => {{}}\nFlow::Throw => {{ {throw} }}\n");
        let r = self.give_back("v");
        let _ = writeln!(out, "Flow::Return(v) => {{ {r} }}");
        for (t, c) in jumps {
            let l = self.leave(*t, *c);
            let _ = writeln!(out, "Flow::Jump({}) => {{ {l} }}", t * 2 + *c as usize);
        }
        out.push_str("Flow::Jump(_) => {}\n}\n");
        out
    }

    fn rethrow(&mut self) -> String {
        format!("{};", self.q("Err::<V<'g>, Thrown>(Thrown)"))
    }

    /// Runs statements so that exceptions and jumps end in `flow`.
    fn guarded(&mut self, body: impl FnOnce(&mut Self) -> String) -> (String, Vec<(usize, bool)>) {
        let id = self.id();
        self.f.ctl.push(Ctl::Try {
            id,
            jumps: Vec::new(),
        });
        let b = body(self);
        let jumps = match self.f.ctl.pop() {
            Some(Ctl::Try { jumps, .. }) => jumps,
            _ => Vec::new(),
        };
        (format!("'t{id}: {{\n{b}\nFlow::Next }}"), jumps)
    }

    fn try_stmt(&mut self, t: &TryStatement<'a>) -> String {
        let (block, mut jumps) = self.guarded(|c| c.block(&t.block.body, t.block.scope_id.get()));
        let mut out = format!("{{ let mut flow: Flow<'g> = {block};\n");
        let caught = |c: &mut Self| -> String {
            let Some(h) = &t.handler else {
                return String::new();
            };
            let mut s = String::from("{ let e = cx.caught();\n");
            if let Some(scope) = h.scope_id.get() {
                s.push_str(&c.declare_scope(scope, &[]));
            }
            if let Some(p) = &h.param {
                s.push_str(&c.bind(&p.pattern, "e"));
            }
            s.push_str(&c.block(&h.body.body, h.body.scope_id.get()));
            s.push_str("}\n");
            s
        };
        let Some(end) = &t.finalizer else {
            let c = caught(self);
            out.push_str(&self.follow(&jumps, &c));
            out.push_str("}\n");
            return out;
        };
        if t.handler.is_some() {
            let (c, more) = self.guarded(caught);
            for j in more {
                if !jumps.contains(&j) {
                    jumps.push(j);
                }
            }
            let _ = writeln!(out, "if let Flow::Throw = flow {{ flow = {c}; }}");
        }
        // The exception or result waits while the last block runs.
        let keep = "match flow { Flow::Throw => cx.caught(), Flow::Return(v) => v, _ => V::Undef }";
        let co = self.f.co.then(|| self.slot());
        let (save, load) = match co {
            Some(i) => (format!("co.set({i}, {keep});"), format!("co.s({i})")),
            None => (format!("let kept = {keep};"), "kept".to_string()),
        };
        let kind = "let how = match flow { Flow::Throw => 1u32, Flow::Return(_) => 2, Flow::Jump(j) => 3 + j, Flow::Next => 0 };";
        let b = self.block(&end.body, end.scope_id.get());
        let _ = writeln!(
            out,
            "{save} {kind}\n{b}\nlet flow = match how {{ 0 => Flow::Next, 1 => {{ cx.exc.set({load}); Flow::Throw }}, 2 => Flow::Return({load}), j => Flow::Jump(j - 3) }};"
        );
        let r = self.rethrow();
        out.push_str(&self.follow(&jumps, &r));
        out.push_str("}\n");
        out
    }

    fn target(&mut self, labels: Vec<String>, continues: bool, plain: bool) -> usize {
        let id = self.id();
        self.f.ctl.push(Ctl::Target {
            id,
            labels,
            continues,
            plain,
        });
        id
    }

    // Statements.

    fn stmt(&mut self, s: &Statement<'a>) -> String {
        self.labeled(s, Vec::new())
    }

    /// The mark before the Rust of what starts at `at` in the script, for
    /// the build that has to say which JavaScript cargo stopped at.
    fn mark(at: u32) -> String {
        format!("\n/*@{at}*/ ")
    }

    fn labeled(&mut self, s: &Statement<'a>, labels: Vec<String>) -> String {
        Self::mark(s.span().start) + &self.statement(s, labels)
    }

    fn statement(&mut self, s: &Statement<'a>, labels: Vec<String>) -> String {
        match s {
            Statement::ExpressionStatement(e) => {
                let e = self.effect(&e.expression);
                format!("{e};\n")
            }
            Statement::VariableDeclaration(d) => self.var_decl(d),
            Statement::FunctionDeclaration(_)
            | Statement::EmptyStatement(_)
            | Statement::DebuggerStatement(_) => String::new(),
            Statement::ReturnStatement(r) => {
                let v = match &r.argument {
                    Some(e) => self.expr(e).v(),
                    None => "V::Undef".into(),
                };
                self.give_back(&v)
            }
            Statement::IfStatement(i) => {
                let c = self.cond(&i.test);
                let a = self.stmt(&i.consequent);
                let mut out = format!("if {c} {{\n{a}}}");
                if let Some(e) = &i.alternate {
                    let e = self.stmt(e);
                    let _ = write!(out, " else {{\n{e}}}");
                }
                out.push('\n');
                out
            }
            Statement::BlockStatement(b) => {
                if labels.is_empty() {
                    return self.block(&b.body, b.scope_id.get());
                }
                let id = self.target(labels, false, false);
                let b = self.block(&b.body, b.scope_id.get());
                self.f.ctl.pop();
                format!("'l{id}: {{ {b} }}\n")
            }
            Statement::ThrowStatement(t) => {
                let e = self.expr(&t.argument).v();
                let before = &self.source[..t.span.start as usize];
                let line = before.matches('\n').count() + 1;
                let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
                let script = format!("/{}", self.url);
                let q = self.q(&format!(
                    "cx.throw_at::<V<'g>>({e}, {script:?}, {line}, {column})"
                ));
                format!("{q};\n")
            }
            Statement::TryStatement(t) => self.try_stmt(t),
            Statement::BreakStatement(b) => {
                self.jump(b.label.as_ref().map(|l| l.name.as_str()), false)
            }
            Statement::ContinueStatement(b) => {
                self.jump(b.label.as_ref().map(|l| l.name.as_str()), true)
            }
            Statement::LabeledStatement(l) => {
                let mut labels = labels;
                labels.push(l.label.name.to_string());
                // Loops, switches and blocks take the label themselves; any
                // other statement gets a block that `break` can leave.
                if matches!(
                    l.body,
                    Statement::BlockStatement(_)
                        | Statement::LabeledStatement(_)
                        | Statement::ForStatement(_)
                        | Statement::ForInStatement(_)
                        | Statement::ForOfStatement(_)
                        | Statement::WhileStatement(_)
                        | Statement::DoWhileStatement(_)
                        | Statement::SwitchStatement(_)
                ) {
                    return self.labeled(&l.body, labels);
                }
                let id = self.target(labels, false, false);
                let body = self.stmt(&l.body);
                self.f.ctl.pop();
                format!("'l{id}: {{ {body} }}\n")
            }
            Statement::WhileStatement(w) => {
                let id = self.target(labels, true, true);
                let c = self.cond(&w.test);
                let b = self.stmt(&w.body);
                self.f.ctl.pop();
                format!("'l{id}: loop {{ if !({c}) {{ break; }}\n'c{id}: {{\n{b}}}\n}}\n")
            }
            Statement::DoWhileStatement(w) => {
                let id = self.target(labels, true, true);
                let b = self.stmt(&w.body);
                let c = self.cond(&w.test);
                self.f.ctl.pop();
                format!("'l{id}: loop {{\n'c{id}: {{\n{b}}}\nif !({c}) {{ break; }}\n}}\n")
            }
            Statement::ForStatement(f) => self.for_stmt(f, labels),
            Statement::ForOfStatement(f) => self.for_each(
                &f.left,
                &f.right,
                &f.body,
                f.scope_id.get(),
                labels,
                if f.r#await { 2 } else { 1 },
            ),
            Statement::ForInStatement(f) => {
                self.for_each(&f.left, &f.right, &f.body, f.scope_id.get(), labels, 0)
            }
            Statement::SwitchStatement(s) => self.switch(s, labels),
            Statement::ClassDeclaration(c) => {
                let e = self.class(c, "");
                match &c.id {
                    Some(id) => {
                        let w = self.write_sym(id.symbol_id(), &e);
                        format!("{w};\n")
                    }
                    None => format!("{e};\n"),
                }
            }
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::VariableDeclaration(d) => self.var_decl(d),
                Declaration::ClassDeclaration(c) => {
                    let e = self.class(c, "");
                    match &c.id {
                        Some(id) => {
                            let w = self.write_sym(id.symbol_id(), &e);
                            format!("{w};\n")
                        }
                        None => String::new(),
                    }
                }
                _ => String::new(),
            },
            Statement::ExportDefaultDeclaration(d) => {
                let slot = self.a.vars - 1;
                let v = match &d.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        self.func_expr(f, "default", "Function")
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => self.class(c, "default"),
                    e => match e.as_expression() {
                        Some(e) => self.named(e, "default").v(),
                        None => "V::Undef".into(),
                    },
                };
                format!("m.s({slot}, {v});\n")
            }
            Statement::WithStatement(w) => {
                let e = self.todo("with", w.span);
                format!("{};\n", e.s)
            }
            _ => String::new(),
        }
    }

    fn var_decl(&mut self, d: &VariableDeclaration<'a>) -> String {
        let mut out = String::new();
        for d in &d.declarations {
            match (&d.id, &d.init) {
                (BindingPattern::BindingIdentifier(id), Some(e)) => {
                    let sym = id.symbol_id();
                    let v = self.named(e, id.name.as_str()).v();
                    let w = self.write_sym(sym, &v);
                    let _ = writeln!(out, "{w};");
                }
                // Each round of a loop starts with nothing in it.
                (BindingPattern::BindingIdentifier(id), None) => {
                    if self.f.co || self.early(id.symbol_id()) {
                        let w = self.write_sym(id.symbol_id(), "V::Undef");
                        let _ = writeln!(out, "{w};");
                    }
                }
                (p, Some(e)) => {
                    let v = self.expr(e).v();
                    let b = self.bind(p, &v);
                    out.push_str(&b);
                }
                _ => {}
            }
        }
        out
    }

    fn for_stmt(&mut self, f: &ForStatement<'a>, labels: Vec<String>) -> String {
        let mut out = String::from("{\n");
        let mut fresh = Vec::new();
        if let Some(s) = f.scope_id.get() {
            out.push_str(&self.declare_scope(s, &[]));
            // Closures of each round have their own variables.
            for id in self.s.get_bindings(s).values() {
                if self.a.stores.get(id) == Some(&Store::Cell) {
                    fresh.push(*id);
                }
            }
        }
        match &f.init {
            Some(ForStatementInit::VariableDeclaration(d)) => out.push_str(&self.var_decl(d)),
            Some(i) => {
                if let Some(e) = i.as_expression() {
                    let e = self.effect(e);
                    let _ = writeln!(out, "{e};");
                }
            }
            None => {}
        }
        let mut renew = String::new();
        for id in fresh {
            let v = self.peek_sym(id);
            let (_, p) = self.place(id);
            let _ = if self.f.co {
                writeln!(renew, "{p}.set(cx.var({v}));")
            } else {
                writeln!(renew, "{p} = cx.var({v});")
            };
            if !self.f.co {
                out = out.replace(&format!("let {p} = "), &format!("let mut {p} = "));
            }
        }
        let id = self.target(labels, true, true);
        let test = match &f.test {
            Some(t) => {
                let c = self.cond(t);
                format!("if !({c}) {{ break; }}\n")
            }
            None => String::new(),
        };
        let b = self.stmt(&f.body);
        let update = match &f.update {
            Some(u) => self.effect(u) + ";\n",
            None => String::new(),
        };
        self.f.ctl.pop();
        let _ = writeln!(
            out,
            "'l{id}: loop {{\n{test}'c{id}: {{\n{b}}}\n{renew}{update}}}\n}}"
        );
        out
    }

    fn for_each(
        &mut self,
        left: &ForStatementLeft<'a>,
        right: &Expression<'a>,
        body: &Statement<'a>,
        scope: Option<ScopeId>,
        labels: Vec<String>,
        how: u8,
    ) -> String {
        let v = self.expr(right).v();
        let in_heap = self.f.co && (how == 2 || pauses_in(body));
        let list = match how {
            0 => format!("IterState::List({}, 0)", self.q(&format!("cx.for_in({v})"))),
            1 => self.q(&format!("cx.iter({v})")),
            _ => String::new(),
        };
        // `for (const [k, v] of map)`
        let pair = match left {
            ForStatementLeft::VariableDeclaration(d) if how == 1 && !in_heap => match d.declarations.first() {
                Some(VariableDeclarator { id: BindingPattern::ArrayPattern(a), .. }) => {
                    self.unseen(a).filter(|n| n.len() == 2)
                }
                _ => None,
            },
            _ => None,
        };
        let mut out = String::from("{\n");
        let iter;
        let next = if how == 2 {
            let k = self.slot();
            iter = Some(Iter::Async(k, self.slot()));
            let i = self.q(&format!("cx.async_iter({v})"));
            let _ = writeln!(out, "let it = {i}; co.set({k}, it);");
            let call = self.q(&format!("cx.call_named(co.s({k}), \"next\", &[])"));
            let r = self.q(&format!("co.wait(cx, {call}).await"));
            let done = self.q("cx.get_atom(r, cx.names.done)");
            let value = self.q("cx.get_atom(r, cx.names.value)");
            // The values of a sync iterable are waited for too.
            let w = self.q(&format!("co.wait(cx, x).await.inspect_err(|_| cx.close_thrown_object(co.s({k})))"));
            format!(
                "let x = {{ let r = {r}; if {done}.truthy() {{ break; }} {value} }};\nlet x = if cx.is_steps(co.s({k})) {{ {w} }} else {{ x }};\n"
            )
        } else if in_heap {
            let k = self.slot();
            iter = (how == 1).then_some(Iter::Heap(k));
            let _ = writeln!(out, "let it = {list}; co.set({k}, cx.iter_object(it));");
            let s = self.q(&format!("cx.step_object(co.s({k}))"));
            format!("let Some(x) = {s} else {{ break; }};\n")
        } else {
            iter = (how == 1).then(|| Iter::Local("it".into()));
            let _ = writeln!(out, "let mut it = {list};");
            let s = self.q(if pair.is_some() { "cx.step_pair(&mut it)" } else { "cx.step(&mut it)" });
            format!("let Some(x) = {s} else {{ break; }};\n")
        };
        let id = self.target(labels, true, true);
        let one = |c: &mut Self| {
            let mut inner = String::new();
            if let Some(s) = scope {
                inner.push_str(&c.declare_scope(s, &[]));
            }
            match left {
                ForStatementLeft::VariableDeclaration(_) if pair.is_some() => {
                    for (i, sym) in pair.iter().flatten().enumerate() {
                        if let Some(sym) = sym {
                            let write = c.write_sym(*sym, &format!("x[{i}]"));
                            let _ = writeln!(inner, "{write};");
                        }
                    }
                }
                ForStatementLeft::VariableDeclaration(d) => {
                    if let Some(d) = d.declarations.first() {
                        inner.push_str(&c.bind(&d.id, "x"));
                    }
                }
                l => {
                    if let Some(t) = l.as_assignment_target() {
                        let a = c.assign(t, "x");
                        let _ = writeln!(inner, "{a};");
                    }
                }
            }
            inner.push_str(&c.stmt(body));
            inner
        };
        // Leaving the loop early tells the iterator.
        let inner = match iter {
            Some(i) => self.closing(i, Some(id), one),
            None => one(self),
        };
        self.f.ctl.pop();
        let _ = writeln!(out, "'l{id}: loop {{\n{next}'c{id}: {{\n{inner}}}\n}}\n}}");
        out
    }

    /// The number of the case that `d` selects.
    fn pick(&mut self, s: &SwitchStatement<'a>, default: usize) -> String {
        let tests = || {
            let all = s.cases.iter().enumerate();
            all.filter_map(|(i, c)| Some((i, c.test.as_ref()?)))
        };
        // Texts by their length first, so that few are compared.
        let texts: Option<Vec<(usize, &str)>> = tests()
            .map(|(i, t)| match t {
                Expression::StringLiteral(t) => {
                    t.value.as_str().filter(|t| t.is_ascii()).map(|t| (i, t))
                }
                _ => None,
            })
            .collect();
        if let Some(texts) = texts.filter(|t| !t.is_empty()) {
            let mut by_length: BTreeMap<usize, Vec<(usize, &str)>> = BTreeMap::new();
            for (i, t) in texts {
                let same = by_length.entry(t.len()).or_default();
                // The first of two equal cases counts.
                if same.iter().all(|x| x.1 != t) {
                    same.push((i, t));
                }
            }
            let mut out = String::from("{ let s = cases(d); match s.len() { ");
            for (n, same) in by_length {
                let _ = write!(out, "{n} => match s {{ ");
                for (i, t) in same {
                    let _ = write!(out, "{} => {i}, ", rust_str(t));
                }
                let _ = write!(out, "_ => {default} }}, ");
            }
            let _ = write!(out, "_ => {default} }} }}");
            return out;
        }
        let numbers: Option<Vec<(usize, i32)>> = tests()
            .map(|(i, t)| match t {
                Expression::NumericLiteral(n) => Some((i, n.value)),
                Expression::UnaryExpression(u) if u.operator == UnaryOperator::UnaryNegation => {
                    match &u.argument {
                        Expression::NumericLiteral(n) => Some((i, -n.value)),
                        _ => None,
                    }
                }
                _ => None,
            })
            .map(|t| t.filter(|t| f64::from(t.1 as i32) == t.1 && t.1 as i32 != i32::MIN))
            .map(|t| t.map(|t| (t.0, t.1 as i32)))
            .collect();
        if let Some(numbers) = numbers.filter(|n| !n.is_empty()) {
            let mut out = String::from("match whole(d) { ");
            let mut seen = BTreeSet::new();
            for (i, n) in numbers {
                if seen.insert(n) {
                    let _ = write!(out, "{n} => {i}, ");
                }
            }
            let _ = write!(out, "_ => {default} }}");
            return out;
        }
        let mut out = String::new();
        for (i, t) in tests() {
            let t = self.expr(t);
            let same = match t.t {
                Ty::Num => format!("is_num(d, {})", t.s),
                _ if literal(&t.s) => self.is_text("d", &t.s),
                _ => format!("d.strict_eq({})", t.v()),
            };
            let _ = write!(out, "if {same} {{ {i} }} else ");
        }
        format!("{out}{{ {default} }}")
    }

    fn switch(&mut self, s: &SwitchStatement<'a>, labels: Vec<String>) -> String {
        let d = self.expr(&s.discriminant).v();
        let mut out = format!("{{ let d = {d};\n");
        if let Some(scope) = s.scope_id.get() {
            out.push_str(&self.declare_scope(scope, &[]));
        }
        let default = s
            .cases
            .iter()
            .position(|c| c.test.is_none())
            .unwrap_or(s.cases.len());
        let pick = self.pick(s, default);
        let _ = writeln!(out, "let at: usize = {pick};");
        let id = self.target(labels, false, true);
        let _ = writeln!(out, "'l{id}: {{");
        for c in &s.cases {
            out.push_str(&self.hoist(&c.consequent));
        }
        let full = |c: &&SwitchCase<'a>| !c.consequent.is_empty();
        let last = s.cases.iter().rposition(|c| full(&c));
        // When no case runs into the next one, each is reached at once.
        let apart = s.cases.iter().enumerate().all(|(i, c)| {
            c.consequent.is_empty() || Some(i) == last || c.consequent.last().is_some_and(leaves)
        });
        if apart {
            out.push_str("match at {\n");
        }
        let mut from = 0;
        for (i, c) in s.cases.iter().enumerate() {
            if c.consequent.is_empty() {
                continue;
            }
            let _ = if apart {
                writeln!(out, "{from}..={i} => {{")
            } else {
                writeln!(out, "if at <= {i} {{")
            };
            from = i + 1;
            out.push_str(&self.stmts(&c.consequent));
            out.push_str("}\n");
        }
        self.f.ctl.pop();
        out.push_str(if apart { "_ => {}\n}\n}\n}\n" } else { "}\n}\n" });
        out
    }

    // Patterns.

    fn bind(&mut self, p: &BindingPattern<'a>, v: &str) -> String {
        match p {
            BindingPattern::BindingIdentifier(id) => {
                let w = self.write_sym(id.symbol_id(), v);
                format!("{w};\n")
            }
            BindingPattern::AssignmentPattern(a) => {
                let name = pattern_name(&a.left);
                let d = self.named(&a.right, &name).v();
                self.bind(
                    &a.left,
                    &format!("(match {v} {{ V::Undef => {d}, v => v }})"),
                )
            }
            BindingPattern::ObjectPattern(o) => {
                let (mut out, d) = self.open(v);
                let check = self.q(&format!("cx.base({d}, || String::new())"));
                if o.properties.is_empty() {
                    let _ = writeln!(out, "{check};");
                }
                let names: Vec<_> = o.properties.iter().map(|p| p.key.static_name()).collect();
                let names: Vec<_> = names.iter().map(|n| n.as_ref()?.as_str()).collect();
                let quiet = o.properties.iter().all(|p| self.is_plain_binding(&p.value));
                let read = self.read_run(&d, &names, quiet, &mut out);
                let mut seen = Vec::new();
                for (i, p) in o.properties.iter().enumerate() {
                    let (get, key) = match (&read, names[i]) {
                        (Some(vars), Some(n)) => (vars[i].clone(), self.atom(n)),
                        _ => self.pattern_get(&d, &p.key, o.rest.is_some()),
                    };
                    seen.push(key);
                    let b = self.bind(&p.value, &get);
                    out.push_str(&b);
                }
                if let Some(r) = &o.rest {
                    let e = self.object_rest(&d, &seen);
                    let b = self.bind(&r.argument, &e);
                    out.push_str(&b);
                }
                out
            }
            BindingPattern::ArrayPattern(a) => {
                if let Some(names) = self.unseen(a).filter(|n| n.len() <= 6) {
                    let (n, count) = (self.id(), names.len());
                    let all = self.q(&format!("cx.pull::<{count}>({v})"));
                    let mut out = format!("let all{n} = {all};\n");
                    for (i, sym) in names.iter().enumerate() {
                        if let Some(sym) = sym {
                            // A nested pattern runs inside an iterator-close
                            // block. Assign the enclosing scope's binding.
                            let write = self.write_sym(*sym, &format!("all{n}[{i}]"));
                            let _ = writeln!(out, "{write};");
                        }
                    }
                    return out;
                }
                let (mut out, it) = self.open_iter(v);
                let take = |c: &mut Self| {
                    let mut out = String::new();
                    for e in &a.elements {
                        let next = c.next_of(&it);
                        match e.as_binding_pattern() {
                            None => {
                                let _ = writeln!(out, "{next};");
                            }
                            Some(p) => {
                                let b = c.bind(p, &next);
                                out.push_str(&b);
                            }
                        }
                    }
                    if let Some(r) = &a.rest {
                        let rest = c.rest_of(&it);
                        let b = c.bind(&r.argument, &rest);
                        out.push_str(&b);
                    }
                    out
                };
                // Plain names cannot fail between the steps.
                let plain = a.rest.is_none()
                    && a.elements.iter().all(|e| {
                        e.as_binding_pattern()
                            .is_none_or(|p| matches!(p, BindingPattern::BindingIdentifier(_)))
                    });
                let body = if plain {
                    take(self)
                } else {
                    let i = self.pattern_iter(&it);
                    self.closing(i, None, take)
                };
                out.push_str(&body);
                if a.rest.is_none() {
                    let c = self.close_of(&it);
                    let _ = writeln!(out, "{c};");
                }
                out
            }
        }
    }

    /// The names of a list pattern that has only names and gaps, when nothing
    /// that runs while it takes its values can see one of them.
    fn unseen(&self, a: &ArrayPattern<'a>) -> Option<Vec<Option<SymbolId>>> {
        if a.rest.is_some() {
            return None;
        }
        let name = |p: &BindingPattern<'a>| match p {
            BindingPattern::BindingIdentifier(id) => {
                let sym = id.symbol_id();
                let local = matches!(self.a.stores.get(&sym), Some(Store::Local));
                (local && !self.a.syms.get(&sym).is_some_and(|s| s.early)).then_some(sym)
            }
            _ => None,
        };
        let elements = a.elements.iter();
        elements.map(|e| e.as_binding_pattern().map_or(Some(None), |p| name(p).map(Some))).collect()
    }

    /// Holds a value while a pattern takes it apart.
    fn open(&mut self, v: &str) -> (String, String) {
        if self.f.co {
            let k = self.slot();
            return (
                format!("{{ let v = {v}; co.set({k}, v); }}\n"),
                format!("co.s({k})"),
            );
        }
        let n = self.id();
        (format!("let d{n} = {v};\n"), format!("d{n}"))
    }

    fn open_iter(&mut self, v: &str) -> (String, String) {
        let i = self.q(&format!("cx.iter({v})"));
        if self.f.co {
            let k = self.slot();
            return (
                format!("{{ let it = {i}; co.set({k}, cx.iter_object(it)); }}\n"),
                format!("co.s({k})"),
            );
        }
        let n = self.id();
        (format!("let mut it{n} = {i};\n"), format!("it{n}"))
    }

    fn next_of(&mut self, it: &str) -> String {
        let s = if self.f.co {
            format!("cx.step_object({it})")
        } else {
            format!("cx.step(&mut {it})")
        };
        format!("{}.unwrap_or_default()", self.q(&s))
    }

    fn rest_of(&mut self, it: &str) -> String {
        let s = if self.f.co {
            format!("cx.step_object({it})")
        } else {
            format!("cx.step(&mut {it})")
        };
        let s = self.q(&s);
        format!(
            "{{ let mut a = Vec::new(); while let Some(x) = {s} {{ a.push(x); }} cx.array(a) }}"
        )
    }

    fn pattern_iter(&mut self, it: &str) -> Iter {
        match it.strip_prefix("co.s(").and_then(|k| k.strip_suffix(')')) {
            Some(k) => Iter::Heap(k.parse().unwrap_or_default()),
            None => Iter::Local(it.to_string()),
        }
    }

    fn close_of(&mut self, it: &str) -> String {
        let s = if self.f.co {
            format!("cx.close_object({it})")
        } else {
            format!("cx.close(&{it})")
        };
        self.q(&s)
    }

    /// Runs `body`, which steps through `it`, and closes the iterator when the
    /// body is left in any way but its end or the next round of loop `own`.
    fn closing(
        &mut self,
        it: Iter,
        own: Option<usize>,
        body: impl FnOnce(&mut Self) -> String,
    ) -> String {
        let (body, jumps) = self.guarded(body);
        let thrown = match &it {
            Iter::Local(n) => format!("cx.close_thrown(&{n});"),
            Iter::Heap(k) => format!("cx.close_thrown_object(co.s({k}));"),
            Iter::Async(k, _) => {
                let e = self.slot();
                format!(
                    "let e = cx.caught(); co.set({e}, e);\nif let Ok(Some(r)) = cx.iter_return(co.s({k})) {{ let _ = co.wait(cx, r).await; }}\ncx.caught(); cx.exc.set(co.s({e}));"
                )
            }
        };
        let close = match &it {
            Iter::Local(n) => format!("{};", self.q(&format!("cx.close(&{n})"))),
            Iter::Heap(k) => format!("{};", self.q(&format!("cx.close_object(co.s({k}))"))),
            Iter::Async(k, _) => {
                let r = self.q(&format!("cx.iter_return(co.s({k}))"));
                let w = self.q("co.wait(cx, r).await");
                let close = self.q(&format!("cx.close_object(co.s({k}))"));
                let wait = self.q("co.wait(cx, V::Undef).await");
                format!("if cx.is_steps(co.s({k})) {{ {close}; {wait}; }} else if let Some(r) = {r} {{ {w}; }}")
            }
        };
        let rethrow = self.rethrow();
        let mut out = format!(
            "{{ let flow: Flow<'g> = {body};\nmatch flow {{\nFlow::Next => {{}}\nFlow::Throw => {{ {thrown} {rethrow} }}\n"
        );
        // The result waits in a slot while the iterator is awaited.
        let (keep, v) = match it {
            Iter::Async(_, k) => (format!("co.set({k}, v); "), format!("co.s({k})")),
            _ => (String::new(), "v".to_string()),
        };
        let back = self.give_back(&v);
        let _ = writeln!(out, "Flow::Return(v) => {{ {keep}{close} {back} }}");
        for (t, c) in jumps {
            let stays = c && own == Some(t);
            let close = if stays { "" } else { &close };
            let leave = self.leave(t, c);
            let _ = writeln!(out, "Flow::Jump({}) => {{ {close} {leave} }}", t * 2 + c as usize);
        }
        out.push_str("Flow::Jump(_) => {}\n}\n}\n");
        out
    }

    fn pattern_get(&mut self, d: &str, key: &PropertyKey<'a>, keep: bool) -> (String, String) {
        if let Some(n) = key.static_name()
            && let Some(n) = n.as_str()
        {
            let a = self.atom(n);
            let ic = self.ic();
            return (self.q(&format!("cx.get({d}, {a}, {ic})")), a);
        }
        let Some(e) = key.as_expression() else {
            return (
                self.todo("a private name in a pattern", key.span()).s,
                "krate_js_rt::Atom(0)".into(),
            );
        };
        let k = self.expr(e).v();
        let _ = keep;
        (
            self.q(&format!("cx.index({d}, {k})")),
            "krate_js_rt::Atom(0)".into(),
        )
    }

    fn object_rest(&mut self, d: &str, seen: &[String]) -> String {
        self.q(&format!("cx.copied({d}, &[{}], 0)", seen.join(", ")))
    }

    fn assign(&mut self, t: &AssignmentTarget<'a>, v: &str) -> String {
        if let Some((pre, _, set)) = self.super_target(t) {
            return format!("{{ {pre}let v = {v}; {set}; }}");
        }
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => self.assign_id(id, v),
            AssignmentTarget::StaticMemberExpression(m) => {
                let o = self.expr(&m.object).v();
                let (a, ic) = (self.atom(m.property.name.as_str()), self.ic());
                self.q(&format!("cx.set({o}, {a}, {v}, {ic})"))
            }
            AssignmentTarget::ComputedMemberExpression(m) => {
                let o = self.expr(&m.object).v();
                let k = self.expr(&m.expression).v();
                self.q(&format!("cx.set_index({o}, {k}, {v})"))
            }
            AssignmentTarget::PrivateFieldExpression(m) => {
                let o = self.expr(&m.object).v();
                let a = self.private(m.field.name.as_str());
                { let ic = self.ic(); self.q(&format!("cx.set_private({o}, {a}, {v}, {ic})")) }
            }
            AssignmentTarget::ArrayAssignmentTarget(a) => {
                let (mut out, it) = self.open_iter(v);
                let i = self.pattern_iter(&it);
                let body = self.closing(i, None, |c| {
                    let mut out = String::new();
                    for e in &a.elements {
                        let next = c.next_of(&it);
                        let s = match e.as_assignment_target_maybe_default() {
                            Some(e) => c.assign_default(e, &next),
                            None => next,
                        };
                        let _ = writeln!(out, "{s};");
                    }
                    if let Some(r) = &a.rest {
                        let rest = c.rest_of(&it);
                        let s = c.assign(&r.target, &rest);
                        let _ = writeln!(out, "{s};");
                    }
                    out
                });
                out.push_str(&body);
                if a.rest.is_none() {
                    let c = self.close_of(&it);
                    let _ = writeln!(out, "{c};");
                }
                format!("{{ {out} }}")
            }
            AssignmentTarget::ObjectAssignmentTarget(o) => {
                let (mut out, d) = self.open(v);
                let mut seen = Vec::new();
                for p in &o.properties {
                    let s = match p {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(p) => {
                            let (a, ic) = (self.atom(p.binding.name.as_str()), self.ic());
                            seen.push(a.clone());
                            let mut v = self.q(&format!("cx.get({d}, {a}, {ic})"));
                            if let Some(i) = &p.init {
                                let i = self.named(i, p.binding.name.as_str()).v();
                                v = format!("(match {v} {{ V::Undef => {i}, v => v }})");
                            }
                            self.assign_id(&p.binding, &v)
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => {
                            let (get, key) = self.pattern_get(&d, &p.name, o.rest.is_some());
                            seen.push(key);
                            self.assign_default(&p.binding, &get)
                        }
                    };
                    let _ = writeln!(out, "{s};");
                }
                if let Some(r) = &o.rest {
                    let e = self.object_rest(&d, &seen);
                    let s = self.assign(&r.target, &e);
                    let _ = writeln!(out, "{s};");
                }
                format!("{{ {out} }}")
            }
            t => self.todo("an assignment target", t.span()).s,
        }
    }

    /// `[a, b] = [b, a]` whose value nobody uses: all values, then all targets,
    /// without the array in between.
    fn exchange(&mut self, a: &AssignmentExpression<'a>) -> Option<String> {
        let (AssignmentTarget::ArrayAssignmentTarget(to), Expression::ArrayExpression(from)) =
            (&a.left, &a.right)
        else {
            return None;
        };
        let single = |e: &ArrayExpressionElement<'a>| {
            !matches!(e, ArrayExpressionElement::SpreadElement(_))
        };
        if self.f.co || to.rest.is_some() || !from.elements.iter().all(single) {
            return None;
        }
        let n = self.id();
        let mut out = String::new();
        for (i, e) in from.elements.iter().enumerate() {
            let v = e.as_expression().map_or("V::Undef".into(), |e| self.expr(e).v());
            let _ = write!(out, "let x{n}_{i} = {v}; ");
        }
        for (i, e) in to.elements.iter().enumerate() {
            if let Some(e) = e.as_assignment_target_maybe_default() {
                let v = match i < from.elements.len() {
                    true => format!("x{n}_{i}"),
                    false => "V::Undef".into(),
                };
                let s = self.assign_default(e, &v);
                let _ = write!(out, "{s}; ");
            }
        }
        Some(format!("{{ {out}}}"))
    }

    fn assign_default(&mut self, t: &AssignmentTargetMaybeDefault<'a>, v: &str) -> String {
        if let AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) = t {
            let i = self.expr(&d.init).v();
            return self.assign(
                &d.binding,
                &format!("(match {v} {{ V::Undef => {i}, v => v }})"),
            );
        }
        match t.as_assignment_target() {
            Some(t) => self.assign(t, v),
            None => String::new(),
        }
    }

    fn assign_id(&mut self, id: &IdentifierReference<'a>, v: &str) -> String {
        match self.s.get_reference(id.reference_id()).symbol_id() {
            Some(s) if self.a.syms.get(&s).is_some_and(|s| s.import.is_none() && !s.constant) => {
                self.write_sym(s, v)
            }
            Some(sym) => {
                // Before its declaration the variable is not there to assign.
                let there = if self.early(sym) { self.read_sym(sym) } else { String::new() };
                let q = self.q("cx.type_error::<V>(\"Assignment to constant variable.\")");
                format!("{{ {v}; {there}; {q}; }}")
            }
            None => {
                let a = self.atom(id.name.as_str());
                let ic = self.ic();
                self.q(&format!("cx.set(V::Obj(cx.global()), {a}, {v}, {ic})"))
            }
        }
    }

    fn private(&mut self, name: &str) -> String {
        for (_, names) in self.class.iter().rev() {
            if let Some((_, at)) = names.iter().find(|n| n.0 == name) {
                let at = *at;
                return self.capture(Cap::Private(at));
            }
        }
        "V::Undef".into()
    }

    // Classes.

    fn class(&mut self, c: &Class<'a>, hint: &str) -> String {
        let n = c.span.start;
        let name = c.id.as_ref().map_or(hint, |i| i.name.as_str()).to_string();
        let mut out = String::from("{\n");
        // The inner name of an expression is a variable of its own.
        let own =
            c.id.as_ref()
                .filter(|_| c.r#type == ClassType::ClassExpression)
                .map(|i| i.symbol_id());
        if let Some(s) = own {
            out.push_str(&self.declare(s, "V::Undef"));
        }
        let mut names: Vec<(String, u32)> = Vec::new();
        for e in &c.body.body {
            let key = match e {
                ClassElement::MethodDefinition(m) => &m.key,
                ClassElement::PropertyDefinition(p) => &p.key,
                _ => continue,
            };
            if let PropertyKey::PrivateIdentifier(p) = key
                && !names.iter().any(|n| n.0 == p.name.as_str())
            {
                names.push((p.name.to_string(), p.span.start));
                let _ = writeln!(
                    out,
                    "let private{} = V::Sym(cx.symbol({}.into(), true));",
                    p.span.start,
                    rust_str(&format!("#{}", p.name))
                );
            }
        }
        let parent = match &c.heritage {
            Some(h) => {
                let e = self.expr(&h.expression).v();
                format!("Some({e})")
            }
            None => "None".into(),
        };
        let _ = writeln!(
            out,
            "let class{n} = cx.var(V::Undef); let proto{n} = cx.var(V::Undef);"
        );
        self.class.push((n, names));
        let ctor = c.body.body.iter().find_map(|e| match e {
            ClassElement::MethodDefinition(m) if m.kind == MethodDefinitionKind::Constructor => {
                Some(&m.value)
            }
            _ => None,
        });
        let kind = if c.heritage.is_some() {
            "Derived"
        } else {
            "Class"
        };
        let made = match ctor {
            Some(f) => {
                let fid = self.a.at[&f.span];
                let caps = self.a.fns[fid].captures.clone();
                let env: Vec<String> = caps.iter().map(|c| self.capture(*c)).collect();
                let params = Self::count_params(&f.params);
                let info = self.function(fid, &name, params, kind, |c| c.func_body(f));
                format!("cx.class(&{info}, &[{}], {parent})", env.join(", "))
            }
            None => {
                let k = self.id();
                let body = if c.heritage.is_some() {
                    "{ let t = cx.new_target.replace(V::Undef); cx.super_call(cell(env[0]).v.get(), args, t) }"
                } else {
                    "Ok(V::Undef)"
                };
                let _ = writeln!(
                    self.out,
                    "fn k{k}<'g>(cx: Cx<'g>, env: &[V<'g>], this: V<'g>, args: &[V<'g>]) -> R<'g> {{ {body} }}\n\
                     static K{k}: FnInfo = FnInfo::new({}, k{k}, 0, FnKind::{kind});",
                    rust_str(&name)
                );
                format!("cx.class(&K{k}, &[class{n}], {parent})")
            }
        };
        let made = self.q(&made);
        let _ = writeln!(
            out,
            "let (c, p) = {made}; cell(class{n}).v.set(c); cell(proto{n}).v.set(p);"
        );
        if let Some(id) = &c.id {
            let w = self.write_sym(id.symbol_id(), "c");
            let _ = writeln!(out, "{w};");
        }
        for e in &c.body.body {
            if let ClassElement::PropertyDefinition(p) = e
                && runtime_key(p)
            {
                let key = self.key(&p.key);
                let _ = writeln!(out, "let key{} = cx.atom_value({key});", p.span.start);
            }
            if let ClassElement::MethodDefinition(m) = e {
                if m.kind == MethodDefinitionKind::Constructor {
                    continue;
                }
                let key = self.key(&m.key);
                let fname = m
                    .key
                    .static_name()
                    .and_then(|n| n.as_str().map(str::to_string))
                    .unwrap_or_default();
                if m.r#static {
                    self.statics.insert(self.a.at[&m.value.span]);
                }
                let f = self.func_expr(&m.value, &fname, "Arrow");
                let k = match m.kind {
                    MethodDefinitionKind::Get => 1,
                    MethodDefinitionKind::Set => 2,
                    _ => 0,
                };
                let _ = writeln!(
                    out,
                    "{{ let k = {key}; let f = {f}; cx.method({}, k, f, {k}); }}",
                    if m.r#static { "c" } else { "p" }
                );
            }
        }
        if let Some(fid) = self.a.at.get(&fields_span(c)).copied() {
            let f = self.closure(fid, "", 0, "Arrow", |cc| {
                let mut out = String::new();
                for e in &c.body.body {
                    if let ClassElement::PropertyDefinition(p) = e
                        && !p.r#static
                    {
                        let s = cc.field(p);
                        out.push_str(&s);
                    }
                }
                out
            });
            let _ = writeln!(out, "{{ let f = {f}; cx.set_fields(c, f); }}");
        }
        for e in &c.body.body {
            let f = match e {
                ClassElement::PropertyDefinition(p) if p.r#static => {
                    let fid = self.a.at[&p.span];
                    self.statics.insert(fid);
                    self.closure(fid, "", 0, "Arrow", |c| c.field(p))
                }
                ClassElement::StaticBlock(b) => {
                    let fid = self.a.at[&b.span];
                    self.statics.insert(fid);
                    self.closure(fid, "", 0, "Arrow", |c| c.block(&b.body, b.scope_id.get()))
                }
                _ => continue,
            };
            let call = self.q(&format!("cx.call({f}, c, &[])"));
            let _ = writeln!(out, "{call};");
        }
        self.class.pop();
        out.push_str("c }");
        out
    }

    /// `this.name = value` of a field, as a definition.
    fn field(&mut self, p: &PropertyDefinition<'a>) -> String {
        let key = if runtime_key(p) {
            let v = self.capture(Cap::Key(p.span.start));
            self.q(&format!("cx.to_key({v})"))
        } else {
            self.key(&p.key)
        };
        let name = p
            .key
            .static_name()
            .and_then(|n| n.as_str().map(str::to_string))
            .unwrap_or_default();
        let v = match &p.value {
            Some(e) => self.named(e, &name).v(),
            None => "V::Undef".into(),
        };
        format!(
            "{{ let k = {key}; let v = {v}; if let V::Obj(o) = this {{ cx.define(o, k, v, 7); }} }}\n"
        )
    }

    /// The atom of a property key.
    fn key(&mut self, k: &PropertyKey<'a>) -> String {
        if let PropertyKey::PrivateIdentifier(p) = k {
            let p = self.private(p.name.as_str());
            return self.q(&format!("cx.to_key({p})"));
        }
        if let Some(n) = k.static_name()
            && let Some(n) = n.as_str()
        {
            return self.atom(n);
        }
        let e = match k.as_expression() {
            Some(e) => self.expr(e).v(),
            None => self.todo("a property key", k.span()).s,
        };
        self.q(&format!("cx.to_key({e})"))
    }

    // Expressions.

    fn cond(&mut self, e: &Expression<'a>) -> String {
        match e {
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
                format!("!({})", self.cond(&u.argument))
            }
            Expression::LogicalExpression(l) if l.operator != LogicalOperator::Coalesce => {
                let (a, b) = (self.cond(&l.left), self.cond(&l.right));
                format!(
                    "(({a}) {} ({b}))",
                    if l.operator == LogicalOperator::And {
                        "&&"
                    } else {
                        "||"
                    }
                )
            }
            Expression::ParenthesizedExpression(p) => self.cond(&p.expression),
            Expression::NumericLiteral(n) => (n.value != 0.0 && !n.value.is_nan()).to_string(),
            _ => {
                let e = self.expr(e);
                match e.t {
                    Ty::Bool => e.s,
                    Ty::Num => format!("V::Num({}).truthy()", e.s),
                    _ => format!("({}).truthy()", e.s),
                }
            }
        }
    }

    fn num(&mut self, e: &Expression<'a>) -> String {
        let e = self.expr(e);
        self.as_num(e)
    }

    fn as_num(&mut self, e: Ex) -> String {
        match e.t {
            Ty::Num => e.s,
            _ => {
                let v = e.v();
                self.q(&format!("cx.to_num({v})"))
            }
        }
    }

    /// An expression whose value nobody reads.
    fn effect(&mut self, e: &Expression<'a>) -> String {
        match e {
            Expression::AssignmentExpression(a) if a.operator == AssignmentOperator::Assign => {
                let name = match &a.left {
                    AssignmentTarget::AssignmentTargetIdentifier(i) => i.name.to_string(),
                    _ => String::new(),
                };
                if !matches!(a.left, AssignmentTarget::AssignmentTargetIdentifier(_))
                    && self.f.co
                    && pauses(&a.right)
                {
                    return self.expr(e).s;
                }
                if let Some(s) = self.exchange(a) {
                    return s;
                }
                if let Some(s) = self.with_runs(&[(e, 0)], false) {
                    return format!("{{ {s} }}");
                }
                let v = self.named(&a.right, &name).v();
                self.assign(&a.left, &v)
            }
            Expression::SequenceExpression(s) => {
                if let Some(s) = self.with_runs(&[(e, 0)], false) {
                    return format!("{{ {s} }}");
                }
                let parts: Vec<String> = s.expressions.iter().map(|e| self.effect(e)).collect();
                format!("{{ {}; }}", parts.join("; "))
            }
            Expression::LogicalExpression(l) if l.operator != LogicalOperator::Coalesce => {
                let c = self.cond(&l.left);
                let b = self.effect(&l.right);
                let not = if l.operator == LogicalOperator::And {
                    ""
                } else {
                    "!"
                };
                format!("if {not}({c}) {{ {b}; }}")
            }
            Expression::ConditionalExpression(c) => {
                let t = self.cond(&c.test);
                let (a, b) = (self.effect(&c.consequent), self.effect(&c.alternate));
                format!("if {t} {{ {a}; }} else {{ {b}; }}")
            }
            Expression::UpdateExpression(u) => {
                let prefix = self.update(u, false);
                prefix.s
            }
            Expression::UnaryExpression(u)
                if matches!(u.operator, UnaryOperator::Void | UnaryOperator::LogicalNot) =>
            {
                self.effect(&u.argument)
            }
            _ => {
                let e = self.expr(e);
                format!("let _ = {}", e.s)
            }
        }
    }

    /// Operands in order. When a later one pauses, earlier ones wait in the
    /// slots of the coroutine: `pre` puts them there.
    fn operands(&mut self, list: &[&Expression<'a>]) -> (String, Vec<Ex>) {
        let last = if self.f.co {
            list.iter().rposition(|e| pauses(e))
        } else {
            None
        };
        let mut pre = String::new();
        let mut out = Vec::new();
        for (i, e) in list.iter().enumerate() {
            let x = self.expr(e);
            if last.is_some_and(|l| i < l) {
                let k = self.slot();
                let t = if x.t == Ty::Str { Ty::Str } else { Ty::Val };
                let v = x.v();
                let _ = write!(pre, "{{ let v = {v}; co.set({k}, v); }} ");
                out.push(ex(format!("co.s({k})"), t));
            } else {
                out.push(x);
            }
        }
        (pre, out)
    }

    fn with(pre: String, e: Ex) -> Ex {
        if pre.is_empty() {
            e
        } else {
            ex(format!("{{ {pre}{} }}", e.s), e.t)
        }
    }

    /// The arguments of a call as a slice.
    fn args(&mut self, list: &[Argument<'a>]) -> (String, String) {
        if list.iter().any(|a| matches!(a, Argument::SpreadElement(_))) {
            return (
                String::new(),
                format!(
                    "&{}",
                    self.spread(list.iter().map(|a| match a {
                        Argument::SpreadElement(s) => (Some(&s.argument), true),
                        a => (a.as_expression(), false),
                    }))
                ),
            );
        }
        let exprs: Vec<&Expression<'a>> = list.iter().filter_map(|a| a.as_expression()).collect();
        let (pre, e) = self.operands(&exprs);
        let e: Vec<String> = e.into_iter().map(Ex::v).collect();
        (pre, format!("&[{}]", e.join(", ")))
    }

    /// A `Vec` of items, some of them spread.
    fn spread<'e>(
        &mut self,
        items: impl Iterator<Item = (Option<&'e Expression<'a>>, bool)>,
    ) -> String
    where
        'a: 'e,
    {
        let items: Vec<_> = items.collect();
        // A copy of one list.
        if let [(Some(e), true)] = &items[..]
            && !(self.f.co && pauses(e))
        {
            let v = self.expr(e).v();
            return self.q(&format!("cx.list({v})"));
        }
        // The list lives in the heap when an item pauses.
        let k = (self.f.co && items.iter().any(|i| i.0.is_some_and(pauses))).then(|| self.slot());
        let mut s = match k {
            Some(k) => format!("{{ co.set({k}, cx.array(Vec::new())); "),
            None => "{ let mut a: Vec<V<'g>> = Vec::new(); ".to_string(),
        };
        for (e, spread) in items {
            let v = e.map_or("V::Empty".to_string(), |e| self.expr(e).v());
            let more = if spread {
                self.q(&format!("cx.list({v})"))
            } else {
                format!("vec![{v}]")
            };
            let _ = match k {
                Some(k) => write!(
                    s,
                    "{{ let x = {more}; {}; }} ",
                    self.q(&format!("cx.call_named(co.s({k}), \"push\", &x)"))
                ),
                None if spread => write!(s, "a.extend({more}); "),
                None => write!(s, "a.push({v}); "),
            };
        }
        match k {
            Some(k) => {
                let l = self.q(&format!("cx.list(co.s({k}))"));
                s.push_str(&l);
                s.push_str(" }");
            }
            None => s.push_str("a }"),
        }
        s
    }

    fn global(&mut self, name: &str) -> Ex {
        match name {
            "undefined" => return ex("V::Undef", Ty::Val),
            "NaN" => return ex("f64::NAN", Ty::Num),
            "Infinity" => return ex("f64::INFINITY", Ty::Num),
            "arguments" => {
                let r = self.receiver();
                return ex(self.capture(Cap::Args(r)), Ty::Val);
            }
            _ => {}
        }
        let (n, ic) = (self.name(name), self.ic());
        ex(self.q(&format!("cx.global_get(&{n}, {ic})")), Ty::Val)
    }

    fn ident(&mut self, id: &IdentifierReference<'a>) -> Ex {
        match self.s.get_reference(id.reference_id()).symbol_id() {
            Some(s) => {
                let v = self.read_sym(s);
                Self::typed(v, self.types.var(s))
            }
            None => self.global(id.name.as_str()),
        }
    }

    /// The Rust of a value of which more is known.
    fn typed(v: String, k: Known) -> Ex {
        match k {
            Known::Num => ex(format!("as_n({v})"), Ty::Num),
            Known::Bool => ex(format!("as_b({v})"), Ty::Bool),
            Known::Str => ex(v, Ty::Str),
            _ => ex(v, Ty::Val),
        }
    }

    /// What the function returns that a name always has.
    fn result(&self, id: &IdentifierReference<'a>) -> Known {
        let sym = self.s.get_reference(id.reference_id()).symbol_id();
        sym.and_then(|s| self.a.syms.get(&s))
            .and_then(|s| self.a.at.get(&s.only()?))
            .map_or(Known::Any, |f| self.types.result(*f))
    }

    /// The Rust function behind a name, when it is always the same one.
    fn direct(&self, id: &IdentifierReference<'a>) -> Option<String> {
        let s = self
            .a
            .syms
            .get(&self.s.get_reference(id.reference_id()).symbol_id()?)?;
        if let Some((from, name)) = &s.import {
            let (path, e) = self.link(from, name)?;
            return Some(format!("{path}::{}", e.direct?));
        }
        let f = *self.a.at.get(&s.direct?)?;
        // A call that stands before the declaration has to fail.
        if s.early && id.span.start < s.direct?.start {
            return None;
        }
        // `new.target` is cleared where a value is called.
        let data = &self.a.fns[f];
        (data.captures.is_empty() && !data.target && !data.generator).then(|| format!("f{f}"))
    }

    /// The number of the only function a name is given.
    fn only(&self, id: &IdentifierReference<'a>) -> Option<usize> {
        let sym = self.s.get_reference(id.reference_id()).symbol_id()?;
        let f = *self.a.at.get(&self.a.syms.get(&sym)?.only()?)?;
        // `new.target` is cleared where a value is called.
        (!self.a.fns[f].target && !self.a.fns[f].generator).then_some(f)
    }

    /// Whether the arguments may be read before the method: neither do they
    /// change it, nor would a getter that gives it change them.
    fn free_of_the_method(&self, list: &[Argument<'a>]) -> bool {
        let same = |r: &oxc_syntax::reference::ReferenceId| {
            let Some(sym) = self.s.get_reference(*r).symbol_id() else {
                return true;
            };
            matches!(self.a.stores.get(&sym), Some(Store::Local))
                || self.a.syms.get(&sym).is_none_or(|s| !s.written)
        };
        list.iter().all(|a| {
            a.as_expression().is_some_and(|e| {
                let mut named = Named::default();
                named.visit_expression(e);
                inert(e) && named.0.iter().all(same)
            })
        })
    }

    fn call(&mut self, c: &CallExpression<'a>) -> Ex {
        let callee = match &c.callee {
            Expression::ParenthesizedExpression(p) => &p.expression,
            e => e,
        };
        let paused = self.f.co
            && c.arguments.iter().any(|a| match a {
                Argument::SpreadElement(s) => pauses(&s.argument),
                a => a.as_expression().is_some_and(pauses),
            });
        // A function called where it is written needs no object.
        let written = match callee {
            Expression::FunctionExpression(f) => f.id.is_none() && !f.generator,
            Expression::ArrowFunctionExpression(_) => true,
            _ => false,
        };
        if written && !c.optional {
            let f = self.named(callee, "").s;
            if let Some((f, env)) = f
                .strip_prefix("cx.func(&F")
                .and_then(|f| f.strip_suffix(')'))
                .and_then(|f| f.split_once(", "))
            {
                let (f, env) = (f.to_string(), env.to_string());
                let (pre, a) = self.args(&c.arguments);
                let q = self.q(&format!("f{f}(cx, {env}, V::Undef, {a})"));
                return Self::with(pre, ex(q, Ty::Val));
            }
        }

        if let Expression::StaticMemberExpression(m) = callee
            && !c.optional
            && !matches!(m.object, Expression::Super(_))
            && let Some(looped) = self.callback(m, &c.arguments, paused)
        {
            return looped;
        }

        match callee {
            Expression::Identifier(id) if !c.optional => {
                if let Some(f) = self.direct(id) {
                    let (pre, a) = self.args(&c.arguments);
                    let q = self.q(&format!("{f}(cx, &[], V::Undef, {a})"));
                    return Self::with(pre, Self::typed(q, self.result(id)));
                }
                let f = self.ident(id).v();
                if let Some(n) = self.only(id).filter(|_| !paused) {
                    let (_, a) = self.args(&c.arguments);
                    // Before it has its function the call throws.
                    let env = self.q(&format!("cx.known(f, &F{n})"));
                    let q = self.q(&format!("f{n}(cx, env, V::Undef, a)"));
                    return Self::typed(
                        format!(
                            "{{ let f = {f}; let a: &[V<'g>] = {a}; let env = {env}; {q} }}"
                        ),
                        self.result(id),
                    );
                }
                self.call_value(&f, "V::Undef", &c.arguments, false, paused)
            }
            Expression::Super(e) if self.class.is_empty() => {
                self.todo("super in an object literal", e.span)
            }
            Expression::Super(_) => {
                let r = self.receiver();
                let class = self.class.last().map_or(0, |c| c.0);
                let (class, target, this) = (
                    self.capture(Cap::Class(class)),
                    self.capture(Cap::Target(r)),
                    self.capture(Cap::This(r)),
                );
                let (pre, a) = self.args(&c.arguments);
                let q = self.q(&format!(
                    "cx.super_call(cell({class}).v.get(), {a}, {target})"
                ));
                ex(
                    format!("{{ {pre}let t = {q}; cell({this}).v.set(t); t }}"),
                    Ty::Val,
                )
            }
            e @ Expression::ComputedMemberExpression(m) if matches!(m.object, Expression::Super(_)) && !self.class.is_empty() => {
                let f = self.super_index(e).unwrap_or_default();
                let this = self.this();
                self.call_value(&f, &this, &c.arguments, c.optional, paused)
            }
            Expression::StaticMemberExpression(m) if matches!(m.object, Expression::Super(_)) => {
                let f = self.super_get(m.property.name.as_str());
                let this = self.this();
                self.call_value(&f, &this, &c.arguments, c.optional, paused)
            }
            Expression::StaticMemberExpression(m) if !c.optional && !m.optional && !paused => {
                let o = self.expr(&m.object).v();
                let (a, ic) = (self.atom(m.property.name.as_str()), self.ic());
                let (_, args) = self.args(&c.arguments);
                if self.free_of_the_method(&c.arguments) {
                    // `hasOwnProperty.call(o, name)` is the most common of all.
                    let through = m.property.name == "call" && !c.arguments.is_empty();
                    let how = if through { "call_through" } else { "call_method" };
                    if let Some(f) = self.method_of(m) {
                        let run = self.q(&format!("f{f}(cx, f.env(), o, a)"));
                        let call = self.q(&format!("cx.call_found(f, o, {a}, {ic}, a)"));
                        return ex(
                            format!("{{ let o = {o}; let a: &[V<'g>] = {args}; match cx.method_at(o, {a}, {ic}) {{ Some(f) if f.is(&F{f}) => {run}, f => {call} }} }}"),
                            Ty::Val,
                        );
                    }
                    let q = self.q(&format!("cx.{how}({o}, {a}, {ic}, {args})"));
                    return ex(q, Ty::Val);
                }
                // The method is looked up before the arguments run.
                let get = self.q(&format!("cx.get(o, {a}, {ic})"));
                if let Some(n) = self.method_of(m) {
                    let run = self.q(&format!("f{n}(cx, own.env(), o, a)"));
                    let call = self.q(&format!("cx.invoke(f, o, {a}, a)"));
                    return ex(
                        format!("{{ let o = {o}; let f = {get}; let a: &[V<'g>] = {args}; match cx.is_of(f, &F{n}) {{ Some(own) => {run}, None => {call} }} }}"),
                        Ty::Val,
                    );
                }
                let call = self.q(&format!("cx.invoke(f, o, {a}, {args})"));
                ex(
                    format!("{{ let o = {o}; let f = {get}; {call} }}"),
                    Ty::Val,
                )
            }
            e if e.is_member_expression() => {
                let (o, key) = match e.as_member_expression() {
                    Some(m) => self.link_of(m),
                    None => unreachable!(),
                };
                let call = self.call_value("f", "o", &c.arguments, c.optional, paused);
                ex(format!("{{ let o = {o}; let f = {{ {key} }}; {} }}", call.s), Ty::Val)
            }
            Expression::ChainExpression(x) if x.expression.as_member_expression().is_some() => {
                // `(a?.b)()` calls on `a`, and `a` outlives the chain.
                let (o, key) = match x.expression.as_member_expression() {
                    Some(m) => self.link_of(m),
                    None => unreachable!(),
                };
                let call = self.call_value("f", "o", &c.arguments, c.optional, paused);
                ex(
                    format!(
                        "{{ let mut o = V::Undef; let f = 'chain: {{ o = {o}; {key} }}; {} }}",
                        call.s
                    ),
                    Ty::Val,
                )
            }
            e => {
                let f = self.expr(e).v();
                self.call_value(&f, "V::Undef", &c.arguments, c.optional, paused)
            }
        }
    }

    /// The object of a member and the reading of it from `o`.
    fn link_of(&mut self, m: &MemberExpression<'a>) -> (String, String) {
        let (o, key, optional) = match m {
            MemberExpression::StaticMemberExpression(m) => {
                let o = self.expr(&m.object).v();
                let (a, ic) = (self.atom(m.property.name.as_str()), self.ic());
                (o, self.q(&format!("cx.get(o, {a}, {ic})")), m.optional)
            }
            MemberExpression::ComputedMemberExpression(m) => {
                let o = self.expr(&m.object).v();
                let k = self.expr(&m.expression).v();
                (o, self.q(&format!("cx.index(o, {k})")), m.optional)
            }
            MemberExpression::PrivateFieldExpression(m) => {
                let o = self.expr(&m.object).v();
                let k = self.private(m.field.name.as_str());
                (o, { let ic = self.ic(); self.q(&format!("cx.private(o, {k}, {ic})")) }, m.optional)
            }
        };
        let stop = if optional {
            "if o.nullish() { break 'chain V::Undef; } "
        } else {
            ""
        };
        (o, format!("{stop}{key}"))
    }

    fn call_value(
        &mut self,
        f: &str,
        this: &str,
        args: &[Argument<'a>],
        optional: bool,
        paused: bool,
    ) -> Ex {
        let stop = if optional {
            "if f.nullish() { break 'chain V::Undef; } "
        } else {
            ""
        };
        if paused {
            let (kf, kt) = (self.slot(), self.slot());
            let (pre, a) = self.args(args);
            let q = self.q(&format!("cx.call(co.s({kf}), co.s({kt}), {a})"));
            return ex(
                format!(
                    "{{ {{ let (f, t) = ({f}, {this}); {stop}co.set({kf}, f); co.set({kt}, t); }} {pre}{q} }}"
                ),
                Ty::Val,
            );
        }
        let (_, a) = self.args(args);
        if optional {
            let q = self.q(&format!("cx.call(f, {this}, {a})"));
            return ex(format!("{{ let f = {f}; {stop}{q} }}"), Ty::Val);
        }
        ex(self.q(&format!("cx.call({f}, {this}, {a})")), Ty::Val)
    }

    /// The object `super` of this method looks behind, and the receiver.
    fn super_home(&mut self) -> (String, String) {
        let class = self.class.last().map_or(0, |c| c.0);
        let home = if self.statics.contains(&self.receiver()) {
            self.capture(Cap::Class(class))
        } else {
            self.capture(Cap::Proto(class))
        };
        (format!("cell({home}).v.get()"), self.this())
    }

    /// What reads and what writes `v` to `super.name` or `super[key]`, with
    /// what has to run before either. Only in a class.
    fn super_target(&mut self, t: &AssignmentTarget<'a>) -> Option<(String, String, String)> {
        let (pre, a) = match t {
            AssignmentTarget::StaticMemberExpression(m) if matches!(m.object, Expression::Super(_)) && !self.class.is_empty() => {
                (String::new(), self.atom(m.property.name.as_str()))
            }
            AssignmentTarget::ComputedMemberExpression(m) if matches!(m.object, Expression::Super(_)) && !self.class.is_empty() => {
                let k = self.expr(&m.expression).v();
                let k = self.q(&format!("cx.to_key({k}).map(|a| cx.atom_value(a))"));
                let (pre, k) = self.hold("k", &k, false);
                (pre, self.q(&format!("cx.to_key({k})")))
            }
            _ => return None,
        };
        let (home, this) = self.super_home();
        let get = self.q(&format!("cx.super_get({home}, {a}, {this})"));
        let set = self.q(&format!("cx.super_set({home}, {a}, {this}, v)"));
        Some((pre, get, set))
    }

    /// `super[key]` in a method of a class.
    fn super_index(&mut self, e: &Expression<'a>) -> Option<String> {
        let Expression::ComputedMemberExpression(m) = e else { return None };
        if !matches!(m.object, Expression::Super(_)) || self.class.is_empty() {
            return None;
        }
        let k = self.expr(&m.expression).v();
        let k = self.q(&format!("cx.to_key({k})"));
        let (home, this) = self.super_home();
        Some(self.q(&format!("cx.super_get({home}, {k}, {this})")))
    }

    fn super_get(&mut self, name: &str) -> String {
        if self.class.is_empty() {
            return self.todo("super in an object literal", Span::default()).s;
        }
        let class = self.class.last().map_or(0, |c| c.0);
        // In a static method `super` is the parent class.
        let home = if self.statics.contains(&self.receiver()) {
            self.capture(Cap::Class(class))
        } else {
            self.capture(Cap::Proto(class))
        };
        let this = self.this();
        let a = self.atom(name);
        self.q(&format!("cx.super_get(cell({home}).v.get(), {a}, {this})"))
    }

    fn member(&mut self, e: &Expression<'a>) -> Ex {
        if let Some(v) = self.super_index(e) {
            return ex(v, Ty::Val);
        }
        match e {
            Expression::StaticMemberExpression(m) => {
                let name = m.property.name.as_str();
                if matches!(m.object, Expression::Super(_)) {
                    return ex(self.super_get(name), Ty::Val);
                }
                let o = self.expr(&m.object).v();
                let ic = self.ic();
                let get = |c: &mut Self, o: &str| {
                    if name == "length" {
                        c.q(&format!("cx.length({o}, {ic})"))
                    } else {
                        let a = c.atom(name);
                        c.q(&format!("cx.get({o}, {a}, {ic})"))
                    }
                };
                if m.optional {
                    let g = get(self, "o");
                    return ex(
                        format!(
                            "{{ let o = {o}; if o.nullish() {{ break 'chain V::Undef; }} {g} }}"
                        ),
                        Ty::Val,
                    );
                }
                ex(get(self, &o), Ty::Val)
            }
            Expression::ComputedMemberExpression(m) => {
                let (pre, mut l) = self.operands(&[&m.object, &m.expression]);
                let number = matches!(l.last(), Some(Ex { t: Ty::Num, .. }));
                let k = l.pop().map_or(String::new(), Ex::v);
                let o = l.pop().map_or(String::new(), Ex::v);
                // A key that may be a name gets a cache.
                let (index, ic) = if number { ("index", String::new()) } else { ("index_at", format!(", {}", self.ic())) };
                if m.optional {
                    let q = self.q(&format!("cx.{index}(o, {k}{ic})"));
                    return ex(
                        format!(
                            "{{ {pre}let o = {o}; if o.nullish() {{ break 'chain V::Undef; }} {q} }}"
                        ),
                        Ty::Val,
                    );
                }
                let q = self.q(&format!("cx.{index}({o}, {k}{ic})"));
                Self::with(pre, ex(q, Ty::Val))
            }
            Expression::PrivateFieldExpression(m) => {
                let o = self.expr(&m.object).v();
                let k = self.private(m.field.name.as_str());
                let stop = if m.optional {
                    "if o.nullish() { break 'chain V::Undef; } "
                } else {
                    ""
                };
                let q = { let ic = self.ic(); self.q(&format!("cx.private(o, {k}, {ic})")) };
                ex(format!("{{ let o = {o}; {stop}{q} }}"), Ty::Val)
            }
            e => self.todo("a member", e.span()),
        }
    }

    fn binary(&mut self, b: &BinaryExpression<'a>) -> Ex {
        use BinaryOperator as B;
        if b.operator == B::Addition {
            return self.addition(b);
        }
        if matches!(
            b.operator,
            B::Equality | B::Inequality | B::StrictEquality | B::StrictInequality
        ) {
            return self.equality(b);
        }
        let (pre, mut l) = self.operands(&[&b.left, &b.right]);
        let (Some(y), Some(x)) = (l.pop(), l.pop()) else {
            return ex("V::Undef", Ty::Val);
        };
        let e = match b.operator {
            B::LessThan | B::LessEqualThan | B::GreaterThan | B::GreaterEqualThan => {
                let (op, k) = match b.operator {
                    B::LessThan => ("<", 0),
                    B::LessEqualThan => ("<=", 1),
                    B::GreaterThan => (">", 2),
                    _ => (">=", 3),
                };
                if x.t == Ty::Num && y.t == Ty::Num {
                    ex(format!("(({}) {op} ({}))", x.s, y.s), Ty::Bool)
                } else {
                    let (x, y) = (x.v(), y.v());
                    ex(self.q(&format!("cx.compare({x}, {y}, {k})")), Ty::Bool)
                }
            }
            B::In => {
                let (x, y) = (x.v(), y.v());
                ex(self.q(&format!("cx.has_in({x}, {y})")), Ty::Bool)
            }
            B::Instanceof => {
                let (x, y) = (x.v(), y.v());
                let (own, proto) = (self.ic(), self.ic());
                ex(self.q(&format!("cx.instance_at({x}, {y}, ({own}, {proto}))")), Ty::Bool)
            }
            // With neither a number, both may be BigInts.
            op if x.t != Ty::Num && y.t != Ty::Num && operator(op).is_some() => {
                let (x, y) = (x.v(), y.v());
                let n = operator(op).unwrap_or_default();
                ex(self.q(&format!("cx.arith({x}, {y}, {n})")), Ty::Val)
            }
            // The left one becomes a number after the right one was evaluated.
            op if x.t != Ty::Num && !quiet(&b.right) => {
                let n = self.id();
                let (x, tx) = raw(x);
                let (y, ty) = raw(y);
                let (a, c) = (self.as_num(ex(format!("l{n}"), tx)), self.as_num(ex(format!("r{n}"), ty)));
                let e = self.arith(op, &a, &c);
                ex(format!("{{ let l{n} = {x}; let r{n} = {y}; {} }}", e.s), e.t)
            }
            op => {
                let (x, y) = (self.as_num(x), self.as_num(y));
                self.arith(op, &x, &y)
            }
        };
        Self::with(pre, e)
    }

    fn arith(&mut self, op: BinaryOperator, x: &str, y: &str) -> Ex {
        use BinaryOperator as B;
        let int = |op: &str| {
            format!(
                "((krate_js_rt::ops::to_int32({x}) {op} krate_js_rt::ops::to_int32({y})) as f64)"
            )
        };
        let shift = |f: &str, op: &str| {
            format!(
                "((krate_js_rt::ops::{f}({x}).{op}(krate_js_rt::ops::to_u32({y}) & 31)) as f64)"
            )
        };
        let s = match op {
            B::Addition => format!("({x} + {y})"),
            B::Subtraction => format!("({x} - {y})"),
            B::Multiplication => format!("({x} * {y})"),
            B::Division => format!("({x} / {y})"),
            B::Remainder => format!("krate_js_rt::ops::rem({x}, {y})"),
            B::Exponential => format!("krate_js_rt::bigint::pow({x}, {y})"),
            B::BitwiseOR => int("|"),
            B::BitwiseXOR => int("^"),
            B::BitwiseAnd => int("&"),
            B::ShiftLeft => shift("to_int32", "wrapping_shl"),
            B::ShiftRight => shift("to_int32", "wrapping_shr"),
            B::ShiftRightZeroFill => shift("to_u32", "wrapping_shr"),
            _ => return self.todo("an operator", Span::default()),
        };
        ex(s, Ty::Num)
    }

    fn addition(&mut self, b: &BinaryExpression<'a>) -> Ex {
        let (pre, mut l) = self.operands(&[&b.left, &b.right]);
        let (Some(y), Some(x)) = (l.pop(), l.pop()) else {
            return ex("V::Undef", Ty::Val);
        };
        let e = if x.t == Ty::Num && y.t == Ty::Num {
            ex(format!("({} + {})", x.s, y.s), Ty::Num)
        } else if x.t == Ty::Str || y.t == Ty::Str {
            // Chains become one concatenation.
            let first =
                x.s.strip_prefix("e!(cx.plus(&[")
                    .and_then(|s| s.strip_suffix("]))"))
                    // The chain converts its values at the end, which shows
                    // when what follows has effects.
                    .filter(|_| quiet(&b.right))
                    .map(str::to_string);
            let (x, y) = (x.v(), y.v());
            let x = first.unwrap_or(x);
            ex(self.q(&format!("cx.plus(&[{x}, {y}])")), Ty::Str)
        } else {
            let (x, y) = (x.v(), y.v());
            ex(self.q(&format!("cx.add_values({x}, {y})")), Ty::Val)
        };
        Self::with(pre, e)
    }

    fn equality(&mut self, b: &BinaryExpression<'a>) -> Ex {
        use BinaryOperator as B;
        let strict = matches!(b.operator, B::StrictEquality | B::StrictInequality);
        let not = if matches!(b.operator, B::Inequality | B::StrictInequality) {
            "!"
        } else {
            ""
        };
        // typeof x === "name"
        for (u, l) in [(&b.left, &b.right), (&b.right, &b.left)] {
            let text = match l {
                Expression::StringLiteral(s) => s.value.as_str().map(str::to_string),
                Expression::TemplateLiteral(t) if t.expressions.is_empty() => t
                    .quasis
                    .first()
                    .and_then(|q| q.value.cooked)
                    .and_then(|c| c.as_str())
                    .map(str::to_string),
                _ => None,
            };
            if let (Expression::UnaryExpression(u), Some(l)) = (u, text)
                && u.operator == UnaryOperator::Typeof
            {
                let t = self.type_of(&u.argument);
                let v = t
                    .strip_prefix("cx.type_of(")
                    .and_then(|v| v.strip_suffix(')'))
                    .unwrap_or("V::Undef");
                return ex(format!("({not}is_type(cx, {v}, {}))", rust_str(&l)), Ty::Bool);
            }
        }
        let special = |e: &Expression<'a>| match e {
            Expression::NullLiteral(_) => Some("V::Null"),
            Expression::Identifier(i) if i.name == "undefined" => Some("V::Undef"),
            Expression::UnaryExpression(u)
                if u.operator == UnaryOperator::Void
                    && matches!(u.argument, Expression::NumericLiteral(_)) =>
            {
                Some("V::Undef | V::Empty")
            }
            _ => None,
        };
        for (x, l) in [(&b.left, &b.right), (&b.right, &b.left)] {
            if let Some(p) = special(l) {
                let x = self.expr(x).v();
                return if strict {
                    ex(format!("({not}matches!({x}, {p}))"), Ty::Bool)
                } else {
                    ex(format!("({not}({x}).nullish())"), Ty::Bool)
                };
            }
        }
        let (pre, mut l) = self.operands(&[&b.left, &b.right]);
        let (Some(y), Some(x)) = (l.pop(), l.pop()) else {
            return ex("V::Undef", Ty::Val);
        };
        let e = if x.t == y.t && matches!(x.t, Ty::Num | Ty::Bool) {
            format!("({not}({} == {}))", x.s, y.s)
        } else if strict && x.t == Ty::Val && y.t == Ty::Num {
            format!("({not}is_num({}, {}))", x.s, y.s)
        } else if strict && x.t == Ty::Val && literal(&y.s) {
            format!("({not}{})", self.is_text(&x.s, &y.s))
        } else if strict && y.t == Ty::Val && literal(&x.s) {
            format!("({not}{})", self.is_text(&y.s, &x.s))
        } else if strict {
            format!("({not}({}).strict_eq({}))", x.v(), y.v())
        } else {
            let q = self.q(&format!("cx.loose_eq({}, {})", x.v(), y.v()));
            format!("({not}{q})")
        };
        Self::with(pre, ex(e, Ty::Bool))
    }

    /// `v === lit`, where `lit` is the Rust of a literal.
    fn is_text(&self, v: &str, lit: &str) -> String {
        let name = &lit["cx.lit(".len()..lit.len() - 1];
        let text = name["&A[".len()..name.len() - 1]
            .parse::<usize>()
            .ok()
            .and_then(|i| self.names.get(i))
            .filter(|t| t.is_ascii());
        match text {
            Some(t) => format!("is_text({v}, {name}, {})", rust_str(t)),
            None => format!("({v}).strict_eq({lit})"),
        }
    }

    fn type_of(&mut self, e: &Expression<'a>) -> String {
        if let Expression::ParenthesizedExpression(p) = e {
            return self.type_of(&p.expression);
        }
        if let Expression::Identifier(id) = e
            && self
                .s
                .get_reference(id.reference_id())
                .symbol_id()
                .is_none()
            && id.name != "arguments"
        {
            let (a, ic) = (self.atom(id.name.as_str()), self.ic());
            let g = self.q(&format!("cx.get(V::Obj(cx.global()), {a}, {ic})"));
            return format!("cx.type_of({g})");
        }
        let e = self.expr(e).v();
        format!("cx.type_of({e})")
    }

    /// `x++` and `--x`; the value is the old number unless it is a prefix.
    fn update(&mut self, u: &UpdateExpression<'a>, value: bool) -> Ex {
        let by = if u.operator == UpdateOperator::Increment {
            1
        } else {
            -1
        };
        let result = match (value, u.prefix) {
            (false, _) => "",
            (true, true) => "n",
            (true, false) => "old",
        };
        let new = format!("let n = {};", self.q(&format!("cx.bump(old, {by})")));
        let s = match &u.argument {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                let v = self.ident(id);
                if v.t == Ty::Num {
                    let w = self.assign_id(id, "V::Num(n)");
                    let s = format!(
                        "{{ let old = {}; let n = old + {by}.0; {w}; {result} }}",
                        v.s
                    );
                    return ex(s, if value { Ty::Num } else { Ty::Val });
                }
                let v = v.v();
                let old = self.q(&format!("cx.numeric({v})"));
                let w = self.assign_id(id, "n");
                format!("{{ let old = {old}; {new} {w}; {result} }}")
            }
            t if matches!(t.as_assignment_target(), AssignmentTarget::StaticMemberExpression(m) if matches!(m.object, Expression::Super(_)) && !self.class.is_empty())
                || matches!(t.as_assignment_target(), AssignmentTarget::ComputedMemberExpression(m) if matches!(m.object, Expression::Super(_)) && !self.class.is_empty()) => {
                let (pre, g, w) = self.super_target(t.as_assignment_target()).unwrap_or_default();
                let old = self.q(&format!("cx.numeric({g})"));
                format!("{{ {pre}let old = {old}; {new} {{ let v = n; {w}; }} {result} }}")
            }
            SimpleAssignmentTarget::StaticMemberExpression(m) => {
                let o = self.expr(&m.object).v();
                let (a, i, j) = (self.atom(m.property.name.as_str()), self.ic(), self.ic());
                let g = self.q(&format!("cx.get(o, {a}, {i})"));
                let old = self.q(&format!("cx.numeric({g})"));
                let w = self.q(&format!("cx.set(o, {a}, n, {j})"));
                format!("{{ let o = {o}; let old = {old}; {new} {w}; {result} }}")
            }
            SimpleAssignmentTarget::ComputedMemberExpression(m) => {
                let o = self.expr(&m.object).v();
                let k = self.expr(&m.expression).v();
                self.update_index(&o, &k, &new, result, false)
            }
            SimpleAssignmentTarget::PrivateFieldExpression(m) => {
                let o = self.expr(&m.object).v();
                let k = self.private(m.field.name.as_str());
                self.update_index(&o, &k, &new, result, true)
            }
            t => return self.todo("an update", t.span()),
        };
        ex(s, Ty::Val)
    }

    fn update_index(
        &mut self,
        o: &str,
        k: &str,
        new: &str,
        result: &str,
        private: bool,
    ) -> String {
        let (g, w) = if private {
            let (i, j) = (self.ic(), self.ic());
            (format!("cx.private(o, k, {i})"), format!("cx.set_private(o, k, n, {j})"))
        } else {
            ("cx.index(o, k)".into(), "cx.set_index(o, k, n)".into())
        };
        let g = self.q(&g);
        let old = self.q(&format!("cx.numeric({g})"));
        let w = self.q(&w);
        format!("{{ let (o, k) = ({o}, {k}); let old = {old}; {new} {w}; {result} }}")
    }

    fn assignment(&mut self, a: &AssignmentExpression<'a>) -> Ex {
        if a.operator == AssignmentOperator::Assign {
            let name = match &a.left {
                AssignmentTarget::AssignmentTargetIdentifier(i) => i.name.to_string(),
                _ => String::new(),
            };
            // The object and the key come before the value, which shows when
            // one of them writes what another reads: `a[--i] = a[i]`, or
            // `(p = q).a = p.b`.
            match &a.left {
                AssignmentTarget::StaticMemberExpression(m)
                    if !matches!(m.object, Expression::Super(_))
                        && (writes(&m.object) || writes(&a.right)) =>
                {
                    let o = self.expr(&m.object).v();
                    let (pre, o) = self.hold("o", &o, pauses(&a.right));
                    let v = self.named(&a.right, &name).v();
                    let (at, ic) = (self.atom(m.property.name.as_str()), self.ic());
                    let s = self.q(&format!("cx.set({o}, {at}, v, {ic})"));
                    return ex(format!("{{ {pre}let v = {v}; {s}; v }}"), Ty::Val);
                }
                AssignmentTarget::ComputedMemberExpression(m)
                    if !matches!(m.object, Expression::Super(_))
                        && (writes(&m.object)
                            || writes(&m.expression)
                            || writes(&a.right)) =>
                {
                    let pause = pauses(&m.expression) || pauses(&a.right);
                    let o = self.expr(&m.object).v();
                    let (p1, o) = self.hold("o", &o, pause);
                    let k = self.expr(&m.expression).v();
                    let (p2, k) = self.hold("k", &k, pause);
                    let v = self.named(&a.right, &name).v();
                    let s = self.q(&format!("cx.set_index({o}, {k}, v)"));
                    return ex(format!("{{ {p1}{p2}let v = {v}; {s}; v }}"), Ty::Val);
                }
                AssignmentTarget::PrivateFieldExpression(m)
                    if writes(&m.object) || writes(&a.right) =>
                {
                    let o = self.expr(&m.object).v();
                    let (pre, o) = self.hold("o", &o, pauses(&a.right));
                    let v = self.named(&a.right, &name).v();
                    let (k, ic) = (self.private(m.field.name.as_str()), self.ic());
                    let s = self.q(&format!("cx.set_private({o}, {k}, v, {ic})"));
                    return ex(format!("{{ {pre}let v = {v}; {s}; v }}"), Ty::Val);
                }
                _ => {}
            }
            let v = self.named(&a.right, &name);
            let t = v.t;
            let v = v.v();
            if self.f.co {
                // The object of a member is read after the value, which only
                // shows when both have effects.
                let k = self.slot();
                let w = self.assign(&a.left, &format!("co.s({k})"));
                return ex(
                    format!("{{ {{ let v = {v}; co.set({k}, v); }} {w}; co.s({k}) }}"),
                    Ty::Val,
                );
            }
            let n = self.id();
            let w = self.assign(&a.left, &format!("a{n}"));
            return ex(
                format!("{{ let a{n} = {v}; {w}; a{n} }}"),
                if t == Ty::Str { Ty::Str } else { Ty::Val },
            );
        }
        // Where to read and write, evaluated once.
        let parts = self.super_target(&a.left);
        let (pre, get, set) = match &a.left {
            _ if parts.is_some() => parts.unwrap_or_default(),
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                let g = self.ident(id).v();
                let s = self.assign_id(id, "v");
                (String::new(), g, s)
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                let o = self.expr(&m.object).v();
                let (a, i, j) = (self.atom(m.property.name.as_str()), self.ic(), self.ic());
                let (pre, o) = self.hold("o", &o, false);
                let g = self.q(&format!("cx.get({o}, {a}, {i})"));
                let s = self.q(&format!("cx.set({o}, {a}, v, {j})"));
                (pre, g, s)
            }
            AssignmentTarget::ComputedMemberExpression(m) => {
                let o = self.expr(&m.object).v();
                let k = self.expr(&m.expression).v();
                let (p1, o) = self.hold("o", &o, false);
                let (p2, k) = self.hold("k", &k, false);
                let g = self.q(&format!("cx.index({o}, {k})"));
                let s = self.q(&format!("cx.set_index({o}, {k}, v)"));
                (p1 + &p2, g, s)
            }
            AssignmentTarget::PrivateFieldExpression(m) => {
                let o = self.expr(&m.object).v();
                let k = self.private(m.field.name.as_str());
                let (pre, o) = self.hold("o", &o, false);
                let (i, j) = (self.ic(), self.ic());
                let g = self.q(&format!("cx.private({o}, {k}, {i})"));
                let s = self.q(&format!("cx.set_private({o}, {k}, v, {j})"));
                (pre, g, s)
            }
            t => return self.todo("an assignment", t.span()),
        };
        if let Some(op) = a.operator.to_logical_operator() {
            let name = match &a.left {
                AssignmentTarget::AssignmentTargetIdentifier(i) => i.name.to_string(),
                _ => String::new(),
            };
            let r = self.named(&a.right, &name).v();
            let test = match op {
                LogicalOperator::And => "old.truthy()",
                LogicalOperator::Or => "!old.truthy()",
                LogicalOperator::Coalesce => "old.nullish()",
            };
            return ex(
                format!(
                    "{{ {pre}let old = {get}; if {test} {{ let v = {r}; {set}; v }} else {{ old }} }}"
                ),
                Ty::Val,
            );
        }
        let op = a
            .operator
            .to_binary_operator()
            .unwrap_or(BinaryOperator::Addition);
        let r = self.expr(&a.right);
        // The old value waits while the right side pauses.
        let (p, old) = self.hold("old", &get, pauses(&a.right));
        let e = if op == BinaryOperator::Addition {
            if r.t == Ty::Str {
                let r = r.v();
                ex(self.q(&format!("cx.plus(&[{old}, {r}])")), Ty::Str)
            } else {
                let r = r.v();
                ex(self.q(&format!("cx.add_values({old}, {r})")), Ty::Val)
            }
        } else if let (Some(n), false) = (operator(op), r.t == Ty::Num) {
            let r = r.v();
            ex(self.q(&format!("cx.arith({old}, {r}, {n})")), Ty::Val)
        } else if !quiet(&a.right) {
            // The old value becomes a number after the right side ran.
            let n = self.id();
            let (r, t) = raw(r);
            let x = self.q(&format!("cx.to_num({old})"));
            let y = self.as_num(ex(format!("r{n}"), t));
            let e = self.arith(op, &x, &y);
            ex(format!("{{ let r{n} = {r}; {} }}", e.s), e.t)
        } else {
            let x = self.q(&format!("cx.to_num({old})"));
            let y = self.as_num(r);
            self.arith(op, &x, &y)
        };
        let v = e.v();
        ex(format!("{{ {pre}{p}let v = {v}; {set}; v }}"), Ty::Val)
    }

    /// Keeps a value under a name, in the coroutine when it has to last.
    fn hold(&mut self, name: &str, v: &str, pause: bool) -> (String, String) {
        if self.f.co || pause {
            let k = self.slot();
            return (
                format!("{{ let v = {v}; co.set({k}, v); }} "),
                format!("co.s({k})"),
            );
        }
        (format!("let {name} = {v}; "), name.to_string())
    }

    fn object(&mut self, o: &ObjectExpression<'a>) -> Ex {
        // A literal with plain names has one shape.
        let mut names = Vec::new();
        let plain = o.properties.iter().all(|p| match p {
            ObjectPropertyKind::ObjectProperty(p) => match p
                .key
                .static_name()
                .and_then(|n| n.as_str().map(str::to_string))
            {
                Some(n) => {
                    let fits = n != "__proto__"
                        && !n.starts_with(|c: char| c.is_ascii_digit())
                        && !names.contains(&n);
                    names.push(n);
                    fits
                }
                _ => false,
            },
            _ => false,
        });
        if o.properties.is_empty() {
            return ex("V::Obj(cx.object())", Ty::Val);
        }
        if plain
            && !(self.f.co
                && o.properties.iter().any(
                    |p| matches!(p, ObjectPropertyKind::ObjectProperty(p) if pauses(&p.value)),
                ))
        {
            let mut values = Vec::new();
            for (p, n) in o.properties.iter().zip(&names) {
                if let ObjectPropertyKind::ObjectProperty(p) = p {
                    values.push(self.named(&p.value, n).v());
                }
            }
            let atoms: Vec<String> = names.iter().map(|n| format!("&{}", self.name(n))).collect();
            self.shapes += 1;
            return ex(
                format!(
                    "cx.literal(m, {}, &[{}], &[{}])",
                    self.shapes - 1,
                    atoms.join(", "),
                    values.join(", ")
                ),
                Ty::Val,
            );
        }
        let n = self.id();
        // How many properties are written here, for the object to have room.
        let own = o.properties.iter().filter(|p| !p.is_spread()).count();
        let (new, copied) = match o.properties.first() {
            Some(ObjectPropertyKind::SpreadProperty(e)) if !(self.f.co && pauses(&e.argument)) => {
                let v = self.expr(&e.argument).v();
                (self.q(&format!("cx.copied({v}, &[], {own})")), 1)
            }
            _ => (format!("cx.object_for({own})"), 0),
        };
        let (make, obj) = if self.f.co {
            let k = self.slot();
            (format!("co.set({k}, {new}); "), format!("co.s({k})"))
        } else {
            (format!("let o{n} = {new}; "), format!("o{n}"))
        };
        let mut s = format!("{{ {make}");
        for p in &o.properties {
            if let ObjectPropertyKind::MethodProperty(p) = p
                && uses_super(&p.value)
            {
                let h = p.span.start;
                let _ = write!(
                    s,
                    "let class{h} = cx.var(V::Undef); let proto{h} = cx.var({obj}); "
                );
            }
        }
        for p in o.properties.iter().skip(copied) {
            match p {
                ObjectPropertyKind::SpreadProperty(e) => {
                    let v = self.expr(&e.argument).v();
                    let q = self.q(&format!("cx.copy_props({obj}, v, &[])"));
                    let _ = write!(s, "{{ let v = {v}; {q}; }} ");
                }
                ObjectPropertyKind::ObjectProperty(p) => {
                    let name = p
                        .key
                        .static_name()
                        .and_then(|n| n.as_str().map(str::to_string))
                        .unwrap_or_default();
                    if name == "__proto__" {
                        let v = self.expr(&p.value).v();
                        let _ = write!(
                            s,
                            "{{ let v = {v}; if let V::Obj(o) = {obj} {{ cx.set_proto(o, v.obj()); }} }} "
                        );
                        continue;
                    }
                    let k = self.key(&p.key);
                    let v = self.named(&p.value, &name).v();
                    // A name has no effect, so it can come after the value.
                    let _ = if p.key.static_name().is_some() {
                        write!(
                            s,
                            "{{ let v = {v}; if let V::Obj(o) = {obj} {{ cx.define(o, {k}, v, 7); }} }} "
                        )
                    } else {
                        let nameless = match &p.value {
                            Expression::ArrowFunctionExpression(_) => true,
                            Expression::FunctionExpression(f) => f.id.is_none() && !f.generator,
                            _ => false,
                        };
                        let by_key = if nameless { "cx.name_by_key(v, k, \"\"); " } else { "" };
                        write!(
                            s,
                            "{{ let k = {k}; let v = {v}; {by_key}if let V::Obj(o) = {obj} {{ cx.define(o, k, v, 7); }} }} "
                        )
                    };
                }
                ObjectPropertyKind::MethodProperty(p) => {
                    let k = self.key(&p.key);
                    let name = p
                        .key
                        .static_name()
                        .and_then(|n| n.as_str().map(str::to_string))
                        .unwrap_or_default();
                    let home = uses_super(&p.value);
                    if home {
                        self.class.push((p.span.start, Vec::new()));
                    }
                    let f = self.func_expr(&p.value, &name, "Arrow");
                    if home {
                        self.class.pop();
                    }
                    let kind = match p.kind {
                        ObjectMethodKind::Method => 3,
                        ObjectMethodKind::Get => 4,
                        ObjectMethodKind::Set => 5,
                    };
                    let _ = write!(
                        s,
                        "{{ let k = {k}; let f = {f}; cx.method({obj}, k, f, {kind}); }} "
                    );
                }
            }
        }
        ex(format!("{s}{obj} }}"), Ty::Val)
    }

    fn template(&mut self, t: &TemplateLiteral<'a>) -> Ex {
        let exprs: Vec<&Expression<'a>> = t.expressions.iter().collect();
        let (pre, values) = self.operands(&exprs);
        let mut parts = Vec::new();
        // A value becomes text where it stands: its `toString` runs before the
        // next one is evaluated.
        let values: Vec<String> = values
            .into_iter()
            .enumerate()
            .map(|(i, v)| {
                let now = v.t == Ty::Val && !exprs[i + 1..].iter().all(|e| quiet(e));
                let v = v.v();
                if now { self.q(&format!("cx.concat(&[{v}])")) } else { v }
            })
            .collect();
        let mut values = values.into_iter();
        for q in &t.quasis {
            let text = q.value.cooked.and_then(|c| c.as_str()).unwrap_or("");
            if !text.is_empty() || t.quasis.len() == 1 {
                parts.push(format!("cx.lit(&{})", self.name(text)));
            }
            if let Some(v) = values.next() {
                parts.push(v);
            }
        }
        if parts.len() == 1 && t.expressions.is_empty() {
            return ex(parts.remove(0), Ty::Str);
        }
        let q = self.q(&format!("cx.concat(&[{}])", parts.join(", ")));
        Self::with(pre, ex(q, Ty::Str))
    }

    fn expr(&mut self, e: &Expression<'a>) -> Ex {
        // A table of constants is parsed: a module runs once, so there even a
        // small one, and elsewhere only one that would be a lot of code.
        if matches!(
            e,
            Expression::ArrayExpression(_) | Expression::ObjectExpression(_)
        ) && let Some((json, values)) = crate::data::json(e)
            && values >= if self.f.id == 0 { 8 } else { 64 }
        {
            let q = self.q(&format!("json_parse(cx, {})", rust_str(&json)));
            return ex(q, Ty::Val);
        }
        match e {
            Expression::BooleanLiteral(b) => ex(b.value.to_string(), Ty::Bool),
            Expression::NullLiteral(_) => ex("V::Null", Ty::Val),
            Expression::NumericLiteral(n) => ex(rust_num(n.value), Ty::Num),
            Expression::StringLiteral(s) => match s.value.as_str() {
                Some(t) => self.js_str(oxc_str_like::JsText(Some(t))),
                // Half of a surrogate pair: not text Rust can hold.
                None => {
                    let units: Vec<String> =
                        s.value.encode_utf16().map(|u| u.to_string()).collect();
                    ex(format!("cx.utf16(&[{}])", units.join(", ")), Ty::Str)
                }
            },
            Expression::BigIntLiteral(b) => {
                let e = format!("cx.bigint({})", rust_str(b.value.as_str()));
                ex(e, Ty::Val)
            }
            Expression::RegExpLiteral(r) => {
                let t = r.span.source_text(self.source);
                let end = t.rfind('/').unwrap_or(1).max(1);
                let (p, f) = (rust_str(&t[1..end]), rust_str(&t[end + 1..]));
                ex(self.q(&format!("cx.regex({p}, {f})")), Ty::Val)
            }
            Expression::TemplateLiteral(t) => self.template(t),
            Expression::Identifier(i) => self.ident(i),
            Expression::ThisExpression(_) => ex(self.this(), Ty::Val),
            Expression::ArrayExpression(a) => {
                let spread = a.elements.iter().any(|e| {
                    matches!(
                        e,
                        ArrayExpressionElement::SpreadElement(_)
                            | ArrayExpressionElement::Elision(_)
                    )
                });
                if spread {
                    let v = self.spread(a.elements.iter().map(|e| match e {
                        ArrayExpressionElement::SpreadElement(s) => (Some(&s.argument), true),
                        e => (e.as_expression(), false),
                    }));
                    return ex(format!("{{ let a = {v}; cx.array(a) }}"), Ty::Val);
                }
                let list: Vec<&Expression<'a>> = a
                    .elements
                    .iter()
                    .filter_map(|e| e.as_expression())
                    .collect();
                let (pre, l) = self.operands(&list);
                let l: Vec<String> = l.into_iter().map(Ex::v).collect();
                Self::with(
                    pre,
                    ex(format!("cx.array_of(&[{}])", l.join(", ")), Ty::Val),
                )
            }
            Expression::ObjectExpression(o) => self.object(o),
            Expression::ArrowFunctionExpression(_)
            | Expression::FunctionExpression(_)
            | Expression::ClassExpression(_) => self.named(e, ""),
            Expression::ParenthesizedExpression(p) => self.expr(&p.expression),
            Expression::SequenceExpression(s) => {
                let Some((last, first)) = s.expressions.split_last() else {
                    return ex("V::Undef", Ty::Val);
                };
                let mut out = String::from("{ ");
                let list: Vec<_> = first.iter().map(|e| (e, 0)).collect();
                let runs = self.with_runs(&list, false);
                out.push_str(runs.as_deref().unwrap_or_default());
                for e in if runs.is_some() { &[] } else { first } {
                    out.push_str(&self.effect(e));
                    out.push_str("; ");
                }
                let l = self.expr(last);
                ex(format!("{out}{} }}", l.s), l.t)
            }
            Expression::AssignmentExpression(a) => self.assignment(a),
            Expression::UpdateExpression(u) => self.update(u, true),
            Expression::BinaryExpression(b) => self.binary(b),
            Expression::LogicalExpression(l) => {
                let (a, b) = (self.expr(&l.left), self.expr(&l.right));
                if a.t == Ty::Bool && b.t == Ty::Bool && l.operator != LogicalOperator::Coalesce {
                    let op = if l.operator == LogicalOperator::And {
                        "&&"
                    } else {
                        "||"
                    };
                    return ex(format!("(({}) {op} ({}))", a.s, b.s), Ty::Bool);
                }
                let test = match l.operator {
                    LogicalOperator::And => "!l.truthy()",
                    LogicalOperator::Or => "l.truthy()",
                    LogicalOperator::Coalesce => "!l.nullish()",
                };
                ex(
                    format!(
                        "{{ let l = {}; if {test} {{ l }} else {{ {} }} }}",
                        a.v(),
                        b.v()
                    ),
                    Ty::Val,
                )
            }
            Expression::ConditionalExpression(c) => {
                let t = self.cond(&c.test);
                let (a, b) = (self.expr(&c.consequent), self.expr(&c.alternate));
                if a.t == b.t {
                    return ex(format!("(if {t} {{ {} }} else {{ {} }})", a.s, b.s), a.t);
                }
                ex(
                    format!("(if {t} {{ {} }} else {{ {} }})", a.v(), b.v()),
                    Ty::Val,
                )
            }
            Expression::UnaryExpression(u) => self.unary(u),
            Expression::CallExpression(c) => self.call(c),
            Expression::ChainExpression(c) => {
                let inner = match &c.expression {
                    ChainElement::CallExpression(c) => self.call(c),
                    e => match e.as_member_expression() {
                        Some(
                            MemberExpression::StaticMemberExpression(_)
                            | MemberExpression::ComputedMemberExpression(_)
                            | MemberExpression::PrivateFieldExpression(_),
                        ) => self.chain_member(e),
                        None => self.todo("a chain", c.span),
                    },
                };
                // Rust finds the innermost label, as a chain means its own.
                ex(format!("'chain: {{ {} }}", inner.v()), Ty::Val)
            }
            Expression::NewExpression(n) => {
                let c = self.expr(&n.callee).v();
                if self.f.co
                    && n.arguments
                        .iter()
                        .any(|a| a.as_expression().is_some_and(pauses))
                {
                    let k = self.slot();
                    let (pre, a) = self.args(&n.arguments);
                    let q = self.q(&format!("cx.construct(co.s({k}), {a})"));
                    return ex(
                        format!("{{ {{ let c = {c}; co.set({k}, c); }} {pre}{q} }}"),
                        Ty::Val,
                    );
                }
                let (_, a) = self.args(&n.arguments);
                ex(self.q(&format!("cx.construct({c}, {a})")), Ty::Val)
            }
            Expression::NewTarget(_) => {
                let r = self.receiver();
                ex(self.capture(Cap::Target(r)), Ty::Val)
            }
            Expression::AwaitExpression(a) => {
                let v = self.expr(&a.argument).v();
                ex(self.q(&format!("co.wait(cx, {v}).await")), Ty::Val)
            }
            Expression::YieldExpression(y) => self.yield_expr(y),
            Expression::TaggedTemplateExpression(t) => {
                let (f, this) = match &t.tag {
                    Expression::StaticMemberExpression(m) => {
                        let o = self.expr(&m.object).v();
                        let (a, ic) = (self.atom(m.property.name.as_str()), self.ic());
                        (
                            format!(
                                "{{ o = {o}; {} }}",
                                self.q(&format!("cx.get(o, {a}, {ic})"))
                            ),
                            "o",
                        )
                    }
                    e => (self.expr(e).v(), "V::Undef"),
                };
                let mut cooked = Vec::new();
                let mut raw = Vec::new();
                for q in &t.quasi.quasis {
                    cooked.push(match q.value.cooked.and_then(|c| c.as_str()) {
                        Some(s) => format!("cx.lit(&{})", self.name(s)),
                        None => "V::Undef".into(),
                    });
                    raw.push(format!("cx.lit(&{})", self.name(q.value.raw.as_str())));
                }
                let slot = self.a.vars;
                self.a.vars += 1;
                let mut args = vec!["t".to_string()];
                for e in &t.quasi.expressions {
                    args.push(self.expr(e).v());
                }
                let call = self.q(&format!("cx.call(f, {this}, &[{}])", args.join(", ")));
                ex(
                    format!(
                        "{{ let mut o = V::Undef; let f = {f}; let t = match m.v({slot}) {{ V::Undef => {{ let t = cx.template(&[{}], &[{}]); m.s({slot}, t); t }} t => t }}; {call} }}",
                        cooked.join(", "),
                        raw.join(", ")
                    ),
                    Ty::Val,
                )
            }
            Expression::ImportExpression(i) => {
                let v = match &i.source {
                    Expression::StringLiteral(s) => s.value.as_str().map(str::to_string),
                    Expression::TemplateLiteral(t) if t.expressions.is_empty() => t
                        .quasis
                        .first()
                        .and_then(|q| q.value.cooked)
                        .and_then(|c| c.as_str())
                        .map(str::to_string),
                    _ => None,
                };
                let v = match v.and_then(|v| crate::site::resolve(&self.url, &v)) {
                    Some(url) => format!("cx.lit(&{})", self.name(&format!("/{url}"))),
                    None => self.expr(&i.source).v(),
                };
                ex(self.q(&format!("cx.import({v})")), Ty::Val)
            }
            Expression::ImportMeta(_) => {
                let u = self.name(&format!("/{}", self.url));
                ex(format!("cx.import_meta(&{u})"), Ty::Val)
            }
            Expression::PrivateInExpression(p) => {
                let k = self.private(p.left.name.as_str());
                let o = self.expr(&p.right).v();
                ex(self.q(&format!("cx.has_in({k}, {o})")), Ty::Bool)
            }
            e if e.is_member_expression() => self.member(e),
            e => self.todo("an expression", e.span()),
        }
    }

    fn chain_member(&mut self, e: &ChainElement<'a>) -> Ex {
        // The same as `member`, whose cases take the boxes inside.
        match e {
            ChainElement::StaticMemberExpression(m) => {
                let o = self.expr(&m.object).v();
                let (a, ic) = (self.atom(m.property.name.as_str()), self.ic());
                let q = self.q(&format!("cx.get(o, {a}, {ic})"));
                let stop = if m.optional {
                    "if o.nullish() { break 'chain V::Undef; } "
                } else {
                    ""
                };
                ex(format!("{{ let o = {o}; {stop}{q} }}"), Ty::Val)
            }
            ChainElement::ComputedMemberExpression(m) => {
                let o = self.expr(&m.object).v();
                let k = self.expr(&m.expression).v();
                let q = self.q(&format!("cx.index(o, {k})"));
                let stop = if m.optional {
                    "if o.nullish() { break 'chain V::Undef; } "
                } else {
                    ""
                };
                ex(format!("{{ let o = {o}; {stop}{q} }}"), Ty::Val)
            }
            ChainElement::PrivateFieldExpression(m) => {
                let o = self.expr(&m.object).v();
                let k = self.private(m.field.name.as_str());
                let q = { let ic = self.ic(); self.q(&format!("cx.private(o, {k}, {ic})")) };
                let stop = if m.optional {
                    "if o.nullish() { break 'chain V::Undef; } "
                } else {
                    ""
                };
                ex(format!("{{ let o = {o}; {stop}{q} }}"), Ty::Val)
            }
            e => self.todo("a chain", e.span()),
        }
    }

    fn yield_expr(&mut self, y: &YieldExpression<'a>) -> Ex {
        let v = match &y.argument {
            Some(e) => self.expr(e).v(),
            None => "V::Undef".into(),
        };
        let back = self.give_back("v");
        if y.delegate {
            let k = self.slot();
            let it = if self.f.is_async {
                format!("cx.delegate_iter({v})")
            } else {
                format!("cx.sync_iter({v})")
            };
            let it = self.q(&it);
            let (it, sync) = if self.f.is_async {
                (format!("{{ let (it, s) = {it}; sync = s; it }}"), "let sync; ")
            } else {
                (it, "")
            };
            let given = self.give_back("v");
            let call = self.q(&format!("cx.delegate(co.s({k}), how)"));
            let step = if self.f.is_async {
                let r = self.q("co.wait(cx, r).await");
                let answer = self.q("cx.answered(r)");
                let last = self.q("co.wait(cx, v).await");
                // What a sync iterable gives is awaited.
                let value = self.q(&format!("co.wait(cx, v).await.inspect_err(|_| {{ if ended.is_none() && !done {{ let e = cx.caught(); let _ = cx.iter_return(co.s({k})); cx.exc.set(e); }} }})"));
                // Async-from-sync first unwraps the value, then the generator
                // awaits the resulting iterator record (a separate promise job).
                let record = self.q("co.wait(cx, cx.iter_result(v, done)).await");
                format!(
                    "let Some(r) = {call} else {{ let v = ended.unwrap_or(V::Undef); let v = {last}; {given} }}; let r = if sync {{ r }} else {{ {r} }}; let (v, done) = {answer}; let (v, done) = if sync {{ let v = {value}; let r = {record}; {answer} }} else {{ (v, done) }};"
                )
            } else {
                // A generator that goes on needs no object for its answer.
                let next = self.q(&format!("cx.delegated(co.s({k}), x)"));
                let answer = self.q("cx.answered(r)");
                format!(
                    "let (v, done) = match how {{ Ok(Ok(x)) => {next}, how => {{ let Some(r) = {call} else {{ let v = ended.unwrap_or(V::Undef); {given} }}; {answer} }} }};"
                )
            };
            // An async generator that is to return awaits the value first.
            let returned = if self.f.is_async {
                let value = self.q("co.wait(cx, v).await");
                format!(" if let Err(v) = how {{ how = Err({value}); }}")
            } else {
                String::new()
            };
            return ex(
                format!(
                    "{{ {sync}{{ let i = {it}; co.set({k}, i); }} let mut how = Ok(Ok(V::Undef)); loop {{ let ended = match how {{ Err(v) => Some(v), _ => None }}; {step} if done {{ if ended.is_some() {{ {given} }} break v; }} how = co.give(cx, v).await;{returned} }} }}"
                ),
                Ty::Val,
            );
        }
        // An async generator awaits what it yields, and a rejection is thrown
        // at the `yield`.
        let v = if self.f.is_async {
            self.q(&format!("co.wait(cx, {v}).await"))
        } else {
            v
        };
        let sent = self.q("r");
        // An async generator that is to return awaits the value where it waits.
        let back = if self.f.is_async {
            let v = self.q("co.wait(cx, v).await");
            format!("let v = {v}; {back}")
        } else {
            back
        };
        ex(
            format!("(match co.give(cx, {v}).await {{ Ok(r) => {sent}, Err(v) => {{ {back} }} }})"),
            Ty::Val,
        )
    }

    fn unary(&mut self, u: &UnaryExpression<'a>) -> Ex {
        match u.operator {
            UnaryOperator::LogicalNot => ex(format!("(!({}))", self.cond(&u.argument)), Ty::Bool),
            UnaryOperator::Typeof => {
                let t = self.type_of(&u.argument);
                ex(format!("cx.str({t})"), Ty::Str)
            }
            UnaryOperator::Void => {
                let e = self.effect(&u.argument);
                ex(format!("{{ {e}; V::Undef }}"), Ty::Val)
            }
            // Both may be given a BigInt when the type is not known.
            UnaryOperator::UnaryNegation => {
                let a = self.expr(&u.argument);
                if a.t == Ty::Num {
                    return ex(format!("(-({}))", a.s), Ty::Num);
                }
                let a = a.v();
                ex(self.q(&format!("cx.negate({a})")), Ty::Val)
            }
            UnaryOperator::UnaryPlus => ex(self.num(&u.argument), Ty::Num),
            UnaryOperator::BitwiseNot => {
                let a = self.expr(&u.argument);
                if a.t == Ty::Num {
                    return ex(
                        format!("((!krate_js_rt::ops::to_int32({})) as f64)", a.s),
                        Ty::Num,
                    );
                }
                let a = a.v();
                ex(self.q(&format!("cx.bit_not({a})")), Ty::Val)
            }
            UnaryOperator::Delete => {
                let mut arg = &u.argument;
                while let Expression::ParenthesizedExpression(p) = arg {
                    arg = &p.expression;
                }
                let (o, k) = match arg {
                    Expression::StaticMemberExpression(m) => {
                        let o = self.expr(&m.object).v();
                        (
                            o,
                            format!("cx.lit(&{})", self.name(m.property.name.as_str())),
                        )
                    }
                    Expression::ComputedMemberExpression(m) => {
                        (self.expr(&m.object).v(), self.expr(&m.expression).v())
                    }
                    _ => {
                        let value = self.expr(arg).v();
                        return ex(format!("{{ let _ = {value}; true }}"), Ty::Bool);
                    }
                };
                ex(self.q(&format!("cx.delete_strict({o}, {k})")), Ty::Bool)
            }
        }
    }
}

/// Whether the Rust of an expression is a text of the module.
fn literal(s: &str) -> bool {
    s.strip_prefix("cx.lit(&A[")
        .and_then(|s| s.strip_suffix("])"))
        .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether nothing runs after `s` in its block.
fn leaves(s: &Statement<'_>) -> bool {
    match s {
        Statement::BreakStatement(_)
        | Statement::ContinueStatement(_)
        | Statement::ReturnStatement(_)
        | Statement::ThrowStatement(_) => true,
        Statement::BlockStatement(b) => b.body.last().is_some_and(leaves),
        Statement::IfStatement(i) => {
            leaves(&i.consequent) && i.alternate.as_ref().is_some_and(leaves)
        }
        _ => false,
    }
}

/// The Rust of a function that does not pause. `d` has the code and takes what
/// the code uses, each value in registers; `f` is `d` for a call by name, with
/// the arguments as a list that the optimizer takes apart; `c` is `d` for a
/// call through a value.
fn forms(fid: usize, body: &str) -> String {
    // The parameters in order; `args` alone is for the rest and `arguments`.
    let mut code = String::with_capacity(body.len());
    let mut count = 0;
    let mut left = body;
    while let Some(at) = left.find("arg(args, ") {
        let (before, from) = left.split_at(at);
        let number = &from["arg(args, ".len()..];
        code.push_str(before);
        match number.split_once(')') {
            Some((n, rest)) if n.parse::<usize>().is_ok_and(|n| n < 8) => {
                let n: usize = n.parse().unwrap_or(0);
                count = count.max(n + 1);
                let _ = write!(code, "p{n}.v()");
                left = rest;
            }
            _ => {
                code.push_str("arg(args, ");
                left = number;
            }
        }
    }
    code.push_str(left);
    let (list, env, this) = (
        code.contains("args"),
        code.contains("env"),
        code.contains("this"),
    );
    if list {
        code = body.to_string();
        count = 0;
    }
    let mut params = String::from("cx: Cx<'g>");
    let mut named = String::from("cx");
    let mut called = String::from("cx");
    let mut add = |p: &str, f: &str, c: &str| {
        let _ = write!(params, ", {p}");
        let _ = write!(named, ", {f}");
        let _ = write!(called, ", {c}");
    };
    if env {
        add("env: &[V<'g>]", "env", "me.env()");
    }
    if this {
        add("this: In<'g>", "In::of(this)", "this");
    }
    if list {
        add("args: &[V<'g>]", "args", "args");
    }
    for i in 0..count {
        let a = format!("In::of(arg(args, {i}))");
        add(&format!("p{i}: In<'g>"), &a, &a);
    }
    let own = if this { "let this = this.v();\n" } else { "" };
    format!(
        "fn d{fid}<'g>({params}) -> Out<'g> {{ out(move || {{\n{own}{code}\n}}) }}\n\
         #[inline(always)]\n\
         fn f{fid}<'g>(cx: Cx<'g>, env: &[V<'g>], this: V<'g>, args: &[V<'g>]) -> R<'g> {{ d{fid}({named}).r() }}\n\
         fn c{fid}<'g>(cx: Cx<'g>, me: &'g Obj<'g>, this: In<'g>, args: &[V<'g>]) -> Out<'g> {{ d{fid}({called}) }}\n"
    )
}

fn pattern_name(p: &BindingPattern<'_>) -> String {
    match p {
        BindingPattern::BindingIdentifier(i) => i.name.to_string(),
        _ => String::new(),
    }
}

mod oxc_str_like {
    pub struct JsText<'t>(pub Option<&'t str>);
}

/// The names a module exports, before any module is written.
pub fn exports(program: &Program<'_>, s: &Scoping, path: String) -> Exports {
    let a = analyze(program, s);
    let mut out = Exports {
        path,
        names: BTreeMap::new(),
    };
    for (name, sym) in &a.exports {
        let d = &a.syms[sym];
        if let Some(Store::Module(slot)) = a.stores.get(sym) {
            let direct = d
                .direct
                .and_then(|s| a.at.get(&s))
                .filter(|f| a.fns[**f].captures.is_empty() && !a.fns[**f].target);
            out.names.insert(
                name.clone(),
                Export {
                    slot: *slot,
                    direct: direct.map(|f| format!("f{f}")),
                },
            );
        }
    }
    if a.default_expr {
        out.names.insert(
            "default".into(),
            Export {
                slot: a.vars,
                direct: None,
            },
        );
    }
    out
}

/// Writes one module. `links` has the exports of every module by URL, `url`
/// without its first slash.
pub fn compile<'a>(
    program: &Program<'a>,
    s: &Scoping,
    source: &'a str,
    url: &str,
    links: &HashMap<String, Exports>,
) -> Output {
    compile_with(program, s, source, url, links, None)
}

/// The same, with direct code for the functions of the runtime in `names`.
pub fn compile_with<'a>(
    program: &Program<'a>,
    s: &Scoping,
    source: &'a str,
    url: &str,
    links: &HashMap<String, Exports>,
    names: Option<&Names>,
) -> Output {
    let mut a = analyze(program, s);
    if a.default_expr {
        a.vars += 1;
    }
    let mut c = Compiler {
        script: program.source_type.is_script(),
        s,
        a,
        source,
        url: url.to_string(),
        names: Vec::new(),
        name_ids: HashMap::new(),
        ics: 0,
        shapes: 0,
        runs: Default::default(),
        out: String::new(),
        count: 0,
        f: Fun {
            id: 0,
            co: false,
            is_async: false,
            generator: false,
            slots: 0,
            sym_slots: HashMap::new(),
            env: HashMap::new(),
            ctl: Vec::new(),
            this: "V::Undef".into(),
        },
        links,
        unsupported: Vec::new(),
        without: Vec::new(),
        direct: 0,
        class: Vec::new(),
        statics: Default::default(),
        ports: HashMap::new(),
        types: Types::default(),
        methods: HashMap::new(),
    };
    let direct = names.map(|n| c.choose_ports(program, n));
    c.methods = callbacks::methods(program, &c.a);
    // What is in a function that Rust has in its place is not compiled.
    let (a, ports) = (&c.a, &c.ports);
    c.methods.retain(|_, f| {
        let around = std::iter::successors(Some(*f), |f| (*f != 0).then(|| a.fns[*f].parent));
        !around.into_iter().any(|f| matches!(ports.get(&f), Some(Port::Whole(_))))
    });
    c.a.by_name.extend(c.methods.values());
    // Ports call and set what no source shows.
    if c.ports.is_empty() && direct.is_none() {
        c.types = infer(program, s, &c.a);
    }
    let slots: BTreeMap<String, usize> = links
        .get(url)
        .map(|e| e.names.iter().map(|(n, e)| (n.clone(), e.slot)).collect())
        .unwrap_or_default();
    let mut hoist = String::new();
    // Variables of the module that may be read before their declarations.
    for (id, d) in &c.a.syms {
        if d.early && let Some(Store::Module(i)) = c.a.stores.get(id) {
            let _ = writeln!(hoist, "m.s({i}, V::Empty);");
        }
    }
    for st in &program.body {
        let f = match st {
            Statement::FunctionDeclaration(f) => f,
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::FunctionDeclaration(f) => f,
                _ => continue,
            },
            _ => continue,
        };
        let Some(id) = &f.id else { continue };
        let value =
            c.a.syms
                .get(&id.symbol_id())
                .is_none_or(|s| s.as_value || s.written)
                // Generators need the function's own prototype on every call.
                || f.generator
                || c.a.at.get(&f.span).is_some_and(|f| c.a.fns[*f].target);
        let e = c.func_expr(f, "", "Function");
        // Functions that are only called need no object.
        if value {
            let w = c.write_sym(id.symbol_id(), &e);
            let _ = writeln!(hoist, "{w};");
        }
    }
    let mut body = String::new();
    if let Some(scope) = program.scope_id.get() {
        body.push_str(&c.declare_scope(scope, &[]));
    }
    body.push_str(&c.stmts(&program.body));
    let deps: Vec<String> = program
        .body
        .iter()
        .filter_map(|s| match s {
            Statement::ImportDeclaration(d) => Some(&d.source),
            Statement::ExportFromDeclaration(d) => Some(&d.source),
            Statement::ExportAllDeclaration(d) => Some(&d.source),
            _ => None,
        })
        .filter_map(|s| crate::site::resolve(url, &s.value.display().to_string()))
        .filter_map(|u| links.get(&u).map(|l| format!("&{}::MOD", l.path)))
        .collect();
    let mut code = String::from("use krate_js_rt::gen_prelude::*;\n");
    let n = c.names.len();
    let ends = c.names.iter().scan(0, |at, name| {
        *at += name.len();
        Some(*at)
    });
    let ends: Vec<usize> = ends.collect();
    let _ = writeln!(
        code,
        "static A: [Lit; {n}] = [const {{ Lit::new() }}; {n}];"
    );
    let _ = writeln!(
        code,
        "static I: [Ic; {0}] = [const {{ Ic::new() }}; {0}];",
        c.ics
    );
    let _ = writeln!(
        code,
        "pub static MOD: ModInfo = ModInfo {{ url: {}, id: std::sync::atomic::AtomicU32::new(0), vars: {}, shapes: {}, names: NameList {{ text: {}, ends: &{:?} }}, lits: &A, exports: &{:?}, deps: &[{}], hoist, run, direct: {} }};",
        rust_str(&format!("/{url}")),
        c.a.vars,
        c.shapes,
        rust_str(&c.names.concat()),
        ends,
        slots.iter().collect::<Vec<_>>(),
        deps.join(", "),
        direct.as_deref().unwrap_or("None")
    );
    let _ = writeln!(
        code,
        "fn hoist<'g>(cx: Cx<'g>) -> R<'g, ()> {{\nlet m = cx.module(&MOD);\n{hoist}Ok(())\n}}"
    );
    let _ = writeln!(
        code,
        "fn run<'g>(cx: Cx<'g>, env: &[V<'g>], this: V<'g>, args: &[V<'g>]) -> R<'g> {{\nlet m = cx.module(&MOD);\n{body}Ok(V::Undef)\n}}"
    );
    code.push_str(&c.runs.1);
    code.push_str(&c.out);
    // Other modules may call these.
    if let Some(l) = links.get(url) {
        for e in l.names.values() {
            if let Some(d) = &e.direct {
                code = code.replace(&format!("\nfn {d}<'g>("), &format!("\npub fn {d}<'g>("));
            }
        }
    }
    Output {
        code,
        unsupported: c.unsupported,
        functions: c.a.fns.len(),
        direct: c.direct,
        without: c.without,
    }
}
