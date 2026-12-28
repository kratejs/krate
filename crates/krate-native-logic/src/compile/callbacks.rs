//! Functions that are written where they are used: as the callback of an array
//! method, which a loop then calls without an object for the function, and as
//! the only method of a name, which is called without going through its value.

use super::*;

/// The array methods the runtime has loops for.
fn looped(name: &str) -> Option<&'static str> {
    Some(match name {
        "forEach" => "each_of",
        "map" => "map_of",
        "filter" => "filter_of",
        "some" => "some_of",
        "every" => "every_of",
        "find" => "find_of",
        "findIndex" => "find_index_of",
        "reduce" => "reduce_of",
        "sort" => "sort_of",
        _ => return None,
    })
}

impl<'a> Compiler<'_, 'a> {
    /// `list.map((x) => ...)` and its like. What is not an array, or has
    /// another method of this name, gets the function as a value.
    pub(super) fn callback(
        &mut self,
        m: &StaticMemberExpression<'a>,
        args: &[Argument<'a>],
        paused: bool,
    ) -> Option<Ex> {
        let method = looped(m.property.name.as_str())?;
        let (f, first) = match args {
            [f] => (f, None),
            [f, first] if method == "reduce_of" => (f, Some(first.as_expression()?)),
            _ => return None,
        };
        if paused {
            return None;
        }
        let (span, arrow) = match f {
            Argument::ArrowFunctionExpression(f) => (f.span, true),
            // One with a name may refer to itself.
            Argument::FunctionExpression(f) if f.id.is_none() => (f.span, false),
            _ => return None,
        };
        let fid = *self.a.at.get(&span)?;
        // `new.target` is cleared where a value is called.
        if self.a.fns[fid].target && !arrow {
            return None;
        }
        let o = self.expr(&m.object).v();
        let (a, ic) = (self.atom(m.property.name.as_str()), self.ic());
        let held: Vec<String> = {
            let captures = self.a.fns[fid].captures.clone();
            captures.iter().map(|c| self.capture(*c)).collect()
        };
        let info = match f {
            Argument::ArrowFunctionExpression(f) => {
                let n = Self::count_params(&f.params);
                self.function(fid, "", n, "Arrow", |c| c.arrow_body(f))
            }
            Argument::FunctionExpression(f) => {
                let n = Self::count_params(&f.params);
                self.function(fid, "", n, "Function", |c| c.func_body(f))
            }
            _ => return None,
        };
        let n = self.id();
        let held = format!("let held{n}: &[V<'g>] = &[{}];", held.join(", "));
        let (first, given) = match first {
            Some(e) => (format!("let first{n} = {};", self.expr(e).v()), true),
            None => (String::new(), false),
        };
        let look = self.q(&format!(
            "cx.list_method(o{n}, {a}, {ic}, {})",
            rust_str(m.property.name.as_str())
        ));
        // Sorting gives its callback no array.
        let gets = match method {
            "reduce_of" => format!("&[v, x, i, o{n}]"),
            "sort_of" => "&[x, i]".into(),
            _ => format!("&[x, i, o{n}]"),
        };
        let run = format!("f{fid}(cx, held{n}, V::Undef, {gets})");
        let run = self.q(&match method {
            "reduce_of" => {
                let first = if given { format!("Some(first{n})") } else { "None".into() };
                format!("cx.reduce_on(o{n}, l{n}, {first}, |v, x, i| {run})")
            }
            "sort_of" => format!("cx.sort_of(o{n}, l{n}, &mut |x, i| {run})"),
            _ => format!("cx.{method}(o{n}, l{n}, |x, i| {run})"),
        });
        let more = if given { format!(", first{n}") } else { String::new() };
        let call = self.q(&format!(
            "cx.invoke(f, o{n}, {a}, &[cx.func(&{info}, held{n}){more}])"
        ));
        let stop = if m.optional {
            format!("if o{n}.nullish() {{ break 'chain V::Undef; }} ")
        } else {
            String::new()
        };
        Some(ex(
            format!(
                "{{ let o{n} = {o}; {stop}let l{n} = {look}; {held} {first} match l{n} {{ Ok(l{n}) => {run}, Err(f) => {call} }} }}"
            ),
            Ty::Val,
        ))
    }
}

