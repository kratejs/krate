//! The functions, streams and signals of a module that the page can use.

use std::rc::Rc;

use krate_diag::Diagnostic;
use syn::spanned::Spanned;
use syn::{FnArg, GenericParam, Item, Pat, ReturnType, Type, TypeParamBound};

use super::serde::Way;
use super::source::{Found, Module, Sources, at, is_public, plain, segments};
use super::types::{Scope, Types, docs};
use super::{NAMES, SIGNATURE};
use crate::host::Kind;

/// The comment before a function that runs while the app is built.
const BUILD: &str = "krate:build";

/// Something the page can use.
pub struct Export {
    pub name: String,
    pub kind: Kind,
    /// How generated code names it: `crate::lib::tasks::add`.
    pub path: String,
    pub is_async: bool,
    /// Whether it takes a `Ctx` first, and whether that is borrowed.
    pub ctx: Option<bool>,
    pub params: Vec<Param>,
    /// The TypeScript type of what it returns, of the items of a stream or of
    /// a signal. None when it returns nothing.
    pub result: Option<String>,
    pub build: bool,
    pub docs: String,
    /// The place of its name, for what the compiler says of its glue.
    pub at: (std::path::PathBuf, i64, i64),
}

pub struct Param {
    pub name: String,
    /// The TypeScript type.
    pub ty: String,
}

fn code_path(module: &Module, name: &syn::Ident) -> String {
    let mut out = String::from("crate");
    for n in &module.names {
        out.push_str("::");
        out.push_str(&krate_build::cargo::modules::raw(n));
    }
    format!("{out}::{name}")
}

fn position(module: &Module, ident: &syn::Ident) -> (std::path::PathBuf, i64, i64) {
    let start = ident.span().start();
    let number = |n: usize| i64::try_from(n).unwrap_or(1);
    let path = module.file.path.clone();
    (path, number(start.line), number(start.column + 1))
}

/// Whether the comments right above an item mark it for the build.
fn is_build(module: &Module, item: &syn::ItemFn) -> bool {
    let first = item.attrs.first().map_or_else(
        || {
            item.vis
                .span()
                .start()
                .line
                .min(item.sig.span().start().line)
        },
        |a| a.span().start().line,
    );
    let lines: Vec<&str> = module.file.text.lines().collect();
    let end = item.sig.ident.span().start().line.min(lines.len() + 1);
    let above = lines[..first.saturating_sub(1).min(lines.len())]
        .iter()
        .rev();
    let above = above.take_while(|l| l.trim_start().starts_with("//"));
    // Or between its attributes.
    let between = lines[first.saturating_sub(1).min(lines.len())..end - 1].iter();
    above.chain(between).any(|l| {
        let text = l.trim_start().strip_prefix("//").unwrap_or("").trim();
        text == BUILD
    })
}

/// What a type is behind `Result`.
fn success(types: &Types<'_>, ty: &Type, scope: &Scope) -> (Type, Scope) {
    let (ty, scope) = types.bare(ty, scope);
    let ok = match types.outside(&ty, &scope) {
        Some((names, arguments)) if names.last().is_some_and(|n| n == "Result") => {
            arguments.into_iter().next()
        }
        _ => None,
    };
    match ok {
        Some(ok) => types.bare(&ok, &scope),
        None => (ty, scope),
    }
}

/// The type of the items, when a type is a stream.
fn items(types: &Types<'_>, ty: &Type, scope: &Scope) -> Option<(Type, Scope)> {
    let of_bounds = |bounds: &syn::punctuated::Punctuated<TypeParamBound, syn::Token![+]>| {
        bounds.iter().find_map(|b| {
            let TypeParamBound::Trait(t) = b else {
                return None;
            };
            let last = t.path.segments.last()?;
            let syn::PathArguments::AngleBracketed(a) = &last.arguments else {
                return None;
            };
            if last.ident != "Stream" {
                return None;
            }
            a.args.iter().find_map(|a| match a {
                syn::GenericArgument::AssocType(a) if a.ident == "Item" => Some(a.ty.clone()),
                _ => None,
            })
        })
    };
    let (ty, scope) = types.bare(ty, scope);
    let item = match &ty {
        Type::ImplTrait(t) => of_bounds(&t.bounds)?,
        Type::TraitObject(t) => of_bounds(&t.bounds)?,
        Type::Path(_) => {
            let (names, arguments) = types.outside(&ty, &scope)?;
            let last = names.last()?;
            let first = arguments.first()?;
            if last == "Pin" || last == "Box" {
                return items(types, first, &scope);
            }
            if last != "Watch" && !last.ends_with("Stream") {
                return None;
            }
            first.clone()
        }
        _ => return None,
    };
    Some((item, scope))
}

