//! Compile-time constants of a scene: literals, arithmetic, `Math`, the
//! module-level `const` declarations a reference resolves to, and the
//! items of a list callback being unrolled.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};

use oxc_ast::ast::*;
use oxc_semantic::Scoping;
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};
use oxc_syntax::symbol::SymbolId;

/// A compile-time constant.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Value {
    Num(f64),
    Str(String),
    Bool(bool),
    Null,
    Arr(Vec<Value>),
    Obj(BTreeMap<String, Value>),
}

impl Value {
    pub(super) fn num(&self) -> Option<f64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

    fn truthy(&self) -> bool {
        match self {
            Value::Num(n) => *n != 0.0 && !n.is_nan(),
            Value::Str(s) => !s.is_empty(),
            Value::Bool(b) => *b,
            Value::Null => false,
            Value::Arr(_) | Value::Obj(_) => true,
        }
    }

    /// The value as JavaScript source.
    pub(super) fn js(&self) -> String {
        match self {
            Value::Num(n) => num_lit(*n),
            Value::Str(s) => str_lit(s),
            Value::Bool(b) => b.to_string(),
            Value::Null => "null".into(),
            Value::Arr(a) => format!(
                "[{}]",
                a.iter().map(Value::js).collect::<Vec<_>>().join(", ")
            ),
            Value::Obj(o) => obj_lit(o.iter().map(|(k, v)| (k.clone(), v.js()))),
        }
    }
}

/// The loop variables bound by enclosing list callbacks.
pub(super) struct Scope<'p> {
    pub(super) parent: Option<&'p Scope<'p>>,
    pub(super) vars: Vec<(SymbolId, Value)>,
}

impl Scope<'_> {
    fn lookup(scope: Option<&Self>, sym: SymbolId) -> Option<Value> {
        let mut s = scope;
        while let Some(sc) = s {
            if let Some((_, v)) = sc.vars.iter().find(|(id, _)| *id == sym) {
                return Some(v.clone());
            }
            s = sc.parent;
        }
        None
    }
}

const MAX_DEPTH: u32 = 64;

/// Folds expressions to constants. A name folds only when its reference
/// resolves to a module-level `const` (or a loop variable), so a local
/// binding of the same name never picks up the module's value.
pub(super) struct Folder<'b, 'a> {
    pub(super) scoping: &'b Scoping,
    consts: HashMap<SymbolId, &'b Expression<'a>>,
    memo: RefCell<HashMap<SymbolId, Option<Value>>>,
    depth: Cell<u32>,
}

