//! Class components, mounted as React's server renderer mounts them.
//!
//! `Component` and `PureComponent` are host constructors (see
//! [`super::host::HostState::class_bases`]), so `class X extends Component`
//! is an ordinary class to the evaluator: its constructor, `super(props)`,
//! fields (arrow-function fields included) and methods all run as
//! JavaScript. Mounting follows react-dom/server (`renderElement` for a
//! class): props without `ref` and with `defaultProps` filled in, the
//! `contextType`'s value, `new X(props, context)`, then `props`, `state`
//! (null when unset) and `context` assigned, `getDerivedStateFromProps`
//! merged into the state, `componentWillMount` with its queued `setState`
//! calls, and `render()`.
//!
//! No other lifecycle runs on the server: `componentDidMount` and the
//! update lifecycles never do. A static page can recover a failed descendant
//! by rendering its boundary again with the derived error state.

use krate_eval::{Abort, Decline, Outcome, Value};

use super::Lowerer;
use super::host::{Mounting, Special, read_context};

type R<'a, T = Value<'a>> = Result<T, Abort<'a>>;

fn decline<'a>(reason: &'static str) -> Abort<'a> {
    Abort::Decline(Decline { reason })
}

fn outcome(r: R<'_>) -> Outcome<'_> {
    match r {
        Ok(v) => Outcome::Value(v),
        Err(Abort::Throw(v)) => Outcome::Threw(v),
        Err(Abort::Decline(d)) => Outcome::Declined(d),
    }
}

/// A known value, or the abort the outcome stands for.
fn known(o: Outcome<'_>) -> R<'_> {
    match o {
        Outcome::Value(Value::Unknown) => Err(decline("unknown value")),
        Outcome::Value(v) => Ok(v),
        Outcome::Threw(v) => Err(Abort::Throw(v)),
        Outcome::Declined(d) => Err(Abort::Decline(d)),
    }
}

pub(super) struct Recovery<'a> {
    instance: Value<'a>,
    render: Value<'a>,
    derive: Value<'a>,
}

impl<'a> Lowerer<'a, '_> {
    pub(super) fn recover_class(
        &mut self,
        m: usize,
        recovery: Recovery<'a>,
        error: &Value<'a>,
    ) -> Option<(Value<'a>, &'a str, &'a str)> {
        let Recovery {
            instance,
            render,
            derive,
        } = recovery;
        let Value::String(message) = self.get(m, error, "message").ok()? else {
            return None;
        };
        let Value::String(name) = self.get(m, error, "name").ok()? else {
            return None;
        };
        let partial = self
            .call(m, &derive, Value::Undefined, std::slice::from_ref(error))
            .ok()?;
        if partial.is_nullish() {
            return None;
        }
        let state = self.get(m, &instance, "state").ok()?;
        let state = self.assign(m, None, &[&state, &partial]).ok()?;
        self.set(m, &instance, "state", state).ok()?;
        let fallback = self.call(m, &render, instance, &[]).ok()?;
        Some((
            fallback,
            self.str(name.as_str()),
            self.str(message.as_str()),
        ))
    }

    /// Mounts a class component and returns what `render()` returns. When
    /// mounting works but `render()` declines, its return expression is
    /// evaluated with `this` bound (as a function component is lowered
    /// from its return expression); the decline comes back with that
    /// value.
    pub(super) fn render_class(
        &mut self,
        m: usize,
        class: &Value<'a>,
        props: &Value<'a>,
        recovery: &mut Option<Recovery<'a>>,
    ) -> (Outcome<'a>, Option<Decline>) {
        let (render, instance) = match self.mount_class(m, class, props) {
            Ok(r) => r,
            Err(e) => return (outcome(Err(e)), None),
        };
        if let Ok(derive) = self.get(m, class, "getDerivedStateFromError")
            && self.is_function(m, &derive)
        {
            *recovery = Some(Recovery {
                instance: instance.clone(),
                render: render.clone(),
                derive,
            });
        }
        match self.call(m, &render, instance.clone(), &[]) {
            Err(Abort::Decline(d)) => {
                let ret = render.as_object().and_then(|o| match o.function_node() {
                    Some(krate_eval::FuncNode::Function(f)) => {
                        crate::analysis::FunctionRef::Function(f)
                            .body()
                            .and_then(|b| match b.statements.last() {
                                Some(oxc_ast::ast::Statement::ReturnStatement(r)) => {
                                    r.argument.as_ref()
                                }
                                _ => None,
                            })
                    }
                    _ => None,
                });
                let Some(ret) = ret else {
                    return (Outcome::Declined(d), None);
                };
                match self.ev(m).eval_in_body(&render, instance, ret) {
                    Outcome::Value(v) if !v.is_unknown() => (Outcome::Value(v), Some(d)),
                    _ => (Outcome::Declined(d), None),
                }
            }
            r => (outcome(r), None),
        }
    }

    fn get(&mut self, m: usize, v: &Value<'a>, key: &str) -> R<'a> {
        known(self.ev(m).get_property(v, key))
    }

    fn set(&mut self, m: usize, v: &Value<'a>, key: &str, value: Value<'a>) -> R<'a, ()> {
        known(self.ev(m).set_property(v, key, value)).map(|_| ())
    }

    fn call(&mut self, m: usize, f: &Value<'a>, this: Value<'a>, args: &[Value<'a>]) -> R<'a> {
        known(self.ev(m).call_value(f, this, args))
    }

    fn is_function(&mut self, m: usize, v: &Value<'a>) -> bool {
        self.ev(m).is_function(v)
    }

    /// The own enumerable properties of an object (`for..in` over a plain
    /// object); none for null and undefined.
    fn entries(&mut self, v: &Value<'a>) -> R<'a, Vec<(String, Value<'a>)>> {
        match v {
            Value::Undefined | Value::Null => Ok(Vec::new()),
            Value::Object(o) if o.class() == krate_eval::ObjectClass::Object => o
                .own_entries()
                .ok_or_else(|| decline("object with accessors")),
            _ => Err(decline("entries of a non-plain object")),
        }
    }

    /// `Object.assign(target, ...sources)`; a new object when `target` is
    /// None.
    fn assign(&mut self, m: usize, target: Option<Value<'a>>, sources: &[&Value<'a>]) -> R<'a> {
        let target = match target {
            Some(t) => t,
            None => self.ev(m).object(Vec::new()),
        };
        for s in sources {
            for (k, v) in self.entries(s)? {
                self.set(m, &target, &k, v)?;
            }
        }
        Ok(target)
    }

    /// Mounts an instance: returns its `render` method and the instance.
    fn mount_class(
        &mut self,
        m: usize,
        class: &Value<'a>,
        props: &Value<'a>,
    ) -> R<'a, (Value<'a>, Value<'a>)> {
        let proto = self.get(m, class, "prototype")?;
        let is_react = self.get(m, &proto, "isReactComponent")?;
        if !super::jsx::is_truthy(&is_react) {
            // React calls it as a function component, which throws.
            return Err(decline("class component without a Component base"));
        }

        // Props: without `ref`, with `defaultProps` for undefined ones.
        let mut entries: Vec<(String, Value<'a>)> = self
            .entries(props)?
            .into_iter()
            .filter(|(k, _)| k != "ref")
            .collect();
        let defaults = self.get(m, class, "defaultProps")?;
        if super::jsx::is_truthy(&defaults) {
            for (k, v) in self.entries(&defaults)? {
                match entries.iter_mut().find(|(n, _)| *n == k) {
                    Some((_, cur)) if matches!(cur, Value::Undefined) => *cur = v,
                    Some(_) => {}
                    None => entries.push((k, v)),
                }
            }
        }
        let props = self.ev(m).object(entries);

        // Context: the `contextType`'s current value, else `{}`.
        let context_type = self.get(m, class, "contextType")?;
        let special = self.host.borrow().special(&context_type);
        let context = match (&context_type, special) {
            (_, Some(Special::Provider(id))) => {
                read_context(&self.host, m, id, oxc_span::Span::default())
            }
            (Value::Object(_), _) => self.get(m, &context_type, "_currentValue2")?,
            _ => self.ev(m).object(Vec::new()),
        };

        let instance = known(
            self.ev(m)
                .construct_value(class, &[props.clone(), context.clone()]),
        )?;
        let Value::Object(instance_obj) = instance.clone() else {
            return Err(decline("constructor returned a primitive"));
        };
        let mut state = self.get(m, &instance, "state")?;
        if matches!(state, Value::Undefined) {
            state = Value::Null;
        }
        self.set(m, &instance, "props", props.clone())?;
        self.set(m, &instance, "state", state.clone())?;
        self.set(m, &instance, "context", context)?;

        let derive = self.get(m, class, "getDerivedStateFromProps")?;
        let has_derive = self.is_function(m, &derive);
        if has_derive {
            let partial = self.call(
                m,
                &derive,
                Value::Undefined,
                &[props.clone(), state.clone()],
            )?;
            if !partial.is_nullish() {
                state = self.assign(m, None, &[&state, &partial])?;
            }
            self.set(m, &instance, "state", state.clone())?;
        }

        let snapshot = self.get(m, &instance, "getSnapshotBeforeUpdate")?;
        let will_mount = self.get(m, &instance, "componentWillMount")?;
        let unsafe_will_mount = self.get(m, &instance, "UNSAFE_componentWillMount")?;
        let will = self.is_function(m, &will_mount);
        let unsafe_will = self.is_function(m, &unsafe_will_mount);
        if !has_derive && !self.is_function(m, &snapshot) && (will || unsafe_will) {
            self.host.borrow_mut().mounting = Some(Mounting {
                instance: instance_obj,
                queue: Vec::new(),
                replace: false,
            });
            let ran = (|| {
                if will {
                    self.call(m, &will_mount, instance.clone(), &[])?;
                }
                if unsafe_will {
                    self.call(m, &unsafe_will_mount, instance.clone(), &[])?;
                }
                Ok(())
            })();
            let mounting = self.host.borrow_mut().mounting.take();
            ran?;
            let Some(mut mounting) = mounting else {
                return Err(decline("nested class mounting"));
            };
            let assigned = self.get(m, &instance, "state")?;
            if !same(&assigned, &state) {
                // A direct `this.state = ..` replaces the queue.
                mounting.queue = vec![assigned];
                mounting.replace = true;
            }
            self.process_queue(m, &instance, &props, mounting)?;
        }

        let render = self.get(m, &instance, "render")?;
        if !self.is_function(m, &render) {
            return Err(decline("class component without render()"));
        }
        Ok((render, instance))
    }

    /// Applies the `setState` calls queued in `componentWillMount`
    /// (react-dom/server's `processUpdateQueue`).
    fn process_queue(
        &mut self,
        m: usize,
        instance: &Value<'a>,
        props: &Value<'a>,
        mounting: Mounting<'a>,
    ) -> R<'a, ()> {
        let queue = mounting.queue;
        if queue.is_empty() {
            return Ok(());
        }
        if mounting.replace && queue.len() == 1 {
            return self.set(m, instance, "state", queue[0].clone());
        }
        let mut next = if mounting.replace {
            queue[0].clone()
        } else {
            self.get(m, instance, "state")?
        };
        let mut fresh = true;
        for partial in &queue[usize::from(mounting.replace)..] {
            let partial = if self.is_function(m, partial) {
                self.call(
                    m,
                    partial,
                    instance.clone(),
                    &[next.clone(), props.clone(), Value::Undefined],
                )?
            } else {
                partial.clone()
            };
            if partial.is_nullish() {
                continue;
            }
            if fresh {
                fresh = false;
                next = self.assign(m, None, &[&next, &partial])?;
            } else {
                self.assign(m, Some(next.clone()), &[&partial])?;
            }
        }
        self.set(m, instance, "state", next)
    }
}

/// `a === b` for the state check (objects by identity).
fn same<'a>(a: &Value<'a>, b: &Value<'a>) -> bool {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => x.ptr_eq(y),
        _ => a.strict_equals(b),
    }
}
