//! Class components: `class X extends Component` as a component that runs
//! once, driven by the runtime's class controller (`__krateClass`).
//!
//! ```text
//! function X(props) {
//!   return untrack(() => {
//!     const [$cs, $setCs] = createSignal(initialState);
//!     let $this;                       // the controller's instance
//!     const handler = () => ...;       // fields and methods, this -> $this
//!     $this = $$classInstance(props, $cs, $setCs, { lifecycles, statics });
//!     ...render, lowered like a function component's body...
//!   });
//! }
//! ```
//!
//! The controller batches setState, runs the lifecycles in React's order
//! and commits state to `$cs` and props to the props object's getters, so
//! the render's bindings read `$cs()` for `this.state` and `props` for
//! `this.props` and only change when an update commits.

use oxc_allocator::TakeIn;
use oxc_ast::ast::*;
use oxc_ast_visit::VisitMut;
use oxc_span::SPAN;
use oxc_str::Ident;

use super::lower::{Bind, Frame, Lower};
use super::scan::RenderKind;

/// What `this` means while lowering a class member.
#[derive(Clone, Copy)]
pub(crate) struct ClassThis<'a> {
    /// In field initializers and the constructor: the instance does not
    /// exist yet, `this.props` is the props object.
    pub constructing: bool,
    pub this: Ident<'a>,
    pub props: Ident<'a>,
    pub state: Ident<'a>,
    pub context: Ident<'a>,
    /// Inside render: `this.state` is the committed-state signal.
    pub in_render: bool,
}