/// Reads what the page can use of modules.
pub struct Reader<'r, 's> {
    pub sources: &'r Sources<'s>,
    pub types: Types<'r>,
    pub errors: Vec<Diagnostic>,
}

impl<'r, 's> Reader<'r, 's> {
    pub fn new(sources: &'r Sources<'s>) -> Self {
        Self {
            sources,
            types: Types::new(sources),
            errors: Vec::new(),
        }
    }

    /// The names that a module has for the page.
    pub fn names(&self, module: &Module) -> Vec<String> {
        let named = module.items.iter().filter_map(|i| match i {
            Item::Fn(f) if is_public(&f.vis) => Some(plain(&f.sig.ident)),
            Item::Static(s) if is_public(&s.vis) => Some(plain(&s.ident)),
            _ => None,
        });
        named.collect()
    }

    /// Finds a name of a module, also one that it gives on with `pub use`.
    /// `Err` has the place of an item that the page cannot use, and why.
    pub fn export(
        &mut self,
        module: &Rc<Module>,
        name: &str,
    ) -> Result<Export, Option<Box<Diagnostic>>> {
        let found = self.sources.resolve(module, &["self".into(), name.into()]);
        let Found::Item(module, n) = found else {
            return Err(None);
        };
        let private = |ident: &syn::Ident, what: &str| {
            let message = format!("{what} {name} is private");
            let hint = "write `pub` before it: the page can use what is public";
            Err(Some(Box::new(at(
                &module.file,
                ident.span(),
                NAMES,
                message,
                hint,
            ))))
        };
        match &module.items[n] {
            Item::Fn(f) if !is_public(&f.vis) => private(&f.sig.ident, "the function"),
            Item::Static(s) if !is_public(&s.vis) => private(&s.ident, "the static"),
            Item::Fn(f) => self.function(&module, f).map_err(Some),
            Item::Static(s) => self.signal(&module, s).map_err(Some),
            Item::Const(c) => {
                let message = format!("{name} is a constant, which the page cannot read");
                let hint = "write a function that returns the value, or a `pub static` with a Signal if it changes";
                Err(Some(Box::new(at(
                    &module.file,
                    c.ident.span(),
                    NAMES,
                    message,
                    hint,
                ))))
            }
            _ => Err(None),
        }
    }

    fn signal(
        &mut self,
        module: &Rc<Module>,
        s: &syn::ItemStatic,
    ) -> Result<Export, Box<Diagnostic>> {
        let scope = Scope::new(module.clone());
        let mut of = self.types.bare(&s.ty, &scope);
        let mut value = None;
        // It may be in a LazyLock.
        for _ in 0..2 {
            let Some((names, arguments)) = self.types.outside(&of.0, &of.1) else {
                break;
            };
            let first = arguments.into_iter().next();
            match (names.last().map(String::as_str), first) {
                (Some("Signal"), Some(t)) => {
                    value = Some((t, of.1.clone()));
                    break;
                }
                (Some("LazyLock"), Some(t)) => of = self.types.bare(&t, &of.1),
                _ => break,
            }
        }
        let name = plain(&s.ident);
        let Some((value, scope)) = value else {
            let message = format!("the static {name} is not a Signal, so the page cannot read it");
            let hint = "write a function that returns the value, or make it a `krate::Signal` if it changes";
            return Err(Box::new(at(
                &module.file,
                s.ident.span(),
                NAMES,
                message,
                hint,
            )));
        };
        Ok(Export {
            kind: Kind::Signal,
            path: code_path(module, &s.ident),
            is_async: false,
            ctx: None,
            params: Vec::new(),
            result: Some(self.types.of(&value, &scope, Way::Out)),
            build: false,
            docs: docs(&s.attrs),
            at: position(module, &s.ident),
            name,
        })
    }

