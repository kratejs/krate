//! Finds reads and writes of properties that follow one another with nothing
//! between them that a script could notice, for `krate_js_rt::runs` to do at
//! once: what a constructor sets, what is copied from one object to another,
//! and what a pattern takes out of an object.

use super::*;

/// More objects than the runtime takes, or more values and names than their
/// numbers can say, and the run ends.
const OBJECTS: usize = 4;
const STEPS: usize = 120;
const NAMES: usize = 60_000;

#[derive(Clone, Copy)]
enum From<'b> {
    /// One of the values.
    Value(usize),
    /// What the step before wrote.
    Last,
    Read(usize, &'b str),
}

#[derive(Default)]
struct Steps<'b, 'a> {
    /// Each with the variable it is, or `this`.
    objects: Vec<(Option<SymbolId>, &'b Expression<'a>)>,
    values: Vec<&'b Expression<'a>>,
    steps: Vec<(usize, &'b str, From<'b>)>,
    /// What it was made from.
    whole: Vec<(&'b Expression<'a>, u32)>,
}

impl Steps<'_, '_> {
    /// Whether it is cheaper than one step after the other, in instructions as
    /// counted: a run takes 150 and 10 for each step, a write 50, a read before
    /// it 30, and a write to `this`, which mostly adds a property, 100.
    fn pays(&self) -> bool {
        let one = |(to, _, from): &(usize, &str, From<'_>)| {
            let write = if self.objects[*to].0.is_none() {
                100
            } else {
                50
            };
            write
                + if matches!(from, From::Read(..)) {
                    30
                } else {
                    0
                }
                - 10
        };
        self.steps.iter().map(one).sum::<i32>() > 150
    }
}

/// So many reads of a pattern pay for a run.
const READS: usize = 8;

enum Piece<'b, 'a> {
    One(&'b Expression<'a>, u32),
    Run(Steps<'b, 'a>),
}

/// Expressions of which only the effects count, each with where the statement
/// starts that it is in.
type List<'b, 'a> = Vec<(&'b Expression<'a>, u32)>;

fn flat<'b, 'a>(e: &'b Expression<'a>, at: u32, out: &mut List<'b, 'a>) {
    match e.without_parentheses() {
        Expression::SequenceExpression(s) => s.expressions.iter().for_each(|e| flat(e, at, out)),
        e => out.push((e, at)),
    }
}