/// The functions that a module gives to properties by name: methods of classes
/// and objects, and what is written to a member of something.
#[derive(Default)]
struct Methods {
    of: HashMap<String, Vec<Span>>,
    called: BTreeSet<String>,
}

impl Methods {
    fn give(&mut self, name: Option<&str>, f: Option<Span>) {
        if let (Some(name), Some(f)) = (name, f) {
            self.of.entry(name.to_string()).or_default().push(f);
        }
    }
}

fn written(e: &Expression<'_>) -> Option<Span> {
    match e {
        Expression::ArrowFunctionExpression(f) => Some(f.span),
        Expression::FunctionExpression(f) if f.id.is_none() => Some(f.span),
        Expression::ParenthesizedExpression(p) => written(&p.expression),
        _ => None,
    }
}

impl<'a> Visit<'a> for Methods {
    fn visit_method_definition(&mut self, m: &MethodDefinition<'a>) {
        if m.kind == MethodDefinitionKind::Method {
            let name = m.key.static_name();
            self.give(name.as_ref().and_then(|n| n.as_str()), Some(m.value.span));
        }
        walk::walk_method_definition(self, m);
    }
    fn visit_property_definition(&mut self, p: &PropertyDefinition<'a>) {
        let name = p.key.static_name();
        self.give(name.as_ref().and_then(|n| n.as_str()), p.value.as_ref().and_then(written));
        walk::walk_property_definition(self, p);
    }
    fn visit_object_property(&mut self, p: &ObjectProperty<'a>) {
        let name = p.key.static_name();
        self.give(name.as_ref().and_then(|n| n.as_str()), written(&p.value));
        walk::walk_object_property(self, p);
    }
    fn visit_object_method_property(&mut self, p: &ObjectMethodProperty<'a>) {
        if p.kind == ObjectMethodKind::Method {
            let name = p.key.static_name();
            self.give(name.as_ref().and_then(|n| n.as_str()), Some(p.value.span));
        }
        walk::walk_object_method_property(self, p);
    }
    fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
        if let AssignmentTarget::StaticMemberExpression(m) = &a.left {
            self.give(Some(m.property.name.as_str()), written(&a.right));
        }
        walk::walk_assignment_expression(self, a);
    }
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(m) = &c.callee {
            self.called.insert(m.property.name.to_string());
        }
        walk::walk_call_expression(self, c);
    }
}

/// Names that something built in has too. A call of one of them is as a rule
/// not one of the module's own, unless it is on `this`.
const COMMON: &[&str] = &[
    "add", "apply", "at", "bind", "call", "catch", "clear", "concat", "delete", "entries", "every",
    "exec", "fill", "filter", "finally", "find", "findIndex", "flat", "flatMap", "forEach", "get",
    "getItem", "has", "includes", "indexOf", "join", "keys", "map", "match", "next", "pop", "push",
    "reduce", "remove", "replace", "reverse", "set", "setItem", "shift", "slice", "some", "sort",
    "splice", "split", "test", "then", "toString", "trim", "unshift", "values",
];

/// The methods that the module has one function for and calls by their name.
pub(super) fn methods(program: &Program<'_>, a: &Analysis) -> HashMap<String, usize> {
    let mut found = Methods::default();
    found.visit_program(program);
    let Methods { of, called } = found;
    of.into_iter()
        .filter(|(name, _)| called.contains(name))
        .filter_map(|(name, all)| {
            let [one] = all[..] else { return None };
            let f = *a.at.get(&one)?;
            // `new.target` is cleared where a value is called.
            (!a.fns[f].target).then_some((name, f))
        })
        .collect()
}

impl<'a> Compiler<'_, 'a> {
    /// The function that a call of a method probably gets.
    pub(super) fn method_of(&self, m: &StaticMemberExpression<'a>) -> Option<usize> {
        let name = m.property.name.as_str();
        if COMMON.contains(&name) && !matches!(m.object, Expression::ThisExpression(_)) {
            return None;
        }
        self.methods.get(name).copied()
    }
}
