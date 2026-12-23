//! Compatibility with older @krate/runtime releases: the client helpers
//! this compiler's code calls that a release before 0.5.0 stable lacks
//! (`adoptRange`, `krateContextGetter`, ...) come from `runtime_compat.js`,
//! built on what those releases export. Go's compiler builds such a
//! project with the installed runtime; so does this one.

use std::path::Path;

use krate_renderer::runtime::RuntimeManifest;

/// The virtual module of the helpers.
pub const SPECIFIER: &str = "krate:runtime-compat";

const SOURCE: &str = include_str!("runtime_compat.js");

/// The runtime exports the helpers use, imported as `__rt_<name>`.
const NEEDS: &[&str] = &[
    "createEffect",
    "createSignal",
    "krateGetOwner",
    "krateUnmount",
    "krateTrackNode",
    "adoptValue",
    "disposeNode",
    "krateRefsEnter",
    "handleError",
];

/// The helpers the module provides.
const PROVIDES: &[&str] = &[
    "krateBranchEffect",
    "krateHosted",
    "krateRenderDeps",
    "krateProvide",
    "krateLookup",
    "krateProvideContext",
    "krateContextGetter",
    "krateOwn",
    "adoptRange",
    "krateRefsCommit",
    "krateRefsBatch",
    "krateSetOwnerShown",
    "attachOwner",
    "componentOwner",
    "krateHandleError",
    "krateMountGate",
];

/// Whether the compatibility module provides `name`.
pub fn provides(name: &str) -> bool {
    PROVIDES.contains(&name)
}

/// The compatibility module for the runtime in `dist`, or None when the
/// runtime lacks what the helpers are built on.
pub fn module(manifest: &RuntimeManifest, dist: &Path) -> Option<String> {
    let mut out = String::new();
    for name in NEEDS {
        let m = manifest.module_of(name)?;
        out.push_str(&format!(
            "import {{ {name} as __rt_{name} }} from {:?};\n",
            dist.join(m).to_string_lossy()
        ));
    }
    out.push_str(SOURCE);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every helper is exported by the module, and the module parses.
    #[test]
    fn the_module_exports_every_helper() {
        for name in PROVIDES {
            assert!(
                SOURCE.contains(&format!("export function {name}(")),
                "{name}"
            );
        }
        let alloc = oxc_allocator::Allocator::default();
        let ret = oxc_parser::Parser::new(&alloc, SOURCE, oxc_span::SourceType::mjs()).parse();
        assert!(!ret.diagnostics.has_errors());
    }
}
