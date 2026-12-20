//! Functions implemented by the embedder.
//!
//! The IR builder runs component bodies with the evaluator. Calls into the
//! component model (React hooks, signals, `createContext`, `memo`) are not
//! JavaScript the evaluator can see, so the builder binds those imports to
//! host functions. A host function receives its arguments, the span of the
//! call expression and a [`HostCall`] handle for calling back into
//! JavaScript; it returns a value, throws or declines like any builtin.

use std::fmt;
use std::rc::Rc;

use oxc_span::Span;

use crate::interp::{Abort, Decline, Evaluator};
use crate::value::Value;

/// A function implemented outside JavaScript.
pub trait HostFunction<'a> {
    /// The function's `name`, for diagnostics.
    fn name(&self) -> &str;

    /// Whether a comparator may read this accessor once per element.
    /// The result must be stable and reads must have no observable effects.
    fn is_stable_getter(&self) -> bool {
        false
    }

    /// Runs the function. Returning `Err(Abort::Decline(..))` makes the
    /// enclosing evaluation decline.
    fn call(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Abort<'a>>;

    /// Whether `new` (and `extends`) accept the function. Constructors
    /// implement [`HostFunction::construct`].
    fn is_constructor(&self) -> bool {
        false
    }

    /// Runs `new F(...args)`, or `super(...args)` in a class extending the
    /// function, with `new_target` the constructor `new` was applied to.
    /// The object it returns becomes `this`. See
    /// [`HostCall::object_for`] for the instance ordinary constructors
    /// create.
    fn construct(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        args: &[Value<'a>],
        new_target: &Value<'a>,
    ) -> Result<Value<'a>, Abort<'a>> {
        let _ = (args, new_target);
        Err(cx.ev.type_error())
    }
}

/// A shared host function, as stored in a function object.
#[derive(Clone)]
pub struct HostFn<'a>(pub Rc<dyn HostFunction<'a> + 'a>);

impl fmt::Debug for HostFn<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HostFn({})", self.0.name())
    }
}

/// The context of one host function call.
pub struct HostCall<'a, 's, 'e> {
    pub(crate) ev: &'e mut Evaluator<'a, 's>,
    pub(crate) span: Span,
    pub(crate) this: Value<'a>,
}

impl<'a, 's> HostCall<'a, 's, '_> {
    /// The span of the call expression that invoked the function (empty
    /// when it was called by a builtin such as `Array.prototype.map`).
    pub fn span(&self) -> Span {
        self.span
    }

    /// The `this` value of the call.
    pub fn this(&self) -> &Value<'a> {
        &self.this
    }

    /// Calls a JavaScript function inside the current evaluation (limits
    /// and declines carry over).
    pub fn call(
        &mut self,
        callee: &Value<'a>,
        this: Value<'a>,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Abort<'a>> {
        if callee.is_unknown() {
            return Err(self.decline("call of unknown function"));
        }
        if !self.ev.is_callable(callee) {
            return Err(self.ev.type_error());
        }
        self.ev.call(callee, this, args)
    }

    /// Whether a value can be called.
    pub fn is_callable(&self, v: &Value<'a>) -> bool {
        self.ev.is_callable(v)
    }

    /// Reads a property with full JavaScript semantics.
    pub fn get(&mut self, object: &Value<'a>, key: &str) -> Result<Value<'a>, Abort<'a>> {
        let key = crate::value::JsStr::from(key.to_owned());
        self.ev.get(object, &key)
    }

    /// A new array.
    pub fn array(&mut self, items: Vec<Value<'a>>) -> Result<Value<'a>, Abort<'a>> {
        self.ev.new_array_values(items)
    }

    /// JSX created by a runtime factory with already evaluated props.
    pub fn jsx(&mut self, node: crate::JsxNode<'a>, values: crate::JsxValues<'a>) -> Value<'a> {
        let scope = self.ev.root_env();
        self.ev.jsx_value(node, &scope, Rc::new(values))
    }

    /// A new plain object with the given properties, in order.
    pub fn object(&mut self, entries: Vec<(String, Value<'a>)>) -> Value<'a> {
        self.ev.object(entries)
    }

    /// A new ordinary object whose prototype is `new_target.prototype`
    /// (OrdinaryCreateFromConstructor).
    pub fn object_for(&mut self, new_target: &Value<'a>) -> Result<Value<'a>, Abort<'a>> {
        let Value::Object(t) = new_target else {
            return Err(self.ev.type_error());
        };
        self.ev.object_for(t)
    }

    /// Sets a property with full JavaScript semantics (setters run).
    pub fn set(
        &mut self,
        object: &Value<'a>,
        key: &str,
        value: Value<'a>,
    ) -> Result<(), Abort<'a>> {
        let key = crate::value::JsStr::from(key.to_owned());
        self.ev.set(object, &key, value)
    }

    /// A new host function value.
    pub fn host_function(&mut self, f: Rc<dyn HostFunction<'a> + 'a>) -> Value<'a> {
        self.ev.host_function(f)
    }

    /// An abort that makes the evaluation decline.
    pub fn decline(&self, reason: &'static str) -> Abort<'a> {
        Abort::Decline(Decline { reason })
    }

    /// The evaluator, for anything else.
    pub fn evaluator(&mut self) -> &mut Evaluator<'a, 's> {
        self.ev
    }
}
