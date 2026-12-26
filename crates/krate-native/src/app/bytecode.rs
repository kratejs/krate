//! Compiles modules ahead to the bytecode of the script engine.

use std::ffi::CStr;

use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::{Context, Ctx, Module, Result, Runtime, WriteOptions, qjs};

/// The version of the engine, which another one has to have to read the bytecode.
#[allow(unsafe_code)]
pub fn engine() -> &'static str {
    // SAFETY: the engine returns a constant string.
    let version = unsafe { CStr::from_ptr(qjs::JS_GetVersion()) };
    version.to_str().unwrap_or_default()
}

/// What a module imports is empty here: the engine wants to know the modules, and
/// their exports only when they are linked.
struct Nothing;

impl Resolver for Nothing {
    fn resolve<'js>(
        &mut self,
        _: &Ctx<'js>,
        _: &str,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> Result<String> {
        Ok(name.to_owned())
    }
}

impl Loader for Nothing {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> Result<Module<'js, Declared>> {
        Module::declare(ctx.clone(), name, "")
    }
}

/// Compiles a module of this name without what it imports. `None` when that
/// fails: whoever runs the source will tell why. It keeps the source of its
/// functions, which scripts can ask for.
pub fn module(name: &str, source: &[u8]) -> Option<Vec<u8>> {
    let runtime = Runtime::new().ok()?;
    runtime.set_loader(Nothing, Nothing);
    let context = Context::full(&runtime).ok()?;
    context.with(|ctx| {
        let module = Module::declare(ctx, name, source).ok()?;
        module.write(WriteOptions::default()).ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_module_compiles_without_its_imports() {
        let code = module(
            "https://x/a.js",
            b"import { a } from './b.js'; export const c = a;",
        );
        assert!(code.is_some_and(|c| !c.is_empty()));
        assert!(module("https://x/a.js", b"export const = 1").is_none());
        assert!(!engine().is_empty());
    }
}
