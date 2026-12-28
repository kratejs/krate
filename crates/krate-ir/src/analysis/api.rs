//! The component-model APIs the compiler understands, and the imports that
//! bind them.
//!
//! An import is recognized by its source (React, Preact or a Krate package)
//! and imported name, and resolved through `oxc_semantic` symbols: a local
//! function called `useState` is not React's.

use oxc_ast::ast::{
    Expression, IdentifierReference, ImportDeclarationSpecifier, Program, Statement,
};
use oxc_semantic::Scoping;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::FxHashMap;

use crate::ir::BuiltinKind;

/// A known API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Api {
    UseState,
    UseReducer,
    UseRef,
    CreateRef,
    /// `useFormStatus` from react-dom: not pending at build time.
    UseFormStatus,
    UseMemo,
    UseCallback,
    /// `useEffect`, `useLayoutEffect`, `useInsertionEffect`.
    UseEffect,
    UseContext,
    Use,
    UseId,
    UseTransition,
    UseDeferredValue,
    UseSyncExternalStore,
    UseImperativeHandle,
    UseOptimistic,
    UseActionState,
    StartTransition,
    CreateSignal,
    CreateCssScope,
    CreateCssFlags,
    /// `Slot`: renders its child with the Slot's props merged in.
    Slot,
    /// `__krateCssScope`: the markup helpers of a scope whose parts are in
    /// other components (added by the bundler's rewrite).
    KrateCssScope,
    /// `clsx`, `twMerge`, `cn` and `cva`, folded natively.
    ClassHelper(ClassHelper),
    Children,
    CloneElement,
    JsxFactory,
    /// `createMemo`, `krateDerived`.
    CreateMemo,
    /// `createEffect`, `onMount`, `onCleanup`, `createRenderEffect`.
    CreateEffect,
    CreateContext,
    /// `createScope`, `createScopeFlags`: a context whose default is `{}`.
    CreateScope,
    Memo,
    ForwardRef,
    /// `Component`, the base of class components.
    Component,
    PureComponent,
    /// `lazy(load)`: a component loaded on first render.
    Lazy,
    Fragment,
    StrictMode,
    Show,
    For,
    /// `createPortal(children, container)` from react-dom.
    CreatePortal,
    Builtin(BuiltinKind),
    /// A router hook, read from the page's own route.
    Route(RouteHook),
    /// `createResource(source, fetcher)`: not loaded at build time.
    CreateResource,
    /// `createReducer(reducer, initial, init?)`.
    CreateReducer,
    /// `createExternalStore(subscribe, getSnapshot, getServerSnapshot?)`.
    CreateExternalStore,
    /// `createDeferredValue(get, initial?)`.
    CreateDeferredValue,
    /// `createEffectEvent(fn)`: `fn` itself during render.
    CreateEffectEvent,
    /// `createMemoDeps(fn, deps)`: a getter of `fn()`.
    CreateMemoDeps,
    /// `createCallbackDeps(fn, deps)`: a getter of `fn`.
    CreateCallbackDeps,
    /// `untrack(fn)`: `fn()`.
    Untrack,
}

/// The router hooks of @krate/runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RouteHook {
    Pathname,
    Params,
    SearchParams,
    Router,
    /// `krateCurrentRoute()`, the Pages Router helper's read.
    CurrentRoute,
    LayoutSegments,
    LayoutSegment,
}

