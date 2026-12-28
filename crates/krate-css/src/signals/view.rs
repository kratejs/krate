//! A view of the oxc AST shaped like the Go AST csssignals was written for.
//!
//! Go's parser erases TypeScript syntax (`as`, `satisfies`, `!`, type
//! arguments), has no node for parentheses or optional chains, spells
//! `undefined` as a null literal, keeps number literals as source text and,
//! in TypeScript mode, folds `"a" + "b"` into one string literal. [`Cx::view`]
//! applies the same rules to an oxc node so the analysis can be ported
//! one to one.

use std::borrow::Cow;

use oxc_ast::ast::*;

/// A function body as Go sees it: a statement list, or an arrow's
/// expression body (Go stores that expression as a `return`).
#[derive(Clone, Copy)]
pub struct Body<'b, 'a> {
    pub(crate) stmts: Stmts<'b, 'a>,
    pub(crate) ts: bool,
}

impl<'b, 'a> Body<'b, 'a> {
    /// A statement list. `ts` is true when the file was parsed as
    /// TypeScript (it changes how literals read, as in Go).
    pub fn new(stmts: &'b [Statement<'a>], ts: bool) -> Self {
        Body {
            stmts: Stmts::List(stmts),
            ts,
        }
    }

    /// The body of a function declaration or expression (empty when it has
    /// none, as for an overload signature).
    pub fn of_function(f: &'b Function<'a>, ts: bool) -> Self {
        Body {
            stmts: Stmts::function(f),
            ts,
        }
    }

    /// The body of an arrow function.
    pub fn of_arrow(f: &'b ArrowFunctionExpression<'a>, ts: bool) -> Self {
        Body {
            stmts: Stmts::arrow(f),
            ts,
        }
    }
}

/// A statement list, as Go's `[]ast.Stmt`.
#[derive(Clone, Copy)]
pub(crate) enum Stmts<'b, 'a> {
    List(&'b [Statement<'a>]),
    /// An arrow expression body: one `return expr`.
    Expr(&'b Expression<'a>),
}

/// Identifies a statement within a body (its address).
pub(crate) type StmtId = usize;

impl<'b, 'a> Stmts<'b, 'a> {
    pub fn one(s: &'b Statement<'a>) -> Self {
        Stmts::List(std::slice::from_ref(s))
    }

    pub fn of(s: Option<&'b Statement<'a>>) -> Self {
        match s {
            Some(s) => Stmts::one(s),
            None => Stmts::empty(),
        }
    }

    pub fn empty() -> Self {
        Stmts::List(&[])
    }

    pub fn function(f: &'b Function<'a>) -> Self {
        match &f.body {
            Some(b) => Stmts::List(&b.statements),
            None => Stmts::empty(),
        }
    }

    pub fn arrow(f: &'b ArrowFunctionExpression<'a>) -> Self {
        match &f.body {
            ArrowFunctionBody::FunctionBody(b) => Stmts::List(&b.statements),
            body => match body.as_expression() {
                Some(e) => Stmts::Expr(e),
                None => Stmts::empty(),
            },
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Stmts::List(l) => l.len(),
            Stmts::Expr(_) => 1,
        }
    }

