//! Closures, calls, constructors and classes.

use std::cell::RefCell;
use std::rc::Rc;

use oxc_ast::ast::*;
use oxc_syntax::scope::ScopeId;
use oxc_syntax::symbol::SymbolFlags;

use super::stmt::Completion;
use super::{Evaluator, R};
use crate::builtins::{self, ErrorKind, Intrinsic};
use crate::value::{
    Closure, Env, FuncFrame, FuncKind, FuncNode, JsStr, Obj, ObjectKind, Prop, Scope, Slot, Value,
};

fn param_count(params: &FormalParameters<'_>) -> usize {
    params
        .items
        .iter()
        .take_while(|p| {
            p.initializer.is_none() && !matches!(p.pattern, BindingPattern::AssignmentPattern(_))
        })
        .count()
}

impl<'a> Evaluator<'a, '_> {
    /// Creates a function object for a function or arrow node.
    pub(crate) fn make_closure(
        &mut self,
        node: FuncNode<'a>,
        env: &Env<'a>,
        name: Option<JsStr<'a>>,
    ) -> Value<'a> {
        let (kind, length, own_name, plain) = match node {
            FuncNode::Function(f) => {
                let plain = !f.generator && !f.r#async;
                (
                    FuncKind::Normal,
                    param_count(&f.params),
                    f.id.as_ref().map(|id| JsStr::Borrowed(id.name.as_str())),
                    plain,
                )
            }
            FuncNode::Arrow(f) => (FuncKind::Arrow, param_count(&f.params), None, false),
            FuncNode::Class(_) => unreachable!("classes are created by eval_class"),
        };
        let name = own_name.or(name).unwrap_or(JsStr::Borrowed(""));
        let generator = matches!(node, FuncNode::Function(f) if f.generator);
        let o = self.new_function_object(node, env, kind, name, length);
        if plain {
            let proto = self.plain_object();
            if let Some(prototypes) = &mut self.page_prototypes {
                prototypes.track(&proto);
            }
            proto.borrow_mut().props.insert(
                builtins::key("constructor"),
                Prop::hidden(Value::Object(o.clone())),
            );
            o.borrow_mut().props.insert(
                builtins::key("prototype"),
                Prop {
                    slot: Slot::Data(Value::Object(proto)),
                    enumerable: false,
                    writable: true,
                    configurable: false,
                },
            );
        } else if generator {
            o.borrow_mut()
                .props
                .insert(builtins::key("prototype"), Prop::hidden(Value::Unknown));
        }
        Value::Object(o)
    }

    /// Creates a method (object literal or class method) with a home object.
    pub(crate) fn make_method(
        &mut self,
        f: &'a Function<'a>,
        env: &Env<'a>,
        name: JsStr<'a>,
        home: &Obj<'a>,
    ) -> Value<'a> {
        let o = self.new_function_object(
            FuncNode::Function(f),
            env,
            FuncKind::Method,
            name,
            param_count(&f.params),
        );
        if let ObjectKind::Function(c) = &o.borrow().kind {
            *c.home.borrow_mut() = Some(home.clone());
        }
        if f.generator {
            o.borrow_mut()
                .props
                .insert(builtins::key("prototype"), Prop::hidden(Value::Unknown));
        }
        Value::Object(o)
    }

    fn new_function_object(
        &mut self,
        node: FuncNode<'a>,
        env: &Env<'a>,
        kind: FuncKind,
        name: JsStr<'a>,
        length: usize,
    ) -> Obj<'a> {
        let closure = Rc::new(Closure {
            node,
            env: env.clone(),
            kind,
            home: RefCell::new(None),
            class_proto: RefCell::new(None),
            parent: RefCell::new(None),
            fields: RefCell::new(Vec::new()),
        });
        let o = self.alloc(
            ObjectKind::Function(closure),
            Value::Intrinsic(Intrinsic::FunctionPrototype),
        );
        {
            let mut d = o.borrow_mut();
            let ro = |v| Prop {
                slot: Slot::Data(v),
                enumerable: false,
                writable: false,
                configurable: true,
            };
            d.props
                .insert(builtins::key("length"), ro(Value::Number(length as f64)));
            d.props
                .insert(builtins::key("name"), ro(Value::String(name)));
        }
        o
    }

    /// Declares the bindings of a scope instance: `var` and function names
    /// start as undefined, lexical bindings in their temporal dead zone.
    pub(crate) fn declare_scope(&mut self, scope_id: Option<ScopeId>, env: &Env<'a>) {
        let Some(scope_id) = scope_id else { return };
        let scoping = self.scoping();
        for &sym in scoping.get_bindings(scope_id).values() {
            let flags = scoping.symbol_flags(sym);
            if flags.intersects(SymbolFlags::FunctionScopedVariable | SymbolFlags::Function) {
                env.declare(sym, Some(Value::Undefined), true);
            } else if flags.contains(SymbolFlags::ConstVariable) {
                env.declare(sym, None, false);
            } else if flags.intersects(
                SymbolFlags::BlockScopedVariable | SymbolFlags::Class | SymbolFlags::CatchVariable,
            ) {
                env.declare(sym, None, true);
            }
        }
    }

    /// Instantiates function declarations of a statement list.
    pub(crate) fn hoist_functions(&mut self, stmts: &'a [Statement<'a>], env: &Env<'a>) {
        for s in stmts {
            if let Statement::FunctionDeclaration(f) = s
                && f.body.is_some()
                && let Some(id) = &f.id
                && let Some(sym) = id.symbol_id.get()
            {
                let v = self.make_closure(FuncNode::Function(f), env, None);
                env.declare(sym, Some(v), true);
            }
        }
    }

    pub(crate) fn call_closure(
        &mut self,
        c: &Rc<Closure<'a>>,
        fobj: &Obj<'a>,
        this: Value<'a>,
        args: &[Value<'a>],
    ) -> R<'a> {
        match c.kind {
            FuncKind::BaseClass | FuncKind::DerivedClass => return Err(self.type_error()),
            FuncKind::Arrow => {
                if let FuncNode::Arrow(f) = c.node
                    && f.r#async
                {
                    return Err(self.decline("async function"));
                }
                let env = self.new_scope(&c.env);
                return self.run_closure(c, fobj, &env, args);
            }
            FuncKind::Normal | FuncKind::Method => {}
        }
        let frame = Rc::new(FuncFrame {
            this: RefCell::new(Some(this)),
            home: c.home.borrow().clone(),
            new_target: Value::Undefined,
            callee: None,
        });
        self.epoch += 1;
        let env = Scope::new(c.env.clone(), Some(frame), self.epoch);
        self.run_closure(c, fobj, &env, args)
    }

    fn run_closure(
        &mut self,
        c: &Rc<Closure<'a>>,
        fobj: &Obj<'a>,
        env: &Env<'a>,
        args: &[Value<'a>],
    ) -> R<'a> {
        self.enter()?;
        self.tick(1)?;
        // The function's code resolves names in its own module.
        let prev = std::mem::replace(&mut self.cur, c.env.module);
        let r = match c.node {
            FuncNode::Function(f) => self.run_function(f, fobj, env, args),
            FuncNode::Arrow(f) => self.run_arrow(f, env, args),
            FuncNode::Class(_) => Err(self.type_error()),
        };
        self.cur = prev;
        self.leave();
        r
    }

    fn run_function(
        &mut self,
        f: &'a Function<'a>,
        fobj: &Obj<'a>,
        env: &Env<'a>,
        args: &[Value<'a>],
    ) -> R<'a> {
        if f.generator || f.r#async {
            return Err(self.decline("generator or async function"));
        }
        let Some(body) = &f.body else {
            return Err(self.decline("function without body"));
        };
        self.declare_scope(f.scope_id.get(), env);
        if f.r#type == FunctionType::FunctionExpression
            && let Some(id) = &f.id
            && let Some(sym) = id.symbol_id.get()
        {
            // The name of a function expression is an immutable binding of
            // the function itself; parameters of the same name override it.
            env.declare(sym, Some(Value::Object(fobj.clone())), false);
        }
        self.bind_params(&f.params, env, args)?;
        self.hoist_functions(&body.statements, env);
        match self.exec_stmts(&body.statements, env)? {
            Completion::Return(v) => Ok(v),
            _ => Ok(Value::Undefined),
        }
    }

    fn run_arrow(
        &mut self,
        f: &'a ArrowFunctionExpression<'a>,
        env: &Env<'a>,
        args: &[Value<'a>],
    ) -> R<'a> {
        self.declare_scope(f.scope_id.get(), env);
        self.bind_params(&f.params, env, args)?;
        let body = match &f.body {
            ArrowFunctionBody::FunctionBody(b) => b,
            e => return self.eval_expr(e.as_expression().expect("expression body"), env),
        };
        self.hoist_functions(&body.statements, env);
        match self.exec_stmts(&body.statements, env)? {
            Completion::Return(v) => Ok(v),
            _ => Ok(Value::Undefined),
        }
    }

    fn bind_params(
        &mut self,
        params: &'a FormalParameters<'a>,
        env: &Env<'a>,
        args: &[Value<'a>],
    ) -> R<'a, ()> {
        for (i, p) in params.items.iter().enumerate() {
            let mut v = args.get(i).cloned().unwrap_or(Value::Undefined);
            if let Some(init) = &p.initializer {
                self.known(&v)?;
                if matches!(v, Value::Undefined) {
                    v = match &p.pattern {
                        BindingPattern::BindingIdentifier(id) => {
                            self.eval_named(init, env, JsStr::Borrowed(id.name.as_str()))?
                        }
                        _ => self.eval_expr(init, env)?,
                    };
                }
            }
            self.bind_pattern(&p.pattern, v, env)?;
        }
        if let Some(rest) = &params.rest {
            let extra: Vec<Value<'a>> = args.iter().skip(params.items.len()).cloned().collect();
            let arr = self.new_array_values(extra)?;
            self.bind_pattern(&rest.rest.argument, arr, env)?;
        }
        Ok(())
    }

    pub(crate) fn construct_closure(
        &mut self,
        c: &Rc<Closure<'a>>,
        fobj: &Obj<'a>,
        args: &[Value<'a>],
        new_target: &Obj<'a>,
    ) -> R<'a> {
        match c.kind {
            FuncKind::Arrow | FuncKind::Method => Err(self.type_error()),
            FuncKind::Normal => {
                if let FuncNode::Function(f) = c.node
                    && (f.generator || f.r#async)
                {
                    return Err(self.type_error());
                }
                let proto = self.prototype_for(new_target)?;
                let obj = self.alloc(ObjectKind::Ordinary, proto);
                let frame = Rc::new(FuncFrame {
                    this: RefCell::new(Some(Value::Object(obj.clone()))),
                    home: None,
                    new_target: Value::Object(new_target.clone()),
                    callee: None,
                });
                self.epoch += 1;
                let env = Scope::new(c.env.clone(), Some(frame), self.epoch);
                let r = self.run_closure(c, fobj, &env, args)?;
                Ok(if matches!(r, Value::Object(_)) {
                    r
                } else {
                    Value::Object(obj)
                })
            }
            FuncKind::BaseClass | FuncKind::DerivedClass => {
                self.construct_class(c, args, new_target)
            }
        }
    }

    /// OrdinaryCreateFromConstructor: a new object whose prototype is
    /// `ctor.prototype`.
    pub(crate) fn object_for(&mut self, ctor: &Obj<'a>) -> R<'a> {
        let proto = self.prototype_for(ctor)?;
        Ok(Value::Object(self.alloc(ObjectKind::Ordinary, proto)))
    }

    /// `new` applied to a host constructor (directly or through `super`).
    pub(crate) fn construct_host(
        &mut self,
        h: &crate::host::HostFn<'a>,
        args: &[Value<'a>],
        new_target: &Obj<'a>,
    ) -> R<'a> {
        self.enter()?;
        self.tick(1)?;
        let span = std::mem::take(&mut self.call_span);
        let r = h.0.construct(
            &mut crate::host::HostCall {
                ev: self,
                span,
                this: Value::Undefined,
            },
            args,
            &Value::Object(new_target.clone()),
        );
        self.leave();
        match r? {
            v @ Value::Object(_) => Ok(v),
            _ => Err(self.type_error()),
        }
    }

    fn prototype_for(&mut self, ctor: &Obj<'a>) -> R<'a> {
        let p = self.get(&Value::Object(ctor.clone()), &builtins::key("prototype"))?;
        Ok(match p {
            Value::Object(_) | Value::Intrinsic(_) => p,
            Value::Unknown => return Err(self.decline("unknown prototype")),
            _ => Value::Intrinsic(Intrinsic::ObjectPrototype),
        })
    }

    fn construct_class(
        &mut self,
        c: &Rc<Closure<'a>>,
        args: &[Value<'a>],
        new_target: &Obj<'a>,
    ) -> R<'a> {
        let prev = std::mem::replace(&mut self.cur, c.env.module);
        let r = self.construct_class_in_module(c, args, new_target);
        self.cur = prev;
        r
    }

    fn construct_class_in_module(
        &mut self,
        c: &Rc<Closure<'a>>,
        args: &[Value<'a>],
        new_target: &Obj<'a>,
    ) -> R<'a> {
        let FuncNode::Class(class) = c.node else {
            return Err(self.type_error());
        };
        self.enter()?;
        let derived = c.kind == FuncKind::DerivedClass;
        let this = if derived {
            None
        } else {
            let proto = self.prototype_for(new_target)?;
            Some(Value::Object(self.alloc(ObjectKind::Ordinary, proto)))
        };
        let frame = Rc::new(FuncFrame {
            this: RefCell::new(this.clone()),
            home: c.class_proto.borrow().clone(),
            new_target: Value::Object(new_target.clone()),
            callee: Some(c.clone()),
        });
        self.epoch += 1;
        let env = Scope::new(c.env.clone(), Some(frame.clone()), self.epoch);
        let result = (|| {
            if let Some(t) = &this {
                self.init_fields(c, t)?;
            }
            let ctor = class.body.body.iter().find_map(|e| match e {
                ClassElement::MethodDefinition(m)
                    if m.kind == MethodDefinitionKind::Constructor =>
                {
                    Some(&m.value)
                }
                _ => None,
            });
            let ret = match ctor {
                Some(f) => {
                    let Some(body) = &f.body else {
                        return Err(self.decline("constructor without body"));
                    };
                    self.declare_scope(f.scope_id.get(), &env);
                    self.bind_params(&f.params, &env, args)?;
                    self.hoist_functions(&body.statements, &env);
                    match self.exec_stmts(&body.statements, &env)? {
                        Completion::Return(v) => v,
                        _ => Value::Undefined,
                    }
                }
                None => {
                    if derived {
                        self.super_call(&env, args)?;
                    }
                    Value::Undefined
                }
            };
            if let Value::Object(_) = ret {
                return Ok(ret);
            }
            if derived && !matches!(ret, Value::Undefined) {
                return Err(self.type_error());
            }
            match frame.this.borrow().clone() {
                Some(t) => Ok(t),
                None => Err(self.throw(ErrorKind::ReferenceError)),
            }
        })();
        self.leave();
        result
    }

    fn init_fields(&mut self, c: &Rc<Closure<'a>>, this: &Value<'a>) -> R<'a, ()> {
        let fields: Vec<_> = c.fields.borrow().clone();
        if fields.is_empty() {
            return Ok(());
        }
        let Value::Object(target) = this else {
            return Err(self.decline("field on non-object"));
        };
        for (key, init) in fields {
            let v = match init {
                Some(e) => {
                    let frame = Rc::new(FuncFrame {
                        this: RefCell::new(Some(this.clone())),
                        home: c.class_proto.borrow().clone(),
                        new_target: Value::Undefined,
                        callee: None,
                    });
                    self.epoch += 1;
                    let env = Scope::new(c.env.clone(), Some(frame), self.epoch);
                    self.eval_named(e, &env, key.clone())?
                }
                None => Value::Undefined,
            };
            self.writable(target)?;
            let private = super::expr::is_private_key(key.as_str());
            self.define(target, key.clone(), v)?;
            if private && let Some(p) = target.borrow_mut().props.get_mut(&key) {
                p.enumerable = false;
            }
        }
        Ok(())
    }

    /// `super(...args)` in a derived constructor.
    pub(crate) fn super_call(&mut self, env: &Env<'a>, args: &[Value<'a>]) -> R<'a> {
        let Some(frame) = env.func_frame() else {
            return Err(self.decline("super call outside constructor"));
        };
        let Some(callee) = frame.callee.clone() else {
            return Err(self.decline("super call outside constructor"));
        };
        let parent = callee.parent.borrow().clone();
        let Some(Value::Object(parent)) = parent else {
            return Err(self.decline("super call to builtin or null"));
        };
        let Value::Object(new_target) = frame.new_target.clone() else {
            return Err(self.decline("super call without new.target"));
        };
        let kind = parent.borrow().kind.clone_callee();
        let result = match kind {
            Some(Ok(pc)) => self.construct_closure(&pc, &parent, args, &new_target)?,
            Some(Err(h)) => self.construct_host(&h, args, &new_target)?,
            None => return Err(self.decline("super call to non-closure")),
        };
        if frame.this.borrow().is_some() {
            return Err(self.throw(ErrorKind::ReferenceError));
        }
        *frame.this.borrow_mut() = Some(result.clone());
        self.init_fields(&callee, &result)?;
        Ok(Value::Undefined)
    }

    /// ClassDefinitionEvaluation.
    pub(crate) fn eval_class(
        &mut self,
        class: &'a Class<'a>,
        env: &Env<'a>,
        name: Option<JsStr<'a>>,
    ) -> R<'a> {
        if !class.decorators.is_empty() {
            return Err(self.decline("decorators"));
        }
        let class_env = self.new_scope(env);
        self.declare_scope(class.scope_id.get(), &class_env);
        let (proto_parent, ctor_parent) = match &class.heritage {
            None => (Value::Intrinsic(Intrinsic::ObjectPrototype), None),
            Some(h) => {
                let sup = self.eval_expr(&h.expression, &class_env)?;
                match &sup {
                    Value::Null => (Value::Null, None),
                    Value::Object(o)
                        if self.is_constructor(&sup)
                            && matches!(
                                o.borrow().kind,
                                ObjectKind::Function(_) | ObjectKind::Host(_)
                            ) =>
                    {
                        let pp = self.get(&sup, &builtins::key("prototype"))?;
                        match pp {
                            Value::Object(_) | Value::Null => (pp, Some(sup.clone())),
                            Value::Unknown => return Err(self.decline("unknown prototype")),
                            _ => return Err(self.type_error()),
                        }
                    }
                    Value::Unknown => return Err(self.decline("unknown superclass")),
                    Value::Native(_) => return Err(self.decline("builtin superclass")),
                    _ => return Err(self.type_error()),
                }
            }
        };
        let derived = class.heritage.is_some();
        let proto = self.alloc(ObjectKind::Ordinary, proto_parent);
        let class_name = class
            .id
            .as_ref()
            .map(|id| JsStr::Borrowed(id.name.as_str()))
            .or(name)
            .unwrap_or(JsStr::Borrowed(""));
        let ctor_len = class
            .body
            .body
            .iter()
            .find_map(|e| match e {
                ClassElement::MethodDefinition(m)
                    if m.kind == MethodDefinitionKind::Constructor =>
                {
                    Some(param_count(&m.value.params))
                }
                _ => None,
            })
            .unwrap_or(0);
        let kind = if derived {
            FuncKind::DerivedClass
        } else {
            FuncKind::BaseClass
        };
        let f = self.new_function_object(
            FuncNode::Class(class),
            &class_env,
            kind,
            class_name,
            ctor_len,
        );
        if let Some(p) = &ctor_parent {
            f.borrow_mut().proto = p.clone();
        }
        let closure = match &f.borrow().kind {
            ObjectKind::Function(c) => c.clone(),
            _ => unreachable!(),
        };
        *closure.class_proto.borrow_mut() = Some(proto.clone());
        *closure.parent.borrow_mut() = ctor_parent;
        *closure.home.borrow_mut() = Some(proto.clone());
        f.borrow_mut().props.insert(
            builtins::key("prototype"),
            Prop {
                slot: Slot::Data(Value::Object(proto.clone())),
                enumerable: false,
                writable: false,
                configurable: false,
            },
        );
        proto.borrow_mut().props.insert(
            builtins::key("constructor"),
            Prop::hidden(Value::Object(f.clone())),
        );

        enum Static<'a> {
            Field(JsStr<'a>, Option<&'a Expression<'a>>),
            Block(&'a StaticBlock<'a>),
        }
        let mut statics: Vec<Static<'a>> = Vec::new();
        let mut fields = Vec::new();
        for el in &class.body.body {
            self.tick(1)?;
            match el {
                ClassElement::MethodDefinition(m) => {
                    if m.kind == MethodDefinitionKind::Constructor
                        || m.r#type == MethodDefinitionType::TSAbstractMethodDefinition
                        || m.value.body.is_none()
                    {
                        continue;
                    }
                    if !m.decorators.is_empty() {
                        return Err(self.decline("decorators"));
                    }
                    let key = self.eval_property_key(&m.key, &class_env)?;
                    let target = if m.r#static { f.clone() } else { proto.clone() };
                    let fname = match m.kind {
                        MethodDefinitionKind::Get => JsStr::from(format!("get {key}")),
                        MethodDefinitionKind::Set => JsStr::from(format!("set {key}")),
                        _ => key.clone(),
                    };
                    let method = self.make_method(&m.value, &class_env, fname, &target);
                    let mut d = target.borrow_mut();
                    match m.kind {
                        MethodDefinitionKind::Get | MethodDefinitionKind::Set => {
                            let (mut get, mut set) = match d.props.get(&key) {
                                Some(Prop {
                                    slot: Slot::Accessor { get, set },
                                    ..
                                }) => (get.clone(), set.clone()),
                                _ => (None, None),
                            };
                            if m.kind == MethodDefinitionKind::Get {
                                get = Some(method);
                            } else {
                                set = Some(method);
                            }
                            d.props.insert(
                                key,
                                Prop {
                                    slot: Slot::Accessor { get, set },
                                    enumerable: false,
                                    writable: true,
                                    configurable: true,
                                },
                            );
                        }
                        _ => {
                            d.props.insert(key, Prop::hidden(method));
                        }
                    }
                }
                ClassElement::PropertyDefinition(p) => {
                    if p.r#type == PropertyDefinitionType::TSAbstractPropertyDefinition || p.declare
                    {
                        continue;
                    }
                    if !p.decorators.is_empty() {
                        return Err(self.decline("decorators"));
                    }
                    let key = self.eval_property_key(&p.key, &class_env)?;
                    if p.r#static {
                        statics.push(Static::Field(key, p.value.as_ref()));
                    } else {
                        fields.push((key, p.value.as_ref()));
                    }
                }
                ClassElement::StaticBlock(b) => statics.push(Static::Block(b)),
                ClassElement::AccessorProperty(_) => return Err(self.decline("auto accessor")),
                ClassElement::TSIndexSignature(_) => {}
            }
        }
        *closure.fields.borrow_mut() = fields;
        if let Some(id) = &class.id
            && let Some(sym) = id.symbol_id.get()
        {
            if class_env.get(sym).is_some() {
                class_env.set(sym, Value::Object(f.clone()));
            } else {
                class_env.declare(sym, Some(Value::Object(f.clone())), false);
            }
        }
        let fv = Value::Object(f.clone());
        for s in statics {
            let frame = Rc::new(FuncFrame {
                this: RefCell::new(Some(fv.clone())),
                home: Some(f.clone()),
                new_target: Value::Undefined,
                callee: None,
            });
            self.epoch += 1;
            let senv = Scope::new(class_env.clone(), Some(frame), self.epoch);
            match s {
                Static::Field(key, init) => {
                    let v = match init {
                        Some(e) => self.eval_named(e, &senv, key.clone())?,
                        None => Value::Undefined,
                    };
                    let private = super::expr::is_private_key(key.as_str());
                    self.define(&f, key.clone(), v)?;
                    if private && let Some(p) = f.borrow_mut().props.get_mut(&key) {
                        p.enumerable = false;
                    }
                }
                Static::Block(b) => {
                    self.declare_scope(b.scope_id.get(), &senv);
                    self.hoist_functions(&b.body, &senv);
                    self.exec_stmts(&b.body, &senv)?;
                }
            }
        }
        Ok(fv)
    }
}
