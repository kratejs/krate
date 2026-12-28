//! Expression evaluation.

use std::rc::Rc;

use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{Signed, ToPrimitive, Zero};
use oxc_ast::ast::*;
use oxc_syntax::operator::{
    AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator, UpdateOperator,
};

use super::{Abort, Evaluator, Hint, R};
use crate::builtins::{self, ErrorKind, Intrinsic, Native};
use crate::number::{to_int32, to_uint32};
use crate::strings::cmp_utf16;
use crate::value::{Env, FuncNode, JsStr, JsxNode, JsxValue, ObjectKind, Prop, Slot, Value};

/// A resolved reference for assignment and update.
pub(crate) enum Place<'a> {
    Symbol(oxc_syntax::symbol::SymbolId),
    Property(Value<'a>, JsStr<'a>),
}

impl<'a> Evaluator<'a, '_> {
    pub(crate) fn eval_expr(&mut self, e: &'a Expression<'a>, env: &Env<'a>) -> R<'a> {
        self.enter()?;
        let r = match self.tick(1) {
            Ok(()) => self.eval_expr_inner(e, env),
            Err(err) => Err(err),
        };
        self.leave();
        r
    }

    fn eval_expr_inner(&mut self, e: &'a Expression<'a>, env: &Env<'a>) -> R<'a> {
        match e {
            Expression::BooleanLiteral(b) => Ok(Value::Bool(b.value)),
            Expression::NullLiteral(_) => Ok(Value::Null),
            Expression::NumericLiteral(n) => Ok(Value::Number(n.value)),
            Expression::BigIntLiteral(b) => {
                match BigInt::parse_bytes(b.value.as_str().as_bytes(), 10) {
                    Some(v) => Ok(Value::BigInt(Rc::new(v))),
                    None => Err(self.decline("bigint literal")),
                }
            }
            Expression::StringLiteral(s) => match s.value.as_str() {
                Some(v) => Ok(Value::String(JsStr::Borrowed(v))),
                None => Err(self.decline("lone surrogate")),
            },
            Expression::RegExpLiteral(r) => {
                let flags = r.regex.flags.to_string();
                builtins::regexp::create(self, r.regex.pattern.text.as_str(), &flags, true)
            }
            Expression::TemplateLiteral(t) => self.eval_template(t, env),
            Expression::Identifier(id) => self.eval_identifier(id, env),
            Expression::ArrayExpression(a) => self.eval_array(a, env),
            Expression::ObjectExpression(o) => self.eval_object(o, env),
            Expression::FunctionExpression(f) => {
                Ok(self.make_closure(FuncNode::Function(f), env, None))
            }
            Expression::ArrowFunctionExpression(f) => {
                Ok(self.make_closure(FuncNode::Arrow(f), env, None))
            }
            Expression::ClassExpression(c) => self.eval_class(c, env, None),
            Expression::UnaryExpression(u) => self.eval_unary(u, env),
            Expression::UpdateExpression(u) => self.eval_update(u, env),
            Expression::BinaryExpression(b) => {
                if b.operator == BinaryOperator::In
                    && let Expression::PrivateInExpression(_) = &b.left
                {
                    return Err(self.decline("private name"));
                }
                let l = self.eval_expr(&b.left, env)?;
                let r = self.eval_expr(&b.right, env)?;
                self.binary(b.operator, &l, &r)
            }
            Expression::LogicalExpression(l) => {
                let left = self.eval_expr(&l.left, env)?;
                let take_right = match l.operator {
                    LogicalOperator::And => self.to_boolean(&left)?,
                    LogicalOperator::Or => !self.to_boolean(&left)?,
                    LogicalOperator::Coalesce => {
                        self.known(&left)?;
                        left.is_nullish()
                    }
                };
                if take_right {
                    self.eval_expr(&l.right, env)
                } else {
                    Ok(left)
                }
            }
            Expression::ConditionalExpression(c) => {
                let t = self.eval_expr(&c.test, env)?;
                if self.to_boolean(&t)? {
                    self.eval_expr(&c.consequent, env)
                } else {
                    self.eval_expr(&c.alternate, env)
                }
            }
            Expression::AssignmentExpression(a) => self.eval_assignment(a, env),
            Expression::SequenceExpression(s) => {
                let mut last = Value::Undefined;
                for e in &s.expressions {
                    last = self.eval_expr(e, env)?;
                }
                Ok(last)
            }
            Expression::ParenthesizedExpression(p) => self.eval_expr(&p.expression, env),
            Expression::CallExpression(_)
            | Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::PrivateFieldExpression(_) => {
                Ok(self.eval_opt(e, env)?.unwrap_or(Value::Undefined))
            }
            Expression::ChainExpression(c) => {
                let inner = match &c.expression {
                    ChainElement::CallExpression(call) => self.eval_call(call, env)?,
                    ChainElement::TSNonNullExpression(n) => self.eval_opt(&n.expression, env)?,
                    m @ (ChainElement::StaticMemberExpression(_)
                    | ChainElement::ComputedMemberExpression(_)
                    | ChainElement::PrivateFieldExpression(_)) => self
                        .eval_member_opt(m.as_member_expression().expect("member element"), env)?,
                };
                Ok(inner.unwrap_or(Value::Undefined))
            }
            Expression::NewExpression(n) => {
                let callee = self.eval_expr(&n.callee, env)?;
                let args = self.eval_args(&n.arguments, env)?;
                if !self.is_constructor(&callee) {
                    if callee.is_unknown() {
                        return Err(self.decline("new of unknown constructor"));
                    }
                    return Err(self.type_error());
                }
                self.construct(&callee, &args)
            }
            Expression::TaggedTemplateExpression(t) => {
                let tag = self.eval_expr(&t.tag, env)?;
                if let Value::Native(Native::StringRaw) = tag {
                    return self.string_raw_template(&t.quasi, env);
                }
                Err(self.decline("tagged template"))
            }
            Expression::ThisExpression(t) => self.eval_this(t.node_id.get(), env),
            Expression::JSXElement(j) => self.jsx(JsxNode::Element(j), env),
            Expression::JSXFragment(j) => self.jsx(JsxNode::Fragment(j), env),
            Expression::TSAsExpression(t) => self.eval_expr(&t.expression, env),
            Expression::TSSatisfiesExpression(t) => self.eval_expr(&t.expression, env),
            Expression::TSTypeAssertion(t) => self.eval_expr(&t.expression, env),
            Expression::TSNonNullExpression(t) => self.eval_expr(&t.expression, env),
            Expression::TSInstantiationExpression(t) => self.eval_expr(&t.expression, env),
            Expression::Super(_) => Err(self.decline("bare super")),
            Expression::AwaitExpression(_) => Err(self.decline("await")),
            Expression::YieldExpression(_) => Err(self.decline("yield")),
            Expression::ImportExpression(_) => Err(self.decline("dynamic import")),
            Expression::ImportMeta(m) => {
                self.env_reads.insert((self.cur, m.span.start));
                Err(self.decline("import.meta"))
            }
            Expression::NewTarget(_) => Err(self.decline("new.target")),
            Expression::PrivateInExpression(_) => Err(self.decline("private name")),
            Expression::V8IntrinsicExpression(_) => Err(self.decline("v8 intrinsic")),
        }
    }

    /// Creates a JSX value: its expressions run now, in source order. A
    /// declined expression is recorded as unknown; one that throws declines
    /// the element.
    pub(crate) fn jsx(&mut self, node: JsxNode<'a>, env: &Env<'a>) -> R<'a> {
        let mut values = Vec::new();
        match node {
            JsxNode::Element(el) => self.jsx_element_values(el, env, &mut values)?,
            JsxNode::Fragment(f) => self.jsx_children_values(&f.children, env, &mut values)?,
        }
        Ok(self.jsx_with_values(node, env, std::rc::Rc::new(values)))
    }

    /// A JSX value whose expressions already ran (a nested part of a tree).
    pub(crate) fn jsx_with_values(
        &mut self,
        node: JsxNode<'a>,
        env: &Env<'a>,
        values: std::rc::Rc<crate::value::JsxValues<'a>>,
    ) -> Value<'a> {
        let o = self.alloc(
            ObjectKind::Jsx(JsxValue {
                node,
                scope: env.clone(),
                values,
            }),
            Value::Intrinsic(Intrinsic::ObjectPrototype),
        );
        o.borrow_mut().extensible = false;
        Value::Object(o)
    }

    fn jsx_element_values(
        &mut self,
        el: &'a JSXElement<'a>,
        env: &Env<'a>,
        out: &mut crate::value::JsxValues<'a>,
    ) -> R<'a, ()> {
        for item in &el.opening_element.attributes {
            match item {
                JSXAttributeItem::Attribute(a) => match &a.value {
                    Some(JSXAttributeValue::ExpressionContainer(c)) => {
                        if let Some(e) = c.expression.as_expression() {
                            self.jsx_expr_value(e, env, out)?;
                        }
                    }
                    Some(JSXAttributeValue::Element(e)) => self.jsx_element_values(e, env, out)?,
                    Some(JSXAttributeValue::Fragment(f)) => {
                        self.jsx_children_values(&f.children, env, out)?
                    }
                    _ => {}
                },
                JSXAttributeItem::SpreadAttribute(s) => {
                    self.jsx_expr_value(&s.argument, env, out)?
                }
            }
        }
        self.jsx_children_values(&el.children, env, out)
    }

    fn jsx_children_values(
        &mut self,
        children: &'a [JSXChild<'a>],
        env: &Env<'a>,
        out: &mut crate::value::JsxValues<'a>,
    ) -> R<'a, ()> {
        for c in children {
            match c {
                JSXChild::ExpressionContainer(ec) => {
                    if let Some(e) = ec.expression.as_expression() {
                        self.jsx_expr_value(e, env, out)?;
                    }
                }
                JSXChild::Spread(s) => self.jsx_expr_value(&s.expression, env, out)?,
                JSXChild::Element(e) => self.jsx_element_values(e, env, out)?,
                JSXChild::Fragment(f) => self.jsx_children_values(&f.children, env, out)?,
                JSXChild::Text(_) => {}
            }
        }
        Ok(())
    }

    fn jsx_expr_value(
        &mut self,
        e: &'a Expression<'a>,
        env: &Env<'a>,
        out: &mut crate::value::JsxValues<'a>,
    ) -> R<'a, ()> {
        let v = match self.eval_expr(e, env) {
            Ok(v) => Some(v),
            Err(Abort::Decline(_)) => None,
            // A throw that depends on unknown input (its error is not fully
            // known) leaves the expression unknown.
            Err(Abort::Throw(t)) if t.contains_unknown() => None,
            // JavaScript would throw out of the element's creation; the
            // build declines the element rather than guess where.
            Err(Abort::Throw(_)) => return Err(self.decline("JSX expression throws at creation")),
        };
        let span = oxc_span::GetSpan::span(e);
        out.push(((span.start, span.end), v));
        Ok(())
    }

    pub(crate) fn eval_identifier(
        &mut self,
        id: &'a IdentifierReference<'a>,
        env: &Env<'a>,
    ) -> R<'a> {
        match self.symbol_of(id)? {
            Some(sym) => self.read_symbol(sym, env),
            None if builtins::browser_only_global(id.name.as_str()) => {
                Err(self.throw(ErrorKind::ReferenceError))
            }
            None => {
                if id.name == "process" {
                    self.env_reads.insert((self.cur, id.span.start));
                }
                if id.name == "globalThis" {
                    return Ok(self.global_this());
                }
                Ok(builtins::global(id.name.as_str()).unwrap_or(Value::Unknown))
            }
        }
    }

    fn eval_this(&mut self, node: oxc_syntax::node::NodeId, env: &Env<'a>) -> R<'a> {
        if let Some(frame) = env.func_frame() {
            return match frame.this.borrow().clone() {
                Some(v) => Ok(v),
                None => Err(self.throw(ErrorKind::ReferenceError)),
            };
        }
        // Outside any running function: module code has `this` undefined;
        // inside a function the evaluator is not running, it is unknown.
        if self.semantic().nodes().is_empty() {
            return Ok(Value::Unknown);
        }
        for kind in self.semantic().nodes().ancestor_kinds(node) {
            match kind {
                oxc_ast::AstKind::Function(_)
                | oxc_ast::AstKind::PropertyDefinition(_)
                | oxc_ast::AstKind::StaticBlock(_)
                | oxc_ast::AstKind::AccessorProperty(_) => return Ok(Value::Unknown),
                oxc_ast::AstKind::Program(_) => return Ok(Value::Undefined),
                _ => {}
            }
        }
        Ok(Value::Unknown)
    }

    fn eval_template(&mut self, t: &'a TemplateLiteral<'a>, env: &Env<'a>) -> R<'a> {
        let mut out = String::new();
        for (i, q) in t.quasis.iter().enumerate() {
            let Some(cooked) = &q.value.cooked else {
                return Err(self.throw(ErrorKind::SyntaxError));
            };
            match cooked.as_str() {
                Some(s) => out.push_str(s),
                None => return Err(self.decline("lone surrogate")),
            }
            if let Some(e) = t.expressions.get(i) {
                let v = self.eval_expr(e, env)?;
                let s = self.to_string(&v)?;
                out.push_str(&s);
                self.check_string_len(out.len())?;
            }
        }
        self.new_string(out)
    }

    fn string_raw_template(&mut self, t: &'a TemplateLiteral<'a>, env: &Env<'a>) -> R<'a> {
        let mut out = String::new();
        for (i, q) in t.quasis.iter().enumerate() {
            // Raw text normalises CRLF and CR to LF.
            out.push_str(
                &q.value
                    .raw
                    .as_str()
                    .replace("\r\n", "\n")
                    .replace('\r', "\n"),
            );
            if i + 1 < t.quasis.len()
                && let Some(e) = t.expressions.get(i)
            {
                let v = self.eval_expr(e, env)?;
                let s = self.to_string(&v)?;
                out.push_str(&s);
            }
        }
        self.new_string(out)
    }

    fn eval_array(&mut self, a: &'a ArrayExpression<'a>, env: &Env<'a>) -> R<'a> {
        let mut items: Vec<Option<Value<'a>>> = Vec::with_capacity(a.elements.len());
        for el in &a.elements {
            match el {
                ArrayExpressionElement::SpreadElement(s) => {
                    let v = self.eval_expr(&s.argument, env)?;
                    for x in self.iterate_to_vec(&v)? {
                        items.push(Some(x));
                    }
                }
                ArrayExpressionElement::Elision(_) => items.push(None),
                _ => {
                    let e = el.as_expression().expect("expression element");
                    items.push(Some(self.eval_expr(e, env)?));
                }
            }
        }
        self.new_array(items)
    }

    pub(crate) fn eval_property_key(
        &mut self,
        key: &'a PropertyKey<'a>,
        env: &Env<'a>,
    ) -> R<'a, JsStr<'a>> {
        match key {
            PropertyKey::StaticIdentifier(id) => Ok(JsStr::Borrowed(id.name.as_str())),
            PropertyKey::StaticStringLiteral(s) => match s.value.as_str() {
                Some(v) => Ok(JsStr::Borrowed(v)),
                None => Err(self.decline("lone surrogate")),
            },
            PropertyKey::StaticNumericLiteral(n) => {
                Ok(JsStr::from(crate::number::to_js_string(n.value)))
            }
            PropertyKey::StaticBigIntLiteral(b) => Ok(JsStr::Borrowed(b.value.as_str())),
            PropertyKey::PrivateIdentifier(p) => Ok(private_key(p.name.as_str())),
            _ => {
                let e = key.as_expression().expect("computed key");
                let v = self.eval_expr(e, env)?;
                self.to_property_key(&v)
            }
        }
    }

    fn eval_object(&mut self, o: &'a ObjectExpression<'a>, env: &Env<'a>) -> R<'a> {
        let obj = self.plain_object();
        for p in &o.properties {
            self.tick(1)?;
            match p {
                ObjectPropertyKind::ObjectProperty(p) => {
                    let proto_key = match &p.key {
                        PropertyKey::StaticIdentifier(id) => id.name.as_str() == "__proto__",
                        PropertyKey::StaticStringLiteral(s) => {
                            s.value.as_str() == Some("__proto__")
                        }
                        _ => false,
                    };
                    if proto_key && !p.shorthand {
                        let v = self.eval_expr(&p.value, env)?;
                        match v {
                            Value::Object(_) | Value::Null | Value::Intrinsic(_) => {
                                obj.borrow_mut().proto = v
                            }
                            Value::Unknown => return Err(self.decline("unknown prototype")),
                            Value::Native(_) => return Err(self.decline("function prototype")),
                            _ => {}
                        }
                        continue;
                    }
                    let key = self.eval_property_key(&p.key, env)?;
                    let v = match &p.value {
                        Expression::FunctionExpression(f) if f.id.is_none() => {
                            self.make_closure(FuncNode::Function(f), env, Some(key.clone()))
                        }
                        Expression::ArrowFunctionExpression(f) => {
                            self.make_closure(FuncNode::Arrow(f), env, Some(key.clone()))
                        }
                        Expression::ClassExpression(c) if c.id.is_none() => {
                            self.eval_class(c, env, Some(key.clone()))?
                        }
                        e => self.eval_expr(e, env)?,
                    };
                    self.charge(1)?;
                    self.define(&obj, key, v)?;
                }
                ObjectPropertyKind::MethodProperty(m) => {
                    let key = self.eval_property_key(&m.key, env)?;
                    let name = match m.kind {
                        ObjectMethodKind::Method => key.clone(),
                        ObjectMethodKind::Get => JsStr::from(format!("get {key}")),
                        ObjectMethodKind::Set => JsStr::from(format!("set {key}")),
                    };
                    let f = self.make_method(&m.value, env, name, &obj);
                    let mut d = obj.borrow_mut();
                    match m.kind {
                        ObjectMethodKind::Method => {
                            d.props.insert(key, Prop::data(f));
                        }
                        ObjectMethodKind::Get | ObjectMethodKind::Set => {
                            let (mut get, mut set) = match d.props.get(&key) {
                                Some(Prop {
                                    slot: Slot::Accessor { get, set },
                                    ..
                                }) => (get.clone(), set.clone()),
                                _ => (None, None),
                            };
                            if m.kind == ObjectMethodKind::Get {
                                get = Some(f);
                            } else {
                                set = Some(f);
                            }
                            d.props.insert(
                                key,
                                Prop {
                                    slot: Slot::Accessor { get, set },
                                    enumerable: true,
                                    writable: true,
                                    configurable: true,
                                },
                            );
                        }
                    }
                }
                ObjectPropertyKind::SpreadProperty(s) => {
                    let src = self.eval_expr(&s.argument, env)?;
                    self.copy_data_properties(&obj, &src, &[])?;
                }
            }
        }
        Ok(Value::Object(obj))
    }

    /// CopyDataProperties (object spread and rest).
    pub(crate) fn copy_data_properties(
        &mut self,
        target: &crate::value::Obj<'a>,
        src: &Value<'a>,
        excluded: &[JsStr<'a>],
    ) -> R<'a, ()> {
        match src {
            Value::Undefined | Value::Null => Ok(()),
            Value::Unknown => Err(self.decline("spread of unknown value")),
            Value::Bool(_) | Value::Number(_) | Value::BigInt(_) => Ok(()),
            Value::String(s) => {
                let chars: Vec<char> = s.chars().collect();
                for (i, c) in chars.into_iter().enumerate() {
                    if c.len_utf16() != 1 {
                        return Err(self.decline("spread of astral string"));
                    }
                    let k = JsStr::from(i.to_string());
                    if !excluded.contains(&k) {
                        self.define(target, k, Value::String(JsStr::from(c.to_string())))?;
                    }
                }
                Ok(())
            }
            Value::Native(_) | Value::Intrinsic(_) => Err(self.decline("spread of builtin")),
            Value::Object(o) => {
                if matches!(
                    o.borrow().kind,
                    ObjectKind::Map(_) | ObjectKind::Set(_) | ObjectKind::Jsx(_)
                ) {
                    // No own enumerable string keys beyond props.
                }
                let keys = self.own_keys(o, true)?;
                for k in keys {
                    if excluded.contains(&k) {
                        continue;
                    }
                    let v = self.get(src, &k)?;
                    self.charge(1)?;
                    self.define(target, k, v)?;
                }
                Ok(())
            }
        }
    }

    pub(crate) fn eval_args(
        &mut self,
        args: &'a [Argument<'a>],
        env: &Env<'a>,
    ) -> R<'a, Vec<Value<'a>>> {
        let mut out = Vec::with_capacity(args.len());
        for a in args {
            match a {
                Argument::SpreadElement(s) => {
                    let v = self.eval_expr(&s.argument, env)?;
                    out.extend(self.iterate_to_vec(&v)?);
                }
                _ => {
                    out.push(self.eval_expr(a.as_expression().expect("argument expression"), env)?)
                }
            }
        }
        Ok(out)
    }

    /// Evaluates a member or call that may short-circuit inside an optional
    /// chain; None means the chain short-circuited.
    pub(crate) fn eval_opt(
        &mut self,
        e: &'a Expression<'a>,
        env: &Env<'a>,
    ) -> R<'a, Option<Value<'a>>> {
        match e {
            Expression::CallExpression(c) => {
                self.enter()?;
                let r = self.eval_call(c, env);
                self.leave();
                r
            }
            Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::PrivateFieldExpression(_) => {
                self.eval_member_opt(e.as_member_expression().expect("member expression"), env)
            }
            Expression::TSNonNullExpression(n) => self.eval_opt(&n.expression, env),
            _ => self.eval_expr(e, env).map(Some),
        }
    }

    /// The object and key of a member expression; None when short-circuited.
    fn eval_member_ref(
        &mut self,
        m: &'a MemberExpression<'a>,
        env: &Env<'a>,
    ) -> R<'a, Option<(Value<'a>, JsStr<'a>, bool)>> {
        let (object, optional) = match m {
            MemberExpression::StaticMemberExpression(s) => (&s.object, s.optional),
            MemberExpression::ComputedMemberExpression(c) => (&c.object, c.optional),
            MemberExpression::PrivateFieldExpression(p) => (&p.object, p.optional),
        };
        if let Expression::Super(_) = object {
            let key = self.member_key(m, env)?;
            let home = self.super_base(env)?;
            return Ok(Some((home, key, true)));
        }
        let Some(obj) = self.eval_opt(object, env)? else {
            return Ok(None);
        };
        if optional {
            self.known(&obj)?;
            if obj.is_nullish() {
                return Ok(None);
            }
        }
        let key = self.member_key(m, env)?;
        Ok(Some((obj, key, false)))
    }

    fn member_key(&mut self, m: &'a MemberExpression<'a>, env: &Env<'a>) -> R<'a, JsStr<'a>> {
        match m {
            MemberExpression::StaticMemberExpression(s) => {
                Ok(JsStr::Borrowed(s.property.name.as_str()))
            }
            MemberExpression::ComputedMemberExpression(c) => {
                let k = self.eval_expr(&c.expression, env)?;
                self.to_property_key(&k)
            }
            MemberExpression::PrivateFieldExpression(p) => Ok(private_key(p.field.name.as_str())),
        }
    }

    /// The object `super.x` reads from: the home object's prototype.
    fn super_base(&mut self, env: &Env<'a>) -> R<'a> {
        let Some(frame) = env.func_frame() else {
            return Err(self.decline("super outside method"));
        };
        let Some(home) = &frame.home else {
            return Err(self.decline("super without home object"));
        };
        Ok(home.proto())
    }

    fn eval_member_opt(
        &mut self,
        m: &'a MemberExpression<'a>,
        env: &Env<'a>,
    ) -> R<'a, Option<Value<'a>>> {
        if self.no_env && self.is_env(m.object()) {
            let _ = self.eval_expr(m.object(), env);
            return Ok(Some(Value::Undefined));
        }
        let Some((obj, key, is_super)) = self.eval_member_ref(m, env)? else {
            return Ok(None);
        };
        if is_super {
            let this = self.eval_this_value(env)?;
            return self.get_with_receiver(&obj, &key, &this).map(Some);
        }
        self.get(&obj, &key).map(Some)
    }

    /// `process.env` of the global `process`, or `import.meta.env`.
    fn is_env(&mut self, e: &'a Expression<'a>) -> bool {
        let Expression::StaticMemberExpression(m) = e.without_parentheses() else {
            return false;
        };
        m.property.name == "env"
            && match m.object.without_parentheses() {
                Expression::ImportMeta(_) => true,
                Expression::Identifier(id) => {
                    id.name == "process" && matches!(self.symbol_of(id), Ok(None))
                }
                _ => false,
            }
    }

    fn eval_this_value(&mut self, env: &Env<'a>) -> R<'a> {
        match env.func_frame() {
            Some(frame) => match frame.this.borrow().clone() {
                Some(v) => Ok(v),
                None => Err(self.throw(ErrorKind::ReferenceError)),
            },
            None => Err(self.decline("this outside function")),
        }
    }

    /// [[Get]] on `base` with an explicit receiver (super property access).
    fn get_with_receiver(
        &mut self,
        base: &Value<'a>,
        key: &JsStr<'a>,
        receiver: &Value<'a>,
    ) -> R<'a> {
        match base {
            Value::Object(o) => match self.own_lookup(o, key)? {
                Some(Slot::Data(v)) => Ok(v),
                Some(Slot::Accessor { get: Some(g), .. }) => self.call(&g, receiver.clone(), &[]),
                Some(Slot::Accessor { get: None, .. }) => Ok(Value::Undefined),
                None => {
                    let p = o.proto();
                    self.get_with_receiver(&p, key, receiver)
                }
            },
            Value::Null => Ok(Value::Undefined),
            Value::Intrinsic(_) => match self.get(base, key)? {
                v @ Value::Native(_) => Ok(v),
                v => Ok(v),
            },
            _ => Err(self.decline("odd super base")),
        }
    }

    pub(crate) fn eval_call(
        &mut self,
        c: &'a CallExpression<'a>,
        env: &Env<'a>,
    ) -> R<'a, Option<Value<'a>>> {
        if let Expression::Super(_) = &c.callee {
            let args = self.eval_args(&c.arguments, env)?;
            return self.super_call(env, &args).map(Some);
        }
        let (callee, this) = match c.callee.as_member_expression() {
            Some(m) => {
                let Some((obj, key, is_super)) = self.eval_member_ref(m, env)? else {
                    return Ok(None);
                };
                if is_super {
                    let this = self.eval_this_value(env)?;
                    let f = self.get_with_receiver(&obj, &key, &this)?;
                    (f, this)
                } else {
                    let f = self.get(&obj, &key)?;
                    (f, obj)
                }
            }
            None => {
                let Some(f) = self.eval_opt(&c.callee, env)? else {
                    return Ok(None);
                };
                (f, Value::Undefined)
            }
        };
        if c.optional {
            self.known(&callee)?;
            if callee.is_nullish() {
                return Ok(None);
            }
        }
        let args = self.eval_args(&c.arguments, env)?;
        if callee.is_unknown() {
            return Err(self.decline("call of unknown function"));
        }
        if !self.is_callable(&callee) {
            return Err(self.type_error());
        }
        self.call_span = c.span;
        self.call(&callee, this, &args).map(Some)
    }

    pub(crate) fn is_constructor(&self, v: &Value<'a>) -> bool {
        match v {
            Value::Native(n) => n.is_constructor(),
            Value::Object(o) => match &o.borrow().kind {
                ObjectKind::Function(c) => {
                    matches!(
                        c.kind,
                        crate::value::FuncKind::Normal
                            | crate::value::FuncKind::BaseClass
                            | crate::value::FuncKind::DerivedClass
                    )
                }
                ObjectKind::Bound(_) => true,
                ObjectKind::Host(h) => h.0.is_constructor(),
                _ => false,
            },
            _ => false,
        }
    }

    fn eval_unary(&mut self, u: &'a UnaryExpression<'a>, env: &Env<'a>) -> R<'a> {
        match u.operator {
            UnaryOperator::Typeof => {
                // typeof of an unresolvable reference does not throw.
                if let Expression::Identifier(id) = &u.argument
                    && self.symbol_of(id)?.is_none()
                    && builtins::browser_only_global(id.name.as_str())
                {
                    return Ok(Value::str("undefined"));
                }
                let v = self.eval_expr(&u.argument, env)?;
                let t = self.typeof_str(&v)?;
                Ok(Value::str(t))
            }
            UnaryOperator::Delete => match &u.argument {
                e if e.is_member_expression() => {
                    let m = e.as_member_expression().expect("member");
                    let Some((obj, key, is_super)) = self.eval_member_ref(m, env)? else {
                        return Ok(Value::Bool(true));
                    };
                    if is_super {
                        return Err(self.throw(ErrorKind::ReferenceError));
                    }
                    self.delete_property(&obj, &key).map(Value::Bool)
                }
                Expression::ChainExpression(c) => {
                    let Some(m) = c.expression.as_member_expression() else {
                        return Err(self.decline("delete of chain call"));
                    };
                    let Some((obj, key, _)) = self.eval_member_ref(m, env)? else {
                        return Ok(Value::Bool(true));
                    };
                    self.delete_property(&obj, &key).map(Value::Bool)
                }
                Expression::Identifier(_) => Err(self.decline("delete of identifier")),
                e => {
                    self.eval_expr(e, env)?;
                    Ok(Value::Bool(true))
                }
            },
            UnaryOperator::Void => {
                self.eval_expr(&u.argument, env)?;
                Ok(Value::Undefined)
            }
            UnaryOperator::LogicalNot => {
                let v = self.eval_expr(&u.argument, env)?;
                Ok(Value::Bool(!self.to_boolean(&v)?))
            }
            UnaryOperator::UnaryPlus => {
                let v = self.eval_expr(&u.argument, env)?;
                Ok(Value::Number(self.to_number(&v)?))
            }
            UnaryOperator::UnaryNegation => {
                let v = self.eval_expr(&u.argument, env)?;
                match self.to_numeric(&v)? {
                    Value::BigInt(b) => Ok(Value::BigInt(Rc::new(-(*b).clone()))),
                    Value::Number(n) => Ok(Value::Number(-n)),
                    _ => unreachable!(),
                }
            }
            UnaryOperator::BitwiseNot => {
                let v = self.eval_expr(&u.argument, env)?;
                match self.to_numeric(&v)? {
                    Value::BigInt(b) => Ok(Value::BigInt(Rc::new(-(*b).clone() - 1))),
                    Value::Number(n) => Ok(Value::Number(f64::from(!to_int32(n)))),
                    _ => unreachable!(),
                }
            }
        }
    }

    pub(crate) fn resolve_place(
        &mut self,
        t: &'a SimpleAssignmentTarget<'a>,
        env: &Env<'a>,
    ) -> R<'a, Place<'a>> {
        match t {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => match self.symbol_of(id)? {
                Some(sym) => Ok(Place::Symbol(sym)),
                None => Err(self.decline("assignment to global")),
            },
            SimpleAssignmentTarget::TSAsExpression(e) => self.place_of_expr(&e.expression, env),
            SimpleAssignmentTarget::TSSatisfiesExpression(e) => {
                self.place_of_expr(&e.expression, env)
            }
            SimpleAssignmentTarget::TSNonNullExpression(e) => {
                self.place_of_expr(&e.expression, env)
            }
            SimpleAssignmentTarget::TSTypeAssertion(e) => self.place_of_expr(&e.expression, env),
            _ => {
                let m = t.as_member_expression().expect("member target");
                match self.eval_member_ref(m, env)? {
                    Some((obj, key, false)) => Ok(Place::Property(obj, key)),
                    Some((_, _, true)) => Err(self.decline("super property assignment")),
                    None => Err(self.decline("optional chain target")),
                }
            }
        }
    }

    fn place_of_expr(&mut self, e: &'a Expression<'a>, env: &Env<'a>) -> R<'a, Place<'a>> {
        match e {
            Expression::Identifier(id) => match self.symbol_of(id)? {
                Some(sym) => Ok(Place::Symbol(sym)),
                None => Err(self.decline("assignment to global")),
            },
            Expression::ParenthesizedExpression(p) => self.place_of_expr(&p.expression, env),
            Expression::TSAsExpression(t) => self.place_of_expr(&t.expression, env),
            Expression::TSNonNullExpression(t) => self.place_of_expr(&t.expression, env),
            _ => match e.as_member_expression() {
                Some(m) => match self.eval_member_ref(m, env)? {
                    Some((obj, key, false)) => Ok(Place::Property(obj, key)),
                    _ => Err(self.decline("odd assignment target")),
                },
                None => Err(self.decline("odd assignment target")),
            },
        }
    }

    pub(crate) fn read_place(&mut self, p: &Place<'a>, env: &Env<'a>) -> R<'a> {
        match p {
            Place::Symbol(sym) => self.read_symbol(*sym, env),
            Place::Property(obj, key) => self.get(obj, key),
        }
    }

    pub(crate) fn write_place(&mut self, p: &Place<'a>, env: &Env<'a>, v: Value<'a>) -> R<'a, ()> {
        match p {
            Place::Symbol(sym) => self.write_symbol(*sym, env, v),
            Place::Property(obj, key) => self.set(obj, key, v),
        }
    }

    fn eval_update(&mut self, u: &'a UpdateExpression<'a>, env: &Env<'a>) -> R<'a> {
        let place = self.resolve_place(&u.argument, env)?;
        let old = self.read_place(&place, env)?;
        let old = self.to_numeric(&old)?;
        let new = match &old {
            Value::Number(n) => Value::Number(if u.operator == UpdateOperator::Increment {
                n + 1.0
            } else {
                n - 1.0
            }),
            Value::BigInt(b) => {
                Value::BigInt(Rc::new(if u.operator == UpdateOperator::Increment {
                    (**b).clone() + 1
                } else {
                    (**b).clone() - 1
                }))
            }
            _ => unreachable!(),
        };
        self.write_place(&place, env, new.clone())?;
        Ok(if u.prefix { new } else { old })
    }

    fn eval_assignment(&mut self, a: &'a AssignmentExpression<'a>, env: &Env<'a>) -> R<'a> {
        if let Some(pattern) = a.left.as_assignment_target_pattern() {
            let v = self.eval_expr(&a.right, env)?;
            self.assign_pattern(pattern, v.clone(), env)?;
            return Ok(v);
        }
        let target = a.left.as_simple_assignment_target().expect("simple target");
        let place = self.resolve_place(target, env)?;
        let named = |e: &'a Expression<'a>| {
            matches!(e, Expression::ArrowFunctionExpression(_))
                || matches!(e, Expression::FunctionExpression(f) if f.id.is_none())
                || matches!(e, Expression::ClassExpression(c) if c.id.is_none())
        };
        match a.operator {
            AssignmentOperator::Assign => {
                let v = match (&place, &a.right) {
                    (Place::Symbol(sym), e) if named(e) => {
                        let name = JsStr::from(self.scoping().symbol_name(*sym).to_owned());
                        self.eval_named(e, env, name)?
                    }
                    _ => self.eval_expr(&a.right, env)?,
                };
                self.write_place(&place, env, v.clone())?;
                Ok(v)
            }
            op if op.is_logical() => {
                let unset = match &place {
                    Place::Property(object, key) => self.is_unset_global(object, key)?,
                    Place::Symbol(_) => false,
                };
                let cur = if unset {
                    Value::Undefined
                } else {
                    self.read_place(&place, env)?
                };
                let assign = match op {
                    AssignmentOperator::LogicalAnd => self.to_boolean(&cur)?,
                    AssignmentOperator::LogicalOr => !self.to_boolean(&cur)?,
                    _ => {
                        self.known(&cur)?;
                        cur.is_nullish()
                    }
                };
                if !assign {
                    return Ok(cur);
                }
                let v = match (&place, &a.right) {
                    (Place::Symbol(sym), e) if named(e) => {
                        let name = JsStr::from(self.scoping().symbol_name(*sym).to_owned());
                        self.eval_named(e, env, name)?
                    }
                    _ => self.eval_expr(&a.right, env)?,
                };
                self.write_place(&place, env, v.clone())?;
                Ok(v)
            }
            op => {
                let cur = self.read_place(&place, env)?;
                let rhs = self.eval_expr(&a.right, env)?;
                let bin = op.to_binary_operator().expect("arithmetic assignment");
                let v = self.binary(bin, &cur, &rhs)?;
                self.write_place(&place, env, v.clone())?;
                Ok(v)
            }
        }
    }

    /// Evaluates an anonymous function or class with NamedEvaluation.
    pub(crate) fn eval_named(
        &mut self,
        e: &'a Expression<'a>,
        env: &Env<'a>,
        name: JsStr<'a>,
    ) -> R<'a> {
        match e {
            Expression::ArrowFunctionExpression(f) => {
                Ok(self.make_closure(FuncNode::Arrow(f), env, Some(name)))
            }
            Expression::FunctionExpression(f) if f.id.is_none() => {
                Ok(self.make_closure(FuncNode::Function(f), env, Some(name)))
            }
            Expression::ClassExpression(c) if c.id.is_none() => self.eval_class(c, env, Some(name)),
            Expression::ParenthesizedExpression(p) => self.eval_expr(&p.expression, env),
            _ => self.eval_expr(e, env),
        }
    }

    /// Applies a binary operator to evaluated operands.
    pub(crate) fn binary(&mut self, op: BinaryOperator, l: &Value<'a>, r: &Value<'a>) -> R<'a> {
        use BinaryOperator as B;
        // Against null or undefined only its presence counts.
        let text = |v: &Value<'a>| matches!(v, Value::String(_));
        if op.is_equality() && text(l) && text(r) || op.is_compare() && !op.is_equality() {
            self.examine(l);
            self.examine(r);
        }
        match op {
            B::StrictEquality | B::StrictInequality => {
                self.known(l)?;
                self.known(r)?;
                let eq = l.strict_equals(r);
                Ok(Value::Bool(if op == B::StrictEquality { eq } else { !eq }))
            }
            B::Equality | B::Inequality => {
                let eq = self.loose_equals(l, r)?;
                Ok(Value::Bool(if op == B::Equality { eq } else { !eq }))
            }
            B::LessThan | B::GreaterThan | B::LessEqualThan | B::GreaterEqualThan => {
                let lp = self.to_primitive(l, Hint::Number)?;
                let rp = self.to_primitive(r, Hint::Number)?;
                let ord = self.compare(&lp, &rp)?;
                use std::cmp::Ordering as O;
                Ok(Value::Bool(match (op, ord) {
                    (_, None) => false,
                    (B::LessThan, Some(o)) => o == O::Less,
                    (B::GreaterThan, Some(o)) => o == O::Greater,
                    (B::LessEqualThan, Some(o)) => o != O::Greater,
                    (_, Some(o)) => o != O::Less,
                }))
            }
            B::Addition => {
                let lp = self.to_primitive(l, Hint::Default)?;
                let rp = self.to_primitive(r, Hint::Default)?;
                if matches!(lp, Value::String(_)) || matches!(rp, Value::String(_)) {
                    let ls = self.to_string(&lp)?;
                    let rs = self.to_string(&rp)?;
                    self.check_string_len(ls.len() + rs.len())?;
                    if ls.is_empty() {
                        return Ok(Value::String(rs));
                    }
                    if rs.is_empty() {
                        return Ok(Value::String(ls));
                    }
                    let mut s = String::with_capacity(ls.len() + rs.len());
                    s.push_str(&ls);
                    s.push_str(&rs);
                    return self.new_string(s);
                }
                self.arith(op, &lp, &rp)
            }
            B::Subtraction
            | B::Multiplication
            | B::Division
            | B::Remainder
            | B::Exponential
            | B::ShiftLeft
            | B::ShiftRight
            | B::ShiftRightZeroFill
            | B::BitwiseAnd
            | B::BitwiseOR
            | B::BitwiseXOR => self.arith(op, l, r),
            B::In => {
                let obj = match r {
                    Value::Object(_) | Value::Native(_) | Value::Intrinsic(_) => r.clone(),
                    Value::Unknown => return Err(self.decline("in on unknown value")),
                    _ => return Err(self.type_error()),
                };
                let key = self.to_property_key(l)?;
                self.has_property(&obj, &key).map(Value::Bool)
            }
            B::Instanceof => self.instance_of(l, r).map(Value::Bool),
        }
    }

    fn arith(&mut self, op: BinaryOperator, l: &Value<'a>, r: &Value<'a>) -> R<'a> {
        let ln = self.to_numeric(l)?;
        let rn = self.to_numeric(r)?;
        match (ln, rn) {
            (Value::Number(a), Value::Number(b)) => Ok(Value::Number(self.number_op(op, a, b)?)),
            (Value::BigInt(a), Value::BigInt(b)) => self.bigint_op(op, &a, &b),
            _ => Err(self.type_error()),
        }
    }

    fn number_op(&mut self, op: BinaryOperator, a: f64, b: f64) -> R<'a, f64> {
        use BinaryOperator as B;
        Ok(match op {
            B::Addition => a + b,
            B::Subtraction => a - b,
            B::Multiplication => a * b,
            B::Division => a / b,
            B::Remainder => {
                if b.is_infinite() && a.is_finite() {
                    a
                } else {
                    a % b
                }
            }
            B::Exponential => match builtins::math::pow(a, b) {
                Some(v) => v,
                None => return Err(self.decline("inexact power")),
            },
            B::ShiftLeft => f64::from(to_int32(a).wrapping_shl(to_uint32(b) & 31)),
            B::ShiftRight => f64::from(to_int32(a) >> (to_uint32(b) & 31)),
            B::ShiftRightZeroFill => f64::from(to_uint32(a) >> (to_uint32(b) & 31)),
            B::BitwiseAnd => f64::from(to_int32(a) & to_int32(b)),
            B::BitwiseOR => f64::from(to_int32(a) | to_int32(b)),
            B::BitwiseXOR => f64::from(to_int32(a) ^ to_int32(b)),
            _ => unreachable!(),
        })
    }

    fn bigint_op(&mut self, op: BinaryOperator, a: &BigInt, b: &BigInt) -> R<'a> {
        use BinaryOperator as B;
        let big = |v: BigInt| Ok(Value::BigInt(Rc::new(v)));
        if a.bits() > 1 << 16 || b.bits() > 1 << 16 {
            return Err(self.decline("bigint too large"));
        }
        match op {
            B::Addition => big(a + b),
            B::Subtraction => big(a - b),
            B::Multiplication => big(a * b),
            B::Division => {
                if b.is_zero() {
                    return Err(self.range_error());
                }
                big(a / b)
            }
            B::Remainder => {
                if b.is_zero() {
                    return Err(self.range_error());
                }
                big(a % b)
            }
            B::Exponential => {
                if b.is_negative() {
                    return Err(self.range_error());
                }
                let Some(e) = b.to_u32().filter(|e| u64::from(*e) * a.bits() <= 1 << 16) else {
                    return Err(self.decline("bigint too large"));
                };
                big(num_traits::pow::Pow::pow(a, e))
            }
            B::BitwiseAnd => big(a & b),
            B::BitwiseOR => big(a | b),
            B::BitwiseXOR => big(a ^ b),
            B::ShiftLeft | B::ShiftRight => {
                let Some(s) = b.to_i64().filter(|s| s.abs() <= 1 << 16) else {
                    return Err(self.decline("bigint shift"));
                };
                let s = if op == B::ShiftRight { -s } else { s };
                if s >= 0 {
                    big(a << s as usize)
                } else {
                    // Arithmetic shift right rounds toward negative infinity.
                    let d = BigInt::from(1) << (-s) as usize;
                    big(a.div_floor(&d))
                }
            }
            B::ShiftRightZeroFill => Err(self.type_error()),
            _ => unreachable!(),
        }
    }

    /// IsLessThan on primitives: Some(ordering) or None for undefined (NaN).
    pub(crate) fn compare(
        &mut self,
        l: &Value<'a>,
        r: &Value<'a>,
    ) -> R<'a, Option<std::cmp::Ordering>> {
        if let (Value::String(a), Value::String(b)) = (l, r) {
            return Ok(Some(cmp_utf16(a, b)));
        }
        use crate::builtins::global::string_to_bigint;
        match (l, r) {
            (Value::BigInt(a), Value::BigInt(b)) => return Ok(Some(a.cmp(b))),
            (Value::BigInt(a), Value::String(s)) => {
                return Ok(string_to_bigint(s).map(|b| (**a).cmp(&b)));
            }
            (Value::String(s), Value::BigInt(b)) => {
                return Ok(string_to_bigint(s).map(|a| a.cmp(b)));
            }
            _ => {}
        }
        if matches!(l, Value::BigInt(_)) || matches!(r, Value::BigInt(_)) {
            let a = self.to_numeric(l)?;
            let b = self.to_numeric(r)?;
            return Ok(match (&a, &b) {
                (Value::BigInt(x), Value::Number(y)) => cmp_bigint_number(x, *y),
                (Value::Number(x), Value::BigInt(y)) => {
                    cmp_bigint_number(y, *x).map(std::cmp::Ordering::reverse)
                }
                (Value::BigInt(x), Value::BigInt(y)) => Some(x.cmp(y)),
                (Value::Number(x), Value::Number(y)) => x.partial_cmp(y),
                _ => return Err(self.decline("comparison")),
            });
        }
        let a = self.to_number(l)?;
        let b = self.to_number(r)?;
        Ok(a.partial_cmp(&b))
    }

    /// IsLooselyEqual.
    pub(crate) fn loose_equals(&mut self, l: &Value<'a>, r: &Value<'a>) -> R<'a, bool> {
        self.known(l)?;
        self.known(r)?;
        let obj_like =
            |v: &Value<'a>| matches!(v, Value::Object(_) | Value::Native(_) | Value::Intrinsic(_));
        Ok(match (l, r) {
            (Value::Undefined | Value::Null, Value::Undefined | Value::Null) => true,
            (Value::Undefined | Value::Null, _) | (_, Value::Undefined | Value::Null) => false,
            (Value::Number(a), Value::String(_)) => {
                let b = self.to_number(r)?;
                *a == b
            }
            (Value::String(_), Value::Number(b)) => {
                let a = self.to_number(l)?;
                a == *b
            }
            (Value::BigInt(a), Value::String(s)) | (Value::String(s), Value::BigInt(a)) => {
                crate::builtins::global::string_to_bigint(s).is_some_and(|b| **a == b)
            }
            (Value::BigInt(a), Value::Number(x)) | (Value::Number(x), Value::BigInt(a)) => {
                cmp_bigint_number(a, *x) == Some(std::cmp::Ordering::Equal)
            }
            (Value::Bool(b), _) => {
                let n = Value::Number(f64::from(u8::from(*b)));
                return self.loose_equals(&n, r);
            }
            (_, Value::Bool(b)) => {
                let n = Value::Number(f64::from(u8::from(*b)));
                return self.loose_equals(l, &n);
            }
            (a, b) if obj_like(a) && obj_like(b) => a.strict_equals(b),
            (a, b) if obj_like(a) => {
                let p = self.to_primitive(a, Hint::Default)?;
                return self.loose_equals(&p, b);
            }
            (a, b) if obj_like(b) => {
                let p = self.to_primitive(b, Hint::Default)?;
                return self.loose_equals(a, &p);
            }
            (a, b) => a.strict_equals(b),
        })
    }

    fn instance_of(&mut self, l: &Value<'a>, r: &Value<'a>) -> R<'a, bool> {
        self.known(r)?;
        self.not_jsx(l)?;
        if !self.is_callable(r) {
            return Err(self.type_error());
        }
        if let Value::Object(o) = r
            && let ObjectKind::Bound(b) = &o.borrow().kind
        {
            let t = b.target.clone();
            return self.instance_of(l, &t);
        }
        let target_proto = self.get(r, &builtins::key("prototype"))?;
        let mut cur = match l {
            Value::Object(o) => o.proto(),
            Value::Native(_) => Value::Intrinsic(Intrinsic::FunctionPrototype),
            Value::Intrinsic(i) => builtins::intrinsic_proto(*i),
            Value::Unknown => return Err(self.decline("instanceof on unknown value")),
            _ => return Ok(false),
        };
        if !matches!(target_proto, Value::Object(_) | Value::Intrinsic(_)) {
            return Err(self.type_error());
        }
        loop {
            self.tick(1)?;
            if cur.strict_equals(&target_proto) {
                return Ok(true);
            }
            cur = match cur {
                Value::Object(o) => o.proto(),
                Value::Intrinsic(i) => builtins::intrinsic_proto(i),
                _ => return Ok(false),
            };
        }
    }
}

/// Compares a BigInt with a Number exactly. None when the number is NaN.
fn cmp_bigint_number(b: &BigInt, x: f64) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    if x.is_nan() {
        return None;
    }
    if x.is_infinite() {
        return Some(if x > 0.0 {
            Ordering::Less
        } else {
            Ordering::Greater
        });
    }
    let fl = x.floor();
    let fb: BigInt = num_traits::FromPrimitive::from_f64(fl)?;
    Some(match b.cmp(&fb) {
        Ordering::Equal if fl != x => Ordering::Less,
        o => o,
    })
}

impl From<Abort<'_>> for super::Decline {
    fn from(a: Abort<'_>) -> Self {
        match a {
            Abort::Decline(d) => d,
            Abort::Throw(_) => super::Decline {
                reason: "exception",
            },
        }
    }
}

/// The key a private member (`#name`) is stored under: hidden from
/// enumeration (see [`is_private_key`]) and from string keys a program can
/// write.
pub(crate) fn private_key<'a>(name: &str) -> JsStr<'a> {
    JsStr::from(format!("\0#{name}"))
}

pub(crate) fn is_private_key(key: &str) -> bool {
    key.starts_with("\0#")
}