impl Api {
    /// The API for a name exported by React or a Krate package.
    pub fn by_name(name: &str, krate: bool) -> Option<Api> {
        Some(match name {
            "Children" => Api::Children,
            "cloneElement" => Api::CloneElement,
            "useState" => Api::UseState,
            "useReducer" => Api::UseReducer,
            "useRef" => Api::UseRef,
            "createRef" => Api::CreateRef,
            "useFormStatus" => Api::UseFormStatus,
            "useMemo" => Api::UseMemo,
            "useCallback" => Api::UseCallback,
            "useEffect" | "useLayoutEffect" | "useInsertionEffect" => Api::UseEffect,
            "use" => Api::Use,
            "useContext" => Api::UseContext,
            "useId" => Api::UseId,
            "useTransition" => Api::UseTransition,
            "useDeferredValue" => Api::UseDeferredValue,
            "useSyncExternalStore" => Api::UseSyncExternalStore,
            "useImperativeHandle" => Api::UseImperativeHandle,
            "useOptimistic" => Api::UseOptimistic,
            "useActionState" | "useFormState" => Api::UseActionState,
            "startTransition" => Api::StartTransition,
            "createContext" => Api::CreateContext,
            "memo" => Api::Memo,
            "forwardRef" => Api::ForwardRef,
            "Component" => Api::Component,
            "PureComponent" => Api::PureComponent,
            "lazy" => Api::Lazy,
            "Fragment" => Api::Fragment,
            "StrictMode" => Api::StrictMode,
            "createPortal" => Api::CreatePortal,
            "Suspense" => Api::Builtin(BuiltinKind::Suspense),
            "createCSSFlags" if krate => Api::CreateCssFlags,
            "__krateCssScope" if krate => Api::KrateCssScope,
            "Slot" if krate => Api::Slot,
            "cn" if krate => Api::ClassHelper(ClassHelper::Cn),
            "cva" if krate => Api::ClassHelper(ClassHelper::Cva),
            "clsx" if krate => Api::ClassHelper(ClassHelper::Clsx),
            "twMerge" if krate => Api::ClassHelper(ClassHelper::TwMerge),
            "createSignal" if krate => Api::CreateSignal,
            "createCSSChoice" | "createCSSGroup" | "createCSSToggle" | "createCSSRange"
                if krate =>
            {
                Api::CreateCssScope
            }
            "createScope" | "createScopeFlags" if krate => Api::CreateScope,
            "createMemo" | "krateDerived" if krate => Api::CreateMemo,
            "createEffect" | "createEffectDeps" | "createRenderEffect" | "onMount"
            | "onCleanup"
                if krate =>
            {
                Api::CreateEffect
            }
            "usePathname" if krate => Api::Route(RouteHook::Pathname),
            "useParams" if krate => Api::Route(RouteHook::Params),
            "useSearchParams" if krate => Api::Route(RouteHook::SearchParams),
            "useRouter" if krate => Api::Route(RouteHook::Router),
            "krateCurrentRoute" if krate => Api::Route(RouteHook::CurrentRoute),
            "useSelectedLayoutSegments" if krate => Api::Route(RouteHook::LayoutSegments),
            "useSelectedLayoutSegment" if krate => Api::Route(RouteHook::LayoutSegment),
            "createResource" if krate => Api::CreateResource,
            "createReducer" if krate => Api::CreateReducer,
            "createExternalStore" if krate => Api::CreateExternalStore,
            "createDeferredValue" if krate => Api::CreateDeferredValue,
            "createEffectEvent" if krate => Api::CreateEffectEvent,
            "createMemoDeps" if krate => Api::CreateMemoDeps,
            "createCallbackDeps" if krate => Api::CreateCallbackDeps,
            "untrack" if krate => Api::Untrack,
            "Show" if krate => Api::Show,
            "For" if krate => Api::For,
            _ if krate => Api::Builtin(BuiltinKind::from_name(name)?),
            _ => return None,
        })
    }

    /// Hooks whose value is a reactive cell. The route hooks follow the
    /// URL after client navigation, so what reads them stays bound.
    pub fn is_state(self) -> bool {
        matches!(
            self,
            Api::UseState
                | Api::UseReducer
                | Api::CreateSignal
                | Api::UseSyncExternalStore
                | Api::UseOptimistic
                | Api::UseActionState
                | Api::CreateResource
                | Api::CreateReducer
                | Api::CreateExternalStore
                | Api::CreateDeferredValue
        ) || matches!(self, Api::Route(r) if r != RouteHook::Router)
    }

    /// Hooks that make a component interactive by themselves.
    pub fn is_interactive(self) -> bool {
        self.is_state()
            || matches!(
                self,
                Api::UseEffect
                    | Api::UseRef
                    | Api::CreateEffect
                    | Api::UseTransition
                    | Api::UseImperativeHandle
            )
    }
}

/// A class-name helper the build folds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClassHelper {
    /// clsx's join of class values, which is classnames' too.
    Clsx,
    /// twMerge of the joined values.
    TwMerge,
    /// `twMerge(clsx(..))`.
    Cn,
    /// The Krate runtime's `cva` (the result is merged).
    Cva,
    /// class-variance-authority's `cva` (the result is joined).
    NpmCva,
}

impl ClassHelper {
    /// The helper an import from a package or project module binds.
    /// The packages' own exports are recognized by name; a project's
    /// `cn` (shadcn/ui's `twMerge(clsx(..))` in `lib/utils`), `clsx` and
    /// `twMerge` by the name they are imported as, as the Go compiler
    /// folds them.
    pub fn of_import(source: &str, imported: Imported<'_>) -> Option<ClassHelper> {
        let name = match imported {
            Imported::Named(n) => n,
            Imported::Default if matches!(source, "clsx" | "clsx/lite" | "classnames") => "clsx",
            _ => return None,
        };
        Some(match (source, name) {
            ("clsx" | "clsx/lite" | "classnames", "clsx") => ClassHelper::Clsx,
            ("tailwind-merge", "twMerge") => ClassHelper::TwMerge,
            ("class-variance-authority", "cva") => ClassHelper::NpmCva,
            ("class-variance-authority", "cx") => ClassHelper::Clsx,
            ("clsx" | "clsx/lite" | "tailwind-merge" | "class-variance-authority", _) => {
                return None;
            }
            (_, "cn") => ClassHelper::Cn,
            (_, "clsx") => ClassHelper::Clsx,
            (_, "twMerge") => ClassHelper::TwMerge,
            _ => return None,
        })
    }
}