    pub fn iter(self) -> Box<dyn Iterator<Item = (StmtId, St<'b, 'a>)> + 'b> {
        match self {
            Stmts::List(l) => Box::new(
                l.iter()
                    .map(|s| (s as *const Statement<'a> as *const u8 as usize, st(s))),
            ),
            Stmts::Expr(e) => Box::new(std::iter::once((
                e as *const Expression<'a> as *const u8 as usize,
                St::Return(Some(N::E(e))),
            ))),
        }
    }
}

/// A node handle: anything that Go would hold as an `ast.Expr`.
#[derive(Clone, Copy)]
pub(crate) enum N<'b, 'a> {
    E(&'b Expression<'a>),
    Arg(&'b Argument<'a>),
    El(&'b ArrayExpressionElement<'a>),
    Chain(&'b ChainElement<'a>),
    Target(&'b AssignmentTarget<'a>),
    Simple(&'b SimpleAssignmentTarget<'a>),
    Jsx(&'b JSXElement<'a>),
    Frag(&'b JSXFragment<'a>),
    /// A method's function (Go's `ArrowFn` value).
    Func(&'b Function<'a>),
    /// An identifier that is not an expression node in oxc (a static member
    /// property, a declared name).
    Name(&'b str),
    /// The value of a JSX attribute written without one.
    True,
    /// A JSX attribute string.
    Str(&'b str),
    /// `...x` in arguments, arrays and JSX children (Go's `UnaryExpr "..."`).
    Spread(&'b Expression<'a>),
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LitKind {
    Str,
    Num,
    Bool,
    Null,
    Regexp,
}

/// The normalized node.
pub(crate) enum Ex<'b, 'a> {
    Ident(&'b str),
    Lit(LitKind, Cow<'b, str>),
    Call {
        callee: N<'b, 'a>,
        args: &'b [Argument<'a>],
    },
    Member {
        object: N<'b, 'a>,
        prop: N<'b, 'a>,
        computed: bool,
    },
    Binary {
        op: &'static str,
        left: N<'b, 'a>,
        right: N<'b, 'a>,
    },
    /// The comma operator (a chain of Go `BinaryExpr ","`).
    Seq(&'b [Expression<'a>]),
    Unary {
        op: &'static str,
        arg: Option<N<'b, 'a>>,
    },
    Cond(N<'b, 'a>, N<'b, 'a>, N<'b, 'a>),
    Array(&'b [ArrayExpressionElement<'a>]),
    Object(&'b [ObjectPropertyKind<'a>]),
    Template(&'b [Expression<'a>]),
    /// Arrow functions and function expressions (Go's `ArrowFn`).
    Arrow(Stmts<'b, 'a>),
    Await(N<'b, 'a>),
    New {
        callee: N<'b, 'a>,
        args: &'b [Argument<'a>],
    },
    Jsx(&'b JSXElement<'a>),
    Frag(&'b JSXFragment<'a>),
    Other,
}

