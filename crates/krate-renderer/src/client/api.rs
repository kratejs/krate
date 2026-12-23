//! The React (and Krate) APIs the client compiler lowers, recognized by
//! import binding.

use oxc_ast::ast::{Expression, ImportDeclarationSpecifier, Program, Statement};
use oxc_semantic::Scoping;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::FxHashMap;

use super::state::Creates;

/// A known API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Api {
    UseState,
    UseReducer,
    UseRef,
    UseMemo,
    UseCallback,
    UseEffect,
    UseLayoutEffect,
    UseInsertionEffect,
    UseContext,
    UseId,
    UseTransition,
    UseDeferredValue,
    UseSyncExternalStore,
    UseImperativeHandle,
    UseOptimistic,
    UseActionState,
    UseFormStatus,
    UseEffectEvent,
    UseDebugValue,
    Use,
    StartTransition,
    FlushSync,
    CreateContext,
    Image,
    /// `__krateCssScope` (from the bundler's scope rewrite).
    CssScope,
    /// `Slot` from @krate/runtime (asChild).
    Slot,
    Icon,
    SyntaxHighlight,
    CreateRef,
    Memo,
    ForwardRef,
    Lazy,
    CreatePortal,
    FindDomNode,
    Fragment,
    StrictMode,
    Suspense,
    Component,
    PureComponent,
    CreateElement,
    Children,
    CloneElement,
    IsValidElement,
    Profiler,
    RequestFormReset,
}

impl Api {
    pub fn by_name(name: &str) -> Option<Api> {
        Some(match name {
            "useState" => Api::UseState,
            "useReducer" => Api::UseReducer,
            "useRef" => Api::UseRef,
            "useMemo" => Api::UseMemo,
            "useCallback" => Api::UseCallback,
            "useEffect" => Api::UseEffect,
            "useLayoutEffect" => Api::UseLayoutEffect,
            "useInsertionEffect" => Api::UseInsertionEffect,
            "useContext" => Api::UseContext,
            "useId" => Api::UseId,
            "useTransition" => Api::UseTransition,
            "useDeferredValue" => Api::UseDeferredValue,
            "useSyncExternalStore" => Api::UseSyncExternalStore,
            "useImperativeHandle" => Api::UseImperativeHandle,
            "useOptimistic" => Api::UseOptimistic,
            "useActionState" | "useFormState" => Api::UseActionState,
            "useFormStatus" => Api::UseFormStatus,
            "useEffectEvent" | "experimental_useEffectEvent" => Api::UseEffectEvent,
            "useDebugValue" => Api::UseDebugValue,
            "use" => Api::Use,
            "startTransition" => Api::StartTransition,
            "flushSync" => Api::FlushSync,
            "createContext" => Api::CreateContext,
            "createRef" => Api::CreateRef,
            "memo" => Api::Memo,
            "forwardRef" => Api::ForwardRef,
            "lazy" => Api::Lazy,
            "createPortal" => Api::CreatePortal,
            "findDOMNode" => Api::FindDomNode,
            "Fragment" => Api::Fragment,
            "StrictMode" => Api::StrictMode,
            "Suspense" => Api::Suspense,
            "Component" => Api::Component,
            "PureComponent" => Api::PureComponent,
            "createElement" => Api::CreateElement,
            "Children" => Api::Children,
            "cloneElement" => Api::CloneElement,
            "isValidElement" => Api::IsValidElement,
            "Profiler" => Api::Profiler,
            "requestFormReset" => Api::RequestFormReset,
            _ => return None,
        })
    }

    /// Hooks: calls that belong to a component or hook body.
    pub fn is_hook(self) -> bool {
        matches!(
            self,
            Api::UseState
                | Api::UseReducer
                | Api::UseRef
                | Api::UseMemo
                | Api::UseCallback
                | Api::UseEffect
                | Api::UseLayoutEffect
                | Api::UseInsertionEffect
                | Api::UseContext
                | Api::UseId
                | Api::UseTransition
                | Api::UseDeferredValue
                | Api::UseSyncExternalStore
                | Api::UseImperativeHandle
                | Api::UseOptimistic
                | Api::UseActionState
                | Api::UseFormStatus
                | Api::UseEffectEvent
                | Api::UseDebugValue
        )
    }
}