impl<'b, 'a> Folder<'b, 'a> {
    pub(super) fn new(program: &'b Program<'a>, scoping: &'b Scoping) -> Self {
        let mut consts = HashMap::new();
        for stmt in &program.body {
            let decl = match stmt {
                Statement::VariableDeclaration(d) => d,
                Statement::ExportDeclaration(e) => match &e.declaration {
                    Declaration::VariableDeclaration(d) => d,
                    _ => continue,
                },
                _ => continue,
            };
            if decl.kind != VariableDeclarationKind::Const || decl.declare {
                continue;
            }
            for d in &decl.declarations {
                if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init)
                    && let Some(sym) = id.symbol_id.get()
                {
                    consts.insert(sym, init);
                }
            }
        }
        Folder {
            scoping,
            consts,
            memo: RefCell::default(),
            depth: Cell::new(0),
        }
    }

    /// The symbol a reference resolves to (None for a global).
    pub(super) fn symbol(&self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        id.reference_id
            .get()
            .and_then(|r| self.scoping.get_reference(r).symbol_id())
    }

    fn is_global(&self, e: &Expression<'_>, name: &str) -> bool {
        matches!(e, Expression::Identifier(id) if id.name == name && self.symbol(id).is_none())
    }

    pub(super) fn fold(&self, e: &Expression<'_>, sc: Option<&Scope<'_>>) -> Option<Value> {
        let d = self.depth.get();
        if d >= MAX_DEPTH {
            return None;
        }
        self.depth.set(d + 1);
        let v = self.fold_inner(e, sc);
        self.depth.set(d);
        v
    }

    fn fold_inner(&self, e: &Expression<'_>, sc: Option<&Scope<'_>>) -> Option<Value> {
        match e {
            Expression::NumericLiteral(n) => Some(Value::Num(n.value)),
            Expression::StringLiteral(s) => Some(Value::Str(s.value.as_str()?.to_owned())),
            Expression::BooleanLiteral(b) => Some(Value::Bool(b.value)),
            Expression::NullLiteral(_) => Some(Value::Null),
            Expression::ParenthesizedExpression(p) => self.fold(&p.expression, sc),
            Expression::TSAsExpression(x) => self.fold(&x.expression, sc),
            Expression::TSSatisfiesExpression(x) => self.fold(&x.expression, sc),
            Expression::TSNonNullExpression(x) => self.fold(&x.expression, sc),
            Expression::TSTypeAssertion(x) => self.fold(&x.expression, sc),
            Expression::Identifier(id) => self.ident(id, sc),
            Expression::UnaryExpression(u) => {
                let x = self.fold(&u.argument, sc)?;
                match u.operator {
                    UnaryOperator::LogicalNot => Some(Value::Bool(!x.truthy())),
                    UnaryOperator::UnaryNegation => Some(Value::Num(-x.num()?)),
                    UnaryOperator::UnaryPlus => Some(Value::Num(x.num()?)),
                    _ => None,
                }
            }
            Expression::LogicalExpression(l) => {
                let left = self.fold(&l.left, sc)?;
                let take_left = match l.operator {
                    LogicalOperator::And => !left.truthy(),
                    LogicalOperator::Or => left.truthy(),
                    LogicalOperator::Coalesce => left != Value::Null,
                };
                if take_left {
                    Some(left)
                } else {
                    self.fold(&l.right, sc)
                }
            }
            Expression::BinaryExpression(b) => {
                let l = self.fold(&b.left, sc)?;
                let r = self.fold(&b.right, sc)?;
                binary(b.operator, &l, &r)
            }
            Expression::ConditionalExpression(c) => {
                if self.fold(&c.test, sc)?.truthy() {
                    self.fold(&c.consequent, sc)
                } else {
                    self.fold(&c.alternate, sc)
                }
            }
            Expression::ArrayExpression(a) => a
                .elements
                .iter()
                .map(|el| self.fold(el.as_expression()?, sc))
                .collect::<Option<Vec<_>>>()
                .map(Value::Arr),
            Expression::ObjectExpression(o) => {
                let mut out = BTreeMap::new();
                for p in &o.properties {
                    let ObjectPropertyKind::ObjectProperty(p) = p else {
                        return None;
                    };
                    let key = static_key(&p.key)?;
                    out.insert(key, self.fold(&p.value, sc)?);
                }
                Some(Value::Obj(out))
            }
            Expression::TemplateLiteral(t) => {
                let mut s = String::new();
                for (i, q) in t.quasis.iter().enumerate() {
                    s.push_str(q.value.cooked?.as_str()?);
                    if let Some(e) = t.expressions.get(i) {
                        match self.fold(e, sc)? {
                            Value::Str(x) => s.push_str(&x),
                            Value::Num(n) => s.push_str(&js_number(n)),
                            _ => return None,
                        }
                    }
                }
                Some(Value::Str(s))
            }
            Expression::StaticMemberExpression(m) => {
                if m.optional {
                    return None;
                }
                if self.is_global(&m.object, "Math") {
                    return math_const(&m.property.name).map(Value::Num);
                }
                match (self.fold(&m.object, sc)?, m.property.name.as_str()) {
                    (Value::Arr(a), "length") => Some(Value::Num(a.len() as f64)),
                    (Value::Str(s), "length") => Some(Value::Num(s.encode_utf16().count() as f64)),
                    (Value::Obj(mut o), k) => o.remove(k),
                    _ => None,
                }
            }
            Expression::ComputedMemberExpression(m) => {
                if m.optional {
                    return None;
                }
                match (self.fold(&m.object, sc)?, self.fold(&m.expression, sc)?) {
                    (Value::Arr(mut a), Value::Num(i)) => {
                        let idx = i as usize;
                        (idx as f64 == i && idx < a.len()).then(|| a.swap_remove(idx))
                    }
                    (Value::Obj(mut o), Value::Str(k)) => o.remove(&k),
                    _ => None,
                }
            }
            Expression::CallExpression(c) => self.math_call(c, sc),
            _ => None,
        }
    }

    fn ident(&self, id: &IdentifierReference<'_>, sc: Option<&Scope<'_>>) -> Option<Value> {
        let Some(sym) = self.symbol(id) else {
            return (id.name == "Infinity").then_some(Value::Num(f64::INFINITY));
        };
        if let Some(v) = Scope::lookup(sc, sym) {
            return Some(v);
        }
        if let Some(m) = self.memo.borrow().get(&sym) {
            return m.clone();
        }
        let init = *self.consts.get(&sym)?;
        // Cycle guard while the initializer folds.
        self.memo.borrow_mut().insert(sym, None);
        let v = self.fold(init, None);
        self.memo.borrow_mut().insert(sym, v.clone());
        v
    }

    fn math_call(&self, c: &CallExpression<'_>, sc: Option<&Scope<'_>>) -> Option<Value> {
        if c.optional {
            return None;
        }
        let Expression::StaticMemberExpression(m) = &c.callee else {
            return None;
        };
        if m.optional || !self.is_global(&m.object, "Math") {
            return None;
        }
        let args = c
            .arguments
            .iter()
            .map(|a| self.fold(a.as_expression()?, sc)?.num())
            .collect::<Option<Vec<f64>>>()?;
        let one = |f: fn(f64) -> f64| (args.len() == 1).then(|| f(args[0]));
        let n = match m.property.name.as_str() {
            "sin" => one(f64::sin),
            "cos" => one(f64::cos),
            "tan" => one(f64::tan),
            "asin" => one(f64::asin),
            "acos" => one(f64::acos),
            "atan" => one(f64::atan),
            "sqrt" => one(f64::sqrt),
            "abs" => one(f64::abs),
            "floor" => one(f64::floor),
            "ceil" => one(f64::ceil),
            "trunc" => one(f64::trunc),
            "exp" => one(f64::exp),
            "log" => one(f64::ln),
            "sign" => one(|x| {
                if x > 0.0 {
                    1.0
                } else if x < 0.0 {
                    -1.0
                } else {
                    x
                }
            }),
            "round" => one(|x| (x + 0.5).floor()),
            "pow" if args.len() == 2 => Some(args[0].powf(args[1])),
            "atan2" if args.len() == 2 => Some(args[0].atan2(args[1])),
            "min" if !args.is_empty() => Some(args.iter().copied().fold(f64::INFINITY, js_min)),
            "max" if !args.is_empty() => Some(args.iter().copied().fold(f64::NEG_INFINITY, js_max)),
            _ => None,
        }?;
        Some(Value::Num(n))
    }
}