/// A normalized statement (Go's `ast.Stmt` kinds csssignals looks at).
pub(crate) enum St<'b, 'a> {
    Expr(N<'b, 'a>),
    Return(Option<N<'b, 'a>>),
    Var(&'b VariableDeclaration<'a>),
    If(N<'b, 'a>, Stmts<'b, 'a>, Stmts<'b, 'a>),
    Block(Stmts<'b, 'a>),
    For(&'b ForStatement<'a>),
    ForIn(&'b ForStatementLeft<'a>, N<'b, 'a>, Stmts<'b, 'a>),
    While(N<'b, 'a>, Stmts<'b, 'a>),
    DoWhile(Stmts<'b, 'a>, N<'b, 'a>),
    Switch(&'b SwitchStatement<'a>),
    Try(&'b TryStatement<'a>),
    Fn(&'b str, Stmts<'b, 'a>),
    Throw(N<'b, 'a>),
    Other,
}

fn st<'b, 'a>(s: &'b Statement<'a>) -> St<'b, 'a> {
    match s {
        Statement::ExpressionStatement(e) => St::Expr(N::E(&e.expression)),
        Statement::ReturnStatement(r) => St::Return(r.argument.as_ref().map(N::E)),
        Statement::VariableDeclaration(v) if !v.declare => St::Var(v),
        Statement::IfStatement(i) => St::If(
            N::E(&i.test),
            Stmts::one(&i.consequent),
            Stmts::of(i.alternate.as_ref()),
        ),
        Statement::BlockStatement(b) => St::Block(Stmts::List(&b.body)),
        Statement::ForStatement(f) => St::For(f),
        Statement::ForInStatement(f) => St::ForIn(&f.left, N::E(&f.right), Stmts::one(&f.body)),
        Statement::ForOfStatement(f) => St::ForIn(&f.left, N::E(&f.right), Stmts::one(&f.body)),
        Statement::WhileStatement(w) => St::While(N::E(&w.test), Stmts::one(&w.body)),
        Statement::DoWhileStatement(w) => St::DoWhile(Stmts::one(&w.body), N::E(&w.test)),
        Statement::SwitchStatement(s) => St::Switch(s),
        Statement::TryStatement(t) => St::Try(t),
        Statement::FunctionDeclaration(f) if f.body.is_some() && !f.declare => St::Fn(
            f.id.as_ref().map(|i| i.name.as_str()).unwrap_or(""),
            Stmts::function(f),
        ),
        Statement::ThrowStatement(t) => St::Throw(N::E(&t.argument)),
        _ => St::Other,
    }
}

pub(crate) fn block<'b, 'a>(b: &'b BlockStatement<'a>) -> Stmts<'b, 'a> {
    Stmts::List(&b.body)
}

/// A string literal's value (lone surrogates become U+FFFD).
fn js_str<'b>(s: &'b StringLiteral<'_>) -> Cow<'b, str> {
    match s.value.as_str() {
        Some(v) => Cow::Borrowed(v),
        None => Cow::Owned(s.value.display().to_string()),
    }
}

/// Analysis context: whether the file is TypeScript.
#[derive(Clone, Copy)]
pub(crate) struct Cx {
    pub ts: bool,
}

impl Cx {
    pub fn view<'b, 'a>(self, n: N<'b, 'a>) -> Ex<'b, 'a> {
        match n {
            N::E(e) => self.expr(e),
            N::Arg(a) => match a {
                Argument::SpreadElement(s) => Ex::Unary {
                    op: "...",
                    arg: Some(N::E(&s.argument)),
                },
                _ => match a.as_expression() {
                    Some(e) => self.expr(e),
                    None => Ex::Other,
                },
            },
            N::El(el) => match el {
                ArrayExpressionElement::SpreadElement(s) => Ex::Unary {
                    op: "...",
                    arg: Some(N::E(&s.argument)),
                },
                ArrayExpressionElement::Elision(_) => Ex::Other,
                _ => match el.as_expression() {
                    Some(e) => self.expr(e),
                    None => Ex::Other,
                },
            },
            N::Chain(c) => match c {
                ChainElement::CallExpression(c) => Ex::Call {
                    callee: N::E(&c.callee),
                    args: &c.arguments,
                },
                ChainElement::TSNonNullExpression(t) => self.expr(&t.expression),
                _ => match c.as_member_expression() {
                    Some(m) => member(m),
                    None => Ex::Other,
                },
            },
            N::Target(t) => match t.as_simple_assignment_target() {
                Some(s) => self.view(N::Simple(s)),
                None => Ex::Other,
            },
            N::Simple(s) => match s {
                SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => ident(&id.name),
                SimpleAssignmentTarget::TSAsExpression(x) => self.expr(&x.expression),
                SimpleAssignmentTarget::TSSatisfiesExpression(x) => self.expr(&x.expression),
                SimpleAssignmentTarget::TSNonNullExpression(x) => self.expr(&x.expression),
                SimpleAssignmentTarget::TSTypeAssertion(x) => self.expr(&x.expression),
                _ => match s.as_member_expression() {
                    Some(m) => member(m),
                    None => Ex::Other,
                },
            },
            N::Jsx(e) => Ex::Jsx(e),
            N::Frag(f) => Ex::Frag(f),
            N::Func(f) => Ex::Arrow(Stmts::function(f)),
            N::Name(s) => Ex::Ident(s),
            N::True => Ex::Lit(LitKind::Bool, Cow::Borrowed("true")),
            N::Str(s) => Ex::Lit(LitKind::Str, Cow::Borrowed(s)),
            N::Spread(e) => Ex::Unary {
                op: "...",
                arg: Some(N::E(e)),
            },
            N::Other => Ex::Other,
        }
    }

