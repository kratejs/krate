// The browser engine of @krate/scroll: plain TypeScript bundled with the page
// (krate.vendor), shared by the Krate component, the Preact island build and
// the React build.

export {
  Lenis,
  Lenis as default,
  Animate,
  Dimensions,
  Emitter,
  VirtualScroll,
  clamp,
  damp,
  lerp,
  modulo,
  defaultEasing,
  deltaMultiplier,
  version,
} from './lenis.js';
export type {
  EasingFunction,
  FromToOptions,
  GestureOrientation,
  LenisEvent,
  LenisOptions,
  OnStartCallback,
  OnUpdateCallback,
  Orientation,
  ResolvedLenisOptions,
  ScrollCallback,
  ScrollToOptions,
  Scrolling,
  UserData,
  VirtualScrollCallback,
  VirtualScrollData,
} from './lenis.js';
export { Store, rootLenisStore, createScrollCallbacks, componentOptions, assignRef, lenisHandle } from './store.js';
export type { LenisContextValue } from './store.js';
export { pageScroller } from './router.js';
export type { PageScroller } from './router.js';
