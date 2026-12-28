export { createSignal, createReducer, createCSSChoice, createCSSToggle, createCSSFlags, createCSSGroup, createCSSRange, createCSSStack, createEffect, createMemo, createRoot, onCleanup, onMount, forwardRef, useRef, disposeAll, afterFlush } from './signal.js';
export {
  getOwner,
  createOwner,
  runWithOwner,
  onOwnerCleanup,
  setBoundary,
  handleError,
  componentStack,
  mountOwner,
  unmountOwner,
  unmountChildren,
  remountChildren,
} from './boundary.js';
export type { Owner, OwnerState, BoundaryHandler, ErrorInfo } from './boundary.js';
export type { ClassSpec, ClassInstance } from './class-component.js';
export type { CSSARIAOptions, CSSVars, CSSPrimitiveOptions, CSSStackActions, CSSStackHandle, CSSScope, CSSFlagsScope, SignalOptions } from './signal.js';
export { createEffectDeps, createMemoDeps, createCallbackDeps, flushPassive } from './effects.js';
export type { EffectPhase } from './effects.js';
export { untrack, sameValue, krateFlushSync, krateDerived, krateHook, isDerivedGetter } from './signal.js';
export { clearPersisted, readPersisted, writePersisted } from './storage.js';
export type { PersistOptions, PersistSpec, PersistStore, StorageLike } from './storage.js';
export { h, mount, hydrate, insert, clearNodes, disposeNode, krateApplyStyle } from './dom.js';
export { krateList, krateBindList } from './list.js';
export type { KrateListValue } from './list.js';
export { krateHighlightInit, krateHighlight } from './highlight-bind.js';
export { krateCondSwap, krateCondDetached, krateCondReset, krateSanitizeAttr, BLOCKED_URL } from './slots.js';
export { Fragment, jsx, jsxs } from './jsx-runtime.js';
export {
  initRouter,
  reinitRouter,
  destroyRouter,
  navigate,
  krateRouter,
  subscribeNavigation,
  getNavigationState,
  getHistoryState,
  invalidatePrefetchCache,
} from './router.js';
export type { NavigateOptions, NavigationState } from './router.js';
export {
  usePathname,
  useSearchParams,
  useParams,
  useRouter,
  krateCurrentRoute,
  useSelectedLayoutSegment,
  useSelectedLayoutSegments,
  redirect,
  permanentRedirect,
  notFound,
  forbidden,
  unauthorized,
} from './navigation.js';
export type { AppRouterInstance } from './navigation.js';
export { clsx, cn, cva, twMerge, Slot, cloneElement } from './class-helpers.js';
export { Slottable, createSlot, createSlottable } from './slot.js';
export type { ClassValue, CVAConfig } from './class-helpers.js';
export { krateParam } from './hook-args.js';
export { createContext, createScope, createScopeFlags, resetContexts } from './context.js';
export { createResource } from './resource.js';
export type { ResourceActions, ResourceFetcher, ResourceReturn } from './resource.js';
export { invalidateResources } from './resource-options.js';
export type { OptionResourceActions, ResourceKey, ResourceOptions } from './resource-options.js';
export { requestFormReset, getFormStatus, isServerAction, ServerActionError } from './actions.js';
export type { FormStatus, ServerActionProxy } from './actions.js';
export type { Context } from './context.js';
export type { Component, PropsWithChildren, ComponentProps, RefCallback } from './dom.js';
export type { RefObject, Ref, UseRefResult } from './signal.js';
import './jsx-types.js';

// The compiler provides these tags as globals. The values here make
// `import { Head } from "@krate/runtime"` a real export; see builtin-tags.ts.
export { Link, Head, Icon, Image, Script, Style, Suspense, SyntaxHighlight } from './builtin-tags.js';
/** Props of the built-in <Image> (the next/image ImageProps counterpart). */
export type ImageProps = JSX.ImageProps;
/** Props of the built-in <Link> (the next/link LinkProps counterpart). */
export type LinkProps = JSX.LinkProps;
import './css-modules.js';