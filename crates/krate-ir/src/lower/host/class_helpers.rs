//! Evaluate the runtime's class rules only for serializable arguments.

use krate_eval::{Abort, HostCall, HostFunction, Value, to_js_source};

const HELPERS: &str = include_str!("../../../../../packages/runtime/src/class-helpers.ts");

pub(super) struct Variants<'a>(pub Vec<Value<'a>>);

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
        evaluate(cx, &format!("cva({config})"), args)
    }
}

pub(super) fn evaluate<'a>(
    cx: &HostCall<'a, '_, '_>,
    helper: &str,
    args: &[Value<'a>],
) -> Result<Value<'a>, Abort<'a>> {
    let inputs = arguments(args).ok_or_else(|| cx.decline("dynamic class values"))?;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("class-helpers");
    let opts = krate_jseval::Options {
        source: format!(
            "import {{ cn, cva }} from './helpers.ts'; globalThis.__krateEvalResult = {helper}({inputs});"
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
    krate_jseval::eval(&opts)
        .ok()
        .and_then(|v| v.as_str().map(|s| Value::str(s.to_owned())))
        .ok_or_else(|| cx.decline("class helper evaluation failed"))
}