/// Whether imports from `source` are the React (or Krate) API.
pub fn is_api_source(source: &str) -> bool {
    matches!(
        source,
        "react"
            | "react-dom"
            | "react-dom/client"
            | "preact"
            | "preact/hooks"
            | "preact/compat"
            | "krate"
    ) || source.starts_with("@krate/")
}

/// Whether the names a module imports from `source` are the runtime's
/// API: React and Preact, `krate` and `@krate/runtime` (with subpaths).
pub fn is_runtime_api_source(source: &str) -> bool {
    is_api_source(source)
        && (!source.starts_with("@krate/")
            || source == "@krate/runtime"
            || source.starts_with("@krate/runtime/"))
}

/// What an import binds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportKind {
    /// A named API (`useState`).
    Api(Api),
    /// The namespace or default object of an API module (`React`).
    Namespace,
    /// Something else from an API module.
    Other,
}

/// The API imports of a module, by local symbol.
#[derive(Debug, Default)]
pub struct ApiImports {
    by_symbol: FxHashMap<SymbolId, ImportKind>,
    /// Krate lifecycle functions imported from the runtime (`onMount`).
    lifecycle: rustc_hash::FxHashSet<SymbolId>,
    /// Router hooks imported from the runtime (Go's routerHooks): their
    /// results are getters, read like a custom hook's.
    router_hooks: rustc_hash::FxHashSet<SymbolId>,
    /// Functions that create state, imported from the runtime or another
    /// Krate package.
    creators: FxHashMap<SymbolId, Creates>,
    /// Everything imported from React or the runtime.
    runtime: rustc_hash::FxHashSet<SymbolId>,
}

/// The runtime hooks whose results follow the URL (Go's routerHooks).
const ROUTER_HOOKS: &[&str] = &[
    "usePathname",
    "useSearchParams",
    "useParams",
    "useSelectedLayoutSegment",
    "useSelectedLayoutSegments",
];

/// Runtime functions that set up their own lifecycle when a component
/// mounts: a component body calls them once, not on every render.
const LIFECYCLE: &[&str] = &["onMount", "onCleanup", "createEffect", "createRenderEffect"];