impl<'a> Lower<'a, '_> {
    /// Lowers a class component declaration or expression into a function
    /// component in place.
    pub fn lower_class(&mut self, c: &mut Class<'a>, pure: bool) {
        let name =
            c.id.as_ref()
                .map_or("Component", |i| i.name.as_str())
                .to_owned();
        let props = self.fresh("props");
        let state = self.fresh("cs");
        let set_state = self.fresh("setCs");
        let this = self.fresh("this");
        let context = self.fresh("ctx");
        let set_context = self.fresh("setCtx");
        let cx = ClassThis {
            constructing: false,
            this,
            props,
            state,
            context,
            in_render: false,
        };

        let mut initial_state: Option<Expression<'a>> = None;
        let mut fields: Vec<Statement<'a>> = Vec::new();
        let mut after: Vec<Statement<'a>> = Vec::new();
        let mut spec: Vec<ObjectPropertyKind<'a>> = Vec::new();
        let mut exposed: Vec<ObjectPropertyKind<'a>> = Vec::new();
        let mut render: Option<oxc_allocator::ArenaBox<'a, Function<'a>>> = None;
        let mut context_type: Option<Expression<'a>> = None;
        spec.push(self.g.prop("name", self.g.str(&name)));
        if pure {
            spec.push(self.g.prop("pure", self.g.bool(true)));
        }

        let saved = self.class_this.replace(cx);
        let mut body = c.body.body.take_in(&self.g);
        if let Some(inherited) = self.inherited.remove(&c.span.start) {
            body.extend(inherited);
        }
        for el in body {
            match el {
                ClassElement::MethodDefinition(mut m) => {
                    let Some(key) = m
                        .key
                        .static_name()
                        .and_then(|n| n.as_str().map(str::to_owned))
                    else {
                        continue;
                    };
                    if m.kind == MethodDefinitionKind::Constructor {
                        if let Some(c) = self.class_this.as_mut() {
                            c.constructing = true;
                        }
                        if let Some(b) = m.value.body.as_mut() {
                            for s in b.statements.take_in(&self.g) {
                                self.constructor_statement(s, &mut initial_state, &mut after);
                            }
                        }
                        if let Some(c) = self.class_this.as_mut() {
                            c.constructing = false;
                        }
                        continue;
                    }
                    if key == "render" && !m.r#static {
                        render = Some(self.g.boxed(m.value.take_in(&self.g)));
                        continue;
                    }
                    if m.r#static {
                        match key.as_str() {
                            "getDerivedStateFromProps" | "getDerivedStateFromError" => {
                                let f = self.function_value(self.g.boxed(m.value.take_in(&self.g)));
                                spec.push(self.g.prop(&key, f));
                            }
                            _ => {}
                        }
                        continue;
                    }
                    let f = self.function_value(self.g.boxed(m.value.take_in(&self.g)));
                    let lifecycle = matches!(
                        key.as_str(),
                        "componentDidMount"
                            | "componentDidUpdate"
                            | "componentWillUnmount"
                            | "componentDidCatch"
                            | "shouldComponentUpdate"
                            | "getSnapshotBeforeUpdate"
                            | "componentWillReceiveProps"
                            | "componentWillUpdate"
                            | "UNSAFE_componentWillReceiveProps"
                            | "UNSAFE_componentWillUpdate"
                    );
                    if lifecycle {
                        let k = key.strip_prefix("UNSAFE_").unwrap_or(&key).to_owned();
                        spec.push(self.g.prop(&k, f));
                    } else {
                        // A method: a local the render can call, and on the
                        // instance for refs.
                        let local = self.member_local(&key);
                        fields.push(self.g.const_decl(local.as_str(), f));
                        exposed.push(self.g.prop(&key, self.g.id(local.as_str())));
                    }
                }
                ClassElement::PropertyDefinition(mut p) => {
                    let Some(key) = p
                        .key
                        .static_name()
                        .and_then(|n| n.as_str().map(str::to_owned))
                    else {
                        continue;
                    };
                    let value = p.value.take();
                    if p.r#static {
                        match key.as_str() {
                            "defaultProps"
                            | "getDerivedStateFromProps"
                            | "getDerivedStateFromError" => {
                                if let Some(v) = value {
                                    let v = self.lowered(v);
                                    spec.push(self.g.prop(&key, v));
                                }
                            }
                            "contextType" => context_type = value,
                            "contextTypes" | "childContextTypes" => {
                                self.error(
                                    "KR8005",
                                    p.span,
                                    format!("{name} uses legacy context ({key}), which React 19 removed: use createContext with static contextType or useContext"),
                                );
                            }
                            _ => {}
                        }
                        continue;
                    }
                    if key == "state" {
                        if let Some(c) = self.class_this.as_mut() {
                            c.constructing = true;
                        }
                        initial_state = value.map(|v| self.lowered(v));
                        if let Some(c) = self.class_this.as_mut() {
                            c.constructing = false;
                        }
                        continue;
                    }
                    let Some(v) = value else { continue };
                    let is_fn = matches!(
                        v.without_parentheses(),
                        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
                    );
                    let v = self.lowered(v);
                    if is_fn {
                        let local = self.member_local(&key);
                        fields.push(self.g.const_decl(local.as_str(), v));
                        exposed.push(self.g.prop(&key, self.g.id(local.as_str())));
                    } else {
                        // An instance field, set once the instance exists.
                        let target = self.g.member(self.g.id(this.as_str()), &key);
                        after.push(self.assign(target, v));
                    }
                }
                _ => {}
            }
        }
        if let Some(ctx) = context_type {
            let ctx = self.lowered(ctx);
            let f = self.cl("useContext");
            spec.push(self.g.prop("context", self.g.call(f, vec![ctx])));
            spec.push(self.g.prop("setContext", self.g.id(set_context.as_str())));
        }
        if !exposed.is_empty() {
            let obj = self.g.object(exposed);
            spec.push(self.g.prop("expose", self.g.arrow(&[], obj)));
        }

        // The function component.
        let mut out: Vec<Statement<'a>> = Vec::new();
        let sig = self.rt("createSignal");
        let init = initial_state.unwrap_or_else(|| self.g.object(vec![]));
        let pair = self.g.array_pattern(&[state.as_str(), set_state.as_str()]);
        out.push(self.g.declare(
            VariableDeclarationKind::Const,
            pair,
            self.g.call(sig, vec![init]),
        ));
        let ctx_pair = self
            .g
            .array_pattern(&[context.as_str(), set_context.as_str()]);
        let sig = self.rt("createSignal");
        out.push(self.g.declare(
            VariableDeclarationKind::Const,
            ctx_pair,
            self.g.call(sig, vec![self.g.undefined()]),
        ));
        out.push(Statement::new_variable_declaration(
            SPAN,
            VariableDeclarationKind::Let,
            self.g.vec_from([VariableDeclarator::new(
                SPAN,
                self.g.binding(this.as_str()),
                None,
                None,
                false,
                &self.g,
            )]),
            false,
            &self.g,
        ));
        out.extend(fields);
        let f = self.cl("classInstance");
        let call = self.g.call(
            f,
            vec![
                self.g.id(props.as_str()),
                self.g.id(state.as_str()),
                self.g.id(set_state.as_str()),
                self.g.object(spec),
            ],
        );
        out.push(self.assign_stmt(self.g.id(this.as_str()), call));
        out.extend(after);

        // The render, lowered like a function component body.
        let render_fn = self.fresh("render");
        self.frames.push(Frame {
            props: Some(props),
            getters: vec![state, context],
            render: render_fn,
            first_trigger: None,
            form_status: None,
        });
        if let Some(cx) = self.class_this.as_mut() {
            cx.in_render = true;
        }
        if let Some(mut r) = render
            && let Some(b) = r.body.as_mut()
        {
            let stmts: Vec<Statement<'a>> = b.statements.take_in(&self.g).into_iter().collect();
            self.class_depth += 1;
            self.render_body(RenderKind::Component, stmts, &mut out);
            self.class_depth -= 1;
        }
        let frame = self.frames.pop().expect("frame");
        if frame.first_trigger.is_some() {
            let items = vec![
                self.g.call(self.g.id(state.as_str()), vec![]),
                self.g.call(self.g.id(context.as_str()), vec![]),
            ];
            let arr = self.g.array(items);
            out.insert(
                0,
                self.g
                    .const_decl(render_fn.as_str(), self.g.arrow(&[], arr)),
            );
        }
        self.class_this = saved;

        let inner = self.g.arrow_block(&[], out);
        let untrack = self.rt("untrack");
        let body = FunctionBody::boxed(
            SPAN,
            self.g.vec(),
            self.g
                .vec_from([self.g.ret(self.g.call(untrack, vec![inner]))]),
            &self.g,
        );
        let params = self.g.params(&[props.as_str()]);
        self.class_fn = Some((c.span, params, body));
        let _ = self
            .binds
            .get(&oxc_syntax::symbol::SymbolId::new(0))
            .map(|_: &Bind<'a>| ());
    }

    /// `this.x = v` and friends in a constructor.
    fn constructor_statement(
        &mut self,
        mut s: Statement<'a>,
        initial_state: &mut Option<Expression<'a>>,
        after: &mut Vec<Statement<'a>>,
    ) {
        if let Statement::ExpressionStatement(es) = &mut s {
            match &mut es.expression {
                // super(props)
                Expression::CallExpression(c) if matches!(c.callee, Expression::Super(_)) => return,
                Expression::AssignmentExpression(a) => {
                    if let AssignmentTarget::StaticMemberExpression(m) = &a.left
                        && matches!(m.object, Expression::ThisExpression(_))
                    {
                        let key = m.property.name.as_str().to_owned();
                        if key == "state" {
                            let v = a.right.take_in(&self.g);
                            *initial_state = Some(self.lowered(v));
                            return;
                        }
                        // this.handle = this.handle.bind(this): methods are
                        // already bound.
                        if let Expression::CallExpression(c) = &a.right
                            && let Some(mem) = c.callee.as_member_expression()
                            && mem.static_property_name().and_then(|n| n.as_str()) == Some("bind")
                        {
                            return;
                        }
                    }
                }
                _ => {}
            }
        }
        self.visit_statement(&mut s);
        after.push(s);
    }

    /// A method or arrow field as a function value with `this` lowered.
    fn function_value(&mut self, f: oxc_allocator::ArenaBox<'a, Function<'a>>) -> Expression<'a> {
        let mut e = Expression::FunctionExpression(f);
        let was = self.class_this.map(|c| c.in_render);
        if let Some(c) = self.class_this.as_mut() {
            c.in_render = false;
        }
        self.visit_expression(&mut e);
        if let (Some(c), Some(w)) = (self.class_this.as_mut(), was) {
            c.in_render = w;
        }
        e
    }

    pub fn member_local(&mut self, key: &str) -> Ident<'a> {
        self.g.ident(&format!("{}m_{key}", self.prefix))
    }

    fn assign(&self, target: Expression<'a>, value: Expression<'a>) -> Statement<'a> {
        let t = match target {
            Expression::StaticMemberExpression(m) => AssignmentTarget::StaticMemberExpression(m),
            Expression::Identifier(id) => AssignmentTarget::AssignmentTargetIdentifier(id),
            _ => return self.g.expr_stmt(value),
        };
        let e = Expression::new_assignment_expression(
            SPAN,
            AssignmentOperator::Assign,
            t,
            value,
            &self.g,
        );
        self.g.expr_stmt(e)
    }

    fn assign_stmt(&self, target: Expression<'a>, value: Expression<'a>) -> Statement<'a> {
        self.assign(target, value)
    }

    /// `this` inside a class member.
    pub fn lower_this_member(&mut self, e: &mut Expression<'a>) -> bool {
        let Some(cx) = self.class_this else {
            return false;
        };
        match e {
            Expression::StaticMemberExpression(m)
                if matches!(m.object, Expression::ThisExpression(_)) =>
            {
                let key = m.property.name.as_str();
                let new = match key {
                    "state" if cx.in_render => self.g.call(self.g.id(cx.state.as_str()), vec![]),
                    "props" if cx.in_render || cx.constructing => self.g.id(cx.props.as_str()),
                    "context" if cx.in_render => {
                        self.g.call(self.g.id(cx.context.as_str()), vec![])
                    }
                    "refs" => {
                        self.error(
                            "KR5003",
                            m.span,
                            "string refs (this.refs) were removed in React 19: use createRef or a callback ref",
                        );
                        return false;
                    }
                    _ if self.class_members.contains(key) => {
                        self.g.id(&format!("{}m_{key}", self.prefix))
                    }
                    _ => self.g.member(self.g.id(cx.this.as_str()), key),
                };
                *e = new;
                true
            }
            Expression::ThisExpression(_) => {
                *e = self.g.id(cx.this.as_str());
                true
            }
            _ => false,
        }
    }
}