/// The name of a key written without brackets (`a`, `"a"`, `1`).
pub(super) fn static_key(k: &PropertyKey<'_>) -> Option<String> {
    match k {
        PropertyKey::StaticIdentifier(_)
        | PropertyKey::StaticStringLiteral(_)
        | PropertyKey::StaticNumericLiteral(_) => k.static_name()?.as_str().map(str::to_owned),
        _ => None,
    }
}

fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

fn math_const(name: &str) -> Option<f64> {
    use std::f64::consts::*;
    Some(match name {
        "PI" => PI,
        "E" => E,
        "SQRT2" => SQRT_2,
        "SQRT1_2" => FRAC_1_SQRT_2,
        "LN2" => LN_2,
        "LN10" => LN_10,
        "LOG2E" => LOG2_E,
        "LOG10E" => LOG10_E,
        _ => return None,
    })
}

fn binary(op: BinaryOperator, l: &Value, r: &Value) -> Option<Value> {
    use BinaryOperator as B;
    let strict_eq = || match (l, r) {
        (Value::Arr(_) | Value::Obj(_), _) | (_, Value::Arr(_) | Value::Obj(_)) => None,
        _ => Some(l == r),
    };
    match (op, l, r) {
        (B::Addition, Value::Str(a), Value::Str(b)) => Some(Value::Str(format!("{a}{b}"))),
        (B::Addition, Value::Str(a), Value::Num(b)) => {
            Some(Value::Str(format!("{a}{}", js_number(*b))))
        }
        (B::Addition, Value::Num(a), Value::Str(b)) => {
            Some(Value::Str(format!("{}{b}", js_number(*a))))
        }
        (_, Value::Num(x), Value::Num(y)) => {
            let (x, y) = (*x, *y);
            Some(match op {
                B::Addition => Value::Num(x + y),
                B::Subtraction => Value::Num(x - y),
                B::Multiplication => Value::Num(x * y),
                B::Division => Value::Num(x / y),
                B::Remainder => Value::Num(x % y),
                B::Exponential => Value::Num(x.powf(y)),
                B::LessThan => Value::Bool(x < y),
                B::LessEqualThan => Value::Bool(x <= y),
                B::GreaterThan => Value::Bool(x > y),
                B::GreaterEqualThan => Value::Bool(x >= y),
                B::StrictEquality | B::Equality => Value::Bool(x == y),
                B::StrictInequality | B::Inequality => Value::Bool(x != y),
                _ => return None,
            })
        }
        (B::StrictEquality, ..) => strict_eq().map(Value::Bool),
        (B::StrictInequality, ..) => strict_eq().map(|b| Value::Bool(!b)),
        // Loose equality only between values of one kind (no coercion).
        (B::Equality | B::Inequality, ..)
            if std::mem::discriminant(l) == std::mem::discriminant(r) =>
        {
            strict_eq().map(|b| Value::Bool(b == (op == B::Equality)))
        }
        _ => None,
    }
}

