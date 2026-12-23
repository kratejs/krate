//! Build-time JavaScript evaluation for Krate's component compiler.
//!
//! The IR builder folds expressions in TSX components into static HTML:
//! initial state, `.map` over literal arrays, string and template building,
//! `Math`, `JSON` and `Date` (with a fixed build clock), destructuring,
//! closures and so on. The evaluator works directly on the oxc AST and
//! resolves every identifier through `oxc_semantic` symbols, so shadowing is
//! handled by scopes.
//!
//! The rule: evaluation may decline (an [`Outcome::Declined`], or
//! [`Value::Unknown`] parts inside a value), but every value it does produce
//! equals what JavaScript produces. A Node differential test enforces this.
//!
//! Concurrency: [`EvalContext`] (build clock, limits, regex cache) is
//! `Send + Sync` and shared by all pages. An [`Evaluator`] and its values
//! belong to one page and one thread; they borrow the page's arena.
//!
//! Build the page's `Semantic` with `SemanticBuilder::with_build_nodes(true)`:
//! resolving outer `const` declarations and module-level `this` needs the
//! node store (without it those resolve to unknown).
//!
//! Semantics notes: code is evaluated as strict-mode module code; local time
//! is UTC; locale-dependent APIs (`Intl`, `toLocaleString`, `localeCompare`)
//! and transcendental `Math` functions decline, except numbers formatted for
//! `en-US` (see `builtins/intl.rs`).

mod builtins;
mod context;
mod host;
mod interp;
mod number;
mod output;
mod regex;
mod strings;
mod value;

pub use builtins::{ErrorKind, Intrinsic, Native};
pub use context::{BuildClock, EvalContext, EvalLimits};
pub use host::{HostCall, HostFn, HostFunction};
pub use interp::{Abort, Decline, Evaluator, Outcome};
pub use number::to_js_string as number_to_string;
pub use output::{
    AttrValue, Child, OutputBudget, attr_value, attr_value_with_budget, children,
    children_with_budget, html_text, html_text_with_budget, to_js_source, to_js_source_with_budget,
};
pub use value::{
    Env, FuncNode, IterKind, JsStr, JsxNode, JsxValue, JsxValues, ModuleId, Obj, ObjectClass, Prop,
    Slot, Value, lookup_jsx_value,
};

// Build-wide data must be shareable across rayon workers.
const _: () = {
    const fn send_sync<T: Send + Sync>() {}
    send_sync::<EvalContext>();
    send_sync::<BuildClock>();
    send_sync::<EvalLimits>();
    send_sync::<regex::CompiledRegex>();
    send_sync::<std::sync::Arc<EvalContext>>();
};
