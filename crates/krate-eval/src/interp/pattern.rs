//! Destructuring for bindings and assignments.

use oxc_ast::ast::*;

use super::expr::Place;
use super::{Evaluator, R};
use crate::value::{Env, JsStr, Value};

impl<'a> Evaluator<'a, '_> {
    fn require_coercible(&mut self, v: &Value<'a>) -> R<'a, ()> {
        match v {
            Value::Undefined | Value::Null => Err(self.type_error()),
            Value::Unknown => Err(self.decline("destructuring unknown value")),
            _ => Ok(()),
        }
    }

    pub(super) fn init_binding(
        &mut self,
        id: &'a BindingIdentifier<'a>,
        v: Value<'a>,
        env: &Env<'a>,
    ) -> R<'a, ()> {
        let Some(sym) = id.symbol_id.get() else {
            return Err(self.decline("no semantic symbol"));
        };
        match env.find(sym) {
            Some(scope) => scope.set(sym, v),
            None => env.declare(sym, Some(v), true),
        }
        Ok(())
    }

    /// Initializes the bindings of a pattern.
    pub(crate) fn bind_pattern(
        &mut self,
        p: &'a BindingPattern<'a>,
        v: Value<'a>,
        env: &Env<'a>,
    ) -> R<'a, ()> {
        self.tick(1)?;
        match p {
            BindingPattern::BindingIdentifier(id) => self.init_binding(id, v, env),
            BindingPattern::AssignmentPattern(ap) => {
                self.known(&v)?;
                let v = if matches!(v, Value::Undefined) {
                    match &ap.left {
                        BindingPattern::BindingIdentifier(id) => {
                            self.eval_named(&ap.right, env, JsStr::Borrowed(id.name.as_str()))?
                        }
                        _ => self.eval_expr(&ap.right, env)?,
                    }
                } else {
                    v
                };
                self.bind_pattern(&ap.left, v, env)
            }
            BindingPattern::ObjectPattern(op) => {
                self.require_coercible(&v)?;
                let mut used: Vec<JsStr<'a>> = Vec::new();
                for prop in &op.properties {
                    let key = self.eval_property_key(&prop.key, env)?;
                    let val = self.get(&v, &key)?;
                    used.push(key);
                    self.bind_pattern(&prop.value, val, env)?;
                }
                if let Some(rest) = &op.rest {
                    let obj = self.plain_object();
                    self.copy_data_properties(&obj, &v, &used)?;
                    self.bind_pattern(&rest.argument, Value::Object(obj), env)?;
                }
                Ok(())
            }
            BindingPattern::ArrayPattern(ap) => {
                let it = self.get_iterator(&v)?;
                let mut done = false;
                for el in &ap.elements {
                    let val = if done {
                        Value::Undefined
                    } else {
                        match self.iter_step(&it)? {
                            Some(x) => x,
                            None => {
                                done = true;
                                Value::Undefined
                            }
                        }
                    };
                    match el {
                        ArrayPatternElement::Elision(_) => {}
                        _ => {
                            let bp = el.as_binding_pattern().expect("binding element");
                            self.bind_pattern(bp, val, env)?;
                        }
                    }
                }
                if let Some(rest) = &ap.rest {
                    let mut items = Vec::new();
                    if !done {
                        while let Some(x) = self.iter_step(&it)? {
                            items.push(x);
                        }
                    }
                    let arr = self.new_array_values(items)?;
                    self.bind_pattern(&rest.argument, arr, env)?;
                }
                Ok(())
            }
        }
    }

    /// Assigns to an assignment target.
    pub(crate) fn assign_target(
        &mut self,
        t: &'a AssignmentTarget<'a>,
        v: Value<'a>,
        env: &Env<'a>,
    ) -> R<'a, ()> {
        match t.as_assignment_target_pattern() {
            Some(p) => self.assign_pattern(p, v, env),
            None => {
                let place = self
                    .resolve_place(t.as_simple_assignment_target().expect("simple target"), env)?;
                self.write_place(&place, env, v)
            }
        }
    }

    fn assign_maybe_default(
        &mut self,
        t: &'a AssignmentTargetMaybeDefault<'a>,
        v: Value<'a>,
        env: &Env<'a>,
    ) -> R<'a, ()> {
        match t {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => {
                let place = match d.binding.as_simple_assignment_target() {
                    Some(s) => Some(self.resolve_place(s, env)?),
                    None => None,
                };
                self.known(&v)?;
                let v = if matches!(v, Value::Undefined) {
                    match &d.binding {
                        AssignmentTarget::AssignmentTargetIdentifier(id) => {
                            self.eval_named(&d.init, env, JsStr::Borrowed(id.name.as_str()))?
                        }
                        _ => self.eval_expr(&d.init, env)?,
                    }
                } else {
                    v
                };
                match place {
                    Some(p) => self.write_place(&p, env, v),
                    None => self.assign_target(&d.binding, v, env),
                }
            }
            _ => {
                let target = t.as_assignment_target().expect("assignment target");
                self.assign_target(target, v, env)
            }
        }
    }

    /// Destructuring assignment.
    pub(crate) fn assign_pattern(
        &mut self,
        p: &'a AssignmentTargetPattern<'a>,
        v: Value<'a>,
        env: &Env<'a>,
    ) -> R<'a, ()> {
        self.tick(1)?;
        match p {
            AssignmentTargetPattern::ObjectAssignmentTarget(o) => {
                self.require_coercible(&v)?;
                let mut used: Vec<JsStr<'a>> = Vec::new();
                for prop in &o.properties {
                    match prop {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(id) => {
                            let key = JsStr::Borrowed(id.binding.name.as_str());
                            let place = match self.symbol_of(&id.binding)? {
                                Some(sym) => Place::Symbol(sym),
                                None => return Err(self.decline("assignment to global")),
                            };
                            let mut val = self.get(&v, &key)?;
                            used.push(key.clone());
                            if let Some(init) = &id.init {
                                self.known(&val)?;
                                if matches!(val, Value::Undefined) {
                                    val = self.eval_named(init, env, key)?;
                                }
                            }
                            self.write_place(&place, env, val)?;
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(pp) => {
                            let key = self.eval_property_key(&pp.name, env)?;
                            let val = self.get(&v, &key)?;
                            used.push(key);
                            self.assign_maybe_default(&pp.binding, val, env)?;
                        }
                    }
                }
                if let Some(rest) = &o.rest {
                    let obj = self.plain_object();
                    self.copy_data_properties(&obj, &v, &used)?;
                    self.assign_target(&rest.target, Value::Object(obj), env)?;
                }
                Ok(())
            }
            AssignmentTargetPattern::ArrayAssignmentTarget(a) => {
                let it = self.get_iterator(&v)?;
                let mut done = false;
                for el in &a.elements {
                    let val = if done {
                        Value::Undefined
                    } else {
                        match self.iter_step(&it)? {
                            Some(x) => x,
                            None => {
                                done = true;
                                Value::Undefined
                            }
                        }
                    };
                    match el {
                        ArrayAssignmentTargetElement::Elision(_) => {}
                        _ => {
                            let t = el
                                .as_assignment_target_maybe_default()
                                .expect("target element");
                            self.assign_maybe_default(t, val, env)?;
                        }
                    }
                }
                if let Some(rest) = &a.rest {
                    let mut items = Vec::new();
                    if !done {
                        while let Some(x) = self.iter_step(&it)? {
                            items.push(x);
                        }
                    }
                    let arr = self.new_array_values(items)?;
                    self.assign_target(&rest.target, arr, env)?;
                }
                Ok(())
            }
        }
    }
}
