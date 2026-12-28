//! Module loading: specifiers resolve as URLs (with the page's import map
//! for bare names), and sources come from the site directory.

use krate_doc::DirProvider;
use rquickjs::loader::ImportAttributes;
use rquickjs::module::Declared;
use rquickjs::{Ctx, Error, Module, Result};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Default)]
pub struct ImportMap {
    /// Specifier (or prefix ending in `/`) and the URL it maps to.
    pub imports: Vec<(String, String)>,
}

impl ImportMap {
    pub fn lookup(&self, name: &str) -> Option<String> {
        if let Some((_, url)) = self.imports.iter().find(|(k, _)| k == name) {
            return Some(url.clone());
        }
        // The longest prefix wins.
        self.imports
            .iter()
            .filter(|(k, _)| k.ends_with('/') && name.starts_with(k.as_str()))
            .max_by_key(|(k, _)| k.len())
            .map(|(k, url)| format!("{url}{}", &name[k.len()..]))
    }
}

pub struct Resolver {
    pub map: Rc<RefCell<ImportMap>>,
    /// The document's URL: the base of scripts without one.
    pub base: String,
}

impl rquickjs::loader::Resolver for Resolver {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> Result<String> {
        let relative = name.starts_with('/') || name.starts_with("./") || name.starts_with("../");
        if !relative {
            if let Some(url) = self.map.borrow().lookup(name) {
                return Ok(url);
            }
            if let Ok(url) = url::Url::parse(name) {
                return Ok(url.to_string());
            }
            return Err(Error::new_resolving(base, name));
        }
        let base_url = url::Url::parse(base)
            .ok()
            .filter(|u| u.scheme() == "http" || u.scheme() == "https")
            .or_else(|| url::Url::parse(&self.base).ok())
            .ok_or_else(|| Error::new_resolving(base, name))?;
        base_url
            .join(name)
            .map(|u| u.to_string())
            .map_err(|_| Error::new_resolving(base, name))
    }
}

pub struct Loader {
    pub net: Arc<DirProvider>,
}

impl Loader {
    /// The module as a build compiled it. What it imports is loaded with it.
    fn compiled<'js>(
        &self,
        ctx: &Ctx<'js>,
        name: &str,
        source: &[u8],
    ) -> Option<Module<'js, Declared>> {
        // SAFETY: the engine returns a constant string.
        #[allow(unsafe_code)]
        let engine = unsafe { std::ffi::CStr::from_ptr(rquickjs::qjs::JS_GetVersion()) };
        let code = self
            .net
            .source()?
            .compiled(name, source, engine.to_str().ok()?)?;
        // SAFETY: the embedder has the code from the app, whose build made it for
        // this version of the engine, and the engine checks its sum.
        #[allow(unsafe_code)]
        let module = unsafe { Module::load(ctx.clone(), &code) };
        if module.is_err() {
            // The source says what is wrong.
            drop(ctx.catch());
        }
        module.ok()
    }
}

impl rquickjs::loader::Loader for Loader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> Result<Module<'js, Declared>> {
        let bytes = self
            .net
            .read_url(name)
            .ok_or_else(|| Error::new_loading(name))?;
        let module = match self.compiled(ctx, name, &bytes) {
            Some(module) => module,
            None => Module::declare(ctx.clone(), name, bytes)?,
        };
        module.meta()?.set("url", name)?;
        Ok(module)
    }
}