impl ApiImports {
    pub fn collect(program: &Program<'_>) -> Self {
        let mut out = ApiImports::default();
        for stmt in &program.body {
            let Statement::ImportDeclaration(d) = stmt else {
                continue;
            };
            let src = d.source.value.as_str().unwrap_or("");
            if !is_api_source(src) {
                continue;
            }
            // Another Krate package (`@krate/three/engine`) is a module
            // like any other: its names and namespace are not the runtime's.
            let runtime = is_runtime_api_source(src);
            for spec in d.specifiers.iter().flatten() {
                let (local, kind) = match spec {
                    _ if !runtime => (spec.local(), ImportKind::Other),
                    ImportDeclarationSpecifier::ImportSpecifier(s) => (
                        &s.local,
                        match (d.source.value.as_str(), s.imported.name().as_str()) {
                            (Some("@krate/runtime"), "Image") => ImportKind::Api(Api::Image),
                            (Some("@krate/runtime"), "__krateCssScope") => {
                                ImportKind::Api(Api::CssScope)
                            }
                            (Some("@krate/runtime"), "Slot") => ImportKind::Api(Api::Slot),
                            (Some("@krate/runtime"), "Icon") => ImportKind::Api(Api::Icon),
                            (Some("@krate/runtime"), "SyntaxHighlight") => {
                                ImportKind::Api(Api::SyntaxHighlight)
                            }
                            (Some("@krate/runtime"), "createScope" | "createScopeFlags") => {
                                ImportKind::Api(Api::CreateContext)
                            }
                            (_, name) => {
                                Api::by_name(name).map_or(ImportKind::Other, ImportKind::Api)
                            }
                        },
                    ),
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                        (&s.local, ImportKind::Namespace)
                    }
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                        (&s.local, ImportKind::Namespace)
                    }
                };
                if let Some(sym) = local.symbol_id.get() {
                    out.by_symbol.insert(sym, kind);
                    if runtime {
                        out.runtime.insert(sym);
                    }
                    if let ImportDeclarationSpecifier::ImportSpecifier(s) = spec
                        && let imported = s.imported.name()
                        && let Some(c) = if runtime {
                            Creates::runtime(imported.as_str())
                        } else {
                            Creates::package(src, imported.as_str())
                        }
                    {
                        out.creators.insert(sym, c);
                    }
                    if let ImportDeclarationSpecifier::ImportSpecifier(s) = spec
                        && !src.starts_with("react")
                        && !src.starts_with("preact")
                    {
                        let imported = s.imported.name().as_str();
                        let is_krate_pkg_hook = src.starts_with("@krate/")
                            && !runtime
                            && (imported == "createFrame"
                                || imported == "onFrame"
                                || is_hook_name(imported));
                        if (runtime && LIFECYCLE.contains(&imported)) || is_krate_pkg_hook {
                            out.lifecycle.insert(sym);
                        }
                    }
                    if src == "@krate/runtime"
                        && let ImportDeclarationSpecifier::ImportSpecifier(s) = spec
                        && ROUTER_HOOKS.contains(&s.imported.name().as_str())
                    {
                        out.router_hooks.insert(sym);
                    }
                }
            }
        }
        out
    }

    /// Whether `sym` is a runtime router hook ([`ROUTER_HOOKS`]).
    pub fn is_router_hook(&self, sym: SymbolId) -> bool {
        self.router_hooks.contains(&sym)
    }

    /// Whether `sym` is imported from React or the runtime.
    pub fn is_runtime(&self, sym: SymbolId) -> bool {
        self.runtime.contains(&sym)
    }

    /// What a function imported from a Krate package creates.
    pub fn creates(&self, sym: SymbolId) -> Option<Creates> {
        self.creators.get(&sym).copied()
    }

    /// What calling `callee` creates: `createSignal(..)` or, through a
    /// namespace, `krate.createSignal(..)`.
    pub fn creator_of(&self, scoping: &Scoping, callee: &Expression<'_>) -> Option<Creates> {
        let symbol = |e: &Expression<'_>| match e.without_parentheses() {
            Expression::Identifier(id) => {
                scoping.get_reference(id.reference_id.get()?).symbol_id()
            }
            _ => None,
        };
        match callee.without_parentheses() {
            Expression::StaticMemberExpression(m) => {
                (self.kind(symbol(&m.object)?)? == ImportKind::Namespace)
                    .then(|| Creates::runtime(m.property.name.as_str()))?
            }
            e => self.creates(symbol(e)?),
        }
    }

    pub fn kind(&self, sym: SymbolId) -> Option<ImportKind> {
        self.by_symbol.get(&sym).copied()
    }

    /// Whether a call of `callee` is a Krate lifecycle call ([`LIFECYCLE`]).
    pub fn is_lifecycle_call(&self, scoping: &Scoping, callee: &Expression<'_>) -> bool {
        let Expression::Identifier(id) = callee.without_parentheses() else {
            return false;
        };
        id.reference_id
            .get()
            .and_then(|r| scoping.get_reference(r).symbol_id())
            .is_some_and(|s| self.lifecycle.contains(&s))
    }

    /// The API an expression names: `useState` or `React.useState`.
    pub fn api_of(&self, scoping: &Scoping, e: &Expression<'_>) -> Option<Api> {
        match e.without_parentheses() {
            Expression::Identifier(id) => {
                let sym = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
                match self.kind(sym)? {
                    ImportKind::Api(a) => Some(a),
                    _ => None,
                }
            }
            Expression::StaticMemberExpression(m) => {
                let Expression::Identifier(obj) = m.object.without_parentheses() else {
                    return None;
                };
                let sym = scoping.get_reference(obj.reference_id.get()?).symbol_id()?;
                if self.kind(sym)? != ImportKind::Namespace {
                    return None;
                }
                Api::by_name(m.property.name.as_str())
            }
            _ => None,
        }
    }
}

/// `useFoo`: a custom hook by React's naming rule.
pub fn is_hook_name(name: &str) -> bool {
    name.strip_prefix("use")
        .and_then(|r| r.chars().next())
        .is_some_and(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// A component name starts with an uppercase letter.
pub fn is_component_name(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
}