    fn expr<'b, 'a>(self, e: &'b Expression<'a>) -> Ex<'b, 'a> {
        match e {
            Expression::BooleanLiteral(b) => Ex::Lit(
                LitKind::Bool,
                Cow::Borrowed(if b.value { "true" } else { "false" }),
            ),
            Expression::NullLiteral(_) => Ex::Lit(LitKind::Null, Cow::Borrowed("null")),
            Expression::NumericLiteral(n) => Ex::Lit(LitKind::Num, self.number(n)),
            Expression::BigIntLiteral(b) => {
                let raw = b.raw.as_ref().map(|r| r.as_str()).unwrap_or("");
                Ex::Lit(LitKind::Num, self.plain(raw))
            }
            Expression::RegExpLiteral(r) => Ex::Lit(
                LitKind::Regexp,
                Cow::Borrowed(r.raw.as_ref().map(|r| r.as_str()).unwrap_or("")),
            ),
            Expression::StringLiteral(s) => Ex::Lit(LitKind::Str, js_str(s)),
            Expression::TemplateLiteral(t) => Ex::Template(&t.expressions),
            Expression::Identifier(id) => ident(&id.name),
            Expression::ArrayExpression(a) => Ex::Array(&a.elements),
            Expression::ArrowFunctionExpression(a) => Ex::Arrow(Stmts::arrow(a)),
            Expression::FunctionExpression(f) => Ex::Arrow(Stmts::function(f)),
            Expression::AssignmentExpression(a) => Ex::Binary {
                op: a.operator.as_str(),
                left: N::Target(&a.left),
                right: N::E(&a.right),
            },
            Expression::AwaitExpression(a) => Ex::Await(N::E(&a.argument)),
            Expression::BinaryExpression(b) => {
                if self.ts
                    && b.operator == BinaryOperator::Addition
                    && let Some(s) = self.fold(e)
                {
                    return Ex::Lit(LitKind::Str, Cow::Owned(s));
                }
                Ex::Binary {
                    op: b.operator.as_str(),
                    left: N::E(&b.left),
                    right: N::E(&b.right),
                }
            }
            Expression::CallExpression(c) => Ex::Call {
                callee: N::E(&c.callee),
                args: &c.arguments,
            },
            Expression::ChainExpression(c) => self.view(N::Chain(&c.expression)),
            Expression::ConditionalExpression(c) => {
                Ex::Cond(N::E(&c.test), N::E(&c.consequent), N::E(&c.alternate))
            }
            Expression::LogicalExpression(l) => Ex::Binary {
                op: l.operator.as_str(),
                left: N::E(&l.left),
                right: N::E(&l.right),
            },
            Expression::NewExpression(n) => Ex::New {
                callee: N::E(&n.callee),
                args: &n.arguments,
            },
            Expression::ObjectExpression(o) => Ex::Object(&o.properties),
            Expression::ParenthesizedExpression(p) => self.expr(&p.expression),
            Expression::SequenceExpression(s) => Ex::Seq(&s.expressions),
            Expression::UnaryExpression(u) => Ex::Unary {
                op: u.operator.as_str(),
                arg: Some(N::E(&u.argument)),
            },
            Expression::UpdateExpression(u) => Ex::Unary {
                op: u.operator.as_str(),
                arg: Some(N::Simple(&u.argument)),
            },
            Expression::YieldExpression(y) => Ex::Unary {
                op: if y.delegate { "yield*" } else { "yield" },
                arg: y.argument.as_ref().map(N::E),
            },
            Expression::JSXElement(j) => Ex::Jsx(j),
            Expression::JSXFragment(f) => Ex::Frag(f),
            Expression::TSAsExpression(x) => self.expr(&x.expression),
            Expression::TSSatisfiesExpression(x) => self.expr(&x.expression),
            Expression::TSTypeAssertion(x) => self.expr(&x.expression),
            Expression::TSNonNullExpression(x) => self.expr(&x.expression),
            Expression::TSInstantiationExpression(x) => self.expr(&x.expression),
            _ => match e.as_member_expression() {
                Some(m) => member(m),
                None => Ex::Other,
            },
        }
    }