/// A number as JavaScript prints it (`Number.prototype.toString`).
pub(super) fn js_number(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if n == 0.0 {
        return "0".into();
    }
    let sign = if n < 0.0 { "-" } else { "" };
    format!("{sign}{}", from_exp(&format!("{:e}", n.abs())))
}

/// Number::toString from a shortest `{:e}` rendering (`1.25e-7`).
fn from_exp(s: &str) -> String {
    let (mant, exp) = s.split_once('e').unwrap_or((s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let n = exp + 1;
    if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let rest = &digits[1..];
        format!(
            "{}{}{rest}e{}{e}",
            &digits[..1],
            if rest.is_empty() { "" } else { "." },
            if e >= 0 { "+" } else { "" }
        )
    }
}

/// A number literal: zero for NaN and infinities, never `-0`.
pub(super) fn num_lit(n: f64) -> String {
    if n == 0.0 || !n.is_finite() {
        "0".into()
    } else {
        js_number(n)
    }
}

/// `n` rounded to six significant digits (colors, light vectors).
pub(super) fn sig_lit(n: f64) -> String {
    num_lit(format!("{n:.5e}").parse().unwrap_or(n))
}

/// `n` rounded to twelve significant digits, junk below 1e-12 zeroed.
pub(super) fn prec_lit(n: f64) -> String {
    if n.abs() < 1e-12 {
        return "0".into();
    }
    num_lit(format!("{n:.11e}").parse().unwrap_or(n))
}

/// The shortest decimal that round-trips `n` as a float32, values too
/// small to matter snapped to zero.
pub(super) fn f32_lit(n: f64) -> String {
    if n.abs() < 1e-9 {
        return "0".into();
    }
    let f = n as f32;
    let sign = if f < 0.0 { "-" } else { "" };
    format!("{sign}{}", from_exp(&format!("{:e}", f.abs())))
}

/// A string literal.
pub(super) fn str_lit(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// An object literal from keys and value sources.
pub(super) fn obj_lit(props: impl IntoIterator<Item = (String, String)>) -> String {
    let body: Vec<String> = props
        .into_iter()
        .map(|(k, v)| format!("{}: {v}", prop_key(&k)))
        .collect();
    if body.is_empty() {
        "{}".into()
    } else {
        format!("{{ {} }}", body.join(", "))
    }
}

/// A property key: bare when it is an identifier.
pub(super) fn prop_key(k: &str) -> String {
    let mut chars = k.chars();
    let ident = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if ident { k.to_owned() } else { str_lit(k) }
}

pub(super) fn arr_lit(items: impl IntoIterator<Item = String>) -> String {
    format!("[{}]", items.into_iter().collect::<Vec<_>>().join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_print_like_javascript() {
        for (n, want) in [
            (1.0, "1"),
            (0.5, "0.5"),
            (1e21, "1e+21"),
            (1.5e21, "1.5e+21"),
            (123456789012345680000.0, "123456789012345680000"),
            (1e-6, "0.000001"),
            (1e-7, "1e-7"),
            (-2.5e-7, "-2.5e-7"),
            (25132.741228718343, "25132.741228718343"),
            (0.008, "0.008"),
        ] {
            assert_eq!(js_number(n), want, "{n}");
        }
        assert_eq!(f32_lit(0.1), "0.1");
        assert_eq!(f32_lit(1e-10), "0");
        assert_eq!(sig_lit(0.376262_123), "0.376262");
        assert_eq!(prec_lit(1.5707963267948966), "1.57079632679");
    }
}