impl<'a> Compiler<'_, 'a> {
    /// A variable that always gives the same while a run lasts, also when a
    /// setter changes what it can reach.
    fn steady(&self, id: &IdentifierReference<'a>) -> Option<SymbolId> {
        let sym = self.s.get_reference(id.reference_id()).symbol_id()?;
        let data = self.a.syms.get(&sym)?;
        let own = matches!(self.a.stores.get(&sym), Some(Store::Local));
        (data.import.is_none() && !data.early && (own || !data.written)).then_some(sym)
    }

    /// `this` can be read without a question.
    fn has_this(&self) -> bool {
        let mut f = self.f.id;
        while f != 0 && self.a.fns[f].arrow {
            f = self.a.fns[f].parent;
        }
        f != 0 && !self.a.fns[f].derived
    }

    /// Says what an object of a run is, when it can be one.
    fn holder(&self, e: &Expression<'a>) -> Option<Option<SymbolId>> {
        match e.without_parentheses() {
            Expression::ThisExpression(_) if self.has_this() => Some(None),
            Expression::Identifier(id) => self.steady(id).map(Some),
            _ => None,
        }
    }

    /// Making the value has no effect and gives the same, or something as new,
    /// at any moment of a run.
    fn quiet(&self, e: &Expression<'a>) -> bool {
        match e.without_parentheses() {
            Expression::NumericLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::FunctionExpression(_)
            | Expression::ArrowFunctionExpression(_) => true,
            Expression::ThisExpression(_) => self.has_this(),
            Expression::Identifier(id) => {
                let free = self
                    .s
                    .get_reference(id.reference_id())
                    .symbol_id()
                    .is_none();
                (free && id.name == "undefined") || self.steady(id).is_some()
            }
            Expression::UnaryExpression(u) => {
                let known = matches!(
                    u.argument,
                    Expression::NumericLiteral(_) | Expression::BooleanLiteral(_)
                );
                known && u.operator != UnaryOperator::Delete
            }
            Expression::ArrayExpression(a) => {
                let quiet = |e: &ArrayExpressionElement<'a>| {
                    e.as_expression().is_some_and(|e| self.quiet(e))
                };
                a.elements.iter().all(quiet)
            }
            Expression::ObjectExpression(o) => o.properties.iter().all(|p| match p {
                ObjectPropertyKind::ObjectProperty(p) => {
                    let named = p
                        .key
                        .static_name()
                        .is_some_and(|n| n.as_str() != Some("__proto__"));
                    named && self.quiet(&p.value)
                }
                _ => false,
            }),
            _ => false,
        }
    }

    /// Puts what `e` does at the end of the run, when it can be there.
    fn join<'b>(&self, run: &mut Steps<'b, 'a>, e: &'b Expression<'a>, at: u32) -> bool {
        // `a.x = b.y = v` writes from the right to the left.
        let mut targets = Vec::new();
        let mut from = e.without_parentheses();
        while let Expression::AssignmentExpression(a) = from
            && a.operator == AssignmentOperator::Assign
            && let AssignmentTarget::StaticMemberExpression(m) = &a.left
            && !m.optional
            && m.property.name != "length"
            && let Some(o) = self.holder(&m.object)
        {
            targets.push((o, &m.object, m.property.name.as_str()));
            from = a.right.without_parentheses();
        }
        if targets.is_empty() || run.steps.len() + targets.len() > STEPS {
            return false;
        }
        let read = match from {
            Expression::StaticMemberExpression(m) if !m.optional && m.property.name != "length" => {
                let o = self.holder(&m.object);
                o.map(|o| (o, &m.object, m.property.name.as_str()))
            }
            _ => None,
        };
        if read.is_none() && !self.quiet(from) {
            return false;
        }
        let mut objects = run.objects.clone();
        let mut number = |o: (Option<SymbolId>, &'b Expression<'a>)| {
            let i = objects.iter().position(|x| x.0 == o.0);
            i.unwrap_or_else(|| {
                objects.push(o);
                objects.len() - 1
            })
        };
        let mut value = match read {
            Some((o, e, name)) => From::Read(number((o, e)), name),
            None => From::Value(run.values.len()),
        };
        let mut steps = Vec::new();
        for (o, e, name) in targets.into_iter().rev() {
            steps.push((number((o, e)), name, value));
            value = From::Last;
        }
        if objects.len() > OBJECTS {
            return false;
        }
        if read.is_none() {
            run.values.push(from);
        }
        run.objects = objects;
        run.steps.append(&mut steps);
        run.whole.push((e, at));
        true
    }

    fn pieces<'b>(&self, list: List<'b, 'a>) -> Vec<Piece<'b, 'a>> {
        let mut out = Vec::new();
        let mut run = Steps::default();
        let end = |run: &mut Steps<'b, 'a>, out: &mut Vec<Piece<'b, 'a>>| {
            let run = std::mem::take(run);
            match run.pays() {
                false => out.extend(run.whole.iter().map(|w| Piece::One(w.0, w.1))),
                true => out.push(Piece::Run(run)),
            }
        };
        for (e, at) in list {
            if self.names.len() < NAMES && self.join(&mut run, e, at) {
                continue;
            }
            end(&mut run, &mut out);
            if self.names.len() >= NAMES || !self.join(&mut run, e, at) {
                out.push(Piece::One(e, at));
            }
        }
        end(&mut run, &mut out);
        out
    }

    /// The place of a run, and the static that says what it does.
    fn place_run(&mut self, steps: &str, count: usize) -> usize {
        let site = self.runs.0;
        let _ = writeln!(
            self.runs.1,
            "static R{site}: Run = Run {{ lits: &A, ics: &I, first: {}, steps: &[{steps}] }};",
            self.ics
        );
        self.runs.0 += 1;
        self.ics += count * 2;
        site
    }

    fn write_run(&mut self, run: &Steps<'_, 'a>) -> String {
        let objects: Vec<_> = run.objects.iter().map(|o| self.expr(o.1).v()).collect();
        let values: Vec<_> = run.values.iter().map(|e| self.kept(e)).collect();
        let mut steps = String::new();
        for (to, name, from) in &run.steps {
            let (from, read) = match from {
                From::Value(i) => ("VALUE".to_string(), *i),
                From::Last => ("LAST".to_string(), 0),
                From::Read(o, name) => (o.to_string(), self.name_id(name)),
            };
            let _ = write!(
                steps,
                "Step({to}, {}, {from}, {read}), ",
                self.name_id(name)
            );
        }
        let site = self.place_run(&steps, run.steps.len());
        let (objects, values) = (objects.join(", "), values.join(", "));
        self.q(&format!(
            "cx.run_steps(m, {site}, &R{site}, &[{objects}], &[{values}])"
        ))
    }

    /// A value as a slot keeps it. That of a literal is known when the code is
    /// compiled; making others takes too much room to be here.
    fn kept(&mut self, e: &Expression<'a>) -> String {
        let known = matches!(
            e.without_parentheses(),
            Expression::NumericLiteral(_)
                | Expression::BooleanLiteral(_)
                | Expression::NullLiteral(_)
                | Expression::UnaryExpression(_)
        );
        let v = self.named(e, "").v();
        if known || v == "V::Undef" {
            format!("Slot::of({v})")
        } else {
            format!("to_slot({v})")
        }
    }

    /// The effects of expressions one after the other, or `None` when there is
    /// no run in them.
    pub(super) fn with_runs(
        &mut self,
        list: &[(&Expression<'a>, u32)],
        marks: bool,
    ) -> Option<String> {
        let mut all = Vec::new();
        list.iter().for_each(|(e, at)| flat(e, *at, &mut all));
        let pieces = self.pieces(all);
        if !pieces.iter().any(|p| matches!(p, Piece::Run(_))) {
            return None;
        }
        let mut out = String::new();
        for p in &pieces {
            let (at, s) = match p {
                Piece::One(e, at) => (*at, self.effect(e)),
                Piece::Run(r) => (r.whole[0].1, self.write_run(r)),
            };
            if marks {
                out.push_str(&Self::mark(at));
            }
            let _ = writeln!(out, "{s};");
        }
        Some(out)
    }

    /// Statements one after the other.
    pub(super) fn stmts(&mut self, body: &[Statement<'a>]) -> String {
        let mut out = String::new();
        let same = |a: &Statement<'a>, b: &Statement<'a>| {
            matches!(a, Statement::ExpressionStatement(_))
                && matches!(b, Statement::ExpressionStatement(_))
        };
        for part in body.chunk_by(same) {
            let list: Vec<_> = part
                .iter()
                .filter_map(|s| match s {
                    Statement::ExpressionStatement(e) => Some((&e.expression, e.span.start)),
                    _ => None,
                })
                .collect();
            if let Some(s) = self.with_runs(&list, true) {
                out.push_str(&s);
                continue;
            }
            for s in part {
                out.push_str(&self.stmt(s));
            }
        }
        out
    }

    /// Reads the names a pattern takes out of `d` at once. The names of the
    /// Rust variables that have them, when the pattern allows it: nothing it
    /// does between the reads may have effects.
    pub(super) fn read_run(
        &mut self,
        d: &str,
        names: &[Option<&str>],
        quiet: bool,
        out: &mut String,
    ) -> Option<Vec<String>> {
        let names: Vec<&str> = names.iter().copied().collect::<Option<_>>()?;
        if !quiet
            || !(READS..=STEPS).contains(&names.len())
            || names.contains(&"length")
            || self.names.len() >= NAMES
        {
            return None;
        }
        let ids: Vec<_> = names.iter().map(|n| self.name_id(n)).collect();
        let steps: String = ids
            .iter()
            .map(|i| format!("Step(RESULT, 0, 0, {i}), "))
            .collect();
        let site = self.place_run(&steps, names.len());
        let n = self.id();
        let vars: Vec<_> = (0..names.len()).map(|i| format!("r{n}_{i}")).collect();
        let get = self.q(&format!("cx.read_steps(m, {site}, &R{site}, {d})"));
        let _ = writeln!(out, "let [{}] = {get};", vars.join(", "));
        Some(vars)
    }

    /// A name with, at most, a value for when it is not there.
    pub(super) fn is_plain_binding(&self, p: &BindingPattern<'a>) -> bool {
        match p {
            BindingPattern::BindingIdentifier(_) => true,
            BindingPattern::AssignmentPattern(a) => {
                matches!(a.left, BindingPattern::BindingIdentifier(_)) && self.quiet(&a.right)
            }
            _ => false,
        }
    }
}