/// What kind of module an import comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Library {
    React,
    Krate,
    Other,
}

impl Library {
    pub fn of(source: &str) -> Library {
        match source {
            "react" | "react-dom" | "preact" | "preact/hooks" | "preact/compat" => Library::React,
            "krate" => Library::Krate,
            s if s.starts_with("@krate/") => Library::Krate,
            _ => Library::Other,
        }
    }
}

/// The name an import binds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Imported<'a> {
    Named(&'a str),
    Default,
    Namespace,
}

impl Imported<'_> {
    pub fn as_str(&self) -> &str {
        match self {
            Imported::Named(n) => n,
            Imported::Default => "default",
            Imported::Namespace => "*",
        }
    }
}

/// One import binding.
#[derive(Clone, Copy, Debug)]
pub struct Import<'a> {
    pub source: &'a str,
    pub imported: Imported<'a>,
    pub library: Library,
}

impl Import<'_> {
    /// The API a named import binds.
    pub fn api(&self) -> Option<Api> {
        if self.source == "react/jsx-runtime"
            && matches!(self.imported, Imported::Named("jsx" | "jsxs"))
        {
            return Some(Api::JsxFactory);
        }
        match (self.library, self.imported) {
            (Library::Other, imported) => {
                ClassHelper::of_import(self.source, imported).map(Api::ClassHelper)
            }
            (lib, Imported::Named(n)) => Api::by_name(n, lib == Library::Krate),
            _ => None,
        }
    }

    /// Whether the binding is a namespace object of a known library
    /// (`import * as React from "react"`, `import React from "react"`).
    pub fn is_api_namespace(&self) -> bool {
        self.library != Library::Other && !matches!(self.imported, Imported::Named(_))
    }
}

/// The module's import bindings by symbol.
#[derive(Debug, Default)]
pub struct Imports<'a> {
    by_symbol: FxHashMap<SymbolId, Import<'a>>,
    /// In source order, for deterministic iteration.
    order: Vec<SymbolId>,
}

impl<'a> Imports<'a> {
    pub fn collect(program: &'a Program<'a>) -> Self {
        let mut out = Imports::default();
        for stmt in &program.body {
            let Statement::ImportDeclaration(d) = stmt else {
                continue;
            };
            if d.import_kind.is_type() {
                continue;
            }
            let source = d.source.value.as_str().unwrap_or("");
            let library = Library::of(source);
            for spec in d.specifiers.iter().flatten() {
                let (local, imported) = match spec {
                    ImportDeclarationSpecifier::ImportSpecifier(s) => {
                        if s.import_kind.is_type() {
                            continue;
                        }
                        (&s.local, Imported::Named(s.imported.name().as_str()))
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                        (&s.local, Imported::Default)
                    }
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                        (&s.local, Imported::Namespace)
                    }
                };
                let sym = local.symbol_id();
                out.order.push(sym);
                out.by_symbol.insert(
                    sym,
                    Import {
                        source,
                        imported,
                        library,
                    },
                );
            }
        }
        out
    }

    pub fn get(&self, sym: SymbolId) -> Option<&Import<'a>> {
        self.by_symbol.get(&sym)
    }

    /// Import bindings in source order.
    pub fn iter(&self) -> impl Iterator<Item = (SymbolId, &Import<'a>)> + '_ {
        self.order.iter().map(|s| (*s, &self.by_symbol[s]))
    }

    /// The import an identifier reference resolves to.
    pub fn of_reference(
        &self,
        scoping: &Scoping,
        id: &IdentifierReference<'_>,
    ) -> Option<&Import<'a>> {
        let sym = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
        self.get(sym)
    }

    /// The API an expression names: an imported binding (`useState`) or a
    /// member of an imported namespace (`React.useState`).
    pub fn api_of(&self, scoping: &Scoping, e: &Expression<'_>) -> Option<Api> {
        match e.without_parentheses() {
            Expression::Identifier(id) => self.of_reference(scoping, id)?.api(),
            Expression::StaticMemberExpression(m) => {
                let Expression::Identifier(obj) = m.object.without_parentheses() else {
                    return None;
                };
                let imp = self.of_reference(scoping, obj)?;
                if !imp.is_api_namespace() {
                    return None;
                }
                Api::by_name(m.property.name.as_str(), imp.library == Library::Krate)
            }
            _ => None,
        }
    }
}