    /// Go's TypeScript-mode folding of `"a" + "b"` into one string literal.
    fn fold(self, e: &Expression<'_>) -> Option<String> {
        match e {
            Expression::StringLiteral(s) => Some(js_str(s).into_owned()),
            Expression::BinaryExpression(b) if b.operator == BinaryOperator::Addition => {
                let l = self.fold(&b.left)?;
                let r = self.fold(&b.right)?;
                Some(l + &r)
            }
            Expression::ParenthesizedExpression(p) => self.fold(&p.expression),
            Expression::TSAsExpression(x) => self.fold(&x.expression),
            Expression::TSSatisfiesExpression(x) => self.fold(&x.expression),
            Expression::TSNonNullExpression(x) => self.fold(&x.expression),
            _ => None,
        }
    }

    fn number<'b>(self, n: &'b NumericLiteral<'_>) -> Cow<'b, str> {
        match &n.raw {
            Some(raw) => self.plain(raw.as_str()),
            None => Cow::Owned(js_number_to_string(n.value)),
        }
    }

    /// A number literal's text: raw in JavaScript, Go's plainNumber in
    /// TypeScript.
    fn plain<'b>(self, raw: &'b str) -> Cow<'b, str> {
        if self.ts {
            plain_number(raw)
        } else {
            Cow::Borrowed(raw)
        }
    }

    /// Go's property key name (`ObjectProp.Key`).
    pub fn key_name<'b>(self, key: &'b PropertyKey<'_>) -> Cow<'b, str> {
        match key {
            PropertyKey::StaticIdentifier(id) => Cow::Borrowed(id.name.as_str()),
            PropertyKey::PrivateIdentifier(id) => Cow::Owned(format!("#{}", id.name)),
            PropertyKey::StaticStringLiteral(s) => js_str(s),
            PropertyKey::StaticNumericLiteral(n) => {
                if self.ts {
                    Cow::Owned(js_number_to_string(n.value))
                } else {
                    Cow::Borrowed(n.raw.as_ref().map(|r| r.as_str()).unwrap_or(""))
                }
            }
            PropertyKey::StaticBigIntLiteral(b) => {
                self.plain(b.raw.as_ref().map(|r| r.as_str()).unwrap_or(""))
            }
            _ => match key.as_expression().map(|e| self.expr(e)) {
                Some(Ex::Ident(s)) => Cow::Borrowed(s),
                Some(Ex::Lit(_, v)) => v,
                _ => Cow::Borrowed(""),
            },
        }
    }

    /// An object's properties as Go sees them: (key, value). A spread has
    /// an empty key and the spread argument as its value.
    pub fn props<'b, 'a>(
        self,
        props: &'b [ObjectPropertyKind<'a>],
    ) -> impl Iterator<Item = (Cow<'b, str>, N<'b, 'a>)> {
        props.iter().map(move |p| match p {
            ObjectPropertyKind::ObjectProperty(p) => (self.key_name(&p.key), N::E(&p.value)),
            ObjectPropertyKind::MethodProperty(m) => (self.key_name(&m.key), N::Func(&m.value)),
            ObjectPropertyKind::SpreadProperty(s) => (Cow::Borrowed(""), N::E(&s.argument)),
        })
    }
}

fn ident<'b, 'a>(name: &'b str) -> Ex<'b, 'a> {
    if name == "undefined" {
        Ex::Lit(LitKind::Null, Cow::Borrowed("undefined"))
    } else {
        Ex::Ident(name)
    }
}

fn member<'b, 'a>(m: &'b MemberExpression<'a>) -> Ex<'b, 'a> {
    match m {
        MemberExpression::StaticMemberExpression(s) => Ex::Member {
            object: N::E(&s.object),
            prop: N::Name(s.property.name.as_str()),
            computed: false,
        },
        MemberExpression::ComputedMemberExpression(c) => Ex::Member {
            object: N::E(&c.object),
            prop: N::E(&c.expression),
            computed: true,
        },
        MemberExpression::PrivateFieldExpression(p) => Ex::Member {
            object: N::E(&p.object),
            prop: N::Other,
            computed: false,
        },
    }
}

