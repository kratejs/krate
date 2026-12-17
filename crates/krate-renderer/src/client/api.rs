//! The React (and Krate) APIs the client compiler lowers, recognized by
//! import binding.

use oxc_ast::ast::{Expression, ImportDeclarationSpecifier, Program, Statement};
use oxc_semantic::Scoping;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::FxHashMap;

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
}

impl ApiImports {
    pub fn collect(program: &Program<'_>) -> Self {
        let mut out = ApiImports::default();
        for stmt in &program.body {
            let Statement::ImportDeclaration(d) = stmt else {
                continue;
            };
            if !is_api_source(d.source.value.as_str().unwrap_or("")) {
                continue;
            }
            for spec in d.specifiers.iter().flatten() {
                let (local, kind) = match spec {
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
                }
            }
        }
        out
    }

    pub fn kind(&self, sym: SymbolId) -> Option<ImportKind> {
        self.by_symbol.get(&sym).copied()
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
