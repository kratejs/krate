//! Evaluate the runtime's class rules only for serializable arguments.

use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::rc::Rc;

use krate_eval::{Abort, HostCall, HostFunction, Value, to_js_source};

const HELPERS: &str = include_str!("../../../../../packages/runtime/src/class-helpers.ts");

#[derive(Clone, Default)]
pub(super) struct Cache(Rc<RefCell<FxHashMap<String, String>>>);

pub(super) struct Variants<'a>(pub Vec<Value<'a>>, pub Cache);

fn arguments(args: &[Value<'_>]) -> Option<String> {
    Some(
        args.iter()
            .map(to_js_source)
            .collect::<Option<Vec<_>>>()?
            .join(","),
    )
}

impl<'a> HostFunction<'a> for Variants<'a> {
    fn name(&self) -> &str {
        "variants"
    }

    fn call(
        &self,
        cx: &mut HostCall<'a, '_, '_>,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Abort<'a>> {
        let config =
            arguments(&self.0).ok_or_else(|| cx.decline("dynamic variant configuration"))?;
        evaluate(&self.1, cx, &format!("cva({config})"), args)
    }
}

pub(super) fn evaluate<'a>(
    cache: &Cache,
    cx: &HostCall<'a, '_, '_>,
    helper: &str,
    args: &[Value<'a>],
) -> Result<Value<'a>, Abort<'a>> {
    let inputs = arguments(args).ok_or_else(|| cx.decline("dynamic class values"))?;
    let call = format!("{helper}({inputs})");
    cache
        .run(call)
        .map(Value::str)
        .ok_or_else(|| cx.decline("class helper evaluation failed"))
}

impl Cache {
    fn run(&self, call: String) -> Option<String> {
        if let Some(result) = self.0.borrow().get(&call) {
            return Some(result.clone());
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("class-helpers");
        let opts = krate_jseval::Options {
            source: format!(
                "import {{ cn, cva }} from './helpers.ts'; globalThis.__krateEvalResult = {call};"
            ),
            virtual_files: [
                (root.join("helpers.ts"), HELPERS.to_owned()),
                // Only Slot uses the DOM event module.
                (
                    root.join("events.js"),
                    "export function krateOn(){ throw new Error('DOM unavailable') }".into(),
                ),
            ]
            .into(),
            resolve_dir: root,
            ..Default::default()
        };
        let result = krate_jseval::eval(&opts).ok()?.as_str()?.to_owned();
        self.0.borrow_mut().insert(call, result.clone());
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_results_are_shared_only_within_the_page() {
        let page = Cache::default();
        for call in ["cn('a')", "cva('a', {})()"] {
            assert_eq!(page.run(call.into()).as_deref(), Some("a"));
            assert_eq!(page.clone().run(call.into()).as_deref(), Some("a"));
        }
        assert_eq!(page.0.borrow().len(), 2);
        assert!(Cache::default().0.borrow().is_empty());
    }
}