/// Go's plainNumber: drops `_` separators and writes small hex, octal and
/// binary literals in decimal.
pub(crate) fn plain_number(v: &str) -> Cow<'_, str> {
    let v: Cow<'_, str> = if v.contains('_') {
        Cow::Owned(v.replace('_', ""))
    } else {
        Cow::Borrowed(v)
    };
    let b = v.as_bytes();
    if b.len() < 3 || b[0] != b'0' || v.ends_with('n') {
        return v;
    }
    let base = match b[1] {
        b'x' | b'X' => 16,
        b'o' | b'O' => 8,
        b'b' | b'B' => 2,
        _ => return v,
    };
    match u64::from_str_radix(&v[2..], base) {
        Ok(n) if n <= 1 << 53 => Cow::Owned(n.to_string()),
        _ => v,
    }
}

/// JavaScript's Number::toString for a finite or special value.
pub(crate) fn js_number_to_string(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f == 0.0 {
        return "0".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let neg = f < 0.0;
    // Shortest round-trip digits and exponent from Rust's `{:e}`.
    let s = format!("{:e}", f.abs());
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let e: i32 = exp.parse().unwrap_or(0);
    let k = digits.len() as i32;
    let n = e + 1;
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if k <= n && n <= 21 {
        out.push_str(&digits);
        out.extend(std::iter::repeat_n('0', (n - k) as usize));
    } else if 0 < n && n <= 21 {
        out.push_str(&digits[..n as usize]);
        out.push('.');
        out.push_str(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-n) as usize));
        out.push_str(&digits);
    } else {
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if n > 0 { '+' } else { '-' });
        out.push_str(&(n - 1).abs().to_string());
    }
    out
}

/// A JSX attribute as Go sees it.
pub(crate) struct Attr<'b, 'a> {
    pub name: Cow<'b, str>,
    pub value: N<'b, 'a>,
    pub spread: bool,
}

pub(crate) fn attrs<'b, 'a>(el: &'b JSXElement<'a>) -> impl Iterator<Item = Attr<'b, 'a>> {
    el.opening_element.attributes.iter().map(|item| match item {
        JSXAttributeItem::SpreadAttribute(s) => Attr {
            name: Cow::Borrowed(""),
            value: N::E(&s.argument),
            spread: true,
        },
        JSXAttributeItem::Attribute(a) => {
            let name = match &a.name {
                JSXAttributeName::Identifier(id) => Cow::Borrowed(id.name.as_str()),
                JSXAttributeName::NamespacedName(ns) => {
                    Cow::Owned(format!("{}:{}", ns.namespace.name, ns.name.name))
                }
            };
            let value = match &a.value {
                None => N::True,
                Some(JSXAttributeValue::StringLiteral(s)) => N::Str(s.value.as_str().unwrap_or("")),
                Some(JSXAttributeValue::ExpressionContainer(c)) => {
                    match c.expression.as_expression() {
                        Some(e) => N::E(e),
                        None => N::True,
                    }
                }
                Some(JSXAttributeValue::Element(e)) => N::Jsx(e),
                Some(JSXAttributeValue::Fragment(f)) => N::Frag(f),
            };
            Attr {
                name,
                value,
                spread: false,
            }
        }
    })
}

/// A JSX child Go keeps (text and empty containers are dropped).
#[derive(Clone, Copy)]
pub(crate) enum Child<'b, 'a> {
    Elem(&'b JSXElement<'a>),
    Frag(&'b JSXFragment<'a>),
    Expr(N<'b, 'a>),
}

pub(crate) fn children<'b, 'a>(list: &'b [JSXChild<'a>]) -> impl Iterator<Item = Child<'b, 'a>> {
    list.iter().filter_map(|c| match c {
        JSXChild::Text(_) => None,
        JSXChild::Element(e) => Some(Child::Elem(e)),
        JSXChild::Fragment(f) => Some(Child::Frag(f)),
        JSXChild::ExpressionContainer(c) => {
            c.expression.as_expression().map(|e| Child::Expr(N::E(e)))
        }
        JSXChild::Spread(s) => Some(Child::Expr(N::Spread(&s.expression))),
    })
}

