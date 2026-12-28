//! Statement execution.

use oxc_ast::ast::*;

use super::{Abort, Evaluator, R};
use crate::value::{Env, Scope, Value};

/// Completion of a statement.
#[derive(Debug)]
pub(crate) enum Completion<'a> {
    Normal,
    Return(Value<'a>),
    Break(Option<&'a str>),
    Continue(Option<&'a str>),
}

enum LoopCtl<'a> {
    Next,
    Exit,
    Out(Completion<'a>),
}

fn loop_ctl<'a>(c: Completion<'a>, labels: &[&'a str]) -> LoopCtl<'a> {
    match c {
        Completion::Normal | Completion::Continue(None) => LoopCtl::Next,
        Completion::Continue(Some(l)) if labels.contains(&l) => LoopCtl::Next,
        Completion::Break(None) => LoopCtl::Exit,
        Completion::Break(Some(l)) if labels.contains(&l) => LoopCtl::Exit,
        other => LoopCtl::Out(other),
    }
}

impl<'a> Evaluator<'a, '_> {
    pub(crate) fn exec_stmts(
        &mut self,
        stmts: &'a [Statement<'a>],
        env: &Env<'a>,
    ) -> R<'a, Completion<'a>> {
        for s in stmts {
            let c = self.exec_stmt(s, env, &[])?;
            if !matches!(c, Completion::Normal) {
                return Ok(c);
            }
        }
        Ok(Completion::Normal)
    }

    fn exec_stmt(
        &mut self,
        s: &'a Statement<'a>,
        env: &Env<'a>,
        labels: &[&'a str],
    ) -> R<'a, Completion<'a>> {
        self.enter()?;
        let r = match self.tick(1) {
            Ok(()) => self.exec_stmt_inner(s, env, labels),
            Err(e) => Err(e),
        };
        self.leave();
        r
    }

    fn exec_block(&mut self, b: &'a BlockStatement<'a>, env: &Env<'a>) -> R<'a, Completion<'a>> {
        let inner = self.new_scope(env);
        self.declare_scope(b.scope_id.get(), &inner);
        self.hoist_functions(&b.body, &inner);
        self.exec_stmts(&b.body, &inner)
    }

    fn exec_stmt_inner(
        &mut self,
        s: &'a Statement<'a>,
        env: &Env<'a>,
        labels: &[&'a str],
    ) -> R<'a, Completion<'a>> {
        match s {
            Statement::BlockStatement(b) => self.exec_block(b, env),
            Statement::EmptyStatement(_) | Statement::DebuggerStatement(_) => {
                Ok(Completion::Normal)
            }
            Statement::ExpressionStatement(e) => {
                self.eval_expr(&e.expression, env)?;
                Ok(Completion::Normal)
            }
            Statement::IfStatement(i) => {
                let t = self.eval_expr(&i.test, env)?;
                if self.to_boolean(&t)? {
                    self.exec_stmt(&i.consequent, env, &[])
                } else if let Some(alt) = &i.alternate {
                    self.exec_stmt(alt, env, &[])
                } else {
                    Ok(Completion::Normal)
                }
            }
            Statement::ReturnStatement(r) => {
                let v = match &r.argument {
                    Some(e) => self.eval_expr(e, env)?,
                    None => Value::Undefined,
                };
                Ok(Completion::Return(v))
            }
            Statement::ThrowStatement(t) => {
                let v = self.eval_expr(&t.argument, env)?;
                Err(Abort::Throw(v))
            }
            Statement::BreakStatement(b) => {
                Ok(Completion::Break(b.label.as_ref().map(|l| l.name.as_str())))
            }
            Statement::ContinueStatement(c) => Ok(Completion::Continue(
                c.label.as_ref().map(|l| l.name.as_str()),
            )),
            Statement::LabeledStatement(l) => {
                let mut all: Vec<&'a str> = labels.to_vec();
                all.push(l.label.name.as_str());
                let c = self.exec_stmt(&l.body, env, &all)?;
                Ok(match c {
                    Completion::Break(Some(name)) if name == l.label.name.as_str() => {
                        Completion::Normal
                    }
                    other => other,
                })
            }
            Statement::WhileStatement(w) => {
                loop {
                    self.tick(1)?;
                    let t = self.eval_expr(&w.test, env)?;
                    if !self.to_boolean(&t)? {
                        break;
                    }
                    let c = self.exec_stmt(&w.body, env, &[])?;
                    match loop_ctl(c, labels) {
                        LoopCtl::Next => {}
                        LoopCtl::Exit => break,
                        LoopCtl::Out(c) => return Ok(c),
                    }
                }
                Ok(Completion::Normal)
            }
            Statement::DoWhileStatement(w) => {
                loop {
                    self.tick(1)?;
                    let c = self.exec_stmt(&w.body, env, &[])?;
                    match loop_ctl(c, labels) {
                        LoopCtl::Next => {}
                        LoopCtl::Exit => break,
                        LoopCtl::Out(c) => return Ok(c),
                    }
                    let t = self.eval_expr(&w.test, env)?;
                    if !self.to_boolean(&t)? {
                        break;
                    }
                }
                Ok(Completion::Normal)
            }
            Statement::ForStatement(f) => self.exec_for(f, env, labels),
            Statement::ForOfStatement(f) => {
                if f.r#await {
                    return Err(self.decline("for await"));
                }
                self.exec_for_each(
                    &f.left,
                    &f.right,
                    &f.body,
                    f.scope_id.get(),
                    env,
                    labels,
                    false,
                )
            }
            Statement::ForInStatement(f) => self.exec_for_each(
                &f.left,
                &f.right,
                &f.body,
                f.scope_id.get(),
                env,
                labels,
                true,
            ),
            Statement::SwitchStatement(sw) => self.exec_switch(sw, env, labels),
            Statement::TryStatement(t) => self.exec_try(t, env),
            Statement::VariableDeclaration(d) => {
                self.exec_var_decl(d, env)?;
                Ok(Completion::Normal)
            }
            Statement::FunctionDeclaration(_) => Ok(Completion::Normal),
            Statement::ClassDeclaration(c) => {
                if c.declare {
                    return Ok(Completion::Normal);
                }
                let v = self.eval_class(c, env, None)?;
                if let Some(id) = &c.id
                    && let Some(sym) = id.symbol_id.get()
                {
                    match env.find(sym) {
                        Some(scope) => scope.set(sym, v),
                        None => env.declare(sym, Some(v), true),
                    }
                }
                Ok(Completion::Normal)
            }
            Statement::TSTypeAliasDeclaration(_) | Statement::TSInterfaceDeclaration(_) => {
                Ok(Completion::Normal)
            }
            Statement::WithStatement(_) => Err(self.decline("with statement")),
            _ => Err(self.decline("unsupported statement")),
        }
    }

    pub(crate) fn exec_var_decl(
        &mut self,
        d: &'a VariableDeclaration<'a>,
        env: &Env<'a>,
    ) -> R<'a, ()> {
        if d.declare {
            return Ok(());
        }
        if matches!(
            d.kind,
            VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing
        ) {
            return Err(self.decline("using declaration"));
        }
        for decl in &d.declarations {
            self.tick(1)?;
            let pending = self.pending_reads;
            let mut unknown = false;
            let done = self.exec_declarator(decl, d.kind, env, &mut unknown);
            if self.pending_reads == pending {
                done?;
                continue;
            }
            let ids = decl.id.get_binding_identifiers();
            match done {
                Err(Abort::Throw(_)) => {
                    for id in &ids {
                        self.init_binding(id, Value::Unknown, env)?;
                    }
                }
                done => {
                    done?;
                    if !unknown {
                        continue;
                    }
                }
            }
            let module = self.cur;
            self.pending_bindings.extend(
                ids.iter()
                    .filter_map(|id| Some((module, id.symbol_id.get()?))),
            );
        }
        Ok(())
    }

    /// Runs one declaration; `unknown` tells whether its value has unknown
    /// parts.
    fn exec_declarator(
        &mut self,
        decl: &'a VariableDeclarator<'a>,
        kind: VariableDeclarationKind,
        env: &Env<'a>,
        unknown: &mut bool,
    ) -> R<'a, ()> {
        let v = match &decl.init {
            Some(init) => match &decl.id {
                BindingPattern::BindingIdentifier(id) => {
                    self.eval_named(init, env, id.name.as_str().into())?
                }
                _ => self.eval_expr(init, env)?,
            },
            None if kind == VariableDeclarationKind::Var => return Ok(()),
            None => Value::Undefined,
        };
        *unknown = v.contains_unknown();
        self.bind_pattern(&decl.id, v, env)
    }

    fn copy_scope(&mut self, env: &Env<'a>) -> Env<'a> {
        self.epoch += 1;
        let s = Scope::new_in(env.module, env.parent.clone(), None, self.epoch);
        *s.vars.borrow_mut() = env.vars.borrow().clone();
        s
    }

    fn exec_for(
        &mut self,
        f: &'a ForStatement<'a>,
        env: &Env<'a>,
        labels: &[&'a str],
    ) -> R<'a, Completion<'a>> {
        let loop_env = self.new_scope(env);
        self.declare_scope(f.scope_id.get(), &loop_env);
        let mut per_iteration = false;
        match &f.init {
            Some(ForStatementInit::VariableDeclaration(d)) => {
                per_iteration = d.kind != VariableDeclarationKind::Var;
                self.exec_var_decl(d, &loop_env)?;
            }
            Some(init) => {
                self.eval_expr(init.as_expression().expect("init expression"), &loop_env)?;
            }
            None => {}
        }
        let mut iter_env = if per_iteration {
            self.copy_scope(&loop_env)
        } else {
            loop_env
        };
        loop {
            self.tick(1)?;
            if let Some(test) = &f.test {
                let t = self.eval_expr(test, &iter_env)?;
                if !self.to_boolean(&t)? {
                    break;
                }
            }
            let c = self.exec_stmt(&f.body, &iter_env, &[])?;
            match loop_ctl(c, labels) {
                LoopCtl::Next => {}
                LoopCtl::Exit => break,
                LoopCtl::Out(c) => return Ok(c),
            }
            if per_iteration {
                iter_env = self.copy_scope(&iter_env);
            }
            if let Some(update) = &f.update {
                self.eval_expr(update, &iter_env)?;
            }
        }
        Ok(Completion::Normal)
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_for_each(
        &mut self,
        left: &'a ForStatementLeft<'a>,
        right: &'a Expression<'a>,
        body: &'a Statement<'a>,
        scope_id: Option<oxc_syntax::scope::ScopeId>,
        env: &Env<'a>,
        labels: &[&'a str],
        keys: bool,
    ) -> R<'a, Completion<'a>> {
        let tdz = self.new_scope(env);
        self.declare_scope(scope_id, &tdz);
        let subject = self.eval_expr(right, &tdz)?;
        // for-in iterates a snapshot of keys; for-of steps an iterator.
        let (mut keys_list, iter) = if keys {
            (Some(self.for_in_keys(&subject)?.into_iter()), None)
        } else {
            (None, Some(self.get_iterator(&subject)?))
        };
        loop {
            self.tick(1)?;
            let value = match (&mut keys_list, &iter) {
                (Some(ks), _) => {
                    let mut next = None;
                    for k in ks.by_ref() {
                        if self.has_property(&subject, &k)? {
                            next = Some(Value::String(k));
                            break;
                        }
                    }
                    match next {
                        Some(v) => v,
                        None => break,
                    }
                }
                (None, Some(it)) => match self.iter_step(it)? {
                    Some(v) => v,
                    None => break,
                },
                _ => unreachable!(),
            };
            let iter_env = self.new_scope(env);
            self.declare_scope(scope_id, &iter_env);
            match left {
                ForStatementLeft::VariableDeclaration(d) => {
                    let Some(decl) = d.declarations.first() else {
                        return Err(self.decline("empty for declaration"));
                    };
                    self.bind_pattern(&decl.id, value, &iter_env)?;
                }
                target => {
                    let t = target.as_assignment_target().expect("assignment target");
                    self.assign_target(t, value, &iter_env)?;
                }
            }
            let c = self.exec_stmt(body, &iter_env, &[])?;
            match loop_ctl(c, labels) {
                LoopCtl::Next => {}
                LoopCtl::Exit => break,
                LoopCtl::Out(c) => return Ok(c),
            }
        }
        Ok(Completion::Normal)
    }

    /// EnumerateObjectProperties: own then inherited enumerable string keys.
    fn for_in_keys(&mut self, v: &Value<'a>) -> R<'a, Vec<crate::value::JsStr<'a>>> {
        match v {
            Value::Undefined | Value::Null => Ok(Vec::new()),
            Value::Unknown => Err(self.decline("for-in over unknown value")),
            Value::String(s) => {
                if !s.is_ascii() {
                    return Err(self.decline("for-in over non-ASCII string"));
                }
                Ok((0..s.len())
                    .map(|i| crate::value::JsStr::from(i.to_string()))
                    .collect())
            }
            Value::Object(o) => {
                let mut out: Vec<crate::value::JsStr<'a>> = Vec::new();
                let mut seen: Vec<crate::value::JsStr<'a>> = Vec::new();
                let mut cur = Some(o.clone());
                while let Some(obj) = cur {
                    let all = {
                        let d = obj.borrow();
                        let mut ks: Vec<(crate::value::JsStr<'a>, bool)> = Vec::new();
                        if let crate::value::ObjectKind::Array(items) = &d.kind {
                            for (i, it) in items.iter().enumerate() {
                                if it.is_some() {
                                    ks.push((crate::value::JsStr::from(i.to_string()), true));
                                }
                            }
                        }
                        for k in d.ordered_keys() {
                            let e = d.props[&k].enumerable;
                            ks.push((k, e));
                        }
                        ks
                    };
                    for (k, enumerable) in all {
                        if seen.contains(&k) {
                            continue;
                        }
                        seen.push(k.clone());
                        if enumerable {
                            out.push(k);
                        }
                    }
                    self.tick(seen.len() as u64)?;
                    cur = match obj.proto() {
                        Value::Object(p) => Some(p),
                        _ => None,
                    };
                }
                Ok(out)
            }
            Value::Bool(_) | Value::Number(_) | Value::BigInt(_) => Ok(Vec::new()),
            _ => Err(self.decline("for-in over builtin")),
        }
    }

    fn exec_switch(
        &mut self,
        sw: &'a SwitchStatement<'a>,
        env: &Env<'a>,
        labels: &[&'a str],
    ) -> R<'a, Completion<'a>> {
        let d = self.eval_expr(&sw.discriminant, env)?;
        self.known(&d)?;
        let inner = self.new_scope(env);
        self.declare_scope(sw.scope_id.get(), &inner);
        for case in &sw.cases {
            self.hoist_functions(&case.consequent, &inner);
        }
        let mut start = None;
        for (i, case) in sw.cases.iter().enumerate() {
            if let Some(test) = &case.test {
                let t = self.eval_expr(test, &inner)?;
                self.known(&t)?;
                self.examine(&d);
                self.examine(&t);
                if d.strict_equals(&t) {
                    start = Some(i);
                    break;
                }
            }
        }
        let start = match start.or_else(|| sw.cases.iter().position(|c| c.test.is_none())) {
            Some(s) => s,
            None => return Ok(Completion::Normal),
        };
        for case in &sw.cases[start..] {
            let c = self.exec_stmts(&case.consequent, &inner)?;
            match c {
                Completion::Normal => {}
                Completion::Break(None) => return Ok(Completion::Normal),
                Completion::Break(Some(l)) if labels.contains(&l) => return Ok(Completion::Normal),
                other => return Ok(other),
            }
        }
        Ok(Completion::Normal)
    }

    fn exec_try(&mut self, t: &'a TryStatement<'a>, env: &Env<'a>) -> R<'a, Completion<'a>> {
        let mut result = self.exec_block(&t.block, env);
        if let (Err(Abort::Throw(v)), Some(h)) = (&result, &t.handler) {
            let v = v.clone();
            let catch_env = self.new_scope(env);
            self.declare_scope(h.scope_id.get(), &catch_env);
            result = match &h.param {
                Some(p) => self
                    .bind_pattern(&p.pattern, v, &catch_env)
                    .and_then(|()| self.exec_block(&h.body, &catch_env)),
                None => self.exec_block(&h.body, &catch_env),
            };
        }
        if let Err(Abort::Decline(_)) = result {
            return result;
        }
        if let Some(fin) = &t.finalizer {
            match self.exec_block(fin, env)? {
                Completion::Normal => {}
                other => return Ok(other),
            }
        }
        result
    }
}