    fn is_ctx(&self, ty: &Type, scope: &Scope) -> bool {
        let Type::Path(p) = ty else { return false };
        let found = self.sources.resolve(&scope.module, &segments(&p.path));
        matches!(found, Found::Outside(names) if names == ["krate", "Ctx"])
    }

    fn function(
        &mut self,
        module: &Rc<Module>,
        f: &syn::ItemFn,
    ) -> Result<Export, Box<Diagnostic>> {
        let name = plain(&f.sig.ident);
        let refuse = |span: proc_macro2::Span, what: &str, hint: &str| {
            let message = format!("the page cannot call {name}: {what}");
            Err(Box::new(at(&module.file, span, SIGNATURE, message, hint)))
        };
        let generic = f.sig.generics.params.iter();
        let mut generic = generic.filter(|p| !matches!(p, GenericParam::Lifetime(_)));
        if let Some(p) = generic.next() {
            let hint = "write a function for each type that the page needs";
            return refuse(p.span(), "it is generic", hint);
        }
        if let Some(u) = &f.sig.unsafety {
            let hint = "call it in a safe function, and import that one";
            return refuse(u.span(), "it is unsafe", hint);
        }
        let scope = Scope::new(module.clone());
        let (mut ctx, mut params) = (None, Vec::new());
        for (n, input) in f.sig.inputs.iter().enumerate() {
            let FnArg::Typed(p) = input else {
                return refuse(input.span(), "it is a method", "write a function");
            };
            let borrowed = match &*p.ty {
                Type::Reference(r) => Some(&*r.elem),
                _ => None,
            };
            if self.is_ctx(borrowed.unwrap_or(&p.ty), &scope) {
                if n > 0 {
                    let hint = "a `Ctx` is the first parameter";
                    return refuse(p.span(), "its Ctx is not the first parameter", hint);
                }
                ctx = Some(borrowed.is_some());
                continue;
            }
            if borrowed.is_some() {
                let hint = "take the value itself: `String` for `&str`, `Vec<T>` for `&[T]`";
                return refuse(p.ty.span(), "a parameter is a reference", hint);
            }
            if let Type::ImplTrait(t) = &*p.ty {
                let hint = "write the type itself";
                return refuse(t.span(), "a parameter is `impl Trait`", hint);
            }
            let given = match &*p.pat {
                Pat::Ident(i) => plain(&i.ident).trim_start_matches('_').to_owned(),
                _ => String::new(),
            };
            params.push(Param {
                name: given,
                ty: self.types.of(&p.ty, &scope, Way::In),
            });
        }
        let mut kind = Kind::Func;
        let result = match &f.sig.output {
            ReturnType::Default => None,
            ReturnType::Type(_, t) => {
                let (ok, inner) = success(&self.types, t, &scope);
                if let Some((item, inner)) = items(&self.types, &ok, &inner) {
                    kind = Kind::Stream;
                    let (item, inner) = success(&self.types, &item, &inner);
                    Some(self.types.of(&item, &inner, Way::Out))
                } else if matches!(&ok, Type::Tuple(t) if t.elems.is_empty()) {
                    None
                } else {
                    Some(self.types.of(&ok, &inner, Way::Out))
                }
            }
        };
        let build = is_build(module, f);
        if build && kind == Kind::Stream {
            let hint = "a function that runs while the app is built returns one value";
            return refuse(f.sig.ident.span(), "a stream cannot run in the build", hint);
        }
        Ok(Export {
            kind,
            path: code_path(module, &f.sig.ident),
            is_async: f.sig.asyncness.is_some(),
            ctx,
            params,
            result,
            build,
            docs: docs(&f.attrs),
            at: position(module, &f.sig.ident),
            name,
        })
    }
}