/// The tag name Go records: `div`, `svg:rect`, `Foo.Bar`.
pub(crate) fn tag_name<'b>(el: &'b JSXElement<'_>) -> Cow<'b, str> {
    match &el.opening_element.name {
        JSXElementName::Identifier(id) => Cow::Borrowed(id.name.as_str()),
        JSXElementName::IdentifierReference(id) => Cow::Borrowed(id.name.as_str()),
        JSXElementName::NamespacedName(ns) => {
            Cow::Owned(format!("{}:{}", ns.namespace.name, ns.name.name))
        }
        JSXElementName::MemberExpression(m) => Cow::Owned(jsx_member(m)),
        JSXElementName::ThisExpression(_) => Cow::Borrowed("this"),
    }
}

fn jsx_member(m: &JSXMemberExpression<'_>) -> String {
    let obj = match &m.object {
        JSXMemberExpressionObject::IdentifierReference(id) => id.name.to_string(),
        JSXMemberExpressionObject::MemberExpression(inner) => jsx_member(inner),
        JSXMemberExpressionObject::ThisExpression(_) => "this".to_string(),
    };
    format!("{}.{}", obj, m.property.name)
}

/// The names a declarator binds, in source order, and the rest binding
/// (Go's `VarDecl.Names` / `RestName`). `None` for a plain identifier.
pub(crate) fn pattern_names(p: &BindingPattern<'_>) -> Option<(Vec<String>, String)> {
    if let BindingPattern::BindingIdentifier(_) = p {
        return None;
    }
    let mut names = Vec::new();
    let mut rest = String::new();
    collect_names(p, &mut names, &mut rest);
    Some((names, rest))
}

fn collect_names(p: &BindingPattern<'_>, names: &mut Vec<String>, rest: &mut String) {
    match p {
        BindingPattern::BindingIdentifier(id) => names.push(id.name.to_string()),
        BindingPattern::ObjectPattern(o) => {
            for prop in &o.properties {
                collect_names(&prop.value, names, rest);
            }
            if let Some(r) = &o.rest
                && let BindingPattern::BindingIdentifier(id) = &r.argument
            {
                names.push(id.name.to_string());
                *rest = id.name.to_string();
            }
        }
        BindingPattern::ArrayPattern(a) => {
            for el in a.elements.iter().filter_map(|e| e.as_binding_pattern()) {
                collect_names(el, names, rest);
            }
            if let Some(r) = &a.rest {
                collect_names(&r.argument, names, rest);
                if let BindingPattern::BindingIdentifier(id) = &r.argument {
                    *rest = id.name.to_string();
                }
            }
        }
        BindingPattern::AssignmentPattern(a) => collect_names(&a.left, names, rest),
    }
}

#[cfg(test)]
mod tests {
    use super::{js_number_to_string, plain_number};

    #[test]
    fn plain_number_matches_go() {
        assert_eq!(plain_number("1_000"), "1000");
        assert_eq!(plain_number("0x10"), "16");
        assert_eq!(plain_number("0B101"), "5");
        assert_eq!(plain_number("0o17"), "15");
        assert_eq!(plain_number("017"), "017");
        assert_eq!(plain_number("1.50"), "1.50");
        assert_eq!(plain_number("1_0n"), "10n");
        assert_eq!(plain_number("0xffffffffffffffffff"), "0xffffffffffffffffff");
    }

    #[test]
    fn js_number_to_string_matches_js() {
        for (v, want) in [
            (1.0, "1"),
            (2.0, "2"),
            (1.5, "1.5"),
            (-0.25, "-0.25"),
            (1e21, "1e+21"),
            (1.5e21, "1.5e+21"),
            (1e-7, "1e-7"),
            (0.000001, "0.000001"),
            (123456789012345680000.0, "123456789012345680000"),
            (f64::NAN, "NaN"),
            (f64::INFINITY, "Infinity"),
        ] {
            assert_eq!(js_number_to_string(v), want, "{v}");
        }
    }
}
